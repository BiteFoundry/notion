//! Domain models for standalone `@bitefoundry/notion` — Pages, Blocks, Rich Text, Databases,
//! Comments, Workspaces, Search Hits, and Sync Events.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Canonical summary emitted when background polling is retrying after transient errors.
pub const POLL_RETRY_SUMMARY: &str = "retrying";

/// Notion's 10 canonical semantic colors (used for pills, callouts, and rich-text annotations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotionColor {
    #[default]
    Default,
    Gray,
    Brown,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Red,
}

impl NotionColor {
    pub fn from_notion_str(raw: Option<&str>) -> Self {
        let Some(s) = raw else {
            return Self::Default;
        };
        let base = s.trim().to_ascii_lowercase();
        let base = base.strip_suffix("_background").unwrap_or(&base);
        match base {
            "gray" | "grey" => Self::Gray,
            "brown" => Self::Brown,
            "orange" => Self::Orange,
            "yellow" => Self::Yellow,
            "green" => Self::Green,
            "blue" => Self::Blue,
            "purple" => Self::Purple,
            "pink" => Self::Pink,
            "red" => Self::Red,
            _ => Self::Default,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Gray => "gray",
            Self::Brown => "brown",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Red => "red",
        }
    }
}

/// Rich-text formatting annotations from the Notion API.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RichTextAnnotations {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
    pub code: bool,
    pub color: NotionColor,
    pub is_background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RichTextKind {
    #[default]
    Text,
    Mention {
        mention_type: String,
        target_id: Option<String>,
    },
    Equation {
        expression: String,
    },
}

/// A single styled Notion rich-text span.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RichTextSpan {
    pub plain_text: String,
    pub href: Option<String>,
    pub annotations: RichTextAnnotations,
    pub kind: RichTextKind,
}

impl RichTextSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            plain_text: text.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionUser {
    pub id: String,
    pub name: String,
    pub user_type: String,
    pub avatar_url: Option<String>,
    pub email: Option<String>,
    pub workspace_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionParent {
    /// `"workspace"`, `"page_id"`, `"database_id"`, or `"block_id"`.
    pub parent_type: String,
    pub id: Option<String>,
}

/// Select / multi-select / status pill option with canonical Notion color.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectOption {
    pub id: Option<String>,
    pub name: String,
    pub color: NotionColor,
}

/// Parsed Notion page property value (for database rows and page properties strips).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum NotionPropertyValue {
    Title(String),
    RichText(String),
    Status(Option<SelectOption>),
    Select(Option<SelectOption>),
    MultiSelect(Vec<SelectOption>),
    Date {
        start: Option<String>,
        end: Option<String>,
    },
    Checkbox(bool),
    Number(Option<f64>),
    People(Vec<String>),
    Url(Option<String>),
    Email(Option<String>),
    PhoneNumber(Option<String>),
    Files(Vec<String>),
    Relation(Vec<String>),
    Formula(String),
    Rollup(String),
    CreatedTime(String),
    LastEditedTime(String),
    UniqueId(String),
    Other(String),
}

impl NotionPropertyValue {
    pub fn to_plain_string(&self) -> String {
        match self {
            Self::Title(s)
            | Self::RichText(s)
            | Self::Formula(s)
            | Self::Rollup(s)
            | Self::CreatedTime(s)
            | Self::LastEditedTime(s)
            | Self::UniqueId(s)
            | Self::Other(s) => s.clone(),
            Self::Status(opt) | Self::Select(opt) => {
                opt.as_ref().map(|o| o.name.clone()).unwrap_or_default()
            }
            Self::MultiSelect(opts) => opts
                .iter()
                .map(|o| o.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Self::Date { start, end } => match (start.as_deref(), end.as_deref()) {
                (Some(s), Some(e)) => format!("{s} -> {e}"),
                (Some(s), None) => s.to_string(),
                _ => String::new(),
            },
            Self::Checkbox(b) => if *b { "true" } else { "false" }.to_string(),
            Self::Number(Some(n)) => {
                if n.fract() == 0.0 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n:.2}")
                }
            }
            Self::Number(None) => String::new(),
            Self::People(list) | Self::Files(list) | Self::Relation(list) => list.join(", "),
            Self::Url(v) | Self::Email(v) | Self::PhoneNumber(v) => v.clone().unwrap_or_default(),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Title(_) => "title",
            Self::RichText(_) => "rich_text",
            Self::Status(_) => "status",
            Self::Select(_) => "select",
            Self::MultiSelect(_) => "multi_select",
            Self::Date { .. } => "date",
            Self::Checkbox(_) => "checkbox",
            Self::Number(_) => "number",
            Self::People(_) => "people",
            Self::Url(_) => "url",
            Self::Email(_) => "email",
            Self::PhoneNumber(_) => "phone_number",
            Self::Files(_) => "files",
            Self::Relation(_) => "relation",
            Self::Formula(_) => "formula",
            Self::Rollup(_) => "rollup",
            Self::CreatedTime(_) => "created_time",
            Self::LastEditedTime(_) => "last_edited_time",
            Self::UniqueId(_) => "unique_id",
            Self::Other(_) => "other",
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Checkbox(_) => false,
            _ => self.to_plain_string().trim().is_empty(),
        }
    }
}

