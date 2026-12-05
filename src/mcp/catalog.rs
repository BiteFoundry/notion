//! Typed MCP tool definitions and strict JSON Schemas for all 22 Notion MCP tools.

use bitefoundry_mcp::{McpToolDef, ToolAnnotations};
use serde_json::json;

pub(super) fn tool_defs() -> Vec<McpToolDef> {
    let mut defs = Vec::with_capacity(22);
    defs.extend(workspace_and_search_tools());
    defs.extend(page_tools());
    defs.extend(block_and_archive_tools());
    defs.extend(database_tools());
    defs.extend(comment_and_utility_tools());
    defs
}

fn workspace_and_search_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef::read_only(
            "whoami",
            "Return the currently authenticated Notion user/bot and active workspace metadata.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("Get Current User")
                .with_open_world(true),
        ),
        McpToolDef::read_only(
            "list_workspaces",
            "List all configured Notion workspace profiles and the currently active workspace.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("List Workspaces")
                .with_open_world(false),
        ),
        McpToolDef::read_only(
            "list_users",
            "List Notion workspace users with their IDs, names, types, and emails. Cost: one request per 100 users returned.",
            json!({
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "default": 50, "description": "Maximum users to return per page (default 50)." },
                    "cursor": { "type": "string", "description": "next_cursor from a previous reply" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("List Users")
                .with_open_world(true),
        ),
        McpToolDef::read_only(
            "search_pages",
            "Search Notion pages and databases using local SQLite FTS5 (with Korean <3 char LIKE fallback) or remote Notion Search API. Cost: no network request when the synced local cache has hits; remote:true, or an empty or unsynced cache, calls Notion search.",
            json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "description": "Search query string" },
                    "remote": { "type": "boolean", "description": "Query live Notion POST /v1/search instead of local SQLite cache" },
                    "offline": { "type": "boolean", "description": "Read local SQLite cache only" },
                    "limit": { "type": "integer", "default": 30, "description": "Maximum search results to return (default 30)." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("Search Pages")
                .with_open_world(true),
        ),
    ]
}

