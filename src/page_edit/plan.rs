use std::collections::HashSet;

use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};

use crate::{
    models::{normalize_notion_id, NotionBlock, NotionBlockKind, RichTextKind, RichTextSpan},
    notion::NotionClient,
    parser::{
        has_column_blocks, markdown_to_notion_blocks,
        notion::{block_inline_markdown, markdown_edit_ranges_with_options, rich_text_to_markdown},
        parse_rich_text_array,
    },
};

use super::{
    columns::{
        collect_same_depth_columns, contains_column_marker, contains_direct_column_marker,
        split_column_lists, SegmentGroup,
    },
    drafts::{
        can_patch_in_place, comparable_lines, find_unchanged_protected_anchor, hosted_urls,
        is_empty_paragraph, opaque, parse_drafts, rich_text, visible_lines, Draft,
    },
    rich_text::{alignment, code_rich_text, edited_rich_text, matched_range, span_to_json},
};

#[derive(Default)]
pub(crate) struct PageEdit {
    pub(super) inserts: Vec<Insertion>,
    pub(super) patches: Vec<BlockPatch>,
    pub(super) archives: Vec<String>,
}

pub(super) struct BlockPatch {
    pub(super) id: String,
    kind: String,
    fields: serde_json::Map<String, Value>,
    text: Option<(Vec<RichTextSpan>, String)>,
}

pub(super) struct Insertion {
    pub(super) parent: String,
    pub(super) after: Option<String>,
    pub(super) at_start: bool,
    children: Vec<Value>,
}

impl PageEdit {
    pub(crate) fn plan(page_id: &str, existing: &[NotionBlock], markdown: &str) -> Result<Self> {
        let mut plan = Self::default();
        plan.siblings(page_id, existing, markdown)?;
        Ok(plan)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.inserts.is_empty() && self.patches.is_empty() && self.archives.is_empty()
    }

    pub(crate) async fn apply(self, client: &NotionClient, page_id: &str) -> Result<()> {
        let mut patches = Vec::with_capacity(self.patches.len());
        let mut heading_updates = Vec::new();
        for patch in self.patches {
            let mut fields = patch.fields;
            if let Some((previous, inline)) = patch.text {
                let original = if previous
                    .iter()
                    .any(|s| matches!(s.kind, RichTextKind::Mention { .. }))
                {
                    let raw = client.get_block_json(&patch.id).await?;
                    let rich = raw[&patch.kind].get("rich_text");
                    ensure!(
                        parse_rich_text_array(rich) == previous,
                        "Block {} changed since editing began",
                        patch.id
                    );
                    rich.and_then(Value::as_array).cloned().unwrap_or_default()
                } else {
                    previous.iter().map(span_to_json).collect()
                };
                fields.insert(
                    "rich_text".into(),
                    json!(edited_rich_text(&original, &inline)?),
                );
            }
            let updates = if fields.contains_key("is_toggleable") {
                &mut heading_updates
            } else {
                &mut patches
            };
            updates.push((patch.id, json!({ (patch.kind): fields })));
        }
        // Enable toggleable headings before the first append to their children.
        for (id, payload) in heading_updates {
            client.update_block(&id, page_id, payload).await?;
        }
        for insertion in self.inserts {
            client
                .insert_block_children(
                    &insertion.parent,
                    insertion.after.as_deref(),
                    insertion.at_start,
                    insertion.children,
                )
                .await?;
        }
        for (id, payload) in patches {
            client.update_block(&id, page_id, payload).await?;
        }
        // Nothing is archived until every addition (including all batches) and patch succeeded.
        for id in self.archives {
            client.delete_block(&id).await?;
        }
        Ok(())
    }

    fn siblings(&mut self, parent: &str, old: &[NotionBlock], markdown: &str) -> Result<()> {
        self.siblings_with_after(parent, old, markdown, None)
    }

