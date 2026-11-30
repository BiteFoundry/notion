use serde::{Deserialize, Serialize};

use super::{spans_plain_text, NotionColor, RichTextSpan};

/// Core Notion block variants faithfully covering Notion's block grammar.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NotionBlockKind {
    Paragraph {
        rich_text: Vec<RichTextSpan>,
        color: NotionColor,
    },
    Heading1 {
        rich_text: Vec<RichTextSpan>,
        is_toggleable: bool,
        color: NotionColor,
    },
    Heading2 {
        rich_text: Vec<RichTextSpan>,
        is_toggleable: bool,
        color: NotionColor,
    },
    Heading3 {
        rich_text: Vec<RichTextSpan>,
        is_toggleable: bool,
        color: NotionColor,
    },
    BulletedListItem {
        rich_text: Vec<RichTextSpan>,
        color: NotionColor,
    },
    NumberedListItem {
        rich_text: Vec<RichTextSpan>,
        color: NotionColor,
    },
    ToDo {
        rich_text: Vec<RichTextSpan>,
        checked: bool,
        color: NotionColor,
    },
    Toggle {
        rich_text: Vec<RichTextSpan>,
        color: NotionColor,
    },
    Callout {
        rich_text: Vec<RichTextSpan>,
        icon: Option<String>,
        color: NotionColor,
    },
    Quote {
        rich_text: Vec<RichTextSpan>,
        color: NotionColor,
    },
    Divider,
    Code {
        rich_text: Vec<RichTextSpan>,
        language: String,
        caption: Vec<RichTextSpan>,
    },
    Table {
        table_width: usize,
        has_column_header: bool,
        has_row_header: bool,
    },
    TableRow {
        cells: Vec<Vec<RichTextSpan>>,
    },
    Image {
        url: String,
        caption: Vec<RichTextSpan>,
        is_hosted: bool,
    },
    Video {
        url: String,
        caption: Vec<RichTextSpan>,
        is_hosted: bool,
    },
    Audio {
        url: String,
        caption: Vec<RichTextSpan>,
        is_hosted: bool,
    },
    File {
        url: String,
        name: Option<String>,
        caption: Vec<RichTextSpan>,
    },
    Pdf {
        url: String,
        caption: Vec<RichTextSpan>,
    },
    Bookmark {
        url: String,
        caption: Vec<RichTextSpan>,
    },
    Embed {
        url: String,
        caption: Vec<RichTextSpan>,
    },
    LinkPreview {
        url: String,
    },
    ChildPage {
        title: String,
    },
    ChildDatabase {
        title: String,
    },
    ColumnList,
    Column,
    SyncedBlock {
        synced_from_block_id: Option<String>,
    },
    Equation {
        expression: String,
    },
    TableOfContents {
        color: NotionColor,
    },
    Button {
        rich_text: Vec<RichTextSpan>,
    },
    Unsupported {
        raw_type: String,
    },
}

impl Default for NotionBlockKind {
    fn default() -> Self {
        Self::Paragraph {
            rich_text: Vec::new(),
            color: NotionColor::Default,
        }
    }
}

/// A Notion block with optional recursively nested child blocks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionBlock {
    pub id: String,
    pub page_id: String,
    pub parent_block_id: Option<String>,
    pub block_type: String,
    pub has_children: bool,
    pub archived: bool,
    pub kind: NotionBlockKind,
    pub children: Vec<NotionBlock>,
}

impl NotionBlock {
    pub fn plain_text(&self) -> String {
        let mut out = match &self.kind {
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
            | NotionBlockKind::Code { rich_text, .. } => spans_plain_text(rich_text),
            NotionBlockKind::TableRow { cells } => cells
                .iter()
                .map(|c| spans_plain_text(c))
                .collect::<Vec<_>>()
                .join(" | "),
            NotionBlockKind::Image { url, caption, .. }
            | NotionBlockKind::Video { url, caption, .. }
            | NotionBlockKind::Audio { url, caption, .. } => {
                let cap = spans_plain_text(caption);
                if cap.is_empty() {
                    url.clone()
                } else {
                    cap
                }
            }
            NotionBlockKind::File { url, name, caption } => {
                let cap = spans_plain_text(caption);
                if let Some(n) = name {
                    n.clone()
                } else if !cap.is_empty() {
                    cap
                } else {
                    url.clone()
                }
            }
            NotionBlockKind::Pdf { url, caption }
            | NotionBlockKind::Bookmark { url, caption }
            | NotionBlockKind::Embed { url, caption } => {
                let cap = spans_plain_text(caption);
                if cap.is_empty() {
                    url.clone()
                } else {
                    format!("{cap} ({url})")
                }
            }
            NotionBlockKind::LinkPreview { url } => url.clone(),
            NotionBlockKind::ChildPage { title } | NotionBlockKind::ChildDatabase { title } => {
                title.clone()
            }
            NotionBlockKind::Equation { expression } => expression.clone(),
            NotionBlockKind::Divider => "---".to_string(),
            NotionBlockKind::TableOfContents { .. } => "Table of Contents".to_string(),
            NotionBlockKind::Button { rich_text } => {
                let text = spans_plain_text(rich_text);
                if text.trim().is_empty() {
                    "Button".to_string()
                } else {
                    text
                }
            }
            NotionBlockKind::Table { .. }
            | NotionBlockKind::ColumnList
            | NotionBlockKind::Column
            | NotionBlockKind::SyncedBlock { .. } => String::new(),
            NotionBlockKind::Unsupported { raw_type } => format!("[{raw_type}]"),
        };

        for child in &self.children {
            let ct = child.plain_text();
            if !ct.trim().is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&ct);
            }
        }
        out
    }
}

/// IDs of blocks that report children but carry none in this tree (document order).
pub fn incomplete_block_ids(blocks: &[NotionBlock]) -> Vec<String> {
    let mut out = Vec::new();
    incomplete_block_ids_rec(blocks, &mut out);
    out
}

fn incomplete_block_ids_rec(blocks: &[NotionBlock], out: &mut Vec<String>) {
    for blk in blocks {
        if blk.has_children
            && blk.children.is_empty()
            && !matches!(
                blk.block_type.as_str(),
                "child_page" | "child_database" | "unsupported"
            )
        {
            out.push(blk.id.clone());
        }
        incomplete_block_ids_rec(&blk.children, out);
    }
}
