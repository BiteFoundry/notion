use std::collections::BTreeMap;

use super::*;

#[test]
fn test_normalize_and_extract_notion_ids() {
    assert_eq!(
        normalize_notion_id("1234567890abcdef1234567890abcdef"),
        "12345678-90ab-cdef-1234-567890abcdef"
    );
    assert_eq!(
        normalize_notion_id("12345678-90AB-CDEF-1234-567890ABCDEF"),
        "12345678-90ab-cdef-1234-567890abcdef"
    );
    assert_eq!(
        extract_id_from_notion_url(
            "https://www.notion.so/acme/Project-Spec-1234567890abcdef1234567890abcdef?pvs=4"
        ),
        Some("12345678-90ab-cdef-1234-567890abcdef".to_string())
    );
}

#[test]
fn test_extract_id_peek_trailing_slash_and_hyphenated() {
    const A: &str = "1234567890abcdef1234567890abcdef";
    const B: &str = "abcdefabcdefabcdefabcdefabcdef12";
    const V: &str = "00000000000000000000000000000099";
    let a = Some("12345678-90ab-cdef-1234-567890abcdef".to_string());
    let b = Some("abcdefab-cdef-abcd-efab-cdefabcdef12".to_string());

    // (input, path ID, page ID)
    let cases: Vec<(String, Option<String>, Option<String>)> = vec![
        (
            format!("https://www.notion.so/acme/Spec-{A}?pvs=4"),
            a.clone(),
            a.clone(),
        ),
        (
            format!("https://www.notion.so/acme/Spec-{A}/"),
            a.clone(),
            a.clone(),
        ),
        (
            "https://www.notion.so/12345678-90ab-cdef-1234-567890abcdef".to_string(),
            a.clone(),
            a.clone(),
        ),
        (
            "https://www.notion.so/acme/Spec-12345678-90ab-cdef-1234-567890abcdef#block"
                .to_string(),
            a.clone(),
            a.clone(),
        ),
        (
            format!("https://www.notion.so/{A}?v={V}&p={B}&pm=s"),
            a.clone(),
            b.clone(),
        ),
        (
            format!("https://www.notion.so/{A}?v={V}&p=abcdefab-cdef-abcd-efab-cdefabcdef12"),
            a.clone(),
            b.clone(),
        ),
        (
            format!("https://www.notion.so/{A}?p=not-an-id"),
            a.clone(),
            a.clone(),
        ),
        (
            format!("https://www.notion.so/{A}?v={V}"),
            a.clone(),
            a.clone(),
        ),
        // `pvs=` and other keys ending in "p" are not the peek parameter.
        (
            format!("https://www.notion.so/{A}?pvs={B}&xp={B}"),
            a.clone(),
            a.clone(),
        ),
        // A slug that itself ends in hex characters still yields the last 32.
        (
            format!("https://www.notion.so/acme/Decade-abc-{A}"),
            a.clone(),
            a.clone(),
        ),
        // Scheme-less input keeps working.
        (format!("notion.so/acme/Spec-{A}"), a.clone(), a.clone()),
        (format!("https://example.com/{A}"), None, None),
        ("https://www.notion.so/acme/".to_string(), None, None),
        ("https://www.notion.so".to_string(), None, None),
        (
            format!("https://www.notion.so/Spec-{}", &A[..31]),
            None,
            None,
        ),
    ];
    for (input, path_id, page_id) in cases {
        assert_eq!(extract_id_from_notion_url(&input), path_id, "path: {input}");
        assert_eq!(
            extract_page_id_from_notion_url(&input),
            page_id,
            "page: {input}"
        );
    }
}

#[test]
fn test_database_rows_event_without_truncation_flag_parses() {
    let json = r#"{"type":"database_rows_updated","data":{"database_id":"db-1","database":null,"rows":[]}}"#;
    match serde_json::from_str::<CoreEvent>(json).unwrap() {
        CoreEvent::DatabaseRowsUpdated { rows_truncated, .. } => assert!(!rows_truncated),
        other => panic!("unexpected event {other:?}"),
    }
}

