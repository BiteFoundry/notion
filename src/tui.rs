//! TUI entry shell: terminal raw mode, mouse capture, keyboard enhancement, event loop, external `$EDITOR`.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{self, BufWriter, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use bitefoundry_tui_chrome::{
    coalesce_pushed_event, earliest_deadline, is_actionable_key, is_safe_terminal_area,
    restore_terminal_best_effort, run_with_suspended_tui, EventReader, FramePacer,
    PasteBurstDetector, SyncGuard, TerminalGuard as ChromeTerminalGuard, BATCH_EVENT_CAP,
    BATCH_TIME_CAP, WHICH_KEY_TIMEOUT,
};
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::crossterm::cursor::MoveTo;
use ratatui::crossterm::event::{
    DisableFocusChange, EnableFocusChange, Event as CrosstermEvent, KeyboardEnhancementFlags,
    MouseButton, MouseEvent, MouseEventKind, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::supports_keyboard_enhancement;
use ratatui::crossterm::{execute, queue};
use ratatui::layout::{Position, Rect};
use ratatui::Terminal;
use tokio::sync::{mpsc, watch};
use unicode_width::UnicodeWidthStr;

use crate::{
    auth::AuthManager,
    config::{AppConfig, ImageProtocolPreference},
    img_preview::{self, ActivePixelGraphic, TerminalGraphicsCaps, TerminalImageProtocol},
    models::CoreEvent,
    notion::NotionClient,
    storage::Storage,
    sync::{self, FocusTarget, SyncCommand, SyncController},
    ui::{
        self, action,
        action::Action,
        app::{AppState, CanvasView, UiMsg, UiState},
        composer, event,
        overlays::Overlay,
    },
};

static KITTY_USED_GLOBAL: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
struct PixelReconcilePlan {
    erase_and_redraw: bool,
    delete_kitty: bool,
    erase_rects: Vec<Rect>,
    emit_desired: bool,
}

#[derive(Debug, Default)]
struct PixelLayerTracker {
    active: Vec<ActivePixelGraphic>,
    last_term_size: (u16, u16),
}

impl PixelLayerTracker {
    fn plan_transition(
        &self,
        desired: &[ActivePixelGraphic],
        term_size: (u16, u16),
        kitty_used: bool,
    ) -> PixelReconcilePlan {
        let term_resized = self.last_term_size != term_size;
        if self.active == desired && !term_resized {
            return PixelReconcilePlan {
                erase_and_redraw: false,
                delete_kitty: false,
                erase_rects: Vec::new(),
                emit_desired: false,
            };
        }

        // Avoid full `terminal.clear()` flicker when only the `#crop:...` viewport changed
        // on the exact same rect, cell dimensions, and base image for Sixel without a terminal resize.
        // If `rect` shrinks or actual `cols`/`rows` (`draw_h`/`draw_w`) change, fall through to erase old pixels.
        let sixel_crop_only = !term_resized
            && self.active.len() == 1
            && desired.len() == 1
            && self.active[0].protocol == TerminalImageProtocol::Sixel
            && desired[0].protocol == TerminalImageProtocol::Sixel
            && self.active[0].rect == desired[0].rect
            && self.active[0].cols == desired[0].cols
            && self.active[0].rows == desired[0].rows
            && parse_pixel_key(&self.active[0].cache_key).0
                == parse_pixel_key(&desired[0].cache_key).0;

        if sixel_crop_only {
            return PixelReconcilePlan {
                erase_and_redraw: false,
                delete_kitty: false,
                erase_rects: Vec::new(),
                emit_desired: true,
            };
        }

        let had_active = !self.active.is_empty();
        let delete_kitty = had_active
            && (kitty_used
                || self
                    .active
                    .iter()
                    .any(|g| g.protocol == TerminalImageProtocol::Kitty));
        let erase_rects = self
            .active
            .iter()
            .map(|prev| {
                Rect::new(
                    prev.rect.x,
                    prev.rect.y,
                    prev.rect.width.max(prev.cols),
                    prev.rect.height.max(prev.rows),
                )
            })
            .collect();

        PixelReconcilePlan {
            erase_and_redraw: had_active,
            delete_kitty,
            erase_rects,
            emit_desired: !desired.is_empty(),
        }
    }

    fn commit(&mut self, desired: Vec<ActivePixelGraphic>, term_size: (u16, u16)) {
        self.active = desired;
        self.last_term_size = term_size;
    }

    fn clear(&mut self) {
        self.active.clear();
    }
}

/// Pixel graphics may only render when `ImagePreview` (for non-HTML keys) or `HtmlPreview`
/// (for `html:` keys) is the topmost overlay (never beneath `Confirm`, `CommandPalette`, etc.).
fn pixel_graphics_allowed_for_overlays(overlays: &[Overlay], cache_key: &str) -> bool {
    match overlays.last() {
        Some(Overlay::ImagePreview(_)) => !cache_key.starts_with("html:"),
        Some(Overlay::HtmlPreview(_)) => cache_key.starts_with("html:"),
        _ => false,
    }
}

struct TerminalGuard {
    chrome_guard: ChromeTerminalGuard,
    keyboard_enhanced: bool,
    kitty_used: bool,
    pixel_tracker: PixelLayerTracker,
}

type TuiTerminal = Terminal<CrosstermBackend<BufWriter<Stdout>>>;

impl TerminalGuard {
    fn enter(
        image_protocol: ImageProtocolPreference,
    ) -> Result<(Self, TuiTerminal, TerminalGraphicsCaps)> {
        // Enter raw mode & alternate screen first (without mouse capture) so the original
        // Windows console mode is snapshotted before probing VT graphics capabilities.
        let chrome_guard = ChromeTerminalGuard::enter(false, cfg!(not(windows)))?;
        let graphics_caps = crate::img_preview::probe_terminal_graphics_caps(image_protocol);

        let mut stdout = io::stdout();
        execute!(stdout, EnableFocusChange)?;

        let keyboard_enhanced = if supports_keyboard_enhancement().unwrap_or(false) {
            execute!(
                stdout,
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                )
            )
            .is_ok()
        } else {
            false
        };

        chrome_guard.set_mouse_capture(true)?;

        let backend = CrosstermBackend::new(BufWriter::with_capacity(64 * 1024, stdout));
        let mut terminal = Terminal::new(backend)?;
        terminal.hide_cursor()?;
        terminal.clear()?;

        Ok((
            Self {
                chrome_guard,
                keyboard_enhanced,
                kitty_used: false,
                pixel_tracker: PixelLayerTracker::default(),
            },
            terminal,
            graphics_caps,
        ))
    }

    fn suspend_extensions(&mut self) {
        use std::io::Write;
        let mut stdout = io::stdout();
        if self.kitty_used || KITTY_USED_GLOBAL.load(Ordering::Relaxed) {
            let _ = stdout.write_all(img_preview::kitty_delete_preview_sequence().as_bytes());
            let _ = stdout.write_all(img_preview::kitty_delete_all_sequence().as_bytes());
            let _ = stdout.flush();
            self.kitty_used = false;
            KITTY_USED_GLOBAL.store(false, Ordering::Relaxed);
        }
        self.pixel_tracker.clear();
        if self.keyboard_enhanced {
            let _ = execute!(stdout, PopKeyboardEnhancementFlags);
        }
        let _ = execute!(stdout, DisableFocusChange);
    }

    fn resume_extensions(&mut self, mouse_enabled: bool) {
        let _ = self.chrome_guard.set_mouse_capture(mouse_enabled);
        let mut stdout = io::stdout();
        let _ = execute!(stdout, EnableFocusChange);
        if self.keyboard_enhanced {
            let _ = execute!(
                stdout,
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                )
            );
        }
    }

    fn restore(&mut self) {
        self.suspend_extensions();
        let _ = self.chrome_guard.restore();
    }

    fn set_mouse_capture(&self, enabled: bool) {
        let _ = self.chrome_guard.set_mouse_capture(enabled);
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn install_panic_hook(keyboard_enhanced: bool) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let mut stdout = io::stdout();
        if KITTY_USED_GLOBAL.swap(false, Ordering::Relaxed) {
            let _ = stdout.write_all(img_preview::kitty_delete_preview_sequence().as_bytes());
            let _ = stdout.write_all(img_preview::kitty_delete_all_sequence().as_bytes());
            let _ = stdout.flush();
        }
        if keyboard_enhanced {
            let _ = execute!(stdout, PopKeyboardEnhancementFlags);
        }
        let _ = execute!(stdout, DisableFocusChange);
        restore_terminal_best_effort();
        prev(info);
    }));
}

