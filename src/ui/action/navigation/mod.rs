//! Navigation, focus, comments, sidebar, workspace, and settings action handlers.

mod blocks;
mod focus;
mod scroll;
mod workspace;

use crate::ui::app::{AppState, UiState};

use super::Action;

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    let action = match focus::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    let action = match scroll::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    let action = match blocks::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    workspace::try_dispatch(action, app, ui)
}
