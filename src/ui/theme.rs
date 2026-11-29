//! Semantic multi-depth color & style tokens for the Notion Terminal UI.
//!
//! Embeds [`bitefoundry_theme::SemanticStyles`] via `Deref` so all 29 core tokens and shared
//! Ratatui style helpers (`border_style`, `selection`, `muted_style`, `title`, `accent_style`,
//! `code_style`, `quote_style`) come directly from `bitefoundry-theme`, while keeping Notion's
//! curated palettes (`Clean Dark`, `Warm Paper`) and 10 canonical Notion property/callout colors.

use std::{ops::Deref, path::Path};

use bitefoundry_theme::{
    BrandAccent, NamedThemeResolution, SemanticStyles, TerminalColorTier, ThemeTokens,
};
use ratatui::style::{Color, Modifier, Style};

use crate::{config::ThemePreset, models::NotionColor};

/// Notion Warm Amber brand DNA (`#D9730D` light / `#F59E0B` dark), overlaid automatically
/// onto neutral transparent-canvas presets (`editorial-light`, `editorial-dark`, `default`)
/// via [`SemanticStyles::with_brand_accent`] while preserving colored presets verbatim.
pub const NOTION_BRAND: BrandAccent = BrandAccent {
    primary_light: Color::Rgb(217, 115, 13),   // #D9730D
    primary_dark: Color::Rgb(245, 158, 11),    // #F59E0B
    secondary_light: Color::Rgb(15, 123, 108), // #0F7B6C
    secondary_dark: Color::Rgb(77, 171, 154),  // #4DAB9A
    tertiary_light: Color::Rgb(105, 64, 165),  // #6940A5
    tertiary_dark: Color::Rgb(180, 142, 232),  // #B48EE8
    pill_fg_light: Color::Rgb(133, 76, 29),    // #854C1D
    pill_bg_light: Color::Rgb(250, 222, 201),  // #FADEC9
    pill_fg_dark: Color::Rgb(253, 211, 132),   // #FDD384
    pill_bg_dark: Color::Rgb(74, 48, 22),      // #4A3016
    pill_hover_fg_light: Color::Rgb(255, 255, 255),
    pill_hover_bg_light: Color::Rgb(217, 115, 13), // #D9730D
    pill_hover_fg_dark: Color::Rgb(25, 25, 25),    // #191919
    pill_hover_bg_dark: Color::Rgb(245, 158, 11),  // #F59E0B
    selected_fg_light: Color::Rgb(55, 53, 47),     // #37352F
    selected_bg_light: Color::Rgb(253, 236, 200),  // #FDECC8
    selected_fg_dark: Color::Rgb(254, 243, 199),   // #FEF3C7
    selected_bg_dark: Color::Rgb(68, 48, 24),      // #443018
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub styles: SemanticStyles,
    pub fg: Color,
    pub muted: Color,
}

impl Deref for Theme {
    type Target = SemanticStyles;

    fn deref(&self) -> &Self::Target {
        &self.styles
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::clean_dark()
    }
}

impl Theme {
    /// Maps a [`bitefoundry_theme::ThemeTokens`] palette into Notion's TUI [`Theme`],
    /// attaching [`NOTION_BRAND`] via [`SemanticStyles::with_brand_accent`].
    pub fn from_tokens(t: &ThemeTokens) -> Self {
        let styles = SemanticStyles::with_brand_accent(t.clone(), NOTION_BRAND);
        let fg = styles.fg_primary;
        let muted = styles.fg_muted;
        Self { styles, fg, muted }
    }

    /// Exports this [`Theme`] as [`bitefoundry_theme::ThemeTokens`] for shared widgets such as
    /// the live-preview Theme Picker modal.
    pub fn to_tokens(&self) -> ThemeTokens {
        self.styles.tokens().clone()
    }

