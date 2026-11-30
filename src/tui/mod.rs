//! TUI entry shell: terminal raw mode, mouse capture, keyboard enhancement, event loop, external `$EDITOR`.

mod input;
mod pixels;
mod sync_bridge;
#[cfg(test)]
mod tests;

pub use sync_bridge::rebind_sync;

use std::io::{self, BufWriter, Stdout, Write};
use std::time::{Duration, Instant};

use anyhow::Result;
use bitefoundry_media::pixel_layer::{flush_kitty_cleanup_if_used, PixelLayerTracker};
use bitefoundry_tui_chrome::terminal::{
    event_invalidates_hitmap, install_panic_hook, next_loop_deadline, refresh_cell_px_paused,
    register_panic_cleanup, run_with_suspended_tui, EventReader, FramePacer, TermEventBacklog,
    TerminalGuard, TerminalOptions, BATCH_EVENT_CAP, BATCH_TIME_CAP,
};
use bitefoundry_tui_chrome::WHICH_KEY_TIMEOUT;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::Event as CrosstermEvent;
use ratatui::Terminal;
use tokio::sync::{mpsc, watch};

use crate::{
    auth::AuthManager,
    config::{AppConfig, ImageProtocolPreference},
    img_preview::{self, TerminalGraphicsCaps},
    models::CoreEvent,
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncCommand, SyncController},
    ui::{
        self, action,
        action::Action,
        app::{AppState, CanvasView, UiMsg, UiState},
        composer,
        overlays::Overlay,
    },
};

use input::{process_terminal_event_with_burst, EventLoopState, LoopStep};
use pixels::draw_frame;
use sync_bridge::spawn_sync_supervisor;

type TuiTerminal = Terminal<CrosstermBackend<BufWriter<Stdout>>>;

const SPINNER_TICK_INTERVAL: Duration = Duration::from_millis(120);

fn cleanup_kitty_on_panic() {
    let _ = flush_kitty_cleanup_if_used(&mut io::stdout(), false);
}

fn enter_terminal(
    image_protocol: ImageProtocolPreference,
) -> Result<(TerminalGuard, TuiTerminal, TerminalGraphicsCaps)> {
    register_panic_cleanup(cleanup_kitty_on_panic);
    install_panic_hook();
    // Enter raw mode & alternate screen first (without mouse capture) so the original
    // Windows console mode is snapshotted before probing VT graphics capabilities.
    let guard = TerminalGuard::enter_with_options(TerminalOptions {
        mouse: false,
        bracketed_paste: cfg!(not(windows)),
        focus_change: true,
        keyboard_enhancement: true,
    })?;
    let graphics_caps = img_preview::probe_terminal_graphics_caps(image_protocol);
    guard.set_mouse_capture(true)?;

    let backend = CrosstermBackend::new(BufWriter::with_capacity(64 * 1024, io::stdout()));
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;
    terminal.clear()?;
    Ok((guard, terminal, graphics_caps))
}

fn has_active_spinner(app: &AppState, ui: &UiState) -> bool {
    ui.poll_retrying
        || app.syncing
        || ui.tasks.first_running().is_some()
        || ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.sync_in_flight)
}

