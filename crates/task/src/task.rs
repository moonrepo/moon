use crate::task_arg::TaskArg;
use crate::task_options::TaskOptions;
use moon_common::path::{WorkspaceRelativeGlob, WorkspaceRelativePath, WorkspaceRelativePathBuf};
use moon_common::{Id, cacheable};
use moon_config::{
    EnvMap, Input, Output, TaskCheck, TaskDependencyConfig, TaskOptionRunInCI, TaskPreset,
    TaskType, is_false, is_true, schematic::RegexSetting,
};
use moon_target::Target;
use rustc_hash::{FxHashMap, FxHashSet};
use scc::hash_map::Entry;
use starbase_utils::fs;
use starbase_utils::glob::{self, GlobSet, GlobWalkOptions, split_patterns};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

cacheable!(
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    #[serde(default)]
    pub struct TaskState {
        // Inputs are using defaults `**/*`
        #[serde(skip_serializing_if = "is_false")]
        pub default_inputs: bool,

        // Inputs were configured explicitly as `[]`
        #[serde(skip_serializing_if = "is_false")]
        pub empty_inputs: bool,

        // Has the task (and parent project) been expanded
        #[serde(skip_serializing_if = "is_false")]
        pub expanded: bool,

        // Is task defined in a root-level project
        #[serde(skip_serializing_if = "is_false")]
        pub root_level: bool,

        // The `runInCI` option was configured explicitly
        #[serde(skip_serializing_if = "is_false")]
        pub set_run_in_ci: bool,

        // Has shell been explicitly disabled
        #[serde(skip_serializing_if = "is_false")]
        pub shell_disabled: bool,
    }
);

cacheable!(
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    #[serde(default)]
    pub struct TaskFileInput {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub content: Option<RegexSetting>,

        #[serde(skip_serializing_if = "Option::is_none")]
        pub optional: Option<bool>,

        // Only used to determine affected status, and not hashed
        #[serde(skip_serializing_if = "is_false")]
        pub affected_only: bool,
    }
);

cacheable!(
    #[derive(Clone, Debug, Eq, PartialEq)]
    #[serde(default)]
    pub struct TaskGlobInput {
        // Only used to determine affected status, and not hashed.
        #[serde(skip_serializing_if = "is_false")]
        pub affected_only: bool,

        /// Whether the glob will be cached in-memory or not.
        #[serde(skip_serializing_if = "is_true")]
        pub cache: bool,

        /// The glob to walk and match with, when it differs from the glob as
        /// configured (the key), as the project source is escaped. Not serialized,
        /// as tasks are only cached before they're expanded.
        #[serde(skip)]
        pub escaped: Option<WorkspaceRelativePathBuf>,
    }
);

impl TaskGlobInput {
    /// Split a glob into its key (the glob as configured), and default params.
    pub fn from_glob(glob: WorkspaceRelativeGlob) -> (WorkspaceRelativePathBuf, Self) {
        (
            glob.path,
            Self {
                escaped: glob.escaped,
                ..Default::default()
            },
        )
    }

    /// Return the glob to walk and match with.
    pub fn get_glob<'glob>(
        &'glob self,
        glob: &'glob WorkspaceRelativePathBuf,
    ) -> &'glob WorkspaceRelativePathBuf {
        self.escaped.as_ref().unwrap_or(glob)
    }
}

impl Default for TaskGlobInput {
    fn default() -> Self {
        Self {
            affected_only: false,
            cache: true,
            escaped: None,
        }
    }
}

cacheable!(
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    #[serde(default)]
    pub struct TaskFileOutput {
        #[serde(skip_serializing_if = "is_false")]
        pub optional: bool,
    }
);

cacheable!(
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    #[serde(default)]
    pub struct TaskGlobOutput {
        /// The glob to walk and match with, when it differs from the glob as
        /// configured (the key), as the project source is escaped. Not serialized,
        /// as tasks are only cached before they're expanded.
        #[serde(skip)]
        pub escaped: Option<WorkspaceRelativePathBuf>,
    }
);

impl TaskGlobOutput {
    /// Split a glob into its key (the glob as configured), and default params.
    pub fn from_glob(glob: WorkspaceRelativeGlob) -> (WorkspaceRelativePathBuf, Self) {
        (
            glob.path,
            Self {
                escaped: glob.escaped,
            },
        )
    }

    /// Return the glob to walk and match with.
    pub fn get_glob<'glob>(
        &'glob self,
        glob: &'glob WorkspaceRelativePathBuf,
    ) -> &'glob WorkspaceRelativePathBuf {
        self.escaped.as_ref().unwrap_or(glob)
    }
}

