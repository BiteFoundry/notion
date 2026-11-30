use crate::models::{spans_plain_text, NotionBlock, NotionBlockKind};

use super::{
    optimistic::parse_markdown_block_tree,
    slash::normalize_notion_code_lang,
    to_markdown::{blocks_to_markdown, rich_text_to_markdown},
};

/// Produces a normalized `(block_type, comparable_content)` key for diff-syncing blocks
/// between existing Notion API blocks and newly parsed Markdown payloads.
pub fn block_comparison_key(blk: &NotionBlock) -> (String, String) {
    let content = match &blk.kind {
        NotionBlockKind::Paragraph { rich_text, .. }
        | NotionBlockKind::Heading1 { rich_text, .. }
        | NotionBlockKind::Heading2 { rich_text, .. }
        | NotionBlockKind::Heading3 { rich_text, .. }
        | NotionBlockKind::BulletedListItem { rich_text, .. }
        | NotionBlockKind::NumberedListItem { rich_text, .. }
        | NotionBlockKind::Toggle { rich_text, .. }
        | NotionBlockKind::Quote { rich_text, .. } => rich_text_to_markdown(rich_text),
        NotionBlockKind::ToDo {
            rich_text, checked, ..
        } => format!(
            "{}|{}",
            if *checked { "1" } else { "0" },
            rich_text_to_markdown(rich_text)
        ),
        NotionBlockKind::Callout {
            rich_text, icon, ..
        } => format!(
            "{}|{}",
            icon.as_deref().unwrap_or("💡"),
            rich_text_to_markdown(rich_text)
        ),
        NotionBlockKind::Code {
            rich_text,
            language,
            ..
        } => format!(
            "{}|{}",
            normalize_notion_code_lang(language),
            spans_plain_text(rich_text)
        ),
        NotionBlockKind::Divider => String::new(),
        NotionBlockKind::Image { url, caption, .. } => {
            format!("{}|{}", url.trim(), spans_plain_text(caption))
        }
        NotionBlockKind::ChildPage { title } | NotionBlockKind::ChildDatabase { title } => {
            title.clone()
        }
        _ => blk.plain_text(),
    };
    (blk.block_type.clone(), content)
}

/// Returns `true` for hosted media and structural Notion blocks that must NEVER
/// be deleted or recreated during Markdown diff-sync or optimistic local preview updates.
pub fn is_preserved_anchor_block(blk: &NotionBlock) -> bool {
    match &blk.kind {
        NotionBlockKind::ChildPage { .. }
        | NotionBlockKind::ChildDatabase { .. }
        | NotionBlockKind::File { .. }
        | NotionBlockKind::Pdf { .. }
        | NotionBlockKind::Video { .. }
        | NotionBlockKind::Audio { .. }
        | NotionBlockKind::Bookmark { .. }
        | NotionBlockKind::Embed { .. }
        | NotionBlockKind::Table { .. }
        | NotionBlockKind::ColumnList
        | NotionBlockKind::SyncedBlock { .. } => true,
        NotionBlockKind::Image { url, is_hosted, .. } => *is_hosted || url.trim().is_empty(),
        _ => false,
    }
}

fn find_key_subslice(
    haystack: &[(String, String)],
    needle: &[(String, String)],
    start: usize,
) -> Option<usize> {
    if needle.is_empty() || start + needle.len() > haystack.len() {
        return None;
    }
    (start..=haystack.len() - needle.len())
        .find(|&pos| haystack[pos..pos + needle.len()] == *needle)
}

fn image_url_base(url: &str) -> &str {
    url.trim().split(['?', '#']).next().unwrap_or("")
}

