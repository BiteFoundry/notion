//! Deterministic Ratatui `TestBackend` snapshot tests for `notion-cli`.
//!
//! Uses `insta` to lock rendered TUI frames across core workspace views
//! (Centered & Full-width Page canvas, narrow 80x24 layout, Database Table &
//! Board Kanban views, Comments Peek Drawer), live inline block & Markdown
//! source editors, and modal overlays (Search, Workspace Switcher, Settings,
//! Command Palette). All fixtures use fixed UTC timestamps, in-memory SQLite,
//! and explicit theme/graphics settings so snapshots match byte-for-byte on
//! Windows, macOS, and Linux CI.

use std::collections::BTreeMap;

use notion_cli::{
    auth::AuthManager,
    config::{AppConfig, DensityMode, PageWidthMode, ThemePreset, WorkspaceProfile},
    img_preview::TerminalGraphicsCaps,
    models::{
        DatabaseSortMode, DatabaseViewMode, NotionBlock, NotionBlockKind, NotionColor,
        NotionComment, NotionDatabase, NotionPage, NotionPageDetail, NotionPropertySchema,
        NotionPropertyValue, NotionUser, RichTextAnnotations, RichTextSpan, SelectOption,
    },
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncCommand, SyncController},
    ui::{
        self,
        app::{AppState, BlockCursorInit, CanvasView, Focus, NavTarget, UiState},
        overlays::{
            command_palette::CommandPalette, search::SearchOverlay, settings::SettingsState,
            workspace_switcher::WorkspaceSwitcherOverlay, Overlay,
        },
        theme::Theme,
    },
};
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};
use tokio::sync::{mpsc, watch};

/// Converts a Ratatui [`Buffer`] into a deterministic, human-readable UTF-8 string
/// suitable for `insta::assert_snapshot!`.
///
/// Each row is extracted cell-by-cell (skipping continuation cells of double-width
/// glyphs), trailing spaces are trimmed per line, and rows are joined with `\n`.
fn buffer_to_snapshot_string(buf: &Buffer) -> String {
    let area = buf.area;
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in area.top()..area.bottom() {
        let mut row = String::with_capacity(area.width as usize);
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell((x, y)) {
                if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                    continue;
                }
                let sym = cell.symbol();
                if sym.is_empty() {
                    row.push(' ');
                } else {
                    row.push_str(sym);
                }
            }
        }
        lines.push(row.trim_end_matches(' ').to_string());
    }
    lines.join("\n")
}

/// Renders a single frame of the full TUI into a `TestBackend` of size `width x height`
/// and returns its deterministic text snapshot representation.
fn render_snapshot(app: &mut AppState, ui: &mut UiState, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| {
            let _ = ui::draw(frame, app, ui);
        })
        .expect("draw test frame");
    buffer_to_snapshot_string(terminal.backend().buffer())
}

fn rt(text: &str) -> RichTextSpan {
    RichTextSpan::plain(text)
}