/// Database property schema column definition.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionPropertySchema {
    pub id: String,
    pub name: String,
    pub prop_type: String,
    pub options: Vec<SelectOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation_database_id: Option<String>,
}

/// Notion Page metadata + properties.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionPage {
    pub id: String,
    pub workspace_id: String,
    pub parent_type: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub cover_url: Option<String>,
    pub url: String,
    pub archived: bool,
    pub is_favorite: bool,
    pub properties: BTreeMap<String, NotionPropertyValue>,
    pub plain_text: String,
    pub created_time: Option<String>,
    pub last_edited_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_edited_by: Option<String>,
    pub synced_at: Option<String>,
}

impl NotionPage {
    pub fn display_icon(&self) -> &str {
        page_display_icon(self.icon.as_deref())
    }

    pub fn display_title(&self) -> &str {
        page_display_title(&self.title)
    }

    /// Concatenates property names and values for FTS5 search indexing.
    pub fn properties_summary(&self) -> String {
        let mut parts = Vec::new();
        for (k, v) in &self.properties {
            let s = v.to_plain_string();
            if !s.trim().is_empty() {
                parts.push(format!("{k}: {s}"));
            }
        }
        parts.join(" · ")
    }
}

fn page_semantic_fields(page: &NotionPage) -> impl PartialEq + '_ {
    let NotionPage {
        id,
        workspace_id,
        parent_type,
        parent_id,
        title,
        icon,
        cover_url,
        url,
        archived,
        properties,
        plain_text,
        created_time,
        last_edited_time,
        created_by,
        last_edited_by,
        is_favorite: _,
        synced_at: _,
    } = page;
    (
        (
            id,
            workspace_id,
            parent_type,
            parent_id,
            title,
            icon,
            cover_url,
            url,
            archived,
        ),
        (
            properties,
            plain_text,
            created_time,
            last_edited_time,
            created_by,
            last_edited_by,
        ),
    )
}

pub(crate) fn page_semantically_equal(a: &NotionPage, b: &NotionPage) -> bool {
    page_semantic_fields(a) == page_semantic_fields(b)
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

/// Page metadata used by the workspace tree and its recent-page search suggestions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionPageSummary {
    pub id: String,
    pub workspace_id: String,
    pub parent_type: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub url: String,
    pub archived: bool,
    pub is_favorite: bool,
    pub properties_summary: String,
    pub last_edited_time: Option<String>,
}

impl NotionPageSummary {
    pub fn display_title(&self) -> &str {
        page_display_title(&self.title)
    }

    pub fn display_icon(&self) -> &str {
        page_display_icon(self.icon.as_deref())
    }
}

impl From<&NotionPage> for NotionPageSummary {
    fn from(page: &NotionPage) -> Self {
        Self {
            id: page.id.clone(),
            workspace_id: page.workspace_id.clone(),
            parent_type: page.parent_type.clone(),
            parent_id: page.parent_id.clone(),
            title: page.title.clone(),
            icon: page.icon.clone(),
            url: page.url.clone(),
            archived: page.archived,
            is_favorite: page.is_favorite,
            properties_summary: page.properties_summary(),
            last_edited_time: page.last_edited_time.clone(),
        }
    }
}

fn page_display_title(title: &str) -> &str {
    let title = title.trim();
    if title.is_empty() {
        "Untitled"
    } else {
        title
    }
}

fn page_display_icon(icon: Option<&str>) -> &str {
    icon.filter(|s| !s.trim().is_empty()).unwrap_or("📄")
}

/// Notion Database metadata + property schema.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionDatabase {
    pub id: String,
    pub workspace_id: String,
    pub parent_type: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub description: String,
    pub schema: BTreeMap<String, NotionPropertySchema>,
    pub url: String,
    pub archived: bool,
    pub is_favorite: bool,
    pub last_edited_time: Option<String>,
    pub synced_at: Option<String>,
}

impl NotionDatabase {
    pub fn display_icon(&self) -> &str {
        self.icon
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("🗂")
    }

    pub fn display_title(&self) -> &str {
        let t = self.title.trim();
        if t.is_empty() {
            "Untitled Database"
        } else {
            t
        }
    }

    /// Finds the primary grouping property for Kanban Board view (`status` first, else first `select`).
    pub fn board_group_property(&self) -> Option<&NotionPropertySchema> {
        self.schema
            .values()
            .find(|s| s.prop_type == "status")
            .or_else(|| self.schema.values().find(|s| s.prop_type == "select"))
    }
}

/// Core Notion block variants faithfully covering Notion's block grammar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

pub fn spans_plain_text(spans: &[RichTextSpan]) -> String {
    let mut out = String::new();
    for sp in spans {
        out.push_str(&sp.plain_text);
    }
    out
}

