use bitefoundry_html::layout::{wrap_styled_spans, WrapPrefix};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use smallvec::SmallVec;
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{spans_plain_text, RichTextSpan},
    ui::{chrome::is_html_code_language, hitmap::HitTarget},
};

use super::{push_wrapped_block, BlockRenderCtx};
use crate::ui::notion_view::cache::RenderedCanvasLine;

pub(super) fn render_code_block(
    ctx: &BlockRenderCtx<'_>,
    rich_text: &[RichTextSpan],
    language: &str,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let code_bg = if ctx.selected {
        ctx.theme.bg_selected
    } else {
        ctx.theme.bg_code
    };
    render_code_header(ctx, language, code_bg, out);

    let raw = spans_plain_text(rich_text);
    let trimmed_raw = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(&raw);
    if !trimmed_raw.is_empty() {
        let code_prefix = [
            ctx.cursor_gutter.clone(),
            Span::raw(ctx.indent.clone()),
            Span::styled("│ ", Style::default().fg(ctx.theme.code_fg).bg(code_bg)),
        ];
        let code_body = [Span::styled(
            trimmed_raw.to_string(),
            Style::default().fg(ctx.theme.code_fg).bg(code_bg),
        )];
        push_wrapped_block(
            &code_body,
            ctx.max_width,
            &code_prefix,
            &code_prefix,
            Style::default().bg(code_bg),
            Some(HitTarget::CanvasBlock(ctx.idx)),
            out,
        );
    }

    let footer_prefix_w = 2 + ctx.indent.width();
    let footer = if footer_prefix_w + 2 > ctx.max_width {
        let lead = " ".repeat(ctx.max_width.saturating_sub(2));
        format!("{lead}╰─")
    } else {
        let dashes = ctx.max_width.saturating_sub(footer_prefix_w + 1).min(20);
        format!("  {}╰{}", ctx.indent, "─".repeat(dashes))
    };
    out.push(RenderedCanvasLine::new(
        Line::from(Span::styled(footer, Style::default().fg(ctx.theme.border))),
        Some(HitTarget::CanvasBlock(ctx.idx)),
    ));
}

fn render_code_header(
    ctx: &BlockRenderCtx<'_>,
    language: &str,
    code_bg: Color,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let is_html = is_html_code_language(language);
    let badge = format!("  {}╭─ {language} (y to copy) ", ctx.indent);
    let badge_style = Style::default()
        .fg(ctx.theme.fg_muted)
        .bg(code_bg)
        .add_modifier(Modifier::BOLD);
    let preview_pill = "[▶ Preview HTML]";
    let preview_style = Style::default()
        .fg(ctx.theme.bg_canvas)
        .bg(ctx.theme.accent)
        .add_modifier(Modifier::BOLD);
    let combined_w = badge.width() + if is_html { preview_pill.width() } else { 0 };
    if combined_w <= ctx.max_width {
        let mut header_spans = vec![Span::styled(badge.clone(), badge_style)];
        let mut rl_hits: SmallVec<[(u16, u16, HitTarget); 2]> = SmallVec::new();
        if is_html {
            let pill_x = badge.width() as u16;
            let pill_w = preview_pill.width() as u16;
            header_spans.push(Span::styled(preview_pill, preview_style));
            rl_hits.push((pill_x, pill_w, HitTarget::CodeHtmlPreview(ctx.idx)));
        }
        let mut rl = RenderedCanvasLine::new(
            Line::from(header_spans).style(Style::default().bg(code_bg)),
            Some(HitTarget::CanvasBlock(ctx.idx)),
        );
        rl.inline_hits = rl_hits;
        out.push(rl);
        return;
    }

    for line in wrap_styled_spans(
        &[Span::styled(badge, badge_style)],
        ctx.max_width,
        WrapPrefix::empty(),
    ) {
        out.push(RenderedCanvasLine::new(
            line.style(Style::default().bg(code_bg)),
            Some(HitTarget::CanvasBlock(ctx.idx)),
        ));
    }
    if is_html {
        let pill_prefix = [Span::styled(
            format!("  {}", ctx.indent),
            Style::default().bg(code_bg),
        )];
        for line in wrap_styled_spans(
            &[Span::styled(preview_pill, preview_style)],
            ctx.max_width,
            WrapPrefix {
                first: &pill_prefix,
                cont: &pill_prefix,
            },
        ) {
            let lead_w = (2 + ctx.indent.width()).min(ctx.max_width) as u16;
            let pill_w = (line.width() as u16).saturating_sub(lead_w);
            let mut rl = RenderedCanvasLine::new(
                line.style(Style::default().bg(code_bg)),
                Some(HitTarget::CanvasBlock(ctx.idx)),
            );
            if pill_w > 0 {
                rl.inline_hits
                    .push((lead_w, pill_w, HitTarget::CodeHtmlPreview(ctx.idx)));
            }
            out.push(rl);
        }
    }
}
