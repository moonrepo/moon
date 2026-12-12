use crate::operations::*;
use crate::plugins::*;
use crate::utils::should_skip_action;
use miette::IntoDiagnostic;
use moon_action::{Action, ActionStatus, Operation};
use moon_action_context::ActionContext;
use moon_app_context::AppContext;
use moon_common::color;
use moon_common::is_ci;
use moon_pdk_api::SyncWorkspaceInput;
use moon_workspace_graph::WorkspaceGraph;
use std::sync::Arc;
use tokio::task::JoinSet;
use tracing::warn;
use tracing::{debug, instrument};

#[instrument(skip_all)]
pub async fn sync_workspace(
    action: &mut Action,
    _action_context: Arc<ActionContext>,
    app_context: Arc<AppContext>,
    workspace_graph: Arc<WorkspaceGraph>,
) -> miette::Result<ActionStatus> {
    let workspace_config = &app_context.workspace_config;

    if !workspace_config.pipeline.sync_workspace {
        debug!(
            "Skipping workspace sync because {} is disabled",
            color::property("pipeline.syncWorkspace")
        );

        return Ok(ActionStatus::Skipped);
    }

    if let Some(value) = should_skip_action("MOON_SKIP_SYNC_WORKSPACE") {
        debug!(
            env = value,
            "Skipping workspace sync because {} is set",
            color::symbol("MOON_SKIP_SYNC_WORKSPACE"),
        );

        return Ok(ActionStatus::Skipped);
    }

    debug!("Syncing workspace");

    // Lock the workspace to avoid collisions
    let _lock = app_context.cache_engine.create_lock(action.get_prefix())?;

    // Run operations in parallel
    let mut set = JoinSet::<miette::Result<Vec<Operation>>>::new();

    {
        debug!("Syncing config schemas");

        let app_context = Arc::clone(&app_context);

        set.spawn(async move {
            Ok(vec![
                Operation::sync_operation("config-schemas")?
                    .track_async_with_check(
                        || sync_config_schemas(&app_context, false),
                        |result| result,
                    )
                    .await?,
            ])
        });
    }

    if workspace_config.codeowners.sync {
        debug!(
            "Syncing code owners ({} enabled)",
            color::property("codeowners.sync"),
        );

        let app_context = Arc::clone(&app_context);

        set.spawn(async move {
            Ok(vec![
                Operation::sync_operation("codeowners")?
                    .track_async_with_check(
                        || sync_codeowners(&app_context, &workspace_graph, false),
                        |result| result.is_some(),
                    )
                    .await?,
            ])
        });
    }

    if workspace_config.vcs.sync {
        debug!(
            "Syncing {} hooks ({} enabled)",
            workspace_config.vcs.client,
            color::property("vcs.sync"),
        );

        let app_context = Arc::clone(&app_context);

        set.spawn(async move {
            Ok(vec![
                Operation::sync_operation("vcs-hooks")?
                    .track_async_with_check(|| sync_vcs_hooks(&app_context, false), |result| result)
                    .await?,
            ])
        });
    }

    if app_context.toolchain_registry.has_plugin_configs() {
        debug!("Syncing operations from toolchains");

        let app_context = Arc::clone(&app_context);

        set.spawn(async move {
            let mut ops = vec![];
            let registry = &app_context.toolchain_registry;

            for sync_result in registry
                .sync_workspace_all(|toolchain| SyncWorkspaceInput {
                    context: registry.create_context(),
                    toolchain_config: registry.create_config(&toolchain.id),
                    ..Default::default()
                })
                .await?
            {
                if sync_result.output.skipped {
                    continue;
                }

                ops.push(finalize_sync_operation(sync_result)?);
            }

            Ok(ops)
        });
    }

    if app_context.extension_registry.has_plugin_configs() {
        debug!("Syncing operations from extensions");

        let app_context = Arc::clone(&app_context);

        set.spawn(async move {
            let mut ops = vec![];
            let registry = &app_context.extension_registry;

            for sync_result in registry
                .sync_workspace_all(|extension| SyncWorkspaceInput {
                    context: registry.create_context(),
                    extension_config: registry.create_config(&extension.id),
                    ..Default::default()
                })
                .await?
            {
                if sync_result.output.skipped {
                    continue;
                }

                ops.push(finalize_sync_operation(sync_result)?);
            }

            Ok(ops)
        });
    }

    while let Some(result) = set.join_next().await {
        action.operations.extend(result.into_diagnostic()??);
    }

    // If files have been modified in CI, we should update the status to warning,
    // as these modifications should be committed to the repo!
    let changed_files = action.get_changed_files();

    if !changed_files.is_empty() && is_ci() {
        warn!(
            changed_files = ?changed_files,
            "Files were modified during workspace sync that should be committed to the repository"
        );

        return Ok(ActionStatus::Invalid);
    }

    Ok(ActionStatus::Passed)
}
