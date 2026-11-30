mod code;

use std::borrow::Cow;

use bitefoundry_html::layout::{wrap_styled_spans, WrapPrefix};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{NotionBlockKind, NotionColor, RichTextSpan},
    ui::{
        app::{UiState, VisibleBlock},
        hitmap::HitTarget,
        theme::Theme,
    },
};

use super::{
    blocks_media::{render_media_or_card_block, render_unicode_table},
    cache::RenderedCanvasLine,
    rich_text::style_rich_text,
};
use code::render_code_block;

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

struct BlockRenderCtx<'a> {
    vblk: &'a VisibleBlock,
    idx: usize,
    selected: bool,
    max_width: usize,
    indent: String,
    sel_bg: Style,
    cursor_gutter: Span<'static>,
    ui: &'a UiState,
    theme: &'a Theme,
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
    let ctx = BlockRenderCtx {
        vblk,
        idx,
        selected,
        max_width,
        indent: "  ".repeat(vblk.depth),
        sel_bg: if selected {
            theme.selection()
        } else {
            Style::default().bg(theme.bg_canvas)
        },
        cursor_gutter: if selected {
            Span::styled(
                "▎ ",
                Style::default().fg(theme.accent).bg(theme.bg_selected),
            )
        } else {
            Span::styled("  ", Style::default().bg(theme.bg_canvas))
        },
        ui,
        theme,
    };

    match &vblk.block.kind {
        NotionBlockKind::Heading1 {
            rich_text,
            is_toggleable,
            ..
        } => render_heading_block(
            &ctx,
            rich_text,
            *is_toggleable,
            Style::default()
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
            true,
            out,
        ),
        NotionBlockKind::Heading2 {
            rich_text,
            is_toggleable,
            ..
        } => render_heading_block(
            &ctx,
            rich_text,
            *is_toggleable,
            Style::default()
                .fg(theme.accent_soft)
                .add_modifier(Modifier::BOLD),
            false,
            out,
        ),
        NotionBlockKind::Heading3 {
            rich_text,
            is_toggleable,
            ..
        } => render_heading_block(
            &ctx,
            rich_text,
            *is_toggleable,
            Style::default()
                .fg(theme.fg_secondary)
                .add_modifier(Modifier::BOLD),
            false,
            out,
        ),
        NotionBlockKind::Paragraph { rich_text, .. } => {
            let prefix = [ctx.cursor_gutter, Span::raw(ctx.indent)];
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
                ctx.sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::BulletedListItem { rich_text, .. } => {
            render_marked_list_item(&ctx, rich_text, Cow::Borrowed("• "), out);
        }
        NotionBlockKind::NumberedListItem { rich_text, .. } => {
            let num = vblk.numbered_index.max(1);
            render_marked_list_item(&ctx, rich_text, Cow::Owned(format!("{num}. ")), out);
        }
        NotionBlockKind::ToDo {
            rich_text, checked, ..
        } => render_todo_block(&ctx, rich_text, *checked, out),
        NotionBlockKind::Toggle { rich_text, .. } => render_toggle_block(&ctx, rich_text, out),
        NotionBlockKind::Callout {
            rich_text,
            icon,
            color,
        } => render_callout_block(&ctx, rich_text, icon.as_deref(), *color, out),
        NotionBlockKind::Quote { rich_text, .. } => {
            let bar = Span::styled("│ ", Style::default().fg(theme.fg_muted));
            let prefix = [ctx.cursor_gutter, Span::raw(ctx.indent), bar];
            let body = style_rich_text(rich_text, theme.quote_style(), theme, ui.show_inline_hrefs);
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                ctx.sel_bg,
                Some(HitTarget::CanvasBlock(idx)),
                out,
            );
        }
        NotionBlockKind::Divider => render_divider_block(&ctx, out),
        NotionBlockKind::Code {
            rich_text,
            language,
            ..
        } => render_code_block(&ctx, rich_text, language, out),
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
                ctx.indent,
                ctx.sel_bg,
                ctx.cursor_gutter,
                ui,
                theme,
                out,
            );
        }
    }
}

fn render_heading_block(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    is_toggleable: bool,
    base_style: Style,
    trailing_blank: bool,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let prefix = if is_toggleable {
        if ctx.vblk.is_toggle_open {
            "▾ "
        } else {
            "▸ "
        }
    } else {
        ""
    };
    let first = [
        ctx.cursor_gutter.clone(),
        Span::raw(format!("{}{prefix}", ctx.indent)),
    ];
    let cont = [
        ctx.cursor_gutter.clone(),
        Span::raw(format!("{}{}", ctx.indent, " ".repeat(prefix.width()))),
    ];
    let mut body = style_rich_text(rich_text, base_style, ctx.theme, ctx.ui.show_inline_hrefs);
    let hit = if is_toggleable {
        if let Some(hint) = toggle_children_hint(ctx.vblk, ctx.ui) {
            body.push(Span::styled(hint, ctx.theme.muted_style()));
        }
        HitTarget::ToggleBlock(ctx.idx)
    } else {
        HitTarget::CanvasBlock(ctx.idx)
    };
    push_wrapped_block(
        &body,
        ctx.max_width,
        &first,
        &cont,
        ctx.sel_bg,
        Some(hit),
        out,
    );
    if trailing_blank {
        out.push(RenderedCanvasLine::new(Line::from(""), None));
    }
}

