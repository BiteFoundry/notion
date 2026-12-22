use serde_json::json;

use crate::{
    models::NotionBlock,
    parser::{blocks_to_editor_markdown, blocks_to_markdown, parse_notion_block},
};

use super::{
    drafts::{parse_drafts, Draft},
    rich_text::alignment,
    *,
};

fn block(id: &str, kind: &str, text: &str) -> NotionBlock {
    parse_notion_block(
        &json!({
            "id": id, "type": kind,
            (kind): { "rich_text": [{ "type": "text", "text": { "content": text } }] },
        }),
        "page",
        None,
    )
}

#[test]
fn parse_drafts_groups_a_typed_table_into_one_block() {
    let drafts = parse_drafts(&["| A | B |", "| --- | --- |", "| 1 | 2 |", "| 3 | 4 |"]).unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].kind(), "table");
    assert_eq!(drafts[0].payload["table"]["table_width"], 2);
    let rows = drafts[0].payload["table"]["children"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r["type"] == "table_row"));
    let payload = parse_drafts(&["| A | B |", "| --- | --- |", "| 1 | 2 |"])
        .unwrap()
        .remove(0)
        .into_payload()
        .unwrap();
    assert_eq!(
        payload["table"]["children"].as_array().unwrap().len(),
        2,
        "rows survive into_payload"
    );

    // A lone pipe line is a paragraph, as before.
    let lone = parse_drafts(&["| a | b |"]).unwrap();
    assert_eq!(lone.len(), 1);
    assert_eq!(lone[0].kind(), "paragraph");

    // A table followed by a paragraph is two blocks.
    let two = parse_drafts(&["| A | B |", "| --- | --- |", "| 1 | 2 |", "", "After"]).unwrap();
    assert_eq!(
        two.iter().map(Draft::kind).collect::<Vec<_>>(),
        vec!["table", "paragraph"]
    );

    // A table inside a fenced code block stays code.
    let code = parse_drafts(&["```", "| A | B |", "| --- | --- |", "```"]).unwrap();
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].kind(), "code");
}

#[test]
fn retry_is_safe_only_when_no_one_else_changed_the_page() {
    let base = vec![
        block("b1", "paragraph", "First"),
        block("b2", "paragraph", "Second"),
        block("b3", "paragraph", "Third"),
    ];
    let edit = "First edited\n\nSecond\n\nThird";
    // Identical trees.
    assert!(retry_is_safe(&base, &base, edit));
    // One block deleted remotely: the cause of the 404.
    let deleted = vec![base[1].clone(), base[2].clone()];
    assert!(retry_is_safe(&base, &deleted, edit));
    // A surviving block edited by someone else.
    let mut changed = deleted.clone();
    changed[0] = block("b2", "paragraph", "Second, by a teammate");
    assert!(!retry_is_safe(&base, &changed, edit));
    // A surviving block that already holds our own edited text.
    let mut ours = base.clone();
    ours[0] = block("b1", "paragraph", "First edited");
    assert!(retry_is_safe(&base, &ours, edit));
    // A new block someone else inserted.
    let mut inserted = base.clone();
    inserted.push(block("b4", "paragraph", "Teammate's note"));
    assert!(!retry_is_safe(&base, &inserted, edit));
    // A new block whose text is in the edit: our own insert that landed.
    let mut own_insert = base.clone();
    own_insert.push(block("b5", "paragraph", "First edited"));
    assert!(retry_is_safe(&base, &own_insert, edit));
    // A cached block back under a new ID with the same content.
    let mut reissued = base.clone();
    reissued[1] = block("b2-new", "paragraph", "Second");
    assert!(retry_is_safe(&base, &reissued, "First edited"));
    // A new ID with different content is someone else's block.
    reissued[1] = block("b2-new", "paragraph", "Second, changed");
    assert!(!retry_is_safe(&base, &reissued, "First edited"));
}

#[test]
fn editing_one_sibling_does_not_reparse_nested_or_unsupported_blocks() {
    let mut list = block("list", "bulleted_list_item", "Checklist");
    list.has_children = true;
    list.children
        .push(block("child", "paragraph", "Keep me nested"));
    let blocks = vec![
        list,
        block("opaque", "unsupported", ""),
        block("tail", "paragraph", "Status: READY"),
    ];
    let original = blocks_to_markdown(&blocks);
    assert!(PageEdit::plan("page", &blocks, &original)
        .unwrap()
        .is_empty());
    let plan = PageEdit::plan("page", &blocks, &original.replace("READY", "VERIFIED")).unwrap();
    assert!(plan.inserts.is_empty());
    assert!(plan.archives.is_empty());
    assert_eq!(plan.patches.len(), 1);
    assert_eq!(plan.patches[0].id, "tail");

    let plan = PageEdit::plan(
        "page",
        &blocks,
        &original.replace("Keep me nested", "Still nested"),
    )
    .unwrap();
    assert!(plan.inserts.is_empty());
    assert!(plan.archives.is_empty());
    assert_eq!(plan.patches.len(), 1);
    assert_eq!(plan.patches[0].id, "child");

    let plan =
        PageEdit::plan("page", &blocks, &original.replace("  Keep me nested\n", "")).unwrap();
    assert!(plan.inserts.is_empty());
    assert!(plan.patches.is_empty());
    assert_eq!(plan.archives, ["child"]);
}

