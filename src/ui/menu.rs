use std::rc::Rc;

use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::platform::x11::{self, ScreenRect};

/// Scale presets shown in the right-click menu and `⌃` quick popover.
pub const SCALE_PRESETS: &[(&str, &str, f64)] = &[
    ("Tiny (0.5×)", "0.5×", 0.5),
    ("Small (0.75×)", "0.75×", 0.75),
    ("Medium (1.0×)", "1.0×", 1.0),
    ("Large (1.25×)", "1.25×", 1.25),
    ("XL (1.5×)", "1.5×", 1.5),
];

/// GTK3 CSS scoped strictly to `.agy-pet-window` and `.agy-popover-window`
/// so native `gtk::Menu` context menus preserve system theme styling.
pub const APP_CSS: &str = r#"
.agy-pet-window,
.agy-pet-window drawingarea,
.agy-popover-window {
    background-color: transparent;
    background-image: none;
}

.agy-popover-card {
    background-color: rgba(24, 26, 33, 0.96);
    background-image: none;
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 14px;
    padding: 12px;
    color: #eef1f7;
    box-shadow: 0 10px 26px rgba(0, 0, 0, 0.45);
}

.agy-popover-title {
    font-size: 13.5px;
    font-weight: 700;
    color: #f4f6fa;
}

.agy-popover-sub {
    font-size: 11px;
    color: rgba(220, 226, 236, 0.68);
}

.agy-popover-section {
    font-size: 10.5px;
    font-weight: 700;
    color: rgba(196, 206, 224, 0.65);
    margin-top: 2px;
}

.agy-popover-sep {
    background-color: rgba(255, 255, 255, 0.10);
    min-height: 1px;
}

.agy-popover-scroll,
.agy-popover-scroll viewport {
    background-color: transparent;
    background-image: none;
    border: none;
}

.agy-pet-row,
.agy-scale-btn,
.agy-action-btn,
.agy-icon-btn {
    background-image: none;
    box-shadow: none;
    text-shadow: none;
    border-radius: 8px;
    border: 1px solid rgba(255, 255, 255, 0.08);
    background-color: rgba(255, 255, 255, 0.04);
    color: #e8ecf4;
}

.agy-pet-row {
    padding: 6px 10px;
}

.agy-pet-row label {
    color: #eef1f7;
}

.agy-pet-row:hover,
.agy-scale-btn:hover,
.agy-action-btn:hover,
.agy-icon-btn:hover {
    background-color: rgba(255, 255, 255, 0.12);
    border-color: rgba(255, 255, 255, 0.22);
}

.agy-pet-row-active {
    background-color: rgba(102, 168, 255, 0.20);
    border-color: rgba(128, 186, 255, 0.55);
}

.agy-pet-row-active:hover {
    background-color: rgba(102, 168, 255, 0.28);
}

.agy-pet-meta {
    font-size: 10.5px;
    color: rgba(215, 222, 234, 0.62);
}

.agy-pet-badge {
    font-size: 10px;
    font-weight: 700;
    color: #9ed0ff;
}

.agy-scale-btn {
    padding: 4px 6px;
    min-width: 42px;
    font-size: 11px;
    font-weight: 600;
}

.agy-scale-btn label {
    color: #e8ecf4;
}

.agy-scale-btn-active {
    background-color: rgba(102, 168, 255, 0.28);
    border-color: rgba(128, 186, 255, 0.70);
}

.agy-toggle-check {
    color: #dce2ee;
    font-size: 12px;
    padding: 1px 0;
}

.agy-toggle-check label {
    color: #dce2ee;
}

.agy-icon-btn {
    padding: 3px 8px;
    min-width: 28px;
    min-height: 24px;
    font-size: 12px;
}

.agy-icon-btn label {
    color: #e8ecf4;
}

.agy-action-btn {
    padding: 5px 10px;
    font-size: 11.5px;
    font-weight: 600;
}

