use std::collections::{BTreeMap, HashMap};

use rusqlite::params;

use crate::{
    models::{
        NotionBlock, NotionBlockKind, NotionColor, NotionComment, NotionPage, NotionPageDetail,
        NotionPropertyValue, RichTextSpan, SelectOption,
    },
    parser::blocks_to_plain_text,
    storage::Storage,
};

use super::CachedComments;

#[test]
fn unchanged_detail_keeps_the_index_and_detects_missing_or_changed_rows() {
    let storage = Storage::open_in_memory().unwrap();
    let mut detail = NotionPageDetail {
        page: NotionPage {
            id: "poll".into(),
            workspace_id: "ws".into(),
            last_edited_time: Some("2026-11-21T00:00:00Z".into()),
            ..Default::default()
        },
        blocks: vec![NotionBlock {
            id: "parent".into(),
            page_id: "poll".into(),
            has_children: true,
            children: vec![NotionBlock {
                id: "image".into(),
                page_id: "poll".into(),
                parent_block_id: Some("parent".into()),
                block_type: "image".into(),
                kind: NotionBlockKind::Image {
                    url: "https://example.com/first.png".into(),
                    caption: Vec::new(),
                    is_hosted: true,
                },
                ..Default::default()
            }],
            ..Default::default()
        }],
        comments: vec![NotionComment {
            id: "comment".into(),
            page_id: "poll".into(),
            body: "Before".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    detail.page.plain_text = blocks_to_plain_text(&detail.blocks);
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());

    storage
        .writer()
        .execute(
            "UPDATE pages SET synced_at = 'previous' WHERE id = 'poll'",
            [],
        )
        .unwrap();
    assert!(!storage.save_page_detail_if_changed(&detail).unwrap());
    let saved = storage.get_page("ws", "poll").unwrap().unwrap();
    assert_ne!(saved.synced_at.as_deref(), Some("previous"));
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws", "poll")
            .unwrap(),
        detail.page.last_edited_time,
    );

    let NotionBlockKind::Image { url, .. } = &mut detail.blocks[0].children[0].kind else {
        panic!("expected nested image");
    };
    *url = "https://example.com/renewed.png".into();
    detail.page.plain_text = blocks_to_plain_text(&detail.blocks);
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());
    detail.comments[0].body = "Edited comment".into();
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());
    let saved = storage.load_page_detail("ws", "poll").unwrap().unwrap();
    assert_eq!(saved.blocks, detail.blocks);
    assert_eq!(saved.comments, detail.comments);

    storage
        .writer()
        .execute("DELETE FROM blocks WHERE id = 'image'", [])
        .unwrap();
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());
    storage
        .writer()
        .execute("DELETE FROM pages_fts WHERE page_id = 'poll'", [])
        .unwrap();
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());
    storage.invalidate_page_detail("ws", "poll").unwrap();
    assert!(storage.save_page_detail_if_changed(&detail).unwrap());
}

