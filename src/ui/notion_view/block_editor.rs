use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{NotionBlockKind, NotionColor},
    ui::{
        app::{InlineBlockEditor, VisibleBlock},
        chrome::{is_html_code_language, truncate_width},
        composer::{text_layout, truncate_display},
        hitmap::HitTarget,
        theme::Theme,
    },
};

use super::cache::{ActiveBlockRenderInfo, RenderedCanvasLine};

/// Renders the currently focused Notion block IN PLACE with live soft-wrapping, exact prefix
/// alignment, and active cursor tracking while all sibling blocks stay rendered around it.
pub(super) fn render_active_block_editor_lines(
    bed: &InlineBlockEditor,
    vblk: &VisibleBlock,
    idx: usize,
    base_line_offset: usize,
    max_width: usize,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) -> ActiveBlockRenderInfo {
    let indent = "  ".repeat(vblk.depth);
    let edit_bg = theme.bg_selected;
    let edit_gutter = Span::styled(
        "▎ ",
        Style::default()
            .fg(theme.accent)
            .bg(edit_bg)
            .add_modifier(Modifier::BOLD),
    );
    let indent_span = Span::styled(indent.clone(), Style::default().bg(edit_bg));

    let (first_prefix, cont_prefix, body_style, hit, is_heading1, code_lang): (
        Vec<Span<'static>>,
        Vec<Span<'static>>,
        Style,
        HitTarget,
        bool,
        Option<String>,
    ) = match &bed.kind {
        NotionBlockKind::Heading1 { is_toggleable, .. } => {
            let p = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(p.to_string(), Style::default().fg(theme.accent).bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(" ".repeat(p.width()), Style::default().bg(edit_bg)),
            ];
            let hit = if *is_toggleable {
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            (
                first,
                cont,
                Style::default()
                    .fg(theme.fg_primary)
                    .bg(edit_bg)
                    .add_modifier(Modifier::BOLD),
                hit,
                true,
                None,
            )
        }
        NotionBlockKind::Heading2 { is_toggleable, .. } => {
            let p = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(p.to_string(), Style::default().fg(theme.accent).bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(" ".repeat(p.width()), Style::default().bg(edit_bg)),
            ];
            let hit = if *is_toggleable {
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            (
                first,
                cont,
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(edit_bg)
                    .add_modifier(Modifier::BOLD),
                hit,
                false,
                None,
            )
        }
        NotionBlockKind::Heading3 { is_toggleable, .. } => {
            let p = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(p.to_string(), Style::default().fg(theme.accent).bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(" ".repeat(p.width()), Style::default().bg(edit_bg)),
            ];
            let hit = if *is_toggleable {
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            (
                first,
                cont,
                Style::default()
                    .fg(theme.fg_secondary)
                    .bg(edit_bg)
                    .add_modifier(Modifier::BOLD),
                hit,
                false,
                None,
            )
        }
        NotionBlockKind::BulletedListItem { .. } => {
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled("• ", theme.accent_style().bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled("  ", Style::default().bg(edit_bg)),
            ];
            (
                first,
                cont,
                Style::default().fg(theme.fg_primary).bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                None,
            )
        }
        NotionBlockKind::NumberedListItem { .. } => {
            let num = vblk.numbered_index.max(1);
            let marker = format!("{num}. ");
            let pad = " ".repeat(marker.width());
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(marker, theme.accent_style().bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(pad, Style::default().bg(edit_bg)),
            ];
            (
                first,
                cont,
                Style::default().fg(theme.fg_primary).bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                None,
            )
        }
        NotionBlockKind::ToDo { checked, .. } => {
            let (glyph, gstyle, bstyle) = if *checked {
                (
                    "[✓] ",
                    Style::default()
                        .fg(theme.success)
                        .bg(edit_bg)
                        .add_modifier(Modifier::BOLD),
                    Style::default()
                        .fg(theme.fg_muted)
                        .bg(edit_bg)
                        .add_modifier(Modifier::CROSSED_OUT),
                )
            } else {
                (
                    "[ ] ",
                    Style::default().fg(theme.fg_muted).bg(edit_bg),
                    Style::default().fg(theme.fg_primary).bg(edit_bg),
                )
            };
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(glyph, gstyle),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(" ".repeat(glyph.width()), Style::default().bg(edit_bg)),
            ];
            (first, cont, bstyle, HitTarget::TodoToggle(idx), false, None)
        }
        NotionBlockKind::Toggle { .. } => {
            let arrow = if vblk.is_toggle_open { "▾ " } else { "▸ " };
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled(
                    arrow,
                    theme
                        .accent_style()
                        .bg(edit_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                Span::styled("  ", Style::default().bg(edit_bg)),
            ];
            (
                first,
                cont,
                Style::default()
                    .fg(theme.fg_primary)
                    .bg(edit_bg)
                    .add_modifier(Modifier::BOLD),
                HitTarget::ToggleBlock(idx),
                false,
                None,
            )
        }
        NotionBlockKind::Callout { icon, color, .. } => {
            let ic = icon.as_deref().unwrap_or("💡");
            let accent_col = if *color == NotionColor::Default {
                theme.accent
            } else {
                theme.notion_text_color(*color)
            };
            let bar = Span::styled("┃ ", Style::default().fg(accent_col).bg(edit_bg));
            let icon_seg = format!("{ic}  ");
            let icon_pad = " ".repeat(icon_seg.width());
            let first = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                bar.clone(),
                Span::styled(icon_seg, Style::default().bg(edit_bg)),
            ];
            let cont = vec![
                edit_gutter.clone(),
                indent_span.clone(),
                bar,
                Span::styled(icon_pad, Style::default().bg(edit_bg)),
            ];
            (
                first,
                cont,
                Style::default().fg(theme.fg_primary).bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                None,
            )
        }
        NotionBlockKind::Quote { .. } => {
            let bar = Span::styled("│ ", Style::default().fg(theme.fg_muted).bg(edit_bg));
            let prefix = vec![edit_gutter.clone(), indent_span.clone(), bar];
            (
                prefix.clone(),
                prefix,
                theme.quote_style().bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                None,
            )
        }
        NotionBlockKind::Code { language, .. } => {
            let bar = Span::styled("│ ", Style::default().fg(theme.code_fg).bg(edit_bg));
            let prefix = vec![edit_gutter.clone(), indent_span.clone(), bar];
            (
                prefix.clone(),
                prefix,
                Style::default().fg(theme.code_fg).bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                Some(language.clone()),
            )
        }
        _ => {
            let prefix = vec![edit_gutter.clone(), indent_span.clone()];
            (
                prefix.clone(),
                prefix,
                Style::default().fg(theme.fg_primary).bg(edit_bg),
                HitTarget::CanvasBlock(idx),
                false,
                None,
            )
        }
    };

    if let Some(ref lang) = code_lang {
        let badge = format!("  {indent}╭─ {lang} (editing · Shift+Enter/Enter newline) ");
        out.push(RenderedCanvasLine::new(
            Line::from(Span::styled(
                truncate_width(&badge, max_width),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(edit_bg)
                    .add_modifier(Modifier::BOLD),
            ))
            .style(Style::default().bg(edit_bg)),
            Some(hit),
        ));
    }

    let prefix_w: usize = first_prefix.iter().map(Span::width).sum();
    let wrap_w = max_width.saturating_sub(prefix_w).max(1);
    let text = bed.composer.text();
    let cursor = bed.composer.cursor();
    let selection = bed.composer.selection_range();
    let (visual, cursor_row, cursor_col) = text_layout(text, wrap_w, cursor);
    let local_text_start = out.len();
    let text_start_line = base_line_offset.saturating_add(local_text_start);

    if text.is_empty() {
        let placeholder = if code_lang.is_some() {
            "Type code..."
        } else {
            "Type text, or # / - / [] / > ..."
        };
        let mut spans = first_prefix;
        spans.push(Span::styled(
            truncate_display(placeholder, wrap_w),
            theme
                .muted_style()
                .bg(edit_bg)
                .add_modifier(Modifier::ITALIC),
        ));
        out.push(RenderedCanvasLine::new(
            Line::from(spans).style(Style::default().bg(edit_bg)),
            Some(hit),
        ));
    } else {
        for (v_idx, &(start, end)) in visual.iter().enumerate() {
            let mut spans = if v_idx == 0 {
                first_prefix.clone()
            } else {
                cont_prefix.clone()
            };
            let slice = text.get(start..end).unwrap_or("");
            let mut run = String::new();
            let mut run_selected = false;
            for (offset, ch) in slice.char_indices() {
                let pos = start + offset;
                let selected = selection
                    .map(|(from, to)| pos >= from && pos < to)
                    .unwrap_or(false);
                if !run.is_empty() && selected != run_selected {
                    let st = if run_selected {
                        theme.selection().add_modifier(Modifier::REVERSED)
                    } else {
                        body_style
                    };
                    spans.push(Span::styled(std::mem::take(&mut run), st));
                }
                run_selected = selected;
                if ch == '\t' {
                    run.push_str("    ");
                } else {
                    run.push(ch);
                }
            }
            if !run.is_empty() {
                let st = if run_selected {
                    theme.selection().add_modifier(Modifier::REVERSED)
                } else {
                    body_style
                };
                spans.push(Span::styled(run, st));
            }
            out.push(RenderedCanvasLine::new(
                Line::from(spans).style(Style::default().bg(edit_bg)),
                Some(hit),
            ));
        }
    }

    let total_text_rows = out.len().saturating_sub(local_text_start).max(1) as u16;

    if code_lang.is_some() {
        let footer_prefix_w = 2 + indent.width();
        let footer = if footer_prefix_w + 2 > max_width {
            let lead = " ".repeat(max_width.saturating_sub(2));
            format!("{lead}╰─")
        } else {
            let dashes = max_width.saturating_sub(footer_prefix_w + 1).min(20);
            format!("  {indent}╰{}", "─".repeat(dashes))
        };
        out.push(RenderedCanvasLine::new(
            Line::from(Span::styled(footer, Style::default().fg(theme.accent))),
            Some(hit),
        ));
    } else if is_heading1 {
        out.push(RenderedCanvasLine::new(Line::from(""), None));
    }

    ActiveBlockRenderInfo {
        visible_idx: idx,
        text_start_line,
        prefix_w: prefix_w.min(u16::MAX as usize) as u16,
        wrap_w: wrap_w.min(u16::MAX as usize) as u16,
        visual_lines: visual,
        cursor_row,
        cursor_col,
        total_text_rows,
    }
}

/// Computes `(first_prefix_w, cont_prefix_w, has_leading_toggle, text_line_offset)` for a
/// rendered (non-editing) block so mouse clicks map accurately to the clicked text column.
pub(super) fn rendered_block_prefix_metrics(
    vblk: &VisibleBlock,
    max_width: usize,
) -> (u16, u16, bool, usize) {
    let indent_w = vblk.depth.saturating_mul(2);
    let base = 2usize.saturating_add(indent_w);
    match &vblk.block.kind {
        NotionBlockKind::Heading1 { is_toggleable, .. }
        | NotionBlockKind::Heading2 { is_toggleable, .. }
        | NotionBlockKind::Heading3 { is_toggleable, .. } => {
            let w = base.saturating_add(if *is_toggleable { 2 } else { 0 });
            (w as u16, w as u16, *is_toggleable, 0)
        }
        NotionBlockKind::Paragraph { .. } => (base as u16, base as u16, false, 0),
        NotionBlockKind::BulletedListItem { .. } => {
            let w = base.saturating_add(2);
            (w as u16, w as u16, false, 0)
        }
        NotionBlockKind::NumberedListItem { .. } => {
            let marker = format!("{}. ", vblk.numbered_index.max(1));
            let w = base.saturating_add(marker.width());
            (w as u16, w as u16, false, 0)
        }
        NotionBlockKind::ToDo { .. } => {
            let w = base.saturating_add(4);
            (w as u16, w as u16, true, 0)
        }
        NotionBlockKind::Toggle { .. } => {
            let w = base.saturating_add(2);
            (w as u16, w as u16, true, 0)
        }
        NotionBlockKind::Callout { icon, .. } => {
            let ic = icon.as_deref().unwrap_or("💡");
            let cont = base.saturating_add(2);
            let first = cont.saturating_add(ic.width()).saturating_add(2);
            (first as u16, cont as u16, false, 0)
        }
        NotionBlockKind::Quote { .. } => {
            let w = base.saturating_add(2);
            (w as u16, w as u16, false, 0)
        }
        NotionBlockKind::Code { language, .. } => {
            let is_html = is_html_code_language(language);
            let badge = format!("  {}╭─ {language} (y to copy) ", "  ".repeat(vblk.depth));
            let combined_w = badge.width()
                + if is_html {
                    "[▶ Preview HTML]".width()
                } else {
                    0
                };
            let header_rows = if combined_w <= max_width {
                1
            } else {
                let badge_rows = badge.width().div_ceil(max_width.max(1));
                badge_rows + usize::from(is_html)
            };
            let w = base.saturating_add(2);
            (w as u16, w as u16, false, header_rows)
        }
        _ => (base as u16, base as u16, false, 0),
    }
}