#[cfg(test)]
fn next_ui_deadline(app: &AppState, ui: &UiState, now: Instant) -> Option<Instant> {
    next_loop_deadline(
        has_active_spinner(app, ui),
        SPINNER_TICK_INTERVAL,
        ui.toasts.next_expiry(),
        ui.leader.map(|l| l.expiry(WHICH_KEY_TIMEOUT)),
        None,
        None,
        now,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayoutSnapshot {
    overlays_len: usize,
    top_overlay: Option<ui::overlays::OverlayKind>,
    show_sidebar: bool,
    zoomed_pane: Option<ui::app::Focus>,
    leader: Option<char>,
    narrow_pane: ui::app::NarrowPane,
    page_width: crate::config::PageWidthMode,
    comments_drawer_open: bool,
    inline_editor_open: bool,
    block_editor_open: bool,
    active_view: CanvasView,
    active_item_epoch: u64,
    db_view_mode: crate::models::DatabaseViewMode,
    sidebar_width_override: Option<u16>,
    comments_width_override: Option<u16>,
    term_size: (u16, u16),
}

impl LayoutSnapshot {
    fn capture(app: &AppState, ui: &UiState) -> Self {
        Self {
            overlays_len: ui.overlays.len(),
            top_overlay: ui.overlays.last().map(Overlay::kind),
            show_sidebar: ui.show_sidebar,
            zoomed_pane: ui.zoomed_pane,
            leader: ui.leader.map(|l| l.leader),
            narrow_pane: ui.narrow_pane,
            page_width: ui.page_width,
            comments_drawer_open: ui.comments_drawer_open,
            inline_editor_open: ui.inline_editor.is_some(),
            block_editor_open: ui.block_editor.is_some(),
            active_view: app.active_view,
            active_item_epoch: app.active_item_epoch,
            db_view_mode: ui.db_view_mode,
            sidebar_width_override: ui.sidebar_width_override,
            comments_width_override: ui.comments_width_override,
            term_size: (ui.term_width, ui.term_height),
        }
    }
}

pub async fn run(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
) -> Result<()> {
    run_with_options(config, auth, client, storage, false).await
}

pub async fn run_with_options(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
    no_nerd_fonts: bool,
) -> Result<()> {
    let (mut guard, mut terminal, graphics_caps) = enter_terminal(config.image_protocol)?;
    let mut pixel_tracker = PixelLayerTracker::new();

    let (core_tx, mut core_rx) = mpsc::unbounded_channel::<CoreEvent>();
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiMsg>();
    let (proxy_focus_tx, proxy_focus_rx) = watch::channel(FocusTarget::default());
    let (proxy_nudge_tx, proxy_nudge_rx) = mpsc::unbounded_channel::<SyncCommand>();
    let sync_ctrl = SyncController::from_channels(proxy_focus_tx, proxy_nudge_tx);
    let (switch_tx, switch_rx) = mpsc::unbounded_channel::<String>();

    let mut ui = UiState::from_config_with_options(&config, no_nerd_fonts);
    if let Ok(sz) = terminal.size() {
        ui.term_width = sz.width;
        ui.term_height = sz.height;
    }
    ui.graphics_caps = graphics_caps;
    ui.kitty_keyboard_supported = guard.keyboard_enhancement_enabled();
    let mut app = AppState::new(
        config.clone(),
        auth.clone(),
        client.clone(),
        storage.clone(),
        sync_ctrl,
        ui_tx.clone(),
    );
    app.workspace_id = auth.active_workspace_id().await;
    app.workspace_switch_tx = Some(switch_tx);
    app.load_cached_initial();
    app.snap_sidebar_selection(&mut ui);
    draw_frame(&mut terminal, &mut app, &mut ui, &mut pixel_tracker)?;

    spawn_sync_supervisor(
        config,
        auth,
        client,
        storage,
        core_tx,
        ui_tx,
        proxy_focus_rx,
        proxy_nudge_rx,
        switch_rx,
    );

    let (term_ev_tx, mut term_ev_rx) = mpsc::unbounded_channel::<CrosstermEvent>();
    let event_reader = EventReader::spawn(move |ev| term_ev_tx.send(ev).is_ok())?;
    let mut pacer = FramePacer::default();
    pacer.mark_rendered(Instant::now());
    let mut loop_state = EventLoopState {
        dirty: false,
        pending_cell_px_refresh: false,
        last_activity_sent: None,
    };
    let mut force_immediate_draw = false;
    let mut next_spinner_at: Option<Instant> = None;
    let mut term_backlog = TermEventBacklog::new();

    loop {
        if loop_state.pending_cell_px_refresh {
            loop_state.pending_cell_px_refresh = false;
            let changed = if cfg!(windows) {
                refresh_cell_px_paused(Some(&event_reader), &guard, || {
                    img_preview::refresh_cell_pixel_size(&mut ui.graphics_caps)
                })
            } else {
                img_preview::refresh_cell_pixel_size(&mut ui.graphics_caps)
            };
            if changed {
                loop_state.dirty = true;
            }
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                let _ = action::dispatch(Action::LoadPreviewImage, &mut app, &mut ui);
            }
        }

        if ui.editor_requested {
            ui.editor_requested = false;
            let initial_md = ui
                .external_editor_seed
                .take()
                .or_else(|| {
                    app.active_page_detail
                        .as_ref()
                        .map(crate::page_edit::editor_markdown_for_detail)
                })
                .unwrap_or_default();
            let _ = flush_kitty_cleanup_if_used(&mut io::stdout(), pixel_tracker.was_kitty_used());
            pixel_tracker.clear();
            let result =
                run_with_suspended_tui(&mut terminal, &mut guard, Some(&event_reader), || {
                    composer::external_edit(&initial_md)
                });
            loop_state.dirty = true;
            force_immediate_draw = true;
            match result {
                Ok(edited) => {
                    if edited.trim() != initial_md.trim()
                        && !edited.trim().is_empty()
                        && app.submit_page_edit_markdown(&mut ui, edited)
                    {
                        ui.info("Syncing edited Markdown to Notion...");
                    }
                }
                Err(err) => ui.error(format!("External editor error: {err}")),
            }
        }

        if ui.mouse_capture_sync_needed {
            ui.mouse_capture_sync_needed = false;
            let _ = guard.set_mouse_capture(ui.hover.capture_enabled);
            loop_state.dirty = true;
        }
        if let Some(osc52) = ui.pending_osc52.take() {
            let mut stdout = io::stdout();
            let _ = stdout.write_all(osc52.as_bytes());
            let _ = stdout.flush();
        }

        if loop_state.dirty {
            let now = Instant::now();
            if force_immediate_draw || pacer.next_render_delay(now).is_none() {
                draw_frame(&mut terminal, &mut app, &mut ui, &mut pixel_tracker)?;
                pacer.mark_rendered(Instant::now());
                loop_state.dirty = false;
                force_immediate_draw = false;
            }
        }

        let mut should_quit = false;
        let mut need_redraw_before_coalesce = false;
        if term_backlog.is_empty() {
            let now = Instant::now();
            if !has_active_spinner(&app, &ui) {
                next_spinner_at = None;
            } else if next_spinner_at.is_none() {
                next_spinner_at = Some(now + SPINNER_TICK_INTERVAL);
            }
            let wake_deadline = next_loop_deadline(
                false,
                SPINNER_TICK_INTERVAL,
                ui.toasts.next_expiry(),
                ui.leader.map(|l| l.expiry(WHICH_KEY_TIMEOUT)),
                loop_state
                    .dirty
                    .then(|| pacer.next_render_deadline(now))
                    .flatten(),
                next_spinner_at,
                now,
            );

            tokio::select! {
                () = async {
                    match wake_deadline {
                        Some(deadline) => {
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    let tick_now = Instant::now();
                    if ui.toasts.tick(tick_now) || ui.tasks.prune_stale(tick_now) > 0 {
                        loop_state.dirty = true;
                    }
                    if ui.leader.is_some_and(|l| l.is_expired(tick_now, WHICH_KEY_TIMEOUT)) {
                        ui.leader = None;
                        loop_state.dirty = true;
                    }
                    if has_active_spinner(&app, &ui) {
                        if next_spinner_at.is_none_or(|at| tick_now >= at) {
                            ui.spinner_tick = ui.spinner_tick.wrapping_add(1);
                            next_spinner_at = Some(tick_now + SPINNER_TICK_INTERVAL);
                            loop_state.dirty = true;
                        }
                    } else {
                        next_spinner_at = None;
                    }
                }
                maybe_core = core_rx.recv() => match maybe_core {
                    Some(ev) => {
                        let before = LayoutSnapshot::capture(&app, &ui);
                        if app.handle_core_event(&mut ui, ev) { loop_state.dirty = true; }
                        if LayoutSnapshot::capture(&app, &ui) != before { need_redraw_before_coalesce = true; }
                    }
                    None => should_quit = true,
                },
                maybe_ui = ui_rx.recv() => if let Some(msg) = maybe_ui {
                    let before = LayoutSnapshot::capture(&app, &ui);
                    app.handle_ui_msg(&mut ui, msg);
                    loop_state.dirty = true;
                    if LayoutSnapshot::capture(&app, &ui) != before { need_redraw_before_coalesce = true; }
                },
                maybe_ev = term_ev_rx.recv() => match maybe_ev {
                    Some(ev) => term_backlog.push(ev),
                    None => should_quit = true,
                },
            }
        }
        if should_quit {
            break;
        }

        let batch_start = Instant::now();
        let mut drained = 0usize;
        while drained < BATCH_EVENT_CAP
            && batch_start.elapsed() < BATCH_TIME_CAP
            && !ui.editor_requested
            && !need_redraw_before_coalesce
        {
            let mut progressed = false;
            while drained < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match core_rx.try_recv() {
                    Ok(ev) => {
                        let before = LayoutSnapshot::capture(&app, &ui);
                        if app.handle_core_event(&mut ui, ev) {
                            loop_state.dirty = true;
                        }
                        drained += 1;
                        progressed = true;
                        if LayoutSnapshot::capture(&app, &ui) != before {
                            need_redraw_before_coalesce = true;
                            break;
                        }
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        should_quit = true;
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                }
            }
            if should_quit || need_redraw_before_coalesce {
                break;
            }
            while drained < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match ui_rx.try_recv() {
                    Ok(msg) => {
                        let before = LayoutSnapshot::capture(&app, &ui);
                        app.handle_ui_msg(&mut ui, msg);
                        loop_state.dirty = true;
                        drained += 1;
                        progressed = true;
                        if LayoutSnapshot::capture(&app, &ui) != before {
                            need_redraw_before_coalesce = true;
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if need_redraw_before_coalesce {
                break;
            }
            while term_backlog.len() < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match term_ev_rx.try_recv() {
                    Ok(ev) => term_backlog.push(ev),
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        should_quit = true;
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                }
            }
            let batch = term_backlog.drain_batch(
                BATCH_EVENT_CAP.saturating_sub(drained),
                BATCH_TIME_CAP.saturating_sub(batch_start.elapsed()),
            );
            for ev in batch {
                if ui.editor_requested {
                    term_backlog.push(ev);
                    break;
                }
                let invalidates = event_invalidates_hitmap(&ev);
                let before = LayoutSnapshot::capture(&app, &ui);
                drained += 1;
                progressed = true;
                if matches!(
                    process_terminal_event_with_burst(
                        ev,
                        &mut term_backlog,
                        &mut term_ev_rx,
                        &mut app,
                        &mut ui,
                        &mut loop_state,
                    )
                    .await,
                    LoopStep::Quit
                ) {
                    should_quit = true;
                    break;
                }
                if invalidates || LayoutSnapshot::capture(&app, &ui) != before {
                    need_redraw_before_coalesce = true;
                    break;
                }
            }
            if should_quit || need_redraw_before_coalesce || !progressed {
                break;
            }
        }
        if need_redraw_before_coalesce {
            force_immediate_draw = true;
        }
        if should_quit {
            break;
        }
    }

    event_reader.pause();
    drop(event_reader);
    let _ = flush_kitty_cleanup_if_used(&mut io::stdout(), pixel_tracker.was_kitty_used());
    drop(guard);
    Ok(())
}
