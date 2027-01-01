//! Claudia — browse every Claude Code session on this machine and
//! resume it in an embedded terminal drawer (VTE, the gnome-terminal engine).

mod agents;
mod comms;
mod drag;
mod images;
mod layout;
mod placement;
mod select;
mod sessions;
mod theme;
mod update;

use adw::prelude::*;
use agents::{dir_name, in_git_repo, parse_title, project_root, Launch, Pane, Status, EXITED_TITLE};
use gtk::{gdk, gio, glib, pango};
use comms::Event;
use drag::{DropArea, Dragging};
use layout::{Layouts, Node, Seat};
use placement::Side;
use select::Selection;
use sessions::{ago, by_folder, scan, shell_quote, short_path, Session};
use std::collections::HashMap;
use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use theme::Theme;
use vte4::prelude::*;

thread_local! {
    /// True while a row's ⋮ menu is open; rebuilding rows then would destroy it.
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    /// Set when `GSK_RENDERER` is our doing, so terminals shouldn't inherit it.
    static OUR_RENDERER: Cell<bool> = const { Cell::new(false) };
    /// Program to start once the app has quit, after an update.
    static RESTART: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}

const APP_ID: &str = "dev.local.Claudia";

/// App logo, embedded so the top bar works without installed icons.
/// `None` when the PNG was missing at build time (see build.rs).
#[cfg(has_logo)]
const LOGO: Option<&[u8]> = Some(include_bytes!("../assets/claudia-128.png"));
#[cfg(not(has_logo))]
const LOGO: Option<&[u8]> = None;

const CSS: &str = r#"
.session-icon {
    background: alpha(@accent_bg_color, 0.16);
    color: @accent_color;
    border-radius: 12px;
    padding: 9px;
}
.session-icon.missing { background: alpha(@error_color, 0.14); color: @error_color; }
.running-pill {
    background: alpha(@success_color, 0.16);
    color: @success_color;
    border-radius: 99px;
    padding: 2px 10px;
    font-size: 0.8em;
    font-weight: bold;
}
.running-pill.waiting { background: alpha(@warning_color, 0.18); color: @warning_color; }
.running-pill.exited { background: alpha(currentColor, 0.10); color: inherit; }
.count-badge {
    background: alpha(currentColor, 0.10);
    border-radius: 99px;
    padding: 1px 8px;
    font-size: 0.8em;
    font-weight: bold;
}

/* One list, drawn as a card per folder. */
.session-list { background: none; }
.session-list > row {
    background-color: @card_bg_color;
    color: @card_fg_color;
    border: 1px solid @card_shade_color;
    border-bottom-width: 0;
    border-radius: 0;
}
.session-list > row.activatable:hover { background-image: image(alpha(currentColor, 0.04)); }
.session-list > row.activatable:active { background-image: image(alpha(currentColor, 0.09)); }
.session-list > row.group-start { border-top-left-radius: 12px; border-top-right-radius: 12px; }
.session-list > row.group-end { border-bottom-width: 1px; border-bottom-left-radius: 12px; border-bottom-right-radius: 12px; }
.folder-heading { padding: 22px 6px 8px 6px; }
.folder-heading.first { padding-top: 0; }
.folder-heading .name { font-weight: bold; }
.folder-heading .path { font-size: 0.9em; opacity: 0.6; }

.drawer { background: @view_bg_color; border-top: 1px solid alpha(@view_fg_color, 0.10); }
.drawer tabbar .box { background: @headerbar_bg_color; }
.drawer vte-terminal { padding: 8px 12px; }
.agent-header { padding: 2px 4px 2px 10px; background: @headerbar_bg_color; border-top: 2px solid transparent; }
.agent-header button { min-height: 24px; min-width: 24px; padding: 0 4px; }
.agent-title { opacity: 0.65; }
.split .agent-pane:focus-within .agent-header { border-top-color: @accent_bg_color; }
.agent-pane:focus-within .agent-title { opacity: 1; font-weight: bold; }
.agent-status, .agent-files {
    background: alpha(currentColor, 0.10);
    border-radius: 99px;
    padding: 1px 8px;
    font-size: 0.8em;
    font-weight: bold;
}
.agent-status.working { background: alpha(@success_color, 0.16); color: @success_color; }
.agent-status.waiting, .agent-files.shared { background: alpha(@warning_color, 0.18); color: @warning_color; }
.agent-bubble { border: 1px solid; border-radius: 10px; padding: 5px 12px; margin: 8px 16px; font-weight: bold; }
.image-strip { padding: 6px; border-top: 1px solid alpha(currentColor, 0.12); }
.image-card { padding: 4px; }
.agent-pane.dragged { opacity: 0.5; }
.drop-hint { background: alpha(@accent_bg_color, 0.30); border: 2px solid @accent_bg_color; border-radius: 10px; }
.drop-hint > label, .drag-chip {
    background: @accent_bg_color;
    color: @accent_fg_color;
    border-radius: 99px;
    padding: 5px 14px;
    font-weight: bold;
}
.agent-summary { font-size: 0.9em; opacity: 0.8; margin: 0 6px; }
.brand-title { font-weight: 800; }

