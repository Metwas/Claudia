//! Dragging terminals and tabs around the drawer. While something is dragged,
//! the place it would land is highlighted in the accent colour.

use crate::agents::{self, Pane};
use crate::placement::{Rect, Side};
use crate::App;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How far the pointer must leave the tab bar before a tab is taken off it.
/// Below AdwTabBar's own limit, past which it would try to open a new window.
const TAKE_OFF: f64 = 6.0;
/// How long to hover a tab before it opens.
const HOVER: Duration = Duration::from_millis(350);

#[derive(Clone)]
enum Item {
    Pane(Rc<Pane>),
    Tab(adw::TabPage),
}

pub struct Dragging {
    item: Item,
    /// The tab under the pointer, waiting to be opened.
    hover: Option<adw::TabPage>,
    /// Kept alive until the drag ends. Terminals are dragged by a DragSource, which does this itself.
    _drag: Option<gdk::Drag>,
}

enum Place {
    /// Fills the drawer, in a tab of its own.
    Full,
    Swap(Rc<Pane>),
    Beside(Rc<Pane>, Side),
    /// Along one side of the whole tab.
    Edge(Side),
}

struct Spot {
    place: Place,
    rect: Rect,
    label: &'static str,
}

/// Wraps the drawer's contents to draw the highlight over them.
pub struct DropArea {
    pub overlay: gtk::Overlay,
    hint: gtk::Box,
    label: gtk::Label,
    rect: Rc<Cell<Rect>>,
}

impl DropArea {
    pub fn new(child: &impl IsA<gtk::Widget>) -> DropArea {
        let label = gtk::Label::builder()
            .hexpand(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let hint = gtk::Box::builder().can_target(false).visible(false).css_classes(["drop-hint"]).build();
        hint.append(&label);
        let overlay = gtk::Overlay::builder().child(child).vexpand(true).build();
        overlay.add_overlay(&hint);
        let rect = Rc::new(Cell::new(Rect::default()));
        let r = rect.clone();
        overlay.connect_get_child_position(move |_, _| {
            const GAP: f64 = 4.0;
            let r = r.get();
            Some(gdk::Rectangle::new(
                (r.x + GAP).round() as i32,
                (r.y + GAP).round() as i32,
                (r.w - 2.0 * GAP).round().max(1.0) as i32,
                (r.h - 2.0 * GAP).round().max(1.0) as i32,
            ))
        });
        DropArea { overlay, hint, label, rect }
    }

    fn show(&self, spot: &Spot) {
        self.label.set_label(spot.label);
        if self.rect.replace(spot.rect) != spot.rect {
            self.overlay.queue_allocate();
        }
        self.hint.set_visible(true);
    }

    fn hide(&self) {
        self.hint.set_visible(false);
    }
}

/// Our drags carry no data other apps could use; the app knows what is dragged.
fn content() -> gdk::ContentProvider {
    gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(()).to_value())
}

fn set_icon(drag: &gdk::Drag, title: &str) {
    let label = gtk::Label::builder()
        .label(title)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .css_classes(["drag-chip"])
        .build();
    gtk::DragIcon::for_drag(drag).set_child(Some(&label));
}

/// The tab at a point of the tab bar.
fn tab_at(bar: &adw::TabBar, x: f64, y: f64) -> Option<adw::TabPage> {
    let mut widget = bar.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(w) = widget {
        // AdwTab is private, but its `page` property can be read like any other.
        if w.type_().name() == "AdwTab" {
            return w.find_property("page").and_then(|_| w.property_value("page").get().ok());
        }
        widget = w.parent();
    }
    None
}

impl App {
    /// Lets the drawer accept dragged terminals, and tabs be dragged off the tab bar.
    pub fn set_up_dragging(self: &Rc<Self>) {
        let target = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
        target.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = self.clone();
        target.connect_enter(move |_, x, y| a.drag_moved(x, y));
        let a = self.clone();
        target.connect_motion(move |_, x, y| a.drag_moved(x, y));
        let a = self.clone();
        target.connect_leave(move |_| a.drop_area.hide());
        let a = self.clone();
        target.connect_drop(move |_, _, x, y| a.dropped(x, y));
        self.drop_area.overlay.add_controller(target);

        let gesture = gtk::GestureDrag::new();
        gesture.set_button(gdk::BUTTON_PRIMARY);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pressed: Rc<RefCell<Option<adw::TabPage>>> = Rc::default();
        let (a, p) = (self.clone(), pressed.clone());
        gesture.connect_drag_begin(move |_, x, y| {
            p.replace(tab_at(&a.tab_bar, x, y));
        });
        let a = self.clone();
        gesture.connect_drag_update(move |g, dx, dy| {
            let Some((x, y)) = g.start_point() else { return };
            let (x, y) = (x + dx, y + dy);
            let (w, h) = (a.tab_bar.width() as f64, a.tab_bar.height() as f64);
            let on_bar = x > -TAKE_OFF && y > -TAKE_OFF && x < w + TAKE_OFF && y < h + TAKE_OFF;
            if on_bar {
                return; // the tab bar handles reordering
            }
            let Some(page) = pressed.take() else { return };
            // Also stops the tab bar from detaching the tab.
            g.set_state(gtk::EventSequenceState::Claimed);
            if a.tab_view.n_pages() > 1 {
                a.drag_tab(g, &page);
            }
        });
        self.tab_bar.add_controller(gesture);
    }

