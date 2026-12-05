#![cfg_attr(not(test), deny(clippy::unwrap_used))]

use std::ffi::OsStr;

use anyhow::Result;

const NOTION_FLAGS_WITH_VALUE: &[&str] = &["--workspace", "-w", "--theme"];

fn needs_multi_thread_runtime<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    bitefoundry_runtime::cli::needs_multi_thread_runtime(
        args,
        NOTION_FLAGS_WITH_VALUE,
        bitefoundry_runtime::cli::DEFAULT_MULTI_THREAD_CMDS,
    )
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(version) = bitefoundry_runtime::cli::try_fast_help_or_version(
        &args,
        "notion",
        env!("CARGO_PKG_VERSION"),
    ) {
        println!("{version}");
        return Ok(());
    }

    let multi_thread = needs_multi_thread_runtime(std::env::args_os());
    bitefoundry_runtime::cli::run_with_adaptive_runtime(multi_thread, move || async move {
        let _ = rustls::crypto::ring::default_provider().install_default();
        if multi_thread {
            tokio::task::spawn_blocking(notion_cli::updater::cleanup_stale_old_binary);
        } else {
            notion_cli::updater::cleanup_stale_old_binary();
        }
        notion_cli::cli::run_from_env().await
    })
}

#[cfg(test)]
mod tests {
    use super::needs_multi_thread_runtime;

    #[test]
    fn detects_multi_thread_commands_only_for_tui_serve_api_and_daemon_run() {
        assert!(needs_multi_thread_runtime(["notion"]));
        assert!(needs_multi_thread_runtime([
            "notion",
            "--workspace",
            "acme"
        ]));
        assert!(needs_multi_thread_runtime(["notion", "--theme", "nord"]));
        assert!(needs_multi_thread_runtime(["notion", "--no-nerd-fonts"]));
        assert!(needs_multi_thread_runtime([
            "notion",
            "--no-nerd-fonts",
            "tui"
        ]));
        assert!(!needs_multi_thread_runtime([
            "notion",
            "--no-nerd-fonts",
            "pages",
            "get",
            "page-1",
            "-p"
        ]));
        assert!(needs_multi_thread_runtime(["notion", "--theme=default"]));
        assert!(needs_multi_thread_runtime([
            "notion", "--theme", "dracula", "tui"
        ]));
        assert!(!needs_multi_thread_runtime([
            "notion", "--theme", "nord", "pages", "list"
        ]));
        assert!(!needs_multi_thread_runtime([
            "notion",
            "--theme=nord",
            "whoami"
        ]));
        assert!(needs_multi_thread_runtime(["notion", "tui"]));
        assert!(needs_multi_thread_runtime(["notion", "serve"]));
        assert!(needs_multi_thread_runtime(["notion", "api"]));
        assert!(!needs_multi_thread_runtime(["notion", "mcp"]));
        assert!(needs_multi_thread_runtime(["notion", "daemon", "run"]));

        for sub in ["status", "stop", "start", "restart"] {
            assert!(!needs_multi_thread_runtime(["notion", "daemon", sub]));
        }

        for cmd in [
            "login",
            "logout",
            "whoami",
            "workspaces",
            "search",
            "pages",
            "blocks",
            "db",
            "comments",
            "users",
            "download",
            "sync",
            "doctor",
            "update",
            "--help",
            "--version",
        ] {
            assert!(!needs_multi_thread_runtime(["notion", cmd]), "{cmd}");
        }
    }
}
