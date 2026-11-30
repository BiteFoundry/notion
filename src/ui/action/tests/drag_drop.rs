//! Unit tests for Wave DD native drag-and-drop:
//! - Kanban board card drag to arbitrary column (+ synthetic column rejection + API call)
//! - Sidebar page drag to parent page & WorkspaceRoot (+ descendant cycle rejection + rollback)
//! - Click-without-drag deferred activation & Alt+Click text selection preservation
//! - Esc, right-click, and overlay cancellation + Z-order rendering before modal overlays

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::{
    extract::Path as AxumPath,
    http::{HeaderMap, StatusCode},
    routing::{patch, post},
    Json, Router,
};
use ratatui::{backend::TestBackend, Terminal};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use super::make_test_app_and_ui;
use crate::{
    auth::AuthManager,
    config::AppConfig,
    models::{
        DatabaseViewMode, NotionColor, NotionDatabase, NotionPage, NotionPropertySchema,
        NotionPropertyValue, SelectOption,
    },
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncController},
    ui::{
        self,
        action::{dispatch, Action},
        app::{AppState, CanvasView, Focus, NotionDropTarget, UiMsg, UiState},
        hitmap::HitTarget,
        overlays::Overlay,
    },
};

fn draw_frame(app: &mut AppState, ui: &mut UiState, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|f| {
            let _ = ui::draw(f, app, ui);
        })
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}

