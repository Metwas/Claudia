//! Selecting several sessions in the list, to remove them together.

use crate::sessions::Session;
use crate::App;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// Most titles the confirmation lists before saying "and N more".
const LISTED: usize = 6;

pub struct Selection {
    /// Header button; its state is what turns selecting on and off.
    pub button: gtk::ToggleButton,
    /// Shown under the list while selecting.
    pub bar: gtk::ActionBar,
    all: gtk::Button,
    count: gtk::Label,
    remove: gtk::Button,
    ids: RefCell<HashSet<String>>,
    /// Last session clicked, where a Shift+click range starts.
    anchor: RefCell<Option<String>>,
    on: Cell<bool>,
}

impl Selection {
    pub fn new() -> Selection {
        let button = gtk::ToggleButton::builder()
            .icon_name("selection-mode-symbolic")
            .tooltip_text("Select sessions (Ctrl+click)")
            .build();
        let all = gtk::Button::with_label("Select All");
        let count = gtk::Label::new(None);
        let remove = gtk::Button::with_label("Remove…");
        remove.add_css_class("destructive-action");
        let bar = gtk::ActionBar::new();
        bar.pack_start(&all);
        bar.set_center_widget(Some(&count));
        bar.pack_end(&remove);
        bar.set_revealed(false);
        Selection {
            button,
            bar,
            all,
            count,
            remove,
            ids: RefCell::default(),
            anchor: RefCell::default(),
            on: Cell::new(false),
        }
    }

    /// Whether a session is ticked, or `None` when not selecting.
    pub fn ticked(&self, id: &str) -> Option<bool> {
        self.on.get().then(|| self.ids.borrow().contains(id))
    }

    /// Forgets sessions that no longer exist.
    pub fn keep_only(&self, sessions: &[Session]) {
        self.ids.borrow_mut().retain(|id| sessions.iter().any(|s| s.id == *id));
    }
}

impl App {
    /// `list_area` holds the session list and the selection bar.
    pub fn set_up_selecting(self: &Rc<Self>, list_area: &gtk::Box) {
        let sel = &self.selection;
        let a = self.clone();
        sel.button.connect_toggled(move |b| {
            a.selection.on.set(b.is_active());
            a.selection.ids.borrow_mut().clear();
            a.selection.anchor.replace(None);
            a.selection.bar.set_revealed(b.is_active());
            // So the keys below work straight away. Not a row: that could scroll the list.
            a.selection.all.grab_focus();
            a.rebuild_rows();
        });
        let a = self.clone();
        sel.all.connect_clicked(move |_| a.toggle_all());
        let a = self.clone();
        sel.remove.connect_clicked(move |_| a.remove_selected());

        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = self.clone();
        click.connect_pressed(move |g, _, _, y| {
            let keys = g.current_event_state();
            let shift = keys.contains(gdk::ModifierType::SHIFT_MASK);
            if !shift && !keys.contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
            let Some(row) = a.list.row_at_y(y as i32) else { return };
            let Some(id) = a.row_id(&row) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            if shift { a.select_to(&id) } else { a.toggle_selected(&id) }
        });
        self.list.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = self.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if !a.selection.on.get() {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Escape => a.selection.button.set_active(false),
                gdk::Key::Delete => a.remove_selected(),
                gdk::Key::a if mods.contains(gdk::ModifierType::CONTROL_MASK) => a.toggle_all(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        list_area.add_controller(keys);
    }

    pub fn row_id(&self, row: &gtk::ListBoxRow) -> Option<String> {
        self.state.borrow().row_ids.get(row.index() as usize).cloned()
    }

    /// Sessions the current search and folder show, in order.
    fn shown_ids(&self) -> Vec<String> {
        let st = self.state.borrow();
        let shown = |i: usize| self.list.row_at_index(i as i32).is_some_and(|r| r.get_visible());
        st.row_ids.iter().enumerate().filter(|(i, _)| shown(*i)).map(|(_, id)| id.clone()).collect()
    }

    /// Ticks or unticks a session, starting to select if needed.
    pub fn toggle_selected(&self, id: &str) {
        self.selection.button.set_active(true);
        {
            let mut ids = self.selection.ids.borrow_mut();
            if !ids.remove(id) {
                ids.insert(id.to_owned());
            }
        }
        self.selection.anchor.replace(Some(id.to_owned()));
        self.selection_changed();
    }

    /// Ticks everything shown between the last session clicked and this one.
    fn select_to(&self, id: &str) {
        self.selection.button.set_active(true);
        let shown = self.shown_ids();
        let at = |id: &str| shown.iter().position(|s| s == id);
        let Some(end) = at(id) else { return };
        let start = self.selection.anchor.borrow().as_deref().and_then(at);
        if start.is_none() {
            self.selection.anchor.replace(Some(id.to_owned()));
        }
        let start = start.unwrap_or(end);
        self.selection.ids.borrow_mut().extend(shown[start.min(end)..=start.max(end)].iter().cloned());
        self.selection_changed();
    }

    /// Ticks everything shown, or unticks it if it already was.
    fn toggle_all(&self) {
        let shown = self.shown_ids();
        {
            let mut ids = self.selection.ids.borrow_mut();
            if shown.iter().all(|id| ids.contains(id)) {
                ids.retain(|id| !shown.contains(id));
            } else {
                ids.extend(shown);
            }
        }
        self.selection_changed();
    }

    /// Brings the ticks and the bar up to date.
    pub fn selection_changed(&self) {
        let sel = &self.selection;
        if !sel.on.get() {
            return;
        }
        let ids = sel.ids.borrow();
        for (i, id) in self.state.borrow().row_ids.iter().enumerate() {
            if let Some(tick) = self.list.row_at_index(i as i32).and_then(|r| find_tick(r.upcast_ref())) {
                tick.set_active(ids.contains(id));
            }
        }
        let shown = self.shown_ids();
        let hidden = ids.iter().filter(|id| !shown.contains(id)).count();
        sel.count.set_label(&match (ids.len(), hidden) {
            (n, 0) => format!("{n} selected"),
            (n, h) => format!("{n} selected, {h} not shown"),
        });
        let all = !shown.is_empty() && ids.len() - hidden == shown.len();
        sel.all.set_label(if all { "Select None" } else { "Select All" });
        sel.all.set_sensitive(!shown.is_empty());
        sel.remove.set_sensitive(!ids.is_empty());
    }

    fn remove_selected(self: &Rc<Self>) {
        let chosen: Vec<Session> = {
            let ids = self.selection.ids.borrow();
            self.state.borrow().sessions.iter().filter(|s| ids.contains(&s.id)).cloned().collect()
        };
        self.confirm_remove(chosen);
    }

    /// Asks before moving sessions to the Trash.
    pub fn confirm_remove(self: &Rc<Self>, chosen: Vec<Session>) {
        if chosen.is_empty() {
            return;
        }
        let open = chosen.iter().filter(|s| self.pane(&s.id).is_some()).count();
        let (heading, body) = question(&chosen, open);
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let a = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "remove" {
                a.remove(&chosen);
                a.selection.button.set_active(false);
            }
        });
        dialog.present(Some(&self.window));
    }
}

