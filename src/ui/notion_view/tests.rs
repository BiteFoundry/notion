use std::collections::BTreeMap;
use std::sync::Arc;

use ratatui::{backend::TestBackend, text::Line, Terminal};
use unicode_width::UnicodeWidthStr;

use super::{
    blocks::toggle_children_hint,
    cache::{
        BlockRenderCache, BlockRenderKey, RenderedBlock, BLOCK_RENDER_CACHE,
        BLOCK_RENDER_CACHE_MAX, RENDERED_BLOCKS,
    },
    scene::{build_page_canvas_scene, database_truncation_banner},
    EDITORIAL_MAX_COLS,
};
use crate::{
    auth::AuthManager,
    config::{AppConfig, PageWidthMode},
    models::{
        DatabaseViewMode, NotionBlock, NotionBlockKind, NotionColor, NotionDatabase, NotionPage,
        NotionPageDetail, NotionPropertySchema, NotionPropertyValue, RichTextAnnotations,
        RichTextSpan, SelectOption,
    },
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncController},
    ui::{
        self,
        app::{AppState, CanvasView, Focus, UiState, VisibleBlock},
        hitmap::{ButtonId, HitTarget},
    },
};

fn make_test_app_and_ui() -> (AppState, UiState) {
    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_track_d_test_token");
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = tokio::sync::watch::channel(FocusTarget::default());
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, _ui_rx) = tokio::sync::mpsc::unbounded_channel();
    let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

    let mut ui_state = UiState::from_config(&cfg);
    ui_state.show_sidebar = false;
    ui_state.focus = Focus::Canvas;
    let app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);
    (app, ui_state)
}

/// Strips decorative wrapping chrome (box borders, quote/callout/code rails, gutter,
/// and horizontal rules) plus whitespace, and reassembles multi-line box-table columns
/// vertically per section so Centered and Full views can be compared sequence-for-sequence
/// with zero character loss or reordering tolerance.
fn normalize_visible_content(lines: &[String]) -> String {
    let strip_chrome = |s: &str, out: &mut String| {
        for ch in s.chars() {
            if ch.is_whitespace()
                || matches!(
                    ch,
                    '│' | '┃'
                        | '─'
                        | '┌'
                        | '┬'
                        | '┐'
                        | '├'
                        | '┼'
                        | '┤'
                        | '└'
                        | '┴'
                        | '┘'
                        | '╭'
                        | '╰'
                        | '▎'
                )
            {
                continue;
            }
            out.push(ch);
        }
    };

    let flush_table_section = |cols: &mut Vec<String>, out: &mut String| {
        for col in cols.drain(..) {
            out.push_str(&col);
        }
    };

    let mut out = String::new();
    let mut in_box_table = false;
    let mut table_cols: Vec<String> = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if trimmed.contains('┌') && trimmed.contains('┐') {
            in_box_table = true;
            flush_table_section(&mut table_cols, &mut out);
            continue;
        }
        if in_box_table {
            if trimmed.contains('├') && trimmed.contains('┤') {
                flush_table_section(&mut table_cols, &mut out);
                continue;
            }
            if trimmed.contains('└') && trimmed.contains('┘') {
                flush_table_section(&mut table_cols, &mut out);
                in_box_table = false;
                continue;
            }
            if let (Some(first), Some(last)) = (line.find('│'), line.rfind('│')) {
                if last > first {
                    let inner = &line[first + '│'.len_utf8()..last];
                    for (c_idx, cell) in inner.split('│').enumerate() {
                        if c_idx >= table_cols.len() {
                            table_cols.resize_with(c_idx + 1, String::new);
                        }
                        strip_chrome(cell, &mut table_cols[c_idx]);
                    }
                    continue;
                }
            }
        }
        strip_chrome(line, &mut out);
    }
    flush_table_section(&mut table_cols, &mut out);
    out
}