cacheable!(
    #[derive(Clone, Debug, Eq, PartialEq)]
    #[serde(default)]
    pub struct Task {
        pub command: TaskArg,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub args: Vec<TaskArg>,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub checks: Vec<TaskCheck>,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub deps: Vec<TaskDependencyConfig>,

        #[serde(skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,

        #[serde(skip_serializing_if = "EnvMap::is_empty")]
        pub env: EnvMap,

        pub id: Id,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub inputs: Vec<Input>,

        #[serde(skip_serializing_if = "FxHashSet::is_empty")]
        pub input_env: FxHashSet<String>,

        #[serde(skip_serializing_if = "FxHashMap::is_empty")]
        pub input_files: FxHashMap<WorkspaceRelativePathBuf, TaskFileInput>,

        /// Keyed by the glob as configured, use [`Task::get_input_globs`]
        /// to walk and match with.
        #[serde(skip_serializing_if = "FxHashMap::is_empty")]
        pub input_globs: FxHashMap<WorkspaceRelativePathBuf, TaskGlobInput>,

        pub options: TaskOptions,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub outputs: Vec<Output>,

        #[serde(skip_serializing_if = "FxHashMap::is_empty")]
        pub output_files: FxHashMap<WorkspaceRelativePathBuf, TaskFileOutput>,

        /// Keyed by the glob as configured, use [`Task::get_output_globs`]
        /// to walk and match with.
        #[serde(skip_serializing_if = "FxHashMap::is_empty")]
        pub output_globs: FxHashMap<WorkspaceRelativePathBuf, TaskGlobOutput>,

        #[serde(skip_serializing_if = "Option::is_none")]
        pub preset: Option<TaskPreset>,

        #[serde(skip_serializing_if = "Option::is_none")]
        pub script: Option<String>,

        pub state: TaskState,

        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub tags: Vec<Id>,

        pub target: Target,

        // Not skipped from the `Default` implementation, as it includes
        // the system toolchain, so an empty list must stay empty
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub toolchains: Vec<Id>,

        #[serde(rename = "type")]
        pub type_of: TaskType,
    }
);

/// Compiled glob sets, cached by their patterns. Many tasks share the same
/// globs, through inheritance or defaults, and compiling them is expensive.
static GLOBSET_CACHE: LazyLock<scc::HashMap<String, Arc<glob::GlobSet<'static>>>> =
    LazyLock::new(scc::HashMap::new);

impl Task {
    /// Return the input globs to walk and match with.
    pub fn get_input_globs(&self) -> Vec<&WorkspaceRelativePathBuf> {
        self.input_globs
            .iter()
            .map(|(glob, params)| params.get_glob(glob))
            .collect()
    }

    /// Return the output globs to walk and match with.
    pub fn get_output_globs(&self) -> Vec<&WorkspaceRelativePathBuf> {
        self.output_globs
            .iter()
            .map(|(glob, params)| params.get_glob(glob))
            .collect()
    }

