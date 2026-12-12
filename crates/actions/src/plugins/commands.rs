use miette::IntoDiagnostic;
use moon_action::{ActionStatus, Operation};
use moon_app_context::AppContext;
use moon_common::{
    Id, color,
    path::{PathExt, WorkspaceRelativePathBuf, encode_component},
};
use moon_console::{Checkpoint, Console};
use moon_env_var::GlobalEnvBag;
use moon_hash::fingerprint;
use moon_layout_graph::LayoutGraph;
use moon_pdk_api::{CacheInput, CacheStrategy, ExecCommand, ExecCommandInput, VirtualPath};
use moon_process::Output;
use moon_process_augment::AugmentedCommand;
use moon_project::Project;
use moon_time::to_millis;
use rustc_hash::FxHashMap;
use starbase_utils::fs;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::task::JoinSet;
use tracing::{debug, warn};

fingerprint!(
    struct ExecCommandFingerprint<'data> {
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<&'data str>,

        command: &'data ExecCommandInput,

        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        input_env: BTreeMap<String, Option<String>>,

        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        input_files: BTreeMap<WorkspaceRelativePathBuf, String>,
    }
);

pub type OnExecFn = Arc<dyn Fn(&ExecCommand, (u8, u8)) -> miette::Result<()> + Send + Sync>;

pub fn handle_on_exec(
    console: &Console,
    command: &ExecCommand,
    attempts: (u8, u8),
) -> miette::Result<()> {
    if attempts.0 > 1 {
        console.print_checkpoint_with_comments(
            Checkpoint::Setup,
            command.get_label(),
            [format!("attempt {} of {}", attempts.0, attempts.1)],
        )
    } else {
        console.print_checkpoint(Checkpoint::Setup, command.get_label())
    }
}

#[derive(Clone, Default)]
pub struct ExecCommandOptions {
    /// The dependencies root of each toolchain, which is passed to the plugins
    /// that extend the command (see [`get_action_dependencies_roots`]).
    pub dependencies_roots: FxHashMap<Id, WorkspaceRelativePathBuf>,
    pub on_exec: Option<OnExecFn>,
    pub prefix: String,
    pub project: Option<Arc<Project>>,
    pub working_dir: Option<PathBuf>,
}

/// The dependencies roots for the commands of an action that runs in a root:
/// the root itself for the action's toolchain, and for other toolchains, the
/// project's roots (for a package root), or otherwise the roots at the same
/// path (like a root that was inherited from the action's toolchain).
pub fn get_action_dependencies_roots(
    layout_graph: &LayoutGraph,
    project: Option<&Project>,
    toolchain_id: &Id,
    root: &WorkspaceRelativePathBuf,
) -> FxHashMap<Id, WorkspaceRelativePathBuf> {
    let mut roots = match project {
        Some(project) => layout_graph.dependencies_roots(&project.id),
        None => layout_graph
            .toolchains_at(root)
            .map(|id| (id.to_owned(), root.to_owned()))
            .collect(),
    };

    roots.insert(toolchain_id.to_owned(), root.to_owned());
    roots
}

async fn internal_exec_plugin_command(
    app_context: Arc<AppContext>,
    command: &ExecCommand,
    options: &ExecCommandOptions,
    attempts: (u8, u8),
) -> miette::Result<Output> {
    let input = &command.command;

    let mut cmd = AugmentedCommand::from_input(&app_context, GlobalEnvBag::instance(), input);

    // Set before inheriting, as plugins extend the command in this directory
    if let Some(cwd) = input.cwd.as_deref() {
        cmd.cwd(cwd);
    } else if let Some(cwd) = &options.working_dir {
        cmd.cwd(cwd);
    }

    cmd.set_dependencies_roots(options.dependencies_roots.clone());
    cmd.inherit_from_plugins(options.project.as_deref(), None)
        .await?;

    cmd.set_cache(
        command
            .cache
            .is_some_and(|cache| cache == CacheStrategy::Memory),
    );
    cmd.set_console(app_context.console.clone());
    cmd.set_error_on_nonzero(!command.allow_failure);
    cmd.set_print_command(app_context.workspace_config.pipeline.log_running_command);
    cmd.inherit_colors();
    cmd.inherit_proto();

    // Create a lock so that commands that clobber the same state (rustup, cargo, etc),
    // do not run at the same time and collide
    let _lock = app_context.cache_engine.create_lock(format!(
        "{}-{}",
        options.prefix,
        cmd.get_cache_key()
    ))?;

    if let Some(on_exec) = &options.on_exec {
        on_exec(command, attempts)?;
    }

    if command.command.stream {
        cmd.exec_stream_output().await
    } else {
        cmd.exec_capture_output().await
    }
}

async fn internal_exec_plugin_command_as_operation(
    app_context: Arc<AppContext>,
    command: &ExecCommand,
    options: &ExecCommandOptions,
    attempts: (u8, u8),
) -> miette::Result<Operation> {
    let mut op = Operation::process_execution(&command.command.command); // hah

    let result = match &command.cache {
        Some(cache_type) => match cache_type {
            CacheStrategy::Memory => {
                // Caching enabled later on!
                internal_exec_plugin_command(app_context, command, options, attempts)
                    .await
                    .map(Some)
            }
            CacheStrategy::Hash => {
                let mut fingerprint = ExecCommandFingerprint {
                    label: command.label.as_deref(),
                    command: &command.command,
                    input_env: BTreeMap::new(),
                    input_files: BTreeMap::new(),
                };

                if !command.inputs.is_empty() {
                    gather_cache_inputs(&app_context, &command.inputs, &mut fingerprint).await?;
                }

                app_context
                    .clone()
                    .cache_engine
                    .execute_if_changed(
                        format!(
                            "{}:{}",
                            options.prefix,
                            encode_component(command.get_label()).to_lowercase()
                        ),
                        fingerprint,
                        async move |_| {
                            internal_exec_plugin_command(app_context, command, options, attempts)
                                .await
                        },
                    )
                    .await
            }
        },
        None => internal_exec_plugin_command(app_context, command, options, attempts)
            .await
            .map(Some),
    };

    match result {
        Ok(maybe_output) => {
            if let Some(output) = maybe_output {
                op.finish_from_output(
                    output.status(),
                    output.stdout.to_vec(),
                    output.stderr.to_vec(),
                );
            } else {
                op.finish(ActionStatus::Skipped);
            }

            Ok(op)
        }
        Err(error) => {
            op.finish(ActionStatus::Failed);

            Err(error)
        }
    }
}

