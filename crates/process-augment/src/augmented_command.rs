use moon_app_context::AppContext;
use moon_common::Id;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_env_var::GlobalEnvBag;
use moon_pdk_api::{
    DefineRequirementsInput, ExecCommandInput, Extend, ExtendCommandInput, ExtendCommandOutput,
    ExtendTaskCommandInput, ExtendTaskScriptInput, ExtendTaskScriptOutput, VirtualPath,
};
use moon_process::{Arg, Command, CommandExt, Env};
use moon_project::Project;
use moon_task::{Task, TaskCheck};
use moon_toolchain::{
    get_toolchain_spec, get_version_env_key, get_version_env_value, is_using_global_toolchain,
    is_using_global_toolchains,
};
use moon_toolchain_plugin::ToolchainPlugin;
use rustc_hash::FxHashMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use tracing::warn;

// Order of operations:
// - For task based commands:
//   - Inherit exe, args, and env from task
//   - Extend with `extend_command` plugin calls
//   - Extend with `extend_task_command` or `extend_task_script` plugin calls
// - For general commands:
//   - Inherit exe, args, and env from caller
//   - Extend with `extend_command` plugin calls

// Path ordering:
// - Plugin `extend_*` injected paths
// - Toolchain `activate_environment` injected paths
// - Toolchain executable paths
// - Toolchain globals paths
//   (for these 3, each toolchain before the toolchains it requires)
// - proto store/shims/bin paths
// - moon store paths

/// A path that contains the `PATH` separator (`:` on Unix), or a character that
/// can't be quoted (`"` on Windows), can't be joined into `PATH`, and would fail
/// the entire command, so it's skipped with a warning instead.
fn can_join_into_path(path: &Path) -> bool {
    if env::join_paths([path]).is_ok() {
        return true;
    }

    warn!(
        path = ?path,
        "Unable to add path to PATH as it contains the PATH separator, skipping",
    );

    false
}

/// Create the environment variable behavior for a task's variable (from `env`
/// or `deps.*.env`). A value is only set when the system variable is missing,
/// unless the task overrides it, while `null` doesn't inherit the system variable.
pub fn create_task_env(task: &Task, key: &str, value: Option<&str>) -> Env {
    match value {
        Some(val) if task.options.env_override.should_override(key) => {
            Env::Set(OsString::from(val))
        }
        Some(val) => Env::SetIfMissing(OsString::from(val)),
        None => Env::Unset,
    }
}

pub struct AugmentedCommand<'app> {
    command: Command,
    bag: &'app GlobalEnvBag,
    context: &'app AppContext,

    /// The dependencies root of each toolchain, which is passed to its plugin
    /// when extending the command.
    dependencies_roots: FxHashMap<Id, WorkspaceRelativePathBuf>,
}

impl<'app> AugmentedCommand<'app> {
    pub fn create(
        context: &'app AppContext,
        bag: &'app GlobalEnvBag,
        bin: impl AsRef<OsStr>,
    ) -> Self {
        AugmentedCommand {
            command: Command::create(bin),
            bag,
            context,
            dependencies_roots: FxHashMap::default(),
        }
    }

    pub fn from_input(
        context: &'app AppContext,
        bag: &'app GlobalEnvBag,
        input: &ExecCommandInput,
    ) -> Self {
        let mut builder = Self::create(context, bag, &input.command);
        builder.args(&input.args);
        builder.envs(&input.env);
        builder
    }

    pub fn from_task(context: &'app AppContext, bag: &'app GlobalEnvBag, task: &Task) -> Self {
        let mut builder = Self::create(context, bag, &task.command.value);

        if let Some(script) = &task.script {
            builder.set_script(script);
        } else {
            if let Some(quoted_command) = &task.command.quoted_value {
                builder.set_bin(Arg {
                    quoted_value: Some(OsString::from(quoted_command)),
                    value: OsString::from(&task.command.value),
                });
            }

            for arg in &task.args {
                builder.args.push_back(Arg {
                    quoted_value: arg.quoted_value.as_ref().map(OsString::from),
                    value: OsString::from(&arg.value),
                });
            }
        }

        for (key, value) in &task.env {
            builder.env_with_behavior(key, create_task_env(task, key, value.as_deref()));
        }

        builder
    }

