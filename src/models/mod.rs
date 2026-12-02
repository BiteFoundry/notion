//! Domain models for standalone `@bitefoundry/notion` — Pages, Blocks, Rich Text, Databases,
//! Comments, Workspaces, Search Hits, and Sync Events.

mod block;
mod detail;
mod events;
mod id;
mod page;
mod property;
mod rich_text;

#[cfg(test)]
mod tests;

/// Canonical summary emitted when background polling is retrying after transient errors.
pub const POLL_RETRY_SUMMARY: &str = "retrying";
pub(crate) const NOT_SIGNED_IN_SUMMARY: &str = "Not signed in";

/// Result of checking or applying a GitHub Release self-update.
pub use bitefoundry_runtime::updater::UpdateCheckResult;

pub use block::{incomplete_block_ids, NotionBlock, NotionBlockKind};
pub use detail::{NotionComment, NotionMediaRef, NotionPageDetail};
pub use events::{
    CoreEvent, DatabaseSortMode, DatabaseViewMode, DownloadedMedia, InlineImageUpload,
    NotionSearchHit,
};
pub use id::{
    coded, coded_with_details, extract_id_from_notion_url, extract_page_id_from_notion_url,
    normalize_notion_id, CodedError,
};
pub(crate) use page::page_semantically_equal;
pub use page::{NotionDatabase, NotionPage, NotionPageSummary};
pub use property::{
    NotionParent, NotionPropertySchema, NotionPropertyValue, NotionUser, SelectOption,
};
pub use rich_text::{
    spans_plain_text, NotionColor, RichTextAnnotations, RichTextKind, RichTextSpan,
};
