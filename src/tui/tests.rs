use bitefoundry_media::pixel_layer::{mark_always_update_rects, parse_pixel_key};
use bitefoundry_tui_chrome::is_safe_terminal_area;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use super::pixels::pixel_graphics_allowed_for_overlays;
use super::*;
use crate::img_preview::{ActivePixelGraphic, TerminalImageProtocol};

#[test]
fn test_parse_pixel_key_extracts_base_and_crop() {
    assert_eq!(
        parse_pixel_key("hd:p1:0:92:100:Sixel#crop:2,10,80,25").as_tuple(),
        ("hd:p1:0:92:100:Sixel", Some((2, 10, 80, 25)))
    );
    assert_eq!(
        parse_pixel_key("hd:p1:0:92:100:Sixel").as_tuple(),
        ("hd:p1:0:92:100:Sixel", None)
    );
    assert_eq!(
        parse_pixel_key("hd:p1:0:92:100:Sixel#crop:bad").as_tuple(),
        ("hd:p1:0:92:100:Sixel#crop:bad", None)
    );
}

#[test]
fn test_pixel_tracker_erase_switch_sixel_crop_resize_and_overlay_z_order() {
    let mut tracker = PixelLayerTracker::new();
    let img_a = ActivePixelGraphic {
        cache_key: "hd:p1:0:80:120:Sixel#crop:0,0,80,24".to_string(),
        rect: Rect::new(4, 2, 80, 24),
        protocol: TerminalImageProtocol::Sixel,
        cols: 80,
        rows: 24,
        payload_len: 4096,
    };
    tracker.commit(vec![img_a.clone()], (120, 36));

    let noop = tracker.plan_transition(std::slice::from_ref(&img_a), (120, 36));
    assert!(!noop.erase_and_redraw);
    assert!(!noop.emit_desired);

    let img_a_scrolled = ActivePixelGraphic {
        cache_key: "hd:p1:0:80:120:Sixel#crop:0,6,80,24".to_string(),
        ..img_a.clone()
    };
    let scroll_plan = tracker.plan_transition(&[img_a_scrolled], (120, 36));
    assert!(!scroll_plan.erase_and_redraw);
    assert!(scroll_plan.emit_desired);

    let img_a_shrunk = ActivePixelGraphic {
        cache_key: "hd:p1:0:80:120:Sixel#crop:0,20,80,24".to_string(),
        rect: Rect::new(4, 2, 80, 18),
        rows: 18,
        ..img_a.clone()
    };
    let shrink_plan = tracker.plan_transition(&[img_a_shrunk], (120, 36));
    assert!(shrink_plan.erase_and_redraw);
    assert_eq!(shrink_plan.erase_rects, vec![img_a.rect]);
    assert!(shrink_plan.emit_desired);

    let close_plan = tracker.plan_transition(&[], (120, 36));
    assert!(close_plan.erase_and_redraw);
    assert!(!close_plan.delete_kitty);
    assert_eq!(close_plan.erase_rects, vec![img_a.rect]);
    assert!(!close_plan.emit_desired);

    let resize_plan = tracker.plan_transition(&[img_a], (130, 36));
    assert!(resize_plan.erase_and_redraw);
    assert!(resize_plan.emit_desired);

    assert!(!pixel_graphics_allowed_for_overlays(&[], "hd:p1:0"));
    assert!(!pixel_graphics_allowed_for_overlays(&[], "html:1:80:kitty"));
    assert!(!pixel_graphics_allowed_for_overlays(
        &[Overlay::html_preview("Doc", "<p>Hi</p>".into())],
        "hd:p1:0"
    ));
    assert!(pixel_graphics_allowed_for_overlays(
        &[Overlay::html_preview("Doc", "<p>Hi</p>".into())],
        "html:1:80:kitty"
    ));
    let preview = crate::ui::overlays::image_preview::ImagePreviewOverlay {
        items: Vec::new(),
        index: 0,
        zoom_pct: 100,
        scroll_y: 0,
        scroll_x: 0,
        error: None,
    };
    assert!(pixel_graphics_allowed_for_overlays(
        &[Overlay::ImagePreview(preview.clone())],
        "hd:p1:0"
    ));
    assert!(!pixel_graphics_allowed_for_overlays(
        &[Overlay::ImagePreview(preview.clone())],
        "html:1:80:kitty"
    ));
    assert!(!pixel_graphics_allowed_for_overlays(
        &[
            Overlay::ImagePreview(preview.clone()),
            Overlay::html_preview("Replaced", "<p>HTML</p>".into()),
        ],
        "hd:p1:0"
    ));
    assert!(pixel_graphics_allowed_for_overlays(
        &[
            Overlay::ImagePreview(preview.clone()),
            Overlay::html_preview("Replaced", "<p>HTML</p>".into()),
        ],
        "html:2:80:sixel"
    ));
    assert!(!pixel_graphics_allowed_for_overlays(
        &[Overlay::ImagePreview(preview), Overlay::help()],
        "hd:p1:0"
    ));
}

