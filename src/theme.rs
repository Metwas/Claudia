//! Pulls colours from the user's GTK theme (libadwaita apps otherwise ignore it).

use gtk::gio;
use gtk::prelude::*;
use std::path::PathBuf;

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
pub fn theme_colors_css(settings: Option<&gio::Settings>, dark: bool) -> Option<String> {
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
