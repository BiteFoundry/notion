use std::sync::Arc;

use bitefoundry_html::layout::{wrap_styled_spans, WrapPrefix};
use bitefoundry_tui_chrome::cache::SegmentedLineStream;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use smallvec::SmallVec;
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{NotionBlockKind, NotionPageDetail, NotionPropertyValue},
    ui::{
        app::{AppState, InlineBlockEditor, UiState, VisibleBlock},
        hitmap::{ButtonId, HitTarget},
        theme::Theme,
    },
};

use super::{
    block_editor::render_active_block_editor_lines,
    cache::{
        compute_theme_sig, render_block_cached, ActiveBlockRenderInfo, CanvasSegmentMeta,
        PageCanvasScene, RenderedCanvasLine, BLOCK_RENDER_CACHE,
    },
    short_timestamp,
};

struct BuiltCanvasStream {
    stream: SegmentedLineStream<RenderedCanvasLine, CanvasSegmentMeta>,
    block_ranges: Vec<Option<(usize, usize)>>,
    active_block_edit: Option<ActiveBlockRenderInfo>,
}

pub(super) fn build_page_canvas_scene(
    app: &AppState,
    detail: &NotionPageDetail,
    ui: &UiState,
    theme: &Theme,
    content_width: u16,
) -> PageCanvasScene {
    let content_w = content_width as usize;
    let theme_sig = compute_theme_sig(theme);
    let visible = app.visible_blocks(ui);
    let active_bed = ui
        .block_editor
        .as_ref()
        .filter(|b| b.page_id == detail.page.id);

    let mut header_lines: Vec<RenderedCanvasLine> = Vec::new();
    push_page_title_header(detail, content_w, theme, &mut header_lines);
    push_page_metadata_line(detail, content_width, theme, &mut header_lines);
    push_action_pill_bar(detail, ui, content_width, theme, &mut header_lines);
    push_properties_strip(detail, content_w, theme, &mut header_lines);

    // Subtle hairline divider
    let rule = "─".repeat(content_width.min(96) as usize);
    header_lines.push(RenderedCanvasLine::new(
        Line::from(Span::styled(rule, Style::default().fg(theme.divider))),
        None,
    ));
    header_lines.push(RenderedCanvasLine::new(Line::from(""), None));

    let built = build_canvas_stream(
        header_lines,
        &visible,
        active_bed,
        content_w,
        ui,
        theme,
        theme_sig,
    );

    PageCanvasScene {
        theme_sig,
        stream: built.stream,
        block_ranges: Arc::from(built.block_ranges),
        visible_blocks: Arc::from(visible),
        active_block_edit: built.active_block_edit,
    }
}

fn push_page_title_header(
    detail: &NotionPageDetail,
    content_w: usize,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    // Generous breathing room at top
    out.push(RenderedCanvasLine::new(Line::from(""), None));

    // Page Header: Large Icon + Bold Title + Favorite Star (wrapped losslessly)
    let fav_mark = if detail.page.is_favorite { " ★" } else { "" };
    let icon_prefix = format!("{}  ", detail.page.display_icon());
    let icon_pad = " ".repeat(icon_prefix.width());
    let title_first = [Span::styled(
        icon_prefix,
        Style::default().fg(theme.fg_primary),
    )];
    let title_cont = [Span::raw(icon_pad)];
    let title_spans = [Span::styled(
        format!("{}{fav_mark}", detail.page.display_title()),
        Style::default()
            .fg(theme.fg_primary)
            .add_modifier(Modifier::BOLD),
    )];
    for line in wrap_styled_spans(
        &title_spans,
        content_w,
        WrapPrefix {
            first: &title_first,
            cont: &title_cont,
        },
    ) {
        out.push(RenderedCanvasLine::new(line, None));
    }
}

