//! Block tree flattening, recursive mutations, server-ID reconciliation, and optimistic previews.

use std::collections::HashSet;

use crate::models::{NotionBlock, NotionBlockKind, NotionPage, NotionPageDetail};

use super::super::{editor_state::InlineBlockEditor, state::VisibleBlock};

pub(in crate::ui::app) fn flatten_visible_blocks(
    blocks: &[NotionBlock],
    depth: usize,
    expanded_toggles: &HashSet<String>,
    out: &mut Vec<VisibleBlock>,
) {
    let mut num_idx = 0usize;
    for blk in blocks {
        if matches!(blk.kind, NotionBlockKind::NumberedListItem { .. }) {
            num_idx += 1;
        } else {
            num_idx = 0;
        }

        let is_toggle = matches!(
            blk.kind,
            NotionBlockKind::Toggle { .. }
                | NotionBlockKind::Heading1 {
                    is_toggleable: true,
                    ..
                }
                | NotionBlockKind::Heading2 {
                    is_toggleable: true,
                    ..
                }
                | NotionBlockKind::Heading3 {
                    is_toggleable: true,
                    ..
                }
        );
        let is_open = !is_toggle || expanded_toggles.contains(&blk.id);

        // Tables render their `table_row` children directly inside the table block
        let is_table = matches!(blk.kind, NotionBlockKind::Table { .. });

        // Layout wrappers render no lines of their own: listing them would add invisible cursor
        // stops, so only their children become visible blocks (keeping their indentation).
        if matches!(
            blk.kind,
            NotionBlockKind::ColumnList
                | NotionBlockKind::Column
                | NotionBlockKind::SyncedBlock { .. }
        ) {
            flatten_visible_blocks(&blk.children, depth + 1, expanded_toggles, out);
            continue;
        }

        out.push(VisibleBlock {
            block: blk.clone(),
            depth,
            is_toggle_open: is_toggle && expanded_toggles.contains(&blk.id),
            numbered_index: num_idx,
        });

        if !is_table && is_open && !blk.children.is_empty() {
            flatten_visible_blocks(&blk.children, depth + 1, expanded_toggles, out);
        }
    }
}

/// Sets the children of `target_id` when it still has none loaded. Returns whether it was found.
pub(in crate::ui::app) fn attach_children_in_tree(
    blocks: &mut [NotionBlock],
    target_id: &str,
    children: &[NotionBlock],
) -> bool {
    for blk in blocks {
        if blk.id == target_id {
            if blk.children.is_empty() {
                blk.children = children.to_vec();
                blk.has_children = !blk.children.is_empty();
            }
            return true;
        }
        if attach_children_in_tree(&mut blk.children, target_id, children) {
            return true;
        }
    }
    false
}

pub(in crate::ui::app) fn set_todo_in_tree(
    blocks: &mut [NotionBlock],
    target_id: &str,
    checked: bool,
) -> bool {
    for blk in blocks {
        if blk.id == target_id {
            if let NotionBlockKind::ToDo {
                checked: ref mut c, ..
            } = blk.kind
            {
                *c = checked;
                return true;
            }
        }
        if set_todo_in_tree(&mut blk.children, target_id, checked) {
            return true;
        }
    }
    false
}

pub(in crate::ui::app) fn all_blocks_have_server_ids(blocks: &[NotionBlock]) -> bool {
    blocks.iter().all(|b| {
        !b.id.trim().is_empty()
            && !b.id.starts_with("__optimistic_")
            && all_blocks_have_server_ids(&b.children)
    })
}

pub(in crate::ui::app) fn update_block_in_tree(
    blocks: &mut [NotionBlock],
    target_id: &str,
    new_type: &str,
    new_kind: &NotionBlockKind,
) -> bool {
    for blk in blocks {
        if blk.id == target_id {
            blk.block_type = new_type.to_string();
            blk.kind = new_kind.clone();
            return true;
        }
        if update_block_in_tree(&mut blk.children, target_id, new_type, new_kind) {
            return true;
        }
    }
    false
}

pub(in crate::ui::app) fn find_parent_block_id_in_tree(
    blocks: &[NotionBlock],
    target_id: &str,
) -> Option<String> {
    for blk in blocks {
        if blk.id == target_id {
            return blk.parent_block_id.clone();
        }
        if let Some(found) = find_parent_block_id_in_tree(&blk.children, target_id) {
            return Some(found);
        }
    }
    None
}

pub(in crate::ui::app) fn insert_sibling_after_in_tree(
    blocks: &mut Vec<NotionBlock>,
    after_id: &str,
    new_block: NotionBlock,
) -> bool {
    if let Some(pos) = blocks.iter().position(|b| b.id == after_id) {
        blocks.insert(pos + 1, new_block);
        return true;
    }
    for blk in blocks.iter_mut() {
        if insert_sibling_after_in_tree(&mut blk.children, after_id, new_block.clone()) {
            blk.has_children = true;
            return true;
        }
    }
    false
}

