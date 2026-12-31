//! One agent = one terminal pane running Claude. Panes live in a tree of
//! `gtk::Paned`s inside a tab, so agents on the same project sit side by side.

use crate::comms::Tail;
use crate::images::Strip;
use crate::layout::Node;
use crate::placement::Side;
use crate::sessions::short_path;
use adw::prelude::*;
use gtk::pango;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

/// Window title set by our launch script once Claude quits and leaves a shell.
pub const EXITED_TITLE: &str = "claudia:agent-exited";

/// Tells agents apart. Avoids the green and amber used for status.
const COLORS: [&str; 6] = ["#4a90e2", "#a56de2", "#1fa3a3", "#d9589a", "#b08458", "#7a8a99"];
/// For messages from or to an agent that isn't open here.
const OTHER: &str = "other";

/// The least used colour among the open panes.
pub fn pick_color(panes: &[Rc<Pane>]) -> usize {
    (0..COLORS.len()).min_by_key(|c| panes.iter().filter(|p| p.color == *c).count()).unwrap_or(0)
}

pub fn color_class(color: Option<usize>) -> String {
    color.map_or(OTHER.into(), |c| format!("c{c}"))
}

pub fn colors_css() -> String {
    let named = COLORS.iter().enumerate().map(|(i, c)| (format!("c{i}"), *c));
    named
        .chain([(OTHER.to_owned(), "#8a8a8a")])
        .map(|(n, c)| {
            format!(
                ".agent-dot.{n} {{ color: {c}; }}\n\
                 .agent-bubble.{n} {{ background: mix(@view_bg_color, {c}, 0.22); border-color: {c}; }}\n\
                 .agent-pane.talk-{n} {{ box-shadow: inset 0 0 0 2px {c}; }}\n\
                 .agent-pane.talk-{n} .agent-header {{ background: mix(@headerbar_bg_color, {c}, 0.30); }}\n"
            )
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Working,
    /// Claude finished its turn or is asking something.
    Waiting,
    /// Claude quit; the pane is a plain shell now.
    Exited,
}

impl Status {
    const ALL: [Status; 4] = [Status::Starting, Status::Working, Status::Waiting, Status::Exited];

    pub fn label(self) -> &'static str {
        match self {
            Status::Starting => "Starting",
            Status::Working => "Working",
            Status::Waiting => "Your turn",
            Status::Exited => "Exited",
        }
    }

    pub fn css(self) -> &'static str {
        match self {
            Status::Starting => "starting",
            Status::Working => "working",
            Status::Waiting => "waiting",
            Status::Exited => "exited",
        }
    }
}

/// Reads Claude's terminal title: "✳ topic" when idle, a spinner glyph
/// (◐ or braille, depending on version) and the topic while working.
/// `None` for titles that say nothing about Claude, such as a shell prompt's.
pub fn parse_title(title: &str) -> Option<(Status, Option<String>)> {
    if title == EXITED_TITLE {
        return Some((Status::Exited, None));
    }
    let mut chars = title.chars();
    let status = match chars.next()? {
        '✳' => Status::Waiting,
        '◐' | '◓' | '◑' | '◒' | '\u{2800}'..='\u{28ff}' => Status::Working,
        _ => return None,
    };
    let topic = chars.as_str().trim();
    Some((status, (!topic.is_empty() && topic != "Claude Code").then(|| topic.to_owned())))
}

/// Claude keeps `-w` worktrees in `<repo>/.claude/worktrees/<name>`.
const WORKTREES: &str = "/.claude/worktrees/";

/// The main checkout for a folder that may be a Claude worktree.
pub fn project_root(dir: &str) -> &str {
    dir.split_once(WORKTREES).map_or(dir, |(root, _)| root)
}

fn worktree_name(dir: &str) -> Option<&str> {
    dir.split_once(WORKTREES)?.1.split('/').next().filter(|n| !n.is_empty())
}

pub fn in_git_repo(dir: &str) -> bool {
    Path::new(dir).ancestors().any(|d| d.join(".git").exists())
}

pub fn dir_name(dir: &str) -> String {
    Path::new(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "~".into())
}