fn rt_bold(text: &str) -> RichTextSpan {
    RichTextSpan {
        plain_text: text.into(),
        annotations: RichTextAnnotations {
            bold: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn rt_code(text: &str) -> RichTextSpan {
    RichTextSpan {
        plain_text: text.into(),
        annotations: RichTextAnnotations {
            code: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn opt(name: &str, color: NotionColor) -> SelectOption {
    SelectOption {
        id: Some(name.to_ascii_lowercase().replace(' ', "_")),
        name: name.into(),
        color,
    }
}

struct RowSpec<'a> {
    id: &'a str,
    icon: &'a str,
    title: &'a str,
    status: (&'a str, NotionColor),
    priority: (&'a str, NotionColor),
    tags: &'a [(&'a str, NotionColor)],
    owner: &'a str,
    edited: &'a str,
}

fn make_db_row(ws_id: &str, db_id: &str, spec: RowSpec<'_>) -> NotionPage {
    let mut props = BTreeMap::new();
    props.insert("Name".into(), NotionPropertyValue::Title(spec.title.into()));
    props.insert(
        "Status".into(),
        NotionPropertyValue::Status(Some(opt(spec.status.0, spec.status.1))),
    );
    props.insert(
        "Priority".into(),
        NotionPropertyValue::Select(Some(opt(spec.priority.0, spec.priority.1))),
    );
    props.insert(
        "Tags".into(),
        NotionPropertyValue::MultiSelect(spec.tags.iter().map(|(n, c)| opt(n, *c)).collect()),
    );
    props.insert(
        "Owner".into(),
        NotionPropertyValue::People(vec![spec.owner.into()]),
    );

    NotionPage {
        id: spec.id.into(),
        workspace_id: ws_id.into(),
        parent_type: "database_id".into(),
        parent_id: Some(db_id.into()),
        title: spec.title.into(),
        icon: Some(spec.icon.into()),
        cover_url: None,
        url: format!("https://www.notion.so/acme/{}", spec.id),
        archived: false,
        is_favorite: false,
        properties: props,
        plain_text: format!("{} {} {}", spec.title, spec.status.0, spec.priority.0),
        created_time: Some("2025-11-01T09:00:00Z".into()),
        last_edited_time: Some(spec.edited.into()),
        created_by: None,
        last_edited_by: None,
        synced_at: Some("2025-11-19T14:30:00Z".into()),
    }
}

struct SnapshotFixture {
    app: AppState,
    ui: UiState,
}

impl SnapshotFixture {
    fn new() -> Self {
        let ws_id = "ws-acme-hq";
        let cfg = AppConfig {
            active_workspace: "acme-hq".into(),
            workspaces: vec![
                WorkspaceProfile {
                    name: "acme-hq".into(),
                    workspace_id: ws_id.into(),
                    workspace_name: "Acme Product HQ".into(),
                    workspace_icon: Some("▪".into()),
                    bot_id: Some("bot-acme".into()),
                    bot_name: Some("Acme Workspace Bot".into()),
                    auth_mode: "integration".into(),
                    api_base_url: None,
                },
                WorkspaceProfile {
                    name: "acme-eng".into(),
                    workspace_id: "ws-acme-eng".into(),
                    workspace_name: "Acme Engineering".into(),
                    workspace_icon: Some("▪".into()),
                    bot_id: Some("bot-eng".into()),
                    bot_name: Some("Eng Sync Bot".into()),
                    auth_mode: "oauth".into(),
                    api_base_url: None,
                },
                WorkspaceProfile {
                    name: "acme-design".into(),
                    workspace_id: "ws-acme-design".into(),
                    workspace_name: "Acme Design Lab".into(),
                    workspace_icon: Some("▪".into()),
                    bot_id: Some("bot-design".into()),
                    bot_name: Some("Design Sync Bot".into()),
                    auth_mode: "integration".into(),
                    api_base_url: None,
                },
            ],
            theme: ThemePreset::CleanDark,
            density: DensityMode::Cozy,
            page_width: PageWidthMode::Centered,
            show_sidebar: true,
            inline_images: false,
            show_inline_hrefs: false,
            notify: false,
            ..Default::default()
        };

        let auth = AuthManager::from_token(cfg.clone(), "ntn_snapshot_test");
        let client = NotionClient::new(&cfg, auth.clone()).expect("client");
        let storage = Storage::open_in_memory().expect("in-memory sqlite");
        let (focus_tx, _focus_rx) = watch::channel(FocusTarget::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel::<SyncCommand>();
        let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();

        let mut app = AppState::new(cfg.clone(), auth, client, storage, sync_ctrl, ui_tx);
        app.workspace_id = ws_id.into();
        app.workspace_name = "Acme Product HQ".into();
        app.syncing = false;
        app.current_user = Some(NotionUser {
            id: "u-alex".into(),
            name: "Alex Rivera".into(),
            user_type: "person".into(),
            avatar_url: None,
            email: Some("alex.rivera@acme.example".into()),
            workspace_name: Some("Acme Product HQ".into()),
        });

        let mut ui = UiState::from_config(&cfg);
        ui.theme = Theme::clean_dark();
        ui.graphics_caps = TerminalGraphicsCaps::default();
        ui.focus = Focus::Canvas;
        ui.spinner_tick = 0;
        ui.toasts.clear();

        let page_specs = NotionPage {
            id: "page-specs".into(),
            workspace_id: ws_id.into(),
            parent_type: "workspace".into(),
            parent_id: None,
            title: "Product Specs".into(),
            icon: Some("▪".into()),
            url: "https://www.notion.so/acme/product-specs".into(),
            is_favorite: false,
            last_edited_time: Some("2025-11-18T10:00:00Z".into()),
            ..Default::default()
        };

        let mut launch_props = BTreeMap::new();
        launch_props.insert(
            "Status".into(),
            NotionPropertyValue::Status(Some(opt("In Progress", NotionColor::Blue))),
        );
        launch_props.insert(
            "Priority".into(),
            NotionPropertyValue::Select(Some(opt("P0", NotionColor::Red))),
        );
        launch_props.insert(
            "Tags".into(),
            NotionPropertyValue::MultiSelect(vec![
                opt("Core", NotionColor::Purple),
                opt("Q4", NotionColor::Green),
            ]),
        );
        launch_props.insert(
            "Owner".into(),
            NotionPropertyValue::People(vec!["Alex Rivera".into()]),
        );

        let page_launch = NotionPage {
            id: "page-q4-launch".into(),
            workspace_id: ws_id.into(),
            parent_type: "page_id".into(),
            parent_id: Some("page-specs".into()),
            title: "Q4 Launch Plan".into(),
            icon: Some("▸".into()),
            url: "https://www.notion.so/acme/q4-launch-plan".into(),
            is_favorite: true,
            properties: launch_props,
            plain_text: "Q4 Launch Plan release readiness checklist canary SLOs rollback".into(),
            created_time: Some("2025-11-05T09:00:00Z".into()),
            last_edited_time: Some("2025-11-19T14:25:00Z".into()),
            synced_at: Some("2025-11-19T14:30:00Z".into()),
            ..Default::default()
        };

        let page_arch = NotionPage {
            id: "page-arch".into(),
            workspace_id: ws_id.into(),
            parent_type: "page_id".into(),
            parent_id: Some("page-specs".into()),
            title: "API Architecture".into(),
            icon: Some("▪".into()),
            url: "https://www.notion.so/acme/api-architecture".into(),
            last_edited_time: Some("2025-11-17T16:40:00Z".into()),
            plain_text: "REST v1 API design cursor pagination canary rollout WAL FTS5 indexing"
                .into(),
            ..Default::default()
        };

        let page_design = NotionPage {
            id: "page-design".into(),
            workspace_id: ws_id.into(),
            parent_type: "workspace".into(),
            parent_id: None,
            title: "Design System".into(),
            icon: Some("▪".into()),
            url: "https://www.notion.so/acme/design-system".into(),
            last_edited_time: Some("2025-11-16T11:20:00Z".into()),
            plain_text: "Editorial typography 10 canonical Notion colors minimal chrome".into(),
            ..Default::default()
        };

        let page_notes = NotionPage {
            id: "page-notes".into(),
            workspace_id: ws_id.into(),
            parent_type: "workspace".into(),
            parent_id: None,
            title: "Weekly Sync Notes".into(),
            icon: Some("▪".into()),
            url: "https://www.notion.so/acme/weekly-sync-notes".into(),
            last_edited_time: Some("2025-11-19T08:15:00Z".into()),
            plain_text: "Weekly engineering sync metrics milestones canary roadmap review".into(),
            ..Default::default()
        };

        let blocks = vec![
            NotionBlock {
                id: "blk-callout".into(),
                page_id: "page-q4-launch".into(),
                block_type: "callout".into(),
                kind: NotionBlockKind::Callout {
                    rich_text: vec![
                        rt_bold("Launch Gate: "),
                        rt("All P0 milestones must pass <35ms p99 latency & zero-warning CI."),
                    ],
                    icon: Some("●".into()),
                    color: NotionColor::Yellow,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-h2-checks".into(),
                page_id: "page-q4-launch".into(),
                block_type: "heading_2".into(),
                kind: NotionBlockKind::Heading2 {
                    rich_text: vec![rt("Release Readiness Checklist")],
                    is_toggleable: false,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-todo-1".into(),
                page_id: "page-q4-launch".into(),
                block_type: "to_do".into(),
                kind: NotionBlockKind::ToDo {
                    rich_text: vec![rt("Ship SQLite WAL + FTS5 incremental workspace sync")],
                    checked: true,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-todo-2".into(),
                page_id: "page-q4-launch".into(),
                block_type: "to_do".into(),
                kind: NotionBlockKind::ToDo {
                    rich_text: vec![rt("Finalize multi-region Canary SLO dashboards & alerts")],
                    checked: false,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-todo-3".into(),
                page_id: "page-q4-launch".into(),
                block_type: "to_do".into(),
                kind: NotionBlockKind::ToDo {
                    rich_text: vec![rt("Publish cross-platform npm binaries & MCP docs")],
                    checked: false,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-toggle-1".into(),
                page_id: "page-q4-launch".into(),
                block_type: "toggle".into(),
                has_children: true,
                kind: NotionBlockKind::Toggle {
                    rich_text: vec![rt_bold("Rollout Sequence & Automated Rollback Steps")],
                    color: NotionColor::Default,
                },
                children: vec![
                    NotionBlock {
                        id: "blk-toggle-c1".into(),
                        page_id: "page-q4-launch".into(),
                        parent_block_id: Some("blk-toggle-1".into()),
                        block_type: "bulleted_list_item".into(),
                        kind: NotionBlockKind::BulletedListItem {
                            rich_text: vec![
                                rt("Stage 1: Route "),
                                rt_code("25%"),
                                rt(" canary traffic to "),
                                rt_code("eu-west-1"),
                                rt(" for 2 hours."),
                            ],
                            color: NotionColor::Default,
                        },
                        ..Default::default()
                    },
                    NotionBlock {
                        id: "blk-toggle-c2".into(),
                        page_id: "page-q4-launch".into(),
                        parent_block_id: Some("blk-toggle-1".into()),
                        block_type: "bulleted_list_item".into(),
                        kind: NotionBlockKind::BulletedListItem {
                            rich_text: vec![
                                rt("Stage 2: Verify zero 5xx spikes & auto-revert if error rate > "),
                                rt_bold("0.1%"),
                                rt("."),
                            ],
                            color: NotionColor::Default,
                        },
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            NotionBlock {
                id: "blk-code".into(),
                page_id: "page-q4-launch".into(),
                block_type: "code".into(),
                kind: NotionBlockKind::Code {
                    rich_text: vec![rt(
                        "notion db query \"Q4 Roadmap\" --status \"In Progress\" --json\nnotion pages append \"Q4 Launch Plan\" \"/todo Tag v1.0 release\"",
                    )],
                    language: "bash".into(),
                    caption: vec![],
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-table".into(),
                page_id: "page-q4-launch".into(),
                block_type: "table".into(),
                has_children: true,
                kind: NotionBlockKind::Table {
                    table_width: 3,
                    has_column_header: true,
                    has_row_header: false,
                },
                children: vec![
                    NotionBlock {
                        id: "blk-tr-0".into(),
                        page_id: "page-q4-launch".into(),
                        block_type: "table_row".into(),
                        kind: NotionBlockKind::TableRow {
                            cells: vec![vec![rt("Milestone")], vec![rt("Target")], vec![rt("Owner")]],
                        },
                        ..Default::default()
                    },
                    NotionBlock {
                        id: "blk-tr-1".into(),
                        page_id: "page-q4-launch".into(),
                        block_type: "table_row".into(),
                        kind: NotionBlockKind::TableRow {
                            cells: vec![
                                vec![rt("Canary Ramp (25%)")],
                                vec![rt("Nov 20 · <35ms p99")],
                                vec![rt("Maya Chen")],
                            ],
                        },
                        ..Default::default()
                    },
                    NotionBlock {
                        id: "blk-tr-2".into(),
                        page_id: "page-q4-launch".into(),
                        block_type: "table_row".into(),
                        kind: NotionBlockKind::TableRow {
                            cells: vec![
                                vec![rt("v1.0 General Release")],
                                vec![rt("Nov 24 · 6 npm targets")],
                                vec![rt("Alex Rivera")],
                            ],
                        },
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        ];

        let comments = vec![
            NotionComment {
                id: "cm-1".into(),
                page_id: "page-q4-launch".into(),
                discussion_id: "disc-1".into(),
                author: "Maya Chen".into(),
                body: "Canary latency held at 19ms p99 overnight. Ready to check off the SLO task!"
                    .into(),
                rich_text: vec![rt(
                    "Canary latency held at 19ms p99 overnight. Ready to check off the SLO task!",
                )],
                created_time: "2025-11-19T11:40:00Z".into(),
            },
            NotionComment {
                id: "cm-2".into(),
                page_id: "page-q4-launch".into(),
                discussion_id: "disc-1".into(),
                author: "Liam Brooks".into(),
                body: "Verified all 6 npm platform packages and MCP tool schemas on staging."
                    .into(),
                rich_text: vec![rt(
                    "Verified all 6 npm platform packages and MCP tool schemas on staging.",
                )],
                created_time: "2025-11-19T13:15:00Z".into(),
            },
            NotionComment {
                id: "cm-3".into(),
                page_id: "page-q4-launch".into(),
                discussion_id: "disc-2".into(),
                author: "Priya Nair".into(),
                body: "Rollback drill completed in 14 seconds. Green light for Q4 launch.".into(),
                rich_text: vec![rt(
                    "Rollback drill completed in 14 seconds. Green light for Q4 launch.",
                )],
                created_time: "2025-11-19T14:05:00Z".into(),
            },
        ];

        let markdown = notion_cli::parser::blocks_to_markdown(&blocks);
        let page_detail = NotionPageDetail {
            page: page_launch.clone(),
            blocks,
            comments,
            comments_error: None,
            markdown,
            media: vec![],
        };

        let db_id = "db-q4-roadmap";
        let mut schema = BTreeMap::new();
        schema.insert(
            "Name".into(),
            NotionPropertySchema {
                id: "title".into(),
                name: "Name".into(),
                prop_type: "title".into(),
                options: vec![],
                relation_database_id: None,
            },
        );
        schema.insert(
            "Status".into(),
            NotionPropertySchema {
                id: "status".into(),
                name: "Status".into(),
                prop_type: "status".into(),
                options: vec![
                    opt("Not Started", NotionColor::Gray),
                    opt("In Progress", NotionColor::Blue),
                    opt("In Review", NotionColor::Purple),
                    opt("Done", NotionColor::Green),
                ],
                relation_database_id: None,
            },
        );
        schema.insert(
            "Priority".into(),
            NotionPropertySchema {
                id: "priority".into(),
                name: "Priority".into(),
                prop_type: "select".into(),
                options: vec![
                    opt("P0 High", NotionColor::Red),
                    opt("P1 Med", NotionColor::Orange),
                    opt("P2 Low", NotionColor::Yellow),
                ],
                relation_database_id: None,
            },
        );
        schema.insert(
            "Tags".into(),
            NotionPropertySchema {
                id: "tags".into(),
                name: "Tags".into(),
                prop_type: "multi_select".into(),
                options: vec![
                    opt("Core", NotionColor::Purple),
                    opt("TUI", NotionColor::Blue),
                    opt("API", NotionColor::Green),
                    opt("MCP", NotionColor::Pink),
                ],
                relation_database_id: None,
            },
        );
        schema.insert(
            "Owner".into(),
            NotionPropertySchema {
                id: "owner".into(),
                name: "Owner".into(),
                prop_type: "people".into(),
                options: vec![],
                relation_database_id: None,
            },
        );

        let db_roadmap = NotionDatabase {
            id: db_id.into(),
            workspace_id: ws_id.into(),
            parent_type: "workspace".into(),
            parent_id: None,
            title: "Q4 Roadmap".into(),
            icon: Some("■".into()),
            description: "Acme Product HQ milestones — press 1 Table · 2 Board · 3 List".into(),
            schema,
            url: "https://www.notion.so/acme/q4-roadmap".into(),
            archived: false,
            is_favorite: true,
            last_edited_time: Some("2025-11-19T14:20:00Z".into()),
            synced_at: Some("2025-11-19T14:30:00Z".into()),
        };

        let db_feedback = NotionDatabase {
            id: "db-feedback".into(),
            workspace_id: ws_id.into(),
            parent_type: "workspace".into(),
            parent_id: None,
            title: "Customer Feedback".into(),
            icon: Some("■".into()),
            description: "Enterprise design partner triage & feature requests".into(),
            schema: BTreeMap::new(),
            url: "https://www.notion.so/acme/customer-feedback".into(),
            archived: false,
            is_favorite: false,
            last_edited_time: Some("2025-11-18T09:10:00Z".into()),
            synced_at: Some("2025-11-19T14:30:00Z".into()),
        };

        let db_rows = vec![
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-1",
                    icon: "▸",
                    title: "Editorial Page Canvas & Toggles",
                    status: ("In Progress", NotionColor::Blue),
                    priority: ("P0 High", NotionColor::Red),
                    tags: &[("TUI", NotionColor::Blue), ("Core", NotionColor::Purple)],
                    owner: "Alex Rivera",
                    edited: "2025-11-19T14:20:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-2",
                    icon: "▪",
                    title: "Database Table / Board / List",
                    status: ("In Review", NotionColor::Purple),
                    priority: ("P0 High", NotionColor::Red),
                    tags: &[("TUI", NotionColor::Blue)],
                    owner: "Maya Chen",
                    edited: "2025-11-19T13:50:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-3",
                    icon: "▪",
                    title: "SQLite WAL + FTS5 Sync Daemon",
                    status: ("Done", NotionColor::Green),
                    priority: ("P0 High", NotionColor::Red),
                    tags: &[("Core", NotionColor::Purple), ("API", NotionColor::Green)],
                    owner: "Liam Brooks",
                    edited: "2025-11-19T12:15:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-4",
                    icon: "▪",
                    title: "Stdio MCP Server (18 Tools)",
                    status: ("Done", NotionColor::Green),
                    priority: ("P1 Med", NotionColor::Orange),
                    tags: &[("MCP", NotionColor::Pink), ("API", NotionColor::Green)],
                    owner: "Priya Nair",
                    edited: "2025-11-19T11:30:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-5",
                    icon: "▪",
                    title: "OAuth 2.0 Multi-Workspace Auth",
                    status: ("In Progress", NotionColor::Blue),
                    priority: ("P1 Med", NotionColor::Orange),
                    tags: &[("Core", NotionColor::Purple)],
                    owner: "Alex Rivera",
                    edited: "2025-11-19T10:45:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-6",
                    icon: "▪",
                    title: "Kitty & Sixel Inline HD Images",
                    status: ("In Review", NotionColor::Purple),
                    priority: ("P1 Med", NotionColor::Orange),
                    tags: &[("TUI", NotionColor::Blue)],
                    owner: "Maya Chen",
                    edited: "2025-11-18T18:10:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-7",
                    icon: "▪",
                    title: "Offline Markdown Export Bundle",
                    status: ("Not Started", NotionColor::Gray),
                    priority: ("P2 Low", NotionColor::Yellow),
                    tags: &[("API", NotionColor::Green)],
                    owner: "Liam Brooks",
                    edited: "2025-11-18T15:00:00Z",
                },
            ),
            make_db_row(
                ws_id,
                db_id,
                RowSpec {
                    id: "row-8",
                    icon: "▪",
                    title: "Webhook Event Stream Bridge",
                    status: ("Not Started", NotionColor::Gray),
                    priority: ("P2 Low", NotionColor::Yellow),
                    tags: &[("MCP", NotionColor::Pink)],
                    owner: "Priya Nair",
                    edited: "2025-11-17T14:20:00Z",
                },
            ),
        ];

        let pages = vec![
            page_specs,
            page_launch.clone(),
            page_arch,
            page_design,
            page_notes,
        ];
        let databases = vec![db_roadmap, db_feedback];

        let _ = app.storage.upsert_pages(&pages);
        let _ = app.storage.upsert_pages(&db_rows);
        let _ = app.storage.upsert_databases(&databases);

        app.pages = pages.iter().map(Into::into).collect();
        app.databases = databases;
        app.active_view = CanvasView::Page;
        app.active_page_id = Some(page_launch.id);
        app.active_page_detail = Some(page_detail);
        app.active_database_id = Some(db_id.into());
        app.active_database_rows = db_rows;
        app.nav_stack = vec![NavTarget::Page("page-specs".into())];
        ui.selected_block = 3;

        Self { app, ui }
    }
}

#[test]
fn snapshot_page_canvas_centered_120x36() {
    let mut fx = SnapshotFixture::new();
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_page_full_width_expanded_toggle_120x36() {
    let mut fx = SnapshotFixture::new();
    fx.ui.show_sidebar = false;
    fx.ui.page_width = PageWidthMode::Full;
    fx.ui.expanded_toggles.insert("blk-toggle-1".into());
    if let Some(detail) = fx.app.active_page_detail.as_mut() {
        for blk in &mut detail.blocks {
            if blk.id == "blk-todo-2" {
                if let NotionBlockKind::ToDo {
                    checked: ref mut c, ..
                } = blk.kind
                {
                    *c = true;
                }
            }
        }
    }
    fx.ui.selected_block = 5;
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_page_narrow_80x24() {
    let mut fx = SnapshotFixture::new();
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 80, 24);
    insta::assert_snapshot!(rendered);
}

#[test]
fn narrow_header_and_footer_preserve_title_and_status_at_60x20() {
    let mut fx = SnapshotFixture::new();
    fx.app.nav_stack.push(NavTarget::Page("page-specs".into()));
    fx.app.syncing = true;
    fx.ui.zoomed_pane = Some(Focus::Canvas);
    fx.ui.hover.capture_enabled = false;
    let status = "Finished syncing 28 pages from the current workspace";
    fx.ui.success(status);

    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 60, 20);
    let mut lines = rendered.lines();
    let header = lines.next().unwrap();
    assert!(header.contains("Acme Product HQ"), "{header}");
    assert!(header.contains("Product Specs"), "{header}");
    assert!(header.contains("Q4 Launch Plan"), "{header}");
    assert!(lines.last().unwrap().contains(status), "{rendered}");
}

#[test]
fn status_bar_keeps_settings_and_whole_hints_at_supported_widths() {
    let mut fx = SnapshotFixture::new();
    fx.ui.icons = bitefoundry_tui_chrome::IconSet::unicode();
    fx.ui.hover.capture_enabled = true;
    let short_hints = "[Page] Click/Enter Edit Block · Ctrl+M Src · a Append";
    let long_hints = format!("{short_hints} · e Full Edit · n New");
    let wide_pills = " Ctrl+K Cmd  Ctrl+S WS  , Settings";

    for (width, height, pills, expected_hints) in [
        (60, 20, " [,]", short_hints),
        (100, 30, wide_pills, short_hints),
        (120, 40, wide_pills, long_hints.as_str()),
    ] {
        let rendered = render_snapshot(&mut fx.app, &mut fx.ui, width, height);
        let status = rendered.lines().last().unwrap();
        let hints = status
            .strip_suffix(pills)
            .unwrap_or_else(|| panic!("{status}"));
        assert_eq!(hints.trim(), expected_hints, "{width}x{height}");
        assert_eq!(
            fx.ui.hitmap.hit(height - 1, width - 2),
            Some(ui::hitmap::HitTarget::Button(
                ui::hitmap::ButtonId::Settings
            )),
        );
    }
}

#[test]
fn snapshot_database_table_view_120x36() {
    let mut fx = SnapshotFixture::new();
    fx.app.active_view = CanvasView::Database;
    fx.app.nav_stack.clear();
    fx.ui.show_sidebar = true;
    fx.ui.db_view_mode = DatabaseViewMode::Table;
    fx.ui.db_sort = DatabaseSortMode::LastEditedDesc;
    fx.ui.db_selected_row = 0;
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_database_board_kanban_120x36() {
    let mut fx = SnapshotFixture::new();
    fx.app.active_view = CanvasView::Database;
    fx.app.nav_stack.clear();
    fx.ui.show_sidebar = false;
    fx.ui.db_view_mode = DatabaseViewMode::Board;
    fx.ui.db_board_col = 1;
    fx.ui.db_board_row = 0;
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_comments_peek_drawer_120x36() {
    let mut fx = SnapshotFixture::new();
    fx.ui.page_width = PageWidthMode::Full;
    fx.ui.comments_drawer_open = true;
    fx.ui.focus = Focus::Comments;
    fx.ui.comment_reply_input = "LGTM — ready to tag v1.0!".into();
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_inline_block_editor_120x36() {
    let mut fx = SnapshotFixture::new();
    // Draw once first so canvas block layouts are populated before opening block-live editor.
    let _ = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    let opened = fx
        .app
        .open_block_editor(&mut fx.ui, 3, BlockCursorInit::End);
    assert!(opened, "block-live editor should open on to-do block");
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_inline_source_editor_120x36() {
    let mut fx = SnapshotFixture::new();
    let opened = fx.app.open_inline_editor(&mut fx.ui);
    assert!(opened, "inline source editor should open on active page");
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_overlay_search_120x36() {
    let mut fx = SnapshotFixture::new();
    let search = SearchOverlay {
        query: "canary".into(),
        selected: 0,
    };
    fx.ui.overlays = vec![Overlay::Search(search)];
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_overlay_workspace_switcher_120x36() {
    let mut fx = SnapshotFixture::new();
    let switcher = WorkspaceSwitcherOverlay { selected: 1 };
    fx.ui.overlays = vec![Overlay::WorkspaceSwitcher(switcher)];
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_overlay_settings_120x36() {
    let mut fx = SnapshotFixture::new();
    let settings = SettingsState { selected: 1 };
    fx.ui.overlays = vec![Overlay::Settings(settings)];
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_overlay_command_palette_120x36() {
    let mut fx = SnapshotFixture::new();
    let mut palette = CommandPalette::new();
    palette.selected = 1;
    fx.ui.overlays = vec![Overlay::CommandPalette(palette)];
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_overlay_theme_picker_120x36() {
    let mut fx = SnapshotFixture::new();
    let catalog = bitefoundry_theme::discover_themes(&[]);
    let picker = bitefoundry_theme::ThemePickerState::new(catalog, "midnight-dark");
    fx.ui.overlays = vec![Overlay::ThemePicker(Box::new(picker))];
    let rendered = render_snapshot(&mut fx.app, &mut fx.ui, 120, 36);
    insta::assert_snapshot!(rendered);
}