fn push_page_metadata_line(
    detail: &NotionPageDetail,
    content_width: u16,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let content_w = content_width as usize;
    let edited = detail
        .page
        .last_edited_time
        .as_deref()
        .map(short_timestamp)
        .unwrap_or_else(|| "Synced".into());
    let edited_seg = format!("Edited {edited}");
    let comment_badge = if detail.comments.is_empty() {
        "💬 0".to_string()
    } else {
        format!("💬 {}", detail.comments.len())
    };
    let mut meta_items: Vec<(String, Style, Option<HitTarget>)> = vec![
        (edited_seg, theme.muted_style(), None),
        (
            comment_badge,
            theme.accent_style(),
            Some(HitTarget::Button(ButtonId::ToggleComments)),
        ),
    ];
    if !detail.media.is_empty() {
        meta_items.push((
            format!("🖼 {} media", detail.media.len()),
            theme.muted_style(),
            Some(HitTarget::Button(ButtonId::ImagePreview)),
        ));
    }
    let meta_sep = "  ·  ";
    let meta_sep_w = meta_sep.width() as u16;
    let mut meta_spans: Vec<Span<'static>> = Vec::new();
    let mut meta_hits: SmallVec<[(u16, u16, HitTarget); 2]> = SmallVec::new();
    let mut mx = 0u16;
    for (label, style, hit) in meta_items {
        let w = label.width() as u16;
        let sep_w = if meta_spans.is_empty() { 0 } else { meta_sep_w };
        if !meta_spans.is_empty() && mx.saturating_add(sep_w).saturating_add(w) > content_width {
            let mut rl = RenderedCanvasLine::new(Line::from(std::mem::take(&mut meta_spans)), None);
            rl.inline_hits = std::mem::take(&mut meta_hits);
            out.push(rl);
            mx = 0;
        }
        if !meta_spans.is_empty() {
            meta_spans.push(Span::styled(meta_sep, theme.muted_style()));
            mx = mx.saturating_add(meta_sep_w);
        }
        if w > content_width {
            for wrapped in wrap_styled_spans(
                &[Span::styled(label, style)],
                content_w,
                WrapPrefix::empty(),
            ) {
                let lw = (wrapped.width() as u16).min(content_width);
                let mut rl = RenderedCanvasLine::new(wrapped, None);
                if let Some(target) = hit {
                    if lw > 0 {
                        rl.inline_hits.push((0, lw, target));
                    }
                }
                out.push(rl);
            }
            mx = 0;
        } else {
            meta_spans.push(Span::styled(label, style));
            if let Some(target) = hit {
                if w > 0 {
                    meta_hits.push((mx, w, target));
                }
            }
            mx = mx.saturating_add(w);
        }
    }
    if !meta_spans.is_empty() {
        let mut rl = RenderedCanvasLine::new(Line::from(meta_spans), None);
        rl.inline_hits = meta_hits;
        out.push(rl);
    }
}

