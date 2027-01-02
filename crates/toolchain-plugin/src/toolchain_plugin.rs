use async_trait::async_trait;
use moon_common::Id;
use moon_config::is_glob_like;
use moon_config::schematic::Schema;
use moon_config::schematic::schema::indexmap::IndexSet;
use moon_env_var::GlobalEnvBag;
use moon_pdk_api::*;
use moon_plugin::{Plugin, PluginContainer, PluginError, PluginRegistration, PluginType};
use moon_toolchain::{DependenciesWorkspace, DependenciesWorkspaceRole};
use proto_core::flow::detect::Detector;
use proto_core::flow::install::InstallOptions;
use proto_core::flow::link::Linker;
use proto_core::flow::locate::{Locator, LocatorResponse};
use proto_core::flow::manage::Manager;
use proto_core::flow::resolve::Resolver;
use proto_core::reporter::ProtoConsole;
use proto_core::utils::log::LogWriter;
use proto_core::warpgate::api::{RealPath, convert_to_real_path, convert_to_virtual_path};
use proto_core::{
    PluginLocator, PluginType as ProtoPluginType, Tool, ToolContext, ToolSpec,
    UnresolvedVersionSpec, VersionSpec, locate_plugin,
};
use proto_pdk_api::{ActivateEnvironmentInput, ActivateEnvironmentOutput, InstallStrategy};
use serde::Serialize;
use serde::de::DeserializeOwned;
use starbase_utils::glob::{self, GlobSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::RwLock;
use tracing::instrument;

pub type ToolchainMetadata = RegisterToolchainOutput;

/// Normalize the members of a dependencies workspace into globs that moon can
/// compile. Members are globs in the ecosystem's own syntax, like the
/// `workspaces` of a `package.json`, where characters like `(`, `)`, or `$` are
/// literal, but are glob syntax to moon. So a member without glob syntax (`*`,
/// `?`, `[`, or `{`) is a literal path, and is escaped, like
/// `apps/my app \(1\)`. A member that still doesn't compile is an error, which
/// names the toolchain and the member.
pub fn normalize_member_globs(
    toolchain_id: &Id,
    members: Vec<String>,
) -> miette::Result<Vec<String>> {
    members
        .into_iter()
        .map(|member| {
            let (negation, path) = match member.strip_prefix('!') {
                Some(path) => ("!", path),
                None => ("", member.as_str()),
            };

            let member = if path.contains(['*', '?', '[', '{']) {
                member
            } else {
                format!("{negation}{}", glob::escape(path))
            };

            if let Err(error) = glob::create_glob(member.trim_start_matches('!')) {
                return Err(miette::miette!(
                    code = "toolchain::invalid_workspace_member",
                    "The {toolchain_id} toolchain's dependencies workspace has a member that isn't a valid glob, {member}: {error}"
                ));
            }

            Ok(member)
        })
        .collect()
}

/// Directories that a toolchain adds to a command's `PATH`.
#[derive(Debug, Default)]
pub struct CommandPaths {
    /// Directories of the tool's own executables.
    pub exes: IndexSet<PathBuf>,

    /// Directories of globally installed packages, which have a lower
    /// precedence, as one may contain another version of a tool, like
    /// `~/.bun/bin` when Bun was installed with its own script.
    pub globals: IndexSet<PathBuf>,
}

pub struct ToolchainPlugin {
    pub id: Id,
    /// Locator of the WASM plugin, or none for built-in toolchains, like system.
    pub locator: Option<PluginLocator>,
    pub metadata: ToolchainMetadata,

    /// The WASM plugin, or none for built-in toolchains, which implement no APIs.
    plugin: Option<Arc<PluginContainer>>,
    tool: Option<RwLock<Tool>>,
    setup: AtomicBool,
    virtual_paths: Vec<(PathBuf, PathBuf)>,

    globals_cache: scc::HashMap<UnresolvedVersionSpec, Option<PathBuf>>,
    locations_cache: scc::HashMap<UnresolvedVersionSpec, (ToolSpec, LocatorResponse)>,
    resolved_versions_cache: scc::HashMap<UnresolvedVersionSpec, VersionSpec>,
}

#[async_trait]
impl Plugin for ToolchainPlugin {
    async fn new(registration: PluginRegistration) -> miette::Result<Self> {
        let plugin = Arc::new(registration.container);
        let virtual_paths = plugin.virtual_paths.clone();

        let metadata: RegisterToolchainOutput = plugin
            .cache_func_with(
                "register_toolchain",
                RegisterToolchainInput {
                    id: registration.id.clone(),
                    toolchain_config: registration.config,
                },
            )
            .await?;

        Ok(Self {
            // Only create the proto tool instance if we know that
            // the WASM file has support for it!
            tool: if plugin.has_func("register_tool").await {
                Some(RwLock::new(
                    Tool::new(
                        ToolContext::new(registration.id_stable),
                        Arc::clone(&registration.proto_env),
                        Arc::clone(&plugin),
                    )
                    .await?,
                ))
            } else {
                None
            },
            id: registration.id,
            locator: Some(registration.locator),
            globals_cache: scc::HashMap::new(),
            locations_cache: scc::HashMap::new(),
            resolved_versions_cache: scc::HashMap::new(),
            setup: AtomicBool::new(false),
            metadata,
            plugin: Some(plugin),
            virtual_paths,
        })
    }

    fn get_id(&self) -> &Id {
        &self.id
    }

    fn get_type(&self) -> PluginType {
        PluginType::Toolchain
    }

    async fn has_func(&self, name: &str) -> bool {
        ToolchainPlugin::has_func(self, name).await
    }
}

impl ToolchainPlugin {
    /// Create the built-in system toolchain, the fallback for tasks that
    /// run system binaries. It implements no APIs, so it isn't backed by
    /// a WASM plugin, and is registered when the registry is created.
    pub fn new_system(virtual_paths: Vec<(PathBuf, PathBuf)>) -> Self {
        Self {
            id: Id::raw("system"),
            locator: None,
            metadata: ToolchainMetadata {
                name: "System".into(),
                description: Some("A bare-bones toolchain for native system commands.".into()),
                plugin_version: GlobalEnvBag::instance()
                    .get("MOON_VERSION")
                    .unwrap_or_default(),
                ..Default::default()
            },
            plugin: None,
            tool: None,
            setup: AtomicBool::new(false),
            virtual_paths,
            globals_cache: scc::HashMap::new(),
            locations_cache: scc::HashMap::new(),
            resolved_versions_cache: scc::HashMap::new(),
        }
    }

    /// Return true if the WASM plugin implements the function. Built-in
    /// toolchains have no WASM plugin, so implement no functions.
    pub async fn has_func(&self, name: &str) -> bool {
        match &self.plugin {
            Some(plugin) => plugin.has_func(name).await,
            None => false,
        }
    }

    /// Convert the provided virtual guest path to an absolute host path.
    pub fn to_real_path(&self, path: impl AsRef<Path>) -> RealPath {
        convert_to_real_path(&path, &self.virtual_paths)
            .unwrap_or_else(|| RealPath::new(path.as_ref().as_os_str()))
    }

    /// Convert the provided absolute host path to a virtual guest path.
    pub fn to_virtual_path(&self, path: impl AsRef<Path>) -> VirtualPath {
        convert_to_virtual_path(&path, &self.virtual_paths)
            .unwrap_or_else(|| VirtualPath::new(path.as_ref().as_os_str()))
    }

    fn convert_to_absolute_real_path(&self, file: &mut PathBuf) {
        *file = self.to_real_path(&file).to_path_buf();
    }

    fn convert_output_files(&self, files: &mut [PathBuf]) {
        for file in files {
            self.convert_to_absolute_real_path(file);
        }
    }

    fn convert_virtual_files(&self, files: &mut [VirtualPath]) {
        for file in files {
            self.convert_to_absolute_real_path(file);
        }
    }

    // Built-in toolchains have no WASM plugin, and implement no APIs, so callers
    // must check that a function exists (with `has_func`) before calling it.

    fn get_plugin(&self, func: &str) -> miette::Result<&PluginContainer> {
        self.plugin.as_deref().ok_or_else(|| {
            PluginError::MissingFunc {
                id: self.id.to_string(),
                ty: PluginType::Toolchain,
                func: func.into(),
            }
            .into()
        })
    }

    async fn cache_func<O>(&self, func: &str) -> miette::Result<O>
    where
        O: fmt::Debug + DeserializeOwned,
    {
        Ok(self.get_plugin(func)?.cache_func(func).await?)
    }

    async fn cache_func_with<I, O>(&self, func: &str, input: I) -> miette::Result<O>
    where
        I: fmt::Debug + Serialize,
        O: fmt::Debug + DeserializeOwned,
    {
        Ok(self.get_plugin(func)?.cache_func_with(func, input).await?)
    }

    async fn call_func_with<I, O>(&self, func: &str, input: I) -> miette::Result<O>
    where
        I: fmt::Debug + Serialize,
        O: fmt::Debug + DeserializeOwned,
    {
        Ok(self.get_plugin(func)?.call_func_with(func, input).await?)
    }

    async fn call_func_without_output<I>(&self, func: &str, input: I) -> miette::Result<()>
    where
        I: fmt::Debug + Serialize,
    {
        Ok(self
            .get_plugin(func)?
            .call_func_without_output(func, input)
            .await?)
    }

    fn handle_exec_command(&self, command: &mut ExecCommand) {
        if let Some(cwd) = &mut command.command.cwd {
            self.convert_to_absolute_real_path(cwd);
        }

        self.convert_output_files(&mut command.command.paths);

        for input in &mut command.inputs {
            if let Some(path) = input.get_virtual_path() {
                input.set_virtual_path(VirtualPath::new(self.to_real_path(path)));
            }
        }
    }

    // These caches are read for every task that runs, so read them with a shared
    // lock first. Locating is not held under a map lock, as it awaits, so concurrent
    // misses may locate more than once, which is harmless as the result is the same.

    async fn cache_globals_dir(&self) -> miette::Result<Option<PathBuf>> {
        if let Some(tool) = &self.tool {
            let version = UnresolvedVersionSpec::default();

            if let Some(locations) = self
                .globals_cache
                .read_async(&version, |_, locations| locations.to_owned())
                .await
            {
                return Ok(locations);
            }

            let tool = tool.read().await;
            let spec = ToolSpec::default();
            let locations = Locator::new(&tool, &spec).locate_globals_dir().await?;

            let _ = self
                .globals_cache
                .insert_async(version, locations.clone())
                .await;

            return Ok(locations);
        }

        Ok(None)
    }

    async fn cache_locations(
        &self,
        version: &UnresolvedVersionSpec,
    ) -> miette::Result<Option<(ToolSpec, LocatorResponse)>> {
        if let Some(tool) = &self.tool {
            if let Some(cached) = self
                .locations_cache
                .read_async(version, |_, cached| cached.to_owned())
                .await
            {
                return Ok(Some(cached));
            }

            let tool = tool.read().await;
            let mut spec = ToolSpec::new(version.to_owned());

            Resolver::resolve(&tool, &mut spec, false).await?;

            let locations = Locator::locate(&tool, &spec).await?;

            let _ = self
                .locations_cache
                .insert_async(version.to_owned(), (spec.clone(), locations.clone()))
                .await;

            return Ok(Some((spec, locations)));
        }

        Ok(None)
    }

    pub fn in_dependencies_workspace(
        &self,
        workspace: &DependenciesWorkspace,
        path: &Path,
    ) -> miette::Result<Option<DependenciesWorkspaceRole>> {
        Ok(
            // Root always in the workspace
            if path == workspace.root {
                if workspace.members.is_some() {
                    Some(DependenciesWorkspaceRole::WorkspaceRoot)
                } else {
                    Some(DependenciesWorkspaceRole::PackageRoot)
                }
            }
            // Match against the provided member globs
            else if let Some(members) = &workspace.members {
                GlobSet::new_cached(members)?
                    .matches(path.trim_prefix(&workspace.root))
                    .then_some(DependenciesWorkspaceRole::WorkspaceMember)
            }
            // No members means there's no workspace at all, only the root
            // package, and the path is not it
            else {
                None
            },
        )
    }

    /// Returns true if this toolchain has been setup (installed/located) during
    /// the current process. Toolchains that were never setup have no executables
    /// on disk, so locating them would fail.
    pub fn is_setup(&self) -> bool {
        self.setup.load(Ordering::Acquire)
    }

    // Detection
    pub async fn supports_tier_1(&self) -> bool {
        self.has_func("register_toolchain").await || self.has_func("detect_version_files").await
    }

    // Install dependencies
    pub async fn supports_tier_2(&self) -> bool {
        self.has_func("locate_dependencies_root").await
    }

    // Setup toolchain
    pub async fn supports_tier_3(&self) -> bool {
        self.has_func("setup_toolchain").await
            || self.tool.is_some()
                && (self.has_func("download_prebuilt").await
                    || self.has_func("native_install").await
                    || self.has_func("build_instructions").await)
    }

    #[instrument(skip(self))]
    pub async fn get_command_paths(
        &self,
        version: Option<UnresolvedVersionSpec>,
    ) -> miette::Result<CommandPaths> {
        let mut paths = CommandPaths::default();

        // Toolchains that are merely declared in the workspace
        // (and were never installed) have no executables on disk,
        // and attempting to locate them would fail
        if let Some(version) = &version
            && self.is_setup()
            && let Some((_, locations)) = self.cache_locations(version).await?
        {
            // Some tools (like backends) have no primary executable
            if locations.use_exe_file_dir
                && let Some(dir) = locations.exe_file.as_deref().and_then(Path::parent)
            {
                paths.exes.insert(dir.to_path_buf());
            }

            paths.exes.extend(locations.exes_dirs);
            paths.globals.extend(locations.globals_dirs);
        }

        Ok(paths)
    }

    pub async fn get_resolved_version(
        &self,
        version: &UnresolvedVersionSpec,
    ) -> Option<VersionSpec> {
        self.resolved_versions_cache
            .read_async(version, |_, resolved| resolved.to_owned())
            .await
    }

    /// Resolve a version requirement and remember the result, without installing
    /// the toolchain. Task hashing uses the resolved version, so a query that
    /// hashes tasks must resolve the same way a run does during setup.
    pub async fn resolve_version(
        &self,
        version: &UnresolvedVersionSpec,
    ) -> miette::Result<Option<VersionSpec>> {
        if let Some(resolved) = self.get_resolved_version(version).await {
            return Ok(Some(resolved));
        }

        let Some(tool) = &self.tool else {
            return Ok(None);
        };

        let tool = tool.read().await;
        let mut spec = ToolSpec::new(version.to_owned());
        let resolved = Resolver::resolve(&tool, &mut spec, false).await?;

        self.resolved_versions_cache
            .upsert_async(version.to_owned(), resolved.clone())
            .await;

        Ok(Some(resolved))
    }

    #[instrument(skip(self))]
    pub async fn activate_environment(
        &self,
        version: Option<UnresolvedVersionSpec>,
    ) -> miette::Result<ActivateEnvironmentOutput> {
        let mut output = ActivateEnvironmentOutput::default();

        // Like command paths, the environment can only be activated
        // for toolchains that have been setup, as the tool directory
        // (and its executables) won't exist on disk otherwise
        if let Some(version) = &version
            && let Some(tool) = &self.tool
            && self.is_setup()
            && self.has_func("activate_environment").await
            && let Some((spec, locations)) = self.cache_locations(version).await?
        {
            let input = {
                let tool = tool.read().await;

                ActivateEnvironmentInput {
                    context: tool.create_plugin_context(&spec),
                    globals_dir: locations
                        .globals_dir
                        .as_ref()
                        .map(|dir| tool.to_virtual_path(dir)),
                }
            };

            output = self.cache_func_with("activate_environment", input).await?;

            self.convert_output_files(&mut output.paths);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn define_toolchain_config(&self) -> miette::Result<Option<Schema>> {
        if self.has_func("define_toolchain_config").await {
            let output: DefineToolchainConfigOutput =
                self.cache_func("define_toolchain_config").await?;

            return Ok(Some(output.schema));
        }

        Ok(None)
    }

    #[instrument(skip(self))]
    pub async fn define_docker_metadata(
        &self,
        input: DefineDockerMetadataInput,
    ) -> miette::Result<DefineDockerMetadataOutput> {
        let mut output = DefineDockerMetadataOutput::default();

        if self.has_func("define_docker_metadata").await {
            output = self
                .cache_func_with("define_docker_metadata", input)
                .await?
        };

        // Include toolchain metadata in docker
        let mut add_globs = |globs: &[String]| {
            for glob in globs {
                if !output.scaffold_globs.iter().any(|g| g == glob) {
                    output.scaffold_globs.push(glob.to_owned());
                }
            }
        };

        add_globs(&self.metadata.config_file_globs);
        add_globs(&self.metadata.lock_file_names);
        add_globs(&self.metadata.manifest_file_names);

        if let Some(name) = &self.metadata.vendor_dir_name {
            add_globs(&[format!("!{name}/**/*"), format!("!**/{name}/**/*")]);
        }

        Ok(output)
    }

    // Private as it needs to go through the registry!
    #[instrument(skip(self))]
    pub(crate) async fn define_requirements(
        &self,
        input: DefineRequirementsInput,
    ) -> miette::Result<DefineRequirementsOutput> {
        let mut output = DefineRequirementsOutput::default();

        if self.has_func("define_requirements").await {
            output = self.cache_func_with("define_requirements", input).await?;
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub fn detect_project_usage(&self, dir: &Path) -> miette::Result<bool> {
        // Do simple checks first to avoid glob overhead
        for file in &self.metadata.manifest_file_names {
            if dir.join(file).exists() {
                return Ok(true);
            }
        }

        for file in &self.metadata.lock_file_names {
            if dir.join(file).exists() {
                return Ok(true);
            }
        }

        if self.metadata.config_file_globs.is_empty() {
            return Ok(false);
        }

        // Before we glob, extract non-globs from the list
        let mut globs = vec![];

        for glob in &self.metadata.config_file_globs {
            if is_glob_like(glob) {
                globs.push(glob);
            } else if dir.join(glob).exists() {
                return Ok(true);
            }
        }

        // Oh no, heavy lookup...
        let results = glob::walk_fast(dir, globs)?;

        Ok(!results.is_empty())
    }

    #[instrument(skip(self))]
    pub fn detect_task_usage(&self, command: &String) -> miette::Result<bool> {
        // Match a relative path, like `bin/rails` or `./bin/rspec`, by its
        // file name, while an absolute path is never a toolchain's executable
        let name = if command.contains(['/', '\\']) {
            if command.starts_with(['/', '\\']) || Path::new(command).is_absolute() {
                return Ok(false);
            }

            command.rsplit(['/', '\\']).next().unwrap_or_default()
        } else {
            command.as_str()
        };

        let is_exe_name = |name: &str| self.metadata.exe_names.iter().any(|exe| exe == name);

        if is_exe_name(name) {
            return Ok(true);
        }

        // Support proto's versioned binaries, like `node-20.1` or `python-3`,
        // splitting on the last hyphen, as executable names may contain them
        if let Some((name, version)) = name.rsplit_once('-')
            && version.starts_with(|ch: char| ch.is_ascii_digit())
            && version.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
            && is_exe_name(name)
        {
            return Ok(true);
        }

        Ok(false)
    }

    #[instrument(skip(self))]
    pub async fn detect_version(
        &self,
        dir: &Path,
    ) -> miette::Result<Option<UnresolvedVersionSpec>> {
        let Some(tool) = &self.tool else {
            return Ok(None);
        };

        if self.has_func("detect_version_files").await {
            let tool = tool.read().await;

            if let Some((version, _)) = Detector::new(&tool).detect_version_from(dir).await? {
                return Ok(Some(version));
            }
        }

        Ok(None)
    }

    #[instrument(skip(self))]
    pub async fn extend_command(
        &self,
        mut input: ExtendCommandInput,
    ) -> miette::Result<ExtendCommandOutput> {
        input.globals_dir = self
            .cache_globals_dir()
            .await?
            .map(|dir| self.to_virtual_path(dir));

        let mut output = ExtendCommandOutput::default();

        if self.has_func("extend_command").await {
            output = self.cache_func_with("extend_command", input).await?;

            self.convert_output_files(&mut output.paths);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn extend_project_graph(
        &self,
        input: ExtendProjectGraphInput,
    ) -> miette::Result<ExtendProjectGraphOutput> {
        let mut output = ExtendProjectGraphOutput::default();

        if self.has_func("extend_project_graph").await {
            output = self.cache_func_with("extend_project_graph", input).await?;

            self.convert_virtual_files(&mut output.input_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn extend_task_command(
        &self,
        mut input: ExtendTaskCommandInput,
    ) -> miette::Result<ExtendCommandOutput> {
        input.globals_dir = self
            .cache_globals_dir()
            .await?
            .map(|dir| self.to_virtual_path(dir));

        let mut output = ExtendCommandOutput::default();

        if self.has_func("extend_task_command").await {
            output = self.cache_func_with("extend_task_command", input).await?;

            self.convert_output_files(&mut output.paths);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn extend_task_script(
        &self,
        mut input: ExtendTaskScriptInput,
    ) -> miette::Result<ExtendTaskScriptOutput> {
        input.globals_dir = self
            .cache_globals_dir()
            .await?
            .map(|dir| self.to_virtual_path(dir));

        let mut output = ExtendTaskScriptOutput::default();

        if self.has_func("extend_task_script").await {
            output = self.cache_func_with("extend_task_script", input).await?;

            self.convert_output_files(&mut output.paths);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn hash_task_contents(
        &self,
        input: HashTaskContentsInput,
    ) -> miette::Result<HashTaskContentsOutput> {
        let mut output = HashTaskContentsOutput::default();

        if self.has_func("hash_task_contents").await {
            output = self.cache_func_with("hash_task_contents", input).await?;
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn initialize_toolchain(
        &self,
        input: InitializeToolchainInput,
    ) -> miette::Result<InitializeToolchainOutput> {
        // Function exists check happens in the CLI!
        let output: InitializeToolchainOutput =
            self.cache_func_with("initialize_toolchain", input).await?;

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn install_dependencies(
        &self,
        input: InstallDependenciesInput,
    ) -> miette::Result<InstallDependenciesOutput> {
        let mut output = InstallDependenciesOutput::default();

        if self.has_func("install_dependencies").await {
            output = self.call_func_with("install_dependencies", input).await?;

            if let Some(command) = &mut output.install_command {
                self.handle_exec_command(command);
            }

            if let Some(command) = &mut output.dedupe_command {
                self.handle_exec_command(command);
            }
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn is_installed_in_proto(
        &self,
        spec: Option<&UnresolvedVersionSpec>,
    ) -> miette::Result<bool> {
        if let (Some(tool), Some(spec)) = (&self.tool, spec) {
            let tool = tool.read().await;
            let mut spec = ToolSpec::new(spec.to_owned());

            Resolver::resolve(&tool, &mut spec, false).await?;

            return Ok(tool.is_installed(&spec));
        }

        Ok(false)
    }

    #[instrument(skip(self))]
    pub async fn locate_dependencies_root(
        &self,
        input: LocateDependenciesRootInput,
    ) -> miette::Result<Option<DependenciesWorkspace>> {
        if self.has_func("locate_dependencies_root").await {
            let output: LocateDependenciesRootOutput = self
                .cache_func_with("locate_dependencies_root", input)
                .await?;

            return self.to_dependencies_workspace(output);
        }

        Ok(None)
    }

    /// Locate the dependencies root of each starting directory, which share
    /// the same config, in the same order. Calls `locate_dependencies_roots`
    /// once if the plugin supports it, otherwise `locate_dependencies_root`
    /// for each directory.
    #[instrument(skip(self, input), fields(count = input.starting_dirs.len()))]
    pub async fn locate_dependencies_roots(
        &self,
        input: LocateDependenciesRootsInput,
    ) -> miette::Result<Vec<Option<DependenciesWorkspace>>> {
        if !self.has_func("locate_dependencies_roots").await {
            let LocateDependenciesRootsInput {
                context,
                starting_dirs,
                toolchain_config,
            } = input;

            return futures::future::try_join_all(starting_dirs.into_iter().map(|starting_dir| {
                self.locate_dependencies_root(LocateDependenciesRootInput {
                    context: context.clone(),
                    starting_dir,
                    toolchain_config: toolchain_config.clone(),
                })
            }))
            .await;
        }

        let expected = input.starting_dirs.len();
        let output: LocateDependenciesRootsOutput = self
            .cache_func_with("locate_dependencies_roots", input)
            .await?;

        if output.roots.len() != expected {
            return Err(PluginError::MismatchedOutputs {
                id: self.id.to_string(),
                ty: PluginType::Toolchain,
                func: "locate_dependencies_roots".into(),
                expected,
                actual: output.roots.len(),
            }
            .into());
        }

        output
            .roots
            .into_iter()
            .map(|output| self.to_dependencies_workspace(output))
            .collect()
    }

    fn to_dependencies_workspace(
        &self,
        output: LocateDependenciesRootOutput,
    ) -> miette::Result<Option<DependenciesWorkspace>> {
        let Some(root) = output.root else {
            return Ok(None);
        };

        Ok(Some(DependenciesWorkspace {
            id: self.id.clone(),
            root: self.to_real_path(&root).to_path_buf(),
            metadata: self.metadata.clone(),
            members: output
                .members
                .map(|members| normalize_member_globs(&self.id, members))
                .transpose()?,
            project_role: None,
        }))
    }

    #[instrument(skip(self))]
    pub async fn parse_lock(&self, input: ParseLockInput) -> miette::Result<ParseLockOutput> {
        let mut output = ParseLockOutput::default();

        if self.has_func("parse_lock").await {
            output = self.cache_func_with("parse_lock", input).await?;
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn parse_manifest(
        &self,
        input: ParseManifestInput,
    ) -> miette::Result<ParseManifestOutput> {
        let mut output = ParseManifestOutput::default();

        if self.has_func("parse_manifest").await {
            output = self.cache_func_with("parse_manifest", input).await?;
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn prune_docker(&self, input: PruneDockerInput) -> miette::Result<PruneDockerOutput> {
        let mut output = PruneDockerOutput::default();

        if self.has_func("prune_docker").await {
            output = self.call_func_with("prune_docker", input).await?;

            self.convert_virtual_files(&mut output.changed_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn scaffold_docker(
        &self,
        input: ScaffoldDockerInput,
    ) -> miette::Result<ScaffoldDockerOutput> {
        let mut output = ScaffoldDockerOutput::default();

        if self.has_func("scaffold_docker").await {
            output = self.call_func_with("scaffold_docker", input).await?;

            self.convert_virtual_files(&mut output.copied_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn setup_environment(
        &self,
        mut input: SetupEnvironmentInput,
    ) -> miette::Result<SetupEnvironmentOutput> {
        input.globals_dir = self
            .cache_globals_dir()
            .await?
            .map(|dir| self.to_virtual_path(dir));

        // Function exists check happens in the action!
        let mut output: SetupEnvironmentOutput =
            self.cache_func_with("setup_environment", input).await?;

        self.convert_virtual_files(&mut output.changed_files);

        for command in &mut output.commands {
            self.handle_exec_command(command);
        }

        Ok(output)
    }

    #[instrument(skip(self, console, on_setup))]
    pub async fn setup_toolchain(
        &self,
        mut input: SetupToolchainInput,
        console: Option<ProtoConsole>,
        on_setup: impl FnOnce() -> miette::Result<()>,
    ) -> miette::Result<SetupToolchainOutput> {
        let mut output = SetupToolchainOutput::default();

        if let Some(tool) = &self.tool {
            let mut tool = tool.write().await;

            // Only install if a version has been configured
            if let Some(version) = &input.configured_version {
                let mut spec = ToolSpec::new(version.to_owned());

                // Resolve the version first so that it is available
                input.version = Some(Resolver::resolve(&tool, &mut spec, false).await?);

                // Only setup if not already been
                if !tool.is_installed(&spec) {
                    on_setup()?;

                    // Honor the tool's declared install strategy (e.g. Ruby
                    // builds from source); otherwise proto defaults to a
                    // prebuilt download and errors for source-only tools.
                    let strategy = tool.metadata.default_install_strategy;

                    // Only the build-from-source path routes through proto's
                    // Builder, which requires a console + log writer. Prebuilt
                    // installs don't, so leave them `None` to avoid the
                    // allocation and any change to prebuilt logging behavior.
                    let building = matches!(strategy, InstallStrategy::BuildFromSource);
                    let mut manager = Manager::new(&mut tool);

                    manager
                        .install(
                            &mut spec,
                            InstallOptions {
                                skip_prompts: true,
                                skip_ui: true,
                                strategy,
                                console: building.then_some(console).flatten(),
                                log_writer: building.then(LogWriter::default),
                                ..Default::default()
                            },
                        )
                        .await?;

                    // We must sync the manifest for tool's not managed by
                    // proto, like Rust (via rustup)
                    manager.sync_manifest().await?;
                } else {
                    // Ensure bins/shims exist when tool directory was restored from cache (#2735)
                    Linker::link(&tool, &spec, false).await?;
                }

                if let Some(resolved_version) = &spec.version {
                    // Track used at so that proto's auto-clean doesn't remove it
                    tool.inventory
                        .create_product(resolved_version)
                        .track_used_at()?;

                    // Remember what the version resolved to, as tasks run with it
                    self.resolved_versions_cache
                        .upsert_async(version.to_owned(), resolved_version.to_owned())
                        .await;
                }

                self.setup.store(true, Ordering::Relaxed);
            }

            // Pre-load the tool plugin so that task executions
            // avoid network race conditions and collisions
            if let Ok(loader) = tool.proto.get_plugin_loader() {
                let locator = match tool.locator.clone() {
                    Some(loc) => Some(loc),
                    None => locate_plugin(&tool.context, &tool.proto, ProtoPluginType::Tool)
                        .await
                        .ok(),
                };

                if let Some(locator) = &locator {
                    let _ = loader.load_plugin(&tool.context.id, &locator).await;
                }
            }
        }

        // This should always run, regardless of the install outcome
        if self.has_func("setup_toolchain").await {
            let mut post_output: SetupToolchainOutput =
                self.call_func_with("setup_toolchain", input).await?;

            self.convert_virtual_files(&mut post_output.changed_files);

            output.operations.extend(post_output.operations);
            output.changed_files.extend(post_output.changed_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn sync_project(&self, input: SyncProjectInput) -> miette::Result<SyncOutput> {
        let mut output = SyncOutput::default();

        if self.has_func("sync_project").await {
            output = self.call_func_with("sync_project", input).await?;

            self.convert_virtual_files(&mut output.changed_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn sync_workspace(&self, input: SyncWorkspaceInput) -> miette::Result<SyncOutput> {
        let mut output = SyncOutput::default();

        if self.has_func("sync_workspace").await {
            output = self.call_func_with("sync_workspace", input).await?;

            self.convert_virtual_files(&mut output.changed_files);
        }

        Ok(output)
    }

    #[instrument(skip(self))]
    pub async fn teardown_toolchain(
        &self,
        mut input: TeardownToolchainInput,
    ) -> miette::Result<()> {
        if let (Some(version), Some(tool)) = (&input.configured_version, &self.tool) {
            let mut tool = tool.write().await;
            let mut spec = ToolSpec::new(version.to_owned());

            input.version = Some(Resolver::resolve(&tool, &mut spec, false).await?);

            Manager::new(&mut tool).uninstall(&mut spec).await?;
        }

        if self.has_func("teardown_toolchain").await {
            self.call_func_without_output("teardown_toolchain", input)
                .await?;
        }

        Ok(())
    }
}

impl fmt::Debug for ToolchainPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolchainPlugin")
            .field("id", &self.id)
            .field("locator", &self.locator)
            .field("metadata", &self.metadata)
            .finish()
    }
}
