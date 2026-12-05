use std::time::{Duration, Instant};

use bitefoundry_tui_chrome::is_actionable_key;
use bitefoundry_tui_chrome::terminal::{PasteBurstDetector, TermEventBacklog};
use ratatui::crossterm::event::{Event as CrosstermEvent, MouseButton, MouseEventKind};
use tokio::sync::mpsc;

use crate::{
    sync::SyncCommand,
    ui::{
        action::{self, Action},
        app::{AppState, CanvasView, UiState},
        event,
        hitmap::HitTarget,
    },
};

const ACTIVITY_THROTTLE: Duration = Duration::from_secs(5);
const PASTE_BURST_POLL: Duration = Duration::from_millis(2);
const MAX_PASTE_BURST_EVENTS: usize = 4096;

pub(super) enum LoopStep {
    Continue,
    Quit,
}

pub(super) struct EventLoopState {
    pub(super) dirty: bool,
    pub(super) pending_cell_px_refresh: bool,
    pub(super) last_activity_sent: Option<Instant>,
}

fn notify_activity_throttled(app: &AppState, last_activity_sent: &mut Option<Instant>) {
    if last_activity_sent.is_none_or(|t| t.elapsed() >= ACTIVITY_THROTTLE) {
        app.sync_ctrl.request(SyncCommand::NotifyUserActivity);
        *last_activity_sent = Some(Instant::now());
    }
}