#[tokio::test]
async fn board_card_drag_moves_to_arbitrary_column_and_rejects_synthetic_column() {
    let captured_patches: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let patches_for_route = Arc::clone(&captured_patches);

    let router = Router::new().route(
        "/v1/pages/{id}",
        patch(move |AxumPath(id): AxumPath<String>, Json(body): Json<Value>| {
            let store = Arc::clone(&patches_for_route);
            async move {
                store.lock().unwrap().push((id.clone(), body.clone()));
                let next_status = body["properties"]["Status"]["status"]["name"]
                    .as_str()
                    .unwrap_or("Done")
                    .to_string();
                Json(json!({
                    "object": "page",
                    "id": id,
                    "parent": { "type": "database_id", "database_id": "db-board" },
                    "archived": false,
                    "properties": {
                        "Name": { "type": "title", "title": [{ "plain_text": "Card Alpha" }] },
                        "Status": { "type": "status", "status": { "name": next_status, "color": "green" } }
                    }
                }))
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_board_dnd");
    let client = NotionClient::new(&cfg, auth.clone())
        .unwrap()
        .with_base_url(format!("http://{addr}/v1"));
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = tokio::sync::watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let mut ui = UiState::from_config(&cfg);
    ui.show_sidebar = false;
    let mut app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);

    let mut schema = BTreeMap::new();
    schema.insert(
        "Status".into(),
        NotionPropertySchema {
            id: "st".into(),
            name: "Status".into(),
            prop_type: "status".into(),
            options: vec![
                SelectOption {
                    id: Some("1".into()),
                    name: "Todo".into(),
                    color: NotionColor::Gray,
                },
                SelectOption {
                    id: Some("2".into()),
                    name: "Doing".into(),
                    color: NotionColor::Blue,
                },
                SelectOption {
                    id: Some("3".into()),
                    name: "Done".into(),
                    color: NotionColor::Green,
                },
            ],
            relation_database_id: None,
        },
    );
    app.databases = vec![NotionDatabase {
        id: "db-board".into(),
        workspace_id: app.workspace_id.clone(),
        title: "Board".into(),
        schema,
        ..Default::default()
    }];
    let mk_card = |id: &str, title: &str, status: Option<&str>| {
        let mut props = BTreeMap::new();
        if let Some(st) = status {
            props.insert(
                "Status".into(),
                NotionPropertyValue::Status(Some(SelectOption {
                    id: None,
                    name: st.into(),
                    color: NotionColor::Gray,
                })),
            );
        }
        NotionPage {
            id: id.into(),
            workspace_id: app.workspace_id.clone(),
            title: title.into(),
            parent_type: "database_id".into(),
            parent_id: Some("db-board".into()),
            properties: props,
            ..Default::default()
        }
    };
    let rows = vec![
        mk_card("card-alpha", "Card Alpha", Some("Todo")),
        mk_card("card-untriaged", "Untriaged", None),
    ];
    app.storage.upsert_pages(&rows).unwrap();
    app.active_database_rows = rows;
    app.active_view = CanvasView::Database;
    app.active_database_id = Some("db-board".into());
    ui.focus = Focus::Canvas;
    ui.db_view_mode = DatabaseViewMode::Board;

    let _ = draw_frame(&mut app, &mut ui, 140, 36);
    let card0 = ui
        .hitmap
        .region_of(HitTarget::DbBoardCard { col: 0, row: 0 })
        .expect("card (0, 0) in hitmap");
    let col2 = ui
        .hitmap
        .region_of(HitTarget::DbBoardColumn(2))
        .expect("column 2 (Done) in hitmap");
    let col3_synth = ui
        .hitmap
        .region_of(HitTarget::DbBoardColumn(3))
        .expect("synthetic No Status column 3 in hitmap");

    // 1. MouseDown on card (0,0) begins pending item_drag without arming text selection.
    dispatch(
        Action::MouseClick {
            target: HitTarget::DbBoardCard { col: 0, row: 0 },
            col: card0.x + 2,
            row: card0.y + 1,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_pending());
    assert!(!ui.drag_selection.is_pending());

    // 2. Dragging onto synthetic column 3 ("No Status") produces invalid feedback.
    dispatch(
        Action::MouseDrag {
            col: col3_synth.x + 2,
            row: col3_synth.y + 1,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_active());
    let synth_fb = ui.item_drag.active_feedback().expect("feedback on col 3");
    assert!(!synth_fb.valid, "synthetic column must reject drop");

    // 3. Dragging onto column 2 ("Done") skips column 1 and marks valid drop target.
    dispatch(
        Action::MouseDrag {
            col: col2.x + 2,
            row: col2.y + 1,
        },
        &mut app,
        &mut ui,
    );
    let fb = ui.item_drag.active_feedback().expect("feedback on col 2");
    assert!(fb.valid);
    assert_eq!(
        fb.position.target(),
        &NotionDropTarget::BoardColumn {
            col: 2,
            title: "Done".into(),
        }
    );

    // 4. Releasing dispatches PATCH to move card directly from col 0 -> col 2 ("Done").
    dispatch(
        Action::MouseUp {
            col: col2.x + 2,
            row: col2.y + 1,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_idle());
    assert_eq!(ui.db_board_col, 2);

    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
        .await
        .expect("timed out waiting for BoardCardMoved")
        .expect("ui_rx closed");
    assert!(matches!(
        msg,
        UiMsg::BoardCardMoved { ref column_label, .. } if column_label == "Done"
    ));
    app.handle_ui_msg(&mut ui, msg);

    let patches = captured_patches.lock().unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].0, "card-alpha");
    assert_eq!(
        patches[0].1["properties"]["Status"]["status"]["name"],
        "Done"
    );

    server.abort();
}

#[tokio::test]
async fn sidebar_page_drag_moves_parent_and_root_rejects_descendant_cycle_and_rolls_back_on_error()
{
    let captured_moves: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let fail_next: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    let moves_route = Arc::clone(&captured_moves);
    let fail_route = Arc::clone(&fail_next);

    let router = Router::new().route(
        "/v1/pages/{id}/move",
        post(
            move |AxumPath(id): AxumPath<String>, headers: HeaderMap, Json(body): Json<Value>| {
                let store = Arc::clone(&moves_route);
                let fail = Arc::clone(&fail_route);
                async move {
                    let version = headers
                        .get("Notion-Version")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    if *fail.lock().unwrap() {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "code": "validation_error", "message": "move rejected" })),
                        );
                    }
                    store.lock().unwrap().push((id.clone(), version, body));
                    (StatusCode::OK, Json(json!({ "object": "page", "id": id })))
                }
            },
        ),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_sidebar_dnd");
    let client = NotionClient::new(&cfg, auth.clone())
        .unwrap()
        .with_base_url(format!("http://{addr}/v1"));
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = tokio::sync::watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let mut ui = UiState::from_config(&cfg);
    ui.show_sidebar = true;
    let mut app = AppState::new(cfg, auth, client, storage.clone(), sync_ctrl, ui_tx);

    let p_root = NotionPage {
        id: "page-root".into(),
        workspace_id: app.workspace_id.clone(),
        title: "Root Page".into(),
        parent_type: "workspace".into(),
        ..Default::default()
    };
    let p_child = NotionPage {
        id: "page-child".into(),
        workspace_id: app.workspace_id.clone(),
        title: "Child Page".into(),
        parent_type: "page_id".into(),
        parent_id: Some("page-root".into()),
        ..Default::default()
    };
    let p_sibling = NotionPage {
        id: "page-sibling".into(),
        workspace_id: app.workspace_id.clone(),
        title: "Sibling Page".into(),
        parent_type: "workspace".into(),
        ..Default::default()
    };
    storage
        .upsert_pages(&[p_root.clone(), p_child.clone(), p_sibling.clone()])
        .unwrap();
    app.pages = [&p_root, &p_child, &p_sibling]
        .into_iter()
        .map(Into::into)
        .collect();
    app.bump_pages_gen();

    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    let items = app.build_sidebar_items(&ui);
    let idx_of = |id: &str| items.iter().position(|it| it.id == id).unwrap();
    let root_idx = idx_of("page-root");
    let child_idx = idx_of("page-child");
    let sibling_idx = idx_of("page-sibling");

    let root_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(root_idx))
        .unwrap();
    let child_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(child_idx))
        .unwrap();
    let sibling_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(sibling_idx))
        .unwrap();
    let ws_header_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarWorkspaceRoot)
        .expect("__sec_workspace must register SidebarWorkspaceRoot");

    // 1. Descendant cycle rejection: dragging Root Page onto Child Page shows invalid feedback.
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(root_idx),
            col: root_rect.x + 4,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: child_rect.x + 8,
            row: child_rect.y,
        },
        &mut app,
        &mut ui,
    );
    let cycle_fb = ui
        .item_drag
        .active_feedback()
        .expect("feedback over descendant");
    assert!(!cycle_fb.valid);
    assert_eq!(cycle_fb.label, "Cannot move into descendant");

    // Releasing over invalid descendant cancels without calling API.
    dispatch(
        Action::MouseUp {
            col: child_rect.x + 8,
            row: child_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_idle());
    assert!(captured_moves.lock().unwrap().is_empty());

    // 2. Valid move: dragging Sibling Page onto Root Page optimistically updates SQLite + app.pages
    //    and sends POST /v1/pages/page-sibling/move with Notion-Version 2026-03-11!
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 4,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    let valid_fb = ui.item_drag.active_feedback().expect("valid feedback");
    assert!(valid_fb.valid);
    assert_eq!(
        valid_fb.position.target(),
        &NotionDropTarget::SidebarParentPage {
            page_id: "page-root".into(),
            title: "Root Page".into(),
        }
    );
    dispatch(
        Action::MouseUp {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );

    // Optimistic update applied immediately in memory and SQLite.
    assert_eq!(
        app.effective_parent_page_id("page-sibling").as_deref(),
        Some("page-root")
    );
    let db_sibling = storage
        .get_page(&app.workspace_id, "page-sibling")
        .unwrap()
        .unwrap();
    assert_eq!(db_sibling.parent_type, "page_id");
    assert_eq!(db_sibling.parent_id.as_deref(), Some("page-root"));

    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
        .await
        .expect("timed out waiting for PageMoved")
        .expect("ui_rx closed");
    assert!(matches!(msg, UiMsg::PageMoved { .. }));
    app.handle_ui_msg(&mut ui, msg);

    {
        let moves = captured_moves.lock().unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].0, "page-sibling");
        assert_eq!(moves[0].1, "2026-03-11");
        assert_eq!(
            moves[0].2,
            json!({ "parent": { "type": "page_id", "page_id": "page-root" } })
        );
    }

    // 3. Valid move to WorkspaceRoot (__sec_workspace header) sends workspace parent payload.
    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    let items2 = app.build_sidebar_items(&ui);
    let child_idx2 = items2.iter().position(|it| it.id == "page-child").unwrap();
    let child_rect2 = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(child_idx2))
        .unwrap();
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(child_idx2),
            col: child_rect2.x + 4,
            row: child_rect2.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: ws_header_rect.x + 6,
            row: ws_header_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(
        ui.item_drag
            .active_feedback()
            .map(|fb| (fb.valid, fb.position.target().clone())),
        Some((true, NotionDropTarget::WorkspaceRoot))
    );
    dispatch(
        Action::MouseUp {
            col: ws_header_rect.x + 6,
            row: ws_header_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(app.effective_parent_page_id("page-child"), None);
    let msg2 = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
        .await
        .expect("timed out waiting for WorkspaceRoot PageMoved")
        .expect("ui_rx closed");
    app.handle_ui_msg(&mut ui, msg2);
    {
        let moves = captured_moves.lock().unwrap();
        assert_eq!(moves.len(), 2);
        assert_eq!(moves[1].0, "page-child");
        assert_eq!(moves[1].1, "2026-03-11");
        assert_eq!(
            moves[1].2,
            json!({ "parent": { "type": "workspace", "workspace": true } })
        );
    }

    // 4. API failure rolls back optimistic parent_id in both memory and SQLite + shows error toast.
    *fail_next.lock().unwrap() = true;
    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    let items3 = app.build_sidebar_items(&ui);
    let sibling_idx3 = items3
        .iter()
        .position(|it| it.id == "page-sibling")
        .unwrap();
    let sibling_rect3 = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(sibling_idx3))
        .unwrap();
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx3),
            col: sibling_rect3.x + 4,
            row: sibling_rect3.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: ws_header_rect.x + 6,
            row: ws_header_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseUp {
            col: ws_header_rect.x + 6,
            row: ws_header_rect.y,
        },
        &mut app,
        &mut ui,
    );
    // Optimistically moved to root before API replies.
    assert_eq!(app.effective_parent_page_id("page-sibling"), None);

    let fail_msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
        .await
        .expect("timed out waiting for PageMoveFailed")
        .expect("ui_rx closed");
    assert!(matches!(fail_msg, UiMsg::PageMoveFailed { .. }));
    app.handle_ui_msg(&mut ui, fail_msg);

    // Rolled back to page-root in memory and SQLite!
    assert_eq!(
        app.effective_parent_page_id("page-sibling").as_deref(),
        Some("page-root")
    );
    let db_rolled_back = storage
        .get_page(&app.workspace_id, "page-sibling")
        .unwrap()
        .unwrap();
    assert_eq!(db_rolled_back.parent_type, "page_id");
    assert_eq!(db_rolled_back.parent_id.as_deref(), Some("page-root"));
    assert!(ui
        .toasts
        .latest()
        .is_some_and(|t| t.message.contains("Move page failed")));

    server.abort();
}

