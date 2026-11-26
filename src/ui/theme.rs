//! Colors. The default palette uses the terminal's ANSI colors, so Kanso
//! follows whatever theme the terminal has. On Omarchy the active theme's
//! `colors.toml` is used instead, and reloaded when the theme changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::SystemTime;

use ratatui::style::{Color, Modifier, Style};

use crate::domain::StatusCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub accent: Color,
    /// Text drawn on an accent background.
    pub on_accent: Color,
    pub text: Color,
    /// De-emphasised text: hints, metadata, placeholders.
    pub dim: Color,
    /// Borders of unfocused elements.
    pub border: Color,
    /// Border of a selected card in a column that does not have focus.
    pub selected_border: Color,
    pub red: Color,
    pub green: Color,
    pub blue: Color,
    pub magenta: Color,
    pub cyan: Color,
    /// Slightly raised background, for code blocks.
    pub surface: Color,
}

impl Theme {
    pub const TERMINAL: Self = Self {
        accent: Color::Cyan,
        on_accent: Color::Black,
        text: Color::Reset,
        dim: Color::DarkGray,
        border: Color::DarkGray,
        selected_border: Color::Gray,
        red: Color::Red,
        green: Color::Green,
        blue: Color::Blue,
        magenta: Color::Magenta,
        cyan: Color::Cyan,
        // The terminal's own background: code blocks then rely on their bar.
        surface: Color::Reset,
    };

    /// Builds a theme from Omarchy's `colors.toml` keys. Keys a theme leaves
    /// out keep the terminal palette's color for that role.
    pub fn from_omarchy(colors: &HashMap<String, String>) -> Self {
        let get = |key: &str, fallback: Color| {
            colors
                .get(key)
                .and_then(|v| parse_hex(v))
                .unwrap_or(fallback)
        };
        let base = Self::TERMINAL;
        Self {
            accent: get("accent", base.accent),
            on_accent: get("background", base.on_accent),
            text: get("foreground", base.text),
            dim: get("dark_foreground", base.dim),
            border: get("muted", base.border),
            selected_border: get("foreground", base.selected_border),
            red: get("red", base.red),
            green: get("green", base.green),
            blue: get("blue", base.blue),
            magenta: get("magenta", base.magenta),
            cyan: get("cyan", base.cyan),
            surface: get("lighter_background", base.surface),
        }
    }
}

static CURRENT: RwLock<Theme> = RwLock::new(Theme::TERMINAL);

/// Rendering reads the theme from here rather than from app state, so every
/// widget (board, wizard, modals) picks up a theme switch without plumbing.
pub fn current() -> Theme {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

pub fn set(theme: Theme) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = theme;
}

pub fn accent() -> Color {
    current().accent
}

pub fn on_accent() -> Color {
    current().on_accent
}

pub fn error() -> Color {
    current().red
}

pub fn muted() -> Style {
    Style::new().fg(current().dim)
}

pub fn border() -> Style {
    Style::new().fg(current().border)
}

pub fn selected_border() -> Style {
    Style::new().fg(current().selected_border)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn issue_type(name: &str) -> Style {
    let theme = current();
    let color = match name.to_lowercase().as_str() {
        "bug" => theme.red,
        "story" => theme.green,
        "epic" => theme.magenta,
        _ => theme.blue,
    };
    Style::new().fg(color)
}

pub fn status(category: StatusCategory) -> Style {
    let theme = current();
    match category {
        StatusCategory::ToDo => Style::new().fg(theme.dim),
        StatusCategory::InProgress => Style::new().fg(theme.accent),
        StatusCategory::Done => Style::new().fg(theme.green),
    }
}

fn parse_hex(value: &str) -> Option<Color> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some(Color::Rgb(channel(0)?, channel(2)?, channel(4)?))
}

/// The active Omarchy theme's palette file, if this is an Omarchy system.
/// Current Omarchy keeps it under the state dir; older releases under config.
pub fn omarchy_colors_path() -> Option<PathBuf> {
    let dirs = directories::BaseDirs::new()?;
    let state = dirs
        .state_dir()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| dirs.home_dir().join(".local/state"));
    [
        state.join("omarchy/current/theme/colors.toml"),
        dirs.config_dir().join("omarchy/current/theme/colors.toml"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// `None` without Omarchy, which is normal and not logged, or when its
/// palette cannot be read, which is.
pub fn load_omarchy() -> Option<Theme> {
    let path = omarchy_colors_path()?;
    let text = std::fs::read_to_string(&path)
        .map_err(|err| tracing::warn!(path = %path.display(), %err, "could not read the Omarchy palette"))
        .ok()?;
    let table: toml::Table = toml::from_str(&text)
        .map_err(|err| tracing::warn!(path = %path.display(), %err, "could not parse the Omarchy palette"))
        .ok()?;
    let colors = table
        .into_iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned())))
        .collect();
    Some(Theme::from_omarchy(&colors))
}

/// Path and modification time of the palette file; changes when the user
/// switches themes, so polling this is enough to notice a switch.
pub fn omarchy_fingerprint() -> Option<(PathBuf, SystemTime)> {
    let path = omarchy_colors_path()?;
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    Some((path, modified))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex("#e68e0d"), Some(Color::Rgb(0xe6, 0x8e, 0x0d)));
        assert_eq!(parse_hex(" #FFC107 "), Some(Color::Rgb(0xff, 0xc1, 0x07)));
        assert_eq!(parse_hex("e68e0d"), None);
        assert_eq!(parse_hex("#e68e0"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn omarchy_palette_maps_roles_and_falls_back_per_key() {
        let colors: HashMap<String, String> = [
            ("accent", "#e68e0d"),
            ("background", "#121212"),
            ("foreground", "#bebebe"),
            ("dark_foreground", "#555555"),
            ("muted", "#333333"),
            ("red", "not a color"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let theme = Theme::from_omarchy(&colors);
        assert_eq!(theme.accent, Color::Rgb(0xe6, 0x8e, 0x0d));
        assert_eq!(theme.on_accent, Color::Rgb(0x12, 0x12, 0x12));
        assert_eq!(theme.dim, Color::Rgb(0x55, 0x55, 0x55));
        assert_eq!(theme.border, Color::Rgb(0x33, 0x33, 0x33));
        assert_eq!(theme.red, Theme::TERMINAL.red, "invalid value falls back");
        assert_eq!(theme.green, Theme::TERMINAL.green, "missing key falls back");
    }
}