    fn siblings_with_after(
        &mut self,
        parent: &str,
        old: &[NotionBlock],
        markdown: &str,
        initial_after: Option<String>,
    ) -> Result<()> {
        if contains_direct_column_marker(markdown) {
            let (segments, parsed_lists) = split_column_lists(markdown)?;
            let mut old_cls: Vec<&NotionBlock> = Vec::new();
            let mut seg_groups: Vec<Vec<SegmentGroup<'_>>> = vec![Vec::new()];
            let mut seg_fallbacks: Vec<(&str, Option<String>)> =
                vec![(parent, initial_after.clone())];
            collect_same_depth_columns(
                parent,
                old,
                initial_after,
                &mut old_cls,
                &mut seg_groups,
                &mut seg_fallbacks,
            );
            ensure!(
                !old_cls.is_empty(),
                "Unexpected column layout markers: this container has no column lists"
            );
            ensure!(
                old_cls.len() == parsed_lists.len(),
                "Column layout mismatch: expected {} column list(s), found {}",
                old_cls.len(),
                parsed_lists.len()
            );

            for (idx, (old_cl, parsed_cl)) in old_cls.iter().zip(parsed_lists.iter()).enumerate() {
                ensure!(
                    normalize_notion_id(&old_cl.id) == normalize_notion_id(&parsed_cl.id),
                    "Column list marker id {} does not match existing block {}",
                    parsed_cl.id,
                    old_cl.id
                );
                ensure!(
                    !old_cl.has_children || !old_cl.children.is_empty(),
                    "Columns of block {} were not loaded",
                    old_cl.id
                );
                ensure!(
                    old_cl
                        .children
                        .iter()
                        .all(|c| matches!(c.kind, NotionBlockKind::Column)),
                    "Column list {} contains unexpected non-column child blocks",
                    old_cl.id
                );
                ensure!(
                    old_cl.children.len() == parsed_cl.columns.len(),
                    "Column boundary mismatch in column list {}: expected {} column(s), found {}",
                    old_cl.id,
                    old_cl.children.len(),
                    parsed_cl.columns.len()
                );

                self.apply_segment_groups(&seg_groups[idx], &seg_fallbacks[idx], &segments[idx])?;

                for (old_col, (parsed_col_id, col_md)) in
                    old_cl.children.iter().zip(parsed_cl.columns.iter())
                {
                    ensure!(
                        normalize_notion_id(&old_col.id) == normalize_notion_id(parsed_col_id),
                        "Column marker id {} does not match existing column {} in column list {}",
                        parsed_col_id,
                        old_col.id,
                        old_cl.id
                    );
                    ensure!(
                        !old_col.has_children || !old_col.children.is_empty(),
                        "Children of column {} were not loaded",
                        old_col.id
                    );
                    self.siblings_with_after(&old_col.id, &old_col.children, col_md, None)?;
                }
            }

            return self.apply_segment_groups(
                &seg_groups[old_cls.len()],
                &seg_fallbacks[old_cls.len()],
                &segments[old_cls.len()],
            );
        }

        self.siblings_plain(parent, old, markdown, initial_after)
    }

