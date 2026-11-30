use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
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

pub fn spans_plain_text(spans: &[RichTextSpan]) -> String {
    let mut out = String::new();
    for sp in spans {
        out.push_str(&sp.plain_text);
    }
    out
}
