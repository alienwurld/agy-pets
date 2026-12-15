use std::cell::{Cell, RefCell};
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_pets::config::{save_config, AppConfig, WindowPosition};
use gtk::cairo::{RectangleInt, Region};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::ipc::server::IpcServer;
use crate::ipc::{IpcMessage, IpcReply};
use crate::pets::spritesheet::{AnimationState, SpriteSheet};
use crate::pets::{PetEntry, PetRegistry};
use crate::platform::x11;
use crate::state::{default_state_subtitle, PetViewState, StateMachine};
use crate::ui::canvas::{
    self, DockButton, FadeValue, HitTarget, RectF, RenderModel, SpriteRenderFrame, UiLayout,
};
use crate::ui::gaze::{GazeDirection, GazeTracker};
use crate::ui::menu::{self, MenuAction, MenuSnapshot, PetMenuItem, QuickPopover};
use crate::ui::wander::IdleWander;

const DRAG_THRESHOLD_PX: f64 = 4.0;
const DEFAULT_MARGIN_PX: i32 = 48;
const EDGE_MARGIN_PX: i32 = 8;
const SNAP_THRESHOLD_PX: i32 = 16;
const WANDER_MARGIN_PX: i32 = 16;

const STATUS_IDLE_HIDE_DELAY: Duration = Duration::from_secs(8);
const DOCK_HIDE_DELAY: Duration = Duration::from_millis(1500);
const CLICK_WAVE_DURATION: Duration = Duration::from_millis(1600);
const CLICK_JUMP_DURATION: Duration = Duration::from_millis(1500);
const SWITCH_GREET_DURATION: Duration = Duration::from_millis(1200);
const POSITION_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const POPOVER_REOPEN_GUARD: Duration = Duration::from_millis(250);
const GAZE_POLL_MS: u64 = 100;
const FADE_TICK_MS: u64 = 33;

const PILL_FADE_IN_MS: f64 = 180.0;
const PILL_FADE_OUT_MS: f64 = 260.0;
const DOCK_FADE_IN_MS: f64 = 150.0;
const DOCK_FADE_OUT_MS: f64 = 240.0;
const INTERACTIVE_OPACITY_THRESHOLD: f64 = 0.05;

#[derive(Debug, Clone)]
pub struct WindowOptions {
    pub registry: PetRegistry,
    pub pet_dirs: Vec<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub config: AppConfig,
    pub scale: f64,
    pub pixel_art: bool,
    pub always_on_top: bool,
    pub initial_position: Option<WindowPosition>,
    pub initial_state: AnimationState,
    pub socket_path: PathBuf,
    pub auto_hide_status_when_idle: bool,
    pub auto_hide_dock: bool,
    pub cursor_gaze: bool,
    pub idle_wander: bool,
}

#[derive(Copy, Clone, Debug)]
struct PressGesture {
    start_root: (f64, f64),
    target: Option<HitTarget>,
}

struct CompanionRuntime {
    active_pet_id: String,
    pet_display_name: String,
    registry: PetRegistry,
    pet_dirs: Vec<PathBuf>,
    sheet: SpriteSheet,
    config: AppConfig,
    config_path: Option<PathBuf>,

    layout: UiLayout,
    pixel_art: bool,
    always_on_top: bool,
    hidden: bool,
    auto_hide_status_when_idle: bool,
    auto_hide_dock: bool,
    cursor_gaze_enabled: bool,
    idle_wander_enabled: bool,

    state_machine: StateMachine,
    last_view: PetViewState,
    current_animation: AnimationState,
    frame: u32,

    click_reaction: Option<(AnimationState, Instant)>,
    next_click_is_jump: bool,

    gaze_tracker: GazeTracker,
    active_gaze: Option<GazeDirection>,

    wander: IdleWander,
    last_wander_tick: Instant,

    pill_fade: FadeValue,
    dock_fade: FadeValue,
    last_fade_tick: Instant,

    status_pinned_override: bool,
    status_idle_hide_at: Option<Instant>,
    pointer_inside: bool,
    dock_hide_at: Option<Instant>,

    pill_hovered: bool,
    hovered_dock: Option<DockButton>,
    pressed_dock: Option<DockButton>,
    is_dragging: bool,

    win_x: i32,
    win_y: i32,
    shape_epoch: u64,
    applied_input_shape: Option<(u64, AnimationState, bool, bool)>,

    context_menu: Option<gtk::Menu>,
    quick_popover: Option<QuickPopover>,
    last_popover_closed_at: Option<Instant>,

    position_save_timer: Option<glib::SourceId>,
    pending_position_save: bool,
    user_drag_moved: bool,
    last_programmatic_move: Option<(i32, i32)>,

    frame_timer: Option<glib::SourceId>,
    state_timer: Option<glib::SourceId>,
    reaction_timer: Option<glib::SourceId>,
    fade_timer: Option<glib::SourceId>,
    overlay_hide_timer: Option<glib::SourceId>,
    gaze_timer: Option<glib::SourceId>,
    wander_timer: Option<glib::SourceId>,

    debug: bool,
}

impl CompanionRuntime {
    fn effective_animation(&self, view: &PetViewState, now: Instant) -> AnimationState {
        if !view.is_idle {
            return view.animation;
        }
        if let Some((anim, until)) = self.click_reaction {
            if now < until {
                return anim;
            }
        }
        if self.idle_wander_enabled {
            if let Some(walk_anim) = self.wander.animation() {
                return walk_anim;
            }
        }
        view.animation
    }

    fn effective_gaze(&self, view: &PetViewState, now: Instant) -> Option<GazeDirection> {
        if self.is_gaze_eligible(view, now) {
            self.active_gaze
        } else {
            None
        }
    }

    fn is_gaze_eligible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.hidden
            && self.cursor_gaze_enabled
            && self.sheet.has_gaze()
            && view.is_idle
            && self.click_reaction.is_none_or(|(_, until)| now >= until)
            && !self.wander.is_walking()
            && !self.is_dragging
            && self.context_menu.is_none()
            && self.quick_popover.is_none()
    }

    fn is_wander_eligible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.hidden
            && self.idle_wander_enabled
            && view.is_idle
            && self.click_reaction.is_none_or(|(_, until)| now >= until)
            && !self.pointer_inside
            && !self.is_dragging
            && self.context_menu.is_none()
            && self.quick_popover.is_none()
    }

    fn desired_pill_visible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.auto_hide_status_when_idle
            || self.status_pinned_override
            || !view.is_idle
            || self.pill_hovered
            || self.status_idle_hide_at.is_some_and(|t| now < t)
    }

    fn desired_dock_visible(&self, now: Instant) -> bool {
        !self.auto_hide_dock
            || self.pointer_inside
            || self.pressed_dock.is_some()
            || self.context_menu.is_some()
            || self.quick_popover.is_some()
            || self.dock_hide_at.is_some_and(|t| now < t)
    }

    fn pill_interactive(&self) -> bool {
        self.pill_fade.opacity() >= INTERACTIVE_OPACITY_THRESHOLD
    }

    fn dock_interactive(&self) -> bool {
        self.dock_fade.opacity() >= INTERACTIVE_OPACITY_THRESHOLD
    }
}