#[test]
fn test_sqlite_fts5_and_korean_short_like_fallback() {
    let storage = Storage::open_in_memory().unwrap();
    let mut props = BTreeMap::new();
    props.insert(
        "Status".into(),
        NotionPropertyValue::Status(Some(SelectOption {
            id: None,
            name: "In Progress".into(),
            color: NotionColor::Blue,
        })),
    );

    let page1 = NotionPage {
        id: "p-1".into(),
        workspace_id: "ws-1".into(),
        parent_type: "workspace".into(),
        parent_id: None,
        title: "Q4 Architecture Review".into(),
        icon: Some("🏛".into()),
        url: "https://notion.so/p-1".into(),
        properties: props,
        plain_text: "Distributed SQLite WAL and FTS5 design".into(),
        last_edited_time: Some("2026-11-20T01:00:00Z".into()),
        ..Default::default()
    };
    let page2 = NotionPage {
        id: "p-2".into(),
        workspace_id: "ws-1".into(),
        parent_type: "workspace".into(),
        parent_id: None,
        title: "주간 회의록".into(),
        icon: Some("📝".into()),
        url: "https://notion.so/p-2".into(),
        plain_text: "기획 논의 및 일정 정리".into(),
        last_edited_time: Some("2026-11-20T02:00:00Z".into()),
        ..Default::default()
    };

    storage.upsert_pages(&[page1, page2]).unwrap();

    // Standard 3+ char FTS5 match
    let hits = storage.search_local("ws-1", "Architecture", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "p-1");

    // Property summary search
    let prop_hits = storage.search_local("ws-1", "In Progress", 10).unwrap();
    assert_eq!(prop_hits.len(), 1);
    assert_eq!(prop_hits[0].id, "p-1");

    // Korean 2-char (<3) LIKE fallback
    let ko2 = storage.search_local("ws-1", "회의", 10).unwrap();
    assert_eq!(ko2.len(), 1);
    assert_eq!(ko2[0].id, "p-2");

    // Korean 1-char (<3) LIKE fallback
    let ko1 = storage.search_local("ws-1", "기", 10).unwrap();
    assert_eq!(ko1.len(), 1);
    assert_eq!(ko1[0].id, "p-2");

    // Nested block tree roundtrip
    let toggle = NotionBlock {
        id: "b-toggle".into(),
        page_id: "p-1".into(),
        block_type: "toggle".into(),
        has_children: true,
        kind: NotionBlockKind::Toggle {
            rich_text: vec![RichTextSpan::plain("Deep Dive")],
            color: NotionColor::Default,
        },
        children: vec![NotionBlock {
            id: "b-child".into(),
            page_id: "p-1".into(),
            parent_block_id: Some("b-toggle".into()),
            block_type: "paragraph".into(),
            kind: NotionBlockKind::Paragraph {
                rich_text: vec![RichTextSpan::plain("Nested detail")],
                color: NotionColor::Default,
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    storage
        .replace_page_blocks("ws-1", "p-1", &[toggle])
        .unwrap();
    let loaded = storage.load_page_blocks("ws-1", "p-1").unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].children.len(), 1);
    assert_eq!(loaded[0].children[0].plain_text(), "Nested detail");
}

#[test]
fn offline_children_keep_verified_empty_and_nested_page_cache() {
    let storage = Storage::open_in_memory().unwrap();
    assert!(storage
        .load_cached_children("ws", "empty")
        .unwrap()
        .is_none());
    storage.replace_page_blocks("ws", "empty", &[]).unwrap();
    assert_eq!(
        storage.load_cached_children("ws", "empty").unwrap(),
        Some(Vec::new())
    );
    assert!(storage
        .load_cached_children("other", "empty")
        .unwrap()
        .is_none());

    let block = |id: &str| NotionBlock {
        id: id.into(),
        block_type: "paragraph".into(),
        ..Default::default()
    };
    let mut parent = block("parent");
    parent.has_children = true;
    parent.children = vec![block("old-child")];
    storage
        .replace_page_blocks("ws", "page", &[parent, block("sibling")])
        .unwrap();
    let cached = storage
        .load_cached_children("ws", "parent")
        .unwrap()
        .unwrap();
    assert_eq!(cached[0].id, "old-child");
    assert_eq!(cached[0].page_id, "parent");

    storage
        .replace_page_blocks("ws", "parent", &[block("new-child")])
        .unwrap();
    let tree = storage.load_page_blocks("ws", "page").unwrap();
    assert_eq!(tree[0].id, "parent");
    assert_eq!(tree[0].children[0].id, "new-child");
    assert_eq!(tree[0].children[0].page_id, "page");
    assert_eq!(tree[1].id, "sibling");

    let mut depth_limited = block("parent");
    depth_limited.has_children = true;
    storage
        .replace_page_blocks("ws", "page", &[depth_limited, block("sibling")])
        .unwrap();
    assert!(storage
        .load_cached_children("ws", "parent")
        .unwrap()
        .is_none());

    storage.replace_page_blocks("ws", "parent", &[]).unwrap();
    assert_eq!(
        storage.load_cached_children("ws", "parent").unwrap(),
        Some(Vec::new())
    );
    let tree = storage.load_page_blocks("ws", "page").unwrap();
    assert!(!tree[0].has_children);
    assert!(tree[0].children.is_empty());
    assert_eq!(tree[1].id, "sibling");
}

#[test]
fn test_migration_v13_preserves_cached_data_and_leaves_detail_synced_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let db_file = tmp.path().join("legacy_v13.db");
    {
        let conn = rusqlite::Connection::open(&db_file).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, icon TEXT, bot_id TEXT, bot_name TEXT, auth_mode TEXT NOT NULL DEFAULT 'integration', updated_at TEXT NOT NULL);
            CREATE TABLE pages (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, parent_type TEXT NOT NULL DEFAULT 'workspace',
                parent_id TEXT, title TEXT NOT NULL, icon TEXT, cover_url TEXT, url TEXT NOT NULL DEFAULT '',
                archived INTEGER NOT NULL DEFAULT 0, is_favorite INTEGER NOT NULL DEFAULT 0,
                properties_json TEXT NOT NULL DEFAULT '{}', properties_summary TEXT NOT NULL DEFAULT '',
                plain_text TEXT NOT NULL DEFAULT '', created_time TEXT, last_edited_time TEXT, synced_at TEXT,
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE databases (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, parent_type TEXT NOT NULL DEFAULT 'workspace',
                parent_id TEXT, title TEXT NOT NULL, icon TEXT, description TEXT NOT NULL DEFAULT '',
                schema_json TEXT NOT NULL DEFAULT '{}', url TEXT NOT NULL DEFAULT '',
                archived INTEGER NOT NULL DEFAULT 0, is_favorite INTEGER NOT NULL DEFAULT 0,
                last_edited_time TEXT, synced_at TEXT, PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE blocks (
                id TEXT NOT NULL, page_id TEXT NOT NULL, parent_block_id TEXT, workspace_id TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0, block_type TEXT NOT NULL, content_json TEXT NOT NULL,
                plain_text TEXT NOT NULL DEFAULT '', has_children INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE comments (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, page_id TEXT NOT NULL,
                discussion_id TEXT NOT NULL DEFAULT '', author TEXT NOT NULL, body TEXT NOT NULL,
                rich_text_json TEXT NOT NULL DEFAULT '[]', created_time TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE sync_cursors (scope_key TEXT PRIMARY KEY, cursor TEXT, last_synced_at TEXT NOT NULL);
            CREATE TABLE block_owners (workspace_id TEXT NOT NULL, block_id TEXT NOT NULL, owner_page_id TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (workspace_id, block_id));
            CREATE VIRTUAL TABLE pages_fts USING fts5(page_id UNINDEXED, workspace_id UNINDEXED, item_type UNINDEXED, title, plain_text, properties_summary, tokenize='unicode61');
            INSERT INTO pages (id, workspace_id, title, plain_text, last_edited_time)
            VALUES ('p-legacy', 'ws-1', 'Legacy Spec', 'Cached body from v13', '2026-11-20T01:00:00.000Z');
            INSERT INTO comments (id, workspace_id, page_id, author, body, created_time)
            VALUES ('c-1', 'ws-1', 'p-legacy', 'Alice', 'Legacy comment', '2026-11-20T01:00:00.000Z');
            INSERT INTO pages_fts (page_id, workspace_id, item_type, title, plain_text, properties_summary)
            VALUES ('p-legacy', 'ws-1', 'page', 'Legacy Spec', 'Cached body from v13', '');
            PRAGMA user_version = 12;
            ",
        )
        .unwrap();
        let blk = NotionBlock {
            id: "b-legacy".into(),
            page_id: "p-legacy".into(),
            block_type: "paragraph".into(),
            kind: NotionBlockKind::Paragraph {
                rich_text: vec![RichTextSpan::plain("Cached body from v13")],
                color: NotionColor::Default,
            },
            ..Default::default()
        };
        conn.execute(
            "INSERT INTO blocks (id, page_id, workspace_id, position, block_type, content_json, plain_text)
             VALUES (?1, ?2, ?3, 0, 'paragraph', ?4, ?5)",
            params![
                blk.id,
                blk.page_id,
                "ws-1",
                serde_json::to_string(&blk).unwrap(),
                "Cached body from v13",
            ],
        )
        .unwrap();
    }

    let storage = Storage::open(&db_file).unwrap();
    // Migrated DB must keep detail_synced_edited_time empty so first online open refreshes once,
    // while offline reads still return the cached blocks, comments, and FTS search results.
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-legacy")
            .unwrap(),
        None
    );
    let offline = storage
        .load_page_detail("ws-1", "p-legacy")
        .unwrap()
        .unwrap();
    assert_eq!(offline.page.title, "Legacy Spec");
    assert_eq!(offline.blocks.len(), 1);
    assert_eq!(offline.blocks[0].plain_text(), "Cached body from v13");
    assert_eq!(offline.comments.len(), 1);
    assert_eq!(offline.comments[0].body, "Legacy comment");
    let hits = storage.search_local("ws-1", "Legacy", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "p-legacy");
}

#[test]
fn test_upsert_pages_preserves_detail_synced_and_block_write_reconciliation() {
    let storage = Storage::open_in_memory().unwrap();
    let page_v2 = NotionPage {
        id: "p-1".into(),
        workspace_id: "ws-1".into(),
        parent_type: "workspace".into(),
        title: "Spec".into(),
        last_edited_time: Some("2026-11-20T02:00:00.000Z".into()),
        ..Default::default()
    };
    let todo_blk = NotionBlock {
        id: "b-todo".into(),
        page_id: "p-1".into(),
        block_type: "to_do".into(),
        kind: NotionBlockKind::ToDo {
            rich_text: vec![RichTextSpan::plain("Ship patch")],
            checked: false,
            color: NotionColor::Default,
        },
        ..Default::default()
    };
    let del_blk = NotionBlock {
        id: "b-del".into(),
        page_id: "p-1".into(),
        block_type: "paragraph".into(),
        has_children: true,
        kind: NotionBlockKind::Paragraph {
            rich_text: vec![RichTextSpan::plain("Delete me")],
            color: NotionColor::Default,
        },
        children: vec![NotionBlock {
            id: "b-del-child".into(),
            page_id: "p-1".into(),
            parent_block_id: Some("b-del".into()),
            block_type: "paragraph".into(),
            kind: NotionBlockKind::Paragraph {
                rich_text: vec![RichTextSpan::plain("Nested child")],
                color: NotionColor::Default,
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    let detail = NotionPageDetail {
        page: page_v2.clone(),
        blocks: vec![todo_blk.clone(), del_blk],
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: Vec::new(),
    };
    storage.save_page_detail(&detail).unwrap();
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-1")
            .unwrap()
            .as_deref(),
        Some("2026-11-20T02:00:00.000Z")
    );

    // List sync updates `last_edited_time` to T3 without touching `detail_synced_edited_time` (T2).
    let mut page_v3 = page_v2;
    page_v3.last_edited_time = Some("2026-11-20T03:00:00.000Z".into());
    storage.upsert_pages(&[page_v3]).unwrap();
    assert_eq!(
        storage
            .get_page("ws-1", "p-1")
            .unwrap()
            .unwrap()
            .last_edited_time
            .as_deref(),
        Some("2026-11-20T03:00:00.000Z")
    );
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-1")
            .unwrap()
            .as_deref(),
        Some("2026-11-20T02:00:00.000Z")
    );

    // Apply single updated to_do block -> cached blocks + plain_text updated immediately.
    let mut checked_todo = todo_blk;
    checked_todo.kind = NotionBlockKind::ToDo {
        rich_text: vec![RichTextSpan::plain("Ship patch done")],
        checked: true,
        color: NotionColor::Default,
    };
    let applied = storage.apply_updated_block("ws-1", &checked_todo).unwrap();
    assert_eq!(applied, Some(("p-1".to_string(), false)));
    let loaded = storage.load_page_detail("ws-1", "p-1").unwrap().unwrap();
    assert!(matches!(
        loaded.blocks[0].kind,
        NotionBlockKind::ToDo { checked: true, .. }
    ));
    assert!(loaded.page.plain_text.contains("Ship patch done"));

    // Deleting parent block removes both parent and nested child from SQLite cache.
    assert_eq!(
        storage.delete_cached_block("ws-1", "b-del").unwrap(),
        Some("p-1".to_string())
    );
    let after_del = storage.load_page_detail("ws-1", "p-1").unwrap().unwrap();
    assert_eq!(after_del.blocks.len(), 1);
    assert!(!after_del.page.plain_text.contains("Delete me"));
    assert!(!after_del.page.plain_text.contains("Nested child"));

    // If updated block reports new children we didn't cache, detail marker is invalidated.
    let mut now_has_children = checked_todo;
    now_has_children.has_children = true;
    let applied_nested = storage
        .apply_updated_block("ws-1", &now_has_children)
        .unwrap();
    assert_eq!(applied_nested, Some(("p-1".to_string(), true)));
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-1")
            .unwrap(),
        None
    );
}

#[test]
fn save_page_body_leaves_comment_state_alone() {
    let storage = Storage::open_in_memory().unwrap();
    let make_block = |id: &str, page_id: &str, text: &str| NotionBlock {
        id: id.into(),
        page_id: page_id.into(),
        block_type: "paragraph".into(),
        kind: NotionBlockKind::Paragraph {
            rich_text: vec![RichTextSpan::plain(text)],
            color: NotionColor::Default,
        },
        ..Default::default()
    };
    let make_page = |id: &str, edited: &str| NotionPage {
        id: id.into(),
        workspace_id: "ws-1".into(),
        parent_type: "workspace".into(),
        title: id.into(),
        last_edited_time: Some(edited.into()),
        ..Default::default()
    };
    let make_comment = |id: &str, page_id: &str| NotionComment {
        id: id.into(),
        page_id: page_id.into(),
        author: "Bot".into(),
        body: id.into(),
        created_time: "2026-01-01T00:00:00.000Z".into(),
        ..Default::default()
    };

    // (a) Page previously saved via save_page_detail with 2 comments
    storage
        .save_page_detail(&NotionPageDetail {
            page: make_page("p-cached", "2026-11-20T01:00:00.000Z"),
            blocks: vec![make_block("b-old-a", "p-cached", "old a")],
            comments: vec![
                make_comment("c-1", "p-cached"),
                make_comment("c-2", "p-cached"),
            ],
            comments_error: None,
            ..Default::default()
        })
        .unwrap();

    // (b) Page previously saved with comments_error: Some("E")
    storage
        .save_page_detail(&NotionPageDetail {
            page: make_page("p-failed", "2026-11-20T01:00:00.000Z"),
            blocks: vec![make_block("b-old-b", "p-failed", "old b")],
            comments: Vec::new(),
            comments_error: Some("E".into()),
            ..Default::default()
        })
        .unwrap();

    let t2 = "2026-11-20T02:00:00.000Z";
    for (pid, bid, txt) in [
        ("p-cached", "b-new-a", "new a"),
        ("p-failed", "b-new-b", "new b"),
        ("p-new", "b-new-c", "new c"),
    ] {
        let p = make_page(pid, t2);
        let blks = vec![make_block(bid, pid, txt)];
        storage.save_page_body(&p, &blks).unwrap();
        assert_eq!(
            storage
                .get_page_body_synced_edited_time("ws-1", pid)
                .unwrap()
                .as_deref(),
            Some(t2)
        );
        let loaded = storage.load_cached_children("ws-1", pid).unwrap().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, bid);
    }

    let s_cached = storage.cached_comments_summary("ws-1", "p-cached").unwrap();
    assert_eq!(s_cached.state, "cached");
    assert_eq!(s_cached.count, Some(2));
    assert_eq!(s_cached.error, None);
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-cached")
            .unwrap()
            .as_deref(),
        Some("2026-11-20T01:00:00.000Z")
    );

    let s_failed = storage.cached_comments_summary("ws-1", "p-failed").unwrap();
    assert_eq!(s_failed.state, "failed");
    assert_eq!(s_failed.count, None);
    assert_eq!(s_failed.error.as_deref(), Some("E"));

    let s_new = storage.cached_comments_summary("ws-1", "p-new").unwrap();
    assert_eq!(s_new.state, "not_fetched");
    assert_eq!(s_new.count, None);
    assert_eq!(s_new.error, None);
}

#[test]
fn migration_backfills_comments_fetched() {
    let tmp = tempfile::tempdir().unwrap();
    let db_file = tmp.path().join("legacy_v19.db");
    {
        let conn = rusqlite::Connection::open(&db_file).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, icon TEXT, bot_id TEXT, bot_name TEXT, auth_mode TEXT NOT NULL DEFAULT 'integration', updated_at TEXT NOT NULL);
            CREATE TABLE pages (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, parent_type TEXT NOT NULL DEFAULT 'workspace',
                parent_id TEXT, title TEXT NOT NULL, icon TEXT, cover_url TEXT, url TEXT NOT NULL DEFAULT '',
                archived INTEGER NOT NULL DEFAULT 0, is_favorite INTEGER NOT NULL DEFAULT 0,
                properties_json TEXT NOT NULL DEFAULT '{}', properties_summary TEXT NOT NULL DEFAULT '',
                plain_text TEXT NOT NULL DEFAULT '', created_time TEXT, last_edited_time TEXT,
                detail_synced_edited_time TEXT, comments_error TEXT, synced_at TEXT,
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE databases (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, parent_type TEXT NOT NULL DEFAULT 'workspace',
                parent_id TEXT, title TEXT NOT NULL, icon TEXT, description TEXT NOT NULL DEFAULT '',
                schema_json TEXT NOT NULL DEFAULT '{}', url TEXT NOT NULL DEFAULT '',
                archived INTEGER NOT NULL DEFAULT 0, is_favorite INTEGER NOT NULL DEFAULT 0,
                last_edited_time TEXT, synced_at TEXT, PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE blocks (
                id TEXT NOT NULL, page_id TEXT NOT NULL, parent_block_id TEXT, workspace_id TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0, block_type TEXT NOT NULL, content_json TEXT NOT NULL,
                plain_text TEXT NOT NULL DEFAULT '', has_children INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE block_children_fetched (
                workspace_id TEXT NOT NULL, parent_id TEXT NOT NULL,
                PRIMARY KEY (workspace_id, parent_id)
            ) WITHOUT ROWID;
            CREATE TABLE comments (
                id TEXT NOT NULL, workspace_id TEXT NOT NULL, page_id TEXT NOT NULL,
                discussion_id TEXT NOT NULL DEFAULT '', author TEXT NOT NULL, body TEXT NOT NULL,
                rich_text_json TEXT NOT NULL DEFAULT '[]', created_time TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (workspace_id, id)
            );
            CREATE TABLE sync_cursors (scope_key TEXT PRIMARY KEY, cursor TEXT, last_synced_at TEXT NOT NULL);
            CREATE TABLE block_owners (workspace_id TEXT NOT NULL, block_id TEXT NOT NULL, owner_page_id TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (workspace_id, block_id));
            CREATE VIRTUAL TABLE pages_fts USING fts5(page_id UNINDEXED, workspace_id UNINDEXED, item_type UNINDEXED, title, plain_text, properties_summary, tokenize='unicode61');
            INSERT INTO pages (id, workspace_id, title, detail_synced_edited_time) VALUES
                ('p-3', 'ws-1', 'Three', NULL),
                ('p-synced', 'ws-1', 'Synced Empty', '2026-11-20T01:00:00.000Z'),
                ('p-cold', 'ws-1', 'Cold', NULL),
                ('p-2000', 'ws-1', 'Two Thousand', '2026-11-20T01:00:00.000Z');
            INSERT INTO comments (id, workspace_id, page_id, author, body, created_time) VALUES
                ('c-1', 'ws-1', 'p-3', 'Bot', '1', '2026-01-01T00:00:01Z'),
                ('c-2', 'ws-1', 'p-3', 'Bot', '2', '2026-01-01T00:00:02Z'),
                ('c-3', 'ws-1', 'p-3', 'Bot', '3', '2026-01-01T00:00:03Z');
            PRAGMA user_version = 18;
            ",
        )
        .unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO comments (id, workspace_id, page_id, author, body, created_time)
                     VALUES (?1, 'ws-1', 'p-2000', 'Bot', 'x', '2026-01-01T00:00:00Z')",
                )
                .unwrap();
            for i in 0..2000 {
                stmt.execute(params![format!("mc-{i}")]).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    let storage = Storage::open(&db_file).unwrap();
    for pid in ["p-3", "p-synced", "p-cold", "p-2000"] {
        assert_eq!(
            storage
                .get_page_body_synced_edited_time("ws-1", pid)
                .unwrap(),
            None
        );
    }

    match storage.load_cached_comments("ws-1", "p-3").unwrap() {
        CachedComments::Complete(list) => assert_eq!(list.len(), 3),
        other => panic!(
            "expected Complete(3), got {:?}",
            std::mem::discriminant(&other)
        ),
    }
    match storage.load_cached_comments("ws-1", "p-synced").unwrap() {
        CachedComments::Complete(list) => assert_eq!(list.len(), 0),
        other => panic!(
            "expected Complete(0), got {:?}",
            std::mem::discriminant(&other)
        ),
    }
    assert!(matches!(
        storage.load_cached_comments("ws-1", "p-cold").unwrap(),
        CachedComments::NotFetched
    ));
    match storage.load_cached_comments("ws-1", "p-2000").unwrap() {
        CachedComments::Partial(list) => assert_eq!(list.len(), 2000),
        other => panic!(
            "expected Partial(2000), got {:?}",
            std::mem::discriminant(&other)
        ),
    }
    assert_eq!(
        storage
            .get_page_detail_synced_edited_time("ws-1", "p-2000")
            .unwrap(),
        None
    );
}

#[test]
fn comments_fetched_tracks_complete_and_partial_saves() {
    let storage = Storage::open_in_memory().unwrap();
    let make_comments = |n: usize| -> Vec<NotionComment> {
        (0..n)
            .map(|i| NotionComment {
                id: format!("c-{i}"),
                page_id: "p-1".into(),
                author: "Bot".into(),
                body: format!("body-{i}"),
                created_time: format!("2026-01-01T00:00:{:02}.{:03}Z", i % 60, i % 1000),
                ..Default::default()
            })
            .collect()
    };
    let page = NotionPage {
        id: "p-1".into(),
        workspace_id: "ws-1".into(),
        title: "Many".into(),
        last_edited_time: Some("2026-11-20T01:00:00.000Z".into()),
        ..Default::default()
    };

    storage
        .save_page_detail(&NotionPageDetail {
            page: page.clone(),
            comments: make_comments(2001),
            ..Default::default()
        })
        .unwrap();
    assert!(storage.comments_partial("ws-1", "p-1").unwrap());

    storage
        .save_page_detail(&NotionPageDetail {
            page,
            comments: make_comments(2000),
            ..Default::default()
        })
        .unwrap();
    assert!(!storage.comments_partial("ws-1", "p-1").unwrap());

    storage
        .replace_page_comments("ws-1", "p-1", &make_comments(2100), true)
        .unwrap();
    assert!(!storage.comments_partial("ws-1", "p-1").unwrap());
    match storage.load_cached_comments("ws-1", "p-1").unwrap() {
        CachedComments::Complete(list) => assert_eq!(list.len(), 2100),
        _ => panic!("expected Complete(2100)"),
    }
}

#[test]
fn page_parent_hints_read_only_lookup_blocks_and_match_the_full_scan() {
    let storage = Storage::open_in_memory().unwrap();
    let page = |id: &str, parent_type: &str, parent_id: Option<&str>| NotionPage {
        id: id.into(),
        workspace_id: "ws".into(),
        parent_type: parent_type.into(),
        parent_id: parent_id.map(Into::into),
        title: id.into(),
        ..Default::default()
    };
    let pages = [
        page("root", "workspace", None),
        page("in-column", "block_id", Some("col-a")),
        page("in-toggle", "block_id", Some("tg")),
        page("top-child", "page_id", Some("root")),
    ];
    storage.upsert_pages(&pages).unwrap();
    let block = |id: &str, block_type: &str, children: Vec<NotionBlock>| NotionBlock {
        id: id.into(),
        page_id: "root".into(),
        block_type: block_type.into(),
        has_children: !children.is_empty(),
        children,
        ..Default::default()
    };
    storage
        .replace_page_blocks(
            "ws",
            "root",
            &[
                block("h1", "heading_1", vec![]),
                block(
                    "cl",
                    "column_list",
                    vec![block(
                        "col-a",
                        "column",
                        vec![block("p-in-col", "paragraph", vec![])],
                    )],
                ),
                block(
                    "tg",
                    "toggle",
                    vec![
                        block("in-toggle", "child_page", vec![]),
                        block("p-in-tg", "paragraph", vec![]),
                    ],
                ),
                block("top-child", "child_page", vec![]),
            ],
        )
        .unwrap();
    storage
        .upsert_block_owners("ws", &[("remote-blk".into(), "root".into())])
        .unwrap();

    // The previous query: every cached block of the workspace.
    let mut full_owners: HashMap<String, String> = HashMap::new();
    let mut full_positions: HashMap<String, i64> = HashMap::new();
    {
        let conn = storage.writer();
        let mut stmt = conn
            .prepare("SELECT block_id, owner_page_id FROM block_owners WHERE workspace_id = 'ws'")
            .unwrap();
        for row in stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
        {
            let (id, owner) = row.unwrap();
            full_owners.insert(id, owner);
        }
        let mut stmt = conn
            .prepare(
                "SELECT id, page_id, block_type, position FROM blocks WHERE workspace_id = 'ws'",
            )
            .unwrap();
        for row in stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .unwrap()
        {
            let (id, page_id, block_type, position) = row.unwrap();
            full_owners.insert(id.clone(), page_id);
            if block_type == "child_page" {
                full_positions.insert(id, position);
            }
        }
    }

    let (owners, positions) = storage.load_page_parent_hints("ws").unwrap();
    assert_eq!(positions, full_positions);
    // Every key the sidebar and the block-owner resolver look up resolves as before.
    for p in &pages {
        let block_parent = (p.parent_type == "block_id").then(|| p.parent_id.clone().unwrap());
        for key in std::iter::once(p.id.clone()).chain(block_parent) {
            assert_eq!(owners.get(&key), full_owners.get(&key), "{key}");
        }
    }
    assert_eq!(owners.get("col-a").map(String::as_str), Some("root"));
    assert_eq!(owners.get("in-toggle").map(String::as_str), Some("root"));
    assert_eq!(owners.get("remote-blk").map(String::as_str), Some("root"));
    for unused in ["h1", "cl", "p-in-col", "p-in-tg"] {
        assert!(full_owners.contains_key(unused), "{unused}");
        assert!(!owners.contains_key(unused), "{unused}");
    }
}

#[test]
fn v24_and_v25_caches_upgrade_in_place_and_keep_their_fts_rows() {
    for (old_version, tokenizer) in [(24_i64, "unicode61"), (25, "trigram")] {
        let dir = tempfile::tempdir().unwrap();
        let db_file = dir.path().join("cache.db");
        {
            let storage = Storage::open(&db_file).unwrap();
            storage
                .upsert_page(&NotionPage {
                    id: "p-plan".into(),
                    workspace_id: "ws".into(),
                    title: "Quarterly Plan".into(),
                    plain_text: "Body".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        {
            // The 0.7.2 layout: same tables, rowid-mirrored FTS rows, none of the 0.8.0 indexes.
            let conn = rusqlite::Connection::open(&db_file).unwrap();
            conn.execute_batch(&format!(
                "DROP INDEX idx_pages_ws_title;
                 DROP INDEX idx_blocks_ws_parent;
                 DROP INDEX idx_blocks_ws_type;
                 DROP TABLE pages_fts;
                 CREATE VIRTUAL TABLE pages_fts USING fts5(page_id UNINDEXED, workspace_id UNINDEXED,
                     item_type UNINDEXED, title, plain_text, properties_summary, tokenize='{tokenizer}');
                 INSERT INTO pages_fts (rowid, page_id, workspace_id, item_type, title, plain_text, properties_summary)
                 SELECT rowid * 2, id, workspace_id, 'page', title, 'kept only in fts', '' FROM pages;
                 PRAGMA user_version = {old_version};"
            ))
            .unwrap();
        }
        for _reopen in 0..2 {
            let storage = Storage::open(&db_file).unwrap();
            let hits = storage.search_local("ws", "Quarterly", 10).unwrap();
            assert_eq!(hits.len(), 1, "v{old_version}");
            drop(storage);
            let conn = rusqlite::Connection::open(&db_file).unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, old_version + 2);
            for index in [
                "idx_pages_ws_title",
                "idx_blocks_ws_parent",
                "idx_blocks_ws_type",
            ] {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                        [index],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(exists, "{index} after opening a v{old_version} cache");
            }
            // The pre-v24 rowid rebuild would have replaced this text with `pages.plain_text`.
            let fts_text: String = conn
                .query_row(
                    "SELECT plain_text FROM pages_fts WHERE page_id = 'p-plan'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(fts_text, "kept only in fts", "v{old_version}");
        }
    }
}

#[test]
fn appended_nested_children_stay_inside_their_parents_in_page_text() {
    let storage = Storage::open_in_memory().unwrap();
    let para = |id: &str, parent: Option<&str>, text: &str| NotionBlock {
        id: id.into(),
        page_id: "tree".into(),
        parent_block_id: parent.map(Into::into),
        block_type: "paragraph".into(),
        kind: NotionBlockKind::Paragraph {
            rich_text: vec![RichTextSpan::plain(text)],
            color: NotionColor::Default,
        },
        ..Default::default()
    };
    let nest = |mut block: NotionBlock, children: Vec<NotionBlock>| {
        block.has_children = true;
        block.children = children;
        block
    };
    // Three levels, an empty child, and a whitespace-only parent with a child.
    let blocks = vec![
        nest(
            para("parent", None, "Parent"),
            vec![
                nest(
                    para("mid", Some("parent"), "mid"),
                    vec![para("leaf", Some("mid"), "leaf")],
                ),
                para("empty", Some("parent"), ""),
            ],
        ),
        nest(
            para("blank", None, " "),
            vec![para("under-blank", Some("blank"), "under blank")],
        ),
        para("after", None, "after"),
    ];
    let detail = NotionPageDetail {
        page: NotionPage {
            id: "tree".into(),
            workspace_id: "ws".into(),
            plain_text: blocks_to_plain_text(&blocks),
            ..Default::default()
        },
        blocks,
        ..Default::default()
    };
    storage.save_page_detail(&detail).unwrap();

    // Each appended row takes the page's next position, after "after", so a flat
    // position-ordered join would move it to the end of the page.
    for (parent, id) in [("mid", "first"), ("leaf", "second"), ("parent", "third")] {
        assert!(storage
            .append_cached_blocks("ws", parent, &[para(id, Some(parent), id)])
            .unwrap());
        let page = storage.get_page("ws", "tree").unwrap().unwrap();
        let blocks = storage.load_page_blocks("ws", "tree").unwrap();
        assert_eq!(page.plain_text, blocks_to_plain_text(&blocks), "after {id}");
    }
    let page = storage.get_page("ws", "tree").unwrap().unwrap();
    assert_eq!(
        page.plain_text,
        "Parent\nmid\nleaf\nsecond\nfirst\nthird\n \nunder blank\nafter"
    );
}

#[test]
fn cached_page_lookup_matches_ids_and_titles_ignoring_case_in_list_order() {
    let storage = Storage::open_in_memory().unwrap();
    let page = |id: &str, title: &str, edited: &str, archived: bool| NotionPage {
        id: id.into(),
        workspace_id: "ws".into(),
        title: title.into(),
        last_edited_time: Some(edited.into()),
        archived,
        ..Default::default()
    };
    storage
        .upsert_pages(&[
            page("old", "Roadmap", "2026-11-01T00:00:00Z", true),
            page("new", "roadmap", "2026-11-02T00:00:00Z", false),
            page("plan", "Roadmap 2027", "2026-11-03T00:00:00Z", false),
            page("misc", "Notes", "2026-11-04T00:00:00Z", false),
        ])
        .unwrap();
    let ids = |query: &str, partial: bool| {
        storage
            .find_cached_pages("ws", query, partial)
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("ROADMAP", false), ["new", "old"]);
    assert_eq!(ids("ROADMAP", true), ["plan", "new", "old"]);
    assert_eq!(ids("plan", false), ["plan"]);
    assert!(storage
        .find_cached_pages("other-ws", "Roadmap", true)
        .unwrap()
        .is_empty());
}