/// Notion comment on a page or discussion thread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionComment {
    pub id: String,
    pub page_id: String,
    pub discussion_id: String,
    pub author: String,
    pub body: String,
    pub rich_text: Vec<RichTextSpan>,
    pub created_time: String,
}

/// Embedded image/file media reference inside a Notion page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotionMediaRef {
    pub block_id: String,
    pub url: String,
    pub display_name: String,
    pub mime_type: String,
    pub is_image: bool,
}

/// Complete page detail: metadata + block tree + comments + markdown + media refs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionPageDetail {
    pub page: NotionPage,
    pub blocks: Vec<NotionBlock>,
    pub comments: Vec<NotionComment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments_error: Option<String>,
    pub markdown: String,
    pub media: Vec<NotionMediaRef>,
}

impl NotionPageDetail {
    /// Compact detail: identifiers, Markdown body, what was left out, and how to get it.
    pub(crate) fn compact(
        &self,
        hint: String,
        comments_state: &str,
        comments_count: Option<usize>,
        comments_error: Option<&str>,
    ) -> Value {
        let fields: Vec<String> = serde_json::to_value(&self.page)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .map(|map| {
                map.keys()
                    .filter(|k| {
                        !matches!(
                            k.as_str(),
                            "id" | "title" | "last_edited_time" | "properties"
                        )
                    })
                    .map(|k| format!("page.{k}"))
                    .collect()
            })
            .unwrap_or_default();
        let populated_properties: Vec<Value> = self
            .page
            .properties
            .iter()
            .filter(|(_, val)| !val.is_empty())
            .map(|(name, val)| {
                serde_json::json!({
                    "name": name,
                    "type": val.type_name(),
                })
            })
            .collect();
        let mut out = serde_json::Map::new();
        out.insert("id".into(), serde_json::json!(self.page.id));
        out.insert("title".into(), serde_json::json!(self.page.title));
        out.insert(
            "last_edited_time".into(),
            serde_json::json!(self.page.last_edited_time),
        );
        out.insert("markdown".into(), serde_json::json!(self.markdown));
        out.insert(
            "incomplete_blocks".into(),
            serde_json::json!(incomplete_block_ids(&self.blocks)),
        );
        out.insert("comments_state".into(), serde_json::json!(comments_state));
        if let Some(err) = comments_error {
            out.insert("comments_error".into(), serde_json::json!(err));
        }
        out.insert(
            "omitted".into(),
            serde_json::json!({
                "blocks": self.blocks.len(),
                "comments": comments_count,
                "media": self.media.len(),
                "fields": fields,
                "properties": populated_properties,
            }),
        );
        out.insert("hint".into(), serde_json::json!(hint));
        Value::Object(out)
    }

    /// Returns `(needs_blocks, needs_comments)` for a selective `fields` request so callers can
    /// avoid fetching blocks or up to 2,000 live comments when not requested.
    pub(crate) fn requested_fields_needs(fields: &[String]) -> (bool, bool) {
        let mut needs_blocks = false;
        let mut needs_comments = false;
        for raw in fields {
            let norm = raw.trim().to_ascii_lowercase();
            let key = norm.strip_prefix("page.").unwrap_or(&norm);
            match key {
                "comments" | "comments_error" | "comments_has_more" => {
                    needs_comments = true;
                }
                "blocks" | "markdown" | "body_markdown" | "plain_text" | "media"
                | "incomplete_blocks" => {
                    needs_blocks = true;
                }
                _ => {}
            }
        }
        (needs_blocks, needs_comments)
    }

    /// Projects only the requested standard fields and/or dynamic page properties (case-insensitive).
    /// Unrecognized field/property names are returned under `missing_fields`.
    pub(crate) fn project_fields(
        &self,
        requested: &[String],
        comments_has_more: Option<bool>,
    ) -> Value {
        let mut out = serde_json::Map::new();
        out.insert("id".into(), serde_json::json!(self.page.id));
        out.insert("title".into(), serde_json::json!(self.page.title));

        let mut all_properties = false;
        let mut selected_properties = serde_json::Map::new();
        let mut missing_fields: Vec<String> = Vec::new();

        let lookup_property = |needle: &str| -> Option<(&String, &NotionPropertyValue)> {
            if let Some(entry) = self.page.properties.get_key_value(needle) {
                return Some(entry);
            }
            let lower = needle.to_lowercase();
            self.page
                .properties
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(needle) || k.to_lowercase() == lower)
        };

