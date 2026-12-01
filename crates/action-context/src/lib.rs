use moon_affected::Affected;
use moon_cache::CacheEngine;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_config::{TaskOptionLock, TaskOutputStyle};
use moon_target::{Target, TargetLocator};
use rustc_hash::{FxHashMap, FxHashSet};
use scc::hash_map::Entry;
use serde::{Deserialize, Serialize};
use starbase_utils::fs::FileLock;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

pub enum TargetLockGuard {
    File(FileLock),
    Mutex(OwnedMutexGuard<()>),
    Semaphore(OwnedSemaphorePermit),
}

#[derive(Clone, Debug)]
pub enum TargetLock {
    File(String),
    Mutex(Arc<Mutex<()>>),
    Semaphore(Arc<Semaphore>),
}

impl TargetLock {
    pub async fn lock(&self, cache_engine: &CacheEngine) -> miette::Result<TargetLockGuard> {
        match self {
            TargetLock::File(name) => Ok(TargetLockGuard::File(cache_engine.create_lock(name)?)),
            TargetLock::Mutex(mutex) => {
                Ok(TargetLockGuard::Mutex(mutex.clone().lock_owned().await))
            }
            TargetLock::Semaphore(semaphore) => Ok(TargetLockGuard::Semaphore(
                semaphore.clone().acquire_owned().await.unwrap(),
            )),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "state", content = "hash", rename_all = "kebab-case")]
pub enum TargetState {
    Passed(String), // hash
    Passthrough,    // no hash (cache off)
    Failed,
    Skipped,                    // skipped due to dependency failure
    SkippedConditional(String), // skipped because conditions passed
    SkippedOs,                  // skipped because for another operating system
}

impl TargetState {
    pub fn from_hash(hash: Option<&str>) -> Self {
        match hash {
            Some(hash) => TargetState::Passed(hash.to_string()),
            None => TargetState::Passthrough,
        }
    }

    pub fn is_complete(&self) -> bool {
        matches!(
            self,
            TargetState::Passed(_)
                | TargetState::Passthrough
                | TargetState::SkippedConditional(_)
                | TargetState::SkippedOs
        )
    }

