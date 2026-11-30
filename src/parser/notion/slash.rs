use serde_json::{json, Value};
use unicode_segmentation::UnicodeSegmentation;

use super::{from_markdown::markdown_to_notion_blocks, inline_md::parse_inline_markdown_rich_text};

/// Parses Notion slash-style Quick Append input (`/h1`, `/h2`, `/h3`, `/todo`, `/callout`,
/// `/code`, `/quote`, `/toggle`, `/bullet`, `/num`, `/divider`, or plain Markdown).
pub fn parse_slash_command_blocks(input: &str) -> Vec<Value> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if let Some(rest) = trimmed.strip_prefix("/h1 ") {
        return vec![json!({
            "object": "block",
            "type": "heading_1",
            "heading_1": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/h2 ") {
        return vec![json!({
            "object": "block",
            "type": "heading_2",
            "heading_2": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/h3 ") {
        return vec![json!({
            "object": "block",
            "type": "heading_3",
            "heading_3": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/todo ") {
        return vec![json!({
            "object": "block",
            "type": "to_do",
            "to_do": {
                "rich_text": parse_inline_markdown_rich_text(rest.trim()),
                "checked": false
            }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/callout ") {
        let (icon, body) =
            split_leading_emoji(rest.trim()).unwrap_or(("💡".to_string(), rest.trim()));
        return vec![json!({
            "object": "block",
            "type": "callout",
            "callout": {
                "rich_text": parse_inline_markdown_rich_text(body.trim()),
                "icon": { "type": "emoji", "emoji": icon }
            }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/quote ") {
        return vec![json!({
            "object": "block",
            "type": "quote",
            "quote": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/toggle ") {
        return vec![json!({
            "object": "block",
            "type": "toggle",
            "toggle": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/bullet ") {
        return vec![json!({
            "object": "block",
            "type": "bulleted_list_item",
            "bulleted_list_item": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/num ") {
        return vec![json!({
            "object": "block",
            "type": "numbered_list_item",
            "numbered_list_item": { "rich_text": parse_inline_markdown_rich_text(rest.trim()) }
        })];
    }
    if trimmed == "/divider" || trimmed == "/hr" {
        return vec![json!({
            "object": "block",
            "type": "divider",
            "divider": {}
        })];
    }
    if let Some(rest) = trimmed.strip_prefix("/code") {
        let body = rest.trim_start();
        let (lang, code) = if let Some((first, after)) = body.split_once('\n') {
            (normalize_notion_code_lang(first.trim()), after.to_string())
        } else if let Some((first, after)) = body.split_once(' ') {
            if is_known_code_lang(first) {
                (normalize_notion_code_lang(first), after.to_string())
            } else {
                ("plain text".to_string(), body.to_string())
            }
        } else {
            ("plain text".to_string(), body.to_string())
        };
        return vec![json!({
            "object": "block",
            "type": "code",
            "code": {
                "rich_text": [{ "type": "text", "text": { "content": code } }],
                "language": lang
            }
        })];
    }

    markdown_to_notion_blocks(trimmed)
}

pub(crate) fn strip_numbered_prefix(s: &str) -> Option<&str> {
    let dot_idx = s.find(". ")?;
    if dot_idx == 0 || dot_idx > 4 {
        return None;
    }
    if s[..dot_idx].chars().all(|c| c.is_ascii_digit()) {
        Some(&s[dot_idx + 2..])
    } else {
        None
    }
}

fn is_emoji_scalar(ch: char) -> bool {
    let cp = ch as u32;
    (0x1F300..=0x1FAFF).contains(&cp)
        || (0x2600..=0x27BF).contains(&cp)
        || (0x1F000..=0x1F02F).contains(&cp)
        || (0x1F0A0..=0x1F0FF).contains(&cp)
        || matches!(
            cp,
            0x203C
                | 0x2049
                | 0x2122
                | 0x2139
                | 0x2194..=0x21AA
                | 0x231A..=0x231B
                | 0x2328
                | 0x23CF
                | 0x23E9..=0x23F3
                | 0x23F8..=0x23FA
                | 0x24C2
                | 0x25AA..=0x25AB
                | 0x25B6
                | 0x25C0
                | 0x25FB..=0x25FE
                | 0x2934..=0x2935
                | 0x2B05..=0x2B07
                | 0x2B1B..=0x2B1C
                | 0x2B50
                | 0x2B55
                | 0x3030
                | 0x303D
                | 0x3297
                | 0x3299
                | 0x1F170..=0x1F171
                | 0x1F17E..=0x1F17F
                | 0x1F18E
                | 0x1F191..=0x1F19A
                | 0x1F201..=0x1F202
                | 0x1F21A
                | 0x1F22F
                | 0x1F232..=0x1F23A
                | 0x1F250..=0x1F251
        )
}

fn is_regional_indicator(ch: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(ch as u32))
}

fn is_emoji_grapheme(grapheme: &str) -> bool {
    let mut chars = grapheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if is_regional_indicator(first) {
        return chars.next().is_some_and(is_regional_indicator);
    }
    if is_emoji_scalar(first) {
        return true;
    }
    if matches!(first, '0'..='9' | '#' | '*') && grapheme.contains('\u{20E3}') {
        return true;
    }
    false
}

pub(crate) fn split_leading_emoji(s: &str) -> Option<(String, &str)> {
    let grapheme = s.graphemes(true).next()?;
    if !is_emoji_grapheme(grapheme) {
        return None;
    }
    let rest = s[grapheme.len()..].trim_start();
    Some((grapheme.to_string(), rest))
}

fn is_known_code_lang(lang: &str) -> bool {
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "rust"
            | "rs"
            | "python"
            | "py"
            | "javascript"
            | "js"
            | "typescript"
            | "ts"
            | "bash"
            | "sh"
            | "shell"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "sql"
            | "go"
            | "java"
            | "c"
            | "cpp"
            | "html"
            | "css"
            | "markdown"
            | "md"
            | "diff"
            | "powershell"
    )
}

pub(super) fn normalize_notion_code_lang(lang: &str) -> String {
    match lang.trim().to_ascii_lowercase().as_str() {
        "" | "text" | "txt" | "plain" => "plain text".to_string(),
        "rs" => "rust".to_string(),
        "py" => "python".to_string(),
        "js" => "javascript".to_string(),
        "ts" => "typescript".to_string(),
        "sh" | "zsh" => "shell".to_string(),
        "yml" => "yaml".to_string(),
        "md" => "markdown".to_string(),
        other => other.to_string(),
    }
}
