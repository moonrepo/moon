use crate::plugins::*;
use crate::utils::{create_hash_and_return_lock_if_changed, should_skip_action_matching};
use futures::StreamExt;
use futures::stream::FuturesOrdered;
use miette::IntoDiagnostic;
use moon_action::{Action, ActionStatus, InstallDependenciesNode, Operation};
use moon_action_context::ActionContext;
use moon_app_context::AppContext;
use moon_common::path::PathExt;
use moon_common::{Id, color, is_ci, path::WorkspaceRelativePathBuf};
use moon_env_var::GlobalEnvBag;
use moon_hash::fingerprint;
use moon_pdk_api::{
    DefineRequirementsInput, InstallDependenciesInput, ManifestDependency, ParseManifestInput,
};
use moon_project::{Project, ProjectFragment};
use moon_toolchain_plugin::ToolchainPlugin;
use moon_workspace_graph::WorkspaceGraph;
use starbase_utils::{
    glob::{self, GlobWalkOptions},
    json::JsonValue,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, instrument, warn};

fingerprint!(
    struct InstallDependenciesFingerprint<'action> {
        action_node: &'action InstallDependenciesNode,
        config_file_hashes: BTreeMap<WorkspaceRelativePathBuf, String>,
        lock_file_hashes: BTreeMap<WorkspaceRelativePathBuf, String>,
        manifest_dependencies: BTreeMap<String, BTreeSet<String>>,
        manifest_paths: BTreeSet<WorkspaceRelativePathBuf>,
        project: Option<&'action ProjectFragment>,
        required_toolchain_configs: BTreeMap<Id, JsonValue>,
        toolchain_config: &'action JsonValue,
    }
);