fn page_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef::read_only(
            "get_page",
            "Fetch a Notion page. Compact by default (never requests comments) with id, title, Markdown, omitted counts/properties, and a hint. Pass fields:[...] for specific standard fields or dynamic page properties (case-insensitive); skips comments unless \"comments\" is requested. Pass compact:false for full detail (up to 2000 comments). Cost: 1 page request; blocks on change/cache miss/refresh; comments only for compact:false or fields containing \"comments\".",
            json!({
                "type": "object",
                "required": ["page"],
                "properties": {
                    "page": { "type": "string", "description": "Page UUID, Notion URL, or title" },
                    "refresh": { "type": "boolean", "description": "Force refetch of blocks and comments even if page timestamp did not change" },
                    "compact": { "type": "boolean", "default": true, "description": "false returns the full page detail" },
                    "fields": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Select specific standard fields (properties, blocks, comments, media, url, parent, created_time, last_edited_time, created_by, last_edited_by, body_markdown, etc.) or dynamic property names (case-insensitive, e.g. \"Status\" or \"properties.Status\"). Skips comments unless \"comments\" is listed."
                    },
                    "offline": { "type": "boolean", "description": "Read from local SQLite cache only without network requests." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("Get Page")
                .with_open_world(true),
        ),
        McpToolDef::read_only(
            "get_page_blocks",
            "List the recursive block tree for a Notion page or block ID. Offline reads report a cache miss when no children have been fetched. Returns has_more/next_cursor and incomplete_blocks. Cost: one request per 100 blocks plus one per block with children; use limit and cursor on long pages. offline:true makes none.",
            json!({
                "type": "object",
                "required": ["page"],
                "properties": {
                    "page": { "type": "string", "description": "Page or block ID" },
                    "limit": { "type": "integer", "minimum": 1, "default": 50, "description": "Maximum top-level blocks to return per page (default 50)." },
                    "cursor": { "type": "string", "description": "next_cursor from a previous reply" },
                    "offline": { "type": "boolean", "description": "Read cached blocks from local SQLite only without network requests." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("Get Page Blocks")
                .with_open_world(true),
        ),
        McpToolDef::write(
            "create_page",
            "Create a new Notion page under a parent page or database (set parent_is_database:true) from Markdown. Use create_database_item for typed database rows with status or custom properties. Cost: one write request per 100 blocks.",
            json!({
                "type": "object",
                "required": ["parent_id", "title"],
                "properties": {
                    "parent_id": { "type": "string", "description": "Parent page or database ID/title" },
                    "title": { "type": "string", "description": "New page title" },
                    "icon": { "type": "string", "description": "Optional emoji icon" },
                    "markdown": { "type": "string", "description": "Optional Markdown body converted into Notion blocks" },
                    "parent_is_database": { "type": "boolean", "default": false, "description": "True if parent_id is a database; false for a parent page." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Create Page")
                .with_idempotent(false)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "update_page",
            "Edit a Notion page's title and/or emoji icon (omit to keep, null to clear). Use update_database_item for row properties or update_block for body text.",
            json!({
                "type": "object",
                "required": ["page"],
                "additionalProperties": false,
                "properties": {
                    "page": { "type": "string", "description": "Page UUID, Notion URL, or title" },
                    "title": { "type": ["string", "null"], "description": "New title, or null for an untitled page" },
                    "icon": { "type": ["string", "null"], "description": "New emoji, or null to remove the icon" }
                },
                "anyOf": [{ "required": ["title"] }, { "required": ["icon"] }]
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Update Page")
                .with_idempotent(true)
                .with_open_world(true),
        ),
    ]
}

fn block_and_archive_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef::write(
            "append_blocks",
            "Append Markdown or slash-style blocks (/h1, /todo, /callout, /code, /quote, /toggle) to a Notion page or block. Returns compact {ok, appended, block_ids} by default; pass compact:false for full block objects. Cost: one write request per 100 blocks, then a read of the target's block tree to refresh the cache.",
            json!({
                "type": "object",
                "required": ["page", "markdown"],
                "properties": {
                    "page": { "type": "string", "description": "Target page or block ID, URL, or exact title" },
                    "markdown": { "type": "string", "description": "Markdown or slash command text to append" },
                    "compact": { "type": "boolean", "default": true, "description": "false returns the full appended block objects" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Append Blocks")
                .with_idempotent(false)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "update_block",
            "Edit a single block's rich text (and optional to_do checkbox). Use toggle_todo for checkbox-only changes, update_page for page title/icon, or update_database_item for row properties.",
            json!({
                "type": "object",
                "required": ["block_id", "text"],
                "properties": {
                    "block_id": { "type": "string", "description": "Target Notion block UUID from get_page_blocks or append_blocks." },
                    "block_type": { "type": "string", "description": "Optional Notion block type (auto-detected if omitted)" },
                    "text": { "type": "string", "description": "Updated inline Markdown text" },
                    "checked": { "type": "boolean", "description": "Optional checked state for to_do blocks" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Update Block")
                .with_idempotent(true)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "toggle_todo",
            "Toggle or set only a Notion to_do block's checkbox without editing text.",
            json!({
                "type": "object",
                "required": ["block_id"],
                "properties": {
                    "block_id": { "type": "string", "description": "Target Notion to_do block UUID from get_page_blocks." },
                    "checked": { "type": "boolean", "description": "Optional explicit state; flips current state if omitted" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Toggle To-Do Checkbox")
                .with_idempotent(false)
                .with_open_world(true),
        ),
        McpToolDef::destructive(
            "replace_page_markdown",
            "Replace a whole page body with Markdown. Diffs against the current blocks so unchanged blocks keep their IDs; removed blocks are deleted. Requires confirm:true. Pass if_last_edited_time from get_page to refuse the write, before any change, when the page was edited since. Cost: reads the block tree, then one request per changed block.",
            json!({
                "type": "object",
                "required": ["page", "markdown", "confirm"],
                "properties": {
                    "page": { "type": "string", "description": "Page ID, URL, or exact title" },
                    "markdown": { "type": "string", "description": "Complete new page body in Markdown" },
                    "if_last_edited_time": { "type": "string", "description": "Page last_edited_time the caller read (RFC 3339); a different remote time is a conflict" },
                    "confirm": { "type": "boolean", "description": "Must be true to execute replace_page_markdown" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::destructive()
                .with_title("Replace Page Markdown")
                .with_idempotent(true)
                .with_open_world(true),
        ),
        McpToolDef::destructive(
            "delete_block",
            "Delete one Notion block with its children (moves it to trash). Requires confirm:true. Pass if_last_edited_time to refuse the delete, before any change, when the block was edited since.",
            json!({
                "type": "object",
                "required": ["block_id", "confirm"],
                "properties": {
                    "block_id": { "type": "string", "description": "Block ID" },
                    "if_last_edited_time": { "type": "string", "description": "Block last_edited_time the caller read (RFC 3339); a different remote time is a conflict" },
                    "confirm": { "type": "boolean", "description": "Must be true to execute delete_block" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::destructive()
                .with_title("Delete Block")
                .with_idempotent(true)
                .with_open_world(true),
        ),
        McpToolDef::destructive(
            "archive_page",
            "Move a Notion page to trash (reversible with archived:false) or restore it. Requires confirm:true.",
            json!({
                "type": "object",
                "required": ["page", "confirm"],
                "properties": {
                    "page": { "type": "string", "description": "Page ID, URL, or title" },
                    "archived": { "type": "boolean", "default": true, "description": "True moves page to trash; false restores an archived page." },
                    "confirm": { "type": "boolean", "description": "Must be true to execute archive_page" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::destructive()
                .with_title("Archive or Restore Page")
                .with_idempotent(true)
                .with_open_world(true),
        ),
    ]
}

fn database_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef::read_only(
            "list_databases",
            "List accessible Notion databases with schemas. Cost: served from the cache once the workspace has synced; refresh:true or an unsynced cache runs a workspace sync.",
            json!({
                "type": "object",
                "properties": {
                    "refresh": { "type": "boolean", "description": "Force workspace sync to refresh cached database list and schemas." },
                    "limit": { "type": "integer", "minimum": 1, "default": 50, "description": "Maximum databases to return per page (default 50)." },
                    "cursor": { "type": "string", "description": "next_cursor from a previous reply" },
                    "offline": { "type": "boolean", "description": "Read cached databases from local SQLite only without network requests." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("List Databases")
                .with_open_world(true),
        ),
        McpToolDef::read_only(
            "query_database",
            "Query rows of a Notion database with optional Notion API JSON filter and sorts. filter and sorts are rejected with offline:true. Cost: one request per 100 rows up to limit; offline:true makes none.",
            json!({
                "type": "object",
                "required": ["database"],
                "properties": {
                    "database": { "type": "string", "description": "Database ID, URL, or title" },
                    "filter": { "type": "object", "description": "Optional Notion API filter JSON object" },
                    "sorts": { "type": "array", "description": "Optional Notion API sorts JSON array" },
                    "limit": { "type": "integer", "default": 50, "description": "Maximum database rows to return per page (default 50)." },
                    "cursor": { "type": "string", "description": "next_cursor from a previous reply" },
                    "offline": { "type": "boolean", "description": "Read cached rows from local SQLite only; rejects filter and sorts." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("Query Database")
                .with_open_world(true),
        ),
        McpToolDef::write(
            "create_database_item",
            "Add a typed row page to a Notion database with title, optional status, custom properties, and Markdown body. Use create_page for regular subpages.",
            json!({
                "type": "object",
                "required": ["database", "title"],
                "properties": {
                    "database": { "type": "string", "description": "Target database UUID, Notion URL, or title from list_databases." },
                    "title": { "type": "string", "description": "Title text for the new database row's title property." },
                    "status": { "type": "string", "description": "Optional Status/Select option name" },
                    "properties": { "type": "object", "description": "Optional raw Notion properties JSON map" },
                    "body": { "type": "string", "description": "Optional Markdown page body" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Create Database Item")
                .with_idempotent(false)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "update_database_item",
            "Edit title, status, or custom properties on an existing database row page. Use update_page for non-database page icon/title or update_block for body text.",
            json!({
                "type": "object",
                "required": ["page_id"],
                "properties": {
                    "page_id": { "type": "string", "description": "Row page UUID, Notion URL, or exact title" },
                    "title": { "type": "string", "description": "Optional new title for the row's title property." },
                    "status": { "type": "string", "description": "Optional Status or Select option name matching database schema." },
                    "properties": { "type": "object", "description": "Optional Notion API properties JSON map to update." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Update Database Item")
                .with_idempotent(true)
                .with_open_world(true),
        ),
    ]
}

fn comment_and_utility_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef::read_only(
            "list_comments",
            "List comments on a Notion page. With offline:true, comments that were never fetched are a tool error. Cost: one request per 100 comments unless offline:true.",
            json!({
                "type": "object",
                "required": ["page"],
                "properties": {
                    "page": { "type": "string", "description": "Target page UUID, Notion URL, or title from search_pages." },
                    "limit": { "type": "integer", "minimum": 1, "default": 50, "description": "Maximum comments to return per page (default 50)." },
                    "cursor": { "type": "string", "description": "next_cursor from a previous reply" },
                    "offline": { "type": "boolean", "description": "Read cached comments from local SQLite only; errors if unfetched." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::read_only()
                .with_title("List Comments")
                .with_open_world(true),
        ),
        McpToolDef::write(
            "add_comment",
            "Post a new page-level comment on page, or reply to an existing thread by also passing discussion_id from list_comments.",
            json!({
                "type": "object",
                "required": ["page", "text"],
                "properties": {
                    "page": { "type": "string", "description": "Target page UUID, Notion URL, or title from search_pages." },
                    "text": { "type": "string", "description": "Plain text body for the comment (must be non-empty)." },
                    "discussion_id": { "type": "string", "description": "Optional discussion_id from list_comments to reply to an existing thread." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Add Comment")
                .with_idempotent(false)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "download_media",
            "Download a Notion-hosted or external media URL or image/file/pdf block ID to local disk. Cost: downloads the whole file to disk; large files take proportionally longer.",
            json!({
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string", "description": "Direct media URL or Notion block ID" },
                    "out_dir": { "type": "string", "description": "Optional destination directory (local MCP only; HTTP downloads use the server's download directory)" }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Download Media")
                .with_idempotent(true)
                .with_open_world(true),
        ),
        McpToolDef::write(
            "sync_now",
            "Synchronize Notion workspace pages and databases into the local SQLite WAL + FTS5 cache immediately. Streams every search batch into the cache; returns fetched_count, complete and full. Cost: one Notion search request per 100 objects. Incremental by default and usually 1-2 requests; full:true rescans the whole workspace and can take minutes on large workspaces.",
            json!({
                "type": "object",
                "properties": {
                    "full": { "type": "boolean", "default": false, "description": "Rescan the whole workspace, ignoring the incremental watermark. Slow on large workspaces; use only when a page shared long ago is missing." }
                },
                "additionalProperties": false
            }),
        )
        .with_annotations(
            ToolAnnotations::write()
                .with_title("Sync Workspace Cache")
                .with_idempotent(true)
                .with_open_world(true),
        ),
    ]
}