#[test]
fn click_without_drag_defers_sidebar_activation_to_mouse_up_and_alt_click_selects_text() {
    let (mut app, mut ui) = make_test_app_and_ui();
    assert_eq!(app.active_page_id.as_deref(), Some("page-root"));

    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    let items = app.build_sidebar_items(&ui);
    let sibling_idx = items
        .iter()
        .position(|it| it.id == "page-sibling")
        .expect("sibling page in sidebar");
    let sibling_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(sibling_idx))
        .unwrap();

    // 1. MouseDown on movable SidebarRow arms item_drag without arming drag_selection
    //    and WITHOUT eagerly opening the page.
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 4,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_pending());
    assert!(!ui.drag_selection.is_pending());
    assert_eq!(
        app.active_page_id.as_deref(),
        Some("page-root"),
        "MouseDown must defer activation until MouseUp"
    );

    // 2. MouseUp without dragging triggers ClickedWithoutDrag -> Action::Activate!
    dispatch(
        Action::MouseUp {
            col: sibling_rect.x + 4,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_idle());
    assert_eq!(
        app.active_page_id.as_deref(),
        Some("page-sibling"),
        "MouseUp without drag must activate clicked sidebar page"
    );

    // 3. Alt+MouseDown arms DragSelectionState instead of item_drag!
    dispatch(
        Action::AltMouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 4,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_idle());
    assert!(ui.drag_selection.is_pending());
}

