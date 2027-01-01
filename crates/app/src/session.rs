use crate::app::{Cli, Commands};
use crate::app_error::AppError;
use crate::commands::daemon::DaemonCommands;
use crate::commands::query::QueryCommands;
use crate::systems::*;
use async_trait::async_trait;
use moon_action_graph::{ActionGraphBuilder, ActionGraphBuilderOptions};
use moon_actions::operations::sync_pkl_schemas;
use moon_api::Launchpad;
use moon_app_context::AppContext;
use moon_cache::{CacheContext, CacheEngine};
use moon_cache_local::{LocalObjectsStorage, LocalStorage};
use moon_cache_remote::{GrpcRemoteStorage, HttpRemoteStorage};
use moon_codegen::CodeGenerator;
use moon_common::{is_ci, is_devbox, is_docker, is_formatted_output, is_test_env};
use moon_config::{
    ExtensionsConfig, InheritedTasksManager, RemoteApi, ToolchainsConfig, WorkspaceConfig,
};
use moon_config_loader::ConfigLoader;
use moon_console::{Console, MoonReporter, create_console_theme};
use moon_daemon::{DaemonClient, DaemonConnector};
use moon_env::MoonEnvironment;
use moon_env_var::GlobalEnvBag;
use moon_extension_plugin::*;
use moon_layout_graph::LayoutGraphBuilder;
use moon_plugin::MoonHostData;
use moon_process::{ProcessSet, SignalListener, wait_for_running_to_shutdown};
use moon_project_graph::ProjectGraph;
use moon_task_graph::TaskGraph;
use moon_toolchain_plugin::*;
use moon_vcs::{BoxedVcs, git::Git};
use moon_workspace::{WorkspaceBuilder, WorkspaceBuilderContext};
use moon_workspace_graph::WorkspaceGraph;
use proto_core::ProtoEnvironment;
use starbase::{AppExitCode, AppResult, AppSession};
use std::env;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio::try_join;
use tracing::debug;
use version_spec::Version;

pub type SessionResult = AppResult<miette::Report>;

#[derive(Clone)]
pub struct MoonSession {
    pub cli: Cli,
    pub cli_version: Version,
    pub exit_code: AppExitCode,

    // Components
    pub config_loader: ConfigLoader,
    pub console: Console,
    pub moon_env: Arc<MoonEnvironment>,
    pub proto_env: Arc<ProtoEnvironment>,

    // Lazy components
    pub(crate) cache_engine: OnceLock<Arc<CacheEngine>>,
    pub(crate) daemon_client: OnceLock<DaemonClient>,
    pub(crate) extension_registry: OnceCell<Arc<ExtensionRegistry>>,
    pub(crate) project_graph: OnceLock<Arc<ProjectGraph>>,
    pub(crate) task_graph: OnceLock<Arc<TaskGraph>>,
    pub(crate) toolchain_registry: OnceCell<Arc<ToolchainRegistry>>,
    pub(crate) vcs_adapter: OnceLock<Arc<BoxedVcs>>,
    pub(crate) workspace_graph: OnceCell<Arc<WorkspaceGraph>>,

    // Configs
    pub extensions_config: Arc<ExtensionsConfig>,
    pub tasks_config: Arc<InheritedTasksManager>,
    pub toolchains_config: Arc<ToolchainsConfig>,
    pub workspace_config: Arc<WorkspaceConfig>,

    // Paths
    pub config_dir: PathBuf,
    pub working_dir: PathBuf,
    pub workspace_root: PathBuf,
}