/// What to run in a new pane.
pub struct Launch {
    pub dir: String,
    pub args: String,
    pub title: String,
    pub session_id: String,
    /// Name of the worktree Claude is asked to create, if any.
    pub worktree: Option<String>,
}

pub struct Pane {
    pub root: gtk::Box,
    /// The handle for dragging the pane.
    pub header: gtk::Box,
    pub term: vte4::Terminal,
    pub page: RefCell<Option<adw::TabPage>>,
    pub session_id: String,
    pub dir: String,
    pub worktree: Option<String>,
    pub title: RefCell<String>,
    pub status: Cell<Status>,
    /// Finished while the user was looking elsewhere.
    pub unseen: Cell<bool>,
    /// Higher = focused more recently.
    pub focus_seq: Cell<u64>,
    pub color: usize,
    pub tail: RefCell<Tail>,
    pub images: Rc<Strip>,
    bubble: gtk::Label,
    /// Counts bubbles, so an old one's timeout doesn't hide a newer one.
    bubble_seq: Cell<u64>,
    title_label: gtk::Label,
    status_label: gtk::Label,
    files_label: gtk::Label,
}

impl Pane {
    pub fn new(launch: &Launch, term: vte4::Terminal, color: usize) -> Pane {
        let worktree = launch.worktree.clone().or_else(|| worktree_name(&launch.dir).map(str::to_owned));

        let status_label = gtk::Label::new(None);
        status_label.add_css_class("agent-status");
        let title_label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["agent-title"])
            .build();
        let files_label = gtk::Label::builder()
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(20)
            .css_classes(["agent-files"])
            .build();

        let side = gtk::gio::Menu::new();
        side.append(Some("Split Right"), Some("pane.split::right"));
        side.append(Some("Split Down"), Some("pane.split::down"));
        let own = gtk::gio::Menu::new();
        own.append(Some("Split Right"), Some("pane.split-worktree::right"));
        own.append(Some("Split Down"), Some("pane.split-worktree::down"));
        let menu = gtk::gio::Menu::new();
        menu.append_section(Some("New Agent, Same Files"), &side);
        menu.append_section(Some("New Agent, Own Worktree"), &own);
        let split = gtk::MenuButton::builder()
            .icon_name("view-dual-symbolic")
            .tooltip_text("Add an agent beside this one")
            .menu_model(&menu)
            .css_classes(["flat"])
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close this agent (Ctrl+Shift+W)")
            .action_name("pane.close")
            .css_classes(["flat"])
            .build();

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("agent-header");
        header.set_cursor_from_name(Some("grab"));
        split.set_cursor_from_name(Some("default"));
        close.set_cursor_from_name(Some("default"));
        let dot = gtk::Label::new(Some("●"));
        dot.add_css_class("agent-dot");
        dot.add_css_class(&color_class(Some(color)));
        dot.set_tooltip_text(Some("This agent's colour in messages"));
        header.append(&dot);
        header.append(&status_label);
        header.append(&title_label);
        header.append(&files_label);
        header.append(&split);
        header.append(&close);

        let scroll = gtk::ScrolledWindow::builder()
            .child(&term)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("agent-pane");
        root.append(&header);
        // Floats over the terminal: taking space would resize it and make Claude redraw.
        let bubble = gtk::Label::builder()
            .ellipsize(pango::EllipsizeMode::End)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .visible(false)
            .can_target(false)
            .css_classes(["agent-bubble"])
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        overlay.add_overlay(&bubble);
        root.append(&overlay);
        let images = Strip::new();
        root.append(&images.root);

