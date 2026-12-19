use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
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
use crate::state::{
    default_state_subtitle, ActivityKind, HookEventKind, PetViewState, StateMachine,
    MAX_ACTIVITY_ENTRIES,
};
use crate::ui::activity::{ActivityAction, ActivityPopover, ActivitySnapshot};
use crate::ui::canvas::{
    self, DockButton, FadeValue, HitTarget, RectF, RenderModel, SpriteRenderFrame, UiLayout,
};
use crate::ui::gaze::{GazeDirection, GazeTracker};
use crate::ui::menu::{self, MenuAction, MenuSnapshot, PetMenuItem, QuickPopover};
use crate::ui::quick_chat::{
    fetch_conversation_title, DispatchBackend, PromptContext, PromptDispatcher, QuickChatAction,
    QuickChatPopover, QuickChatSnapshot,
};
use crate::ui::wander::IdleWander;

const DRAG_THRESHOLD_PX: f64 = 4.0;
const CLICK_MAX_DURATION: Duration = Duration::from_millis(400);
const DRAG_DIR_THRESHOLD_PX: f64 = 1.2;
const DRAG_STILL_TIMEOUT: Duration = Duration::from_millis(200);
const DEFAULT_MARGIN_PX: i32 = 48;
const EDGE_MARGIN_PX: i32 = 8;
const SNAP_THRESHOLD_PX: i32 = 16;
const WANDER_MARGIN_PX: i32 = 16;

const STATUS_IDLE_HIDE_DELAY: Duration = Duration::from_secs(8);
const DOCK_HIDE_DELAY: Duration = Duration::from_millis(1500);
const TRANSIENT_STATUS_DURATION: Duration = Duration::from_millis(3500);
const QUICK_CHAT_AUTO_CLOSE_DELAY: Duration = Duration::from_millis(700);
const CLICK_WAVE_DURATION: Duration = Duration::from_millis(1600);
const SWITCH_GREET_DURATION: Duration = Duration::from_millis(1200);
const POSITION_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const POPOVER_REOPEN_GUARD: Duration = Duration::from_millis(250);
const GAZE_ACTIVE_POLL_MS: u64 = 33;
const GAZE_IDLE_POLL_MS: u64 = 100;
const FADE_TICK_MS: u64 = 25;
const TITLE_RETRY_DELAYS_MS: &[u64] = &[1200, 2000, 3500, 5000, 8000];
const TITLE_FETCH_MIN_GAP: Duration = Duration::from_millis(500);
const TITLE_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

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
    start_win: (i32, i32),
    pressed_at: Instant,
    target: Option<HitTarget>,
}

fn is_immediate_click(gesture: PressGesture, release_root: (f64, f64), now: Instant) -> bool {
    let dist = (release_root.0 - gesture.start_root.0)
        .hypot(release_root.1 - gesture.start_root.1);
    dist < DRAG_THRESHOLD_PX
        && now.saturating_duration_since(gesture.pressed_at) <= CLICK_MAX_DURATION
}

#[derive(Copy, Clone, Debug)]
struct DragState {
    start_root: (f64, f64),
    start_win: (i32, i32),
    last_root: (f64, f64),
    last_move_at: Instant,
    smoothed_dx: f64,
    last_facing: AnimationState,
}

impl DragState {
    fn new(
        start_root: (f64, f64),
        start_win: (i32, i32),
        cur_root: (f64, f64),
        now: Instant,
    ) -> Self {
        let initial_dx = cur_root.0 - start_root.0;
        let smoothed_dx = initial_dx * 0.45;
        let last_facing = if smoothed_dx < -DRAG_DIR_THRESHOLD_PX {
            AnimationState::RunningLeft
        } else {
            AnimationState::RunningRight
        };
        Self {
            start_root,
            start_win,
            last_root: cur_root,
            last_move_at: now,
            smoothed_dx,
            last_facing,
        }
    }

    fn update_motion(&mut self, cur_root: (f64, f64), now: Instant) {
        let dx = cur_root.0 - self.last_root.0;
        self.last_root = cur_root;
        self.last_move_at = now;
        self.smoothed_dx = self.smoothed_dx * 0.55 + dx * 0.45;
        if self.smoothed_dx > DRAG_DIR_THRESHOLD_PX {
            self.last_facing = AnimationState::RunningRight;
        } else if self.smoothed_dx < -DRAG_DIR_THRESHOLD_PX {
            self.last_facing = AnimationState::RunningLeft;
        }
    }

    fn window_pos_for(&self, cur_root: (f64, f64)) -> (i32, i32) {
        (
            self.start_win.0 + (cur_root.0 - self.start_root.0).round() as i32,
            self.start_win.1 + (cur_root.1 - self.start_root.1).round() as i32,
        )
    }

