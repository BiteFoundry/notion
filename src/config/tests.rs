use std::{fs, path::Path};

use super::*;

#[test]
fn test_app_config_workspace_registry_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    let mut cfg = AppConfig {
        page_width: PageWidthMode::Full,
        theme: ThemePreset::WarmPaper,
        ..Default::default()
    };
    cfg.upsert_workspace(
        WorkspaceProfile {
            name: "acme".into(),
            workspace_id: "ws-acme-1".into(),
            workspace_name: "Acme HQ".into(),
            workspace_icon: Some("🚀".into()),
            bot_id: Some("bot-1".into()),
            bot_name: Some("Acme Bot".into()),
            auth_mode: "integration".into(),
            api_base_url: None,
        },
        true,
    );
    cfg.upsert_workspace(
        WorkspaceProfile {
            name: "personal".into(),
            workspace_id: "ws-me-2".into(),
            workspace_name: "Personal Wiki".into(),
            workspace_icon: None,
            bot_id: None,
            bot_name: None,
            auth_mode: "oauth".into(),
            api_base_url: None,
        },
        false,
    );
    cfg.save_to(&path).unwrap();

    let loaded = AppConfig::load_from(&path).unwrap();
    assert_eq!(loaded.active_workspace, "acme");
    assert_eq!(loaded.workspaces.len(), 2);
    assert_eq!(loaded.page_width, PageWidthMode::Full);
    assert_eq!(loaded.theme, ThemePreset::WarmPaper);
    assert_eq!(loaded.find_workspace("Acme HQ").unwrap().name, "acme");
}

fn env_of<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |key| {
        vars.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
    }
}

fn no_env(_: &str) -> Option<String> {
    None
}

#[test]
fn env_overrides_apply_without_a_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let cfg = AppConfig::load_with(
        &path,
        env_of(&[
            ("NOTION_API_BASE_URL", " http://127.0.0.1:9000/v1 "),
            ("NOTION_WORKSPACE", "ci"),
            ("NOTION_CLI_CACHE_SECS", "30"),
            ("NOTION_AUTO_DAEMON", "true"),
            ("NOTION_IMAGE_PROTOCOL", "halfblock"),
        ]),
    );
    assert_eq!(cfg.api_base_url, "http://127.0.0.1:9000/v1");
    assert_eq!(cfg.active_workspace, "ci");
    assert_eq!(cfg.cli_cache_ttl_secs, 30);
    assert!(cfg.auto_daemon);
    assert_eq!(
        cfg.image_protocol,
        ImageProtocolPreference::parse_str("halfblock").unwrap()
    );

    // Saving the first config of a fresh install must not turn the overrides into settings.
    cfg.save_to(&path).unwrap();
    let reloaded = AppConfig::load_with(&path, no_env);
    assert_eq!(reloaded.api_base_url, DEFAULT_NOTION_API_BASE_URL);
    assert_eq!(reloaded.active_workspace, "default");
    assert_eq!(reloaded.cli_cache_ttl_secs, 0);
    assert!(!reloaded.auto_daemon);
    assert_eq!(reloaded.image_protocol, ImageProtocolPreference::default());

    // Unusable values are ignored, as before.
    let ignored = AppConfig::load_with(
        &dir.path().join("none.toml"),
        env_of(&[
            ("NOTION_WORKSPACE", "  "),
            ("NOTION_CLI_CACHE_SECS", "soon"),
        ]),
    );
    assert_eq!(ignored.active_workspace, "default");
    assert_eq!(ignored.cli_cache_ttl_secs, 0);
}

#[test]
fn overrides_are_not_saved_but_deliberate_changes_are() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "active_workspace = \"home\"\noauth_client_id = \"file-client\"\ngithub_repo = \"me/fork\"\n",
    )
    .unwrap();
    let env = [
        ("NOTION_WORKSPACE", "ci"),
        ("NOTION_OAUTH_CLIENT_ID", "env-client"),
        ("NOTION_GITHUB_REPO", "ci/repo"),
    ];

    // Saved while overridden (a TUI preference toggle, say): the file keeps its own values.
    let mut cfg = AppConfig::load_with(&path, env_of(&env));
    assert_eq!(cfg.active_workspace, "ci");
    cfg.notify = false;
    cfg.save_to(&path).unwrap();
    let reloaded = AppConfig::load_with(&path, no_env);
    assert_eq!(reloaded.active_workspace, "home");
    assert_eq!(reloaded.oauth_client_id, "file-client");
    assert_eq!(reloaded.github_repo, "me/fork");
    assert!(!reloaded.notify, "the real change is saved");

    // A field changed after the override is saved.
    let mut cfg = AppConfig::load_with(&path, env_of(&env));
    cfg.active_workspace = "other".into();
    cfg.save_to(&path).unwrap();
    assert_eq!(
        AppConfig::load_with(&path, no_env).active_workspace,
        "other"
    );

    // --workspace is an override too, on top of the environment's.
    let mut cfg = AppConfig::load_with(&path, env_of(&env));
    cfg.override_workspace("flag");
    assert_eq!(cfg.active_workspace, "flag");
    cfg.save_to(&path).unwrap();
    assert_eq!(
        AppConfig::load_with(&path, no_env).active_workspace,
        "other"
    );

    // Choosing the overridden name on purpose makes it the saved one.
    let mut cfg = AppConfig::load_with(&path, env_of(&env));
    cfg.set_active_workspace("ci");
    cfg.save_to(&path).unwrap();
    assert_eq!(AppConfig::load_with(&path, no_env).active_workspace, "ci");

    let mut cfg = AppConfig::load_with(&path, no_env);
    cfg.override_workspace("fresh");
    cfg.upsert_workspace(
        WorkspaceProfile {
            name: "fresh".into(),
            ..WorkspaceProfile::default()
        },
        true,
    );
    cfg.save_to(&path).unwrap();
    assert_eq!(
        AppConfig::load_with(&path, no_env).active_workspace,
        "fresh"
    );
}

