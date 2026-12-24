use crate::file_hasher::FileHasher;
use crate::state_engine::StateEngine;
use crate::{merge_clean_results, resolve_path};
use moon_cache_item::*;
use moon_cache_storage::{ActionsStorage, CacheContext, ObjectsStorage};
use moon_common::path::{WorkspaceRelativePathBuf, encode_component};
use moon_env_var::GlobalEnvBag;
use moon_hash::{ContentHash, ContentHasher, Digest};
use moon_time::parse_duration;
use serde::Serialize;
use starbase_utils::fs::{FileLock, RemoveDirContentsResult};
use starbase_utils::{fs, json};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tracing::{debug, instrument};

#[derive(Debug)]
struct CompletedSweep {
    finished_at: Instant,
    lifetime: Duration,
}

impl CompletedSweep {
    fn covers(&self, lifetime: Duration) -> bool {
        lifetime >= self.lifetime
            && self.finished_at.elapsed() < lifetime.min(Duration::from_secs(3600))
    }
}

#[derive(Debug)]
pub struct CacheEngine {
    /// A content-addressable storage with local and remote backends,
    /// for caching action/task manifests and blobs.
    pub actions_storage: ActionsStorage,

    /// The `.moon/cache` directory relative to workspace root.
    /// Contains cached items pertaining to runs and processes.
    pub cache_dir: PathBuf,

    /// Hashes file contents, and memoizes them for the process.
    pub file_hasher: FileHasher,

    /// A key-value storage with a local backend for caching objects,
    /// hashes, states, and more.
    pub objects_storage: ObjectsStorage,

    /// Manages states of projects, tasks, tools, and more.
    pub state: StateEngine,

    /// A temporary directory for random artifacts.
    pub temp_dir: PathBuf,

    context: CacheContext,
    mode: CacheMode,
    forced_mode: RwLock<Option<CacheMode>>,

    // A daemon shares one engine per cache root across pipeline requests.
    last_auto_sweep: Mutex<Option<CompletedSweep>>,
}

impl CacheEngine {
    pub fn new(context: CacheContext) -> miette::Result<CacheEngine> {
        let dir = &context.cache_dir;
        let cache_tag = dir.join("CACHEDIR.TAG");

        debug!(
            cache_dir = ?dir,
            "Creating cache engine",
        );

        fs::create_dir_all(dir)?;

        // Create a cache directory tag
        if !cache_tag.exists() {
            fs::write_file(
                cache_tag,
                r#"Signature: 8a477f597d28d172789f06886806bc55
# This file is a cache directory tag created by moon.
# For information see https://bford.info/cachedir"#,
            )?;
        }

        // Remove directories from the legacy tarball-based cache, as task
        // outputs and hash fingerprints now live in the CAS. Failures are ignored,
        // as another process may be removing them at the same time.
        for legacy_dir in [dir.join("hashes"), dir.join("outputs")] {
            if legacy_dir.exists() {
                debug!(dir = ?legacy_dir, "Removing legacy cache directory");

                if let Err(error) = fs::remove_dir_all(&legacy_dir) {
                    debug!(
                        dir = ?legacy_dir,
                        "Failed to remove legacy cache directory: {error}"
                    );
                }
            }
        }

        Ok(CacheEngine {
            file_hasher: FileHasher::default(),
            state: StateEngine::new(dir)?,
            actions_storage: ActionsStorage::new(context.clone()),
            objects_storage: ObjectsStorage::new(context.clone()),
            temp_dir: dir.join("temp"),
            cache_dir: dir.to_owned(),
            mode: get_cache_mode(),
            forced_mode: RwLock::new(None),
            last_auto_sweep: Mutex::new(None),
            context,
        })
    }

    pub fn force_mode(&self, mode: CacheMode) {
        let _ = self.forced_mode.write().unwrap().insert(mode);

        GlobalEnvBag::instance().set("MOON_CACHE", mode.to_string());
    }

    /// Explicit cleanup always runs immediately. Without a daemon, pipelines
    /// request only the lock and temp pass.
    #[instrument(skip(self))]
    pub async fn clean_stale_cache(
        &self,
        lifetime: &str,
        all: bool,
    ) -> miette::Result<(usize, u64)> {
        let (stats, _) = self.clean(self.parse_lifetime(lifetime)?, all).await?;

        Ok((stats.files_deleted, stats.bytes_saved))
    }

    /// Schedule a full sweep after a successful pipeline in the daemon.
    #[instrument(skip(self))]
    pub async fn clean_stale_cache_after_run(
        &self,
        lifetime: &str,
    ) -> miette::Result<(usize, u64)> {
        let lifetime = self.parse_lifetime(lifetime)?;

        // Decide after acquiring the lock so overlapping pipelines can share
        // the last successful sweep. Size budgets still apply to every run.
        let mut last = self.last_auto_sweep.lock().await;
        let sweep = self.context.cache_config.cas.max_size.is_some()
            || !last
                .as_ref()
                .is_some_and(|previous| previous.covers(lifetime));

        if sweep {
            // Cancellation or a failed backend must leave the next run eligible.
            *last = None;
        }

        let (stats, complete) = self.clean(lifetime, sweep).await?;

        if sweep && complete {
            *last = Some(CompletedSweep {
                finished_at: Instant::now(),
                lifetime,
            });
        }

        Ok((stats.files_deleted, stats.bytes_saved))
    }

