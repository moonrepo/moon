use miette::IntoDiagnostic;
use moon_action::ActionNode;
use moon_action_context::ActionContext;
use moon_app_context::AppContext;
use moon_common::path::{PathExt, WorkspaceRelativePathBuf};
use moon_common::{Id, is_ci};
use moon_config::{Input, TaskOptionAffectedFilesPattern};
use moon_env_var::{DotEnv, DotEnvVars, GlobalEnvBag};
use moon_process::{Command, ShellType, StdinMode};
use moon_process_augment::{AugmentedCommand, create_task_env};
use moon_project::Project;
use moon_task::{Task, TaskCheck};
use rustc_hash::FxHashMap;
use starbase_utils::glob::GlobSet;
use std::env;
use std::path::{Path, PathBuf};
use tracing::{debug, instrument, trace};

pub struct CommandBuilder<'task> {
    app: &'task AppContext,
    node: Option<&'task ActionNode>,
    project: &'task Project,
    task: &'task Task,
    working_dir: &'task Path,
    env_bag: &'task GlobalEnvBag,
    env_files: Option<&'task DotEnvVars>,
    dependencies_roots: FxHashMap<Id, WorkspaceRelativePathBuf>,

    // To be built
    command: AugmentedCommand<'task>,
}

impl<'task> CommandBuilder<'task> {
    pub fn new(app: &'task AppContext, project: &'task Project, task: &'task Task) -> Self {
        let working_dir = if task.options.run_from_workspace_root {
            &app.workspace_root
        } else {
            &project.root
        };

        Self {
            app,
            node: None,
            project,
            task,
            working_dir,
            env_bag: GlobalEnvBag::instance(),
            env_files: None,
            dependencies_roots: FxHashMap::default(),
            command: AugmentedCommand::create(app, GlobalEnvBag::instance(), "noop"),
        }
    }

    pub fn set_env_bag(&mut self, bag: &'task GlobalEnvBag) {
        self.env_bag = bag;
    }

    pub fn set_env_files(&mut self, env_files: &'task DotEnvVars) {
        self.env_files = Some(env_files);
    }

    /// Set the dependencies root of each of the project's toolchains (from the
    /// layout graph), which is passed to the plugins that extend the command.
    pub fn set_dependencies_roots(&mut self, roots: FxHashMap<Id, WorkspaceRelativePathBuf>) {
        self.dependencies_roots = roots;
    }

    #[instrument(name = "build_command", skip_all)]
    pub async fn build(
        mut self,
        context: &ActionContext,
        node: &'task ActionNode,
        hash: &str,
    ) -> miette::Result<Command> {
        self.node = Some(node);

        debug!(
            task_target = self.task.target.as_str(),
            working_dir = ?self.working_dir,
            "Creating task child process to execute",
        );

        self.command = AugmentedCommand::from_task(self.app, self.env_bag, self.task);
        self.command
            .set_dependencies_roots(std::mem::take(&mut self.dependencies_roots));
        self.command
            .inherit_from_plugins(Some(self.project), Some(self.task))
            .await?;

        // We need to handle non-zero exit code's manually
        self.command.cwd(self.working_dir);
        self.command.set_error_on_nonzero(false);
        self.contain_tree();

        // Interactive tasks read from the terminal, which also means they're
        // never contained on Unix, as they would be stopped when reading it
        if node.is_interactive() || self.task.is_interactive() {
            self.command.set_stdin(StdinMode::Inherit);
        }

        // Order is important!
        self.inject_args(context);
        self.inject_env(hash)?;
        self.inject_shell(false);
        self.inherit_affected(context)?;
        self.inherit_config();

        // Must be last!
        self.command.inherit_proto();

        Ok(self.command.augment())
    }