#[test]
fn test_mark_rects_always_update_forces_diff_only_on_erased_rects_and_cjk_edge() {
    use ratatui::style::Style;

    let area = Rect::new(0, 0, 12, 3);
    let mut prev = Buffer::empty(area);
    prev.set_string(0, 0, "hello world!", Style::default());
    prev.set_string(0, 1, "한글테스트", Style::default());

    let mut next = prev.clone();
    assert_eq!(prev.diff_iter(&next).count(), 0);

    mark_always_update_rects(&mut next, &[Rect::new(3, 0, 4, 2)]);

    let updated: Vec<(u16, u16)> = prev.diff_iter(&next).map(|(x, y, _)| (x, y)).collect();
    // kit v0.8.0 also covers erase_pixel_rect_sequence's +2 columns right (x = 7, 8).
    for x in 3..9 {
        assert!(updated.contains(&(x, 0)), "expected ({x}, 0) to repaint");
    }
    assert!(!updated.contains(&(0, 0)));
    assert!(!updated.contains(&(9, 0)));
    assert!(updated.contains(&(2, 1)));
    assert!(!updated.contains(&(3, 1)));
    assert!(updated.contains(&(4, 1)));
    assert!(updated.contains(&(6, 1)));
}

#[test]
fn test_safe_terminal_area_guard_rejects_zero_and_u16_overflow() {
    assert!(!is_safe_terminal_area(Rect::new(0, 0, 0, 24)));
    assert!(!is_safe_terminal_area(Rect::new(0, 0, 80, 0)));
    assert!(is_safe_terminal_area(Rect::new(0, 0, 120, 36)));
    assert!(!is_safe_terminal_area(Rect::new(0, 0, 400, 200)));
}

#[test]
fn test_vt_mouse_enable_and_disable_ansi_sequences() {
    use bitefoundry_tui_mouse::{
        write_disable_mouse, write_enable_mouse_any, VT_DISABLE_MOUSE, VT_ENABLE_MOUSE_ANY,
    };

    let mut enable_buf = Vec::new();
    write_enable_mouse_any(&mut enable_buf).unwrap();
    assert_eq!(String::from_utf8(enable_buf).unwrap(), VT_ENABLE_MOUSE_ANY);
    assert!(VT_ENABLE_MOUSE_ANY.contains("\x1b[?1003h"));

    let mut disable_buf = Vec::new();
    write_disable_mouse(&mut disable_buf).unwrap();
    assert_eq!(String::from_utf8(disable_buf).unwrap(), VT_DISABLE_MOUSE);
    assert!(VT_DISABLE_MOUSE.contains("\x1b[?1003l"));
}

#[test]
fn event_invalidates_hitmap_for_clicks_scrolls_and_resizes() {
    let click = CrosstermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    let wheel = CrosstermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    let moved = CrosstermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    assert!(event_invalidates_hitmap(&click));
    assert!(event_invalidates_hitmap(&wheel));
    assert!(event_invalidates_hitmap(&CrosstermEvent::Resize(100, 30)));
    assert!(!event_invalidates_hitmap(&moved));
    assert!(!event_invalidates_hitmap(&CrosstermEvent::Key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)
    )));
}

#[tokio::test]
async fn event_reader_channel_try_recv_is_non_blocking_and_wakes_immediately() {
    let (tx, mut rx) = mpsc::unbounded_channel::<CrosstermEvent>();

    let t0 = Instant::now();
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert!(t0.elapsed() < Duration::from_millis(5));

    let tx_bg = tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = tx_bg.send(CrosstermEvent::Key(KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
        )));
    });
    let t1 = Instant::now();
    let ev = tokio::time::timeout(Duration::from_millis(100), rx.recv())
        .await
        .expect("recv must wake immediately");
    assert!(matches!(
        ev,
        Some(CrosstermEvent::Key(KeyEvent {
            code: KeyCode::Char('a'),
            ..
        }))
    ));
    assert!(t1.elapsed() < Duration::from_millis(80));

    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let _ = tx.send(CrosstermEvent::Key(KeyEvent::new(
        KeyCode::Char('b'),
        KeyModifiers::NONE,
    )));
    let ev2 = tokio::time::timeout(Duration::from_millis(50), rx.recv())
        .await
        .expect("second recv must wake immediately after try_recv");
    assert!(matches!(
        ev2,
        Some(CrosstermEvent::Key(KeyEvent {
            code: KeyCode::Char('b'),
            ..
        }))
    ));

    drop(tx);
    assert!(rx.recv().await.is_none());
}