    /// Resolves the active theme with precedence:
    /// `NO_COLOR` > `cli_override` > `theme_name` > legacy `preset` (`Theme::detect`).
    ///
    /// Built-in themes (14 palettes including `default` terminal inherit) and drop-in `.toml`
    /// user themes in `<shared>/bitefoundry/themes` and `<config_dir>/themes` are supported.
    pub fn resolve_theme(
        preset: ThemePreset,
        theme_name: Option<&str>,
        cli_override: Option<&str>,
        config_dir: &Path,
    ) -> Self {
        match bitefoundry_theme::resolve_named_theme(cli_override, theme_name, config_dir) {
            NamedThemeResolution::NoColor => Self::no_color(),
            NamedThemeResolution::Auto => Self::detect(ThemePreset::Auto),
            NamedThemeResolution::Resolved(tokens) => Self::from_tokens(&tokens),
            NamedThemeResolution::Unresolved => Self::detect(preset),
        }
    }

    pub fn detect(preset: ThemePreset) -> Self {
        if preset == ThemePreset::NoColor || bitefoundry_theme::is_no_color_env() {
            return Self::no_color();
        }
        match preset {
            ThemePreset::CleanDark => Self::clean_dark(),
            ThemePreset::WarmPaper => Self::warm_paper(),
            ThemePreset::TokyoNight => Self::tokyo_night(),
            ThemePreset::Catppuccin => Self::catppuccin(),
            ThemePreset::Nord => Self::nord(),
            ThemePreset::Ansi256 => Self::ansi256(),
            ThemePreset::Ansi16 => Self::ansi16(),
            ThemePreset::NoColor => Self::no_color(),
            ThemePreset::Auto => match bitefoundry_theme::detect_terminal_tier() {
                TerminalColorTier::TrueColor => Self::clean_dark(),
                TerminalColorTier::Ansi256 => Self::ansi256(),
                TerminalColorTier::Ansi16 => Self::ansi16(),
                TerminalColorTier::NoColor => Self::no_color(),
            },
        }
    }

    /// Notion Clean Dark palette (`#191919` canvas, `#202020` sidebar, `#2F2F2F` card).
    pub fn clean_dark() -> Self {
        let mut t = bitefoundry_theme::midnight_dark();
        let bg_selected = Color::Rgb(47, 52, 61);
        let fg_primary = Color::Rgb(235, 235, 232);
        let accent = Color::Rgb(82, 156, 202);
        let accent_soft = Color::Rgb(126, 189, 228);
        t.bg_canvas = Color::Rgb(25, 25, 25);
        t.bg_sidebar = Color::Rgb(32, 32, 32);
        t.bg_header = Color::Rgb(30, 30, 30);
        t.bg_composer = Color::Rgb(37, 37, 37);
        t.bg_elevated = Color::Rgb(40, 40, 40);
        t.bg_selected = bg_selected;
        t.bg_code = Color::Rgb(36, 36, 38);
        t.bg_card = Color::Rgb(37, 37, 37);
        t.fg_primary = fg_primary;
        t.fg_secondary = Color::Rgb(203, 202, 198);
        t.fg_muted = Color::Rgb(155, 154, 151);
        t.fg_subtle = Color::Rgb(84, 84, 82);
        t.accent = accent;
        t.accent_soft = accent_soft;
        t.success = Color::Rgb(77, 171, 154);
        t.warning = Color::Rgb(255, 163, 68);
        t.error = Color::Rgb(255, 115, 105);
        t.info = accent_soft;
        t.code_fg = Color::Rgb(235, 87, 87);
        t.border = Color::Rgb(55, 55, 55);
        t.border_focus = accent;
        t.selection_bg = bg_selected;
        t.selection_fg = fg_primary;
        t.divider = Color::Rgb(50, 50, 50);
        Self::from_tokens(&t)
    }

