use crate::models::{NotionBlock, NotionBlockKind, NotionPageDetail};

use super::{
    anchors::{block_comparison_key, partition_blocks_around_anchors},
    block_parse::parse_notion_block,
    from_markdown::{leading_indent_level, markdown_to_notion_blocks},
    media::{blocks_to_plain_text, collect_media_refs},
    to_markdown::blocks_to_markdown,
};

/// Immediately parses `edited_markdown` into typed `NotionBlock`s (preserving existing
/// hosted media, `ChildPage`, `ChildDatabase`, and structural anchor blocks at their exact
/// positions as well as real Notion IDs of matched blocks) and updates `detail.markdown`,
/// `detail.blocks`, `detail.page.plain_text`, and `detail.media` in < 1 ms without waiting
/// for any Notion API HTTP roundtrip.
pub fn apply_optimistic_markdown_to_detail(detail: &mut NotionPageDetail, edited_markdown: &str) {
    let normalized = edited_markdown.replace("\r\n", "\n").replace('\r', "\n");
    let page_id = detail.page.id.clone();

    // Children render as indented lines under their parent (`blocks_to_markdown`), so the edited
    // Markdown is parsed back into a tree: re-parsing it flat would turn every child of a toggle,
    // toggleable heading or list item into a duplicate top-level block.
    let new_parsed = parse_markdown_block_tree(&normalized, &page_id);
    let mut opt_counter = 0usize;
    let final_blocks =
        merge_optimistic_blocks(&detail.blocks, new_parsed, &page_id, &mut opt_counter);

    detail.page.plain_text = blocks_to_plain_text(&final_blocks);
    detail.media = collect_media_refs(&final_blocks);
    detail.blocks = final_blocks;
    detail.markdown = normalized;
}

/// Last line index of the Markdown block starting at `lines[start]`: a fenced code block or a
/// multi-line `$$` equation spans to its closing line (whose indentation can differ from the
/// opening line), everything else is a single line.
fn markdown_block_span_end(lines: &[&str], start: usize) -> usize {
    let t = lines[start].trim();
    if t.starts_with("```") {
        return (start + 1..lines.len())
            .find(|&j| lines[j].trim().starts_with("```"))
            .unwrap_or(lines.len().saturating_sub(1));
    }
    if let Some(after_open) = t.strip_prefix("$$") {
        let single_line = after_open
            .strip_suffix("$$")
            .is_some_and(|expr| !expr.trim().is_empty());
        if !single_line {
            if let Some(end) = (start + 1..lines.len()).find(|&j| lines[j].trim().ends_with("$$")) {
                return end;
            }
        }
    }
    start
}

/// Removes one nesting level (two spaces or a tab) of leading indentation.
fn dedent_markdown_line(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix('\t') {
        rest
    } else if let Some(rest) = line.strip_prefix("  ") {
        rest
    } else {
        line.strip_prefix(' ').unwrap_or(line)
    }
}

/// Whether Notion allows (and `blocks_to_markdown` renders) nested children under this block.
fn markdown_block_can_nest(blk: &NotionBlock) -> bool {
    matches!(
        blk.kind,
        NotionBlockKind::Paragraph { .. }
            | NotionBlockKind::Heading1 { .. }
            | NotionBlockKind::Heading2 { .. }
            | NotionBlockKind::Heading3 { .. }
            | NotionBlockKind::BulletedListItem { .. }
            | NotionBlockKind::NumberedListItem { .. }
            | NotionBlockKind::ToDo { .. }
            | NotionBlockKind::Toggle { .. }
            | NotionBlockKind::Callout { .. }
            | NotionBlockKind::Quote { .. }
    )
}

fn set_heading_toggleable(blk: &mut NotionBlock) {
    if let NotionBlockKind::Heading1 { is_toggleable, .. }
    | NotionBlockKind::Heading2 { is_toggleable, .. }
    | NotionBlockKind::Heading3 { is_toggleable, .. } = &mut blk.kind
    {
        *is_toggleable = true;
    }
}