/* Play button: solid green with a white icon on hover. */
.play-btn { transition: background-color 120ms ease-out, color 120ms ease-out; }
.play-btn:hover { background: #2ea043; color: #ffffff; box-shadow: none; }
.play-btn:active { background: #238636; color: #ffffff; box-shadow: none; }
"#;

const PALETTE: [&str; 16] = [
    "#1b1b1b", "#e5534b", "#57ab5a", "#c69026", "#539bf5", "#b083f0", "#39c5cf", "#c9c9c9",
    "#636e7b", "#ff7b72", "#7ee787", "#f2cc60", "#79c0ff", "#d2a8ff", "#56d4dd", "#ffffff",
];

/// A message between agents, for the drawer's message list.
struct Message {
    msg_id: Option<String>,
    from: (String, Option<usize>),
    to: (String, Option<usize>),
    text: String,
    received: bool,
}

/// Where a new terminal goes in an existing tab.
struct Seating {
    /// The part of the split tree it shares space with.
    at: gtk::Widget,
    page: adw::TabPage,
    side: Side,
}

impl Seating {
    fn beside(pane: &Pane, side: Side) -> Option<Seating> {
        Some(Seating { at: pane.root.clone().upcast(), page: pane.page.borrow().clone()?, side })
    }
}

struct State {
    sessions: Vec<Session>,
    /// Session ids currently shown in the list, in row order.
    row_ids: Vec<String>,
    /// How many sessions of each folder the search and filter show.
    shown: HashMap<String, usize>,
    /// Directory per sidebar row (None = all).
    sidebar_dirs: Vec<Option<String>>,
    dir_filter: Option<String>,
    /// Every open agent, across all tabs.
    panes: Vec<Rc<Pane>>,
    /// Oldest first.
    messages: Vec<Message>,
}

/// What the update banner is currently offering.
enum UpdateStep {
    Idle,
    Available(update::Update),
    Installing,
    Installed(std::path::PathBuf),
}

struct App {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    update: RefCell<UpdateStep>,
    title: adw::WindowTitle,
    sidebar: gtk::ListBox,
    list: gtk::ListBox,
    stack: gtk::Stack,
    search: gtk::SearchEntry,
    selection: Selection,
    paned: gtk::Paned,
    drawer: gtk::Box,
    drawer_btn: gtk::ToggleButton,
    tab_view: adw::TabView,
    tab_bar: adw::TabBar,
    drop_area: DropArea,
    dragging: RefCell<Option<Dragging>>,
    layouts: RefCell<Layouts>,
    summary: gtk::Label,
    msg_btn: gtk::MenuButton,
    msg_list: gtk::ListBox,
    focus_seq: Cell<u64>,
    theme: Cell<Theme>,
    theme_provider: gtk::CssProvider,
    iface: Option<gio::Settings>,
    loading: Cell<bool>,
    rebuild_pending: Cell<bool>,
    keeping_place: Cell<bool>,
    syncing_drawer_btn: Cell<bool>,
    state: RefCell<State>,
}

fn main() -> glib::ExitCode {
    update::init();
    if std::env::args().any(|a| a == "--list") {
        for s in scan() {
            println!("{:>9}  {:<45}  {}  ({})", ago(s.modified), short_path(&s.cwd), s.title, s.id);
        }
        return glib::ExitCode::SUCCESS;
    }
    prefer_opengl();
    // Makes the window match dev.local.Claudia.desktop, so the dock shows our icon.
    glib::set_prgname(Some(APP_ID));
    glib::set_application_name("Claudia");
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    let code = app.run_with_args::<&str>(&[]);
    drop(app); // gives up the app id, so the new copy doesn't defer to this one
    if let Some(path) = RESTART.take() {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(path);
        if OUR_RENDERER.get() {
            cmd.env_remove("GSK_RENDERER"); // the new version decides for itself
        }
        eprintln!("Couldn't restart Claudia: {}", cmd.exec());
    }
    code
}

/// GTK 4.16+ may draw with Vulkan, where partial redraws can make text flicker
/// on some drivers. Prefer OpenGL unless the user chose a renderer.
/// Call before any thread or window exists.
fn prefer_opengl() {
    if std::env::var_os("GSK_RENDERER").is_some() {
        return;
    }
    let renderer = match gtk::minor_version() {
        0..=15 => return, // already OpenGL by default
        16..=17 => "ngl",
        _ => "gl",
    };
    std::env::set_var("GSK_RENDERER", renderer);
    OUR_RENDERER.set(true);
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b
}

fn build(gapp: &adw::Application) {
    if let Some(w) = gapp.active_window() {
        w.present();
        return;
    }
    gtk::Window::set_default_icon_name(APP_ID);
    let theme = Theme::load();
    adw::StyleManager::default().set_color_scheme(theme.color_scheme());
    let display = gdk::Display::default().expect("display");
    let theme_provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&display, &theme_provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&format!("{CSS}{}", agents::colors_css()));
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);

    // ---- Sidebar ----
    let sidebar = gtk::ListBox::new();
    sidebar.add_css_class("navigation-sidebar");
    let sidebar_scroll = gtk::ScrolledWindow::builder().child(&sidebar).vexpand(true).build();

    let brand = adw::WindowTitle::new("Claudia", "");
    brand.add_css_class("brand-title");
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.set_title_widget(Some(&brand));

    let sidebar_tv = adw::ToolbarView::new();
    sidebar_tv.add_top_bar(&sidebar_header);
    sidebar_tv.set_content(Some(&sidebar_scroll));

    // ---- Session list ----
    let list = gtk::ListBox::new();
    list.add_css_class("session-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list.set_valign(gtk::Align::Start);
    let clamp = adw::Clamp::builder().maximum_size(1100).child(&list).build();
    clamp.set_margin_top(18);
    clamp.set_margin_bottom(24);
    clamp.set_margin_start(18);
    clamp.set_margin_end(18);
    let list_scroll = gtk::ScrolledWindow::builder()
        .child(&clamp)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();

    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    let empty = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title("No Sessions Found")
        .description("Nothing matches your search or filter.")
        .build();

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_named(&spinner, Some("loading"));
    stack.add_named(&list_scroll, Some("list"));
    stack.add_named(&empty, Some("empty"));

    // ---- Terminal drawer ----
    let tab_view = adw::TabView::new();
    tab_view.set_vexpand(true);
    let tab_bar = adw::TabBar::new();
    tab_bar.set_view(Some(&tab_view));
    tab_bar.set_autohide(false);
    tab_bar.set_expand_tabs(false);
    let drawer_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let summary = gtk::Label::new(None);
    summary.add_css_class("agent-summary");
    drawer_actions.append(&summary);
    let msg_list = gtk::ListBox::new();
    msg_list.set_selection_mode(gtk::SelectionMode::None);
    let msg_scroll = gtk::ScrolledWindow::builder()
        .child(&msg_list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .width_request(420)
        .build();
    let msg_btn = gtk::MenuButton::builder()
        .popover(&gtk::Popover::builder().child(&msg_scroll).build())
        .tooltip_text("Messages between agents")
        .visible(false)
        .css_classes(["flat"])
        .build();
    drawer_actions.append(&msg_btn);
    let ext_btn = icon_button("window-new-symbolic", "Open the focused session in an external terminal");
    let hide_btn = icon_button("go-down-symbolic", "Hide terminal drawer (Ctrl+`)");
    for b in [&ext_btn, &hide_btn] {
        b.add_css_class("flat");
        drawer_actions.append(b);
    }
    tab_bar.set_end_action_widget(Some(&drawer_actions));

    let drawer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    drawer.add_css_class("drawer");
    let tabs = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tabs.append(&tab_bar);
    tabs.append(&tab_view);
    let drop_area = DropArea::new(&tabs);
    drawer.append(&drop_area.overlay);
    drawer.set_visible(false);

    let paned = gtk::Paned::new(gtk::Orientation::Vertical);
    let selection = Selection::new();
    let list_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stack.set_vexpand(true);
    list_area.append(&stack);
    list_area.append(&selection.bar);
    paned.set_start_child(Some(&list_area));
    paned.set_end_child(Some(&drawer));
    paned.set_resize_start_child(true);
    paned.set_resize_end_child(false);
    paned.set_shrink_end_child(true);
    paned.set_shrink_start_child(false);
    paned.set_wide_handle(true);

    // ---- Content header ----
    let title = adw::WindowTitle::new("All Sessions", "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Search (Ctrl+F)")
        .build();
    let sidebar_btn = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Toggle sidebar (F9)")
        .build();
    if let Some(texture) = LOGO.and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from_static(png)).ok()) {
        let logo = gtk::Image::from_paintable(Some(&texture));
        logo.set_pixel_size(28);
        logo.set_margin_start(4);
        logo.set_margin_end(4);
        logo.set_tooltip_text(Some("Claudia"));
        header.pack_start(&logo);
    }
    header.pack_start(&sidebar_btn);
    let new_btn = icon_button("folder-new-symbolic", "New session in a folder…");
    header.pack_start(&new_btn);
    header.pack_start(&search_btn);
    header.pack_start(&selection.button);
    let drawer_btn = gtk::ToggleButton::builder()
        .icon_name("utilities-terminal-symbolic")
        .tooltip_text("Toggle terminal drawer (Ctrl+`)")
        .sensitive(false)
        .build();
    let refresh_btn = icon_button("view-refresh-symbolic", "Rescan sessions (F5)");
    let theme_menu = gio::Menu::new();
    for t in Theme::ALL {
        theme_menu.append(Some(t.label()), Some(&format!("app.theme::{}", t.id())));
    }
    let menu = gio::Menu::new();
    menu.append_section(Some("Theme"), &theme_menu);
    let update_menu = gio::Menu::new();
    update_menu.append(Some("Check for Updates"), Some("app.check-updates"));
    menu.append_section(Some(&format!("Claudia {}", env!("CARGO_PKG_VERSION"))), &update_menu);
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main menu (F10)")
        .menu_model(&menu)
        .primary(true)
        .build();
    header.pack_end(&menu_btn);
    header.pack_end(&drawer_btn);
    header.pack_end(&refresh_btn);

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search titles, folders, branches…")
        .hexpand(true)
        .build();
    let search_clamp = adw::Clamp::builder().maximum_size(560).child(&search).build();
    let search_bar = gtk::SearchBar::builder().child(&search_clamp).build();
    search_bar.connect_entry(&search);
    search_bar.set_key_capture_widget(Some(&list_scroll));
    search_btn.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().build();

    let content_tv = adw::ToolbarView::new();
    content_tv.add_top_bar(&header);
    content_tv.add_top_bar(&search_bar);
    let banner = adw::Banner::new("");
    content_tv.add_top_bar(&banner);
    content_tv.set_content(Some(&paned));

    // Collapsible sidebar: toggled by the header button / F9, floats over the
    // content on narrow windows. Visibility is remembered between launches.
    let split = adw::OverlaySplitView::new();
    split.set_sidebar(Some(&sidebar_tv));
    split.set_content(Some(&content_tv));
    split.set_min_sidebar_width(230.0);
    split.set_max_sidebar_width(300.0);
    split.set_show_sidebar(!sidebar_hidden_flag().exists());
    split.bind_property("show-sidebar", &sidebar_btn, "active").bidirectional().sync_create().build();
    split.connect_show_sidebar_notify(|sv| {
        // Only persist explicit choices in wide mode, not auto-hides when narrow.
        if sv.is_collapsed() {
            return;
        }
        let flag = sidebar_hidden_flag();
        if sv.shows_sidebar() {
            let _ = std::fs::remove_file(flag);
        } else if let Some(dir) = flag.parent() {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(flag, "");
        }
    });
    {
        let act = gio::SimpleAction::new("toggle-sidebar", None);
        let sv = split.clone();
        act.connect_activate(move |_, _| sv.set_show_sidebar(!sv.shows_sidebar()));
        gapp.add_action(&act);
        gapp.set_accels_for_action("app.toggle-sidebar", &["F9"]);
    }

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&split));

    let window = adw::ApplicationWindow::builder()
        .application(gapp)
        .title("Claudia")
        .default_width(1150)
        .default_height(780)
        .content(&toasts)
        .width_request(360)
        .height_request(400)
        .build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 720sp").unwrap());
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    let app = Rc::new(App {
        window,
        toasts,
        banner,
        update: RefCell::new(UpdateStep::Idle),
        title,
        sidebar,
        list,
        stack,
        search,
        selection,
        paned,
        drawer,
        drawer_btn,
        tab_view,
        tab_bar,
        drop_area,
        dragging: RefCell::new(None),
        layouts: RefCell::new(Layouts::load()),
        summary,
        msg_btn,
        msg_list,
        focus_seq: Cell::new(0),
        theme: Cell::new(theme),
        theme_provider,
        iface: theme::interface_settings(),
        loading: Cell::new(false),
        rebuild_pending: Cell::new(false),
        keeping_place: Cell::new(false),
        syncing_drawer_btn: Cell::new(false),
        state: RefCell::new(State {
            sessions: vec![],
            row_ids: vec![],
            shown: HashMap::new(),
            sidebar_dirs: vec![],
            dir_filter: None,
            panes: vec![],
            messages: vec![],
        }),
    });

    // ---- Signals ----
    {
        let a = app.clone();
        app.sidebar.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let dir = a.state.borrow().sidebar_dirs.get(row.index() as usize).cloned().flatten();
            if a.state.borrow().dir_filter != dir {
                a.state.borrow_mut().dir_filter = dir;
                a.refilter();
            }
        });
    }
    {
        let a = app.clone();
        app.search.connect_search_changed(move |_| a.refilter());
    }
    {
        let a = app.clone();
        app.list.set_header_func(move |row, before| {
            row.set_header(a.folder_heading(row, before).as_ref());
        });
    }
    {
        let a = app.clone();
        app.list.connect_row_activated(move |_, row| {
            let Some(id) = a.row_id(row) else { return };
            if a.selection.ticked(&id).is_some() {
                a.toggle_selected(&id);
            } else {
                a.resume(&id);
            }
        });
    }
    {
        let a = app.clone();
        refresh_btn.connect_clicked(move |_| a.rescan());
    }
    {
        let a = app.clone();
        app.drawer_btn.connect_toggled(move |b| {
            if a.syncing_drawer_btn.get() {
                return;
            }
            if b.is_active() { a.show_drawer() } else { a.hide_drawer() }
        });
    }
    {
        let a = app.clone();
        hide_btn.connect_clicked(move |_| a.hide_drawer());
    }
    {
        let a = app.clone();
        ext_btn.connect_clicked(move |_| {
            if let Some(pane) = a.active_pane() {
                a.external(&pane.session_id);
            }
        });
    }
    {
        let a = app.clone();
        app.tab_view.connect_close_page(move |view, page| {
            a.save_layouts(); // while the tab's split is still there to record
            let closed: Vec<Rc<Pane>> = {
                let mut st = a.state.borrow_mut();
                let (closed, open) = std::mem::take(&mut st.panes).into_iter().partition(|p| p.on_page(page));
                st.panes = open;
                closed
            };
            // Free the terminals now, which ends their processes: the tab bar can
            // hold on to a closed page for as long as the drawer is hidden.
            if let Some(bin) = page.child().downcast_ref::<adw::Bin>() {
                bin.set_child(None::<&gtk::Widget>);
            }
            view.close_page_finish(page, true);
            for pane in &closed {
                a.update_row(&pane.session_id); // clear the status pill right away
            }
            a.agents_changed();
            a.rebuild_sidebar();
            a.rescan();
            glib::Propagation::Stop
        });
    }
    {
        let a = app.clone();
        app.tab_view.connect_n_pages_notify(move |v| {
            a.drawer_btn.set_sensitive(v.n_pages() > 0);
            if v.n_pages() == 0 {
                a.hide_drawer();
            }
        });
    }
    {
        let a = app.clone();
        app.tab_view.connect_selected_page_notify(move |_| {
            // The page is still being built when its first pane isn't in yet.
            if let Some(pane) = a.active_pane() {
                a.mark_seen(&pane);
            }
        });
    }
    app.set_up_dragging();
    app.set_up_selecting(&list_area);
    {
        let a = app.clone();
        app.window.connect_close_request(move |_| {
            a.save_layouts();
            glib::Propagation::Proceed
        });
    }
    {
        let a = app.clone();
        new_btn.connect_clicked(move |_| a.pick_folder());
    }
    {
        // Rescan when the window regains focus so new sessions show up.
        let a = app.clone();
        app.window.connect_is_active_notify(move |w| {
            if w.is_active() {
                a.rescan();
            }
        });
    }
    {
        // Keep "3h ago" labels fresh.
        let a = Rc::downgrade(&app);
        glib::timeout_add_seconds_local(60, move || match a.upgrade() {
            Some(a) => {
                a.rebuild_rows();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    {
        let a = Rc::downgrade(&app);
        glib::timeout_add_seconds_local(1, move || match a.upgrade() {
            Some(a) => {
                a.poll_messages();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    {
        let a = app.clone();
        app.banner.connect_button_clicked(move |_| a.update_clicked());
    }
    {
        app.check_updates(false);
        let a = Rc::downgrade(&app);
        glib::timeout_add_seconds_local(6 * 60 * 60, move || match a.upgrade() {
            Some(a) => {
                a.check_updates(false);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    // ---- Live theme following ----
    app.apply_theme();
    if let Some(iface) = &app.iface {
        let a = Rc::downgrade(&app);
        iface.connect_changed(None, move |_, key| {
            if matches!(key, "gtk-theme" | "monospace-font-name" | "color-scheme") {
                if let Some(a) = a.upgrade() {
                    a.apply_theme();
                }
            }
        });
    }
    {
        let a = Rc::downgrade(&app);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(a) = a.upgrade() {
                a.apply_theme();
            }
        });
    }

    // ---- Actions & shortcuts ----
    app.add_actions(gapp, &search_bar);

    app.window.present();
    app.rescan();
}

impl App {
    fn add_actions(self: &Rc<Self>, gapp: &adw::Application, search_bar: &gtk::SearchBar) {
        let string_action = |name: &str, f: Box<dyn Fn(&Rc<App>, &str)>| {
            let act = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let a = self.clone();
            act.connect_activate(move |_, p| {
                if let Some(s) = p.and_then(|v| v.get::<String>()) {
                    f(&a, &s);
                }
            });
            gapp.add_action(&act);
        };
        string_action("resume", Box::new(|a, id| a.resume(id)));
        string_action("external", Box::new(|a, id| a.external(id)));
        string_action("new-in", Box::new(|a, dir| a.new_in(dir)));
        string_action("resume-split", Box::new(|a, id| a.resume_split(id)));
        string_action("open-folder", Box::new(|a, dir| {
            let uri = gio::File::for_path(dir).uri();
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
                a.toast(&format!("Couldn't open folder: {e}"));
            }
        }));
        string_action("remove", Box::new(|a, id| a.confirm_remove(a.session(id).into_iter().collect())));
        string_action("select", Box::new(|a, id| a.toggle_selected(id)));
        string_action("copy", Box::new(|a, id| {
            let cwd = a.state.borrow().sessions.iter().find(|s| s.id == id).map(|s| s.cwd.clone());
            if let Some(cwd) = cwd {
                a.window.clipboard().set_text(&format!("cd {} && claude --resume {id}", shell_quote(&cwd)));
                a.toast("Resume command copied");
            }
        }));

        let simple = |name: &str, accels: &[&str], f: Box<dyn Fn(&Rc<App>)>| {
            let act = gio::SimpleAction::new(name, None);
            let a = self.clone();
            act.connect_activate(move |_, _| f(&a));
            gapp.add_action(&act);
            gapp.set_accels_for_action(&format!("app.{name}"), accels);
        };
        let sb = search_bar.clone();
        simple("search", &["<Ctrl>f"], Box::new(move |a| {
            sb.set_search_mode(true);
            a.search.grab_focus();
        }));
        simple("rescan", &["F5", "<Ctrl>r"], Box::new(|a| a.rescan()));
        simple("toggle-drawer", &["<Ctrl>grave"], Box::new(|a| {
            if a.drawer.is_visible() { a.hide_drawer() } else if a.tab_view.n_pages() > 0 { a.show_drawer() }
        }));
        simple("check-updates", &[], Box::new(|a| a.check_updates(true)));
        simple("split-right", &["<Ctrl><Shift>e"], Box::new(|a| a.split_active(Side::Right)));
        simple("split-down", &["<Ctrl><Shift>o"], Box::new(|a| a.split_active(Side::Bottom)));
        simple("next-agent", &["F6"], Box::new(|a| a.focus_next()));
        simple("close-agent", &["<Ctrl><Shift>w"], Box::new(|a| {
            if let Some(pane) = a.active_pane() {
                a.close_pane(&pane);
            }
        }));
        // Stateful, so the menu shows the current theme as a radio choice.
        let act = gio::SimpleAction::new_stateful(
            "theme",
            Some(glib::VariantTy::STRING),
            &self.theme.get().id().to_variant(),
        );
        let a = self.clone();
        act.connect_activate(move |act, p| {
            let Some(theme) = p.and_then(|v| v.str()).and_then(Theme::from_id) else { return };
            act.set_state(&theme.id().to_variant());
            a.set_theme(theme);
        });
        gapp.add_action(&act);

        simple("quit", &["<Ctrl>q"], Box::new(|a| a.window.close()));
    }

    fn set_theme(&self, theme: Theme) {
        self.theme.set(theme);
        adw::StyleManager::default().set_color_scheme(theme.color_scheme());
        // Dark -> OLED doesn't change light/dark, so no notify will do this for us.
        self.apply_theme();
        if let Err(e) = theme.save() {
            self.toast(&format!("Couldn't save theme: {e}"));
        }
    }

    fn apply_theme(&self) {
        let dark = adw::StyleManager::default().is_dark();
        let css = self.theme.get().css(self.iface.as_ref(), dark);
        self.theme_provider.load_from_string(&css);
        for pane in &self.state.borrow().panes {
            self.style_terminal(&pane.term);
        }
    }

    /// Terminal colours come from the active theme's view colours, so it matches the app.
    #[allow(deprecated)]
    fn style_terminal(&self, term: &vte4::Terminal) {
        let ctx = self.window.style_context();
        let dark = adw::StyleManager::default().is_dark();
        let rgba = |s: &str| gdk::RGBA::parse(s).unwrap();
        let bg = ctx.lookup_color("view_bg_color").unwrap_or_else(|| rgba(if dark { "#1e1e1e" } else { "#ffffff" }));
        let fg = ctx.lookup_color("view_fg_color").unwrap_or_else(|| rgba(if dark { "#ffffff" } else { "#1e1e1e" }));
        let accent = ctx.lookup_color("accent_bg_color").unwrap_or_else(|| rgba("#d97757"));
        let mut palette: Vec<gdk::RGBA> = PALETTE.iter().map(|c| rgba(c)).collect();
        if dark {
            palette[0] = bg; // "black" blends into the background
        } else {
            palette[7] = rgba("#5e5e5e");
            palette[15] = rgba("#1e1e1e");
        }
        let refs: Vec<&gdk::RGBA> = palette.iter().collect();
        term.set_colors(Some(&fg), Some(&bg), &refs);
        term.set_color_cursor(Some(&accent));
        term.set_color_cursor_foreground(Some(&bg));
        term.set_font(Some(&pango::FontDescription::from_string(&theme::monospace_font(self.iface.as_ref()))));
    }

    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(msg).timeout(2).build());
    }

    fn rescan(self: &Rc<Self>) {
        if self.loading.replace(true) {
            return;
        }
        if self.state.borrow().sessions.is_empty() {
            self.stack.set_visible_child_name("loading");
        }
        let a = self.clone();
        glib::spawn_future_local(async move {
            let mut sessions = gio::spawn_blocking(scan).await.unwrap_or_default();
            sessions.retain(|s| s.path.exists()); // some may have been removed meanwhile
            a.loading.set(false);
            if a.state.borrow().sessions == sessions && !a.state.borrow().row_ids.is_empty() {
                return; // nothing changed — don't churn the UI
            }
            a.state.borrow_mut().sessions = sessions;
            a.rebuild_sidebar();
            a.rebuild_rows();
        });
    }

    fn rebuild_sidebar(&self) {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for s in &self.state.borrow().sessions {
            match counts.iter_mut().find(|(d, _)| *d == s.cwd) {
                Some((_, n)) => *n += 1,
                None => counts.push((s.cwd.clone(), 1)),
            }
        }
        counts.sort_by(|a, b| short_path(&a.0).to_lowercase().cmp(&short_path(&b.0).to_lowercase()));
        let total = self.state.borrow().sessions.len();

        let mut dirs_vec: Vec<Option<String>> = vec![None];
        self.sidebar.remove_all();
        self.sidebar.append(&sidebar_row("view-list-symbolic", "All Sessions", "Every session on this machine", total, 0));
        for (dir, n) in &counts {
            let live = self.state.borrow().panes.iter().filter(|p| p.is_live() && project_root(&p.dir) == dir).count();
            let (icon, label) = folder_label(dir);
            self.sidebar.append(&sidebar_row(icon, &label, &short_path(dir), *n, live));
            dirs_vec.push(Some(dir.clone()));
        }

        let current = self.state.borrow().dir_filter.clone();
        let idx = dirs_vec.iter().position(|d| *d == current).unwrap_or(0);
        self.state.borrow_mut().sidebar_dirs = dirs_vec;
        if idx == 0 {
            self.state.borrow_mut().dir_filter = None;
        }
        self.sidebar.select_row(self.sidebar.row_at_index(idx as i32).as_ref());
    }

    fn rebuild_rows(self: &Rc<Self>) {
        if MENU_OPEN.get() {
            // Retry once the menu is closed.
            if !self.rebuild_pending.replace(true) {
                let a = self.clone();
                glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
                    if MENU_OPEN.get() {
                        return glib::ControlFlow::Continue;
                    }
                    a.rebuild_pending.set(false);
                    a.rebuild_rows();
                    glib::ControlFlow::Break
                });
            }
            return;
        }
        self.keep_place();
        self.list.remove_all();
        let ids = by_folder(&self.state.borrow().sessions).iter().map(|s| s.id.clone()).collect();
        self.state.borrow_mut().row_ids = ids;
        let st = self.state.borrow();
        self.selection.keep_only(&st.sessions);
        for s in by_folder(&st.sessions) {
            let status = st.panes.iter().find(|p| p.session_id == s.id).map(|p| p.status.get());
            self.list.append(&session_row(s, status, self.selection.ticked(&s.id)));
        }
        drop(st);
        self.refilter();
    }

    /// The heading above a row that starts a folder. None are needed when showing
    /// just one folder, as the title bar names it.
    fn folder_heading(&self, row: &gtk::ListBoxRow, before: Option<&gtk::ListBoxRow>) -> Option<gtk::Widget> {
        let dir = |r: &gtk::ListBoxRow| self.row_id(r).and_then(|id| self.session(&id)).map(|s| s.cwd);
        let here = dir(row)?;
        if self.state.borrow().dir_filter.is_some() || before.and_then(dir).as_ref() == Some(&here) {
            return None;
        }
        let count = self.state.borrow().shown.get(&here).copied().unwrap_or(0);
        let heading = folder_heading(&here, count);
        if before.is_none() {
            heading.add_css_class("first");
        }
        Some(heading.upcast())
    }

    /// Call before replacing rows. GTK loses the focused row and scrolls elsewhere,
    /// so this puts both back once the new rows have been laid out.
    fn keep_place(self: &Rc<Self>) {
        let Some(scroll) = self.list.ancestor(gtk::ScrolledWindow::static_type()) else { return };
        if self.keeping_place.replace(true) {
            return;
        }
        let adj = scroll.downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
        let top = adj.value();
        let focused = self.list.focus_child().and_downcast::<gtk::ListBoxRow>().and_then(|r| self.row_id(&r));
        let a = self.clone();
        glib::idle_add_local_once(move || {
            a.keeping_place.set(false);
            // Unless the focus has since gone somewhere else, such as a terminal.
            let lost = gtk::prelude::GtkWindowExt::focus(&a.window).is_none_or(|w| w.is_ancestor(&a.list));
            if let (true, Some(id)) = (lost, focused) {
                let idx = a.state.borrow().row_ids.iter().position(|r| *r == id);
                if let Some(row) = idx.and_then(|i| a.list.row_at_index(i as i32)) {
                    row.grab_focus();
                }
            }
            adj.set_value(top);
        });
    }

    /// Redraws one session's row (e.g. its status pill) without touching the rest.
    fn update_row(self: &Rc<Self>, id: &str) {
        if MENU_OPEN.get() {
            self.rebuild_rows(); // defers until the menu closes
            return;
        }
        let idx = self.state.borrow().row_ids.iter().position(|r| r == id);
        let (Some(idx), Some(s)) = (idx, self.session(id)) else { return };
        let status = self.pane(id).map(|p| p.status.get());
        let Some(old) = self.list.row_at_index(idx as i32) else { return };
        let row = session_row(&s, status, self.selection.ticked(id));
        row.set_visible(old.is_visible());
        for class in ["group-start", "group-end"].into_iter().filter(|c| old.has_css_class(c)) {
            row.add_css_class(class);
        }
        self.keep_place();
        self.list.remove(&old);
        self.list.insert(&row, idx as i32);
    }

    fn refilter(&self) {
        let st = self.state.borrow();
        let q = self.search.text().to_lowercase();
        let mut shown: HashMap<String, usize> = HashMap::new();
        let mut last: Option<(gtk::ListBoxRow, &str)> = None;
        for (i, id) in st.row_ids.iter().enumerate() {
            let Some(row) = self.list.row_at_index(i as i32) else { continue };
            let Some(s) = st.sessions.iter().find(|s| &s.id == id) else { continue };
            let show = st.dir_filter.as_ref().is_none_or(|d| &s.cwd == d)
                && (q.is_empty()
                    || s.title.to_lowercase().contains(&q)
                    || s.cwd.to_lowercase().contains(&q)
                    || s.branch.to_lowercase().contains(&q));
            row.set_visible(show);
            row.remove_css_class("group-start");
            row.remove_css_class("group-end");
            if !show {
                continue;
            }
            *shown.entry(s.cwd.clone()).or_default() += 1;
            // Round the corners where one folder's card ends and the next begins.
            if last.as_ref().is_none_or(|(_, dir)| *dir != s.cwd) {
                row.add_css_class("group-start");
                if let Some((end, _)) = &last {
                    end.add_css_class("group-end");
                }
            }
            last = Some((row, &s.cwd));
        }
        if let Some((end, _)) = &last {
            end.add_css_class("group-end");
        }
        let visible: usize = shown.values().sum();
        let heading = match &st.dir_filter {
            Some(d) => short_path(d),
            None => "All Sessions".into(),
        };
        self.title.set_title(&heading);
        self.title.set_subtitle(&format!("{visible} session{}", if visible == 1 { "" } else { "s" }));
        if !self.loading.get() || !st.sessions.is_empty() {
            self.stack.set_visible_child_name(if visible == 0 { "empty" } else { "list" });
        }
        drop(st);
        self.state.borrow_mut().shown = shown;
        self.list.invalidate_headers();
        self.selection_changed();
    }

    // ---- Drawer ----

    fn set_drawer_btn(&self, active: bool) {
        self.syncing_drawer_btn.set(true);
        self.drawer_btn.set_active(active);
        self.syncing_drawer_btn.set(false);
    }

    // The drawer opens and closes in one step: animating it would resize the
    // terminal every frame, and Claude redraws its whole screen on each resize.
    fn show_drawer(&self) {
        self.set_drawer_btn(true);
        if self.drawer.is_visible() {
            return;
        }
        let h = self.paned.height() as f64;
        self.paned.set_position((h * 0.40).max(160.0) as i32);
        self.drawer.set_visible(true);
    }

    fn hide_drawer(&self) {
        self.set_drawer_btn(false);
        self.drawer.set_visible(false);
    }

    // ---- Updates ----

    fn set_update(&self, step: UpdateStep, text: &str, button: Option<&str>) {
        self.banner.set_title(text);
        self.banner.set_button_label(button);
        self.banner.set_revealed(true);
        self.update.replace(step);
    }

    /// `manual`: the user asked, so also report "up to date" and errors.
    fn check_updates(self: &Rc<Self>, manual: bool) {
        if !matches!(*self.update.borrow(), UpdateStep::Idle | UpdateStep::Available(_)) {
            return; // the banner already shows an update in progress
        }
        let a = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(update::check).await.unwrap_or_else(|_| Err("internal error".into()));
            if !matches!(*a.update.borrow(), UpdateStep::Idle | UpdateStep::Available(_)) {
                return;
            }
            match result {
                Ok(Some(u)) => {
                    let text = format!("Claudia {} is available", u.version);
                    let button = if update::can_install() { "Update" } else { "View Release" };
                    a.set_update(UpdateStep::Available(u), &text, Some(button));
                }
                Ok(None) if manual => a.toast("Claudia is up to date"),
                Err(e) if manual => a.toast(&format!("Couldn't check for updates: {e}")),
                _ => {}
            }
        });
    }

    fn update_clicked(self: &Rc<Self>) {
        let step = self.update.replace(UpdateStep::Idle);
        match step {
            UpdateStep::Available(u) if !update::can_install() => {
                self.update.replace(UpdateStep::Available(u));
                if let Err(e) = gio::AppInfo::launch_default_for_uri(update::RELEASES_PAGE, None::<&gio::AppLaunchContext>) {
                    self.toast(&format!("Couldn't open the browser: {e}"));
                }
            }
            UpdateStep::Available(u) => {
                self.set_update(UpdateStep::Installing, &format!("Downloading Claudia {}…", u.version), None);
                let a = self.clone();
                glib::spawn_future_local(async move {
                    let job = u.clone();
                    let result = gio::spawn_blocking(move || update::install(&job)).await;
                    match result.unwrap_or_else(|_| Err("internal error".into())) {
                        Ok(path) => {
                            let text = format!("Claudia {} is installed", u.version);
                            a.set_update(UpdateStep::Installed(path), &text, Some("Restart"));
                        }
                        Err(e) => a.set_update(UpdateStep::Available(u), &format!("Update failed: {e}"), Some("Try Again")),
                    }
                });
            }
            UpdateStep::Installed(path) => {
                self.update.replace(UpdateStep::Installed(path.clone()));
                self.restart(path);
            }
            other => {
                self.update.replace(other);
            }
        }
    }

    /// Restarts into the new version, asking first if that would stop agents.
    fn restart(self: &Rc<Self>, path: std::path::PathBuf) {
        let quit = move |a: &App| {
            a.save_layouts();
            RESTART.set(Some(path.clone()));
            if let Some(app) = a.window.application() {
                app.quit();
            }
        };
        let live = self.state.borrow().panes.iter().filter(|p| p.is_live()).count();
        if live == 0 {
            quit(self);
            return;
        }
        let dialog = adw::AlertDialog::new(
            Some("Restart Claudia?"),
            Some(&format!(
                "This stops {live} open agent{}. You can resume the sessions afterwards, or restart later.",
                if live == 1 { "" } else { "s" }
            )),
        );
        dialog.add_responses(&[("cancel", "Later"), ("restart", "Restart")]);
        dialog.set_response_appearance("restart", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let a = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "restart" {
                quit(&a);
            }
        });
        dialog.present(Some(&self.window));
    }

    // ---- Agents ----

    fn pane(&self, session_id: &str) -> Option<Rc<Pane>> {
        self.state.borrow().panes.iter().find(|p| p.session_id == session_id).cloned()
    }

    fn panes_on(&self, page: &adw::TabPage) -> Vec<Rc<Pane>> {
        self.state.borrow().panes.iter().filter(|p| p.on_page(page)).cloned().collect()
    }

    /// The most recently focused agent in the selected tab.
    fn active_pane(&self) -> Option<Rc<Pane>> {
        let page = self.tab_view.selected_page()?;
        self.panes_on(&page).into_iter().max_by_key(|p| p.focus_seq.get())
    }

    fn focus_pane(&self, pane: &Pane) {
        self.touch(pane);
        if let Some(page) = pane.page.borrow().as_ref() {
            self.tab_view.set_selected_page(page);
        }
        self.show_drawer();
        pane.term.grab_focus();
    }

    fn touch(&self, pane: &Pane) {
        self.focus_seq.set(self.focus_seq.get() + 1);
        pane.focus_seq.set(self.focus_seq.get());
    }

    fn mark_seen(&self, pane: &Pane) {
        if pane.unseen.replace(false) {
            self.agents_changed();
        }
    }

    fn focus_next(&self) {
        let (Some(page), Some(active)) = (self.tab_view.selected_page(), self.active_pane()) else { return };
        let panes = self.panes_on(&page);
        let i = panes.iter().position(|p| Rc::ptr_eq(p, &active)).unwrap_or(0);
        self.focus_pane(&panes[(i + 1) % panes.len()]);
    }

    /// Refreshes everything that describes agents: pane headers, tabs, summary.
    fn agents_changed(&self) {
        let panes = self.state.borrow().panes.clone();
        for p in &panes {
            let shared = p.is_live()
                && p.worktree.is_none()
                && panes.iter().any(|o| !Rc::ptr_eq(o, p) && o.is_live() && o.worktree.is_none() && o.dir == p.dir);
            p.render(shared);
        }
        for i in 0..self.tab_view.n_pages() {
            let page = self.tab_view.nth_page(i);
            let here: Vec<&Rc<Pane>> = panes.iter().filter(|p| p.on_page(&page)).collect();
            let Some(first) = here.first() else { continue };
            if here.len() > 1 {
                page.set_title(&format!("{} · {} agents", dir_name(project_root(&first.dir)), here.len()));
                page.child().add_css_class("split");
            } else {
                page.set_title(&first.title.borrow());
                page.child().remove_css_class("split");
            }
            page.set_tooltip(&glib::markup_escape_text(&short_path(project_root(&first.dir))));
            // A still icon: a spinner would redraw the tab bar the whole time.
            let working = here.iter().any(|p| p.status.get() == Status::Working);
            let icon = gio::ThemedIcon::new(if working { "system-run-symbolic" } else { "utilities-terminal-symbolic" });
            if !page.icon().is_some_and(|old| old.equal(Some(&icon))) {
                page.set_icon(Some(&icon));
            }
            page.set_needs_attention(here.iter().any(|p| p.unseen.get()));
        }
        let count = |s: Status| panes.iter().filter(|p| p.status.get() == s).count();
        let live = panes.iter().filter(|p| p.is_live()).count();
        let mut parts = vec![format!("{live} agent{}", if live == 1 { "" } else { "s" })];
        for (n, what) in [(count(Status::Working), "working"), (count(Status::Waiting), "your turn")] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        self.summary.set_label(&parts.join(" · "));
    }

    fn title_changed(self: &Rc<Self>, pane: &Rc<Pane>, title: &str) {
        let Some((status, topic)) = parse_title(title) else { return };
        let old = pane.status.replace(status);
        let retitled = topic.is_some_and(|t| pane.title.replace(t.clone()) != t);
        if old == status && !retitled {
            return; // just the spinner turning
        }
        if old == Status::Working && status != Status::Working && !pane.term.has_focus() {
            pane.unseen.set(true);
        } else if status == Status::Working {
            pane.unseen.set(false);
        }
        self.agents_changed();
        if old != status {
            if self.session(&pane.session_id).is_none() {
                self.rescan(); // a new session was just saved
            }
            self.update_row(&pane.session_id);
            if (old == Status::Exited) != (status == Status::Exited) {
                self.rebuild_sidebar();
            }
        }
    }

    /// Shows messages the open agents have sent each other since the last poll.
    fn poll_messages(&self) {
        let panes = self.state.borrow().panes.clone();
        let mut events = Vec::new();
        for p in &panes {
            for event in p.tail.borrow_mut().poll() {
                if let Event::Image { text, dir } = event {
                    let dir = dir.unwrap_or_else(|| p.dir.clone());
                    for path in images::find(&text, dir.as_ref()) {
                        p.images.add(path, p.root.height());
                    }
                } else {
                    events.push((p.clone(), event));
                }
            }
        }
        if events.is_empty() {
            return;
        }
        let peers = comms::peers();
        let open = |session: Option<&str>| panes.iter().find(|p| Some(p.session_id.as_str()) == session);
        for (pane, event) in events {
            let me = (pane.title.borrow().clone(), Some(pane.color));
            match event {
                Event::Image { .. } => {} // shown above
                Event::Sent { msg_id, to, text } => {
                    let to = comms::bare_name(&to).to_owned();
                    // Names needn't be unique; only colour the match when it is certain.
                    let mut named = peers.iter().filter(|p| p.name == to);
                    let peer = named.next().filter(|_| named.next().is_none());
                    let color = open(peer.map(|p| p.session_id.as_str())).map(|p| p.color);
                    pane.show_bubble(&format!("→ To {to}: {text}"), color);
                    let mut st = self.state.borrow_mut();
                    let known = msg_id.is_some() && st.messages.iter().any(|m| m.msg_id == msg_id);
                    if !known {
                        st.messages.push(Message { msg_id, from: me, to: (to, color), text, received: false });
                    }
                }
                Event::Received { msg_id, from, from_pid, text } => {
                    let peer = peers.iter().find(|p| Some(p.pid) == from_pid);
                    let color = open(peer.map(|p| p.session_id.as_str())).map(|p| p.color);
                    pane.show_bubble(&format!("← From {from}: {text}"), color);
                    let mut st = self.state.borrow_mut();
                    match st.messages.iter_mut().find(|m| m.msg_id.as_ref() == Some(&msg_id)) {
                        Some(m) => {
                            m.received = true;
                            m.to = me;
                        }
                        None => st.messages.push(Message {
                            msg_id: Some(msg_id),
                            from: (from, color),
                            to: me,
                            text,
                            received: true,
                        }),
                    }
                }
            }
        }
        let mut st = self.state.borrow_mut();
        let extra = st.messages.len().saturating_sub(100);
        st.messages.drain(..extra);
        self.msg_list.remove_all();
        for m in st.messages.iter().rev() {
            self.msg_list.append(&message_row(m));
        }
        self.msg_btn.set_label(&format!("⇄ {}", st.messages.len()));
        self.msg_btn.set_visible(true);
    }

    fn split_active(self: &Rc<Self>, side: Side) {
        if let Some(pane) = self.active_pane() {
            self.split_pane(&pane, side, false);
        }
    }

    /// Starts another agent on the same project, next to `pane`.
    fn split_pane(self: &Rc<Self>, pane: &Rc<Pane>, side: Side, own_worktree: bool) {
        // Until Claude creates it, only the pane knows which worktree it is in.
        let dir = match &pane.worktree {
            Some(w) => {
                let wt = format!("{}/.claude/worktrees/{w}", project_root(&pane.dir));
                if std::path::Path::new(&wt).is_dir() { wt } else { pane.dir.clone() }
            }
            None => pane.dir.clone(),
        };
        self.open_agent(new_launch(&dir, own_worktree), Seating::beside(pane, side));
    }

    fn close_pane(self: &Rc<Self>, pane: &Rc<Pane>) {
        let Some(page) = pane.page.borrow().clone() else { return };
        if self.panes_on(&page).len() <= 1 {
            self.tab_view.close_page(&page);
            return;
        }
        self.state.borrow_mut().panes.retain(|p| !Rc::ptr_eq(p, pane));
        let root = pane.root.upcast_ref();
        if let Some((split, other)) = agents::neighbour(root) {
            let here = self.panes_on(&page);
            let beside = here.iter().filter(|p| agents::holds(&other, p)).map(|p| p.session_id.clone());
            self.layouts.borrow_mut().leave_seat(Seat {
                id: pane.session_id.clone(),
                beside: beside.collect(),
                side: Side::new(
                    split.orientation() == gtk::Orientation::Vertical,
                    split.start_child().as_ref() == Some(root),
                ),
            });
        }
        agents::unsplit(root);
        // Not at once: when the computer shuts down, agents exit one by one
        // just before we do, and that shouldn't undo the saved split.
        let a = self.clone();
        glib::timeout_add_seconds_local_once(2, move || a.save_layouts());
        self.agents_changed();
        self.update_row(&pane.session_id);
        self.rebuild_sidebar();
        if self.tab_view.selected_page().as_ref() == Some(&page) {
            if let Some(next) = self.active_pane() {
                next.term.grab_focus();
            }
        }
        self.rescan();
    }

    /// Remembers which sessions are split together, for the next time they open.
    fn save_layouts(&self) {
        let panes = self.state.borrow().panes.clone();
        let pages = (0..self.tab_view.n_pages()).map(|i| self.tab_view.nth_page(i));
        let trees = pages.filter_map(|p| p.child().downcast::<adw::Bin>().ok()?.child());
        let open = trees.filter_map(|t| agents::snapshot(&t, &panes)).collect();
        let mut layouts = self.layouts.borrow_mut();
        layouts.update(open);
        if let Err(e) = layouts.save() {
            eprintln!("Couldn't save the split layout: {e}");
        }
    }

    fn new_tab(&self, content: &gtk::Widget) -> adw::TabPage {
        let bin = adw::Bin::new();
        bin.set_child(Some(content));
        let page = self.tab_view.append(&bin);
        page.set_icon(Some(&gio::ThemedIcon::new("utilities-terminal-symbolic")));
        page
    }

    /// Runs Claude in a new tab, or beside agents already open.
    fn open_agent(self: &Rc<Self>, launch: Launch, seating: Option<Seating>) {
        let pane = self.create_pane(&launch);
        let page = match seating {
            Some(s) => {
                agents::split(&s.at, pane.root.upcast_ref(), s.side, None);
                s.page
            }
            None => self.new_tab(pane.root.upcast_ref()),
        };
        pane.page.replace(Some(page));
        self.run(&pane, &launch);
        self.opened(&[pane.clone()], &pane);
    }

    /// Reopens sessions the way they were last split.
    fn open_group(self: &Rc<Self>, group: &Node, focus: &str) {
        let mut opened = Vec::new();
        let tree = agents::build(group, &mut |id| {
            let session = self.session(id).expect("caller checked the sessions exist");
            let launch = resume_launch(&session);
            let pane = self.create_pane(&launch);
            opened.push((pane.clone(), launch));
            pane.root.clone().upcast()
        });
        let page = self.new_tab(&tree);
        for (pane, launch) in &opened {
            pane.page.replace(Some(page.clone()));
            self.run(pane, launch);
        }
        let panes: Vec<Rc<Pane>> = opened.into_iter().map(|(p, _)| p).collect();
        if let Some(p) = panes.iter().find(|p| p.session_id == focus) {
            self.opened(&panes, p);
        }
        self.toast(&format!("Reopened {} agents that were split together", panes.len()));
    }

    /// Updates the window after `panes` were added.
    fn opened(self: &Rc<Self>, panes: &[Rc<Pane>], focus: &Rc<Pane>) {
        self.agents_changed();
        self.save_layouts();
        self.focus_pane(focus);
        let ids: Vec<String> = panes.iter().map(|p| p.session_id.clone()).collect();
        let a = self.clone();
        glib::idle_add_local_once(move || {
            for id in &ids {
                a.update_row(id);
            }
            a.rebuild_sidebar();
        });
    }

    /// Makes a terminal that isn't in a tab yet. Handlers only hold weak pane
    /// references, so a closed terminal is freed and its process ends.
    fn create_pane(self: &Rc<Self>, launch: &Launch) -> Rc<Pane> {
        let term = vte4::Terminal::new();
        term.set_scrollback_lines(20_000);
        term.set_mouse_autohide(true);
        term.set_cursor_blink_mode(vte4::CursorBlinkMode::On);
        term.set_vexpand(true);
        term.set_hexpand(true);
        self.style_terminal(&term);

        // Ctrl+Shift+C / Ctrl+Shift+V like a normal terminal.
        let keys = gtk::EventControllerKey::new();
        let t = term.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(t) = t.upgrade() else { return glib::Propagation::Proceed };
            let cs = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
            if mods & cs == cs {
                match key.to_lower() {
                    gdk::Key::c => {
                        t.copy_clipboard_format(vte4::Format::Text);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::v => {
                        t.paste_clipboard();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        term.add_controller(keys);

        let pane = {
            let color = agents::pick_color(&self.state.borrow().panes);
            Rc::new(Pane::new(launch, term.clone(), color))
        };
        self.add_pane_actions(&pane);
        self.make_draggable(&pane);

        let focus = gtk::EventControllerFocus::new();
        let (a, p) = (self.clone(), Rc::downgrade(&pane));
        focus.connect_enter(move |_| {
            if let Some(p) = p.upgrade() {
                a.touch(&p);
                a.mark_seen(&p);
            }
        });
        pane.root.add_controller(focus);

        let (a, p) = (self.clone(), Rc::downgrade(&pane));
        term.connect_window_title_changed(move |t| {
            if let (Some(p), Some(title)) = (p.upgrade(), t.window_title()) {
                a.title_changed(&p, &title);
            }
        });
        let (a, p) = (self.clone(), Rc::downgrade(&pane));
        term.connect_child_exited(move |_, _| {
            // The shell may be exiting because this pane was already closed.
            if let Some(p) = p.upgrade().filter(|p| a.is_open(p)) {
                a.close_pane(&p);
            }
        });

        self.state.borrow_mut().panes.push(pane.clone());
        pane
    }

    fn run(self: &Rc<Self>, pane: &Rc<Pane>, launch: &Launch) {
        // The title tells us Claude has quit and only the shell is left.
        let script = format!(
            "{}claude {}; printf '\\033]0;{EXITED_TITLE}\\007'; exec \"${{SHELL:-bash}}\" -l",
            if OUR_RENDERER.get() { "unset GSK_RENDERER; " } else { "" },
            launch.args
        );
        let (a, p) = (self.clone(), Rc::downgrade(pane));
        pane.term.spawn_async(
            vte4::PtyFlags::DEFAULT,
            Some(&launch.dir),
            &["/bin/bash", "-lc", &script],
            &[],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            move |res| {
                if let Err(e) = res {
                    a.toast(&format!("Failed to start terminal: {e}"));
                    if let Some(p) = p.upgrade().filter(|p| a.is_open(p)) {
                        a.close_pane(&p);
                    }
                }
            },
        );
    }

    fn is_open(&self, pane: &Rc<Pane>) -> bool {
        self.state.borrow().panes.iter().any(|p| Rc::ptr_eq(p, pane))
    }

    /// Actions behind the pane header's buttons.
    fn add_pane_actions(self: &Rc<Self>, pane: &Rc<Pane>) {
        let group = gio::SimpleActionGroup::new();
        for (name, own_worktree) in [("split", false), ("split-worktree", true)] {
            let act = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            act.set_enabled(!own_worktree || in_git_repo(&pane.dir));
            let (a, p) = (self.clone(), Rc::downgrade(pane));
            act.connect_activate(move |_, side| {
                let down = side.and_then(|v| v.str()) == Some("down");
                let side = if down { Side::Bottom } else { Side::Right };
                if let Some(p) = p.upgrade() {
                    a.split_pane(&p, side, own_worktree);
                }
            });
            group.add_action(&act);
        }
        let act = gio::SimpleAction::new("close", None);
        let (a, p) = (self.clone(), Rc::downgrade(pane));
        act.connect_activate(move |_, _| {
            if let Some(p) = p.upgrade() {
                a.close_pane(&p);
            }
        });
        group.add_action(&act);
        pane.root.insert_action_group("pane", Some(&group));
    }

    fn session(&self, id: &str) -> Option<Session> {
        self.state.borrow().sessions.iter().find(|s| s.id == id).cloned()
    }

    fn resume(self: &Rc<Self>, id: &str) {
        if let Some(pane) = self.pane(id) {
            self.focus_pane(&pane);
            return;
        }
        let Some(s) = self.session(id) else { return };
        if !s.dir_exists {
            self.toast("That session's folder no longer exists");
            return;
        }
        let group = self.layouts.borrow().group_of(id).cloned().and_then(|g| {
            g.retain(&|m| self.pane(m).is_none() && self.session(m).is_some_and(|s| s.dir_exists))
        });
        match group {
            Some(group @ Node::Split { .. }) => self.open_group(&group, id),
            _ => self.open_agent(resume_launch(&s), self.old_seat(id)),
        }
    }

    /// Where a session that was closed on its own used to be, if its neighbours are open.
    fn old_seat(&self, id: &str) -> Option<Seating> {
        let open: Vec<String> = self.state.borrow().panes.iter().map(|p| p.session_id.clone()).collect();
        let (beside, side) = self.layouts.borrow().seat(id, &open)?;
        let page = self.pane(beside.first()?)?.page.borrow().clone()?;
        let panes: Vec<Rc<Pane>> = beside.iter().filter_map(|b| self.pane(b)).filter(|p| p.on_page(&page)).collect();
        Some(Seating { at: agents::common_part(&panes)?, page, side })
    }

    /// Resumes a session beside the agents already open on its project.
    fn resume_split(self: &Rc<Self>, id: &str) {
        let Some(s) = self.session(id) else { return };
        let beside = {
            let st = self.state.borrow();
            st.panes
                .iter()
                .filter(|p| project_root(&p.dir) == project_root(&s.cwd))
                .max_by_key(|p| p.focus_seq.get())
                .cloned()
        };
        match beside {
            Some(at) if self.pane(id).is_none() && s.dir_exists => {
                // Cut across the longer side to keep panes usable.
                let wide = at.root.width() >= at.root.height();
                let side = if wide { Side::Right } else { Side::Bottom };
                self.layouts.borrow_mut().forget_seat(id);
                self.open_agent(resume_launch(&s), Seating::beside(&at, side));
            }
            _ => self.resume(id),
        }
    }

    fn remove(self: &Rc<Self>, chosen: &[Session]) {
        let mut gone = Vec::new();
        let mut err = None;
        for s in chosen {
            // Close its terminal first, if open.
            if let Some(pane) = self.pane(&s.id) {
                self.close_pane(&pane);
            }
            // Trash the transcript plus its sibling folder (subagent logs, tool output).
            let trash = |p: &std::path::Path| match p.exists() {
                true => gio::File::for_path(p).trash(None::<&gio::Cancellable>),
                false => Ok(()),
            };
            match trash(&s.path) {
                Ok(()) => {
                    self.layouts.borrow_mut().forget_seat(&s.id);
                    gone.push(s.id.clone());
                    err = trash(&s.path.with_extension("")).err().or(err);
                }
                Err(e) => err = Some(e),
            }
        }
        match (err, chosen.len()) {
            (Some(e), 1) => self.toast(&format!("Couldn't remove session: {e}")),
            (Some(e), n) => self.toast(&format!("Removed {} of {n} sessions: {e}", gone.len())),
            (None, 1) => self.toast("Session moved to Trash"),
            (None, n) => self.toast(&format!("{n} sessions moved to Trash")),
        }
        self.state.borrow_mut().sessions.retain(|s| !gone.contains(&s.id));
        self.rebuild_sidebar();
        self.rebuild_rows();
    }

    fn new_in(self: &Rc<Self>, dir: &str) {
        self.open_agent(new_launch(dir, false), None);
    }

    fn external(&self, id: &str) {
        let Some(s) = self.session(id) else {
            self.toast("This agent has no saved session yet");
            return;
        };
        if let Err(e) = launch_external(&s.cwd, &format!("--resume {}", shell_quote(&s.id))) {
            self.toast(&e);
        }
    }

    fn pick_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title("Start Claude in…").modal(true).build();
        if let Some(d) = self.state.borrow().dir_filter.clone() {
            dialog.set_initial_folder(Some(&gio::File::for_path(d)));
        }
        let a = self.clone();
        dialog.select_folder(Some(&self.window), None::<&gio::Cancellable>, move |res| {
            if let Ok(f) = res {
                if let Some(p) = f.path() {
                    a.new_in(&p.to_string_lossy());
                }
            }
        });
    }
}

fn resume_launch(s: &Session) -> Launch {
    Launch {
        dir: s.cwd.clone(),
        args: format!("--resume {}", shell_quote(&s.id)),
        title: s.title.clone(),
        session_id: s.id.clone(),
        worktree: None,
    }
}

/// A fresh session. Its id is chosen here so the pane can be matched to its row.
fn new_launch(dir: &str, own_worktree: bool) -> Launch {
    let session_id = glib::uuid_string_random().to_string();
    let mut args = format!("--session-id {session_id}");
    let worktree = own_worktree.then(|| format!("agent-{}", &session_id[..6]));
    if let Some(w) = &worktree {
        args.push_str(&format!(" --worktree {w}"));
    }
    // Worktrees branch off the main checkout, even when split from another worktree.
    let dir = if own_worktree { project_root(dir) } else { dir }.to_owned();
    Launch { title: format!("New · {}", dir_name(&dir)), dir, args, session_id, worktree }
}

fn message_row(m: &Message) -> gtk::ListBoxRow {
    let who = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for (i, (name, color)) in [&m.from, &m.to].into_iter().enumerate() {
        if i == 1 {
            who.append(&gtk::Label::new(Some("→")));
        }
        let dot = gtk::Label::new(Some("●"));
        dot.add_css_class("agent-dot");
        dot.add_css_class(&agents::color_class(*color));
        who.append(&dot);
        let l = gtk::Label::builder().label(name).ellipsize(pango::EllipsizeMode::End).css_classes(["heading"]).build();
        who.append(&l);
    }
    if m.received {
        let l = gtk::Label::new(Some("✓"));
        l.set_tooltip_text(Some("Received"));
        who.append(&l);
    }
    let text = gtk::Label::builder().label(&m.text).xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    b.append(&who);
    b.append(&text);
    gtk::ListBoxRow::builder().child(&b).activatable(false).build()
}

/// Icon and short name for a project folder.
fn folder_label(dir: &str) -> (&'static str, String) {
    if dirs::home_dir().is_some_and(|h| h == std::path::Path::new(dir)) {
        ("user-home-symbolic", "Home".into())
    } else {
        let name = std::path::Path::new(dir).file_name().map(|n| n.to_string_lossy().into_owned());
        ("folder-symbolic", name.unwrap_or_else(|| dir.to_owned()))
    }
}

/// Names the folder above its sessions in the list.
fn folder_heading(dir: &str, count: usize) -> gtk::Box {
    let (icon, label) = folder_label(dir);
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    b.add_css_class("folder-heading");
    b.append(&gtk::Image::from_icon_name(icon));
    let name = gtk::Label::new(Some(&label));
    name.add_css_class("name");
    b.append(&name);
    let path = gtk::Label::builder()
        .label(short_path(dir))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .tooltip_text(dir)
        .build();
    path.add_css_class("path");
    b.append(&path);
    let badge = gtk::Label::new(Some(&count.to_string()));
    badge.add_css_class("count-badge");
    badge.set_valign(gtk::Align::Center);
    b.append(&badge);
    b
}

fn sidebar_row(icon: &str, label: &str, tooltip: &str, count: usize, live: usize) -> gtk::ListBoxRow {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    b.set_margin_top(4);
    b.set_margin_bottom(4);
    b.append(&gtk::Image::from_icon_name(icon));
    let l = gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    b.append(&l);
    if live > 0 {
        let pill = gtk::Label::new(Some(&format!("● {live}")));
        pill.add_css_class("running-pill");
        pill.set_valign(gtk::Align::Center);
        pill.set_tooltip_text(Some(&format!("{live} agent{} open", if live == 1 { "" } else { "s" })));
        b.append(&pill);
    }
    let c = gtk::Label::new(Some(&count.to_string()));
    c.add_css_class("count-badge");
    c.set_valign(gtk::Align::Center);
    b.append(&c);
    let row = gtk::ListBoxRow::builder().child(&b).tooltip_text(tooltip).build();
    row
}

/// `ticked` is `None` unless sessions are being selected.
fn session_row(s: &Session, status: Option<Status>, ticked: Option<bool>) -> adw::ActionRow {
    let running = status.is_some();
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(&s.title);
    row.set_title_lines(1);
    row.set_subtitle_lines(1);
    // The folder is in the heading above, or the title bar.
    let mut sub = Vec::new();
    if !s.branch.is_empty() && s.branch != "HEAD" {
        sub.push(format!("⎇ {}", s.branch));
    }
    sub.push(ago(s.modified));
    sub.push(format!("{} messages", s.messages));
    if !s.dir_exists {
        sub.insert(0, "folder missing".into());
    }
    row.set_subtitle(&sub.join("  ·  "));
    row.set_tooltip_text(Some(&format!("{}\n{}", s.cwd, s.id)));
    row.set_activatable(s.dir_exists || ticked.is_some());

    let icon = gtk::Image::from_icon_name(if s.dir_exists { "utilities-terminal-symbolic" } else { "dialog-warning-symbolic" });
    icon.set_pixel_size(18);
    icon.add_css_class("session-icon");
    if !s.dir_exists {
        icon.add_css_class("missing");
    }
    icon.set_valign(gtk::Align::Center);
    row.add_prefix(&icon);
    if let Some(ticked) = ticked {
        row.add_prefix(&select::tick_box(ticked));
    }

    if let Some(status) = status {
        let pill = gtk::Label::new(Some(&status.label().to_uppercase()));
        pill.add_css_class("running-pill");
        pill.add_css_class(status.css());
        pill.set_valign(gtk::Align::Center);
        row.add_suffix(&pill);
    }
    if ticked.is_some() {
        return row; // a click only ticks it now
    }

    let target = s.id.to_variant();
    let dir_target = s.cwd.to_variant();

    let play = gtk::Button::from_icon_name(if running { "go-jump-symbolic" } else { "media-playback-start-symbolic" });
    play.set_tooltip_text(Some(if running { "Jump to terminal" } else { "Resume in drawer" }));
    play.add_css_class("circular");
    play.add_css_class("suggested-action");
    play.add_css_class("play-btn");
    play.set_cursor_from_name(Some("pointer"));
    play.set_valign(gtk::Align::Center);
    play.set_action_name(Some("app.resume"));
    play.set_action_target_value(Some(&target));
    play.set_sensitive(s.dir_exists);
    row.add_suffix(&play);

    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    let item = |label: &str, action: &str, t: &glib::Variant| {
        let i = gio::MenuItem::new(Some(label), None);
        i.set_action_and_target_value(Some(action), Some(t));
        i
    };
    if s.dir_exists {
        section.append_item(&item("Resume Beside Project's Agents", "app.resume-split", &target));
        section.append_item(&item("Resume in External Terminal", "app.external", &target));
        section.append_item(&item("New Session in This Folder", "app.new-in", &dir_target));
        section.append_item(&item("Open Folder", "app.open-folder", &dir_target));
    }
    menu.append_section(None, &section);
    let s2 = gio::Menu::new();
    s2.append_item(&item("Copy Resume Command", "app.copy", &target));
    menu.append_section(None, &s2);
    let s3 = gio::Menu::new();
    s3.append_item(&item("Select", "app.select", &target));
    s3.append_item(&item("Remove Session…", "app.remove", &target));
    menu.append_section(None, &s3);

    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&menu)
        .valign(gtk::Align::Center)
        .tooltip_text("More")
        .build();
    more.add_css_class("flat");
    more.add_css_class("circular");
    more.connect_active_notify(|b| MENU_OPEN.set(b.is_active()));
    row.add_suffix(&more);
    row
}

/// Fallback: open a system terminal window in `dir` running `claude <args>`.
fn launch_external(dir: &str, claude_args: &str) -> Result<(), String> {
    let script = format!("claude {claude_args}; exec \"${{SHELL:-bash}}\"");
    let shell_cmd = ["bash", "-lc", script.as_str()];
    let candidates: Vec<String> = std::env::var("CLAUDIA_TERMINAL")
        .ok()
        .into_iter()
        .chain(
            ["gnome-terminal", "ptyxis", "konsole", "kitty", "alacritty", "wezterm", "foot", "xfce4-terminal", "x-terminal-emulator", "xterm"]
                .map(String::from),
        )
        .collect();
    for term in candidates {
        let mut cmd = Command::new(&term);
        cmd.current_dir(dir);
        if OUR_RENDERER.get() {
            cmd.env_remove("GSK_RENDERER");
        }
        match term.as_str() {
            "gnome-terminal" => cmd.arg(format!("--working-directory={dir}")).arg("--").args(shell_cmd),
            "ptyxis" => cmd.arg("--new-window").arg("-d").arg(dir).arg("--").args(shell_cmd),
            "konsole" => cmd.arg("--workdir").arg(dir).arg("-e").args(shell_cmd),
            "wezterm" => cmd.arg("start").arg("--cwd").arg(dir).arg("--").args(shell_cmd),
            "kitty" => cmd.arg("--directory").arg(dir).args(shell_cmd),
            "xfce4-terminal" => cmd.arg("--working-directory").arg(dir).arg("-x").args(shell_cmd),
            _ => cmd.arg("-e").args(shell_cmd),
        };
        match cmd.spawn() {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{term}: {e}")),
        }
    }
    Err("No supported terminal found. Set CLAUDIA_TERMINAL.".into())
}

fn sidebar_hidden_flag() -> std::path::PathBuf {
    dirs::config_dir().unwrap_or_default().join("claudia").join("sidebar-hidden")
}