pub(super) async fn process_terminal_event_with_burst(
    first_ev: CrosstermEvent,
    backlog: &mut TermEventBacklog,
    events: &mut mpsc::UnboundedReceiver<CrosstermEvent>,
    app: &mut AppState,
    ui: &mut UiState,
    loop_state: &mut EventLoopState,
) -> LoopStep {
    let CrosstermEvent::Key(first_key) = first_ev else {
        return handle_terminal_event(first_ev, app, ui, loop_state);
    };
    if !ui.accepts_text_input() || !PasteBurstDetector::is_candidate_key(&first_key) {
        return handle_terminal_event(CrosstermEvent::Key(first_key), app, ui, loop_state);
    }

    let mut detector = PasteBurstDetector::new();
    detector.push(first_key);
    let mut trailing_event: Option<CrosstermEvent> = None;
    let mut stream_ended = false;

    while detector.len() < MAX_PASTE_BURST_EVENTS {
        let next_ev = if let Some(queued) = backlog.pop() {
            Some(queued)
        } else {
            match events.try_recv() {
                Ok(ev) => Some(ev),
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    stream_ended = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => {
                    if !detector.has_enter() {
                        break;
                    }
                    match tokio::time::timeout(PASTE_BURST_POLL, events.recv()).await {
                        Ok(Some(ev)) => Some(ev),
                        Ok(None) => {
                            stream_ended = true;
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
        };
        match next_ev {
            Some(CrosstermEvent::Key(k)) if !is_actionable_key(k) => continue,
            Some(CrosstermEvent::Key(k)) if PasteBurstDetector::is_candidate_key(&k) => {
                detector.push(k);
            }
            Some(other) => {
                trailing_event = Some(other);
                break;
            }
            None => break,
        }
    }

    match detector.into_paste_or_keys() {
        Ok(coalesced) => {
            notify_activity_throttled(app, &mut loop_state.last_activity_sent);
            loop_state.dirty = true;
            if action::dispatch(Action::Paste(coalesced), app, ui) {
                return LoopStep::Quit;
            }
        }
        Err(keys) => {
            for k in keys {
                if matches!(
                    handle_terminal_event(CrosstermEvent::Key(k), app, ui, loop_state),
                    LoopStep::Quit
                ) {
                    return LoopStep::Quit;
                }
            }
        }
    }

    if let Some(extra) = trailing_event {
        if matches!(
            handle_terminal_event(extra, app, ui, loop_state),
            LoopStep::Quit
        ) {
            return LoopStep::Quit;
        }
    }

    if stream_ended {
        LoopStep::Quit
    } else {
        LoopStep::Continue
    }
}

fn handle_terminal_event(
    ev: CrosstermEvent,
    app: &mut AppState,
    ui: &mut UiState,
    loop_state: &mut EventLoopState,
) -> LoopStep {
    match ev {
        CrosstermEvent::Key(key) => {
            let is_db = app.active_view == CanvasView::Database;
            if let Some(act) = event::resolve_key_with_leader(key, ui, is_db) {
                notify_activity_throttled(app, &mut loop_state.last_activity_sent);
                loop_state.dirty = true;
                if action::dispatch(act, app, ui) {
                    return LoopStep::Quit;
                }
            }
        }
        CrosstermEvent::Mouse(mouse) => match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta = if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                    -3
                } else {
                    3
                };
                notify_activity_throttled(app, &mut loop_state.last_activity_sent);
                loop_state.dirty = true;
                if action::dispatch(
                    Action::MouseScroll {
                        delta,
                        column: mouse.column,
                        row: mouse.row,
                    },
                    app,
                    ui,
                ) {
                    return LoopStep::Quit;
                }
            }
            MouseEventKind::Moved => {
                let prev_pos = ui.hover.pos;
                let prev_hit = prev_pos.and_then(|p| ui.hitmap.hit(p.y, p.x));
                let prev_picker = ui.theme_picker_hover;
                if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                    if action::dispatch(act, app, ui) {
                        return LoopStep::Quit;
                    }
                    let hover_changed = if ui.overlays.is_empty() {
                        // Without an overlay only the pane dividers draw a hover state.
                        let cur_hit = ui.hitmap.hit(mouse.row, mouse.column);
                        let divider = |hit| matches!(hit, Some(HitTarget::PaneDivider(_)));
                        (divider(prev_hit) || divider(cur_hit)) && prev_hit != cur_hit
                    } else {
                        // Image-preview pills, and dividers still drawn under the backdrop that
                        // replaced their hit targets: repaint on every move, as before.
                        ui.hover.pos != prev_pos
                    };
                    if hover_changed || ui.theme_picker_hover != prev_picker {
                        loop_state.dirty = true;
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let dragging = ui.divider_drag.is_dragging()
                    || ui.scrollbar_drag.is_dragging()
                    || ui.drag_selection.is_pending()
                    || ui.drag_selection.is_active()
                    || ui.item_drag.is_engaged();
                if dragging {
                    if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                        notify_activity_throttled(app, &mut loop_state.last_activity_sent);
                        if action::dispatch(act, app, ui) {
                            return LoopStep::Quit;
                        }
                        if ui.divider_drag.is_dragging()
                            || ui.scrollbar_drag.is_dragging()
                            || ui.drag_selection.is_active()
                            || ui.item_drag.is_active()
                        {
                            loop_state.dirty = true;
                        }
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let was_dragging = ui.divider_drag.is_dragging()
                    || ui.scrollbar_drag.is_dragging()
                    || ui.drag_selection.is_active()
                    || ui.drag_selection.is_pending()
                    || ui.item_drag.is_engaged();
                if was_dragging {
                    if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                        notify_activity_throttled(app, &mut loop_state.last_activity_sent);
                        loop_state.dirty = true;
                        if action::dispatch(act, app, ui) {
                            return LoopStep::Quit;
                        }
                    }
                }
            }
            _ => {
                if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                    notify_activity_throttled(app, &mut loop_state.last_activity_sent);
                    loop_state.dirty = true;
                    if action::dispatch(act, app, ui) {
                        return LoopStep::Quit;
                    }
                }
            }
        },
        CrosstermEvent::Paste(text) => {
            notify_activity_throttled(app, &mut loop_state.last_activity_sent);
            loop_state.dirty = true;
            if action::dispatch(Action::Paste(text), app, ui) {
                return LoopStep::Quit;
            }
        }
        CrosstermEvent::Resize(w, h) => {
            ui.term_width = w;
            ui.term_height = h;
            loop_state.dirty = true;
            loop_state.pending_cell_px_refresh = true;
        }
        CrosstermEvent::FocusGained => app.refresh_active_item(),
        CrosstermEvent::FocusLost => {}
    }
    LoopStep::Continue
}