#[instrument(skip(action, action_context, app_context, workspace_graph))]
pub async fn install_dependencies(
    action: &mut Action,
    action_context: Arc<ActionContext>,
    app_context: Arc<AppContext>,
    workspace_graph: Arc<WorkspaceGraph>,
    node: &InstallDependenciesNode,
) -> miette::Result<ActionStatus> {
    let deps_root = node.root.to_logical_path(&app_context.workspace_root);

    // Skip action if requested too
    if !app_context
        .workspace_config
        .pipeline
        .install_dependencies
        .is_enabled(&node.toolchain_id)
    {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Skipping dependency install because {} is disabled",
            color::property("pipeline.installDependencies")
        );

        return Ok(ActionStatus::Skipped);
    }

    if let Some(value) = should_skip_action_matching("MOON_SKIP_INSTALL_DEPS", &node.toolchain_id) {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            env = value,
            "Skipping dependency install because {} is set",
            color::symbol("MOON_SKIP_INSTALL_DEPS")
        );

        return Ok(ActionStatus::Skipped);
    }

    // Installing dependencies requires an internet connection
    if proto_core::is_offline() {
        warn!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "No internet connection, skipping dependency install"
        );

        return Ok(ActionStatus::Skipped);
    }

    // When cache is write only, avoid install as user is typically force updating cache
    if app_context.cache_engine.is_write_only() {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Force updating cache, skipping dependency install"
        );

        return Ok(ActionStatus::Skipped);
    }

    // Load the toolchain and its state
    let toolchain = app_context
        .toolchain_registry
        .load(&node.toolchain_id)
        .await?;

    if !toolchain.has_func("install_dependencies").await {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Skipping dependency install as the toolchain does not support it"
        );

        return Ok(ActionStatus::Skipped);
    }

    // Determine this before any commands run, as the install itself
    // will create the vendor directory
    let first_install = toolchain.metadata.vendor_dir_name.is_some()
        && !has_vendor_installed_dependencies(&toolchain, &deps_root);

    // When running against affected files, avoid install as it interrupts the workflow,
    // especially when used with VSC hooks. However, if dependencies have never been
    // installed (a fresh clone or worktree), the tasks would fail without them
    if action_context.affected.is_some() && !is_ci() {
        if !first_install {
            debug!(
                root = node.root.as_str(),
                toolchain_id = node.toolchain_id.as_str(),
                "Running against affected files, skipping dependency install"
            );

            return Ok(ActionStatus::Skipped);
        }

        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Running against affected files, but dependencies are missing, installing them"
        );
    }

    // When in CI, we can avoid installing dependencies if the vendor directory exists
    // because we can assume they've already been installed before moon runs!
    if is_ci() && has_vendor_installed_dependencies(&toolchain, &deps_root) {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "In a CI environment and dependencies already exist, skipping dependency install"
        );

        return Ok(ActionStatus::Skipped);
    }

    // Build the input
    let mut input = InstallDependenciesInput {
        context: app_context.toolchain_registry.create_context(),
        project: None,
        root: toolchain.to_virtual_path(&deps_root),
        toolchain_config: app_context.toolchain_registry.create_config(&toolchain.id),
        ..Default::default()
    };

    let project = match &node.project_id {
        Some(project_id) => Some(workspace_graph.get_project(project_id)?),
        None => None,
    };

    // The config is the project's, or the owner's of a dependencies workspace,
    // which isn't passed to the plugin, as the install is for the workspace
    let config_project = match (&project, &node.owner_project_id) {
        (Some(project), _) => Some(Arc::clone(project)),
        (None, Some(owner_id)) => Some(workspace_graph.get_project(owner_id)?),
        (None, None) => None,
    };

    if let Some(project) = &project {
        input.project = Some(project.to_fragment());
    }

    if let Some(config_project) = &config_project {
        input.toolchain_config = app_context
            .toolchain_registry
            .create_merged_config(&toolchain.id, &config_project.config);
    }

    // Determine this before any commands run, as the install itself
    // will create the vendor directory
    let first_install = toolchain.metadata.vendor_dir_name.is_some()
        && !has_vendor_installed_dependencies(&toolchain, &deps_root);

    // Create a lock if we haven't run before
    let cache_engine = Arc::clone(&app_context.cache_engine);

    let Some(mut lock) = create_hash_and_return_lock_if_changed(
        action,
        &app_context,
        create_hash_content(
            &app_context,
            &action_context,
            &toolchain,
            &deps_root,
            node,
            &input,
            config_project.as_deref(),
        )
        .await?,
        || first_install,
    )
    .await?
    else {
        debug!(
            toolchain_id = toolchain.id.as_str(),
            "No {} toolchain changes since last run, skipping install", toolchain.metadata.name
        );

        return Ok(ActionStatus::Skipped);
    };

    // Extract from output
    let setup_op = Operation::setup_operation(action.get_prefix())?;
    let output = toolchain.install_dependencies(input).await?;
    let skipped = output.install_command.is_none()
        && output.dedupe_command.is_none()
        && output.operations.is_empty();

    // Execute commands
    let console = app_context.console.clone();

    let options = ExecCommandOptions {
        project,
        prefix: action.get_prefix().into(),
        working_dir: Some(deps_root),
        on_exec: Some(Arc::new(move |cmd, attempts| {
            handle_on_exec(&console, cmd, attempts)
        })),
    };

    let hide_output = GlobalEnvBag::instance()
        .get("MOON_TEST_HIDE_INSTALL_OUTPUT")
        .is_some();

    if let Some(mut install) = output.install_command {
        debug!(
            root = node.root.as_str(),
            toolchain_id = node.toolchain_id.as_str(),
            "Installing {} dependencies",
            toolchain.metadata.name
        );

        install.cache = None; // Disable
        install.command.stream = !hide_output;
        action
            .operations
            .extend(exec_plugin_command(app_context.clone(), &install, &options).await?);
    }

    if !is_ci()
        && let Some(mut dedupe) = output.dedupe_command
    {
        // On the very first install there are no existing dependencies to
        // dedupe against, and worse, deduping would re-resolve the graph and
        // rewrite a pristine lockfile, since a cold cache always hashes as
        // "changed". Only dedupe once dependencies exist on disk.
        if first_install {
            debug!(
                root = node.root.as_str(),
                toolchain_id = node.toolchain_id.as_str(),
                "Dependencies were installed for the first time, skipping dedupe"
            );
        } else {
            debug!(
                root = node.root.as_str(),
                toolchain_id = node.toolchain_id.as_str(),
                "Deduping {} dependencies",
                toolchain.metadata.name
            );

            dedupe.cache = None; // Disable
            dedupe.command.stream = !hide_output;
            action
                .operations
                .extend(exec_plugin_command(app_context, &dedupe, &options).await?);
        }
    }

    finalize_action_operations(action, &toolchain, setup_op, output.operations, vec![])?;

    lock.persist_hash_fingerprint(&cache_engine.objects_storage)
        .await?;

    Ok(if skipped {
        ActionStatus::Skipped
    } else {
        ActionStatus::Passed
    })
}