impl MoonSession {
    pub fn new(cli: Cli, cli_version: String) -> Self {
        debug!("Creating new application session");

        Self {
            exit_code: AppExitCode::default(),
            cache_engine: OnceLock::new(),
            cli_version: Version::parse(&cli_version).unwrap(),
            config_dir: PathBuf::new(),
            config_loader: ConfigLoader::default(),
            console: Console::new(cli.quiet || is_formatted_output()),
            daemon_client: OnceLock::new(),
            extensions_config: Arc::new(ExtensionsConfig::default()),
            extension_registry: OnceCell::new(),
            moon_env: Arc::new(MoonEnvironment::default()),
            project_graph: OnceLock::new(),
            proto_env: Arc::new(ProtoEnvironment::default()),
            task_graph: OnceLock::new(),
            tasks_config: Arc::new(InheritedTasksManager::default()),
            toolchains_config: Arc::new(ToolchainsConfig::default()),
            toolchain_registry: OnceCell::new(),
            working_dir: PathBuf::new(),
            workspace_config: Arc::new(WorkspaceConfig::default()),
            workspace_graph: OnceCell::new(),
            workspace_root: PathBuf::new(),
            vcs_adapter: OnceLock::new(),
            cli,
        }
    }

    pub async fn build_action_graph(&self) -> miette::Result<ActionGraphBuilder> {
        let config = &self.workspace_config.pipeline;

        self.build_action_graph_with_options(ActionGraphBuilderOptions {
            // The actions skip themselves with `pipeline.installDependencies`,
            // `pipeline.syncProjects`, and `pipeline.syncWorkspace`, as a project
            // sync still writes the snapshot that its tasks reference
            install_dependencies: true.into(),
            setup_environment: true.into(),
            setup_toolchains: true.into(),
            sync_projects: true.into(),
            sync_project_dependencies: config.sync_project_dependencies,
            sync_workspace: true,
        })
        .await
    }

    pub async fn build_action_graph_with_options(
        &self,
        options: ActionGraphBuilderOptions,
    ) -> miette::Result<ActionGraphBuilder> {
        let app_context = self.get_app_context().await?;
        let workspace_graph = self.get_workspace_graph().await?;

        Ok(ActionGraphBuilder::new(
            app_context,
            workspace_graph,
            options,
        ))
    }

    pub async fn build_layout_graph(&self) -> miette::Result<LayoutGraphBuilder> {
        let app_context = self.get_app_context().await?;
        let workspace_graph = self.get_workspace_graph().await?;

        Ok(LayoutGraphBuilder::new(app_context, workspace_graph))
    }