/// Heading and text of the confirmation; `open` is how many have a terminal open.
fn question(chosen: &[Session], open: usize) -> (String, String) {
    let (heading, mut body) = match chosen {
        [s] => (
            "Remove Session?".to_owned(),
            format!("“{}” will be moved to the Trash. You can restore it from there.", s.title),
        ),
        _ => {
            let mut lines: Vec<String> = chosen.iter().take(LISTED).map(|s| format!("“{}”", s.title)).collect();
            if chosen.len() > LISTED {
                lines.push(format!("and {} more", chosen.len() - LISTED));
            }
            (
                format!("Remove {} Sessions?", chosen.len()),
                format!("They will be moved to the Trash. You can restore them from there.\n\n{}", lines.join("\n")),
            )
        }
    };
    match (open, chosen.len()) {
        (0, _) => {}
        (_, 1) => body.push_str("\n\nIts terminal is open and will be closed."),
        (1, _) => body.push_str("\n\n1 of them has an open terminal, which will be closed."),
        (n, _) => body.push_str(&format!("\n\n{n} of them have open terminals, which will be closed.")),
    }
    (heading, body)
}

/// The tick box on a session's row while selecting. The row takes the clicks.
pub fn tick_box(ticked: bool) -> gtk::CheckButton {
    let tick = gtk::CheckButton::builder().active(ticked).valign(gtk::Align::Center).build();
    tick.set_can_target(false);
    tick.set_can_focus(false);
    tick
}

fn find_tick(w: &gtk::Widget) -> Option<gtk::CheckButton> {
    if let Some(tick) = w.downcast_ref::<gtk::CheckButton>() {
        return Some(tick.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(tick) = find_tick(&c) {
            return Some(tick);
        }
        child = c.next_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions(n: usize) -> Vec<Session> {
        (1..=n)
            .map(|i| Session {
                id: i.to_string(),
                path: Default::default(),
                title: format!("Session {i}"),
                cwd: String::new(),
                branch: String::new(),
                modified: std::time::SystemTime::UNIX_EPOCH,
                messages: 1,
                dir_exists: true,
            })
            .collect()
    }

    #[test]
    fn question_names_what_will_go() {
        let (heading, body) = question(&sessions(1), 0);
        assert_eq!(heading, "Remove Session?");
        assert!(body.contains("“Session 1”") && !body.contains("terminal"));
        let (heading, body) = question(&sessions(9), 2);
        assert_eq!(heading, "Remove 9 Sessions?");
        assert!(body.contains("“Session 6”") && !body.contains("“Session 7”"));
        assert!(body.contains("and 3 more") && body.contains("2 of them have open terminals"));
        assert!(!question(&sessions(6), 0).1.contains("more"));
    }
}
