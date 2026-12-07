use crate::merging::MergeStrategy;
use crate::shapes::{FilePath, GlobPath, OneOrMany};
use crate::{config_enum, config_struct, config_unit_enum, config_untagged_enum, generate_switch};
use schematic::schema::{StringType, UnionType};
use schematic::{Config, ConfigEnum, Schema, SchemaBuilder, Schematic, ValidateError};
use std::env::consts;

fn validate_env_override<C>(
    value: &TaskOptionEnvOverride,
    _options: &PartialTaskOptionsConfig,
    _ctx: &C,
    _finalize: bool,
) -> Result<(), ValidateError> {
    if let TaskOptionEnvOverride::Keys(keys) = value {
        for key in keys {
            if key.is_empty() {
                return Err(ValidateError::new(
                    "an empty variable name is not supported",
                ));
            }

            if key.eq_ignore_ascii_case("PATH") {
                return Err(ValidateError::new(
                    "PATH cannot be overridden, as it would remove toolchain paths",
                ));
            }
        }
    }

    Ok(())
}

/// The maximum time in seconds that a task can run (1 week).
pub const MAX_TASK_TIMEOUT: u64 = 604_800;

fn validate_timeout<C>(
    value: &u64,
    _options: &PartialTaskOptionsConfig,
    _ctx: &C,
    _finalize: bool,
) -> Result<(), ValidateError> {
    if *value > MAX_TASK_TIMEOUT {
        return Err(ValidateError::new(format!(
            "a timeout of {value} seconds is greater than the maximum of {MAX_TASK_TIMEOUT} seconds (1 week)"
        )));
    }

    Ok(())
}

fn validate_interactive<C>(
    enabled: &bool,
    options: &PartialTaskOptionsConfig,
    _ctx: &C,
    _finalize: bool,
) -> Result<(), ValidateError> {
    if *enabled && options.persistent.is_some_and(|v| v) {
        return Err(ValidateError::new(
            "an interactive task cannot be persistent",
        ));
    }

    Ok(())
}