#[test]
fn save_without_overrides_writes_every_field_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut cfg = AppConfig::load_with(&path, no_env);
    cfg.active_workspace = "home".into();
    cfg.cli_cache_ttl_secs = 12;
    cfg.save_to(&path).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        toml::to_string_pretty(&cfg).unwrap()
    );
    assert_eq!(AppConfig::load_with(&path, no_env), cfg);
}

#[test]
fn test_theme_preset_and_width_cycles() {
    let mut p = ThemePreset::Auto;
    for _ in 0..9 {
        p = p.next();
    }
    assert_eq!(p, ThemePreset::Auto);
    assert_eq!(PageWidthMode::Centered.toggle(), PageWidthMode::Full);
    assert_eq!(PageWidthMode::Full.toggle(), PageWidthMode::Centered);
}

#[test]
fn theme_name_persists_when_set_and_cli_override_does_not_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    // Legacy config without `theme_name` parses cleanly and omits `theme_name` on save.
    fs::write(&path, "theme = \"clean_dark\"\n").unwrap();
    let mut cfg = AppConfig::load_with(&path, no_env);
    assert_eq!(cfg.theme, ThemePreset::CleanDark);
    assert_eq!(cfg.theme_name, None);
    assert_eq!(cfg.theme_display_label(), "Clean Dark");

    // Session-only `--theme` override must not persist on save.
    cfg.override_theme("dracula");
    assert_eq!(cfg.theme_name.as_deref(), Some("dracula"));
    assert_eq!(cfg.theme_display_label(), "Dracula");
    cfg.save_to(&path).unwrap();
    let reloaded = AppConfig::load_with(&path, no_env);
    assert_eq!(reloaded.theme_name, None);
    assert!(!fs::read_to_string(&path).unwrap().contains("theme_name"));

    // Explicit `set_theme_name` persists cleanly and survives reload.
    let mut cfg = AppConfig::load_with(&path, env_of(&[("NOTION_THEME", "nord")]));
    assert_eq!(cfg.theme_name.as_deref(), Some("nord"));
    cfg.set_theme_name(Some("rose-pine".to_string()));
    cfg.save_to(&path).unwrap();
    let reloaded = AppConfig::load_with(&path, no_env);
    assert_eq!(reloaded.theme_name.as_deref(), Some("rose-pine"));
    assert_eq!(reloaded.theme_display_label(), "Rosé Pine");
}

#[test]
fn test_active_poll_ms_default_legacy_15000_and_explicit_preferences() {
    let def = AppConfig::default();
    assert_eq!(def.active_poll_ms, DEFAULT_ACTIVE_POLL_MS);
    assert_eq!(def.effective_active_poll_ms(), 5_000);
    assert_eq!(def.sync_poll_ms, 60_000);

    let dir = tempfile::tempdir().unwrap();
    let legacy_path = dir.path().join("legacy.toml");
    fs::write(
        &legacy_path,
        "active_poll_ms = 15000\nsync_poll_ms = 60000\n",
    )
    .unwrap();
    let legacy = AppConfig::load_from(&legacy_path).unwrap();
    assert_eq!(legacy.effective_active_poll_ms(), 5_000);
    assert_eq!(legacy.sync_poll_ms, 60_000);

    let custom_slow_path = dir.path().join("custom_slow.toml");
    fs::write(
        &custom_slow_path,
        "active_poll_ms = 20000\nsync_poll_ms = 90000\n",
    )
    .unwrap();
    let custom_slow = AppConfig::load_from(&custom_slow_path).unwrap();
    assert_eq!(custom_slow.effective_active_poll_ms(), 20_000);
    assert_eq!(custom_slow.sync_poll_ms, 90_000);

    let custom_fast_path = dir.path().join("custom_fast.toml");
    fs::write(&custom_fast_path, "active_poll_ms = 3000\n").unwrap();
    let custom_fast = AppConfig::load_from(&custom_fast_path).unwrap();
    assert_eq!(custom_fast.effective_active_poll_ms(), 3_000);

    let omitted_path = dir.path().join("omitted.toml");
    fs::write(&omitted_path, "notify = true\n").unwrap();
    let omitted = AppConfig::load_from(&omitted_path).unwrap();
    assert_eq!(omitted.effective_active_poll_ms(), 5_000);
}

