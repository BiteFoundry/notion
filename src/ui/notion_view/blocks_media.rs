use bitefoundry_html::layout::{render_wrapped_table, TableBorder, TableSpec};
use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use crate::{
    models::{spans_plain_text, NotionBlockKind, RichTextSpan},
    ui::{
        app::{UiState, VisibleBlock},
        chrome::{is_html_file_ref, is_markdown_file_ref},
        hitmap::HitTarget,
        theme::Theme,
    },
};

use super::{
    blocks::push_wrapped_block,
    cache::RenderedCanvasLine,
    rich_text::{math_badge_style, math_style, style_rich_text},
};

#[allow(clippy::too_many_arguments)]
pub(super) fn render_media_or_card_block(
    vblk: &VisibleBlock,
    idx: usize,
    selected: bool,
    max_width: usize,
    indent: String,
    sel_bg: Style,
    cursor_gutter: Span<'static>,
    ui: &UiState,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    match &vblk.block.kind {
        NotionBlockKind::Image { url, caption, .. } => {
            let cap = spans_plain_text(caption);
            let label = if cap.is_empty() {
                "Image".to_string()
            } else {
                cap
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let mut body = vec![Span::styled(
                format!(" 🖼 [IMG: {label}] (press v to preview) "),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(theme.bg_card)
                    .add_modifier(Modifier::BOLD),
            )];
            if ui.show_inline_hrefs {
                body.push(Span::styled(format!("  {url}"), theme.muted_style()));
            }
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::MediaChip(idx)),
                out,
            );
        }
        NotionBlockKind::Video { url, caption, .. } => {
            let cap = spans_plain_text(caption);
            let label = if cap.is_empty() {
                url.as_str()
            } else {
                cap.as_str()
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let mut body = vec![Span::styled(
                format!(" 🎬 [VIDEO: {label}] (Enter: open) "),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(theme.bg_card)
                    .add_modifier(Modifier::BOLD),
            )];
            if ui.show_inline_hrefs && !cap.is_empty() {
                body.push(Span::styled(format!("  {url}"), theme.muted_style()));
            }
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::MediaChip(idx)),
                out,
            );
        }
        NotionBlockKind::Audio { url, caption, .. } => {
            let cap = spans_plain_text(caption);
            let label = if cap.is_empty() {
                url.as_str()
            } else {
                cap.as_str()
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 🎵 [AUDIO: {label}] (Enter: open) "),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(theme.bg_card)
                    .add_modifier(Modifier::BOLD),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::MediaChip(idx)),
                out,
            );
        }
        NotionBlockKind::ChildPage { title } => {
            let card_bg = if selected {
                theme.bg_selected
            } else {
                theme.bg_card
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 📄 {title}  → "),
                Style::default()
                    .fg(theme.fg_primary)
                    .bg(card_bg)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                Style::default().bg(card_bg),
                Some(HitTarget::ChildCard(idx)),
                out,
            );
        }
        NotionBlockKind::ChildDatabase { title } => {
            let card_bg = if selected {
                theme.bg_selected
            } else {
                theme.bg_card
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 🗂 {title}  [Database →] "),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(card_bg)
                    .add_modifier(Modifier::BOLD),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                Style::default().bg(card_bg),
                Some(HitTarget::ChildCard(idx)),
                out,
            );
        }
        NotionBlockKind::Bookmark { url, caption } | NotionBlockKind::Embed { url, caption } => {
            let cap = spans_plain_text(caption);
            let label = if cap.is_empty() {
                url.as_str()
            } else {
                cap.as_str()
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 🔗 {label} "),
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(theme.bg_card)
                    .add_modifier(Modifier::UNDERLINED),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::ChildCard(idx)),
                out,
            );
        }
        NotionBlockKind::LinkPreview { url } => {
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 🔗 {url}"),
                Style::default().fg(theme.accent_soft),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::ChildCard(idx)),
                out,
            );
        }
        NotionBlockKind::File { url, name, .. } => {
            let label = name.as_deref().unwrap_or(url.as_str());
            let chip = if is_html_file_ref(url, name.as_deref()) {
                Span::styled(
                    format!(" 🌐 [HTML] {label} (Enter/v: preview) "),
                    Style::default()
                        .fg(theme.accent_soft)
                        .bg(theme.bg_card)
                        .add_modifier(Modifier::BOLD),
                )
            } else if is_markdown_file_ref(url, name.as_deref()) {
                Span::styled(
                    format!(" 📝 [MD] {label} (Enter/v: preview) "),
                    Style::default()
                        .fg(theme.accent_soft)
                        .bg(theme.bg_card)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    format!(" 📎 {label} "),
                    Style::default().fg(theme.fg_secondary).bg(theme.bg_card),
                )
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            push_wrapped_block(
                &[chip],
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::MediaChip(idx)),
                out,
            );
        }
        NotionBlockKind::Pdf { url, caption } => {
            let cap = spans_plain_text(caption);
            let label = if cap.is_empty() {
                url.as_str()
            } else {
                cap.as_str()
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(
                format!(" 📄 [PDF] {label} "),
                Style::default().fg(theme.warning).bg(theme.bg_card),
            )];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::MediaChip(idx)),
                out,
            );
        }
        NotionBlockKind::Equation { expression } => {
            let badge_style = math_badge_style(theme);
            let expr_style = math_style(theme);
            let first = [
                cursor_gutter.clone(),
                Span::raw(indent.clone()),
                Span::styled(" ∑ ", badge_style),
            ];
            let cont = [
                cursor_gutter,
                Span::raw(indent),
                Span::styled(" │ ", badge_style),
            ];
            let expr_text = if expression.is_empty() {
                " ".to_string()
            } else {
                expression
                    .lines()
                    .map(|l| format!(" {l} "))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let body = [Span::styled(expr_text, expr_style)];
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
        NotionBlockKind::TableOfContents { .. } => {
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled("[Table of Contents]", theme.muted_style())];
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
        NotionBlockKind::Button { rich_text } => {
            let raw_label = spans_plain_text(rich_text);
            let label = if raw_label.trim().is_empty() {
                "Button"
            } else {
                raw_label.trim()
            };
            let pill_style = if selected {
                Style::default()
                    .fg(theme.bg_canvas)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.accent_soft)
                    .bg(theme.bg_card)
                    .add_modifier(Modifier::BOLD)
            };
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(format!("[ ⚡ {label} ]"), pill_style)];
            push_wrapped_block(
                &body,
                max_width,
                &prefix,
                &prefix,
                sel_bg,
                Some(HitTarget::NotionButton(idx)),
                out,
            );
        }
        NotionBlockKind::ColumnList
        | NotionBlockKind::Column
        | NotionBlockKind::SyncedBlock { .. }
        | NotionBlockKind::TableRow { .. } => {}
        NotionBlockKind::Unsupported { raw_type } => {
            let prefix = [cursor_gutter, Span::raw(indent)];
            let body = [Span::styled(format!("[{raw_type}]"), theme.muted_style())];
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
        _ => {}
    }
}