async fn create_hash_content<'action>(
    app_context: &Arc<AppContext>,
    action_context: &Arc<ActionContext>,
    toolchain: &Arc<ToolchainPlugin>,
    deps_root: &Path,
    node: &'action InstallDependenciesNode,
    input: &'action InstallDependenciesInput,
    config_project: Option<&Project>,
) -> miette::Result<InstallDependenciesFingerprint<'action>> {
    let mut fingerprint = InstallDependenciesFingerprint {
        action_node: node,
        config_file_hashes: BTreeMap::default(),
        lock_file_hashes: BTreeMap::default(),
        manifest_dependencies: BTreeMap::default(),
        manifest_paths: BTreeSet::default(),
        project: input.project.as_ref(),
        required_toolchain_configs: BTreeMap::default(),
        toolchain_config: &input.toolchain_config,
    };

    // The toolchains that this toolchain requires (and that those require) may
    // change the install, like the package manager's version and arguments for
    // JavaScript, so their configs (resolved like this toolchain's) and config
    // files are hashed too
    let registry = &app_context.toolchain_registry;
    let create_config = |id: &Id| match config_project {
        Some(project) => registry.create_merged_config(id, &project.config),
        None => registry.create_config(id),
    };

    let mut config_file_globs = vec![];

    for required in registry
        .load_with_requirements(vec![toolchain.id.clone()], |toolchain| {
            DefineRequirementsInput {
                context: registry.create_context(),
                toolchain_config: create_config(&toolchain.id),
            }
        })
        .await?
    {
        config_file_globs.extend(required.metadata.config_file_globs.iter().cloned());

        // This toolchain's config is already hashed
        if required.id != toolchain.id {
            fingerprint
                .required_toolchain_configs
                .insert(required.id.clone(), create_config(&required.id));
        }
    }

    // Hash the config files in the root, like `.npmrc`, `bunfig.toml`, or
    // `.cargo/config.toml`, which may change how dependencies are installed.
    // The walk only goes as deep as the globs do, so it doesn't walk into the
    // vendor directory
    config_file_globs.sort();
    config_file_globs.dedup();

    let config_paths = if config_file_globs.is_empty() {
        vec![]
    } else {
        glob::walk_fast_with_options(
            deps_root,
            &config_file_globs,
            GlobWalkOptions::default().files(),
        )?
        .into_iter()
        .filter_map(|path| path.relative_to(&app_context.workspace_root).ok())
        .collect::<Vec<_>>()
    };

    if !config_paths.is_empty() {
        fingerprint.config_file_hashes = app_context.hash_files(&config_paths).await?;
    }

    // Hash every lockfile that exists, as more than one can, like one that another
    // package manager left behind, so the order of the lockfile names doesn't matter
    let lock_paths = toolchain
        .metadata
        .lock_file_names
        .iter()
        .map(|lock_file_name| deps_root.join(lock_file_name))
        .filter(|lock_path| lock_path.exists())
        .filter_map(|lock_path| lock_path.relative_to(&app_context.workspace_root).ok())
        .collect::<Vec<_>>();

    if !lock_paths.is_empty() {
        fingerprint.lock_file_hashes = app_context.hash_files(&lock_paths).await?;
    }

    // Extract dependencies from all applicable manifests
    for manifest_file_name in &toolchain.metadata.manifest_file_names {
        let has_changed_manifests = action_context
            .changed_files
            .iter()
            .any(|file| file.as_str().ends_with(manifest_file_name));

        // If no manifests changed, then do nothing and avoid all
        // this overhead! We can assume no dependencies have changed
        if has_changed_manifests {
            hash_manifest_contents(
                app_context,
                toolchain,
                deps_root,
                node,
                manifest_file_name,
                &input.toolchain_config,
                &mut fingerprint,
            )
            .await?;
        }
    }

    Ok(fingerprint)
}

