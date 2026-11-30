//! Database filtering, sorting, view modes, and Kanban board column/card actions.

use serde_json::json;

use crate::ui::{
    app::{AppState, UiMsg, UiState},
    overlays::{
        notion_form::{NotionFormMode, NotionFormOverlay},
        Overlay,
    },
};

use super::super::Action;

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::OpenDbFilter => {
            let mut form = NotionFormOverlay::new(NotionFormMode::DatabaseFilter);
            form.title = ui.db_filter.clone();
            ui.overlays.push(Overlay::notion_form(form));
        }
        Action::ApplyDbFilter(q) => {
            ui.db_filter = q;
            ui.db_selected_row = 0;
            ui.db_board_col = 0;
            ui.db_board_row = 0;
            app.clamp_db_selection(ui);
        }
        Action::SetDbViewMode(mode) => {
            ui.db_view_mode = mode;
            app.clamp_db_selection(ui);
            ui.info(format!("Database view: {}", mode.label()));
        }
        Action::CycleDbSort => {
            ui.db_sort = ui.db_sort.next();
            app.clamp_db_selection(ui);
            ui.info(format!("Sort: {}", ui.db_sort.label()));
        }
        Action::BoardPrevColumn => {
            let count = app.build_board_columns(ui).len();
            if count > 0 {
                ui.db_board_col = ui.db_board_col.min(count - 1).saturating_sub(1);
                ui.db_board_row = 0;
            }
        }
        Action::BoardNextColumn => {
            let count = app.build_board_columns(ui).len();
            if count > 0 {
                ui.db_board_col = ui.db_board_col.min(count - 1);
                if ui.db_board_col + 1 < count {
                    ui.db_board_col += 1;
                    ui.db_board_row = 0;
                }
            }
        }
        Action::BoardMoveCardNextColumn => board_move_card_next_column(app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn board_move_card_next_column(app: &mut AppState, ui: &mut UiState) {
    let cols = app.build_board_columns(ui);
    if cols.len() < 2 {
        ui.info("Need at least 2 status columns to move card");
        return;
    }
    app.clamp_db_selection(ui);
    let cur_col_idx = ui.db_board_col;
    let Some(cur_col) = cols.get(cur_col_idx) else {
        return;
    };
    let Some(card) = cur_col.cards.get(ui.db_board_row).cloned() else {
        return;
    };
    let Some(next_col_idx) = (1..cols.len())
        .map(|step| (cur_col_idx + step) % cols.len())
        .find(|&idx| !cols[idx].is_synthetic)
    else {
        ui.info("No other valid status columns to move card into");
        return;
    };
    let target_col = &cols[next_col_idx];
    let prop_name = target_col.property_name.clone();
    let prop_type = target_col.property_type.clone();
    let target_status = target_col.label.clone();

    let prop_val = if prop_type == "status" {
        json!({ prop_name: { "status": { "name": target_status } } })
    } else {
        json!({ prop_name: { "select": { "name": target_status } } })
    };

    let prev_col = ui.db_board_col;
    let prev_row = ui.db_board_row;
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    let page_id = card.id.clone();
    let db_id = app.active_database_id.clone().unwrap_or_default();
    let dest_label = target_col.label.clone();
    ui.tasks.begin("move card");
    tokio::spawn(async move {
        match crate::cli::op_update_database_item(
            &client,
            &storage,
            &page_id,
            None,
            None,
            Some(prop_val),
        )
        .await
        {
            Ok(updated) => {
                let _ = ui_tx.send(UiMsg::BoardCardMoved {
                    database_id: db_id,
                    updated,
                    column_label: dest_label,
                });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::BoardCardMoveFailed {
                    database_id: db_id,
                    prev_col,
                    prev_row,
                    error: err.to_string(),
                });
            }
        }
    });
    ui.db_board_col = next_col_idx;
    ui.db_board_row = 0;
}