    pub fn build_code_generator(&self) -> CodeGenerator<'_> {
        CodeGenerator::new(
            &self.workspace_root,
            &self.workspace_config.codegen,
            Arc::clone(&self.moon_env),
        )
    }

    pub async fn connect_to_daemon(&self) -> miette::Result<Option<DaemonClient>> {
        if !self.is_daemon_allowed() {
            return Ok(None);
        }

        if let Some(client) = self.daemon_client.get() {
            return Ok(Some(client.to_owned()));
        }

        let client = self.get_daemon_connector()?.acquire().await?;

        // Only cache the client if we successfully connected to a daemon.
        // If we failed to connect, we don't want to cache so that we try again.
        if let Some(client) = &client {
            let _ = self.daemon_client.set(client.to_owned());
        }

        Ok(client)
    }

    pub async fn create_workspace_graph_context(&self) -> miette::Result<WorkspaceBuilderContext> {
        Ok(WorkspaceBuilderContext {
            cache_engine: self.get_cache_engine()?,
            config_loader: self.config_loader.clone(),
            enabled_toolchains: self.toolchains_config.get_enabled(),
            extensions_config: Arc::clone(&self.extensions_config),
            extension_registry: self.get_extension_registry().await?,
            inherited_tasks: Arc::clone(&self.tasks_config),
            toolchains_config: Arc::clone(&self.toolchains_config),
            toolchain_registry: self.get_toolchain_registry().await?,
            vcs: Some(self.get_vcs_adapter()?),
            working_dir: self.working_dir.clone(),
            workspace_config: Arc::clone(&self.workspace_config),
            workspace_root: self.workspace_root.clone(),
        })
    }

    pub async fn get_app_context(&self) -> miette::Result<Arc<AppContext>> {
        Ok(Arc::new(AppContext {
            cli_version: self.cli_version.clone(),
            cache_engine: self.get_cache_engine()?,
            config_dir: self.config_dir.clone(),
            config_exts: self.config_loader.extensions.clone(),
            console: self.get_console()?,
            daemon_dir: self.config_dir.join("cache").join("daemon"),
            moon_env: Arc::clone(&self.moon_env),
            otel_enabled: self.cli.otel,
            proto_env: Arc::clone(&self.proto_env),
            extensions_config: Arc::clone(&self.extensions_config),
            extension_registry: self.get_extension_registry().await?,
            toolchains_config: Arc::clone(&self.toolchains_config),
            toolchain_registry: self.get_toolchain_registry().await?,
            vcs: self.get_vcs_adapter()?,
            working_dir: self.working_dir.clone(),
            workspace_config: Arc::clone(&self.workspace_config),
            workspace_root: self.workspace_root.clone(),
        }))
    }

    pub fn get_cache_engine(&self) -> miette::Result<Arc<CacheEngine>> {
        if self.cache_engine.get().is_none() {
            let mut context = CacheContext {
                cache_dir: self.config_dir.join("cache"),
                cache_global_dir: self.moon_env.cache_dir.clone(),
                cache_shared_dir: None,
                cache_config: Arc::new(self.workspace_config.cache.clone()),
                config_dir: self.config_dir.clone(),
                remote_config: Arc::new(self.workspace_config.remote.clone()),
                remote_debug: GlobalEnvBag::instance().should_debug_remote(),
                repository_root: self.get_vcs_adapter()?.get_repository_root()?,
                workspace_root: self.workspace_root.clone(),
            };

            if context.cache_config.shared_worktree_cache {
                let vcs = self.get_vcs_adapter()?;

                if vcs.is_worktree() {
                    let repo_root = vcs.get_repository_root()?;
                    let worktree_root = vcs.get_working_root()?;
                    let common_moon_dir = repo_root.join(&self.config_loader.dir_prefix);

                    if common_moon_dir.exists() && repo_root != worktree_root {
                        context.cache_shared_dir = Some(common_moon_dir.join("cache"));
                    } else {
                        context.cache_shared_dir = Some(self.moon_env.cache_dir.join("shared"));
                    }

                    debug!(
                        dir = ?context.cache_shared_dir,
                        "In a VCS worktree, using a shared cache directory for blobs and manifests",
                    );
                }
            }

            let mut engine = CacheEngine::new(context.clone())?;

            // Always register the local backends: they're the home for task
            // outputs (actions) and hash fingerprints (objects), which every run
            // depends on.
            engine.actions_storage.add_local_backend(LocalStorage::new(
                context.clone(),
                context
                    .cache_shared_dir
                    .as_deref()
                    .unwrap_or(&context.cache_dir),
            )?);

            engine
                .objects_storage
                .add_local_backend(LocalObjectsStorage::new(context.clone())?);

            if context.remote_config.is_enabled() {
                match context.remote_config.api {
                    RemoteApi::Grpc => {
                        engine
                            .actions_storage
                            .add_remote_backend(GrpcRemoteStorage::new(context.clone())?);
                    }
                    RemoteApi::Http => {
                        engine
                            .actions_storage
                            .add_remote_backend(HttpRemoteStorage::new(context.clone())?);
                    }
                };
            }

            let _ = self.cache_engine.set(Arc::new(engine));
        }

        Ok(self.cache_engine.get().map(Arc::clone).unwrap())
    }

    pub fn get_console(&self) -> miette::Result<Console> {
        Ok(self.console.clone())
    }

    pub fn get_daemon_connector(&self) -> miette::Result<DaemonConnector> {
        Ok(DaemonConnector::new(
            self.config_dir.join("cache").join("daemon"),
            self.workspace_root.clone(),
            self.cli_version.to_string(),
        ))
    }

    pub async fn get_extension_registry(&self) -> miette::Result<Arc<ExtensionRegistry>> {
        self.extension_registry
            .get_or_try_init(async || {
                Ok(Arc::new(ExtensionRegistry::new(
                    MoonHostData {
                        moon_env: Arc::clone(&self.moon_env),
                        proto_env: Arc::clone(&self.proto_env),
                        extensions_config: Arc::clone(&self.extensions_config),
                        toolchains_config: Arc::clone(&self.toolchains_config),
                        workspace_config: Arc::clone(&self.workspace_config),
                        workspace_graph: Arc::new(OnceLock::new()),
                    },
                    Arc::clone(&self.extensions_config),
                )?))
            })
            .await
            .map(Arc::clone)
    }

    pub async fn get_project_graph(&self) -> miette::Result<Arc<ProjectGraph>> {
        if self.project_graph.get().is_none() {
            self.get_workspace_graph().await?;
        }

        Ok(self.project_graph.get().map(Arc::clone).unwrap())
    }

    pub async fn get_task_graph(&self) -> miette::Result<Arc<TaskGraph>> {
        if self.task_graph.get().is_none() {
            self.get_workspace_graph().await?;
        }

        Ok(self.task_graph.get().map(Arc::clone).unwrap())
    }

    pub async fn get_toolchain_registry(&self) -> miette::Result<Arc<ToolchainRegistry>> {
        self.toolchain_registry
            .get_or_try_init(async || {
                Ok(Arc::new(ToolchainRegistry::new(
                    MoonHostData {
                        moon_env: Arc::clone(&self.moon_env),
                        proto_env: Arc::clone(&self.proto_env),
                        extensions_config: Arc::clone(&self.extensions_config),
                        toolchains_config: Arc::clone(&self.toolchains_config),
                        workspace_config: Arc::clone(&self.workspace_config),
                        workspace_graph: Arc::new(OnceLock::new()),
                    },
                    Arc::clone(&self.toolchains_config),
                )?))
            })
            .await
            .map(Arc::clone)
    }

    pub fn get_vcs_adapter(&self) -> miette::Result<Arc<BoxedVcs>> {
        if self.vcs_adapter.get().is_none() {
            let config = &self.workspace_config.vcs;

            let git: BoxedVcs = Box::new(Git::load(
                &self.workspace_root,
                &config.default_branch,
                &config.remote_candidates,
            )?);

            let _ = self.vcs_adapter.set(Arc::new(git));
        }

        Ok(self.vcs_adapter.get().map(Arc::clone).unwrap())
    }

    pub async fn get_workspace_graph(&self) -> miette::Result<Arc<WorkspaceGraph>> {
        self.workspace_graph
            .get_or_try_init(async || self.load_workspace_graph().await)
            .await
            .map(Arc::clone)
    }

    pub fn is_daemon_allowed(&self) -> bool {
        self.workspace_config.daemon
            && self.is_pipeline_command()
            && !is_test_env()
            && get_daemon_unsupported_env(is_ci(), is_docker(), is_devbox()).is_none()
    }

    pub fn is_daemon_server_command(&self) -> bool {
        matches!(
            self.cli.command,
            Commands::Daemon {
                command: DaemonCommands::Server
            }
        )
    }

    pub fn is_pipeline_command(&self) -> bool {
        matches!(
            self.cli.command,
            Commands::Ci(_)
                | Commands::Check(_)
                | Commands::Exec(_)
                | Commands::Run(_)
                | Commands::Sync { .. }
        )
    }

    pub fn is_telemetry_enabled(&self) -> bool {
        self.workspace_config.telemetry
    }

    pub fn requires_workspace_configured(&self) -> bool {
        !matches!(
            self.cli.command,
            Commands::Completions(_) | Commands::Init(_) | Commands::Migrate { .. }
        )
    }

    async fn load_workspace_graph(&self) -> miette::Result<Arc<WorkspaceGraph>> {
        let context = self.create_workspace_graph_context().await?;

        let workspace_graph = Arc::new(
            WorkspaceBuilder::new_with_cache(context)
                .await?
                .build()
                .await?,
        );

        // Update the plugin registries with the graph
        let extensions = self.get_extension_registry().await?;
        let _ = extensions
            .host_data
            .workspace_graph
            .set(workspace_graph.clone());

        let toolchains = self.get_toolchain_registry().await?;
        let _ = toolchains
            .host_data
            .workspace_graph
            .set(workspace_graph.clone());

        // Set the internal graphs
        let _ = self.project_graph.set(workspace_graph.projects.clone());
        let _ = self.task_graph.set(workspace_graph.tasks.clone());
        let _ = self.workspace_graph.set(workspace_graph.clone());

        Ok(workspace_graph)
    }
}