.agy-action-btn label {
    color: #e8ecf4;
}

.agy-action-btn-danger {
    border-color: rgba(255, 118, 118, 0.28);
    background-color: rgba(255, 92, 92, 0.14);
}

.agy-action-btn-danger:hover {
    background-color: rgba(255, 92, 92, 0.24);
    border-color: rgba(255, 130, 130, 0.45);
}

.agy-action-btn-danger label {
    color: #ffd3d3;
}

.agy-prompt-entry {
    background-color: rgba(12, 14, 19, 0.85);
    background-image: none;
    box-shadow: none;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 8px;
    padding: 7px 10px;
    color: #eef1f7;
    caret-color: #9ed0ff;
    font-size: 12.5px;
}

.agy-prompt-entry:focus {
    border-color: rgba(128, 186, 255, 0.72);
}

.agy-send-btn {
    background-image: none;
    box-shadow: none;
    text-shadow: none;
    border-radius: 8px;
    border: 1px solid rgba(128, 186, 255, 0.55);
    background-color: rgba(102, 168, 255, 0.28);
    color: #eef5ff;
    padding: 6px 12px;
    font-size: 12px;
    font-weight: 700;
}

.agy-send-btn label {
    color: #eef5ff;
}

.agy-send-btn:hover {
    background-color: rgba(102, 168, 255, 0.42);
    border-color: rgba(154, 202, 255, 0.80);
}

.agy-send-btn:disabled {
    background-color: rgba(255, 255, 255, 0.05);
    border-color: rgba(255, 255, 255, 0.08);
    color: rgba(220, 226, 236, 0.35);
}

.agy-send-btn:disabled label {
    color: rgba(220, 226, 236, 0.35);
}

.agy-backend-pill {
    background-color: rgba(102, 168, 255, 0.16);
    border: 1px solid rgba(128, 186, 255, 0.32);
    border-radius: 999px;
    padding: 2px 8px;
    font-size: 10px;
    font-weight: 700;
    color: #a8d4ff;
}

.agy-feedback-ok {
    font-size: 11px;
    color: #8ee6b0;
}

.agy-feedback-err {
    font-size: 11px;
    color: #ff9e9e;
}

.agy-activity-row {
    padding: 4px 6px;
    border-radius: 6px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.05);
}

.agy-activity-row:hover {
    background-color: rgba(255, 255, 255, 0.05);
}

.agy-activity-summary {
    font-size: 11.5px;
    color: #e6ebf5;
}

.agy-activity-time {
    font-size: 10.5px;
    color: rgba(205, 214, 230, 0.56);
}

.agy-dot-active {
    font-size: 10.5px;
    color: #6be6a3;
}

.agy-dot-idle {
    font-size: 10.5px;
    color: rgba(196, 206, 224, 0.45);
}

.agy-dot-error {
    font-size: 10.5px;
    color: #ff8787;
}

.agy-dot-prompt {
    font-size: 10.5px;
    color: #9ed0ff;
}

.agy-empty-state {
    font-size: 11.5px;
    color: rgba(205, 214, 230, 0.62);
    padding: 10px 4px;
}
"#;

/// Summary of one discovered pet shown in switcher menus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetMenuItem {
    pub id: String,
    pub display_name: String,
    pub is_v2: bool,
    pub active: bool,
}

/// Owned snapshot of companion state used to build the context menu and `⌃` popover.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuSnapshot {
    pub pets: Vec<PetMenuItem>,
    pub active_pet_id: String,
    pub active_pet_display_name: String,
    pub active_pet_has_gaze: bool,
    pub scale: f64,
    pub always_on_top: bool,
    pub auto_hide_status_when_idle: bool,
    pub auto_hide_dock: bool,
    pub cursor_gaze: bool,
    pub idle_wander: bool,
    pub pixel_art_filtering: bool,
}