/// Open the frameless, ARGB32 transparent, click-through GTK3 pet window and run the main loop.
pub fn run_pet_window(
    pet: &PetEntry,
    sheet: SpriteSheet,
    opts: WindowOptions,
) -> Result<(), String> {
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    if let Some(screen) = gdk::Screen::default() {
        let provider = gtk::CssProvider::new();
        if let Err(e) = provider.load_from_data(menu::APP_CSS.as_bytes()) {
            eprintln!("warning: failed to load companion CSS provider: {e}");
        } else {
            gtk::StyleContext::add_provider_for_screen(
                &screen,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    let layout = UiLayout::compute(opts.scale);
    let now = Instant::now();

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(&format!("agy-pets — {}", pet.manifest.display_name));
    window.set_decorated(false);
    window.set_keep_above(opts.always_on_top);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_resizable(false);
    window.set_app_paintable(true);
    window.set_default_size(layout.win_w, layout.win_h);
    window.style_context().add_class("agy-pet-window");

    apply_rgba_visual(&window);
    window.connect_screen_changed(|win, _| apply_rgba_visual(win));

    let (init_x, init_y) = if let Some(pos) = opts.initial_position {
        let center_x = pos.x + layout.win_w / 2;
        let center_y = pos.y + layout.win_h / 2;
        let (cx, cy) = match x11::monitor_workarea_at(center_x, center_y)
            .or_else(x11::primary_workarea)
        {
            Some(area) => x11::clamp_window_to_workarea(
                pos.x,
                pos.y,
                layout.win_w,
                layout.win_h,
                area,
                EDGE_MARGIN_PX,
            ),
            None => (pos.x, pos.y),
        };
        window.move_(cx, cy);
        (cx, cy)
    } else {
        position_bottom_right(&window, layout.win_w, layout.win_h)
    };

    let drawing_area = gtk::DrawingArea::new();
    drawing_area.set_size_request(layout.win_w, layout.win_h);
    drawing_area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    window.add(&drawing_area);

    let state_machine = StateMachine::new(opts.initial_state);
    let initial_view = state_machine.view_state();
    let initial_pill = if !opts.auto_hide_status_when_idle || !initial_view.is_idle {
        1.0
    } else {
        0.0
    };
    let initial_dock = if !opts.auto_hide_dock { 1.0 } else { 0.0 };

    let runtime = Rc::new(RefCell::new(CompanionRuntime {
        active_pet_id: pet.manifest.id.clone(),
        pet_display_name: pet.manifest.display_name.clone(),
        registry: opts.registry,
        pet_dirs: opts.pet_dirs,
        sheet,
        config: opts.config,
        config_path: opts.config_path,
        layout,
        pixel_art: opts.pixel_art,
        always_on_top: opts.always_on_top,
        hidden: false,
        auto_hide_status_when_idle: opts.auto_hide_status_when_idle,
        auto_hide_dock: opts.auto_hide_dock,
        cursor_gaze_enabled: opts.cursor_gaze,
        idle_wander_enabled: opts.idle_wander,
        state_machine,
        last_view: initial_view,
        current_animation: opts.initial_state,
        frame: 0,
        click_reaction: None,
        next_click_is_jump: false,
        gaze_tracker: GazeTracker::new(),
        active_gaze: None,
        wander: IdleWander::new(now),
        last_wander_tick: now,
        pill_fade: FadeValue::new(initial_pill, PILL_FADE_IN_MS, PILL_FADE_OUT_MS),
        dock_fade: FadeValue::new(initial_dock, DOCK_FADE_IN_MS, DOCK_FADE_OUT_MS),
        last_fade_tick: now,
        status_pinned_override: false,
        status_idle_hide_at: None,
        pointer_inside: false,
        dock_hide_at: None,
        pill_hovered: false,
        hovered_dock: None,
        pressed_dock: None,
        is_dragging: false,
        win_x: init_x,
        win_y: init_y,
        shape_epoch: 0,
        applied_input_shape: None,
        context_menu: None,
        quick_popover: None,
        last_popover_closed_at: None,
        position_save_timer: None,
        pending_position_save: false,
        user_drag_moved: false,
        last_programmatic_move: Some((init_x, init_y)),
        frame_timer: None,
        state_timer: None,
        reaction_timer: None,
        fade_timer: None,
        overlay_hide_timer: None,
        gaze_timer: None,
        wander_timer: None,
        debug: is_debug_enabled(),
    }));

    apply_input_shape_if_needed(&runtime, &window);

    {
        let runtime_realize = Rc::clone(&runtime);
        window.connect_realize(move |win| {
            runtime_realize.borrow_mut().applied_input_shape = None;
            apply_input_shape_if_needed(&runtime_realize, win);
        });
    }

    {
        let runtime_cfg = Rc::clone(&runtime);
        let win_cfg = window.clone();
        window.connect_configure_event(move |_, ev| {
            let (x, y) = ev.position();
            let should_schedule = {
                let mut rt = runtime_cfg.borrow_mut();
                let moved = rt.win_x != x || rt.win_y != y;
                rt.win_x = x;
                rt.win_y = y;
                if rt.last_programmatic_move == Some((x, y)) {
                    rt.last_programmatic_move = None;
                    false
                } else if !moved || rt.wander.is_walking() {
                    false
                } else {
                    rt.pending_position_save = true;
                    if rt.is_dragging {
                        rt.user_drag_moved = true;
                    }
                    true
                }
            };
            if should_schedule {
                schedule_position_save(&runtime_cfg, &win_cfg);
            }
            false
        });
    }

    {
        let runtime_draw = Rc::clone(&runtime);
        drawing_area.connect_draw(move |_, cr| {
            let rt = runtime_draw.borrow();
            let view = &rt.last_view;
            let now = Instant::now();
            let sprite_frame = if let Some(dir) = rt.effective_gaze(view, now) {
                SpriteRenderFrame::Gaze(dir)
            } else {
                SpriteRenderFrame::Animation {
                    state: rt.current_animation,
                    frame: rt.frame,
                }
            };
            let title = view
                .task_title
                .as_deref()
                .unwrap_or(rt.pet_display_name.as_str());
            let subtitle = view
                .subtitle
                .as_deref()
                .unwrap_or_else(|| default_state_subtitle(view.animation));

            canvas::render_companion(
                cr,
                &RenderModel {
                    sheet: &rt.sheet,
                    layout: &rt.layout,
                    sprite_frame,
                    pixel_art: rt.pixel_art,
                    pill_title: title,
                    pill_subtitle: subtitle,
                    active_sessions: view.active_sessions,
                    pill_opacity: rt.pill_fade.opacity(),
                    dock_opacity: rt.dock_fade.opacity(),
                    pill_hovered: rt.pill_hovered,
                    hovered_dock: rt.hovered_dock,
                    pressed_dock: rt.pressed_dock,
                },
            );
            glib::Propagation::Stop
        });
    }

    let press_gesture: Rc<Cell<Option<PressGesture>>> = Rc::new(Cell::new(None));

    {
        let runtime_enter = Rc::clone(&runtime);
        let win_enter = window.clone();
        let area_enter = drawing_area.clone();
        drawing_area.connect_enter_notify_event(move |_, event| {
            let mode = event.mode();
            if !matches!(mode, gdk::CrossingMode::Normal | gdk::CrossingMode::Ungrab) {
                return glib::Propagation::Proceed;
            }
            let (lx, ly) = event.position();
            let now = Instant::now();
            {
                let mut rt = runtime_enter.borrow_mut();
                if mode == gdk::CrossingMode::Ungrab
                    || !event.state().contains(gdk::ModifierType::BUTTON1_MASK)
                {
                    rt.is_dragging = false;
                }
                rt.pointer_inside = true;
                rt.dock_hide_at = None;
                rt.wander.pause_and_reset(now);
                update_hover_state(&mut rt, lx, ly);
            }
            sync_runtime(&runtime_enter, &win_enter, &area_enter);
            glib::Propagation::Proceed
        });
    }

    {
        let runtime_leave = Rc::clone(&runtime);
        let win_leave = window.clone();
        let area_leave = drawing_area.clone();
        drawing_area.connect_leave_notify_event(move |_, event| {
            if event.detail() == gdk::NotifyType::Inferior
                || event.mode() == gdk::CrossingMode::Grab
            {
                return glib::Propagation::Proceed;
            }
            let now = Instant::now();
            {
                let mut rt = runtime_leave.borrow_mut();
                if event.mode() == gdk::CrossingMode::Ungrab
                    || !event.state().contains(gdk::ModifierType::BUTTON1_MASK)
                {
                    rt.is_dragging = false;
                }
                if rt.is_dragging {
                    return glib::Propagation::Proceed;
                }
                rt.pointer_inside = false;
                rt.pill_hovered = false;
                rt.hovered_dock = None;
                if rt.auto_hide_dock {
                    rt.dock_hide_at = Some(now + DOCK_HIDE_DELAY);
                }
            }
            sync_runtime(&runtime_leave, &win_leave, &area_leave);
            glib::Propagation::Proceed
        });
    }

    {
        let runtime_press = Rc::clone(&runtime);
        let gesture_press = Rc::clone(&press_gesture);
        let win_press = window.clone();
        let area_press = drawing_area.clone();
        drawing_area.connect_button_press_event(move |_, event| {
            if event.button() == 3 {
                gesture_press.set(None);
                close_quick_popover(&runtime_press, &win_press, &area_press);
                let snapshot = build_menu_snapshot(&runtime_press.borrow());
                let rt_action = Rc::clone(&runtime_press);
                let win_action = win_press.clone();
                let area_action = area_press.clone();
                let context_menu = menu::build_context_menu(&snapshot, move |action| {
                    apply_menu_action(&rt_action, &win_action, &area_action, action);
                });

                {
                    let rt_deact = Rc::clone(&runtime_press);
                    let win_deact = win_press.clone();
                    let area_deact = area_press.clone();
                    context_menu.connect_deactivate(move |_| {
                        let rt_c = Rc::clone(&rt_deact);
                        let win_c = win_deact.clone();
                        let area_c = area_deact.clone();
                        glib::idle_add_local_once(move || {
                            rt_c.borrow_mut().context_menu = None;
                            sync_runtime(&rt_c, &win_c, &area_c);
                        });
                    });
                }

                runtime_press.borrow_mut().context_menu = Some(context_menu.clone());
                sync_runtime(&runtime_press, &win_press, &area_press);
                context_menu.popup_at_pointer(Some(event));
                return glib::Propagation::Stop;
            }

            if event.button() != 1 {
                return glib::Propagation::Proceed;
            }
            let (lx, ly) = event.position();
            let (target, changed_draw) = {
                let mut rt = runtime_press.borrow_mut();
                let target = rt
                    .layout
                    .hit_test(lx, ly, rt.pill_interactive(), rt.dock_interactive());
                let prev_pressed = rt.pressed_dock;
                rt.pressed_dock = match target {
                    Some(HitTarget::Dock(btn)) => Some(btn),
                    _ => None,
                };
                (target, prev_pressed != rt.pressed_dock)
            };
            gesture_press.set(Some(PressGesture {
                start_root: event.root(),
                target,
            }));
            if changed_draw {
                area_press.queue_draw();
            }
            glib::Propagation::Stop
        });
    }

    {
        let runtime_motion = Rc::clone(&runtime);
        let gesture_motion = Rc::clone(&press_gesture);
        let win_motion = window.clone();
        let area_motion = drawing_area.clone();
        drawing_area.connect_motion_notify_event(move |_, event| {
            let (lx, ly) = event.position();
            let mut need_sync = false;
            let mut need_draw = false;
            let mut begin_drag_at: Option<(i32, i32)> = None;

            if let Some(gesture) = gesture_motion.get() {
                if !event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                    gesture_motion.set(None);
                    let mut rt = runtime_motion.borrow_mut();
                    if rt.pressed_dock.take().is_some() {
                        need_draw = true;
                    }
                } else {
                    let (cur_x, cur_y) = event.root();
                    let dist = (cur_x - gesture.start_root.0).hypot(cur_y - gesture.start_root.1);
                    if dist >= DRAG_THRESHOLD_PX
                        && !matches!(gesture.target, Some(HitTarget::Dock(_)))
                    {
                        gesture_motion.set(None);
                        let now = Instant::now();
                        {
                            let mut rt = runtime_motion.borrow_mut();
                            rt.is_dragging = true;
                            rt.pressed_dock = None;
                            rt.active_gaze = None;
                            rt.gaze_tracker.reset();
                            rt.wander.pause_and_reset(now);
                        }
                        sync_runtime(&runtime_motion, &win_motion, &area_motion);
                        begin_drag_at = Some((
                            gesture.start_root.0.round() as i32,
                            gesture.start_root.1.round() as i32,
                        ));
                    }
                }
            }

            if let Some((sx, sy)) = begin_drag_at {
                win_motion.begin_move_drag(1, sx, sy, event.time());
                return glib::Propagation::Stop;
            }

            {
                let mut rt = runtime_motion.borrow_mut();
                if !event.state().contains(gdk::ModifierType::BUTTON1_MASK) && rt.is_dragging {
                    rt.is_dragging = false;
                    need_sync = true;
                }
                let was_inside = rt.pointer_inside;
                let had_dock_hide = rt.dock_hide_at.is_some();
                rt.pointer_inside = true;
                rt.dock_hide_at = None;
                let hover_changed = update_hover_state(&mut rt, lx, ly);
                if !was_inside || had_dock_hide {
                    need_sync = true;
                }
                if hover_changed {
                    need_draw = true;
                }
            }

            if need_sync {
                sync_runtime(&runtime_motion, &win_motion, &area_motion);
            } else if need_draw {
                area_motion.queue_draw();
            }

            glib::Propagation::Proceed
        });
    }

    {
        let runtime_release = Rc::clone(&runtime);
        let gesture_release = Rc::clone(&press_gesture);
        let win_release = window.clone();
        let area_release = drawing_area.clone();
        drawing_area.connect_button_release_event(move |_, event| {
            if event.button() != 1 {
                return glib::Propagation::Proceed;
            }

            let Some(gesture) = gesture_release.take() else {
                return glib::Propagation::Proceed;
            };

            let (lx, ly) = event.position();
            let now = Instant::now();
            let mut should_focus_agy = false;
            let mut should_toggle_popover = false;
            let mut should_sync = false;
            let mut should_draw = false;

            {
                let mut rt = runtime_release.borrow_mut();
                if rt.pressed_dock.take().is_some() {
                    should_draw = true;
                }
                let release_target =
                    rt.layout
                        .hit_test(lx, ly, rt.pill_interactive(), rt.dock_interactive());

                if release_target == gesture.target {
                    match release_target {
                        Some(HitTarget::Sprite) => {
                            trigger_click_reaction(&mut rt, now);
                            should_sync = true;
                        }
                        Some(HitTarget::StatusPill) => {
                            if rt.last_view.active_sessions > 1 {
                                rt.state_machine.cycle_focused_session();
                                should_sync = true;
                            } else {
                                should_focus_agy = true;
                            }
                        }
                        Some(HitTarget::Dock(DockButton::QuickPrompt)) => {
                            should_focus_agy = true;
                            if rt.last_view.is_idle && rt.click_reaction.is_none() {
                                start_reaction(&mut rt, AnimationState::Waving, CLICK_WAVE_DURATION, now);
                                should_sync = true;
                            }
                        }
                        Some(HitTarget::Dock(DockButton::Activity)) => {
                            if rt.last_view.active_sessions > 1 {
                                rt.state_machine.cycle_focused_session();
                            } else if rt.auto_hide_status_when_idle && rt.last_view.is_idle {
                                if rt.status_idle_hide_at.is_some_and(|t| now < t) {
                                    rt.status_idle_hide_at = None;
                                } else {
                                    rt.status_idle_hide_at = Some(now + STATUS_IDLE_HIDE_DELAY);
                                }
                            }
                            should_sync = true;
                        }
                        Some(HitTarget::Dock(DockButton::Menu)) => {
                            should_toggle_popover = true;
                        }
                        None => {}
                    }
                }
            }

            if should_toggle_popover {
                toggle_quick_popover(&runtime_release, &win_release, &area_release);
            }
            if should_focus_agy {
                let _ = x11::focus_antigravity_window();
            }
            if should_sync {
                sync_runtime(&runtime_release, &win_release, &area_release);
            } else if should_draw {
                area_release.queue_draw();
            }

            glib::Propagation::Proceed
        });
    }

    {
        let runtime_del = Rc::clone(&runtime);
        window.connect_delete_event(move |_, _| {
            quit_companion(&runtime_del);
            glib::Propagation::Stop
        });
    }

    {
        let runtime_key = Rc::clone(&runtime);
        window.connect_key_press_event(move |_, key| {
            if matches!(
                key.keyval(),
                gdk::keys::constants::Escape | gdk::keys::constants::q | gdk::keys::constants::Q
            ) {
                quit_companion(&runtime_key);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    sync_runtime(&runtime, &window, &drawing_area);

    let ipc_server = {
        let runtime_ipc = Rc::clone(&runtime);
        let win_ipc = window.clone();
        let area_ipc = drawing_area.clone();
        IpcServer::start_with_reply(opts.socket_path.clone(), move |msg| match msg {
            IpcMessage::HookEvent(ev) => {
                let now = Instant::now();
                let was_hidden = {
                    let mut rt = runtime_ipc.borrow_mut();
                    let hidden = rt.hidden;
                    if hidden {
                        rt.hidden = false;
                        rt.shape_epoch = rt.shape_epoch.wrapping_add(1);
                    }
                    rt.click_reaction = None;
                    rt.wander.pause_and_reset(now);
                    rt.gaze_tracker.reset();
                    rt.active_gaze = None;
                    rt.state_machine.apply_event(ev, now);
                    hidden
                };
                if was_hidden {
                    win_ipc.show_all();
                }
                sync_runtime(&runtime_ipc, &win_ipc, &area_ipc);
                None
            }
            IpcMessage::SelectPet { pet_id } => {
                match switch_pet_live(&runtime_ipc, &win_ipc, &area_ipc, &pet_id) {
                    Ok(message) => Some(IpcReply::ok(message)),
                    Err(message) => Some(IpcReply::err(message)),
                }
            }
            IpcMessage::ReloadPets => match reload_pets_live(&runtime_ipc, &win_ipc, &area_ipc) {
                Ok(message) => Some(IpcReply::ok(message)),
                Err(message) => Some(IpcReply::err(message)),
            },
            IpcMessage::Quit => {
                let rt_quit = Rc::clone(&runtime_ipc);
                glib::idle_add_local_once(move || quit_companion(&rt_quit));
                Some(IpcReply::ok("Stopping agy-pets daemon"))
            }
        })?
    };

    {
        let rt_sigint = Rc::clone(&runtime);
        glib::unix_signal_add_local(libc::SIGINT, move || {
            quit_companion(&rt_sigint);
            glib::ControlFlow::Break
        });
    }
    {
        let rt_sigterm = Rc::clone(&runtime);
        glib::unix_signal_add_local(libc::SIGTERM, move || {
            quit_companion(&rt_sigterm);
            glib::ControlFlow::Break
        });
    }

    window.show_all();
    gtk::main();

    drop(ipc_server);
    Ok(())
}

fn build_menu_snapshot(rt: &CompanionRuntime) -> MenuSnapshot {
    let pets = rt
        .registry
        .entries()
        .iter()
        .map(|entry| {
            let is_v2 = if entry.manifest.id == rt.active_pet_id {
                rt.sheet.has_gaze()
            } else {
                entry.manifest.sprite_version_number.unwrap_or(1) >= 2
            };
            PetMenuItem {
                id: entry.manifest.id.clone(),
                display_name: entry.manifest.display_name.clone(),
                is_v2,
                active: entry.manifest.id == rt.active_pet_id,
            }
        })
        .collect();

    MenuSnapshot {
        pets,
        active_pet_id: rt.active_pet_id.clone(),
        active_pet_display_name: rt.pet_display_name.clone(),
        active_pet_has_gaze: rt.sheet.has_gaze(),
        scale: rt.layout.scale,
        always_on_top: rt.always_on_top,
        auto_hide_status_when_idle: rt.auto_hide_status_when_idle,
        auto_hide_dock: rt.auto_hide_dock,
        cursor_gaze: rt.cursor_gaze_enabled,
        idle_wander: rt.idle_wander_enabled,
        pixel_art_filtering: rt.pixel_art,
    }
}

fn dock_anchor_rect_root(rt: &CompanionRuntime) -> (i32, i32, i32, i32) {
    (
        rt.win_x + rt.layout.dock.x.round() as i32,
        rt.win_y + rt.layout.dock.y.round() as i32,
        rt.layout.dock.w.round() as i32,
        rt.layout.dock.h.round() as i32,
    )
}

fn toggle_quick_popover(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let (is_open, guarded) = {
        let rt = runtime_rc.borrow();
        let guarded = rt
            .last_popover_closed_at
            .is_some_and(|t| t.elapsed() < POPOVER_REOPEN_GUARD);
        (rt.quick_popover.is_some(), guarded)
    };

    if is_open {
        close_quick_popover(runtime_rc, window, drawing_area);
        return;
    }
    if guarded {
        return;
    }

    let (snapshot, anchor) = {
        let rt = runtime_rc.borrow();
        (build_menu_snapshot(&rt), dock_anchor_rect_root(&rt))
    };

    let rt_action = Rc::clone(runtime_rc);
    let win_action = window.clone();
    let area_action = drawing_area.clone();

    let rt_close = Rc::clone(runtime_rc);
    let win_close = window.clone();
    let area_close = drawing_area.clone();

    let popover = QuickPopover::open(
        window,
        &snapshot,
        anchor,
        move |action| apply_menu_action(&rt_action, &win_action, &area_action, action),
        move || close_quick_popover(&rt_close, &win_close, &area_close),
    );

    runtime_rc.borrow_mut().quick_popover = Some(popover);
    sync_runtime(runtime_rc, window, drawing_area);
}

fn close_quick_popover(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let popped = {
        let mut rt = runtime_rc.borrow_mut();
        let popped = rt.quick_popover.take();
        if popped.is_some() {
            rt.last_popover_closed_at = Some(Instant::now());
        }
        popped
    };

    if let Some(pop) = popped {
        pop.close();
        sync_runtime(runtime_rc, window, drawing_area);
    }
}

fn schedule_popover_refresh(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let rt_idle = Rc::clone(runtime_rc);
    let win_idle = window.clone();
    let area_idle = drawing_area.clone();

    glib::idle_add_local_once(move || {
        let (popover_opt, snapshot, anchor) = {
            let rt = rt_idle.borrow();
            let Some(pop) = rt.quick_popover.clone() else {
                return;
            };
            (Some(pop), build_menu_snapshot(&rt), dock_anchor_rect_root(&rt))
        };

        if let Some(pop) = popover_opt {
            let rt_action = Rc::clone(&rt_idle);
            let win_action = win_idle.clone();
            let area_action = area_idle.clone();
            pop.refresh(&snapshot, anchor, move |action| {
                apply_menu_action(&rt_action, &win_action, &area_action, action);
            });
        }
    });
}

fn apply_menu_action(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    action: MenuAction,
) {
    match action {
        MenuAction::SelectPet(id) => {
            if let Err(err) = switch_pet_live(runtime_rc, window, drawing_area, &id) {
                eprintln!("warning: {err}");
            }
        }
        MenuAction::SetScale(scale) => {
            set_scale_live(runtime_rc, window, drawing_area, scale);
        }
        MenuAction::SetAlwaysOnTop(val) => {
            let cfg_save = {
                let mut rt = runtime_rc.borrow_mut();
                rt.always_on_top = val;
                rt.config.always_on_top = val;
                (rt.config.clone(), rt.config_path.clone(), rt.quick_popover.is_some())
            };
            window.set_keep_above(val);
            persist_config(&cfg_save.0, cfg_save.1.as_deref());
            if cfg_save.2 {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetAutoHideStatus(val) => {
            let (cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.auto_hide_status_when_idle = val;
                rt.config.auto_hide_status_when_idle = val;
                if val {
                    rt.status_idle_hide_at = None;
                }
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    rt.quick_popover.is_some(),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetAutoHideDock(val) => {
            let (cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.auto_hide_dock = val;
                rt.config.auto_hide_dock = val;
                if val {
                    rt.dock_hide_at = None;
                }
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    rt.quick_popover.is_some(),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetCursorGaze(val) => {
            let (cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.cursor_gaze_enabled = val;
                rt.config.cursor_gaze = val;
                if !val {
                    rt.active_gaze = None;
                    rt.gaze_tracker.reset();
                }
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    rt.quick_popover.is_some(),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            drawing_area.queue_draw();
            if has_popover {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetIdleWander(val) => {
            let (cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.idle_wander_enabled = val;
                rt.config.idle_wander = val;
                if !val {
                    rt.wander.pause_and_reset(Instant::now());
                }
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    rt.quick_popover.is_some(),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetPixelArt(val) => {
            let (cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.pixel_art = val;
                rt.config.pixel_art_filtering = val;
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    rt.quick_popover.is_some(),
                )
            };
            persist_config(&cfg, path.as_deref());
            drawing_area.queue_draw();
            if has_popover {
                schedule_popover_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::ReloadPets => {
            if let Err(err) = reload_pets_live(runtime_rc, window, drawing_area) {
                eprintln!("warning: {err}");
            }
        }
        MenuAction::Hide => {
            hide_companion(runtime_rc, window, drawing_area);
        }
        MenuAction::Quit => {
            quit_companion(runtime_rc);
        }
    }
}

fn switch_pet_live(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    requested_id: &str,
) -> Result<String, String> {
    let pet = {
        let mut rt = runtime_rc.borrow_mut();
        if let Some(found) = rt.registry.select(Some(requested_id)) {
            found.clone()
        } else {
            let rediscovered = PetRegistry::discover(&rt.pet_dirs);
            if !rediscovered.is_empty() {
                rt.registry = rediscovered;
            }
            if let Some(found) = rt.registry.select(Some(requested_id)) {
                found.clone()
            } else {
                let available: Vec<&str> = rt
                    .registry
                    .entries()
                    .iter()
                    .map(|e| e.manifest.id.as_str())
                    .collect();
                return Err(format!(
                    "unknown pet '{requested_id}'. Available pets: {}",
                    available.join(", ")
                ));
            }
        }
    };

    let new_sheet = SpriteSheet::load(&pet.spritesheet_path)?;
    let now = Instant::now();

    let (was_hidden, has_popover, cfg_to_save, cfg_path) = {
        let mut rt = runtime_rc.borrow_mut();
        // Dropping the previous SpriteSheet here immediately releases its Cairo ImageSurface.
        rt.sheet = new_sheet;
        rt.active_pet_id = pet.manifest.id.clone();
        rt.pet_display_name = pet.manifest.display_name.clone();
        rt.frame = 0;
        rt.shape_epoch = rt.shape_epoch.wrapping_add(1);

        if !rt.sheet.has_gaze() {
            rt.active_gaze = None;
            rt.gaze_tracker.reset();
        }
        if rt.last_view.is_idle {
            start_reaction(&mut rt, AnimationState::Waving, SWITCH_GREET_DURATION, now);
        }

        let was_hidden = rt.hidden;
        rt.hidden = false;
        rt.config.active_pet = Some(pet.manifest.id.clone());

        (
            was_hidden,
            rt.quick_popover.is_some(),
            rt.config.clone(),
            rt.config_path.clone(),
        )
    };

    if was_hidden {
        window.show_all();
    }
    window.set_title(&format!("agy-pets — {}", pet.manifest.display_name));
    persist_config(&cfg_to_save, cfg_path.as_deref());
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();

    if has_popover {
        schedule_popover_refresh(runtime_rc, window, drawing_area);
    }

    Ok(format!(
        "Switched pet to {} ({})",
        pet.manifest.display_name, pet.manifest.id
    ))
}

fn reload_pets_live(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) -> Result<String, String> {
    let (pet_dirs, active_id) = {
        let rt = runtime_rc.borrow();
        (rt.pet_dirs.clone(), rt.active_pet_id.clone())
    };

    let new_registry = PetRegistry::discover(&pet_dirs);
    if new_registry.is_empty() {
        let searched: Vec<String> = pet_dirs.iter().map(|d| d.display().to_string()).collect();
        return Err(format!("no pets found (searched: {})", searched.join(", ")));
    }

    let target = new_registry
        .select(Some(&active_id))
        .or_else(|| new_registry.select(None))
        .cloned()
        .ok_or_else(|| "no pets available after reload".to_string())?;

    let new_sheet = SpriteSheet::load(&target.spritesheet_path)?;
    let count = new_registry.len();

    let (has_popover, cfg_save) = {
        let mut rt = runtime_rc.borrow_mut();
        rt.registry = new_registry;
        rt.sheet = new_sheet;
        rt.active_pet_id = target.manifest.id.clone();
        rt.pet_display_name = target.manifest.display_name.clone();
        rt.frame = 0;
        rt.shape_epoch = rt.shape_epoch.wrapping_add(1);
        if !rt.sheet.has_gaze() {
            rt.active_gaze = None;
            rt.gaze_tracker.reset();
        }
        let cfg_save = if rt.config.active_pet.as_deref() != Some(target.manifest.id.as_str()) {
            rt.config.active_pet = Some(target.manifest.id.clone());
            Some((rt.config.clone(), rt.config_path.clone()))
        } else {
            None
        };
        (rt.quick_popover.is_some(), cfg_save)
    };

    window.set_title(&format!("agy-pets — {}", target.manifest.display_name));
    if let Some((cfg, path)) = cfg_save {
        persist_config(&cfg, path.as_deref());
    }
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();

    if has_popover {
        schedule_popover_refresh(runtime_rc, window, drawing_area);
    }

    Ok(format!(
        "Reloaded {count} pet(s) (active: {})",
        target.manifest.id
    ))
}

fn set_scale_live(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    new_scale: f64,
) {
    let scale = agy_pets::config::sanitize_scale(new_scale);
    let new_layout = UiLayout::compute(scale);

    let (nx, ny, has_popover, cfg_to_save, cfg_path) = {
        let mut rt = runtime_rc.borrow_mut();
        if let Some(timer) = rt.position_save_timer.take() {
            timer.remove();
        }
        rt.pending_position_save = false;
        rt.user_drag_moved = false;

        let old_w = rt.layout.win_w;
        let old_h = rt.layout.win_h;
        let center_x = rt.win_x + old_w / 2;
        let center_y = rt.win_y + old_h / 2;
        let area = x11::monitor_workarea_at(center_x, center_y).or_else(x11::primary_workarea);
        let (nx, ny) = x11::anchor_resized_window(
            x11::ScreenRect {
                x: rt.win_x,
                y: rt.win_y,
                width: old_w,
                height: old_h,
            },
            new_layout.win_w,
            new_layout.win_h,
            area,
            EDGE_MARGIN_PX,
        );

        rt.layout = new_layout;
        rt.win_x = nx;
        rt.win_y = ny;
        rt.last_programmatic_move = Some((nx, ny));
        rt.shape_epoch = rt.shape_epoch.wrapping_add(1);
        rt.config.scale = scale;
        rt.config.position = Some(WindowPosition { x: nx, y: ny });

        (
            nx,
            ny,
            rt.quick_popover.is_some(),
            rt.config.clone(),
            rt.config_path.clone(),
        )
    };

    drawing_area.set_size_request(new_layout.win_w, new_layout.win_h);
    window.set_default_size(new_layout.win_w, new_layout.win_h);
    window.resize(new_layout.win_w, new_layout.win_h);
    window.move_(nx, ny);

    persist_config(&cfg_to_save, cfg_path.as_deref());
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();

    if has_popover {
        schedule_popover_refresh(runtime_rc, window, drawing_area);
    }
}

fn hide_companion(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    close_quick_popover(runtime_rc, window, drawing_area);
    let menu = {
        let mut rt = runtime_rc.borrow_mut();
        rt.hidden = true;
        rt.pointer_inside = false;
        rt.pill_hovered = false;
        rt.hovered_dock = None;
        rt.pressed_dock = None;
        rt.is_dragging = false;
        rt.wander.pause_and_reset(Instant::now());
        rt.active_gaze = None;
        rt.gaze_tracker.reset();
        rt.context_menu.take()
    };
    if let Some(m) = menu {
        m.popdown();
    }
    sync_runtime(runtime_rc, window, drawing_area);
    window.hide();
}

fn schedule_position_save(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
) {
    let mut rt = runtime_rc.borrow_mut();
    if let Some(old) = rt.position_save_timer.take() {
        old.remove();
    }
    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();

    let id = glib::timeout_add_local_once(POSITION_SAVE_DEBOUNCE, move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return;
        };
        flush_position_save(&runtime, Some(&win_timer));
    });
    rt.position_save_timer = Some(id);
}

fn flush_position_save(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: Option<&gtk::Window>,
) {
    let (move_to, cfg_save, anchor_if_popover) = {
        let mut rt = runtime_rc.borrow_mut();
        if let Some(timer) = rt.position_save_timer.take() {
            timer.remove();
        }
        if !rt.pending_position_save {
            return;
        }

        let mut move_to = None;
        if rt.user_drag_moved {
            let center_x = rt.win_x + rt.layout.win_w / 2;
            let center_y = rt.win_y + rt.layout.win_h / 2;
            if let Some(area) =
                x11::monitor_workarea_at(center_x, center_y).or_else(x11::primary_workarea)
            {
                let (sx, sy) = x11::snap_window_to_workarea_edges(
                    rt.win_x,
                    rt.win_y,
                    rt.layout.win_w,
                    rt.layout.win_h,
                    area,
                    SNAP_THRESHOLD_PX,
                    EDGE_MARGIN_PX,
                );
                if (sx, sy) != (rt.win_x, rt.win_y) {
                    rt.last_programmatic_move = Some((sx, sy));
                    rt.win_x = sx;
                    rt.win_y = sy;
                    move_to = Some((sx, sy));
                }
            }
        }

        rt.pending_position_save = false;
        rt.user_drag_moved = false;
        rt.config.position = Some(WindowPosition {
            x: rt.win_x,
            y: rt.win_y,
        });

        let anchor = rt
            .quick_popover
            .as_ref()
            .map(|pop| (pop.clone(), dock_anchor_rect_root(&rt)));

        (
            move_to,
            (rt.config.clone(), rt.config_path.clone()),
            anchor,
        )
    };

    if let (Some(win), Some((sx, sy))) = (window, move_to) {
        win.move_(sx, sy);
    }
    if let Some((pop, anchor)) = anchor_if_popover {
        pop.reposition(anchor);
    }
    persist_config(&cfg_save.0, cfg_save.1.as_deref());
}

fn quit_companion(runtime_rc: &Rc<RefCell<CompanionRuntime>>) {
    let (popover, menu) = {
        let mut rt = runtime_rc.borrow_mut();
        (rt.quick_popover.take(), rt.context_menu.take())
    };
    if let Some(pop) = popover {
        pop.close();
    }
    if let Some(m) = menu {
        m.popdown();
    }
    flush_position_save(runtime_rc, None);
    gtk::main_quit();
}

fn persist_config(cfg: &AppConfig, path: Option<&std::path::Path>) {
    if let Err(err) = save_config(cfg, path) {
        eprintln!("warning: {err}");
    }
}

fn update_hover_state(rt: &mut CompanionRuntime, lx: f64, ly: f64) -> bool {
    let pill_hit = rt.pill_interactive() && rt.layout.pill.contains(lx, ly);
    let dock_hit = if rt.dock_interactive() {
        rt.layout.dock_button_at(lx, ly)
    } else {
        None
    };

    let changed = rt.pill_hovered != pill_hit || rt.hovered_dock != dock_hit;
    rt.pill_hovered = pill_hit;
    rt.hovered_dock = dock_hit;
    changed
}

fn trigger_click_reaction(rt: &mut CompanionRuntime, now: Instant) {
    let (anim, dur) = if rt.next_click_is_jump {
        (AnimationState::Jumping, CLICK_JUMP_DURATION)
    } else {
        (AnimationState::Waving, CLICK_WAVE_DURATION)
    };
    rt.next_click_is_jump = !rt.next_click_is_jump;
    start_reaction(rt, anim, dur, now);
}

fn start_reaction(rt: &mut CompanionRuntime, anim: AnimationState, dur: Duration, now: Instant) {
    rt.click_reaction = Some((anim, now + dur));
    rt.wander.pause_and_reset(now);
    rt.gaze_tracker.reset();
    rt.active_gaze = None;
}

fn schedule_frame_timer(
    rt: &mut CompanionRuntime,
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    drawing_area: &gtk::DrawingArea,
) {
    if let Some(id) = rt.frame_timer.take() {
        id.remove();
    }

    let count = rt.sheet.frame_count(rt.current_animation);
    if count <= 1 {
        return;
    }

    let rt_weak = Rc::downgrade(runtime_rc);
    let drawing_area_timer = drawing_area.clone();
    let interval = Duration::from_millis(rt.current_animation.frame_interval_ms());

    let id = glib::timeout_add_local(interval, move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        {
            let mut guard = runtime.borrow_mut();
            if guard.hidden {
                guard.frame_timer = None;
                return glib::ControlFlow::Break;
            }
            let frames = guard.sheet.frame_count(guard.current_animation);
            if frames <= 1 {
                guard.frame_timer = None;
                return glib::ControlFlow::Break;
            }
            guard.frame = (guard.frame + 1) % frames;
        }
        drawing_area_timer.queue_draw();
        glib::ControlFlow::Continue
    });

    rt.frame_timer = Some(id);
}

fn sync_runtime(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let now = Instant::now();
    let mut need_redraw = false;
    let mut is_hidden = false;

    {
        let mut rt = runtime_rc.borrow_mut();

        if let Some((_, until)) = rt.click_reaction {
            if now >= until {
                rt.click_reaction = None;
                need_redraw = true;
            }
        }
        if rt.status_idle_hide_at.is_some_and(|t| now >= t) {
            rt.status_idle_hide_at = None;
        }
        if rt.dock_hide_at.is_some_and(|t| now >= t) {
            rt.dock_hide_at = None;
        }

        let view = rt.state_machine.view_state();
        let was_idle = rt.last_view.is_idle;
        if view != rt.last_view {
            need_redraw = true;
        }
        if !was_idle && view.is_idle && rt.auto_hide_status_when_idle {
            rt.status_idle_hide_at = Some(now + STATUS_IDLE_HIDE_DELAY);
        }
        if !view.is_idle {
            rt.status_idle_hide_at = None;
            rt.click_reaction = None;
        }
        rt.last_view = view.clone();

        if rt.hidden {
            is_hidden = true;
            if let Some(id) = rt.frame_timer.take() {
                id.remove();
            }
            if let Some(id) = rt.gaze_timer.take() {
                id.remove();
            }
            if let Some(id) = rt.wander_timer.take() {
                id.remove();
            }
            if let Some(id) = rt.fade_timer.take() {
                id.remove();
            }
            if let Some(id) = rt.reaction_timer.take() {
                id.remove();
            }
            if let Some(id) = rt.overlay_hide_timer.take() {
                id.remove();
            }
        } else {
            // Update gaze eligibility and timer.
            if rt.is_gaze_eligible(&view, now) {
                if rt.gaze_timer.is_none() {
                    schedule_gaze_timer(&mut rt, runtime_rc, window, drawing_area);
                }
            } else {
                if let Some(id) = rt.gaze_timer.take() {
                    id.remove();
                }
                rt.gaze_tracker.reset();
                if rt.active_gaze.take().is_some() {
                    need_redraw = true;
                }
            }

            // Update wander eligibility and timer.
            if rt.is_wander_eligible(&view, now) {
                if rt.wander_timer.is_none() {
                    schedule_wander_timer(&mut rt, runtime_rc, window, drawing_area, now);
                }
            } else {
                if let Some(id) = rt.wander_timer.take() {
                    id.remove();
                }
                if rt.wander.pause_and_reset(now) {
                    need_redraw = true;
                }
            }

            // Resolve effective animation vs static gaze frame.
            let effective_anim = rt.effective_animation(&view, now);
            let showing_gaze = rt.effective_gaze(&view, now).is_some();

            if effective_anim != rt.current_animation {
                if rt.debug {
                    eprintln!(
                        "[agy-pets] state: {} -> {} ({})",
                        rt.current_animation.name(),
                        effective_anim.name(),
                        view.subtitle.as_deref().unwrap_or("")
                    );
                }
                rt.current_animation = effective_anim;
                rt.frame = 0;
                need_redraw = true;
                if showing_gaze {
                    if let Some(id) = rt.frame_timer.take() {
                        id.remove();
                    }
                } else {
                    schedule_frame_timer(&mut rt, runtime_rc, drawing_area);
                }
            } else if showing_gaze {
                if let Some(id) = rt.frame_timer.take() {
                    id.remove();
                }
            } else if rt.frame_timer.is_none() {
                schedule_frame_timer(&mut rt, runtime_rc, drawing_area);
            }

            // Update fade targets and start fade animation timer if needed.
            let pill_target = if rt.desired_pill_visible(&view, now) {
                1.0
            } else {
                0.0
            };
            let dock_target = if rt.desired_dock_visible(now) {
                1.0
            } else {
                0.0
            };
            if (rt.pill_fade.target() - pill_target).abs() > f64::EPSILON {
                rt.pill_fade.set_target(pill_target);
            }
            if (rt.dock_fade.target() - dock_target).abs() > f64::EPSILON {
                rt.dock_fade.set_target(dock_target);
            }

            if rt.pill_fade.is_animating() || rt.dock_fade.is_animating() {
                if rt.fade_timer.is_none() {
                    rt.last_fade_tick = now;
                    schedule_fade_timer(&mut rt, runtime_rc, window, drawing_area);
                }
            } else if let Some(id) = rt.fade_timer.take() {
                id.remove();
            }

            // Schedule click reaction expiration timer.
            if let Some(old_timer) = rt.reaction_timer.take() {
                old_timer.remove();
            }
            if let Some((_, until)) = rt.click_reaction {
                let delay = until.saturating_duration_since(now);
                let rt_weak = Rc::downgrade(runtime_rc);
                let win_timer = window.clone();
                let area_timer = drawing_area.clone();

                let id = glib::timeout_add_local_once(delay, move || {
                    let Some(runtime) = rt_weak.upgrade() else {
                        return;
                    };
                    {
                        let mut guard = runtime.borrow_mut();
                        guard.reaction_timer = None;
                        guard.click_reaction = None;
                    }
                    sync_runtime(&runtime, &win_timer, &area_timer);
                });
                rt.reaction_timer = Some(id);
            }

            // Schedule overlay auto-hide timer (earliest of status hide or dock hide).
            if let Some(old_timer) = rt.overlay_hide_timer.take() {
                old_timer.remove();
            }
            let next_hide = [rt.status_idle_hide_at, rt.dock_hide_at]
                .into_iter()
                .flatten()
                .filter(|&t| t > now)
                .min();
            if let Some(hide_at) = next_hide {
                let delay = hide_at.saturating_duration_since(now);
                let rt_weak = Rc::downgrade(runtime_rc);
                let win_timer = window.clone();
                let area_timer = drawing_area.clone();

                let id = glib::timeout_add_local_once(delay, move || {
                    let Some(runtime) = rt_weak.upgrade() else {
                        return;
                    };
                    runtime.borrow_mut().overlay_hide_timer = None;
                    sync_runtime(&runtime, &win_timer, &area_timer);
                });
                rt.overlay_hide_timer = Some(id);
            }
        }

        // Schedule state machine deadline timer even if hidden so stale timers remain accurate.
        if let Some(old_timer) = rt.state_timer.take() {
            old_timer.remove();
        }
        if let Some(deadline) = rt.state_machine.next_deadline() {
            let delay = deadline.saturating_duration_since(now);
            let rt_weak = Rc::downgrade(runtime_rc);
            let win_timer = window.clone();
            let area_timer = drawing_area.clone();

            let id = glib::timeout_add_local_once(delay, move || {
                let Some(runtime) = rt_weak.upgrade() else {
                    return;
                };
                {
                    let mut guard = runtime.borrow_mut();
                    guard.state_timer = None;
                    guard.state_machine.tick(Instant::now());
                }
                sync_runtime(&runtime, &win_timer, &area_timer);
            });
            rt.state_timer = Some(id);
        }
    }

    if !is_hidden {
        apply_input_shape_if_needed(runtime_rc, window);
        if need_redraw {
            drawing_area.queue_draw();
        }
    }
}

fn schedule_fade_timer(
    rt: &mut CompanionRuntime,
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();
    let area_timer = drawing_area.clone();

    let id = glib::timeout_add_local(Duration::from_millis(FADE_TICK_MS), move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let now = Instant::now();
        let (changed, keep_running) = {
            let mut guard = runtime.borrow_mut();
            if guard.hidden {
                guard.fade_timer = None;
                return glib::ControlFlow::Break;
            }
            let dt_ms = now
                .saturating_duration_since(guard.last_fade_tick)
                .as_secs_f64()
                * 1000.0;
            guard.last_fade_tick = now;

            let c1 = guard.pill_fade.step(dt_ms);
            let c2 = guard.dock_fade.step(dt_ms);
            let animating = guard.pill_fade.is_animating() || guard.dock_fade.is_animating();
            if !animating {
                guard.fade_timer = None;
            }
            (c1 || c2, animating)
        };

        apply_input_shape_if_needed(&runtime, &win_timer);
        if changed {
            area_timer.queue_draw();
        }

        if keep_running {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });

    rt.fade_timer = Some(id);
}

fn schedule_gaze_timer(
    rt: &mut CompanionRuntime,
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    if let Some(id) = rt.gaze_timer.take() {
        id.remove();
    }

    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();
    let area_timer = drawing_area.clone();

    let id = glib::timeout_add_local(Duration::from_millis(GAZE_POLL_MS), move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let Some(pointer) = x11::pointer_root_position() else {
            return glib::ControlFlow::Continue;
        };
        let now = Instant::now();
        let (changed, stop_timer) = {
            let mut guard = runtime.borrow_mut();
            let view = guard.last_view.clone();
            if !guard.is_gaze_eligible(&view, now) {
                guard.gaze_timer = None;
                let had_gaze = guard.active_gaze.take().is_some();
                guard.gaze_tracker.reset();
                (had_gaze, true)
            } else {
                let anchor_local = guard.layout.gaze_anchor_local();
                let anchor = (
                    guard.win_x as f64 + anchor_local.0,
                    guard.win_y as f64 + anchor_local.1,
                );
                let next_gaze = guard.gaze_tracker.update(pointer, anchor, now);
                if next_gaze != guard.active_gaze {
                    guard.active_gaze = next_gaze;
                    (true, false)
                } else {
                    (false, false)
                }
            }
        };

        if changed {
            sync_runtime(&runtime, &win_timer, &area_timer);
        }
        if stop_timer {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });

    rt.gaze_timer = Some(id);
}

fn schedule_wander_timer(
    rt: &mut CompanionRuntime,
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    now: Instant,
) {
    if let Some(id) = rt.wander_timer.take() {
        id.remove();
    }

    let delay = rt.wander.next_wake_delay(now);
    rt.last_wander_tick = now;
    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();
    let area_timer = drawing_area.clone();

    let id = glib::timeout_add_local_once(delay, move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return;
        };
        let now = Instant::now();
        let (move_to, needs_sync) = {
            let mut guard = runtime.borrow_mut();
            guard.wander_timer = None;
            let view = guard.last_view.clone();
            if !guard.is_wander_eligible(&view, now) {
                let changed = guard.wander.pause_and_reset(now);
                (None, changed)
            } else {
                let center_x = guard.win_x + guard.layout.win_w / 2;
                let center_y = guard.win_y + guard.layout.win_h / 2;
                let (min_x, max_x) = match x11::monitor_workarea_at(center_x, center_y) {
                    Some(area) => {
                        x11::horizontal_wander_bounds(area, guard.layout.win_w, WANDER_MARGIN_PX)
                    }
                    None => (guard.win_x, guard.win_x),
                };
                let dt = now.saturating_duration_since(guard.last_wander_tick);
                guard.last_wander_tick = now;
                let win_x = guard.win_x;
                let win_y = guard.win_y;
                let step = guard.wander.tick(now, win_x, min_x, max_x, dt);
                if let Some(nx) = step.next_x {
                    guard.last_programmatic_move = Some((nx, win_y));
                    guard.win_x = nx;
                    (Some((nx, win_y)), true)
                } else {
                    (None, true)
                }
            }
        };

        if let Some((nx, ny)) = move_to {
            win_timer.move_(nx, ny);
        }
        if needs_sync {
            sync_runtime(&runtime, &win_timer, &area_timer);
        }
    });

    rt.wander_timer = Some(id);
}

fn apply_input_shape_if_needed(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
) {
    let region_opt = {
        let mut rt = runtime_rc.borrow_mut();
        let pill_active = rt.pill_interactive();
        let dock_active = rt.dock_interactive();
        let key = (rt.shape_epoch, rt.current_animation, pill_active, dock_active);
        if rt.applied_input_shape == Some(key) {
            None
        } else {
            rt.applied_input_shape = Some(key);
            Some(build_input_region(
                &rt.sheet,
                rt.current_animation,
                &rt.layout,
                pill_active,
                dock_active,
            ))
        }
    };

    if let Some(region) = region_opt {
        window.input_shape_combine_region(Some(&region));
    }
}

fn is_debug_enabled() -> bool {
    env::var("AGY_PETS_DEBUG")
        .map(|val| matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn apply_rgba_visual(window: &gtk::Window) {
    if let Some(screen) = WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn position_bottom_right(window: &gtk::Window, win_w: i32, win_h: i32) -> (i32, i32) {
    if let Some(area) = x11::primary_workarea() {
        let raw_x = area.x + area.width - win_w - DEFAULT_MARGIN_PX;
        let raw_y = area.y + area.height - win_h - DEFAULT_MARGIN_PX;
        let (x, y) = x11::clamp_window_to_workarea(raw_x, raw_y, win_w, win_h, area, EDGE_MARGIN_PX);
        window.move_(x, y);
        return (x, y);
    }
    (0, 0)
}

fn union_clamped_rect(region: &Region, rect: RectF, win_w: i32, win_h: i32) {
    let raw = rect.to_rectangle_int();
    let x = raw.x().clamp(0, win_w);
    let y = raw.y().clamp(0, win_h);
    let x1 = (raw.x() + raw.width()).clamp(0, win_w);
    let y1 = (raw.y() + raw.height()).clamp(0, win_h);
    let w = (x1 - x).max(0);
    let h = (y1 - y).max(0);
    if w > 0 && h > 0 {
        let _ = region.union_rectangle(&RectangleInt::new(x, y, w, h));
    }
}

fn build_input_region(
    sheet: &SpriteSheet,
    state: AnimationState,
    layout: &UiLayout,
    pill_interactive: bool,
    dock_interactive: bool,
) -> Region {
    let region = Region::create();
    for rect in sheet.hit_rects(state) {
        let x0 = (layout.sprite.x + (rect.x as f64) * layout.scale).floor() as i32 - 1;
        let y0 = (layout.sprite.y + (rect.y as f64) * layout.scale).floor() as i32 - 1;
        let x1 = (layout.sprite.x + ((rect.x + rect.width) as f64) * layout.scale).ceil() as i32 + 1;
        let y1 = (layout.sprite.y + ((rect.y + rect.height) as f64) * layout.scale).ceil() as i32 + 1;

        let x = x0.clamp(0, layout.win_w);
        let y = y0.clamp(0, layout.win_h);
        let w = (x1.clamp(0, layout.win_w) - x).max(0);
        let h = (y1.clamp(0, layout.win_h) - y).max(0);

        if w > 0 && h > 0 {
            let _ = region.union_rectangle(&RectangleInt::new(x, y, w, h));
        }
    }

    if pill_interactive {
        union_clamped_rect(&region, layout.pill, layout.win_w, layout.win_h);
    }

    if dock_interactive {
        union_clamped_rect(&region, layout.dock, layout.win_w, layout.win_h);
        union_clamped_rect(&region, layout.dock_bridge, layout.win_w, layout.win_h);
    }

    region
}
