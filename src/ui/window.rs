use std::cell::{Cell, RefCell};
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::cairo::{RectangleInt, Region};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::ipc::server::IpcServer;
use crate::ipc::IpcMessage;
use crate::pets::spritesheet::{AnimationState, SpriteSheet, CELL_HEIGHT, CELL_WIDTH};
use crate::pets::PetEntry;
use crate::state::StateMachine;
use crate::ui::canvas;

const DRAG_THRESHOLD_PX: f64 = 4.0;
const DEFAULT_MARGIN_PX: i32 = 48;

#[derive(Debug, Clone)]
pub struct WindowOptions {
    pub scale: f64,
    pub pixel_art: bool,
    pub initial_state: AnimationState,
    pub socket_path: PathBuf,
}

struct CompanionRuntime {
    sheet: Rc<SpriteSheet>,
    state_machine: StateMachine,
    current_animation: AnimationState,
    frame: u32,
    frame_timer: Option<glib::SourceId>,
    state_timer: Option<glib::SourceId>,
    scale: f64,
    win_w: i32,
    win_h: i32,
    debug: bool,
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
        if let Err(e) =
            provider.load_from_data(b"window, drawingarea { background-color: transparent; }")
        {
            eprintln!("warning: failed to load transparent CSS provider: {e}");
        } else {
            gtk::StyleContext::add_provider_for_screen(
                &screen,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    let win_w = ((CELL_WIDTH as f64) * opts.scale).round().max(1.0) as i32;
    let win_h = ((CELL_HEIGHT as f64) * opts.scale).round().max(1.0) as i32;

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(&format!("agy-pets — {}", pet.manifest.display_name));
    window.set_decorated(false);
    window.set_keep_above(true);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_resizable(false);
    window.set_app_paintable(true);
    window.set_default_size(win_w, win_h);

    apply_rgba_visual(&window);
    window.connect_screen_changed(|win, _| apply_rgba_visual(win));

    position_bottom_right(&window, win_w, win_h);

    let drawing_area = gtk::DrawingArea::new();
    drawing_area.set_size_request(win_w, win_h);
    drawing_area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK,
    );
    window.add(&drawing_area);

    let runtime = Rc::new(RefCell::new(CompanionRuntime {
        sheet: Rc::new(sheet),
        state_machine: StateMachine::new(opts.initial_state),
        current_animation: opts.initial_state,
        frame: 0,
        frame_timer: None,
        state_timer: None,
        scale: opts.scale,
        win_w,
        win_h,
        debug: is_debug_enabled(),
    }));

    {
        let rt = runtime.borrow();
        let initial_region = build_input_region(
            &rt.sheet,
            rt.current_animation,
            rt.scale,
            rt.win_w,
            rt.win_h,
        );
        window.input_shape_combine_region(Some(&initial_region));
    }

    {
        let runtime_realize = Rc::clone(&runtime);
        window.connect_realize(move |win| {
            let rt = runtime_realize.borrow();
            let region = build_input_region(
                &rt.sheet,
                rt.current_animation,
                rt.scale,
                rt.win_w,
                rt.win_h,
            );
            win.input_shape_combine_region(Some(&region));
        });
    }

    {
        let runtime_draw = Rc::clone(&runtime);
        let scale = opts.scale;
        let pixel_art = opts.pixel_art;
        drawing_area.connect_draw(move |_, cr| {
            let (sheet_draw, anim, frame_idx) = {
                let rt = runtime_draw.borrow();
                (Rc::clone(&rt.sheet), rt.current_animation, rt.frame)
            };
            canvas::draw_sprite_frame(cr, &sheet_draw, anim, frame_idx, scale, pixel_art);
            glib::Propagation::Stop
        });
    }

    // Drag-anywhere using left mouse button once pointer moves past a small threshold.
    let drag_start: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    {
        let drag_start_press = Rc::clone(&drag_start);
        drawing_area.connect_button_press_event(move |_, event| {
            if event.button() == 1 {
                drag_start_press.set(Some(event.root()));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let drag_start_motion = Rc::clone(&drag_start);
        let win_drag = window.clone();
        drawing_area.connect_motion_notify_event(move |_, event| {
            if let Some((start_x, start_y)) = drag_start_motion.get() {
                if !event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                    drag_start_motion.set(None);
                    return glib::Propagation::Proceed;
                }
                let (cur_x, cur_y) = event.root();
                if (cur_x - start_x).hypot(cur_y - start_y) >= DRAG_THRESHOLD_PX {
                    drag_start_motion.set(None);
                    win_drag.begin_move_drag(
                        1,
                        start_x.round() as i32,
                        start_y.round() as i32,
                        event.time(),
                    );
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let drag_start_release = Rc::clone(&drag_start);
        drawing_area.connect_button_release_event(move |_, event| {
            if event.button() == 1 {
                drag_start_release.set(None);
            }
            glib::Propagation::Proceed
        });
    }

    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        glib::Propagation::Stop
    });

    window.connect_key_press_event(|_, key| {
        if matches!(
            key.keyval(),
            gdk::keys::constants::Escape | gdk::keys::constants::q | gdk::keys::constants::Q
        ) {
            gtk::main_quit();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });

    {
        let mut rt = runtime.borrow_mut();
        schedule_frame_timer(&mut rt, &runtime, &drawing_area);
    }

    let ipc_server = {
        let runtime_ipc = Rc::clone(&runtime);
        let win_ipc = window.clone();
        let area_ipc = drawing_area.clone();
        IpcServer::start(opts.socket_path.clone(), move |msg| match msg {
            IpcMessage::HookEvent(ev) => {
                {
                    runtime_ipc
                        .borrow_mut()
                        .state_machine
                        .apply_event(ev, Instant::now());
                }
                sync_runtime(&runtime_ipc, &win_ipc, &area_ipc);
            }
            IpcMessage::SelectPet { pet_id } => {
                if runtime_ipc.borrow().debug {
                    eprintln!(
                        "[agy-pets] select_pet('{pet_id}') received (live switching arrives in Milestone 4)"
                    );
                }
            }
            IpcMessage::Quit => {
                gtk::main_quit();
            }
        })?
    };

    glib::unix_signal_add_local(libc::SIGINT, || {
        gtk::main_quit();
        glib::ControlFlow::Break
    });
    glib::unix_signal_add_local(libc::SIGTERM, || {
        gtk::main_quit();
        glib::ControlFlow::Break
    });

    window.show_all();
    gtk::main();

    drop(ipc_server);
    Ok(())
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
    let new_region: Option<Region>;
    let need_redraw: bool;

    {
        let mut rt = runtime_rc.borrow_mut();
        let view = rt.state_machine.view_state();

        if view.animation != rt.current_animation {
            if rt.debug {
                eprintln!(
                    "[agy-pets] state: {} -> {} ({})",
                    rt.current_animation.name(),
                    view.animation.name(),
                    view.subtitle.as_deref().unwrap_or("")
                );
            }

            rt.current_animation = view.animation;
            rt.frame = 0;
            schedule_frame_timer(&mut rt, runtime_rc, drawing_area);
            new_region = Some(build_input_region(
                &rt.sheet,
                view.animation,
                rt.scale,
                rt.win_w,
                rt.win_h,
            ));
            need_redraw = true;
        } else {
            new_region = None;
            need_redraw = false;
        }

        if let Some(old_timer) = rt.state_timer.take() {
            old_timer.remove();
        }

        if let Some(deadline) = rt.state_machine.next_deadline() {
            let delay = deadline.saturating_duration_since(Instant::now());
            let rt_weak = Rc::downgrade(runtime_rc);
            let win_timer = window.clone();
            let area_timer = drawing_area.clone();

            let id = glib::timeout_add_local_once(delay, move || {
                let Some(runtime) = rt_weak.upgrade() else {
                    return;
                };
                {
                    let mut guard = runtime.borrow_mut();
                    // Clear before rescheduling: GLib already removed this one-shot source.
                    guard.state_timer = None;
                    guard.state_machine.tick(Instant::now());
                }
                sync_runtime(&runtime, &win_timer, &area_timer);
            });
            rt.state_timer = Some(id);
        }
    }

    if let Some(region) = new_region {
        window.input_shape_combine_region(Some(&region));
    }
    if need_redraw {
        drawing_area.queue_draw();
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

fn position_bottom_right(window: &gtk::Window, win_w: i32, win_h: i32) {
    if let Some(display) = gdk::Display::default() {
        let monitor = display.primary_monitor().or_else(|| display.monitor(0));
        if let Some(monitor) = monitor {
            let workarea = monitor.workarea();
            let x = (workarea.x() + workarea.width() - win_w - DEFAULT_MARGIN_PX).max(workarea.x());
            let y =
                (workarea.y() + workarea.height() - win_h - DEFAULT_MARGIN_PX).max(workarea.y());
            window.move_(x, y);
        }
    }
}

fn build_input_region(
    sheet: &SpriteSheet,
    state: AnimationState,
    scale: f64,
    win_w: i32,
    win_h: i32,
) -> Region {
    let region = Region::create();
    for rect in sheet.hit_rects(state) {
        let x0 = ((rect.x as f64) * scale).floor() as i32 - 1;
        let y0 = ((rect.y as f64) * scale).floor() as i32 - 1;
        let x1 = (((rect.x + rect.width) as f64) * scale).ceil() as i32 + 1;
        let y1 = (((rect.y + rect.height) as f64) * scale).ceil() as i32 + 1;

        let x = x0.clamp(0, win_w);
        let y = y0.clamp(0, win_h);
        let w = (x1.clamp(0, win_w) - x).max(0);
        let h = (y1.clamp(0, win_h) - y).max(0);

        if w > 0 && h > 0 {
            let _ = region.union_rectangle(&RectangleInt::new(x, y, w, h));
        }
    }
    region
}
