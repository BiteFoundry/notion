use anyhow::{bail, ensure, Result};

use crate::models::{NotionBlock, NotionBlockKind};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ColumnMarker<'a> {
    ColumnListStart(&'a str),
    ColumnStart(&'a str),
    ColumnListEnd,
    Malformed,
}

pub(super) struct ParsedColumnList {
    pub(super) id: String,
    pub(super) columns: Vec<(String, String)>,
}

pub(super) struct SegmentGroup<'a> {
    pub(super) parent: &'a str,
    pub(super) blocks: &'a [NotionBlock],
    pub(super) after: Option<String>,
}

pub(super) fn classify_column_marker(line: &str) -> Option<ColumnMarker<'_>> {
    let trimmed = line.trim();
    let after_open = trimmed.strip_prefix("<!--")?.trim_start();
    if !after_open.starts_with("notion:column") && !after_open.starts_with("/notion:column") {
        return None;
    }
    let Some(inner) = after_open.strip_suffix("-->") else {
        return Some(ColumnMarker::Malformed);
    };
    let inner = inner.trim();
    if inner == "/notion:column-list" {
        return Some(ColumnMarker::ColumnListEnd);
    }
    if let Some(rest) = inner.strip_prefix("notion:column-list") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            if let Some(id) = rest.trim().strip_prefix("id=") {
                let id = id.trim();
                if !id.is_empty() && !id.chars().any(char::is_whitespace) {
                    return Some(ColumnMarker::ColumnListStart(id));
                }
            }
        }
        return Some(ColumnMarker::Malformed);
    }
    if let Some(rest) = inner.strip_prefix("notion:column") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            if let Some(id) = rest.trim().strip_prefix("id=") {
                let id = id.trim();
                if !id.is_empty() && !id.chars().any(char::is_whitespace) {
                    return Some(ColumnMarker::ColumnStart(id));
                }
            }
        }
        return Some(ColumnMarker::Malformed);
    }
    Some(ColumnMarker::Malformed)
}

fn classify_direct_column_marker(line: &str) -> Option<ColumnMarker<'_>> {
    if line.starts_with("  ") || line.starts_with('\t') {
        return None;
    }
    classify_column_marker(line)
}

pub(super) fn contains_direct_column_marker(markdown: &str) -> bool {
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced && classify_direct_column_marker(line).is_some() {
            return true;
        }
    }
    false
}

pub(crate) fn contains_column_marker(markdown: &str) -> bool {
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced && classify_column_marker(line).is_some() {
            return true;
        }
    }
    false
}