    #[instrument(name = "build_check_command", skip_all)]
    pub async fn build_check(mut self, check: &TaskCheck) -> miette::Result<Command> {
        debug!(
            task_target = self.task.target.as_str(),
            working_dir = ?self.working_dir,
            "Creating task check child process to execute",
        );

        self.command = AugmentedCommand::from_task_check(self.app, self.env_bag, check);
        self.command
            .inherit_from_toolchains(Some(self.project), Some(self.task))
            .await?;

        // We need to handle non-zero exit code's manually
        self.command.cwd(self.working_dir);
        self.command.set_error_on_nonzero(false);
        self.contain_tree();

        // Order is important!
        self.inject_shell(true);
        self.inherit_config();

        // Must be last!
        self.command.inherit_proto();

        Ok(self.command.augment())
    }

    /// Run the task's process in a process group (Unix) or job object
    /// (Windows) of its own, so that terminating it (when the pipeline is
    /// aborted, a signal is received, or it times out) also terminates the
    /// processes it started. Other commands, like those of plugins and VCS,
    /// aren't contained.
    fn contain_tree(&mut self) {
        self.command.set_contain_tree(true);
    }

    #[instrument(skip_all)]
    fn inject_args(&mut self, context: &ActionContext) {
        // Must be first!
        if let Some(ActionNode::RunTask(inner)) = &self.node
            && !inner.args.is_empty()
        {
            trace!(
                task_target = self.task.target.as_str(),
                args = ?inner.args,
                "Inheriting args from dependent task"
            );

            self.command.args(&inner.args);
        }

        if self.task.script.is_none()
            && context.should_inherit_args(&self.task.target)
            && !context.passthrough_args.is_empty()
        {
            trace!(
                task_target = self.task.target.as_str(),
                args = ?context.passthrough_args,
                "Inheriting args passed through the command line"
            );

            self.command.args(&context.passthrough_args);
        }
    }