#[test]
fn test_constant_time_eq() {
    use bitefoundry_runtime::constant_time_eq;
    assert!(constant_time_eq(b"secret", b"secret"));
    assert!(!constant_time_eq(b"secret", b"secreT"));
    assert!(!constant_time_eq(b"secret", b"secret1"));
    assert!(constant_time_eq(b"", b""));
}

#[test]
fn test_notion_color_parsing() {
    assert_eq!(
        NotionColor::from_notion_str(Some("blue")),
        NotionColor::Blue
    );
    assert_eq!(
        NotionColor::from_notion_str(Some("yellow_background")),
        NotionColor::Yellow
    );
    assert_eq!(NotionColor::from_notion_str(None), NotionColor::Default);
}

#[test]
fn compact_lists_omissions_and_hint() {
    let block = |id: &str| NotionBlock {
        id: id.into(),
        block_type: "paragraph".into(),
        ..Default::default()
    };
    let comment = |id: &str| NotionComment {
        id: id.into(),
        page_id: "p1".into(),
        body: "ignored".into(),
        ..Default::default()
    };
    let detail = NotionPageDetail {
        page: NotionPage {
            id: "p1".into(),
            title: "Spec".into(),
            last_edited_time: Some("2026-11-01T00:00:00.000Z".into()),
            ..Default::default()
        },
        blocks: vec![block("b1"), block("b2")],
        comments: vec![comment("c1"), comment("c2"), comment("c3")],
        comments_error: Some("ignored".into()),
        markdown: "hello".into(),
        media: Vec::new(),
    };

    let cached = detail.compact("H".into(), "cached", Some(1), None);
    assert_eq!(cached["omitted"]["blocks"], 2);
    assert_eq!(cached["omitted"]["comments"], 1);
    assert_eq!(cached["omitted"]["media"], 0);
    assert_eq!(cached["comments_state"], "cached");
    assert!(cached.get("comments_error").is_none());
    let fields: Vec<&str> = cached["omitted"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!fields.contains(&"page.properties"));
    assert!(!fields.contains(&"page.id"));
    assert_eq!(cached["omitted"]["properties"], serde_json::json!([]));
    assert_eq!(cached["hint"], "H");

    let failed = detail.compact("H".into(), "failed", None, Some("E"));
    assert!(failed["omitted"]["comments"].is_null());
    assert_eq!(failed["comments_state"], "failed");
    assert_eq!(failed["comments_error"], "E");

    let not_fetched = detail.compact("H".into(), "not_fetched", None, None);
    assert!(not_fetched["omitted"]["comments"].is_null());
    assert_eq!(not_fetched["comments_state"], "not_fetched");
    assert!(not_fetched.get("comments_error").is_none());
    assert!(not_fetched.get("comments_has_more").is_none());
}

