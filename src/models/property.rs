use serde::{Deserialize, Serialize};

use super::NotionColor;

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
