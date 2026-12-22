use std::path::PathBuf;

use anyhow::Result;

use crate::{
    models::NotionPageDetail,
    parser::{blocks_to_editor_markdown, has_column_blocks},
};

mod columns;
mod drafts;
mod plan;
mod rich_text;

#[cfg(test)]
mod tests;

pub(crate) use columns::contains_column_marker;
pub(crate) use drafts::{patchable, retry_is_safe, same_edit_baseline};
pub(crate) use plan::PageEdit;
pub(crate) use rich_text::{code_rich_text, edited_rich_text};

pub(crate) fn editor_markdown_for_detail(detail: &NotionPageDetail) -> String {
    if has_column_blocks(&detail.blocks) {
        blocks_to_editor_markdown(&detail.blocks)
    } else {
        detail.markdown.clone()
    }
}

pub(crate) fn save_edit_recovery(page_id: &str, edited: &str) -> Result<PathBuf> {
    let safe_id: String = page_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file_name = format!(
        "page-edit-{}-{}-{}.md",
        if safe_id.is_empty() { "page" } else { &safe_id },
        std::process::id(),
        ts
    );
    let preferred = crate::config::data_dir().join("recovery").join(&file_name);
    if crate::config::ensure_parent(&preferred).is_ok()
        && bitefoundry_auth::write_atomic_0600(&preferred, edited.as_bytes()).is_ok()
    {
        return Ok(preferred);
    }
    let fallback = std::env::temp_dir().join(file_name);
    bitefoundry_auth::write_atomic_0600(&fallback, edited.as_bytes())?;
    Ok(fallback)
}