#[test]
fn compact_surfaces_populated_properties_and_project_fields_selects_cleanly() {
    let mut props = BTreeMap::new();
    props.insert(
        "Status".into(),
        NotionPropertyValue::Status(Some(SelectOption {
            id: Some("s1".into()),
            name: "In Progress".into(),
            color: NotionColor::Blue,
        })),
    );
    props.insert(
        "Acceptance Criteria".into(),
        NotionPropertyValue::RichText("Must pass all unit tests".into()),
    );
    props.insert(
        "Empty Notes".into(),
        NotionPropertyValue::RichText(String::new()),
    );
    props.insert("Empty Url".into(), NotionPropertyValue::Url(None));
    props.insert("Done".into(), NotionPropertyValue::Checkbox(false));

    let detail = NotionPageDetail {
        page: NotionPage {
            id: "p-spec".into(),
            title: "Feature Spec".into(),
            url: "https://www.notion.so/p-spec".into(),
            parent_type: "database_id".into(),
            parent_id: Some("db-1".into()),
            created_time: Some("2026-01-01T00:00:00Z".into()),
            last_edited_time: Some("2026-11-01T00:00:00Z".into()),
            created_by: Some("Alice".into()),
            last_edited_by: Some("Bob".into()),
            properties: props,
            ..Default::default()
        },
        markdown: "## Body\nHello".into(),
        ..Default::default()
    };

    let compact = detail.compact("hint".into(), "not_fetched", None, None);
    // Sorted by name, empty properties filtered out.
    assert_eq!(
        compact["omitted"]["properties"],
        serde_json::json!([
            { "name": "Acceptance Criteria", "type": "rich_text" },
            { "name": "Done", "type": "checkbox" },
            { "name": "Status", "type": "status" }
        ])
    );

    // Requesting dynamic properties (case-insensitive + properties. prefix) + standard fields + missing
    let projected = detail.project_fields(
        &[
            "acceptance criteria".into(),
            "properties.Status".into(),
            "url".into(),
            "parent".into(),
            "created_by".into(),
            "last_edited_by".into(),
            "body_markdown".into(),
            "Does Not Exist".into(),
        ],
        None,
    );
    assert_eq!(projected["id"], "p-spec");
    assert_eq!(projected["title"], "Feature Spec");
    assert_eq!(projected["url"], "https://www.notion.so/p-spec");
    assert_eq!(
        projected["parent"],
        serde_json::json!({ "parent_type": "database_id", "parent_id": "db-1" })
    );
    assert_eq!(projected["created_by"], "Alice");
    assert_eq!(projected["last_edited_by"], "Bob");
    assert_eq!(projected["body_markdown"], "## Body\nHello");
    assert_eq!(
        projected["properties"]["Acceptance Criteria"]["value"],
        "Must pass all unit tests"
    );
    assert_eq!(
        projected["properties"]["Status"]["value"]["name"],
        "In Progress"
    );
    assert!(projected["properties"].get("Done").is_none());
    assert_eq!(
        projected["missing_fields"],
        serde_json::json!(["Does Not Exist"])
    );
    assert!(projected.get("comments").is_none());
    assert!(projected.get("blocks").is_none());

    // Needs analysis: properties-only needs neither blocks nor comments.
    assert_eq!(
        NotionPageDetail::requested_fields_needs(&[
            "Acceptance Criteria".into(),
            "Status".into(),
            "url".into(),
            "created_by".into()
        ]),
        (false, false)
    );
    assert_eq!(
        NotionPageDetail::requested_fields_needs(&["body_markdown".into(), "Status".into()]),
        (true, false)
    );
    assert_eq!(
        NotionPageDetail::requested_fields_needs(&["comments".into()]),
        (false, true)
    );
}

#[test]
fn full_json_caps_serialized_comments_at_detail_limit_without_mutating_detail() {
    let make_comments = |n: usize| -> Vec<NotionComment> {
        (0..n)
            .map(|i| NotionComment {
                id: format!("c-{i}"),
                page_id: "p1".into(),
                body: format!("body-{i}"),
                ..Default::default()
            })
            .collect()
    };

    let exact_detail = NotionPageDetail {
        page: NotionPage {
            id: "p1".into(),
            title: "Exact 2000".into(),
            ..Default::default()
        },
        comments: make_comments(crate::notion::DETAIL_COMMENTS_LIMIT),
        ..Default::default()
    };
    let exact_json = exact_detail.full_json(false);
    assert_eq!(
        exact_json["comments"].as_array().unwrap().len(),
        crate::notion::DETAIL_COMMENTS_LIMIT
    );
    assert_eq!(exact_json["comments_has_more"], false);
    assert_eq!(exact_json["incomplete_blocks"], serde_json::json!([]));
    assert!(exact_json.get("comments_error").is_none());

    let partial_detail = NotionPageDetail {
        page: NotionPage {
            id: "p2".into(),
            title: "Partial 2001".into(),
            ..Default::default()
        },
        comments: make_comments(crate::notion::DETAIL_COMMENTS_LIMIT + 1),
        ..Default::default()
    };
    let partial_json = partial_detail.full_json(true);
    let serialized = partial_json["comments"].as_array().unwrap();
    assert_eq!(serialized.len(), crate::notion::DETAIL_COMMENTS_LIMIT);
    assert_eq!(serialized.first().unwrap()["id"], "c-0");
    assert_eq!(serialized.last().unwrap()["id"], "c-1999");
    assert_eq!(partial_json["comments_has_more"], true);
    // The 2,001st lookahead entry remains intact on the in-memory detail.
    assert_eq!(
        partial_detail.comments.len(),
        crate::notion::DETAIL_COMMENTS_LIMIT + 1
    );
    assert_eq!(partial_detail.comments[2000].id, "c-2000");
}
