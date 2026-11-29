//! External `$EDITOR` / `$VISUAL` launcher shared by CLI and TUI flows.

use std::process::Command;

/// Launches the user's configured external editor (`$EDITOR` / `$VISUAL`, or OS default)
/// on a temporary Markdown file seeded with `current`, returning normalized LF contents.
pub fn external_edit(current: &str) -> std::io::Result<String> {
    let path = std::env::temp_dir().join(format!(
        "notion-compose-{}-{}.md",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0)
    ));

    std::fs::write(&path, current)?;

    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .map(|value| value.trim().to_string())
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(default_editor);

    let (program, args) = resolve_editor_command(&editor);

    let status = Command::new(&program).args(&args).arg(&path).status();

    let contents = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);

    let status = status?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "External editor exited with {status}"
        )));
    }
    Ok(contents?.replace("\r\n", "\n").replace('\r', "\n"))
}

fn resolve_editor_command(raw: &str) -> (std::path::PathBuf, Vec<String>) {
    let parts = parse_editor_command(raw);
    let program = parts
        .first()
        .map(|p| crate::config::expand_tilde(p))
        .unwrap_or_else(|| std::path::PathBuf::from("vi"));
    let args = parts.get(1..).map(<[String]>::to_vec).unwrap_or_default();
    (program, args)
}

fn parse_editor_command(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;

    for ch in raw.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch.is_whitespace() {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }
    if in_token {
        args.push(current);
    }
    args
}

fn default_editor() -> String {
    if cfg!(windows) {
        "notepad".to_string()
    } else if cfg!(target_os = "macos") {
        "open -W -t".to_string()
    } else {
        "vi".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_editor_command_handles_quoted_paths() {
        assert_eq!(
            parse_editor_command(r#""C:\Program Files\Sublime Text\subl.exe" -w"#),
            vec![r"C:\Program Files\Sublime Text\subl.exe", "-w"]
        );
    }

    #[test]
    fn resolve_editor_command_expands_leading_tilde() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let (prog, args) = resolve_editor_command("~/bin/my-editor --wait -n");
        assert_eq!(prog, home.join("bin/my-editor"));
        assert_eq!(args, vec!["--wait", "-n"]);

        let (quoted_prog, quoted_args) = resolve_editor_command(r#""~/My Editors/edit.sh" --flag"#);
        assert_eq!(quoted_prog, home.join("My Editors/edit.sh"));
        assert_eq!(quoted_args, vec!["--flag"]);

        let (bare_prog, bare_args) = resolve_editor_command("nvim -u NONE");
        assert_eq!(bare_prog, std::path::PathBuf::from("nvim"));
        assert_eq!(bare_args, vec!["-u", "NONE"]);
    }
}