    pub fn from_task_check(
        context: &'app AppContext,
        bag: &'app GlobalEnvBag,
        check: &TaskCheck,
    ) -> Self {
        let mut builder = Self::create(context, bag, "noop");
        builder.set_script(check.get_script());
        builder
    }

    pub fn augment(self) -> Command {
        self.command
    }

    /// Set the dependencies root of each toolchain (from the layout graph),
    /// which is passed to its plugin when extending the command.
    pub fn set_dependencies_roots(&mut self, roots: FxHashMap<Id, WorkspaceRelativePathBuf>) {
        self.dependencies_roots = roots;
    }

    fn get_dependencies_root(&self, toolchain: &ToolchainPlugin) -> Option<VirtualPath> {
        self.dependencies_roots.get(&toolchain.id).map(|root| {
            toolchain.to_virtual_path(root.to_logical_path(&self.context.workspace_root))
        })
    }

    pub fn get_toolchain_ids(&self, project: Option<&Project>, task: Option<&Task>) -> Vec<Id> {
        match (project, task) {
            (Some(p), Some(t)) => p.get_enabled_toolchains_for_task(t),
            (Some(p), None) => p.get_enabled_toolchains(),
            (None, Some(t)) => t.toolchains.iter().collect(),
            (None, None) => self.context.toolchains_config.plugins.keys().collect(),
        }
        .into_iter()
        .map(|id| id.to_owned())
        .collect()
    }

    pub fn apply_command_outputs(&mut self, outputs: Vec<ExtendCommandOutput>) {
        for output in outputs {
            if let Some(new_bin) = output.command {
                self.set_bin(new_bin);
            }

            if let Some(new_args) = output.args {
                self.apply_args(new_args);
            }

            self.envs(output.env);
            self.envs_remove(output.env_remove);
            self.apply_paths(output.paths);
        }
    }

    pub fn apply_script_outputs(&mut self, outputs: Vec<ExtendTaskScriptOutput>) {
        for output in outputs {
            if let Some(new_script) = output.script {
                self.set_script(new_script);
            }

            self.envs(output.env);
            self.envs_remove(output.env_remove);
            self.apply_paths(output.paths);
        }
    }

    pub fn apply_args(&mut self, args: Extend<Vec<String>>) {
        match args {
            Extend::Empty => {
                self.args.clear();
            }
            Extend::Append(next) => {
                self.args(next);
            }
            Extend::Prepend(next) => {
                for arg in next.into_iter().rev() {
                    self.args.push_front(Arg {
                        quoted_value: None,
                        value: OsString::from(arg),
                    });
                }
            }
            Extend::Replace(next) => {
                self.args.clear();
                self.args(next);
            }
        }
    }

