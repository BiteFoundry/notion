use ratatui::{backend::TestBackend, layout::Rect, Terminal};

use super::make_test_app_and_ui;
use crate::{
    auth::AuthManager,
    config::AppConfig,
    img_preview::TerminalImageProtocol,
    models::{
        DatabaseViewMode, NotionBlock, NotionBlockKind, NotionMediaRef, NotionPage,
        NotionPageDetail, RichTextSpan,
    },
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncController},
    ui::{
        self,
        action::{dispatch, Action},
        app::{AppState, CanvasView, Focus, UiMsg, UiState},
        hitmap::{ButtonId, HitTarget, ScrollId},
        overlays::{image_preview::ImagePreviewOverlay, Overlay, OverlayOutcome},
    },
};

#[tokio::test]
async fn download_uses_block_id_to_refresh_a_cached_attachment() {
    use axum::{routing::get, Json, Router};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fresh = format!("{base}/fresh");
    let router = Router::new()
        .route(
            "/blocks/blk-img-1",
            get(move || async move {
                Json(serde_json::json!({"id":"blk-img-1","type":"file","file":{
                    "type":"file","file":{"url":fresh},"name":"attachment.txt"
                }}))
            }),
        )
        .route("/fresh", get(|| async { "attachment contents" }))
        .route(
            "/expired",
            get(|| async { axum::http::StatusCode::FORBIDDEN }),
        );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut app, mut ui) = make_test_app_and_ui();
    app.client = app.client.clone().with_base_url(base.clone());
    let dir = tempfile::tempdir().unwrap();
    app.config.download_dir = dir.path().display().to_string();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.ui_tx = tx;
    app.active_page_detail.as_mut().unwrap().media[0].url = format!("{base}/expired");
    dispatch(Action::DownloadMedia(0), &mut app, &mut ui);
    assert!(matches!(rx.recv().await.unwrap(), UiMsg::TaskDone { .. }));
    assert_eq!(
        std::fs::read(dir.path().join("attachment.txt")).unwrap(),
        b"attachment contents"
    );
}