pub(super) fn render_unicode_table(
    vblk: &VisibleBlock,
    idx: usize,
    selected: bool,
    max_width: usize,
    show_hrefs: bool,
    theme: &Theme,
    out: &mut Vec<RenderedCanvasLine>,
) {
    let header_style = Style::default()
        .fg(theme.fg_primary)
        .add_modifier(Modifier::BOLD);
    let cell_style = Style::default().fg(theme.fg_secondary);

    let mut raw_rows: Vec<&Vec<Vec<RichTextSpan>>> = Vec::new();
    for child in &vblk.block.children {
        if let NotionBlockKind::TableRow { cells } = &child.kind {
            raw_rows.push(cells);
        }
    }
    if raw_rows.is_empty() {
        return;
    }

    let border_style = if selected {
        Style::default().fg(theme.accent)
    } else {
        Style::default().fg(theme.border)
    };
    let cursor_gutter = if selected {
        Span::styled(
            "▎ ",
            Style::default().fg(theme.accent).bg(theme.bg_selected),
        )
    } else {
        Span::styled("  ", Style::default().bg(theme.bg_canvas))
    };
    let indent = "  ".repeat(vblk.depth);
    let mut prefix = vec![cursor_gutter];
    if !indent.is_empty() {
        prefix.push(Span::raw(indent));
    }

    let (headers, body_rows, eff_cell_style) = if raw_rows.len() > 1 {
        let hdr: Vec<Vec<Span<'static>>> = raw_rows[0]
            .iter()
            .map(|c| style_rich_text(c, header_style, theme, show_hrefs))
            .collect();
        let body: Vec<Vec<Vec<Span<'static>>>> = raw_rows[1..]
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| style_rich_text(c, cell_style, theme, show_hrefs))
                    .collect()
            })
            .collect();
        (hdr, body, cell_style)
    } else {
        let single: Vec<Vec<Vec<Span<'static>>>> = vec![raw_rows[0]
            .iter()
            .map(|c| style_rich_text(c, header_style, theme, show_hrefs))
            .collect()];
        (Vec::new(), single, header_style)
    };

    let spec = TableSpec {
        headers: &headers,
        rows: &body_rows,
        alignments: &[],
        border: TableBorder::Box,
        prefix: &prefix,
        border_style,
        header_style,
        cell_style: eff_cell_style,
    };

    for line in render_wrapped_table(&spec, max_width) {
        out.push(RenderedCanvasLine::new(
            line,
            Some(HitTarget::CanvasBlock(idx)),
        ));
    }
}