    pub fn apply_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }

        // Normalize separators since WASM always uses forward slashes
        #[cfg(windows)]
        let paths = paths.into_iter().map(|path| {
            PathBuf::from(moon_common::path::normalize_separators(
                path.to_string_lossy(),
            ))
        });

        self.append_paths(paths.into_iter().filter(|path| can_join_into_path(path)));
    }

    /// Inherit command augmentations (args, env, paths) from extension and toolchain plugins
    /// based on the provided project and task. Refer to the order of operations above.
    pub async fn inherit_from_plugins(
        &mut self,
        project: Option<&Project>,
        task: Option<&Task>,
    ) -> miette::Result<()> {
        let toolchain_ids = self.get_toolchain_ids(project, task);

        // A command without a project runs in the directory that it was given
        // (like a dependencies root), otherwise in the current working directory
        let current_dir = match project {
            Some(project) => project.root.clone(),
            None => self
                .command
                .cwd
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| self.context.working_dir.clone()),
        };

        // Inherit for shared
        let registry = &self.context.toolchain_registry;

        self.apply_command_outputs(
            registry
                .extend_command_many(toolchain_ids.clone().iter().collect(), |toolchain| {
                    ExtendCommandInput {
                        context: registry.create_context(),
                        command: self.get_bin_name(),
                        args: self.get_args_list(),
                        current_dir: toolchain.to_virtual_path(&current_dir),
                        dependencies_root: self.get_dependencies_root(toolchain),
                        toolchain_config: match project {
                            Some(p) => registry.create_merged_config(&toolchain.id, &p.config),
                            None => registry.create_config(&toolchain.id),
                        },
                        ..Default::default()
                    }
                })
                .await?,
        );

        let registry = &self.context.extension_registry;

        self.apply_command_outputs(
            registry
                .extend_command_all(|extension| ExtendCommandInput {
                    context: registry.create_context(),
                    command: self.get_bin_name(),
                    args: self.get_args_list(),
                    current_dir: extension.to_virtual_path(&current_dir),
                    extension_config: registry.create_config(&extension.id),
                    ..Default::default()
                })
                .await?,
        );

        // Inherit for task specific
        if let Some(project) = project
            && let Some(task) = task
        {
            if task.script.is_some() {
                // Scripts don't use arguments
                self.args.clear();

                let registry = &self.context.toolchain_registry;

                self.apply_script_outputs(
                    registry
                        .extend_task_script_many(
                            toolchain_ids.clone().iter().collect(),
                            |toolchain| ExtendTaskScriptInput {
                                context: registry.create_context(),
                                dependencies_root: self.get_dependencies_root(toolchain),
                                script: self.get_script(),
                                project: project.to_fragment(),
                                task: task.to_fragment(),
                                toolchain_config: registry
                                    .create_merged_config(&toolchain.id, &project.config),
                                ..Default::default()
                            },
                        )
                        .await?,
                );

                let registry = &self.context.extension_registry;

                self.apply_script_outputs(
                    registry
                        .extend_task_script_all(|extension| ExtendTaskScriptInput {
                            context: registry.create_context(),
                            script: self.get_script(),
                            project: project.to_fragment(),
                            task: task.to_fragment(),
                            extension_config: registry.create_config(&extension.id),
                            ..Default::default()
                        })
                        .await?,
                );
            } else {
                let registry = &self.context.toolchain_registry;

                self.apply_command_outputs(
                    registry
                        .extend_task_command_many(
                            toolchain_ids.clone().iter().collect(),
                            |toolchain| ExtendTaskCommandInput {
                                context: registry.create_context(),
                                command: self.get_bin_name(),
                                dependencies_root: self.get_dependencies_root(toolchain),
                                args: self.get_args_list(),
                                project: project.to_fragment(),
                                task: task.to_fragment(),
                                toolchain_config: registry
                                    .create_merged_config(&toolchain.id, &project.config),
                                ..Default::default()
                            },
                        )
                        .await?,
                );

                let registry = &self.context.extension_registry;

                self.apply_command_outputs(
                    registry
                        .extend_task_command_all(|extension| ExtendTaskCommandInput {
                            context: registry.create_context(),
                            command: self.get_bin_name(),
                            args: self.get_args_list(),
                            project: project.to_fragment(),
                            task: task.to_fragment(),
                            extension_config: registry.create_config(&extension.id),
                            ..Default::default()
                        })
                        .await?,
                );
            }
        }

        self.inherit_from_toolchains(project, task).await?;

        Ok(())
    }

    pub async fn inherit_from_toolchains(
        &mut self,
        project: Option<&Project>,
        task: Option<&Task>,
    ) -> miette::Result<()> {
        let toolchain_ids = self.get_toolchain_ids(project, task);
        let mut map = FxHashMap::default();

        // Gather versions, where a project-level version overrides the
        // workspace-level one, and a toolchain disabled by the project has none
        for id in &toolchain_ids {
            if !is_using_global_toolchain(self.bag, id)
                && let Some(version) = get_toolchain_spec(
                    &self.context.toolchains_config,
                    id,
                    project.map(|project| &project.config),
                )
                .and_then(|spec| spec.req)
            {
                map.insert(id, version);
            }
        }

        if map.is_empty() {
            return Ok(());
        }

        // Add each toolchain as an env var
        for (id, version) in &map {
            self.env(get_version_env_key(id), get_version_env_value(version));
        }

        // If forced to globals, don't inject any paths or activate
        // environments, but keep env vars
        if is_using_global_toolchains(self.bag) {
            return Ok(());
        }

        // Follow the order of the configured toolchains, so that the first
        // toolchain takes precedence for paths and variables, except that a
        // toolchain takes precedence over the toolchains it requires, like npm
        // over the npm that Node.js bundles
        let registry = &self.context.toolchain_registry;
        let ids = registry
            .load_with_requirements(
                toolchain_ids
                    .iter()
                    .filter(|id| map.contains_key(id))
                    .cloned()
                    .collect(),
                |toolchain| DefineRequirementsInput {
                    context: registry.create_context(),
                    toolchain_config: match project {
                        Some(p) => registry.create_merged_config(&toolchain.id, &p.config),
                        None => registry.create_config(&toolchain.id),
                    },
                },
            )
            .await?
            .into_iter()
            // Requirements the toolchains aren't using, or without a version
            .filter(|toolchain| map.contains_key(&toolchain.id))
            .map(|toolchain| toolchain.id.clone())
            .collect::<Vec<_>>();

        if ids.is_empty() {
            return Ok(());
        }

        // Activate toolchain environments (like `JAVA_HOME`)
        for output in registry
            .activate_environment_many(ids.iter().collect(), |toolchain| {
                map.get(&toolchain.id).cloned()
            })
            .await?
        {
            for (key, value) in output.env {
                // Don't override variables already configured for the command,
                // like task `env` or plugin injected, or from a previous toolchain
                if !self.contains_env(&key) {
                    self.env(key, value);
                }
            }

            self.apply_paths(output.paths);
        }

        // Add toolchain specific paths
        let paths = registry
            .get_command_paths(ids.iter().collect(), |toolchain| {
                map.get(&toolchain.id).cloned()
            })
            .await?;

        self.apply_paths(paths);

        Ok(())
    }

    pub fn inherit_proto(&mut self) {
        let proto_version = self.context.toolchains_config.proto.version.to_string();

        // Inherit common proto env vars
        self.env("PROTO_AUTO_INSTALL", "false");
        self.env("PROTO_IGNORE_MIGRATE_WARNING", "true");
        self.env("PROTO_NO_PROGRESS", "true");
        self.env("PROTO_VERSION", &proto_version);
        self.env("STARBASE_FORCE_TTY", "true");

        // If not using globals, inherit proto and moon paths
        if !is_using_global_toolchains(self.bag) {
            let moon = &self.context.toolchain_registry.host_data.moon_env;
            let proto = &self.context.toolchain_registry.host_data.proto_env;

            self.append_paths(
                [
                    proto.store.inventory_dir.join("proto").join(proto_version),
                    proto.store.shims_dir.clone(),
                    proto.store.bin_dir.clone(),
                    moon.store_root.join("bin"),
                ]
                .into_iter()
                .filter(|path| can_join_into_path(path)),
            );
        }
    }
}

impl Deref for AugmentedCommand<'_> {
    type Target = Command;

    fn deref(&self) -> &Self::Target {
        &self.command
    }
}

impl DerefMut for AugmentedCommand<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.command
    }
}