#[test]
fn test_mouse_scroll_routes_by_hovered_pane_sidebar_canvas_database_and_comments() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    ui.comments_drawer_open = true;
    app.pages.extend(
        (0..40)
            .map(|i| NotionPage {
                id: format!("wheel-{i}"),
                title: format!("Wheel page {i}"),
                parent_type: "workspace".into(),
                workspace_id: app.workspace_id.clone(),
                ..Default::default()
            })
            .map(|page| (&page).into()),
    );
    app.bump_pages_gen();

    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    // 1. Scroll over Sidebar (col = 5)
    let before_sidebar = ui.sidebar_selected;
    dispatch(
        Action::MouseScroll {
            delta: 3,
            column: 5,
            row: 10,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.sidebar_scroll, 3);
    assert!(!ui.sidebar_follow_selected);
    assert_eq!(ui.sidebar_selected, before_sidebar);
    assert_eq!(ui.focus, Focus::Canvas);
    assert_eq!(ui.canvas_scroll, 0);
    assert_eq!(ui.comments_scroll, 0);

    // 2. Scroll over Page Canvas (col = 60)
    dispatch(
        Action::MouseScroll {
            delta: 4,
            column: 60,
            row: 10,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.canvas_scroll, 4);
    assert_eq!(ui.comments_scroll, 0);

    // 3. Scroll over Comments Drawer (col = 130)
    dispatch(
        Action::MouseScroll {
            delta: 3,
            column: 130,
            row: 10,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.comments_scroll, 3);
    assert_eq!(ui.canvas_scroll, 4);

    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let sidebar = ui
        .hitmap
        .region_of(HitTarget::Pane(Focus::Sidebar))
        .unwrap();
    let col = sidebar.right() - 1;
    let target = ui.hitmap.hit(sidebar.y, col).unwrap();
    let HitTarget::Scrollbar {
        id: ScrollId::Sidebar,
        geom,
    } = target
    else {
        panic!("expected a sidebar scrollbar");
    };
    assert_eq!(geom.scroll_offset, 3);
    dispatch(
        Action::MouseClick {
            target,
            col,
            row: geom.thumb_top,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col,
            row: sidebar.bottom() - 1,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.sidebar_scroll, geom.max_scroll());
    assert_eq!(ui.sidebar_selected, before_sidebar);
    dispatch(
        Action::MouseUp {
            col,
            row: sidebar.bottom() - 1,
        },
        &mut app,
        &mut ui,
    );
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(ui
        .hitmap
        .region_of(HitTarget::SidebarRow(geom.content_len - 1))
        .is_some());

    ui.focus = Focus::Sidebar;
    dispatch(Action::ScrollTop, &mut app, &mut ui);
    assert_eq!(ui.sidebar_scroll, 0);
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(ui.sidebar_follow_selected);
    assert!(ui
        .hitmap
        .region_of(HitTarget::SidebarRow(ui.sidebar_selected))
        .is_some());

    // 4. Switch to Database View (Table, List, Board)
    ui.focus = Focus::Canvas;
    app.active_view = CanvasView::Database;
    app.active_database_id = Some("db-1".into());
    ui.comments_drawer_open = false;

    for mode in [DatabaseViewMode::Table, DatabaseViewMode::List] {
        ui.db_view_mode = mode;
        ui.db_selected_row = 0;
        terminal
            .draw(|f| {
                ui::draw(f, &mut app, &mut ui);
            })
            .unwrap();
        dispatch(
            Action::MouseScroll {
                delta: 2,
                column: 60,
                row: 10,
            },
            &mut app,
            &mut ui,
        );
        assert_eq!(ui.db_selected_row, 2, "failed for {mode:?}");
        dispatch(
            Action::MouseScroll {
                delta: -1,
                column: 60,
                row: 10,
            },
            &mut app,
            &mut ui,
        );
        assert_eq!(ui.db_selected_row, 1, "failed scroll up for {mode:?}");
    }

    // Board mode: hovering card in column 1 switches db_board_col and scrolls db_board_row
    ui.db_view_mode = DatabaseViewMode::Board;
    ui.db_board_col = 0;
    ui.db_board_row = 0;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let card_rect = ui
        .hitmap
        .region_of(HitTarget::DbBoardCard { col: 1, row: 0 })
        .expect("board card col=1 row=0 should be in hitmap");
    dispatch(
        Action::MouseScroll {
            delta: 1,
            column: card_rect.x + 1,
            row: card_rect.y + 1,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.db_board_col, 1);
    assert_eq!(ui.db_board_row, 1);
}

#[test]
fn test_canvas_scroll_clamps_after_scroll_bottom_so_wheel_up_responds_immediately() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();

    dispatch(Action::ScrollBottom, &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, u16::MAX / 2);

    // Drawing clamps ui.canvas_scroll back to exact max_scroll
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let clamped_max = ui.canvas_scroll;
    assert!(clamped_max > 0 && clamped_max < 200);

    // Immediately wheeling up moves canvas_scroll back by 3 without lag
    dispatch(
        Action::MouseScroll {
            delta: -3,
            column: 60,
            row: 10,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.canvas_scroll, clamped_max.saturating_sub(3));
}

#[test]
fn test_clicking_outside_overlay_on_canvas_margin_closes_overlay_and_clears_pixel_graphic() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.overlays.push(Overlay::help());
    ui.active_pixel_graphic = Some((
        "hd:page-root:0".into(),
        Rect::new(10, 5, 40, 20),
        TerminalImageProtocol::Sixel,
    ));

    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    // Top-left margin inside sidebar/canvas outside the centered Help overlay
    let target = ui
        .hitmap
        .hit(2, 2)
        .expect("outside click must hit a Pane backdrop target");
    assert!(!matches!(
        target,
        HitTarget::OverlayBody | HitTarget::OverlayItem { .. }
    ));

    dispatch(
        Action::MouseClick {
            target,
            col: 2,
            row: 2,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.overlays.is_empty());
    assert!(ui.active_pixel_graphic.is_none());
}

#[tokio::test]
async fn test_clicking_nth_image_chip_opens_matching_media_index_and_sidebar_arrow_toggles_tree() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    // 1. Verify Bookmark block registered as ChildCard(2)
    assert!(ui.hitmap.region_of(HitTarget::ChildCard(2)).is_some());

    // 2. Clicking 2nd MediaChip (block index 1) opens ImagePreviewOverlay at index == 1
    let chip2 = ui
        .hitmap
        .region_of(HitTarget::MediaChip(1))
        .expect("2nd image MediaChip should be mapped");
    let hit = ui.hitmap.hit(chip2.y, chip2.x).unwrap();
    assert_eq!(hit, HitTarget::MediaChip(1));
    dispatch(
        Action::MouseClick {
            target: hit,
            col: chip2.x,
            row: chip2.y,
        },
        &mut app,
        &mut ui,
    );
    match ui.overlays.last() {
        Some(Overlay::ImagePreview(ov)) => {
            assert_eq!(ov.index, 1);
            assert_eq!(ov.current().unwrap().url, "https://example.com/2.png");
        }
        other => panic!("expected ImagePreview overlay, got {other:?}"),
    }
    ui.overlays.clear();

    // 3. Clicking SidebarToggle arrow toggles collapsed_nodes while keeping Focus::Sidebar
    let items = app.build_sidebar_items(&ui);
    let root_idx = items
        .iter()
        .position(|it| it.id == "page-root")
        .expect("root page in sidebar");
    let toggle_rect = ui
        .hitmap
        .region_of(HitTarget::SidebarToggle(root_idx))
        .expect("collapsible root page arrow should be in hitmap");
    let arrow_hit = ui.hitmap.hit(toggle_rect.y, toggle_rect.x + 1).unwrap();
    assert_eq!(arrow_hit, HitTarget::SidebarToggle(root_idx));

    ui.focus = Focus::Canvas;
    dispatch(
        Action::MouseClick {
            target: arrow_hit,
            col: toggle_rect.x + 1,
            row: toggle_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.focus, Focus::Sidebar);
    assert!(ui.collapsed_nodes.contains("page-root"));

    // Clicking again expands it and stays in Focus::Sidebar
    dispatch(
        Action::MouseClick {
            target: arrow_hit,
            col: toggle_rect.x + 1,
            row: toggle_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.focus, Focus::Sidebar);
    assert!(!ui.collapsed_nodes.contains("page-root"));

    // 4. Page Header metadata badges (💬 N and 🖼 N media) are clickable. The status bar's
    //    `C Comments` hint (row 35) also targets ToggleComments, so scan above it.
    let header_x = |btn| {
        (0..35u16)
            .flat_map(|r| (0..140u16).map(move |c| (r, c)))
            .find(|&(r, c)| ui.hitmap.hit(r, c) == Some(HitTarget::Button(btn)))
            .map(|(_, c)| c)
            .expect("metadata badge should be clickable")
    };
    assert!(header_x(ButtonId::ImagePreview) > header_x(ButtonId::ToggleComments));
}

#[tokio::test]
async fn test_html_returned_from_image_auto_routes_to_html_preview() {
    use axum::{http::header, routing::get, Router};
    use tokio::net::TcpListener;

    // Mock HTTP endpoint pretending to be an image URL but returning HTML!
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let html_body = "<!DOCTYPE html><html><head><title>Auth Gate</title></head><body><h1>Sign in required</h1><button onclick=\"document.querySelector('h1').textContent='Clicked'\">Continue</button></body></html>";
    let router = Router::new().route(
        "/signed-photo",
        get(move || async move {
            (
                axum::http::StatusCode::OK,
                [(header::CONTENT_TYPE, "image/png")],
                html_body,
            )
        }),
    );
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_route_test");
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = tokio::sync::watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let mut ui = UiState::from_config(&cfg);
    let mut app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);
    let page = NotionPage {
        id: "page-html-img".into(),
        title: "HTML Image Test".into(),
        ..Default::default()
    };
    let url = format!("http://{addr}/signed-photo");
    app.active_view = CanvasView::Page;
    app.active_page_id = Some(page.id.clone());
    app.active_page_detail = Some(NotionPageDetail {
        page,
        blocks: vec![NotionBlock {
            id: "blk-img-html".into(),
            page_id: "page-html-img".into(),
            kind: NotionBlockKind::Image {
                url: url.clone(),
                caption: vec![RichTextSpan::plain("Broken Photo")],
                is_hosted: false,
            },
            ..Default::default()
        }],
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: vec![NotionMediaRef {
            block_id: "blk-img-html".into(),
            url,
            display_name: "Broken Photo".into(),
            mime_type: "image/png".into(),
            is_image: true,
        }],
    });

    dispatch(Action::OpenImagePreview, &mut app, &mut ui);
    assert!(matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))));

    // Wait for LoadPreviewImage background task to sniff HTML and send HtmlPreviewLoaded
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
        .await
        .expect("timed out waiting for HtmlPreviewLoaded")
        .expect("ui_rx closed");
    match &msg {
        UiMsg::HtmlPreviewLoaded { title, html, .. } => {
            assert_eq!(title, "Broken Photo");
            assert!(html.contains("Sign in required"));
        }
        _ => panic!("expected UiMsg::HtmlPreviewLoaded, got another UiMsg"),
    }

    app.handle_ui_msg(&mut ui, msg);
    assert_eq!(ui.overlays.len(), 1);
    match ui.overlays.last() {
        Some(Overlay::HtmlPreview(ov)) => {
            assert!(ov.session.js_active);
            assert!(ov.session.raw_html().contains("Sign in required"));
        }
        other => panic!("expected Overlay::HtmlPreview replacing ImagePreview, got {other:?}"),
    }

    server_handle.abort();
}

#[test]
fn test_html_file_block_mime_code_preview_pill_notion_button_and_all_button_pills() {
    use crate::parser::{collect_media_refs, parse_notion_block};

    // 1. Parse Notion `button` blocks (rich_text, plain text, and fallback "Button")
    let btn_rt = parse_notion_block(
        &serde_json::json!({
            "id": "blk-btn-1",
            "type": "button",
            "button": { "rich_text": [{ "plain_text": "Deploy Release" }] }
        }),
        "page-1",
        None,
    );
    assert_eq!(btn_rt.plain_text(), "Deploy Release");
    assert!(matches!(btn_rt.kind, NotionBlockKind::Button { .. }));

    let btn_fallback = parse_notion_block(
        &serde_json::json!({
            "id": "blk-btn-2",
            "type": "button",
            "button": {}
        }),
        "page-1",
        None,
    );
    assert_eq!(btn_fallback.plain_text(), "Button");

    // 2. Parse `.html` File block & `.html`/`.svg` Image blocks -> verify media refs never mark them as raster image!
    let html_file = parse_notion_block(
        &serde_json::json!({
            "id": "blk-file-html",
            "type": "file",
            "file": {
                "type": "external",
                "name": "dashboard.html",
                "external": { "url": "https://example.com/dashboard.html" }
            }
        }),
        "page-1",
        None,
    );
    let fake_img_html = parse_notion_block(
        &serde_json::json!({
            "id": "blk-img-htm",
            "type": "image",
            "image": {
                "type": "external",
                "external": { "url": "https://example.com/viewer.htm" }
            }
        }),
        "page-1",
        None,
    );
    let fake_img_svg = parse_notion_block(
        &serde_json::json!({
            "id": "blk-img-svg",
            "type": "image",
            "image": {
                "type": "external",
                "external": { "url": "https://example.com/diagram.svg" }
            }
        }),
        "page-1",
        None,
    );
    let html_code = NotionBlock {
        id: "blk-code-html".into(),
        page_id: "page-1".into(),
        kind: NotionBlockKind::Code {
            rich_text: vec![RichTextSpan::plain(
                "<h1>Embedded HTML</h1><button onclick=\"alert('hi')\">Go</button>",
            )],
            language: "html".into(),
            caption: Vec::new(),
        },
        ..Default::default()
    };

    let blocks = vec![btn_rt, html_file, fake_img_html, fake_img_svg, html_code];
    let media_refs = collect_media_refs(&blocks);
    assert_eq!(media_refs.len(), 3);
    assert_eq!(media_refs[0].mime_type, "text/html");
    assert!(!media_refs[0].is_image);
    assert_eq!(media_refs[1].mime_type, "text/html");
    assert!(!media_refs[1].is_image);
    assert_eq!(media_refs[2].mime_type, "image/svg+xml");
    assert!(media_refs[2].is_image);

    // 3. Render page canvas with these blocks and verify HitMap targets + ButtonIds
    let (mut app, mut ui) = make_test_app_and_ui();
    let page = NotionPage {
        id: "page-1".into(),
        title: "Interactive Page".into(),
        url: "https://www.notion.so/page-1".into(),
        ..Default::default()
    };
    app.active_view = CanvasView::Page;
    app.active_page_id = Some(page.id.clone());
    app.active_page_detail = Some(NotionPageDetail {
        page,
        blocks,
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: media_refs,
    });
    ui.focus = Focus::Canvas;

    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(screen.contains("⚡") && screen.contains("Deploy Release"));
    assert!(screen.contains("Preview HTML"));
    assert!(screen.contains("dashboard.html"));

    // Verify previously missing ButtonIds are now wired in HitMap!
    for btn in [
        ButtonId::ToggleSidebar,
        ButtonId::Search,
        ButtonId::CommandPalette,
        ButtonId::ToggleFavorite,
        ButtonId::QuickAppend,
        ButtonId::NewChildPage,
        ButtonId::EditPage,
        ButtonId::OpenWeb,
        ButtonId::LinkExtractor,
        ButtonId::ToggleHrefs,
        ButtonId::Attachments,
    ] {
        assert!(
            ui.hitmap.region_of(HitTarget::Button(btn)).is_some(),
            "expected ButtonId::{btn:?} to be registered in HitMap"
        );
    }

    // 4. Clicking Notion `button` block shows toast & Confirm dialog offering to open Notion page URL
    let btn_rect = ui
        .hitmap
        .region_of(HitTarget::NotionButton(0))
        .expect("NotionButton(0) should be in hitmap");
    dispatch(
        Action::MouseClick {
            target: HitTarget::NotionButton(0),
            col: btn_rect.x + 2,
            row: btn_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(
        ui.toasts
            .latest()
            .is_some_and(|t| t.message.contains("Deploy Release")),
        "clicking Notion button should display an informative toast"
    );
    assert!(matches!(ui.overlays.last(), Some(Overlay::Confirm(_))));
    ui.overlays.clear();

    // 5. Clicking `[▶ Preview HTML]` pill on the HTML code block opens Overlay::HtmlPreview!
    let code_pill = ui
        .hitmap
        .region_of(HitTarget::CodeHtmlPreview(4))
        .expect("CodeHtmlPreview(4) pill should be in hitmap");
    dispatch(
        Action::MouseClick {
            target: HitTarget::CodeHtmlPreview(4),
            col: code_pill.x + 1,
            row: code_pill.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(matches!(ui.overlays.last(), Some(Overlay::HtmlPreview(_))));
    ui.overlays.clear();

    // 6. Pressing 'v' in Attachments overlay on `.html` item dispatches FetchHtmlPreview,
    //    and on `.svg` item opens native ImagePreviewOverlay!
    let mut att = crate::ui::overlays::attachments::AttachmentsState::default();
    match att.handle(&Action::Input('v'), &app) {
        OverlayOutcome::CloseAndDispatch(Action::FetchHtmlPreview { title, url, .. }) => {
            assert_eq!(title, "dashboard.html");
            assert_eq!(url, "https://example.com/dashboard.html");
        }
        other => panic!("expected FetchHtmlPreview for HTML attachment, got {other:?}"),
    }
    att.selected = 2; // diagram.svg
    match att.handle(&Action::Input('v'), &app) {
        OverlayOutcome::CloseAndDispatch(Action::OpenImagePreviewAt(2)) => {}
        other => panic!("expected OpenImagePreviewAt(2) for SVG attachment, got {other:?}"),
    }
}

#[tokio::test]
async fn test_open_media_url_refreshes_signed_s3_url_and_svg_renders_natively_in_image_preview() {
    use axum::{extract::Path as AxumPath, http::header, routing::get, Json, Router};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let fresh_s3_url = "https://prod-files-secure.s3.us-west-2.amazonaws.com/ws/blk-s3/fresh.png?X-Amz-Expires=3600&X-Amz-Signature=fresh_sig_999".to_string();
    let fresh_for_route = fresh_s3_url.clone();
    let svg_body = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\"><rect width=\"24\" height=\"24\" fill=\"teal\"/></svg>";

    let router = Router::new()
        .route(
            "/v1/blocks/{id}",
            get(move |AxumPath(id): AxumPath<String>| {
                let fresh = fresh_for_route.clone();
                async move {
                    Json(serde_json::json!({
                        "id": id,
                        "type": "image",
                        "has_children": false,
                        "image": {
                            "type": "file",
                            "file": { "url": fresh },
                            "caption": [{ "plain_text": "Signed Shot" }]
                        }
                    }))
                }
            }),
        )
        .route(
            "/diagram.svg",
            get(move || async move {
                (
                    axum::http::StatusCode::OK,
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    svg_body,
                )
            }),
        );
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_s3_refresh_test");
    let client = NotionClient::new(&cfg, auth.clone())
        .unwrap()
        .with_base_url(format!("{base_url}/v1"));
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = tokio::sync::watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let mut ui = UiState::from_config(&cfg);
    let mut app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);

    let stale_s3_url = "https://prod-files-secure.s3.us-west-2.amazonaws.com/ws/blk-s3/old.png?X-Amz-Expires=3600&X-Amz-Signature=expired_sig_000".to_string();
    let svg_url = format!("{base_url}/diagram.svg");
    let page = NotionPage {
        id: "page-s3".into(),
        title: "S3 Refresh Test".into(),
        ..Default::default()
    };
    app.active_view = CanvasView::Page;
    app.active_page_id = Some(page.id.clone());
    app.active_page_detail = Some(NotionPageDetail {
        page: page.clone(),
        blocks: vec![NotionBlock {
            id: "blk-s3".into(),
            page_id: page.id.clone(),
            kind: NotionBlockKind::Image {
                url: stale_s3_url.clone(),
                caption: vec![RichTextSpan::plain("Signed Shot")],
                is_hosted: true,
            },
            ..Default::default()
        }],
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: vec![
            NotionMediaRef {
                block_id: "blk-s3".into(),
                url: stale_s3_url.clone(),
                display_name: "Signed Shot".into(),
                mime_type: "image/png".into(),
                is_image: true,
            },
            NotionMediaRef {
                block_id: "blk-svg".into(),
                url: svg_url.clone(),
                display_name: "diagram.svg".into(),
                mime_type: "image/png".into(),
                is_image: true,
            },
        ],
    });

    // Open ImagePreviewOverlay and press 'o' -> dispatches OpenMediaUrl and refreshes signed S3 URL!
    let ov =
        ImagePreviewOverlay::from_notion_page(app.active_page_detail.as_ref().unwrap(), Some(0))
            .unwrap();
    assert_eq!(ov.current().unwrap().block_id, "blk-s3");
    ui.overlays.push(Overlay::ImagePreview(ov));

    dispatch(Action::Input('o'), &mut app, &mut ui);

    let mut got_refreshed = false;
    for _ in 0..3 {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
            .await
            .expect("timed out waiting for MediaUrlRefreshed")
            .expect("ui_rx closed");
        if let UiMsg::MediaUrlRefreshed {
            ref page_id,
            ref block_id,
            ref url,
        } = msg
        {
            assert_eq!(page_id, "page-s3");
            assert_eq!(block_id, "blk-s3");
            assert_eq!(url, &fresh_s3_url);
            got_refreshed = true;
        }
        app.handle_ui_msg(&mut ui, msg);
        if got_refreshed {
            break;
        }
    }
    assert!(got_refreshed, "expected UiMsg::MediaUrlRefreshed");
    assert_eq!(
        app.active_page_detail.as_ref().unwrap().media[0].url,
        fresh_s3_url
    );
    match ui.overlays.last() {
        Some(Overlay::ImagePreview(ov)) => {
            assert_eq!(ov.items[0].url, fresh_s3_url);
        }
        other => panic!("expected ImagePreviewOverlay with refreshed URL, got {other:?}"),
    }

    // Now verify LoadPreviewImage on genuine SVG renders natively via ImagePreviewOverlay (no <div> HTML wrapping!)
    // or returns a clean feature-gated error when compiled without `svg-graphics`.
    if let Some(Overlay::ImagePreview(ref mut ov)) = ui.overlays.last_mut() {
        ov.index = 1; // diagram.svg
    }
    dispatch(Action::LoadPreviewImage, &mut app, &mut ui);
    #[cfg(feature = "svg-graphics")]
    {
        let mut got_svg_rendered = false;
        for _ in 0..4 {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
                .await
                .expect("timed out waiting for SVG ImageRendered")
                .expect("ui_rx closed");
            if let UiMsg::ImageRendered { ref rendered, .. } = msg {
                assert_eq!(rendered.format_label, "SVG");
                assert_eq!(rendered.width_px, 24);
                assert_eq!(rendered.height_px, 24);
                assert!(!rendered.lines.is_empty() || rendered.pixel_payload.is_some());
                got_svg_rendered = true;
                app.handle_ui_msg(&mut ui, msg);
                break;
            }
            app.handle_ui_msg(&mut ui, msg);
        }
        assert!(
            got_svg_rendered,
            "expected SVG to render natively via ImageRendered"
        );
    }
    #[cfg(not(feature = "svg-graphics"))]
    {
        let mut got_svg_err = false;
        for _ in 0..4 {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv())
                .await
                .expect("timed out waiting for SVG ImagePreviewFailed")
                .expect("ui_rx closed");
            if let UiMsg::ImagePreviewFailed { ref error, .. } = msg {
                assert!(error.contains("svg-graphics"), "unexpected error: {error}");
                got_svg_err = true;
                app.handle_ui_msg(&mut ui, msg);
                break;
            }
            app.handle_ui_msg(&mut ui, msg);
        }
        assert!(
            got_svg_err,
            "expected SVG preview to return a clean svg-graphics feature error"
        );
    }
    assert!(matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))));

    server_handle.abort();
}

