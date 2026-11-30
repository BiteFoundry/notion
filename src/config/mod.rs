//! Application configuration, multi-workspace profile registry (`config.toml`), local paths, and drafts.

mod app_config;
mod paths;
mod types;

#[cfg(test)]
mod tests;

pub const APP_DIR_NAME: &str = "notion-cli";
pub const KEYRING_SERVICE_NAME: &str = "notion-cli";
pub const DEFAULT_NOTION_API_BASE_URL: &str = "https://api.notion.com/v1";
pub const NOTION_API_VERSION: &str = "2022-06-28";
pub const DEFAULT_GITHUB_REPO: &str = "BiteFoundry/notion";
pub const DEFAULT_SERVE_PORT: u16 = 8791;
pub const DEFAULT_ACTIVE_POLL_MS: u64 = 5_000;
pub const LEGACY_DEFAULT_ACTIVE_POLL_MS: u64 = 15_000;
pub const DEFAULT_SYNC_POLL_MS: u64 = 60_000;

pub use app_config::{AppConfig, TransientOverrides};
pub(crate) use paths::expand_tilde;
pub use paths::{
    canonicalize_existing_ancestor, config_dir, config_file_path, credential_fallback_path,
    data_dir, db_path, default_download_dir, drafts_path, ensure_parent, media_cache_dir,
    write_atomic, write_atomic_0600, DraftStore,
};
pub use types::{
    DensityMode, ImageProtocolPreference, PageWidthMode, ThemePreset, WorkspaceProfile,
};

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
pub(crate) struct EnvVarGuard {
    saved: Vec<(&'static str, Option<String>)>,
}

#[cfg(test)]
impl EnvVarGuard {
    pub(crate) fn set(vars: &[(&'static str, Option<&str>)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(key, val) in vars {
            saved.push((key, std::env::var(key).ok()));
            match val {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        Self { saved }
    }
}

#[cfg(test)]
impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        for (key, orig) in self.saved.drain(..) {
            match orig {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}