    fn active_animation(&self, now: Instant) -> Option<AnimationState> {
        if now.saturating_duration_since(self.last_move_at) < DRAG_STILL_TIMEOUT {
            Some(self.last_facing)
        } else {
            None
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PopoverKind {
    QuickChat,
    Activity,
    Menu,
}

#[derive(Clone)]
enum ActivePopover {
    QuickChat(QuickChatPopover),
    Activity(ActivityPopover),
    Menu(QuickPopover),
}

impl ActivePopover {
    fn kind(&self) -> PopoverKind {
        match self {
            Self::QuickChat(_) => PopoverKind::QuickChat,
            Self::Activity(_) => PopoverKind::Activity,
            Self::Menu(_) => PopoverKind::Menu,
        }
    }

    fn dock_button(&self) -> Option<DockButton> {
        match self {
            Self::QuickChat(_) => Some(DockButton::QuickPrompt),
            Self::Activity(_) => None,
            Self::Menu(_) => Some(DockButton::Menu),
        }
    }

    fn reposition(&self, anchor: (i32, i32, i32, i32)) {
        match self {
            Self::QuickChat(pop) => pop.reposition(anchor),
            Self::Activity(pop) => pop.reposition(anchor),
            Self::Menu(pop) => pop.reposition(anchor),
        }
    }

    fn close(&self) {
        match self {
            Self::QuickChat(pop) => pop.close(),
            Self::Activity(pop) => pop.close(),
            Self::Menu(pop) => pop.close(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitleSource {
    ConversationService,
    AntigravityWindow,
}

#[derive(Default)]
struct TitleFetchState {
    in_flight: bool,
    attempts_without_title: u8,
    last_attempt_at: Option<Instant>,
    last_resolved_at: Option<Instant>,
    last_source: Option<TitleSource>,
    retry_timer: Option<glib::SourceId>,
}

struct CompanionRuntime {
    active_pet_id: String,
    active_pet_sheet_path: PathBuf,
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
    transient_status: Option<(String, String, Instant)>,

    click_reaction: Option<(AnimationState, Instant)>,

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
    sprite_hovered: bool,
    hovered_dock: Option<DockButton>,
    pressed_dock: Option<DockButton>,
    is_dragging: bool,
    drag_state: Option<DragState>,
    drag_idle_timer: Option<glib::SourceId>,

    win_x: i32,
    win_y: i32,
    shape_epoch: u64,
    applied_input_shape: Option<(u64, bool, bool)>,

    context_menu: Option<gtk::Menu>,
    active_popover: Option<ActivePopover>,
    last_popover_closed: Option<(PopoverKind, Instant)>,
    popover_auto_close_timer: Option<glib::SourceId>,
    prompt_dispatcher: Arc<PromptDispatcher>,
    ls_address: Option<String>,
    csrf_token: Option<String>,
    project_id: Option<String>,
    title_fetches: HashMap<String, TitleFetchState>,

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
    gaze_timer_fast: bool,
    wander_timer: Option<glib::SourceId>,

    debug: bool,
}

impl CompanionRuntime {
    fn active_drag_animation(&self, now: Instant) -> Option<AnimationState> {
        if self.is_dragging {
            self.drag_state.as_ref().and_then(|d| d.active_animation(now))
        } else {
            None
        }
    }

    fn is_hover_jump_eligible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.hidden
            && view.is_idle
            && self.sprite_hovered
            && !self.is_dragging
            && self.click_reaction.is_none_or(|(_, until)| now >= until)
            && self.context_menu.is_none()
            && self.active_popover.is_none()
    }

    fn effective_animation(&self, view: &PetViewState, now: Instant) -> AnimationState {
        if let Some(drag_anim) = self.active_drag_animation(now) {
            return drag_anim;
        }
        if !view.is_idle {
            return view.animation;
        }
        if let Some((anim, until)) = self.click_reaction {
            if now < until {
                return anim;
            }
        }
        if self.is_hover_jump_eligible(view, now) {
            return AnimationState::Jumping;
        }
        if self.idle_wander_enabled {
            if let Some(walk_anim) = self.wander.animation() {
                return walk_anim;
            }
        }
        view.animation
    }

    fn needs_fast_gaze_timer(&self) -> bool {
        self.gaze_tracker.is_slewing()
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
            && !self.sprite_hovered
            && self.click_reaction.is_none_or(|(_, until)| now >= until)
            && !self.wander.is_walking()
            && !self.is_dragging
            && self.context_menu.is_none()
            && self.active_popover.is_none()
    }

    fn is_wander_eligible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.hidden
            && self.idle_wander_enabled
            && view.is_idle
            && self.click_reaction.is_none_or(|(_, until)| now >= until)
            && !self.pointer_inside
            && !self.is_dragging
            && self.context_menu.is_none()
            && self.active_popover.is_none()
    }

    fn desired_pill_visible(&self, view: &PetViewState, now: Instant) -> bool {
        !self.auto_hide_status_when_idle
            || self.status_pinned_override
            || !view.is_idle
            || self.pill_hovered
            || self.status_idle_hide_at.is_some_and(|t| now < t)
            || self
                .transient_status
                .as_ref()
                .is_some_and(|(_, _, until)| now < *until)
    }

    fn desired_dock_visible(&self, now: Instant) -> bool {
        !self.auto_hide_dock
            || self.pointer_inside
            || self.pressed_dock.is_some()
            || self.context_menu.is_some()
            || self.active_popover.is_some()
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
    window.set_size_request(layout.win_w, layout.win_h);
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
        active_pet_sheet_path: pet.spritesheet_path.clone(),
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
        transient_status: None,
        click_reaction: None,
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
        sprite_hovered: false,
        hovered_dock: None,
        pressed_dock: None,
        is_dragging: false,
        drag_state: None,
        drag_idle_timer: None,
        win_x: init_x,
        win_y: init_y,
        shape_epoch: 0,
        applied_input_shape: None,
        context_menu: None,
        active_popover: None,
        last_popover_closed: None,
        popover_auto_close_timer: None,
        prompt_dispatcher: Arc::new(PromptDispatcher::default_chain()),
        ls_address: env_non_empty("ANTIGRAVITY_LS_ADDRESS"),
        csrf_token: env_non_empty("ANTIGRAVITY_CSRF_TOKEN"),
        project_id: env_non_empty("ANTIGRAVITY_PROJECT_ID"),
        title_fetches: HashMap::new(),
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
        gaze_timer_fast: false,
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
            let (title, subtitle) =
                match rt.transient_status.as_ref().filter(|(_, _, until)| now < *until) {
                    Some((t, s, _)) => (t.as_str(), s.as_str()),
                    None => (
                        resolve_pill_title(view, rt.pet_display_name.as_str()),
                        view.subtitle
                            .as_deref()
                            .unwrap_or_else(|| default_state_subtitle(view.animation)),
                    ),
                };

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
                    active_dock: rt.active_popover.as_ref().and_then(ActivePopover::dock_button),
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
                    clear_drag_state(&mut rt);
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
                    clear_drag_state(&mut rt);
                }
                if rt.is_dragging {
                    return glib::Propagation::Proceed;
                }
                rt.pointer_inside = false;
                rt.pill_hovered = false;
                rt.sprite_hovered = false;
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
                close_active_popover(&runtime_press, &win_press, &area_press);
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
            let start_win = win_press.position();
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
                start_win,
                pressed_at: Instant::now(),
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
            let cur_root = event.root();
            let now = Instant::now();

            // Active client-side drag: move window smoothly and update walking animation.
            let is_active_drag = runtime_motion.borrow().is_dragging;
            if is_active_drag {
                if !event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                    finish_drag(&runtime_motion, &win_motion, &area_motion);
                    return glib::Propagation::Stop;
                }
                let (move_pos, anim_changed) = {
                    let mut rt = runtime_motion.borrow_mut();
                    let prev_anim = rt.active_drag_animation(now);
                    if let Some(drag) = rt.drag_state.as_mut() {
                        drag.update_motion(cur_root, now);
                        let (nx, ny) = drag.window_pos_for(cur_root);
                        rt.last_programmatic_move = Some((nx, ny));
                        rt.win_x = nx;
                        rt.win_y = ny;
                        rt.user_drag_moved = true;
                        rt.pending_position_save = true;
                        let next_anim = rt.active_drag_animation(now);
                        (Some((nx, ny)), prev_anim != next_anim)
                    } else {
                        (None, false)
                    }
                };
                if let Some((nx, ny)) = move_pos {
                    win_motion.move_(nx, ny);
                }
                schedule_drag_idle_timer(&runtime_motion, &win_motion, &area_motion);
                if anim_changed {
                    sync_runtime(&runtime_motion, &win_motion, &area_motion);
                }
                return glib::Propagation::Stop;
            }

            let mut need_sync = false;
            let mut need_draw = false;
            let mut begin_drag_move: Option<(i32, i32)> = None;

            if let Some(gesture) = gesture_motion.get() {
                if !event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                    gesture_motion.set(None);
                    let mut rt = runtime_motion.borrow_mut();
                    if rt.pressed_dock.take().is_some() {
                        need_draw = true;
                    }
                } else {
                    let dist =
                        (cur_root.0 - gesture.start_root.0).hypot(cur_root.1 - gesture.start_root.1);
                    if dist >= DRAG_THRESHOLD_PX
                        && !matches!(gesture.target, Some(HitTarget::Dock(_)))
                    {
                        gesture_motion.set(None);
                        close_active_popover(&runtime_motion, &win_motion, &area_motion);
                        let drag = DragState::new(gesture.start_root, gesture.start_win, cur_root, now);
                        let (nx, ny) = drag.window_pos_for(cur_root);
                        {
                            let mut rt = runtime_motion.borrow_mut();
                            rt.is_dragging = true;
                            rt.drag_state = Some(drag);
                            rt.pressed_dock = None;
                            rt.active_gaze = None;
                            rt.gaze_tracker.reset();
                            rt.wander.pause_and_reset(now);
                            rt.last_programmatic_move = Some((nx, ny));
                            rt.win_x = nx;
                            rt.win_y = ny;
                            rt.user_drag_moved = true;
                            rt.pending_position_save = true;
                        }
                        begin_drag_move = Some((nx, ny));
                    }
                }
            }

            if let Some((nx, ny)) = begin_drag_move {
                win_motion.move_(nx, ny);
                schedule_drag_idle_timer(&runtime_motion, &win_motion, &area_motion);
                sync_runtime(&runtime_motion, &win_motion, &area_motion);
                return glib::Propagation::Stop;
            }

            {
                let mut rt = runtime_motion.borrow_mut();
                let was_inside = rt.pointer_inside;
                let had_dock_hide = rt.dock_hide_at.is_some();
                rt.pointer_inside = true;
                rt.dock_hide_at = None;
                let (hover_changed, sprite_changed) = update_hover_state(&mut rt, lx, ly);

                // Update gaze immediately on pointer motion for zero-latency responsiveness.
                let view = rt.last_view.clone();
                if rt.is_gaze_eligible(&view, now) {
                    let anchor_local = rt.layout.gaze_anchor_local();
                    let anchor = (
                        rt.win_x as f64 + anchor_local.0,
                        rt.win_y as f64 + anchor_local.1,
                    );
                    let pointer = (cur_root.0.round() as i32, cur_root.1.round() as i32);
                    let next_gaze = rt.gaze_tracker.update(pointer, anchor, now);
                    if next_gaze != rt.active_gaze {
                        rt.active_gaze = next_gaze;
                        need_sync = true;
                        need_draw = true;
                    }
                }

                if !was_inside || had_dock_hide || sprite_changed {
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

            if runtime_release.borrow().is_dragging {
                gesture_release.set(None);
                finish_drag(&runtime_release, &win_release, &area_release);
                return glib::Propagation::Stop;
            }

            let Some(gesture) = gesture_release.take() else {
                return glib::Propagation::Proceed;
            };

            let (lx, ly) = event.position();
            let now = Instant::now();
            let mut should_focus_agy = false;
            let mut should_trigger_voice = false;
            let mut toggle_popover_kind: Option<PopoverKind> = None;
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
                            if is_immediate_click(gesture, event.root(), now) {
                                should_focus_agy = true;
                                trigger_click_reaction(&mut rt, now);
                                should_sync = true;
                            }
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
                            toggle_popover_kind = Some(PopoverKind::QuickChat);
                        }
                        Some(HitTarget::Dock(DockButton::VoiceRecord)) => {
                            should_trigger_voice = true;
                        }
                        Some(HitTarget::Dock(DockButton::Menu)) => {
                            toggle_popover_kind = Some(PopoverKind::Menu);
                        }
                        None => {}
                    }
                }
            }

            if let Some(kind) = toggle_popover_kind {
                toggle_popover(&runtime_release, &win_release, &area_release, kind);
            }
            if should_trigger_voice {
                trigger_antigravity_voice(&runtime_release, &win_release, &area_release);
            }
            if should_focus_agy {
                let preferred_workspace = runtime_release
                    .borrow()
                    .state_machine
                    .active_workspace_name();
                let _ = x11::focus_antigravity_window_for(preferred_workspace.as_deref());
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
        let runtime_grab = Rc::clone(&runtime);
        let gesture_grab = Rc::clone(&press_gesture);
        let win_grab = window.clone();
        let area_grab = drawing_area.clone();
        drawing_area.connect_grab_broken_event(move |_, _| {
            gesture_grab.set(None);
            if runtime_grab.borrow().is_dragging {
                finish_drag(&runtime_grab, &win_grab, &area_grab);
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
                let conv_id = ev.conversation_id.trim().to_string();
                let event_kind = ev.kind;
                let had_hook_title = ev
                    .conversation_title
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty());
                let (was_hidden, refresh_activity) = {
                    let mut rt = runtime_ipc.borrow_mut();
                    let hidden = rt.hidden;
                    if hidden {
                        rt.hidden = false;
                        rt.shape_epoch = rt.shape_epoch.wrapping_add(1);
                    }
                    rt.transient_status = None;
                    rt.click_reaction = None;
                    rt.wander.pause_and_reset(now);
                    rt.gaze_tracker.reset();
                    rt.active_gaze = None;
                    if let Some(addr) = ev.ls_address.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        rt.ls_address = Some(addr.to_string());
                    }
                    if let Some(token) = ev.csrf_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        rt.csrf_token = Some(token.to_string());
                    }
                    if let Some(proj) = ev.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        rt.project_id = Some(proj.to_string());
                    }
                    rt.state_machine.apply_event(*ev, now);
                    let refresh_activity =
                        matches!(rt.active_popover, Some(ActivePopover::Activity(_)));
                    (hidden, refresh_activity)
                };
                if was_hidden {
                    win_ipc.show_all();
                }
                sync_runtime(&runtime_ipc, &win_ipc, &area_ipc);
                if refresh_activity {
                    schedule_activity_refresh(&runtime_ipc, &win_ipc, &area_ipc);
                }
                maybe_fetch_conversation_title(
                    &runtime_ipc,
                    &win_ipc,
                    &area_ipc,
                    &conv_id,
                    event_kind,
                    had_hook_title,
                    false,
                );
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

fn build_activity_snapshot(rt: &CompanionRuntime, now: Instant) -> ActivitySnapshot {
    ActivitySnapshot {
        sessions: rt.state_machine.sessions_snapshot(),
        entries: rt.state_machine.recent_activity(MAX_ACTIVITY_ENTRIES),
        now,
    }
}

fn build_prompt_context(rt: &CompanionRuntime) -> PromptContext {
    PromptContext {
        workspace_dir: rt.state_machine.active_workspace_path(),
        workspace_name: rt.state_machine.active_workspace_name(),
        conversation_id: rt.last_view.focused_session_id.clone(),
        project_id: rt
            .state_machine
            .active_project_id()
            .or_else(|| rt.project_id.clone()),
        ls_address: rt.ls_address.clone(),
        csrf_token: rt.csrf_token.clone(),
        model: rt.config.quick_prompt_model.clone(),
        agy_cli_path: rt.config.resolved_agy_cli_path(),
        bridge_socket: rt.config.resolved_prompt_bridge_socket(),
        focus_chat_shortcut: rt.config.resolved_focus_chat_shortcut(),
        submit_chat_shortcut: Some(rt.config.resolved_submit_chat_shortcut()),
        clipboard_prepared: false,
        clipboard_paste_probe: None,
    }
}

fn resolve_pill_title<'a>(view: &'a PetViewState, pet_display_name: &'a str) -> &'a str {
    if let Some(title) = view.task_title.as_deref() {
        return title;
    }
    let is_ready_in_project = view
        .subtitle
        .as_deref()
        .is_some_and(|s| s.starts_with("Ready in "));
    if !view.is_idle && !is_ready_in_project {
        if let Some(project) = view.project_name.as_deref() {
            return project;
        }
    }
    pet_display_name
}

fn maybe_fetch_conversation_title(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    conversation_id: &str,
    event_kind: HookEventKind,
    had_hook_title: bool,
    is_retry: bool,
) {
    let conv_id = conversation_id.trim();
    if conv_id.is_empty() || conv_id == "default" {
        return;
    }

    let now = Instant::now();
    let (ls_creds, preferred_workspace) = {
        let mut rt = runtime_rc.borrow_mut();
        if had_hook_title {
            let entry = rt.title_fetches.entry(conv_id.to_string()).or_default();
            if let Some(timer) = entry.retry_timer.take() {
                timer.remove();
            }
            entry.attempts_without_title = 0;
            entry.last_resolved_at = Some(now);
            entry.last_source = Some(TitleSource::ConversationService);
            return;
        }

        let ls_creds = rt.ls_address.clone().zip(rt.csrf_token.clone());
        let preferred_workspace = rt.state_machine.session_project_name(conv_id);
        let has_title = rt.state_machine.session_has_title(conv_id);
        let entry = rt.title_fetches.entry(conv_id.to_string()).or_default();
        if entry.in_flight {
            return;
        }

        if has_title {
            let should_refresh = !is_retry
                && event_kind == HookEventKind::PreInvocation
                && entry
                    .last_resolved_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= TITLE_REFRESH_INTERVAL);
            if !should_refresh {
                return;
            }
        } else {
            if !is_retry
                && entry
                    .last_attempt_at
                    .is_some_and(|t| now.saturating_duration_since(t) < TITLE_FETCH_MIN_GAP)
            {
                return;
            }
            if !is_retry && event_kind == HookEventKind::PreInvocation {
                entry.attempts_without_title = 0;
            }
        }

        if let Some(timer) = entry.retry_timer.take() {
            timer.remove();
        }
        entry.in_flight = true;
        entry.last_attempt_at = Some(now);
        (ls_creds, preferred_workspace)
    };

    let rt_weak = Rc::downgrade(runtime_rc);
    let win_done = window.clone();
    let area_done = drawing_area.clone();
    let conv_bg = conv_id.to_string();
    let conv_done = conv_id.to_string();

    run_in_background(
        move || {
            let mut api_err: Option<String> = None;
            if let Some((addr, token)) = ls_creds {
                match fetch_conversation_title(&addr, &token, &conv_bg) {
                    Ok(Some(title)) => {
                        return Ok(Some((title, TitleSource::ConversationService)));
                    }
                    Ok(None) => {
                        // ConversationService is live and authoritative; retry until title exists.
                        return Ok(None);
                    }
                    Err(err) => {
                        api_err = Some(err);
                    }
                }
            }

            if let Some(title) =
                x11::antigravity_conversation_title(preferred_workspace.as_deref())
            {
                return Ok(Some((title, TitleSource::AntigravityWindow)));
            }

            match api_err {
                Some(err) => Err(err),
                None => Ok(None),
            }
        },
        move |result| {
            let Some(runtime) = rt_weak.upgrade() else {
                return;
            };
            let done_now = Instant::now();
            let mut should_sync = false;
            let mut refresh_activity = false;
            let mut retry_delay: Option<Duration> = None;

            {
                let mut rt = runtime.borrow_mut();
                let debug = rt.debug;
                match result {
                    Ok(Some((title, source))) => {
                        let has_title = rt.state_machine.session_has_title(&conv_done);
                        let owned_by_other = source == TitleSource::AntigravityWindow
                            && rt
                                .state_machine
                                .is_title_owned_by_other_session(&conv_done, &title);
                        let skip_background = source == TitleSource::AntigravityWindow
                            && rt.state_machine.active_session_count() > 1
                            && rt.state_machine.focused_session_id() != Some(conv_done.as_str());
                        let blocked_by_authoritative = source == TitleSource::AntigravityWindow
                            && has_title
                            && rt
                                .title_fetches
                                .get(&conv_done)
                                .is_some_and(|s| s.last_source == Some(TitleSource::ConversationService));

                        if owned_by_other {
                            let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                            entry.in_flight = false;
                            if !has_title {
                                let idx = entry.attempts_without_title as usize;
                                if idx < TITLE_RETRY_DELAYS_MS.len() {
                                    entry.attempts_without_title =
                                        entry.attempts_without_title.saturating_add(1);
                                    retry_delay =
                                        Some(Duration::from_millis(TITLE_RETRY_DELAYS_MS[idx]));
                                }
                            }
                        } else if skip_background || blocked_by_authoritative {
                            let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                            entry.in_flight = false;
                        } else {
                            let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                            entry.in_flight = false;
                            entry.attempts_without_title = 0;
                            entry.last_resolved_at = Some(done_now);
                            entry.last_source = Some(source);
                            if let Some(timer) = entry.retry_timer.take() {
                                timer.remove();
                            }
                            if rt.state_machine.set_conversation_title(&conv_done, &title) {
                                should_sync = true;
                                refresh_activity =
                                    matches!(rt.active_popover, Some(ActivePopover::Activity(_)));
                                if debug {
                                    eprintln!(
                                        "[agy-pets] resolved title for {conv_done} ({source:?}): {title}"
                                    );
                                }
                            }
                        }
                    }
                    Ok(None) => {
                        let has_title = rt.state_machine.session_has_title(&conv_done);
                        let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                        entry.in_flight = false;
                        if !has_title {
                            let idx = entry.attempts_without_title as usize;
                            if idx < TITLE_RETRY_DELAYS_MS.len() {
                                entry.attempts_without_title =
                                    entry.attempts_without_title.saturating_add(1);
                                retry_delay =
                                    Some(Duration::from_millis(TITLE_RETRY_DELAYS_MS[idx]));
                            }
                        }
                    }
                    Err(err) => {
                        let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                        entry.in_flight = false;
                        if debug {
                            eprintln!(
                                "[agy-pets] title fetch failed for {conv_done}: {err}"
                            );
                        }
                    }
                }
            }

            if should_sync {
                sync_runtime(&runtime, &win_done, &area_done);
                if refresh_activity {
                    schedule_activity_refresh(&runtime, &win_done, &area_done);
                }
            }

            if let Some(delay) = retry_delay {
                let mut rt = runtime.borrow_mut();
                let entry = rt.title_fetches.entry(conv_done.clone()).or_default();
                if let Some(old) = entry.retry_timer.take() {
                    old.remove();
                }
                let rt_retry = Rc::downgrade(&runtime);
                let win_retry = win_done.clone();
                let area_retry = area_done.clone();
                let conv_retry = conv_done.clone();
                let id = glib::timeout_add_local_once(delay, move || {
                    let Some(runtime_inner) = rt_retry.upgrade() else {
                        return;
                    };
                    {
                        let mut guard = runtime_inner.borrow_mut();
                        if let Some(state) = guard.title_fetches.get_mut(&conv_retry) {
                            // Clear first so nothing ever removes an already-firing one-shot SourceId.
                            state.retry_timer = None;
                        }
                    }
                    maybe_fetch_conversation_title(
                        &runtime_inner,
                        &win_retry,
                        &area_retry,
                        &conv_retry,
                        event_kind,
                        false,
                        true,
                    );
                });
                entry.retry_timer = Some(id);
            }
        },
    );
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        raw.to_string()
    } else {
        let mut out: String = raw.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn toggle_popover(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    kind: PopoverKind,
) {
    let (open_kind, guarded) = {
        let rt = runtime_rc.borrow();
        let open_kind = rt.active_popover.as_ref().map(ActivePopover::kind);
        let guarded = open_kind.is_none()
            && rt
                .last_popover_closed
                .is_some_and(|(k, t)| k == kind && t.elapsed() < POPOVER_REOPEN_GUARD);
        (open_kind, guarded)
    };

    if open_kind == Some(kind) {
        close_active_popover(runtime_rc, window, drawing_area);
        return;
    }
    if guarded {
        return;
    }
    if open_kind.is_some() {
        close_active_popover(runtime_rc, window, drawing_area);
    }

    let rt_close = Rc::clone(runtime_rc);
    let win_close = window.clone();
    let area_close = drawing_area.clone();

    let popover = match kind {
        PopoverKind::QuickChat => {
            let (snapshot, anchor) = {
                let rt = runtime_rc.borrow();
                let ctx = build_prompt_context(&rt);
                let backend = rt.prompt_dispatcher.preferred_backend(&ctx);
                let snapshot = QuickChatSnapshot {
                    workspace_name: rt.state_machine.active_workspace_name(),
                    backend,
                };
                (snapshot, dock_anchor_rect_root(&rt))
            };
            let rt_action = Rc::clone(runtime_rc);
            let win_action = window.clone();
            let area_action = drawing_area.clone();
            ActivePopover::QuickChat(QuickChatPopover::open(
                window,
                &snapshot,
                anchor,
                move |action| handle_quick_chat_action(&rt_action, &win_action, &area_action, action),
                move || close_popover_of_kind(&rt_close, &win_close, &area_close, PopoverKind::QuickChat),
            ))
        }
        PopoverKind::Activity => {
            let now = Instant::now();
            let (snapshot, anchor) = {
                let rt = runtime_rc.borrow();
                (build_activity_snapshot(&rt, now), dock_anchor_rect_root(&rt))
            };
            let rt_action = Rc::clone(runtime_rc);
            let win_action = window.clone();
            let area_action = drawing_area.clone();
            ActivePopover::Activity(ActivityPopover::open(
                window,
                &snapshot,
                anchor,
                move |action| handle_activity_action(&rt_action, &win_action, &area_action, action),
                move || close_popover_of_kind(&rt_close, &win_close, &area_close, PopoverKind::Activity),
            ))
        }
        PopoverKind::Menu => {
            let (snapshot, anchor) = {
                let rt = runtime_rc.borrow();
                (build_menu_snapshot(&rt), dock_anchor_rect_root(&rt))
            };
            let rt_action = Rc::clone(runtime_rc);
            let win_action = window.clone();
            let area_action = drawing_area.clone();
            ActivePopover::Menu(QuickPopover::open(
                window,
                &snapshot,
                anchor,
                move |action| apply_menu_action(&rt_action, &win_action, &area_action, action),
                move || close_popover_of_kind(&rt_close, &win_close, &area_close, PopoverKind::Menu),
            ))
        }
    };

    runtime_rc.borrow_mut().active_popover = Some(popover);
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();
}

fn close_active_popover(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let popped = {
        let mut rt = runtime_rc.borrow_mut();
        if let Some(timer) = rt.popover_auto_close_timer.take() {
            timer.remove();
        }
        let popped = rt.active_popover.take();
        if let Some(ref p) = popped {
            rt.last_popover_closed = Some((p.kind(), Instant::now()));
        }
        popped
    };

    if let Some(pop) = popped {
        pop.close();
        sync_runtime(runtime_rc, window, drawing_area);
        drawing_area.queue_draw();
    }
}

fn close_popover_of_kind(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    kind: PopoverKind,
) {
    let popped = {
        let mut rt = runtime_rc.borrow_mut();
        if rt.active_popover.as_ref().is_some_and(|p| p.kind() == kind) {
            if let Some(timer) = rt.popover_auto_close_timer.take() {
                timer.remove();
            }
            let popped = rt.active_popover.take();
            rt.last_popover_closed = Some((kind, Instant::now()));
            popped
        } else {
            None
        }
    };

    if let Some(pop) = popped {
        pop.close();
        sync_runtime(runtime_rc, window, drawing_area);
        drawing_area.queue_draw();
    }
}

fn schedule_menu_refresh(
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
            let Some(ActivePopover::Menu(pop)) = rt.active_popover.as_ref() else {
                return;
            };
            (Some(pop.clone()), build_menu_snapshot(&rt), dock_anchor_rect_root(&rt))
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

fn schedule_activity_refresh(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let rt_idle = Rc::clone(runtime_rc);
    let win_idle = window.clone();
    let area_idle = drawing_area.clone();

    glib::idle_add_local_once(move || {
        let now = Instant::now();
        let (popover_opt, snapshot, anchor) = {
            let rt = rt_idle.borrow();
            let Some(ActivePopover::Activity(pop)) = rt.active_popover.as_ref() else {
                return;
            };
            (
                Some(pop.clone()),
                build_activity_snapshot(&rt, now),
                dock_anchor_rect_root(&rt),
            )
        };

        if let Some(pop) = popover_opt {
            let rt_action = Rc::clone(&rt_idle);
            let win_action = win_idle.clone();
            let area_action = area_idle.clone();
            pop.refresh(&snapshot, anchor, move |action| {
                handle_activity_action(&rt_action, &win_action, &area_action, action);
            });
        }
    });
}

fn handle_quick_chat_action(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    action: QuickChatAction,
) {
    match action {
        QuickChatAction::FocusAntigravity => {
            let preferred_workspace = runtime_rc.borrow().state_machine.active_workspace_name();
            close_active_popover(runtime_rc, window, drawing_area);
            let _ = x11::focus_antigravity_window_for(preferred_workspace.as_deref());
        }
        QuickChatAction::Submit(raw_prompt) => {
            let trimmed = raw_prompt.trim().to_string();
            if trimmed.is_empty() {
                return;
            }

            let (mut ctx, dispatcher, open_quick_chat) = {
                let rt = runtime_rc.borrow();
                let pop = match rt.active_popover.as_ref() {
                    Some(ActivePopover::QuickChat(pop)) => Some(pop.clone()),
                    _ => None,
                };
                (
                    build_prompt_context(&rt),
                    Arc::clone(&rt.prompt_dispatcher),
                    pop,
                )
            };

            let preferred = dispatcher.preferred_backend(&ctx);
            if preferred == DispatchBackend::AntigravityWindow {
                let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
                let read_count = Arc::new(AtomicUsize::new(0));
                let targets = [
                    gtk::TargetEntry::new("UTF8_STRING", gtk::TargetFlags::empty(), 0),
                    gtk::TargetEntry::new("COMPOUND_TEXT", gtk::TargetFlags::empty(), 0),
                    gtk::TargetEntry::new("TEXT", gtk::TargetFlags::empty(), 0),
                    gtk::TargetEntry::new("STRING", gtk::TargetFlags::empty(), 0),
                    gtk::TargetEntry::new(
                        "text/plain;charset=utf-8",
                        gtk::TargetFlags::empty(),
                        0,
                    ),
                    gtk::TargetEntry::new("text/plain", gtk::TargetFlags::empty(), 0),
                ];
                let prompt_for_clip = trimmed.clone();
                let read_count_cb = Arc::clone(&read_count);
                let registered = clipboard.set_with_data(&targets, move |_, sel_data, _| {
                    let _ = sel_data.set_text(&prompt_for_clip);
                    read_count_cb.fetch_add(1, Ordering::SeqCst);
                });
                if !registered {
                    clipboard.set_text(&trimmed);
                }
                if let Some(display) = gdk::Display::default() {
                    display.flush();
                }
                ctx.clipboard_paste_probe = if registered {
                    Some(x11::ClipboardPasteProbe {
                        read_count,
                        expected_owner: x11::clipboard_selection_owner(),
                    })
                } else {
                    None
                };
                ctx.clipboard_prepared = true;

                close_active_popover(runtime_rc, window, drawing_area);
                let now = Instant::now();
                runtime_rc.borrow_mut().transient_status = Some((
                    "Quick Prompt".to_string(),
                    "Sending to Antigravity...".to_string(),
                    now + TRANSIENT_STATUS_DURATION,
                ));
                sync_runtime(runtime_rc, window, drawing_area);
            } else if let Some(pop) = open_quick_chat {
                pop.set_sending(true);
            }

            let rt_weak = Rc::downgrade(runtime_rc);
            let win_done = window.clone();
            let area_done = drawing_area.clone();
            let prompt_for_log = trimmed.clone();

            run_in_background(
                move || dispatcher.dispatch(&trimmed, &ctx),
                move |result| {
                    if let Some(runtime) = rt_weak.upgrade() {
                        finish_quick_chat_submit(
                            &runtime,
                            &win_done,
                            &area_done,
                            &prompt_for_log,
                            result,
                        );
                    }
                },
            );
        }
    }
}

fn finish_quick_chat_submit(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    trimmed_prompt: &str,
    result: Result<crate::ui::quick_chat::DispatchOutcome, String>,
) {
    let now = Instant::now();
    match result {
        Ok(outcome) => {
            let (open_quick_chat, should_schedule_close) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.state_machine.record_local_activity(
                    format!("Prompt: {}", truncate_chars(trimmed_prompt, 64)),
                    ActivityKind::Prompt,
                    now,
                );
                if rt.last_view.is_idle {
                    start_reaction(
                        &mut rt,
                        AnimationState::Waving,
                        SWITCH_GREET_DURATION,
                        now,
                    );
                }
                rt.transient_status = Some((
                    "Quick Prompt".to_string(),
                    outcome.message.clone(),
                    now + TRANSIENT_STATUS_DURATION,
                ));
                let quick_chat = match rt.active_popover.as_ref() {
                    Some(ActivePopover::QuickChat(pop)) => Some(pop.clone()),
                    _ => None,
                };
                let close_later = quick_chat.is_some();
                (quick_chat, close_later)
            };

            if let Some(pop) = open_quick_chat {
                pop.set_sending(false);
                pop.show_feedback(true, &outcome.message, true);
            }
            sync_runtime(runtime_rc, window, drawing_area);

            if should_schedule_close {
                let mut rt = runtime_rc.borrow_mut();
                if let Some(old) = rt.popover_auto_close_timer.take() {
                    old.remove();
                }
                let rt_weak = Rc::downgrade(runtime_rc);
                let win_timer = window.clone();
                let area_timer = drawing_area.clone();
                let id = glib::timeout_add_local_once(QUICK_CHAT_AUTO_CLOSE_DELAY, move || {
                    let Some(runtime) = rt_weak.upgrade() else {
                        return;
                    };
                    runtime.borrow_mut().popover_auto_close_timer = None;
                    close_popover_of_kind(
                        &runtime,
                        &win_timer,
                        &area_timer,
                        PopoverKind::QuickChat,
                    );
                });
                rt.popover_auto_close_timer = Some(id);
            }
        }
        Err(err) => {
            let open_quick_chat = {
                let rt = runtime_rc.borrow();
                match rt.active_popover.as_ref() {
                    Some(ActivePopover::QuickChat(pop)) => Some(pop.clone()),
                    _ => None,
                }
            };
            if let Some(pop) = open_quick_chat {
                pop.set_sending(false);
                pop.show_feedback(false, &err, false);
            } else {
                runtime_rc.borrow_mut().transient_status = Some((
                    "Quick Prompt".to_string(),
                    err,
                    now + TRANSIENT_STATUS_DURATION,
                ));
                sync_runtime(runtime_rc, window, drawing_area);
            }
        }
    }
}

fn trigger_antigravity_voice(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    close_active_popover(runtime_rc, window, drawing_area);

    let (preferred_workspace, shortcut) = {
        let now = Instant::now();
        let mut rt = runtime_rc.borrow_mut();
        let ws = rt.state_machine.active_workspace_name();
        let shortcut = rt.config.resolved_voice_shortcut();
        rt.transient_status = Some((
            "Voice Input".to_string(),
            "Opening in Antigravity...".to_string(),
            now + TRANSIENT_STATUS_DURATION,
        ));
        (ws, shortcut)
    };
    sync_runtime(runtime_rc, window, drawing_area);

    let rt_weak = Rc::downgrade(runtime_rc);
    let win_done = window.clone();
    let area_done = drawing_area.clone();
    let shortcut_label = shortcut.clone();

    run_in_background(
        move || {
            x11::focus_antigravity_and_send_shortcut(preferred_workspace.as_deref(), &shortcut)
        },
        move |result| {
            if let Some(runtime) = rt_weak.upgrade() {
                let now = Instant::now();
                {
                    let mut rt = runtime.borrow_mut();
                    match result {
                        Ok(()) => {
                            rt.state_machine.record_local_activity(
                                format!("Triggered voice input ({shortcut_label})"),
                                ActivityKind::Prompt,
                                now,
                            );
                            rt.transient_status = Some((
                                "Voice Input".to_string(),
                                format!("Triggered in Antigravity ({shortcut_label})"),
                                now + TRANSIENT_STATUS_DURATION,
                            ));
                        }
                        Err(err) => {
                            rt.transient_status = Some((
                                "Voice Input".to_string(),
                                err,
                                now + TRANSIENT_STATUS_DURATION,
                            ));
                        }
                    }
                }
                sync_runtime(&runtime, &win_done, &area_done);
            }
        },
    );
}

thread_local! {
    static MAIN_DISPATCH_CALLBACKS: RefCell<HashMap<u64, Box<dyn FnOnce()>>> =
        RefCell::new(HashMap::new());
    static MAIN_DISPATCH_NEXT_ID: Cell<u64> = const { Cell::new(1) };
}

fn run_in_background<T, Work, Done>(work: Work, on_done: Done)
where
    T: Send + 'static,
    Work: FnOnce() -> T + Send + 'static,
    Done: FnOnce(T) + 'static,
{
    let result_slot: Arc<Mutex<Option<T>>> = Arc::new(Mutex::new(None));
    let id = MAIN_DISPATCH_NEXT_ID.with(|cell| {
        let next = cell.get();
        cell.set(next.wrapping_add(1));
        next
    });
    MAIN_DISPATCH_CALLBACKS.with(|map| {
        let slot_for_cb = Arc::clone(&result_slot);
        map.borrow_mut().insert(
            id,
            Box::new(move || {
                if let Some(val) = slot_for_cb.lock().ok().and_then(|mut g| g.take()) {
                    on_done(val);
                }
            }),
        );
    });

    thread::spawn(move || {
        let out = work();
        if let Ok(mut guard) = result_slot.lock() {
            *guard = Some(out);
        }
        glib::MainContext::default().invoke(move || {
            let cb = MAIN_DISPATCH_CALLBACKS.with(|map| map.borrow_mut().remove(&id));
            if let Some(cb) = cb {
                cb();
            }
        });
    });
}

fn handle_activity_action(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
    action: ActivityAction,
) {
    match action {
        ActivityAction::FocusSession(conv_id) => {
            runtime_rc.borrow_mut().state_machine.focus_session(&conv_id);
            sync_runtime(runtime_rc, window, drawing_area);
            schedule_activity_refresh(runtime_rc, window, drawing_area);
        }
        ActivityAction::FocusAntigravity => {
            let preferred_workspace = runtime_rc.borrow().state_machine.active_workspace_name();
            close_active_popover(runtime_rc, window, drawing_area);
            let _ = x11::focus_antigravity_window_for(preferred_workspace.as_deref());
        }
        ActivityAction::OpenQuickPrompt => {
            close_active_popover(runtime_rc, window, drawing_area);
            runtime_rc.borrow_mut().last_popover_closed = None;
            let rt_open = Rc::clone(runtime_rc);
            let win_open = window.clone();
            let area_open = drawing_area.clone();
            glib::idle_add_local_once(move || {
                toggle_popover(&rt_open, &win_open, &area_open, PopoverKind::QuickChat);
            });
        }
        ActivityAction::ClearHistory => {
            runtime_rc.borrow_mut().state_machine.clear_activity();
            schedule_activity_refresh(runtime_rc, window, drawing_area);
        }
    }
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
                (
                    rt.config.clone(),
                    rt.config_path.clone(),
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            window.set_keep_above(val);
            persist_config(&cfg_save.0, cfg_save.1.as_deref());
            if cfg_save.2 {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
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
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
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
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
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
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            drawing_area.queue_draw();
            if has_popover {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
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
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            persist_config(&cfg, path.as_deref());
            sync_runtime(runtime_rc, window, drawing_area);
            if has_popover {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::SetPixelArt(val) => {
            let (sheet_path, cw, ch, cfg, path, has_popover) = {
                let mut rt = runtime_rc.borrow_mut();
                rt.pixel_art = val;
                rt.config.pixel_art_filtering = val;
                (
                    rt.active_pet_sheet_path.clone(),
                    rt.layout.sprite_cell_w(),
                    rt.layout.sprite_cell_h(),
                    rt.config.clone(),
                    rt.config_path.clone(),
                    matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
                )
            };
            match SpriteSheet::load_scaled(&sheet_path, cw, ch, val) {
                Ok(new_sheet) => {
                    runtime_rc.borrow_mut().sheet = new_sheet;
                }
                Err(err) => eprintln!("warning: failed to reload spritesheet filtering: {err}"),
            }
            persist_config(&cfg, path.as_deref());
            drawing_area.queue_draw();
            if has_popover {
                schedule_menu_refresh(runtime_rc, window, drawing_area);
            }
        }
        MenuAction::OpenActivity => {
            close_active_popover(runtime_rc, window, drawing_area);
            runtime_rc.borrow_mut().last_popover_closed = None;
            let rt_open = Rc::clone(runtime_rc);
            let win_open = window.clone();
            let area_open = drawing_area.clone();
            glib::idle_add_local_once(move || {
                toggle_popover(&rt_open, &win_open, &area_open, PopoverKind::Activity);
            });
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
    let (pet, cell_w, cell_h, pixel_art) = {
        let mut rt = runtime_rc.borrow_mut();
        let cw = rt.layout.sprite_cell_w();
        let ch = rt.layout.sprite_cell_h();
        let pa = rt.pixel_art;
        if let Some(found) = rt.registry.select(Some(requested_id)) {
            (found.clone(), cw, ch, pa)
        } else {
            let rediscovered = PetRegistry::discover(&rt.pet_dirs);
            if !rediscovered.is_empty() {
                rt.registry = rediscovered;
            }
            if let Some(found) = rt.registry.select(Some(requested_id)) {
                (found.clone(), cw, ch, pa)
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

    let new_sheet = SpriteSheet::load_scaled(&pet.spritesheet_path, cell_w, cell_h, pixel_art)?;
    let now = Instant::now();

    let (was_hidden, has_popover, cfg_to_save, cfg_path) = {
        let mut rt = runtime_rc.borrow_mut();
        // Dropping the previous SpriteSheet here immediately releases its Cairo ImageSurface.
        rt.sheet = new_sheet;
        rt.active_pet_id = pet.manifest.id.clone();
        rt.active_pet_sheet_path = pet.spritesheet_path.clone();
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
            matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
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
        schedule_menu_refresh(runtime_rc, window, drawing_area);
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
    let (pet_dirs, active_id, cell_w, cell_h, pixel_art) = {
        let rt = runtime_rc.borrow();
        (
            rt.pet_dirs.clone(),
            rt.active_pet_id.clone(),
            rt.layout.sprite_cell_w(),
            rt.layout.sprite_cell_h(),
            rt.pixel_art,
        )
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

    let new_sheet = SpriteSheet::load_scaled(&target.spritesheet_path, cell_w, cell_h, pixel_art)?;
    let count = new_registry.len();

    let (has_popover, cfg_save) = {
        let mut rt = runtime_rc.borrow_mut();
        rt.registry = new_registry;
        rt.sheet = new_sheet;
        rt.active_pet_id = target.manifest.id.clone();
        rt.active_pet_sheet_path = target.spritesheet_path.clone();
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
        (
            matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
            cfg_save,
        )
    };

    window.set_title(&format!("agy-pets — {}", target.manifest.display_name));
    if let Some((cfg, path)) = cfg_save {
        persist_config(&cfg, path.as_deref());
    }
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();

    if has_popover {
        schedule_menu_refresh(runtime_rc, window, drawing_area);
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

    let (sheet_path, pixel_art, nx, ny, has_popover, cfg_to_save, cfg_path) = {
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
            rt.active_pet_sheet_path.clone(),
            rt.pixel_art,
            nx,
            ny,
            matches!(rt.active_popover, Some(ActivePopover::Menu(_))),
            rt.config.clone(),
            rt.config_path.clone(),
        )
    };

    if let Ok(new_sheet) = SpriteSheet::load_scaled(
        &sheet_path,
        new_layout.sprite_cell_w(),
        new_layout.sprite_cell_h(),
        pixel_art,
    ) {
        runtime_rc.borrow_mut().sheet = new_sheet;
    }

    drawing_area.set_size_request(new_layout.win_w, new_layout.win_h);
    window.set_size_request(new_layout.win_w, new_layout.win_h);
    window.set_default_size(new_layout.win_w, new_layout.win_h);
    window.set_resizable(true);
    window.resize(new_layout.win_w, new_layout.win_h);
    window.set_resizable(false);
    window.move_(nx, ny);

    persist_config(&cfg_to_save, cfg_path.as_deref());
    sync_runtime(runtime_rc, window, drawing_area);
    drawing_area.queue_draw();

    if has_popover {
        schedule_menu_refresh(runtime_rc, window, drawing_area);
    }
}

fn hide_companion(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    close_active_popover(runtime_rc, window, drawing_area);
    let menu = {
        let mut rt = runtime_rc.borrow_mut();
        rt.hidden = true;
        rt.pointer_inside = false;
        rt.pill_hovered = false;
        rt.sprite_hovered = false;
        rt.hovered_dock = None;
        rt.pressed_dock = None;
        clear_drag_state(&mut rt);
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
            .active_popover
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
        if let Some(timer) = rt.popover_auto_close_timer.take() {
            timer.remove();
        }
        for state in rt.title_fetches.values_mut() {
            if let Some(timer) = state.retry_timer.take() {
                timer.remove();
            }
        }
        (rt.active_popover.take(), rt.context_menu.take())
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

fn clear_drag_state(rt: &mut CompanionRuntime) {
    rt.is_dragging = false;
    rt.drag_state = None;
    if let Some(id) = rt.drag_idle_timer.take() {
        id.remove();
    }
}

fn schedule_drag_idle_timer(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    let mut rt = runtime_rc.borrow_mut();
    if let Some(old) = rt.drag_idle_timer.take() {
        old.remove();
    }
    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();
    let area_timer = drawing_area.clone();
    let id = glib::timeout_add_local_once(DRAG_STILL_TIMEOUT, move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return;
        };
        let should_sync = {
            let mut guard = runtime.borrow_mut();
            guard.drag_idle_timer = None;
            guard.is_dragging
        };
        if should_sync {
            sync_runtime(&runtime, &win_timer, &area_timer);
        }
    });
    rt.drag_idle_timer = Some(id);
}

fn finish_drag(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
    drawing_area: &gtk::DrawingArea,
) {
    {
        let mut rt = runtime_rc.borrow_mut();
        clear_drag_state(&mut rt);
    }
    flush_position_save(runtime_rc, Some(window));
    sync_runtime(runtime_rc, window, drawing_area);
}

fn update_hover_state(rt: &mut CompanionRuntime, lx: f64, ly: f64) -> (bool, bool) {
    let pill_hit = rt.pill_interactive() && rt.layout.pill.contains(lx, ly);
    let dock_hit = if rt.dock_interactive() {
        rt.layout.dock_button_at(lx, ly)
    } else {
        None
    };
    let sprite_hit = rt.layout.sprite.contains(lx, ly) && !pill_hit && dock_hit.is_none();

    let visual_changed = rt.pill_hovered != pill_hit || rt.hovered_dock != dock_hit;
    let sprite_changed = rt.sprite_hovered != sprite_hit;
    rt.pill_hovered = pill_hit;
    rt.sprite_hovered = sprite_hit;
    rt.hovered_dock = dock_hit;
    (visual_changed, sprite_changed)
}

fn trigger_click_reaction(rt: &mut CompanionRuntime, now: Instant) {
    start_reaction(rt, AnimationState::Waving, CLICK_WAVE_DURATION, now);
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
        if rt
            .transient_status
            .as_ref()
            .is_some_and(|(_, _, until)| now >= *until)
        {
            rt.transient_status = None;
            need_redraw = true;
        }

        rt.state_machine.tick(now);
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
            clear_drag_state(&mut rt);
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
            if let Some(id) = rt.popover_auto_close_timer.take() {
                id.remove();
            }
        } else {
            // Update gaze eligibility and lean adaptive timer cadence.
            let gaze_eligible = rt.is_gaze_eligible(&view, now);
            if gaze_eligible {
                let want_fast = rt.needs_fast_gaze_timer();
                if rt.gaze_timer.is_none() || rt.gaze_timer_fast != want_fast {
                    schedule_gaze_timer(&mut rt, runtime_rc, window, drawing_area, want_fast);
                }
            } else {
                if let Some(id) = rt.gaze_timer.take() {
                    id.remove();
                }
                rt.gaze_timer_fast = false;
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
                let prev_anim = rt.current_animation;
                rt.current_animation = effective_anim;
                let switching_walk_dir = matches!(
                    (prev_anim, effective_anim),
                    (AnimationState::RunningLeft, AnimationState::RunningRight)
                        | (AnimationState::RunningRight, AnimationState::RunningLeft)
                );
                if switching_walk_dir {
                    let count = rt.sheet.frame_count(effective_anim).max(1);
                    rt.frame %= count;
                } else {
                    rt.frame = 0;
                }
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
                let delay = until
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(16));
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

            // Schedule overlay auto-hide timer (earliest of status hide, dock hide, or transient feedback).
            if let Some(old_timer) = rt.overlay_hide_timer.take() {
                old_timer.remove();
            }
            let transient_until = rt.transient_status.as_ref().map(|(_, _, until)| *until);
            let next_hide = [rt.status_idle_hide_at, rt.dock_hide_at, transient_until]
                .into_iter()
                .flatten()
                .filter(|&t| t > now)
                .min();
            if let Some(hide_at) = next_hide {
                let delay = hide_at
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(16));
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
            let delay = deadline
                .saturating_duration_since(now)
                .max(Duration::from_millis(16));
            let rt_weak = Rc::downgrade(runtime_rc);
            let win_timer = window.clone();
            let area_timer = drawing_area.clone();

            let id = glib::timeout_add_local_once(delay, move || {
                let Some(runtime) = rt_weak.upgrade() else {
                    return;
                };
                let refresh_activity = {
                    let mut guard = runtime.borrow_mut();
                    guard.state_timer = None;
                    let changed = guard.state_machine.tick(Instant::now());
                    changed && matches!(guard.active_popover, Some(ActivePopover::Activity(_)))
                };
                sync_runtime(&runtime, &win_timer, &area_timer);
                if refresh_activity {
                    schedule_activity_refresh(&runtime, &win_timer, &area_timer);
                }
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
    fast: bool,
) {
    if let Some(id) = rt.gaze_timer.take() {
        id.remove();
    }
    rt.gaze_timer_fast = fast;

    let rt_weak = Rc::downgrade(runtime_rc);
    let win_timer = window.clone();
    let area_timer = drawing_area.clone();
    let poll_ms = if fast {
        GAZE_ACTIVE_POLL_MS
    } else {
        GAZE_IDLE_POLL_MS
    };

    let id = glib::timeout_add_local_once(Duration::from_millis(poll_ms), move || {
        let Some(runtime) = rt_weak.upgrade() else {
            return;
        };
        let pointer_opt = x11::pointer_root_position();
        let now = Instant::now();
        let (gaze_changed, should_reschedule, want_fast) = {
            let mut guard = runtime.borrow_mut();
            // Clear first so sync_runtime never removes an already-firing one-shot SourceId.
            guard.gaze_timer = None;
            let view = guard.last_view.clone();
            let mut gaze_changed = false;

            if guard.hidden || !guard.is_gaze_eligible(&view, now) {
                if guard.active_gaze.take().is_some() {
                    gaze_changed = true;
                }
                guard.gaze_tracker.reset();
                guard.gaze_timer_fast = false;
                (gaze_changed, false, false)
            } else {
                if let Some(pointer) = pointer_opt {
                    let anchor_local = guard.layout.gaze_anchor_local();
                    let anchor = (
                        guard.win_x as f64 + anchor_local.0,
                        guard.win_y as f64 + anchor_local.1,
                    );
                    let next_gaze = guard.gaze_tracker.update(pointer, anchor, now);
                    if next_gaze != guard.active_gaze {
                        guard.active_gaze = next_gaze;
                        gaze_changed = true;
                    }
                }
                let want_fast = guard.needs_fast_gaze_timer();
                (gaze_changed, true, want_fast)
            }
        };

        if gaze_changed {
            sync_runtime(&runtime, &win_timer, &area_timer);
            area_timer.queue_draw();
        } else if should_reschedule {
            let mut guard = runtime.borrow_mut();
            if !guard.hidden && guard.gaze_timer.is_none() {
                schedule_gaze_timer(&mut guard, &runtime, &win_timer, &area_timer, want_fast);
            }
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

fn input_shape_key(shape_epoch: u64, pill_active: bool, dock_active: bool) -> (u64, bool, bool) {
    (shape_epoch, pill_active, dock_active)
}

fn apply_input_shape_if_needed(
    runtime_rc: &Rc<RefCell<CompanionRuntime>>,
    window: &gtk::Window,
) {
    let region_opt = {
        let mut rt = runtime_rc.borrow_mut();
        let pill_active = rt.pill_interactive();
        let dock_active = rt.dock_interactive();
        let key = input_shape_key(rt.shape_epoch, pill_active, dock_active);
        if rt.applied_input_shape == Some(key) {
            None
        } else {
            rt.applied_input_shape = Some(key);
            Some(build_input_region(
                &rt.sheet,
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

fn env_non_empty(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.contains('\n') && !s.contains('\r'))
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
    layout: &UiLayout,
    pill_interactive: bool,
    dock_interactive: bool,
) -> Region {
    let region = Region::create();
    for rect in sheet.stable_hit_rects() {
        let x0 = (layout.sprite.x + (rect.x as f64) * layout.sprite_scale).floor() as i32 - 2;
        let y0 = (layout.sprite.y + (rect.y as f64) * layout.sprite_scale).floor() as i32 - 2;
        let x1 = (layout.sprite.x + ((rect.x + rect.width) as f64) * layout.sprite_scale).ceil()
            as i32
            + 2;
        let y1 = (layout.sprite.y + ((rect.y + rect.height) as f64) * layout.sprite_scale).ceil()
            as i32
            + 2;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_state_picks_direction_and_pauses_when_held_still() {
        let t0 = Instant::now();
        let mut drag = DragState::new((100.0, 100.0), (500, 500), (105.0, 100.0), t0);
        assert_eq!(drag.active_animation(t0), Some(AnimationState::RunningRight));
        assert_eq!(drag.window_pos_for((120.0, 115.0)), (520, 515));

        // Reversing direction smoothly switches to RunningLeft.
        drag.update_motion((96.0, 100.0), t0 + Duration::from_millis(16));
        assert_eq!(
            drag.active_animation(t0 + Duration::from_millis(16)),
            Some(AnimationState::RunningLeft)
        );

        // Holding mouse still past DRAG_STILL_TIMEOUT pauses walking animation.
        assert_eq!(drag.active_animation(t0 + Duration::from_millis(16) + DRAG_STILL_TIMEOUT), None);
    }

    #[test]
    fn input_shape_key_is_animation_invariant() {
        let k1 = input_shape_key(1, false, false);
        let k2 = input_shape_key(1, true, false);
        let k3 = input_shape_key(2, false, false);
        assert_eq!(k1, input_shape_key(1, false, false));
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
    }

    #[test]
    fn immediate_click_rejects_drag_distance_and_long_hold() {
        let t0 = Instant::now();
        let gesture = PressGesture {
            start_root: (100.0, 200.0),
            start_win: (50, 50),
            pressed_at: t0,
            target: Some(HitTarget::Sprite),
        };

        assert!(is_immediate_click(
            gesture,
            (101.5, 201.0),
            t0 + Duration::from_millis(120)
        ));
        assert!(!is_immediate_click(
            gesture,
            (104.0, 200.0),
            t0 + Duration::from_millis(80)
        ));
        assert!(!is_immediate_click(
            gesture,
            (100.0, 200.0),
            t0 + CLICK_MAX_DURATION + Duration::from_millis(1)
        ));
    }

    #[test]
    fn resolve_pill_title_prefers_task_title_then_active_project_then_pet_name() {
        let mut view = PetViewState {
            animation: AnimationState::Running,
            task_title: Some("Fixing Codex Task Title Display".to_string()),
            project_name: Some("agy-pets".to_string()),
            subtitle: Some("Thinking...".to_string()),
            active_sessions: 1,
            focused_session_id: Some("c1".to_string()),
            is_idle: false,
        };
        assert_eq!(
            resolve_pill_title(&view, "Gemini-tan"),
            "Fixing Codex Task Title Display"
        );

        // Active without task_title yet shows project name instead of raw prompt.
        view.task_title = None;
        assert_eq!(resolve_pill_title(&view, "Gemini-tan"), "agy-pets");

        // SessionStart ("Ready in agy-pets") falls back to pet name to avoid duplicating project name.
        view.subtitle = Some("Ready in agy-pets".to_string());
        assert_eq!(resolve_pill_title(&view, "Gemini-tan"), "Gemini-tan");

        // Idle without task_title shows pet name.
        view.subtitle = Some("Idle".to_string());
        view.is_idle = true;
        assert_eq!(resolve_pill_title(&view, "Gemini-tan"), "Gemini-tan");

        // Active without project_name falls back to pet name.
        view.is_idle = false;
        view.project_name = None;
        view.subtitle = Some("Thinking...".to_string());
        assert_eq!(resolve_pill_title(&view, "Gemini-tan"), "Gemini-tan");
    }
}