/// Replaces matching `__optimistic_*` block IDs in `local_blocks` with their newly confirmed
/// Notion server IDs from `server_blocks`, keeping `active_editor.block_id` synchronized.
pub(in crate::ui::app) fn reconcile_server_block_ids(
    local_blocks: &mut [NotionBlock],
    server_blocks: &[NotionBlock],
    mut active_editor: Option<&mut InlineBlockEditor>,
) {
    let mut used_server_ids: HashSet<String> = local_blocks
        .iter()
        .filter(|b| !b.id.starts_with("__optimistic_") && !b.id.is_empty())
        .map(|b| b.id.clone())
        .collect();
    for local in local_blocks.iter_mut() {
        if local.id.starts_with("__optimistic_") {
            let local_key = crate::parser::block_comparison_key(local);
            if let Some(srv) = server_blocks.iter().find(|s| {
                !s.id.is_empty()
                    && !used_server_ids.contains(&s.id)
                    && crate::parser::block_comparison_key(s) == local_key
            }) {
                let old_id = local.id.clone();
                local.id = srv.id.clone();
                used_server_ids.insert(srv.id.clone());
                if let Some(ref mut bed) = active_editor {
                    if bed.block_id == old_id {
                        bed.block_id = srv.id.clone();
                    }
                }
            }
        }
        if !local.children.is_empty() {
            if let Some(srv) = server_blocks.iter().find(|s| s.id == local.id) {
                reconcile_server_block_ids(
                    &mut local.children,
                    &srv.children,
                    active_editor.as_deref_mut(),
                );
            }
        }
    }
}

pub(in crate::ui::app) fn update_block_media_url_in_tree(
    blocks: &mut [NotionBlock],
    target_id: &str,
    url: &str,
) -> bool {
    for blk in blocks {
        if blk.id == target_id {
            match &mut blk.kind {
                NotionBlockKind::Image { url: ref mut u, .. }
                | NotionBlockKind::Video { url: ref mut u, .. }
                | NotionBlockKind::Audio { url: ref mut u, .. }
                | NotionBlockKind::File { url: ref mut u, .. }
                | NotionBlockKind::Pdf { url: ref mut u, .. } => {
                    *u = url.to_string();
                    return true;
                }
                _ => {}
            }
        }
        if update_block_media_url_in_tree(&mut blk.children, target_id, url) {
            return true;
        }
    }
    false
}

fn parse_optimistic_block_payload(
    val: &serde_json::Value,
    page_id: &str,
    parent_block_id: Option<&str>,
    prefix: &str,
    counter: &mut usize,
) -> NotionBlock {
    let mut blk = crate::parser::parse_notion_block(val, page_id, parent_block_id);
    if blk.id.trim().is_empty() {
        blk.id = format!("__optimistic_{prefix}_{page_id}_{}", *counter);
        *counter += 1;
    }
    if blk.children.is_empty() {
        if let Some(nested) = val
            .get(&blk.block_type)
            .and_then(|inner| inner.get("children"))
            .and_then(serde_json::Value::as_array)
        {
            let parent_id = blk.id.clone();
            blk.children = nested
                .iter()
                .map(|child| {
                    parse_optimistic_block_payload(
                        child,
                        page_id,
                        Some(&parent_id),
                        prefix,
                        counter,
                    )
                })
                .collect();
        }
    } else {
        for child in &mut blk.children {
            if child.id.trim().is_empty() {
                child.id = format!("__optimistic_{prefix}_{page_id}_{}", *counter);
                *counter += 1;
            }
        }
    }
    if !blk.children.is_empty() {
        blk.has_children = true;
    }
    blk
}

/// Parses quick-append slash or Markdown input into local optimistic `NotionBlock`s with
/// `__optimistic_append_*` IDs (for in-memory display only; never written to SQLite).
pub fn build_optimistic_append_blocks(page_id: &str, markdown_or_slash: &str) -> Vec<NotionBlock> {
    let payloads = crate::parser::parse_slash_command_blocks(markdown_or_slash);
    let mut counter = 0usize;
    payloads
        .iter()
        .map(|val| parse_optimistic_block_payload(val, page_id, None, "append", &mut counter))
        .collect()
}

/// Builds an immediate local `NotionPageDetail` preview for a newly created page from the
/// user's Markdown body so the canvas renders right away while background sync hydrates real IDs.
pub fn build_created_page_preview(mut page: NotionPage, markdown_body: &str) -> NotionPageDetail {
    let page_id = page.id.clone();
    let blocks = if markdown_body.trim().is_empty() {
        Vec::new()
    } else {
        let payloads = crate::parser::markdown_to_notion_blocks(markdown_body);
        let mut counter = 0usize;
        payloads
            .iter()
            .map(|val| parse_optimistic_block_payload(val, &page_id, None, "create", &mut counter))
            .collect()
    };
    page.plain_text = crate::parser::blocks_to_plain_text(&blocks);
    let markdown = crate::parser::blocks_to_markdown(&blocks);
    let media = crate::parser::collect_media_refs(&blocks);
    NotionPageDetail {
        page,
        blocks,
        comments: Vec::new(),
        comments_error: None,
        markdown,
        media,
    }
}
