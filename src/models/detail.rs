use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{incomplete_block_ids, NotionBlock, NotionPage, NotionPropertyValue, RichTextSpan};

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

enum StandardFieldMatch {
    Handled,
    AllProperties,
    Unknown,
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
                self.select_dynamic_property(
                    prop_needle,
                    trimmed,
                    &mut selected_properties,
                    &mut missing_fields,
                );
                continue;
            }

            let std_key = lower.strip_prefix("page.").unwrap_or(&lower);
            match self.insert_standard_field(std_key, &mut out, comments_has_more) {
                StandardFieldMatch::Handled => {}
                StandardFieldMatch::AllProperties => {
                    all_properties = true;
                }
                StandardFieldMatch::Unknown => {
                    self.select_dynamic_property(
                        trimmed,
                        trimmed,
                        &mut selected_properties,
                        &mut missing_fields,
                    );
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

    fn lookup_property(&self, needle: &str) -> Option<(&String, &NotionPropertyValue)> {
        if let Some(entry) = self.page.properties.get_key_value(needle) {
            return Some(entry);
        }
        let lower = needle.to_lowercase();
        self.page
            .properties
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(needle) || k.to_lowercase() == lower)
    }

    fn select_dynamic_property(
        &self,
        prop_needle: &str,
        raw_label: &str,
        selected_properties: &mut serde_json::Map<String, Value>,
        missing_fields: &mut Vec<String>,
    ) {
        if let Some((actual_name, prop_val)) = self.lookup_property(prop_needle) {
            selected_properties.insert(
                actual_name.clone(),
                serde_json::to_value(prop_val).unwrap_or(Value::Null),
            );
        } else if !missing_fields.iter().any(|m| m == raw_label) {
            missing_fields.push(raw_label.to_string());
        }
    }

    fn insert_standard_field(
        &self,
        std_key: &str,
        out: &mut serde_json::Map<String, Value>,
        comments_has_more: Option<bool>,
    ) -> StandardFieldMatch {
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
            "properties" => return StandardFieldMatch::AllProperties,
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
            _ => return StandardFieldMatch::Unknown,
        }
        StandardFieldMatch::Handled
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