#[test]
fn test_canvas_move_down_advances_scroll_and_keeps_selected_block_visible() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();

    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(ui.selected_block, 0);
    assert_eq!(ui.canvas_scroll, 0);

    // MoveDown increments selected_block AND advances canvas_scroll
    dispatch(Action::MoveDown, &mut app, &mut ui);
    assert_eq!(ui.selected_block, 1);
    assert_eq!(ui.canvas_scroll, 1);
    assert!(ui.canvas_follow_selected);

    // Navigating 35 blocks down auto-scrolls canvas_scroll so selected block stays in viewport
    for _ in 0..35 {
        dispatch(Action::MoveDown, &mut app, &mut ui);
    }
    assert_eq!(ui.selected_block, 36);
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(
        ui.canvas_scroll >= 15,
        "expected canvas_scroll to follow selected block, got {}",
        ui.canvas_scroll
    );
    assert!(!ui.canvas_follow_selected);

    // MouseScroll freely scrolls without snapping back to selected_block
    let before_wheel = ui.canvas_scroll;
    dispatch(
        Action::MouseScroll {
            delta: -6,
            column: 60,
            row: 10,
        },
        &mut app,
        &mut ui,
    );
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(ui.canvas_scroll, before_wheel.saturating_sub(6));
}

#[test]
fn regression_m0_modal_backdrop_isolates_workspace_and_lower_overlay_buttons() {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let (mut app, mut ui) = make_test_app_and_ui();
    assert!(app.open_inline_editor(&mut ui));
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    // Underlying workspace has `[Ext $EDITOR]` registered at `ext_rect`.
    let ext_rect = ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::EditExternal))
        .expect("inline editor must register EditExternal button");

    // Open a modal overlay (Help) on top of the inline editor.
    ui.overlays.push(Overlay::help());
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    // Workspace button MUST be wiped from hitmap; clicking its coordinates hits OverlayBackdrop.
    assert!(ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::EditExternal))
        .is_none());
    let hit = ui
        .hitmap
        .hit(ext_rect.y, ext_rect.x + 1)
        .expect("backdrop must catch outside clicks");
    assert_eq!(hit, HitTarget::OverlayBackdrop);

    // Right-click on backdrop is cleanly ignored (no stray context menu!).
    let right_ev = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: ext_rect.x + 1,
        row: ext_rect.y,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(
        crate::ui::event::mouse_to_action(right_ev, &ui.hitmap),
        None
    );

    // Left-click at underlying EditExternal coordinates dismisses modal and NEVER launches $EDITOR!
    dispatch(
        Action::MouseClick {
            target: hit,
            col: ext_rect.x + 1,
            row: ext_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.overlays.is_empty(), "outside click must dismiss modal");
    assert!(
        !ui.editor_requested,
        "modal backdrop must prevent click-through to underlying EditExternal button"
    );

    // Stacked overlays: Confirm on top of HtmlPreview wipes HtmlServeBrowser from active hitmap.
    ui.overlays
        .push(Overlay::html_preview("Doc", "<h1>Hi</h1>".into()));
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let serve_rect = ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::HtmlServeBrowser))
        .expect("HtmlPreview registers HtmlServeBrowser");

    ui.overlays.push(Overlay::confirm("Confirm?", None));
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::HtmlServeBrowser))
        .is_none());
    let stacked_hit = ui
        .hitmap
        .hit(serve_rect.y, serve_rect.x + 1)
        .expect("stacked backdrop hit");
    assert_eq!(stacked_hit, HitTarget::OverlayBackdrop);
    dispatch(
        Action::MouseClick {
            target: stacked_hit,
            col: serve_rect.x + 1,
            row: serve_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(
        ui.overlays.len(),
        1,
        "clicking outside Confirm dismisses only Confirm without triggering HtmlServeBrowser"
    );
    assert!(matches!(ui.overlays.last(), Some(Overlay::HtmlPreview(_))));
}

#[test]
fn regression_m0_theme_picker_mouse_hover_filter_preview_confirm_and_cancel() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let original_bg = ui.theme.bg_canvas;
    dispatch(
        Action::OpenOverlay(crate::ui::overlays::OverlayKind::ThemePicker),
        &mut app,
        &mut ui,
    );

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    assert!(ui.theme_picker_layout.modal_area.width > 0);
    assert!(!ui.theme_picker_layout.row_rects.is_empty());

    // 1. Pick an unselected row to hover & single-click preview.
    let initial_selected = match ui.overlays.last() {
        Some(Overlay::ThemePicker(p)) => p.selected,
        other => panic!("expected ThemePicker, got {other:?}"),
    };
    let (target_idx, target_rect) = ui
        .theme_picker_layout
        .row_rects
        .iter()
        .copied()
        .find(|&(idx, _)| idx != initial_selected)
        .expect("at least one unselected theme row");

    // Hover updates `theme_picker_hover`
    dispatch(
        Action::MouseMove {
            col: target_rect.x + 2,
            row: target_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.theme_picker_hover, Some(target_idx));

    // Clicking filter bar activates filter typing
    let filter_rect = ui.theme_picker_layout.filter_area;
    let filter_hit = ui
        .hitmap
        .hit(filter_rect.y, filter_rect.x + 1)
        .expect("filter hit target");
    assert_eq!(filter_hit, HitTarget::ThemePickerFilter);
    dispatch(
        Action::MouseClick {
            target: filter_hit,
            col: filter_rect.x + 1,
            row: filter_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ThemePicker(p)) if p.filter_active
    ));

    // First click on an unselected row selects & live-previews without closing
    let row_hit = ui
        .hitmap
        .hit(target_rect.y, target_rect.x + 2)
        .expect("row hit target");
    assert_eq!(row_hit, HitTarget::ThemePickerRow(target_idx));
    dispatch(
        Action::MouseClick {
            target: row_hit,
            col: target_rect.x + 2,
            row: target_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ThemePicker(p)) if p.selected == target_idx
    ));

    // Clicking outside modal (OverlayBackdrop) cancels and reverts theme + clears hover
    let backdrop_hit = ui.hitmap.hit(0, 0).expect("backdrop hit");
    assert_eq!(backdrop_hit, HitTarget::OverlayBackdrop);
    dispatch(
        Action::MouseClick {
            target: backdrop_hit,
            col: 0,
            row: 0,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.overlays.is_empty());
    assert_eq!(ui.theme_picker_hover, None);
    assert_eq!(ui.theme.bg_canvas, original_bg);

    // Re-open, select a row, click the already-selected row again -> confirms & closes
    dispatch(
        Action::OpenOverlay(crate::ui::overlays::OverlayKind::ThemePicker),
        &mut app,
        &mut ui,
    );
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let (confirm_idx, confirm_rect) = ui.theme_picker_layout.row_rects[2];
    dispatch(
        Action::MouseClick {
            target: HitTarget::ThemePickerRow(confirm_idx),
            col: confirm_rect.x + 1,
            row: confirm_rect.y,
        },
        &mut app,
        &mut ui,
    );
    // Second click on same selected row confirms & closes modal
    dispatch(
        Action::MouseClick {
            target: HitTarget::ThemePickerRow(confirm_idx),
            col: confirm_rect.x + 1,
            row: confirm_rect.y,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.overlays.is_empty());
    assert_eq!(ui.theme_picker_hover, None);
}

#[tokio::test]
async fn regression_m0_image_preview_toolbar_mouse_controls() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let ov =
        ImagePreviewOverlay::from_notion_page(app.active_page_detail.as_ref().unwrap(), Some(0))
            .expect("two images in fixture");
    ui.overlays.push(Overlay::ImagePreview(ov));

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    for btn in [
        ButtonId::ImagePrev,
        ButtonId::ImageNext,
        ButtonId::ImageZoomOut,
        ButtonId::ImageZoomIn,
        ButtonId::ImageZoomReset,
        ButtonId::ImageProtocol,
    ] {
        assert!(
            ui.hitmap.region_of(HitTarget::Button(btn)).is_some(),
            "expected ImagePreview toolbar pill {btn:?} in hitmap"
        );
    }

    let click_btn = |btn: ButtonId, app: &mut AppState, ui: &mut UiState| {
        let r = ui
            .hitmap
            .region_of(HitTarget::Button(btn))
            .expect("button in hitmap");
        dispatch(
            Action::MouseClick {
                target: HitTarget::Button(btn),
                col: r.x,
                row: r.y,
            },
            app,
            ui,
        );
    };

    // [→] next image, [←] prev image
    click_btn(ButtonId::ImageNext, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(ov)) if ov.index == 1
    ));
    click_btn(ButtonId::ImagePrev, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(ov)) if ov.index == 0
    ));

    // [+] zoom in, [-] zoom out, [+] then [Fit] reset
    click_btn(ButtonId::ImageZoomIn, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(ov)) if ov.zoom_pct == 125
    ));
    click_btn(ButtonId::ImageZoomOut, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(ov)) if ov.zoom_pct == 100
    ));
    click_btn(ButtonId::ImageZoomIn, &mut app, &mut ui);
    click_btn(ButtonId::ImageZoomReset, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(ov)) if ov.zoom_pct == 100
    ));

    // [Protocol] cycles graphics protocol
    let before_proto = ui.graphics_caps.protocol;
    click_btn(ButtonId::ImageProtocol, &mut app, &mut ui);
    assert_ne!(ui.graphics_caps.protocol, before_proto);
}

