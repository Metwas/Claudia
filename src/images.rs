//! Previews of the images an agent links to, in a strip under its terminal.
//! (Few distributions build the terminal widget with inline images.)

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const TYPES: [&str; 7] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp"];
/// Previews kept per agent.
const KEEP: usize = 12;
/// Larger files get a card without a preview.
const MAX_BYTES: u64 = 60_000_000;
/// Longest path looked for, in bytes.
const MAX_PATH: usize = 1024;

pub fn mentions_image(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    TYPES.iter().any(|t| lower.contains(t))
}

/// Existing image files that `text` names, in order: Markdown links, quoted or
/// bare paths and `file://` links. Relative ones are looked up in `dir`.
pub fn find(text: &str, dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase(); // same byte positions as `line`
        let mut ends: Vec<usize> = TYPES
            .iter()
            .flat_map(|t| lower.match_indices(t).map(move |(i, _)| i + t.len()))
            .filter(|end| !lower[*end..].starts_with(|c: char| c.is_alphanumeric()))
            .collect();
        ends.sort_unstable();
        let mut from = 0;
        for end in ends {
            // Paths may hold spaces and brackets, so try every place this one
            // could start, longest first, and let the disk decide.
            let starts = line[from..end]
                .char_indices()
                .filter(|(_, c)| c.is_whitespace() || "()[]<>`\"'*|=:,".contains(*c))
                .map(|(i, c)| from + i + c.len_utf8());
            let hit = std::iter::once(from)
                .chain(starts)
                .filter(|start| end - start <= MAX_PATH)
                .find_map(|start| existing(&line[start..end], dir));
            if let Some(path) = hit {
                if !found.contains(&path) {
                    found.push(path);
                }
                from = end;
            }
        }
    }
    found
}

fn existing(name: &str, dir: &Path) -> Option<PathBuf> {
    if name.starts_with(char::is_whitespace) {
        return None;
    }
    let path = if name.starts_with("file://") {
        gio::File::for_uri(name).path()?
    } else if let Some(rest) = name.strip_prefix("~/") {
        dirs::home_dir()?.join(rest)
    } else {
        dir.join(name)
    };
    path.is_file().then(|| path.canonicalize().unwrap_or(path))
}

/// Decodes an image, scaled down to fit `size`. Slow for big ones.
fn load(path: &Path, size: i32) -> Option<gdk::Texture> {
    if path.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let (_, w, h) = gtk::gdk_pixbuf::Pixbuf::file_info(path)?;
    let (w, h) = fit(w, h, size);
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, w, h, true).ok()?;
    let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

