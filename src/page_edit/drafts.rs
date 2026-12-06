use std::{borrow::Cow, collections::HashSet, ops::Range};

use anyhow::{bail, ensure, Result};
use serde_json::Value;

use crate::{
    models::{NotionBlock, NotionBlockKind, RichTextSpan},
    parser::{is_markdown_table_separator, is_preserved_anchor_block, markdown_to_notion_blocks},
};

use super::columns::classify_column_marker;

pub(super) struct Draft {
    kind: String,
    pub(super) source: String,
    pub(super) payload: Value,
    pub(super) children_markdown: String,
}

impl Draft {
    pub(super) fn kind(&self) -> &str {
        &self.kind
    }

    pub(super) fn into_payload(mut self) -> Result<Value> {
        let kind = self.kind().to_owned();
        let child_lines: Vec<&str> = self.children_markdown.lines().collect();
        let children = parse_drafts(&child_lines)?;
        if !children.is_empty() {
            let mut child_payloads = Vec::with_capacity(children.len());
            for child in children {
                child_payloads.push(child.into_payload()?);
            }
            if matches!(kind.as_str(), "heading_1" | "heading_2" | "heading_3") {
                self.payload[&kind]["is_toggleable"] = Value::Bool(true);
            }
            self.payload[&kind]["children"] = Value::Array(child_payloads);
        }
        Ok(self.payload)
    }
}

pub(super) fn visible_lines(lines: &[&str]) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| (!line.trim().is_empty()).then_some(i))
        .collect()
}

pub(super) fn hosted_urls<'a>(blocks: &'a [NotionBlock], urls: &mut HashSet<&'a str>) {
    for block in blocks {
        match &block.kind {
            NotionBlockKind::Image {
                url,
                is_hosted: true,
                ..
            }
            | NotionBlockKind::Audio {
                url,
                is_hosted: true,
                ..
            }
            | NotionBlockKind::Video {
                url,
                is_hosted: true,
                ..
            }
            | NotionBlockKind::File { url, .. }
            | NotionBlockKind::Pdf { url, .. } => {
                urls.insert(asset_path(url));
            }
            _ => {}
        }
        hosted_urls(&block.children, urls);
    }
}

fn asset_path(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

// Generated numbering and expiring URL signatures do not identify a different block.
pub(super) fn comparable_lines<'a>(lines: &[&'a str], hosted: &HashSet<&str>) -> Vec<Cow<'a, str>> {
    let mut fenced = false;
    lines
        .iter()
        .map(|&line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") {
                fenced = !fenced;
            } else if !fenced {
                let indent = &line[..line.len() - trimmed.len()];
                if let Some(body) = crate::parser::notion::strip_numbered_prefix(trimmed) {
                    return Cow::Owned(format!("{indent}1. {body}"));
                }
                if let Some((label, url)) = line.strip_suffix(')').and_then(|s| s.rsplit_once("]("))
                {
                    let path = asset_path(url);
                    if path != url && hosted.contains(path) {
                        return Cow::Owned(format!("{label}]({path})"));
                    }
                }
            }
            Cow::Borrowed(line)
        })
        .collect()
}

pub(super) fn opaque(block: &NotionBlock) -> bool {
    is_preserved_anchor_block(block)
        || (!patchable(&block.block_type)
            && !matches!(block.block_type.as_str(), "divider" | "image"))
        || (block.has_children && block.children.is_empty())
        || (block.block_type == "paragraph" && rich_text(&block.kind).is_empty())
}

pub(crate) fn same_edit_baseline(original: &[NotionBlock], current: &[NotionBlock]) -> bool {
    original.len() == current.len()
        && original.iter().zip(current).all(|(a, b)| {
            a.id == b.id
                && a.block_type == b.block_type
                && a.has_children == b.has_children
                && a.archived == b.archived
                && ((opaque(a) && opaque(b)) || a.kind == b.kind)
                && same_edit_baseline(&a.children, &b.children)
        })
}

