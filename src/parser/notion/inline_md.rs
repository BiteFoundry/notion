use serde_json::{json, Value};

fn unescape_inline_chars(slice: &[char]) -> String {
    let mut out = String::with_capacity(slice.len());
    let mut k = 0usize;
    while k < slice.len() {
        if slice[k] == '\\' && k + 1 < slice.len() && slice[k + 1].is_ascii_punctuation() {
            out.push(slice[k + 1]);
            k += 2;
        } else {
            out.push(slice[k]);
            k += 1;
        }
    }
    out
}

fn find_closing_delim(chars: &[char], from: usize, pat: &[char]) -> Option<usize> {
    let len = chars.len();
    let plen = pat.len();
    let mut j = from;
    while j + plen <= len {
        if chars[j] == '\\' && j + 1 < len && chars[j + 1].is_ascii_punctuation() {
            j += 2;
            continue;
        }
        if j > from && &chars[j..j + plen] == pat {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn find_closing_underscore(chars: &[char], from: usize, count: usize) -> Option<usize> {
    let len = chars.len();
    let mut j = from;
    while j + count <= len {
        if chars[j] == '\\' && j + 1 < len && chars[j + 1].is_ascii_punctuation() {
            j += 2;
            continue;
        }
        if j > from
            && chars[j..j + count].iter().all(|&c| c == '_')
            && !chars[j - 1].is_whitespace()
            && (j + count >= len || !chars[j + count].is_alphanumeric())
        {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn try_parse_inline_link(chars: &[char], i: usize) -> Option<(usize, Value)> {
    let len = chars.len();
    if chars[i] != '[' {
        return None;
    }
    let close_br = (i + 1..len).find(|&j| chars[j] == ']')?;
    if close_br + 1 >= len || chars[close_br + 1] != '(' {
        return None;
    }
    let close_par = (close_br + 2..len).find(|&j| chars[j] == ')')?;
    let label: String = chars[i + 1..close_br].iter().collect();
    let href: String = chars[close_br + 2..close_par].iter().collect();
    if href.starts_with("http://") || href.starts_with("https://") {
        Some((
            close_par + 1,
            json!({
                "type": "text",
                "text": { "content": label, "link": { "url": href } }
            }),
        ))
    } else {
        None
    }
}

fn try_parse_inline_code(chars: &[char], i: usize) -> Option<(usize, Value)> {
    if chars[i] != '`' {
        return None;
    }
    let end = (i + 1..chars.len()).find(|&j| chars[j] == '`')?;
    let code: String = chars[i + 1..end].iter().collect();
    Some((
        end + 1,
        json!({
            "type": "text",
            "text": { "content": code },
            "annotations": { "code": true }
        }),
    ))
}

fn try_parse_inline_math(chars: &[char], i: usize) -> Option<(usize, Value)> {
    let len = chars.len();
    if chars[i] != '$' || i + 1 >= len || chars[i + 1] == '$' || chars[i + 1].is_whitespace() {
        return None;
    }
    let mut j = i + 1;
    let mut found_end = None;
    while j < len {
        if chars[j] == '\n' {
            break;
        }
        if chars[j] == '\\' && j + 1 < len && chars[j + 1] == '$' {
            j += 2;
            continue;
        }
        if chars[j] == '$' {
            if j > i + 1
                && !chars[j - 1].is_whitespace()
                && (j + 1 >= len || (chars[j + 1] != '$' && !chars[j + 1].is_ascii_digit()))
            {
                found_end = Some(j);
            }
            break;
        }
        j += 1;
    }
    let end = found_end?;
    let expr: String = chars[i + 1..end].iter().collect();
    Some((
        end + 1,
        json!({
            "type": "equation",
            "equation": { "expression": expr }
        }),
    ))
}

fn annotated_text(text: String, annotations: Value) -> Value {
    json!({
        "type": "text",
        "text": { "content": text },
        "annotations": annotations
    })
}

fn try_parse_inline_emphasis(chars: &[char], i: usize) -> Option<(usize, Value)> {
    let len = chars.len();

    // Bold + Italic: ***text***
    if i + 2 < len && chars[i] == '*' && chars[i + 1] == '*' && chars[i + 2] == '*' {
        if let Some(end) = find_closing_delim(chars, i + 3, &['*', '*', '*']) {
            let text = unescape_inline_chars(&chars[i + 3..end]);
            return Some((
                end + 3,
                annotated_text(text, json!({ "bold": true, "italic": true })),
            ));
        }
    }

    // Bold + Italic: ___text___ (word-boundary safe)
    if i + 2 < len
        && chars[i] == '_'
        && chars[i + 1] == '_'
        && chars[i + 2] == '_'
        && (i == 0 || !chars[i - 1].is_alphanumeric())
        && i + 3 < len
        && !chars[i + 3].is_whitespace()
    {
        if let Some(end) = find_closing_underscore(chars, i + 3, 3) {
            let text = unescape_inline_chars(&chars[i + 3..end]);
            return Some((
                end + 3,
                annotated_text(text, json!({ "bold": true, "italic": true })),
            ));
        }
    }

    // Bold: **text**
    if i + 1 < len && chars[i] == '*' && chars[i + 1] == '*' {
        if let Some(end) = find_closing_delim(chars, i + 2, &['*', '*']) {
            let text = unescape_inline_chars(&chars[i + 2..end]);
            return Some((end + 2, annotated_text(text, json!({ "bold": true }))));
        }
    }

    // Bold: __text__ (word-boundary safe)
    if i + 1 < len
        && chars[i] == '_'
        && chars[i + 1] == '_'
        && (i == 0 || !chars[i - 1].is_alphanumeric())
        && i + 2 < len
        && !chars[i + 2].is_whitespace()
    {
        if let Some(end) = find_closing_underscore(chars, i + 2, 2) {
            let text = unescape_inline_chars(&chars[i + 2..end]);
            return Some((end + 2, annotated_text(text, json!({ "bold": true }))));
        }
    }

    // Strikethrough: ~~text~~
    if i + 1 < len && chars[i] == '~' && chars[i + 1] == '~' {
        if let Some(end) = find_closing_delim(chars, i + 2, &['~', '~']) {
            let text = unescape_inline_chars(&chars[i + 2..end]);
            return Some((
                end + 2,
                annotated_text(text, json!({ "strikethrough": true })),
            ));
        }
    }

    // Italic: *text*
    if chars[i] == '*' && (i + 1 >= len || chars[i + 1] != '*') {
        if let Some(end) = find_closing_delim(chars, i + 1, &['*']) {
            let text = unescape_inline_chars(&chars[i + 1..end]);
            return Some((end + 1, annotated_text(text, json!({ "italic": true }))));
        }
    }

    // Italic: _text_ (word-boundary safe)
    if chars[i] == '_'
        && (i == 0 || !chars[i - 1].is_alphanumeric())
        && i + 1 < len
        && chars[i + 1] != '_'
        && !chars[i + 1].is_whitespace()
    {
        if let Some(end) = find_closing_underscore(chars, i + 1, 1) {
            let text = unescape_inline_chars(&chars[i + 1..end]);
            return Some((end + 1, annotated_text(text, json!({ "italic": true }))));
        }
    }

    None
}

fn try_parse_inline_token(chars: &[char], i: usize) -> Option<(usize, Value)> {
    try_parse_inline_link(chars, i)
        .or_else(|| try_parse_inline_code(chars, i))
        .or_else(|| try_parse_inline_math(chars, i))
        .or_else(|| try_parse_inline_emphasis(chars, i))
}

/// Converts inline Markdown (`**bold**`, `__bold__`, `*italic*`, `_italic_`, `***both***`,
/// `___both___`, `` `code` ``, `~~strike~~`, `$equation$`, `[text](url)`, and `\<punct>` escapes)
/// into a Notion API `rich_text` JSON array.
pub fn parse_inline_markdown_rich_text(input: &str) -> Vec<Value> {
    inline_markdown_spans(input)
        .into_iter()
        .map(|(_, span)| span)
        .collect()
}

/// Source ranges use Unicode scalar offsets, matching the editor's inline diff.
pub(crate) fn inline_markdown_spans(input: &str) -> Vec<(std::ops::Range<usize>, Value)> {
    let mut spans = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut plain_buf = String::new();
    let mut plain_start: Option<usize> = None;

    let flush_plain =
        |buf: &mut String, start_opt: &mut Option<usize>, end: usize, out: &mut Vec<_>| {
            if !buf.is_empty() {
                let start = start_opt.take().unwrap_or(end);
                out.push((
                    start..end,
                    json!({
                        "type": "text",
                        "text": { "content": std::mem::take(buf) }
                    }),
                ));
            } else {
                *start_opt = None;
            }
        };

    while i < len {
        // Backslash escape for CommonMark ASCII punctuation: \* \_ \$ \\ etc.
        if chars[i] == '\\' && i + 1 < len && chars[i + 1].is_ascii_punctuation() {
            if plain_start.is_none() {
                plain_start = Some(i);
            }
            plain_buf.push(chars[i + 1]);
            i += 2;
            continue;
        }

        if let Some((next_i, span)) = try_parse_inline_token(&chars, i) {
            flush_plain(&mut plain_buf, &mut plain_start, i, &mut spans);
            spans.push((i..next_i, span));
            i = next_i;
            continue;
        }

        if plain_start.is_none() {
            plain_start = Some(i);
        }
        plain_buf.push(chars[i]);
        i += 1;
    }

    flush_plain(&mut plain_buf, &mut plain_start, i, &mut spans);
    if spans.is_empty() {
        spans.push((0..0, json!({ "type": "text", "text": { "content": "" } })));
    }
    spans
}
