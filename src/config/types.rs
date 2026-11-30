use serde::{Deserialize, Serialize};

pub use bitefoundry_media::ImageProtocolPreference;

/// TUI page canvas horizontal width mode (`Centered` editorial measure vs `Full` width).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageWidthMode {
    #[default]
    Centered,
    Full,
}

impl PageWidthMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Centered => Self::Full,
            Self::Full => Self::Centered,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Centered => "Centered",
            Self::Full => "Full",
        }
    }
}

/// List density mode in TUI (`Cozy` default vs `Compact`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DensityMode {
    #[default]
    Cozy,
    Compact,
}

impl DensityMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Cozy => Self::Compact,
            Self::Compact => Self::Cozy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cozy => "Cozy",
            Self::Compact => "Compact",
        }
    }
}

/// Terminal color theme preset (`Auto` detects `NO_COLOR`, `COLORTERM`, and `TERM`).
/// Includes 5 curated Notion-inspired truecolor palettes plus ANSI/NoColor modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Auto,
    #[serde(alias = "dark", alias = "clean-dark")]
    CleanDark,
    #[serde(alias = "light", alias = "warm-paper")]
    WarmPaper,
    #[serde(alias = "tokyo-night")]
    TokyoNight,
    Catppuccin,
    Nord,
    Ansi256,
    Ansi16,
    NoColor,
}

impl ThemePreset {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::CleanDark,
            Self::CleanDark => Self::WarmPaper,
            Self::WarmPaper => Self::TokyoNight,
            Self::TokyoNight => Self::Catppuccin,
            Self::Catppuccin => Self::Nord,
            Self::Nord => Self::Ansi256,
            Self::Ansi256 => Self::Ansi16,
            Self::Ansi16 => Self::NoColor,
            Self::NoColor => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::CleanDark => "Clean Dark",
            Self::WarmPaper => "Warm Paper",
            Self::TokyoNight => "Tokyo Night",
            Self::Catppuccin => "Catppuccin",
            Self::Nord => "Nord",
            Self::Ansi256 => "ANSI 256",
            Self::Ansi16 => "ANSI 16",
            Self::NoColor => "No Color",
        }
    }

    pub fn canonical_id(self) -> &'static str {
        match self {
            Self::Auto | Self::CleanDark => "midnight-dark",
            Self::WarmPaper => "warm-paper",
            Self::TokyoNight => "tokyo-night",
            Self::Catppuccin => "catppuccin-mocha",
            Self::Nord => "nord",
            Self::Ansi256 => "ansi256",
            Self::Ansi16 => "ansi16",
            Self::NoColor => "no-color",
        }
    }
}

/// Named workspace profile stored in `config.toml` (secrets live in OS keyring / `credentials.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkspaceProfile {
    /// Local profile slug (e.g. `"default"`, `"work"`, `"personal"`).
    pub name: String,
    /// Notion workspace ID (from OAuth or bot metadata, falls back to profile name).
    pub workspace_id: String,
    /// Human-readable Notion workspace name.
    pub workspace_name: String,
    /// Optional workspace emoji/icon.
    pub workspace_icon: Option<String>,
    /// Bot user ID returned by `/v1/users/me` or OAuth token exchange.
    pub bot_id: Option<String>,
    /// Bot display name.
    pub bot_name: Option<String>,
    /// `"integration"` or `"oauth"`.
    pub auth_mode: String,
    /// Optional per-workspace Notion API base URL override.
    pub api_base_url: Option<String>,
}

impl WorkspaceProfile {
    pub fn display_name(&self) -> &str {
        if !self.workspace_name.trim().is_empty() {
            &self.workspace_name
        } else {
            &self.name
        }
    }

    pub fn effective_workspace_id(&self) -> &str {
        if !self.workspace_id.trim().is_empty() {
            &self.workspace_id
        } else if !self.name.trim().is_empty() {
            &self.name
        } else {
            "default"
        }
    }
}
