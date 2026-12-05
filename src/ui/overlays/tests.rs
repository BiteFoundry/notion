use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::{mpsc, watch};

use super::*;
use crate::{
    auth::AuthManager,
    config::{AppConfig, WorkspaceProfile},
    models::{DatabaseViewMode, NotionMediaRef, NotionPage, NotionPageDetail},
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncController},
    ui::{
        app::Focus,
        event::key_to_action,
        overlays::{
            context_menu::ContextTarget, file_picker::FilePickerMode, links::ExtractedLink,
        },
    },
};

fn test_app_and_ui() -> (AppState, UiState) {
    let cfg = AppConfig {
        workspaces: (0..5)
            .map(|i| WorkspaceProfile {
                name: format!("ws-{i}"),
                workspace_id: format!("wid-{i}"),
                workspace_name: format!("Workspace {i}"),
                auth_mode: "integration".into(),
                ..Default::default()
            })
            .collect(),
        active_workspace: "ws-0".into(),
        ..Default::default()
    };

    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_token");
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
    let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let ui = UiState::from_config(&cfg);
    let mut app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);

    let pages: Vec<_> = (0..6)
        .map(|i| NotionPage {
            id: format!("page-{i}"),
            workspace_id: app.workspace_id.clone(),
            title: format!("Page {i}"),
            ..Default::default()
        })
        .collect();

    app.pages = pages.iter().map(Into::into).collect();

    let media = (0..6)
        .map(|i| NotionMediaRef {
            block_id: format!("blk-{i}"),
            url: format!("https://example.com/media-{i}.png"),
            display_name: format!("image-{i}.png"),
            mime_type: "image/png".into(),
            is_image: true,
        })
        .collect();
    app.active_page_detail = Some(NotionPageDetail {
        page: pages[0].clone(),
        blocks: Vec::new(),
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media,
    });

    (app, ui)
}

