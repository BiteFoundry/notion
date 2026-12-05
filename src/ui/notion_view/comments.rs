use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
    Frame,
};

use unicode_width::UnicodeWidthStr;

use crate::ui::{
    app::{AppState, Focus, UiState},
    hitmap::{ButtonId, HitMap, HitTarget},
};

use super::{rich_text::rich_text_to_indented_lines, short_timestamp};

pub(super) fn draw_comments_drawer(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &mut UiState,
    hitmap: &mut HitMap,
) {
    hitmap.add(area, HitTarget::Pane(Focus::Comments));

    let theme = ui.theme.clone();
    let focused = ui.focus == Focus::Comments;
    frame.render_widget(
        Block::default().borders(Borders::NONE).style(
            Style::default()
                .bg(theme.sidebar_surface_bg())
                .fg(theme.fg_primary),
        ),
        area,
    );

    if area.width < 10 || area.height < 5 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(2),
            Constraint::Length(3),
        ])
        .split(area);

    let title_label = " 💬 Comments ";
    let close_label = "(Esc to close)";
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                title_label,
                theme.title(focused).add_modifier(Modifier::BOLD),
            ),
            Span::styled(close_label, theme.muted_style()),
        ]))
        .style(Style::default().bg(theme.bg_sidebar)),
        chunks[0],
    );
    let close_x = chunks[0].x.saturating_add(title_label.width() as u16);
    let close_w = (close_label.width() as u16).min(chunks[0].right().saturating_sub(close_x));
    if close_w > 0 {
        hitmap.add_line(
            close_x,
            chunks[0].y,
            close_w,
            HitTarget::Button(ButtonId::ToggleComments),
        );
    }

    let comments = app
        .active_page_detail
        .as_ref()
        .map(|d| d.comments.as_slice())
        .unwrap_or(&[]);
    let comments_unavailable = app
        .active_page_detail
        .as_ref()
        .is_some_and(|detail| detail.comments_error.is_some());

    if comments.is_empty() {
        ui.comments_scroll = 0;
        frame.render_widget(
            Paragraph::new(Span::styled(
                if comments_unavailable {
                    " Could not load comments."
                } else {
                    " No comments yet.\n Type below and press Enter."
                },
                theme.muted_style(),
            ))
            .wrap(Wrap { trim: false })
            .style(Style::default().bg(theme.bg_sidebar)),
            chunks[1],
        );
    } else {
        let mut lines = Vec::new();
        if comments_unavailable {
            lines.push(Line::from(Span::styled(
                " Could not refresh cached comments.",
                theme.muted_style(),
            )));
        }
        for c in comments {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {} ", c.author),
                    Style::default()
                        .fg(theme.accent_soft)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(short_timestamp(&c.created_time), theme.muted_style()),
            ]));
            let body_base = Style::default().fg(theme.fg_primary);
            if !c.rich_text.is_empty() {
                lines.extend(rich_text_to_indented_lines(
                    &c.rich_text,
                    "  ",
                    body_base,
                    &theme,
                    ui.show_inline_hrefs,
                ));
            } else {
                for body_line in c.body.split('\n') {
                    lines.push(Line::from(Span::styled(
                        format!("  {body_line}"),
                        body_base,
                    )));
                }
            }
            lines.push(Line::from(""));
        }
        let wrap_w = chunks[1].width.max(1) as usize;
        let visual_lines: usize = lines
            .iter()
            .map(|l| {
                let w = l.width();
                if w == 0 {
                    1
                } else {
                    w.div_ceil(wrap_w)
                }
            })
            .sum();
        let max_scroll = visual_lines.saturating_sub(chunks[1].height as usize);
        ui.comments_scroll = (ui.comments_scroll as usize).min(max_scroll) as u16;
        frame.render_widget(
            Paragraph::new(lines)
                .scroll((ui.comments_scroll, 0))
                .wrap(Wrap { trim: false })
                .style(Style::default().bg(theme.bg_sidebar)),
            chunks[1],
        );
    }

    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .title(Span::styled(" Add comment (Enter) ", theme.muted_style()))
        .style(Style::default().bg(theme.bg_composer));
    let prompt_text = if ui.comment_reply_input.is_empty() {
        Line::from(Span::styled("Write a comment...", theme.muted_style()))
    } else {
        Line::from(vec![
            Span::raw(ui.comment_reply_input.clone()),
            Span::styled("▏", theme.accent_style()),
        ])
    };
    frame.render_widget(Paragraph::new(prompt_text).block(input_block), chunks[2]);
}
