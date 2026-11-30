//! Generic path input overlay backed by `bitefoundry_tui_chrome::modals::path_input`.

use bitefoundry_tui_chrome::modals::path_input::{
    expand_path_with_home, render_path_input_modal, PathInputState as ChromePathInputState,
};
use ratatui::{layout::Rect, Frame};

use crate::ui::{
    action::Action,
    app::UiState,
    hitmap::{HitMap, HitTarget},
    overlays::OverlayOutcome,
};

#[derive(Debug, Clone)]
pub struct PathInputState {
    pub inner: ChromePathInputState,
}

impl Default for PathInputState {
    fn default() -> Self {
        Self::new()
    }
}

impl PathInputState {
    pub fn new() -> Self {
        Self {
            inner: ChromePathInputState::new("File Path · Enter Open · Esc Cancel")
                .with_caption_field(false)
                .with_require_existing_file(false),
        }
    }

    pub fn handle(&mut self, action: &Action) -> OverlayOutcome {
        match action {
            Action::CloseOverlay => OverlayOutcome::Close,
            Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
            Action::Backspace => {
                self.inner.path.pop();
                self.inner.error = None;
                OverlayOutcome::Handled
            }
            Action::Input(ch) => {
                self.inner.path.push(*ch);
                self.inner.error = None;
                OverlayOutcome::Handled
            }
            Action::Paste(text) => {
                self.inner.handle_paste(text);
                OverlayOutcome::Handled
            }
            Action::Activate | Action::OverlaySubmit => {
                let p = self.inner.path.trim();
                if p.is_empty() {
                    OverlayOutcome::Close
                } else {
                    OverlayOutcome::CloseAndDispatch(Action::AttachFormFile(expand_path_with_home(
                        p,
                    )))
                }
            }
            _ => OverlayOutcome::Handled,
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect, ui: &UiState, hitmap: &mut HitMap) {
        let rect = render_path_input_modal(frame.buffer_mut(), area, &self.inner, &ui.theme.styles);
        if !rect.is_empty() {
            hitmap.add(rect, HitTarget::OverlayBody);
        }
    }
}
