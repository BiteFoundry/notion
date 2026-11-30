use std::{io::BufWriter, time::Duration};

use anyhow::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::models::{
    page_semantically_equal, NotionBlock, NotionDatabase, NotionPageDetail, NotionPageSummary,
};

pub(super) type TreeDigest = [u8; 32];

const DEEP_PAGE_REQUEST_THRESHOLD: usize = 5;
const DEEP_PAGE_MAX_DELAY_MS: u64 = 30_000;

/// Estimates the HTTP request count of a direct page detail refresh (`GET /pages/{id}` +
/// root `GET /blocks/{id}/children` + `GET /comments` + recursive nested container fetches).
pub(crate) fn estimate_page_detail_http_requests(blocks: &[NotionBlock]) -> usize {
    fn count_containers(blocks: &[NotionBlock]) -> usize {
        blocks
            .iter()
            .map(|b| {
                let self_req = usize::from(
                    b.has_children
                        && !matches!(
                            b.block_type.as_str(),
                            "child_page" | "child_database" | "unsupported"
                        ),
                );
                self_req + count_containers(&b.children)
            })
            .sum()
    }
    3 + count_containers(blocks)
}

/// Computes the post-completion delay before the next automatic visible-item check.
/// Small pages use `base_ms`; deep nested pages space checks proportionally to request cost
/// (~1s per HTTP call, capped at 30s unless `base_ms` is larger), always honoring `Retry-After`.
pub(crate) fn compute_next_active_delay(
    base_ms: u64,
    http_requests: usize,
    rate_limit_remaining: Duration,
) -> Duration {
    let paced_ms = if http_requests > DEEP_PAGE_REQUEST_THRESHOLD {
        let scaled = (http_requests as u64)
            .saturating_mul(1_000)
            .min(DEEP_PAGE_MAX_DELAY_MS);
        base_ms.max(scaled)
    } else {
        base_ms
    };
    Duration::from_millis(paced_ms).max(rate_limit_remaining)
}

fn database_semantic_fields(database: &NotionDatabase) -> impl PartialEq + Serialize + '_ {
    let NotionDatabase {
        id,
        workspace_id,
        parent_type,
        parent_id,
        title,
        icon,
        description,
        schema,
        url,
        archived,
        last_edited_time,
        is_favorite: _,
        synced_at: _,
    } = database;
    (
        id,
        workspace_id,
        parent_type,
        parent_id,
        title,
        icon,
        description,
        schema,
        url,
        archived,
        last_edited_time,
    )
}

pub(crate) fn database_semantically_equal(a: &NotionDatabase, b: &NotionDatabase) -> bool {
    database_semantic_fields(a) == database_semantic_fields(b)
}

pub(crate) fn page_detail_semantically_equal(a: &NotionPageDetail, b: &NotionPageDetail) -> bool {
    page_semantically_equal(&a.page, &b.page)
        && a.blocks == b.blocks
        && a.comments == b.comments
        && a.comments_error == b.comments_error
        && a.markdown == b.markdown
}

pub(super) fn tree_digest(
    workspace_id: &str,
    pages: &[NotionPageSummary],
    databases: &[NotionDatabase],
) -> Result<TreeDigest> {
    let mut writer = BufWriter::new(Sha256::new());
    // Frame ordered page and database sequences without building another tree or JSON payload.
    serde_json::to_writer(&mut writer, &(workspace_id, pages.len(), databases.len()))?;
    for page in pages {
        serde_json::to_writer(&mut writer, page)?;
    }
    for database in databases {
        serde_json::to_writer(
            &mut writer,
            &(database_semantic_fields(database), database.is_favorite),
        )?;
    }
    let hasher = writer.into_inner().map_err(|err| err.into_error())?;
    Ok(hasher.finalize().into())
}
