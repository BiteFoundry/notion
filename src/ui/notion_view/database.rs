use bitefoundry_html::layout::{pad_display_width, TableAlign};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    models::{DatabaseViewMode, NotionDatabase, NotionPropertyValue},
    ui::{
        app::{AppState, Focus, UiState},
        chrome::{selection_offset, truncate_width},
        hitmap::{ButtonId, HitMap, HitTarget},
        theme::Theme,
    },
};

use super::scene::database_truncation_banner;

// ============================================================================
// B. Notion Database View (Table / Board Kanban / List)
// ============================================================================

pub(super) fn draw_database_view(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &UiState,
    hitmap: &mut HitMap,
) {
    hitmap.add(area, HitTarget::Pane(Focus::Canvas));

    let theme = &ui.theme;
    frame.render_widget(
        Block::default()
            .borders(Borders::NONE)
            .style(Style::default().bg(theme.bg_canvas).fg(theme.fg_primary)),
        area,
    );

    if area.width < 20 || area.height < 6 {
        return;
    }

    let inner = Rect::new(
        area.x + 2,
        area.y + 1,
        area.width.saturating_sub(4),
        area.height.saturating_sub(1),
    );
    let rows_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Database title & description
            Constraint::Length(1), // View switcher bar: [1 Table] [2 Board] [3 List] + [f Filter] [s Sort] [n New Item]
            Constraint::Length(1), // Hairline divider
            Constraint::Min(3),    // Active View (Table / Board / List)
        ])
        .split(inner);

    let db = app.active_database();
    let title = db
        .map(|d| format!("{}  {}", d.display_icon(), d.display_title()))
        .unwrap_or_else(|| "🗂  Database".to_string());
    let desc = db.map(|d| d.description.as_str()).unwrap_or("");
    let mut title_line = vec![Span::styled(
        title,
        Style::default()
            .fg(theme.fg_primary)
            .add_modifier(Modifier::BOLD),
    )];
    if app.active_database_rows_truncated {
        title_line.push(Span::styled(
            database_truncation_banner(if app.active_database_rows_fetched > 0 {
                app.active_database_rows_fetched
            } else {
                app.active_database_rows.len()
            }),
            theme.muted_style(),
        ));
    }
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(title_line),
            Line::from(Span::styled(desc.to_string(), theme.muted_style())),
        ]),
        rows_layout[0],
    );

    // View switcher & filter/sort/new-item bar
    draw_db_toolbar(frame, rows_layout[1], ui, hitmap);

    let rule = "─".repeat(rows_layout[2].width as usize);
    frame.render_widget(
        Paragraph::new(Span::styled(rule, Style::default().fg(theme.divider))),
        rows_layout[2],
    );

    match ui.db_view_mode {
        DatabaseViewMode::Table => draw_db_table(frame, rows_layout[3], app, db, ui, hitmap),
        DatabaseViewMode::Board => draw_db_board(frame, rows_layout[3], app, ui, hitmap),
        DatabaseViewMode::List => draw_db_list(frame, rows_layout[3], app, ui, hitmap),
    }
}

fn draw_db_toolbar(frame: &mut Frame, area: Rect, ui: &UiState, hitmap: &mut HitMap) {
    let theme = &ui.theme;
    let tabs = [
        (" [1 Table] ", DatabaseViewMode::Table),
        (" [2 Board] ", DatabaseViewMode::Board),
        (" [3 List] ", DatabaseViewMode::List),
    ];
    let mut x = area.x;
    for (label, mode) in tabs {
        let active = ui.db_view_mode == mode;
        let style = if active {
            Style::default()
                .bg(theme.bg_selected)
                .fg(theme.accent_soft)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.muted_style()
        };
        let w = (label.width() as u16).min(area.right().saturating_sub(x));
        if w == 0 {
            break;
        }
        frame.render_widget(
            Paragraph::new(Span::styled(label, style)),
            Rect::new(x, area.y, w, 1),
        );
        hitmap.add_line(x, area.y, w, HitTarget::DbViewTab(mode));
        x = x.saturating_add(w + 1);
    }

    let filter_label = if ui.db_filter.is_empty() {
        " [f Filter] ".to_string()
    } else {
        format!(" [f Filter: {}] ", truncate_width(&ui.db_filter, 14))
    };
    let sort_label = format!(" [s Sort: {}] ", ui.db_sort.label());
    let new_label = " [n New Item] ".to_string();

    for (label, btn, highlight) in [
        (filter_label, ButtonId::DbFilter, !ui.db_filter.is_empty()),
        (sort_label, ButtonId::DbSort, false),
        (new_label, ButtonId::DbNewItem, true),
    ] {
        let w = (label.width() as u16).min(area.right().saturating_sub(x));
        if w == 0 {
            break;
        }
        let style = if highlight {
            theme.accent_style().add_modifier(Modifier::BOLD)
        } else {
            theme.muted_style()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(label, style)),
            Rect::new(x, area.y, w, 1),
        );
        hitmap.add_line(x, area.y, w, HitTarget::Button(btn));
        x = x.saturating_add(w + 1);
    }
}

