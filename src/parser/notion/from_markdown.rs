use serde_json::{json, Value};

use super::{
    inline_md::parse_inline_markdown_rich_text,
    slash::{normalize_notion_code_lang, split_leading_emoji, strip_numbered_prefix},
};

pub(super) fn leading_indent_level(raw: &str) -> usize {
    let mut spaces = 0usize;
    for ch in raw.chars() {
        match ch {
            ' ' => spaces += 1,
            '\t' => spaces += 2,
            _ => break,
        }
    }
    spaces / 2
}

fn split_markdown_table_row(line: &str) -> Vec<String> {
    let inner = line.trim();
    let inner = inner.strip_prefix('|').unwrap_or(inner);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if escaped {
        cur.push('\\');
    }
    cells.push(cur.trim().to_string());
    cells
}

pub(crate) fn is_markdown_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return false;
    }
    let cells = split_markdown_table_row(trimmed);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let t = cell.trim();
            !t.is_empty() && t.chars().all(|ch| ch == '-' || ch == ':') && t.contains('-')
        })
}

/// Restores `<br>` / `<br/>` / `<br />` (outside inline code) back to `\n` for symmetric
/// round-trip with `escape_table_cell`.
fn unescape_table_cell_breaks(cell: &str) -> String {
    let bytes = cell.as_bytes();
    let mut out = String::with_capacity(cell.len());
    let mut i = 0usize;
    let mut in_code = false;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            out.push('`');
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'<' {
            let rest = &bytes[i + 1..];
            if rest.len() >= 3
                && (rest[0] == b'b' || rest[0] == b'B')
                && (rest[1] == b'r' || rest[1] == b'R')
            {
                let mut k = 2;
                while k < rest.len() && rest[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < rest.len() && rest[k] == b'/' {
                    k += 1;
                    while k < rest.len() && rest[k].is_ascii_whitespace() {
                        k += 1;
                    }
                }
                if k < rest.len() && rest[k] == b'>' {
                    out.push('\n');
                    i += 1 + k + 1;
                    continue;
                }
            }
        }
        let Some(ch) = cell[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn build_table_row_block(cells: &[String], width: usize) -> Value {
    let mut notion_cells = Vec::with_capacity(width);
    for idx in 0..width {
        let raw_cell = cells.get(idx).map(String::as_str).unwrap_or("");
        let cell_text = unescape_table_cell_breaks(raw_cell);
        notion_cells.push(Value::Array(parse_inline_markdown_rich_text(&cell_text)));
    }
    json!({
        "object": "block",
        "type": "table_row",
        "table_row": {
            "cells": notion_cells
        }
    })
}

fn push_list_block(
    blocks: &mut Vec<Value>,
    active_list_root: &mut Option<(usize, usize)>,
    indent: usize,
    item: Value,
) {
    // Notion's Append block children endpoint accepts at most 2 levels of nesting per request
    // (top-level block + direct `children`). Items deeper than the active root are attached as
    // children of that root so deeper levels stay siblings at the deepest permitted level.
    if let Some((root_idx, root_indent)) = *active_list_root {
        if indent > root_indent {
            if let Some(root) = blocks.get_mut(root_idx) {
                if let Some(root_type) = root.get("type").and_then(Value::as_str).map(str::to_owned)
                {
                    if let Some(obj) = root.get_mut(&root_type).and_then(Value::as_object_mut) {
                        let entry = obj
                            .entry("children".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Some(arr) = entry.as_array_mut() {
                            arr.push(item);
                            return;
                        }
                    }
                }
            }
        }
    }
    blocks.push(item);
    *active_list_root = Some((blocks.len() - 1, indent));
}

fn parse_fenced_code_block(lines: &[&str], start: usize, lang_raw: &str) -> (Value, usize) {
    let language = normalize_notion_code_lang(lang_raw.trim());
    let mut i = start + 1;
    let mut code_lines = Vec::new();
    while i < lines.len() && !lines[i].trim().starts_with("```") {
        code_lines.push(lines[i]);
        i += 1;
    }
    if i < lines.len() {
        i += 1;
    }
    let block = json!({
        "object": "block",
        "type": "code",
        "code": {
            "rich_text": [{ "type": "text", "text": { "content": code_lines.join("\n") } }],
            "language": language
        }
    });
    (block, i)
}

fn parse_gfm_table_block(lines: &[&str], start: usize, trimmed: &str) -> (Value, usize) {
    let header_cells = split_markdown_table_row(trimmed);
    let width = header_cells.len().max(1);
    let mut rows = vec![build_table_row_block(&header_cells, width)];
    let mut i = start + 2;
    while i < lines.len() && lines[i].trim().starts_with('|') {
        let row_cells = split_markdown_table_row(lines[i]);
        rows.push(build_table_row_block(&row_cells, width));
        i += 1;
    }
    let block = json!({
        "object": "block",
        "type": "table",
        "table": {
            "table_width": width,
            "has_column_header": true,
            "has_row_header": false,
            "children": rows
        }
    });
    (block, i)
}

fn try_parse_display_math_block(
    lines: &[&str],
    start: usize,
    after_open: &str,
) -> Option<(Value, usize)> {
    if let Some(single) = after_open.strip_suffix("$$") {
        if !single.trim().is_empty() {
            return Some((
                json!({
                    "object": "block",
                    "type": "equation",
                    "equation": { "expression": single.trim() }
                }),
                start + 1,
            ));
        }
    }
    let mut expr_lines = Vec::new();
    if !after_open.trim().is_empty() {
        expr_lines.push(after_open.trim());
    }
    let mut j = start + 1;
    let mut closed = false;
    while j < lines.len() {
        let t = lines[j].trim();
        if let Some(before_close) = t.strip_suffix("$$") {
            if !before_close.trim().is_empty() {
                expr_lines.push(before_close.trim());
            }
            closed = true;
            j += 1;
            break;
        }
        expr_lines.push(lines[j]);
        j += 1;
    }
    if closed {
        Some((
            json!({
                "object": "block",
                "type": "equation",
                "equation": { "expression": expr_lines.join("\n").trim() }
            }),
            j,
        ))
    } else {
        None
    }
}

fn try_parse_heading_block(trimmed: &str) -> Option<Value> {
    // Notion supports heading_1..heading_3; map H4..H6 to heading_3
    if let Some(rest) = trimmed
        .strip_prefix("###### ")
        .or_else(|| trimmed.strip_prefix("##### "))
        .or_else(|| trimmed.strip_prefix("#### "))
        .or_else(|| trimmed.strip_prefix("### "))
    {
        return Some(json!({
            "object": "block",
            "type": "heading_3",
            "heading_3": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        }));
    }
    if let Some(rest) = trimmed.strip_prefix("## ") {
        return Some(json!({
            "object": "block",
            "type": "heading_2",
            "heading_2": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        }));
    }
    if let Some(rest) = trimmed.strip_prefix("# ") {
        return Some(json!({
            "object": "block",
            "type": "heading_1",
            "heading_1": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        }));
    }
    None
}

fn try_parse_list_item_block(trimmed: &str) -> Option<Value> {
    if let Some(rest) = trimmed
        .strip_prefix("- [ ] ")
        .or_else(|| trimmed.strip_prefix("* [ ] "))
    {
        return Some(json!({
            "object": "block",
            "type": "to_do",
            "to_do": {
                "rich_text": parse_inline_markdown_rich_text(rest.trim()),
                "checked": false
            }
        }));
    }
    if let Some(rest) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
        .or_else(|| trimmed.strip_prefix("* [x] "))
        .or_else(|| trimmed.strip_prefix("* [X] "))
    {
        return Some(json!({
            "object": "block",
            "type": "to_do",
            "to_do": {
                "rich_text": parse_inline_markdown_rich_text(rest.trim()),
                "checked": true
            }
        }));
    }
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        return Some(json!({
            "object": "block",
            "type": "bulleted_list_item",
            "bulleted_list_item": {
                "rich_text": parse_inline_markdown_rich_text(rest.trim())
            }
        }));
    }
    if let Some(rest) = strip_numbered_prefix(trimmed) {
        return Some(json!({
            "object": "block",
            "type": "numbered_list_item",
            "numbered_list_item": {
                "rich_text": parse_inline_markdown_rich_text(rest.trim())
            }
        }));
    }
    None
}

fn parse_blockquote_family(rest: &str) -> Value {
    let inner = rest.trim();
    if let Some(toggle_text) = inner.strip_prefix("▸ ") {
        json!({
            "object": "block",
            "type": "toggle",
            "toggle": {
                "rich_text": parse_inline_markdown_rich_text(toggle_text.trim())
            }
        })
    } else if let Some((emoji, body)) = split_leading_emoji(inner) {
        json!({
            "object": "block",
            "type": "callout",
            "callout": {
                "rich_text": parse_inline_markdown_rich_text(body.trim()),
                "icon": { "type": "emoji", "emoji": emoji }
            }
        })
    } else {
        json!({
            "object": "block",
            "type": "quote",
            "quote": {
                "rich_text": parse_inline_markdown_rich_text(inner)
            }
        })
    }
}

fn try_parse_image_block(trimmed: &str) -> Option<Value> {
    if !trimmed.starts_with("![") || !trimmed.ends_with(')') {
        return None;
    }
    let mid = trimmed.find("](")?;
    let url = trimmed[mid + 2..trimmed.len() - 1].trim();
    if url.is_empty()
        || (!url.starts_with("http://") && !url.starts_with("https://"))
        || url::Url::parse(url).is_err()
    {
        return None;
    }
    let alt = &trimmed[2..mid];
    let caption = if alt.is_empty() {
        vec![]
    } else {
        vec![json!({ "type": "text", "text": { "content": alt } })]
    };
    Some(json!({
        "object": "block",
        "type": "image",
        "image": {
            "type": "external",
            "external": { "url": url },
            "caption": caption
        }
    }))
}

/// Parses Markdown text into Notion REST API v1 block payloads (`heading_1/2/3`, `to_do`,
/// `bulleted_list_item`, `numbered_list_item`, `table`, `code`, `quote`, `callout`, `toggle`, `divider`, `paragraph`).
pub fn markdown_to_notion_blocks(markdown: &str) -> Vec<Value> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = markdown.lines().collect();
    let mut i = 0usize;
    let mut active_list_root: Option<(usize, usize)> = None;

    while i < lines.len() {
        let raw = lines[i];
        let indent = leading_indent_level(raw);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block ```lang
        if let Some(lang_raw) = trimmed.strip_prefix("```") {
            active_list_root = None;
            let (block, next_i) = parse_fenced_code_block(&lines, i, lang_raw);
            blocks.push(block);
            i = next_i;
            continue;
        }

        // GFM Markdown table: header row starting with `|` followed by separator row `| --- | --- |`
        if trimmed.starts_with('|')
            && i + 1 < lines.len()
            && is_markdown_table_separator(lines[i + 1])
        {
            active_list_root = None;
            let (block, next_i) = parse_gfm_table_block(&lines, i, trimmed);
            blocks.push(block);
            i = next_i;
            continue;
        }

        // Display math block: $$expr$$ (single-line) or $$\nexpr\n$$ (multi-line)
        if let Some(after_open) = trimmed.strip_prefix("$$") {
            if let Some((block, next_i)) = try_parse_display_math_block(&lines, i, after_open) {
                active_list_root = None;
                blocks.push(block);
                i = next_i;
                continue;
            }
        }

        // Divider --- or ***
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            active_list_root = None;
            blocks.push(json!({
                "object": "block",
                "type": "divider",
                "divider": {}
            }));
            i += 1;
            continue;
        }

        if let Some(heading) = try_parse_heading_block(trimmed) {
            active_list_root = None;
            blocks.push(heading);
            i += 1;
            continue;
        }

        if let Some(list_item) = try_parse_list_item_block(trimmed) {
            push_list_block(&mut blocks, &mut active_list_root, indent, list_item);
            i += 1;
            continue;
        }

        // Quote / Callout / Toggle: `> 💡 text`, `> ▸ toggle`, `> quote`
        if let Some(rest) = trimmed.strip_prefix("> ") {
            active_list_root = None;
            blocks.push(parse_blockquote_family(rest));
            i += 1;
            continue;
        }

        // Image: ![alt](https://...) — never emit an image block with an empty or invalid external URL
        if let Some(img) = try_parse_image_block(trimmed) {
            active_list_root = None;
            blocks.push(img);
            i += 1;
            continue;
        }

        // Default paragraph
        active_list_root = None;
        blocks.push(json!({
            "object": "block",
            "type": "paragraph",
            "paragraph": {
                "rich_text": parse_inline_markdown_rich_text(trimmed)
            }
        }));
        i += 1;
    }

    blocks
}
