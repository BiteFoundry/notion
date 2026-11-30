use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::{
    models::{NotionColor, RichTextKind, RichTextSpan},
    ui::theme::Theme,
};

pub(super) fn math_style(theme: &Theme) -> Style {
    if theme.no_color {
        Style::default().add_modifier(Modifier::ITALIC | Modifier::BOLD)
    } else if theme.ansi16_only {
        Style::default()
            .fg(Color::Magenta)
            .bg(theme.bg_code)
            .add_modifier(Modifier::ITALIC)
    } else {
        Style::default()
            .fg(theme.notion_text_color(NotionColor::Purple))
            .bg(theme.bg_code)
            .add_modifier(Modifier::ITALIC)
    }
}

pub(super) fn math_badge_style(theme: &Theme) -> Style {
    if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else if theme.ansi16_only {
        Style::default()
            .fg(Color::LightMagenta)
            .bg(theme.bg_code)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.accent)
            .bg(theme.bg_code)
            .add_modifier(Modifier::BOLD)
    }
}

pub(super) fn style_rich_text(
    spans: &[RichTextSpan],
    base: Style,
    theme: &Theme,
    show_hrefs: bool,
) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for sp in spans {
        if let RichTextKind::Equation { expression } = &sp.kind {
            let expr = if expression.is_empty() {
                sp.plain_text.as_str()
            } else {
                expression.as_str()
            };
            let mut st = math_style(theme);
            if sp.annotations.bold {
                st = st.add_modifier(Modifier::BOLD);
            }
            if sp.annotations.underline {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            if sp.annotations.strikethrough {
                st = st.add_modifier(Modifier::CROSSED_OUT);
            }
            if sp.annotations.color != NotionColor::Default {
                if sp.annotations.is_background {
                    st = theme.notion_pill_style(sp.annotations.color);
                } else {
                    st = st.fg(theme.notion_text_color(sp.annotations.color));
                }
            }
            out.push(Span::styled(format!(" {expr} "), st));
            continue;
        }
        let mut st = base;
        if sp.annotations.bold {
            st = st.add_modifier(Modifier::BOLD);
        }
        if sp.annotations.italic {
            st = st.add_modifier(Modifier::ITALIC);
        }
        if sp.annotations.underline {
            st = st.add_modifier(Modifier::UNDERLINED);
        }
        if sp.annotations.strikethrough {
            st = st.add_modifier(Modifier::CROSSED_OUT);
        }
        if sp.annotations.code {
            st = theme.code_style();
        }
        if sp.annotations.color != NotionColor::Default {
            if sp.annotations.is_background {
                st = theme.notion_pill_style(sp.annotations.color);
            } else {
                st = st.fg(theme.notion_text_color(sp.annotations.color));
            }
        }
        if sp.href.is_some() {
            st = st.fg(theme.accent_soft).add_modifier(Modifier::UNDERLINED);
        }
        out.push(Span::styled(sp.plain_text.clone(), st));
        if show_hrefs {
            if let Some(ref href) = sp.href {
                out.push(Span::styled(format!(" [{href}]"), theme.muted_style()));
            }
        }
    }
    out
}

pub(super) fn rich_text_to_indented_lines(
    spans: &[RichTextSpan],
    indent: &str,
    base: Style,
    theme: &Theme,
    show_hrefs: bool,
) -> Vec<Line<'static>> {
    let styled = style_rich_text(spans, base, theme, show_hrefs);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = vec![Span::raw(indent.to_string())];
    for sp in styled {
        let content = sp.content.into_owned();
        let st = sp.style;
        let mut parts = content.split('\n');
        if let Some(first) = parts.next() {
            if !first.is_empty() {
                cur.push(Span::styled(first.to_string(), st));
            }
        }
        for next in parts {
            lines.push(Line::from(std::mem::take(&mut cur)));
            cur.push(Span::raw(indent.to_string()));
            if !next.is_empty() {
                cur.push(Span::styled(next.to_string(), st));
            }
        }
    }
    lines.push(Line::from(cur));
    lines
}
