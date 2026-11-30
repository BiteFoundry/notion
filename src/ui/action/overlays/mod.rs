//! Overlay openers, HTML/image preview, media fetching, clipboard, and link actions.

mod clipboard;
mod openers;
mod preview;

use crate::ui::app::{AppState, UiState};

use super::Action;

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    let action = match openers::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    let action = match preview::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    clipboard::try_dispatch(action, app, ui)
}