pub(super) fn split_column_lists(markdown: &str) -> Result<(Vec<String>, Vec<ParsedColumnList>)> {
    let mut segments = Vec::new();
    let mut column_lists = Vec::new();
    let mut cur_segment: Vec<&str> = Vec::new();
    let mut active_list_id = String::new();
    let mut active_columns: Vec<(String, String)> = Vec::new();
    let mut cur_col: Option<(String, Vec<&str>)> = None;
    let mut depth = 0usize;
    let mut fenced = false;

    for line in markdown.lines() {
        let is_fence = line.trim_start().starts_with("```");
        if is_fence {
            fenced = !fenced;
            if depth == 0 {
                cur_segment.push(line);
            } else if let Some((_, ref mut col_lines)) = cur_col {
                col_lines.push(line);
            } else {
                bail!(
                    "Content inside column list {} must appear under a column marker",
                    active_list_id
                );
            }
            continue;
        }
        let marker = if fenced {
            None
        } else {
            classify_direct_column_marker(line)
        };
        match (depth, marker) {
            (0, None) => cur_segment.push(line),
            (0, Some(ColumnMarker::ColumnListStart(id))) => {
                segments.push(cur_segment.join("\n"));
                cur_segment.clear();
                active_list_id = id.to_owned();
                active_columns.clear();
                cur_col = None;
                depth = 1;
            }
            (0, Some(ColumnMarker::ColumnStart(id))) => {
                bail!("Column marker for {} appeared outside a column list", id);
            }
            (0, Some(ColumnMarker::ColumnListEnd)) => {
                bail!("Closing column-list marker appeared without a matching start marker");
            }
            (_, Some(ColumnMarker::Malformed)) => {
                bail!("Malformed column layout marker: {}", line.trim());
            }
            (1, Some(ColumnMarker::ColumnStart(id))) => {
                if let Some((prev_id, prev_lines)) = cur_col.take() {
                    active_columns.push((prev_id, prev_lines.join("\n")));
                }
                cur_col = Some((id.to_owned(), Vec::new()));
            }
            (1, Some(ColumnMarker::ColumnListEnd)) => {
                if let Some((prev_id, prev_lines)) = cur_col.take() {
                    active_columns.push((prev_id, prev_lines.join("\n")));
                }
                column_lists.push(ParsedColumnList {
                    id: std::mem::take(&mut active_list_id),
                    columns: std::mem::take(&mut active_columns),
                });
                depth = 0;
            }
            (1, Some(ColumnMarker::ColumnListStart(_))) => {
                let Some((_, ref mut col_lines)) = cur_col else {
                    bail!(
                        "Nested column list inside {} must appear under a column marker",
                        active_list_id
                    );
                };
                col_lines.push(line);
                depth += 1;
            }
            (1, None) => {
                if let Some((_, ref mut col_lines)) = cur_col {
                    col_lines.push(line);
                } else if !line.trim().is_empty() {
                    bail!(
                        "Content inside column list {} must appear under a column marker",
                        active_list_id
                    );
                }
            }
            (d, Some(ColumnMarker::ColumnListStart(_))) => {
                if let Some((_, ref mut col_lines)) = cur_col {
                    col_lines.push(line);
                }
                depth = d + 1;
            }
            (d, Some(ColumnMarker::ColumnListEnd)) => {
                if let Some((_, ref mut col_lines)) = cur_col {
                    col_lines.push(line);
                }
                depth = d - 1;
            }
            (_, _) => {
                if let Some((_, ref mut col_lines)) = cur_col {
                    col_lines.push(line);
                }
            }
        }
    }

    ensure!(
        depth == 0,
        "Unclosed column list marker for {}",
        active_list_id
    );
    segments.push(cur_segment.join("\n"));
    Ok((segments, column_lists))
}

fn has_same_depth_column_lists(blocks: &[NotionBlock]) -> bool {
    blocks.iter().any(|b| match &b.kind {
        NotionBlockKind::ColumnList => true,
        NotionBlockKind::SyncedBlock { .. } => has_same_depth_column_lists(&b.children),
        _ => false,
    })
}

pub(super) fn collect_same_depth_columns<'a>(
    parent: &'a str,
    old: &'a [NotionBlock],
    initial_after: Option<String>,
    slots: &mut Vec<&'a NotionBlock>,
    seg_groups: &mut Vec<Vec<SegmentGroup<'a>>>,
    seg_fallbacks: &mut Vec<(&'a str, Option<String>)>,
) {
    let mut run_start = 0usize;
    let mut run_after = initial_after;

    for (idx, blk) in old.iter().enumerate() {
        let is_direct_cl = matches!(blk.kind, NotionBlockKind::ColumnList);
        let is_synced_with_cl = matches!(blk.kind, NotionBlockKind::SyncedBlock { .. })
            && has_same_depth_column_lists(&blk.children);
        if !is_direct_cl && !is_synced_with_cl {
            continue;
        }
        if let Some(group) = (run_start < idx).then(|| seg_groups.last_mut()).flatten() {
            group.push(SegmentGroup {
                parent,
                blocks: &old[run_start..idx],
                after: run_after.clone(),
            });
        }
        if is_direct_cl {
            slots.push(blk);
            seg_groups.push(Vec::new());
            run_after = Some(blk.id.clone());
            seg_fallbacks.push((parent, run_after.clone()));
            run_start = idx + 1;
        } else {
            collect_same_depth_columns(
                &blk.id,
                &blk.children,
                None,
                slots,
                seg_groups,
                seg_fallbacks,
            );
            run_after = Some(blk.id.clone());
            // Outer container owns insertions after the synced_block itself.
            if let Some(last_fb) = seg_fallbacks.last_mut() {
                *last_fb = (parent, run_after.clone());
            }
            run_start = idx + 1;
        }
    }

    if let Some(group) = (run_start < old.len())
        .then(|| seg_groups.last_mut())
        .flatten()
    {
        group.push(SegmentGroup {
            parent,
            blocks: &old[run_start..],
            after: run_after,
        });
    }
}
