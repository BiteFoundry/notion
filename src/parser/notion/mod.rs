//! Notion Block & Rich-Text Engine:
//! - Parses Notion REST API v1 JSON into strongly typed Pages, Databases, Properties, Blocks, Rich-Text Spans, and Comments.
//! - Exports Notion block trees into clean GitHub-Flavored Markdown (`blocks_to_markdown`).
//! - Converts Markdown or slash-style quick-append input (`/h1`, `/todo`, `/callout`, `/code`, `/quote`, `/toggle`)
//!   into valid Notion API block payloads (`markdown_to_notion_blocks`, `parse_slash_command_blocks`).

mod anchors;
mod block_parse;
mod entity_parse;
mod from_markdown;
mod inline_md;
mod media;
mod optimistic;
mod property_parse;
mod slash;
mod to_markdown;

#[cfg(test)]
mod tests;

pub use crate::models::incomplete_block_ids;

pub use anchors::{
    block_comparison_key, is_preserved_anchor_block, partition_blocks_around_anchors,
};
pub use block_parse::parse_notion_block;
pub use entity_parse::{
    parse_notion_comment, parse_notion_database, parse_notion_page, parse_parent,
    parse_rich_text_array,
};
pub(crate) use from_markdown::is_markdown_table_separator;
pub use from_markdown::markdown_to_notion_blocks;
pub(crate) use inline_md::inline_markdown_spans;
pub use inline_md::parse_inline_markdown_rich_text;
pub use media::{blocks_to_plain_text, collect_media_refs};
pub use optimistic::apply_optimistic_markdown_to_detail;
pub use property_parse::parse_property_value;
pub use slash::parse_slash_command_blocks;
pub(crate) use slash::{split_leading_emoji, strip_numbered_prefix};
pub(crate) use to_markdown::{block_inline_markdown, markdown_edit_ranges_with_options};
pub use to_markdown::{
    blocks_to_editor_markdown, blocks_to_markdown, has_column_blocks, rich_text_to_markdown,
};
