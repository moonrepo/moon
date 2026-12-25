use crate::merging::MergeStrategy;
use crate::shapes::{FilePath, GlobPath, OneOrMany};
use crate::{config_enum, config_struct, config_unit_enum, config_untagged_enum, generate_switch};
use schematic::{Config, ConfigEnum, ValidateError, validate};
use std::env::consts;

fn validate_env_override<C>(
    value: &PartialTaskOptionEnvOverride,
    _options: &PartialTaskOptionsConfig,
    _ctx: &C,
    _finalize: bool,
) -> Result<(), ValidateError> {
    if let PartialTaskOptionEnvOverride::Keys(keys) = value {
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
    #[derive(Config)]
    pub enum TaskOptionAffectedFilesPattern {
        /// Passed as command line arguments.
        Args,
        /// Passed as environment variables.
        Env,
        /// Passed as command line arguments and environment variables.
        #[serde(untagged)]
        #[setting(default = true)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionAffectedFilesPattern);

config_struct!(
    /// Expanded information about affected files handling.
    #[derive(Config)]
    pub struct TaskOptionAffectedFilesConfig {
        /// A list of glob patterns to filter the affected files list before
        /// passing to the task as arguments or environment variables. Globs
        /// must start with `**` to match against absolute paths.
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

fn validate_lock_permits<C>(
    value: &u8,
    _lock: &PartialTaskOptionLock,
    _ctx: &C,
    _finalize: bool,
) -> Result<(), ValidateError> {
    if *value == 0 {
        return Err(ValidateError::new("a semaphore requires at least 1 permit"));
    }

    Ok(())
}

config_unit_enum!(
    /// The scope in which a file lock is shared between moon processes.
    #[derive(ConfigEnum, Default)]
    pub enum TaskOptionLockScope {
        /// All moon processes running in the workspace.
        #[default]
        Workspace,
        /// All moon processes running in the repository,
        /// including its other worktrees.
        Repository,
    }
);

config_enum!(
    /// The type of locking mechanism for task synchronization.
    #[derive(Config)]
    #[serde(tag = "type")]
    pub enum TaskOptionLock {
        /// A file system lock that only allows 1 concurrent holder,
        /// across all moon processes running in the workspace,
        /// or in the repository (based on its scope).
        File {
            /// Unique name of the lock.
            #[setting(required, validate = validate::not_empty)]
            name: String,

            /// The scope in which the lock is shared. Defaults to `workspace`.
            scope: TaskOptionLockScope,
        },
        /// An in-memory mutex lock that only allows 1 concurrent holder,
        /// within the current moon process.
        Mutex {
            /// Unique name of the lock.
            #[setting(required, validate = validate::not_empty)]
            name: String,
        },
        /// An in-memory semaphore lock that allows 1 or more concurrent holders,
        /// within the current moon process.
        Semaphore {
            /// Unique name of the lock.
            #[setting(required, validate = validate::not_empty)]
            name: String,

            /// The number of concurrent holders allowed. Defaults to 8.
            #[setting(default = 8, validate = validate_lock_permits)]
            permits: u8,
        },
    }
);

impl TaskOptionLock {
    pub fn get_name(&self) -> &str {
        match self {
            Self::File { name, .. } => name,
            Self::Mutex { name } => name,
            Self::Semaphore { name, .. } => name,
        }
    }

    pub fn get_type(&self) -> &str {
        match self {
            Self::File { .. } => "file",
            Self::Mutex { .. } => "mutex",
            Self::Semaphore { .. } => "semaphore",
        }
    }
}

config_enum!(
    /// The environment in which to apply task caching.
    #[derive(Config)]
    pub enum TaskOptionCache {
        /// Only cache locally.
        Local,
        /// Only cache remotely.
        Remote,
        /// Cache both locally and remotely.
        #[setting(default = true)]
        #[serde(untagged)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionCache);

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
    #[derive(Config)]
    pub enum TaskOptionEnvFile {
        /// Uses an `.env` file in the project root.
        Enabled(bool),
        /// An explicit path to an `.env` file.
        File(FilePath),
        /// A list of explicit `.env` file paths.
        Files(Vec<FilePath>),
    }
);

config_untagged_enum!(
    /// Which task environment variables override system environment variables.
    #[derive(Config)]
    pub enum TaskOptionEnvOverride {
        /// All variables, or none.
        Enabled(bool),
        /// Only the listed variables.
        Keys(Vec<String>),
    }
);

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

config_unit_enum!(
    /// How a failure of the task affects the action pipeline.
    #[derive(ConfigEnum)]
    pub enum TaskOptionOnFailure {
        /// Allow the task to fail without failing the entire action pipeline.
        Allow,
        /// Expect the task to fail, and fail the entire action pipeline if it
        /// passes. The task is never cached.
        Expect,
    }
);

// Only needed to derive `TaskOptionOnFailureConfig`, where the field is required.
// It's not a `#[default]`, as that would document `allow` as the default value.
#[allow(clippy::derivable_impls)]
impl Default for TaskOptionOnFailure {
    fn default() -> Self {
        Self::Allow
    }
}

fn validate_on_failure_exit_codes<C>(
    codes: &[u8],
    config: &PartialTaskOptionOnFailureConfig,
    _ctx: &C,
    finalize: bool,
) -> Result<(), ValidateError> {
    // Defaults to an empty list when finalizing
    if codes.is_empty() && finalize {
        return Ok(());
    }

    if config.type_of == Some(TaskOptionOnFailure::Expect) {
        return Err(ValidateError::new(
            "exit codes are only supported when the type is allow",
        ));
    }

    if codes.is_empty() {
        return Err(ValidateError::new("at least 1 exit code is required"));
    }

    if codes.contains(&0) {
        return Err(ValidateError::new(
            "an exit code of 0 is not a failure, and cannot be allowed",
        ));
    }

    Ok(())
}

config_struct!(
    /// Expanded information about how a failure of the task affects the
    /// action pipeline.
    #[derive(Config)]
    pub struct TaskOptionOnFailureConfig {
        /// When the type is `allow`, only allow the task to fail with one of
        /// these exit codes (1-255). Any other failure, including a timeout,
        /// fails the action pipeline. When not defined, all failures are allowed.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[setting(validate = validate_on_failure_exit_codes)]
        pub exit_codes: Vec<u8>,

        /// How a failure of the task affects the action pipeline.
        #[serde(rename = "type")]
        #[setting(required)]
        pub type_of: TaskOptionOnFailure,
    }
);

config_untagged_enum!(
    /// How a failure of the task affects the action pipeline, optionally
    /// limited to specific exit codes.
    #[derive(Config)]
    pub enum TaskOptionOnFailureEntry {
        Type(TaskOptionOnFailure),

        #[setting(nested)]
        Object(TaskOptionOnFailureConfig),
    }
);

impl TaskOptionOnFailureEntry {
    pub fn get_type(&self) -> TaskOptionOnFailure {
        match self {
            Self::Type(type_of) => *type_of,
            Self::Object(config) => config.type_of,
        }
    }

    /// Return the exit codes that the task is limited to fail with.
    /// When empty, the failure is not limited to specific exit codes.
    pub fn get_exit_codes(&self) -> &[u8] {
        match self {
            Self::Type(_) => &[],
            Self::Object(config) => &config.exit_codes,
        }
    }
}

impl From<TaskOptionOnFailure> for TaskOptionOnFailureEntry {
    fn from(type_of: TaskOptionOnFailure) -> Self {
        Self::Type(type_of)
    }
}

config_enum!(
    /// The pattern in which to run the task automatically in CI.
    #[derive(Config)]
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
        #[setting(default = true)]
        #[serde(untagged)]
        Enabled(bool),
    }
);

generate_switch!(TaskOptionRunInCI);

config_unit_enum!(
    /// The style in which task output will be printed to the console.
    #[derive(ConfigEnum, Default)]
    pub enum TaskOutputStyle {
        #[default]
        Buffer,
        BufferOnlyFailure,
        Hash,
        None,
        Stream,
    }
);

config_unit_enum!(
    /// The operating system in which to only run this task on.
    #[derive(ConfigEnum)]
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
    #[derive(ConfigEnum, Default)]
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
    #[derive(ConfigEnum, Default)]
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
    #[derive(ConfigEnum, Default)]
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
    pub struct TaskOptionsConfig {
        /// The pattern in which affected files will be passed to the task.
        #[setting(nested)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub affected_files: Option<TaskOptionAffectedFilesEntry>,

        /// Cache the run and `outputs` of the task for incremental builds.
        /// Defaults to `true`, but is disabled by the `server` and `utility` presets.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cache: Option<TaskOptionCache>,

        /// A custom key to include in the cache hashing process. Can be
        /// used to invalidate local and remote caches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cache_key: Option<String>,

        /// Lifetime to cache the task itself, in the format of "1h", "30m", etc.
        /// If not defined, caches live forever, or until inputs change.
        /// @since 1.29.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cache_lifetime: Option<String>,

        /// Loads and sets environment variables from the `.env` file(s) when
        /// running the task.
        #[setting(nested)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub env_file: Option<TaskOptionEnvFile>,

        /// Override system environment variables with the task's `env`, instead
        /// of only setting them when missing. When a list of variable names,
        /// only those variables will be overridden.
        /// @since 2.6.0
        #[setting(nested, validate = validate_env_override)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub env_override: Option<TaskOptionEnvOverride>,

        /// Automatically infer inputs from file groups or environment variables
        /// that were utilized within `command`, `script`, `args`, and `env`.
        /// @since 1.31.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub infer_inputs: Option<bool>,

        /// Marks the task as interactive, so that it will run in isolation,
        /// and have direct access to stdin.
        /// @since 1.12.0
        #[setting(validate = validate_interactive)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub interactive: Option<bool>,

        /// Marks the task as internal, which disables it from being ran
        /// from the command line, but can still be depended on by other tasks.
        /// @since 1.23.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub internal: Option<bool>,

        /// Acquires a lock on a virtual resource before running the task,
        /// limiting how many tasks that use the same resource (lock name)
        /// can run concurrently. Replaces the `mutex` option.
        /// @since 3.0.0
        #[setting(nested)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub lock: Option<TaskOptionLock>,

        /// The default strategy to use when merging `args`, `checks`, `deps`,
        /// `env`, `inputs`, `outputs`, `tags`, and `toolchains` with an inherited
        /// task. Can be overridden with the other field-specific merge options.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge: Option<MergeStrategy>,

        /// The strategy to use when merging `args` with an inherited task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_args: Option<MergeStrategy>,

        /// The strategy to use when merging `checks` with an inherited task.
        /// @since 2.4.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_checks: Option<MergeStrategy>,

        /// The strategy to use when merging `deps` with an inherited task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_deps: Option<MergeStrategy>,

        /// The strategy to use when merging `env` with an inherited task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_env: Option<MergeStrategy>,

        /// The strategy to use when merging `inputs` with an inherited task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_inputs: Option<MergeStrategy>,

        /// The strategy to use when merging `outputs` with an inherited task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_outputs: Option<MergeStrategy>,

        /// The strategy to use when merging `tags` with an inherited task.
        /// @since 2.3.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_tags: Option<MergeStrategy>,

        /// The strategy to use when merging `toolchains` with an inherited task.
        /// @since 2.0.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_toolchains: Option<MergeStrategy>,

        /// How a failure of the task affects the action pipeline. When `allow`,
        /// the task can fail without failing the pipeline, optionally only when
        /// it fails with one of the configured `exitCodes`. When `expect`, the
        /// task must fail, and fails the pipeline if it passes, which is useful
        /// for checks that are known to be broken, and should be re-enabled once
        /// fixed. An expected failure is never cached.
        /// @since 3.0.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[setting(nested)]
        pub on_failure: Option<TaskOptionOnFailureEntry>,

        /// The operating system in which to only run this task on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub os: Option<OneOrMany<TaskOperatingSystem>>,

        /// The style in which task output will be printed to the console.
        #[setting(env = "MOON_OUTPUT_STYLE")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub output_style: Option<TaskOutputStyle>,

        /// Marks the task as persistent (continuously running). This is ideal
        /// for watchers, servers, or never-ending processes.
        /// @since 1.6.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub persistent: Option<bool>,

        /// Marks the task with a certain priority, which determines the order
        /// in which it is ran within the action pipeline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub priority: Option<TaskPriority>,

        /// The number of times a failing task will be retried to succeed.
        #[setting(env = "MOON_RETRY_COUNT")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub retry_count: Option<u8>,

        /// Runs direct task dependencies (via `deps`) in parallel. Defaults to `true`.
        /// When disabled, they run in sequential order, and each dependency's own
        /// dependency subtree is also ordered, so that transitive dependencies run
        /// after the preceding direct dependency.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub run_deps_in_parallel: Option<bool>,

        /// Whether to run the task in CI or not, when executing `moon ci`,
        /// `moon check`, or `moon run`.
        #[serde(default, rename = "runInCI", skip_serializing_if = "Option::is_none")]
        pub run_in_ci: Option<TaskOptionRunInCI>,

        /// Runs the task automatically when executing `moon sync`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub run_in_sync_phase: Option<bool>,

        /// Runs the task from the workspace root, instead of the project root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub run_from_workspace_root: Option<bool>,

        /// Runs the task within a shell. When disabled, runs the task directly
        /// while relying on native `PATH` resolution. Defaults to `true`, and is
        /// always enabled for tasks that use `script`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub shell: Option<bool>,

        /// The maximum time in seconds that a task can run before being cancelled,
        /// up to 1 week (604800). A value of `0` disables the timeout, which can
        /// be used to remove an inherited timeout.
        #[setting(validate = validate_timeout)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub timeout: Option<u64>,

        /// The shell to run the task in when on a Unix-based machine.
        /// @since 1.21.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub unix_shell: Option<TaskUnixShell>,

        /// The shell to run the task in when on a Windows machine.
        /// @since 1.21.0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub windows_shell: Option<TaskWindowsShell>,
    }
);
