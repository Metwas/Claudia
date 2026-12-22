//! Pulls colours from the user's GTK theme (libadwaita apps otherwise ignore it).

use gtk::gio;
use gtk::prelude::*;
use std::path::PathBuf;

/// Used unless the system theme is a custom GTK theme that brings its own.
const CLAUDIA_ACCENT: &str = "\
@define-color accent_bg_color #d97757;
@define-color accent_color #e8946e;
@define-color accent_fg_color #ffffff;
";

/// Pure black surfaces, so OLED pixels switch off. Cards and popups are lifted
/// slightly, since shadows are invisible on black.
const OLED_COLORS: &str = "\
@define-color window_bg_color #000000;
@define-color window_fg_color #f2f2f2;
@define-color view_bg_color #000000;
@define-color view_fg_color #f2f2f2;
@define-color headerbar_bg_color #000000;
@define-color headerbar_fg_color #f2f2f2;
@define-color headerbar_backdrop_color #000000;
@define-color sidebar_bg_color #000000;
@define-color sidebar_fg_color #f2f2f2;
@define-color sidebar_backdrop_color #000000;
@define-color sidebar_border_color rgba(255, 255, 255, 0.12);
@define-color card_bg_color #0e0e0e;
@define-color card_fg_color #f2f2f2;
@define-color card_shade_color rgba(255, 255, 255, 0.09);
@define-color popover_bg_color #161616;
@define-color popover_fg_color #f2f2f2;
@define-color dialog_bg_color #121212;
@define-color dialog_fg_color #f2f2f2;
";

/// The theme picked in the app menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Follow the desktop's light/dark preference and GTK theme colours.
    #[default]
    System,
    Light,
    Dark,
    Oled,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::System, Theme::Light, Theme::Dark, Theme::Oled];

    /// Stable name used in the config file and as the menu action's target.
    pub fn id(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
            Theme::Oled => "oled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "Follow System",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
            Theme::Oled => "OLED Black",
        }
    }

    pub fn from_id(id: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.id() == id)
    }

    pub fn color_scheme(self) -> adw::ColorScheme {
        match self {
            Theme::System => adw::ColorScheme::Default,
            Theme::Light => adw::ColorScheme::ForceLight,
            Theme::Dark | Theme::Oled => adw::ColorScheme::ForceDark,
        }
    }

    /// Colour overrides to load on top of Adwaita's own.
    pub fn css(self, settings: Option<&gio::Settings>, dark: bool) -> String {
        match self {
            Theme::System => theme_colors_css(settings, dark).unwrap_or_else(|| CLAUDIA_ACCENT.into()),
            Theme::Light | Theme::Dark => CLAUDIA_ACCENT.into(),
            Theme::Oled => format!("{CLAUDIA_ACCENT}{OLED_COLORS}"),
        }
    }

    /// The saved choice; missing or unrecognised means System.
    pub fn load() -> Theme {
        std::fs::read_to_string(config_file())
            .ok()
            .and_then(|s| Theme::from_id(s.trim()))
            .unwrap_or_default()
    }

    pub fn save(self) -> std::io::Result<()> {
        let file = config_file();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, self.id())
    }
}

fn config_file() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("claudia/theme")
}

pub fn interface_settings() -> Option<gio::Settings> {
    let src = gio::SettingsSchemaSource::default()?;
    src.lookup("org.gnome.desktop.interface", true)?;
    Some(gio::Settings::new("org.gnome.desktop.interface"))
}

fn theme_file(name: &str, dark: bool) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut roots = vec![home.join(".themes"), home.join(".local/share/themes")];
    roots.extend(
        std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".into())
            .split(':')
            .map(|d| PathBuf::from(d).join("themes")),
    );
    let files: &[&str] = if dark { &["gtk-dark.css", "gtk.css"] } else { &["gtk.css"] };
    roots.iter().find_map(|r| {
        files.iter().map(|f| r.join(name).join("gtk-4.0").join(f)).find(|p| p.is_file())
    })
}

/// `@define-color` lines from the active GTK theme, or None for Adwaita / no theme.
fn theme_colors_css(settings: Option<&gio::Settings>, dark: bool) -> Option<String> {
    let name = settings?.string("gtk-theme").to_string();
    if name.is_empty() || name.starts_with("Adwaita") {
        return None;
    }
    let css = std::fs::read_to_string(theme_file(&name, dark)?).ok()?;
    let defs: String = css
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("@define-color") && l.ends_with(';'))
        .map(|l| format!("{l}\n"))
        .collect();
    (!defs.is_empty()).then_some(defs)
}

pub fn monospace_font(settings: Option<&gio::Settings>) -> String {
    settings
        .map(|s| s.string("monospace-font-name").to_string())
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "Monospace 11".into())
}