#[test]
fn canonicalize_existing_ancestor_resolves_existing_prefix_and_keeps_missing_tail() {
    let dir = tempfile::tempdir().unwrap();
    let canonical_root = fs::canonicalize(dir.path()).unwrap();

    let existing_file = dir.path().join("exists.txt");
    fs::write(&existing_file, b"ok").unwrap();
    assert_eq!(
        canonicalize_existing_ancestor(&existing_file),
        canonical_root.join("exists.txt")
    );

    let nested_missing = dir.path().join("sub").join("deep").join("profile");
    assert_eq!(
        canonicalize_existing_ancestor(&nested_missing),
        canonical_root.join("sub").join("deep").join("profile")
    );

    let dotted = dir.path().join(".").join("sub").join("..").join("leaf");
    assert_eq!(
        canonicalize_existing_ancestor(&dotted),
        canonical_root.join("leaf")
    );
}

#[tokio::test]
async fn config_and_data_dir_expand_tilde() {
    let _lock = TEST_ENV_LOCK.lock().await;
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let _guard = EnvVarGuard::set(&[
        ("NOTION_CONFIG_DIR", Some("~/notion-test-cfg")),
        ("NOTION_DATA_DIR", Some("~/notion-test-data")),
    ]);
    assert_eq!(config_dir(), home.join("notion-test-cfg"));
    assert_eq!(data_dir(), home.join("notion-test-data"));
}

#[cfg(any(unix, windows))]
fn create_test_file_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(original, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(original, link)
    }
}

#[cfg(any(unix, windows))]
fn create_test_dir_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(original, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(original, link)
    }
}

#[test]
fn write_atomic_with_mode_hardens_symlinks() {
    use bitefoundry_auth::write_atomic_0600;
    use bitefoundry_runtime::write_atomic_config;

    let dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let real_file = target_dir.path().join("dotfiles-config.toml");
    fs::write(&real_file, b"old-config").unwrap();

    let link_cfg = dir.path().join("config.toml");
    match create_test_file_symlink(&real_file, &link_cfg) {
        Ok(()) => {}
        #[cfg(windows)]
        Err(err) if err.raw_os_error() == Some(1314) => {
            // Unprivileged Windows without Developer Mode cannot create symlinks.
            return;
        }
        Err(err) => panic!("failed to create test symlink: {err}"),
    }

    // Non-secret config write resolves target, updates it atomically, and preserves the symlink.
    write_atomic_config(&link_cfg, b"new-config").unwrap();
    assert!(fs::symlink_metadata(&link_cfg)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(&real_file).unwrap(), b"new-config");
    assert_eq!(fs::read(&link_cfg).unwrap(), b"new-config");

    // 0600 secret write refuses writing through any symlink (e.g. credentials.json).
    let secret_target = target_dir.path().join("real-creds.json");
    fs::write(&secret_target, b"original-secret").unwrap();
    let secret_link = dir.path().join("credentials.json");
    create_test_file_symlink(&secret_target, &secret_link).unwrap();
    let err = write_atomic_0600(&secret_link, b"overwritten").unwrap_err();
    assert!(
        err.to_string()
            .contains("Refusing to write sensitive file through symlink"),
        "unexpected error: {err}"
    );
    assert_eq!(fs::read(&secret_target).unwrap(), b"original-secret");

    // Dangling symlink errors for non-secret config writes.
    let dangling_link = dir.path().join("dangling.toml");
    create_test_file_symlink(
        &target_dir.path().join("does-not-exist.toml"),
        &dangling_link,
    )
    .unwrap();
    let dangling_err = write_atomic_config(&dangling_link, b"data").unwrap_err();
    assert!(
        dangling_err.to_string().contains("broken symlink"),
        "unexpected error: {dangling_err}"
    );

    // Directory symlink errors for non-secret config writes.
    let sub_dir = target_dir.path().join("real-dir");
    fs::create_dir(&sub_dir).unwrap();
    let dir_link = dir.path().join("dir-link.toml");
    create_test_dir_symlink(&sub_dir, &dir_link).unwrap();
    let dir_err = write_atomic_config(&dir_link, b"data").unwrap_err();
    assert!(
        dir_err.to_string().contains("directory"),
        "unexpected error: {dir_err}"
    );
}

#[test]
fn a_config_that_does_not_parse_is_reported_and_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    assert!(
        AppConfig::file_error(&path).is_none(),
        "a missing file is fine"
    );
    AppConfig::default().save_to(&path).unwrap();
    assert!(AppConfig::file_error(&path).is_none());

    fs::write(&path, "page_width = [").unwrap();
    assert!(AppConfig::file_error(&path).is_some());
    let loaded = AppConfig::load_with(&path, |_| None);
    let err = loaded.save_to(&path).unwrap_err();
    assert!(
        format!("{err:#}").contains("Not overwriting the config file"),
        "{err:#}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "page_width = [");
}