        for raw in requested {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();

            // Explicit `properties.<Name>` or `page.properties.<Name>` always targets dynamic properties.
            let explicit_prop_prefix_len = if lower.starts_with("page.properties.") {
                Some("page.properties.".len())
            } else if lower.starts_with("properties.") {
                Some("properties.".len())
            } else {
                None
            };
            if let Some(prefix_len) = explicit_prop_prefix_len {
                let prop_needle = trimmed[prefix_len..].trim();
                if let Some((actual_name, prop_val)) = lookup_property(prop_needle) {
                    selected_properties.insert(
                        actual_name.clone(),
                        serde_json::to_value(prop_val).unwrap_or(Value::Null),
                    );
                } else if !missing_fields.iter().any(|m| m == trimmed) {
                    missing_fields.push(trimmed.to_string());
                }
                continue;
            }

            let std_key = lower.strip_prefix("page.").unwrap_or(&lower);
            match std_key {
                "id" | "title" => {}
                "workspace_id" => {
                    out.insert(
                        "workspace_id".into(),
                        serde_json::json!(self.page.workspace_id),
                    );
                }
                "url" => {
                    out.insert("url".into(), serde_json::json!(self.page.url));
                }
                "parent" => {
                    out.insert(
                        "parent".into(),
                        serde_json::json!({
                            "parent_type": self.page.parent_type,
                            "parent_id": self.page.parent_id,
                        }),
                    );
                }
                "parent_type" => {
                    out.insert(
                        "parent_type".into(),
                        serde_json::json!(self.page.parent_type),
                    );
                }
                "parent_id" => {
                    out.insert("parent_id".into(), serde_json::json!(self.page.parent_id));
                }
                "icon" => {
                    out.insert("icon".into(), serde_json::json!(self.page.icon));
                }
                "cover_url" | "cover" => {
                    out.insert("cover_url".into(), serde_json::json!(self.page.cover_url));
                }
                "archived" => {
                    out.insert("archived".into(), serde_json::json!(self.page.archived));
                }
                "is_favorite" => {
                    out.insert(
                        "is_favorite".into(),
                        serde_json::json!(self.page.is_favorite),
                    );
                }
                "created_time" => {
                    out.insert(
                        "created_time".into(),
                        serde_json::json!(self.page.created_time),
                    );
                }
                "last_edited_time" => {
                    out.insert(
                        "last_edited_time".into(),
                        serde_json::json!(self.page.last_edited_time),
                    );
                }
                "created_by" => {
                    out.insert("created_by".into(), serde_json::json!(self.page.created_by));
                }
                "last_edited_by" => {
                    out.insert(
                        "last_edited_by".into(),
                        serde_json::json!(self.page.last_edited_by),
                    );
                }
                "synced_at" => {
                    out.insert("synced_at".into(), serde_json::json!(self.page.synced_at));
                }
                "properties" => {
                    all_properties = true;
                }
                "blocks" => {
                    out.insert("blocks".into(), serde_json::json!(self.blocks));
                }
                "incomplete_blocks" => {
                    out.insert(
                        "incomplete_blocks".into(),
                        serde_json::json!(incomplete_block_ids(&self.blocks)),
                    );
                }
                "markdown" => {
                    out.insert("markdown".into(), serde_json::json!(self.markdown));
                }
                "body_markdown" => {
                    out.insert("body_markdown".into(), serde_json::json!(self.markdown));
                }
                "plain_text" => {
                    out.insert("plain_text".into(), serde_json::json!(self.page.plain_text));
                }
                "media" => {
                    out.insert("media".into(), serde_json::json!(self.media));
                }
                "comments" => {
                    let visible_len = self
                        .comments
                        .len()
                        .min(crate::notion::DETAIL_COMMENTS_LIMIT);
                    out.insert(
                        "comments".into(),
                        serde_json::json!(&self.comments[..visible_len]),
                    );
                    if let Some(has_more) = comments_has_more {
                        out.insert("comments_has_more".into(), serde_json::json!(has_more));
                    }
                    if let Some(err) = &self.comments_error {
                        out.insert("comments_error".into(), serde_json::json!(err));
                    }
                }
                "comments_error" => {
                    out.insert(
                        "comments_error".into(),
                        serde_json::json!(self.comments_error),
                    );
                }
                "comments_has_more" => {
                    out.insert(
                        "comments_has_more".into(),
                        serde_json::json!(comments_has_more.unwrap_or(false)),
                    );
                }
                _ => {
                    if let Some((actual_name, prop_val)) = lookup_property(trimmed) {
                        selected_properties.insert(
                            actual_name.clone(),
                            serde_json::to_value(prop_val).unwrap_or(Value::Null),
                        );
                    } else if !missing_fields.iter().any(|m| m == trimmed) {
                        missing_fields.push(trimmed.to_string());
                    }
                }
            }
        }

        if all_properties {
            out.insert(
                "properties".into(),
                serde_json::to_value(&self.page.properties)
                    .unwrap_or_else(|_| serde_json::json!({})),
            );
        } else if !selected_properties.is_empty() {
            out.insert("properties".into(), Value::Object(selected_properties));
        }

        if !missing_fields.is_empty() {
            out.insert("missing_fields".into(), serde_json::json!(missing_fields));
        }

