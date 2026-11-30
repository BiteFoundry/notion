//! On-demand block subtree hydration for deeply nested toggles.

use crate::models::NotionBlock;

use super::super::{
    state::{AppState, UiMsg, UiState},
    views::attach_children_in_tree,
};

impl AppState {
    /// Fetches, on demand, the children of a block that the recursive page fetch stopped short of
    /// (`has_children` with nothing loaded, e.g. a toggle nested past the tree depth cap), so
    /// expanding it shows its content instead of blank space.
    pub fn hydrate_block_children(&mut self, block_id: &str, ui: &mut UiState) {
        let Some(page_id) = self.active_page_detail.as_ref().map(|d| d.page.id.clone()) else {
            return;
        };
        if block_id.trim().is_empty() || block_id.starts_with("__optimistic_") {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if !ui.hydrating_blocks.insert(block_id.to_string()) {
            return;
        }
        let client = self.client.clone();
        let ui_tx = self.ui_tx.clone();
        let bid = block_id.to_string();
        ui.tasks.begin("hydrate");
        handle.spawn(async move {
            let fetched = async {
                let mut children = client
                    .list_block_children(&bid, &page_id, Some(&bid))
                    .await?;
                client
                    .hydrate_block_subtrees(&mut children, &page_id)
                    .await?;
                Ok::<_, anyhow::Error>(children)
            }
            .await;
            let _ = ui_tx.send(match fetched {
                Ok(children) => UiMsg::BlockChildrenHydrated {
                    page_id,
                    block_id: bid,
                    children,
                },
                Err(err) => UiMsg::BlockChildrenHydrationFailed {
                    block_id: bid,
                    error: err.to_string(),
                },
            });
        });
    }

    /// Attaches lazily fetched children to the open page. The confirmed sync baseline gets the
    /// same children so a later diff-sync sees them as existing content rather than new blocks.
    /// Skipped while the full-page Markdown editor is open: its draft was rendered without them.
    pub fn apply_hydrated_children(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        block_id: &str,
        children: Vec<NotionBlock>,
    ) -> bool {
        if ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.page_id == page_id)
        {
            return false;
        }
        let Some(detail) = self
            .active_page_detail
            .as_mut()
            .filter(|d| d.page.id == page_id)
        else {
            return false;
        };
        if !attach_children_in_tree(&mut detail.blocks, block_id, &children) {
            return false;
        }
        if let Some(confirmed) = ui.page_confirmed_blocks.get_mut(page_id) {
            attach_children_in_tree(confirmed, block_id, &children);
        }
        detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
        detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
        detail.media = crate::parser::collect_media_refs(&detail.blocks);
        self.bump_blocks_gen();
        self.clamp_canvas_selection(ui);
        true
    }
}
