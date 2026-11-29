//! Pure UI leaf helpers shared across views, sidebar, action dispatch, and overlays.
//!
//! Kept free of `crate::ui::app`, `crate::ui::action`, `crate::ui::overlays`, and
//! `crate::ui::nav_pane` dependencies so all UI submodules depend strictly downward.

use bitefoundry_html::{sniff_content_kind, ContentKind};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Truncates `s` to fit within `max_w` terminal display columns, appending `…` when trimmed.
pub fn truncate_width(s: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if s.width() <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let budget = max_w.saturating_sub(1);
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Computes the scroll window offset that keeps `selected` centered inside `visible_rows`.
pub fn selection_offset(selected: usize, visible_rows: usize, total: usize) -> usize {
    if visible_rows == 0 || total <= visible_rows {
        return 0;
    }
    let half = visible_rows / 2;
    let max_off = total.saturating_sub(visible_rows);
    selected.saturating_sub(half).min(max_off)
}

pub(crate) fn is_html_code_language(language: &str) -> bool {
    let lower = language.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "html" | "xml" | "xhtml")
}

pub(crate) fn is_html_file_ref(url: &str, name: Option<&str>) -> bool {
    name.is_some_and(|n| sniff_content_kind(None, Some(n), None) == ContentKind::Html)
        || sniff_content_kind(None, Some(url), None) == ContentKind::Html
}

pub(crate) fn is_markdown_file_ref(url: &str, name: Option<&str>) -> bool {
    name.is_some_and(|n| sniff_content_kind(None, Some(n), None) == ContentKind::Markdown)
        || sniff_content_kind(None, Some(url), None) == ContentKind::Markdown
}

pub(crate) fn is_previewable_markup_ref(url: &str, name: Option<&str>) -> bool {
    is_html_or_xml_ref(url, name) || is_markdown_file_ref(url, name)
}

pub(crate) fn is_html_or_xml_ref(url: &str, name: Option<&str>) -> bool {
    if is_html_file_ref(url, name) {
        return true;
    }
    let check_ref = |s: &str| {
        let lower = s.split(['?', '#']).next().unwrap_or(s).to_ascii_lowercase();
        lower.ends_with(".xml")
    };
    name.is_some_and(check_ref) || check_ref(url)
}