    pub fn is_skipped(&self) -> bool {
        matches!(
            self,
            TargetState::Skipped | TargetState::SkippedConditional(_) | TargetState::SkippedOs
        )
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionContext {
    /// Cancelled when the pipeline is aborted (because an action failed),
    /// so that tasks that have yet to run their command don't.
    /// @mutable
    #[serde(skip)]
    pub abort_token: CancellationToken,

    /// Projects and tasks that are affected (via `--affected`).
    pub affected: Option<Affected>,

    /// Cancelled when the pipeline is interrupted (by a signal, like Ctrl+C),
    /// so that tasks that have yet to run their command don't.
    /// @mutable
    #[serde(skip)]
    pub cancel_token: CancellationToken,

    /// Targets that are depended on to run *after* another task
    /// (a `cleanup` dependency).
    #[serde(skip)]
    pub cleanup_targets: FxHashSet<Target>,

    /// Initial target locators passed to `moon run`, `moon ci`, etc.
    pub initial_targets: FxHashSet<TargetLocator>,

    /// Dependency edges that were intentionally ignored by graph options.
    #[serde(default, skip_serializing_if = "FxHashMap::is_empty")]
    pub ignored_dependencies: FxHashMap<Target, FxHashSet<Target>>,

    /// Active locks for tasks to acquire locks against.
    /// @mutable
    #[serde(skip)]
    pub named_locks: scc::HashMap<String, TargetLock>,

    /// Output style passed on the command line (via `--output-style`), which
    /// overrides the `outputStyle` option of every task. Because it was
    /// requested explicitly, it also applies to primary targets.
    pub output_style: Option<TaskOutputStyle>,

    /// Additional arguments passed after `--` to passthrough.
    pub passthrough_args: Vec<String>,

    /// Targets to run after the initial locators have been resolved.
    pub primary_targets: FxHashSet<Target>,

    /// The current state of running tasks (via their target).
    /// @mutable
    pub target_states: scc::HashMap<Target, TargetState>,

    /// Files that have currently been changed.
    pub changed_files: FxHashSet<WorkspaceRelativePathBuf>,

    /// Targets that are depended on to run *alongside* another task
    /// (a `wait` dependency).
    #[serde(skip)]
    pub wait_targets: FxHashSet<Target>,
}

impl ActionContext {
    pub async fn get_or_create_lock(&self, lock: &TaskOptionLock) -> miette::Result<TargetLock> {
        match self
            .named_locks
            .entry_async(lock.get_name().to_owned())
            .await
        {
            Entry::Occupied(entry) => Ok(entry.get().clone()),
            Entry::Vacant(entry) => {
                let lock = match lock {
                    TaskOptionLock::File { name } => TargetLock::File(name.to_owned()),
                    TaskOptionLock::Mutex { .. } => TargetLock::Mutex(Arc::new(Mutex::new(()))),
                    TaskOptionLock::Semaphore { permits, .. } => {
                        TargetLock::Semaphore(Arc::new(Semaphore::new(*permits as usize)))
                    }
                };
                entry.insert_entry(lock.clone());
                Ok(lock)
            }
        }
    }

    pub fn get_target_prefix<T: AsRef<Target>>(&self, target: T) -> String {
        target.as_ref().to_prefix(
            self.primary_targets
                .iter()
                .map(|target| target.id.len())
                .max(),
        )
    }

    pub fn get_target_states(&self) -> FxHashMap<Target, TargetState> {
        let mut map = FxHashMap::default();
        self.target_states.iter_sync(|k, v| {
            map.insert(k.to_owned(), v.to_owned());
            true
        });
        map
    }

    pub fn is_primary_target<T: AsRef<Target>>(&self, target: T) -> bool {
        self.primary_targets.contains(target.as_ref())
    }

    pub fn is_dependency_ignored<T: AsRef<Target>, D: AsRef<Target>>(
        &self,
        target: T,
        dependency: D,
    ) -> bool {
        self.ignored_dependencies
            .get(target.as_ref())
            .is_some_and(|dependencies| dependencies.contains(dependency.as_ref()))
    }

    /// Whether the task must always run its command, instead of being hydrated
    /// from the cache, as another task depends on it running after it (a
    /// `cleanup` dependency), or alongside it (a `wait` dependency).
    pub fn should_always_run<T: AsRef<Target>>(&self, target: T) -> bool {
        let target = target.as_ref();

        self.cleanup_targets.contains(target) || self.wait_targets.contains(target)
    }

    /// Whether the task must not start its command (or another attempt of it),
    /// as the pipeline has been interrupted (a signal), or aborted (an action
    /// failed), and nothing would terminate the process. Cleanup tasks still
    /// run once the pipeline has been aborted, as they clean up after the
    /// tasks that have ran.
    pub fn should_stop<T: AsRef<Target>>(&self, target: T) -> bool {
        self.cancel_token.is_cancelled()
            || (self.abort_token.is_cancelled() && !self.cleanup_targets.contains(target.as_ref()))
    }

    pub fn set_target_state<T: AsRef<Target>>(&self, target: T, state: TargetState) {
        let _ = self
            .target_states
            .insert_sync(target.as_ref().to_owned(), state);
    }

    pub fn should_inherit_args<T: AsRef<Target>>(&self, target: T) -> bool {
        if self.passthrough_args.is_empty() {
            return false;
        }

        let target = target.as_ref();

        // scope:task == scope:task
        if self.primary_targets.contains(target) {
            return true;
        }

        // :task == scope:task
        for other_target in &self.initial_targets {
            if let Ok(task_id) = target.get_task_id()
                && let TargetLocator::Qualified(other_target) = other_target
                && other_target.is_all_task(task_id)
            {
                return true;
            }
        }

        false
    }
}
