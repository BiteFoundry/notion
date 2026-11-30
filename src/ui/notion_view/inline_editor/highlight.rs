use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::ui::theme::Theme;

pub(super) fn code_fence_state_before(text: &str, byte_offset: usize) -> bool {
    let prefix = text.get(..byte_offset.min(text.len())).unwrap_or("");
    let mut in_fence = false;
    for line in prefix.split('\n') {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
    }
    // If byte_offset is in the middle of a fence delimiter line itself, do not flip twice.
    if byte_offset < text.len()
        && byte_offset > 0
        && text.as_bytes().get(byte_offset - 1) != Some(&b'\n')
    {
        if let Some(cur_line) = prefix.rsplit('\n').next() {
            if cur_line.trim_start().starts_with("```") {
                in_fence = !in_fence;
            }
        }
    }
    in_fence
}

pub(super) fn logical_line_bounds(text: &str, pos: usize) -> (usize, usize) {
    let clamped = pos.min(text.len());
    let start = text[..clamped].rfind('\n').map_or(0, |i| i + 1);
    let end = text[clamped..]
        .find('\n')
        .map_or(text.len(), |i| clamped + i);
    (start, end)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn highlight_markdown_visual_slice(
    text: &str,
    start: usize,
    end: usize,
    logical_start: usize,
    logical_line: &str,
    in_code_fence: bool,
    is_fence_delim: bool,
    selection: Option<(usize, usize)>,
    theme: &Theme,
) -> Line<'static> {
    let slice = text.get(start..end).unwrap_or("");
    if slice.is_empty() {
        return Line::from("");
    }

    let base_default = Style::default().fg(theme.fg_primary).bg(theme.bg_canvas);
    let (prefix_end_byte, prefix_style, body_style, allow_inline_code) = if is_fence_delim {
        let fence_style = Style::default()
            .fg(theme.accent_soft)
            .bg(theme.bg_code)
            .add_modifier(Modifier::BOLD);
        (
            logical_start + logical_line.len(),
            fence_style,
            fence_style,
            false,
        )
    } else if in_code_fence {
        let code_style = Style::default().fg(theme.code_fg).bg(theme.bg_code);
        (logical_start, code_style, code_style, false)
    } else {
        classify_markdown_line(logical_start, logical_line, theme, base_default)
    };

    // Count backticks before `start` on the same logical line so wrapped inline code keeps styling.
    let mut in_inline_code = false;
    if allow_inline_code && start > logical_start {
        if let Some(prev) = text.get(logical_start..start) {
            for ch in prev.chars() {
                if ch == '`' {
                    in_inline_code = !in_inline_code;
                }
            }
        }
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_style: Option<Style> = None;

    for (offset, ch) in slice.char_indices() {
        let pos = start + offset;
        let is_tick = allow_inline_code && ch == '`';
        if is_tick && !in_inline_code {
            in_inline_code = true;
        }

        let selected = selection
            .map(|(from, to)| pos >= from && pos < to)
            .unwrap_or(false);
        let style = if selected {
            theme.selection()
        } else if pos < prefix_end_byte {
            prefix_style
        } else if in_inline_code {
            theme.code_style()
        } else {
            body_style
        };

        if is_tick && in_inline_code {
            // Closing backtick ends inline code after styling the backtick itself.
            let before_count = text
                .get(logical_start..=pos)
                .map(|s| s.chars().filter(|&c| c == '`').count())
                .unwrap_or(0);
            if before_count.is_multiple_of(2) {
                in_inline_code = false;
            }
        }

        if run_style != Some(style) {
            if !run.is_empty() {
                spans.push(Span::styled(
                    std::mem::take(&mut run),
                    run_style.unwrap_or(base_default),
                ));
            }
            run_style = Some(style);
        }
        if ch == '\t' {
            run.push_str("    ");
        } else {
            run.push(ch);
        }
    }

    if !run.is_empty() {
        spans.push(Span::styled(run, run_style.unwrap_or(base_default)));
    }
    Line::from(spans)
}

fn classify_markdown_line(
    logical_start: usize,
    logical_line: &str,
    theme: &Theme,
    base_default: Style,
) -> (usize, Style, Style, bool) {
    let lead_ws = logical_line.len() - logical_line.trim_start_matches([' ', '\t']).len();
    let trimmed = &logical_line[lead_ws..];

    if trimmed == "---" || trimmed == "***" || trimmed == "___" {
        let st = Style::default().fg(theme.fg_muted).bg(theme.bg_canvas);
        return (logical_start + logical_line.len(), st, st, false);
    }
    if trimmed.starts_with("### ") {
        let p_end = logical_start + lead_ws + 4;
        let p_st = Style::default()
            .fg(theme.accent)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        let b_st = Style::default()
            .fg(theme.fg_secondary)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        return (p_end, p_st, b_st, true);
    }
    if trimmed.starts_with("## ") {
        let p_end = logical_start + lead_ws + 3;
        let p_st = Style::default()
            .fg(theme.accent)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        let b_st = Style::default()
            .fg(theme.accent_soft)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        return (p_end, p_st, b_st, true);
    }
    if trimmed.starts_with("# ") {
        let p_end = logical_start + lead_ws + 2;
        let p_st = Style::default()
            .fg(theme.accent)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        let b_st = Style::default()
            .fg(theme.fg_primary)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        return (p_end, p_st, b_st, true);
    }
    if trimmed.starts_with("- [x] ")
        || trimmed.starts_with("- [X] ")
        || trimmed.starts_with("* [x] ")
        || trimmed.starts_with("* [X] ")
    {
        let p_end = logical_start + lead_ws + 6;
        let p_st = Style::default()
            .fg(theme.success)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        let b_st = Style::default()
            .fg(theme.fg_muted)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::CROSSED_OUT);
        return (p_end, p_st, b_st, true);
    }
    if trimmed.starts_with("- [ ] ") || trimmed.starts_with("* [ ] ") {
        let p_end = logical_start + lead_ws + 6;
        let p_st = Style::default()
            .fg(theme.warning)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        return (p_end, p_st, base_default, true);
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        let p_end = logical_start + lead_ws + 2;
        let p_st = Style::default()
            .fg(theme.accent)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        return (p_end, p_st, base_default, true);
    }
    if let Some(dot) = trimmed.find(". ") {
        if dot > 0 && dot <= 4 && trimmed[..dot].chars().all(|c| c.is_ascii_digit()) {
            let p_end = logical_start + lead_ws + dot + 2;
            let p_st = Style::default()
                .fg(theme.accent)
                .bg(theme.bg_canvas)
                .add_modifier(Modifier::BOLD);
            return (p_end, p_st, base_default, true);
        }
    }
    if trimmed.starts_with("> ") || trimmed == ">" {
        let p_end = logical_start + lead_ws + trimmed.len().min(2);
        let p_st = Style::default()
            .fg(theme.accent)
            .bg(theme.bg_canvas)
            .add_modifier(Modifier::BOLD);
        let b_st = theme.quote_style().bg(theme.bg_canvas);
        return (p_end, p_st, b_st, true);
    }
    (logical_start, base_default, base_default, true)
}
