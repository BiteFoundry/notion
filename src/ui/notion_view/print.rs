use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::{
    models::{NotionPageDetail, NotionPropertyValue},
    ui::{
        app::{AppState, UiState},
        theme::Theme,
    },
};

use super::{
    blocks::render_block_lines, cache::RenderedCanvasLine, scene::push_properties_strip,
    short_timestamp,
};

/// Renders a Notion page into styled Ratatui [`Line`]s for non-interactive `-p` / `--print`
/// and `--pager` CLI output, reusing the TUI's property strip and block renderer.
pub(crate) fn render_page_print_lines(
    detail: &NotionPageDetail,
    theme: &Theme,
    width: usize,
    icons: bitefoundry_tui_chrome::IconSet,
) -> Vec<Line<'static>> {
    let mut print_tokens = theme.to_tokens();
    print_tokens.bg_canvas = Color::Reset;
    let print_theme = Theme::from_tokens(&print_tokens);

    let max_width = width.max(24);
    let mut rendered: Vec<RenderedCanvasLine> = Vec::new();
    let is_ascii = icons.is_ascii();

    let raw_icon = detail.page.display_icon();
    let icon = if is_ascii && !raw_icon.is_ascii() {
        icons.doc
    } else {
        raw_icon
    };
    let fav = if detail.page.is_favorite {
        if is_ascii {
            " *"
        } else {
            " ★"
        }
    } else {
        ""
    };
    let title = crate::safe_text::sanitize_terminal_inline(detail.page.display_title());
    rendered.push(RenderedCanvasLine::new(
        Line::from(vec![
            Span::styled(
                format!("{icon} {title}"),
                Style::default()
                    .fg(print_theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(fav.to_string(), Style::default().fg(print_theme.warning)),
        ]),
        None,
    ));

    let mut meta_parts = Vec::new();
    if let Some(ts) = detail.page.last_edited_time.as_deref() {
        meta_parts.push(format!("Edited {}", short_timestamp(ts)));
    }
    if !detail.comments.is_empty() {
        meta_parts.push(format!("{} comments", detail.comments.len()));
    }
    if !detail.page.url.trim().is_empty() {
        meta_parts
            .push(crate::safe_text::sanitize_terminal_inline(detail.page.url.trim()).into_owned());
    }
    if !meta_parts.is_empty() {
        let sep = if is_ascii { " | " } else { " · " };
        rendered.push(RenderedCanvasLine::new(
            Line::from(Span::styled(
                meta_parts.join(sep),
                print_theme.muted_style(),
            )),
            None,
        ));
    }

    push_properties_strip(detail, max_width, &print_theme, &mut rendered);

    let rule_ch = if is_ascii { "-" } else { "─" };
    rendered.push(RenderedCanvasLine::new(
        Line::from(Span::styled(
            rule_ch.repeat(max_width.min(80)),
            Style::default().fg(print_theme.divider),
        )),
        None,
    ));

    let mut ui = UiState::new();
    ui.icons = icons;
    ui.theme = print_theme.clone();
    // Expand all loaded toggles when printing non-interactively so nested content is visible.
    fn collect_toggle_ids(
        blocks: &[crate::models::NotionBlock],
        out: &mut std::collections::HashSet<String>,
    ) {
        for b in blocks {
            if !b.children.is_empty() {
                out.insert(b.id.clone());
                collect_toggle_ids(&b.children, out);
            }
        }
    }
    collect_toggle_ids(&detail.blocks, &mut ui.expanded_toggles);

    let visible = AppState::visible_detail_blocks(detail, &ui);
    if !visible.is_empty() {
        for (idx, vblk) in visible.iter().enumerate() {
            render_block_lines(
                vblk,
                idx,
                false,
                max_width,
                &ui,
                &print_theme,
                &mut rendered,
            );
        }
    } else if !detail.markdown.trim().is_empty() {
        for line in crate::safe_text::sanitize_terminal_text(&detail.markdown).lines() {
            rendered.push(RenderedCanvasLine::new(
                Line::from(Span::styled(
                    line.to_string(),
                    Style::default().fg(print_theme.fg_primary),
                )),
                None,
            ));
        }
    }

    rendered.into_iter().map(|r| r.line).collect()
}

/// Renders Notion database query rows into styled Ratatui [`Line`]s for `-p` / `--print`
/// and `--pager` CLI output.
pub(crate) fn render_database_rows_print_lines(
    rows: &[crate::models::NotionPage],
    theme: &Theme,
    _width: usize,
    icons: bitefoundry_tui_chrome::IconSet,
) -> Vec<Line<'static>> {
    let mut print_tokens = theme.to_tokens();
    print_tokens.bg_canvas = Color::Reset;
    let print_theme = Theme::from_tokens(&print_tokens);
    let is_ascii = icons.is_ascii();

    if rows.is_empty() {
        return vec![Line::from(Span::styled(
            "(No matching rows)",
            print_theme.muted_style(),
        ))];
    }

    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let raw_icon = row.display_icon();
        let icon = if is_ascii && !raw_icon.is_ascii() {
            icons.doc
        } else {
            raw_icon
        };
        let title = crate::safe_text::sanitize_terminal_inline(row.display_title()).into_owned();
        let mut spans = vec![
            Span::styled(
                format!("{icon} {title}"),
                Style::default()
                    .fg(print_theme.fg_primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
        ];
        let mut first = true;
        for (name, val) in &row.properties {
            if matches!(val, NotionPropertyValue::Title(_)) || val.is_empty() {
                continue;
            }
            if !first {
                spans.push(Span::raw("  "));
            }
            first = false;
            spans.push(Span::styled(format!("{name}: "), print_theme.muted_style()));
            match val {
                NotionPropertyValue::Status(Some(opt)) | NotionPropertyValue::Select(Some(opt)) => {
                    spans.push(Span::styled(
                        format!(
                            " {} ",
                            crate::safe_text::sanitize_terminal_inline(&opt.name)
                        ),
                        print_theme
                            .notion_pill_style(opt.color)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                NotionPropertyValue::MultiSelect(opts) => {
                    for (i, opt) in opts.iter().enumerate() {
                        if i > 0 {
                            spans.push(Span::raw(" "));
                        }
                        spans.push(Span::styled(
                            format!(
                                " {} ",
                                crate::safe_text::sanitize_terminal_inline(&opt.name)
                            ),
                            print_theme.notion_pill_style(opt.color),
                        ));
                    }
                }
                _ => {
                    spans.push(Span::styled(
                        crate::safe_text::sanitize_terminal_inline(&val.to_plain_string())
                            .into_owned(),
                        Style::default().fg(print_theme.fg_secondary),
                    ));
                }
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}
