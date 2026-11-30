//! Inline page editor, block-live editor, page/database mutation, and Kanban actions.

mod block_live;
mod database;
mod inline;
mod mode;
mod mutations;

use crate::ui::app::{AppState, UiState};

use super::Action;

pub(super) use block_live::handle_block_editor_action;
pub(super) use database::board_move_card_to_column;
pub(super) use inline::handle_inline_editor_action;

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    let action = match mode::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    let action = match mutations::try_dispatch(action, app, ui) {
        Ok(quit) => return Ok(quit),
        Err(action) => action,
    };
    database::try_dispatch(action, app, ui)
}
