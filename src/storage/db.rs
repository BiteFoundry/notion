//! Standalone Notion SQLite WAL + FTS5 schema initialization backed by [`bitefoundry_sqlite`].

use anyhow::{Context, Result};
use bitefoundry_sqlite::{
    apply_reader_pragmas, apply_writer_pragmas, column_exists, ensure_fts5_table, run_migrations,
    set_user_version, table_exists, user_version, FtsTokenizer, SqlitePoolConfig,
};
use rusqlite::{Connection, Transaction};

const SCHEMA_USER_VERSION_UNICODE61: i64 = 26;
const SCHEMA_USER_VERSION_TRIGRAM: i64 = 27;
/// Caches below this version predate the rowid-mirrored `pages_fts` layout.
const FTS_ROWID_USER_VERSION: i64 = 24;

const REQUIRED_TABLES: &[&str] = &[
    "pages_fts",
    "pages",
    "databases",
    "blocks",
    "block_children_fetched",
    "comments",
    "block_owners",
];

const PAGES_FTS_COLUMNS: &[&str] = &[
    "page_id UNINDEXED",
    "workspace_id UNINDEXED",
    "item_type UNINDEXED",
    "title",
    "plain_text",
    "properties_summary",
];

/// Initializes SQLite WAL PRAGMAs, Notion workspace-scoped tables, indexes, and `pages_fts`.
/// Returns `true` if `pages_fts` uses the `trigram` tokenizer, `false` if using `unicode61`.
pub fn init_connection(conn: &mut Connection, is_memory: bool) -> Result<bool> {
    apply_writer_pragmas(conn, &SqlitePoolConfig::default())
        .context("Failed to configure SQLite PRAGMAs")?;
    Ok(init_schema(conn, is_memory)? == FtsTokenizer::Trigram)
}

/// Initializes Notion workspace-scoped tables, additive column migrations, and `pages_fts`
/// on a connection whose WAL PRAGMAs were already configured by [`bitefoundry_sqlite::SqlitePool`].
pub fn init_schema(conn: &mut Connection, is_memory: bool) -> Result<FtsTokenizer> {
    let prev_user_version = if !is_memory {
        let ver = user_version(conn).unwrap_or(0);
        if (ver == SCHEMA_USER_VERSION_TRIGRAM || ver == SCHEMA_USER_VERSION_UNICODE61)
            && REQUIRED_TABLES
                .iter()
                .all(|t| table_exists(conn, t).unwrap_or(false))
        {
            return Ok(if ver == SCHEMA_USER_VERSION_TRIGRAM {
                FtsTokenizer::Trigram
            } else {
                FtsTokenizer::Unicode61
            });
        }
        ver
    } else {
        0
    };

    conn.execute_batch(SCHEMA_DDL)
        .context("Failed to create Notion SQLite schema")?;

    // Additive migrations for pre-v14 databases: preserves all cached pages, blocks, comments, and FTS rows.
    ensure_column_exists(conn, "pages", "created_by", "TEXT")?;
    ensure_column_exists(conn, "pages", "last_edited_by", "TEXT")?;
    ensure_column_exists(conn, "pages", "detail_synced_edited_time", "TEXT")?;
    ensure_column_exists(conn, "pages", "body_synced_edited_time", "TEXT")?;
    if ensure_column_exists(conn, "pages", "comments_error", "TEXT")? {
        // Older caches stored unavailable comments as an empty list. Recheck those
        // pages on their first online read and leave cached content available offline.
        conn.execute_batch(
            "UPDATE pages SET detail_synced_edited_time = NULL
             WHERE detail_synced_edited_time IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM comments
                 WHERE comments.workspace_id = pages.workspace_id AND comments.page_id = pages.id
             )",
        )?;
    }
    if ensure_column_exists(
        conn,
        "pages",
        "comments_fetched",
        "INTEGER NOT NULL DEFAULT 0",
    )? {
        conn.execute_batch(
            "UPDATE pages SET comments_fetched = 1
             WHERE detail_synced_edited_time IS NOT NULL OR EXISTS (
                 SELECT 1 FROM comments
                 WHERE comments.workspace_id = pages.workspace_id AND comments.page_id = pages.id
             );
             UPDATE pages SET comments_fetched = 2, detail_synced_edited_time = NULL
             WHERE (SELECT COUNT(*) FROM comments
                    WHERE comments.workspace_id = pages.workspace_id AND comments.page_id = pages.id) >= 2000;",
        )?;
    }

    let tokenizer = ensure_fts5_table(conn, "pages_fts", PAGES_FTS_COLUMNS, None, None)
        .context("Failed to create pages_fts FTS5 virtual table")?;

    if !is_memory {
        if prev_user_version < FTS_ROWID_USER_VERSION {
            run_migrations(conn, &[(FTS_ROWID_USER_VERSION, migrate_v24_fts_rowid)])?;
        }
        let target_version = match tokenizer {
            FtsTokenizer::Trigram => SCHEMA_USER_VERSION_TRIGRAM,
            FtsTokenizer::Unicode61 => SCHEMA_USER_VERSION_UNICODE61,
        };
        set_user_version(conn, target_version).context("Failed to set SQLite user_version")?;
    }

    Ok(tokenizer)
}