fn line_to_string(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn render_all_canvas_buffer_rows(
    app: &mut AppState,
    ui: &mut UiState,
    width: u16,
    height: u16,
    expected_content_x: u16,
    expected_content_w: u16,
) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let view_h = height.saturating_sub(2) as usize; // top breadcrumb + bottom status
    let detail = app.active_page_detail.as_ref().unwrap();
    let total = build_page_canvas_scene(app, detail, ui, &ui.theme.clone(), expected_content_w)
        .total_lines();

    let mut collected: Vec<String> = Vec::with_capacity(total);
    ui.canvas_follow_selected = false;
    let mut scroll = 0usize;
    while collected.len() < total {
        ui.canvas_scroll = scroll as u16;
        terminal
            .draw(|frame| {
                ui::draw(frame, app, ui);
            })
            .unwrap();

        let actual_scroll = ui.canvas_scroll as usize;
        let buf = terminal.backend().buffer();
        for row_offset in 0..view_h {
            let line_idx = actual_scroll + row_offset;
            if line_idx < collected.len() || line_idx >= total {
                continue;
            }
            let y = 1 + row_offset as u16;
            let mut row_str = String::new();
            let mut x = expected_content_x;
            let end_x = expected_content_x + expected_content_w;
            while x < end_x {
                let sym = buf[(x, y)].symbol();
                row_str.push_str(sym);
                x = x.saturating_add(sym.width().max(1) as u16);
            }
            collected.push(row_str);
        }

        if collected.len() >= total {
            break;
        }
        let next_scroll = collected.len();
        if next_scroll <= scroll {
            break;
        }
        scroll = next_scroll;
    }
    collected
}