async fn hash_manifest_contents<'action>(
    app_context: &Arc<AppContext>,
    toolchain: &Arc<ToolchainPlugin>,
    deps_root: &Path,
    node: &'action InstallDependenciesNode,
    manifest_file_name: &str,
    toolchain_config: &JsonValue,
    fingerprint: &mut InstallDependenciesFingerprint<'action>,
) -> miette::Result<()> {
    // Find all manifests in the workspace
    let mut deps_members = node.members.clone().unwrap_or_default();

    // But avoid manifests in the vendor directory
    if let Some(vendor_dir_name) = &toolchain.metadata.vendor_dir_name {
        deps_members.push(format!("!**/{vendor_dir_name}/**"));
    }

    let mut manifest_paths =
        glob::walk_fast_with_options(deps_root, &deps_members, GlobWalkOptions::default().cache())?
            .into_iter()
            .filter_map(|path| {
                if path.ends_with(manifest_file_name) {
                    Some(path)
                } else if path.join(manifest_file_name).exists() {
                    Some(path.join(manifest_file_name))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();

    // Always include the root manifest
    if deps_root.join(manifest_file_name).exists() {
        manifest_paths.push(deps_root.join(manifest_file_name));
    }

    manifest_paths.sort();

    if manifest_paths.is_empty() {
        return Ok(());
    }

    // Parse each manifest concurrently
    let mut futures = FuturesOrdered::new();

    for manifest_path in manifest_paths {
        let app_context = Arc::clone(app_context);
        let toolchain = Arc::clone(toolchain);
        let toolchain_config = toolchain_config.to_owned();
        let deps_root = deps_root.to_owned();

        if let Ok(rel_path) = manifest_path.relative_to(&app_context.workspace_root) {
            fingerprint.manifest_paths.insert(rel_path);
        }

        futures.push_back(tokio::spawn(Box::pin(async move {
            toolchain
                .parse_manifest(ParseManifestInput {
                    context: app_context.toolchain_registry.create_context(),
                    path: toolchain.to_virtual_path(manifest_path),
                    root: toolchain.to_virtual_path(deps_root),
                    toolchain_config,
                })
                .await
        })));
    }

    // Inject the manifest deps into the hash
    let mut inject_deps = |deps: BTreeMap<String, ManifestDependency>| {
        if deps.is_empty() {
            return;
        }

        for (name, dep) in deps {
            let mut specifiers = vec![];

            if let Some(version) = dep.get_version() {
                specifiers.push(version.to_string());
            }

            // A dependency without a version, like a local path or a Git
            // repository, changes by where it points to instead
            if let ManifestDependency::Config(config) = &dep {
                if let Some(path) = &config.path {
                    specifiers.push(format!("path:{}", path.display()));
                }

                if let Some(url) = &config.url {
                    specifiers.push(format!("url:{url}"));
                }

                if let Some(reference) = &config.reference {
                    specifiers.push(format!("ref:{reference}"));
                }
            }

            if !specifiers.is_empty() {
                fingerprint
                    .manifest_dependencies
                    .entry(name)
                    .or_default()
                    .extend(specifiers);
            }
        }
    };

    while let Some(result) = futures.next().await {
        let output = result.into_diagnostic()??;

        inject_deps(output.dependencies);
        inject_deps(output.dev_dependencies);
        inject_deps(output.build_dependencies);
        inject_deps(output.peer_dependencies);

        // Changing an inherited version should also install again
        inject_deps(output.inheritable_dependencies);
    }

    Ok(())
}

fn has_vendor_installed_dependencies(toolchain: &ToolchainPlugin, deps_root: &Path) -> bool {
    let Some(vendor_dir_name) = &toolchain.metadata.vendor_dir_name else {
        return false;
    };

    let vendor_dir = deps_root.join(vendor_dir_name);

    if !vendor_dir.exists() {
        return false;
    }

    match std::fs::read_dir(vendor_dir) {
        Ok(mut contents) => contents.next().is_some(),
        Err(_) => false,
    }
}