#[test]
fn regression_m1_drag_selection_highlight_osc52_and_jitter_threshold() {
    use ratatui::style::Modifier;

    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    let lay = ui
        .canvas_block_layouts
        .iter()
        .find(|l| l.block_id == "blk-p-0")
        .cloned()
        .expect("paragraph 0 layout");
    let start_col = lay.first_text_x;
    let row = lay.first_screen_row;
    let hit = ui.hitmap.hit(row, start_col).expect("paragraph hit");

    // 1. 0-1 cell jitter does NOT activate drag selection or emit OSC 52.
    dispatch(
        Action::MouseClick {
            target: hit,
            col: start_col,
            row,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: start_col + 1,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert!(!ui.drag_selection.is_active());
    dispatch(
        Action::MouseUp {
            col: start_col + 1,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.pending_osc52.is_none());

    // 2. Dragging >= 2 cells across text highlights cells while the drag is active.
    ui.block_editor = None;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();

    let hit2 = ui.hitmap.hit(row, start_col).expect("paragraph hit 2");
    dispatch(
        Action::MouseClick {
            target: hit2,
            col: start_col,
            row,
        },
        &mut app,
        &mut ui,
    );
    dispatch(
        Action::MouseDrag {
            col: start_col + 8,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.drag_selection.is_active());

    // Render with active selection -> cells get Modifier::REVERSED
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(terminal.backend().buffer()[(start_col + 2, row)]
        .modifier
        .contains(Modifier::REVERSED));

    // Release -> commits a persistent `Selected` highlight; nothing is copied until Ctrl+C / y.
    dispatch(
        Action::MouseUp {
            col: start_col + 8,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.drag_selection.has_selection());
    assert!(ui.pending_osc52.is_none(), "mouse-up must not auto-copy");
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert!(terminal.backend().buffer()[(start_col + 2, row)]
        .modifier
        .contains(Modifier::REVERSED));
}

fn draw_test_frame(terminal: &mut Terminal<TestBackend>, app: &mut AppState, ui: &mut UiState) {
    terminal
        .draw(|f| {
            ui::draw(f, app, ui);
        })
        .unwrap();
}

/// Drags across the first 9 cells of paragraph 0 and releases; returns `(start_col, row)`.
fn select_first_paragraph(
    terminal: &mut Terminal<TestBackend>,
    app: &mut AppState,
    ui: &mut UiState,
) -> (u16, u16) {
    ui.block_editor = None;
    draw_test_frame(terminal, app, ui);
    let lay = ui
        .canvas_block_layouts
        .iter()
        .find(|l| l.block_id == "blk-p-0")
        .cloned()
        .expect("paragraph 0 layout");
    let (col, row) = (lay.first_text_x, lay.first_screen_row);
    let target = ui.hitmap.hit(row, col).expect("paragraph hit");
    dispatch(Action::MouseClick { target, col, row }, app, ui);
    dispatch(Action::MouseDrag { col: col + 8, row }, app, ui);
    draw_test_frame(terminal, app, ui);
    dispatch(Action::MouseUp { col: col + 8, row }, app, ui);
    assert!(ui.drag_selection.has_selection());
    (col, row)
}

#[test]
fn drag_selection_persists_until_explicit_copy_or_clear() {
    use bitefoundry_tui_mouse::encode_osc52;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::style::Modifier;

    use crate::ui::{event::resolve_key_with_leader, overlays::OverlayKind};

    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let (mut app, mut ui) = make_test_app_and_ui();
    // The selected row itself uses REVERSED in monochrome, masking the drag highlight.
    ui.theme = crate::ui::theme::Theme::clean_dark();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    let (col, row) = select_first_paragraph(&mut terminal, &mut app, &mut ui);
    let expected = ui.drag_selection.selected_text().expect("selected text");
    assert_eq!(expected, "Paragraph");
    assert!(ui.pending_osc52.is_none());

    // Ctrl+C copies (OSC 52 + toast) instead of quitting, even with the block editor open.
    assert!(ui.block_editor.is_some());
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let act = resolve_key_with_leader(ctrl_c, &mut ui, false);
    assert_eq!(act, Some(Action::CopyDragSelection));
    assert!(!dispatch(act.unwrap(), &mut app, &mut ui));
    assert_eq!(ui.pending_osc52.take(), Some(encode_osc52(&expected)));
    assert!(ui
        .toasts
        .latest()
        .is_some_and(|t| t.message == "Copied selection (9 chars)"));
    assert!(ui.drag_selection.has_selection());

    // `y` types into the open block editor, but copies in read mode.
    let y = resolve_key_with_leader(key(KeyCode::Char('y')), &mut ui, false);
    assert_eq!(y, Some(Action::Input('y')));
    ui.block_editor = None;
    let y = resolve_key_with_leader(key(KeyCode::Char('y')), &mut ui, false);
    assert_eq!(y, Some(Action::CopyDragSelection));
    dispatch(y.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.pending_osc52.take(), Some(encode_osc52(&expected)));

    // Esc clears the highlight and is consumed; the next Esc falls through.
    let esc = resolve_key_with_leader(key(KeyCode::Esc), &mut ui, false);
    assert_eq!(esc, Some(Action::ClearDragSelection));
    dispatch(esc.unwrap(), &mut app, &mut ui);
    assert!(!ui.drag_selection.has_selection());
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    assert!(!terminal.backend().buffer()[(col + 2, row)]
        .modifier
        .contains(Modifier::REVERSED));
    let esc = resolve_key_with_leader(key(KeyCode::Esc), &mut ui, false);
    assert_ne!(esc, Some(Action::ClearDragSelection));

    // A new click, opening an overlay, or switching pages drops the selection.
    select_first_paragraph(&mut terminal, &mut app, &mut ui);
    let target = ui.hitmap.hit(row, col).expect("paragraph hit");
    dispatch(Action::MouseClick { target, col, row }, &mut app, &mut ui);
    assert!(!ui.drag_selection.has_selection());

    select_first_paragraph(&mut terminal, &mut app, &mut ui);
    dispatch(Action::OpenOverlay(OverlayKind::Help), &mut app, &mut ui);
    assert!(!ui.drag_selection.has_selection());
    ui.overlays.clear();

    select_first_paragraph(&mut terminal, &mut app, &mut ui);
    app.open_page("page-child", &mut ui, true);
    assert!(!ui.drag_selection.has_selection());
}

#[tokio::test]
async fn ctrl_c_cancels_the_new_page_modal_and_reopening_restores_its_draft() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::ui::{event::resolve_key_with_leader, overlays::notion_form::NotionFormMode};

    let (mut app, mut ui) = make_test_app_and_ui();
    // Submitting must not reach the real API; a closed port fails fast in the background.
    app.client = app
        .client
        .clone()
        .with_base_url("http://127.0.0.1:9/v1".to_string());
    app.open_page("page-root", &mut ui, true);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let form = |ui: &UiState| match ui.overlays.last() {
        Some(Overlay::NotionForm(f)) => (f.mode, f.title.clone(), f.body.clone()),
        other => panic!(
            "expected the New Page modal, got {:?}",
            other.map(Overlay::kind)
        ),
    };

    dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
    for ch in "Plan".chars() {
        dispatch(Action::Input(ch), &mut app, &mut ui);
    }
    dispatch(Action::Tab, &mut app, &mut ui);
    for ch in "Body".chars() {
        dispatch(Action::Input(ch), &mut app, &mut ui);
    }
    let act = resolve_key_with_leader(ctrl_c, &mut ui, false);
    assert_eq!(act, Some(Action::CloseOverlay));
    assert!(
        !dispatch(act.unwrap(), &mut app, &mut ui),
        "Ctrl+C must not quit"
    );
    assert!(ui.overlays.is_empty());

    // Another parent starts empty; the same parent gets the draft back.
    app.open_page("page-sibling", &mut ui, true);
    dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
    assert_eq!(
        form(&ui),
        (NotionFormMode::NewChildPage, String::new(), String::new())
    );
    dispatch(Action::CloseOverlay, &mut app, &mut ui);
    app.open_page("page-root", &mut ui, true);
    dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
    assert_eq!(
        form(&ui),
        (NotionFormMode::NewChildPage, "Plan".into(), "Body".into())
    );

    // Submitting clears the draft.
    dispatch(Action::Activate, &mut app, &mut ui);
    assert!(ui.overlays.is_empty());
    dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
    assert_eq!(
        form(&ui),
        (NotionFormMode::NewChildPage, String::new(), String::new())
    );
}

#[test]
fn ctrl_c_in_a_text_modal_copies_an_active_selection_first() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::ui::event::resolve_key_with_leader;

    let (mut app, mut ui) = make_test_app_and_ui();
    app.open_page("page-root", &mut ui, true);
    dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
    for ch in "Selectable title".chars() {
        dispatch(Action::Input(ch), &mut app, &mut ui);
    }
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    let buf = terminal.backend().buffer().clone();
    let (col, row) = (0..buf.area.height)
        .find_map(|y| {
            let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            let x = line.find("Selectable")?;
            Some((line[..x].chars().count() as u16, y))
        })
        .expect("title rendered");
    let target = HitTarget::OverlayBody;
    dispatch(Action::MouseClick { target, col, row }, &mut app, &mut ui);
    dispatch(Action::MouseDrag { col: col + 10, row }, &mut app, &mut ui);
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    dispatch(Action::MouseUp { col: col + 10, row }, &mut app, &mut ui);
    let picked = ui.drag_selection.selected_text();
    assert_eq!(picked.as_deref(), Some("Selectable"));

    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let act = resolve_key_with_leader(ctrl_c, &mut ui, false);
    assert_eq!(act, Some(Action::CopyDragSelection));
    assert!(!dispatch(act.unwrap(), &mut app, &mut ui));
    assert!(ui.pending_osc52.is_some());
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::NotionForm(f)) if f.title == "Selectable title"
    ));
}