fn push_action_pill_bar(
    detail: &NotionPageDetail,
    ui: &UiState,
    content_width: u16,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let content_w = content_width as usize;
    let fav_pill = if detail.page.is_favorite {
        "[★ Fav]"
    } else {
        "[☆ Fav]"
    };
    let href_pill = if ui.show_inline_hrefs {
        "[hrefs:on]"
    } else {
        "[hrefs]"
    };
    let files_pill = if detail.media.is_empty() {
        "[📎 Files]".to_string()
    } else {
        format!("[📎 Files:{}]", detail.media.len())
    };
    let action_pills: [(&str, ButtonId, bool); 9] = [
        (fav_pill, ButtonId::ToggleFavorite, detail.page.is_favorite),
        ("[+ Append]", ButtonId::QuickAppend, false),
        ("[+ Child]", ButtonId::NewChildPage, false),
        ("[✎ Edit]", ButtonId::EditPage, false),
        ("[Src]", ButtonId::ToggleEditorMode, false),
        ("[↗ Web]", ButtonId::OpenWeb, false),
        ("[🔗 Links]", ButtonId::LinkExtractor, false),
        (href_pill, ButtonId::ToggleHrefs, ui.show_inline_hrefs),
        (&files_pill, ButtonId::Attachments, false),
    ];
    let mut action_spans: Vec<Span<'static>> = Vec::new();
    let mut action_hits: SmallVec<[(u16, u16, HitTarget); 2]> = SmallVec::new();
    let mut ax = 0u16;
    for (label, btn, active) in action_pills {
        let w = label.width() as u16;
        let sep_w = if action_spans.is_empty() { 0 } else { 1 };
        if !action_spans.is_empty() && ax.saturating_add(sep_w).saturating_add(w) > content_width {
            let mut rl =
                RenderedCanvasLine::new(Line::from(std::mem::take(&mut action_spans)), None);
            rl.inline_hits = std::mem::take(&mut action_hits);
            out.push(rl);
            ax = 0;
        }
        let style = if active {
            theme.accent_style().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg_muted).bg(theme.bg_card)
        };
        if !action_spans.is_empty() {
            action_spans.push(Span::raw(" "));
            ax = ax.saturating_add(1);
        }
        if w > content_width {
            for wrapped in wrap_styled_spans(
                &[Span::styled(label.to_string(), style)],
                content_w,
                WrapPrefix::empty(),
            ) {
                let lw = (wrapped.width() as u16).min(content_width);
                let mut rl = RenderedCanvasLine::new(wrapped, None);
                if lw > 0 {
                    rl.inline_hits.push((0, lw, HitTarget::Button(btn)));
                }
                out.push(rl);
            }
            ax = 0;
        } else {
            action_spans.push(Span::styled(label.to_string(), style));
            action_hits.push((ax, w, HitTarget::Button(btn)));
            ax = ax.saturating_add(w);
        }
    }
    if !action_spans.is_empty() {
        let mut rl = RenderedCanvasLine::new(Line::from(action_spans), None);
        rl.inline_hits = action_hits;
        out.push(rl);
    }
}

fn block_has_leading_toggle(kind: &NotionBlockKind) -> bool {
    matches!(
        kind,
        NotionBlockKind::ToDo { .. }
            | NotionBlockKind::Toggle { .. }
            | NotionBlockKind::Heading1 {
                is_toggleable: true,
                ..
            }
            | NotionBlockKind::Heading2 {
                is_toggleable: true,
                ..
            }
            | NotionBlockKind::Heading3 {
                is_toggleable: true,
                ..
            }
    )
}

fn build_canvas_stream(
    header_lines: Vec<RenderedCanvasLine>,
    visible: &[VisibleBlock],
    active_bed: Option<&InlineBlockEditor>,
    content_w: usize,
    ui: &UiState,
    theme: &Theme,
    theme_sig: u64,
) -> BuiltCanvasStream {
    let mut stream = SegmentedLineStream::<RenderedCanvasLine, CanvasSegmentMeta>::builder();
    let mut block_ranges: Vec<Option<(usize, usize)>> = Vec::with_capacity(visible.len());
    let mut active_block_edit: Option<ActiveBlockRenderInfo> = None;
    stream.push_segment(CanvasSegmentMeta::Static, Arc::from(header_lines));

    if visible.is_empty() {
        let notice = [Span::styled(
            "Empty page. Press `a` to append blocks (/h1, /todo, /callout, /code) or `e` to edit.",
            theme.muted_style().add_modifier(Modifier::ITALIC),
        )];
        let notice_lines: Vec<RenderedCanvasLine> =
            wrap_styled_spans(&notice, content_w, WrapPrefix::empty())
                .into_iter()
                .map(|line| RenderedCanvasLine::new(line, None))
                .collect();
        stream.push_segment(CanvasSegmentMeta::Static, Arc::from(notice_lines));
    } else {
        BLOCK_RENDER_CACHE.with_borrow_mut(|cache| {
            cache.bump_frame();
        });
        for (idx, vblk) in visible.iter().enumerate() {
            let is_active_edit = active_bed.is_some_and(|b| b.block_id == vblk.block.id);
            let start_line = stream.total_lines();
            if let Some(bed) = active_bed.filter(|_| is_active_edit) {
                let mut edit_lines: Vec<RenderedCanvasLine> = Vec::new();
                let info = render_active_block_editor_lines(
                    bed,
                    vblk,
                    idx,
                    start_line,
                    content_w,
                    theme,
                    &mut edit_lines,
                );
                let text_line_offset = info.text_start_line.saturating_sub(start_line);
                let count = edit_lines.len();
                if count > 0 {
                    let end_line = stream.push_segment(
                        CanvasSegmentMeta::Block {
                            visible_idx: idx,
                            block_id: vblk.block.id.clone(),
                            first_prefix_w: info.prefix_w,
                            cont_prefix_w: info.prefix_w,
                            text_width: info.wrap_w,
                            has_leading_toggle: block_has_leading_toggle(&bed.kind),
                            text_line_offset,
                        },
                        Arc::from(edit_lines),
                    ) - 1;
                    block_ranges.push(Some((start_line, end_line)));
                } else {
                    block_ranges.push(None);
                }
                active_block_edit = Some(info);
            } else {
                let rendered = render_block_cached(vblk, false, content_w, ui, theme, theme_sig);
                let count = rendered.lines.len();
                if count > 0 {
                    let end_line = stream.push_segment(
                        CanvasSegmentMeta::Block {
                            visible_idx: idx,
                            block_id: vblk.block.id.clone(),
                            first_prefix_w: rendered.first_prefix_w,
                            cont_prefix_w: rendered.cont_prefix_w,
                            text_width: rendered.text_width,
                            has_leading_toggle: rendered.has_leading_toggle,
                            text_line_offset: rendered.text_line_offset,
                        },
                        rendered.lines,
                    ) - 1;
                    block_ranges.push(Some((start_line, end_line)));
                } else {
                    block_ranges.push(None);
                }
            }
        }
    }

    BuiltCanvasStream {
        stream: stream.build(),
        block_ranges,
        active_block_edit,
    }
}