    #[instrument(skip_all)]
    fn inject_env(&mut self, hash: &str) -> miette::Result<()> {
        let task = self.task;

        // Inherit moon variables
        let make_path = |path: &Path| Some(path.to_string_lossy().to_string());

        let moon_env = FxHashMap::<String, Option<String>>::from_iter([
            (
                "MOON_CACHE_DIR".into(),
                make_path(&self.app.cache_engine.cache_dir),
            ),
            ("MOON_PROJECT_ID".into(), Some(self.project.id.to_string())),
            ("MOON_PROJECT_ROOT".into(), make_path(&self.project.root)),
            (
                "MOON_PROJECT_SOURCE".into(),
                Some(self.project.source.to_string()),
            ),
            (
                "MOON_PROJECT_SNAPSHOT".into(),
                make_path(
                    &self
                        .app
                        .cache_engine
                        .state
                        .get_project_snapshot_path(&self.project.id),
                ),
            ),
            ("MOON_TASK_ID".into(), Some(task.id.to_string())),
            ("MOON_TASK_HASH".into(), Some(hash.to_string())),
            ("MOON_TARGET".into(), Some(task.target.to_string())),
            (
                "MOON_WORKSPACE_ROOT".into(),
                make_path(&self.app.workspace_root),
            ),
            ("MOON_WORKING_DIR".into(), make_path(&self.app.working_dir)),
            ("PWD".into(), make_path(self.working_dir)),
        ]);

        // Load variables from .env files (reusing parsed vars from TaskHasher when available)
        let dot_env = if let Some(preloaded) = self.env_files {
            Some(preloaded.clone())
        } else if let Some(env_files) = &self.task.options.env_files {
            let env_paths = env_files
                .iter()
                .filter_map(|input| match input {
                    Input::File(file) => Some(
                        file.to_workspace_relative(self.project.source.as_str())
                            .to_path(&self.app.workspace_root),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>();

            trace!(
                task_target = task.target.as_str(),
                env_files = ?env_paths,
                "Loading environment variables from .env files",
            );

            let mut dot_env = DotEnvVars::default();
            let ci = is_ci();

            for env_path in env_paths {
                // The file may not have been committed, so avoid crashing
                if env_path.exists() {
                    // Skip local only env files
                    if ci
                        && env_path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.ends_with(".local"))
                    {
                        trace!(
                            task_target = task.target.as_str(),
                            env_file = ?env_path,
                            "Skipping .env file because we're in CI and it's local only",
                        );

                        continue;
                    }

                    trace!(
                        task_target = task.target.as_str(),
                        env_file = ?env_path,
                        "Loading .env file",
                    );

                    // Overwrite previous values
                    dot_env.extend(
                        DotEnv::default()
                            .with_global_vars(self.env_bag)
                            // Can reference vars from previous dotenv files,
                            // but the current file takes higher precedence
                            .with_previous_vars(&dot_env)
                            // Can reference task vars, but they take higher
                            // precedence than dotenv vars
                            .with_local_vars(&self.task.env)
                            // Can also reference moon vars, which take the
                            // highest precedence
                            .with_local_vars(&moon_env)
                            .load_file(&env_path)?,
                    );
                } else {
                    trace!(
                        task_target = task.target.as_str(),
                        env_file = ?env_path,
                        "Skipping .env file because it doesn't exist",
                    );
                }
            }

            Some(dot_env)
        } else {
            None
        };

        if let Some(dot_env) = dot_env {
            for (key, value) in dot_env {
                // When a task sets an env var to `null`, it only opts out of
                // inheriting the value from the system/shell -- the variable
                // should still be populated from an env file. A `null` registers
                // an "unset" entry on the command (to skip system inheritance),
                // so explicitly allow env file values to apply on top of it.
                let allow_from_env_file =
                    self.task.env.get(&key).is_some_and(|value| value.is_none());

                if allow_from_env_file
                    // Don't override task-level variables (non-null)
                    || (!self.command.contains_env(&key)
                        // Don't override system variables
                        && !self.env_bag.has(&key))
                {
                    self.command.env_opt(key, value);
                }
            }
        }

        // Inherit task dependent variables, which override the task's
        // variables, but follow the same rules for system variables
        if let Some(ActionNode::RunTask(inner)) = &self.node
            && !inner.env.is_empty()
        {
            trace!(
                task_target = self.task.target.as_str(),
                env = ?inner.env,
                "Inheriting env from dependent task"
            );

            for (key, value) in &inner.env {
                self.command
                    .env_with_behavior(key, create_task_env(task, key, value.as_deref()));
            }
        }

        // Moon variables can't be overridden
        self.command.envs_opt(moon_env);

        Ok(())
    }

    #[instrument(skip_all)]
    fn inject_shell(&mut self, force: bool) {
        if force || self.task.options.shell == Some(true) {
            #[cfg(unix)]
            {
                use moon_config::TaskUnixShell;

                self.command.set_shell(match self.task.options.unix_shell {
                    TaskUnixShell::Bash => ShellType::Bash,
                    TaskUnixShell::Elvish => ShellType::Elvish,
                    TaskUnixShell::Fish => ShellType::Fish,
                    TaskUnixShell::Ion => ShellType::Ion,
                    TaskUnixShell::Murex => ShellType::Murex,
                    TaskUnixShell::Nu => ShellType::Nu,
                    TaskUnixShell::Pwsh => ShellType::Pwsh,
                    TaskUnixShell::Sh => ShellType::Sh,
                    TaskUnixShell::Xonsh => ShellType::Xonsh,
                    TaskUnixShell::Zsh => ShellType::Zsh,
                });
            }

            #[cfg(windows)]
            {
                use moon_config::TaskWindowsShell;

                self.command
                    .set_shell(match self.task.options.windows_shell {
                        TaskWindowsShell::Bash => ShellType::Bash,
                        TaskWindowsShell::Elvish => ShellType::Elvish,
                        TaskWindowsShell::Fish => ShellType::Fish,
                        TaskWindowsShell::Murex => ShellType::Murex,
                        TaskWindowsShell::Nu => ShellType::Nu,
                        TaskWindowsShell::Pwsh => ShellType::Pwsh,
                        TaskWindowsShell::PowerShell => ShellType::PowerShell,
                        TaskWindowsShell::Xonsh => ShellType::Xonsh,
                    });
            }
        } else {
            self.command.no_shell();
        }
    }

    fn is_explicit_input_file(&self, abs_file: &Path) -> bool {
        abs_file
            .relative_to(&self.app.workspace_root)
            .ok()
            .and_then(|rel_file| self.task.input_files.get(&rel_file))
            .is_some_and(|params| !params.affected_only)
    }

    #[instrument(skip_all)]
    fn inherit_affected(&mut self, context: &ActionContext) -> miette::Result<()> {
        let Some(affected_options) = &self.task.options.affected_files else {
            return Ok(());
        };

        // Filter to project only files
        let filter_files = |path: &PathBuf| {
            if affected_options.ignore_project_boundary {
                true
            } else {
                path.starts_with(&self.project.root)
            }
        };

        // Only get files when `--affected` is passed
        let mut abs_files = if context.affected.is_some() {
            self.task
                .get_affected_files(&self.app.workspace_root, &context.changed_files)?
                .into_iter()
                .filter(filter_files)
                .collect::<Vec<_>>()
        } else {
            Vec::with_capacity(0)
        };

        // If we have no files, use the task's inputs instead
        if abs_files.is_empty() && affected_options.pass_inputs_when_no_match {
            let vcs = &self.app.vcs;
            let vcs_enabled = vcs.is_enabled();

            abs_files = self
                .task
                .get_input_files(&self.app.workspace_root)?
                .into_iter()
                .filter(filter_files)
                // Globs also match files that are ignored by the VCS, like build
                // artifacts, so don't pass them, unless they're an explicit input
                .filter(|abs_file| {
                    !vcs_enabled
                        || !vcs.is_file_ignored(abs_file)
                        || self.is_explicit_input_file(abs_file)
                })
                .collect::<Vec<_>>();
        }

        abs_files.sort();

        // Filter the list before converting
        if !affected_options.filter.is_empty() {
            let globset = GlobSet::new_cached(&affected_options.filter)?;

            abs_files.retain(|abs_file| globset.matches(abs_file));
        }

        // Convert to relative paths
        let rel_files = abs_files
            .into_iter()
            .filter_map(|abs_file| abs_file.relative_to(self.working_dir).ok())
            .collect::<Vec<_>>();

        // Set an environment variable
        if matches!(
            affected_options.pass,
            TaskOptionAffectedFilesPattern::Env | TaskOptionAffectedFilesPattern::Enabled(true)
        ) {
            self.command.env(
                "MOON_AFFECTED_FILES",
                if rel_files.is_empty() {
                    if affected_options.pass_dot_when_no_results {
                        ".".into()
                    } else {
                        "".into()
                    }
                } else {
                    env::join_paths(
                        rel_files
                            .iter()
                            .map(|file| file.as_str())
                            .collect::<Vec<_>>(),
                    )
                    .into_diagnostic()?
                },
            );
        }

        // Pass an argument
        if matches!(
            affected_options.pass,
            TaskOptionAffectedFilesPattern::Args | TaskOptionAffectedFilesPattern::Enabled(true)
        ) {
            if rel_files.is_empty() {
                if affected_options.pass_dot_when_no_results {
                    self.command.arg_if_missing(".");
                }
            } else {
                let args = rel_files
                    .into_iter()
                    .map(|file| {
                        // Mimic relative from ("./")
                        let arg = if file.as_str().starts_with('.') {
                            file.to_string()
                        } else {
                            format!("./{file}")
                        };

                        // Escape files with special characters
                        if arg.contains(['*', '$', '+', '[', ']']) {
                            format!("\"{arg}\"")
                        } else {
                            arg
                        }
                    })
                    .collect::<Vec<_>>();

                self.command.args(args);
            }
        }

        Ok(())
    }

    fn inherit_config(&mut self) {
        // Terminal colors
        if self
            .app
            .workspace_config
            .pipeline
            .inherit_colors_for_piped_tasks
        {
            self.command.inherit_colors();
        }
    }
}