    /// Notion Warm Paper Light palette (`#FFFFFF` canvas, `#F7F6F3` sidebar, `#37352F` ink).
    pub fn warm_paper() -> Self {
        let mut t = bitefoundry_theme::warm_paper();
        let bg_selected = Color::Rgb(232, 238, 247);
        let fg_primary = Color::Rgb(55, 53, 47);
        let accent = Color::Rgb(35, 131, 226);
        let accent_soft = Color::Rgb(11, 110, 153);
        t.bg_canvas = Color::Rgb(255, 255, 255);
        t.bg_sidebar = Color::Rgb(247, 246, 243);
        t.bg_header = Color::Rgb(251, 251, 250);
        t.bg_composer = Color::Rgb(247, 246, 243);
        t.bg_elevated = Color::Rgb(244, 243, 239);
        t.bg_selected = bg_selected;
        t.bg_code = Color::Rgb(241, 241, 239);
        t.bg_card = Color::Rgb(247, 246, 243);
        t.fg_primary = fg_primary;
        t.fg_secondary = Color::Rgb(79, 77, 71);
        t.fg_muted = Color::Rgb(120, 119, 116);
        t.fg_subtle = Color::Rgb(204, 202, 197);
        t.accent = accent;
        t.accent_soft = accent_soft;
        t.success = Color::Rgb(15, 123, 108);
        t.warning = Color::Rgb(217, 115, 13);
        t.error = Color::Rgb(224, 62, 62);
        t.info = accent_soft;
        t.code_fg = Color::Rgb(235, 87, 87);
        t.border = Color::Rgb(225, 224, 220);
        t.border_focus = accent;
        t.selection_bg = bg_selected;
        t.selection_fg = fg_primary;
        t.divider = Color::Rgb(233, 233, 231);
        Self::from_tokens(&t)
    }

    pub fn tokyo_night() -> Self {
        let mut t = bitefoundry_theme::tokyo_night();
        t.success = Color::Rgb(115, 218, 202);
        Self::from_tokens(&t)
    }

    pub fn catppuccin() -> Self {
        let mut t = bitefoundry_theme::catppuccin_mocha();
        t.bg_elevated = Color::Rgb(49, 50, 68);
        t.accent = Color::Rgb(137, 180, 250);
        t.accent_soft = Color::Rgb(148, 226, 213);
        t.border_focus = t.accent;
        Self::from_tokens(&t)
    }

    pub fn nord() -> Self {
        Self::from_tokens(&bitefoundry_theme::nord())
    }

    pub fn ansi256() -> Self {
        let mut t = bitefoundry_theme::ansi256();
        t.bg_composer = Color::Indexed(235);
        t.accent = Color::Indexed(74);
        t.code_fg = Color::Indexed(209);
        t.border_focus = t.accent;
        Self::from_tokens(&t)
    }

    pub fn ansi16() -> Self {
        Self::from_tokens(&bitefoundry_theme::ansi16())
    }

    pub fn no_color() -> Self {
        Self::from_tokens(&bitefoundry_theme::no_color())
    }

