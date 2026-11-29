//! Pure UI leaf helpers shared across views, sidebar, action dispatch, and overlays.
//!
//! Kept free of `crate::ui::app`, `crate::ui::action`, `crate::ui::overlays`, and
//! `crate::ui::nav_pane` dependencies so all UI submodules depend strictly downward.

use bitefoundry_html::{sniff_content_kind, ContentKind};
pub use bitefoundry_tui_chrome::truncate_width;

/// Computes the scroll window offset that keeps `selected` centered inside `visible_rows`.
pub fn selection_offset(selected: usize, visible_rows: usize, total: usize) -> usize {
    let centered = selected.saturating_sub(visible_rows / 2);
    bitefoundry_tui_chrome::selection_offset(selected, total, visible_rows, centered)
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
