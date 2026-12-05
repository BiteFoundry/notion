use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use bitefoundry_runtime::write_atomic_config;
use serde::{Deserialize, Serialize};

use super::{
    config_file_path, default_download_dir, expand_tilde, DensityMode, ImageProtocolPreference,
    PageWidthMode, ThemePreset, WorkspaceProfile, DEFAULT_ACTIVE_POLL_MS, DEFAULT_GITHUB_REPO,
    DEFAULT_NOTION_API_BASE_URL, DEFAULT_SYNC_POLL_MS, LEGACY_DEFAULT_ACTIVE_POLL_MS,
};

/// A field value that came from an environment variable or a command-line flag, kept next to
/// the value the config file holds so that saving does not write the override into the file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Overridden<T> {
    applied: T,
    persisted: T,
}

impl<T: Clone + PartialEq> Overridden<T> {
    /// Replaces `field` with `applied` and remembers what the file held.
    fn apply(slot: &mut Option<Self>, field: &mut T, applied: T) {
        // A second override of the same field keeps the first persisted value.
        let persisted = match slot.take() {
            Some(earlier) if earlier.applied == *field => earlier.persisted,
            _ => field.clone(),
        };
        *field = applied.clone();
        *slot = Some(Self { applied, persisted });
    }

    /// Puts the file's value back unless the field was changed after the override.
    fn restore(slot: &Option<Self>, field: &mut T) {
        if let Some(overridden) = slot {
            if *field == overridden.applied {
                *field = overridden.persisted.clone();
            }
        }
    }
}

/// Per-run overrides of [`AppConfig`] fields. Never written to the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransientOverrides {
    active_workspace: Option<Overridden<String>>,
    api_base_url: Option<Overridden<String>>,
    oauth_client_id: Option<Overridden<String>>,
    github_repo: Option<Overridden<String>>,
    cli_cache_ttl_secs: Option<Overridden<u64>>,
    auto_daemon: Option<Overridden<bool>>,
    image_protocol: Option<Overridden<ImageProtocolPreference>>,
    theme_name: Option<Overridden<Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default = "AppConfig::file_defaults")]
pub struct AppConfig {
    /// Active workspace profile slug.
    pub active_workspace: String,
    /// Multi-workspace profile registry.
    pub workspaces: Vec<WorkspaceProfile>,
    /// Base URL for Notion REST API v1 (overridable via `NOTION_API_BASE_URL` for mock E2E tests).
    pub api_base_url: String,
    /// Optional Public OAuth 2.0 client ID.
    pub oauth_client_id: String,
    /// GitHub `owner/repo` used by `notion update`.
    pub github_repo: String,
    /// Enable desktop toast/bell notifications in TUI.
    pub notify: bool,
    /// Show left workspace sidebar in wide/medium layout.
    pub show_sidebar: bool,
    /// Editorial centered measure (`centered`) vs full width (`full`).
    pub page_width: PageWidthMode,
    /// Render inline image thumbnails directly inside Notion page canvas.
    pub inline_images: bool,
    /// Show inline hyperlink `[href]` URLs next to link text in Notion page canvas (toggleable with `h`).
    pub show_inline_hrefs: bool,
    /// Preferred terminal image rendering protocol (`auto`, `kitty`, `iterm2`, `sixel`, `halfblock`).
    pub image_protocol: ImageProtocolPreference,
    /// Custom download directory. Empty defaults to `Downloads/notion`.
    pub download_dir: String,
    /// Active page/database refresh poll interval (ms) in TUI.
    pub active_poll_ms: u64,
    /// Background workspace tree sync interval (ms).
    pub sync_poll_ms: u64,
    /// CLI local cache TTL in seconds (`NOTION_CLI_CACHE_SECS`, default `0`).
    pub cli_cache_ttl_secs: u64,
    /// Automatically start and attach to the lightweight background sync daemon (`NOTION_AUTO_DAEMON=1|true`).
    pub auto_daemon: bool,
    /// TUI list density (`cozy` or `compact`).
    pub density: DensityMode,
    /// TUI color theme preset.
    pub theme: ThemePreset,
    /// Named `bitefoundry-theme` ID (`default`, `midnight-dark`, `catppuccin-mocha`,
    /// `dracula`, or a custom `.toml` theme stem). Takes precedence over `theme` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_name: Option<String>,
    /// Values overridden for this run by environment variables, `--workspace`, or `--theme`.
    #[doc(hidden)]
    #[serde(skip)]
    pub transient: TransientOverrides,
}