/// Whether re-applying `edited_markdown` to `fresh` after a stale-ID failure keeps everyone
/// else's changes. Every block in `fresh` must either be unchanged from `baseline`, have its
/// text already in the edit (one of our own writes that landed before the failure), or be a
/// cached block that came back under a new ID with the same content. Blocks that exist only in
/// `baseline` were deleted remotely, which caused the failure, and are tolerated.
pub(crate) fn retry_is_safe(
    baseline: &[NotionBlock],
    fresh: &[NotionBlock],
    edited_markdown: &str,
) -> bool {
    fn index<'a>(
        blocks: &'a [NotionBlock],
        out: &mut std::collections::HashMap<&'a str, &'a NotionBlock>,
    ) {
        for block in blocks {
            out.insert(block.id.as_str(), block);
            index(&block.children, out);
        }
    }
    let mut known = std::collections::HashMap::new();
    index(baseline, &mut known);
    let mut fresh_ids = std::collections::HashMap::new();
    index(fresh, &mut fresh_ids);
    // Cached blocks whose ID is gone; each may account for one fresh block with the same content.
    let mut gone: Vec<Option<&NotionBlock>> = known
        .values()
        .filter(|b| !fresh_ids.contains_key(b.id.as_str()))
        .map(|b| Some(*b))
        .collect();
    let same_content = |a: &NotionBlock, b: &NotionBlock| {
        a.block_type == b.block_type
            && a.archived == b.archived
            && ((opaque(a) && opaque(b)) || a.kind == b.kind)
    };
    let edited_lines: HashSet<&str> = edited_markdown.lines().map(str::trim).collect();
    let in_edit = |block: &NotionBlock| {
        let mut own = block.clone();
        own.children.clear();
        own.has_children = false;
        crate::parser::blocks_to_markdown(std::slice::from_ref(&own))
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .all(|line| edited_lines.contains(line))
    };
    fn walk(blocks: &[NotionBlock], ok: &mut dyn FnMut(&NotionBlock) -> bool) -> bool {
        blocks.iter().all(|b| ok(b) && walk(&b.children, ok))
    }
    walk(fresh, &mut |block| match known.get(block.id.as_str()) {
        Some(before) => same_content(before, block) || in_edit(block),
        None => {
            if let Some(slot) = gone
                .iter_mut()
                .find(|g| g.is_some_and(|g| same_content(g, block)))
            {
                *slot = None;
                return true;
            }
            in_edit(block)
        }
    })
}

pub(super) fn can_patch_in_place(block: &NotionBlock, draft: &Draft) -> bool {
    if !patchable(&block.block_type) {
        return false;
    }
    if draft.kind() == block.block_type {
        return true;
    }
    let first_line = draft.source.lines().next().unwrap_or_default().trim();
    if first_line.starts_with("> ") && !first_line.starts_with("> ▸ ") {
        return matches!(
            (block.block_type.as_str(), draft.kind()),
            ("quote", "callout") | ("callout", "quote")
        );
    }
    false
}

pub(crate) fn patchable(kind: &str) -> bool {
    matches!(
        kind,
        "paragraph"
            | "heading_1"
            | "heading_2"
            | "heading_3"
            | "bulleted_list_item"
            | "numbered_list_item"
            | "to_do"
            | "toggle"
            | "callout"
            | "quote"
            | "code"
    )
}

pub(super) fn is_empty_paragraph(block: &NotionBlock) -> bool {
    block.block_type == "paragraph"
        && rich_text(&block.kind).is_empty()
        && !block.has_children
        && block.children.is_empty()
}

fn is_protected_display_line(line: &str) -> bool {
    [
        "[unsupported:",
        "[📎 ",
        "[📄 ",
        "[🎬 ",
        "[🎵 ",
        "📄 **",
        "🗂 **",
        "[Table of Contents]",
        "[⚡ ",
    ]
    .iter()
    .any(|prefix| line.trim_start().starts_with(prefix))
}

