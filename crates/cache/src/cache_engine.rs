use crate::hash_engine::HashEngine;
use crate::state_engine::StateEngine;
use crate::{merge_clean_results, resolve_path};
use miette::IntoDiagnostic;
use moon_cache_item::*;
use moon_cache_storage::{CacheContext, Storage};
use moon_common::path::{WorkspaceRelativePathBuf, encode_component};
use moon_env_var::GlobalEnvBag;
use moon_hash::{ContentHash, ContentHasher, Digest};
use moon_time::parse_duration;
use serde::Serialize;
use serde::de::DeserializeOwned;
use starbase_utils::fs::{FileLock, RemoveDirContentsResult};
use starbase_utils::{fs, json};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{debug, instrument};

const MAX_HASH_CONCURRENCY: usize = 16;

fn default_hash_concurrency() -> usize {
    std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .clamp(1, MAX_HASH_CONCURRENCY)
}

#[derive(Debug)]
pub struct CacheEngine {
    /// The `.moon/cache` directory relative to workspace root.
    /// Contains cached items pertaining to runs and processes.
    pub cache_dir: PathBuf,

    /// Manages reading and writing of content hashable items.
    pub hash: HashEngine,

    /// Manages states of projects, tasks, tools, and more.
    pub state: StateEngine,

    /// A content-addressable storage with multiple backends.
    pub storage: Storage,

    /// A temporary directory for random artifacts.
    pub temp_dir: PathBuf,

    #[allow(dead_code)]
    context: CacheContext,
    mode: CacheMode,
    forced_mode: RwLock<Option<CacheMode>>,
    hash_concurrency: usize,
    hash_semaphore: Arc<Semaphore>,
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

        let hash = HashEngine::new(dir)?;
        let hash_concurrency = default_hash_concurrency();

        Ok(CacheEngine {
            hash,
            state: StateEngine::new(dir)?,
            storage: Storage::new(context.clone()),
            temp_dir: dir.join("temp"),
            cache_dir: dir.to_owned(),
            mode: get_cache_mode(),
            forced_mode: RwLock::new(None),
            hash_concurrency,
            hash_semaphore: Arc::new(Semaphore::new(hash_concurrency)),
            context,
        })
    }

    pub fn force_mode(&self, mode: CacheMode) {
        let _ = self.forced_mode.write().unwrap().insert(mode);

        GlobalEnvBag::instance().set("MOON_CACHE", mode.to_string());
    }

    pub fn cache<T>(&self, path: impl AsRef<OsStr>) -> miette::Result<CacheItem<T>>
    where
        T: Default + DeserializeOwned + Serialize,
    {
        CacheItem::<T>::load(self.resolve_path(path))
    }

    #[instrument(skip(self))]
    pub async fn clean_stale_cache(
        &self,
        lifetime: &str,
        all: bool,
    ) -> miette::Result<(usize, u64)> {
        let duration = self.parse_lifetime(lifetime)?;

        debug!(
            "Cleaning up and deleting stale cached artifacts older than \"{}\"",
            lifetime
        );

        let mut result = RemoveDirContentsResult {
            files_deleted: 0,
            bytes_saved: 0,
        };

        let locks_dir = self.cache_dir.join("locks");
        let mut dirs = vec![&self.hash.hashes_dir, &self.hash.outputs_dir, &locks_dir];

        if all {
            dirs.push(&self.state.states_dir);
            dirs.push(&self.temp_dir);
        }

        for dir in dirs {
            result = merge_clean_results(result, fs::remove_dir_stale_contents(dir, duration)?);
        }

        if all {
            let storage_result = self.storage.clean(duration).await?;

            result.files_deleted += storage_result.blobs_removed;
            result.bytes_saved += storage_result.bytes_saved;
        }

        debug!(
            "Deleted {} artifacts and saved {} bytes",
            result.files_deleted, result.bytes_saved
        );

        Ok((result.files_deleted, result.bytes_saved))
    }

    pub fn create_lock<T: AsRef<str>>(&self, name: T) -> miette::Result<FileLock> {
        let mut name = encode_component(name.as_ref());

        if !name.ends_with(".lock") {
            name.push_str(".lock");
        }

        let mut guard = fs::lock_file(self.cache_dir.join("locks").join(name))?;
        guard.remove_on_unlock();

        Ok(guard)
    }

    pub async fn hash_files(
        &self,
        root: &Path,
        files: &[WorkspaceRelativePathBuf],
    ) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>> {
        debug!("Hashing {} files", files.len());

        let mut map = BTreeMap::new();

        if files.is_empty() {
            return Ok(map);
        }

        // Batch files and bound blocking concurrency via a shared semaphore so
        // hashing many inputs does not exhaust OS file descriptor limits (EMFILE).
        let chunk_size = files.len().div_ceil(self.hash_concurrency * 4).max(1);
        let mut set = JoinSet::<miette::Result<Vec<(WorkspaceRelativePathBuf, String)>>>::new();

        for chunk in files.chunks(chunk_size) {
            let permit = self
                .hash_semaphore
                .clone()
                .acquire_owned()
                .await
                .into_diagnostic()?;

            let batch: Vec<(PathBuf, WorkspaceRelativePathBuf)> = chunk
                .iter()
                .map(|file| (file.to_logical_path(root), file.clone()))
                .collect();

            set.spawn_blocking(move || {
                let _permit = permit;
                let mut hashed = Vec::with_capacity(batch.len());

                for (abs_file, rel_file) in batch {
                    // File may have been deleted since we were given the path,
                    // or may be a directory, so check before hashing
                    if !abs_file.is_file() {
                        continue;
                    }

                    let hash = ContentHash::hash_file(&abs_file)?;

                    hashed.push((rel_file, hash.to_string()));
                }

                Ok(hashed)
            });
        }

        while let Some(result) = set.join_next().await {
            for (file, hash) in result.into_diagnostic()?? {
                map.insert(file, hash);
            }
        }

        Ok(map)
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

        // If the hash manifest exists, then it has ran before,
        // otherwise run and write the manifest
        if !self.storage.has_hash_manifest(&digest).await {
            let result = op(digest.hash.as_str()).await?;

            self.storage.store_hash_manifest_with_hasher(hasher).await?;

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
