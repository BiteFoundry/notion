//! Asynchronous `UiMsg` dispatcher (thin router + domain handlers) and block hydration.

mod hydration;
mod page_edits;
mod workspace;

use crate::{sync::SyncCommand, ui::overlays::Overlay};

use super::state::{AppState, UiMsg, UiState};

impl AppState {
    /// Routes asynchronous background task messages (`UiMsg`) to domain handlers.
    pub fn handle_ui_msg(&mut self, ui: &mut UiState, msg: UiMsg) {
        match msg {
            UiMsg::StartLocalBootstrap => {
                self.sync_ctrl.request(SyncCommand::RefreshAll);
            }
            UiMsg::DaemonAttached { pid, sync_busy } => {
                self.syncing = sync_busy;
                if let Some(p) = pid {
                    ui.info(format!("Attached to sync daemon (pid {p})"));
                }
            }
            UiMsg::DaemonDetached => {
                ui.warning("Sync daemon detached; switched to local sync");
            }
            UiMsg::PageRefreshed {
                detail,
                seq,
                task_label,
            } => {
                self.handle_page_refreshed_msg(ui, detail, seq, task_label);
            }
            UiMsg::TodoToggleFailed {
                page_id,
                block_id,
                revert_checked,
                error,
            } => {
                self.handle_todo_toggle_failed_msg(ui, &page_id, &block_id, revert_checked, error);
            }
            UiMsg::PageEdited {
                page_id,
                generation,
                synced_markdown,
                detail,
            } => {
                self.handle_page_edited_msg(ui, page_id, generation, synced_markdown, detail);
            }
            UiMsg::PageEditFailed {
                page_id,
                generation: _,
                error,
                edited_markdown,
            } => {
                self.handle_page_edit_failed_msg(ui, page_id, error, edited_markdown);
            }
            UiMsg::MediaUrlRefreshed {
                page_id,
                block_id,
                url,
            } => {
                self.handle_media_url_refreshed_msg(ui, &page_id, &block_id, &url);
            }
            UiMsg::CreatePageFailed {
                draft_key,
                title,
                body,
                error,
            } => {
                ui.form_drafts.entry(draft_key).or_insert((title, body));
                ui.tasks.finish("create", Some(error.clone()));
                ui.error(format!("create: {error}"));
            }
            UiMsg::CommentSendFailed {
                page_id,
                text,
                error,
            } => {
                ui.tasks.finish("comment", Some(error.clone()));
                if self.active_page_id.as_ref() == Some(&page_id)
                    && ui.comment_reply_input.is_empty()
                {
                    ui.comment_reply_input = text;
                } else {
                    ui.comment_drafts
                        .entry(page_id)
                        .or_default()
                        .push_back(text);
                }
                ui.error(format!("comment: {error}"));
            }
            UiMsg::AppendFailed {
                page_id,
                text,
                error,
            } => {
                let key = (
                    page_id.clone(),
                    crate::ui::overlays::notion_form::NotionFormMode::QuickAppend,
                );
                ui.form_drafts.entry(key).or_insert((String::new(), text));
                self.handle_append_failed_msg(ui, &page_id, error);
            }
            UiMsg::PageCreated {
                page,
                preview_detail,
            } => {
                self.handle_page_created_msg(ui, page, preview_detail);
            }
            UiMsg::WorkspaceTreeRefreshed {
                workspace_id,
                pages,
                databases,
                task_label,
                toast,
            } => {
                self.handle_workspace_tree_refreshed_msg(
                    ui,
                    workspace_id,
                    pages,
                    databases,
                    task_label,
                    toast,
                );
            }
            UiMsg::PageArchived(id) => self.handle_page_archived_msg(ui, &id),
            UiMsg::CommentAdded { page_id, comment } => {
                ui.tasks.finish("comment", None);
                if let Some(ref mut detail) = self.active_page_detail {
                    if detail.page.id == page_id {
                        detail.comments.push(comment);
                        self.bump_blocks_gen();
                    }
                }
                ui.success("Comment posted");
            }
            UiMsg::BoardCardMoved {
                database_id,
                updated,
                column_label,
            } => {
                self.handle_board_card_moved_msg(ui, database_id, updated, column_label);
            }
            UiMsg::BoardCardMoveFailed {
                database_id,
                prev_col,
                prev_row,
                error,
            } => {
                self.handle_board_card_move_failed_msg(ui, &database_id, prev_col, prev_row, error);
            }
            UiMsg::PageMoved {
                page_id,
                page_title,
                target_label,
            } => {
                self.handle_page_moved_msg(ui, &page_id, &page_title, &target_label);
            }
            UiMsg::PageMoveFailed {
                page_id,
                prev_parent_type,
                prev_parent_id,
                error,
            } => {
                self.handle_page_move_failed_msg(
                    ui,
                    &page_id,
                    prev_parent_type,
                    prev_parent_id,
                    error,
                );
            }
            UiMsg::WorkspaceSwitched { name, workspace_id } => {
                self.handle_workspace_switched_msg(ui, name, workspace_id);
            }
            UiMsg::ImageRendered {
                cache_key,
                rendered,
            } => {
                self.image_cache.insert(cache_key, *rendered);
            }
            UiMsg::ImagePreviewFailed { seq, error } => {
                if seq == ui.preview_request_seq {
                    if let Some(Overlay::ImagePreview(ref mut ov)) = ui.overlays.last_mut() {
                        ov.error = Some(error);
                    }
                }
            }
            UiMsg::HtmlPreviewLoaded {
                seq,
                title,
                html,
                mime,
            } => {
                self.handle_html_preview_loaded_msg(ui, seq, title, html, mime);
            }
            UiMsg::HtmlServed { url } => {
                ui.tasks.finish("html-serve", None);
                match open::that(&url) {
                    Ok(()) => ui.success(format!("Served HTML at {url}")),
                    Err(err) => ui.warning(format!("Served HTML at {url} (browser failed: {err})")),
                }
            }
            UiMsg::TaskDone { label, toast } => {
                ui.tasks.finish(&label, None);
                ui.success(toast);
            }
            UiMsg::TaskFailed { label, error } => {
                ui.tasks.finish(&label, Some(error.clone()));
                ui.error(format!("{label}: {error}"));
            }
            UiMsg::BlockChildrenHydrated {
                page_id,
                block_id,
                children,
            } => {
                ui.hydrating_blocks.remove(&block_id);
                if ui.hydrating_blocks.is_empty() {
                    ui.tasks.finish("hydrate", None);
                }
                self.apply_hydrated_children(ui, &page_id, &block_id, children);
            }
            UiMsg::BlockChildrenHydrationFailed { block_id, error } => {
                ui.hydrating_blocks.remove(&block_id);
                ui.tasks.finish("hydrate", Some(error.clone()));
                ui.error(format!("Could not load toggle contents: {error}"));
            }
        }
    }
}