/// Partitions `existing` around `is_preserved_anchor_block` blocks into `k + 1` editable segments
/// and aligns `new_parsed` into `k + 1` corresponding index ranges, consuming any markdown
/// representations of preserved anchors so they are neither duplicated nor deleted.
pub fn partition_blocks_around_anchors(
    existing: &[NotionBlock],
    new_parsed: &[NotionBlock],
) -> (
    Vec<Vec<NotionBlock>>,
    Vec<NotionBlock>,
    Vec<std::ops::Range<usize>>,
) {
    let mut old_segments: Vec<Vec<NotionBlock>> = Vec::new();
    let mut current_segment: Vec<NotionBlock> = Vec::new();
    let mut anchors: Vec<NotionBlock> = Vec::new();
    for blk in existing {
        if is_preserved_anchor_block(blk) {
            anchors.push(blk.clone());
            old_segments.push(std::mem::take(&mut current_segment));
        } else {
            current_segment.push(blk.clone());
        }
    }
    old_segments.push(current_segment);

    if anchors.is_empty() {
        return (
            old_segments,
            anchors,
            std::iter::once(0..new_parsed.len()).collect(),
        );
    }

    let new_keys: Vec<(String, String)> = new_parsed.iter().map(block_comparison_key).collect();
    let mut new_ranges: Vec<std::ops::Range<usize>> = Vec::with_capacity(old_segments.len());
    let mut cursor = 0usize;

    for (j, anchor) in anchors.iter().enumerate() {
        let anchor_md = blocks_to_markdown(std::slice::from_ref(anchor));
        // Parse the anchor the same way `new_parsed` was parsed (indented lines nest under the
        // block above them) so an anchor whose children render indented still matches.
        let anchor_keys: Vec<(String, String)> =
            parse_markdown_block_tree(&anchor_md, &anchor.page_id)
                .iter()
                .map(block_comparison_key)
                .collect();

        let matched = if !anchor_keys.is_empty() {
            find_key_subslice(&new_keys, &anchor_keys, cursor)
                .map(|pos| (pos, anchor_keys.len()))
                .or_else(|| {
                    if let NotionBlockKind::Image { url, .. } = &anchor.kind {
                        let base = image_url_base(url);
                        if !base.is_empty() {
                            return (cursor..new_parsed.len()).find_map(|pos| {
                                if let NotionBlockKind::Image { url: new_url, .. } =
                                    &new_parsed[pos].kind
                                {
                                    (image_url_base(new_url) == base).then_some((pos, 1))
                                } else {
                                    None
                                }
                            });
                        }
                    }
                    None
                })
        } else {
            None
        };

        if let Some((match_pos, match_len)) = matched {
            new_ranges.push(cursor..match_pos);
            cursor = match_pos + match_len;
        } else {
            let split = if old_segments[j + 1..].iter().all(|seg| seg.is_empty()) {
                new_keys.len()
            } else {
                let next_non_empty = old_segments[j + 1..].iter().find(|seg| !seg.is_empty());
                let next_match = next_non_empty.and_then(|seg| {
                    let next_keys: Vec<(String, String)> =
                        seg.iter().map(block_comparison_key).collect();
                    find_key_subslice(&new_keys, &next_keys, cursor).or_else(|| {
                        next_keys.first().and_then(|k| {
                            find_key_subslice(&new_keys, std::slice::from_ref(k), cursor)
                        })
                    })
                });
                if let Some(pos) = next_match {
                    pos
                } else if !old_segments[j].is_empty() {
                    let cur_keys: Vec<(String, String)> =
                        old_segments[j].iter().map(block_comparison_key).collect();
                    let mut p = 0usize;
                    while p < cur_keys.len()
                        && cursor + p < new_keys.len()
                        && cur_keys[p] == new_keys[cursor + p]
                    {
                        p += 1;
                    }
                    if p > 0 {
                        cursor + p
                    } else {
                        (cursor + old_segments[j].len()).min(new_keys.len())
                    }
                } else {
                    cursor
                }
            };
            new_ranges.push(cursor..split);
            cursor = split;
        }
    }
    new_ranges.push(cursor..new_keys.len());

    (old_segments, anchors, new_ranges)
}