#[test]
fn test_centered_and_full_width_modes_lossless_parity_and_shift_enter() {
    let (mut app, mut ui) = make_test_app_and_ui();
    app.active_view = CanvasView::Page;
    app.active_page_id = Some("page-track-d".into());

    // 6 diverse properties (Korean + ASCII + pills + checkbox)
    let mut properties = BTreeMap::new();
    properties.insert(
        "상태".into(),
        NotionPropertyValue::Status(Some(SelectOption {
            id: Some("st-1".into()),
            name: "진행중".into(),
            color: NotionColor::Blue,
        })),
    );
    properties.insert(
        "담당자".into(),
        NotionPropertyValue::People(vec!["김민수".into(), "이서연".into()]),
    );
    properties.insert(
        "우선순위".into(),
        NotionPropertyValue::Select(Some(SelectOption {
            id: Some("pr-1".into()),
            name: "긴급 P0".into(),
            color: NotionColor::Red,
        })),
    );
    properties.insert(
        "태그".into(),
        NotionPropertyValue::MultiSelect(vec![
            SelectOption {
                id: Some("t-1".into()),
                name: "레이아웃".into(),
                color: NotionColor::Purple,
            },
            SelectOption {
                id: Some("t-2".into()),
                name: "무손실래핑".into(),
                color: NotionColor::Green,
            },
        ]),
    );
    properties.insert("검토완료".into(), NotionPropertyValue::Checkbox(true));
    properties.insert(
        "목표일".into(),
        NotionPropertyValue::Date {
            start: Some("2026-11-25".into()),
            end: Some("2026-12-01".into()),
        },
    );

    // 80+ char Korean paragraph
    let korean_paragraph = "중앙정렬 팔십팔 컬럼 모드와 전체 폭 백오십육 컬럼 모드를 전환하더라도 한글 문단과 영문 식별자 그리고 강조 스타일이 단 한 글자도 조용히 잘리지 않고 온전히 줄바꿈되어 모두 표시되어야 합니다.";
    assert!(korean_paragraph.chars().count() >= 80);

    // 3-line Shift+Enter callout
    let callout_l1 = "콜아웃첫줄: Shift+Enter 첫 번째 안내 문구입니다.";
    let callout_l2 = "콜아웃둘째줄: 명시적 개행이 별도 행으로 보존되어야 합니다.";
    let callout_l3 = "콜아웃셋째줄: 마지막 줄까지 배경과 세로 막대가 유지됩니다.";

    // Long quote
    let quote_text = "좋은 터미널 레이아웃은 화면 폭이 좁아져도 정보를 조용히 버리지 않고 읽기 쉬운 행잉 인덴트로 자연스럽게 이어서 보여줍니다.";

    // Numbered list items
    let numbered_1 = "첫 번째 번호 항목으로 중앙 정렬 모드에서 두 줄 이상으로 깔끔하게 줄바꿈되어 번호 폭만큼 행잉 인덴트를 유지합니다.";
    let numbered_2 = "두 번째 번호 항목은 한글과 EnglishTokenWithoutBreaks_2026_TrackD_Verification 을 함께 포함합니다.";

    // 4-column Korean table (cells wider than the old 28-col hard cap + embedded Shift+Enter)
    let mk_cell = |s: &str| vec![RichTextSpan::plain(s)];
    let table_block = NotionBlock {
        id: "blk-table".into(),
        page_id: "page-track-d".into(),
        kind: NotionBlockKind::Table {
            table_width: 4,
            has_column_header: true,
            has_row_header: false,
        },
        has_children: true,
        children: vec![
            NotionBlock {
                id: "tr-0".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::TableRow {
                    cells: vec![
                        mk_cell("항목명"),
                        mk_cell("담당자"),
                        mk_cell("진행상태"),
                        mk_cell("상세검증설명"),
                    ],
                },
                ..Default::default()
            },
            NotionBlock {
                id: "tr-1".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::TableRow {
                    cells: vec![
                        mk_cell("스타일래핑"),
                        mk_cell("김민수"),
                        mk_cell("진행중"),
                        mk_cell("기존 스물여덟 컬럼 상한을 제거하고 긴 한글 설명도 여러 줄로 무손실 표시합니다\n개행셀보존확인"),
                    ],
                },
                ..Default::default()
            },
            NotionBlock {
                id: "tr-2".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::TableRow {
                    cells: vec![
                        mk_cell("표정렬검증"),
                        mk_cell("이서연"),
                        mk_cell("완료"),
                        mk_cell("한글과 ASCII 폭을 unicode_width 로 계산해 세로 경계선이 정확히 일치합니다"),
                    ],
                },
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    // 120+ char code block with tab indentation
    let code_line = "\tlet result = bitefoundry_html::layout::wrap_styled_spans(&styled_spans, content_width, WrapPrefix { first: &first_prefix, cont: &cont_prefix }); // end_of_120_char_code_marker";
    assert!(code_line.len() >= 120);

    app.active_page_detail = Some(NotionPageDetail {
        page: NotionPage {
            id: "page-track-d".into(),
            title: "트랙 D 무손실 래핑 검증 페이지 — Centered 88 vs Full 156 Parity Document Title"
                .into(),
            icon: Some("📘".into()),
            is_favorite: true,
            properties,
            last_edited_time: Some("2026-11-25T16:30:00Z".into()),
            ..Default::default()
        },
        blocks: vec![
            NotionBlock {
                id: "blk-p".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::Paragraph {
                    rich_text: vec![
                        RichTextSpan::plain(korean_paragraph),
                        RichTextSpan {
                            plain_text: " [강조키워드]".into(),
                            annotations: RichTextAnnotations {
                                bold: true,
                                color: NotionColor::Blue,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    ],
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-callout".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::Callout {
                    rich_text: vec![RichTextSpan::plain(format!(
                        "{callout_l1}\n{callout_l2}\n{callout_l3}"
                    ))],
                    icon: Some("💡".into()),
                    color: NotionColor::Yellow,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-quote".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::Quote {
                    rich_text: vec![RichTextSpan::plain(quote_text)],
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-num-1".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::NumberedListItem {
                    rich_text: vec![RichTextSpan::plain(numbered_1)],
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "blk-num-2".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::NumberedListItem {
                    rich_text: vec![RichTextSpan::plain(numbered_2)],
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            table_block,
            NotionBlock {
                id: "blk-code".into(),
                page_id: "page-track-d".into(),
                kind: NotionBlockKind::Code {
                    rich_text: vec![RichTextSpan::plain(code_line)],
                    language: "rust".into(),
                    caption: Vec::new(),
                },
                ..Default::default()
            },
        ],
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: Vec::new(),
    });

    let detail = app.active_page_detail.as_ref().unwrap();
    let theme = ui.theme.clone();

    // 1. Direct line-level width invariants at Centered (88) and Full (156)
    let centered_lines =
        build_page_canvas_scene(&app, detail, &ui, &theme, EDITORIAL_MAX_COLS).flatten_lines();
    let full_lines = build_page_canvas_scene(&app, detail, &ui, &theme, 156).flatten_lines();

    for (i, (line, _)) in centered_lines.iter().enumerate() {
        assert!(
            line.width() <= 88,
            "Centered line {i} width {} exceeded 88: {:?}",
            line.width(),
            line_to_string(line)
        );
    }
    for (i, (line, _)) in full_lines.iter().enumerate() {
        assert!(
            line.width() <= 156,
            "Full line {i} width {} exceeded 156: {:?}",
            line.width(),
            line_to_string(line)
        );
    }
    assert!(
        centered_lines.len() > full_lines.len(),
        "Centered (88) should wrap into more lines than Full (156)"
    );

    let centered_line_strs: Vec<String> = centered_lines
        .iter()
        .map(|(l, _)| line_to_string(l))
        .collect();
    let full_line_strs: Vec<String> = full_lines.iter().map(|(l, _)| line_to_string(l)).collect();
    assert_eq!(
        normalize_visible_content(&centered_line_strs),
        normalize_visible_content(&full_line_strs),
        "Direct rendered lines must have 100% character parity between Centered (88) and Full (156)"
    );

    // Verify Callout continuation lines retain `┃ ` and card_bg
    let callout_l2_line = centered_lines
        .iter()
        .find(|(l, _)| line_to_string(l).contains("콜아웃둘째줄"))
        .expect("callout Shift+Enter line 2 present");
    assert!(
        line_to_string(&callout_l2_line.0).contains("┃ "),
        "callout continuation line must keep ┃ rail"
    );
    assert_eq!(
        callout_l2_line.0.style.bg,
        Some(theme.bg_card),
        "callout continuation line must keep card_bg"
    );

    // 2. End-to-end TestBackend::new(160, 40) rendering in Centered (88) vs Full (156)
    ui.page_width = PageWidthMode::Centered;
    let centered_buf_rows =
        render_all_canvas_buffer_rows(&mut app, &mut ui, 160, 40, (160 - 88) / 2, 88);

    ui.page_width = PageWidthMode::Full;
    let full_buf_rows = render_all_canvas_buffer_rows(&mut app, &mut ui, 160, 40, 2, 156);

    assert_eq!(
        normalize_visible_content(&centered_buf_rows),
        normalize_visible_content(&full_buf_rows),
        "TestBackend(160, 40) Centered (88) and Full (156) buffers must have 100% lossless content parity"
    );

    // Verify all 3 Shift+Enter callout lines appear on 3 distinct rows in BOTH modes
    for (mode_name, rows) in [("Centered", &centered_buf_rows), ("Full", &full_buf_rows)] {
        let r1 = rows
            .iter()
            .position(|r| r.contains("콜아웃첫줄"))
            .unwrap_or_else(|| panic!("{mode_name}: missing callout line 1"));
        let r2 = rows
            .iter()
            .position(|r| r.contains("콜아웃둘째줄"))
            .unwrap_or_else(|| panic!("{mode_name}: missing callout line 2"));
        let r3 = rows
            .iter()
            .position(|r| r.contains("콜아웃셋째줄"))
            .unwrap_or_else(|| panic!("{mode_name}: missing callout line 3"));
        assert!(
            r1 < r2 && r2 < r3,
            "{mode_name}: Shift+Enter callout lines must be on distinct ordered rows (got r1={r1}, r2={r2}, r3={r3})"
        );

        // Verify key markers from all content blocks survived in the rendered buffer
        let joined = rows.join("\n");
        assert!(
            joined.contains("end_of_120_char_code_marker"),
            "{mode_name}: 120-char code tail must not be truncated"
        );
        assert!(
            joined.contains("개행셀보존확인"),
            "{mode_name}: table cell embedded newline content must be preserved"
        );
        assert!(
            joined.contains("2026-12-01"),
            "{mode_name}: 6th property value must wrap and stay visible"
        );
        assert!(
            joined.contains("EnglishTokenWithoutBreaks_2026_TrackD_Verification"),
            "{mode_name}: long token in numbered list must stay lossless"
        );
    }

    // 3. Database Table View: Korean header `│` pipes must align exactly with data rows
    let mut schema = BTreeMap::new();
    schema.insert(
        "이름".into(),
        NotionPropertySchema {
            id: "title".into(),
            name: "이름".into(),
            prop_type: "title".into(),
            ..Default::default()
        },
    );
    schema.insert(
        "상태".into(),
        NotionPropertySchema {
            id: "status".into(),
            name: "상태".into(),
            prop_type: "status".into(),
            ..Default::default()
        },
    );
    schema.insert(
        "담당자".into(),
        NotionPropertySchema {
            id: "owner".into(),
            name: "담당자".into(),
            prop_type: "rich_text".into(),
            ..Default::default()
        },
    );
    schema.insert(
        "우선순위".into(),
        NotionPropertySchema {
            id: "priority".into(),
            name: "우선순위".into(),
            prop_type: "select".into(),
            ..Default::default()
        },
    );
    app.databases = vec![NotionDatabase {
        id: "db-kr".into(),
        title: "스프린트 보드".into(),
        schema,
        ..Default::default()
    }];
    app.active_database_id = Some("db-kr".into());
    app.active_view = CanvasView::Database;
    ui.db_view_mode = DatabaseViewMode::Table;

    let make_db_row = |id: &str, title: &str, st: &str, owner: &str, prio: &str| {
        let mut props = BTreeMap::new();
        props.insert(
            "상태".into(),
            NotionPropertyValue::Status(Some(SelectOption {
                id: None,
                name: st.into(),
                color: NotionColor::Blue,
            })),
        );
        props.insert("담당자".into(), NotionPropertyValue::RichText(owner.into()));
        props.insert(
            "우선순위".into(),
            NotionPropertyValue::Select(Some(SelectOption {
                id: None,
                name: prio.into(),
                color: NotionColor::Green,
            })),
        );
        NotionPage {
            id: id.into(),
            title: title.into(),
            icon: Some("📄".into()),
            properties: props,
            ..Default::default()
        }
    };
    app.active_database_rows = vec![
        make_db_row("r1", "한글 페이지 작업", "진행중", "김민수", "높음"),
        make_db_row("r2", "ASCII Task Item", "Done", "Alice", "Low"),
    ];

    let mut db_terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
    db_terminal
        .draw(|frame| {
            ui::draw(frame, &mut app, &mut ui);
        })
        .unwrap();

    let db_buf = db_terminal.backend().buffer();
    let row_pipe_cols = |y: u16| -> Vec<u16> {
        (0..160u16)
            .filter(|&x| db_buf[(x, y)].symbol() == "│")
            .collect()
    };
    let row_text = |y: u16| -> String {
        let mut s = String::new();
        let mut x = 0u16;
        while x < 160 {
            let sym = db_buf[(x, y)].symbol();
            s.push_str(sym);
            x = x.saturating_add(sym.width().max(1) as u16);
        }
        s
    };

    let header_y = (0..40u16)
        .find(|&y| {
            let txt = row_text(y);
            txt.contains("Name") && txt.contains("상태") && txt.contains("담당자")
        })
        .expect("DB table Korean header row rendered");
    let data_y1 = (0..40u16)
        .find(|&y| row_text(y).contains("한글 페이지 작업"))
        .expect("DB table Korean data row 1 rendered");
    let data_y2 = (0..40u16)
        .find(|&y| row_text(y).contains("ASCII Task Item"))
        .expect("DB table ASCII data row 2 rendered");

    let header_pipes = row_pipe_cols(header_y);
    assert_eq!(
        header_pipes.len(),
        3,
        "expected 3 column separator pipes for 3 extra Korean columns"
    );
    assert_eq!(
        header_pipes,
        row_pipe_cols(data_y1),
        "DB Korean header `│` columns must align exactly with Korean data row"
    );
    assert_eq!(
        header_pipes,
        row_pipe_cols(data_y2),
        "DB Korean header `│` columns must align exactly with ASCII data row"
    );
}

#[test]
fn test_narrow_width_wrapping_action_pills_inline_hits_and_all_blocks() {
    let (mut app, mut ui) = make_test_app_and_ui();
    app.active_view = CanvasView::Page;
    app.active_page_id = Some("page-narrow".into());
    ui.show_inline_hrefs = true;
    ui.selected_block = 1;

    app.active_page_detail = Some(NotionPageDetail {
        page: NotionPage {
            id: "page-narrow".into(),
            title: "매우 긴 한글 제목과 Narrow Viewport Wrapping 검증 페이지".into(),
            icon: Some("📄".into()),
            is_favorite: false,
            ..Default::default()
        },
        blocks: vec![
            NotionBlock {
                id: "b-h1".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::Heading1 {
                    rich_text: vec![RichTextSpan::plain("긴 제목 1단계가 좁은 폭에서 안전하게 줄바꿈되는지 확인")],
                    is_toggleable: true,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "b-todo".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::ToDo {
                    rich_text: vec![RichTextSpan::plain("체크박스 할 일 항목이 여러 줄로 래핑될 때 모든 줄에 동일한 히트 타깃이 유지되어야 합니다")],
                    checked: false,
                    color: NotionColor::Default,
                },
                ..Default::default()
            },
            NotionBlock {
                id: "b-html".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::Code {
                    rich_text: vec![RichTextSpan::plain("<div>hello_world_very_long_html_code_block_line_for_narrow_wrap</div>")],
                    language: "html".into(),
                    caption: Vec::new(),
                },
                ..Default::default()
            },
            NotionBlock {
                id: "b-eq".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::Equation {
                    expression: "E = mc^2 + a_1 x_1 + a_2 x_2 + a_3 x_3 + a_4 x_4".into(),
                },
                ..Default::default()
            },
            NotionBlock {
                id: "b-file".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::File {
                    url: "https://example.com/very-long-report-preview.md".into(),
                    name: Some("매우긴마크다운파일이름미리보기.md".into()),
                    caption: Vec::new(),
                },
                ..Default::default()
            },
            NotionBlock {
                id: "b-div".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::Divider,
                ..Default::default()
            },
            NotionBlock {
                id: "b-btn".into(),
                page_id: "page-narrow".into(),
                kind: NotionBlockKind::Button {
                    rich_text: vec![RichTextSpan::plain("긴 자동화 실행 버튼 라벨 테스트")],
                },
                ..Default::default()
            },
        ],
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: Vec::new(),
    });

    let detail = app.active_page_detail.as_ref().unwrap();
    let theme = ui.theme.clone();
    let narrow_w = 36u16;
    let scene = build_page_canvas_scene(&app, detail, &ui, &theme, narrow_w);
    let lines = scene.flatten_lines();
    let inline_hits = scene.flatten_inline_hits();
    let selected_range = scene.block_range_for(ui.selected_block);

    // Width invariant across every single line
    for (i, (line, _)) in lines.iter().enumerate() {
        assert!(
            line.width() <= narrow_w as usize,
            "Narrow line {i} width {} exceeded {narrow_w}: {:?}",
            line.width(),
            line_to_string(line)
        );
    }

    // All 8 action pills must be flow-wrapped across multiple lines with exact inline_hits
    let expected_buttons = [
        ButtonId::ToggleFavorite,
        ButtonId::QuickAppend,
        ButtonId::NewChildPage,
        ButtonId::EditPage,
        ButtonId::OpenWeb,
        ButtonId::LinkExtractor,
        ButtonId::ToggleHrefs,
        ButtonId::Attachments,
    ];
    let mut pill_rows = std::collections::BTreeSet::new();
    for btn in expected_buttons {
        let hit = inline_hits
            .iter()
            .find(|&&(_, _, _, target)| target == HitTarget::Button(btn))
            .unwrap_or_else(|| panic!("missing wrapped action pill hit for {btn:?}"));
        pill_rows.insert(hit.0);
        assert!(
            hit.1.saturating_add(hit.2) <= narrow_w,
            "action pill {btn:?} hit {:?} exceeds width {narrow_w}",
            hit
        );
    }
    assert!(
        pill_rows.len() >= 2,
        "action pills should wrap across multiple rows at width {narrow_w}, got rows {pill_rows:?}"
    );

    // Selected multi-line ToDo block must span multiple lines with identical TodoToggle(1) hit
    let (sel_start, sel_end) = selected_range.expect("selected_line_range present");
    assert!(
        sel_end > sel_start,
        "wrapped ToDo block should span multiple lines (start={sel_start}, end={sel_end})"
    );
    for line in &lines[sel_start..=sel_end] {
        assert_eq!(
            line.1,
            Some(HitTarget::TodoToggle(1)),
            "every wrapped row of selected ToDo block must carry TodoToggle(1)"
        );
    }
}

#[test]
fn toggle_hints_show_child_count_and_unloaded_children_cue() {
    use crate::models::{NotionColor, RichTextSpan};
    let mut ui = UiState::new();
    let heading = |children: Vec<NotionBlock>, has_children: bool| NotionBlock {
        id: "blk-h".into(),
        block_type: "heading_2".into(),
        has_children,
        kind: NotionBlockKind::Heading2 {
            rich_text: vec![RichTextSpan::plain("Section")],
            is_toggleable: true,
            color: NotionColor::Default,
        },
        children,
        ..Default::default()
    };
    let vb = |block: NotionBlock, open: bool| VisibleBlock {
        block,
        depth: 0,
        is_toggle_open: open,
        numbered_index: 0,
    };
    let two = vec![NotionBlock::default(), NotionBlock::default()];

    // Collapsed toggleable headings show their child count like toggles do.
    assert_eq!(
        toggle_children_hint(&vb(heading(two.clone(), true), false), &ui).as_deref(),
        Some("  (2 items)")
    );
    assert_eq!(
        toggle_children_hint(&vb(heading(two, true), true), &ui),
        None
    );
    // Children past the fetched tree: an expandable cue, then a loading cue while fetching.
    assert_eq!(
        toggle_children_hint(&vb(heading(Vec::new(), true), false), &ui).as_deref(),
        Some("  (expand to load)")
    );
    ui.hydrating_blocks.insert("blk-h".into());
    assert_eq!(
        toggle_children_hint(&vb(heading(Vec::new(), true), true), &ui).as_deref(),
        Some("  (loading...)")
    );
    assert_eq!(
        toggle_children_hint(&vb(heading(Vec::new(), false), false), &ui),
        None
    );
}

#[test]
fn database_truncation_banner_reports_fetched_rows_and_active_limit() {
    assert_eq!(
        database_truncation_banner(crate::sync::TUI_DATABASE_ROW_LIMIT),
        "   250+ rows · showing first 250 · 250-row limit"
    );
    assert_eq!(
        database_truncation_banner(crate::sync::EXPLICIT_DATABASE_ROW_LIMIT),
        "   5000+ rows · showing first 5000 · 5000-row limit"
    );
}

#[test]
fn incremental_block_cache_reuses_siblings_and_survives_hover_scroll_search_and_selection() {
    use crate::models::{NotionBlock, NotionBlockKind, NotionColor, NotionPage, RichTextSpan};
    use crate::ui::overlays::Overlay;

    BLOCK_RENDER_CACHE.with_borrow_mut(BlockRenderCache::clear);
    RENDERED_BLOCKS.with(|c| c.set(0));

    let (mut app, mut ui, _dir) = crate::ui::app::tests::test_app_and_ui();
    ui.focus = Focus::Canvas;
    ui.show_sidebar = false;
    let page = NotionPage {
        id: "page-cache-test".into(),
        workspace_id: app.workspace_id.clone(),
        title: "Incremental Cache Test".into(),
        ..Default::default()
    };
    let blocks: Vec<NotionBlock> = (0..12)
        .map(|i| NotionBlock {
            id: format!("blk-cache-{i}"),
            page_id: page.id.clone(),
            block_type: "paragraph".into(),
            kind: NotionBlockKind::Paragraph {
                rich_text: vec![RichTextSpan::plain(format!("Block paragraph {i} content"))],
                color: NotionColor::Default,
            },
            ..Default::default()
        })
        .collect();
    app.set_active_page_id(Some(page.id.clone()));
    app.active_page_detail = Some(NotionPageDetail {
        page,
        blocks,
        comments: Vec::new(),
        comments_error: None,
        markdown: String::new(),
        media: Vec::new(),
    });
    app.bump_blocks_gen();

    let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();

    // 1. Initial render: 12 unselected blocks + 1 selected overlay for block 0 = 13 renders.
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    let after_initial = RENDERED_BLOCKS.with(std::cell::Cell::get);
    assert_eq!(after_initial, 13);

    // 2. Hover, scroll, and open/type in Search overlay: ZERO block re-renders and
    //    `canvas_scene_cache` stays intact (pointer-identical `Arc`).
    let scene_ptr_before = Arc::as_ptr(&ui.canvas_scene_cache.as_ref().unwrap().scene);
    ui.hover.pos = Some((20, 5).into());
    ui.canvas_scroll = 2;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(RENDERED_BLOCKS.with(std::cell::Cell::get), after_initial);
    assert_eq!(
        Arc::as_ptr(&ui.canvas_scene_cache.as_ref().unwrap().scene),
        scene_ptr_before
    );

    ui.overlays.push(Overlay::search());
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(RENDERED_BLOCKS.with(std::cell::Cell::get), after_initial);
    assert_eq!(
        Arc::as_ptr(&ui.canvas_scene_cache.as_ref().unwrap().scene),
        scene_ptr_before
    );
    ui.overlays.pop();

    // 3. Moving selection from block 0 -> block 1 does NOT invalidate `PageCanvasScene`,
    //    and renders ONLY the 1 newly selected visible block.
    ui.canvas_scroll = 0;
    ui.selected_block = 1;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(
        Arc::as_ptr(&ui.canvas_scene_cache.as_ref().unwrap().scene),
        scene_ptr_before
    );
    assert_eq!(
        RENDERED_BLOCKS.with(std::cell::Cell::get),
        after_initial + 1
    );

    // Returning selection to block 0 hits the cached selected block -> 0 renders!
    ui.selected_block = 0;
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(
        RENDERED_BLOCKS.with(std::cell::Cell::get),
        after_initial + 1
    );

    // 4. Mutating ONE block (block 5) and bumping `blocks_gen`: all 11 sibling blocks hit
    //    `BLOCK_RENDER_CACHE`, so only block 5 is re-rendered (1 render total).
    let before_edit = RENDERED_BLOCKS.with(std::cell::Cell::get);
    if let Some(detail) = app.active_page_detail.as_mut() {
        detail.blocks[5].kind = NotionBlockKind::Paragraph {
            rich_text: vec![RichTextSpan::plain("Updated block 5 content")],
            color: NotionColor::Default,
        };
    }
    app.bump_blocks_gen();
    terminal
        .draw(|f| {
            ui::draw(f, &mut app, &mut ui);
        })
        .unwrap();
    assert_eq!(RENDERED_BLOCKS.with(std::cell::Cell::get), before_edit + 1);
}

#[test]
fn block_render_cache_evicts_half_when_exceeding_bound() {
    let mut cache = BlockRenderCache::new();
    let dummy = RenderedBlock {
        lines: Arc::from([]),
        first_prefix_w: 2,
        cont_prefix_w: 2,
        text_width: 80,
        has_leading_toggle: false,
        text_line_offset: 0,
    };
    for i in 0..=(BLOCK_RENDER_CACHE_MAX + 5) {
        let frame = cache.bump_frame();
        cache.insert(
            BlockRenderKey {
                block_id_hash: i as u64,
                rev_hash: i as u64,
                theme_sig: 1,
                width: 80,
                depth: 0,
                flags: 0,
            },
            frame,
            dummy.clone(),
        );
    }
    assert!(cache.len() <= BLOCK_RENDER_CACHE_MAX);
    assert!(cache.len() >= BLOCK_RENDER_CACHE_MAX / 2);
}