/// Scales `w` x `h` down, never up, to fit a square of `size`.
fn fit(w: i32, h: i32, size: i32) -> (i32, i32) {
    let scale = (size as f64 / w.max(h).max(1) as f64).min(1.0);
    let scaled = |n: i32| ((n as f64 * scale).round() as i32).max(1);
    (scaled(w), scaled(h))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The strip itself; hidden while empty.
pub struct Strip {
    pub root: gtk::Box,
    cards: gtk::Box,
    shown: RefCell<Vec<(PathBuf, gtk::Button)>>,
    height: Cell<i32>,
}

impl Strip {
    pub fn new() -> Rc<Strip> {
        let cards = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&cards)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Hide these images")
            .valign(gtk::Align::Start)
            .css_classes(["flat", "circular"])
            .build();
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.add_css_class("image-strip");
        root.append(&scroll);
        root.append(&close);
        root.set_visible(false);
        let strip = Rc::new(Strip { root, cards, shown: RefCell::default(), height: Cell::new(0) });
        let s = Rc::downgrade(&strip);
        close.connect_clicked(move |_| {
            if let Some(s) = s.upgrade() {
                s.shown.borrow_mut().clear();
                while let Some(c) = s.cards.first_child() {
                    s.cards.remove(&c);
                }
                s.root.set_visible(false);
            }
        });
        strip
    }

    /// Adds an image at the front, or refreshes it if it is already there.
    /// `room` is the height of the pane, which the strip takes a part of.
    pub fn add(&self, path: PathBuf, room: i32) {
        if !self.root.is_visible() {
            self.height.set((room / 4).clamp(56, 180));
        }
        let height = self.height.get();

        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::ScaleDown);
        picture.set_size_request(height, height);
        let name = gtk::Label::builder()
            .label(file_name(&path))
            .ellipsize(pango::EllipsizeMode::Middle)
            .max_width_chars(1) // the picture sets the width
            .css_classes(["caption"])
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.append(&picture);
        content.append(&name);
        let card = gtk::Button::builder().child(&content).css_classes(["flat", "image-card"]).build();
        card.set_tooltip_text(Some(&path.to_string_lossy()));
        let p = path.clone();
        card.connect_clicked(move |c| show_large(c, &p));

        self.cards.prepend(&card);
        let mut shown = self.shown.borrow_mut();
        if let Some(i) = shown.iter().position(|(p, _)| *p == path) {
            self.cards.remove(&shown.remove(i).1);
        }
        shown.insert(0, (path.clone(), card));
        while shown.len() > KEEP {
            self.cards.remove(&shown.pop().unwrap().1);
        }
        self.root.set_visible(true);

        let scale = self.root.scale_factor();
        glib::spawn_future_local(async move {
            let texture = gio::spawn_blocking(move || load(&path, height * 2 * scale)).await.ok().flatten();
            match texture {
                Some(t) => {
                    let width = (height as f64 * t.intrinsic_aspect_ratio()) as i32;
                    picture.set_size_request(width.clamp(height / 2, height * 2), height);
                    picture.set_paintable(Some(&t));
                }
                None => {
                    let icon = gtk::Image::from_icon_name("image-missing-symbolic");
                    icon.set_pixel_size(32);
                    icon.set_size_request(height, height);
                    content.remove(&picture);
                    content.prepend(&icon);
                }
            }
        });
    }
}

/// Opens an image large, inside the window.
fn show_large(from: &gtk::Button, path: &Path) {
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::ScaleDown);
    picture.set_vexpand(true);
    let open = gtk::Button::with_label("Open");
    open.set_tooltip_text(Some("Open in your image viewer"));
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(&file_name(path), "")));
    header.pack_start(&open);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&picture));
    let dialog = adw::Dialog::builder().child(&view).title(file_name(path)).content_width(1000).content_height(720).build();
    let file = gio::File::for_path(path);
    open.connect_clicked(move |b| {
        let window = b.root().and_downcast::<gtk::Window>();
        gtk::FileLauncher::new(Some(&file)).launch(window.as_ref(), None::<&gio::Cancellable>, |res| {
            if let Err(e) = res {
                eprintln!("Couldn't open the image: {e}");
            }
        });
    });
    dialog.present(Some(from));
    let path = path.to_owned();
    glib::spawn_future_local(async move {
        if let Ok(Some(t)) = gio::spawn_blocking(move || load(&path, 4096)).await {
            picture.set_paintable(Some(&t));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_images_however_they_are_written() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("claudia-images-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        for f in ["a.png", "out/b.SVG", "my chart (1).png", "é.jpg"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let d = dir.display();
        let names = |text: &str| -> Vec<String> {
            find(text, &dir).iter().map(|p| p.strip_prefix(&dir).unwrap().display().to_string()).collect()
        };
        assert_eq!(names("Saved to `a.png`."), ["a.png"]);
        assert_eq!(names("![the chart](out/b.SVG) and [a](./a.png)"), ["out/b.SVG", "a.png"]);
        assert_eq!(names(&format!("**{d}/my chart (1).png**")), ["my chart (1).png"]);
        assert_eq!(names(&format!("see file://{d}/my%20chart%20(1).png")), ["my chart (1).png"]);
        assert_eq!(names("Größe: é.jpg, a.png, a.png"), ["é.jpg", "a.png"]);
        assert!(names("nope.png https://example.com/a.png a.pngx a.png2").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fits_without_enlarging() {
        assert_eq!(fit(4000, 2000, 400), (400, 200));
        assert_eq!(fit(20, 10, 400), (20, 10));
        assert_eq!(fit(9000, 1, 90), (90, 1));
    }
}