    async fn clean(
        &self,
        lifetime: Duration,
        all: bool,
    ) -> miette::Result<(RemoveDirContentsResult, bool)> {
        debug!(?lifetime, all, "Cleaning stale cached artifacts");

        let mut result = fs::remove_dir_stale_contents(self.cache_dir.join("locks"), lifetime)?;
        result = merge_clean_results(
            result,
            fs::remove_dir_stale_contents(&self.temp_dir, lifetime)?,
        );
        let mut complete = true;

        if all {
            result = merge_clean_results(
                result,
                fs::remove_dir_stale_contents(&self.state.states_dir, lifetime)?,
            );

            for storage_result in [
                self.actions_storage.clean(lifetime).await?,
                self.objects_storage.clean(lifetime).await?,
            ] {
                result.files_deleted += storage_result.blobs_removed;
                result.bytes_saved += storage_result.bytes_saved;
                complete &= storage_result.failed_backends == 0;
            }
        }

        debug!(
            "Deleted {} artifacts and saved {} bytes",
            result.files_deleted, result.bytes_saved
        );

        Ok((result, complete))
    }

    pub fn create_lock<T: AsRef<str>>(&self, name: T) -> miette::Result<FileLock> {
        let mut guard = fs::lock_file(self.get_lock_path(name.as_ref()))?;
        guard.remove_on_unlock();

        Ok(guard)
    }

    /// Like [`CacheEngine::create_lock`], but waits for the lock on a blocking
    /// thread, instead of blocking the async runtime.
    pub async fn create_lock_async<T: AsRef<str>>(&self, name: T) -> miette::Result<FileLock> {
        let mut guard = FileLock::new_async(self.get_lock_path(name.as_ref())).await?;
        guard.remove_on_unlock();

        Ok(guard)
    }

    /// Like [`CacheEngine::create_lock_async`], but the lock is shared by all
    /// worktrees of the repository, instead of only being held in this workspace.
    pub async fn create_shared_lock_async<T: AsRef<str>>(
        &self,
        name: T,
    ) -> miette::Result<FileLock> {
        let mut guard = FileLock::new_async(self.get_shared_lock_path(name.as_ref())).await?;
        guard.remove_on_unlock();

        Ok(guard)
    }

    pub fn get_lock_path(&self, name: &str) -> PathBuf {
        self.cache_dir.join("locks").join(encode_lock_name(name))
    }

    pub fn get_shared_lock_path(&self, name: &str) -> PathBuf {
        self.context.locks_shared_dir.join(encode_lock_name(name))
    }

    /// Return the directory for locks that are shared by all worktrees of a
    /// repository. It lives in the moon home directory, keyed by the repository
    /// root, so that unrelated repositories don't share locks.
    pub fn get_locks_shared_dir(
        home_cache_dir: &Path,
        repository_root: &Path,
    ) -> miette::Result<PathBuf> {
        // Worktrees may resolve the root through a different link than the
        // base checkout, so compare the real path
        let root = std::fs::canonicalize(repository_root)
            .unwrap_or_else(|_| repository_root.to_path_buf());
        let hash = ContentHash::hash_bytes(root.to_string_lossy().as_bytes())?;

        Ok(home_cache_dir.join("locks").join(&hash[0..16]))
    }

    pub async fn hash_files(
        &self,
        root: &Path,
        files: &[WorkspaceRelativePathBuf],
    ) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>> {
        self.file_hasher.hash_files(root, files).await
    }

    pub fn write<K, T>(&self, path: K, data: &T) -> miette::Result<()>
    where
        K: AsRef<OsStr>,
        T: ?Sized + Serialize,
    {
        let path = self.resolve_path(path);

        debug!(cache = ?path, "Writing cache");

        // This purposefully ignores the cache mode and always writes!
        json::write_file(path, &data, false)?;

        Ok(())
    }

    pub async fn execute_if_changed<K, T, F, R>(
        &self,
        label: K,
        fingerprint: T,
        op: F,
    ) -> miette::Result<Option<R>>
    where
        K: AsRef<str>,
        T: Serialize,
        F: AsyncFnOnce(&str) -> miette::Result<R>,
    {
        let mut hasher = ContentHasher::new(label.as_ref());
        hasher.hash_content(fingerprint)?;

        let digest = Digest::from_hasher(&mut hasher)?;

        // If the hash fingerprint exists, then it has ran before,
        // otherwise run and write the fingerprint
        if !self.objects_storage.has_hash_fingerprint(&digest).await {
            let result = op(digest.hash.as_str()).await?;

            self.objects_storage
                .store_hash_fingerprint_with_hasher(hasher)
                .await?;

            return Ok(Some(result));
        }

        Ok(None)
    }

    pub fn parse_lifetime(&self, lifetime: &str) -> miette::Result<Duration> {
        parse_duration(lifetime).map_err(|error| miette::miette!("Invalid lifetime: {error}"))
    }

    pub fn resolve_path(&self, path: impl AsRef<OsStr>) -> PathBuf {
        resolve_path(&self.cache_dir, path)
    }

    pub fn is_readable(&self) -> bool {
        self.get_mode().is_readable()
    }

    pub fn is_read_only(&self) -> bool {
        self.get_mode().is_read_only()
    }

    pub fn is_writable(&self) -> bool {
        self.get_mode().is_writable()
    }

    pub fn is_write_only(&self) -> bool {
        self.get_mode().is_write_only()
    }

    fn get_mode(&self) -> CacheMode {
        if let Ok(lock) = self.forced_mode.read()
            && let Some(mode) = &*lock
        {
            return *mode;
        }

        self.mode
    }
}

fn encode_lock_name(name: &str) -> String {
    let mut name = encode_component(name);

    if !name.ends_with(".lock") {
        name.push_str(".lock");
    }

    name
}
