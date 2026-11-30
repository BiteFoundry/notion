use serde_json::Value;

use crate::models::{spans_plain_text, NotionBlock, NotionBlockKind, NotionColor, RichTextSpan};

use super::entity_parse::{extract_media_url, parse_icon, parse_parent, parse_rich_text_array};

fn parse_text_or_structure_kind(
    block_type: &str,
    inner: Option<&Value>,
    color: NotionColor,
) -> Option<NotionBlockKind> {
    let rt = || parse_rich_text_array(inner.and_then(|i| i.get("rich_text")));
    let cap = || parse_rich_text_array(inner.and_then(|i| i.get("caption")));
    let bool_field = |key: &str, default: bool| {
        inner
            .and_then(|i| i.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };

    let kind = match block_type {
        "paragraph" => NotionBlockKind::Paragraph {
            rich_text: rt(),
            color,
        },
        "heading_1" => NotionBlockKind::Heading1 {
            rich_text: rt(),
            is_toggleable: bool_field("is_toggleable", false),
            color,
        },
        "heading_2" => NotionBlockKind::Heading2 {
            rich_text: rt(),
            is_toggleable: bool_field("is_toggleable", false),
            color,
        },
        "heading_3" => NotionBlockKind::Heading3 {
            rich_text: rt(),
            is_toggleable: bool_field("is_toggleable", false),
            color,
        },
        "bulleted_list_item" => NotionBlockKind::BulletedListItem {
            rich_text: rt(),
            color,
        },
        "numbered_list_item" => NotionBlockKind::NumberedListItem {
            rich_text: rt(),
            color,
        },
        "to_do" => NotionBlockKind::ToDo {
            rich_text: rt(),
            checked: bool_field("checked", false),
            color,
        },
        "toggle" => NotionBlockKind::Toggle {
            rich_text: rt(),
            color,
        },
        "callout" => NotionBlockKind::Callout {
            rich_text: rt(),
            icon: parse_icon(inner.and_then(|i| i.get("icon"))),
            color,
        },
        "quote" => NotionBlockKind::Quote {
            rich_text: rt(),
            color,
        },
        "divider" => NotionBlockKind::Divider,
        "code" => NotionBlockKind::Code {
            rich_text: rt(),
            language: inner
                .and_then(|i| i.get("language"))
                .and_then(Value::as_str)
                .unwrap_or("plain text")
                .to_string(),
            caption: cap(),
        },
        "table" => NotionBlockKind::Table {
            table_width: inner
                .and_then(|i| i.get("table_width"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            has_column_header: bool_field("has_column_header", true),
            has_row_header: bool_field("has_row_header", false),
        },
        "table_row" => {
            let cells = inner
                .and_then(|i| i.get("cells"))
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|cell| parse_rich_text_array(Some(cell)))
                        .collect()
                })
                .unwrap_or_default();
            NotionBlockKind::TableRow { cells }
        }
        "column_list" => NotionBlockKind::ColumnList,
        "column" => NotionBlockKind::Column,
        "synced_block" => NotionBlockKind::SyncedBlock {
            synced_from_block_id: inner
                .and_then(|i| i.get("synced_from"))
                .and_then(|s| s.get("block_id"))
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "equation" => NotionBlockKind::Equation {
            expression: inner
                .and_then(|i| i.get("expression"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        },
        "table_of_contents" => NotionBlockKind::TableOfContents { color },
        "button" => {
            let mut rich_text = parse_rich_text_array(
                inner.and_then(|i| i.get("rich_text").or_else(|| i.get("text"))),
            );
            if spans_plain_text(&rich_text).trim().is_empty() {
                if let Some(label) = inner
                    .and_then(|i| i.get("text").or_else(|| i.get("label")))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    rich_text = vec![RichTextSpan::plain(label)];
                } else {
                    rich_text = vec![RichTextSpan::plain("Button")];
                }
            }
            NotionBlockKind::Button { rich_text }
        }
        _ => return None,
    };
    Some(kind)
}

fn parse_media_or_link_kind(block_type: &str, inner: Option<&Value>) -> Option<NotionBlockKind> {
    let cap = || parse_rich_text_array(inner.and_then(|i| i.get("caption")));
    let str_field = |key: &str, default: &str| {
        inner
            .and_then(|i| i.get(key))
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };

    let kind = match block_type {
        "image" => {
            let (url, is_hosted) = extract_media_url(inner);
            NotionBlockKind::Image {
                url,
                caption: cap(),
                is_hosted,
            }
        }
        "video" => {
            let (url, is_hosted) = extract_media_url(inner);
            NotionBlockKind::Video {
                url,
                caption: cap(),
                is_hosted,
            }
        }
        "audio" => {
            let (url, is_hosted) = extract_media_url(inner);
            NotionBlockKind::Audio {
                url,
                caption: cap(),
                is_hosted,
            }
        }
        "file" => {
            let (url, _) = extract_media_url(inner);
            let name = inner
                .and_then(|i| i.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string);
            NotionBlockKind::File {
                url,
                name,
                caption: cap(),
            }
        }
        "pdf" => {
            let (url, _) = extract_media_url(inner);
            NotionBlockKind::Pdf {
                url,
                caption: cap(),
            }
        }
        "bookmark" => NotionBlockKind::Bookmark {
            url: str_field("url", ""),
            caption: cap(),
        },
        "embed" => NotionBlockKind::Embed {
            url: str_field("url", ""),
            caption: cap(),
        },
        "link_preview" => NotionBlockKind::LinkPreview {
            url: str_field("url", ""),
        },
        "child_page" => NotionBlockKind::ChildPage {
            title: str_field("title", "Untitled"),
        },
        "child_database" => NotionBlockKind::ChildDatabase {
            title: str_field("title", "Untitled Database"),
        },
        _ => return None,
    };
    Some(kind)
}

/// Parses a single Notion block JSON object into `NotionBlock`.
pub fn parse_notion_block(
    val: &Value,
    page_id: &str,
    parent_block_id: Option<&str>,
) -> NotionBlock {
    let id = val
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let block_type = val
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unsupported")
        .to_string();
    let has_children = val
        .get("has_children")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let archived = val
        .get("archived")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || val
            .get("in_trash")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let inner = val.get(&block_type);
    let color =
        NotionColor::from_notion_str(inner.and_then(|i| i.get("color")).and_then(Value::as_str));

    let kind = parse_text_or_structure_kind(block_type.as_str(), inner, color)
        .or_else(|| parse_media_or_link_kind(block_type.as_str(), inner))
        .unwrap_or_else(|| NotionBlockKind::Unsupported {
            raw_type: block_type.clone(),
        });

    let (parsed_parent_type, parsed_parent_id) = parse_parent(val.get("parent"));
    let resolved_page_id = if !page_id.trim().is_empty() {
        page_id.to_string()
    } else if parsed_parent_type == "page_id" {
        parsed_parent_id.clone().unwrap_or_default()
    } else {
        String::new()
    };
    let resolved_parent_block_id = parent_block_id.map(str::to_string).or_else(|| {
        if parsed_parent_type == "block_id" {
            parsed_parent_id
        } else {
            None
        }
    });

    let children = val
        .get("children")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| parse_notion_block(c, &resolved_page_id, Some(&id)))
                .collect()
        })
        .unwrap_or_default();

    NotionBlock {
        id,
        page_id: resolved_page_id,
        parent_block_id: resolved_parent_block_id,
        block_type,
        has_children,
        archived,
        kind,
        children,
    }
}
