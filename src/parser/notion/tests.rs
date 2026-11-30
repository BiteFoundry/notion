use serde_json::{json, Value};

use crate::models::{
    spans_plain_text, NotionBlock, NotionBlockKind, NotionColor, NotionPage, NotionPageDetail,
    NotionPropertyValue, RichTextKind, RichTextSpan,
};

use super::{to_markdown::escape_table_cell, *};

#[test]
fn table_cells_with_pipes_and_newlines_round_trip() {
    let row = |cells: &[&str]| NotionBlock {
        id: format!("row-{}", cells[0]),
        block_type: "table_row".into(),
        kind: NotionBlockKind::TableRow {
            cells: cells
                .iter()
                .map(|c| vec![RichTextSpan::plain(*c)])
                .collect(),
        },
        ..Default::default()
    };
    let table = NotionBlock {
        id: "tbl".into(),
        block_type: "table".into(),
        has_children: true,
        kind: NotionBlockKind::Table {
            table_width: 2,
            has_column_header: true,
            has_row_header: false,
        },
        children: vec![row(&["Key", "Value"]), row(&["a|b", "line 1\nline 2"])],
        ..Default::default()
    };
    let md = blocks_to_markdown(&[table]);
    assert!(md.contains("| a\\|b | line 1<br>line 2 |"), "{md}");
    let parsed = markdown_to_notion_blocks(&md);
    assert_eq!(parsed.len(), 1, "{parsed:?}");
    let rows = parsed[0]["table"]["children"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let cells = rows[1]["table_row"]["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2, "the pipe stays inside one cell");
    assert_eq!(cells[0][0]["text"]["content"], "a|b");
}

#[test]
fn test_markdown_to_notion_blocks_and_back() {
    let md = "# Roadmap\n\n- [ ] Ship v0.1.0\n- [x] Build SQLite cache\n- Bullet item\n1. First step\n> 💡 Tip: Use Ctrl+K\n> Classic quote\n---\n```rs\nfn main() {}\n```\nHello **Notion** with `code` and [Docs](https://developers.notion.com).";
    let payloads = markdown_to_notion_blocks(md);
    assert_eq!(payloads.len(), 10);
    assert_eq!(payloads[0]["type"], "heading_1");
    assert_eq!(payloads[1]["type"], "to_do");
    assert_eq!(payloads[1]["to_do"]["checked"], false);
    assert_eq!(payloads[2]["to_do"]["checked"], true);
    assert_eq!(payloads[3]["type"], "bulleted_list_item");
    assert_eq!(payloads[4]["type"], "numbered_list_item");
    assert_eq!(payloads[5]["type"], "callout");
    assert_eq!(payloads[6]["type"], "quote");
    assert_eq!(payloads[7]["type"], "divider");
    assert_eq!(payloads[8]["type"], "code");
    assert_eq!(payloads[8]["code"]["language"], "rust");
    assert_eq!(payloads[9]["type"], "paragraph");

    let parsed: Vec<NotionBlock> = payloads
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut v = p.clone();
            v["id"] = json!(format!("blk-{i}"));
            parse_notion_block(&v, "page-1", None)
        })
        .collect();
    let exported = blocks_to_markdown(&parsed);
    assert!(exported.contains("# Roadmap"));
    assert!(exported.contains("- [ ] Ship v0.1.0"));
    assert!(exported.contains("- [x] Build SQLite cache"));
    assert!(exported.contains("```rust"));
    assert!(exported.contains("**Notion**"));
    assert!(exported.contains("[Docs](https://developers.notion.com)"));
}