    /// Create a globset of all input globs to match with. Compiled sets
    /// are cached, and shared between all tasks with the same patterns.
    pub fn create_globset(&self) -> miette::Result<Arc<glob::GlobSet<'static>>> {
        self.create_globset_from(self.get_input_globs())
    }

    /// Create a globset of the input globs to match with, excluding those that
    /// are only used to determine affected status, for hashing and affected files.
    pub fn create_globset_without_affected_only(
        &self,
    ) -> miette::Result<Arc<glob::GlobSet<'static>>> {
        self.create_globset_from(
            self.input_globs
                .iter()
                .filter(|(_, params)| !params.affected_only)
                .map(|(glob, params)| params.get_glob(glob))
                .collect::<Vec<_>>(),
        )
    }

    fn create_globset_from<'glob>(
        &self,
        input_globs: impl IntoIterator<Item = &'glob WorkspaceRelativePathBuf> + fmt::Debug,
    ) -> miette::Result<Arc<glob::GlobSet<'static>>> {
        // Both inputs/outputs may have a mix of negated and
        // non-negated globs, so we must split them into groups
        let (gi, ni) = split_patterns(input_globs);
        let (go, no) = split_patterns(self.get_output_globs());

        // We then only match against non-negated inputs
        let mut expressions = gi;

        // While output non-negated/negated and negated inputs
        // are all considered negations (inputs and outputs
        // shouldn't overlay)
        let mut negations = vec![];
        negations.extend(go);
        negations.extend(ni);
        negations.extend(no);

        // Pattern order doesn't affect matching, so sort them
        // for a stable key that's shared between tasks
        expressions.sort_unstable();
        negations.sort_unstable();

        let key = format!("{}\n{}", expressions.join("\0"), negations.join("\0"));

        if let Some(globset) =
            GLOBSET_CACHE.read_sync(key.as_str(), |_, globset| Arc::clone(globset))
        {
            return Ok(globset);
        }

        Ok(match GLOBSET_CACHE.entry_sync(key) {
            Entry::Occupied(entry) => Arc::clone(entry.get()),
            Entry::Vacant(entry) => {
                let globset = glob::GlobSet::new_split_cached(expressions, negations)?;

                entry.insert_entry(Arc::clone(&globset));

                globset
            }
        })
    }

    /// Return a list of affected files filtered down from the provided
    /// changed files list. Inputs that are only used to determine
    /// affected status are not included, nor are files that no longer
    /// exist (deleted), as they can't be passed to a command.
    pub fn get_affected_files(
        &self,
        workspace_root: &Path,
        changed_files: &FxHashSet<WorkspaceRelativePathBuf>,
    ) -> miette::Result<Vec<PathBuf>> {
        let mut files = vec![];

        // Only compile the glob set when there are input globs, as nothing
        // can match without them, and compiling is expensive
        let globset = if self.input_globs.values().all(|params| params.affected_only) {
            None
        } else {
            Some(self.create_globset_without_affected_only()?)
        };

        for file in changed_files {
            if self
                .input_files
                .get(file)
                .is_some_and(|params| !params.affected_only)
                || globset
                    .as_ref()
                    .is_some_and(|globset| globset.matches(file.as_str()))
            {
                let abs_file = file.to_logical_path(workspace_root);

                // A deleted file still affects the task, but passing
                // it would fail most commands, like linters
                if abs_file.exists() {
                    files.push(abs_file);
                }
            }
        }

        Ok(files)
    }

    /// Return the task command/args/script as a full command line for
    /// use within logs and debugs.
    pub fn get_command_line(&self) -> String {
        self.script.clone().unwrap_or_else(|| {
            format!(
                "{} {}",
                self.command.get_value(),
                self.args
                    .iter()
                    .map(|arg| arg.get_value())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
    }

    /// Return a list of all workspace-relative input files, excluding
    /// those that are only used to determine affected status.
    pub fn get_input_files(&self, workspace_root: &Path) -> miette::Result<Vec<PathBuf>> {
        let mut list = FxHashSet::default();

        for (path, params) in &self.input_files {
            if params.affected_only {
                continue;
            }

            let file = path.to_logical_path(workspace_root);

            // Detect if file actually exists
            if file.is_file() && file.exists() {
                list.insert(file);
            }
        }

        list.extend(
            self.get_input_files_with_globs(
                workspace_root,
                self.input_globs
                    .iter()
                    .filter(|(_, params)| !params.affected_only)
                    .collect(),
            )?,
        );

        Ok(list.into_iter().collect())
    }

    /// Return a list of all workspace-relative input files based
    /// on the provided globs and their params.
    pub fn get_input_files_with_globs(
        &self,
        workspace_root: &Path,
        globs: FxHashMap<&WorkspaceRelativePathBuf, &TaskGlobInput>,
    ) -> miette::Result<Vec<PathBuf>> {
        let mut list = FxHashSet::default();
        let mut cached_globs = vec![];
        let mut non_cached_globs = vec![];

        for (glob, params) in globs {
            if params.cache {
                cached_globs.push(params.get_glob(glob));
            } else {
                non_cached_globs.push(params.get_glob(glob));
            }
        }

        if !cached_globs.is_empty() {
            list.extend(glob::walk_fast_with_options(
                workspace_root,
                cached_globs,
                GlobWalkOptions::default().cache().files(),
            )?);
        }

        if !non_cached_globs.is_empty() {
            list.extend(glob::walk_fast_with_options(
                workspace_root,
                non_cached_globs,
                GlobWalkOptions::default().files(),
            )?);
        }

        Ok(list.into_iter().collect())
    }

    pub fn has_outputs(&self) -> bool {
        !self.outputs.is_empty() || !self.output_files.is_empty() || !self.output_globs.is_empty()
    }

    /// Return a list of all workspace-relative output files.
    pub fn get_output_files(
        &self,
        workspace_root: &Path,
        include_non_globs: bool,
    ) -> miette::Result<Vec<PathBuf>> {
        // The walker already deduplicates overlapping globs.
        let matches = if self.output_globs.is_empty() {
            vec![]
        } else {
            glob::walk_fast_with_options(
                workspace_root,
                self.get_output_globs(),
                GlobWalkOptions::default().files(),
            )?
        };

        if include_non_globs {
            Ok(self.merge_output_files(workspace_root, matches))
        } else {
            Ok(matches)
        }
    }

    /// Combine literal outputs with an existing glob walk, packing each path once.
    pub fn merge_output_files(&self, workspace_root: &Path, matches: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut list = FxHashSet::default();

        for file in self.output_files.keys() {
            list.insert(file.to_logical_path(workspace_root));
        }

        list.extend(matches);
        list.into_iter().collect()
    }

    /// Delete all existing output files. Must only be called once the files
    /// that will replace them are available.
    pub fn delete_output_files(&self, workspace_root: &Path) -> miette::Result<()> {
        for output in self.get_output_files(workspace_root, true)? {
            // Ignore failures as we don't want to crash the entire pipeline,
            // and in most cases, these artifacts will just be overwritten
            // on the next hydration anyways!
            let _ = fs::remove(output);
        }

        Ok(())
    }

    /// Return true if the workspace-relative path is an output,
    /// or is within an output directory.
    pub fn is_output_path(&self, path: &WorkspaceRelativePath) -> miette::Result<bool> {
        if self
            .output_files
            .keys()
            .any(|output| path.starts_with(output))
        {
            return Ok(true);
        }

        Ok(!self.output_globs.is_empty()
            && GlobSet::new_cached(self.get_output_globs())?.matches(path.as_str()))
    }

    /// Return true if the task is a "build" type.
    pub fn is_build_type(&self) -> bool {
        matches!(self.type_of, TaskType::Build) || self.has_outputs()
    }

    /// Return true if the task has been expanded.
    pub fn is_expanded(&self) -> bool {
        self.state.expanded
    }

    /// Return true if an internal task.
    pub fn is_internal(&self) -> bool {
        self.options.internal
    }

    /// Return true if an interactive task.
    pub fn is_interactive(&self) -> bool {
        self.options.interactive
    }

    /// Return true if the task has been restricted to other operating
    /// systems (via the `os` option), and must not run on the current one.
    pub fn is_excluded_from_current_os(&self) -> bool {
        self.options
            .os
            .as_ref()
            .is_some_and(|os_list| !os_list.iter().any(|os| os.is_current_system()))
    }

    /// Return true if the task is a "no operation" and does nothing.
    pub fn is_no_op(&self) -> bool {
        (self.command == "nop" || self.command == "noop" || self.command == "no-op")
            && self.script.is_none()
    }

    /// Return true if the task is a "run" type.
    pub fn is_run_type(&self) -> bool {
        matches!(self.type_of, TaskType::Run)
    }

    /// Return true of the task will run in the system toolchain.
    pub fn is_system_toolchain(&self) -> bool {
        self.toolchains.is_empty() || self.toolchains.len() == 1 && self.toolchains[0] == "system"
    }

    /// Return true if the task is a "test" type.
    pub fn is_test_type(&self) -> bool {
        matches!(self.type_of, TaskType::Test)
    }

    /// Return true if a persistently running task.
    pub fn is_persistent(&self) -> bool {
        self.options.persistent
    }

    /// Return true if the task should run, whether in a CI environment or not.
    pub fn should_run(&self, in_ci: bool) -> bool {
        if in_ci {
            return match self.options.run_in_ci {
                TaskOptionRunInCI::Skip => false,
                TaskOptionRunInCI::Enabled(state) => state,
                _ => true,
            };
        }

        !matches!(self.options.run_in_ci, TaskOptionRunInCI::Only)
    }

    /// Convert the task into a fragment.
    pub fn to_fragment(&self) -> TaskFragment {
        TaskFragment {
            target: self.target.clone(),
            toolchains: self.toolchains.clone(),
        }
    }
}

impl Default for Task {
    fn default() -> Self {
        Self {
            command: TaskArg::new("noop"),
            args: vec![],
            checks: vec![],
            deps: vec![],
            description: None,
            env: EnvMap::default(),
            id: Id::default(),
            inputs: vec![],
            input_env: FxHashSet::default(),
            input_files: FxHashMap::default(),
            input_globs: FxHashMap::default(),
            options: TaskOptions::default(),
            outputs: vec![],
            output_files: FxHashMap::default(),
            output_globs: FxHashMap::default(),
            preset: None,
            script: None,
            state: TaskState::default(),
            tags: vec![],
            target: Target::default(),
            toolchains: vec![Id::raw("system")],
            type_of: TaskType::default(),
        }
    }
}

impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.target)
    }
}

cacheable!(
    /// Fragment of a task including important fields.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct TaskFragment {
        /// Target of the task.
        pub target: Target,

        /// Toolchains the task belongs to.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub toolchains: Vec<Id>,
    }
);

impl AsRef<str> for TaskFragment {
    fn as_ref(&self) -> &str {
        self.target.as_str()
    }
}