config_enum!(
    /// The pattern in which affected files will be passed to the affected task.
    #[serde(expecting = "expected `args`, `env`, or a boolean")]
    pub enum TaskOptionAffectedFilesPattern {
        /// Passed as command line arguments.
        Args,
        /// Passed as environment variables.
        Env,
        /// Passed as command line arguments and environment variables.
        #[serde(untagged)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionAffectedFilesPattern, ["args", "env"]);

impl Default for TaskOptionAffectedFilesPattern {
    fn default() -> Self {
        Self::Enabled(true)
    }
}

config_struct!(
    /// Expanded information about affected files handling.
    #[derive(Config)]
    pub struct TaskOptionAffectedFilesConfig {
        /// A list of glob patterns to filter the affected files list before
        /// passing to the task as arguments or environment variables. Globs
        /// must start with `**` to match against absolute paths.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub filter: Vec<GlobPath>,

        /// When matching affected files, ignore the project boundary and include
        /// workspace relative files. Otherwise, only files within the project are matched.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ignore_project_boundary: Option<bool>,

        /// The pattern in which affected files will be passed to the affected task.
        pub pass: TaskOptionAffectedFilesPattern,

        /// When there are no affected files after matching, use the
        /// task's inputs instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pass_inputs_when_no_match: Option<bool>,

        /// When there are no affected files after matching and filtering,
        /// use `.` instead of an empty value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[setting(default = true)]
        pub pass_dot_when_no_results: Option<bool>,
    }
);

config_untagged_enum!(
    #[derive(Config)]
    pub enum TaskOptionAffectedFilesEntry {
        Pattern(TaskOptionAffectedFilesPattern),

        #[setting(nested)]
        Object(TaskOptionAffectedFilesConfig),
    }
);

config_enum!(
    /// The environment in which to apply task caching.
    #[serde(expecting = "expected `local`, `remote`, or a boolean")]
    pub enum TaskOptionCache {
        /// Only cache locally.
        Local,
        /// Only cache remotely.
        Remote,
        /// Cache both locally and remotely.
        #[serde(untagged)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionCache, ["local", "remote"]);

impl TaskOptionCache {
    pub fn is_local_enabled(&self) -> bool {
        matches!(self, Self::Enabled(true) | Self::Local)
    }

    pub fn is_remote_enabled(&self) -> bool {
        matches!(self, Self::Enabled(true) | Self::Remote)
    }
}

config_untagged_enum!(
    /// The pattern in which a task is dependent on a `.env` file.
    pub enum TaskOptionEnvFile {
        /// Uses an `.env` file in the project root.
        Enabled(bool),
        /// An explicit path to an `.env` file.
        File(FilePath),
        /// A list of explicit `.env` file paths.
        Files(Vec<FilePath>),
    }
);

impl Schematic for TaskOptionEnvFile {
    fn schema_name() -> Option<String> {
        Some("TaskOptionEnvFile".into())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        schema.union(UnionType::new_any([
            schema.infer::<bool>(),
            schema.infer::<String>(),
            schema.infer::<Vec<String>>(),
        ]))
    }
}

config_untagged_enum!(
    /// Which task environment variables override system environment variables.
    pub enum TaskOptionEnvOverride {
        /// All variables, or none.
        Enabled(bool),
        /// Only the listed variables.
        Keys(Vec<String>),
    }
);

impl Default for TaskOptionEnvOverride {
    fn default() -> Self {
        Self::Enabled(false)
    }
}

impl TaskOptionEnvOverride {
    /// Whether the task's value for the variable should override the system's.
    /// `PATH` is never overridden, as it would remove toolchain paths.
    pub fn should_override(&self, key: &str) -> bool {
        if key.eq_ignore_ascii_case("PATH") {
            return false;
        }

        match self {
            Self::Enabled(enabled) => *enabled,
            Self::Keys(keys) => keys.iter().any(|k| k == key),
        }
    }
}

impl Schematic for TaskOptionEnvOverride {
    fn schema_name() -> Option<String> {
        Some("TaskOptionEnvOverride".into())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        schema.union(UnionType::new_any([
            schema.infer::<bool>(),
            schema.infer::<Vec<String>>(),
        ]))
    }
}

config_enum!(
    /// The pattern in which to run the task automatically in CI.
    #[serde(expecting = "expected `always`, `affected`, `only`, `skip`, or a boolean")]
    pub enum TaskOptionRunInCI {
        /// Always run, regardless of affected status.
        Always,
        /// Only run if affected by changed files.
        Affected,
        /// Only run in CI and not locally if affected by changed files.
        Only,
        /// Skip running in CI but run locally and allow task relationships to be valid.
        Skip,
        /// Either affected, or don't run at all.
        #[serde(untagged)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionRunInCI, ["always", "affected", "only", "skip"]);

config_unit_enum!(
    /// The style in which task output will be printed to the console.
    #[derive(ConfigEnum)]
    pub enum TaskOutputStyle {
        #[default]
        Buffer,
        BufferOnlyFailure,
        Hash,
        None,
        Stream,
    }
);

config_enum!(
    /// The operating system in which to only run this task on.
    #[derive(ConfigEnum, Copy)]
    pub enum TaskOperatingSystem {
        Linux,
        #[serde(alias = "mac")]
        Macos,
        #[serde(alias = "win")]
        Windows,
    }
);

impl TaskOperatingSystem {
    pub fn is_current_system(&self) -> bool {
        let os = consts::OS;

        match self {
            Self::Linux => os == "linux" || os.ends_with("bsd"),
            Self::Macos => os == "macos",
            Self::Windows => os == "windows",
        }
    }
}

config_unit_enum!(
    /// The priority levels a task can be bucketed into when running
    /// in the action pipeline.
    #[derive(ConfigEnum)]
    pub enum TaskPriority {
        Critical = 0,
        High = 1,
        #[default]
        Normal = 2,
        Low = 3,
    }
);

impl TaskPriority {
    pub fn get_level(&self) -> u8 {
        *self as u8
    }
}

config_unit_enum!(
    /// A list of available shells on Unix.
    #[derive(ConfigEnum)]
    pub enum TaskUnixShell {
        #[default]
        Bash,
        Elvish,
        Fish,
        Ion,
        Murex,
        #[serde(alias = "nushell")]
        Nu,
        #[serde(alias = "powershell")]
        Pwsh,
        Sh,
        Xonsh,
        Zsh,
    }
);

config_unit_enum!(
    /// A list of available shells on Windows.
    #[derive(ConfigEnum)]
    pub enum TaskWindowsShell {
        Bash,
        Elvish,
        Fish,
        Murex,
        #[serde(alias = "nushell")]
        Nu,
        #[default]
        Pwsh,
        #[serde(rename = "powershell")]
        PowerShell,
        Xonsh,
    }
);

config_struct!(
    /// Options to control task inheritance, execution, and more.
    #[derive(Config)]
    #[serde(default)]
    pub struct TaskOptionsConfig {
        /// The pattern in which affected files will be passed to the task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub affected_files: Option<TaskOptionAffectedFilesEntry>,

        /// Allow the task to fail without failing the entire action pipeline.
        /// @since 1.13.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub allow_failure: Option<bool>,

        /// Cache the `outputs` of the task for incremental builds.
        /// Defaults to `true` if outputs are configured for the task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cache: Option<TaskOptionCache>,

        /// A custom key to include in the cache hashing process. Can be
        /// used to invalidate local and remote caches.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cache_key: Option<String>,

        /// Lifetime to cache the task itself, in the format of "1h", "30m", etc.
        /// If not defined, caches live forever, or until inputs change.
        /// @since 1.29.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cache_lifetime: Option<String>,

        /// Relative weight (cost) of the task when partitioning across CI jobs
        /// (`--job` / `--job-total`). Heavier groups are assigned first onto the
        /// least-loaded job. A value of `0` marks the task as cheap or per-job,
        /// allowing it to be excluded when grouping shared dependencies.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub ci_weight: Option<u64>,

        /// Loads and sets environment variables from the `.env` file(s) when
        /// running the task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub env_file: Option<TaskOptionEnvFile>,

        /// Override system environment variables with the task's `env`, instead
        /// of only setting them when missing. When a list of variable names,
        /// only those variables will be overridden.
        /// @since 2.6.0
        #[setting(validate = validate_env_override)]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub env_override: Option<TaskOptionEnvOverride>,

        /// Expect the task to fail, and fail the entire action pipeline if it
        /// passes. Useful for checks that are known to be broken, which should
        /// be re-enabled once fixed. The task is never cached.
        /// @since 2.6.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub expect_failure: Option<bool>,

        /// Automatically infer inputs from file groups or environment variables
        /// that were utilized within `command`, `script`, `args`, and `env`.
        /// @since 1.31.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub infer_inputs: Option<bool>,

        /// Marks the task as interactive, so that it will run in isolation,
        /// and have direct access to stdin.
        /// @since 1.12.0
        #[setting(validate = validate_interactive)]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub interactive: Option<bool>,

        /// Marks the task as internal, which disables it from being ran
        /// from the command line, but can still be depended on by other tasks.
        /// @since 1.23.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub internal: Option<bool>,

        /// The default strategy to use when merging `args`, `deps`, `env`,
        /// `inputs`, or `outputs` with an inherited task. Can be overridden
        /// with the other field-specific merge options.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge: Option<MergeStrategy>,

        /// The strategy to use when merging `args` with an inherited task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_args: Option<MergeStrategy>,

        /// The strategy to use when merging `checks` with an inherited task.
        /// @since 2.4.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_checks: Option<MergeStrategy>,

        /// The strategy to use when merging `deps` with an inherited task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_deps: Option<MergeStrategy>,

        /// The strategy to use when merging `env` with an inherited task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_env: Option<MergeStrategy>,

        /// The strategy to use when merging `inputs` with an inherited task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_inputs: Option<MergeStrategy>,

        /// The strategy to use when merging `outputs` with an inherited task.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_outputs: Option<MergeStrategy>,

        /// The strategy to use when merging `tags` with an inherited task.
        /// @since 2.3.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_tags: Option<MergeStrategy>,

        /// The strategy to use when merging `toolchains` with an inherited task.
        /// @since 2.0.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub merge_toolchains: Option<MergeStrategy>,

        /// Creates an exclusive lock on a virtual resource, preventing other
        /// tasks using the same resource from running concurrently.
        /// @since 1.24.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub mutex: Option<String>,

        /// The operating system in which to only run this task on.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub os: Option<OneOrMany<TaskOperatingSystem>>,

        /// The style in which task output will be printed to the console.
        #[setting(env = "MOON_OUTPUT_STYLE")]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub output_style: Option<TaskOutputStyle>,

        /// Marks the task as persistent (continuously running). This is ideal
        /// for watchers, servers, or never-ending processes.
        /// @since 1.6.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub persistent: Option<bool>,

        /// Marks the task with a certain priority, which determines the order
        /// in which it is ran within the action pipeline.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub priority: Option<TaskPriority>,

        /// The number of times a failing task will be retried to succeed.
        #[setting(env = "MOON_RETRY_COUNT")]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub retry_count: Option<u8>,

        /// Runs direct task dependencies (via `deps`) in sequential order.
        /// Each dependency's own dependency subtree is also ordered, so that
        /// transitive dependencies run after the preceding direct dependency.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub run_deps_in_parallel: Option<bool>,

        /// Whether to run the task in CI or not, when executing `moon ci`,
        /// `moon check`, or `moon run`.
        #[serde(rename = "runInCI", skip_serializing_if = "Option::is_none")]
        pub run_in_ci: Option<TaskOptionRunInCI>,

        /// Runs the task automatically when executing `moon sync`.
        pub run_in_sync_phase: Option<bool>,

        /// Runs the task from the workspace root, instead of the project root.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub run_from_workspace_root: Option<bool>,

        /// Runs the task within a shell. When not defined, runs the task
        /// directly while relying on native `PATH` resolution.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub shell: Option<bool>,

        /// The maximum time in seconds that a task can run before being cancelled,
        /// up to 1 week (604800). A value of `0` disables the timeout, which can
        /// be used to remove an inherited timeout.
        #[setting(validate = validate_timeout)]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub timeout: Option<u64>,

        /// The shell to run the task in when on a Unix-based machine.
        /// @since 1.21.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub unix_shell: Option<TaskUnixShell>,

        /// The shell to run the task in when on a Windows machine.
        /// @since 1.21.0
        #[serde(skip_serializing_if = "Option::is_none")]
        pub windows_shell: Option<TaskWindowsShell>,
    }
);