/// User action emitted by the right-click menu or `⌃` quick popover.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    SelectPet(String),
    SetScale(f64),
    SetAlwaysOnTop(bool),
    SetAutoHideStatus(bool),
    SetAutoHideDock(bool),
    SetCursorGaze(bool),
    SetIdleWander(bool),
    SetPixelArt(bool),
    OpenActivity,
    ReloadPets,
    Hide,
    Quit,
}

/// Build the native GTK3 right-click context menu for switching pets, scales, and toggles.
pub fn build_context_menu<F>(snapshot: &MenuSnapshot, on_action: F) -> gtk::Menu
where
    F: Fn(MenuAction) + 'static,
{
    let callback: Rc<dyn Fn(MenuAction)> = Rc::new(on_action);
    let menu = gtk::Menu::new();

    // Switch Pet submenu
    let pets_root = gtk::MenuItem::with_label("Switch Pet");
    let pets_submenu = gtk::Menu::new();
    let mut pet_group_leader: Option<gtk::RadioMenuItem> = None;

    for pet in &snapshot.pets {
        let label = format_pet_menu_label(pet);
        let item = match &pet_group_leader {
            None => {
                let first = gtk::RadioMenuItem::with_label(&label);
                pet_group_leader = Some(first.clone());
                first
            }
            Some(leader) => gtk::RadioMenuItem::with_label_from_widget(leader, Some(&label)),
        };
        if pet.active {
            item.set_active(true);
        }

        let cb = Rc::clone(&callback);
        let target_id = pet.id.clone();
        let initial_active = snapshot.active_pet_id.clone();
        item.connect_toggled(move |mi| {
            if mi.is_active() && target_id != initial_active {
                cb(MenuAction::SelectPet(target_id.clone()));
            }
        });
        pets_submenu.append(&item);
    }
    pets_root.set_submenu(Some(&pets_submenu));
    menu.append(&pets_root);

    // Size presets submenu
    let size_root = gtk::MenuItem::with_label("Size");
    let size_submenu = gtk::Menu::new();
    let mut size_group_leader: Option<gtk::RadioMenuItem> = None;
    let initial_scale = snapshot.scale;

    for &(label, _, factor) in SCALE_PRESETS {
        let item = match &size_group_leader {
            None => {
                let first = gtk::RadioMenuItem::with_label(label);
                size_group_leader = Some(first.clone());
                first
            }
            Some(leader) => gtk::RadioMenuItem::with_label_from_widget(leader, Some(label)),
        };
        if (initial_scale - factor).abs() < 0.01 {
            item.set_active(true);
        }

        let cb = Rc::clone(&callback);
        item.connect_toggled(move |mi| {
            if mi.is_active() && (initial_scale - factor).abs() >= 0.005 {
                cb(MenuAction::SetScale(factor));
            }
        });
        size_submenu.append(&item);
    }
    size_root.set_submenu(Some(&size_submenu));
    menu.append(&size_root);

    menu.append(&gtk::SeparatorMenuItem::new());

    // Behavior toggles
    append_check_menu_item(&menu, "Always on Top", snapshot.always_on_top, {
        let cb = Rc::clone(&callback);
        move |val| cb(MenuAction::SetAlwaysOnTop(val))
    });
    append_check_menu_item(
        &menu,
        "Auto-Hide Status Pill when Idle",
        snapshot.auto_hide_status_when_idle,
        {
            let cb = Rc::clone(&callback);
            move |val| cb(MenuAction::SetAutoHideStatus(val))
        },
    );
    append_check_menu_item(&menu, "Auto-Hide Dock", snapshot.auto_hide_dock, {
        let cb = Rc::clone(&callback);
        move |val| cb(MenuAction::SetAutoHideDock(val))
    });

    let gaze_label = if snapshot.active_pet_has_gaze {
        "Cursor Gaze"
    } else {
        "Cursor Gaze (v2 only)"
    };
    append_check_menu_item(&menu, gaze_label, snapshot.cursor_gaze, {
        let cb = Rc::clone(&callback);
        move |val| cb(MenuAction::SetCursorGaze(val))
    });

    append_check_menu_item(&menu, "Idle Wander", snapshot.idle_wander, {
        let cb = Rc::clone(&callback);
        move |val| cb(MenuAction::SetIdleWander(val))
    });
    append_check_menu_item(
        &menu,
        "Pixel-Art Filtering",
        snapshot.pixel_art_filtering,
        {
            let cb = Rc::clone(&callback);
            move |val| cb(MenuAction::SetPixelArt(val))
        },
    );

    menu.append(&gtk::SeparatorMenuItem::new());

    let activity_item = gtk::MenuItem::with_label("Activity Feed");
    {
        let cb = Rc::clone(&callback);
        activity_item.connect_activate(move |_| cb(MenuAction::OpenActivity));
    }
    menu.append(&activity_item);

    let reload_item = gtk::MenuItem::with_label("Reload Pets Folder");
    {
        let cb = Rc::clone(&callback);
        reload_item.connect_activate(move |_| cb(MenuAction::ReloadPets));
    }
    menu.append(&reload_item);

    let hide_item = gtk::MenuItem::with_label("Hide");
    {
        let cb = Rc::clone(&callback);
        hide_item.connect_activate(move |_| cb(MenuAction::Hide));
    }
    menu.append(&hide_item);

    let quit_item = gtk::MenuItem::with_label("Quit");
    {
        let cb = Rc::clone(&callback);
        quit_item.connect_activate(move |_| cb(MenuAction::Quit));
    }
    menu.append(&quit_item);

    menu.show_all();
    menu
}