fn is_toggleable_heading(blk: &NotionBlock) -> bool {
    matches!(
        blk.kind,
        NotionBlockKind::Heading1 {
            is_toggleable: true,
            ..
        } | NotionBlockKind::Heading2 {
            is_toggleable: true,
            ..
        } | NotionBlockKind::Heading3 {
            is_toggleable: true,
            ..
        }
    )
}

/// Parses editor Markdown into a typed block tree. Lines indented one level deeper than the
/// block above them (as `blocks_to_markdown` renders children) become that block's children;
/// only blocks that cannot hold children get them as following siblings instead.
pub(super) fn parse_markdown_block_tree(markdown: &str, page_id: &str) -> Vec<NotionBlock> {
    fn flush(top_run: &mut Vec<&str>, page_id: &str, out: &mut Vec<NotionBlock>) {
        if top_run.iter().any(|l| !l.trim().is_empty()) {
            out.extend(
                markdown_to_notion_blocks(&top_run.join("\n"))
                    .iter()
                    .map(|val| parse_notion_block(val, page_id, None)),
            );
        }
        top_run.clear();
    }

    let lines: Vec<&str> = markdown.lines().collect();
    let mut out: Vec<NotionBlock> = Vec::new();
    let mut top_run: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() || leading_indent_level(line) == 0 {
            let end = if line.trim().is_empty() {
                i
            } else {
                markdown_block_span_end(&lines, i)
            };
            top_run.extend_from_slice(&lines[i..=end]);
            i = end + 1;
            continue;
        }

        // An indented run (blank lines inside it included) holds the children of the block above.
        let mut child_lines: Vec<&str> = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty() {
                let continues = lines[i + 1..]
                    .iter()
                    .find(|n| !n.trim().is_empty())
                    .is_some_and(|n| leading_indent_level(n) > 0);
                if !continues {
                    break;
                }
                child_lines.push("");
                i += 1;
                continue;
            }
            if leading_indent_level(l) == 0 {
                break;
            }
            let end = markdown_block_span_end(&lines, i);
            child_lines.extend(lines[i..=end].iter().map(|l| dedent_markdown_line(l)));
            i = end + 1;
        }

        flush(&mut top_run, page_id, &mut out);
        let children = parse_markdown_block_tree(&child_lines.join("\n"), page_id);
        match out.last_mut() {
            Some(parent) if markdown_block_can_nest(parent) && !children.is_empty() => {
                // Only toggleable headings carry children in Notion.
                set_heading_toggleable(parent);
                parent.has_children = true;
                parent.children.extend(children);
            }
            _ => out.extend(children),
        }
    }
    flush(&mut top_run, page_id, &mut out);
    out
}

/// Carries a matched existing block's identity onto its freshly parsed counterpart: the real
/// Notion ID, its children (merged recursively so unchanged children keep their IDs and are never
/// duplicated), unloaded-children state, and the toggle affordance of a toggleable heading
/// (Markdown cannot express it).
fn adopt_existing_block(
    old: &NotionBlock,
    new: &mut NotionBlock,
    page_id: &str,
    opt_counter: &mut usize,
) {
    if !old.id.is_empty() {
        new.id = old.id.clone();
    }
    if new.parent_block_id.is_none() {
        new.parent_block_id = old.parent_block_id.clone();
    }
    if is_toggleable_heading(old) && old.block_type == new.block_type {
        set_heading_toggleable(new);
    }
    let unloaded_children = old.has_children && old.children.is_empty();
    let new_children = std::mem::take(&mut new.children);
    new.children = if old.children.is_empty() {
        new_children
    } else if same_rendered_markdown(&old.children, &new_children) {
        // Unchanged subtree: keep it exactly, including block types Markdown cannot express.
        old.children.clone()
    } else {
        merge_optimistic_blocks(&old.children, new_children, page_id, opt_counter)
    };
    new.has_children = unloaded_children || !new.children.is_empty();
}