        Value::Object(out)
    }

    /// Full detail plus the computed `incomplete_blocks` and the `comments_has_more` keys.
    /// Serializes at most `DETAIL_COMMENTS_LIMIT` (2,000) comments without cloning so any
    /// 2,001st lookahead entry remains internal/cached.
    pub(crate) fn full_json(&self, comments_has_more: bool) -> Value {
        #[derive(Serialize)]
        struct FullPageDetailView<'a> {
            page: &'a NotionPage,
            blocks: &'a [NotionBlock],
            comments: &'a [NotionComment],
            #[serde(skip_serializing_if = "Option::is_none")]
            comments_error: &'a Option<String>,
            markdown: &'a str,
            media: &'a [NotionMediaRef],
            incomplete_blocks: Vec<String>,
            comments_has_more: bool,
        }

        let visible_len = self
            .comments
            .len()
            .min(crate::notion::DETAIL_COMMENTS_LIMIT);
        let view = FullPageDetailView {
            page: &self.page,
            blocks: &self.blocks,
            comments: &self.comments[..visible_len],
            comments_error: &self.comments_error,
            markdown: &self.markdown,
            media: &self.media,
            incomplete_blocks: incomplete_block_ids(&self.blocks),
            comments_has_more,
        };
        serde_json::to_value(view).unwrap_or_else(|_| serde_json::json!({}))
    }
}

/// Search hit returned by SQLite FTS5 / LIKE fallback or remote Notion search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotionSearchHit {
    pub id: String,
    pub workspace_id: String,
    /// `"page"` or `"database"`.
    pub item_type: String,
    pub title: String,
    pub icon: Option<String>,
    pub snippet: String,
    pub url: String,
    pub last_edited_time: Option<String>,
}

/// Result returned by `notion download` CLI and `download_media` MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedMedia {
    pub ok: bool,
    pub path: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub is_image: bool,
}

/// Inline image staging metadata (used by composer clipboard paste).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImageUpload {
    pub temp_id: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
}

/// Database view mode in the Notion TUI (`1 Table`, `2 Board`, `3 List`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseViewMode {
    #[default]
    Table,
    Board,
    List,
}

impl DatabaseViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::Board => "Board",
            Self::List => "List",
        }
    }
}

/// Database sort mode in TUI (`s` cycles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseSortMode {
    #[default]
    LastEditedDesc,
    LastEditedAsc,
    TitleAsc,
    TitleDesc,
    StatusAsc,
}

impl DatabaseSortMode {
    pub fn next(self) -> Self {
        match self {
            Self::LastEditedDesc => Self::LastEditedAsc,
            Self::LastEditedAsc => Self::TitleAsc,
            Self::TitleAsc => Self::TitleDesc,
            Self::TitleDesc => Self::StatusAsc,
            Self::StatusAsc => Self::LastEditedDesc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastEditedDesc => "Edited ↓",
            Self::LastEditedAsc => "Edited ↑",
            Self::TitleAsc => "Title A-Z",
            Self::TitleDesc => "Title Z-A",
            Self::StatusAsc => "Status",
        }
    }
}

/// Events published by the background sync engine / IPC daemon to the TUI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum CoreEvent {
    ProfileLoaded(NotionUser),
    WorkspaceTreeUpdated {
        workspace_id: String,
        pages: Vec<NotionPageSummary>,
        databases: Vec<NotionDatabase>,
    },
    PageDetailUpdated(Box<NotionPageDetail>),
    DatabaseRowsUpdated {
        database_id: String,
        database: Option<NotionDatabase>,
        rows: Vec<NotionPage>,
        /// The database has more rows than `rows` holds. Absent in events from older daemons.
        #[serde(default)]
        rows_truncated: bool,
    },
    CommentsUpdated {
        page_id: String,
        comments: Vec<NotionComment>,
    },
    SyncStateChanged {
        busy: bool,
        summary: String,
    },
    SyncError(String),
}

/// Result of checking or applying a GitHub Release self-update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub updated: bool,
    pub binary_path: PathBuf,
}

/// Normalizes a Notion UUID (with or without dashes) into canonical hyphenated lowercase form when 32 hex chars.
pub fn normalize_notion_id(raw: &str) -> String {
    let trimmed = raw.trim();
    let hex_only: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    if hex_only.len() == 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        format!(
            "{}-{}-{}-{}-{}",
            &hex_only[0..8],
            &hex_only[8..12],
            &hex_only[12..16],
            &hex_only[16..20],
            &hex_only[20..32]
        )
    } else {
        trimmed.to_string()
    }
}

/// Splits a Notion URL into its path and query parts (fragment dropped); `None` for other hosts.
fn notion_url_path_and_query(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    if !trimmed.contains("notion.so") && !trimmed.contains("notion.site") {
        return None;
    }
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed);
    Some(no_frag.split_once('?').unwrap_or((no_frag, "")))
}