#[test]
fn drag_selection_copies_rows_scrolled_offscreen_and_edge_scrolls() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    let lay = ui
        .canvas_block_layouts
        .iter()
        .find(|l| l.block_id == "blk-p-0")
        .cloned()
        .expect("paragraph 0 layout");
    let (col, row) = (lay.first_text_x, lay.first_screen_row);
    let target = ui.hitmap.hit(row, col).expect("paragraph hit");
    dispatch(Action::MouseClick { target, col, row }, &mut app, &mut ui);
    ui.block_editor = None;
    dispatch(
        Action::MouseDrag {
            col: col + 8,
            row: row + 1,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.drag_selection.is_active());
    draw_test_frame(&mut terminal, &mut app, &mut ui);

    let screen = format!("{:?}", terminal.backend().buffer());
    assert!(
        screen.contains("Paragraph line number 0 "),
        "paragraph 0 visible before scroll"
    );

    // Wheel-scroll while dragging until paragraph 0 leaves the viewport.
    let pane = ui.drag_selection.pane().expect("selection pane");
    let delta = (row - pane.y + 2) as i16;
    let scroll = Action::MouseScroll {
        delta,
        column: col,
        row,
    };
    dispatch(scroll, &mut app, &mut ui);
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    let screen = format!("{:?}", terminal.backend().buffer());
    assert!(
        !screen.contains("Paragraph line number 0 "),
        "paragraph 0 still visible"
    );

    // Dragging past the pane's bottom edge auto-scrolls the canvas by one row.
    let before = ui.canvas_scroll;
    let below = Action::MouseDrag {
        col: col + 8,
        row: pane.bottom(),
    };
    dispatch(below, &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, before + 1);
    draw_test_frame(&mut terminal, &mut app, &mut ui);

    dispatch(
        Action::MouseUp {
            col: col + 8,
            row: pane.bottom(),
        },
        &mut app,
        &mut ui,
    );
    let text = ui.drag_selection.selected_text().expect("selected text");
    assert!(text.starts_with("Paragraph line number 0"), "{text}");
    assert!(text.contains("Paragraph line number 1"), "{text}");
    assert!(ui.pending_osc52.is_none());
}