    /// Maps Notion's 10 canonical semantic colors to tinted pill `(fg, bg)` styles for Status/Select/Multi-Select tags.
    pub fn notion_pill_style(&self, color: NotionColor) -> Style {
        if self.no_color {
            return Style::default().add_modifier(Modifier::BOLD);
        }
        if self.ansi16_only {
            let fg = match color {
                NotionColor::Gray => Color::Gray,
                NotionColor::Brown | NotionColor::Orange | NotionColor::Yellow => Color::Yellow,
                NotionColor::Green => Color::Green,
                NotionColor::Blue => Color::Cyan,
                NotionColor::Purple | NotionColor::Pink => Color::Magenta,
                NotionColor::Red => Color::Red,
                NotionColor::Default => Color::White,
            };
            return Style::default().fg(fg).add_modifier(Modifier::BOLD);
        }
        let (fg, bg) = if self.is_light {
            match color {
                NotionColor::Gray => (Color::Rgb(80, 78, 74), Color::Rgb(227, 226, 224)),
                NotionColor::Brown => (Color::Rgb(100, 71, 58), Color::Rgb(238, 224, 218)),
                NotionColor::Orange => (Color::Rgb(133, 76, 29), Color::Rgb(250, 222, 201)),
                NotionColor::Yellow => (Color::Rgb(129, 98, 12), Color::Rgb(253, 236, 200)),
                NotionColor::Green => (Color::Rgb(28, 102, 74), Color::Rgb(219, 237, 219)),
                NotionColor::Blue => (Color::Rgb(24, 83, 134), Color::Rgb(211, 229, 239)),
                NotionColor::Purple => (Color::Rgb(73, 47, 100), Color::Rgb(232, 222, 238)),
                NotionColor::Pink => (Color::Rgb(105, 49, 76), Color::Rgb(245, 224, 233)),
                NotionColor::Red => (Color::Rgb(135, 36, 36), Color::Rgb(255, 226, 221)),
                NotionColor::Default => (self.fg_primary, self.bg_elevated),
            }
        } else {
            match color {
                NotionColor::Gray => (Color::Rgb(212, 212, 210), Color::Rgb(66, 66, 66)),
                NotionColor::Brown => (Color::Rgb(212, 168, 140), Color::Rgb(74, 52, 42)),
                NotionColor::Orange => (Color::Rgb(255, 179, 102), Color::Rgb(92, 58, 28)),
                NotionColor::Yellow => (Color::Rgb(247, 212, 105), Color::Rgb(86, 70, 28)),
                NotionColor::Green => (Color::Rgb(118, 212, 172), Color::Rgb(35, 74, 59)),
                NotionColor::Blue => (Color::Rgb(126, 192, 240), Color::Rgb(32, 65, 92)),
                NotionColor::Purple => (Color::Rgb(192, 158, 242), Color::Rgb(65, 47, 94)),
                NotionColor::Pink => (Color::Rgb(240, 146, 192), Color::Rgb(89, 43, 66)),
                NotionColor::Red => (Color::Rgb(255, 138, 128), Color::Rgb(94, 41, 38)),
                NotionColor::Default => (self.fg_primary, self.bg_elevated),
            }
        };
        self.styles.pill_style(fg, bg)
    }

