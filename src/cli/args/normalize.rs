//! Hyphen-literal CLI argument normalization helpers.

use std::ffi::OsString;

use clap::CommandFactory;

use super::Cli;

fn affected_text_spec(path: &[String]) -> Option<(&'static [&'static str], Option<usize>)> {
    match path {
        [a, b] if a == "pages" && b == "create" => Some((&["title", "body"], None)),
        [a, b] if a == "pages" && b == "append" => Some((&[], Some(1))),
        [a, b] if a == "pages" && b == "edit" => Some((&["title"], None)),
        [a, b] if a == "blocks" && b == "append" => Some((&[], Some(1))),
        [a, b] if a == "blocks" && b == "edit" => Some((&["text"], None)),
        [a, b] if a == "db" && b == "create-item" => Some((&["title", "body", "status"], None)),
        [a, b] if a == "db" && b == "update-item" => Some((&["title", "status"], None)),
        [a, b] if a == "comments" && b == "add" => Some((&[], Some(1))),
        [a] if a == "search" => Some((&[], Some(0))),
        _ => None,
    }
}

fn find_long_option<'a>(cmd: &'a clap::Command, name: &str) -> Option<&'a clap::Arg> {
    cmd.get_arguments().find(|arg| arg.get_long() == Some(name))
}

fn find_short_option(cmd: &clap::Command, ch: char) -> Option<&clap::Arg> {
    cmd.get_arguments().find(|arg| arg.get_short() == Some(ch))
}

fn could_be_hyphen_literal(s: &str) -> bool {
    if !s.starts_with('-') || s == "--" {
        return false;
    }
    if s == "-" {
        return true;
    }
    if let Some(rest) = s.strip_prefix("--") {
        // `--dry-run`, `--json`, `--help`, etc. start with ASCII alphanumeric after `--`.
        // Markdown dividers (`---`) or `-- ` / non-ASCII text are treated as literals.
        return !rest
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric);
    }
    let rest = &s[1..];
    // Preserve single-letter ASCII short flags (`-h`, `-V`, `-w`, `-x`, ...).
    !(rest.len() == 1 && rest.as_bytes()[0].is_ascii_alphabetic())
}

fn is_text_slot_hyphen_literal(s: &str, cmd: &clap::Command) -> bool {
    if !could_be_hyphen_literal(s) {
        return false;
    }
    if s == "-" || s.starts_with("--") {
        return true;
    }
    let rest = &s[1..];
    if rest
        .chars()
        .all(|c| find_short_option(cmd, c).is_some_and(|arg| !arg.get_action().takes_values()))
    {
        return false;
    }
    true
}

fn is_separate_hyphen_literal(s: &str, cmd: &clap::Command) -> bool {
    if !could_be_hyphen_literal(s) {
        return false;
    }
    if s == "-" || s.starts_with("--") {
        return true;
    }
    let rest = &s[1..];
    if let Some(first) = rest.chars().next() {
        if find_short_option(cmd, first).is_some_and(|arg| arg.get_action().takes_values()) {
            return false;
        }
        if rest
            .chars()
            .all(|c| find_short_option(cmd, c).is_some_and(|arg| !arg.get_action().takes_values()))
        {
            return false;
        }
    }
    true
}

fn is_flag_like_token(arg: &OsString, cmd: &clap::Command) -> bool {
    arg.to_str()
        .is_some_and(|s| s.starts_with('-') && !is_separate_hyphen_literal(s, cmd))
}

fn is_long_equals_option(s: &str) -> bool {
    s.strip_prefix("--")
        .and_then(|rest| rest.split_once('='))
        .is_some_and(|(name, _)| {
            name.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
        })
}

fn resolve_subcommand<'a>(
    root: &'a clap::Command,
    raw: &[OsString],
) -> (&'a clap::Command, Vec<String>, usize) {
    let mut cmd: &clap::Command = root;
    let mut subcmd_path: Vec<String> = Vec::new();
    let mut idx = 1usize;

    while idx < raw.len() && cmd.has_subcommands() {
        let Some(s) = raw[idx].to_str() else {
            break;
        };
        if s == "--" {
            break;
        }
        if s.starts_with('-') {
            if let Some(name) = s.strip_prefix("--") {
                if !name.contains('=')
                    && find_long_option(cmd, name)
                        .is_some_and(|arg| arg.get_action().takes_values())
                {
                    idx += 1;
                    if idx < raw.len()
                        && !raw[idx].to_str().is_some_and(|next| next.starts_with('-'))
                    {
                        idx += 1;
                    }
                    continue;
                }
            } else if (s.len() == 2)
                .then(|| s.chars().nth(1))
                .flatten()
                .and_then(|ch| find_short_option(cmd, ch))
                .is_some_and(|arg| arg.get_action().takes_values())
            {
                idx += 1;
                if idx < raw.len() && !raw[idx].to_str().is_some_and(|next| next.starts_with('-')) {
                    idx += 1;
                }
                continue;
            }
            idx += 1;
            continue;
        }

        if let Some(sub) = cmd
            .get_subcommands()
            .find(|sub| sub.get_name() == s || sub.get_all_aliases().any(|alias| alias == s))
        {
            subcmd_path.push(sub.get_name().to_owned());
            cmd = sub;
            idx += 1;
        } else {
            break;
        }
    }

    (cmd, subcmd_path, idx)
}

