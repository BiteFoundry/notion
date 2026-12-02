//! Hit-tested mouse click handlers while a modal overlay is active.

use ratatui::layout::{Position, Rect};

use crate::ui::{
    action::{dispatch, Action},
    app::{AppState, UiState},
    hitmap::{ButtonId, HitTarget},
    overlays::{Overlay, OverlayOutcome},
};

use super::super::{dismiss_top_overlay, handle_scrollbar_click};

pub(super) fn handle_overlay_click(
    target: HitTarget,
    col: u16,
    row: u16,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    match target {
        HitTarget::OverlayBackdrop => dismiss_top_overlay(app, ui),
        HitTarget::ThemePickerFilter => {
            if let Some(Overlay::ThemePicker(picker)) = ui.overlays.last_mut() {
                picker.filter_active = true;
            }
            false
        }
        HitTarget::ThemePickerRow(idx) => handle_theme_picker_row_click(idx, click_pos, app, ui),
        HitTarget::Scrollbar { id, geom } => {
            handle_scrollbar_click(id, geom, row, ui);
            false
        }
        HitTarget::OverlayBody => handle_overlay_body_click(col, row, click_pos, app, ui),
        HitTarget::OverlayItem { index } => {
            if let Some(top) = ui.overlays.last_mut() {
                top.select(index);
            }
            dispatch(Action::Activate, app, ui)
        }
        HitTarget::Button(ButtonId::ConfirmOk) => dispatch(Action::Input('Y'), app, ui),
        HitTarget::Button(ButtonId::ConfirmCancel) => dispatch(Action::CloseOverlay, app, ui),
        HitTarget::Button(ButtonId::HtmlToggleMode) => {
            if let Some(Overlay::HtmlPreview(ov)) = ui.overlays.last_mut() {
                ov.toggle_raw_mode();
            }
            false
        }
        HitTarget::Button(ButtonId::HtmlServeBrowser) => {
            if matches!(ui.overlays.last(), Some(Overlay::HtmlPreview(_))) {
                dispatch(Action::ServeActiveHtml, app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImagePrev) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::CursorLeft, app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImageNext) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::CursorRight, app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImageZoomOut) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::Input('-'), app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImageZoomIn) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::Input('+'), app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImageZoomReset) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::Input('0'), app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        HitTarget::Button(ButtonId::ImageProtocol) => {
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                dispatch(Action::Input('p'), app, ui)
            } else {
                dismiss_top_overlay(app, ui)
            }
        }
        _ => dismiss_top_overlay(app, ui),
    }
}

fn handle_theme_picker_row_click(
    idx: usize,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let kind = ui.mouse_clicks.record(click_pos);
    if let Some(Overlay::ThemePicker(picker)) = ui.overlays.last_mut() {
        if picker.selected == idx || kind.is_double() {
            let _ = picker.select_filtered(idx);
            let next_action = if let Some(entry) = picker.confirm() {
                Action::ApplyTheme {
                    id: entry.id.clone(),
                    label: entry.label.clone(),
                    tokens: Box::new(entry.tokens.clone()),
                }
            } else {
                let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                Action::RevertTheme(fallback)
            };
            ui.overlays.pop();
            ui.theme_picker_hover = None;
            return dispatch(next_action, app, ui);
        }
        if let Some(entry) = picker.select_filtered(idx) {
            let tokens = Box::new(entry.tokens.clone());
            return dispatch(Action::PreviewTheme(tokens), app, ui);
        }
    }
    false
}

fn handle_overlay_body_click(
    col: u16,
    row: u16,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let outcome = match ui.overlays.last_mut() {
        Some(Overlay::HtmlPreview(ov)) => ov.handle_click(col, row),
        _ => {
            start_overlay_body_drag(click_pos, ui);
            return false;
        }
    };
    match outcome {
        OverlayOutcome::Handled => false,
        OverlayOutcome::NotHandled => {
            start_overlay_body_drag(click_pos, ui);
            false
        }
        OverlayOutcome::Close => {
            close_top_overlay_body(ui);
            false
        }
        OverlayOutcome::Dispatch(next) => dispatch(next, app, ui),
        OverlayOutcome::CloseAndDispatch(next) => {
            close_top_overlay_body(ui);
            dispatch(next, app, ui)
        }
    }
}

fn start_overlay_body_drag(click_pos: Position, ui: &mut UiState) {
    if let Some(body_rect) = ui.hitmap.region_of(HitTarget::OverlayBody) {
        let inner = Rect::new(
            body_rect.x.saturating_add(1),
            body_rect.y.saturating_add(1),
            body_rect.width.saturating_sub(2),
            body_rect.height.saturating_sub(2),
        );
        if inner.width > 0 && inner.height > 0 {
            ui.drag_selection.on_down_at(inner, click_pos, 0);
        }
    }
}

fn close_top_overlay_body(ui: &mut UiState) {
    let popped = ui.overlays.pop();
    ui.active_pixel_graphic = None;
    ui.pending_pixel_graphics.clear();
    if matches!(
        popped,
        Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
    ) {
        ui.bump_preview_request_seq();
    }
}