#[test]
fn replanning_a_partial_replacement_reuses_its_returned_id() {
    let original = vec![
        block("intro", "paragraph", "First"),
        block("stable", "paragraph", "Keep"),
        block("tail", "paragraph", "Last"),
    ];
    let edited = "## First revised\n\nKeep\n\n## Last revised";
    let plan = PageEdit::plan("page", &original, edited).unwrap();
    assert_eq!(plan.inserts.len(), 2);
    assert!(plan.inserts[0].at_start);
    assert_eq!(plan.archives, ["intro", "tail"]);

    let mut partial = original;
    partial.insert(0, block("first-inserted", "heading_2", "First revised"));
    let retry = PageEdit::plan("page", &partial, edited).unwrap();
    assert_eq!(retry.inserts.len(), 1);
    assert_eq!(retry.inserts[0].after.as_deref(), Some("stable"));
    assert_eq!(retry.archives, ["intro", "tail"]);
}

#[test]
fn partial_rich_text_edit_preserves_native_mention_link_and_annotations() {
    let original = [
        json!({"type":"mention","mention":{"type":"user","user":{"object":"user","id":"actual-id"}},"plain_text":"@Reviewer"}),
        json!({"type":"text","text":{"content":" approval"},"annotations":{"underline":true,"color":"red_background"}}),
        json!({"type":"text","text":{"content":"runbook","link":{"url":"https://example.invalid"}},"annotations":{"italic":true}}),
    ];
    let edited = edited_rich_text(
        &original,
        "@Reviewer approval updated[*runbook*](https://example.invalid)",
    )
    .unwrap();
    assert_eq!(edited[0]["mention"]["user"]["id"], "actual-id");
    assert_eq!(edited[1], original[1]);
    assert_eq!(edited[2]["text"]["content"], " updated");
    assert_eq!(edited[3], original[2]);
}

#[test]
fn adding_markdown_formatting_applies_it_to_existing_text() {
    let original = [json!({"type":"text","text":{"content":"기존 문장"}})];
    let bold = edited_rich_text(&original, "**기존 문장**").unwrap();
    assert_eq!(
        bold,
        [json!({
            "type": "text", "text": { "content": "기존 문장" }, "annotations": { "bold": true },
        })]
    );
    let linked = edited_rich_text(&original, "[기존 문장](https://example.invalid)").unwrap();
    assert_eq!(linked[0]["text"]["link"]["url"], "https://example.invalid");
}

#[test]
fn editing_inside_an_annotated_link_preserves_its_native_formatting() {
    let original = [json!({
        "type": "text",
        "text": { "content": "Alpha BRAVO Omega", "link": { "url": "https://example.invalid/styled" } },
        "annotations": { "underline": true, "color": "red_background" },
    })];
    let edited = edited_rich_text(
        &original,
        "[Alpha DELTA Omega](https://example.invalid/styled)",
    )
    .unwrap();
    let mut expected = original;
    expected[0]["text"]["content"] = json!("Alpha DELTA Omega");
    assert_eq!(edited, expected);
}

#[test]
fn alignment_handles_large_changed_regions() {
    let original: Vec<_> = (0..3000).collect();
    let target: Vec<_> = (5000..7000).chain(1000..1500).chain(7000..7500).collect();
    let matches = alignment(&original, &target);
    assert!(matches[..1000].iter().all(Option::is_none));
    assert!(matches[1500..].iter().all(Option::is_none));
    assert_eq!(
        matches[1000..1500],
        (2000..2500).map(Some).collect::<Vec<_>>()
    );
}

fn two_column_blocks() -> Vec<NotionBlock> {
    let mut left_col = parse_notion_block(
        &json!({ "id": "col-left", "type": "column", "has_children": true, "column": {} }),
        "page",
        Some("col-list"),
    );
    left_col
        .children
        .push(block("para-left", "paragraph", "LEFT OLD"));

    let mut right_col = parse_notion_block(
        &json!({ "id": "col-right", "type": "column", "has_children": true, "column": {} }),
        "page",
        Some("col-list"),
    );
    right_col
        .children
        .push(block("para-right", "paragraph", "RIGHT OLD"));

    let mut col_list = parse_notion_block(
        &json!({ "id": "col-list", "type": "column_list", "has_children": true, "column_list": {} }),
        "page",
        None,
    );
    col_list.children = vec![left_col, right_col];
    vec![col_list]
}