fn consume_long_option(
    tail: &[OsString],
    i: usize,
    name: &str,
    cmd: &clap::Command,
    affected_opts: &[&str],
    in_place: &mut Vec<OsString>,
    option_tokens: &mut Vec<OsString>,
) -> usize {
    let tok = &tail[i];
    let takes_value =
        find_long_option(cmd, name).is_some_and(|arg| arg.get_action().takes_values());
    if takes_value {
        if affected_opts.contains(&name) {
            if let Some(next) = tail.get(i + 1) {
                if next
                    .to_str()
                    .is_some_and(|ns| ns.starts_with('-') && is_text_slot_hyphen_literal(ns, cmd))
                {
                    let mut combined = OsString::from(format!("--{name}="));
                    combined.push(next);
                    in_place.push(combined.clone());
                    option_tokens.push(combined);
                    return 2;
                }
                if !next.to_str().is_some_and(|ns| ns.starts_with('-')) {
                    in_place.push(tok.clone());
                    in_place.push(next.clone());
                    option_tokens.push(tok.clone());
                    option_tokens.push(next.clone());
                    return 2;
                }
            }
            in_place.push(tok.clone());
            option_tokens.push(tok.clone());
            return 1;
        }
        if let Some(next) = tail.get(i + 1) {
            if !is_flag_like_token(next, cmd) && next.to_str() != Some("--") {
                in_place.push(tok.clone());
                in_place.push(next.clone());
                option_tokens.push(tok.clone());
                option_tokens.push(next.clone());
                return 2;
            }
        }
        in_place.push(tok.clone());
        option_tokens.push(tok.clone());
        return 1;
    }

    in_place.push(tok.clone());
    option_tokens.push(tok.clone());
    1
}

fn rewrite_tail(
    raw: &[OsString],
    idx: usize,
    cmd: &clap::Command,
    affected_opts: &[&str],
    affected_pos: Option<usize>,
) -> Vec<OsString> {
    let prefix = &raw[..idx];
    let tail = &raw[idx..];
    let mut in_place: Vec<OsString> = Vec::with_capacity(tail.len());
    let mut option_tokens: Vec<OsString> = Vec::new();
    let mut positional_tokens: Vec<OsString> = Vec::new();
    let mut trailing_after_dd: Vec<OsString> = Vec::new();
    let mut saw_hyphen_positional = false;
    let mut pos_idx = 0usize;
    let mut i = 0usize;

    while i < tail.len() {
        let tok = &tail[i];
        let s_opt = tok.to_str();

        if s_opt == Some("--") {
            in_place.extend(tail[i..].iter().cloned());
            trailing_after_dd.extend(tail[i + 1..].iter().cloned());
            break;
        }

        if let Some(s) = s_opt {
            if is_long_equals_option(s) {
                in_place.push(tok.clone());
                option_tokens.push(tok.clone());
                i += 1;
                continue;
            }

            if let Some(name) = s.strip_prefix("--") {
                if name
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                {
                    i += consume_long_option(
                        tail,
                        i,
                        name,
                        cmd,
                        affected_opts,
                        &mut in_place,
                        &mut option_tokens,
                    );
                    continue;
                }
            }

            let is_literal_here = if affected_pos == Some(pos_idx) {
                is_text_slot_hyphen_literal(s, cmd)
            } else {
                is_separate_hyphen_literal(s, cmd)
            };
            if s.starts_with('-') && !is_literal_here {
                let takes_value = (s.len() == 2)
                    .then(|| s.chars().nth(1))
                    .flatten()
                    .and_then(|ch| find_short_option(cmd, ch))
                    .is_some_and(|arg| arg.get_action().takes_values());
                if takes_value {
                    if let Some(next) = tail.get(i + 1).filter(|next| {
                        !is_flag_like_token(next, cmd) && next.to_str() != Some("--")
                    }) {
                        in_place.push(tok.clone());
                        in_place.push(next.clone());
                        option_tokens.push(tok.clone());
                        option_tokens.push(next.clone());
                        i += 2;
                        continue;
                    }
                }
                in_place.push(tok.clone());
                option_tokens.push(tok.clone());
                i += 1;
                continue;
            }
        }

        if s_opt.is_some_and(|s| s.starts_with('-')) {
            if affected_pos == Some(pos_idx) {
                saw_hyphen_positional = true;
                in_place.push(tok.clone());
                positional_tokens.push(tok.clone());
                pos_idx += 1;
                i += 1;
            } else {
                in_place.push(tok.clone());
                option_tokens.push(tok.clone());
                i += 1;
            }
        } else {
            in_place.push(tok.clone());
            positional_tokens.push(tok.clone());
            pos_idx += 1;
            i += 1;
        }
    }

    let mut out = Vec::with_capacity(raw.len() + usize::from(saw_hyphen_positional));
    out.extend(prefix.iter().cloned());
    if saw_hyphen_positional {
        out.extend(option_tokens);
        out.push(OsString::from("--"));
        out.extend(positional_tokens);
        out.extend(trailing_after_dd);
    } else {
        out.extend(in_place);
    }
    out
}

pub(in crate::cli) fn normalize_cli_args(raw: Vec<OsString>) -> Vec<OsString> {
    if !raw
        .iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .any(|arg| arg.to_str().is_some_and(could_be_hyphen_literal))
    {
        return raw;
    }
    let mut root = Cli::command();
    root.build();

    let (cmd, subcmd_path, idx) = resolve_subcommand(&root, &raw);
    let Some((affected_opts, affected_pos)) = affected_text_spec(&subcmd_path) else {
        return raw;
    };

    rewrite_tail(&raw, idx, cmd, affected_opts, affected_pos)
}