#[test]
fn test_slash_commands() {
    let h1 = parse_slash_command_blocks("/h1 Sprint Goals");
    assert_eq!(h1[0]["type"], "heading_1");

    let todo = parse_slash_command_blocks("/todo Review PR #42");
    assert_eq!(todo[0]["type"], "to_do");

    let callout = parse_slash_command_blocks("/callout 🔥 Hotfix ready");
    assert_eq!(callout[0]["type"], "callout");
    assert_eq!(callout[0]["callout"]["icon"]["emoji"], "🔥");

    let toggle = parse_slash_command_blocks("/toggle Architecture Notes");
    assert_eq!(toggle[0]["type"], "toggle");

    let code = parse_slash_command_blocks("/code rust fn hi() {}");
    assert_eq!(code[0]["type"], "code");
    assert_eq!(code[0]["code"]["language"], "rust");
}

#[test]
fn test_parse_notion_page_and_database_properties() {
    let page_json = json!({
        "id": "page-1",
        "url": "https://notion.so/page-1",
        "icon": { "type": "emoji", "emoji": "🚀" },
        "parent": { "type": "database_id", "database_id": "db-1" },
        "properties": {
            "Name": { "type": "title", "title": [{ "plain_text": "Launch Plan" }] },
            "Status": { "type": "status", "status": { "name": "In Progress", "color": "blue" } },
            "Tags": { "type": "multi_select", "multi_select": [{ "name": "CLI", "color": "purple" }, { "name": "Rust", "color": "orange" }] },
            "Done": { "type": "checkbox", "checkbox": false }
        }
    });
    let page = parse_notion_page(&page_json, "ws-1").unwrap();
    assert_eq!(page.title, "Launch Plan");
    assert_eq!(page.icon.as_deref(), Some("🚀"));
    assert_eq!(page.parent_type, "database_id");
    assert!(page.properties_summary().contains("In Progress"));
    assert!(page.properties_summary().contains("CLI, Rust"));
}

#[test]
fn rollup_array_and_date_range_render_values() {
    let arr = parse_property_value(&json!({
        "type": "rollup",
        "rollup": {
            "type": "array",
            "array": [
                { "type": "number", "number": 10 },
                { "type": "number", "number": 20 }
            ]
        }
    }));
    assert_eq!(arr, NotionPropertyValue::Rollup("10, 20".into()));

    let empty = parse_property_value(&json!({
        "type": "rollup",
        "rollup": { "type": "array", "array": [] }
    }));
    assert_eq!(empty, NotionPropertyValue::Rollup(String::new()));

    let num = parse_property_value(&json!({
        "type": "rollup",
        "rollup": { "type": "number", "number": 30 }
    }));
    assert_eq!(num, NotionPropertyValue::Rollup("30".into()));

    let range = parse_property_value(&json!({
        "type": "rollup",
        "rollup": {
            "type": "date",
            "date": { "start": "2026-01-01", "end": "2026-01-05" }
        }
    }));
    assert_eq!(
        range,
        NotionPropertyValue::Rollup("2026-01-01 -> 2026-01-05".into())
    );

    let single_date = parse_property_value(&json!({
        "type": "rollup",
        "rollup": {
            "type": "date",
            "date": { "start": "2026-01-01", "end": null }
        }
    }));
    assert_eq!(
        single_date,
        NotionPropertyValue::Rollup("2026-01-01".into())
    );

    let incomplete = parse_property_value(&json!({
        "type": "rollup",
        "rollup": { "type": "incomplete" }
    }));
    assert_eq!(incomplete, NotionPropertyValue::Rollup(String::new()));
}

#[test]
fn other_user_and_verification_keep_values() {
    assert_eq!(
        parse_property_value(&json!({
            "type": "created_by",
            "created_by": { "name": "Ada" }
        })),
        NotionPropertyValue::Other("Ada".into())
    );
    assert_eq!(
        parse_property_value(&json!({
            "type": "last_edited_by",
            "last_edited_by": { "id": "u1" }
        })),
        NotionPropertyValue::Other("u1".into())
    );
    assert_eq!(
        parse_property_value(&json!({
            "type": "verification",
            "verification": { "state": "verified" }
        })),
        NotionPropertyValue::Other("verified".into())
    );
    assert_eq!(
        parse_property_value(&json!({
            "type": "button",
            "button": {}
        })),
        NotionPropertyValue::Other(String::new())
    );
}