/// Reads the ID at the end of one URL path segment: `Title-<32hex>`, a bare `<32hex>`,
/// or a hyphenated UUID with or without a title slug (`Title-8-4-4-4-12`).
///
/// The ID is matched as whole hyphen-separated tokens, so letters of a title slug that happen
/// to be hex digits are never absorbed into a shorter, malformed ID.
fn id_from_segment(seg: &str) -> Option<String> {
    let tokens: Vec<&str> = seg.split('-').collect();
    let last = tokens.last().copied().unwrap_or("");
    let hex_only: String = last.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex_only.len() == 32 {
        return Some(normalize_notion_id(&hex_only));
    }
    const UUID_GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    if tokens.len() < UUID_GROUPS.len() {
        return None;
    }
    let tail = &tokens[tokens.len() - UUID_GROUPS.len()..];
    let is_uuid = tail
        .iter()
        .zip(UUID_GROUPS)
        .all(|(tok, len)| tok.len() == len && tok.chars().all(|c| c.is_ascii_hexdigit()));
    is_uuid.then(|| normalize_notion_id(&tail.concat()))
}

/// Extracts the Notion 32-hex page/database ID from the path of a `notion.so` URL if provided.
///
/// Query parameters are ignored, so for a peek URL (`<database>?v=<view>&p=<row>`) this returns
/// the database. Page commands use [`extract_page_id_from_notion_url`].
pub fn extract_id_from_notion_url(input: &str) -> Option<String> {
    let (path, _query) = notion_url_path_and_query(input)?;
    let last_seg = path.rsplit('/').find(|seg| !seg.is_empty())?;
    id_from_segment(last_seg)
}

/// Like [`extract_id_from_notion_url`], but a valid `p=<id>` query parameter (the page opened
/// in side or center peek) wins over the path. `v=` (view) and `pvs=` are never returned.
pub fn extract_page_id_from_notion_url(input: &str) -> Option<String> {
    let (_path, query) = notion_url_path_and_query(input)?;
    let peeked = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(key, _)| *key == "p")
        .find_map(|(_, value)| {
            let compact: String = value.chars().filter(|c| *c != '-').collect();
            (compact.len() == 32 && compact.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| normalize_notion_id(&compact))
        });
    peeked.or_else(|| extract_id_from_notion_url(input))
}

