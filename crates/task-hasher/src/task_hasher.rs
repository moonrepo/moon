use crate::task_fingerprint::TaskFingerprint;
use crate::task_hasher_error::TaskHasherError;
use miette::IntoDiagnostic;
use moon_app_context::AppContext;
use moon_common::path::{
    PathExt, RelativeFrom, WorkspaceRelativePath, WorkspaceRelativePathBuf,
    expand_to_workspace_relative_glob,
};
use moon_common::{color, is_ci};
use moon_config::{HasherConfig, HasherWalkStrategy, Input};
use moon_env_var::{DotEnv, DotEnvVars, GlobalEnvBag};
use moon_hash::ContentHash;
use moon_project::Project;
use moon_task::{Target, Task};
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_utils::glob::{GlobSet, partition_patterns};
use std::fs::Metadata;
use std::path::Path;
use tracing::{debug, warn};

#[derive(Default)]
struct InputCandidates {
    paths: FxHashSet<WorkspaceRelativePathBuf>,
    // Only explicitly configured paths have missing-file diagnostics.
    explicit: FxHashMap<WorkspaceRelativePathBuf, Option<bool>>,
}

// Hash all inputs for a task, but exclude outputs and moon specific configuration files!
pub struct TaskHasher<'task> {
    pub app_context: &'task AppContext,
    pub project: &'task Project,
    pub task: &'task Task,
    pub hasher_config: &'task HasherConfig,

    fingerprint: TaskFingerprint<'task>,
    pub env_files: Option<DotEnvVars>,
}

impl<'task> TaskHasher<'task> {
    pub fn new(
        app_context: &'task AppContext,
        project: &'task Project,
        task: &'task Task,
        hasher_config: &'task HasherConfig,
    ) -> Self {
        Self {
            app_context,
            project,
            task,
            hasher_config,
            fingerprint: TaskFingerprint::new(project, task),
            env_files: None,
        }
    }

    pub fn hash(mut self) -> TaskFingerprint<'task> {
        // Ensure hashing is deterministic, but don't sort args,
        // as their order changes what the command does
        self.fingerprint.project_deps.sort();

        // The process receives these values instead of the system's,
        // so toggling the override must invalidate the cache
        self.fingerprint.env_override = self
            .fingerprint
            .env
            .iter()
            .filter(|(key, value)| {
                value.is_some() && self.task.options.env_override.should_override(key)
            })
            .map(|(key, _)| *key)
            .collect();