impl Default for AppConfig {
    /// The defaults with the process environment's overrides applied, as [`AppConfig::load`]
    /// gives when there is no config file.
    fn default() -> Self {
        let mut cfg = Self::file_defaults();
        cfg.apply_env(&process_env);
        cfg
    }
}

impl AppConfig {
    /// The value of every field a config file does not set. Reads no environment variable.
    fn file_defaults() -> Self {
        Self {
            active_workspace: "default".to_string(),
            workspaces: Vec::new(),
            api_base_url: DEFAULT_NOTION_API_BASE_URL.to_string(),
            oauth_client_id: String::new(),
            github_repo: DEFAULT_GITHUB_REPO.to_string(),
            notify: true,
            show_sidebar: true,
            page_width: PageWidthMode::Centered,
            inline_images: true,
            show_inline_hrefs: false,
            image_protocol: ImageProtocolPreference::default(),
            download_dir: String::new(),
            active_poll_ms: DEFAULT_ACTIVE_POLL_MS,
            sync_poll_ms: DEFAULT_SYNC_POLL_MS,
            cli_cache_ttl_secs: 0,
            auto_daemon: false,
            density: DensityMode::default(),
            theme: ThemePreset::default(),
            theme_name: None,
            transient: TransientOverrides::default(),
        }
    }

    /// Loads the config file and applies the environment's overrides for this run.
    pub fn load() -> Self {
        Self::load_with(&config_file_path(), process_env)
    }

    /// [`AppConfig::load`] with the file and the environment reader given. A file that is
    /// missing or does not parse counts as empty; the overrides apply either way. A file that
    /// does not parse is reported on stderr and [`AppConfig::save_to`] will not replace it.
    pub fn load_with(path: &Path, env: impl Fn(&str) -> Option<String>) -> Self {
        let mut cfg = Self::load_from(path).unwrap_or_else(|err| {
            if path.exists() {
                eprintln!("Warning: {err:#}. Using defaults until the file is fixed.");
            }
            Self::file_defaults()
        });
        cfg.apply_env(&env);
        cfg
    }

    fn apply_env(&mut self, env: &dyn Fn(&str) -> Option<String>) {
        let non_empty = |key: &str| {
            env(key)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let transient = &mut self.transient;
        if let Some(ws) = non_empty("NOTION_WORKSPACE") {
            Overridden::apply(
                &mut transient.active_workspace,
                &mut self.active_workspace,
                ws,
            );
        }
        if let Some(url) = non_empty("NOTION_API_BASE_URL") {
            Overridden::apply(&mut transient.api_base_url, &mut self.api_base_url, url);
        }
        if let Some(cid) = non_empty("NOTION_OAUTH_CLIENT_ID") {
            Overridden::apply(
                &mut transient.oauth_client_id,
                &mut self.oauth_client_id,
                cid,
            );
        }
        if let Some(repo) = non_empty("NOTION_GITHUB_REPO") {
            Overridden::apply(&mut transient.github_repo, &mut self.github_repo, repo);
        }
        if let Some(ttl) = env("NOTION_CLI_CACHE_SECS").and_then(|s| s.trim().parse::<u64>().ok()) {
            Overridden::apply(
                &mut transient.cli_cache_ttl_secs,
                &mut self.cli_cache_ttl_secs,
                ttl,
            );
        }
        if let Some(auto) = env("NOTION_AUTO_DAEMON").and_then(|s| parse_env_bool(&s)) {
            Overridden::apply(&mut transient.auto_daemon, &mut self.auto_daemon, auto);
        }
        if let Some(proto) =
            non_empty("NOTION_IMAGE_PROTOCOL").and_then(|s| ImageProtocolPreference::parse_str(&s))
        {
            Overridden::apply(
                &mut transient.image_protocol,
                &mut self.image_protocol,
                proto,
            );
        }
        if let Some(theme) = non_empty("NOTION_THEME").or_else(|| non_empty("BITEFOUNDRY_THEME")) {
            Overridden::apply(&mut transient.theme_name, &mut self.theme_name, Some(theme));
        }
    }

    /// Uses `name` as the theme for this run only (`--theme`). Saving the config
    /// keeps the file's own `theme_name`.
    pub fn override_theme(&mut self, name: impl Into<String>) {
        Overridden::apply(
            &mut self.transient.theme_name,
            &mut self.theme_name,
            Some(name.into()),
        );
    }

    /// Makes `name` the persisted theme name: the next save writes it, even when it matches
    /// a run-only `--theme` or env override.
    pub fn set_theme_name(&mut self, name: Option<String>) {
        self.theme_name = name;
        self.transient.theme_name = None;
    }

    /// Effective theme identifier for pre-selecting the Theme Picker.
    pub fn effective_theme_id(&self) -> String {
        if let Some(name) = self
            .theme_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return name.to_string();
        }
        self.theme.canonical_id().to_string()
    }