fn append_check_menu_item<F>(menu: &gtk::Menu, label: &str, active: bool, on_toggle: F)
where
    F: Fn(bool) + 'static,
{
    let item = gtk::CheckMenuItem::with_label(label);
    item.set_active(active);
    item.connect_toggled(move |mi| {
        on_toggle(mi.is_active());
    });
    menu.append(&item);
}

fn format_pet_menu_label(pet: &PetMenuItem) -> String {
    if pet.display_name == pet.id {
        pet.display_name.clone()
    } else {
        format!("{} ({})", pet.display_name, pet.id)
    }
}

/// Preferred vertical placement relative to the anchor rectangle.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PopoverPlacement {
    PreferAbove,
    PreferBelow,
}

/// Compute `(x, y)` root position for a popover anchored above (or below if clipped) `anchor`.
#[cfg(test)]
pub fn compute_popover_position(
    anchor_x: i32,
    anchor_y: i32,
    anchor_w: i32,
    anchor_h: i32,
    pop_w: i32,
    pop_h: i32,
    workarea: ScreenRect,
) -> (i32, i32) {
    compute_popover_position_with_placement(
        anchor_x,
        anchor_y,
        anchor_w,
        anchor_h,
        pop_w,
        pop_h,
        workarea,
        PopoverPlacement::PreferAbove,
    )
}

/// Compute `(x, y)` root position for a popover using `placement`, flipping if clipped by `workarea`.
#[allow(clippy::too_many_arguments)]
pub fn compute_popover_position_with_placement(
    anchor_x: i32,
    anchor_y: i32,
    anchor_w: i32,
    anchor_h: i32,
    pop_w: i32,
    pop_h: i32,
    workarea: ScreenRect,
    placement: PopoverPlacement,
) -> (i32, i32) {
    const GAP_PX: i32 = 8;
    const MARGIN_PX: i32 = 8;

    let safe_w = pop_w.max(1);
    let safe_h = pop_h.max(1);
    let desired_x = anchor_x + (anchor_w - safe_w) / 2;
    let above_y = anchor_y - safe_h - GAP_PX;
    let below_y = anchor_y + anchor_h + GAP_PX;

    let min_y = workarea.y + MARGIN_PX;
    let max_y = (workarea.y + workarea.height - safe_h - MARGIN_PX).max(min_y);

    let raw_y = match placement {
        PopoverPlacement::PreferAbove => {
            if above_y >= min_y || below_y > max_y {
                above_y
            } else {
                below_y
            }
        }
        PopoverPlacement::PreferBelow => {
            if below_y <= max_y || above_y < min_y {
                below_y
            } else {
                above_y
            }
        }
    };

    x11::clamp_window_to_workarea(desired_x, raw_y, safe_w, safe_h, workarea, MARGIN_PX)
}

