//! TUI entry shell: terminal raw mode, mouse capture, keyboard enhancement, event loop, external `$EDITOR`.

mod event_loop;
mod input;
mod pixels;
mod sync_bridge;
#[cfg(test)]
mod tests;

pub use sync_bridge::rebind_sync;

use std::io::{self, BufWriter, Stdout};
use std::time::{Duration, Instant};

use anyhow::Result;
use bitefoundry_media::pixel_layer::{flush_kitty_cleanup_if_used, PixelLayerTracker};
#[cfg(test)]
use bitefoundry_tui_chrome::terminal::{event_invalidates_hitmap, next_loop_deadline};
use bitefoundry_tui_chrome::terminal::{
    install_panic_hook, open_resilient_terminal, register_panic_cleanup, EventReader, FramePacer,
    SafeCursorBackend, TermEventBacklog, TerminalGuard, TerminalOptions,
};
#[cfg(test)]
use bitefoundry_tui_chrome::WHICH_KEY_TIMEOUT;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::Event as CrosstermEvent;
use ratatui::Terminal;
use tokio::sync::{mpsc, watch};

use crate::{
    auth::AuthManager,
    config::{AppConfig, ImageProtocolPreference},
    img_preview::{self, TerminalGraphicsCaps},
    models::{CoreEvent, NOT_SIGNED_IN_SUMMARY},
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncCommand, SyncController},
    ui::{
        self,
        app::{AppState, CanvasView, UiMsg, UiState},
        overlays::Overlay,
    },
};

use event_loop::TuiLoop;
use input::EventLoopState;
use pixels::draw_frame;
use sync_bridge::spawn_sync_supervisor;

type TuiTerminal = Terminal<SafeCursorBackend<CrosstermBackend<BufWriter<Stdout>>>>;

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

    let mut terminal = open_resilient_terminal(BufWriter::with_capacity(64 * 1024, io::stdout()))?;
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
    let (guard, mut terminal, graphics_caps) = enter_terminal(config.image_protocol)?;
    let mut pixel_tracker = PixelLayerTracker::new();

    let (core_tx, core_rx) = mpsc::unbounded_channel::<CoreEvent>();
    let (ui_tx, ui_rx) = mpsc::unbounded_channel::<UiMsg>();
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
    if auth.current_credential().await.is_none() {
        app.sync_summary = NOT_SIGNED_IN_SUMMARY.to_string();
    }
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

    let (term_ev_tx, term_ev_rx) = mpsc::unbounded_channel::<CrosstermEvent>();
    let event_reader = EventReader::spawn(move |ev| term_ev_tx.send(ev).is_ok())?;
    let mut pacer = FramePacer::default();
    pacer.mark_rendered(Instant::now());

    let mut state = TuiLoop {
        term_backlog: TermEventBacklog::new(),
        next_spinner_at: None,
        force_immediate_draw: false,
        loop_state: EventLoopState {
            dirty: false,
            pending_cell_px_refresh: false,
            last_activity_sent: None,
        },
        pacer,
        event_reader,
        term_ev_rx,
        app,
        ui,
        ui_rx,
        core_rx,
        pixel_tracker,
        terminal,
        guard,
    };

    loop {
        state.apply_pending_effects();
        state.maybe_draw_frame()?;

        let (mut should_quit, mut need_redraw_before_coalesce) = state.wait_when_idle().await;
        if should_quit {
            break;
        }

        state
            .drain_event_batch(&mut should_quit, &mut need_redraw_before_coalesce)
            .await;
        if need_redraw_before_coalesce {
            state.force_immediate_draw = true;
        }
        if should_quit {
            break;
        }
    }

    let edits = state
        .app
        .finish_page_edits_on_exit(&mut state.ui, &mut state.ui_rx, Duration::from_secs(5))
        .await;
    state.shutdown();
    edits
}