    /// Lets a terminal be dragged by its header.
    pub fn make_draggable(self: &Rc<Self>, pane: &Rc<Pane>) {
        let source = gtk::DragSource::new();
        source.set_actions(gdk::DragAction::MOVE);
        source.connect_prepare(|_, _, _| Some(content()));
        let (a, p) = (self.clone(), Rc::downgrade(pane));
        source.connect_drag_begin(move |_, drag| {
            let Some(p) = p.upgrade() else { return };
            set_icon(drag, &p.title.borrow());
            p.root.add_css_class("dragged");
            a.dragging.replace(Some(Dragging { item: Item::Pane(p), hover: None, _drag: None }));
        });
        let (a, p) = (self.clone(), Rc::downgrade(pane));
        source.connect_drag_end(move |_, _, _| {
            if let Some(p) = p.upgrade() {
                p.root.remove_css_class("dragged");
            }
            a.drag_ended();
        });
        pane.header.add_controller(source);
    }

    fn drag_tab(self: &Rc<Self>, gesture: &gtk::GestureDrag, page: &adw::TabPage) {
        let surface = self.tab_bar.native().and_then(|n| n.surface());
        let (Some(surface), Some(device)) = (surface, gesture.device()) else { return };
        let Some(drag) = gdk::Drag::begin(&surface, &device, &content(), gdk::DragAction::MOVE, 0.0, 0.0) else {
            return;
        };
        set_icon(&drag, &page.title());
        let a = self.clone();
        drag.connect_dnd_finished(move |d| {
            d.drop_done(true);
            a.drag_ended();
        });
        let (a, p) = (self.clone(), page.clone());
        drag.connect_cancel(move |d, _| {
            d.drop_done(false);
            a.drag_ended();
            if (0..a.tab_view.n_pages()).any(|i| a.tab_view.nth_page(i) == p) {
                a.tab_view.set_selected_page(&p);
            }
        });
        self.dragging.replace(Some(Dragging { item: Item::Tab(page.clone()), hover: None, _drag: Some(drag) }));
        gesture.reset();

        // Pressing the tab opened it. Go back to the last one used, to drop onto.
        let last = {
            let st = self.state.borrow();
            let others = st.panes.iter().filter(|p| !p.on_page(page));
            others.max_by_key(|p| p.focus_seq.get()).and_then(|p| p.page.borrow().clone())
        };
        if let Some(last) = last {
            self.tab_view.set_selected_page(&last);
        }
    }

    fn drag_ended(&self) {
        self.dragging.replace(None);
        self.drop_area.hide();
    }

    fn dragged(&self) -> Option<Item> {
        self.dragging.borrow().as_ref().map(|d| d.item.clone())
    }

    fn drag_moved(self: &Rc<Self>, x: f64, y: f64) -> gdk::DragAction {
        let Some(item) = self.dragged() else { return gdk::DragAction::empty() };
        self.hover_tab(x, y);
        match self.spot(&item, x, y) {
            Some(spot) => {
                self.drop_area.show(&spot);
                gdk::DragAction::MOVE
            }
            None => {
                self.drop_area.hide();
                gdk::DragAction::empty()
            }
        }
    }

    fn tab_under(&self, x: f64, y: f64) -> Option<adw::TabPage> {
        let bar = self.bounds(&self.tab_bar).filter(|b| b.contains(x, y))?;
        tab_at(&self.tab_bar, x - bar.x, y - bar.y)
    }

    /// Opens a tab once the pointer has rested on it, to drop inside it.
    fn hover_tab(self: &Rc<Self>, x: f64, y: f64) {
        let tab = self.tab_under(x, y).filter(|t| self.tab_view.selected_page().as_ref() != Some(t));
        let mut dragging = self.dragging.borrow_mut();
        let Some(d) = dragging.as_mut().filter(|d| d.hover != tab) else { return };
        d.hover = tab.clone();
        let Some(tab) = tab else { return };
        let a = self.clone();
        glib::timeout_add_local_once(HOVER, move || {
            let still = a.dragging.borrow().as_ref().is_some_and(|d| d.hover.as_ref() == Some(&tab));
            if still {
                a.tab_view.set_selected_page(&tab);
            }
        });
    }

    /// A widget's position within the drawer.
    fn bounds(&self, w: &impl IsA<gtk::Widget>) -> Option<Rect> {
        let b = w.compute_bounds(&self.drop_area.overlay)?;
        Some(Rect { x: b.x() as f64, y: b.y() as f64, w: b.width() as f64, h: b.height() as f64 })
    }

