use crate::models::{spans_plain_text, NotionBlock, NotionBlockKind, RichTextKind, RichTextSpan};

use super::slash::{split_leading_emoji, strip_numbered_prefix};

/// Renders rich-text spans to inline Markdown (`**bold**`, `*italic*`, `` `code` ``, `~~strike~~`, `[text](url)`).
pub fn rich_text_to_markdown(spans: &[RichTextSpan]) -> String {
    let mut out = String::new();
    for sp in spans {
        let mut chunk = match &sp.kind {
            RichTextKind::Equation { expression } => format!("${expression}$"),
            _ => sp.plain_text.clone(),
        };
        if chunk.is_empty() {
            continue;
        }
        if sp.annotations.code {
            chunk = format!("`{chunk}`");
        }
        if sp.annotations.bold {
            chunk = format!("**{chunk}**");
        }
        if sp.annotations.italic {
            chunk = format!("*{chunk}*");
        }
        if sp.annotations.strikethrough {
            chunk = format!("~~{chunk}~~");
        }
        if let Some(ref href) = sp.href {
            if !href.trim().is_empty() {
                chunk = format!("[{chunk}]({href})");
            }
        }
        out.push_str(&chunk);
    }
    out
}

/// Returns `true` if any block in the tree is a `column_list` or `column` container.
pub fn has_column_blocks(blocks: &[NotionBlock]) -> bool {
    blocks.iter().any(|blk| {
        matches!(
            blk.kind,
            NotionBlockKind::ColumnList | NotionBlockKind::Column
        ) || has_column_blocks(&blk.children)
    })
}

/// Exports a Notion block tree to clean, editable Markdown.
pub fn blocks_to_markdown(blocks: &[NotionBlock]) -> String {
    let mut lines = Vec::new();
    render_blocks_md_with_options(blocks, 0, &mut lines, None, false);
    lines.join("\n")
}

/// Exports a Notion block tree to editor Markdown, adding column-ID boundary
/// comments only when the tree contains column layouts so edits stay in place.
pub fn blocks_to_editor_markdown(blocks: &[NotionBlock]) -> String {
    let mut lines = Vec::new();
    render_blocks_md_with_options(blocks, 0, &mut lines, None, has_column_blocks(blocks));
    lines.join("\n")
}

pub(crate) fn markdown_edit_ranges_with_options(
    blocks: &[NotionBlock],
    include_column_markers: bool,
) -> (String, Vec<std::ops::Range<usize>>) {
    let mut lines = Vec::new();
    let mut ranges = Vec::new();
    render_blocks_md_with_options(
        blocks,
        0,
        &mut lines,
        Some(&mut ranges),
        include_column_markers,
    );
    // A rendered item (such as a code block's content) can contain multiple lines.
    let mut offsets = Vec::with_capacity(lines.len() + 1);
    let mut cur = 0usize;
    offsets.push(cur);
    for line in &lines {
        cur += line.bytes().filter(|&b| b == b'\n').count() + 1;
        offsets.push(cur);
    }
    let ranges = ranges
        .into_iter()
        .map(|r| offsets[r.start]..offsets[r.end])
        .collect();
    (lines.join("\n"), ranges)
}

fn push_indented_lines(out: &mut Vec<String>, indent: &str, text: &str) {
    for line in text.split('\n') {
        if indent.is_empty() || line.is_empty() {
            out.push(line.to_owned());
        } else {
            out.push(format!("{indent}{line}"));
        }
    }
}

fn render_children_indented(
    children: &[NotionBlock],
    depth: usize,
    out: &mut Vec<String>,
    include_column_markers: bool,
) {
    if !children.is_empty() {
        render_blocks_md_with_options(children, depth + 1, out, None, include_column_markers);
    }
}

