use crate::cache_mode::get_cache_mode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use starbase_utils::fs::{self, FsError};
use starbase_utils::json;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tracing::debug;

pub struct CacheItem<T: Default + DeserializeOwned + Serialize> {
    pub data: T,
    pub path: PathBuf,
}

impl<T: Default + DeserializeOwned + Serialize> CacheItem<T> {
    pub fn load<P: AsRef<Path>>(path: P) -> miette::Result<CacheItem<T>> {
        let mut path = path.as_ref().to_path_buf();
        path.set_extension("json");

        let mut data = T::default();

        if get_cache_mode().is_readable() {
            // Read without checking that it exists first, as most items do
            match std::fs::read_to_string(&path) {
                Ok(content) => match json::parse(content) {
                    Ok(item) => {
                        debug!(
                            cache = ?path,
                            "Cache hit, reading item",
                        );

                        data = item;
                    }
                    // The file may have been partially written, so start over
                    // instead of failing until it's manually deleted
                    Err(error) => {
                        debug!(
                            cache = ?path,
                            "Cache miss, item is invalid: {error}",
                        );
                    }
                },
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    debug!(
                        cache = ?path,
                        "Cache miss, item does not exist",
                    );
                }
                Err(error) if error.kind() == ErrorKind::InvalidData => {
                    debug!(
                        cache = ?path,
                        "Cache miss, item is invalid: {error}",
                    );
                }
                Err(error) => {
                    return Err(FsError::Read {
                        path,
                        error: Box::new(error),
                    }
                    .into());
                }
            }
        } else {
            debug!(
                cache = ?path,
                "Cache is not readable, skipping checks",
            );
        }

        Ok(CacheItem { data, path })
    }

    pub fn save(&self) -> miette::Result<()> {
        if get_cache_mode().is_writable() {
            debug!(
                cache = ?self.path,
                "Writing cache item",
            );

            // Write to a temporary file and rename it, so that being interrupted
            // never leaves a partial file. This doesn't use `write_file_atomic`,
            // as it syncs to disk, which takes ~10ms per file on macOS, and an
            // invalid file is treated as missing when loading
            let temp_path = self.get_dir().join(fs::file_name_atomic(&self.path));

            let result = fs::write_file(&temp_path, json::format(&self.data, false)?)
                .and_then(|_| fs::rename(&temp_path, &self.path));

            if result.is_err() {
                let _ = fs::remove_file(&temp_path);
            }

            result?;
        } else {
            debug!(
                cache = ?self.path,
                "Cache is not writeable, skipping save",
            );
        }

        Ok(())
    }

    pub fn get_dir(&self) -> &Path {
        self.path.parent().unwrap()
    }
}