fn draw_db_table(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    db: Option<&NotionDatabase>,
    ui: &UiState,
    hitmap: &mut HitMap,
) {
    let theme = &ui.theme;
    let rows = app.filtered_sorted_db_row_refs(ui);
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "No items match this view. Press `n` to create a new database item.",
                theme.muted_style(),
            )),
            area,
        );
        return;
    }

    // Choose up to 4 non-title property columns
    let extra_cols: Vec<String> = if let Some(d) = db {
        d.schema
            .values()
            .filter(|s| s.prop_type != "title")
            .take(4)
            .map(|s| s.name.clone())
            .collect()
    } else {
        rows.first()
            .map(|r| {
                r.properties
                    .iter()
                    .filter(|(_, v)| !matches!(v, NotionPropertyValue::Title(_)))
                    .take(4)
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default()
    };

    let title_w = (area.width as usize / 3).clamp(18, 36);
    let col_w = if extra_cols.is_empty() {
        16
    } else {
        let avail_extra = (area.width as usize).saturating_sub(title_w + 2 + extra_cols.len() * 3);
        (avail_extra / extra_cols.len()).clamp(6, 22)
    };

    // Header row
    let mut header_spans = vec![Span::styled(
        format!(
            " {} ",
            pad_display_width(&truncate_width("Name", title_w), title_w, TableAlign::Left)
        ),
        theme.muted_style().add_modifier(Modifier::BOLD),
    )];
    for col in &extra_cols {
        header_spans.push(Span::styled(
            format!(
                "│ {} ",
                pad_display_width(&truncate_width(col, col_w), col_w, TableAlign::Left)
            ),
            theme.muted_style().add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(header_spans)).style(Style::default().bg(theme.bg_header)),
        Rect::new(area.x, area.y, area.width, 1),
    );

    let list_h = area.height.saturating_sub(1) as usize;
    let selected = ui.db_selected_row.min(rows.len().saturating_sub(1));
    let offset = selection_offset(selected, list_h, rows.len());
    let focused = ui.focus == Focus::Canvas;

    for (i, row) in rows.iter().skip(offset).take(list_h).enumerate() {
        let idx = offset + i;
        let y = area.y + 1 + i as u16;
        let is_sel = focused && idx == selected;
        let row_bg = if is_sel {
            theme.bg_selected
        } else {
            theme.bg_canvas
        };

        let title_text = format!("{} {}", row.display_icon(), row.display_title());
        let trunc_title = truncate_width(&title_text, title_w);
        let mut spans = vec![Span::styled(
            format!(
                " {} ",
                pad_display_width(&trunc_title, title_w, TableAlign::Left)
            ),
            Style::default()
                .fg(theme.fg_primary)
                .bg(row_bg)
                .add_modifier(if is_sel {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        )];

        for col in &extra_cols {
            spans.push(Span::styled(
                "│ ",
                Style::default().fg(theme.divider).bg(row_bg),
            ));
            push_table_cell_spans(row.properties.get(col), col_w, row_bg, theme, &mut spans);
            spans.push(Span::styled(" ", Style::default().bg(row_bg)));
        }

        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(row_bg)),
            Rect::new(area.x, y, area.width, 1),
        );
        hitmap.add_line(area.x, y, area.width, HitTarget::DbRow(idx));
    }
}

fn push_table_cell_spans(
    val: Option<&NotionPropertyValue>,
    width: usize,
    row_bg: ratatui::style::Color,
    theme: &Theme,
    out: &mut Vec<Span<'static>>,
) {
    let Some(v) = val else {
        out.push(Span::styled(" ".repeat(width), Style::default().bg(row_bg)));
        return;
    };
    match v {
        NotionPropertyValue::Status(Some(opt)) | NotionPropertyValue::Select(Some(opt)) => {
            let label = format!(" {} ", truncate_width(&opt.name, width.saturating_sub(2)));
            let pad = width.saturating_sub(label.width());
            out.push(Span::styled(
                label,
                theme
                    .notion_pill_style(opt.color)
                    .add_modifier(Modifier::BOLD),
            ));
            if pad > 0 {
                out.push(Span::styled(" ".repeat(pad), Style::default().bg(row_bg)));
            }
        }
        NotionPropertyValue::MultiSelect(opts) if !opts.is_empty() => {
            let first = &opts[0];
            let extra = if opts.len() > 1 {
                format!(" +{}", opts.len() - 1)
            } else {
                String::new()
            };
            let label = format!(
                " {} ",
                truncate_width(&first.name, width.saturating_sub(extra.len() + 2))
            );
            let used = label.width() + extra.len();
            let pad = width.saturating_sub(used);
            out.push(Span::styled(label, theme.notion_pill_style(first.color)));
            if !extra.is_empty() {
                out.push(Span::styled(
                    extra,
                    Style::default().fg(theme.fg_muted).bg(row_bg),
                ));
            }
            if pad > 0 {
                out.push(Span::styled(" ".repeat(pad), Style::default().bg(row_bg)));
            }
        }
        NotionPropertyValue::Checkbox(b) => {
            let glyph = if *b { "☑" } else { "☐" };
            let pad = width.saturating_sub(glyph.width());
            out.push(Span::styled(
                format!("{glyph}{}", " ".repeat(pad)),
                Style::default()
                    .fg(if *b { theme.success } else { theme.fg_muted })
                    .bg(row_bg),
            ));
        }
        _ => {
            let txt = truncate_width(&v.to_plain_string(), width);
            out.push(Span::styled(
                pad_display_width(&txt, width, TableAlign::Left),
                Style::default().fg(theme.fg_secondary).bg(row_bg),
            ));
        }
    }
}

fn draw_db_board(frame: &mut Frame, area: Rect, app: &AppState, ui: &UiState, hitmap: &mut HitMap) {
    let theme = &ui.theme;
    let cols = app.build_board_columns(ui);
    if cols.is_empty() {
        return;
    }

    let active_col = ui.db_board_col.min(cols.len().saturating_sub(1));
    let visible_cols = ((area.width as usize) / 24).clamp(1, cols.len().min(5));
    let start_col = active_col
        .saturating_sub(visible_cols.saturating_sub(1))
        .min(cols.len().saturating_sub(visible_cols));
    let end_col = (start_col + visible_cols).min(cols.len());
    let slice = &cols[start_col..end_col];
    let constraints: Vec<Constraint> = slice
        .iter()
        .map(|_| Constraint::Ratio(1, slice.len() as u32))
        .collect();
    let rects = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(constraints)
        .split(area);

    let focused = ui.focus == Focus::Canvas;

    for (rel_idx, (col, col_rect)) in slice.iter().zip(rects.iter()).enumerate() {
        let abs_col = start_col + rel_idx;
        let is_active_col = focused && abs_col == active_col;
        let inner = Rect::new(
            col_rect.x,
            col_rect.y,
            col_rect.width.saturating_sub(1).max(1),
            col_rect.height,
        );
        if inner.height < 2 {
            continue;
        }

        // Register column container hit target before cards so hovering headers or empty space
        // below cards targets this column for mouse wheel scrolling and right-click menus.
        hitmap.add(inner, HitTarget::DbBoardColumn(abs_col));

        let cards_area_h = inner.height.saturating_sub(2) as usize;
        let visible_cards = if cards_area_h < 3 {
            0
        } else {
            (cards_area_h - 3) / 4 + 1
        };
        let active_row = ui.db_board_row.min(col.cards.len().saturating_sub(1));
        let row_offset = if abs_col == active_col && visible_cards > 0 {
            selection_offset(active_row, visible_cards, col.cards.len())
        } else {
            0
        };

        // Pill header + card count (with scroll cue when windowed)
        let scroll_cue = if visible_cards > 0 && col.cards.len() > visible_cards {
            let up = if row_offset > 0 { "↑" } else { "" };
            let down = if row_offset + visible_cards < col.cards.len() {
                "↓"
            } else {
                ""
            };
            format!(" {up}{down}")
        } else {
            String::new()
        };
        let pill_text = format!(
            " {} ",
            truncate_width(&col.label, inner.width.saturating_sub(10) as usize)
        );
        let count_text = format!("  {}{scroll_cue}", col.cards.len());
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    pill_text,
                    theme
                        .notion_pill_style(col.color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(count_text, theme.muted_style()),
            ])),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );

        let mut y = inner.y + 2;
        for (row_idx, card) in col
            .cards
            .iter()
            .enumerate()
            .skip(row_offset)
            .take(visible_cards)
        {
            if y + 3 > inner.bottom() {
                break;
            }
            let card_rect = Rect::new(inner.x, y, inner.width, 3);
            let is_sel = is_active_col && row_idx == active_row;
            let card_bg = if is_sel {
                theme.bg_selected
            } else {
                theme.bg_card
            };
            let card_block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(theme.border_style(is_sel))
                .style(Style::default().bg(card_bg));
            let card_title = format!(
                "{} {}",
                card.display_icon(),
                truncate_width(card.display_title(), inner.width.saturating_sub(5) as usize)
            );
            frame.render_widget(
                Paragraph::new(Span::styled(
                    card_title,
                    Style::default()
                        .fg(theme.fg_primary)
                        .bg(card_bg)
                        .add_modifier(if is_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ))
                .block(card_block),
                card_rect,
            );
            hitmap.add(
                card_rect,
                HitTarget::DbBoardCard {
                    col: abs_col,
                    row: row_idx,
                },
            );
            y += 4;
        }
    }
}

