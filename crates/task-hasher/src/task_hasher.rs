use crate::task_fingerprint::TaskFingerprint;
use crate::task_hasher_error::TaskHasherError;
use miette::IntoDiagnostic;
use moon_app_context::AppContext;
use moon_common::color;
use moon_common::path::{PathExt, WorkspaceRelativePath, WorkspaceRelativePathBuf};
use moon_config::{HasherConfig, HasherWalkStrategy};
use moon_env_var::GlobalEnvBag;
use moon_project::Project;
use moon_task::{Target, Task};
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_utils::glob::{GlobSet, partition_patterns};
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

// Hash all inputs for a task, but exclude outputs and moon specific configuration files!
pub struct TaskHasher<'task> {
    pub app_context: &'task AppContext,
    pub project: &'task Project,
    pub task: &'task Task,
    pub hasher_config: &'task HasherConfig,

    fingerprint: TaskFingerprint<'task>,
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
        }
    }

    pub fn hash(mut self) -> TaskFingerprint<'task> {
        // Ensure hashing is deterministic
        self.fingerprint.args.sort();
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
            self.fingerprint.env.insert(key.as_ref(), value.as_deref());
        }
    }

    pub async fn hash_inputs(&mut self) -> miette::Result<()> {
        let absolute_inputs = self.aggregate_inputs().await?;
        let processed_inputs = self.process_inputs(absolute_inputs)?;

        if !processed_inputs.is_empty() && self.app_context.vcs.is_enabled() {
            let files = processed_inputs.into_iter().collect::<Vec<_>>();

            self.fingerprint.inputs = self.app_context.hash_files(&files).await?;
        }

        if !self.task.input_env.is_empty() {
            let bag = GlobalEnvBag::instance();

            for input in &self.task.input_env {
                self.fingerprint.input_env.insert(input, bag.get(input));
            }
        }

        Ok(())
    }

    async fn aggregate_inputs(&mut self) -> miette::Result<FxHashSet<PathBuf>> {
        let mut files = FxHashSet::default();
        let vcs_enabled = self.app_context.vcs.is_enabled();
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
                files.insert(file.to_logical_path(workspace_root));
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
                files.extend(
                    self.task
                        .get_input_files_with_globs(workspace_root, input_globs)?
                        .into_iter()
                        .filter(|file| !is_ignored(file)),
                );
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
                    for file in self.app_context.vcs.get_file_tree(&scope).await? {
                        files.insert(file.to_logical_path(workspace_root));
                    }
                }
            }
        }

        // Include local file changes so that development builds work.
        // Also run this LAST as it should take highest precedence!
        if vcs_enabled {
            for local_file in self.app_context.vcs.get_changed_files().await?.all() {
                let abs_file = local_file.to_logical_path(workspace_root);

                // Deleted files are listed in `git status` but are
                // not valid inputs, so avoid hashing them!
                if abs_file.exists() {
                    // Tracked files can also match an ignore pattern
                    if local_file.starts_with(&self.project.source) && !is_ignored(&abs_file) {
                        files.insert(abs_file);
                    }
                } else {
                    files.remove(&abs_file);
                }
            }
        }

        Ok(files)
    }

    fn is_valid_input_source(
        &self,
        sources_globset: &GlobSet,
        workspace_relative_path: &WorkspaceRelativePath,
    ) -> bool {
        // Don't invalidate existing hashes when moon.* changes
        // as we already hash the contents of each task!
        if self.task.state.default_inputs {
            for ext in &self.app_context.config_exts {
                if workspace_relative_path.ends_with(format!("moon.{ext}")) {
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
        self.task
            .input_files
            .get(workspace_relative_path)
            .is_some_and(|params| !params.affected_only)
            || sources_globset.matches(workspace_relative_path.as_str())
    }

    fn process_inputs(
        &mut self,
        inputs: FxHashSet<PathBuf>,
    ) -> miette::Result<FxHashSet<WorkspaceRelativePathBuf>> {
        let mut files = FxHashSet::default();
        let ignore = GlobSet::new_cached(&self.hasher_config.ignore_patterns)?;
        let ignore_missing = GlobSet::new_cached(&self.hasher_config.ignore_missing_patterns)?;
        let globset = self.task.create_globset_without_affected_only()?;

        // Inputs that are only used to determine affected status still filter,
        // so that a task with only those doesn't hash every changed file
        let has_filters = !self.task.input_files.is_empty()
            || !self.task.input_globs.is_empty()
            || !self.task.output_globs.is_empty();

        for abs_path in inputs {
            // We need to use relative paths from the workspace root
            // so that it works the same across all machines
            let rel_path = abs_path
                .relative_to(&self.app_context.workspace_root)
                .into_diagnostic()?;

            if has_filters && !self.is_valid_input_source(&globset, &rel_path) {
                continue;
            }

            if !abs_path.exists() {
                if let Some(params) = self.task.input_files.get(&rel_path) {
                    match params.optional {
                        Some(true) => continue,
                        Some(false) => {
                            return Err(TaskHasherError::MissingInputFile {
                                path: rel_path.to_string(),
                                target: self.task.target.clone(),
                            }
                            .into());
                        }
                        _ => {}
                    };
                }

                if self.hasher_config.warn_on_missing_inputs
                    && (self.hasher_config.ignore_missing_patterns.is_empty()
                        || !ignore_missing.is_included(rel_path.as_str()))
                {
                    warn!(
                        "Attempted to hash input {} but it does not exist, skipping",
                        color::rel_path(&rel_path),
                    );
                }

                continue;
            }

            // Patterns are workspace relative, so never match against the absolute
            // path, otherwise parent directories (e.g. nested worktrees) would match
            if ignore.is_included(rel_path.as_str()) {
                debug!(
                    "Not hashing input {} as it matches an ignore pattern",
                    color::rel_path(&rel_path),
                );

                continue;
            }

            if !abs_path.is_file() {
                warn!(
                    "Attempted to hash input {} but only files can be hashed, try using a glob instead",
                    color::rel_path(&rel_path),
                );

                continue;
            }

            files.insert(rel_path);
        }

        Ok(files)
    }
}
