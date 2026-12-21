//! Comprehensive Wave S2 UX craft tests:
//! - S2.1: Single-key pane zoom (`z`/`Z`, Korean `ㅋ`, `Esc` unzoom, `ZOOM` + `[z] Unzoom` chrome)
//! - S2.2: List-focus preview scroll (`J`/`K`, `Ctrl+D`/`Ctrl+U` + Korean 2-beolsik IME)
//! - S2.3: Destructive confirm modal (`DestructiveUppercaseY` + `Shift+Y` / Korean `Shift+ㅛ`)
//! - S2.4: Single-source-of-truth `ActionRegistry` + `which-key` leader popups (`g`, `y`)
//! - S2.6: 4 color tiers + `ASCII_ICONS` (`--no-nerd-fonts`) rendering matrix

use std::time::Instant;

use bitefoundry_tui_chrome::{ConfirmFriction, IconSet, LeaderState, ASCII_ICONS};
use ratatui::{
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    Terminal,
};

use super::make_test_app_and_ui;
use crate::ui::{
    self,
    action::{dispatch, Action, NotionActionId, NotionActionScope, NOTION_ACTIONS},
    app::{CanvasView, Focus, UiMsg},
    event::resolve_key_with_leader,
    hitmap::{ButtonId, HitTarget},
    overlays::Overlay,
    theme::Theme,
};

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn render_text(
    app: &mut crate::ui::app::AppState,
    ui: &mut crate::ui::app::UiState,
    w: u16,
    h: u16,
) -> String {
    let backend = TestBackend::new(w, h);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let _ = ui::draw(frame, app, ui);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..h {
        for x in 0..w {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn s2_1_single_key_pane_zoom_korean_ime_esc_unzoom_and_text_input_safety() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Sidebar;
    ui.comments_drawer_open = true;

    // 1. `z` from Sidebar zooms the active Canvas pane and shifts focus to Canvas.
    let act = resolve_key_with_leader(
        press(KeyCode::Char('z'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(act, Some(Action::ToggleZoom));
    dispatch(act.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.zoomed_pane, Some(Focus::Canvas));
    assert_eq!(ui.focus, Focus::Canvas);

    // Rendered zoomed frame shows ZOOM badge, [z] Unzoom hint, and hides Sidebar/Comments panes.
    let zoomed_text = render_text(&mut app, &mut ui, 120, 36);
    assert!(zoomed_text.contains("ZOOM"), "zoomed:\n{zoomed_text}");
    assert!(zoomed_text.contains("[z] Unzoom"), "zoomed:\n{zoomed_text}");
    assert!(ui
        .hitmap
        .region_of(HitTarget::Pane(Focus::Sidebar))
        .is_none());
    assert!(ui
        .hitmap
        .region_of(HitTarget::Pane(Focus::Comments))
        .is_none());
    assert!(ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::ToggleZoom))
        .is_some());

    // 2. Korean 2-beolsik `ㅋ` toggles zoom off cleanly.
    let ko_unzoom = resolve_key_with_leader(
        press(KeyCode::Char('ㅋ'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(ko_unzoom, Some(Action::ToggleZoom));
    dispatch(ko_unzoom.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.zoomed_pane, None);

    // 3. `Shift+ㅋ` (`Z`) zooms back in, and `Esc` unzooms when no overlay/leader/editor is active.
    let ko_zoom = resolve_key_with_leader(
        press(KeyCode::Char('ㅋ'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(ko_zoom, Some(Action::ToggleZoom));
    dispatch(ko_zoom.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.zoomed_pane, Some(Focus::Canvas));

    let esc = resolve_key_with_leader(press(KeyCode::Esc, KeyModifiers::NONE), &mut ui, false);
    assert_eq!(esc, Some(Action::CloseOverlay));
    dispatch(esc.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.zoomed_pane, None);

    // 4. Clicking `[z] Unzoom` pill also toggles zoom.
    dispatch(Action::ToggleZoom, &mut app, &mut ui);
    let _ = render_text(&mut app, &mut ui, 120, 36);
    let zoom_btn = ui
        .hitmap
        .region_of(HitTarget::Button(ButtonId::ToggleZoom))
        .unwrap();
    dispatch(
        Action::MouseClick {
            target: HitTarget::Button(ButtonId::ToggleZoom),
            col: zoom_btn.x,
            row: zoom_btn.y,
        },
        &mut app,
        &mut ui,
    );
    assert_eq!(ui.zoomed_pane, None);

    // 5. Typing `z` or `ㅋ` inside inline editor / comments / search overlay NEVER triggers zoom.
    assert!(app.open_inline_editor(&mut ui));
    let editor_z = resolve_key_with_leader(
        press(KeyCode::Char('z'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(editor_z, Some(Action::Input('z')));
    assert_eq!(ui.zoomed_pane, None);
    let _ = app.close_inline_editor_and_flush(&mut ui);

    ui.focus = Focus::Comments;
    let comment_z = resolve_key_with_leader(
        press(KeyCode::Char('z'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(comment_z, Some(Action::Input('z')));

    ui.focus = Focus::Canvas;
    ui.overlays.push(Overlay::search());
    let search_z = resolve_key_with_leader(
        press(KeyCode::Char('z'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(search_z, Some(Action::Input('z')));
}

#[test]
fn s2_2_sidebar_list_focus_preview_scroll_and_korean_ime() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Sidebar;
    ui.sidebar_selected = 1;
    ui.canvas_scroll = 0;
    let _ = render_text(&mut app, &mut ui, 120, 36);

    // Shift+J scrolls Page preview down by 3 lines without leaving Sidebar.
    let j_down = resolve_key_with_leader(
        press(KeyCode::Char('J'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(j_down, Some(Action::PreviewScrollDown));
    dispatch(j_down.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.focus, Focus::Sidebar);
    assert_eq!(ui.sidebar_selected, 1);
    assert_eq!(ui.canvas_scroll, 3);

    // Korean Shift+ㅓ also scrolls preview down by +3.
    let ko_down = resolve_key_with_leader(
        press(KeyCode::Char('ㅓ'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(ko_down, Some(Action::PreviewScrollDown));
    dispatch(ko_down.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, 6);

    // Shift+K and Korean Shift+ㅏ scroll preview up by -3 each.
    let k_up = resolve_key_with_leader(
        press(KeyCode::Char('K'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(k_up, Some(Action::PreviewScrollUp));
    dispatch(k_up.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, 3);

    let ko_up = resolve_key_with_leader(
        press(KeyCode::Char('ㅏ'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(ko_up, Some(Action::PreviewScrollUp));
    dispatch(ko_up.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, 0);

    // Ctrl+D & Korean Ctrl+ㅇ scroll preview down by half-page without moving focus.
    let ctrl_d = resolve_key_with_leader(
        press(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut ui,
        false,
    );
    assert_eq!(ctrl_d, Some(Action::PreviewScrollHalfPageDown));
    dispatch(ctrl_d.unwrap(), &mut app, &mut ui);
    let half_step = ui.canvas_scroll;
    assert!(half_step >= 10, "expected half-page step, got {half_step}");
    assert_eq!(ui.focus, Focus::Sidebar);

    let ko_ctrl_d = resolve_key_with_leader(
        press(KeyCode::Char('ㅇ'), KeyModifiers::CONTROL),
        &mut ui,
        false,
    );
    assert_eq!(ko_ctrl_d, Some(Action::PreviewScrollHalfPageDown));
    dispatch(ko_ctrl_d.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, half_step * 2);

    // Ctrl+U & Korean Ctrl+ㅕ scroll preview back up by half-page.
    let ctrl_u = resolve_key_with_leader(
        press(KeyCode::Char('u'), KeyModifiers::CONTROL),
        &mut ui,
        false,
    );
    assert_eq!(ctrl_u, Some(Action::PreviewScrollHalfPageUp));
    dispatch(ctrl_u.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, half_step);

    let ko_ctrl_u = resolve_key_with_leader(
        press(KeyCode::Char('ㅕ'), KeyModifiers::CONTROL),
        &mut ui,
        false,
    );
    assert_eq!(ko_ctrl_u, Some(Action::PreviewScrollHalfPageUp));
    dispatch(ko_ctrl_u.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.canvas_scroll, 0);
    assert_eq!(ui.focus, Focus::Sidebar);

    // Database preview scroll from Sidebar also scrolls db_selected_row without moving focus.
    app.active_view = CanvasView::Database;
    app.active_database_id = Some("db-1".into());
    ui.db_selected_row = 0;
    dispatch(Action::PreviewScrollDown, &mut app, &mut ui);
    assert_eq!(ui.focus, Focus::Sidebar);
    assert_eq!(ui.db_selected_row, 3);
    dispatch(Action::PreviewScrollUp, &mut app, &mut ui);
    assert_eq!(ui.db_selected_row, 0);
}

#[tokio::test]
async fn s2_3_destructive_archive_confirm_requires_shift_y_and_standard_quit_accepts_enter() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Canvas;

    // 1. Archive page opens DestructiveUppercaseY with blast_radius rows.
    dispatch(Action::ConfirmArchivePage, &mut app, &mut ui);
    match ui.overlays.last() {
        Some(Overlay::Confirm(dlg)) => {
            assert_eq!(dlg.spec.friction, ConfirmFriction::DestructiveUppercaseY);
            assert!(
                dlg.spec.blast_radius.len() >= 3,
                "expected structured blast radius rows"
            );
            assert!(dlg.spec.blast_radius.iter().any(|(k, _)| k == "Page"));
        }
        other => panic!("expected destructive confirm dialog, got {other:?}"),
    }

    // Enter, lowercase 'y', and unshifted Korean 'ㅛ' MUST be ignored (modal remains open).
    for key in [
        press(KeyCode::Enter, KeyModifiers::NONE),
        press(KeyCode::Char('y'), KeyModifiers::NONE),
        press(KeyCode::Char('ㅛ'), KeyModifiers::NONE),
    ] {
        let act = resolve_key_with_leader(key, &mut ui, false).unwrap();
        dispatch(act, &mut app, &mut ui);
        assert_eq!(
            ui.overlays.len(),
            1,
            "destructive confirm must ignore {key:?}"
        );
    }

    // Korean Shift+ㅛ confirms and closes modal, spawning archive task.
    let ko_confirm = resolve_key_with_leader(
        press(KeyCode::Char('ㅛ'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    )
    .unwrap();
    assert_eq!(ko_confirm, Action::Input('Y'));
    dispatch(ko_confirm, &mut app, &mut ui);
    assert!(ui.overlays.is_empty());

    // 2. Database item archive also uses DestructiveUppercaseY and accepts Shift+Y.
    app.active_view = CanvasView::Database;
    app.active_database_id = Some("db-1".into());
    dispatch(Action::ConfirmArchivePage, &mut app, &mut ui);
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::Confirm(d)) if d.spec.friction == ConfirmFriction::DestructiveUppercaseY
    ));
    let shift_y = resolve_key_with_leader(
        press(KeyCode::Char('Y'), KeyModifiers::SHIFT),
        &mut ui,
        true,
    )
    .unwrap();
    dispatch(shift_y, &mut app, &mut ui);
    assert!(ui.overlays.is_empty());

    // 3. Safe local QuitConfirm exits immediately on a clean idle screen, and stays
    //    ConfirmFriction::Standard (accepting Enter) when unsaved inline edits exist.
    assert!(
        dispatch(Action::QuitConfirm, &mut app, &mut ui),
        "clean idle QuitConfirm must exit immediately without modal"
    );
    assert!(ui.overlays.is_empty());

    app.open_page("page-root", &mut ui, false);
    assert!(app.open_inline_editor(&mut ui));
    dispatch(Action::Input('!'), &mut app, &mut ui);
    assert!(ui.has_unsaved_edits());
    dispatch(
        Action::SwitchWorkspace("another-workspace".into()),
        &mut app,
        &mut ui,
    );
    assert!(ui.inline_editor.as_ref().unwrap().is_dirty());
    assert!(ui
        .toasts
        .latest()
        .unwrap()
        .message
        .contains("before switching workspaces"));
    assert!(
        !dispatch(Action::QuitConfirm, &mut app, &mut ui),
        "QuitConfirm with unsaved edits must prompt before exiting"
    );
    assert!(matches!(
        ui.overlays.last(),
        Some(Overlay::Confirm(d)) if d.spec.friction == ConfirmFriction::Standard
    ));
    let enter =
        resolve_key_with_leader(press(KeyCode::Enter, KeyModifiers::NONE), &mut ui, false).unwrap();
    let should_quit = dispatch(enter, &mut app, &mut ui);
    assert!(should_quit);
}

#[test]
fn quit_confirms_while_a_page_write_is_in_flight_or_queued() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let page = "page-root".to_string();
    ui.page_sync_in_flight
        .insert(page.clone(), "in flight".into());
    assert!(!dispatch(Action::QuitConfirm, &mut app, &mut ui));
    assert!(matches!(ui.overlays.pop(), Some(Overlay::Confirm(_))));

    ui.page_sync_in_flight.clear();
    ui.pending_page_sync
        .insert(page, (1, "new text".into(), Vec::new()));
    assert!(!dispatch(Action::QuitConfirm, &mut app, &mut ui));
    assert!(matches!(ui.overlays.pop(), Some(Overlay::Confirm(_))));

    ui.pending_page_sync.clear();
    assert!(dispatch(Action::QuitConfirm, &mut app, &mut ui));
}

#[tokio::test]
async fn quitting_with_a_stalled_write_recovers_the_latest_queued_markdown() {
    let (mut app, mut ui) = make_test_app_and_ui();
    let (_tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let page = "quit-timeout-test".to_owned();
    ui.page_sync_in_flight.insert(page.clone(), "older".into());
    ui.pending_page_sync
        .insert(page, (2, "latest draft".into(), Vec::new()));
    assert!(dispatch(Action::Quit, &mut app, &mut ui));
    let error = app
        .finish_page_edits_on_exit(&mut ui, &mut rx, std::time::Duration::ZERO)
        .await
        .unwrap_err()
        .to_string();
    let (_, path) = error.split_once("draft saved to ").unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "latest draft");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn failed_page_write_releases_the_queue_and_keeps_the_inline_draft() {
    let (mut app, mut ui) = make_test_app_and_ui();
    app.open_page("page-root", &mut ui, false);
    assert!(app.open_inline_editor(&mut ui));
    dispatch(Action::Input('!'), &mut app, &mut ui);
    let page_id = "page-root".to_string();
    let draft = ui
        .inline_editor
        .as_ref()
        .unwrap()
        .composer
        .text()
        .to_string();
    ui.page_sync_in_flight
        .insert(page_id.clone(), "in flight".into());
    ui.pending_page_sync
        .insert(page_id.clone(), (2, draft.clone(), Vec::new()));

    app.handle_ui_msg(
        &mut ui,
        UiMsg::PageEditFailed {
            page_id,
            generation: 1,
            error: "Notion API request failed".into(),
            edited_markdown: "older draft".into(),
        },
    );
    assert!(ui.page_sync_in_flight.is_empty());
    assert!(ui.pending_page_sync.is_empty());
    assert_eq!(ui.inline_editor.as_ref().unwrap().composer.text(), draft);
    app.discard_inline_editor(&mut ui);
    assert!(!ui.has_unsaved_edits());
}

#[test]
fn comments_paste_inserts_text() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.focus = Focus::Comments;
    ui.comments_drawer_open = true;
    ui.comment_reply_input.push_str("Existing ");
    dispatch(Action::Paste("reply".into()), &mut app, &mut ui);
    assert_eq!(ui.comment_reply_input, "Existing reply");
}

#[test]
fn s2_4_action_registry_and_which_key_leader_chords_g_and_y_including_korean_ime() {
    let (mut app, mut ui) = make_test_app_and_ui();
    ui.theme = crate::ui::theme::Theme::clean_dark();
    app.pages[0].url = "https://www.notion.so/root-page".into();
    if let Some(ref mut d) = app.active_page_detail {
        d.page.workspace_id = app.workspace_id.clone();
        d.page.url = "https://www.notion.so/root-page".into();
        d.markdown = "Hello Notion Markdown".into();
        let _ = app.storage.save_page_detail(d);
    }

    // Registry SSOT integrity
    assert!(!NOTION_ACTIONS.help_groups().is_empty());
    assert!(!NOTION_ACTIONS
        .hint_items(NotionActionScope::Page)
        .is_empty());
    assert!(!NOTION_ACTIONS
        .hint_items(NotionActionScope::Sidebar)
        .is_empty());
    assert!(!NOTION_ACTIONS
        .palette_items(NotionActionScope::Page, "zoom")
        .is_empty());
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('g', 's', NotionActionScope::Page),
        Some(NotionActionId::GoSidebar)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('g', 'c', NotionActionScope::Sidebar),
        Some(NotionActionId::GoCanvas)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('g', 'd', NotionActionScope::Page),
        Some(NotionActionId::GoDatabase)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('g', 'g', NotionActionScope::Page),
        Some(NotionActionId::GoTop)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('y', 'm', NotionActionScope::Page),
        Some(NotionActionId::YankMarkdown)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('y', 'y', NotionActionScope::Page),
        Some(NotionActionId::YankQuick)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('y', 'l', NotionActionScope::Page),
        Some(NotionActionId::YankLink)
    );
    assert_eq!(
        NOTION_ACTIONS.resolve_leader_chord('y', 'i', NotionActionScope::Page),
        Some(NotionActionId::YankId)
    );

    // 1. Pressing `g` activates leader `'g'` and renders docked `which-key` popup.
    ui.focus = Focus::Canvas;
    let act_g = resolve_key_with_leader(
        press(KeyCode::Char('g'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(act_g, Some(Action::BeginLeader('g')));
    dispatch(act_g.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.leader.map(|l| l.leader), Some('g'));

    let wk_g = render_text(&mut app, &mut ui, 120, 36);
    assert!(wk_g.contains("g · Go"), "which-key g:\n{wk_g}");
    assert!(wk_g.contains("Go to Sidebar"), "which-key g:\n{wk_g}");
    assert!(wk_g.contains("Go to Database view"), "which-key g:\n{wk_g}");
    assert!(wk_g.contains("Esc Cancel"), "which-key g:\n{wk_g}");

    // 2. `Esc` cancels active leader without unzooming.
    ui.zoomed_pane = Some(Focus::Canvas);
    let cancel = resolve_key_with_leader(press(KeyCode::Esc, KeyModifiers::NONE), &mut ui, false);
    assert_eq!(cancel, Some(Action::CancelLeader));
    dispatch(cancel.unwrap(), &mut app, &mut ui);
    assert!(ui.leader.is_none());
    assert_eq!(ui.zoomed_pane, Some(Focus::Canvas));

    // 3. Korean `ㅎ` -> `ㄴ` (`gs`) unzooms and focuses Sidebar.
    let ko_g = resolve_key_with_leader(
        press(KeyCode::Char('ㅎ'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    dispatch(ko_g.unwrap(), &mut app, &mut ui);
    let ko_s = resolve_key_with_leader(
        press(KeyCode::Char('ㄴ'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(ko_s, Some(Action::LeaderChord('s')));
    dispatch(ko_s.unwrap(), &mut app, &mut ui);
    assert_eq!(ui.focus, Focus::Sidebar);
    assert_eq!(ui.zoomed_pane, None);

    // 4. `gc` moves focus back to Canvas; `gg` jumps to top; `G` jumps to bottom; `gd` opens DB.
    dispatch(Action::BeginLeader('g'), &mut app, &mut ui);
    dispatch(Action::LeaderChord('c'), &mut app, &mut ui);
    assert_eq!(ui.focus, Focus::Canvas);

    let big_g = resolve_key_with_leader(
        press(KeyCode::Char('G'), KeyModifiers::SHIFT),
        &mut ui,
        false,
    );
    assert_eq!(big_g, Some(Action::ScrollBottom));
    dispatch(big_g.unwrap(), &mut app, &mut ui);
    assert!(ui.selected_block > 0);

    dispatch(Action::BeginLeader('g'), &mut app, &mut ui);
    dispatch(Action::LeaderChord('g'), &mut app, &mut ui);
    assert_eq!(ui.selected_block, 0);
    assert_eq!(ui.canvas_scroll, 0);

    dispatch(Action::BeginLeader('g'), &mut app, &mut ui);
    dispatch(Action::LeaderChord('d'), &mut app, &mut ui);
    assert_eq!(app.active_view, CanvasView::Database);

    // Switch back to page to test `y` yank chords.
    app.open_page("page-root", &mut ui, false);
    ui.focus = Focus::Canvas;

    // 5. `y` opens `y · Yank` popup and executes `ym`, `yy`, `yl`, `yi`.
    let ko_y = resolve_key_with_leader(
        press(KeyCode::Char('ㅛ'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(ko_y, Some(Action::BeginLeader('y')));
    dispatch(ko_y.unwrap(), &mut app, &mut ui);
    let wk_y = render_text(&mut app, &mut ui, 120, 36);
    assert!(wk_y.contains("y · Yank"), "which-key y:\n{wk_y}");
    assert!(wk_y.contains("Copy Notion URL"), "which-key y:\n{wk_y}");

    // `yl` copies Notion URL.
    let ko_l = resolve_key_with_leader(
        press(KeyCode::Char('ㅣ'), KeyModifiers::NONE),
        &mut ui,
        false,
    );
    assert_eq!(ko_l, Some(Action::LeaderChord('l')));
    dispatch(ko_l.unwrap(), &mut app, &mut ui);
    assert!(ui.pending_osc52.is_some());
    assert_eq!(
        ui.toasts.latest().map(|t| t.message.as_str()),
        Some("Copied Notion URL to clipboard")
    );

    // `yi` copies selected block ID.
    dispatch(Action::BeginLeader('y'), &mut app, &mut ui);
    dispatch(Action::LeaderChord('i'), &mut app, &mut ui);
    assert_eq!(
        ui.toasts.latest().map(|t| t.message.as_str()),
        Some("Copied block ID to clipboard")
    );

    // `ym` / `yy` copy page Markdown.
    dispatch(Action::BeginLeader('y'), &mut app, &mut ui);
    dispatch(Action::LeaderChord('m'), &mut app, &mut ui);
    assert_eq!(
        ui.toasts.latest().map(|t| t.message.as_str()),
        Some("Copied page Markdown to clipboard")
    );

    // 6. `?` Help overlay renders groups derived from NOTION_ACTIONS.
    ui.overlays.push(Overlay::help());
    let help_text = render_text(&mut app, &mut ui, 120, 36);
    assert!(
        help_text.contains("Navigation & Go (g)"),
        "help:\n{help_text}"
    );
    assert!(
        help_text.contains("Yank & Clipboard (y)"),
        "help:\n{help_text}"
    );
    assert!(help_text.contains("Toggle Pane Zoom"), "help:\n{help_text}");
}

#[test]
fn s2_6_four_color_tiers_and_ascii_icons_matrix_render_cleanly() {
    let themes = [
        ("TrueColor", Theme::clean_dark()),
        ("Ansi256", Theme::ansi256()),
        ("Ansi16", Theme::ansi16()),
        ("NoColor", Theme::no_color()),
    ];

    for (name, theme) in themes {
        for (icon_name, icons) in [("unicode", IconSet::unicode()), ("ascii", ASCII_ICONS)] {
            let (mut app, mut ui) = make_test_app_and_ui();
            ui.theme = theme.clone();
            ui.icons = icons;
            ui.focus = Focus::Canvas;
            app.syncing = true;
            ui.spinner_tick = 2;

            // Default split layout
            let split_frame = render_text(&mut app, &mut ui, 120, 36);
            assert!(
                split_frame.contains("Root Page"),
                "{name}/{icon_name} missing page title"
            );

            if icons.is_ascii() {
                let rows: Vec<&str> = split_frame.lines().collect();
                let top_row = rows[0];
                let status_row = rows[rows.len() - 1];
                assert!(
                    top_row.is_ascii(),
                    "{name}/ascii breadcrumb must be pure 7-bit ASCII: {top_row:?}"
                );
                assert!(
                    status_row.is_ascii(),
                    "{name}/ascii status bar must be pure 7-bit ASCII: {status_row:?}"
                );
                assert!(top_row.contains("[=]"), "top_row: {top_row:?}");
                assert!(top_row.contains("[Cmd]"), "top_row: {top_row:?}");
                assert!(
                    !status_row.contains('⠋') && !status_row.contains('⠙'),
                    "ASCII spinner must not use Braille: {status_row:?}"
                );
            }

            // Zoomed + leader popup state
            ui.zoomed_pane = Some(Focus::Canvas);
            ui.leader = Some(LeaderState::new('g', Instant::now()));
            let zoomed_frame = render_text(&mut app, &mut ui, 120, 36);
            assert!(
                zoomed_frame.contains("ZOOM"),
                "{name}/{icon_name} missing ZOOM"
            );
            assert!(
                zoomed_frame.contains("[z] Unzoom"),
                "{name}/{icon_name} missing [z] Unzoom"
            );
            assert!(
                zoomed_frame.contains("g · Go"),
                "{name}/{icon_name} missing which-key"
            );
            if icons.is_ascii() {
                let status_row = zoomed_frame.lines().last().unwrap();
                assert!(
                    status_row.contains("[Z]"),
                    "{name}/ascii zoomed status must use ASCII [Z]: {status_row:?}"
                );
                assert!(
                    status_row.is_ascii(),
                    "{name}/ascii zoomed status must be pure ASCII: {status_row:?}"
                );
            }
        }
    }
}
