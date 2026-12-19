use crate::plugins::*;
use crate::utils::should_skip_action_matching;
use moon_action::{Action, ActionStatus, SyncProjectNode};
use moon_action_context::ActionContext;
use moon_app_context::AppContext;
use moon_common::{color, is_ci};
use moon_pdk_api::SyncProjectInput;
use moon_project::Project;
use moon_workspace_graph::WorkspaceGraph;
use rustc_hash::FxHashMap;
use std::sync::Arc;
use tracing::{debug, instrument, warn};

#[instrument(skip(action, _action_context, app_context, workspace_graph))]
pub async fn sync_project(
    action: &mut Action,
    _action_context: Arc<ActionContext>,
    app_context: Arc<AppContext>,
    workspace_graph: Arc<WorkspaceGraph>,
    node: &SyncProjectNode,
) -> miette::Result<ActionStatus> {
    let project_id = &node.project_id;

    // Include tasks for snapshot!
    let project = workspace_graph.get_project_with_tasks(project_id)?;

    // Create a snapshot for tasks to reference
    app_context
        .cache_engine
        .state
        .save_project_snapshot(project_id, &project)?;

    // Skip action if requested too
    if !app_context
        .workspace_config
        .pipeline
        .sync_projects
        .is_enabled(project_id)
    {
        debug!(
            project_id = project_id.as_str(),
            "Skipping project sync because {} is disabled",
            color::property("pipeline.syncProjects")
        );

        return Ok(ActionStatus::Skipped);
    }

    if let Some(value) = should_skip_action_matching("MOON_SKIP_SYNC_PROJECT", project_id) {
        debug!(
            project_id = project_id.as_str(),
            env = value,
            "Skipping project sync because {} is set",
            color::symbol("MOON_SKIP_SYNC_PROJECT")
        );

        return Ok(ActionStatus::Skipped);
    }

    // Most toolchains and extensions don't sync projects, and when none
    // do, there's nothing to lock or collect
    if !has_project_syncers(&app_context, &project).await? {
        debug!(
            project_id = project_id.as_str(),
            "Skipping project sync because no toolchains or extensions sync projects"
        );

        return Ok(ActionStatus::Passed);
    }

    debug!("Syncing project {}", color::id(project_id));

    // Lock the project to avoid collisions
    let _lock =
        app_context
            .cache_engine
            .create_lock(format!("{}-{}", action.get_prefix(), project_id))?;

    // Collect all project dependencies so we can pass them along
    let mut dependencies = FxHashMap::default();
    let mut dependency_fragments = vec![];

    for dep_config in &project.dependencies {
        let dep_project = workspace_graph.get_project(&dep_config.id)?;

        dependency_fragments.push({
            let mut fragment = dep_project.to_fragment();
            fragment.dependency_scope = Some(dep_config.scope);
            fragment
        });

        dependencies.insert(dep_config.id.to_owned(), dep_project);
    }

    // Sync the projects and return true if any files have been mutated
    let registry = &app_context.toolchain_registry;

    for sync_result in registry
        .sync_project_many(project.get_enabled_toolchains(), |toolchain| {
            SyncProjectInput {
                context: registry.create_context(),
                project_dependencies: dependency_fragments.clone(),
                project: project.to_fragment(),
                toolchain_config: registry.create_merged_config(&toolchain.id, &project.config),
                ..Default::default()
            }
        })
        .await?
    {
        if sync_result.output.skipped {
            continue;
        }

        action
            .operations
            .push(finalize_sync_operation(sync_result)?);
    }

    let registry = &app_context.extension_registry;

    for sync_result in registry
        .sync_project_all(|extension| SyncProjectInput {
            context: registry.create_context(),
            project_dependencies: dependency_fragments.clone(),
            project: project.to_fragment(),
            extension_config: registry.create_config(&extension.id),
            ..Default::default()
        })
        .await?
    {
        if sync_result.output.skipped {
            continue;
        }

        action
            .operations
            .push(finalize_sync_operation(sync_result)?);
    }

    // If files have been modified in CI, we should update the status to warning,
    // as these modifications should be committed to the repo!
    let changed_files = action.get_changed_files();

    if !changed_files.is_empty() && is_ci() {
        warn!(
            project_id = project.id.as_str(),
            changed_files = ?changed_files,
            "Files were modified during project sync that should be committed to the repository"
        );

        return Ok(ActionStatus::Invalid);
    }

    Ok(ActionStatus::Passed)
}

async fn has_project_syncers(app_context: &AppContext, project: &Project) -> miette::Result<bool> {
    for toolchain in app_context
        .toolchain_registry
        .load_many(project.get_enabled_toolchains())
        .await?
    {
        if toolchain.has_func("sync_project").await {
            return Ok(true);
        }
    }

    for extension in app_context.extension_registry.load_all().await? {
        if extension.has_func("sync_project").await {
            return Ok(true);
        }
    }

    Ok(false)
}