    /// Display label for the active theme (used in Settings).
    /// When `theme_name` is unset, returns the existing `ThemePreset::label()` verbatim.
    pub fn theme_display_label(&self) -> String {
        if let Some(name) = self
            .theme_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let canonical = bitefoundry_theme::resolve_builtin_alias(name);
            if let Some(spec) = bitefoundry_theme::BUILTIN_THEMES
                .iter()
                .find(|spec| spec.id == canonical)
            {
                return spec.label.to_string();
            }
            return name.to_string();
        }
        self.theme.label().to_string()
    }

    /// Uses `name` as the active workspace for this run only (`--workspace`). Saving the config
    /// keeps the file's own active workspace.
    pub fn override_workspace(&mut self, name: impl Into<String>) {
        Overridden::apply(
            &mut self.transient.active_workspace,
            &mut self.active_workspace,
            name.into(),
        );
    }

    /// Makes `name` the active workspace for good: the next save writes it, even when it is
    /// the same name a run-only override gave.
    pub fn set_active_workspace(&mut self, name: impl Into<String>) {
        self.active_workspace = name.into();
        self.transient.active_workspace = None;
    }

    /// The config as the file should hold it: overridden fields are back at the file's value
    /// unless they were changed after the override.
    fn persisted(&self) -> Self {
        let mut cfg = self.clone();
        let t = &self.transient;
        Overridden::restore(&t.active_workspace, &mut cfg.active_workspace);
        Overridden::restore(&t.api_base_url, &mut cfg.api_base_url);
        Overridden::restore(&t.oauth_client_id, &mut cfg.oauth_client_id);
        Overridden::restore(&t.github_repo, &mut cfg.github_repo);
        Overridden::restore(&t.cli_cache_ttl_secs, &mut cfg.cli_cache_ttl_secs);
        Overridden::restore(&t.auto_daemon, &mut cfg.auto_daemon);
        Overridden::restore(&t.image_protocol, &mut cfg.image_protocol);
        Overridden::restore(&t.theme_name, &mut cfg.theme_name);
        cfg
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file: {}", path.display()))?;
        toml::from_str(&raw)
            .with_context(|| format!("Failed to parse config file: {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        #[cfg(test)]
        if std::env::var_os("NOTION_CONFIG_DIR").is_none() {
            return Ok(());
        }
        self.save_to(&config_file_path())
    }

    /// Why an existing config file cannot be loaded; `None` when it parses or is absent.
    pub fn file_error(path: &Path) -> Option<anyhow::Error> {
        path.exists().then(|| Self::load_from(path).err()).flatten()
    }

    /// Writes the config, but never over a file that does not parse: that would replace the
    /// user's profiles and settings with defaults.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(err) = Self::file_error(path) {
            return Err(err.context("Not overwriting the config file; fix or move it first"));
        }
        let raw =
            toml::to_string_pretty(&self.persisted()).context("Failed to serialize config")?;
        write_atomic_config(path, raw.as_bytes())
            .with_context(|| format!("Failed to save config file: {}", path.display()))
    }

    pub fn resolved_download_dir(&self) -> PathBuf {
        if self.download_dir.trim().is_empty() {
            default_download_dir()
        } else {
            expand_tilde(self.download_dir.trim())
        }
    }

    /// Resolves the effective active page/database poll interval in milliseconds.
    /// Profiles saved with the legacy v0.1.1 default (`15_000` ms) automatically receive
    /// the new `5_000` ms default; any other explicit user value is preserved.
    pub fn effective_active_poll_ms(&self) -> u64 {
        if self.active_poll_ms == LEGACY_DEFAULT_ACTIVE_POLL_MS {
            DEFAULT_ACTIVE_POLL_MS
        } else {
            self.active_poll_ms
        }
    }

    /// Resolves the active workspace profile name (`override_name` -> `active_workspace` -> `"default"`).
    pub fn effective_workspace_name(&self, override_name: Option<&str>) -> String {
        if let Some(name) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
            return name.to_string();
        }
        let active = self.active_workspace.trim();
        if !active.is_empty() {
            active.to_string()
        } else if let Some(first) = self.workspaces.first() {
            first.name.clone()
        } else {
            "default".to_string()
        }
    }

    pub fn find_workspace(&self, name_or_id: &str) -> Option<&WorkspaceProfile> {
        let needle = name_or_id.trim();
        if needle.is_empty() {
            return None;
        }
        self.workspaces.iter().find(|w| {
            w.name.eq_ignore_ascii_case(needle)
                || w.workspace_id.eq_ignore_ascii_case(needle)
                || w.workspace_name.eq_ignore_ascii_case(needle)
        })
    }

    pub fn active_profile(&self) -> Option<&WorkspaceProfile> {
        let name = self.effective_workspace_name(None);
        self.find_workspace(&name)
            .or_else(|| self.workspaces.first())
    }

    pub fn upsert_workspace(&mut self, profile: WorkspaceProfile, make_active: bool) {
        if let Some(existing) = self
            .workspaces
            .iter_mut()
            .find(|w| w.name.eq_ignore_ascii_case(&profile.name))
        {
            *existing = profile.clone();
        } else {
            self.workspaces.push(profile.clone());
        }
        if make_active || self.active_workspace.trim().is_empty() {
            self.set_active_workspace(profile.name);
        }
    }

    pub fn remove_workspace(&mut self, name: &str) -> bool {
        let before = self.workspaces.len();
        self.workspaces
            .retain(|w| !w.name.eq_ignore_ascii_case(name.trim()));
        if self.active_workspace.eq_ignore_ascii_case(name.trim()) {
            let next = self
                .workspaces
                .first()
                .map(|w| w.name.clone())
                .unwrap_or_else(|| "default".to_string());
            self.set_active_workspace(next);
        }
        self.workspaces.len() != before
    }

    pub fn effective_api_base_url(&self) -> String {
        if let Some(env_url) = first_non_empty_env(&["NOTION_API_BASE_URL"]) {
            return env_url;
        }
        if let Some(prof) = self.active_profile() {
            if let Some(ref url) = prof.api_base_url {
                if !url.trim().is_empty() {
                    return url.trim().to_string();
                }
            }
        }
        if self.api_base_url.trim().is_empty() {
            DEFAULT_NOTION_API_BASE_URL.to_string()
        } else {
            self.api_base_url.trim().to_string()
        }
    }
}

fn process_env(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

fn first_non_empty_env(keys: &[&str]) -> Option<String> {
    for &key in keys {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_env_bool(input: &str) -> Option<bool> {
    match input.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}