    fn apply_segment_groups(
        &mut self,
        groups: &[SegmentGroup<'_>],
        fallback: &(&str, Option<String>),
        segment_md: &str,
    ) -> Result<()> {
        match groups {
            [] => self.siblings_plain(fallback.0, &[], segment_md, fallback.1.clone()),
            [only] => self.siblings_plain(only.parent, only.blocks, segment_md, only.after.clone()),
            many => {
                let include_markers = contains_column_marker(segment_md);
                let new_lines: Vec<&str> = segment_md.lines().collect();
                let mut cursor = 0usize;
                for (g_idx, group) in many.iter().enumerate() {
                    if g_idx + 1 == many.len() {
                        let tail = new_lines[cursor..].join("\n");
                        self.siblings_plain(
                            group.parent,
                            group.blocks,
                            &tail,
                            group.after.clone(),
                        )?;
                        break;
                    }
                    let next_group = &many[g_idx + 1];
                    let (next_rendered, _) =
                        markdown_edit_ranges_with_options(next_group.blocks, include_markers);
                    let next_first_vis = next_rendered.lines().find(|l| !l.trim().is_empty());
                    let split = next_first_vis
                        .and_then(|needle| {
                            (cursor..new_lines.len()).find(|&pos| new_lines[pos] == needle)
                        })
                        .unwrap_or(new_lines.len());
                    let part = new_lines[cursor..split].join("\n");
                    self.siblings_plain(group.parent, group.blocks, &part, group.after.clone())?;
                    cursor = split;
                }
                Ok(())
            }
        }
    }

    fn siblings_plain(
        &mut self,
        parent: &str,
        old: &[NotionBlock],
        markdown: &str,
        initial_after: Option<String>,
    ) -> Result<()> {
        let include_column_markers = contains_column_marker(markdown);
        let (original, ranges) = markdown_edit_ranges_with_options(old, include_column_markers);
        let old_lines: Vec<_> = original.lines().collect();
        let new_lines: Vec<_> = markdown.lines().collect();
        let old_visible: Vec<_> = visible_lines(&old_lines);
        let new_visible: Vec<_> = visible_lines(&new_lines);
        let mut hosted = HashSet::new();
        hosted_urls(old, &mut hosted);
        let old_display = comparable_lines(&old_lines, &hosted);
        let new_display = comparable_lines(&new_lines, &hosted);
        let matches = alignment(
            &old_visible
                .iter()
                .map(|&i| old_display[i].as_ref())
                .collect::<Vec<_>>(),
            &new_visible
                .iter()
                .map(|&i| new_display[i].as_ref())
                .collect::<Vec<_>>(),
        );

        let mut old_start = 0;
        let mut new_start = 0;
        let mut after = initial_after;
        for (index, range) in ranges.into_iter().enumerate() {
            let start = old_visible.partition_point(|&line| line < range.start);
            let end = old_visible.partition_point(|&line| line < range.end);
            let Some(matched) = matched_range(&matches, start..end) else {
                continue;
            };
            let first = new_visible[matched.start];
            let last = new_visible[matched.end - 1];
            // An unchanged prefix with a new indented child is a changed subtree.
            if new_visible
                .get(matched.end)
                .is_some_and(|&line| new_lines[line].starts_with("  "))
            {
                continue;
            }
            // Compare interior blank lines too (for example in a fenced code block).
            if old_display[old_visible[start]..=old_visible[end - 1]] != new_display[first..=last] {
                continue;
            }
            self.changed_siblings(
                parent,
                &old[old_start..index],
                &new_lines[new_start..first],
                &mut after,
            )?;
            after = Some(old[index].id.clone());
            old_start = index + 1;
            new_start = last + 1;
        }
        self.changed_siblings(
            parent,
            &old[old_start..],
            &new_lines[new_start..],
            &mut after,
        )
    }

    fn changed_siblings(
        &mut self,
        parent: &str,
        old: &[NotionBlock],
        lines: &[&str],
        after: &mut Option<String>,
    ) -> Result<()> {
        if let Some((old_idx, line_range)) = find_unchanged_protected_anchor(old, lines) {
            self.changed_siblings(parent, &old[..old_idx], &lines[..line_range.start], after)?;
            *after = Some(old[old_idx].id.clone());
            return self.changed_siblings(
                parent,
                &old[old_idx + 1..],
                &lines[line_range.end..],
                after,
            );
        }

        let non_empty_old: Vec<(usize, &NotionBlock)> = old
            .iter()
            .enumerate()
            .filter(|(_, block)| !is_empty_paragraph(block))
            .collect();
        if let [(_, block)] = non_empty_old.as_slice() {
            let previous = rich_text(&block.kind);
            let rendered = rich_text_to_markdown(previous);
            if block.block_type == "paragraph"
                && rendered.contains('\n')
                && block.children.is_empty()
            {
                let edited = lines.join("\n");
                let text = edited.trim_matches('\n');
                let same_paragraph = text.lines().count() == rendered.lines().count()
                    && markdown_to_notion_blocks(text)
                        .iter()
                        .all(|value| value["type"] == "paragraph");
                if same_paragraph {
                    if text != rendered {
                        self.patches.push(BlockPatch {
                            id: block.id.clone(),
                            kind: block.block_type.clone(),
                            fields: serde_json::Map::new(),
                            text: Some((previous.to_vec(), text.to_owned())),
                        });
                    }
                    *after = old.last().map(|b| b.id.clone());
                    return Ok(());
                }
            }
        }
        let mut drafts = parse_drafts(lines)?.into_iter().peekable();
        let editable = old.iter().filter(|block| !opaque(block)).count();
        let same_count = editable == drafts.len();
        let last_editable = old.iter().rposition(|block| !opaque(block));
        let mut new_blocks = Vec::new();
        for (index, block) in old.iter().enumerate() {
            if opaque(block) {
                if matches!(
                    block.kind,
                    NotionBlockKind::ColumnList | NotionBlockKind::Column
                ) || (matches!(block.kind, NotionBlockKind::SyncedBlock { .. })
                    && has_column_blocks(&block.children))
                {
                    bail!(
                        "Cannot edit column layout {} without intact column markers. Reopen the page and keep the <!-- notion:column ... --> markers.",
                        block.id,
                    );
                }
                let original = crate::parser::blocks_to_markdown(std::slice::from_ref(block));
                let partly_matched = original
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .any(|line| lines.contains(&line));
                ensure!(
                    !partly_matched,
                    "Cannot partially edit the Markdown display of block {}",
                    block.id,
                );
                // A draft that omits the trailing protected block still places new
                // siblings before it, as it did when that block was visible.
                if last_editable.is_none_or(|last| index > last) {
                    for draft in drafts.by_ref() {
                        new_blocks.push(draft.into_payload()?);
                    }
                }
                self.queue_insertion(parent, after, &mut new_blocks);
                *after = Some(block.id.clone());
                continue;
            }
            if let Some(draft) = drafts.peek() {
                if can_patch_in_place(block, draft) {
                    self.queue_insertion(parent, after, &mut new_blocks);
                    if let Some(draft) = drafts.next() {
                        self.patch(block, draft)?;
                    }
                    *after = Some(block.id.clone());
                    continue;
                }
                // An existing subtree has no lossless replacement in Markdown.
                ensure!(
                    !block.has_children && block.children.is_empty(),
                    "Cannot replace the type of block {} while it has children",
                    block.id,
                );
                if let Some(draft) = same_count.then(|| drafts.next()).flatten() {
                    new_blocks.push(draft.into_payload()?);
                }
            }
            // Hidden children (e.g. depth-capped reads) and structural blocks keep their IDs.
            if !block.has_children && block.children.is_empty() {
                self.archives.push(block.id.clone());
            } else {
                *after = Some(block.id.clone());
            }
        }
        for draft in drafts {
            new_blocks.push(draft.into_payload()?);
        }
        self.queue_insertion(parent, after, &mut new_blocks);
        Ok(())
    }

    fn queue_insertion(&mut self, parent: &str, after: &Option<String>, children: &mut Vec<Value>) {
        if !children.is_empty() {
            self.inserts.push(Insertion {
                parent: parent.to_owned(),
                after: after.clone(),
                at_start: after.is_none(),
                children: std::mem::take(children),
            });
        }
    }

    fn patch(&mut self, block: &NotionBlock, draft: Draft) -> Result<()> {
        let kind = block.block_type.as_str();
        let draft_kind = draft.kind();
        let mut fields = serde_json::Map::new();
        let mut text = None;
        let desired = &draft.payload[draft_kind];
        let previous = rich_text(&block.kind);
        if kind == "code" {
            let new_text = parse_rich_text_array(desired.get("rich_text"));
            let new_plain = crate::models::spans_plain_text(&new_text);
            if crate::models::spans_plain_text(previous) != new_plain {
                fields.insert("rich_text".into(), json!(code_rich_text(&new_plain)));
            }
        } else {
            let first_line = draft.source.lines().next().unwrap_or_default();
            let inline = if let NotionBlockKind::Callout { icon, .. } = &block.kind {
                let after_gt = first_line
                    .trim()
                    .strip_prefix("> ")
                    .unwrap_or(first_line.trim());
                if let Some(ic) = icon.as_deref() {
                    if let Some(rest) = after_gt.strip_prefix(ic) {
                        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                            rest.trim()
                        } else {
                            block_inline_markdown(kind, first_line)
                        }
                    } else if let Some((_, rest)) =
                        crate::parser::notion::split_leading_emoji(after_gt)
                    {
                        rest.trim()
                    } else {
                        after_gt.trim()
                    }
                } else {
                    block_inline_markdown(kind, first_line)
                }
            } else {
                block_inline_markdown(kind, first_line)
            };
            if rich_text_to_markdown(previous) != inline {
                text = Some((previous.to_vec(), inline.to_owned()));
            }
        }
        match &block.kind {
            NotionBlockKind::Heading1 {
                is_toggleable: false,
                ..
            }
            | NotionBlockKind::Heading2 {
                is_toggleable: false,
                ..
            }
            | NotionBlockKind::Heading3 {
                is_toggleable: false,
                ..
            } if !draft.children_markdown.trim().is_empty() => {
                fields.insert("is_toggleable".into(), Value::Bool(true));
            }
            NotionBlockKind::ToDo { checked, .. } if desired["checked"] != *checked => {
                fields.insert("checked".into(), desired["checked"].clone());
            }
            NotionBlockKind::Code { language, .. } if desired["language"] != language.as_str() => {
                fields.insert("language".into(), desired["language"].clone());
            }
            NotionBlockKind::Callout { icon, .. }
                if draft_kind == "callout"
                    && desired["icon"]["emoji"].as_str() != icon.as_deref()
                    && icon.as_deref().is_some_and(|s| s != "🖼") =>
            {
                fields.insert("icon".into(), desired["icon"].clone());
            }
            _ => {}
        }
        if !fields.is_empty() || text.is_some() {
            self.patches.push(BlockPatch {
                id: block.id.clone(),
                kind: kind.into(),
                fields,
                text,
            });
        }
        let renders_children = matches!(
            kind,
            "heading_1"
                | "heading_2"
                | "heading_3"
                | "paragraph"
                | "quote"
                | "bulleted_list_item"
                | "numbered_list_item"
                | "to_do"
                | "toggle"
                | "callout"
        );
        let has_draft_children = !draft.children_markdown.trim().is_empty();
        if has_draft_children || (renders_children && !block.children.is_empty()) {
            ensure!(
                !block.has_children || !block.children.is_empty(),
                "Children of block {} were not loaded",
                block.id
            );
            self.siblings(&block.id, &block.children, &draft.children_markdown)?;
        }
        Ok(())
    }
}
