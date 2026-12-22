//! Editor mode lifecycle, modal openers, and external `$EDITOR` handoff.

use crate::ui::{
    app::{is_block_inline_editable, AppState, BlockCursorInit, CanvasView, UiState},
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
        Action::OpenQuickAppend => {
            if app.active_view != CanvasView::Page || app.active_page_id.is_none() {
                ui.warning("Open a page before appending blocks");
                return Ok(false);
            }
            let mut form = NotionFormOverlay::new(NotionFormMode::QuickAppend);
            form.draft_parent = app.active_page_id.clone();
            if let Some((_, body)) = form.draft_key().and_then(|key| ui.form_drafts.remove(&key)) {
                form.body = body;
            }
            ui.overlays.push(Overlay::notion_form(form));
        }
        Action::OpenPageEditor => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            if ui.inline_editor.is_some() {
                let _ = app.close_inline_editor_and_flush(ui);
            } else if !app.open_inline_editor(ui) {
                ui.warning("Open a page to edit");
            }
        }
        Action::OpenBlockEditor => open_block_editor(app, ui),
        Action::ToggleEditorMode => toggle_editor_mode(app, ui),
        Action::FinishInlineEdit => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            } else {
                let _ = app.close_inline_editor_and_flush(ui);
            }
        }
        Action::CancelInlineEdit => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            } else {
                app.handle_inline_editor_escape(ui);
            }
        }
        Action::SaveInlineEdit => save_inline_edit(app, ui),
        Action::OpenNewPageModal => {
            let mode =
                if app.active_view == CanvasView::Database && app.active_database_id.is_some() {
                    NotionFormMode::NewDatabaseItem
                } else {
                    NotionFormMode::NewChildPage
                };
            let mut form = NotionFormOverlay::new(mode);
            // Same parent `submit_create_page` writes to.
            form.draft_parent = if mode == NotionFormMode::NewDatabaseItem {
                app.active_database_id.clone()
            } else {
                app.active_page_id
                    .clone()
                    .or_else(|| app.pages.first().map(|p| p.id.clone()))
            };
            if let Some((title, body)) = form.draft_key().and_then(|k| ui.form_drafts.remove(&k)) {
                form.title = title;
                form.body = body;
            }
            ui.overlays.push(Overlay::notion_form(form));
        }
        Action::RequestExternalEditor => request_external_editor(app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn open_block_editor(app: &mut AppState, ui: &mut UiState) {
    if app.active_view != CanvasView::Page || app.active_page_detail.is_none() {
        ui.warning("Open a page to edit");
        return;
    }
    if !app.open_block_editor(ui, ui.selected_block, BlockCursorInit::End) {
        let visible = app.visible_blocks(ui);
        if let Some(first_editable) = visible
            .iter()
            .position(|vb| is_block_inline_editable(&vb.block.kind))
        {
            app.open_block_editor(ui, first_editable, BlockCursorInit::End);
        } else if !app.open_inline_editor(ui) {
            ui.warning("Open a page to edit");
        }
    }
}

fn toggle_editor_mode(app: &mut AppState, ui: &mut UiState) {
    if ui.block_editor.is_some() {
        let selected_idx = ui.selected_block;
        let visible_len = app.visible_blocks(ui).len();
        let target_snippet = ui
            .block_editor
            .as_ref()
            .map(|b| b.composer.text().to_string())
            .unwrap_or_default();
        app.commit_and_sync_block_editor(ui, true);
        if app.open_inline_editor(ui) {
            app.position_inline_editor_near_block(ui, selected_idx, visible_len, &target_snippet);
        } else {
            ui.warning("Open a page to edit");
        }
    } else if ui.inline_editor.is_some() {
        if app.close_inline_editor_and_flush(ui)
            && !app.open_block_editor(ui, ui.selected_block, BlockCursorInit::End)
        {
            let visible = app.visible_blocks(ui);
            if let Some(first_editable) = visible
                .iter()
                .position(|vb| is_block_inline_editable(&vb.block.kind))
            {
                app.open_block_editor(ui, first_editable, BlockCursorInit::End);
            }
        }
    } else if app.active_view == CanvasView::Page && app.active_page_detail.is_some() {
        let selected_idx = ui.selected_block;
        let visible = app.visible_blocks(ui);
        let visible_len = visible.len();
        let target_snippet = visible
            .get(selected_idx)
            .map(|vb| crate::ui::app::block_editable_text(&vb.block.kind))
            .unwrap_or_default();
        if app.open_inline_editor(ui) {
            if selected_idx > 0 {
                app.position_inline_editor_near_block(
                    ui,
                    selected_idx,
                    visible_len,
                    &target_snippet,
                );
            }
        } else {
            ui.warning("Open a page to edit");
        }
    } else {
        ui.warning("Open a page to edit");
    }
}

fn save_inline_edit(app: &mut AppState, ui: &mut UiState) {
    if let Some(pid) = ui.block_editor.as_ref().map(|b| b.page_id.clone()) {
        let dispatched = app.commit_and_sync_block_editor(ui, false);
        if !dispatched && !ui.page_sync_in_flight.contains_key(&pid) {
            ui.info("No changes to save");
        }
    } else {
        if let Some(ed) = ui.inline_editor.as_mut() {
            ed.confirm_discard = false;
        }
        if ui.inline_editor.is_some() {
            let dispatched = app.flush_inline_editor_sync(ui, true);
            if !dispatched
                && !ui
                    .inline_editor
                    .as_ref()
                    .is_some_and(|ed| ed.sync_in_flight || ed.confirm_overwrite)
            {
                ui.info("No changes to save");
            }
        }
    }
}

fn request_external_editor(app: &mut AppState, ui: &mut UiState) {
    if app.active_view != CanvasView::Page || app.active_page_id.is_none() {
        ui.warning("Open a page to edit in $EDITOR");
        return;
    }
    if ui.block_editor.is_some() {
        app.commit_and_sync_block_editor(ui, true);
    }
    ui.editor_requested = true;
}
