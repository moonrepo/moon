use moon_async_utils::run_pooled_blocking_tasks;
use moon_common::path::{WorkspaceRelativePath, WorkspaceRelativePathBuf};
use starbase_utils::fs::FsError;
use starbase_utils::hash;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tracing::{debug, trace};

/// A file modified this close to when it was hashed may be modified again
/// without its modification time changing, on file systems with coarse
/// timestamps (FAT, HFS+, ext3), so its hash is never memoized. This is
/// the same "racily clean" rule that Git applies to its index.
const RACY_WINDOW: Duration = Duration::from_secs(2);

#[derive(Debug)]
struct MemoEntry {
    len: u64,
    modified: Option<SystemTime>,
    hash: String,
}

#[derive(Default)]
struct FileMemo {
    entries: scc::HashMap<PathBuf, Arc<Mutex<Option<MemoEntry>>>>,
}

impl FileMemo {
    // Only hold the map guard while finding the slot. Lock the individual
    // path before stat so waiters observe edits made during the first read.
    fn with_entry<T>(&self, path: &Path, f: impl FnOnce(&mut Option<MemoEntry>) -> T) -> T {
        let slot = self
            .entries
            .read_sync(path, |_, slot| Arc::clone(slot))
            .unwrap_or_else(|| {
                Arc::clone(self.entries.entry_sync(path.to_owned()).or_default().get())
            });
        let mut entry = slot.lock().unwrap();
        let result = f(&mut entry);

        // Don't retain slots for missing, skipped, failed or recently edited
        // files. The map and this worker must be the only remaining owners.
        if entry.is_none() {
            self.entries
                .remove_if_sync(path, |slot| Arc::strong_count(slot) == 2);
        }

        result
    }
}

/// Hashes file contents on the blocking thread pool, and memoizes the
/// hashes for the lifetime of the process. A memoized hash is only reused
/// while the file's size and modification time are unchanged, so tasks
/// that share inputs (the same project's `build`, `test`, and `lint`, or
/// workspace-wide files like lockfiles) only read each file once.
#[derive(Default)]
pub struct FileHasher {
    memo: Arc<FileMemo>,
}

impl FileHasher {
    pub async fn hash_files(
        &self,
        root: &Path,
        files: &[WorkspaceRelativePathBuf],
    ) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>> {
        self.hash_files_with_filter(root, files.to_vec(), |_, _| Ok(true))
            .await
    }

    /// Validate candidates on the blocking pool using the same metadata as the
    /// hash memo. The filter sees missing paths and directories too, but only
    /// regular files it accepts are opened.
    pub async fn hash_files_with_filter<F>(
        &self,
        root: &Path,
        files: Vec<WorkspaceRelativePathBuf>,
        filter: F,
    ) -> miette::Result<BTreeMap<WorkspaceRelativePathBuf, String>>
    where
        F: Fn(&WorkspaceRelativePath, Option<&Metadata>) -> miette::Result<bool>
            + Send
            + Sync
            + 'static,
    {
        debug!("Hashing {} files", files.len());

        let root = root.to_owned();
        let memo = Arc::clone(&self.memo);
        let mut map = BTreeMap::new();

        run_pooled_blocking_tasks(
            files,
            move |rel_file| {
                let path = rel_file.to_logical_path(&root);

                memo.with_entry(&path, |entry| {
                    let metadata = std::fs::metadata(&path).ok();

                    if !filter(rel_file, metadata.as_ref())? {
                        return Ok(None);
                    }

                    let Some(metadata) = metadata.filter(Metadata::is_file) else {
                        return Ok(None);
                    };

                    // Report input validation errors before any read errors.
                    Ok(Some((rel_file.clone(), hash_file(&path, &metadata, entry))))
                })
            },
            |hashed| {
                if let Some((rel_file, hash)) = hashed {
                    map.insert(rel_file, hash?);
                }

                Ok(())
            },
        )
        .await?;

        Ok(map)
    }

    /// The number of files with a memoized hash.
    pub fn memoized_count(&self) -> usize {
        self.memo.entries.len()
    }
}

impl fmt::Debug for FileHasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileHasher")
            .field("memoized", &self.memo.entries.len())
            .finish()
    }
}

fn hash_file(
    path: &Path,
    metadata: &Metadata,
    entry: &mut Option<MemoEntry>,
) -> miette::Result<String> {
    let len = metadata.len();
    let modified = metadata.modified().ok();

    if let Some(cached) = entry
        && cached.len == len
        && cached.modified == modified
    {
        trace!(path = ?path, hash = cached.hash, "Reusing memoized file hash");

        return Ok(cached.hash.clone());
    }

    *entry = None;

    let file = File::open(path).map_err(|error| FsError::Read {
        path: path.to_owned(),
        error: Box::new(error),
    })?;

    let hashed_at = SystemTime::now();
    let hash = hash::sha256::from_reader(file)?;

    let racy = modified.is_none_or(|modified| {
        hashed_at
            .duration_since(modified)
            .is_ok_and(|age| age < RACY_WINDOW)
    });

    if !racy {
        *entry = Some(MemoEntry {
            len,
            modified,
            hash: hash.clone(),
        });
    }

    Ok(hash)
}