pub(crate) fn create_popover_window<C>(
    parent: &gtk::Window,
    title: &str,
    on_close: C,
) -> gtk::Window
where
    C: Fn() + 'static,
{
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(title);
    window.set_type_hint(gdk::WindowTypeHint::Utility);
    window.set_transient_for(Some(parent));
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_keep_above(true);
    window.set_app_paintable(true);
    window.set_accept_focus(true);
    window.style_context().add_class("agy-popover-window");

    if let Some(screen) = WidgetExt::screen(&window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }

    window.connect_draw(|_, cr| {
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);
        glib::Propagation::Proceed
    });

    let on_close = Rc::new(on_close);
    {
        let close_esc = Rc::clone(&on_close);
        window.connect_key_press_event(move |_, key| {
            if key.keyval() == gdk::keys::constants::Escape {
                let cb = Rc::clone(&close_esc);
                glib::idle_add_local_once(move || cb());
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    {
        let close_focus = Rc::clone(&on_close);
        window.connect_focus_out_event(move |_, _| {
            let cb = Rc::clone(&close_focus);
            glib::idle_add_local_once(move || cb());
            glib::Propagation::Proceed
        });
    }

    window
}

pub(crate) fn reposition_popover_window(
    window: &gtk::Window,
    anchor_rect_root: (i32, i32, i32, i32),
    min_w: i32,
    min_h: i32,
    placement: PopoverPlacement,
) {
    let (_, nat) = window.preferred_size();
    let pop_w = nat.width.max(min_w);
    let pop_h = nat.height.max(min_h);
    window.resize(pop_w, pop_h);

    let (ax, ay, aw, ah) = anchor_rect_root;
    let center_x = ax + aw / 2;
    let center_y = ay + ah / 2;
    let workarea = x11::monitor_workarea_at(center_x, center_y)
        .or_else(x11::primary_workarea)
        .unwrap_or(ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        });

    let (px, py) =
        compute_popover_position_with_placement(ax, ay, aw, ah, pop_w, pop_h, workarea, placement);
    window.move_(px, py);
}

/// Floating borderless `⌃` popover window for instant pet switching and settings toggles.
#[derive(Clone)]
pub struct QuickPopover {
    window: gtk::Window,
}

impl QuickPopover {
    pub fn open<F, C>(
        parent: &gtk::Window,
        snapshot: &MenuSnapshot,
        anchor_rect_root: (i32, i32, i32, i32),
        on_action: F,
        on_close: C,
    ) -> Self
    where
        F: Fn(MenuAction) + 'static,
        C: Fn() + 'static,
    {
        let window = create_popover_window(parent, "agy-pets switcher", on_close);
        let popover = Self { window };
        popover.refresh(snapshot, anchor_rect_root, on_action);
        popover.window.present();
        popover
    }

    pub fn refresh<F>(
        &self,
        snapshot: &MenuSnapshot,
        anchor_rect_root: (i32, i32, i32, i32),
        on_action: F,
    ) where
        F: Fn(MenuAction) + 'static,
    {
        if let Some(existing) = self.window.child() {
            self.window.remove(&existing);
        }

        populate_popover_contents(&self.window, snapshot, on_action);
        self.window.show_all();
        self.reposition(anchor_rect_root);
    }

    pub fn reposition(&self, anchor_rect_root: (i32, i32, i32, i32)) {
        reposition_popover_window(
            &self.window,
            anchor_rect_root,
            264,
            120,
            PopoverPlacement::PreferAbove,
        );
    }

    pub fn close(&self) {
        self.window.hide();
        let win = self.window.clone();
        glib::idle_add_local_once(move || win.close());
    }
}

fn populate_popover_contents<F>(window: &gtk::Window, snapshot: &MenuSnapshot, on_action: F)
where
    F: Fn(MenuAction) + 'static,
{
    let callback: Rc<dyn Fn(MenuAction)> = Rc::new(on_action);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.style_context().add_class("agy-popover-card");
    card.set_size_request(264, -1);

    // Header row: active pet name + reload button
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
    title_box.set_hexpand(true);

    let title_lbl = gtk::Label::new(Some(&snapshot.active_pet_display_name));
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_lbl.style_context().add_class("agy-popover-title");

    let sub_text = format!(
        "{} • {} pet{}",
        snapshot.active_pet_id,
        snapshot.pets.len(),
        if snapshot.pets.len() == 1 { "" } else { "s" }
    );
    let sub_lbl = gtk::Label::new(Some(&sub_text));
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub_lbl.style_context().add_class("agy-popover-sub");

    title_box.pack_start(&title_lbl, false, false, 0);
    title_box.pack_start(&sub_lbl, false, false, 0);

    let activity_icon_btn = gtk::Button::with_label("≡");
    activity_icon_btn.set_relief(gtk::ReliefStyle::None);
    activity_icon_btn.set_tooltip_text(Some("Recent activity & sessions"));
    activity_icon_btn.style_context().add_class("agy-icon-btn");
    {
        let cb = Rc::clone(&callback);
        activity_icon_btn.connect_clicked(move |_| cb(MenuAction::OpenActivity));
    }

    let reload_icon_btn = gtk::Button::with_label("↻");
    reload_icon_btn.set_relief(gtk::ReliefStyle::None);
    reload_icon_btn.set_tooltip_text(Some("Reload pets folder"));
    reload_icon_btn.style_context().add_class("agy-icon-btn");
    {
        let cb = Rc::clone(&callback);
        reload_icon_btn.connect_clicked(move |_| cb(MenuAction::ReloadPets));
    }

    let header_actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    header_actions.pack_start(&activity_icon_btn, false, false, 0);
    header_actions.pack_start(&reload_icon_btn, false, false, 0);

    header.pack_start(&title_box, true, true, 0);
    header.pack_end(&header_actions, false, false, 0);
    card.pack_start(&header, false, false, 0);

    // Pets list section
    let pets_heading = gtk::Label::new(Some("PETS"));
    pets_heading.set_xalign(0.0);
    pets_heading.style_context().add_class("agy-popover-section");
    card.pack_start(&pets_heading, false, false, 0);

    let scrolled = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_max_content_height(180);
    scrolled.style_context().add_class("agy-popover-scroll");

    let pet_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    for pet in &snapshot.pets {
        let row_btn = gtk::Button::new();
        row_btn.set_relief(gtk::ReliefStyle::None);
        row_btn.style_context().add_class("agy-pet-row");
        if pet.active {
            row_btn.style_context().add_class("agy-pet-row-active");
        }

        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name_lbl = gtk::Label::new(Some(&pet.display_name));
        name_lbl.set_xalign(0.0);
        name_lbl.set_hexpand(true);
        name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let right_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        if pet.display_name != pet.id {
            let id_lbl = gtk::Label::new(Some(&pet.id));
            id_lbl.style_context().add_class("agy-pet-meta");
            id_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            id_lbl.set_max_width_chars(14);
            right_box.pack_start(&id_lbl, false, false, 0);
        }

        let badge = gtk::Label::new(Some(if pet.is_v2 { "v2" } else { "v1" }));
        badge.style_context().add_class("agy-pet-badge");
        right_box.pack_start(&badge, false, false, 0);

        if pet.active {
            let check = gtk::Label::new(Some("✓"));
            check.style_context().add_class("agy-pet-badge");
            right_box.pack_start(&check, false, false, 0);
        }

        row_box.pack_start(&name_lbl, true, true, 0);
        row_box.pack_end(&right_box, false, false, 0);
        row_btn.add(&row_box);

        let cb = Rc::clone(&callback);
        let id = pet.id.clone();
        row_btn.connect_clicked(move |_| cb(MenuAction::SelectPet(id.clone())));
        pet_list.pack_start(&row_btn, false, false, 0);
    }

    scrolled.add(&pet_list);
    card.pack_start(&scrolled, false, false, 0);

    add_popover_separator(&card);

    // Scale preset buttons
    let size_heading = gtk::Label::new(Some("SIZE"));
    size_heading.set_xalign(0.0);
    size_heading.style_context().add_class("agy-popover-section");
    card.pack_start(&size_heading, false, false, 0);

    let scale_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    scale_row.set_homogeneous(true);
    for &(_, short_label, factor) in SCALE_PRESETS {
        let btn = gtk::Button::with_label(short_label);
        btn.set_relief(gtk::ReliefStyle::None);
        btn.style_context().add_class("agy-scale-btn");
        if (snapshot.scale - factor).abs() < 0.01 {
            btn.style_context().add_class("agy-scale-btn-active");
        }
        let cb = Rc::clone(&callback);
        btn.connect_clicked(move |_| cb(MenuAction::SetScale(factor)));
        scale_row.pack_start(&btn, true, true, 0);
    }
    card.pack_start(&scale_row, false, false, 0);

    add_popover_separator(&card);

    // Quick toggles
    let toggles_heading = gtk::Label::new(Some("OPTIONS"));
    toggles_heading.set_xalign(0.0);
    toggles_heading.style_context().add_class("agy-popover-section");
    card.pack_start(&toggles_heading, false, false, 0);

    let toggles_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    append_check_button(&toggles_box, "Always on Top", snapshot.always_on_top, {
        let cb = Rc::clone(&callback);
        move |v| cb(MenuAction::SetAlwaysOnTop(v))
    });
    append_check_button(
        &toggles_box,
        "Auto-Hide Status Pill when Idle",
        snapshot.auto_hide_status_when_idle,
        {
            let cb = Rc::clone(&callback);
            move |v| cb(MenuAction::SetAutoHideStatus(v))
        },
    );
    append_check_button(&toggles_box, "Auto-Hide Dock", snapshot.auto_hide_dock, {
        let cb = Rc::clone(&callback);
        move |v| cb(MenuAction::SetAutoHideDock(v))
    });
    let gaze_lbl = if snapshot.active_pet_has_gaze {
        "Cursor Gaze"
    } else {
        "Cursor Gaze (v2 only)"
    };
    append_check_button(&toggles_box, gaze_lbl, snapshot.cursor_gaze, {
        let cb = Rc::clone(&callback);
        move |v| cb(MenuAction::SetCursorGaze(v))
    });
    append_check_button(&toggles_box, "Idle Wander", snapshot.idle_wander, {
        let cb = Rc::clone(&callback);
        move |v| cb(MenuAction::SetIdleWander(v))
    });
    append_check_button(
        &toggles_box,
        "Pixel-Art Filtering",
        snapshot.pixel_art_filtering,
        {
            let cb = Rc::clone(&callback);
            move |v| cb(MenuAction::SetPixelArt(v))
        },
    );
    card.pack_start(&toggles_box, false, false, 0);

    add_popover_separator(&card);

    // Footer actions
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    footer.set_homogeneous(true);

    let reload_btn = gtk::Button::with_label("Reload Pets");
    reload_btn.set_relief(gtk::ReliefStyle::None);
    reload_btn.style_context().add_class("agy-action-btn");
    {
        let cb = Rc::clone(&callback);
        reload_btn.connect_clicked(move |_| cb(MenuAction::ReloadPets));
    }

    let hide_btn = gtk::Button::with_label("Hide");
    hide_btn.set_relief(gtk::ReliefStyle::None);
    hide_btn.style_context().add_class("agy-action-btn");
    {
        let cb = Rc::clone(&callback);
        hide_btn.connect_clicked(move |_| cb(MenuAction::Hide));
    }

    let quit_btn = gtk::Button::with_label("Quit");
    quit_btn.set_relief(gtk::ReliefStyle::None);
    quit_btn.style_context().add_class("agy-action-btn");
    quit_btn.style_context().add_class("agy-action-btn-danger");
    {
        let cb = Rc::clone(&callback);
        quit_btn.connect_clicked(move |_| cb(MenuAction::Quit));
    }

    footer.pack_start(&reload_btn, true, true, 0);
    footer.pack_start(&hide_btn, true, true, 0);
    footer.pack_start(&quit_btn, true, true, 0);
    card.pack_start(&footer, false, false, 0);

    window.add(&card);
}

fn append_check_button<F>(container: &gtk::Box, label: &str, active: bool, on_toggle: F)
where
    F: Fn(bool) + 'static,
{
    let btn = gtk::CheckButton::with_label(label);
    btn.set_active(active);
    btn.style_context().add_class("agy-toggle-check");
    btn.connect_toggled(move |cb| {
        on_toggle(cb.is_active());
    });
    container.pack_start(&btn, false, false, 0);
}

pub(crate) fn add_popover_separator(container: &gtk::Box) {
    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    sep.style_context().add_class("agy-popover-sep");
    container.pack_start(&sep, false, false, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_places_above_anchor_and_flips_below_when_near_top_edge() {
        let area = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };

        // Normal bottom-right dock position: popover sits 8px above anchor, centered.
        let (x1, y1) = compute_popover_position(1600, 960, 138, 40, 264, 340, area);
        assert_eq!(x1, 1537);
        assert_eq!(y1, 960 - 340 - 8);

        // Near top edge: insufficient room above, flips 8px below anchor.
        let (x2, y2) = compute_popover_position(400, 100, 138, 40, 264, 340, area);
        assert_eq!(x2, 337);
        assert_eq!(y2, 100 + 40 + 8);

        // Near right edge on offset monitor: clamped cleanly inside monitor workarea.
        let right_monitor = ScreenRect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let (x3, y3) = compute_popover_position(3760, 900, 138, 40, 264, 340, right_monitor);
        assert_eq!(x3, 1920 + 1920 - 264 - 8);
        assert_eq!(y3, 900 - 340 - 8);

        // PreferBelow places 8px below anchor when space permits, and flips above near bottom.
        let (xb1, yb1) = compute_popover_position_with_placement(
            500,
            400,
            138,
            40,
            312,
            120,
            area,
            PopoverPlacement::PreferBelow,
        );
        assert_eq!(xb1, 413);
        assert_eq!(yb1, 400 + 40 + 8);

        let (xb2, yb2) = compute_popover_position_with_placement(
            1750,
            990,
            138,
            40,
            312,
            120,
            area,
            PopoverPlacement::PreferBelow,
        );
        assert_eq!(xb2, 1920 - 312 - 8);
        assert_eq!(yb2, 990 - 120 - 8);
    }

    #[test]
    fn formats_pet_menu_labels_for_cjk_and_matching_ids() {
        let roxy = PetMenuItem {
            id: "roxy-migurdia".to_string(),
            display_name: "洛琪希".to_string(),
            is_v2: true,
            active: true,
        };
        assert_eq!(format_pet_menu_label(&roxy), "洛琪希 (roxy-migurdia)");

        let same = PetMenuItem {
            id: "shaula".to_string(),
            display_name: "shaula".to_string(),
            is_v2: false,
            active: false,
        };
        assert_eq!(format_pet_menu_label(&same), "shaula");
    }
}
