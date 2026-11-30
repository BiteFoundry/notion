use bitefoundry_html::layout::{wrap_styled_spans, WrapPrefix};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use smallvec::SmallVec;
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{spans_plain_text, NotionBlockKind, NotionColor, RichTextSpan},
    ui::{
        app::{UiState, VisibleBlock},
        chrome::is_html_code_language,
        hitmap::HitTarget,
        theme::Theme,
    },
};

use super::{
    blocks_media::{render_media_or_card_block, render_unicode_table},
    cache::RenderedCanvasLine,
    rich_text::style_rich_text,
};

/// Records clickable screen coordinates for inline rich-text hyperlinks directly on a block's
/// cached `RenderedCanvasLine`s so links are cached alongside the block without re-scanning.
pub(super) fn attach_block_inline_link_hits(
    vblk: &VisibleBlock,
    theme: &Theme,
    block_lines: &mut [RenderedCanvasLine],
) {
    let rich_text: &[RichTextSpan] = match &vblk.block.kind {
        NotionBlockKind::Paragraph { rich_text, .. }
        | NotionBlockKind::Heading1 { rich_text, .. }
        | NotionBlockKind::Heading2 { rich_text, .. }
        | NotionBlockKind::Heading3 { rich_text, .. }
        | NotionBlockKind::BulletedListItem { rich_text, .. }
        | NotionBlockKind::NumberedListItem { rich_text, .. }
        | NotionBlockKind::ToDo { rich_text, .. }
        | NotionBlockKind::Toggle { rich_text, .. }
        | NotionBlockKind::Callout { rich_text, .. }
        | NotionBlockKind::Quote { rich_text, .. } => rich_text,
        _ => return,
    };
    let link_spans: Vec<(&str, &str)> = rich_text
        .iter()
        .filter_map(|sp| {
            let url = sp
                .href
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())?;
            let text = sp.plain_text.as_str();
            (!text.is_empty()).then_some((text, url))
        })
        .collect();
    if link_spans.is_empty() {
        return;
    }

    for rendered in block_lines {
        let mut x = 0usize;
        for sp in &rendered.line.spans {
            let w = sp.width();
            if w > 0
                && sp.style.fg == Some(theme.accent_soft)
                && sp.style.add_modifier.contains(Modifier::UNDERLINED)
            {
                let content = sp.content.as_ref();
                if let Some((_, url)) = link_spans
                    .iter()
                    .find(|(lt, _)| lt.contains(content) || content.contains(lt))
                {
                    rendered
                        .inline_links
                        .push((x as u16, w as u16, (*url).to_string()));
                }
            }
            x = x.saturating_add(w);
        }
    }
}

