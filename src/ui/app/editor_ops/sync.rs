//! Coalesced background diff-sync for block-live and external edits, edit recovery, and to-do toggles.

use crate::models::NotionBlock;

use super::super::{
    editor_state::InlinePageEditor,
    state::{AppState, CanvasView, Focus, NarrowPane, UiMsg, UiState},
    views::{all_blocks_have_server_ids, set_todo_in_tree},
};

impl AppState {
    /// Coalesced background diff-sync for Notion Native Block-Live edits. Safe to call even while
    /// a previous sync is in flight or when new blocks still have `__optimistic_live_*` IDs.
    pub fn sync_block_live_page(&mut self, ui: &mut UiState, page_id: &str) -> bool {
        let Some(detail) = self
            .active_page_detail
            .as_ref()
            .filter(|d| d.page.id == page_id)
        else {
            return false;
        };
        let edited_markdown = crate::page_edit::editor_markdown_for_detail(detail);
        let confirmed = ui.page_confirmed_blocks.get(page_id).cloned();

        // Skip redundant sync if markdown matches confirmed baseline exactly.
        if let Some(ref base_blocks) = confirmed {
            let base_md = if crate::parser::has_column_blocks(base_blocks) {
                crate::parser::blocks_to_editor_markdown(base_blocks)
            } else {
                crate::parser::blocks_to_markdown(base_blocks)
            };
            if base_md.trim() == edited_markdown.trim()
                && !ui.page_sync_in_flight.contains_key(page_id)
            {
                return false;
            }
        }

        let next_gen = ui
            .page_edit_generations
            .get(page_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        ui.page_edit_generations
            .insert(page_id.to_string(), next_gen);

        let known_blocks =
            confirmed.filter(|blocks| !blocks.is_empty() && all_blocks_have_server_ids(blocks));

        if ui.page_sync_in_flight.contains_key(page_id) {
            ui.pending_page_sync.insert(
                page_id.to_string(),
                (next_gen, edited_markdown, known_blocks.unwrap_or_default()),
            );
            return true;
        }

        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }

        ui.pending_page_sync.remove(page_id);
        self.spawn_page_diff_sync(
            ui,
            page_id.to_string(),
            next_gen,
            edited_markdown,
            known_blocks,
        );
        true
    }

