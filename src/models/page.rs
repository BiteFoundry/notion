use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{NotionPropertySchema, NotionPropertyValue};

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