fn draw_db_list(frame: &mut Frame, area: Rect, app: &AppState, ui: &UiState, hitmap: &mut HitMap) {
    let theme = &ui.theme;
    let rows = app.filtered_sorted_db_row_refs(ui);
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "No items in list. Press `n` to add a new item.",
                theme.muted_style(),
            )),
            area,
        );
        return;
    }

    let list_h = area.height as usize;
    let selected = ui.db_selected_row.min(rows.len().saturating_sub(1));
    let offset = selection_offset(selected, list_h, rows.len());
    let focused = ui.focus == Focus::Canvas;

    for (i, row) in rows.iter().skip(offset).take(list_h).enumerate() {
        let idx = offset + i;
        let y = area.y + i as u16;
        let is_sel = focused && idx == selected;
        let bg = if is_sel {
            theme.bg_selected
        } else {
            theme.bg_canvas
        };

        // Find primary pill for right-aligned badge
        let pill = row.properties.values().find_map(|v| match v {
            NotionPropertyValue::Status(Some(o)) | NotionPropertyValue::Select(Some(o)) => {
                Some((o.name.clone(), o.color))
            }
            _ => None,
        });

        let right_w = pill.as_ref().map(|(n, _)| n.width() + 4).unwrap_or(0);
        let left_budget = (area.width as usize).saturating_sub(right_w + 4).max(10);
        let left = format!(
            " {} {}",
            row.display_icon(),
            truncate_width(row.display_title(), left_budget)
        );
        let pad = (area.width as usize).saturating_sub(left.width() + right_w);

        let mut spans = vec![
            Span::styled(
                left,
                Style::default()
                    .fg(theme.fg_primary)
                    .bg(bg)
                    .add_modifier(if is_sel {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::styled(" ".repeat(pad), Style::default().bg(bg)),
        ];
        if let Some((pname, pcol)) = pill {
            spans.push(Span::styled(
                format!(" {pname} "),
                theme.notion_pill_style(pcol),
            ));
        }

        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            Rect::new(area.x, y, area.width, 1),
        );
        hitmap.add_line(area.x, y, area.width, HitTarget::DbRow(idx));
    }
}