#[test]
fn column_layout_edits_patch_column_paragraphs_in_place() {
    let blocks = two_column_blocks();
    let plain = blocks_to_markdown(&blocks);
    assert!(!plain.contains("<!-- notion:column"));
    let editor_md = blocks_to_editor_markdown(&blocks);
    assert!(editor_md.contains("<!-- notion:column-list id=col-list -->"));
    assert!(editor_md.contains("<!-- notion:column id=col-left -->"));
    assert!(editor_md.contains("<!-- notion:column id=col-right -->"));
    assert!(editor_md.contains("<!-- /notion:column-list -->"));

    assert!(PageEdit::plan("page", &blocks, &editor_md)
        .unwrap()
        .is_empty());
    assert!(PageEdit::plan("page", &blocks, &plain).unwrap().is_empty());

    // 1. Edit only the left column -> 1 PATCH on para-left, 0 inserts, 0 archives
    let left_only =
        PageEdit::plan("page", &blocks, &editor_md.replace("LEFT OLD", "LEFT NEW")).unwrap();
    assert!(left_only.inserts.is_empty());
    assert!(left_only.archives.is_empty());
    assert_eq!(left_only.patches.len(), 1);
    assert_eq!(left_only.patches[0].id, "para-left");

    // 2. Edit both columns -> 2 PATCHes (para-left, para-right), 0 inserts, 0 archives
    let both = PageEdit::plan(
        "page",
        &blocks,
        &editor_md
            .replace("LEFT OLD", "LEFT NEW")
            .replace("RIGHT OLD", "RIGHT NEW"),
    )
    .unwrap();
    assert!(both.inserts.is_empty());
    assert!(both.archives.is_empty());
    assert_eq!(both.patches.len(), 2);
    assert_eq!(both.patches[0].id, "para-left");
    assert_eq!(both.patches[1].id, "para-right");
}

#[test]
fn column_layout_rejects_missing_or_corrupted_markers_without_root_insert() {
    let blocks = two_column_blocks();
    let editor_md = blocks_to_editor_markdown(&blocks);

    // Plain markerless edits to both columns must NEVER fall back to root insertion
    assert!(PageEdit::plan("page", &blocks, "LEFT NEW\n\nRIGHT NEW").is_err());
    assert!(PageEdit::plan("page", &blocks, "LEFT NEW\n\nRIGHT OLD").is_err());

    // Broken / missing / swapped / malformed markers all fail cleanly
    assert!(PageEdit::plan(
        "page",
        &blocks,
        &editor_md.replace("<!-- notion:column id=col-right -->\n", ""),
    )
    .is_err());
    assert!(PageEdit::plan(
        "page",
        &blocks,
        &editor_md.replace("<!-- /notion:column-list -->", ""),
    )
    .is_err());
    assert!(PageEdit::plan(
        "page",
        &blocks,
        &editor_md.replace("col-right", "col-wrong"),
    )
    .is_err());
    assert!(PageEdit::plan(
        "page",
        &blocks,
        &editor_md.replace(
            "<!-- notion:column id=col-left -->",
            "<!-- notion:column id=col-left"
        ),
    )
    .is_err());
}

#[test]
fn column_layout_preserves_surrounding_root_anchors_and_in_column_inserts() {
    let mut blocks = vec![block("top", "paragraph", "Top")];
    blocks.extend(two_column_blocks());
    blocks.push(block("bottom", "paragraph", "Bottom"));

    let editor_md = blocks_to_editor_markdown(&blocks);
    let edited = editor_md
        .replace("Top", "Top revised")
        .replace("LEFT OLD", "LEFT OLD\n\nLEFT SECOND")
        .replace("Bottom", "Bottom revised");
    let plan = PageEdit::plan("page", &blocks, &edited).unwrap();
    assert!(plan.archives.is_empty());
    assert_eq!(plan.patches.len(), 2);
    assert_eq!(plan.patches[0].id, "top");
    assert_eq!(plan.patches[1].id, "bottom");
    assert_eq!(plan.inserts.len(), 1);
    assert_eq!(plan.inserts[0].parent, "col-left");
    assert_eq!(plan.inserts[0].after.as_deref(), Some("para-left"));
    assert!(!plan.inserts[0].at_start);
}

#[test]
fn recovery_preserves_markdown_privately() {
    let path = super::save_edit_recovery("draft-test", "# draft\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "# draft\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    std::fs::remove_file(path).unwrap();
}
