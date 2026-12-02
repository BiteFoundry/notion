pub mod db;
pub mod notion;

use std::{
    ops::Deref,
    path::{Path, PathBuf},
    sync::MutexGuard,
};

use anyhow::Result;
use bitefoundry_sqlite::{
    is_corruption_error, quarantine_corrupt_db, FtsTokenizer, ReadConnGuard, SqlitePool,
};
use rusqlite::Connection;

#[derive(Clone)]
pub struct Storage {
    pool: SqlitePool,
    tokenizer: FtsTokenizer,
    path: Option<PathBuf>,
}

pub(crate) enum StorageReader<'a> {
    Pooled(ReadConnGuard<'a>),
    Writer(MutexGuard<'a, Connection>),
}

impl Deref for StorageReader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Pooled(guard) => guard,
            Self::Writer(guard) => guard,
        }
    }
}

impl Storage {
    pub fn open(path: &Path) -> Result<Self> {
        match Self::open_once(path) {
            Err(err) if is_corruption_error(&err) && path.exists() => {
                let backup = quarantine_corrupt_db(path).map_err(|_| err)?;
                eprintln!("Quarantined corrupt SQLite DB at {}", backup.display());
                Self::open_once(path)
            }
            result => result,
        }
    }

    fn open_once(path: &Path) -> Result<Self> {
        let pool = SqlitePool::open(path)?;
        let tokenizer = {
            let mut conn = pool.write_conn();
            db::init_schema(&mut conn, false)?
        };
        Ok(Self {
            pool,
            tokenizer,
            path: Some(path.to_path_buf()),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let pool = SqlitePool::open_in_memory()?;
        let tokenizer = {
            let mut conn = pool.write_conn();
            db::init_schema(&mut conn, true)?
        };
        Ok(Self {
            pool,
            tokenizer,
            path: None,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn uses_trigram(&self) -> bool {
        self.tokenizer == FtsTokenizer::Trigram
    }

    pub(crate) fn fts_tokenizer(&self) -> FtsTokenizer {
        self.tokenizer
    }

    pub(crate) fn writer(&self) -> MutexGuard<'_, Connection> {
        self.pool.write_conn()
    }

    pub(crate) fn reader(&self) -> StorageReader<'_> {
        match self.pool.read_conn() {
            Ok(guard) => StorageReader::Pooled(guard),
            Err(_) => StorageReader::Writer(self.pool.write_conn()),
        }
    }

    /// Runs a blocking SQLite operation on Tokio's blocking thread pool so async workers
    /// (HTTP API, MCP, CLI) never stall on database I/O or lock contention.
    pub async fn blocking<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&Storage) -> Result<R> + Send + 'static,
        R: Send + 'static,
    {
        let st = self.clone();
        tokio::task::spawn_blocking(move || f(&st))
            .await
            .map_err(|err| anyhow::anyhow!("SQLite worker task failed: {err}"))?
    }

    pub fn shrink_memory(&self) {
        let _ = self.pool.shrink_memory();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_quarantines_corrupt_cache_and_initializes_new_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let corrupt = [0; 4096];
        std::fs::write(&path, corrupt).unwrap();

        let storage = Storage::open(&path).unwrap();
        assert!(storage.list_databases("default").unwrap().is_empty());
        let backup = dir
            .path()
            .read_dir()
            .unwrap()
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("cache.db.corrupt-")
            })
            .expect("corrupt cache backup");
        assert_eq!(std::fs::read(backup.path()).unwrap(), corrupt);
    }

    #[test]
    fn open_does_not_quarantine_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        std::fs::create_dir(&path).unwrap();

        let err = Storage::open(&path).err().expect("SQLite open failure");
        assert!(!is_corruption_error(&err));
        assert!(path.is_dir());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
