use moon_action::Operation;
use moon_action_context::TargetState;
use moon_app_context::AppContext;
use moon_cache_item::cache_item;
use moon_env_var::DotEnvVars;
use moon_hash::Digest;
use moon_task::Task;

cache_item!(
    pub struct TaskRunCacheState {
        pub exit_code: i32,
        pub hash: String,
        pub last_run_time: u128,
        pub output_globs_hash: String,
        pub target: String,
    }
);

#[derive(Default)]
pub struct TaskRunState {
    /// The digest of our internal fingerprint. This is separate from the action
    /// digest as this implementation is not Bazel compatible.
    pub digest: Digest,

    /// Parsed `.env` file variables from hashing, reused by `CommandBuilder`.
    pub env_files: Option<DotEnvVars>,

    /// The last operation that was executed.
    pub operation: Operation,

    /// The final state of the target, for use within the action context.
    pub target: Option<TargetState>,

    /// Whether the outputs of the previous run, with the same hash, were reused.
    pub reused_previous_outputs: bool,

    /// Read and write states for the local/remote caches.
    pub local_cache_readable: bool,
    pub local_cache_writable: bool,
    pub remote_cache_readable: bool,
    pub remote_cache_writable: bool,
}

impl TaskRunState {
    pub fn new(app_context: &AppContext, task: &Task) -> Self {
        let remote_enabled = app_context.cache_engine.actions_storage.is_remote_enabled();

        Self {
            local_cache_readable: app_context.cache_engine.is_readable()
                && task.options.cache.is_local_enabled(),
            local_cache_writable: app_context.cache_engine.is_writable()
                && task.options.cache.is_local_enabled(),
            remote_cache_readable: app_context.cache_engine.is_readable()
                && task.options.cache.is_remote_enabled()
                && remote_enabled,
            remote_cache_writable: app_context.cache_engine.is_writable()
                && task.options.cache.is_remote_enabled()
                && remote_enabled,
            ..Default::default()
        }
    }
}