#[async_trait]
impl AppSession for MoonSession {
    type Error = miette::Report;

    async fn initialize(&mut self, exit_code: AppExitCode) {
        self.exit_code = exit_code;
    }

    /// Setup initial state for the session. Order is very important!!!
    async fn startup(&mut self) -> AppResult<Self::Error> {
        self.console.set_reporter(MoonReporter::default());
        self.console.set_theme(create_console_theme());

        // Determine paths

        self.working_dir = env::current_dir().map_err(|_| AppError::MissingWorkingDir)?;

        self.workspace_root = if self.requires_workspace_configured() {
            startup::find_workspace_root(&self.working_dir)?
        } else {
            self.working_dir.clone()
        };

        self.config_dir = self.config_loader.locate_dir(&self.workspace_root);

        // Load environments

        self.moon_env = startup::detect_moon_environment(&self.working_dir, &self.workspace_root)?;

        self.proto_env = startup::detect_proto_environment(&self.workspace_root)?;

        // Load configs

        if self.requires_workspace_configured() {
            sync_pkl_schemas(&self.config_dir.join("cache"), false)?;

            let (workspace_config, tasks_config, extensions_config, toolchains_config) = try_join!(
                startup::load_workspace_config(self.config_loader.clone(), &self.workspace_root),
                startup::load_tasks_configs(self.config_loader.clone(), &self.workspace_root),
                startup::load_extensions_config(self.config_loader.clone(), &self.workspace_root),
                startup::load_toolchains_config(
                    self.config_loader.clone(),
                    self.proto_env.clone(),
                    &self.workspace_root,
                ),
            )?;

            self.workspace_config = workspace_config;
            self.extensions_config = extensions_config;
            self.toolchains_config = toolchains_config;
            self.tasks_config = tasks_config;
        }

        startup::register_feature_flags(&self.workspace_config)?;

        // Load singleton components
        ProcessSet::configure_root(Duration::from_millis(
            self.workspace_config.pipeline.kill_process_threshold as u64,
        ));

        // Shut down running processes on OS termination signals
        SignalListener::start();

        if self.requires_workspace_configured() {
            Launchpad::register(self.moon_env.clone())?;
        }

        Ok(None)
    }