/// Configures a read-only WAL reader connection for concurrent UI reads.
pub fn init_reader_connection(conn: &Connection) -> Result<()> {
    apply_reader_pragmas(conn, &SqlitePoolConfig::default())
        .context("Failed to configure SQLite reader PRAGMAs")
}

pub fn shrink_connection_memory(conn: &Connection) {
    let _ = conn.execute_batch("PRAGMA shrink_memory;");
}

/// Migrate pre-v24 caches so `pages_fts.rowid` mirrors `pages.rowid * 2` and
/// `databases.rowid * 2 + 1`, enabling O(log N) `WHERE rowid = ?1` FTS5 deletes.
fn migrate_v24_fts_rowid(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "
        DELETE FROM pages_fts;
        INSERT INTO pages_fts (rowid, page_id, workspace_id, item_type, title, plain_text, properties_summary)
        SELECT rowid * 2, id, workspace_id, 'page', title, plain_text, properties_summary
        FROM pages WHERE archived = 0;
        INSERT INTO pages_fts (rowid, page_id, workspace_id, item_type, title, plain_text, properties_summary)
        SELECT rowid * 2 + 1, id, workspace_id, 'database', title, description, ''
        FROM databases WHERE archived = 0;
        ",
    )
    .context("Failed to migrate pages_fts to rowid-indexed layout")
}

fn ensure_column_exists(
    conn: &Connection,
    table: &str,
    column: &str,
    col_type: &str,
) -> Result<bool> {
    if column_exists(conn, table, column)? {
        return Ok(false);
    }
    conn.execute_batch(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {col_type};"
    ))
    .with_context(|| format!("Failed to add column {table}.{column}"))?;
    Ok(true)
}

const SCHEMA_DDL: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    icon TEXT,
    bot_id TEXT,
    bot_name TEXT,
    auth_mode TEXT NOT NULL DEFAULT 'integration',
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pages (
    id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    parent_type TEXT NOT NULL DEFAULT 'workspace',
    parent_id TEXT,
    title TEXT NOT NULL,
    icon TEXT,
    cover_url TEXT,
    url TEXT NOT NULL DEFAULT '',
    archived INTEGER NOT NULL DEFAULT 0,
    is_favorite INTEGER NOT NULL DEFAULT 0,
    properties_json TEXT NOT NULL DEFAULT '{}',
    properties_summary TEXT NOT NULL DEFAULT '',
    plain_text TEXT NOT NULL DEFAULT '',
    created_time TEXT,
    last_edited_time TEXT,
    created_by TEXT,
    last_edited_by TEXT,
    detail_synced_edited_time TEXT,
    body_synced_edited_time TEXT,
    comments_error TEXT,
    comments_fetched INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT,
    PRIMARY KEY (workspace_id, id)
);

CREATE INDEX IF NOT EXISTS idx_pages_ws_parent
    ON pages(workspace_id, parent_type, parent_id);
CREATE INDEX IF NOT EXISTS idx_pages_ws_edited
    ON pages(workspace_id, last_edited_time DESC);
CREATE INDEX IF NOT EXISTS idx_pages_ws_title
    ON pages(workspace_id, title COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS databases (
    id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    parent_type TEXT NOT NULL DEFAULT 'workspace',
    parent_id TEXT,
    title TEXT NOT NULL,
    icon TEXT,
    description TEXT NOT NULL DEFAULT '',
    schema_json TEXT NOT NULL DEFAULT '{}',
    url TEXT NOT NULL DEFAULT '',
    archived INTEGER NOT NULL DEFAULT 0,
    is_favorite INTEGER NOT NULL DEFAULT 0,
    last_edited_time TEXT,
    synced_at TEXT,
    PRIMARY KEY (workspace_id, id)
);

CREATE INDEX IF NOT EXISTS idx_databases_ws_edited
    ON databases(workspace_id, last_edited_time DESC);

CREATE TABLE IF NOT EXISTS blocks (
    id TEXT NOT NULL,
    page_id TEXT NOT NULL,
    parent_block_id TEXT,
    workspace_id TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    block_type TEXT NOT NULL,
    content_json TEXT NOT NULL,
    plain_text TEXT NOT NULL DEFAULT '',
    has_children INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, id)
);

CREATE INDEX IF NOT EXISTS idx_blocks_page_pos
    ON blocks(workspace_id, page_id, position ASC);
CREATE INDEX IF NOT EXISTS idx_blocks_ws_parent
    ON blocks(workspace_id, parent_block_id);
CREATE INDEX IF NOT EXISTS idx_blocks_ws_type
    ON blocks(workspace_id, block_type);

CREATE TABLE IF NOT EXISTS block_children_fetched (
    workspace_id TEXT NOT NULL,
    parent_id TEXT NOT NULL,
    PRIMARY KEY (workspace_id, parent_id)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS comments (
    id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    page_id TEXT NOT NULL,
    discussion_id TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL,
    body TEXT NOT NULL,
    rich_text_json TEXT NOT NULL DEFAULT '[]',
    created_time TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (workspace_id, id)
);

CREATE INDEX IF NOT EXISTS idx_comments_page_time
    ON comments(workspace_id, page_id, created_time ASC);

CREATE TABLE IF NOT EXISTS sync_cursors (
    scope_key TEXT PRIMARY KEY,
    cursor TEXT,
    last_synced_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS block_owners (
    workspace_id TEXT NOT NULL,
    block_id TEXT NOT NULL,
    owner_page_id TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, block_id)
);
";