const ACTIVITY_THROTTLE: Duration = Duration::from_secs(5);
const PASTE_BURST_POLL: Duration = Duration::from_millis(2);
const MAX_PASTE_BURST_EVENTS: usize = 4096;
const SPINNER_TICK_INTERVAL: Duration = Duration::from_millis(120);

fn has_active_spinner(app: &AppState, ui: &UiState) -> bool {
    ui.poll_retrying
        || app.syncing
        || ui.tasks.first_running().is_some()
        || ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.sync_in_flight)
}

fn next_ui_deadline(app: &AppState, ui: &UiState, now: Instant) -> Option<Instant> {
    let spinner = has_active_spinner(app, ui).then(|| now + SPINNER_TICK_INTERVAL);
    let toast_or_leader = earliest_deadline(
        ui.toasts.next_expiry(),
        ui.leader.map(|l| l.expiry(WHICH_KEY_TIMEOUT)),
    );
    earliest_deadline(spinner, toast_or_leader)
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

fn event_invalidates_hitmap(ev: &CrosstermEvent) -> bool {
    matches!(
        ev,
        CrosstermEvent::Resize(_, _)
            | CrosstermEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(_)
                    | MouseEventKind::ScrollUp
                    | MouseEventKind::ScrollDown,
                ..
            })
    )
}

enum LoopStep {
    Continue,
    Quit,
}

struct EventLoopState {
    dirty: bool,
    pending_cell_px_refresh: bool,
    last_activity_sent: Option<Instant>,
}