#[tokio::test]
async fn next_ui_deadline_returns_none_when_idle_and_earliest_when_active() {
    let (mut app, mut ui, _dir) = crate::ui::app::tests::test_app_and_ui();
    let now = Instant::now();

    assert_eq!(next_ui_deadline(&app, &ui, now), None);

    app.syncing = true;
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + SPINNER_TICK_INTERVAL)
    );
    app.syncing = false;

    ui.poll_retrying = true;
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + SPINNER_TICK_INTERVAL)
    );
    ui.poll_retrying = false;

    ui.tasks.begin("hydrate");
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + SPINNER_TICK_INTERVAL)
    );
    ui.tasks.finish("hydrate", None);
    assert_eq!(next_ui_deadline(&app, &ui, now), None);

    let ed = crate::ui::app::InlinePageEditor::new(
        "page-1",
        "Page 1",
        "",
        0,
        1,
        0,
        true,
        Vec::new(),
        None,
    );
    ui.inline_editor = Some(ed);
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + SPINNER_TICK_INTERVAL)
    );
    ui.inline_editor = None;
    assert_eq!(next_ui_deadline(&app, &ui, now), None);

    let toast_expiry = now + Duration::from_secs(4);
    ui.toasts.push(crate::ui::toast::Toast {
        message: "Saved".to_string(),
        level: crate::ui::toast::ToastKind::Success,
        created_at: now,
        ttl: Duration::from_secs(4),
    });
    assert_eq!(next_ui_deadline(&app, &ui, now), Some(toast_expiry));

    app.syncing = true;
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + SPINNER_TICK_INTERVAL)
    );

    let soon_expiry = now + Duration::from_millis(40);
    ui.toasts.push(crate::ui::toast::Toast {
        message: "Urgent".to_string(),
        level: crate::ui::toast::ToastKind::Info,
        created_at: now,
        ttl: Duration::from_millis(40),
    });
    assert_eq!(next_ui_deadline(&app, &ui, now), Some(soon_expiry));

    app.syncing = false;
    ui.toasts.clear();
    assert_eq!(next_ui_deadline(&app, &ui, now), None);
    ui.leader = Some(bitefoundry_tui_chrome::LeaderState::new('g', now));
    assert_eq!(
        next_ui_deadline(&app, &ui, now),
        Some(now + WHICH_KEY_TIMEOUT)
    );
    ui.leader = None;
    assert_eq!(next_ui_deadline(&app, &ui, now), None);
}

#[tokio::test]
async fn layout_snapshot_is_copy_and_tracks_active_item_epoch() {
    fn assert_copy<T: Copy>() {}
    assert_copy::<LayoutSnapshot>();

    let (mut app, mut ui, _dir) = crate::ui::app::tests::test_app_and_ui();
    let snap1 = LayoutSnapshot::capture(&app, &ui);
    let snap1_copy = snap1;
    assert_eq!(snap1, snap1_copy);

    app.set_active_page_id(Some("page-alpha".to_string()));
    let snap2 = LayoutSnapshot::capture(&app, &ui);
    assert_ne!(snap1, snap2);
    assert_eq!(snap2.active_item_epoch, snap1.active_item_epoch + 1);

    app.set_active_page_id(Some("page-alpha".to_string()));
    assert_eq!(LayoutSnapshot::capture(&app, &ui), snap2);

    app.set_active_database_id(Some("db-beta".to_string()));
    let snap3 = LayoutSnapshot::capture(&app, &ui);
    assert_ne!(snap2, snap3);
    assert_eq!(snap3.active_item_epoch, snap2.active_item_epoch + 1);

    ui.zoomed_pane = Some(ui::app::Focus::Canvas);
    let snap4 = LayoutSnapshot::capture(&app, &ui);
    assert_ne!(snap3, snap4);

    ui.leader = Some(bitefoundry_tui_chrome::LeaderState::new(
        'g',
        Instant::now(),
    ));
    let snap5 = LayoutSnapshot::capture(&app, &ui);
    assert_ne!(snap4, snap5);
}