pub(super) fn push_wrapped_block(
    spans: &[Span<'static>],
    max_width: usize,
    first_prefix: &[Span<'static>],
    cont_prefix: &[Span<'static>],
    line_style: Style,
    hit: Option<HitTarget>,
    out: &mut Vec<RenderedCanvasLine>,
) {
    for line in wrap_styled_spans(
        spans,
        max_width,
        WrapPrefix {
            first: first_prefix,
            cont: cont_prefix,
        },
    ) {
        out.push(RenderedCanvasLine::new(line.style(line_style), hit));
    }
}

/// Muted suffix for a toggle or toggleable heading: its child count while collapsed, or, when its
/// children are not loaded yet, a loading / expandable cue instead of blank space.
pub(super) fn toggle_children_hint(vblk: &VisibleBlock, ui: &UiState) -> Option<String> {
    let blk = &vblk.block;
    if !blk.children.is_empty() {
        return (!vblk.is_toggle_open).then(|| format!("  ({} items)", blk.children.len()));
    }
    if !blk.has_children {
        return None;
    }
    Some(if ui.hydrating_blocks.contains(&blk.id) {
        "  (loading...)".to_string()
    } else if vblk.is_toggle_open {
        "  (not loaded · toggle to retry)".to_string()
    } else {
        "  (expand to load)".to_string()
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_block_lines(
    vblk: &VisibleBlock,
    idx: usize,
    selected: bool,
    max_width: usize,
    ui: &UiState,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let indent = "  ".repeat(vblk.depth);
    let sel_bg = if selected {
        theme.selection()
    } else {
        Style::default().bg(theme.bg_canvas)
    };
    let cursor_gutter = if selected {
        Span::styled(
            "▎ ",
            Style::default().fg(theme.accent).bg(theme.bg_selected),
        )
    } else {
        Span::styled("  ", Style::default().bg(theme.bg_canvas))
    };

    match &vblk.block.kind {
        NotionBlockKind::Heading1 {
            rich_text,
            is_toggleable,
            ..
        } => {
            let prefix = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = [
                cursor_gutter.clone(),
                Span::raw(format!("{indent}{prefix}")),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(prefix.width()))),
            ];
            let mut body = style_rich_text(
                rich_text,
                Style::default()
                    .fg(theme.fg_primary)
                    .add_modifier(Modifier::BOLD),
                theme,
                ui.show_inline_hrefs,
            );
            let hit = if *is_toggleable {
                if let Some(hint) = toggle_children_hint(vblk, ui) {
                    body.push(Span::styled(hint, theme.muted_style()));
                }
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            push_wrapped_block(&body, max_width, &first, &cont, sel_bg, Some(hit), out);
            out.push(RenderedCanvasLine::new(Line::from(""), None));
        }
        NotionBlockKind::Heading2 {
            rich_text,
            is_toggleable,
            ..
        } => {
            let prefix = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = [
                cursor_gutter.clone(),
                Span::raw(format!("{indent}{prefix}")),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(prefix.width()))),
            ];
            let mut body = style_rich_text(
                rich_text,
                Style::default()
                    .fg(theme.accent_soft)
                    .add_modifier(Modifier::BOLD),
                theme,
                ui.show_inline_hrefs,
            );
            let hit = if *is_toggleable {
                if let Some(hint) = toggle_children_hint(vblk, ui) {
                    body.push(Span::styled(hint, theme.muted_style()));
                }
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            push_wrapped_block(&body, max_width, &first, &cont, sel_bg, Some(hit), out);
        }
        NotionBlockKind::Heading3 {
            rich_text,
            is_toggleable,
            ..
        } => {
            let prefix = if *is_toggleable {
                if vblk.is_toggle_open {
                    "▾ "
                } else {
                    "▸ "
                }
            } else {
                ""
            };
            let first = [
                cursor_gutter.clone(),
                Span::raw(format!("{indent}{prefix}")),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(prefix.width()))),
            ];
            let mut body = style_rich_text(
                rich_text,
                Style::default()
                    .fg(theme.fg_secondary)
                    .add_modifier(Modifier::BOLD),
                theme,
                ui.show_inline_hrefs,
            );
            let hit = if *is_toggleable {
                if let Some(hint) = toggle_children_hint(vblk, ui) {
                    body.push(Span::styled(hint, theme.muted_style()));
                }
                HitTarget::ToggleBlock(idx)
            } else {
                HitTarget::CanvasBlock(idx)
            };
            push_wrapped_block(&body, max_width, &first, &cont, sel_bg, Some(hit), out);
        }
        NotionBlockKind::Paragraph { rich_text, .. } => {
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = style_rich_text(
                rich_text,
                Style::default().fg(theme.fg_primary),
                theme,
                ui.show_inline_hrefs,
            );
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::BulletedListItem { rich_text, .. } => {
            let marker = "• ";
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                Span::styled(marker, theme.accent_style()),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(marker.width()))),
            ];
            let body = style_rich_text(
                rich_text,
                Style::default().fg(theme.fg_primary),
                theme,
                ui.show_inline_hrefs,
            );
            push_wrapped_block(
                &body,
                max_width,
                &first,
                &cont,
                sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::NumberedListItem { rich_text, .. } => {
            let num = vblk.numbered_index.max(1);
            let marker = format!("{num}. ");
            let marker_pad = " ".repeat(marker.width());
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                Span::styled(marker, theme.accent_style()),
            ];
            let cont = [cursor_gutter, Span::raw(format!("{indent}{marker_pad}"))];
            let body = style_rich_text(
                rich_text,
                Style::default().fg(theme.fg_primary),
                theme,
                ui.show_inline_hrefs,
            );
            push_wrapped_block(
                &body,
                max_width,
                &first,
                &cont,
                sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::ToDo {
            rich_text, checked, ..
        } => {
            let (box_glyph, box_style, text_base) = if *checked {
                (
                    "[✓] ",
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                    Style::default()
                        .fg(theme.fg_muted)
                        .add_modifier(Modifier::CROSSED_OUT),
                )
            } else {
                (
                    "[ ] ",
                    Style::default().fg(theme.fg_muted),
                    Style::default().fg(theme.fg_primary),
                )
            };
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                Span::styled(box_glyph, box_style),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(box_glyph.width()))),
            ];
            let body = style_rich_text(rich_text, text_base, theme, ui.show_inline_hrefs);
            push_wrapped_block(
                &body,
                max_width,
                &first,
                &cont,
                sel_bg,
                Some(HitTarget::TodoToggle(idx)),
                out,
            );
        }
        NotionBlockKind::Toggle { rich_text, .. } => {
            let arrow = if vblk.is_toggle_open { "▾ " } else { "▸ " };
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                Span::styled(arrow, theme.accent_style().add_modifier(Modifier::BOLD)),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(format!("{indent}{}", " ".repeat(arrow.width()))),
            ];
            let mut body = style_rich_text(
                rich_text,
                Style::default()
                    .fg(theme.fg_primary)
                    .add_modifier(Modifier::BOLD),
                theme,
                ui.show_inline_hrefs,
            );
            if let Some(hint) = toggle_children_hint(vblk, ui) {
                body.push(Span::styled(hint, theme.muted_style()));
            }
            push_wrapped_block(
                &body,
                max_width,
                &first,
                &cont,
                sel_bg,
                Some(HitTarget::ToggleBlock(idx)),
                out,
            );
        }
        NotionBlockKind::Callout {
            rich_text,
            icon,
            color,
        } => {
            let ic = icon.as_deref().unwrap_or("💡");
            let accent_col = if *color == NotionColor::Default {
                theme.accent
            } else {
                theme.notion_text_color(*color)
            };
            let card_bg = if selected {
                theme.bg_selected
            } else {
                theme.bg_card
            };
            let bar = Span::styled("┃ ", Style::default().fg(accent_col).bg(card_bg));
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                bar.clone(),
                Span::styled(format!("{ic}  "), Style::default().bg(card_bg)),
            ];
            let cont = [cursor_gutter, Span::raw(indent), bar];
            let body = style_rich_text(
                rich_text,
                Style::default().fg(theme.fg_primary).bg(card_bg),
                theme,
                ui.show_inline_hrefs,
            );
            push_wrapped_block(
                &body,
                max_width,
                &first,
                &cont,
                Style::default().bg(card_bg),
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::Quote { rich_text, .. } => {
            let bar = Span::styled("│ ", Style::default().fg(theme.fg_muted));
            let prefix = [cursor_gutter, Span::raw(indent), bar];
            let body = style_rich_text(rich_text, theme.quote_style(), theme, ui.show_inline_hrefs);
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::Divider => {
            let max_indent_w = max_width.saturating_sub(3);
            let clamped_indent = if indent.width() > max_indent_w {
                " ".repeat(max_indent_w)
            } else {
                indent
            };
            let avail = max_width.saturating_sub(2 + clamped_indent.width());
            let w = avail.saturating_sub(2).max(1).min(avail);
            out.push(RenderedCanvasLine::new(
                Line::from(vec![
                    cursor_gutter,
                    Span::raw(clamped_indent),
                    Span::styled("─".repeat(w), Style::default().fg(theme.divider)),
                ])
                .style(sel_bg),
                Some(HitTarget::CanvasBlock(idx)),
            ));
        }
        NotionBlockKind::Code {
            rich_text,
            language,
            ..
        } => {
            let code_bg = if selected {
                theme.bg_selected
            } else {
                theme.bg_code
            };
            let is_html = is_html_code_language(language);
            let badge = format!("  {indent}╭─ {language} (y to copy) ");
            let badge_style = Style::default()
                .fg(theme.fg_muted)
                .bg(code_bg)
                .add_modifier(Modifier::BOLD);
            let preview_pill = "[▶ Preview HTML]";
            let preview_style = Style::default()
                .fg(theme.bg_canvas)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD);
            let combined_w = badge.width() + if is_html { preview_pill.width() } else { 0 };
            if combined_w <= max_width {
                let mut header_spans = vec![Span::styled(badge.clone(), badge_style)];
                let mut rl_hits: SmallVec<[(u16, u16, HitTarget); 2]> = SmallVec::new();
                if is_html {
                    let pill_x = badge.width() as u16;
                    let pill_w = preview_pill.width() as u16;
                    header_spans.push(Span::styled(preview_pill, preview_style));
                    rl_hits.push((pill_x, pill_w, HitTarget::CodeHtmlPreview(idx)));
                }
                let mut rl = RenderedCanvasLine::new(
                    Line::from(header_spans).style(Style::default().bg(code_bg)),
                    Some(HitTarget::CanvasBlock(idx)),
                );
                rl.inline_hits = rl_hits;
                out.push(rl);
            } else {
                for line in wrap_styled_spans(
                    &[Span::styled(badge, badge_style)],
                    max_width,
                    WrapPrefix::empty(),
                ) {
                    out.push(RenderedCanvasLine::new(
                        line.style(Style::default().bg(code_bg)),
                        Some(HitTarget::CanvasBlock(idx)),
                    ));
                }
                if is_html {
                    let pill_prefix = [Span::styled(
                        format!("  {indent}"),
                        Style::default().bg(code_bg),
                    )];
                    for line in wrap_styled_spans(
                        &[Span::styled(preview_pill, preview_style)],
                        max_width,
                        WrapPrefix {
                            first: &pill_prefix,
                            cont: &pill_prefix,
                        },
                    ) {
                        let lead_w = (2 + indent.width()).min(max_width) as u16;
                        let pill_w = (line.width() as u16).saturating_sub(lead_w);
                        let mut rl = RenderedCanvasLine::new(
                            line.style(Style::default().bg(code_bg)),
                            Some(HitTarget::CanvasBlock(idx)),
                        );
                        if pill_w > 0 {
                            rl.inline_hits
                                .push((lead_w, pill_w, HitTarget::CodeHtmlPreview(idx)));
                        }
                        out.push(rl);
                    }
                }
            }
            let raw = spans_plain_text(rich_text);
            let trimmed_raw = raw
                .strip_suffix("\r\n")
                .or_else(|| raw.strip_suffix('\n'))
                .unwrap_or(&raw);
            if !trimmed_raw.is_empty() {
                let code_prefix = [
                    cursor_gutter.clone(),
                    Span::raw(indent.clone()),
                    Span::styled("│ ", Style::default().fg(theme.code_fg).bg(code_bg)),
                ];
                let code_body = [Span::styled(
                    trimmed_raw.to_string(),
                    Style::default().fg(theme.code_fg).bg(code_bg),
                )];
                push_wrapped_block(
                    &code_body,
                    max_width,
                    &code_prefix,
                    &code_prefix,
                    Style::default().bg(code_bg),
                    Some(HitTarget::CanvasBlock(idx)),
                    out,
                );
            }
            let footer_prefix_w = 2 + indent.width();
            let footer = if footer_prefix_w + 2 > max_width {
                let lead = " ".repeat(max_width.saturating_sub(2));
                format!("{lead}╰─")
            } else {
                let dashes = max_width.saturating_sub(footer_prefix_w + 1).min(20);
                format!("  {indent}╰{}", "─".repeat(dashes))
            };
            out.push(RenderedCanvasLine::new(
                Line::from(Span::styled(footer, Style::default().fg(theme.border))),
                Some(HitTarget::CanvasBlock(idx)),
            ));
        }
        NotionBlockKind::Table { .. } => {
            render_unicode_table(
                vblk,
                idx,
                selected,
                max_width,
                ui.show_inline_hrefs,
                theme,
                out,
            );
        }
        _ => {
            render_media_or_card_block(
                vblk,
                idx,
                selected,
                max_width,
                indent,
                sel_bg,
                cursor_gutter,
                ui,
                theme,
                out,
            );
        }
    }
}