        let pane = Pane {
            root,
            header,
            term,
            page: RefCell::new(None),
            session_id: launch.session_id.clone(),
            dir: launch.dir.clone(),
            worktree,
            title: RefCell::new(launch.title.clone()),
            status: Cell::new(Status::Starting),
            unseen: Cell::new(false),
            focus_seq: Cell::new(0),
            color,
            tail: RefCell::new(Tail::new(&launch.session_id)),
            images,
            bubble,
            bubble_seq: Cell::new(0),
            title_label,
            status_label,
            files_label,
        };
        pane.render(false);
        pane
    }

    /// Shows a message for a few seconds, tinted with the other agent's colour.
    pub fn show_bubble(self: &Rc<Self>, text: &str, other: Option<usize>) {
        self.clear_bubble();
        let class = color_class(other);
        self.bubble.set_label(text);
        self.bubble.add_css_class(&class);
        self.bubble.set_visible(true);
        self.root.add_css_class(&format!("talk-{class}"));
        let seq = self.bubble_seq.get() + 1;
        self.bubble_seq.set(seq);
        let pane = Rc::downgrade(self);
        gtk::glib::timeout_add_seconds_local_once(8, move || {
            if let Some(p) = pane.upgrade().filter(|p| p.bubble_seq.get() == seq) {
                p.clear_bubble();
            }
        });
    }

    fn clear_bubble(&self) {
        self.bubble.set_visible(false);
        for c in (0..COLORS.len()).map(Some).chain([None]) {
            let class = color_class(c);
            self.bubble.remove_css_class(&class);
            self.root.remove_css_class(&format!("talk-{class}"));
        }
    }

    pub fn is_live(&self) -> bool {
        self.status.get() != Status::Exited
    }

    pub fn on_page(&self, page: &adw::TabPage) -> bool {
        self.page.borrow().as_ref() == Some(page)
    }

    /// Updates the header. `shared`: another live agent edits the same folder.
    pub fn render(&self, shared: bool) {
        let status = self.status.get();
        for s in Status::ALL {
            self.status_label.remove_css_class(s.css());
        }
        self.status_label.add_css_class(status.css());
        self.status_label.set_label(status.label());

        let title = self.title.borrow();
        self.title_label.set_label(&title);
        self.title_label.set_tooltip_text(Some(&format!("{title}\n{}", short_path(&self.dir))));

        self.files_label.remove_css_class("shared");
        if let Some(name) = &self.worktree {
            self.files_label.set_label(&format!("⎇ {name}"));
            self.files_label.set_tooltip_text(Some("Works in its own git worktree, separate from the main folder"));
        } else if shared {
            self.files_label.set_label("Shared files");
            self.files_label.add_css_class("shared");
            self.files_label.set_tooltip_text(Some("Another agent is working in this same folder, so their edits can collide"));
        }
        self.files_label.set_visible(self.worktree.is_some() || shared);
    }
}

/// Puts `new` where `old` sits in the split tree.
fn replace(old: &gtk::Widget, new: &gtk::Widget) {
    let Some(parent) = old.parent() else { return };
    if let Some(p) = parent.downcast_ref::<gtk::Paned>() {
        let pos = p.position();
        if p.start_child().as_ref() == Some(old) {
            p.set_start_child(Some(new));
        } else {
            p.set_end_child(Some(new));
        }
        p.set_position(pos);
    } else if let Some(b) = parent.downcast_ref::<adw::Bin>() {
        b.set_child(Some(new));
    }
}

fn length(w: &impl IsA<gtk::Widget>, vertical: bool) -> i32 {
    if vertical { w.height() } else { w.width() }
}

