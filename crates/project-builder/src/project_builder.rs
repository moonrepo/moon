use indexmap::IndexSet;
use moon_common::{Id, IdExt, color, path::WorkspaceRelativePath};
use moon_config::{
    DependencySource, EnvMap, InheritFor, InheritedTasks, InheritedTasksManager, Input,
    LanguageType, MergeStrategy, ProjectConfig, ProjectDependencyConfig, ProjectDependsOn,
    TaskConfig, ToolchainsConfig, merge,
};
use moon_config_loader::ConfigLoader;
use moon_file_group::FileGroup;
use moon_project::{Project, ProjectAlias};
use moon_task::Task;
use moon_task_builder::{
    CommandLineCache, TasksBuilder, TasksBuilderContext, create_project_dep_from_task_dep,
};
use moon_toolchain::filter_and_resolve_toolchain_ids;
use moon_toolchain_plugin::{ToolchainRegistry, api::DefineRequirementsInput};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::{debug, instrument, trace};

pub struct ProjectBuilderContext<'app> {
    pub command_line_cache: Arc<CommandLineCache>,
    pub config_loader: &'app ConfigLoader,
    pub enabled_toolchains: &'app [Id],
    pub monorepo: bool,
    pub root_project_id: Option<&'app Id>,
    pub toolchains_config: &'app ToolchainsConfig,
    pub toolchain_registry: Arc<ToolchainRegistry>,
    pub workspace_root: &'app Path,
}

pub struct ProjectBuilder<'app> {
    context: ProjectBuilderContext<'app>,

    // Configs to derive information from
    global_configs: Option<Arc<InheritedTasks>>,
    local_config: Option<ProjectConfig>,

    // Values to be continually built
    id: &'app Id,
    source: &'app WorkspaceRelativePath,
    aliases: Vec<ProjectAlias>,
    root: PathBuf,

    pub language: LanguageType,

    // Toolchains that will be used as the fallback for tasks.
    // These are filtered based on enabled.
    pub toolchains: Vec<Id>,

    // Toolchains that will be used for task/config inheritance.
    // These are *not* filtered based on enabled.
    pub toolchains_inheritance: Vec<Id>,

    // Inherited from the workspace-level enabled list,
    // but then also filtered further based on the project config
    enabled_toolchains: Vec<Id>,
}

impl<'app> ProjectBuilder<'app> {
    pub fn new(
        id: &'app Id,
        source: &'app WorkspaceRelativePath,
        context: ProjectBuilderContext<'app>,
    ) -> miette::Result<Self> {
        debug!(
            project_id = id.as_str(),
            source = source.as_str(),
            "Building project {} from source",
            color::id(id)
        );

        Ok(ProjectBuilder {
            root: source.to_logical_path(context.workspace_root),
            enabled_toolchains: context.enabled_toolchains.to_vec(),
            context,
            id,
            source,
            aliases: vec![],
            global_configs: None,
            local_config: None,
            language: LanguageType::Unknown,
            toolchains: vec![],
            toolchains_inheritance: vec![],
        })
    }

    /// Inherit tasks, file groups, and more from global `.moon/tasks` configs.
    #[instrument(skip_all)]
    pub fn inherit_global_configs(
        &mut self,
        tasks_manager: &InheritedTasksManager,
    ) -> miette::Result<&mut Self> {
        let local_config = self
            .local_config
            .as_ref()
            .expect("Local config must be loaded before global config!");

        let global_configs = tasks_manager.get_inherited_config(InheritFor {
            language: Some(&local_config.language),
            layer: Some(&local_config.layer),
            root: Some(&self.root),
            stack: Some(&local_config.stack),
            tags: Some(&local_config.tags),
            toolchains: Some(&self.toolchains_inheritance),
        })?;

        trace!(
            project_id = self.id.as_str(),
            lookup = ?global_configs.configs.keys(),
            "Inheriting global file groups and tasks",
        );

        self.global_configs = Some(global_configs);
        self.merge_global_env();

        Ok(self)
    }