#[test]
fn quick_append_normalizes_paste_and_draws_cursor_after_trailing_newline() {
    use notion_form::NotionFormMode;
    use ratatui::{backend::TestBackend, Terminal};

    let mut form = NotionFormOverlay::new(NotionFormMode::QuickAppend);
    form.handle(&Action::Paste("a\rb\r\nc".into()));
    assert_eq!(form.body, "a\nb\nc");
    form.handle(&Action::Newline);

    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    terminal
        .draw(|frame| form.draw(frame, frame.area(), &UiState::new(), &mut HitMap::new()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let c_row = (0..20).find(|&y| buffer[(6, y)].symbol() == "c").unwrap();
    assert_eq!(buffer[(6, c_row + 1)].symbol(), "▏");
}

fn wheel(delta: i16) -> Action {
    Action::MouseScroll {
        delta,
        column: 20,
        row: 10,
    }
}

#[test]
fn test_mouse_scroll_navigates_all_list_and_menu_overlays_without_wrapping() {
    let (app, ui) = test_app_and_ui();

    // 1. ContextMenu (PageCanvas has 11 items)
    let mut ctx = Overlay::context_menu(ContextMenu::build(
        ContextTarget::PageCanvas,
        (4, 4),
        &context_menu::ContextMenuInput::default(),
    ));
    let ctx_len = match &ctx {
        Overlay::ContextMenu(m) => m.items.len(),
        _ => unreachable!(),
    };
    assert!(ctx_len >= 6);
    assert_eq!(ctx.handle(&wheel(3), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 3));
    assert_eq!(ctx.handle(&wheel(100), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 1));
    assert_eq!(ctx.handle(&wheel(3), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 1));
    assert_eq!(ctx.handle(&wheel(-3), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 4));
    assert_eq!(ctx.handle(&wheel(-100), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 0));
    assert_eq!(ctx.handle(&wheel(-3), &app, &ui), OverlayOutcome::Handled);
    assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 0));

    // 2. CommandPalette (6 pages + registry workspace commands)
    let mut palette = CommandPalette::new();
    let palette_max = 6 + crate::ui::action::NOTION_ACTIONS
        .all()
        .iter()
        .filter(|d| !matches!(d.id, crate::ui::action::NotionActionId::OpenCommandPalette))
        .count()
        - 1;
    assert_eq!(
        palette.handle(&wheel(3), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, 3);
    assert_eq!(
        palette.handle(&Action::PageDown, &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, 8);
    assert_eq!(
        palette.handle(&wheel(100), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, palette_max);
    assert_eq!(
        palette.handle(&wheel(3), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, palette_max);
    assert_eq!(
        palette.handle(&wheel(-3), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, palette_max - 3);
    assert_eq!(
        palette.handle(&wheel(-100), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, 0);
    assert_eq!(
        palette.handle(&wheel(-3), &app, &ui),
        OverlayOutcome::Handled
    );
    assert_eq!(palette.selected, 0);

    // 3. SearchOverlay (6 pages)
    let mut search = SearchOverlay::default();
    assert_eq!(search.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 3);
    assert_eq!(search.handle(&wheel(100), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 5);
    assert_eq!(search.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 5);
    assert_eq!(search.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 2);
    assert_eq!(search.handle(&wheel(-100), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 0);
    assert_eq!(search.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(search.selected, 0);

    // 4. FilePickerOverlay (both Browse and ZoxideJump modes)
    let tmp = tempfile::tempdir().unwrap();
    let mut zoxide_dirs = Vec::new();
    for i in 0..6 {
        let sub = tmp.path().join(format!("dir-{i}"));
        std::fs::create_dir(&sub).unwrap();
        zoxide_dirs.push(sub);
    }
    let mut picker = FilePickerOverlay::new_in_dir(tmp.path().to_path_buf());
    assert_eq!(picker.mode, FilePickerMode::Browse);
    assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 3);
    assert_eq!(picker.handle(&wheel(100)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 5);
    assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 5);
    assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 2);
    assert_eq!(picker.handle(&wheel(-100)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 0);
    assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(picker.selected, 0);

    picker.enter_zoxide_with_dirs(zoxide_dirs);
    assert_eq!(picker.mode, FilePickerMode::ZoxideJump);
    assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 3);
    assert_eq!(picker.handle(&wheel(100)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 5);
    assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 5);
    assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 2);
    assert_eq!(picker.handle(&wheel(-100)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 0);
    assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(picker.zoxide_selected, 0);

    // 5. LinkExtractorOverlay (6 links)
    let mut links = LinkExtractorOverlay {
        context_title: "Test Page".into(),
        links: (0..6)
            .map(|i| ExtractedLink {
                label: format!("Link {i}"),
                url: format!("https://example.com/{i}"),
            })
            .collect(),
        selected: 0,
    };
    assert_eq!(links.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 3);
    assert_eq!(links.handle(&wheel(100)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 5);
    assert_eq!(links.handle(&wheel(3)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 5);
    assert_eq!(links.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 2);
    assert_eq!(links.handle(&wheel(-100)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 0);
    assert_eq!(links.handle(&wheel(-3)), OverlayOutcome::Handled);
    assert_eq!(links.selected, 0);

    // 6. AttachmentsState (6 media items)
    let mut attachments = AttachmentsState::default();
    assert_eq!(attachments.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(attachments.selected, 3);
    assert_eq!(
        attachments.handle(&wheel(100), &app),
        OverlayOutcome::Handled
    );
    assert_eq!(attachments.selected, 5);
    assert_eq!(attachments.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(attachments.selected, 5);
    assert_eq!(
        attachments.handle(&wheel(-3), &app),
        OverlayOutcome::Handled
    );
    assert_eq!(attachments.selected, 2);
    assert_eq!(
        attachments.handle(&wheel(-100), &app),
        OverlayOutcome::Handled
    );
    assert_eq!(attachments.selected, 0);
    assert_eq!(
        attachments.handle(&wheel(-3), &app),
        OverlayOutcome::Handled
    );
    assert_eq!(attachments.selected, 0);

    // 7. SettingsState (7 settings)
    let mut settings = SettingsState::default();
    assert_eq!(settings.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 3);
    assert_eq!(settings.handle(&wheel(100), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 6);
    assert_eq!(settings.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 6);
    assert_eq!(settings.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 3);
    assert_eq!(settings.handle(&wheel(-100), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 0);
    assert_eq!(settings.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(settings.selected, 0);

    // 8. WorkspaceSwitcherOverlay (5 workspaces)
    let mut ws = WorkspaceSwitcherOverlay::default();
    assert_eq!(ws.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 3);
    assert_eq!(ws.handle(&wheel(100), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 4);
    assert_eq!(ws.handle(&wheel(3), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 4);
    assert_eq!(ws.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 1);
    assert_eq!(ws.handle(&wheel(-100), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 0);
    assert_eq!(ws.handle(&wheel(-3), &app), OverlayOutcome::Handled);
    assert_eq!(ws.selected, 0);
}

#[test]
fn test_help_links_and_attachments_shortcut_keys_end_to_end() {
    let (app, ui) = test_app_and_ui();

    // '?' closes HelpOverlay through key_to_action -> Overlay::handle
    let mut help = Overlay::help();
    let help_action = key_to_action(
        KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
        Focus::Overlay,
        &ui.keymap,
        help.accepts_text(),
        false,
        DatabaseViewMode::Table,
    )
    .expect("'?' should produce an action in Help overlay");
    assert_eq!(help_action, Action::Input('?'));
    assert_eq!(help.handle(&help_action, &app, &ui), OverlayOutcome::Close);

    // 'y' copies selected URL in LinkExtractorOverlay through key_to_action -> Overlay::handle
    let mut links = Overlay::links(LinkExtractorOverlay {
        context_title: "Roadmap".into(),
        links: vec![ExtractedLink {
            label: "Docs".into(),
            url: "https://notion.so/docs".into(),
        }],
        selected: 0,
    });
    let copy_action = key_to_action(
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        Focus::Overlay,
        &ui.keymap,
        links.accepts_text(),
        false,
        DatabaseViewMode::Table,
    )
    .expect("'y' should produce an action in Links overlay");
    assert_eq!(copy_action, Action::Input('y'));
    assert_eq!(
        links.handle(&copy_action, &app, &ui),
        OverlayOutcome::Dispatch(Action::CopyUrlToClipboard("https://notion.so/docs".into()))
    );

    // 'v' opens ImagePreview from Attachments overlay through key_to_action -> Overlay::handle
    let mut attachments = Overlay::attachments();
    let preview_action = key_to_action(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        Focus::Overlay,
        &ui.keymap,
        attachments.accepts_text(),
        false,
        DatabaseViewMode::Table,
    )
    .expect("'v' should produce an action in Attachments overlay");
    assert_eq!(preview_action, Action::Input('v'));
    assert_eq!(
        attachments.handle(&preview_action, &app, &ui),
        OverlayOutcome::CloseAndDispatch(Action::OpenImagePreviewAt(0))
    );
}

#[test]
fn test_theme_picker_live_preview_filter_apply_and_esc_revert() {
    let (mut app, mut ui) = test_app_and_ui();
    app.config.theme = crate::config::ThemePreset::CleanDark;
    app.config.theme_name = None;
    ui.theme = crate::ui::theme::Theme::clean_dark();
    let original_theme = ui.theme.clone();

    // Global shortcuts `Ctrl+T` and `T` both resolve to ThemePicker outside text input.
    assert_eq!(
        key_to_action(
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            Focus::Canvas,
            &ui.keymap,
            false,
            false,
            DatabaseViewMode::Table,
        ),
        Some(Action::OpenOverlay(OverlayKind::ThemePicker))
    );
    assert_eq!(
        key_to_action(
            KeyEvent::new(KeyCode::Char('T'), KeyModifiers::SHIFT),
            Focus::Canvas,
            &ui.keymap,
            false,
            false,
            DatabaseViewMode::Table,
        ),
        Some(Action::OpenOverlay(OverlayKind::ThemePicker))
    );

    // Open ThemePicker via Settings row 0 (`Enter`).
    crate::ui::action::dispatch(
        Action::OpenOverlay(OverlayKind::Settings),
        &mut app,
        &mut ui,
    );
    assert_eq!(
        ui.overlays.last().map(Overlay::kind),
        Some(OverlayKind::Settings)
    );
    crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
    assert_eq!(
        ui.overlays.last().map(Overlay::kind),
        Some(OverlayKind::ThemePicker)
    );

    // Navigate down (`j`) live-previews another theme without mutating config.
    crate::ui::action::dispatch(Action::Input('j'), &mut app, &mut ui);
    assert_ne!(ui.theme, original_theme);
    assert_eq!(app.config.theme_name, None);

    // Filter with `/` + "drac" live-previews Dracula.
    crate::ui::action::dispatch(Action::Input('/'), &mut app, &mut ui);
    for ch in ['d', 'r', 'a', 'c'] {
        crate::ui::action::dispatch(Action::Input(ch), &mut app, &mut ui);
    }
    assert_eq!(
        ui.theme,
        crate::ui::theme::Theme::from_tokens(&bitefoundry_theme::dracula())
    );

    // First Esc clears the filter while keeping ThemePicker open.
    crate::ui::action::dispatch(Action::CloseOverlay, &mut app, &mut ui);
    assert_eq!(
        ui.overlays.last().map(Overlay::kind),
        Some(OverlayKind::ThemePicker)
    );

    // Second Esc closes ThemePicker and cleanly reverts to the exact original theme.
    crate::ui::action::dispatch(Action::CloseOverlay, &mut app, &mut ui);
    assert_eq!(
        ui.overlays.last().map(Overlay::kind),
        Some(OverlayKind::Settings)
    );
    assert_eq!(ui.theme, original_theme);
    assert_eq!(app.config.theme_name, None);

    // Re-open, filter for "default" (Terminal Inherit), and confirm with Enter.
    crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
    crate::ui::action::dispatch(Action::Input('/'), &mut app, &mut ui);
    for ch in "default".chars() {
        crate::ui::action::dispatch(Action::Input(ch), &mut app, &mut ui);
    }
    crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
    assert_eq!(app.config.theme_name.as_deref(), Some("default"));
    assert_eq!(ui.theme.bg_canvas, ratatui::style::Color::Reset);
    assert_eq!(ui.theme.bg_sidebar, ratatui::style::Color::Reset);
    assert!(!ui.theme.no_color);
    assert!(
        ui.toasts
            .latest()
            .is_some_and(|t| t.message.contains("Theme saved:")),
        "expected Theme saved toast"
    );
}

#[test]
fn quick_find_and_search_rebuild_cached_lists_when_their_inputs_change() {
    let (mut app, ui) = test_app_and_ui();
    let mut palette = CommandPalette::new();
    let mut search = SearchOverlay::default();
    let open = |id: &str| OverlayOutcome::CloseAndDispatch(Action::OpenPageById(id.into()));
    assert_eq!(palette.handle(&Action::Activate, &app, &ui), open("page-0"));
    assert_eq!(search.handle(&Action::Activate, &app), open("page-0"));

    app.pages[0].id = "page-renamed".into();
    app.bump_pages_gen();
    assert_eq!(
        palette.handle(&Action::Activate, &app, &ui),
        open("page-renamed")
    );
    assert_eq!(search.handle(&Action::Activate, &app), open("page-renamed"));

    // A typed query swaps the recent-pages list for (empty) local search results.
    search.handle(&Action::Input('z'), &app);
    assert_eq!(
        search.handle(&Action::Activate, &app),
        OverlayOutcome::Close
    );
}