    /// Submits an edited Markdown document (e.g. from external `$EDITOR`) with 0ms optimistic
    /// update + SQLite cache + fast diff-based background sync.
    pub fn submit_page_edit_markdown(&mut self, ui: &mut UiState, edited_markdown: String) -> bool {
        let Some(page_id) = self.active_page_id.clone() else {
            ui.warning("Open a page before saving edits");
            return false;
        };
        let current_md = self
            .active_page_detail
            .as_ref()
            .map(crate::page_edit::editor_markdown_for_detail)
            .unwrap_or_default();
        if edited_markdown.trim() == current_md.trim() {
            ui.info("No changes to save");
            return false;
        }
        let known_blocks = self.active_page_detail.as_ref().and_then(|d| {
            let valid = !d.blocks.is_empty()
                && d.blocks
                    .iter()
                    .all(|b| !b.id.trim().is_empty() && !b.id.starts_with("__optimistic_"));
            valid.then(|| d.blocks.clone())
        });
        if let Some(ref blocks) = known_blocks {
            if let Err(err) = crate::page_edit::PageEdit::plan(&page_id, blocks, &edited_markdown) {
                self.preserve_failed_page_edit(ui, &page_id, &edited_markdown, &err.to_string());
                return false;
            }
        }

        let next_gen = ui
            .page_edit_generations
            .get(&page_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        ui.page_edit_generations.insert(page_id.clone(), next_gen);

        self.apply_optimistic_local(&page_id, &edited_markdown);

        if ui.page_sync_in_flight.contains_key(&page_id) {
            ui.pending_page_sync.insert(
                page_id,
                (next_gen, edited_markdown, known_blocks.unwrap_or_default()),
            );
            return true;
        }

        ui.pending_page_sync.remove(&page_id);
        self.spawn_page_diff_sync(ui, page_id, next_gen, edited_markdown, known_blocks);
        true
    }

    pub(in crate::ui::app) fn preserve_failed_page_edit(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        edited_markdown: &str,
        error: &str,
    ) {
        let recovery_note = match crate::page_edit::save_edit_recovery(page_id, edited_markdown) {
            Ok(path) => format!(" (draft saved to {})", path.display()),
            Err(_) => String::new(),
        };
        if self.active_page_id.as_deref() == Some(page_id)
            && self.active_view == CanvasView::Page
            && ui.block_editor.is_none()
        {
            if let Some(detail) = self.active_page_detail.as_ref() {
                let current_gen = ui.page_edit_generations.get(page_id).copied().unwrap_or(0);
                let synced_gen = ui
                    .page_synced_generations
                    .get(page_id)
                    .copied()
                    .unwrap_or(current_gen);
                let initial_md = crate::page_edit::editor_markdown_for_detail(detail);
                let mut editor = InlinePageEditor::new(
                    page_id,
                    detail.page.display_title(),
                    &initial_md,
                    ui.canvas_scroll,
                    current_gen.saturating_add(1),
                    synced_gen,
                    false,
                    detail.blocks.clone(),
                    Some(detail.clone()),
                );
                editor.composer.load_text_cursor_start(edited_markdown);
                editor.last_sync_error = Some(error.to_string());
                ui.inline_editor = Some(editor);
                ui.focus = Focus::Canvas;
                ui.narrow_pane = NarrowPane::Canvas;
            }
        }
        ui.error(format!("Cannot save: {error}{recovery_note}"));
    }

    pub(in crate::ui::app) fn spawn_page_diff_sync(
        &self,
        ui: &mut UiState,
        page_id: String,
        generation: u64,
        edited_markdown: String,
        known_existing: Option<Vec<NotionBlock>>,
    ) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            ui.page_sync_in_flight.remove(&page_id);
            if let Some(ed) = ui.inline_editor.as_mut().filter(|e| e.page_id == page_id) {
                ed.sync_in_flight = false;
            }
            return;
        };
        let client = self.client.clone();
        let storage = self.storage.clone();
        let ui_tx = self.ui_tx.clone();
        ui.page_sync_in_flight
            .insert(page_id.clone(), edited_markdown.clone());
        ui.tasks.begin("edit");
        handle.spawn(async move {
            match crate::cli::op_diff_sync_page_markdown(
                &client,
                &storage,
                &page_id,
                &edited_markdown,
                known_existing,
            )
            .await
            {
                Ok(detail) => {
                    let _ = ui_tx.send(UiMsg::PageEdited {
                        page_id,
                        generation,
                        synced_markdown: edited_markdown,
                        detail: Box::new(detail),
                    });
                }
                Err(err) => {
                    let _ = ui_tx.send(UiMsg::PageEditFailed {
                        page_id,
                        generation,
                        error: err.to_string(),
                        edited_markdown,
                    });
                }
            }
        });
    }

    /// Drain edit completions, including saves queued behind an active write, before runtime exit.
    pub(crate) async fn finish_page_edits_on_exit(
        &mut self,
        ui: &mut UiState,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<UiMsg>,
        wait: std::time::Duration,
    ) -> anyhow::Result<()> {
        let mut drafts = ui.page_sync_in_flight.clone();
        for (page, (_, markdown, _)) in &ui.pending_page_sync {
            drafts.insert(page.clone(), markdown.clone());
        }
        if let Some(ed) = ui.inline_editor.as_ref().filter(|ed| ed.is_dirty()) {
            drafts.insert(ed.page_id.clone(), ed.composer.text().to_owned());
        }
        let deadline = tokio::time::Instant::now() + wait;
        while !ui.page_sync_in_flight.is_empty() {
            let Ok(Some(msg)) = tokio::time::timeout_at(deadline, rx.recv()).await else {
                break;
            };
            match &msg {
                UiMsg::PageEdited {
                    page_id,
                    synced_markdown,
                    ..
                } => {
                    if drafts.get(page_id) == Some(synced_markdown)
                        && !ui.pending_page_sync.contains_key(page_id)
                    {
                        drafts.remove(page_id);
                    }
                    self.handle_ui_msg(ui, msg);
                }
                UiMsg::PageEditFailed { page_id, .. } => {
                    ui.page_sync_in_flight.remove(page_id);
                }
                _ => {}
            }
        }
        if drafts.is_empty() {
            return Ok(());
        }
        let mut notes = Vec::new();
        for (page, markdown) in drafts {
            notes.push(
                match crate::page_edit::save_edit_recovery(&page, &markdown) {
                    Ok(path) => format!("draft saved to {}", path.display()),
                    Err(err) => format!("could not save recovery draft for {page}: {err}"),
                },
            );
        }
        anyhow::bail!("Page edits were not confirmed: {}", notes.join(", "))
    }

    pub fn toggle_todo_block(&mut self, block_id: &str, next_checked: bool, ui: &mut UiState) {
        // Optimistic local update for instant feedback
        if let Some(ref mut detail) = self.active_page_detail {
            set_todo_in_tree(&mut detail.blocks, block_id, next_checked);
            detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
            detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
            self.bump_blocks_gen();
        }
        let client = self.client.clone();
        let storage = self.storage.clone();
        let ui_tx = self.ui_tx.clone();
        let bid = block_id.to_string();
        let page_id = self.active_page_id.clone().unwrap_or_default();
        let ws_id = self.workspace_id.clone();
        let req_seq = ui.next_page_refresh_seq(&page_id);
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        ui.tasks.begin("todo");
        handle.spawn(async move {
            match client.set_todo_checked(&bid, &page_id, next_checked).await {
                Ok(updated_block) => {
                    let st = storage.clone();
                    let ws_apply = ws_id.clone();
                    let blk_apply = updated_block.clone();
                    let applied = tokio::task::spawn_blocking(move || {
                        let res = st.apply_updated_block(&ws_apply, &blk_apply)?;
                        let detail = match &res {
                            Some((pid, false)) => st.load_page_detail(&ws_apply, pid)?,
                            _ => None,
                        };
                        Ok::<_, anyhow::Error>((res, detail))
                    })
                    .await;

                    if let Ok(Ok((Some((_, false)), Some(detail)))) = applied {
                        let _ = ui_tx.send(UiMsg::PageRefreshed {
                            detail: Box::new(detail),
                            seq: req_seq,
                            task_label: "todo",
                        });
                        return;
                    }

                    // Server response alone could not restore the cached tree: invalidate only this
                    // page's detail marker and re-fetch directly while open.
                    let st_inv = storage.clone();
                    let ws_inv = ws_id.clone();
                    let pid_inv = page_id.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        st_inv.invalidate_page_detail(&ws_inv, &pid_inv)
                    })
                    .await;

                    if let Ok(detail) =
                        crate::sync::sync_page_detail_force(&client, &storage, &page_id).await
                    {
                        let _ = ui_tx.send(UiMsg::PageRefreshed {
                            detail: Box::new(detail),
                            seq: req_seq,
                            task_label: "todo",
                        });
                    } else {
                        let _ = ui_tx.send(UiMsg::TaskDone {
                            label: "todo".into(),
                            toast: "Updated to-do".into(),
                        });
                    }
                }
                Err(err) => {
                    let _ = ui_tx.send(UiMsg::TodoToggleFailed {
                        page_id,
                        block_id: bid,
                        revert_checked: !next_checked,
                        error: err.to_string(),
                    });
                }
            }
        });
    }
}
