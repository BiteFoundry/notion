use std::ops::Range;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::{
    models::{RichTextKind, RichTextSpan},
    parser::{
        notion::{inline_markdown_spans, rich_text_to_markdown},
        parse_inline_markdown_rich_text, parse_rich_text_array,
    },
};

/// Return contiguous matches for unchanged input slices, preserving insertions between slices.
pub(super) fn matched_range(
    matches: &[Option<usize>],
    range: Range<usize>,
) -> Option<Range<usize>> {
    let values = matches.get(range)?;
    let start = values.first().copied().flatten()?;
    values
        .iter()
        .enumerate()
        .all(|(i, &v)| v == Some(start + i))
        .then_some(start..start + values.len())
}

pub(super) fn alignment<T: PartialEq>(old: &[T], new: &[T]) -> Vec<Option<usize>> {
    let mut matches = vec![None; old.len()];
    align_range(old, new, 0, &mut matches);
    matches
}

// Hirschberg alignment keeps memory proportional to the input, including broad edits.
fn align_range<T: PartialEq>(old: &[T], new: &[T], offset: usize, matches: &mut [Option<usize>]) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    for (i, slot) in matches[..prefix].iter_mut().enumerate() {
        *slot = Some(offset + i);
    }
    for (i, slot) in matches[old.len() - suffix..].iter_mut().enumerate() {
        *slot = Some(offset + new.len() - suffix + i);
    }

    let matches = &mut matches[prefix..old.len() - suffix];
    let old = &old[prefix..old.len() - suffix];
    let new = &new[prefix..new.len() - suffix];
    let offset = offset + prefix;
    match (old, new) {
        ([], _) | (_, []) => return,
        ([item], _) => {
            matches[0] = new
                .iter()
                .position(|other| item == other)
                .map(|i| offset + i);
            return;
        }
        _ => {}
    }

    let mid = old.len() / 2;
    let split = {
        let prefix_scores = lcs_lengths(old[..mid].iter(), new.iter());
        let suffix_scores = lcs_lengths(old[mid..].iter().rev(), new.iter().rev());
        (0..=new.len())
            .rev()
            .max_by_key(|&i| prefix_scores[i] + suffix_scores[new.len() - i])
            .unwrap_or(0)
    };
    let (left_matches, right_matches) = matches.split_at_mut(mid);
    align_range(&old[..mid], &new[..split], offset, left_matches);
    align_range(&old[mid..], &new[split..], offset + split, right_matches);
}

fn lcs_lengths<'a, T: PartialEq + 'a>(
    old: impl Iterator<Item = &'a T>,
    new: impl ExactSizeIterator<Item = &'a T> + Clone,
) -> Vec<usize> {
    let mut lengths = vec![0; new.len() + 1];
    for item in old {
        let mut diagonal = 0;
        for (j, other) in new.clone().enumerate() {
            let above = lengths[j + 1];
            lengths[j + 1] = if item == other {
                diagonal + 1
            } else {
                lengths[j].max(above)
            };
            diagonal = above;
        }
    }
    lengths
}

pub(crate) fn code_rich_text(text: &str) -> Vec<Value> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![json!({ "type": "text", "text": { "content": text } })]
    }
}