        // Consume the hasher and return the content
        self.fingerprint
    }

    pub fn hash_args(&mut self, args: impl IntoIterator<Item = &'task String>) {
        for arg in args {
            self.fingerprint.args.push(arg);
        }
    }

    pub fn hash_deps(&mut self, deps: impl IntoIterator<Item = (&'task Target, String)>) {
        self.fingerprint.deps.extend(deps);
    }

    pub fn hash_env(
        &mut self,
        env: impl IntoIterator<Item = (&'task String, &'task Option<String>)>,
    ) {
        for (key, value) in env {
            // `.env` files can't reference the overriding value, only the
            // task's value, so changing it must still invalidate the cache
            if self.task.options.env_files.is_some()
                && let Some((task_key, task_value)) = self.task.env.get_key_value(key)
                && task_value != value
            {
                self.fingerprint
                    .env_file_override
                    .insert(task_key, task_value.as_deref());
            }

            self.fingerprint.env.insert(key.as_ref(), value.as_deref());
        }
    }

    pub async fn hash_inputs(&mut self) -> miette::Result<()> {
        let vcs_enabled = self.app_context.vcs.is_enabled();
        let inputs = self.aggregate_inputs(vcs_enabled).await?;
        self.process_inputs(inputs, vcs_enabled).await?;

        if !self.task.input_env.is_empty() {
            let bag = GlobalEnvBag::instance();

            for input in &self.task.input_env {
                // Only store a hash of the value, as the fingerprint is
                // persisted to the local cache and uploaded to remote
                // caches, and input env vars may contain secrets.
                let value = bag
                    .get(input)
                    .map(ContentHash::hash_bytes)
                    .transpose()?
                    .map(|hash| hash.as_str().to_owned());

                self.fingerprint.input_env.insert(input, value);
            }
        }

        self.hash_env_file_vars()?;

        Ok(())
    }

    fn hash_env_file_vars(&mut self) -> miette::Result<()> {
        let Some(env_files) = &self.task.options.env_files else {
            return Ok(());
        };

        let bag = GlobalEnvBag::instance();
        let ci = is_ci();
        let mut dot_env = DotEnvVars::default();
        let mut external_vars = FxHashSet::default();

        for input in env_files {
            let Input::File(file) = input else {
                continue;
            };

            let env_path = file
                .to_workspace_relative(self.project.source.as_str())
                .to_path(&self.app_context.workspace_root);

            // Match CommandBuilder::inject_env: skip missing files and local-only
            // files in CI.
            if !env_path.exists()
                || (ci
                    && env_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.ends_with(".local")))
            {
                continue;
            }

            let (vars_map, vars) = DotEnv::default()
                .with_global_vars(bag)
                .with_previous_vars(&dot_env)
                .with_local_vars(&self.task.env)
                .load_file_with_external_vars(&env_path)?;

            dot_env.extend(vars_map);
            external_vars.extend(vars);
        }

        // Reuse the parsed env file entries in CommandBuilder unless the file
        // referenced dynamic moon/PWD vars that are only populated there. When
        // the task or a file also defines one, references to it aren't external,
        // but would still use moon's value, so assume that it's referenced.
        let uses_moon_env = external_vars
            .iter()
            .chain(self.task.env.keys())
            .chain(dot_env.keys())
            .any(|var| var == "PWD" || var.starts_with("MOON_"));

        if !uses_moon_env {
            self.env_files = Some(dot_env);
        }

        for var in external_vars {
            let value = bag
                .get(&var)
                .map(ContentHash::hash_bytes)
                .transpose()?
                .map(|hash| hash.as_str().to_owned());

            self.fingerprint.env_file_vars.insert(var, value);
        }

        Ok(())
    }

    async fn aggregate_inputs(&self, vcs_enabled: bool) -> miette::Result<InputCandidates> {
        let mut inputs = InputCandidates::default();
        let workspace_root = &self.app_context.workspace_root;
        let use_globs =
            matches!(self.hasher_config.walk_strategy, HasherWalkStrategy::Glob) || !vcs_enabled;

        // Globs also match files that are ignored by the VCS, like build artifacts,
        // so skip them like the VCS strategy does. This only applies to files that
        // were found, as explicit file inputs (`.env`, etc) are always hashed!
        let is_ignored = |file: &Path| {
            let ignored = use_globs && vcs_enabled && self.app_context.vcs.is_file_ignored(file);

            if ignored {
                debug!(
                    "Not hashing input {} as it's ignored by the VCS",
                    color::path(file),
                );
            }

            ignored
        };

        // Inputs that are only used to determine affected status are not hashed
        for (file, params) in &self.task.input_files {
            if !params.affected_only {
                inputs.paths.insert(file.clone());
                inputs.explicit.insert(file.clone(), params.optional);
            }
        }

        let input_globs = self
            .task
            .input_globs
            .iter()
            .filter(|(_, params)| !params.affected_only)
            .collect::<FxHashMap<_, _>>();

        if !input_globs.is_empty() {
            // Collect inputs by walking and globbing the file system
            if use_globs {
                for file in self
                    .task
                    .get_input_files_with_globs(workspace_root, input_globs)?
                {
                    if !is_ignored(&file) {
                        inputs
                            .paths
                            .insert(file.relative_to(workspace_root).into_diagnostic()?);
                    }
                }
            }
            // Collect inputs by querying VCS which is faster than globbing
            else {
                // Query the directories covered by the globs so Git applies its
                // ignore and index rules to root and cross-project inputs too.
                let mut scopes = FxHashSet::default();
                let patterns = input_globs
                    .iter()
                    .map(|(glob, params)| params.get_glob(glob))
                    .collect::<Vec<_>>();

                for dir in partition_patterns(workspace_root, patterns).into_keys() {
                    let scope = if self.project.root != *workspace_root
                        && dir.starts_with(&self.project.root)
                    {
                        self.project.source.clone()
                    } else {
                        dir.relative_to(workspace_root).into_diagnostic()?
                    };
                    scopes.insert(scope);
                }

                for scope in scopes {
                    let paths = self
                        .app_context
                        .vcs
                        .get_file_tree_candidates(&scope)
                        .await?;
                    inputs.paths.extend(paths);
                }
            }
        }

        if vcs_enabled {
            for file in self
                .app_context
                .vcs
                .get_changed_files()
                .await?
                .files
                .into_keys()
            {
                // A changed path might have been deleted, including a required
                // input from another project. Let the hash worker check whether
                // it still exists, as a staged deletion may have been recreated.
                if let Some(optional) = inputs.explicit.get_mut(&file) {
                    *optional = Some(true);
                }

                // Cross-project inputs are already covered by the candidates.
                // Only local changes can add new paths.
                if file.starts_with(&self.project.source)
                    && (!use_globs || !is_ignored(&file.to_logical_path(workspace_root)))
                {
                    inputs.paths.insert(file);
                }
            }
        }

        Ok(inputs)
    }

    // Globs besides the default, so that the moon.* files they match are still hashed
    fn create_explicit_globset(&self) -> miette::Result<Option<GlobSet<'_>>> {
        if !self.task.state.default_inputs {
            return Ok(None);
        }

        let default_glob = expand_to_workspace_relative_glob(
            RelativeFrom::Project(self.project.source.as_str()),
            "**/*",
        );

        let globs = self
            .task
            .input_globs
            .iter()
            .filter(|(glob, params)| {
                !params.affected_only
                    && **glob != default_glob.path
                    && !glob.as_str().starts_with('!')
            })
            .map(|(glob, params)| params.get_glob(glob).as_str())
            .collect::<Vec<_>>();

        if globs.is_empty() {
            return Ok(None);
        }

        Ok(Some(GlobSet::new(globs)?))
    }

    fn is_valid_input_source(
        &self,
        sources_globset: &GlobSet,
        explicit_globset: Option<&GlobSet>,
        workspace_relative_path: &WorkspaceRelativePath,
    ) -> bool {
        let is_file_input = self
            .task
            .input_files
            .get(workspace_relative_path)
            .is_some_and(|params| !params.affected_only);

        // Don't invalidate existing hashes when moon.* changes
        // as we already hash the contents of each task!
        if self.task.state.default_inputs
            && !is_file_input
            && (self.task.state.root_level
                || workspace_relative_path.starts_with(&self.project.source))
        {
            for ext in &self.app_context.config_exts {
                if workspace_relative_path.ends_with(format!("moon.{ext}"))
                    && !explicit_globset
                        .is_some_and(|globset| globset.matches(workspace_relative_path.as_str()))
                {
                    return false;
                }
            }
        }

        // Remove outputs first
        if sources_globset.is_excluded(workspace_relative_path.as_str()) {
            return false;
        }

        for output in self.task.output_files.keys() {
            if workspace_relative_path == output || workspace_relative_path.starts_with(output) {
                return false;
            }
        }

        // Filter inputs second
        is_file_input || sources_globset.matches(workspace_relative_path.as_str())
    }

    async fn process_inputs(
        &mut self,
        inputs: InputCandidates,
        vcs_enabled: bool,
    ) -> miette::Result<()> {
        let InputCandidates { paths, explicit } = inputs;
        let ignore = GlobSet::new_cached(&self.hasher_config.ignore_patterns)?;
        let ignore_missing = GlobSet::new_cached(&self.hasher_config.ignore_missing_patterns)?;
        let globset = self.task.create_globset_without_affected_only()?;
        let explicit_globset = self.create_explicit_globset()?;

        // Inputs that are only used to determine affected status still filter,
        // so that a task with only those doesn't hash every changed file
        let has_filters = !self.task.input_files.is_empty()
            || !self.task.input_globs.is_empty()
            || !self.task.output_globs.is_empty();

        let files = paths
            .into_iter()
            .filter(|path| {
                (!has_filters
                    || self.is_valid_input_source(&globset, explicit_globset.as_ref(), path))
                    && (explicit.contains_key(path) || !ignore.is_included(path.as_str()))
            })
            .collect::<Vec<_>>();

        let has_missing_patterns = !self.hasher_config.ignore_missing_patterns.is_empty();
        let warn_missing = self.hasher_config.warn_on_missing_inputs;
        let target = self.task.target.clone();

        let validate = move |path: &WorkspaceRelativePath, metadata: Option<&Metadata>| {
            let Some(optional) = explicit.get(path) else {
                // Git candidates may include deleted files and submodule
                // directories. The hasher silently skips both.
                return Ok(vcs_enabled);
            };

            let Some(metadata) = metadata else {
                match optional {
                    Some(true) => return Ok(false),
                    Some(false) => {
                        return Err(TaskHasherError::MissingInputFile {
                            path: path.to_string(),
                            target: target.clone(),
                        }
                        .into());
                    }
                    None => {}
                }

                if warn_missing
                    && (!has_missing_patterns || !ignore_missing.is_included(path.as_str()))
                {
                    warn!(
                        "Attempted to hash input {} but it does not exist, skipping",
                        color::rel_path(path),
                    );
                }
                return Ok(false);
            };

            // An explicit required file must exist even if ignored. Check
            // the ignore patterns before warning about non-file inputs.
            if ignore.is_included(path.as_str()) {
                debug!(
                    "Not hashing input {} as it matches an ignore pattern",
                    color::rel_path(path),
                );
                return Ok(false);
            }

            if !metadata.is_file() {
                warn!(
                    "Attempted to hash input {} but only files can be hashed, try using a glob instead",
                    color::rel_path(path),
                );
            }

            Ok(vcs_enabled)
        };

        self.fingerprint.inputs = self
            .app_context
            .cache_engine
            .file_hasher
            .hash_files_with_filter(&self.app_context.workspace_root, files, validate)
            .await?;

        Ok(())
    }
}
