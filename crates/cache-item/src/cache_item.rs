use crate::cache_mode::get_cache_mode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use starbase_utils::fs::FsError;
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
                Ok(content) => {
                    debug!(
                        cache = ?path,
                        "Cache hit, reading item",
                    );

                    data = json::parse(content)?;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    debug!(
                        cache = ?path,
                        "Cache miss, item does not exist",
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

            json::write_file(&self.path, &self.data, false)?;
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