#[test]
fn incomplete_block_ids_reports_unloaded_children_in_order() {
    let blocks = vec![
        NotionBlock {
            id: "blk-child-page".into(),
            block_type: "child_page".into(),
            has_children: true,
            ..Default::default()
        },
        NotionBlock {
            id: "blk-loaded-parent".into(),
            block_type: "toggle".into(),
            has_children: true,
            children: vec![NotionBlock {
                id: "blk-nested-missing".into(),
                block_type: "toggle".into(),
                has_children: true,
                ..Default::default()
            }],
            ..Default::default()
        },
        NotionBlock {
            id: "blk-top-missing".into(),
            block_type: "bulleted_list_item".into(),
            has_children: true,
            ..Default::default()
        },
    ];
    assert_eq!(
        incomplete_block_ids(&blocks),
        vec![
            "blk-nested-missing".to_string(),
            "blk-top-missing".to_string()
        ]
    );
}

#[test]
fn database_schema_preserves_relation_database_id_and_omits_it_for_other_columns() {
    let db_json = json!({
        "object": "database",
        "id": "dddddddd-dddd-dddd-dddd-ddddddddddd1",
        "url": "https://www.notion.so/db-sprint",
        "parent": { "type": "workspace", "workspace": true },
        "title": [{ "plain_text": "Sprint Board" }],
        "properties": {
            "Task Title": { "id": "title", "type": "title", "title": {} },
            "Project": {
                "id": "rel",
                "type": "relation",
                "relation": {
                    "database_id": "dddddddd-dddd-dddd-dddd-ddddddddddd2",
                    "type": "single_property"
                }
            },
            "Priority": {
                "id": "sel",
                "type": "select",
                "select": { "options": [{ "id": "1", "name": "High", "color": "red" }] }
            }
        }
    });

    let db = parse_notion_database(&db_json, "ws-1").unwrap();
    assert_eq!(
        db.schema["Project"].relation_database_id.as_deref(),
        Some("dddddddd-dddd-dddd-dddd-ddddddddddd2")
    );
    assert_eq!(db.schema["Priority"].relation_database_id, None);

    let serialized = serde_json::to_value(&db.schema).unwrap();
    assert_eq!(
        serialized["Project"]["relation_database_id"],
        "dddddddd-dddd-dddd-dddd-ddddddddddd2"
    );
    assert!(serialized["Priority"].get("relation_database_id").is_none());
}

#[test]
fn markdown_table_converts_to_notion_table_and_table_rows() {
    let md = "\
| Area | Status | Owner |
| --- | :---: | ---: |
| **CLI** | Ready | Alice |
| MCP | Audit | Bob | Extra |
| Docs | Draft |

| Not a table without separator |";
    let blocks = markdown_to_notion_blocks(md);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "table");
    assert_eq!(blocks[0]["table"]["table_width"], 3);
    assert_eq!(blocks[0]["table"]["has_column_header"], true);
    let rows = blocks[0]["table"]["children"].as_array().unwrap();
    assert_eq!(rows.len(), 4); // header + 3 body rows
    assert_eq!(rows[0]["type"], "table_row");
    assert_eq!(
        rows[0]["table_row"]["cells"][0][0]["text"]["content"],
        "Area"
    );
    assert_eq!(
        rows[1]["table_row"]["cells"][0][0]["text"]["content"],
        "CLI"
    );
    assert_eq!(
        rows[1]["table_row"]["cells"][0][0]["annotations"]["bold"],
        true
    );
    // Truncated extra cell to width 3
    assert_eq!(rows[2]["table_row"]["cells"].as_array().unwrap().len(), 3);
    // Padded missing cell to width 3
    assert_eq!(rows[3]["table_row"]["cells"].as_array().unwrap().len(), 3);
    assert_eq!(rows[3]["table_row"]["cells"][2][0]["text"]["content"], "");

    // Pipe line without separator remains paragraph
    assert_eq!(blocks[1]["type"], "paragraph");
}