    /// Merge environment variables inherited from global configs into the
    /// local config, using the configured strategy, so that downstream
    /// consumers only need to read from a single source.
    fn merge_global_env(&mut self) {
        let Some(global) = &self.global_configs else {
            return;
        };
        let Some(local) = &mut self.local_config else {
            return;
        };

        // Only configs that define variables participate in the merge chain,
        // otherwise a local config could replace values that don't exist
        let mut chain = global
            .configs
            .values()
            .filter(|config| !config.env.is_empty())
            .map(|config| config.env.clone())
            .collect::<Vec<_>>();

        if chain.is_empty() {
            return;
        }

        let strategy = local.workspace.merge_strategies.env.unwrap_or_default();

        trace!(
            project_id = self.id.as_str(),
            env_vars = ?chain.iter().flat_map(|env| env.keys()).collect::<Vec<_>>(),
            strategy = ?strategy,
            "Inheriting global env vars",
        );

        if !local.env.is_empty() {
            chain.push(mem::take(&mut local.env));
        }

        let mut env = EnvMap::default();

        for (index, next_env) in chain.into_iter().enumerate() {
            env = merge(env, next_env, strategy, index, true);
        }

        local.env = env;
    }

    /// Inherit the local config and then detect applicable language and toolchain fields.
    #[instrument(skip_all)]
    pub async fn inherit_local_config(&mut self, config: &ProjectConfig) -> miette::Result<()> {
        let mut infer_toolchain_from_language = true;

        // Use configured language or detect from environment
        self.language = if config.language.is_unknown() {
            let language = self
                .context
                .toolchain_registry
                .detect_project_language(&self.root)
                .await?;

            trace!(
                project_id = self.id.as_str(),
                language = ?language,
                "Unknown project language, attempted to detect from environment",
            );

            infer_toolchain_from_language = false;
            language
        } else {
            config.language.clone()
        };

        // Determine toolchains that this project belongs to. Ordered, so that
        // the toolchains configured by the user stay ahead of inferred and
        // detected ones, as consumers treat the first as the primary
        let mut toolchains = IndexSet::<Id>::default();

        // 1 - Explicitly configured by the user
        if let Some(default_ids) = &config.toolchains.default {
            toolchains.extend(default_ids.to_owned_list());
        }

        // 2 - Inferred from the language
        if infer_toolchain_from_language && !self.language.is_unknown() {
            toolchains.extend(
                self.context
                    .toolchain_registry
                    .detect_project_toolchain_from_language(&self.language)
                    .await?,
            );
        }

        // 3 - Detected from plugins
        let registry = &self.context.toolchain_registry;

        toolchains.extend(
            registry
                .detect_project_toolchain_from_usage(&self.root)
                .await?,
        );

        // 4 - Required by the toolchains above, or requiring them, before the
        // project config below, so that a project can disable either. Disabled
        // toolchains don't bring in their requirements or dependents
        let disabled = config
            .toolchains
            .plugins
            .iter()
            .filter(|(_, override_config)| !override_config.is_enabled())
            .map(|(plugin_id, _)| plugin_id.to_owned())
            .collect();

        let mut toolchains = IndexSet::<Id>::from_iter(
            registry
                .expand_requirements(Vec::from_iter(toolchains), disabled, |toolchain| {
                    DefineRequirementsInput {
                        context: registry.create_context(),
                        toolchain_config: registry.create_merged_config(&toolchain.id, config),
                    }
                })
                .await?,
        );

        // Filter down the toolchains list based on the project config,
        // whose identifiers may be stable or unstable, like the above
        for (plugin_id, override_config) in &config.toolchains.plugins {
            let plugin_id = registry.resolve_toolchain_id(plugin_id.to_owned());

            if override_config.is_enabled() {
                toolchains.insert(plugin_id);
            } else {
                toolchains.shift_remove(&plugin_id);
            }
        }

        // Task inheritance relies entirely on stable IDs as the file
        // names are in the format of `tasks/node.yml`, etc
        self.toolchains_inheritance =
            Vec::from_iter(toolchains.iter().map(Id::stable).collect::<IndexSet<_>>());

        // While the toolchains within a task use their literal
        // stable or unstable IDs based on what's configured/enabled
        self.toolchains = filter_and_resolve_toolchain_ids(
            &self.enabled_toolchains,
            toolchains.into_iter().collect(),
            true,
        );

        self.local_config = Some(config.to_owned());

        Ok(())
    }