    /// Analyze the current state and install/registery necessary functionality.
    async fn analyze(&mut self) -> AppResult<Self::Error> {
        if let Some(constraint) = &self.workspace_config.version_constraint {
            analyze::validate_version_constraint(constraint, &self.cli_version)?;
        }

        let vcs = self.get_vcs_adapter()?;

        analyze::extract_repo_info(&vcs).await?;

        // Preload components
        if self.requires_workspace_configured() {
            let cache_engine = self.get_cache_engine()?;

            // Connect to the storage backends as early as possible, but only for
            // commands that will actually read/write to it. Reads and writes wait
            // for the connection to finish
            let queries_cache = matches!(
                &self.cli.command,
                Commands::Query {
                    command: QueryCommands::Tasks(args)
                } if args.exclude_cached
            );

            if self.is_pipeline_command() || self.is_daemon_server_command() || queries_cache {
                cache_engine.actions_storage.spawn_connect_backends();
            }
        }

        Ok(None)
    }

    // This function runs in an async task (background thread)
    async fn execute(&mut self) -> AppResult<Self::Error> {
        // Check for a new version and log to the console
        if self.is_telemetry_enabled() && self.is_pipeline_command() {
            execute::check_for_new_version(&self, &self.toolchains_config.moon.manifest_url)
                .await?;
        }

        // Start the daemon early, in the background, so it's ready by the time
        // the pipeline needs it. This shares `acquire` with the pipeline's own
        // `connect_to_daemon`, so the two coordinate and at most one spawns —
        // and a spawn failure degrades to `None` instead of failing the run.
        if self.is_daemon_allowed() {
            if let Some(client) = self.get_daemon_connector()?.acquire().await? {
                let _ = self.daemon_client.set(client);
            }
        } else if self.workspace_config.daemon
            && self.is_pipeline_command()
            && let Some(env) = get_daemon_unsupported_env(is_ci(), is_docker(), is_devbox())
        {
            debug!("Daemon is enabled but will not be used, as moon is running in {env}");
        }

        Ok(None)
    }

