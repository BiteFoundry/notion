//! TUI main event-loop state, pending UI side effects, idle wait, and event-batch draining.

use std::io::{self, Write};
use std::time::Instant;

use anyhow::Result;
use bitefoundry_media::pixel_layer::{flush_kitty_cleanup_if_used, PixelLayerTracker};
use bitefoundry_tui_chrome::terminal::{
    event_invalidates_hitmap, next_loop_deadline, refresh_cell_px_paused, run_with_suspended_tui,
    EventReader, FramePacer, TermEventBacklog, TerminalGuard, BATCH_EVENT_CAP, BATCH_TIME_CAP,
};
use bitefoundry_tui_chrome::WHICH_KEY_TIMEOUT;
use ratatui::crossterm::event::Event as CrosstermEvent;
use tokio::sync::mpsc;

use crate::{
    img_preview,
    models::CoreEvent,
    ui::{
        action::{self, Action},
        app::{AppState, UiMsg, UiState},
        composer,
        overlays::Overlay,
    },
};

use super::{
    has_active_spinner,
    input::{process_terminal_event_with_burst, EventLoopState, LoopStep},
    pixels::draw_frame,
    LayoutSnapshot, TuiTerminal, SPINNER_TICK_INTERVAL,
};

/// Active TUI event-loop runtime; field order preserves drop order (`event_reader` before `guard`).
pub(super) struct TuiLoop {
    pub(super) term_backlog: TermEventBacklog,
    pub(super) next_spinner_at: Option<Instant>,
    pub(super) force_immediate_draw: bool,
    pub(super) loop_state: EventLoopState,
    pub(super) pacer: FramePacer,
    pub(super) event_reader: EventReader,
    pub(super) term_ev_rx: mpsc::UnboundedReceiver<CrosstermEvent>,
    pub(super) app: AppState,
    pub(super) ui: UiState,
    pub(super) ui_rx: mpsc::UnboundedReceiver<UiMsg>,
    pub(super) core_rx: mpsc::UnboundedReceiver<CoreEvent>,
    pub(super) pixel_tracker: PixelLayerTracker,
    pub(super) terminal: TuiTerminal,
    pub(super) guard: TerminalGuard,
}

impl TuiLoop {
    pub(super) fn apply_pending_effects(&mut self) {
        if self.loop_state.pending_cell_px_refresh {
            self.loop_state.pending_cell_px_refresh = false;
            let changed = if cfg!(windows) {
                refresh_cell_px_paused(Some(&self.event_reader), &self.guard, || {
                    img_preview::refresh_cell_pixel_size(&mut self.ui.graphics_caps)
                })
            } else {
                img_preview::refresh_cell_pixel_size(&mut self.ui.graphics_caps)
            };
            if changed {
                self.loop_state.dirty = true;
            }
            if matches!(self.ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                let _ = action::dispatch(Action::LoadPreviewImage, &mut self.app, &mut self.ui);
            }
        }

        if self.ui.editor_requested {
            self.ui.editor_requested = false;
            let initial_md = self
                .ui
                .external_editor_seed
                .take()
                .or_else(|| {
                    self.app
                        .active_page_detail
                        .as_ref()
                        .map(crate::page_edit::editor_markdown_for_detail)
                })
                .unwrap_or_default();
            let _ =
                flush_kitty_cleanup_if_used(&mut io::stdout(), self.pixel_tracker.was_kitty_used());
            self.pixel_tracker.clear();
            let result = run_with_suspended_tui(
                &mut self.terminal,
                &mut self.guard,
                Some(&self.event_reader),
                || composer::external_edit(&initial_md),
            );
            self.loop_state.dirty = true;
            self.force_immediate_draw = true;
            match result {
                Ok(edited) => {
                    if edited.trim() != initial_md.trim()
                        && !edited.trim().is_empty()
                        && self.app.submit_page_edit_markdown(&mut self.ui, edited)
                    {
                        self.ui.info("Syncing edited Markdown to Notion...");
                    }
                }
                Err(err) => self.ui.error(format!("External editor error: {err}")),
            }
        }

        if self.ui.mouse_capture_sync_needed {
            self.ui.mouse_capture_sync_needed = false;
            let _ = self.guard.set_mouse_capture(self.ui.hover.capture_enabled);
            self.loop_state.dirty = true;
        }
        if let Some(osc52) = self.ui.pending_osc52.take() {
            let mut stdout = io::stdout();
            let _ = stdout.write_all(osc52.as_bytes());
            let _ = stdout.flush();
        }
    }

    pub(super) fn maybe_draw_frame(&mut self) -> Result<()> {
        if self.loop_state.dirty {
            let now = Instant::now();
            if self.force_immediate_draw || self.pacer.next_render_delay(now).is_none() {
                draw_frame(
                    &mut self.terminal,
                    &mut self.app,
                    &mut self.ui,
                    &mut self.pixel_tracker,
                )?;
                self.pacer.mark_rendered(Instant::now());
                self.loop_state.dirty = false;
                self.force_immediate_draw = false;
            }
        }
        Ok(())
    }