    /// Load a `moon.*` config file from the root of the project (derived from source).
    #[instrument(skip_all)]
    pub async fn load_local_config(&mut self) -> miette::Result<()> {
        let config = self.context.config_loader.load_project_config(&self.root)?;

        self.inherit_local_config(&config).await?;

        Ok(())
    }

    /// Extend the builder with a project dependency implicitly derived from the project graph.
    /// Implicit dependencies *must not* override explicitly configured dependencies.
    pub fn extend_with_dependency(&mut self, mut config: ProjectDependencyConfig) -> &mut Self {
        let local_config = self
            .local_config
            .as_mut()
            .expect("Local config must be loaded before extending dependencies!");

        if local_config.depends_on.iter().any(|dep| match dep {
            ProjectDependsOn::String(id) => id == &config.id,
            ProjectDependsOn::Object(dep) => dep.id == config.id,
        }) {
            return self;
        }

        config.source = DependencySource::Implicit;

        local_config
            .depends_on
            .push(ProjectDependsOn::Object(config));

        self
    }

    /// Extend the builder with a toolchain specific task implicitly derived from the project graph.
    /// Implicit tasks *must not* override explicitly configured tasks.
    pub fn extend_with_task(&mut self, id: Id, config: TaskConfig) -> &mut Self {
        let local_config = self
            .local_config
            .as_mut()
            .expect("Local config must be loaded before extending tasks!");

        local_config.tasks.entry(id).or_insert(config);

        self
    }

    pub fn set_aliases(&mut self, aliases: Vec<ProjectAlias>) -> &mut Self {
        self.aliases = aliases;
        self
    }

    #[instrument(name = "build_project", skip_all)]
    pub async fn build(mut self) -> miette::Result<Project> {
        // Build dependencies first since they're required for tasks
        let dependencies = self.build_dependencies()?;

        // Then build the tasks
        let tasks = self.build_tasks(&dependencies).await?;
        let task_targets = tasks
            .values()
            .map(|task| task.target.clone())
            .collect::<Vec<_>>();

        // And finally build the project
        let mut project = Project {
            dependencies,
            file_groups: self.build_file_groups()?,
            aliases: self.aliases,
            id: self.id.to_owned(),
            language: self.language,
            root: self.root,
            source: self.source.to_owned(),
            tasks,
            task_targets,
            toolchains: self.toolchains,
            ..Project::default()
        };

        // Only store the source paths, as the configs can be derived from them
        if let Some(global_configs) = self.global_configs.take() {
            project.inherited_from = global_configs.configs.keys().cloned().collect();
        }

        let config = self.local_config.take().unwrap_or_default();

        project.stack = config.stack;
        project.layer = config.layer;
        project.config = config;
        project.toolchains.sort();

        resolve_project_dependencies(&mut project, self.context.root_project_id);

        Ok(project)
    }

    #[instrument(skip_all)]
    fn build_dependencies(&self) -> miette::Result<Vec<ProjectDependencyConfig>> {
        let mut deps = FxHashMap::default();

        trace!(
            project_id = self.id.as_str(),
            "Building project dependencies"
        );

        if let Some(local) = &self.local_config {
            for dep_on in &local.depends_on {
                let dep_config = match dep_on {
                    ProjectDependsOn::String(id) => ProjectDependencyConfig {
                        id: id.to_owned(),
                        ..Default::default()
                    },
                    ProjectDependsOn::Object(config) => config.to_owned(),
                };

                // A project can't depend on itself, like a package that lists
                // itself in its manifest, so skip it, instead of failing the
                // project graph with a cycle
                if self.is_own_id(&dep_config.id) {
                    debug!(
                        project_id = self.id.as_str(),
                        dependency_id = dep_config.id.as_str(),
                        "Skipping a dependency on the project itself",
                    );

                    continue;
                }

                deps.insert(dep_config.id.clone(), dep_config);
            }
        }

        if !deps.is_empty() {
            trace!(
                project_id = self.id.as_str(),
                dep_ids = ?deps.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
                "Depends on {} projects",
                deps.len(),
            );
        }

        Ok(deps.into_values().collect::<Vec<_>>())
    }