pub(crate) fn edited_rich_text(original: &[Value], edited: &str) -> Result<Vec<Value>> {
    let spans = parse_rich_text_array(Some(&json!(original)));
    let display = rich_text_to_markdown(&spans);
    let new_chars: Vec<char> = edited.chars().collect();
    let matches = alignment(&display.chars().collect::<Vec<_>>(), &new_chars);
    let styled_ranges: Vec<_> = inline_markdown_spans(edited)
        .into_iter()
        .filter_map(|(range, value)| {
            (value.get("annotations").is_some()
                || value["text"].get("link").is_some()
                || value.get("type").and_then(Value::as_str) == Some("equation"))
            .then_some(range)
        })
        .collect();
    let mut start = 0;
    let mut from = 0;
    let mut result = Vec::new();
    for (span, raw) in spans.iter().zip(original) {
        let end = start
            + rich_text_to_markdown(std::slice::from_ref(span))
                .chars()
                .count();
        if let Some(matched) = matched_range(&matches, start..end)
            .filter(|range| range.start >= from && whole_style_tokens(range, &styled_ranges))
        {
            append_inline(&mut result, &new_chars[from..matched.start]);
            result.push(writable_rich_text(raw, span)?);
            from = matched.end;
        } else if start != end && matches!(span.kind, RichTextKind::Text) {
            let mut template = span.clone();
            template.plain_text = "\0".into();
            let markup = rich_text_to_markdown(&[template]);
            let Some((prefix, suffix)) = markup.split_once('\0') else {
                bail!("Failed to split rendered rich text template");
            };
            let matched = matches[start]
                .zip(matches[end - 1])
                .map(|(first, last)| first..last + 1);
            let span_edit = matched
                .filter(|range| {
                    range.start >= from
                        && whole_style_tokens(range, &styled_ranges)
                        && (!prefix.is_empty()
                            || !suffix.is_empty()
                            || styled_ranges.iter().all(|style| !overlaps(range, style)))
                })
                .and_then(|range| {
                    let rendered: String = new_chars[range.clone()].iter().collect();
                    let content = rendered
                        .strip_prefix(prefix)?
                        .strip_suffix(suffix)?
                        .to_owned();
                    Some((range, content))
                });
            if let Some((range, content)) = span_edit {
                append_inline(&mut result, &new_chars[from..range.start]);
                let mut preserved = writable_rich_text(raw, span)?;
                preserved["text"]["content"] = json!(content);
                result.push(preserved);
                from = range.end;
            } else if prefix.is_empty()
                && suffix.is_empty()
                && (span.annotations.underline
                    || span.annotations.color != crate::models::NotionColor::Default)
            {
                // Edits at either end of a plain styled span can erase its outer anchors.
                // Retain the annotations on each contiguous run of surviving characters.
                for range in surviving_runs(&matches[start..end]) {
                    if range.start < from
                        || styled_ranges.iter().any(|style| overlaps(&range, style))
                    {
                        continue;
                    }
                    append_inline(&mut result, &new_chars[from..range.start]);
                    let mut preserved = writable_rich_text(raw, span)?;
                    preserved["text"]["content"] =
                        json!(new_chars[range.clone()].iter().collect::<String>());
                    result.push(preserved);
                    from = range.end;
                }
            }
        }
        start = end;
    }
    append_inline(&mut result, &new_chars[from..]);
    Ok(result)
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

// Keep a Markdown token intact when the edit added formatting around old text.
fn whole_style_tokens(range: &Range<usize>, styles: &[Range<usize>]) -> bool {
    styles.iter().all(|style| {
        !overlaps(range, style) || (range.start <= style.start && style.end <= range.end)
    })
}

fn surviving_runs(matches: &[Option<usize>]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut contiguous = false;
    for &matched in matches {
        if let Some(i) = matched {
            match ranges.last_mut() {
                Some(last) if contiguous && last.end == i => last.end += 1,
                _ => ranges.push(i..i + 1),
            }
        }
        contiguous = matched.is_some();
    }
    ranges
}

fn append_inline(out: &mut Vec<Value>, chars: &[char]) {
    if !chars.is_empty() {
        out.extend(parse_inline_markdown_rich_text(
            &chars.iter().collect::<String>(),
        ));
    }
}

pub(super) fn span_to_json(span: &RichTextSpan) -> Value {
    let mut value = match &span.kind {
        RichTextKind::Equation { expression } => json!({
            "type": "equation", "equation": { "expression": expression },
        }),
        _ => json!({
            "type": "text", "text": {
                "content": span.plain_text,
                "link": span.href.as_ref().map(|url| json!({ "url": url })),
            },
        }),
    };
    let a = &span.annotations;
    let color = if a.is_background {
        format!("{}_background", a.color.as_str())
    } else {
        a.color.as_str().to_owned()
    };
    value["annotations"] = json!({
        "bold": a.bold, "italic": a.italic, "strikethrough": a.strikethrough,
        "underline": a.underline, "code": a.code, "color": color,
    });
    value["plain_text"] = json!(span.plain_text);
    value["href"] = json!(span.href);
    value
}

fn writable_rich_text(raw: &Value, span: &RichTextSpan) -> Result<Value> {
    let kind = raw["type"].as_str().unwrap_or("text");
    let mut value = json!({ "type": kind, (kind): raw[kind].clone() });
    if let Some(annotations) = raw.get("annotations") {
        value["annotations"] = annotations.clone();
    }
    if let RichTextKind::Mention {
        mention_type,
        target_id: Some(id),
    } = &span.kind
    {
        if matches!(mention_type.as_str(), "user" | "page" | "database") {
            value["mention"][mention_type] = json!({ "id": id });
        }
    }
    if value[kind].is_null() {
        bail!("Cannot write existing rich text of type {kind}");
    }
    Ok(value)
}
