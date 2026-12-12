use crate::plugins::*;
use crate::utils::{create_hash_and_return_lock_if_changed, should_skip_action_matching};
use moon_action::{Action, ActionStatus, Operation, SetupEnvironmentNode};
use moon_action_context::ActionContext;
use moon_app_context::AppContext;
use moon_common::color;
use moon_hash::fingerprint;
use moon_layout_graph::LayoutGraph;
use moon_pdk_api::{ExecCommand, Operation as PluginOperation, SetupEnvironmentInput};
use moon_project::ProjectFragment;
use moon_workspace_graph::WorkspaceGraph;
use starbase_utils::json::JsonValue;
use std::sync::Arc;
use tracing::{debug, instrument};

fingerprint!(
    struct SetupEnvironmentFingerprint<'action> {
        action_node: &'action SetupEnvironmentNode,
        // Input
        project: Option<&'action ProjectFragment>,
        toolchain_config: &'action JsonValue,
        // Output
        commands: &'action [ExecCommand],
        operations: &'action [PluginOperation],
    }
);

#[instrument(skip(action, _action_context, app_context, workspace_graph, layout_graph))]
pub async fn setup_environment(
    action: &mut Action,
    _action_context: Arc<ActionContext>,
    app_context: Arc<AppContext>,
    workspace_graph: Arc<WorkspaceGraph>,
    layout_graph: Arc<LayoutGraph>,
    node: &SetupEnvironmentNode,
) -> miette::Result<ActionStatus> {
    // Skip this action if requested by the user
    if let Some(value) =
        should_skip_action_matching("MOON_SKIP_SETUP_ENVIRONMENT", &node.toolchain_id)
    {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            env = value,
            "Skipping environment setup because {} is set and matches",
            color::symbol("MOON_SKIP_SETUP_ENVIRONMENT")
        );

        return Ok(ActionStatus::Skipped);
    }

    // Load the toolchain
    let toolchain = app_context
        .toolchain_registry
        .load(&node.toolchain_id)
        .await?;

    if !toolchain.has_func("setup_environment").await {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Skipping environment setup as the toolchain does not support it"
        );

        return Ok(ActionStatus::Skipped);
    }

    // Build the input and output
    let toolchain_registry = &app_context.toolchain_registry;
    let mut input = SetupEnvironmentInput {
        context: toolchain_registry.create_context(),
        project: None,
        globals_dir: None, // Get's set in the plugin
        root: toolchain.to_virtual_path(node.root.to_logical_path(&app_context.workspace_root)),
        toolchain_config: toolchain_registry.create_config(&toolchain.id),
    };

    let project = match &node.project_id {
        Some(project_id) => Some(workspace_graph.get_project(project_id)?),
        None => None,
    };

    // The config is the project's, or the owner's of a dependencies workspace,
    // which isn't passed to the plugin, as the environment is for the workspace
    let config_project = match (&project, &node.owner_project_id) {
        (Some(project), _) => Some(Arc::clone(project)),
        (None, Some(owner_id)) => Some(workspace_graph.get_project(owner_id)?),
        (None, None) => None,
    };

    if let Some(project) = &project {
        input.project = Some(project.to_fragment());
    }

    if let Some(config_project) = &config_project {
        input.toolchain_config =
            toolchain_registry.create_merged_config(&toolchain.id, &config_project.config);
    }

    let output = toolchain.setup_environment(input.clone()).await?;

    // Create a lock if we haven't run before
    let cache_engine = Arc::clone(&app_context.cache_engine);

    let Some(mut lock) = create_hash_and_return_lock_if_changed(
        action,
        &app_context,
        SetupEnvironmentFingerprint {
            action_node: node,
            project: input.project.as_ref(),
            toolchain_config: &input.toolchain_config,
            commands: &output.commands,
            operations: &output.operations,
        },
        || false,
    )
    .await?
    else {
        debug!(
            toolchain_id = node.toolchain_id.as_str(),
            "No {} toolchain changes since last run, skipping environment setup",
            toolchain.metadata.name
        );

        return Ok(ActionStatus::Skipped);
    };

    // Extract from output
    let setup_op = Operation::setup_operation(action.get_prefix())?;
    let skipped = output.commands.is_empty() && output.operations.is_empty();

    finalize_action_operations(
        action,
        &toolchain,
        setup_op,
        output.operations,
        output
            .changed_files
            .into_iter()
            .map(|path| path.to_path_buf())
            .collect(),
    )?;

    // Execute all commands
    debug!(
        root = node.root.as_str(),
        toolchain_id = node.toolchain_id.as_str(),
        "Setting up {} environment",
        toolchain.metadata.name
    );

    if !output.commands.is_empty() {
        let operations = exec_plugin_commands(
            &toolchain.id,
            app_context.clone(),
            output.commands,
            ExecCommandOptions {
                dependencies_roots: get_action_dependencies_roots(
                    &layout_graph,
                    project.as_deref(),
                    &node.toolchain_id,
                    &node.root,
                ),
                project,
                prefix: action.get_prefix().into(),
                working_dir: Some(node.root.to_logical_path(&app_context.workspace_root)),
                on_exec: Some(Arc::new(move |cmd, attempts| {
                    handle_on_exec(&app_context.console, cmd, attempts)
                })),
            },
        )
        .await?;

        action.operations.extend(operations);
    }

    lock.persist_hash_fingerprint(&cache_engine.objects_storage)
        .await?;

    Ok(if skipped {
        ActionStatus::Skipped
    } else {
        ActionStatus::Passed
    })
}