    /// Whether the ID, or alias, is this project's own.
    fn is_own_id(&self, id: &Id) -> bool {
        id == self.id
            || self
                .aliases
                .iter()
                .any(|alias| alias.alias.as_str() == id.as_str())
    }

    #[instrument(skip_all)]
    fn build_file_groups(&self) -> miette::Result<BTreeMap<Id, FileGroup>> {
        let mut chains: BTreeMap<Id, Vec<Vec<&Input>>> = BTreeMap::default();
        let project_source = &self.source;

        trace!(project_id = self.id.as_str(), "Building file groups");

        // Inherit global first
        if let Some(global) = &self.global_configs {
            let mut group_names = FxHashSet::default();

            for config in global.configs.values() {
                for (id, inputs) in &config.file_groups {
                    group_names.insert(id.as_str());
                    chains
                        .entry(id.to_owned())
                        .or_default()
                        .push(inputs.iter().collect());
                }
            }

            trace!(
                project_id = self.id.as_str(),
                groups = ?group_names.into_iter().collect::<Vec<_>>(),
                "Inheriting global file groups",
            );
        }

        // Then merge with local last, using the configured strategy
        let mut strategy = MergeStrategy::default();

        if let Some(local) = &self.local_config {
            strategy = local
                .workspace
                .merge_strategies
                .file_groups
                .unwrap_or_default();

            trace!(
                project_id = self.id.as_str(),
                groups = ?local.file_groups.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
                strategy = ?strategy,
                "Merging local file groups",
            );

            for (id, inputs) in &local.file_groups {
                chains
                    .entry(id.to_owned())
                    .or_default()
                    .push(inputs.iter().collect());
            }
        }

        // And finally merge each group's chain of inputs,
        // then convert to a file group instance
        let mut file_groups = BTreeMap::default();

        for (id, chain) in chains {
            let mut inputs = vec![];

            for (index, next_inputs) in chain.into_iter().enumerate() {
                inputs = merge(inputs, next_inputs, strategy, index, false);
            }

            let mut group = FileGroup::new(&id)?;
            group.add_many(inputs, project_source.as_str())?;

            file_groups.insert(id, group);
        }

        Ok(file_groups)
    }

    #[instrument(skip_all)]
    async fn build_tasks(
        &mut self,
        dependencies: &[ProjectDependencyConfig],
    ) -> miette::Result<BTreeMap<Id, Task>> {
        trace!(project_id = self.id.as_str(), "Building project tasks");

        let mut tasks_builder = TasksBuilder::new(
            self.id,
            dependencies,
            self.source,
            &self.toolchains,
            TasksBuilderContext {
                command_line_cache: Arc::clone(&self.context.command_line_cache),
                config_loader: self.context.config_loader,
                enabled_toolchains: &self.enabled_toolchains,
                monorepo: self.context.monorepo,
                toolchains_config: self.context.toolchains_config,
                toolchain_registry: self.context.toolchain_registry.clone(),
                workspace_root: self.context.workspace_root,
            },
        );

        if let Some(global_configs) = &self.global_configs {
            tasks_builder.inherit_global_tasks(
                &global_configs.configs,
                self.local_config
                    .as_ref()
                    .map(|cfg| &cfg.workspace.inherited_tasks),
            );
        }

        if let Some(local_config) = &self.local_config {
            tasks_builder.load_local_tasks(local_config);
        }

        tasks_builder.build().await
    }
}

fn resolve_project_dependencies(project: &mut Project, root_project_id: Option<&Id>) {
    let mut deps: Vec<ProjectDependencyConfig> = vec![];

    // Tasks can depend on arbitrary projects, so include them also
    for task_config in project.tasks.values() {
        for task_dep in &task_config.deps {
            if let Some(dep_config) = create_project_dep_from_task_dep(
                task_dep,
                &project.id,
                root_project_id,
                |dep_project_id| {
                    deps.iter().any(|dep| &dep.id == dep_project_id)
                        || project
                            .dependencies
                            .iter()
                            .any(|dep| &dep.id == dep_project_id)
                        || project
                            .aliases
                            .iter()
                            .any(|alias| alias.alias.as_str() == dep_project_id.as_str())
                },
            ) {
                deps.push(dep_config);
            }
        }
    }

    project.dependencies.extend(deps);
}