#[test]
fn status_bar_left_hints_are_clickable() {
    use ratatui::buffer::Buffer;

    use crate::ui::overlays::OverlayKind;

    fn hint_x(buf: &Buffer, row: u16, label: &str) -> u16 {
        let cells: Vec<&str> = (0..buf.area.width)
            .map(|x| buf[(x, row)].symbol())
            .collect();
        let n = label.chars().count();
        let x = (0..cells.len() - n).find(|&x| cells[x..x + n].concat() == label);
        x.unwrap_or_else(|| panic!("{label} not rendered")) as u16
    }

    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;
    let mut terminal = Terminal::new(TestBackend::new(200, 36)).unwrap();
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    let row = 35;
    let page_hints = [
        ("Ctrl+M Src", ButtonId::ToggleEditorMode),
        ("a Append", ButtonId::QuickAppend),
        ("e Full Edit", ButtonId::EditPage),
        ("n New", ButtonId::NewChildPage),
        ("C Comments", ButtonId::ToggleComments),
        ("Ctrl+K Find", ButtonId::CommandPalette),
        ("? Help", ButtonId::Help),
    ];
    for (label, btn) in page_hints {
        let x = hint_x(terminal.backend().buffer(), row, label);
        let last = x + label.len() as u16 - 1;
        for col in [x, last] {
            assert_eq!(
                ui.hitmap.hit(row, col),
                Some(HitTarget::Button(btn)),
                "{label}"
            );
        }
    }
    let x = hint_x(terminal.backend().buffer(), row, "? Help");
    let target = ui.hitmap.hit(row, x).unwrap();
    dispatch(
        Action::MouseClick {
            target,
            col: x,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert!(matches!(ui.overlays.last(), Some(o) if o.kind() == OverlayKind::Help));

    ui.overlays.clear();
    app.open_database("db-1", &mut ui, false);
    draw_test_frame(&mut terminal, &mut app, &mut ui);
    let x = hint_x(terminal.backend().buffer(), row, "2 Board");
    let target = ui.hitmap.hit(row, x).unwrap();
    assert_eq!(target, HitTarget::DbViewTab(DatabaseViewMode::Board));
    dispatch(
        Action::MouseClick {
            target,
            col: x,
            row,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.db_view_mode, DatabaseViewMode::Board);
    let x = hint_x(terminal.backend().buffer(), row, "f Filter");
    assert_eq!(
        ui.hitmap.hit(row, x),
        Some(HitTarget::Button(ButtonId::DbFilter))
    );
}

#[test]
fn regression_m1_click_tracker_divider_drag_scrollbar_and_alt_m_toggle() {
    use std::time::{Duration, Instant};

    use bitefoundry_tui_mouse::{ClickKind, ClickTracker};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Position;

    use crate::ui::hitmap::{DividerId, ScrollId};

    // 1. 450ms ClickTracker deterministic boundary check
    let mut tracker = ClickTracker::new();
    let t0 = Instant::now();
    assert_eq!(
        tracker.record_at(Position::new(10, 5), t0),
        ClickKind::Single
    );
    assert_eq!(
        tracker.record_at(Position::new(11, 5), t0 + Duration::from_millis(450)),
        ClickKind::Double
    );
    assert_eq!(
        tracker.record_at(Position::new(10, 5), t0 + Duration::from_millis(901)),
        ClickKind::Single
    );

    // 2. Timed double-click on Database row (single selects, double opens)
    let (mut app, mut ui) = make_test_app_and_ui();
    app.active_view = CanvasView::Database;
    app.active_database_id = Some("db-1".into());
    ui.db_view_mode = DatabaseViewMode::Table;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let row2 = ui
        .hitmap
        .region_of(HitTarget::DbRow(2))
        .expect("DbRow(2) hit region");
    dispatch(
        Action::MouseClick {
            target: HitTarget::DbRow(2),
            col: row2.x + 2,
            row: row2.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(app.active_view, CanvasView::Database);
    assert_eq!(ui.db_selected_row, 2);
    // Second rapid click opens the row page
    dispatch(
        Action::MouseClick {
            target: HitTarget::DbRow(2),
            col: row2.x + 2,
            row: row2.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(app.active_view, CanvasView::Page);
    assert_eq!(app.active_page_id.as_deref(), Some("row-2"));

    // 3. PaneDividerDrag on Sidebar vertical divider (`│`)
    let (mut app, mut ui) = make_test_app_and_ui();
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(ui.sidebar_width_override, None);
    let div_rect = ui
        .hitmap
        .region_of(HitTarget::PaneDivider(DividerId::Sidebar))
        .expect("Sidebar PaneDivider must be registered");
    assert!(div_rect.width >= 2);
    let div_x = div_rect.x + div_rect.width / 2;
    dispatch(
        Action::MouseClick {
            target: HitTarget::PaneDivider(DividerId::Sidebar),
            col: div_x,
            row: div_rect.y + 5,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.divider_drag.is_dragging());
    dispatch(
        Action::MouseDrag {
            col: div_x + 10,
            row: div_rect.y + 5,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.sidebar_width_override, Some(38));
    // Clamps cleanly to min 16 when dragged far left
    dispatch(
        Action::MouseDrag {
            col: 0,
            row: div_rect.y + 5,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.sidebar_width_override, Some(16));
    dispatch(
        Action::MouseUp {
            col: 0,
            row: div_rect.y + 5,
        },
        &mut app,
        &mut ui,
    );
    assert!(!ui.divider_drag.is_dragging());
    assert_eq!(ui.sidebar_width_override, Some(16));

    // 4. Scrollbar track click & thumb drag on Page Canvas
    ui.sidebar_width_override = None;
    ui.canvas_scroll = 0;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let canvas_rect = ui
        .hitmap
        .region_of(HitTarget::Pane(Focus::Canvas))
        .expect("Canvas pane rect");
    let sb_hit = ui
        .hitmap
        .hit(canvas_rect.y, canvas_rect.right().saturating_sub(1))
        .expect("Canvas scrollbar hit");
    let geom = match sb_hit {
        HitTarget::Scrollbar {
            id: ScrollId::Canvas,
            geom,
        } => geom,
        other => panic!("expected Canvas Scrollbar, got {other:?}"),
    };
    assert!(geom.is_scrollable());

    // Click below thumb -> PageDown
    let below_thumb = geom.track.bottom().saturating_sub(1);
    dispatch(
        Action::MouseClick {
            target: sb_hit,
            col: geom.track.x,
            row: below_thumb,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(
        ui.canvas_scroll as usize,
        geom.page_step().min(geom.max_scroll())
    );

    // Reset to top, re-draw, grab thumb, drag to bottom -> reaches exact max_scroll
    ui.canvas_scroll = 0;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let sb_hit2 = ui
        .hitmap
        .hit(canvas_rect.y, canvas_rect.right().saturating_sub(1))
        .expect("Canvas scrollbar hit 2");
    let geom2 = match sb_hit2 {
        HitTarget::Scrollbar {
            id: ScrollId::Canvas,
            geom,
        } => geom,
        other => panic!("expected Canvas Scrollbar, got {other:?}"),
    };
    dispatch(
        Action::MouseClick {
            target: sb_hit2,
            col: geom2.track.x,
            row: geom2.thumb_top,
        },
        &mut app,
        &mut ui,
    );
    assert!(ui.scrollbar_drag.is_dragging());
    dispatch(
        Action::MouseDrag {
            col: geom2.track.x,
            row: geom2.track.bottom().saturating_sub(1),
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.canvas_scroll as usize, geom2.max_scroll());
    dispatch(
        Action::MouseUp {
            col: geom2.track.x,
            row: geom2.track.bottom().saturating_sub(1),
        },
        &mut app,
        &mut ui,
    );
    assert!(!ui.scrollbar_drag.is_dragging());

    // 5. Alt+M mouse capture toggle works in Canvas & Overlay focus
    let alt_m = KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT);
    assert_eq!(
        crate::ui::event::key_to_action(
            alt_m,
            Focus::Canvas,
            &ui.keymap,
            false,
            false,
            DatabaseViewMode::Table
        ),
        Some(Action::ToggleMouseCapture)
    );
    assert_eq!(
        crate::ui::event::key_to_action(
            alt_m,
            Focus::Overlay,
            &ui.keymap,
            false,
            false,
            DatabaseViewMode::Table
        ),
        Some(Action::ToggleMouseCapture)
    );
    assert!(ui.hover.capture_enabled);
    dispatch(Action::ToggleMouseCapture, &mut app, &mut ui);
    assert!(!ui.hover.capture_enabled);
    assert!(ui.mouse_capture_sync_needed);
    dispatch(Action::ToggleMouseCapture, &mut app, &mut ui);
    assert!(ui.hover.capture_enabled);
}

#[tokio::test]
async fn failed_create_restores_only_when_no_page_was_created() {
    use axum::{
        http::StatusCode,
        routing::{patch, post},
        Json, Router,
    };
    for partial in [false, true] {
        let (mut app, mut ui) = make_test_app_and_ui();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        app.client = app
            .client
            .clone()
            .with_base_url(format!("http://{}/v1", listener.local_addr().unwrap()));
        let router = Router::new()
            .route(
                "/v1/pages",
                post(move || async move {
                    (
                        if partial {
                            StatusCode::OK
                        } else {
                            StatusCode::BAD_REQUEST
                        },
                        Json(serde_json::json!({"id":"new-page"})),
                    )
                }),
            )
            .route(
                "/v1/blocks/new-page/children",
                patch(|| async { StatusCode::BAD_REQUEST }),
            );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        app.ui_tx = tx;
        app.open_page("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", &mut ui, false);
        let body = "# heading\n\n".repeat(101);
        dispatch(
            Action::SubmitCreatePage {
                title: "Test".into(),
                icon: None,
                body: body.clone(),
                in_database: false,
            },
            &mut app,
            &mut ui,
        );
        let msg = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap();
        app.handle_ui_msg(&mut ui, msg);
        if partial {
            assert!(ui
                .toasts
                .latest()
                .unwrap()
                .message
                .contains("notion pages append new-page"));
            assert!(ui.form_drafts.is_empty());
        }
        dispatch(Action::OpenNewPageModal, &mut app, &mut ui);
        let Some(Overlay::NotionForm(form)) = ui.overlays.last() else {
            panic!()
        };
        assert_eq!(form.title, if partial { "" } else { "Test" });
        assert_eq!(form.body, if partial { String::new() } else { body });
    }
}

#[test]
fn failed_append_and_comments_resume_on_their_page_without_overwriting_input() {
    let (mut app, mut ui) = make_test_app_and_ui();
    app.open_page("page-sibling", &mut ui, false);
    let failed = |text: &str| UiMsg::CommentSendFailed {
        page_id: "page-root".into(),
        text: text.into(),
        error: "offline".into(),
    };
    app.handle_ui_msg(&mut ui, failed("first"));
    assert!(ui.comment_reply_input.is_empty());
    app.handle_ui_msg(
        &mut ui,
        UiMsg::AppendFailed {
            page_id: "page-root".into(),
            text: "append me".into(),
            error: "offline".into(),
        },
    );
    ui.comment_reply_input = "sibling draft".into();
    app.open_page("page-root", &mut ui, false);
    assert_eq!(ui.comment_reply_input, "first");
    app.handle_ui_msg(&mut ui, failed("second"));
    app.handle_ui_msg(&mut ui, failed("third"));
    assert_eq!(ui.comment_reply_input, "first");
    ui.focus = Focus::Comments;
    for _ in 0..5 {
        dispatch(Action::Backspace, &mut app, &mut ui);
    }
    assert_eq!(ui.comment_reply_input, "second");
    app.open_page("page-sibling", &mut ui, false);
    assert_eq!(ui.comment_reply_input, "sibling draft");
    app.open_page("page-root", &mut ui, false);
    assert_eq!(ui.comment_reply_input, "second");
    assert_eq!(ui.comment_drafts["page-root"][0], "third");
    dispatch(Action::OpenQuickAppend, &mut app, &mut ui);
    assert!(matches!(ui.overlays.last(),Some(Overlay::NotionForm(f)) if f.body=="append me"));
    assert!(ui.form_drafts.is_empty());
}
