use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::cairo::{RectangleInt, Region};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::pets::spritesheet::{AnimationState, SpriteSheet, CELL_HEIGHT, CELL_WIDTH};
use crate::pets::PetEntry;
use crate::ui::canvas;

const DRAG_THRESHOLD_PX: f64 = 4.0;
const DEFAULT_MARGIN_PX: i32 = 48;

#[derive(Debug, Clone, Copy)]
pub struct WindowOptions {
    pub scale: f64,
    pub pixel_art: bool,
    pub initial_state: AnimationState,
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

    let input_region = build_input_region(&sheet, opts.initial_state, opts.scale, win_w, win_h);
    window.input_shape_combine_region(Some(&input_region));
    let region_on_realize = input_region.clone();
    window.connect_realize(move |win| {
        win.input_shape_combine_region(Some(&region_on_realize));
    });

    let drawing_area = gtk::DrawingArea::new();
    drawing_area.set_size_request(win_w, win_h);
    drawing_area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK,
    );
    window.add(&drawing_area);

    let sheet = Rc::new(sheet);
    let frame = Rc::new(Cell::new(0u32));
    let frame_count = sheet.frame_count(opts.initial_state);

    {
        let sheet_draw = Rc::clone(&sheet);
        let frame_draw = Rc::clone(&frame);
        let state = opts.initial_state;
        let scale = opts.scale;
        let pixel_art = opts.pixel_art;
        drawing_area.connect_draw(move |_, cr| {
            canvas::draw_sprite_frame(
                cr,
                &sheet_draw,
                state,
                frame_draw.get(),
                scale,
                pixel_art,
            );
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

    if frame_count > 1 {
        let frame_timer = Rc::clone(&frame);
        let drawing_area_timer = drawing_area.clone();
        glib::timeout_add_local(
            Duration::from_millis(opts.initial_state.frame_interval_ms()),
            move || {
                frame_timer.set((frame_timer.get() + 1) % frame_count);
                drawing_area_timer.queue_draw();
                glib::ControlFlow::Continue
            },
        );
    }

    window.show_all();
    gtk::main();
    Ok(())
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
