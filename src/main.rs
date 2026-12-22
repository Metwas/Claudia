//! Claudia — browse every Claude Code session on this machine and
//! resume it in an embedded terminal drawer (VTE, the gnome-terminal engine).

mod sessions;
mod theme;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use sessions::{ago, scan, shell_quote, short_path, Session};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;
use theme::Theme;
use vte4::prelude::*;

thread_local! {
    /// True while a row's ⋮ menu is open; rebuilding rows then would destroy it.
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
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
.count-badge {
    background: alpha(currentColor, 0.10);
    border-radius: 99px;
    padding: 1px 8px;
    font-size: 0.8em;
    font-weight: bold;
}
.drawer { background: @view_bg_color; border-top: 1px solid alpha(@view_fg_color, 0.10); }
.drawer tabbar .box { background: @headerbar_bg_color; }
.drawer vte-terminal { padding: 8px 12px; }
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

struct State {
    sessions: Vec<Session>,
    /// Session ids currently shown in the list, in row order.
    row_ids: Vec<String>,
    /// Directory per sidebar row (None = all).
    sidebar_dirs: Vec<Option<String>>,
    dir_filter: Option<String>,
    /// session id -> open terminal tab
    open_tabs: HashMap<String, adw::TabPage>,
}

struct App {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    title: adw::WindowTitle,
    sidebar: gtk::ListBox,
    list: gtk::ListBox,
    stack: gtk::Stack,
    search: gtk::SearchEntry,
    paned: gtk::Paned,
    drawer: gtk::Box,
    drawer_btn: gtk::ToggleButton,
    tab_view: adw::TabView,
    theme: Cell<Theme>,
    theme_provider: gtk::CssProvider,
    iface: Option<gio::Settings>,
    loading: Cell<bool>,
    rebuild_pending: Cell<bool>,
    syncing_drawer_btn: Cell<bool>,
    state: RefCell<State>,
}

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--list") {
        for s in scan() {
            println!("{:>9}  {:<45}  {}  ({})", ago(s.modified), short_path(&s.cwd), s.title, s.id);
        }
        return glib::ExitCode::SUCCESS;
    }
    // Makes the window match dev.local.Claudia.desktop, so the dock shows our icon.
    glib::set_prgname(Some(APP_ID));
    glib::set_application_name("Claudia");
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run_with_args::<&str>(&[])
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
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);

    // ---- Sidebar ----
    let sidebar = gtk::ListBox::new();
    sidebar.add_css_class("navigation-sidebar");
    let sidebar_scroll = gtk::ScrolledWindow::builder().child(&sidebar).vexpand(true).build();

    let brand = adw::WindowTitle::new("Claudia", "");
    brand.add_css_class("brand-title");
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.set_title_widget(Some(&brand));
    let new_btn = icon_button("folder-new-symbolic", "New session in a folder…");
    sidebar_header.pack_end(&new_btn);

    let sidebar_tv = adw::ToolbarView::new();
    sidebar_tv.add_top_bar(&sidebar_header);
    sidebar_tv.set_content(Some(&sidebar_scroll));

    // ---- Session list ----
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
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
    let ext_btn = icon_button("window-new-symbolic", "Open this tab's session in an external terminal");
    let hide_btn = icon_button("go-down-symbolic", "Hide terminal drawer (Ctrl+`)");
    for b in [&ext_btn, &hide_btn] {
        b.add_css_class("flat");
        drawer_actions.append(b);
    }
    tab_bar.set_end_action_widget(Some(&drawer_actions));

    let drawer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    drawer.add_css_class("drawer");
    drawer.append(&tab_bar);
    drawer.append(&tab_view);
    drawer.set_visible(false);

    let paned = gtk::Paned::new(gtk::Orientation::Vertical);
    paned.set_start_child(Some(&stack));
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
    header.pack_start(&search_btn);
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
        title,
        sidebar,
        list,
        stack,
        search,
        paned,
        drawer,
        drawer_btn,
        tab_view,
        theme: Cell::new(theme),
        theme_provider,
        iface: theme::interface_settings(),
        loading: Cell::new(false),
        rebuild_pending: Cell::new(false),
        syncing_drawer_btn: Cell::new(false),
        state: RefCell::new(State {
            sessions: vec![],
            row_ids: vec![],
            sidebar_dirs: vec![],
            dir_filter: None,
            open_tabs: HashMap::new(),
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
        app.list.connect_row_activated(move |_, row| {
            let id = a.state.borrow().row_ids.get(row.index() as usize).cloned();
            if let Some(id) = id {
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
            let Some(page) = a.tab_view.selected_page() else { return };
            let found = a.state.borrow().open_tabs.iter().find(|(_, p)| **p == page).map(|(id, _)| id.clone());
            match found {
                Some(id) => a.external(&id),
                None => a.toast("This tab isn't tied to a saved session yet"),
            }
        });
    }
    {
        let a = app.clone();
        app.tab_view.connect_close_page(move |view, page| {
            let id = a.state.borrow().open_tabs.iter().find(|(_, p)| *p == page).map(|(id, _)| id.clone());
            view.close_page_finish(page, true);
            if let Some(id) = id {
                a.state.borrow_mut().open_tabs.remove(&id);
                a.update_row(&id); // clear the RUNNING pill right away
            }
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
        string_action("open-folder", Box::new(|a, dir| {
            let uri = gio::File::for_path(dir).uri();
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
                a.toast(&format!("Couldn't open folder: {e}"));
            }
        }));
        string_action("remove", Box::new(|a, id| a.confirm_remove(id)));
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
        for i in 0..self.tab_view.n_pages() {
            if let Some(t) = find_terminal(&self.tab_view.nth_page(i).child()) {
                self.style_terminal(&t);
            }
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
            let sessions = gio::spawn_blocking(scan).await.unwrap_or_default();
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
        let home = dirs::home_dir().and_then(|h| h.to_str().map(str::to_owned)).unwrap_or_default();

        let mut dirs_vec: Vec<Option<String>> = vec![None];
        self.sidebar.remove_all();
        self.sidebar.append(&sidebar_row("view-list-symbolic", "All Sessions", "Every session on this machine", total));
        for (dir, n) in &counts {
            let (icon, label) = if *dir == home {
                ("user-home-symbolic", "Home".to_string())
            } else {
                let name = std::path::Path::new(dir)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.clone());
                ("folder-symbolic", name)
            };
            self.sidebar.append(&sidebar_row(icon, &label, &short_path(dir), *n));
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
        let st = self.state.borrow();
        self.list.remove_all();
        let mut ids = Vec::new();
        for s in &st.sessions {
            let running = st.open_tabs.contains_key(&s.id);
            self.list.append(&session_row(s, running));
            ids.push(s.id.clone());
        }
        drop(st);
        self.state.borrow_mut().row_ids = ids;
        self.refilter();
    }

    /// Redraws one session's row (e.g. its RUNNING pill) without touching the rest.
    fn update_row(self: &Rc<Self>, id: &str) {
        if MENU_OPEN.get() {
            self.rebuild_rows(); // defers until the menu closes
            return;
        }
        let idx = self.state.borrow().row_ids.iter().position(|r| r == id);
        let (Some(idx), Some(s)) = (idx, self.session(id)) else { return };
        let running = self.state.borrow().open_tabs.contains_key(id);
        let Some(old) = self.list.row_at_index(idx as i32) else { return };
        let row = session_row(&s, running);
        row.set_visible(old.is_visible());
        self.list.remove(&old);
        self.list.insert(&row, idx as i32);
    }

    fn refilter(&self) {
        let st = self.state.borrow();
        let q = self.search.text().to_lowercase();
        let mut visible = 0;
        for (i, id) in st.row_ids.iter().enumerate() {
            let Some(row) = self.list.row_at_index(i as i32) else { continue };
            let Some(s) = st.sessions.iter().find(|s| &s.id == id) else { continue };
            let show = st.dir_filter.as_ref().is_none_or(|d| &s.cwd == d)
                && (q.is_empty()
                    || s.title.to_lowercase().contains(&q)
                    || s.cwd.to_lowercase().contains(&q)
                    || s.branch.to_lowercase().contains(&q));
            row.set_visible(show);
            visible += show as usize;
        }
        let heading = match &st.dir_filter {
            Some(d) => short_path(d),
            None => "All Sessions".into(),
        };
        self.title.set_title(&heading);
        self.title.set_subtitle(&format!("{visible} session{}", if visible == 1 { "" } else { "s" }));
        if !self.loading.get() || !st.sessions.is_empty() {
            self.stack.set_visible_child_name(if visible == 0 { "empty" } else { "list" });
        }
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

    fn focus_page(&self, page: &adw::TabPage) {
        self.tab_view.set_selected_page(page);
        self.show_drawer();
        page.child().grab_focus();
        if let Some(t) = find_terminal(&page.child()) {
            t.grab_focus();
        }
    }

    fn open_terminal(self: &Rc<Self>, dir: &str, claude_args: &str, title: &str, session_id: Option<&str>) {
        let term = vte4::Terminal::new();
        term.set_scrollback_lines(20_000);
        term.set_mouse_autohide(true);
        term.set_cursor_blink_mode(vte4::CursorBlinkMode::On);
        term.set_vexpand(true);
        term.set_hexpand(true);
        self.style_terminal(&term);

        // Ctrl+Shift+C / Ctrl+Shift+V like a normal terminal.
        let keys = gtk::EventControllerKey::new();
        let t = term.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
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

        let scroll = gtk::ScrolledWindow::builder()
            .child(&term)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();

        let page = self.tab_view.append(&scroll);
        page.set_title(title);
        page.set_tooltip(&short_path(dir));
        page.set_icon(Some(&gio::ThemedIcon::new("utilities-terminal-symbolic")));
        if let Some(id) = session_id {
            self.state.borrow_mut().open_tabs.insert(id.to_owned(), page.clone());
        }

        let script = format!("claude {claude_args}; exec \"${{SHELL:-bash}}\" -l");
        let view = self.tab_view.clone();
        let p = page.clone();
        term.connect_child_exited(move |_, _| {
            // The shell may be exiting because this tab was already closed.
            if (0..view.n_pages()).any(|i| view.nth_page(i) == p) {
                view.close_page(&p);
            }
        });
        let a = self.clone();
        let p = page.clone();
        term.spawn_async(
            vte4::PtyFlags::DEFAULT,
            Some(dir),
            &["/bin/bash", "-lc", &script],
            &[],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            move |res| {
                if let Err(e) = res {
                    a.toast(&format!("Failed to start terminal: {e}"));
                    a.tab_view.close_page(&p);
                }
            },
        );

        self.focus_page(&page);
        if let Some(id) = session_id {
            let (a, id) = (self.clone(), id.to_owned());
            glib::idle_add_local_once(move || a.update_row(&id));
        }
    }

    fn session(&self, id: &str) -> Option<Session> {
        self.state.borrow().sessions.iter().find(|s| s.id == id).cloned()
    }

    fn resume(self: &Rc<Self>, id: &str) {
        let existing = self.state.borrow().open_tabs.get(id).cloned();
        if let Some(page) = existing {
            self.focus_page(&page);
            return;
        }
        let Some(s) = self.session(id) else { return };
        if !s.dir_exists {
            self.toast("That session's folder no longer exists");
            return;
        }
        self.open_terminal(&s.cwd, &format!("--resume {}", shell_quote(&s.id)), &s.title, Some(&s.id));
    }

    fn confirm_remove(self: &Rc<Self>, id: &str) {
        let Some(s) = self.session(id) else { return };
        let dialog = adw::AlertDialog::new(
            Some("Remove Session?"),
            Some(&format!("“{}” will be moved to the Trash. You can restore it from there.", s.title)),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let a = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "remove" {
                a.remove(&s);
            }
        });
        dialog.present(Some(&self.window));
    }

    fn remove(self: &Rc<Self>, s: &Session) {
        // Close its terminal tab first, if open.
        let page = self.state.borrow_mut().open_tabs.remove(&s.id);
        if let Some(page) = page {
            self.tab_view.close_page(&page);
        }
        // Trash the transcript plus its sibling folder (subagent logs, tool output).
        let side_dir = s.path.with_extension("");
        let mut err = None;
        for p in [s.path.clone(), side_dir] {
            if p.exists() {
                if let Err(e) = gio::File::for_path(&p).trash(None::<&gio::Cancellable>) {
                    err = Some(e);
                }
            }
        }
        match err {
            Some(e) => self.toast(&format!("Couldn't remove session: {e}")),
            None => self.toast("Session moved to Trash"),
        }
        self.state.borrow_mut().sessions.retain(|x| x.id != s.id);
        self.rebuild_sidebar();
        self.rebuild_rows();
    }

    fn new_in(self: &Rc<Self>, dir: &str) {
        let name = std::path::Path::new(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "~".into());
        self.open_terminal(dir, "", &format!("New · {name}"), None);
    }

    fn external(&self, id: &str) {
        let Some(s) = self.session(id) else { return };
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

fn find_terminal(w: &gtk::Widget) -> Option<vte4::Terminal> {
    if let Ok(t) = w.clone().downcast::<vte4::Terminal>() {
        return Some(t);
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(t) = find_terminal(&ch) {
            return Some(t);
        }
        c = ch.next_sibling();
    }
    None
}

fn sidebar_row(icon: &str, label: &str, tooltip: &str, count: usize) -> gtk::ListBoxRow {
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
    let c = gtk::Label::new(Some(&count.to_string()));
    c.add_css_class("count-badge");
    c.set_valign(gtk::Align::Center);
    b.append(&c);
    let row = gtk::ListBoxRow::builder().child(&b).tooltip_text(tooltip).build();
    row
}

fn session_row(s: &Session, running: bool) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(&s.title);
    row.set_title_lines(1);
    row.set_subtitle_lines(1);
    let mut sub = vec![short_path(&s.cwd)];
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
    row.set_activatable(s.dir_exists);

    let icon = gtk::Image::from_icon_name(if s.dir_exists { "utilities-terminal-symbolic" } else { "dialog-warning-symbolic" });
    icon.set_pixel_size(18);
    icon.add_css_class("session-icon");
    if !s.dir_exists {
        icon.add_css_class("missing");
    }
    icon.set_valign(gtk::Align::Center);
    row.add_prefix(&icon);

    if running {
        let pill = gtk::Label::new(Some("RUNNING"));
        pill.add_css_class("running-pill");
        pill.set_valign(gtk::Align::Center);
        row.add_suffix(&pill);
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
        section.append_item(&item("Resume in External Terminal", "app.external", &target));
        section.append_item(&item("New Session in This Folder", "app.new-in", &dir_target));
        section.append_item(&item("Open Folder", "app.open-folder", &dir_target));
    }
    menu.append_section(None, &section);
    let s2 = gio::Menu::new();
    s2.append_item(&item("Copy Resume Command", "app.copy", &target));
    menu.append_section(None, &s2);
    let s3 = gio::Menu::new();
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