/// Whether two block lists render to the same Markdown (ignoring blank lines and trailing spaces).
fn same_rendered_markdown(a: &[NotionBlock], b: &[NotionBlock]) -> bool {
    let rendered = |blocks: &[NotionBlock]| -> Vec<String> {
        blocks_to_markdown(blocks)
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    };
    rendered(a) == rendered(b)
}

/// Gives every block still lacking a Notion ID an `__optimistic_*` placeholder ID and links
/// parsed children to their (possibly placeholder) parent.
fn assign_optimistic_ids(
    blocks: &mut [NotionBlock],
    parent_id: Option<&str>,
    page_id: &str,
    opt_counter: &mut usize,
) {
    for blk in blocks {
        if blk.id.trim().is_empty() {
            blk.id = format!("__optimistic_{}_{}", page_id, opt_counter);
            *opt_counter += 1;
        }
        if blk.parent_block_id.is_none() {
            blk.parent_block_id = parent_id.map(str::to_string);
        }
        let id = blk.id.clone();
        assign_optimistic_ids(&mut blk.children, Some(&id), page_id, opt_counter);
    }
}

/// Aligns freshly parsed blocks with one sibling list of existing blocks: preserved anchors stay
/// in place, matched prefix/suffix blocks (and same-type blocks edited in place) keep their IDs
/// and children, and everything else gets an optimistic placeholder ID.
fn merge_optimistic_blocks(
    old: &[NotionBlock],
    new_parsed: Vec<NotionBlock>,
    page_id: &str,
    opt_counter: &mut usize,
) -> Vec<NotionBlock> {
    let (old_segments, anchors, new_ranges) = partition_blocks_around_anchors(old, &new_parsed);

    let mut final_blocks: Vec<NotionBlock> = Vec::with_capacity(new_parsed.len() + anchors.len());

    for (seg_idx, (old_editable, range)) in old_segments.into_iter().zip(new_ranges).enumerate() {
        let mut seg_new: Vec<NotionBlock> = new_parsed[range].to_vec();
        let old_keys: Vec<(String, String)> =
            old_editable.iter().map(block_comparison_key).collect();
        let new_keys: Vec<(String, String)> = seg_new.iter().map(block_comparison_key).collect();

        let mut prefix_len = 0usize;
        while prefix_len < old_keys.len()
            && prefix_len < new_keys.len()
            && old_keys[prefix_len] == new_keys[prefix_len]
        {
            adopt_existing_block(
                &old_editable[prefix_len],
                &mut seg_new[prefix_len],
                page_id,
                opt_counter,
            );
            prefix_len += 1;
        }

        let mut suffix_len = 0usize;
        while suffix_len < (old_keys.len() - prefix_len)
            && suffix_len < (new_keys.len() - prefix_len)
            && old_keys[old_keys.len() - 1 - suffix_len]
                == new_keys[new_keys.len() - 1 - suffix_len]
        {
            let old_idx = old_editable.len() - 1 - suffix_len;
            let new_idx = seg_new.len() - 1 - suffix_len;
            adopt_existing_block(
                &old_editable[old_idx],
                &mut seg_new[new_idx],
                page_id,
                opt_counter,
            );
            suffix_len += 1;
        }

        let old_mid_end = old_editable.len() - suffix_len;
        let new_mid_end = seg_new.len() - suffix_len;
        if old_mid_end - prefix_len == new_mid_end - prefix_len {
            for offset in 0..(old_mid_end - prefix_len) {
                let old_blk = &old_editable[prefix_len + offset];
                let new_blk = &mut seg_new[prefix_len + offset];
                if old_blk.block_type == new_blk.block_type && !old_blk.id.is_empty() {
                    adopt_existing_block(old_blk, new_blk, page_id, opt_counter);
                }
            }
        }

        assign_optimistic_ids(&mut seg_new, None, page_id, opt_counter);

        final_blocks.extend(seg_new);
        if let Some(anchor) = anchors.get(seg_idx) {
            final_blocks.push(anchor.clone());
        }
    }

    final_blocks
}