#[test]
fn markdown_nested_lists_attach_children_with_two_level_cap_and_flat_control() {
    // Nested list (2-space and tab indentation, including depth 3 clamped to level 2 sibling)
    let nested_md = "\
- Top item 1
  - Nested bullet item level 2
    - Level 3 clamped sibling
\t- [x] Nested checked todo
- Top item 2";
    let nested = markdown_to_notion_blocks(nested_md);
    assert_eq!(nested.len(), 2);
    assert_eq!(nested[0]["type"], "bulleted_list_item");
    let children = nested[0]["bulleted_list_item"]["children"]
        .as_array()
        .unwrap();
    assert_eq!(children.len(), 3);
    assert_eq!(children[0]["type"], "bulleted_list_item");
    assert_eq!(
        children[0]["bulleted_list_item"]["rich_text"][0]["text"]["content"],
        "Nested bullet item level 2"
    );
    assert!(children[0]["bulleted_list_item"].get("children").is_none());
    assert_eq!(
        children[1]["bulleted_list_item"]["rich_text"][0]["text"]["content"],
        "Level 3 clamped sibling"
    );
    assert_eq!(children[2]["type"], "to_do");
    assert_eq!(children[2]["to_do"]["checked"], true);
    assert!(nested[1]["bulleted_list_item"].get("children").is_none());

    // Control: flat list produces identical top-level blocks without children keys
    let flat_md = "- Alpha\n- Beta\n1. One\n- [ ] Task";
    let flat = markdown_to_notion_blocks(flat_md);
    assert_eq!(flat.len(), 4);
    assert_eq!(flat[0]["type"], "bulleted_list_item");
    assert!(flat[0]["bulleted_list_item"].get("children").is_none());
    assert_eq!(flat[1]["type"], "bulleted_list_item");
    assert!(flat[1]["bulleted_list_item"].get("children").is_none());
    assert_eq!(flat[2]["type"], "numbered_list_item");
    assert!(flat[2]["numbered_list_item"].get("children").is_none());
    assert_eq!(flat[3]["type"], "to_do");
    assert!(flat[3]["to_do"].get("children").is_none());
}