pub async fn exec_plugin_command(
    app_context: Arc<AppContext>,
    command: &ExecCommand,
    options: &ExecCommandOptions,
) -> miette::Result<Vec<Operation>> {
    let mut ops = vec![];
    let attempt_count = 1 + command.retry_count;

    for attempt in 1..=attempt_count {
        match internal_exec_plugin_command_as_operation(
            app_context.clone(),
            command,
            options,
            (attempt, attempt_count),
        )
        .await
        {
            Ok(op) => {
                let success = op.status == ActionStatus::Skipped
                    || op
                        .get_exec_output()
                        .is_some_and(|exec| exec.get_exit_code() == 0);

                ops.push(op);

                if success {
                    break;
                }
            }
            Err(error) => {
                if attempt == attempt_count {
                    return Err(error);
                }
            }
        };

        debug!(
            "Failed to execute {} command, retrying...",
            color::shell(command.get_label()),
        );
    }

    Ok(ops)
}

pub async fn exec_plugin_commands(
    toolchain_id: &str,
    app_context: Arc<AppContext>,
    commands: Vec<ExecCommand>,
    options: ExecCommandOptions,
) -> miette::Result<Vec<Operation>> {
    let mut serial = vec![];
    let mut parallel = vec![];
    let mut ops = vec![];

    for command in commands {
        if command.parallel {
            parallel.push(command);
        } else {
            serial.push(command);
        }
    }

    // Execute serial first, as a parallel command may
    // depend on a serial command having been executed
    for command in serial {
        ops.extend(exec_plugin_command(app_context.clone(), &command, &options).await?);
    }

    // Then execute the parallel commands
    if !parallel.is_empty() {
        let mut set = JoinSet::new();

        for command in parallel {
            let app_context = app_context.clone();
            let options = options.clone();

            set.spawn(async move { exec_plugin_command(app_context, &command, &options).await });
        }

        while let Some(result) = set.join_next().await {
            ops.extend(result.into_diagnostic()??);
        }
    }

    // Inherit toolchain ID
    for op in &mut ops {
        op.plugin = Some(Id::new(toolchain_id)?);
    }

    Ok(ops)
}

async fn gather_cache_inputs(
    app_context: &AppContext,
    inputs: &[CacheInput],
    fingerprint: &mut ExecCommandFingerprint<'_>,
) -> miette::Result<()> {
    let mut hash_files = vec![];
    let mut size_files = vec![];
    let has_vcs = app_context.vcs.is_enabled();

    let get_file = |virtual_path: &VirtualPath,
                    workspace_root: &Path|
     -> Option<(PathBuf, WorkspaceRelativePathBuf)> {
        let abs_path = virtual_path.as_path();

        if let Ok(rel_path) = abs_path.relative_to(workspace_root) {
            if abs_path.exists() {
                return Some((abs_path.into(), rel_path));
            } else {
                // Don't warn for missing files
                return None;
            }
        }

        warn!(
            path = virtual_path.to_string(),
            "Only real paths within the workspace can be used as a cache input, received an invalid virtual path",
        );

        None
    };

    for input in inputs {
        match input {
            CacheInput::EnvVar(name) => {
                fingerprint
                    .input_env
                    .insert(name.into(), GlobalEnvBag::instance().get(name));
            }
            CacheInput::FileHash(virtual_path) => {
                if let Some(res) = get_file(virtual_path, &app_context.workspace_root) {
                    if has_vcs {
                        hash_files.push(res);
                    } else {
                        size_files.push(res);
                    }
                }
            }
            CacheInput::FileSize(virtual_path) => {
                if let Some(res) = get_file(virtual_path, &app_context.workspace_root) {
                    size_files.push(res);
                }
            }
            CacheInput::FileTimestamp(virtual_path) => {
                if let Some((abs_path, rel_path)) =
                    get_file(virtual_path, &app_context.workspace_root)
                {
                    let metadata = fs::metadata(&abs_path)?;

                    if let Ok(timestamp) = metadata.modified().or_else(|_| metadata.created()) {
                        fingerprint
                            .input_files
                            .insert(rel_path, format!("timestamp:{}", to_millis(timestamp)));
                    }
                }
            }
        };
    }

    if !hash_files.is_empty() {
        let hash_files = hash_files.into_iter().map(|f| f.1).collect::<Vec<_>>();

        for (rel_path, hash) in app_context.hash_files(&hash_files).await? {
            fingerprint
                .input_files
                .insert(rel_path, format!("hash:{hash}"));
        }
    }

    if !size_files.is_empty() {
        for (abs_path, rel_path) in size_files {
            fingerprint
                .input_files
                .insert(rel_path, format!("size:{}", fs::metadata(&abs_path)?.len()));
        }
    }

    Ok(())
}
