use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use serde_json::Value;

use crate::models::{
    spans_plain_text, NotionColor, NotionComment, NotionDatabase, NotionPage, NotionPropertySchema,
    NotionPropertyValue, RichTextAnnotations, RichTextKind, RichTextSpan,
};

use super::property_parse::{parse_property_value, parse_select_option};

/// Parses a Notion `rich_text` JSON array into typed `RichTextSpan` entries.
pub fn parse_rich_text_array(val: Option<&Value>) -> Vec<RichTextSpan> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter().map(parse_rich_text_item).collect()
}

fn parse_rich_text_item(item: &Value) -> RichTextSpan {
    let plain_text = item
        .get("plain_text")
        .and_then(Value::as_str)
        .or_else(|| {
            item.get("text")
                .and_then(|t| t.get("content"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            item.get("equation")
                .and_then(|e| e.get("expression"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default()
        .to_string();

    let href = item
        .get("href")
        .and_then(Value::as_str)
        .or_else(|| {
            item.get("text")
                .and_then(|t| t.get("link"))
                .and_then(|l| l.get("url"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);

    let ann = item.get("annotations");
    let raw_color = ann.and_then(|a| a.get("color")).and_then(Value::as_str);
    let annotations = RichTextAnnotations {
        bold: ann
            .and_then(|a| a.get("bold"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        italic: ann
            .and_then(|a| a.get("italic"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        strikethrough: ann
            .and_then(|a| a.get("strikethrough"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        underline: ann
            .and_then(|a| a.get("underline"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        code: ann
            .and_then(|a| a.get("code"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        color: NotionColor::from_notion_str(raw_color),
        is_background: raw_color.is_some_and(|c| c.ends_with("_background")),
    };

    let rt_type = item.get("type").and_then(Value::as_str).unwrap_or("text");
    let kind = match rt_type {
        "mention" => {
            let mention = item.get("mention");
            let mtype = mention
                .and_then(|m| m.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let target_id = mention
                .and_then(|m| m.get(&mtype))
                .and_then(|inner| inner.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            RichTextKind::Mention {
                mention_type: mtype,
                target_id,
            }
        }
        "equation" => {
            let expr = item
                .get("equation")
                .and_then(|e| e.get("expression"))
                .and_then(Value::as_str)
                .unwrap_or(&plain_text)
                .to_string();
            RichTextKind::Equation { expression: expr }
        }
        _ => RichTextKind::Text,
    };

    RichTextSpan {
        plain_text,
        href,
        annotations,
        kind,
    }
}

pub(super) fn parse_icon(val: Option<&Value>) -> Option<String> {
    let icon = val?;
    match icon.get("type").and_then(Value::as_str) {
        Some("emoji") => icon
            .get("emoji")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("external") => icon
            .get("external")
            .and_then(|e| e.get("url"))
            .and_then(Value::as_str)
            .map(|_| "🖼".to_string()),
        Some("file") => Some("🖼".to_string()),
        _ => None,
    }
}

fn parse_cover_url(val: Option<&Value>) -> Option<String> {
    let cover = val?;
    match cover.get("type").and_then(Value::as_str) {
        Some("external") => cover
            .get("external")
            .and_then(|e| e.get("url"))
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("file") => cover
            .get("file")
            .and_then(|f| f.get("url"))
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

pub fn parse_parent(val: Option<&Value>) -> (String, Option<String>) {
    let Some(parent) = val else {
        return ("workspace".to_string(), None);
    };
    let ptype = parent
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("workspace")
        .to_string();
    let pid = match ptype.as_str() {
        "page_id" => parent.get("page_id").and_then(Value::as_str),
        "database_id" => parent.get("database_id").and_then(Value::as_str),
        "block_id" => parent.get("block_id").and_then(Value::as_str),
        _ => None,
    }
    .map(str::to_string);
    (ptype, pid)
}

fn parse_user_ref(val: Option<&Value>) -> Option<String> {
    let u = val?;
    if let Some(s) = u.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    u.get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            u.get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
}

pub(super) fn extract_media_url(obj: Option<&Value>) -> (String, bool) {
    let Some(o) = obj else {
        return (String::new(), false);
    };
    match o.get("type").and_then(Value::as_str) {
        Some("file") => (
            o.get("file")
                .and_then(|f| f.get("url"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            true,
        ),
        Some("external") => (
            o.get("external")
                .and_then(|e| e.get("url"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            false,
        ),
        _ => (String::new(), false),
    }
}

/// Parses a Notion API `page` JSON object into `NotionPage`.
pub fn parse_notion_page(val: &Value, workspace_id: &str) -> Result<NotionPage> {
    let id = val
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Notion page JSON missing `id`"))?
        .to_string();
    let (parent_type, parent_id) = parse_parent(val.get("parent"));

    let mut properties = BTreeMap::new();
    let mut title = String::new();
    if let Some(props) = val.get("properties").and_then(Value::as_object) {
        for (name, pval) in props {
            let parsed = parse_property_value(pval);
            if let NotionPropertyValue::Title(ref t) = parsed {
                if title.is_empty() && !t.trim().is_empty() {
                    title = t.clone();
                }
            }
            properties.insert(name.clone(), parsed);
        }
    }
    if title.is_empty() {
        title = "Untitled".to_string();
    }

    Ok(NotionPage {
        id,
        workspace_id: workspace_id.to_string(),
        parent_type,
        parent_id,
        title,
        icon: parse_icon(val.get("icon")),
        cover_url: parse_cover_url(val.get("cover")),
        url: val
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        archived: val
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || val
                .get("in_trash")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        is_favorite: false,
        properties,
        plain_text: String::new(),
        created_time: val
            .get("created_time")
            .and_then(Value::as_str)
            .map(str::to_string),
        last_edited_time: val
            .get("last_edited_time")
            .and_then(Value::as_str)
            .map(str::to_string),
        created_by: parse_user_ref(val.get("created_by")),
        last_edited_by: parse_user_ref(val.get("last_edited_by")),
        synced_at: Some(chrono::Utc::now().to_rfc3339()),
    })
}

/// Parses a Notion API `database` JSON object into `NotionDatabase`.
pub fn parse_notion_database(val: &Value, workspace_id: &str) -> Result<NotionDatabase> {
    let id = val
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Notion database JSON missing `id`"))?
        .to_string();
    let (parent_type, parent_id) = parse_parent(val.get("parent"));
    let title = spans_plain_text(&parse_rich_text_array(val.get("title")));
    let description = spans_plain_text(&parse_rich_text_array(val.get("description")));

    let mut schema = BTreeMap::new();
    if let Some(props) = val.get("properties").and_then(Value::as_object) {
        for (name, pval) in props {
            let prop_type = pval
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("rich_text")
                .to_string();
            let options = match prop_type.as_str() {
                "status" => pval
                    .get("status")
                    .and_then(|s| s.get("options"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(parse_select_option).collect())
                    .unwrap_or_default(),
                "select" => pval
                    .get("select")
                    .and_then(|s| s.get("options"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(parse_select_option).collect())
                    .unwrap_or_default(),
                "multi_select" => pval
                    .get("multi_select")
                    .and_then(|s| s.get("options"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(parse_select_option).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let relation_database_id = if prop_type == "relation" {
                pval.get("relation")
                    .and_then(|r| r.get("database_id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
            } else {
                None
            };
            schema.insert(
                name.clone(),
                NotionPropertySchema {
                    id: pval
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or(name)
                        .to_string(),
                    name: name.clone(),
                    prop_type,
                    options,
                    relation_database_id,
                },
            );
        }
    }

    Ok(NotionDatabase {
        id,
        workspace_id: workspace_id.to_string(),
        parent_type,
        parent_id,
        title: if title.trim().is_empty() {
            "Untitled Database".to_string()
        } else {
            title
        },
        icon: parse_icon(val.get("icon")),
        description,
        schema,
        url: val
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        archived: val
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || val
                .get("in_trash")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        is_favorite: false,
        last_edited_time: val
            .get("last_edited_time")
            .and_then(Value::as_str)
            .map(str::to_string),
        synced_at: Some(chrono::Utc::now().to_rfc3339()),
    })
}

/// Parses a Notion API `comment` JSON object into `NotionComment`.
pub fn parse_notion_comment(val: &Value, page_id: &str) -> NotionComment {
    let rich_text = parse_rich_text_array(val.get("rich_text"));
    let body = spans_plain_text(&rich_text);
    let author = val
        .get("created_by")
        .and_then(|u| {
            u.get("name")
                .and_then(Value::as_str)
                .or_else(|| u.get("id").and_then(Value::as_str))
        })
        .unwrap_or("Notion User")
        .to_string();
    NotionComment {
        id: val
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        page_id: page_id.to_string(),
        discussion_id: val
            .get("discussion_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        author,
        body,
        rich_text,
        created_time: val
            .get("created_time")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    }
}