#[tokio::test]
async fn unauthenticated_tui_has_no_active_spinner_and_zero_idle_wakeups() {
    let cfg = AppConfig {
        auto_daemon: false,
        ..Default::default()
    };
    let auth = AuthManager::unauthenticated(cfg.clone());
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let (core_tx, mut core_rx) = mpsc::unbounded_channel::<CoreEvent>();
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiMsg>();
    let (proxy_focus_tx, proxy_focus_rx) = watch::channel(FocusTarget::default());
    let (proxy_nudge_tx, proxy_nudge_rx) = mpsc::unbounded_channel::<SyncCommand>();
    let sync_ctrl = SyncController::from_channels(proxy_focus_tx, proxy_nudge_tx);
    let (_switch_tx, switch_rx) = mpsc::unbounded_channel::<String>();

    let mut ui = UiState::from_config(&cfg);
    let mut app = AppState::new(
        cfg.clone(),
        auth.clone(),
        client.clone(),
        storage.clone(),
        sync_ctrl.clone(),
        ui_tx.clone(),
    );

    spawn_sync_supervisor(
        cfg,
        auth,
        client,
        storage,
        core_tx,
        ui_tx,
        proxy_focus_rx,
        proxy_nudge_rx,
        switch_rx,
    );

    let ev = tokio::time::timeout(Duration::from_secs(2), core_rx.recv())
        .await
        .expect("sync supervisor should emit initial unauthenticated state")
        .expect("core_rx should stay open while unauthenticated");
    app.handle_core_event(&mut ui, ev);
    while let Ok(extra) = core_rx.try_recv() {
        app.handle_core_event(&mut ui, extra);
    }
    while let Ok(msg) = ui_rx.try_recv() {
        app.handle_ui_msg(&mut ui, msg);
    }

    assert!(!app.syncing, "unauthenticated TUI must not be syncing");
    assert!(
        !ui.poll_retrying,
        "unauthenticated TUI must not enter poll_retrying spinner loop"
    );
    assert!(
        !has_active_spinner(&app, &ui),
        "has_active_spinner must be false when unauthenticated"
    );
    assert_eq!(
        next_ui_deadline(&app, &ui, Instant::now()),
        None,
        "next_ui_deadline must be None for true 0% idle CPU when unauthenticated"
    );

    let key = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    let action = ui::event::resolve_key_with_leader(key, &mut ui, false).unwrap();
    ui::action::dispatch(action, &mut app, &mut ui);
    let response = tokio::time::timeout(Duration::from_secs(1), async {
        (core_rx.recv().await, core_rx.recv().await)
    })
    .await
    .expect("Ctrl+R should report the missing login immediately");
    assert!(matches!(
        response.0,
        Some(CoreEvent::SyncError(ref message))
            if message == "Not signed in — run `notion login` first"
    ));
    assert!(matches!(
        response.1,
        Some(CoreEvent::SyncStateChanged { busy: false, ref summary })
            if summary == NOT_SIGNED_IN_SUMMARY
    ));

    sync_ctrl.request(SyncCommand::Shutdown);
}

#[test]
fn signed_out_welcome_and_help_render_in_ascii() {
    let (mut app, _, _dir) = crate::ui::app::tests::test_app_and_ui();
    app.sync_summary = NOT_SIGNED_IN_SUMMARY.into();

    for (width, height) in [(60, 20), (100, 30), (120, 40)] {
        let mut ui = UiState::from_config_with_options(&app.config, true);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        let mut render = |app: &mut AppState, ui: &mut UiState| {
            terminal
                .draw(|frame| {
                    ui::draw(frame, app, ui);
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        let welcome = render(&mut app, &mut ui);
        assert!(welcome.is_ascii(), "{welcome}");
        assert!(welcome.contains("Run `notion login`"), "{welcome}");
        if width >= 80 {
            assert!(welcome.contains("(Not signed in)"), "{welcome}");
        }

        app.handle_core_event(
            &mut ui,
            CoreEvent::SyncError("Not signed in — run `notion login` first".into()),
        );
        let key = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE);
        let action = ui::event::resolve_key_with_leader(key, &mut ui, false).unwrap();
        ui::action::dispatch(action, &mut app, &mut ui);
        let help = render(&mut app, &mut ui);
        assert!(help.is_ascii(), "{help}");
        assert!(help.contains(" | Keyboard Shortcuts | "), "{help}");
    }
}