    pub(super) async fn wait_when_idle(&mut self) -> (bool, bool) {
        let mut should_quit = false;
        let mut need_redraw_before_coalesce = false;
        if !self.term_backlog.is_empty() {
            return (should_quit, need_redraw_before_coalesce);
        }

        let Self {
            core_rx,
            ui_rx,
            term_ev_rx,
            app,
            ui,
            pacer,
            loop_state,
            next_spinner_at,
            term_backlog,
            ..
        } = self;

        let now = Instant::now();
        if !has_active_spinner(app, ui) {
            *next_spinner_at = None;
        } else if next_spinner_at.is_none() {
            *next_spinner_at = Some(now + SPINNER_TICK_INTERVAL);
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
            *next_spinner_at,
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
                if has_active_spinner(app, ui) {
                    if next_spinner_at.is_none_or(|at| tick_now >= at) {
                        ui.spinner_tick = ui.spinner_tick.wrapping_add(1);
                        *next_spinner_at = Some(tick_now + SPINNER_TICK_INTERVAL);
                        loop_state.dirty = true;
                    }
                } else {
                    *next_spinner_at = None;
                }
            }
            maybe_core = core_rx.recv() => match maybe_core {
                Some(ev) => {
                    let before = LayoutSnapshot::capture(app, ui);
                    if app.handle_core_event(ui, ev) { loop_state.dirty = true; }
                    if LayoutSnapshot::capture(app, ui) != before { need_redraw_before_coalesce = true; }
                }
                None => should_quit = true,
            },
            maybe_ui = ui_rx.recv() => if let Some(msg) = maybe_ui {
                let before = LayoutSnapshot::capture(app, ui);
                app.handle_ui_msg(ui, msg);
                loop_state.dirty = true;
                if LayoutSnapshot::capture(app, ui) != before { need_redraw_before_coalesce = true; }
            },
            maybe_ev = term_ev_rx.recv() => match maybe_ev {
                Some(ev) => term_backlog.push(ev),
                None => should_quit = true,
            },
        }
        (should_quit, need_redraw_before_coalesce)
    }

    pub(super) async fn drain_event_batch(
        &mut self,
        should_quit: &mut bool,
        need_redraw_before_coalesce: &mut bool,
    ) {
        let Self {
            core_rx,
            ui_rx,
            term_ev_rx,
            app,
            ui,
            loop_state,
            term_backlog,
            ..
        } = self;

        let batch_start = Instant::now();
        let mut drained = 0usize;
        while drained < BATCH_EVENT_CAP
            && batch_start.elapsed() < BATCH_TIME_CAP
            && !ui.editor_requested
            && !*need_redraw_before_coalesce
        {
            let mut progressed = false;
            while drained < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match core_rx.try_recv() {
                    Ok(ev) => {
                        let before = LayoutSnapshot::capture(app, ui);
                        if app.handle_core_event(ui, ev) {
                            loop_state.dirty = true;
                        }
                        drained += 1;
                        progressed = true;
                        if LayoutSnapshot::capture(app, ui) != before {
                            *need_redraw_before_coalesce = true;
                            break;
                        }
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        *should_quit = true;
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                }
            }
            if *should_quit || *need_redraw_before_coalesce {
                break;
            }
            while drained < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match ui_rx.try_recv() {
                    Ok(msg) => {
                        let before = LayoutSnapshot::capture(app, ui);
                        app.handle_ui_msg(ui, msg);
                        loop_state.dirty = true;
                        drained += 1;
                        progressed = true;
                        if LayoutSnapshot::capture(app, ui) != before {
                            *need_redraw_before_coalesce = true;
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if *need_redraw_before_coalesce {
                break;
            }
            while term_backlog.len() < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                match term_ev_rx.try_recv() {
                    Ok(ev) => term_backlog.push(ev),
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        *should_quit = true;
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
                let before = LayoutSnapshot::capture(app, ui);
                drained += 1;
                progressed = true;
                if matches!(
                    process_terminal_event_with_burst(
                        ev,
                        term_backlog,
                        term_ev_rx,
                        app,
                        ui,
                        loop_state,
                    )
                    .await,
                    LoopStep::Quit
                ) {
                    *should_quit = true;
                    break;
                }
                if invalidates || LayoutSnapshot::capture(app, ui) != before {
                    *need_redraw_before_coalesce = true;
                    break;
                }
            }
            if *should_quit || *need_redraw_before_coalesce || !progressed {
                break;
            }
        }
    }

    pub(super) fn shutdown(self) {
        let Self {
            event_reader,
            pixel_tracker,
            guard,
            ..
        } = self;
        event_reader.pause();
        drop(event_reader);
        let _ = flush_kitty_cleanup_if_used(&mut io::stdout(), pixel_tracker.was_kitty_used());
        drop(guard);
    }
}