/// Compares two byte strings without stopping at the first difference (for secrets and API keys).
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Structured application error carrying a machine-readable code and optional details.
#[derive(Debug, Clone)]
pub struct CodedError {
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl std::fmt::Display for CodedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodedError {}

pub fn coded(code: &'static str, msg: impl Into<String>) -> anyhow::Error {
    CodedError {
        code,
        message: msg.into(),
        details: None,
    }
    .into()
}

pub fn coded_with_details(
    code: &'static str,
    msg: impl Into<String>,
    details: Value,
) -> anyhow::Error {
    CodedError {
        code,
        message: msg.into(),
        details: Some(details),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_extract_notion_ids() {
        assert_eq!(
            normalize_notion_id("1234567890abcdef1234567890abcdef"),
            "12345678-90ab-cdef-1234-567890abcdef"
        );
        assert_eq!(
            normalize_notion_id("12345678-90AB-CDEF-1234-567890ABCDEF"),
            "12345678-90ab-cdef-1234-567890abcdef"
        );
        assert_eq!(
            extract_id_from_notion_url(
                "https://www.notion.so/acme/Project-Spec-1234567890abcdef1234567890abcdef?pvs=4"
            ),
            Some("12345678-90ab-cdef-1234-567890abcdef".to_string())
        );
    }

    #[test]
    fn test_extract_id_peek_trailing_slash_and_hyphenated() {
        const A: &str = "1234567890abcdef1234567890abcdef";
        const B: &str = "abcdefabcdefabcdefabcdefabcdef12";
        const V: &str = "00000000000000000000000000000099";
        let a = Some("12345678-90ab-cdef-1234-567890abcdef".to_string());
        let b = Some("abcdefab-cdef-abcd-efab-cdefabcdef12".to_string());

        // (input, path ID, page ID)
        let cases: Vec<(String, Option<String>, Option<String>)> = vec![
            (
                format!("https://www.notion.so/acme/Spec-{A}?pvs=4"),
                a.clone(),
                a.clone(),
            ),
            (
                format!("https://www.notion.so/acme/Spec-{A}/"),
                a.clone(),
                a.clone(),
            ),
            (
                "https://www.notion.so/12345678-90ab-cdef-1234-567890abcdef".to_string(),
                a.clone(),
                a.clone(),
            ),
            (
                "https://www.notion.so/acme/Spec-12345678-90ab-cdef-1234-567890abcdef#block"
                    .to_string(),
                a.clone(),
                a.clone(),
            ),
            (
                format!("https://www.notion.so/{A}?v={V}&p={B}&pm=s"),
                a.clone(),
                b.clone(),
            ),
            (
                format!("https://www.notion.so/{A}?v={V}&p=abcdefab-cdef-abcd-efab-cdefabcdef12"),
                a.clone(),
                b.clone(),
            ),
            (
                format!("https://www.notion.so/{A}?p=not-an-id"),
                a.clone(),
                a.clone(),
            ),
            (
                format!("https://www.notion.so/{A}?v={V}"),
                a.clone(),
                a.clone(),
            ),
            // `pvs=` and other keys ending in "p" are not the peek parameter.
            (
                format!("https://www.notion.so/{A}?pvs={B}&xp={B}"),
                a.clone(),
                a.clone(),
            ),
            // A slug that itself ends in hex characters still yields the last 32.
            (
                format!("https://www.notion.so/acme/Decade-abc-{A}"),
                a.clone(),
                a.clone(),
            ),
            // Scheme-less input keeps working.
            (format!("notion.so/acme/Spec-{A}"), a.clone(), a.clone()),
            (format!("https://example.com/{A}"), None, None),
            ("https://www.notion.so/acme/".to_string(), None, None),
            ("https://www.notion.so".to_string(), None, None),
            (
                format!("https://www.notion.so/Spec-{}", &A[..31]),
                None,
                None,
            ),
        ];
        for (input, path_id, page_id) in cases {
            assert_eq!(extract_id_from_notion_url(&input), path_id, "path: {input}");
            assert_eq!(
                extract_page_id_from_notion_url(&input),
                page_id,
                "page: {input}"
            );
        }
    }

    #[test]
    fn test_database_rows_event_without_truncation_flag_parses() {
        let json = r#"{"type":"database_rows_updated","data":{"database_id":"db-1","database":null,"rows":[]}}"#;
        match serde_json::from_str::<CoreEvent>(json).unwrap() {
            CoreEvent::DatabaseRowsUpdated { rows_truncated, .. } => assert!(!rows_truncated),
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn test_constant_time_eq() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret1"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn test_notion_color_parsing() {
        assert_eq!(
            NotionColor::from_notion_str(Some("blue")),
            NotionColor::Blue
        );
        assert_eq!(
            NotionColor::from_notion_str(Some("yellow_background")),
            NotionColor::Yellow
        );
        assert_eq!(NotionColor::from_notion_str(None), NotionColor::Default);
    }

    #[test]
    fn compact_lists_omissions_and_hint() {
        let block = |id: &str| NotionBlock {
            id: id.into(),
            block_type: "paragraph".into(),
            ..Default::default()
        };
        let comment = |id: &str| NotionComment {
            id: id.into(),
            page_id: "p1".into(),
            body: "ignored".into(),
            ..Default::default()
        };
        let detail = NotionPageDetail {
            page: NotionPage {
                id: "p1".into(),
                title: "Spec".into(),
                last_edited_time: Some("2026-11-01T00:00:00.000Z".into()),
                ..Default::default()
            },
            blocks: vec![block("b1"), block("b2")],
            comments: vec![comment("c1"), comment("c2"), comment("c3")],
            comments_error: Some("ignored".into()),
            markdown: "hello".into(),
            media: Vec::new(),
        };

        let cached = detail.compact("H".into(), "cached", Some(1), None);
        assert_eq!(cached["omitted"]["blocks"], 2);
        assert_eq!(cached["omitted"]["comments"], 1);
        assert_eq!(cached["omitted"]["media"], 0);
        assert_eq!(cached["comments_state"], "cached");
        assert!(cached.get("comments_error").is_none());
        let fields: Vec<&str> = cached["omitted"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(!fields.contains(&"page.properties"));
        assert!(!fields.contains(&"page.id"));
        assert_eq!(cached["omitted"]["properties"], serde_json::json!([]));
        assert_eq!(cached["hint"], "H");

        let failed = detail.compact("H".into(), "failed", None, Some("E"));
        assert!(failed["omitted"]["comments"].is_null());
        assert_eq!(failed["comments_state"], "failed");
        assert_eq!(failed["comments_error"], "E");

        let not_fetched = detail.compact("H".into(), "not_fetched", None, None);
        assert!(not_fetched["omitted"]["comments"].is_null());
        assert_eq!(not_fetched["comments_state"], "not_fetched");
        assert!(not_fetched.get("comments_error").is_none());
        assert!(not_fetched.get("comments_has_more").is_none());
    }

    #[test]
    fn compact_surfaces_populated_properties_and_project_fields_selects_cleanly() {
        let mut props = BTreeMap::new();
        props.insert(
            "Status".into(),
            NotionPropertyValue::Status(Some(SelectOption {
                id: Some("s1".into()),
                name: "In Progress".into(),
                color: NotionColor::Blue,
            })),
        );
        props.insert(
            "Acceptance Criteria".into(),
            NotionPropertyValue::RichText("Must pass all unit tests".into()),
        );
        props.insert(
            "Empty Notes".into(),
            NotionPropertyValue::RichText(String::new()),
        );
        props.insert("Empty Url".into(), NotionPropertyValue::Url(None));
        props.insert("Done".into(), NotionPropertyValue::Checkbox(false));

        let detail = NotionPageDetail {
            page: NotionPage {
                id: "p-spec".into(),
                title: "Feature Spec".into(),
                url: "https://www.notion.so/p-spec".into(),
                parent_type: "database_id".into(),
                parent_id: Some("db-1".into()),
                created_time: Some("2026-01-01T00:00:00Z".into()),
                last_edited_time: Some("2026-11-01T00:00:00Z".into()),
                created_by: Some("Alice".into()),
                last_edited_by: Some("Bob".into()),
                properties: props,
                ..Default::default()
            },
            markdown: "## Body\nHello".into(),
            ..Default::default()
        };

        let compact = detail.compact("hint".into(), "not_fetched", None, None);
        // Sorted by name, empty properties filtered out.
        assert_eq!(
            compact["omitted"]["properties"],
            serde_json::json!([
                { "name": "Acceptance Criteria", "type": "rich_text" },
                { "name": "Done", "type": "checkbox" },
                { "name": "Status", "type": "status" }
            ])
        );

        // Requesting dynamic properties (case-insensitive + properties. prefix) + standard fields + missing
        let projected = detail.project_fields(
            &[
                "acceptance criteria".into(),
                "properties.Status".into(),
                "url".into(),
                "parent".into(),
                "created_by".into(),
                "last_edited_by".into(),
                "body_markdown".into(),
                "Does Not Exist".into(),
            ],
            None,
        );
        assert_eq!(projected["id"], "p-spec");
        assert_eq!(projected["title"], "Feature Spec");
        assert_eq!(projected["url"], "https://www.notion.so/p-spec");
        assert_eq!(
            projected["parent"],
            serde_json::json!({ "parent_type": "database_id", "parent_id": "db-1" })
        );
        assert_eq!(projected["created_by"], "Alice");
        assert_eq!(projected["last_edited_by"], "Bob");
        assert_eq!(projected["body_markdown"], "## Body\nHello");
        assert_eq!(
            projected["properties"]["Acceptance Criteria"]["value"],
            "Must pass all unit tests"
        );
        assert_eq!(
            projected["properties"]["Status"]["value"]["name"],
            "In Progress"
        );
        assert!(projected["properties"].get("Done").is_none());
        assert_eq!(
            projected["missing_fields"],
            serde_json::json!(["Does Not Exist"])
        );
        assert!(projected.get("comments").is_none());
        assert!(projected.get("blocks").is_none());

        // Needs analysis: properties-only needs neither blocks nor comments.
        assert_eq!(
            NotionPageDetail::requested_fields_needs(&[
                "Acceptance Criteria".into(),
                "Status".into(),
                "url".into(),
                "created_by".into()
            ]),
            (false, false)
        );
        assert_eq!(
            NotionPageDetail::requested_fields_needs(&["body_markdown".into(), "Status".into()]),
            (true, false)
        );
        assert_eq!(
            NotionPageDetail::requested_fields_needs(&["comments".into()]),
            (false, true)
        );
    }

    #[test]
    fn full_json_caps_serialized_comments_at_detail_limit_without_mutating_detail() {
        let make_comments = |n: usize| -> Vec<NotionComment> {
            (0..n)
                .map(|i| NotionComment {
                    id: format!("c-{i}"),
                    page_id: "p1".into(),
                    body: format!("body-{i}"),
                    ..Default::default()
                })
                .collect()
        };

        let exact_detail = NotionPageDetail {
            page: NotionPage {
                id: "p1".into(),
                title: "Exact 2000".into(),
                ..Default::default()
            },
            comments: make_comments(crate::notion::DETAIL_COMMENTS_LIMIT),
            ..Default::default()
        };
        let exact_json = exact_detail.full_json(false);
        assert_eq!(
            exact_json["comments"].as_array().unwrap().len(),
            crate::notion::DETAIL_COMMENTS_LIMIT
        );
        assert_eq!(exact_json["comments_has_more"], false);
        assert_eq!(exact_json["incomplete_blocks"], serde_json::json!([]));
        assert!(exact_json.get("comments_error").is_none());

        let partial_detail = NotionPageDetail {
            page: NotionPage {
                id: "p2".into(),
                title: "Partial 2001".into(),
                ..Default::default()
            },
            comments: make_comments(crate::notion::DETAIL_COMMENTS_LIMIT + 1),
            ..Default::default()
        };
        let partial_json = partial_detail.full_json(true);
        let serialized = partial_json["comments"].as_array().unwrap();
        assert_eq!(serialized.len(), crate::notion::DETAIL_COMMENTS_LIMIT);
        assert_eq!(serialized.first().unwrap()["id"], "c-0");
        assert_eq!(serialized.last().unwrap()["id"], "c-1999");
        assert_eq!(partial_json["comments_has_more"], true);
        // The 2,001st lookahead entry remains intact on the in-memory detail.
        assert_eq!(
            partial_detail.comments.len(),
            crate::notion::DETAIL_COMMENTS_LIMIT + 1
        );
        assert_eq!(partial_detail.comments[2000].id, "c-2000");
    }
}