    pub fn notion_text_color(&self, color: NotionColor) -> Color {
        if self.no_color {
            return Color::Reset;
        }
        match color {
            NotionColor::Default => self.fg_primary,
            NotionColor::Gray => self.fg_muted,
            NotionColor::Brown => Color::Rgb(186, 133, 111),
            NotionColor::Orange => Color::Rgb(255, 163, 68),
            NotionColor::Yellow => Color::Rgb(235, 198, 72),
            NotionColor::Green => self.success,
            NotionColor::Blue => self.accent,
            NotionColor::Purple => Color::Rgb(180, 142, 232),
            NotionColor::Pink => Color::Rgb(230, 128, 178),
            NotionColor::Red => self.error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_5_curated_palettes_and_10_notion_colors_render() {
        for preset in [
            ThemePreset::CleanDark,
            ThemePreset::WarmPaper,
            ThemePreset::TokyoNight,
            ThemePreset::Catppuccin,
            ThemePreset::Nord,
            ThemePreset::Ansi256,
            ThemePreset::Ansi16,
            ThemePreset::NoColor,
        ] {
            let t = Theme::detect(preset);
            for c in [
                NotionColor::Default,
                NotionColor::Gray,
                NotionColor::Brown,
                NotionColor::Orange,
                NotionColor::Yellow,
                NotionColor::Green,
                NotionColor::Blue,
                NotionColor::Purple,
                NotionColor::Pink,
                NotionColor::Red,
            ] {
                let _ = t.notion_pill_style(c);
                let _ = t.notion_text_color(c);
            }
        }
    }

    #[test]
    fn from_tokens_and_to_tokens_cover_all_16_builtins_and_notion_brand_dna() {
        let catalog = bitefoundry_theme::discover_themes(&[]);
        assert_eq!(catalog.len(), 16);

        for entry in catalog.entries() {
            let theme = Theme::from_tokens(&entry.tokens);
            assert_eq!(theme.brand_accent(), Some(&NOTION_BRAND));
            assert_eq!(theme.is_light, entry.tokens.is_light);
            assert_eq!(theme.no_color, entry.tokens.no_color);
            assert_eq!(theme.ansi16_only, entry.tokens.ansi16_only);
            assert_eq!(theme.bg_canvas, entry.tokens.bg_canvas);
            assert_eq!(theme.bg_sidebar, entry.tokens.bg_sidebar);
            assert_eq!(theme.fg_primary, entry.tokens.fg_primary);

            let expected = entry.tokens.with_brand_accent(&NOTION_BRAND, true);
            assert_eq!(theme.accent, expected.accent);
            assert_eq!(theme.to_tokens(), expected);
        }

        // Neutral editorial presets pick up Notion Warm Amber BrandAccent (#D9730D / #F59E0B).
        let ed_light = Theme::from_tokens(&bitefoundry_theme::editorial_light());
        assert_eq!(ed_light.accent, Color::Rgb(217, 115, 13));
        assert_eq!(ed_light.border_focus, Color::Rgb(217, 115, 13));
        let ed_dark = Theme::from_tokens(&bitefoundry_theme::editorial_dark());
        assert_eq!(ed_dark.accent, Color::Rgb(245, 158, 11));
        assert_eq!(ed_dark.border_focus, Color::Rgb(245, 158, 11));

        let term = Theme::from_tokens(&bitefoundry_theme::terminal_default());
        assert!(!term.no_color);
        assert_eq!(term.bg_canvas, Color::Reset);
        assert_eq!(term.bg_sidebar, Color::Reset);
        assert_eq!(term.fg_primary, Color::Reset);
        assert_eq!(term.accent, NOTION_BRAND.primary_dark);
    }

    #[tokio::test]
    async fn resolve_theme_handles_builtin_default_custom_toml_cli_override_and_no_color() {
        let _lock = crate::config::TEST_ENV_LOCK.lock().await;
        let _clear_no_color = crate::config::EnvVarGuard::set(&[("NO_COLOR", None)]);

        let dir = tempfile::tempdir().unwrap();
        let themes_dir = dir.path().join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();
        std::fs::write(
            themes_dir.join("acme-notion-custom.toml"),
            "name = \"Acme Notion\"\nbase = \"nord\"\naccent = \"#ff44aa\"\nbg_canvas = \"#101218\"\n",
        )
        .unwrap();

        // 1. Legacy preset preserved byte-for-byte when theme_name and cli_override are None.
        let legacy = Theme::resolve_theme(ThemePreset::CleanDark, None, None, dir.path());
        assert_eq!(legacy, Theme::clean_dark());

        // 2. Built-in theme by name (dracula).
        let dracula =
            Theme::resolve_theme(ThemePreset::CleanDark, Some("dracula"), None, dir.path());
        assert_eq!(dracula, Theme::from_tokens(&bitefoundry_theme::dracula()));

        // 3. Terminal Inherit (`default`) keeps canvas/sidebar/primary fg as Color::Reset.
        let inherited =
            Theme::resolve_theme(ThemePreset::CleanDark, Some("default"), None, dir.path());
        assert!(!inherited.no_color);
        assert_eq!(inherited.bg_canvas, Color::Reset);
        assert_eq!(inherited.bg_sidebar, Color::Reset);
        assert_eq!(inherited.fg_primary, Color::Reset);

        // 4. Custom drop-in `.toml` theme from `<config_dir>/themes/`.
        let custom = Theme::resolve_theme(
            ThemePreset::CleanDark,
            Some("acme-notion-custom"),
            None,
            dir.path(),
        );
        assert_eq!(custom.accent, Color::Rgb(255, 68, 170));
        assert_eq!(custom.bg_canvas, Color::Rgb(16, 18, 24));

        // 5. CLI `--theme` override wins over config `theme_name` and `preset`.
        let overridden = Theme::resolve_theme(
            ThemePreset::WarmPaper,
            Some("dracula"),
            Some("rose-pine"),
            dir.path(),
        );
        assert_eq!(
            overridden,
            Theme::from_tokens(&bitefoundry_theme::rose_pine())
        );

        // 6. `NO_COLOR` wins over everything.
        let _set_no_color = crate::config::EnvVarGuard::set(&[("NO_COLOR", Some("1"))]);
        let mono = Theme::resolve_theme(
            ThemePreset::CleanDark,
            Some("dracula"),
            Some("rose-pine"),
            dir.path(),
        );
        assert!(mono.no_color);
        assert_eq!(mono, Theme::no_color());
    }
}
