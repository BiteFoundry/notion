pub mod db;
pub mod notion;

use std::{
    ops::Deref,
    path::{Path, PathBuf},
    sync::MutexGuard,
};

use anyhow::Result;
use bitefoundry_sqlite::{FtsTokenizer, ReadConnGuard, SqlitePool};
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