pub(super) fn find_unchanged_protected_anchor(
    old: &[NotionBlock],
    lines: &[&str],
) -> Option<(usize, Range<usize>)> {
    if old.is_empty() || lines.is_empty() {
        return None;
    }
    let mut hosted = HashSet::new();
    hosted_urls(old, &mut hosted);
    let new_display = comparable_lines(lines, &hosted);
    for (idx, block) in old.iter().enumerate() {
        if !opaque(block)
            || is_empty_paragraph(block)
            || matches!(
                block.kind,
                NotionBlockKind::ColumnList | NotionBlockKind::Column
            )
        {
            continue;
        }
        let rendered = crate::parser::blocks_to_markdown(std::slice::from_ref(block));
        let rendered_lines: Vec<&str> = rendered.lines().collect();
        let vis = visible_lines(&rendered_lines);
        let (Some(&first_vis), Some(&last_vis)) = (vis.first(), vis.last()) else {
            continue;
        };
        let needle_raw = &rendered_lines[first_vis..=last_vis];
        let needle = comparable_lines(needle_raw, &hosted);
        if needle.len() > new_display.len() {
            continue;
        }
        if let Some(pos) = (0..=new_display.len() - needle.len())
            .find(|&p| new_display[p..p + needle.len()] == needle[..])
        {
            return Some((idx, pos..pos + needle.len()));
        }
    }
    None
}

pub(super) fn parse_drafts(lines: &[&str]) -> Result<Vec<Draft>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        ensure!(
            !line.starts_with("  "),
            "Indented Markdown has no editable parent"
        );
        ensure!(
            classify_column_marker(line).is_none(),
            "Column layout markers cannot be inserted as plain Markdown blocks"
        );
        ensure!(
            !is_protected_display_line(line),
            "Cannot edit the Markdown display of a protected block",
        );
        let start = i;
        i += 1;
        if line.trim().starts_with("```") {
            while i < lines.len() {
                let end = lines[i].trim().starts_with("```");
                i += 1;
                if end {
                    break;
                }
            }
        }
        // A `$$` display equation spans to its closing `$$`; unclosed, it stays a paragraph.
        if line.trim() == "$$" {
            if let Some(close) = lines[i..].iter().position(|l| l.trim() == "$$") {
                i += close + 1;
            }
        }
        // A GFM table (header, separator, rows) is one `table` block, not a paragraph per line.
        let is_table = line.trim().starts_with('|')
            && lines
                .get(i)
                .is_some_and(|next| is_markdown_table_separator(next));
        if is_table {
            i += 1;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                i += 1;
            }
        }
        let head = lines[start..i].join("\n");
        let mut payloads = markdown_to_notion_blocks(&head);
        ensure!(payloads.len() == 1, "Cannot parse an edited Markdown block");
        let Some(payload) = payloads.pop() else {
            bail!("Cannot parse an edited Markdown block");
        };
        let Some(kind) = payload["type"].as_str().map(str::to_owned) else {
            bail!("Cannot parse an edited Markdown block");
        };
        let child_start = i;
        // A table's rows are its children; it takes no indented child blocks.
        while !is_table
            && i < lines.len()
            && (lines[i].trim().is_empty() || lines[i].starts_with("  "))
        {
            i += 1;
        }
        let child_lines: Vec<_> = lines[child_start..i]
            .iter()
            .map(|s| s.strip_prefix("  ").unwrap_or(s))
            .collect();
        let children_markdown = child_lines.join("\n");
        out.push(Draft {
            kind,
            source: lines[start..i].join("\n"),
            payload,
            children_markdown,
        });
    }
    Ok(out)
}

pub(super) fn rich_text(kind: &NotionBlockKind) -> &[RichTextSpan] {
    match kind {
        NotionBlockKind::Paragraph { rich_text, .. }
        | NotionBlockKind::Heading1 { rich_text, .. }
        | NotionBlockKind::Heading2 { rich_text, .. }
        | NotionBlockKind::Heading3 { rich_text, .. }
        | NotionBlockKind::BulletedListItem { rich_text, .. }
        | NotionBlockKind::NumberedListItem { rich_text, .. }
        | NotionBlockKind::ToDo { rich_text, .. }
        | NotionBlockKind::Toggle { rich_text, .. }
        | NotionBlockKind::Callout { rich_text, .. }
        | NotionBlockKind::Quote { rich_text, .. }
        | NotionBlockKind::Code { rich_text, .. } => rich_text,
        _ => &[],
    }
}