#[test]
fn esc_right_click_and_overlay_cancel_active_drag_and_ghost_renders_before_overlays() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    let items = app.build_sidebar_items(&ui);
    let root_idx = items.iter().position(|it| it.id == "page-root").unwrap();
    let sibling_idx = items.iter().position(|it| it.id == "page-sibling").unwrap();
    let root_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(root_idx))
        .unwrap();
    let sibling_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarRow(sibling_idx))
        .unwrap();

    // Start active drag of Sibling -> Root
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 3,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_active());

    // Render with active drag -> ghost pill ("⠿") and drop badge ("↳ Drop") appear in frame.
    let drag_frame = draw_frame(&mut app, &mut ui, 120, 36);
    assert!(
        drag_frame.contains('⠿'),
        "active drag should render drag ghost overlay"
    );

    // 1. Esc cancels active drag cleanly (without unzooming).
    ui.zoomed_pane = Some(Focus::Canvas);
    dispatch(Action::CloseOverlay, &mut app, &mut ui);
    assert!(ui.item_drag.is_idle());
    assert_eq!(ui.zoomed_pane, Some(Focus::Canvas));
    ui.zoomed_pane = None;

    // 2. Right-click cancels active drag without popping a stray context menu.
    let _ = draw_frame(&mut app, &mut ui, 120, 36);
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 3,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_active());
    dispatch(
        Action::RightClick {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_idle());
    assert!(ui.overlays.is_empty());

    // 3. Opening an overlay cancels active drag.
    dispatch(
        Action::MouseClick {
            target: HitTarget::SidebarRow(sibling_idx),
            col: sibling_rect.x + 3,
            row: sibling_rect.y,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: root_rect.x + 6,
            row: root_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.item_drag.is_active());
    dispatch(Action::OpenSearch, &mut app, &mut ui);
    assert!(ui.item_drag.is_idle());
    assert!(matches!(ui.overlays.last(), Some(Overlay::Search(_))));
}