fn new_paned(vertical: bool) -> gtk::Paned {
    let paned = gtk::Paned::new(if vertical { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
    paned.set_shrink_start_child(false);
    paned.set_shrink_end_child(false);
    paned
}

/// Splits `at` in half and puts `new` on that side of it. `size` is how long
/// `at` will be, if its current allocation doesn't say.
pub fn split(at: &gtk::Widget, new: &gtk::Widget, side: Side, size: Option<i32>) {
    let size = size.unwrap_or_else(|| length(at, side.vertical()));
    let paned = new_paned(side.vertical());
    replace(at, paned.upcast_ref());
    let (start, end) = if side.before() { (new, at) } else { (at, new) };
    paned.set_start_child(Some(start));
    paned.set_end_child(Some(end));
    if size > 0 {
        paned.set_position(size / 2);
    } else {
        set_ratio(&paned, 0.5);
    }
}

/// Divides `paned` once it knows its size.
fn set_ratio(paned: &gtk::Paned, ratio: f64) {
    paned.add_tick_callback(move |p, _| {
        let size = length(p, p.orientation() == gtk::Orientation::Vertical);
        if size <= 1 {
            return gtk::glib::ControlFlow::Continue;
        }
        p.set_position((size as f64 * ratio).round() as i32);
        gtk::glib::ControlFlow::Break
    });
}

/// The split a pane is part of, and the widget on its other half.
pub fn neighbour(root: &gtk::Widget) -> Option<(gtk::Paned, gtk::Widget)> {
    let paned = root.parent().and_downcast::<gtk::Paned>()?;
    let start = paned.start_child();
    let other = if start.as_ref() == Some(root) { paned.end_child() } else { start }?;
    Some((paned, other))
}

/// Takes `root` out of the split tree; its neighbour gets the space.
pub fn unsplit(root: &gtk::Widget) {
    if let Some((paned, other)) = neighbour(root) {
        paned.set_start_child(None::<&gtk::Widget>);
        paned.set_end_child(None::<&gtk::Widget>);
        replace(paned.upcast_ref(), &other);
    }
}

/// Exchanges two panes of a split tree.
pub fn swap(a: &gtk::Widget, b: &gtk::Widget) {
    let gap: gtk::Widget = gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast();
    replace(a, &gap);
    replace(b, a);
    replace(&gap, b);
}

pub fn holds(tree: &gtk::Widget, pane: &Pane) -> bool {
    pane.root.upcast_ref::<gtk::Widget>() == tree || pane.root.is_ancestor(tree)
}

/// The smallest part of the split tree that holds all `panes` of one tab.
pub fn common_part(panes: &[Rc<Pane>]) -> Option<gtk::Widget> {
    let mut part: gtk::Widget = panes.first()?.root.clone().upcast();
    while !panes.iter().all(|p| holds(&part, p)) {
        part = part.parent().and_downcast::<gtk::Paned>()?.upcast();
    }
    Some(part)
}

/// Describes a split tree so it can be rebuilt later.
pub fn snapshot(tree: &gtk::Widget, panes: &[Rc<Pane>]) -> Option<Node> {
    if let Some(p) = tree.downcast_ref::<gtk::Paned>() {
        let vertical = p.orientation() == gtk::Orientation::Vertical;
        let size = length(p, vertical);
        let ratio = if size > 1 { (p.position() as f64 / size as f64).clamp(0.1, 0.9) } else { 0.5 };
        let part = |w: Option<gtk::Widget>| snapshot(&w?, panes);
        return match (part(p.start_child()), part(p.end_child())) {
            (Some(start), Some(end)) => Some(Node::Split { vertical, ratio, start: start.into(), end: end.into() }),
            (start, end) => start.or(end),
        };
    }
    let pane = panes.iter().find(|p| p.root.upcast_ref::<gtk::Widget>() == tree)?;
    Some(Node::Leaf(pane.session_id.clone()))
}

/// Rebuilds a split tree, getting each session's widget from `leaf`.
pub fn build(node: &Node, leaf: &mut dyn FnMut(&str) -> gtk::Widget) -> gtk::Widget {
    match node {
        Node::Leaf(id) => leaf(id),
        Node::Split { vertical, ratio, start, end } => {
            let paned = new_paned(*vertical);
            paned.set_start_child(Some(&build(start, leaf)));
            paned.set_end_child(Some(&build(end, leaf)));
            set_ratio(&paned, *ratio);
            paned.upcast()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(parse_title("✳ Claude Code"), Some((Status::Waiting, None)));
        assert_eq!(parse_title("◐ Fix tests"), Some((Status::Working, Some("Fix tests".into()))));
        assert_eq!(parse_title("⠂ Fix tests"), Some((Status::Working, Some("Fix tests".into()))));
        assert_eq!(parse_title(EXITED_TITLE), Some((Status::Exited, None)));
        assert_eq!(parse_title("me@host: ~/x"), None);
        assert_eq!(parse_title(""), None);
    }

    #[test]
    fn worktrees() {
        assert_eq!(project_root("/a/b/.claude/worktrees/x"), "/a/b");
        assert_eq!(project_root("/a/b"), "/a/b");
        assert_eq!(worktree_name("/a/b/.claude/worktrees/x/src"), Some("x"));
        assert_eq!(worktree_name("/a/b"), None);
    }
}