pub(super) fn push_properties_strip(
    detail: &NotionPageDetail,
    max_width: usize,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let mut prop_spans: Vec<Span<'static>> = Vec::new();
    let mut first_prop = true;
    for (name, val) in &detail.page.properties {
        if matches!(val, NotionPropertyValue::Title(_)) || val.is_empty() {
            continue;
        }
        if !first_prop {
            prop_spans.push(Span::raw("   "));
        }
        first_prop = false;
        prop_spans.push(Span::styled(format!("{name}: "), theme.muted_style()));
        match val {
            NotionPropertyValue::Status(Some(opt)) | NotionPropertyValue::Select(Some(opt)) => {
                prop_spans.push(Span::styled(
                    format!(" {} ", opt.name),
                    theme
                        .notion_pill_style(opt.color)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            NotionPropertyValue::MultiSelect(opts) => {
                for (i, opt) in opts.iter().enumerate() {
                    if i > 0 {
                        prop_spans.push(Span::raw(" "));
                    }
                    prop_spans.push(Span::styled(
                        format!(" {} ", opt.name),
                        theme.notion_pill_style(opt.color),
                    ));
                }
            }
            NotionPropertyValue::Checkbox(b) => {
                prop_spans.push(Span::styled(
                    if *b { "☑ Yes" } else { "☐ No" },
                    Style::default().fg(if *b { theme.success } else { theme.fg_muted }),
                ));
            }
            _ => {
                prop_spans.push(Span::styled(
                    val.to_plain_string(),
                    Style::default().fg(theme.fg_secondary),
                ));
            }
        }
    }

    if !prop_spans.is_empty() {
        out.push(RenderedCanvasLine::new(Line::from(""), None));
        for line in wrap_styled_spans(&prop_spans, max_width, WrapPrefix::empty()) {
            out.push(RenderedCanvasLine::new(line, None));
        }
    }
}

/// Database title suffix shown when the database has more rows than were read: the rows the
/// latest read actually fetched and the row limit it ran with (background poll vs explicit refresh).
pub(super) fn database_truncation_banner(fetched_rows: usize) -> String {
    let limit = if fetched_rows > crate::sync::TUI_DATABASE_ROW_LIMIT {
        crate::sync::EXPLICIT_DATABASE_ROW_LIMIT
    } else {
        crate::sync::TUI_DATABASE_ROW_LIMIT
    };
    format!("   {fetched_rows}+ rows · showing first {fetched_rows} · {limit}-row limit")
}