fn render_marked_list_item(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    marker: Cow<'static, str>,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let marker_pad = " ".repeat(marker.width());
    let first = [
        ctx.cursor_gutter.clone(),
        Span::raw(ctx.indent.clone()),
        Span::styled(marker, ctx.theme.accent_style()),
    ];
    let cont = [
        ctx.cursor_gutter.clone(),
        Span::raw(format!("{}{marker_pad}", ctx.indent)),
    ];
    let body = style_rich_text(
        rich_text,
        Style::default().fg(ctx.theme.fg_primary),
        ctx.theme,
        ctx.ui.show_inline_hrefs,
    );
    push_wrapped_block(
        &body,
        ctx.max_width,
        &first,
        &cont,
        ctx.sel_bg,
        Some(HitTarget::CanvasBlock(ctx.idx)),
        out,
    );
}

fn render_todo_block(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    checked: bool,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let (box_glyph, box_style, text_base) = if checked {
        (
            "[✓] ",
            Style::default()
                .fg(ctx.theme.success)
                .add_modifier(Modifier::BOLD),
            Style::default()
                .fg(ctx.theme.fg_muted)
                .add_modifier(Modifier::CROSSED_OUT),
        )
    } else {
        (
            "[ ] ",
            Style::default().fg(ctx.theme.fg_muted),
            Style::default().fg(ctx.theme.fg_primary),
        )
    };
    let first = [
        ctx.cursor_gutter.clone(),
        Span::raw(ctx.indent.clone()),
        Span::styled(box_glyph, box_style),
    ];
    let cont = [
        ctx.cursor_gutter.clone(),
        Span::raw(format!("{}{}", ctx.indent, " ".repeat(box_glyph.width()))),
    ];
    let body = style_rich_text(rich_text, text_base, ctx.theme, ctx.ui.show_inline_hrefs);
    push_wrapped_block(
        &body,
        ctx.max_width,
        &first,
        &cont,
        ctx.sel_bg,
        Some(HitTarget::TodoToggle(ctx.idx)),
        out,
    );
}

fn render_toggle_block(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    out: &mut Vec<RenderedCanvasLine>,
) {
    let arrow = if ctx.vblk.is_toggle_open {
        "▾ "
    } else {
        "▸ "
    };
    let first = [
        ctx.cursor_gutter.clone(),
        Span::raw(ctx.indent.clone()),
        Span::styled(arrow, ctx.theme.accent_style().add_modifier(Modifier::BOLD)),
    ];
    let cont = [
        ctx.cursor_gutter.clone(),
        Span::raw(format!("{}{}", ctx.indent, " ".repeat(arrow.width()))),
    ];
    let mut body = style_rich_text(
        rich_text,
        Style::default()
            .fg(ctx.theme.fg_primary)
            .add_modifier(Modifier::BOLD),
        ctx.theme,
        ctx.ui.show_inline_hrefs,
    );
    if let Some(hint) = toggle_children_hint(ctx.vblk, ctx.ui) {
        body.push(Span::styled(hint, ctx.theme.muted_style()));
    }
    push_wrapped_block(
        &body,
        ctx.max_width,
        &first,
        &cont,
        ctx.sel_bg,
        Some(HitTarget::ToggleBlock(ctx.idx)),
        out,
    );
}

fn render_callout_block(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    icon: Option<&str>,
    color: NotionColor,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let ic = icon.unwrap_or("💡");
    let accent_col = if color == NotionColor::Default {
        ctx.theme.accent
    } else {
        ctx.theme.notion_text_color(color)
    };
    let card_bg = if ctx.selected {
        ctx.theme.bg_selected
    } else {
        ctx.theme.bg_card
    };
    let bar = Span::styled("┃ ", Style::default().fg(accent_col).bg(card_bg));
    let first = [
        ctx.cursor_gutter.clone(),
        Span::raw(ctx.indent.clone()),
        bar.clone(),
        Span::styled(format!("{ic}  "), Style::default().bg(card_bg)),
    ];
    let cont = [
        ctx.cursor_gutter.clone(),
        Span::raw(ctx.indent.clone()),
        bar,
    ];
    let body = style_rich_text(
        rich_text,
        Style::default().fg(ctx.theme.fg_primary).bg(card_bg),
        ctx.theme,
        ctx.ui.show_inline_hrefs,
    );
    push_wrapped_block(
        &body,
        ctx.max_width,
        &first,
        &cont,
        Style::default().bg(card_bg),
        Some(HitTarget::CanvasBlock(ctx.idx)),
        out,
    );
}

fn render_divider_block(ctx: &BlockRenderCtx<'_>, out: &mut Vec<RenderedCanvasLine>) {
    let max_indent_w = ctx.max_width.saturating_sub(3);
    let clamped_indent = if ctx.indent.width() > max_indent_w {
        " ".repeat(max_indent_w)
    } else {
        ctx.indent.clone()
    };
    let avail = ctx.max_width.saturating_sub(2 + clamped_indent.width());
    let w = avail.saturating_sub(2).max(1).min(avail);
    out.push(RenderedCanvasLine::new(
        Line::from(vec![
            ctx.cursor_gutter.clone(),
            Span::raw(clamped_indent),
            Span::styled("─".repeat(w), Style::default().fg(ctx.theme.divider)),
        ])
        .style(ctx.sel_bg),
        Some(HitTarget::CanvasBlock(ctx.idx)),
    ));
}