#[test]
fn parser_preserves_file_urls_unknown_props_rollup_variants_and_page_authors() {
    // 1. files property preserves hosted and external URLs alongside names
    let files_prop = parse_property_value(&json!({
        "type": "files",
        "files": [
            {
                "name": "spec.pdf",
                "type": "file",
                "file": { "url": "https://files.notion.so/spec.pdf" }
            },
            {
                "name": "diagram.png",
                "type": "external",
                "external": { "url": "https://cdn.example.com/diagram.png" }
            },
            {
                "name": "legacy-only.txt"
            },
            {
                "type": "external",
                "external": { "url": "https://cdn.example.com/nameless.png" }
            }
        ]
    }));
    assert_eq!(
        files_prop,
        NotionPropertyValue::Files(vec![
            "[spec.pdf](https://files.notion.so/spec.pdf)".into(),
            "[diagram.png](https://cdn.example.com/diagram.png)".into(),
            "legacy-only.txt".into(),
            "https://cdn.example.com/nameless.png".into(),
        ])
    );

    // 2. unknown property types preserve compact JSON/string summary instead of Other("")
    let place_prop = parse_property_value(&json!({
        "type": "place",
        "place": { "name": "Seoul", "lat": 37.5 }
    }));
    match place_prop {
        NotionPropertyValue::Other(ref s) => {
            let parsed: Value = serde_json::from_str(s).unwrap();
            assert_eq!(parsed["name"], "Seoul");
            assert_eq!(parsed["lat"], 37.5);
        }
        other => panic!("expected Other, got {other:?}"),
    }
    assert_eq!(
        parse_property_value(&json!({
            "type": "custom_string",
            "custom_string": "hello world"
        })),
        NotionPropertyValue::Other("hello world".into())
    );

    // 3. rollup preserves non-number/date/array values (string, boolean, structured)
    assert_eq!(
        parse_property_value(&json!({
            "type": "rollup",
            "rollup": { "type": "string", "string": "Approved" }
        })),
        NotionPropertyValue::Rollup("Approved".into())
    );
    assert_eq!(
        parse_property_value(&json!({
            "type": "rollup",
            "rollup": { "type": "boolean", "boolean": true }
        })),
        NotionPropertyValue::Rollup("true".into())
    );
    assert_eq!(
        parse_property_value(&json!({
            "type": "rollup",
            "rollup": { "type": "unsupported", "unsupported": { "reason": "formula" } }
        })),
        NotionPropertyValue::Rollup(r#"{"reason":"formula"}"#.into())
    );

    // 4. parse_notion_page captures created_by and last_edited_by (name or id)
    let page_json = json!({
        "id": "page-authors",
        "url": "https://notion.so/page-authors",
        "parent": { "type": "workspace", "workspace": true },
        "created_by": { "object": "user", "id": "u-1", "name": "Alice Kim" },
        "last_edited_by": { "object": "user", "id": "u-2" },
        "properties": {
            "title": { "type": "title", "title": [{ "plain_text": "Authored" }] }
        }
    });
    let page = parse_notion_page(&page_json, "ws-1").unwrap();
    assert_eq!(page.created_by.as_deref(), Some("Alice Kim"));
    assert_eq!(page.last_edited_by.as_deref(), Some("u-2"));

    // Absent authors serialize cleanly (skipped when None)
    let minimal = parse_notion_page(
        &json!({
            "id": "page-min",
            "properties": { "title": { "type": "title", "title": [{ "plain_text": "Min" }] } }
        }),
        "ws-1",
    )
    .unwrap();
    assert_eq!(minimal.created_by, None);
    assert_eq!(minimal.last_edited_by, None);
    let ser = serde_json::to_value(&minimal).unwrap();
    assert!(ser.get("created_by").is_none());
    assert!(ser.get("last_edited_by").is_none());
}

#[test]
fn table_br_roundtrip_h4_math_inline() {
    // 1. Table cell `\n` -> escape_table_cell -> markdown_to_notion_blocks restores `\n` (0 raw `<br>`)
    let escaped = escape_table_cell("Line1\nLine2");
    assert_eq!(escaped, "Line1<br>Line2");
    let table_md = format!(
        "| Col A | Col B | Col C |\n| --- | --- | --- |\n| {escaped} | A<br/>B | C<br />D |\n| `<br>` | **Bold**<br>_Italic_ | $a+b$ |"
    );
    let blocks = markdown_to_notion_blocks(&table_md);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["type"], "table");
    let rows = blocks[0]["table"]["children"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let cell_1_0 = rows[1]["table_row"]["cells"][0][0]["text"]["content"]
        .as_str()
        .unwrap();
    assert_eq!(cell_1_0, "Line1\nLine2");
    assert!(!cell_1_0.contains("<br"));
    assert_eq!(
        rows[1]["table_row"]["cells"][1][0]["text"]["content"],
        "A\nB"
    );
    assert_eq!(
        rows[1]["table_row"]["cells"][2][0]["text"]["content"],
        "C\nD"
    );
    // Inline code `<br>` stays literal
    assert_eq!(
        rows[2]["table_row"]["cells"][0][0]["text"]["content"],
        "<br>"
    );
    assert_eq!(
        rows[2]["table_row"]["cells"][0][0]["annotations"]["code"],
        true
    );
    // Mixed formatting + <br> in cell
    let mixed_cell = rows[2]["table_row"]["cells"][1].as_array().unwrap();
    assert_eq!(mixed_cell[0]["text"]["content"], "Bold");
    assert_eq!(mixed_cell[0]["annotations"]["bold"], true);
    assert_eq!(mixed_cell[1]["text"]["content"], "\n");
    assert_eq!(mixed_cell[2]["text"]["content"], "Italic");
    assert_eq!(mixed_cell[2]["annotations"]["italic"], true);
    // Inline math in table cell
    assert_eq!(rows[2]["table_row"]["cells"][2][0]["type"], "equation");
    assert_eq!(
        rows[2]["table_row"]["cells"][2][0]["equation"]["expression"],
        "a+b"
    );

    // 2. H4..H6 down-mapped to heading_3 + single-line and multi-line `$$...$$` equation blocks
    let doc_md =
        "#### H4 Title\n##### H5 Title\n###### H6 Title\n\n$$x+y$$\n\n$$\nE = mc^2\n+ 1\n$$";
    let doc_blocks = markdown_to_notion_blocks(doc_md);
    assert_eq!(doc_blocks.len(), 5);
    assert_eq!(doc_blocks[0]["type"], "heading_3");
    assert_eq!(
        doc_blocks[0]["heading_3"]["rich_text"][0]["text"]["content"],
        "H4 Title"
    );
    assert_eq!(doc_blocks[1]["type"], "heading_3");
    assert_eq!(
        doc_blocks[1]["heading_3"]["rich_text"][0]["text"]["content"],
        "H5 Title"
    );
    assert_eq!(doc_blocks[2]["type"], "heading_3");
    assert_eq!(
        doc_blocks[2]["heading_3"]["rich_text"][0]["text"]["content"],
        "H6 Title"
    );
    assert_eq!(doc_blocks[3]["type"], "equation");
    assert_eq!(doc_blocks[3]["equation"]["expression"], "x+y");
    assert_eq!(doc_blocks[4]["type"], "equation");
    assert_eq!(doc_blocks[4]["equation"]["expression"], "E = mc^2\n+ 1");

    // Round-trip parsed Notion equation block back through blocks_to_markdown -> markdown_to_notion_blocks
    let parsed_eq = parse_notion_block(&doc_blocks[4], "p1", None);
    let exported = blocks_to_markdown(&[parsed_eq]);
    let reimported = markdown_to_notion_blocks(&exported);
    assert_eq!(reimported.len(), 1);
    assert_eq!(reimported[0]["type"], "equation");
    assert_eq!(reimported[0]["equation"]["expression"], "E = mc^2\n+ 1");

    // 3. Inline Markdown: _italic_, __bold__, ***both***, ___both___, $a+b$, escapes, intraword _, currency $
    let rich = parse_inline_markdown_rich_text(
        "pre _italic_ __bold__ ***both*** ___also___ $a+b$ \\*lit\\* snake_case_var $5 and $10",
    );
    assert!(rich
        .iter()
        .any(|v| v["text"]["content"] == "italic" && v["annotations"]["italic"] == true));
    assert!(rich
        .iter()
        .any(|v| v["text"]["content"] == "bold" && v["annotations"]["bold"] == true));
    assert!(rich.iter().any(|v| {
        v["text"]["content"] == "both"
            && v["annotations"]["bold"] == true
            && v["annotations"]["italic"] == true
    }));
    assert!(rich.iter().any(|v| {
        v["text"]["content"] == "also"
            && v["annotations"]["bold"] == true
            && v["annotations"]["italic"] == true
    }));
    assert!(rich
        .iter()
        .any(|v| v["type"] == "equation" && v["equation"]["expression"] == "a+b"));
    let plain_joined: String = rich
        .iter()
        .filter(|v| v.get("annotations").is_none() && v["type"] == "text")
        .filter_map(|v| v["text"]["content"].as_str())
        .collect();
    assert!(plain_joined.contains("*lit*"));
    assert!(plain_joined.contains("snake_case_var"));
    assert!(plain_joined.contains("$5 and $10"));

    // 4. Unicode scalar offset contract preserved with multi-byte chars & backslash escapes
    let src = "한글 \\*esc\\* _기울임_ $x^2$ 끝";
    let chars: Vec<char> = src.chars().collect();
    let spans_with_ranges = inline_markdown_spans(src);
    assert_eq!(spans_with_ranges.first().unwrap().0.start, 0);
    assert_eq!(spans_with_ranges.last().unwrap().0.end, chars.len());
    for pair in spans_with_ranges.windows(2) {
        assert_eq!(
            pair[0].0.end, pair[1].0.start,
            "Unicode scalar ranges must be contiguous"
        );
    }
    // Verify parsed equation rich_text preserves plain_text fallback via parse_rich_text_array
    let rt_eq = parse_rich_text_array(Some(&json!(parse_inline_markdown_rich_text("$a+b$"))));
    assert_eq!(rt_eq.len(), 1);
    assert_eq!(rt_eq[0].plain_text, "a+b");
    assert_eq!(
        rt_eq[0].kind,
        RichTextKind::Equation {
            expression: "a+b".into()
        }
    );
}

fn opt_block(
    id: &str,
    block_type: &str,
    kind: NotionBlockKind,
    children: Vec<NotionBlock>,
) -> NotionBlock {
    NotionBlock {
        id: id.into(),
        page_id: "page-opt".into(),
        block_type: block_type.into(),
        has_children: !children.is_empty(),
        kind,
        children,
        ..Default::default()
    }
}

fn opt_para(id: &str, text: &str) -> NotionBlock {
    opt_block(
        id,
        "paragraph",
        NotionBlockKind::Paragraph {
            rich_text: vec![RichTextSpan::plain(text)],
            color: NotionColor::Default,
        },
        Vec::new(),
    )
}

fn opt_detail(blocks: Vec<NotionBlock>) -> NotionPageDetail {
    NotionPageDetail {
        page: NotionPage {
            id: "page-opt".into(),
            ..Default::default()
        },
        markdown: blocks_to_markdown(&blocks),
        blocks,
        comments: Vec::new(),
        comments_error: None,
        media: Vec::new(),
    }
}

fn ids(blocks: &[NotionBlock]) -> Vec<&str> {
    blocks.iter().map(|b| b.id.as_str()).collect()
}

#[test]
fn optimistic_save_keeps_toggle_children_nested_without_duplicates() {
    let code = opt_block(
        "blk-code",
        "code",
        NotionBlockKind::Code {
            rich_text: vec![RichTextSpan::plain("fn a() {\n\n    x\n}")],
            language: "rust".into(),
            caption: Vec::new(),
        },
        Vec::new(),
    );
    let bullet = opt_block(
        "blk-bullet",
        "bulleted_list_item",
        NotionBlockKind::BulletedListItem {
            rich_text: vec![RichTextSpan::plain("Child B")],
            color: NotionColor::Default,
        },
        vec![opt_para("blk-grand", "Grandchild")],
    );
    let toggle = opt_block(
        "blk-toggle",
        "toggle",
        NotionBlockKind::Toggle {
            rich_text: vec![RichTextSpan::plain("Details")],
            color: NotionColor::Default,
        },
        vec![opt_para("blk-child-a", "Child A"), bullet, code],
    );
    let mut detail = opt_detail(vec![
        opt_para("blk-intro", "Intro"),
        toggle,
        opt_para("blk-outro", "Outro"),
    ]);

    // Editing a sibling leaves the unchanged toggle's subtree exactly as it was.
    let edited = detail.markdown.replace("Outro", "Outro edited");
    apply_optimistic_markdown_to_detail(&mut detail, &edited);
    assert_eq!(
        ids(&detail.blocks),
        vec!["blk-intro", "blk-toggle", "blk-outro"]
    );
    assert_eq!(detail.blocks[2].plain_text(), "Outro edited");
    let toggle = &detail.blocks[1];
    assert!(toggle.has_children);
    assert_eq!(
        ids(&toggle.children),
        vec!["blk-child-a", "blk-bullet", "blk-code"]
    );
    assert_eq!(ids(&toggle.children[1].children), vec!["blk-grand"]);
    assert_eq!(toggle.children[2].plain_text(), "fn a() {\n\n    x\n}");

    // Editing a child line updates it in place under its toggle (same ID, no copies).
    let edited = detail.markdown.replace("Child A", "Child A2");
    apply_optimistic_markdown_to_detail(&mut detail, &edited);
    assert_eq!(
        ids(&detail.blocks),
        vec!["blk-intro", "blk-toggle", "blk-outro"]
    );
    let toggle = &detail.blocks[1];
    assert_eq!(
        ids(&toggle.children),
        vec!["blk-child-a", "blk-bullet", "blk-code"]
    );
    assert_eq!(toggle.children[0].plain_text(), "Child A2");
    assert_eq!(ids(&toggle.children[1].children), vec!["blk-grand"]);

    // A child added under the toggle stays nested with a placeholder ID.
    let edited = detail
        .markdown
        .replace("  Child A2", "  Child A2\n\n  Child New");
    apply_optimistic_markdown_to_detail(&mut detail, &edited);
    assert_eq!(detail.blocks.len(), 3);
    let toggle = &detail.blocks[1];
    assert_eq!(toggle.children.len(), 4);
    assert_eq!(toggle.children[1].plain_text(), "Child New");
    assert!(toggle.children[1].id.starts_with("__optimistic_"));
    assert_eq!(
        toggle.children[1].parent_block_id.as_deref(),
        Some("blk-toggle")
    );
}

#[test]
fn optimistic_save_preserves_toggleable_heading_state_and_children() {
    let heading = opt_block(
        "blk-h2",
        "heading_2",
        NotionBlockKind::Heading2 {
            rich_text: vec![RichTextSpan::plain("Section")],
            is_toggleable: true,
            color: NotionColor::Default,
        },
        vec![opt_para("blk-h2-child", "Inside")],
    );
    let mut unloaded = opt_block(
        "blk-h3",
        "heading_3",
        NotionBlockKind::Heading3 {
            rich_text: vec![RichTextSpan::plain("Later")],
            is_toggleable: true,
            color: NotionColor::Default,
        },
        Vec::new(),
    );
    unloaded.has_children = true; // children beyond the fetched tree, not loaded yet
    let mut detail = opt_detail(vec![heading, unloaded, opt_para("blk-end", "End")]);

    let edited = detail
        .markdown
        .replace("## Section", "## Section renamed")
        .replace("### Later", "### Later renamed");
    apply_optimistic_markdown_to_detail(&mut detail, &edited);

    assert_eq!(ids(&detail.blocks), vec!["blk-h2", "blk-h3", "blk-end"]);
    match &detail.blocks[0].kind {
        NotionBlockKind::Heading2 {
            rich_text,
            is_toggleable,
            ..
        } => {
            assert!(
                *is_toggleable,
                "edited toggleable heading must stay toggleable"
            );
            assert_eq!(spans_plain_text(rich_text), "Section renamed");
        }
        other => panic!("expected heading_2, got {other:?}"),
    }
    assert_eq!(ids(&detail.blocks[0].children), vec!["blk-h2-child"]);
    assert!(matches!(
        detail.blocks[1].kind,
        NotionBlockKind::Heading3 {
            is_toggleable: true,
            ..
        }
    ));
    assert!(
        detail.blocks[1].has_children,
        "unloaded children stay fetchable"
    );
    assert!(detail.blocks[1].children.is_empty());
    assert!(!detail.blocks.iter().any(|b| b.plain_text() == "Inside"));
}