async fn process_terminal_event_with_burst(
    first_ev: CrosstermEvent,
    events: &mut mpsc::UnboundedReceiver<CrosstermEvent>,
    app: &mut AppState,
    ui: &mut UiState,
    loop_state: &mut EventLoopState,
) -> LoopStep {
    let CrosstermEvent::Key(first_key) = first_ev else {
        return handle_terminal_event(
            first_ev,
            app,
            ui,
            &mut loop_state.dirty,
            &mut loop_state.pending_cell_px_refresh,
            &mut loop_state.last_activity_sent,
        );
    };
    if !ui.accepts_text_input() || !PasteBurstDetector::is_candidate_key(&first_key) {
        return handle_terminal_event(
            CrosstermEvent::Key(first_key),
            app,
            ui,
            &mut loop_state.dirty,
            &mut loop_state.pending_cell_px_refresh,
            &mut loop_state.last_activity_sent,
        );
    }

    let mut detector = PasteBurstDetector::default();
    detector.push(first_key);
    let mut trailing_event: Option<CrosstermEvent> = None;
    let mut stream_ended = false;

    while detector.len() < MAX_PASTE_BURST_EVENTS {
        let has_enter = detector.has_enter();
        let next_ev = match events.try_recv() {
            Ok(ev) => Some(ev),
            Err(mpsc::error::TryRecvError::Disconnected) => {
                stream_ended = true;
                break;
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                if !has_enter {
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
                    handle_terminal_event(
                        CrosstermEvent::Key(k),
                        app,
                        ui,
                        &mut loop_state.dirty,
                        &mut loop_state.pending_cell_px_refresh,
                        &mut loop_state.last_activity_sent
                    ),
                    LoopStep::Quit
                ) {
                    return LoopStep::Quit;
                }
            }
        }
    }

    if let Some(extra) = trailing_event {
        if matches!(
            handle_terminal_event(
                extra,
                app,
                ui,
                &mut loop_state.dirty,
                &mut loop_state.pending_cell_px_refresh,
                &mut loop_state.last_activity_sent
            ),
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

fn notify_activity_throttled(app: &AppState, last_activity_sent: &mut Option<Instant>) {
    if last_activity_sent.is_none_or(|t| t.elapsed() >= ACTIVITY_THROTTLE) {
        app.sync_ctrl.request(SyncCommand::NotifyUserActivity);
        *last_activity_sent = Some(Instant::now());
    }
}

fn parse_pixel_key(key: &str) -> (&str, Option<(u16, u16, u16, u16)>) {
    if let Some((base, crop_str)) = key.rsplit_once("#crop:") {
        let mut parts = crop_str.split(',');
        if let (Some(sx), Some(sy), Some(vw), Some(vh), None) = (
            parts.next().and_then(|s| s.parse::<u16>().ok()),
            parts.next().and_then(|s| s.parse::<u16>().ok()),
            parts.next().and_then(|s| s.parse::<u16>().ok()),
            parts.next().and_then(|s| s.parse::<u16>().ok()),
            parts.next(),
        ) {
            return (base, Some((sx, sy, vw, vh)));
        }
    }
    (key, None)
}

/// Marks every non-skipped cell inside `rects` with Ratatui 0.30's
/// [`CellDiffOption::AlwaysUpdate`] so erased Sixel/Kitty pixel regions are repainted
/// cleanly on the next diff pass without calling `terminal.clear()` or double-drawing.
fn mark_rects_always_update(buf: &mut Buffer, rects: &[Rect]) {
    let bounds = buf.area;
    for &rect in rects {
        let area = rect.intersection(bounds);
        if area.is_empty() {
            continue;
        }
        for y in area.y..area.bottom() {
            // If a double-width CJK/emoji glyph starts immediately to the left of the erased
            // rect, force its leading cell to repaint too so the wide glyph is not clipped.
            if area.x > bounds.x {
                let left_x = area.x - 1;
                if UnicodeWidthStr::width(buf[(left_x, y)].symbol()) > 1
                    && buf[(left_x, y)].diff_option == CellDiffOption::None
                {
                    buf[(left_x, y)].set_diff_option(CellDiffOption::AlwaysUpdate);
                }
            }
            for x in area.x..area.right() {
                let cell = &mut buf[(x, y)];
                if cell.diff_option == CellDiffOption::None && !cell.symbol().is_empty() {
                    cell.set_diff_option(CellDiffOption::AlwaysUpdate);
                }
            }
        }
    }
}

fn draw_frame(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<Stdout>>>,
    app: &mut AppState,
    ui: &mut UiState,
    guard: &mut TerminalGuard,
) -> Result<()> {
    use std::io::Write;

    let size = terminal.size()?;
    if !is_safe_terminal_area(Rect::new(0, 0, size.width, size.height)) {
        return Ok(());
    }

    let sync_guard = SyncGuard::begin()?;

    terminal.autoresize()?;
    let cursor_pos = {
        let mut frame = terminal.get_frame();
        ui::draw(&mut frame, app, ui)
    };
    ui.last_frame_buf = Some(terminal.current_buffer_mut().clone());

    let term_size = (ui.term_width, ui.term_height);
    let pending_list = std::mem::take(&mut ui.pending_pixel_graphics);
    let mut desired: Vec<ActivePixelGraphic> = Vec::new();
    let mut desired_payloads: Vec<Option<String>> = Vec::new();

    for pg in pending_list {
        if !pixel_graphics_allowed_for_overlays(&ui.overlays, &pg.cache_key) {
            continue;
        }
        let safe_max_h = ui.term_height.saturating_sub(1).saturating_sub(pg.rect.y);
        let safe_max_w = ui.term_width.saturating_sub(pg.rect.x);
        let fit_w = pg.rect.width.min(safe_max_w);
        let fit_h = pg.rect.height.min(safe_max_h);
        if fit_w == 0 || fit_h == 0 {
            continue;
        }
        if let Some(payload) = pg.payload {
            let clamped_rect = Rect::new(pg.rect.x, pg.rect.y, fit_w, fit_h);
            desired.push(ActivePixelGraphic {
                cache_key: pg.cache_key,
                rect: clamped_rect,
                protocol: pg.protocol,
                cols: fit_w,
                rows: fit_h,
                payload_len: payload.len(),
            });
            desired_payloads.push(Some(payload));
        } else {
            let (base_key, crop) = parse_pixel_key(&pg.cache_key);
            if let Some(rendered) = app.image_cache.get(base_key) {
                if let Some(payload_len) = rendered.pixel_payload.as_deref().map(str::len) {
                    let (draw_cols, draw_rows) = match crop {
                        Some((sx, sy, vw, vh)) => rendered
                            .viewport_cell_dims(sx, sy, vw.min(fit_w), vh.min(fit_h))
                            .unwrap_or((fit_w, fit_h)),
                        None if rendered.cols <= fit_w && rendered.rows <= fit_h => {
                            (rendered.cols, rendered.rows)
                        }
                        None => rendered
                            .viewport_cell_dims(0, 0, fit_w, fit_h)
                            .unwrap_or((fit_w, fit_h)),
                    };
                    let actual_w = draw_cols.min(fit_w);
                    let actual_h = draw_rows.min(fit_h);
                    if actual_w > 0 && actual_h > 0 {
                        let clamped_rect = Rect::new(pg.rect.x, pg.rect.y, actual_w, actual_h);
                        desired.push(ActivePixelGraphic {
                            cache_key: pg.cache_key,
                            rect: clamped_rect,
                            protocol: pg.protocol,
                            cols: actual_w,
                            rows: actual_h,
                            payload_len,
                        });
                        desired_payloads.push(None);
                    }
                }
            }
        }
    }

    let plan = guard
        .pixel_tracker
        .plan_transition(&desired, term_size, guard.kitty_used);

    if plan.erase_and_redraw {
        if plan.delete_kitty {
            terminal
                .backend_mut()
                .write_all(img_preview::kitty_delete_preview_sequence().as_bytes())?;
            terminal
                .backend_mut()
                .write_all(img_preview::kitty_delete_all_sequence().as_bytes())?;
        }
        for rect in &plan.erase_rects {
            let erase = img_preview::erase_pixel_rect_sequence(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                ui.term_width,
                ui.term_height,
            );
            if !erase.is_empty() {
                terminal.backend_mut().write_all(erase.as_bytes())?;
            }
        }
        ui.active_pixel_graphic = None;
        mark_rects_always_update(terminal.current_buffer_mut(), &plan.erase_rects);
    }

    let draw_cursor = if !plan.emit_desired {
        cursor_pos.map(|(cx, cy)| Position::new(cx, cy))
    } else {
        None
    };
    terminal.apply_buffer_with_cursor(draw_cursor)?;

    let mut committed: Vec<ActivePixelGraphic> = Vec::new();
    if plan.emit_desired {
        let any_kitty = desired
            .iter()
            .any(|g| g.protocol == TerminalImageProtocol::Kitty);
        if any_kitty && !plan.delete_kitty {
            terminal
                .backend_mut()
                .write_all(img_preview::kitty_delete_preview_sequence().as_bytes())?;
            if guard.kitty_used || desired.len() > 1 {
                terminal
                    .backend_mut()
                    .write_all(img_preview::kitty_delete_all_sequence().as_bytes())?;
            }
        }
        for (graphic, prebuilt_payload) in desired.into_iter().zip(desired_payloads) {
            let payload: Option<Cow<'_, str>> = if let Some(p) = prebuilt_payload {
                Some(Cow::Owned(p))
            } else {
                let (base_key, crop) = parse_pixel_key(&graphic.cache_key);
                let fit_w = graphic.rect.width;
                let fit_h = graphic.rect.height;
                app.image_cache.get(base_key).and_then(|rendered| {
                    if let Some((sx, sy, vw, vh)) = crop {
                        rendered
                            .viewport_pixel_payload(sx, sy, vw.min(fit_w), vh.min(fit_h))
                            .map(|(p, _, _)| Cow::Owned(p))
                            .or_else(|| {
                                if rendered.cols <= fit_w && rendered.rows <= fit_h {
                                    rendered.pixel_payload.as_deref().map(Cow::Borrowed)
                                } else {
                                    None
                                }
                            })
                    } else if rendered.cols <= fit_w && rendered.rows <= fit_h {
                        rendered.pixel_payload.as_deref().map(Cow::Borrowed)
                    } else {
                        rendered
                            .viewport_pixel_payload(0, 0, fit_w, fit_h)
                            .map(|(p, _, _)| Cow::Owned(p))
                    }
                })
            };
            if let Some(payload) = payload {
                if graphic.protocol == TerminalImageProtocol::Kitty {
                    guard.kitty_used = true;
                    KITTY_USED_GLOBAL.store(true, Ordering::Relaxed);
                }
                queue!(
                    terminal.backend_mut(),
                    MoveTo(graphic.rect.x, graphic.rect.y)
                )?;
                terminal.backend_mut().write_all(payload.as_bytes())?;
                committed.push(graphic);
            }
        }
        if !committed.is_empty() {
            ui.active_pixel_graphic = committed
                .first()
                .map(|g| (g.cache_key.clone(), g.rect, g.protocol));
        } else {
            ui.active_pixel_graphic = None;
        }
        if let Some((cx, cy)) = cursor_pos {
            let _ = terminal.show_cursor();
            let _ = terminal.set_cursor_position((cx, cy));
        } else {
            let _ = terminal.hide_cursor();
        }
        terminal.backend_mut().flush()?;
    } else if desired.is_empty() {
        ui.active_pixel_graphic = None;
        if plan.delete_kitty {
            guard.kitty_used = false;
        }
    } else {
        committed = desired;
    }

    guard.pixel_tracker.commit(committed, term_size);
    sync_guard.finish()?;
    Ok(())
}

fn handle_terminal_event(
    ev: CrosstermEvent,
    app: &mut AppState,
    ui: &mut UiState,
    dirty: &mut bool,
    resized: &mut bool,
    last_activity_sent: &mut Option<Instant>,
) -> LoopStep {
    match ev {
        CrosstermEvent::Key(key) => {
            let is_db = app.active_view == CanvasView::Database;
            if let Some(act) = event::resolve_key_with_leader(key, ui, is_db) {
                notify_activity_throttled(app, last_activity_sent);
                *dirty = true;
                if action::dispatch(act, app, ui) {
                    return LoopStep::Quit;
                }
            }
        }
        CrosstermEvent::Mouse(mouse) => match mouse.kind {
            MouseEventKind::ScrollUp => {
                notify_activity_throttled(app, last_activity_sent);
                *dirty = true;
                if action::dispatch(
                    Action::MouseScroll {
                        delta: -3,
                        column: mouse.column,
                        row: mouse.row,
                    },
                    app,
                    ui,
                ) {
                    return LoopStep::Quit;
                }
            }
            MouseEventKind::ScrollDown => {
                notify_activity_throttled(app, last_activity_sent);
                *dirty = true;
                if action::dispatch(
                    Action::MouseScroll {
                        delta: 3,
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
                let prev_hover = ui.hover.pos;
                let prev_picker_hover = ui.theme_picker_hover;
                if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                    if action::dispatch(act, app, ui) {
                        return LoopStep::Quit;
                    }
                    if ui.hover.pos != prev_hover || ui.theme_picker_hover != prev_picker_hover {
                        *dirty = true;
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                    if ui.divider_drag.is_dragging()
                        || ui.scrollbar_drag.is_dragging()
                        || ui.drag_selection.is_pending()
                        || ui.drag_selection.is_active()
                    {
                        notify_activity_throttled(app, last_activity_sent);
                        if action::dispatch(act, app, ui) {
                            return LoopStep::Quit;
                        }
                        if ui.divider_drag.is_dragging()
                            || ui.scrollbar_drag.is_dragging()
                            || ui.drag_selection.is_active()
                        {
                            *dirty = true;
                        }
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let was_dragging = ui.divider_drag.is_dragging()
                    || ui.scrollbar_drag.is_dragging()
                    || ui.drag_selection.is_active()
                    || ui.drag_selection.is_pending();
                if was_dragging {
                    if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                        notify_activity_throttled(app, last_activity_sent);
                        *dirty = true;
                        if action::dispatch(act, app, ui) {
                            return LoopStep::Quit;
                        }
                    }
                }
            }
            _ => {
                if let Some(act) = event::mouse_to_action(mouse, &ui.hitmap) {
                    notify_activity_throttled(app, last_activity_sent);
                    *dirty = true;
                    if action::dispatch(act, app, ui) {
                        return LoopStep::Quit;
                    }
                }
            }
        },
        CrosstermEvent::Paste(text) => {
            notify_activity_throttled(app, last_activity_sent);
            *dirty = true;
            if action::dispatch(Action::Paste(text), app, ui) {
                return LoopStep::Quit;
            }
        }
        CrosstermEvent::Resize(w, h) => {
            ui.term_width = w;
            ui.term_height = h;
            *dirty = true;
            *resized = true;
        }
        CrosstermEvent::FocusGained => {
            app.refresh_active_item();
        }
        CrosstermEvent::FocusLost => {}
    }
    LoopStep::Continue
}

/// Opens the cache at `cache_db` and starts a local sync engine on it with a full refresh
/// requested. This is the step that moves sync to another workspace: the engine it replaces
/// keeps the storage it was started with, so it must be shut down, not reused.
///
/// Must be called inside a Tokio runtime.
pub fn rebind_sync(
    config: AppConfig,
    client: NotionClient,
    cache_db: &std::path::Path,
    core_tx: mpsc::UnboundedSender<CoreEvent>,
) -> Result<(SyncController, Storage)> {
    let storage = Storage::open(cache_db)?;
    let ctrl = sync::spawn_sync_engine(config, client, storage.clone(), core_tx);
    ctrl.request(SyncCommand::RefreshAll);
    Ok((ctrl, storage))
}

/// How one binding of the sync supervisor to a workspace ended.
enum BindingEnd {
    Shutdown,
    /// The user switched to the workspace with this ID.
    Switch(String),
}

/// Waits for the next workspace switch; of several queued ones only the last matters.
/// Never resolves once the sender is gone.
async fn next_switch(switch_rx: &mut mpsc::UnboundedReceiver<String>) -> String {
    let Some(mut workspace_id) = switch_rx.recv().await else {
        return std::future::pending().await;
    };
    while let Ok(later) = switch_rx.try_recv() {
        workspace_id = later;
    }
    workspace_id
}

#[allow(clippy::too_many_arguments)]
fn spawn_sync_supervisor(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
    core_tx: mpsc::UnboundedSender<CoreEvent>,
    ui_tx: mpsc::UnboundedSender<UiMsg>,
    mut proxy_focus_rx: watch::Receiver<FocusTarget>,
    mut proxy_nudge_rx: mpsc::UnboundedReceiver<SyncCommand>,
    mut switch_rx: mpsc::UnboundedReceiver<String>,
) {
    tokio::spawn(async move {
        let mut ws_id = auth.active_workspace_id().await;
        if core_tx.is_closed() {
            return;
        }
        if config.auto_daemon {
            let _ = crate::daemon::ensure_daemon_started(&config).await;
        }
        if core_tx.is_closed() {
            return;
        }

        // The cache the TUI was started on. After a switch the new workspace's cache is opened.
        let mut launch_storage = Some(storage);
        loop {
            let end = run_sync_binding(
                &config,
                &client,
                launch_storage.take(),
                &ws_id,
                &core_tx,
                &ui_tx,
                &mut proxy_focus_rx,
                &mut proxy_nudge_rx,
                &mut switch_rx,
            )
            .await;
            match end {
                BindingEnd::Shutdown => return,
                BindingEnd::Switch(next) => ws_id = next,
            }
        }
    });
}

/// Runs sync for one workspace, through the daemon when one serves it and through a local
/// engine otherwise, until the TUI shuts down or switches workspace. `launch_storage` is the
/// cache opened at startup; `None` means this binding follows a switch.
#[allow(clippy::too_many_arguments)]
async fn run_sync_binding(
    config: &AppConfig,
    client: &NotionClient,
    launch_storage: Option<Storage>,
    ws_id: &str,
    core_tx: &mpsc::UnboundedSender<CoreEvent>,
    ui_tx: &mpsc::UnboundedSender<UiMsg>,
    proxy_focus_rx: &mut watch::Receiver<FocusTarget>,
    proxy_nudge_rx: &mut mpsc::UnboundedReceiver<SyncCommand>,
    switch_rx: &mut mpsc::UnboundedReceiver<String>,
) -> BindingEnd {
    let after_switch = launch_storage.is_none();
    let mut fell_back = false;
    if let Some(mut conn) = crate::daemon::try_connect_tui(config, Some(ws_id)).await {
        let _ = ui_tx.send(UiMsg::DaemonAttached {
            pid: conn.status.pid,
            sync_busy: conn.status.sync_busy,
        });
        if after_switch {
            conn.sync_ctrl.request(SyncCommand::RefreshAll);
        }
        let init_focus = proxy_focus_rx.borrow_and_update().clone();
        if init_focus != FocusTarget::default() {
            conn.sync_ctrl.set_focus(init_focus.clone());
            if let Some(page_id) = init_focus.page_id {
                conn.sync_ctrl.request(SyncCommand::RefreshPage { page_id });
            } else if let Some(database_id) = init_focus.database_id {
                conn.sync_ctrl
                    .request(SyncCommand::RefreshDatabase { database_id });
            }
        }
        loop {
            tokio::select! {
                ev = conn.events_rx.recv() => {
                    match ev {
                        Some(core_ev) => {
                            if core_tx.send(core_ev).is_err() {
                                return BindingEnd::Shutdown;
                            }
                        }
                        None => {
                            fell_back = true;
                            break;
                        }
                    }
                }
                cmd = proxy_nudge_rx.recv() => {
                    match cmd {
                        None | Some(SyncCommand::Shutdown) => return BindingEnd::Shutdown,
                        Some(cmd) => conn.sync_ctrl.request(cmd),
                    }
                }
                changed = proxy_focus_rx.changed() => {
                    if changed.is_err() {
                        return BindingEnd::Shutdown;
                    }
                    conn.sync_ctrl.set_focus(proxy_focus_rx.borrow_and_update().clone());
                }
                // Dropping the connection detaches from the daemon.
                next = next_switch(switch_rx) => return BindingEnd::Switch(next),
            }
        }
    }

    if core_tx.is_closed() {
        return BindingEnd::Shutdown;
    }

    let local_ctrl = match launch_storage {
        Some(storage) => {
            let ctrl =
                sync::spawn_sync_engine(config.clone(), client.clone(), storage, core_tx.clone());
            if fell_back {
                let _ = ui_tx.send(UiMsg::DaemonDetached);
            } else {
                let _ = ui_tx.send(UiMsg::StartLocalBootstrap);
            }
            Some(ctrl)
        }
        None => {
            let cache_db = crate::config::db_path(Some(ws_id));
            match rebind_sync(config.clone(), client.clone(), &cache_db, core_tx.clone()) {
                Ok((ctrl, _storage)) => {
                    if fell_back {
                        let _ = ui_tx.send(UiMsg::DaemonDetached);
                    }
                    Some(ctrl)
                }
                // Without the new cache there is nothing safe to sync into: syncing on the
                // previous storage would write this workspace's pages into the other one's file.
                Err(_) => None,
            }
        }
    };

    if let Some(local_ctrl) = &local_ctrl {
        let cur_focus = proxy_focus_rx.borrow_and_update().clone();
        if cur_focus != FocusTarget::default() {
            local_ctrl.set_focus(cur_focus.clone());
            if fell_back {
                if let Some(page_id) = cur_focus.page_id {
                    local_ctrl.request(SyncCommand::RefreshPage { page_id });
                } else if let Some(database_id) = cur_focus.database_id {
                    local_ctrl.request(SyncCommand::RefreshDatabase { database_id });
                }
            }
        }
    }

    let stop_engine = || {
        if let Some(ctrl) = &local_ctrl {
            ctrl.request(SyncCommand::Shutdown);
        }
    };
    loop {
        tokio::select! {
            cmd = proxy_nudge_rx.recv() => {
                match cmd {
                    None | Some(SyncCommand::Shutdown) => {
                        stop_engine();
                        return BindingEnd::Shutdown;
                    }
                    Some(cmd) => {
                        if let Some(ctrl) = &local_ctrl {
                            ctrl.request(cmd);
                        }
                    }
                }
            }
            changed = proxy_focus_rx.changed() => {
                if changed.is_err() {
                    stop_engine();
                    return BindingEnd::Shutdown;
                }
                let focus = proxy_focus_rx.borrow_and_update().clone();
                if let Some(ctrl) = &local_ctrl {
                    ctrl.set_focus(focus);
                }
            }
            next = next_switch(switch_rx) => {
                stop_engine();
                return BindingEnd::Switch(next);
            }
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
    let (mut guard, mut terminal, graphics_caps) = TerminalGuard::enter(config.image_protocol)?;
    install_panic_hook(guard.keyboard_enhanced);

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
    ui.kitty_keyboard_supported = guard.keyboard_enhanced;
    let mut app = AppState::new(
        config.clone(),
        auth.clone(),
        client.clone(),
        storage.clone(),
        sync_ctrl,
        ui_tx.clone(),
    );
    // The cache was opened by this ID; the profile-derived default can differ from it.
    app.workspace_id = auth.active_workspace_id().await;
    app.workspace_switch_tx = Some(switch_tx);
    app.load_cached_initial();
    app.snap_sidebar_selection(&mut ui);
    draw_frame(&mut terminal, &mut app, &mut ui, &mut guard)?;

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
    let mut term_backlog: VecDeque<CrosstermEvent> = VecDeque::new();

    loop {
        if loop_state.pending_cell_px_refresh {
            loop_state.pending_cell_px_refresh = false;
            #[cfg(windows)]
            {
                event_reader.pause();
                if img_preview::refresh_cell_pixel_size(&mut ui.graphics_caps) {
                    loop_state.dirty = true;
                }
                if ui.hover.capture_enabled {
                    guard.set_mouse_capture(true);
                }
                event_reader.resume();
            }
            #[cfg(not(windows))]
            {
                if img_preview::refresh_cell_pixel_size(&mut ui.graphics_caps) {
                    loop_state.dirty = true;
                }
            }
            if matches!(
                ui.overlays.last(),
                Some(ui::overlays::Overlay::ImagePreview(_))
            ) {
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
            guard.suspend_extensions();
            let result = run_with_suspended_tui(
                &mut terminal,
                &mut guard.chrome_guard,
                Some(&event_reader),
                || composer::external_edit(&initial_md),
            );
            guard.resume_extensions(ui.hover.capture_enabled);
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
            guard.set_mouse_capture(ui.hover.capture_enabled);
            loop_state.dirty = true;
        }
        if let Some(osc52) = ui.pending_osc52.take() {
            use std::io::Write;
            let mut stdout = io::stdout();
            let _ = stdout.write_all(osc52.as_bytes());
            let _ = stdout.flush();
        }

        if loop_state.dirty {
            let now = Instant::now();
            if force_immediate_draw || pacer.next_render_delay(now).is_none() {
                draw_frame(&mut terminal, &mut app, &mut ui, &mut guard)?;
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
            let toast_or_leader = earliest_deadline(
                ui.toasts.next_expiry(),
                ui.leader.map(|l| l.expiry(WHICH_KEY_TIMEOUT)),
            );
            let ui_deadline = if let Some(sp_at) = next_spinner_at {
                earliest_deadline(Some(sp_at), toast_or_leader)
            } else {
                next_ui_deadline(&app, &ui, now)
            };
            let render_deadline = if loop_state.dirty {
                pacer.next_render_deadline(now)
            } else {
                None
            };
            let wake_deadline = earliest_deadline(ui_deadline, render_deadline);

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
                    let before = ui.toasts.len();
                    ui.toasts.tick(tick_now);
                    if ui.toasts.len() != before {
                        loop_state.dirty = true;
                    }
                    if ui
                        .leader
                        .is_some_and(|l| l.is_expired(tick_now, WHICH_KEY_TIMEOUT))
                    {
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
                maybe_core = core_rx.recv() => {
                    match maybe_core {
                        Some(ev) => {
                            let before = LayoutSnapshot::capture(&app, &ui);
                            if app.handle_core_event(&mut ui, ev) {
                                loop_state.dirty = true;
                            }
                            if LayoutSnapshot::capture(&app, &ui) != before {
                                need_redraw_before_coalesce = true;
                            }
                        }
                        None => should_quit = true,
                    }
                }
                maybe_ui = ui_rx.recv() => {
                    if let Some(msg) = maybe_ui {
                        let before = LayoutSnapshot::capture(&app, &ui);
                        app.handle_ui_msg(&mut ui, msg);
                        loop_state.dirty = true;
                        if LayoutSnapshot::capture(&app, &ui) != before {
                            need_redraw_before_coalesce = true;
                        }
                    }
                }
                maybe_ev = term_ev_rx.recv() => {
                    match maybe_ev {
                        Some(ev) => {
                            let mut coalesced = Vec::with_capacity(1);
                            coalesce_pushed_event(&mut coalesced, ev);
                            let mut init_drained = 1usize;
                            while init_drained < BATCH_EVENT_CAP
                                && matches!(
                                    coalesced.last(),
                                    Some(CrosstermEvent::Mouse(MouseEvent {
                                        kind: MouseEventKind::Moved
                                            | MouseEventKind::Drag(MouseButton::Left),
                                        ..
                                    }))
                                )
                            {
                                match term_ev_rx.try_recv() {
                                    Ok(next_ev) => {
                                        init_drained += 1;
                                        let is_motion = matches!(
                                            next_ev,
                                            CrosstermEvent::Mouse(MouseEvent {
                                                kind: MouseEventKind::Moved
                                                    | MouseEventKind::Drag(MouseButton::Left),
                                                ..
                                            })
                                        );
                                        coalesce_pushed_event(&mut coalesced, next_ev);
                                        if !is_motion {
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
                            term_backlog.extend(coalesced);
                        }
                        None => should_quit = true,
                    }
                }
            }
        }
        if should_quit {
            break;
        }

        if let Some(ev) = term_backlog.pop_front() {
            let invalidates = event_invalidates_hitmap(&ev);
            let before = LayoutSnapshot::capture(&app, &ui);
            if matches!(
                process_terminal_event_with_burst(
                    ev,
                    &mut term_ev_rx,
                    &mut app,
                    &mut ui,
                    &mut loop_state
                )
                .await,
                LoopStep::Quit
            ) {
                should_quit = true;
            }
            if invalidates || LayoutSnapshot::capture(&app, &ui) != before {
                need_redraw_before_coalesce = true;
            }
        }
        if should_quit {
            break;
        }

        // Dual-bounded event draining (BATCH_EVENT_CAP = 4096, BATCH_TIME_CAP = 16ms) with
        // hover/drag coalescing, stopping immediately after clicks, wheel scrolls, resizes,
        // or any layout/overlay/view change so subsequent clicks hit-test a fresh hitmap.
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
            if term_backlog.is_empty() {
                let mut coalesced: Vec<CrosstermEvent> = Vec::new();
                while drained < BATCH_EVENT_CAP && batch_start.elapsed() < BATCH_TIME_CAP {
                    match term_ev_rx.try_recv() {
                        Ok(ev) => {
                            let is_paste_key = matches!(
                                ev,
                                CrosstermEvent::Key(ref k)
                                    if ui.accepts_text_input()
                                        && PasteBurstDetector::is_candidate_key(k)
                            );
                            let stops_pull = event_invalidates_hitmap(&ev) || is_paste_key;
                            coalesce_pushed_event(&mut coalesced, ev);
                            drained += 1;
                            progressed = true;
                            if stops_pull {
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
                term_backlog.extend(coalesced);
            }
            while let Some(ev) = term_backlog.pop_front() {
                if ui.editor_requested {
                    term_backlog.push_front(ev);
                    break;
                }
                let invalidates = event_invalidates_hitmap(&ev);
                let before = LayoutSnapshot::capture(&app, &ui);
                progressed = true;
                if matches!(
                    process_terminal_event_with_burst(
                        ev,
                        &mut term_ev_rx,
                        &mut app,
                        &mut ui,
                        &mut loop_state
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
                if batch_start.elapsed() >= BATCH_TIME_CAP {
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
    drop(guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    #[test]
    fn test_parse_pixel_key_extracts_base_and_crop() {
        assert_eq!(
            parse_pixel_key("hd:p1:0:92:100:Sixel#crop:2,10,80,25"),
            ("hd:p1:0:92:100:Sixel", Some((2, 10, 80, 25)))
        );
        assert_eq!(
            parse_pixel_key("hd:p1:0:92:100:Sixel"),
            ("hd:p1:0:92:100:Sixel", None)
        );
        assert_eq!(
            parse_pixel_key("hd:p1:0:92:100:Sixel#crop:bad"),
            ("hd:p1:0:92:100:Sixel#crop:bad", None)
        );
    }

    #[test]
    fn test_pixel_tracker_erase_switch_sixel_crop_resize_and_overlay_z_order() {
        let mut tracker = PixelLayerTracker::default();
        let img_a = ActivePixelGraphic {
            cache_key: "hd:p1:0:80:120:Sixel#crop:0,0,80,24".to_string(),
            rect: Rect::new(4, 2, 80, 24),
            protocol: TerminalImageProtocol::Sixel,
            cols: 80,
            rows: 24,
            payload_len: 4096,
        };
        tracker.commit(vec![img_a.clone()], (120, 36));

        // Same graphic & size -> skip erase and emit
        let noop = tracker.plan_transition(std::slice::from_ref(&img_a), (120, 36), false);
        assert!(!noop.erase_and_redraw);
        assert!(!noop.emit_desired);

        // Sixel crop-only scroll on exact same rect & dims -> emit without full-screen clear flicker
        let img_a_scrolled = ActivePixelGraphic {
            cache_key: "hd:p1:0:80:120:Sixel#crop:0,6,80,24".to_string(),
            ..img_a.clone()
        };
        let scroll_plan = tracker.plan_transition(&[img_a_scrolled], (120, 36), false);
        assert!(!scroll_plan.erase_and_redraw);
        assert!(scroll_plan.emit_desired);

        // When Sixel draw_h/rect shrinks at bottom of image, must erase old pixels!
        let img_a_shrunk = ActivePixelGraphic {
            cache_key: "hd:p1:0:80:120:Sixel#crop:0,20,80,24".to_string(),
            rect: Rect::new(4, 2, 80, 18),
            rows: 18,
            ..img_a.clone()
        };
        let shrink_plan = tracker.plan_transition(&[img_a_shrunk], (120, 36), false);
        assert!(shrink_plan.erase_and_redraw);
        assert_eq!(shrink_plan.erase_rects, vec![img_a.rect]);
        assert!(shrink_plan.emit_desired);

        // Closing modal / switching to HtmlPreview -> erase previous rect and redraw
        let close_plan = tracker.plan_transition(&[], (120, 36), false);
        assert!(close_plan.erase_and_redraw);
        assert!(!close_plan.delete_kitty);
        assert_eq!(close_plan.erase_rects, vec![img_a.rect]);
        assert!(!close_plan.emit_desired);

        // Terminal resize with same graphic forces erase + redraw + re-emit
        let resize_plan = tracker.plan_transition(&[img_a], (130, 36), false);
        assert!(resize_plan.erase_and_redraw);
        assert!(resize_plan.emit_desired);

        // Overlay z-order guard: ImagePreview allows hd: keys, HtmlPreview allows html: keys,
        // and no graphics bleed beneath non-graphic overlays (Help/Confirm/etc.).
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
        // Without AlwaysUpdate, identical buffers produce zero diff updates.
        assert_eq!(prev.diff_iter(&next).count(), 0);

        // Erase rect starts at x = 3 (middle of '글' at cols 2..4) and covers 4x2.
        mark_rects_always_update(&mut next, &[Rect::new(3, 0, 4, 2)]);

        let updated: Vec<(u16, u16)> = prev.diff_iter(&next).map(|(x, y, _)| (x, y)).collect();
        // Row 0: cols 3, 4, 5, 6 updated; unaffected cols 0..3 and 7..12 stay untouched.
        for x in 3..7 {
            assert!(updated.contains(&(x, 0)), "expected ({x}, 0) to repaint");
        }
        assert!(!updated.contains(&(0, 0)));
        assert!(!updated.contains(&(7, 0)));
        // Row 1: leading CJK glyph '글' at (2, 1) is forced to repaint alongside '테' (4, 1) and '스' (6, 1),
        // while CJK continuation cell (3, 1) is not emitted in the diff.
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

        // Empty queue returns immediately without blocking.
        let t0 = Instant::now();
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        assert!(t0.elapsed() < Duration::from_millis(5));

        // Async recv wakes immediately on single keystroke without waiting for any tick.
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

        // Subsequent try_recv does not poison future async recv wakers.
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

        // Dropping all senders reports clean EOF.
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn next_ui_deadline_returns_none_when_idle_and_earliest_when_active() {
        let (mut app, mut ui, _dir) = crate::ui::app::tests::test_app_and_ui();
        let now = Instant::now();

        // Completely idle: no spinner, no running task, no inline sync, no toasts -> None.
        assert_eq!(next_ui_deadline(&app, &ui, now), None);

        // Syncing active -> spinner deadline.
        app.syncing = true;
        assert_eq!(
            next_ui_deadline(&app, &ui, now),
            Some(now + SPINNER_TICK_INTERVAL)
        );
        app.syncing = false;

        // Poll retrying active -> spinner deadline.
        ui.poll_retrying = true;
        assert_eq!(
            next_ui_deadline(&app, &ui, now),
            Some(now + SPINNER_TICK_INTERVAL)
        );
        ui.poll_retrying = false;

        // Running background task -> spinner deadline.
        ui.tasks.begin("hydrate");
        assert_eq!(
            next_ui_deadline(&app, &ui, now),
            Some(now + SPINNER_TICK_INTERVAL)
        );
        ui.tasks.finish("hydrate", None);
        assert_eq!(next_ui_deadline(&app, &ui, now), None);

        // Inline editor sync in flight -> spinner deadline.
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

        // Toast active while otherwise idle -> exact toast expiry deadline.
        let toast_expiry = now + Duration::from_secs(4);
        ui.toasts.push(crate::ui::toast::Toast {
            message: "Saved".to_string(),
            kind: crate::ui::toast::ToastKind::Success,
            created: now,
            ttl: Duration::from_secs(4),
        });
        assert_eq!(next_ui_deadline(&app, &ui, now), Some(toast_expiry));

        // Both spinner (120ms) and toast (4s) active -> earliest deadline (spinner).
        app.syncing = true;
        assert_eq!(
            next_ui_deadline(&app, &ui, now),
            Some(now + SPINNER_TICK_INTERVAL)
        );

        // Toast expiring sooner than 120ms wins over spinner.
        let soon_expiry = now + Duration::from_millis(40);
        ui.toasts.push(crate::ui::toast::Toast {
            message: "Urgent".to_string(),
            kind: crate::ui::toast::ToastKind::Info,
            created: now,
            ttl: Duration::from_millis(40),
        });
        assert_eq!(next_ui_deadline(&app, &ui, now), Some(soon_expiry));

        // Leader popup expiry is wired into `next_ui_deadline` (0% idle CPU when cleared).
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

        // Setting the exact same page ID does not spuriously bump the epoch.
        app.set_active_page_id(Some("page-alpha".to_string()));
        assert_eq!(LayoutSnapshot::capture(&app, &ui), snap2);

        app.set_active_database_id(Some("db-beta".to_string()));
        let snap3 = LayoutSnapshot::capture(&app, &ui);
        assert_ne!(snap2, snap3);
        assert_eq!(snap3.active_item_epoch, snap2.active_item_epoch + 1);

        // Toggling zoom or opening a leader popup forces immediate hitmap refresh.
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
}