    async fn shutdown(&mut self) -> AppResult<Self::Error> {
        // Ensure all in-flight storage tasks have finished
        if let Some(engine) = self.cache_engine.get() {
            engine.actions_storage.wait_for_background_tasks().await?;
        }

        // Ensure all child processes have finished
        wait_for_running_to_shutdown().await;

        self.console.close()?;

        Ok(None)
    }
}

impl fmt::Debug for MoonSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliSession")
            .field("cli", &self.cli)
            .field("cli_version", &self.cli_version)
            .field("moon_env", &self.moon_env)
            .field("proto_env", &self.proto_env)
            .field("tasks_config", &self.tasks_config)
            .field("extensions_config", &self.extensions_config)
            .field("toolchains_config", &self.toolchains_config)
            .field("working_dir", &self.working_dir)
            .field("workspace_config", &self.workspace_config)
            .field("workspace_root", &self.workspace_root)
            .finish()
    }
}

/// Return the environment the daemon can't be used in, even when enabled,
/// or `None` if it can be used.
fn get_daemon_unsupported_env(ci: bool, docker: bool, devbox: bool) -> Option<&'static str> {
    // Each CI run starts fresh, so there's nothing for a daemon to reuse.
    // A detached daemon would also outlive the run, and its background work
    // (like archiving outputs) may not finish before the machine is torn down
    if ci {
        return Some("a CI environment");
    }

    // One-off containers (`docker run`, `docker build`, etc) have the same
    // lifecycle problems as CI, but development containers are long-lived
    if docker && !devbox {
        return Some("a Docker container that isn't a development container");
    }

    None
}

#[cfg(test)]
mod test {
    use super::*;

    mod daemon_unsupported_env {
        use super::*;

        #[test]
        fn supported_locally() {
            assert_eq!(get_daemon_unsupported_env(false, false, false), None);
        }

        #[test]
        fn supported_in_devbox() {
            assert_eq!(get_daemon_unsupported_env(false, false, true), None);
        }

        #[test]
        fn supported_in_devbox_docker_container() {
            assert_eq!(get_daemon_unsupported_env(false, true, true), None);
        }

        #[test]
        fn unsupported_in_docker_container() {
            assert!(get_daemon_unsupported_env(false, true, false).is_some());
        }

        #[test]
        fn unsupported_in_ci() {
            assert!(get_daemon_unsupported_env(true, false, false).is_some());
        }

        #[test]
        fn unsupported_in_ci_even_if_devbox_docker_container() {
            assert!(get_daemon_unsupported_env(true, true, true).is_some());
        }
    }
}