    /// Where `item` would go if dropped here.
    fn spot(&self, item: &Item, x: f64, y: f64) -> Option<Spot> {
        let area = self.bounds(&self.tab_view)?;
        let full = Spot { place: Place::Full, rect: area, label: "Full size, own tab" };
        if !area.contains(x, y) {
            // An empty part of the tab bar: take the terminal out of its split.
            let Item::Pane(p) = item else { return None };
            let split = self.panes_on(p.page.borrow().as_ref()?).len() > 1;
            let on_bar = self.bounds(&self.tab_bar)?.contains(x, y);
            return (split && on_bar && self.tab_under(x, y).is_none()).then_some(full);
        }

        let here = self.panes_on(&self.tab_view.selected_page()?);
        let moving = |p: &Rc<Pane>| match item {
            Item::Pane(m) => Rc::ptr_eq(m, p),
            Item::Tab(t) => p.on_page(t),
        };
        let others = here.iter().filter(|p| !moving(p)).count();
        if others == 0 {
            return None; // already has this tab to itself
        }
        if area.middle(x, y, 0.2) {
            return Some(full);
        }

        let (target, rect) = here.iter().find_map(|p| {
            let b = self.bounds(&p.root)?;
            b.contains(x, y).then_some((p, b))
        })?;
        let on_itself = moving(target);
        if on_itself && y < rect.y + target.header.height() as f64 {
            return None; // barely moved
        }
        if others > 1 || on_itself {
            if let Some(side) = area.outer_edge(x, y) {
                let rect = area.half(side);
                return Some(Spot { place: Place::Edge(side), rect, label: rect.describe(&area, side) });
            }
        }
        if on_itself {
            return None;
        }

        // Show the result, not just the target: if the target's neighbour is
        // what's being dragged, the target grows into the gap first.
        let mut dest = rect;
        if let Item::Pane(m) = item {
            if here.iter().any(|p| Rc::ptr_eq(p, m)) {
                if rect.middle(x, y, 0.3) {
                    return Some(Spot { place: Place::Swap(target.clone()), rect, label: "Swap places" });
                }
                if let Some((paned, other)) = agents::neighbour(m.root.upcast_ref()) {
                    if agents::holds(&other, target) {
                        dest = rect.stretch(&self.bounds(&other)?, &self.bounds(&paned)?);
                    }
                }
            }
        }
        let side = rect.nearest_side(x, y, dest.wide());
        let rect = dest.half(side);
        Some(Spot { place: Place::Beside(target.clone(), side), rect, label: rect.describe(&area, side) })
    }

    fn dropped(self: &Rc<Self>, x: f64, y: f64) -> bool {
        self.drop_area.hide();
        let Some(item) = self.dragged() else { return false };
        let Some(spot) = self.spot(&item, x, y) else { return false };
        self.place(&item, spot);
        true
    }

    fn place(self: &Rc<Self>, item: &Item, spot: Spot) {
        let moved = match item {
            Item::Pane(p) => vec![p.clone()],
            Item::Tab(t) => self.panes_on(t),
        };
        // Any of them may have closed during the drag.
        let Some(source) = moved.first().and_then(|p| p.page.borrow().clone()) else { return };
        if !moved.iter().all(|p| self.is_open(p)) {
            return;
        }
        let whole_tab = moved.len() == self.panes_on(&source).len();
        // GTK complains if the focused terminal changes place; it gets the focus back below.
        gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);

        match &spot.place {
            Place::Full if whole_tab => {}
            Place::Full => {
                let root = moved[0].root.upcast_ref();
                agents::unsplit(root);
                moved[0].page.replace(Some(self.new_tab(root)));
            }
            Place::Swap(target) => agents::swap(moved[0].root.upcast_ref(), target.root.upcast_ref()),
            Place::Beside(_, side) | Place::Edge(side) => {
                let Some(page) = self.tab_view.selected_page() else { return };
                let part: gtk::Widget = if whole_tab {
                    let Some(bin) = source.child().downcast::<adw::Bin>().ok() else { return };
                    let Some(tree) = bin.child() else { return };
                    bin.set_child(None::<&gtk::Widget>);
                    tree
                } else {
                    let root = moved[0].root.clone().upcast();
                    agents::unsplit(&root);
                    root
                };
                let at = match &spot.place {
                    Place::Beside(target, _) => Some(target.root.clone().upcast()),
                    _ => page.child().downcast::<adw::Bin>().ok().and_then(|b| b.child()),
                };
                let Some(at) = at else { return };
                let size = 2.0 * if side.vertical() { spot.rect.h } else { spot.rect.w };
                agents::split(&at, &part, *side, Some(size.round() as i32));
                for p in &moved {
                    p.page.replace(Some(page.clone()));
                }
                if whole_tab {
                    self.tab_view.close_page(&source);
                }
            }
        }

        for p in &moved {
            self.layouts.borrow_mut().forget_seat(&p.session_id);
        }
        self.agents_changed();
        self.save_layouts();
        if let Some(p) = moved.iter().max_by_key(|p| p.focus_seq.get()) {
            self.focus_pane(p);
        }
    }
}