fn render_text_block_md(
    blk: &NotionBlock,
    depth: usize,
    indent: &str,
    num_counter: &mut usize,
    out: &mut Vec<String>,
    include_column_markers: bool,
) -> bool {
    match &blk.kind {
        NotionBlockKind::Heading1 { rich_text, .. } => {
            out.push(format!("{indent}# {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Heading2 { rich_text, .. } => {
            out.push(format!("{indent}## {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Heading3 { rich_text, .. } => {
            out.push(format!("{indent}### {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Paragraph { rich_text, .. } => {
            let text = rich_text_to_markdown(rich_text);
            if text.is_empty() {
                out.push(String::new());
                render_children_indented(&blk.children, depth, out, include_column_markers);
            } else {
                push_indented_lines(out, indent, &text);
                render_children_indented(&blk.children, depth, out, include_column_markers);
                out.push(String::new());
            }
        }
        NotionBlockKind::BulletedListItem { rich_text, .. } => {
            out.push(format!("{indent}- {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
        }
        NotionBlockKind::NumberedListItem { rich_text, .. } => {
            *num_counter += 1;
            out.push(format!(
                "{indent}{}. {}",
                *num_counter,
                rich_text_to_markdown(rich_text)
            ));
            render_children_indented(&blk.children, depth, out, include_column_markers);
        }
        NotionBlockKind::ToDo {
            rich_text, checked, ..
        } => {
            let box_mark = if *checked { "x" } else { " " };
            out.push(format!(
                "{indent}- [{box_mark}] {}",
                rich_text_to_markdown(rich_text)
            ));
            render_children_indented(&blk.children, depth, out, include_column_markers);
        }
        NotionBlockKind::Toggle { rich_text, .. } => {
            out.push(format!("{indent}> ▸ {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Callout {
            rich_text, icon, ..
        } => {
            let ic = icon.as_deref().unwrap_or("💡");
            out.push(format!(
                "{indent}> {ic} {}",
                rich_text_to_markdown(rich_text)
            ));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Quote { rich_text, .. } => {
            out.push(format!("{indent}> {}", rich_text_to_markdown(rich_text)));
            render_children_indented(&blk.children, depth, out, include_column_markers);
            out.push(String::new());
        }
        NotionBlockKind::Divider => {
            out.push(format!("{indent}---"));
            out.push(String::new());
        }
        NotionBlockKind::Code {
            rich_text,
            language,
            ..
        } => {
            let lang = if language == "plain text" {
                ""
            } else {
                language.as_str()
            };
            out.push(format!("{indent}```{lang}"));
            push_indented_lines(out, indent, &spans_plain_text(rich_text));
            out.push(format!("{indent}```"));
            out.push(String::new());
        }
        _ => return false,
    }
    true
}

fn render_column_list_md(
    blk: &NotionBlock,
    depth: usize,
    indent: &str,
    out: &mut Vec<String>,
    include_column_markers: bool,
) {
    if include_column_markers {
        out.push(format!("{indent}<!-- notion:column-list id={} -->", blk.id));
        for col in &blk.children {
            if matches!(col.kind, NotionBlockKind::Column) {
                out.push(format!("{indent}<!-- notion:column id={} -->", col.id));
                if col.children.is_empty() {
                    out.push(String::new());
                } else {
                    render_blocks_md_with_options(
                        &col.children,
                        depth,
                        out,
                        None,
                        include_column_markers,
                    );
                }
            } else {
                render_blocks_md_with_options(
                    std::slice::from_ref(col),
                    depth,
                    out,
                    None,
                    include_column_markers,
                );
            }
        }
        out.push(format!("{indent}<!-- /notion:column-list -->"));
        out.push(String::new());
    } else {
        render_blocks_md_with_options(&blk.children, depth, out, None, false);
    }
}

fn render_structured_or_media_block_md(
    blk: &NotionBlock,
    depth: usize,
    indent: &str,
    out: &mut Vec<String>,
    include_column_markers: bool,
) {
    match &blk.kind {
        NotionBlockKind::Table { .. } => {
            for (row_idx, row) in blk.children.iter().enumerate() {
                if let NotionBlockKind::TableRow { cells } = &row.kind {
                    let cols: Vec<String> = cells
                        .iter()
                        .map(|c| escape_table_cell(&rich_text_to_markdown(c)))
                        .collect();
                    out.push(format!("{indent}| {} |", cols.join(" | ")));
                    if row_idx == 0 {
                        let sep: Vec<&str> = vec!["---"; cols.len().max(1)];
                        out.push(format!("{indent}| {} |", sep.join(" | ")));
                    }
                }
            }
            out.push(String::new());
        }
        NotionBlockKind::TableRow { cells } => {
            let cols: Vec<String> = cells
                .iter()
                .map(|c| escape_table_cell(&rich_text_to_markdown(c)))
                .collect();
            out.push(format!("{indent}| {} |", cols.join(" | ")));
        }
        NotionBlockKind::Image { url, caption, .. } => {
            let trimmed_url = url.trim();
            let alt = spans_plain_text(caption);
            if !trimmed_url.is_empty() {
                out.push(format!("{indent}![{alt}]({trimmed_url})"));
                out.push(String::new());
            } else if !alt.trim().is_empty() {
                out.push(format!("{indent}[🖼 {}]", alt.trim()));
                out.push(String::new());
            }
        }
        NotionBlockKind::File { url, name, .. } => {
            let label = name.as_deref().unwrap_or("File");
            out.push(format!("{indent}[📎 {label}]({url})"));
            out.push(String::new());
        }
        NotionBlockKind::Video { url, caption, .. } => {
            let label = spans_plain_text(caption);
            let label = if label.is_empty() { "Video" } else { &label };
            out.push(format!("{indent}[🎬 {label}]({url})"));
            out.push(String::new());
        }
        NotionBlockKind::Audio { url, caption, .. } => {
            let label = spans_plain_text(caption);
            let label = if label.is_empty() { "Audio" } else { &label };
            out.push(format!("{indent}[🎵 {label}]({url})"));
            out.push(String::new());
        }
        NotionBlockKind::Pdf { url, caption } => {
            let label = spans_plain_text(caption);
            let label = if label.is_empty() { "PDF" } else { &label };
            out.push(format!("{indent}[📄 {label}]({url})"));
            out.push(String::new());
        }
        NotionBlockKind::Bookmark { url, caption } | NotionBlockKind::Embed { url, caption } => {
            let label = spans_plain_text(caption);
            if label.is_empty() {
                out.push(format!("{indent}[{url}]({url})"));
            } else {
                out.push(format!("{indent}[{label}]({url})"));
            }
            out.push(String::new());
        }
        NotionBlockKind::LinkPreview { url } => {
            out.push(format!("{indent}[{url}]({url})"));
            out.push(String::new());
        }
        NotionBlockKind::ChildPage { title } => {
            out.push(format!("{indent}📄 **{title}**"));
            out.push(String::new());
        }
        NotionBlockKind::ChildDatabase { title } => {
            out.push(format!("{indent}🗂 **{title}**"));
            out.push(String::new());
        }
        NotionBlockKind::Equation { expression } => {
            out.push(format!("{indent}$$\n{expression}\n$$"));
            out.push(String::new());
        }
        NotionBlockKind::ColumnList => {
            render_column_list_md(blk, depth, indent, out, include_column_markers);
        }
        NotionBlockKind::Column | NotionBlockKind::SyncedBlock { .. } => {
            render_blocks_md_with_options(&blk.children, depth, out, None, include_column_markers);
        }
        NotionBlockKind::TableOfContents { .. } => {
            out.push(format!("{indent}[Table of Contents]"));
            out.push(String::new());
        }
        NotionBlockKind::Button { rich_text } => {
            let label = spans_plain_text(rich_text);
            let label = if label.trim().is_empty() {
                "Button"
            } else {
                label.trim()
            };
            out.push(format!("{indent}[⚡ {label}]"));
            out.push(String::new());
        }
        NotionBlockKind::Unsupported { raw_type } => {
            out.push(format!("{indent}[unsupported: {raw_type}]"));
        }
        _ => {}
    }
}

fn render_blocks_md_with_options(
    blocks: &[NotionBlock],
    depth: usize,
    out: &mut Vec<String>,
    mut ranges: Option<&mut Vec<std::ops::Range<usize>>>,
    include_column_markers: bool,
) {
    let indent = "  ".repeat(depth);
    let mut num_counter = 0usize;

    for blk in blocks {
        let start = out.len();
        if !matches!(blk.kind, NotionBlockKind::NumberedListItem { .. }) {
            num_counter = 0;
        }
        if !render_text_block_md(
            blk,
            depth,
            &indent,
            &mut num_counter,
            out,
            include_column_markers,
        ) {
            render_structured_or_media_block_md(blk, depth, &indent, out, include_column_markers);
        }
        if let Some(ranges) = ranges.as_mut() {
            ranges.push(start..out.len());
        }
    }
}

pub(crate) fn block_inline_markdown<'a>(block_type: &str, line: &'a str) -> &'a str {
    let line = line.trim();
    match block_type {
        "heading_1" | "heading_2" | "heading_3" => line.split_once(' ').map_or(line, |(_, s)| s),
        "to_do" => line.get(6..).unwrap_or_default(),
        "bulleted_list_item" => line.get(2..).unwrap_or_default(),
        "numbered_list_item" => strip_numbered_prefix(line).unwrap_or(line),
        "toggle" => line.strip_prefix("> ▸ ").unwrap_or(line),
        "callout" => line
            .strip_prefix("> ")
            .and_then(split_leading_emoji)
            .map_or(line, |(_, s)| s),
        "quote" => line.strip_prefix("> ").unwrap_or(line),
        _ => line,
    }
    .trim()
}

/// Keeps a cell on one table row: `|` would start a new cell and a newline a new row.
pub(super) fn escape_table_cell(cell: &str) -> String {
    cell.replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace('\n', "<br>")
}
