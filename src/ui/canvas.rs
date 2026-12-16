use std::f64::consts::PI;

use gtk::cairo::{
    self, Context, Extend, Filter, LineCap, LineJoin, LinearGradient, RectangleInt,
};
use gtk::glib::translate::{from_glib_full, ToGlibPtr};
use gtk::pango;

use crate::pets::spritesheet::{AnimationState, SpriteSheet, CELL_HEIGHT, CELL_WIDTH};
use crate::ui::gaze::GazeDirection;

const OUTER_PAD_PX: f64 = 12.0;
const PILL_MIN_WIDTH_PX: f64 = 280.0;
const PILL_HEIGHT_PX: f64 = 54.0;
const PILL_GAP_PX: f64 = 10.0;
const DOCK_WIDTH_PX: f64 = 138.0;
const DOCK_HEIGHT_PX: f64 = 40.0;
const DOCK_GAP_PX: f64 = 6.0;
const DOCK_BRIDGE_OVERLAP_PX: f64 = 4.0;
const SPRITE_MOTION_PAD_X: f64 = 8.0;

/// Codex-matched display height (px) at user scale `1.0×`.
pub const BASE_SPRITE_HEIGHT_PX: f64 = 120.0;
/// Raw atlas-to-screen multiplier at user scale `1.0×`.
pub const BASE_SPRITE_SCALE: f64 = BASE_SPRITE_HEIGHT_PX / (CELL_HEIGHT as f64);

#[link(name = "pangocairo-1.0")]
extern "C" {
    fn pango_cairo_create_layout(cr: *mut gtk::cairo::ffi::cairo_t) -> *mut pango::ffi::PangoLayout;
    fn pango_cairo_show_layout(cr: *mut gtk::cairo::ffi::cairo_t, layout: *mut pango::ffi::PangoLayout);
}

/// Axis-aligned floating-point rectangle in window-local coordinates.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn to_rectangle_int(self) -> RectangleInt {
        let x0 = self.x.floor() as i32;
        let y0 = self.y.floor() as i32;
        let x1 = self.right().ceil() as i32;
        let y1 = self.bottom().ceil() as i32;
        RectangleInt::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

/// Interactive buttons inside the bottom floating dock.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DockButton {
    QuickPrompt,
    VoiceRecord,
    Menu,
}

/// Semantic UI hit-testing target inside the companion window.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HitTarget {
    StatusPill,
    Sprite,
    Dock(DockButton),
}

/// Computed window geometry and hit-test regions for a given display scale.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct UiLayout {
    pub win_w: i32,
    pub win_h: i32,
    pub scale: f64,
    pub sprite_scale: f64,
    pub pill: RectF,
    pub sprite: RectF,
    pub dock: RectF,
    pub dock_bridge: RectF,
}

impl UiLayout {
    pub fn compute(scale: f64) -> Self {
        let sprite_scale = scale * BASE_SPRITE_SCALE;
        let sprite_w = ((CELL_WIDTH as f64) * sprite_scale).ceil().max(1.0);
        let sprite_h = ((CELL_HEIGHT as f64) * sprite_scale).ceil().max(1.0);
        let pill_w = PILL_MIN_WIDTH_PX.max(sprite_w + 24.0);
        let content_w = pill_w
            .max(sprite_w + SPRITE_MOTION_PAD_X * 2.0)
            .max(DOCK_WIDTH_PX);

        let win_w = (content_w + OUTER_PAD_PX * 2.0).ceil() as i32;
        let win_h = (OUTER_PAD_PX
            + PILL_HEIGHT_PX
            + PILL_GAP_PX
            + sprite_h
            + DOCK_GAP_PX
            + DOCK_HEIGHT_PX
            + OUTER_PAD_PX)
            .ceil() as i32;

        let win_w_f = win_w as f64;
        let pill = RectF {
            x: (win_w_f - pill_w) * 0.5,
            y: OUTER_PAD_PX,
            w: pill_w,
            h: PILL_HEIGHT_PX,
        };
        let sprite = RectF {
            x: ((win_w_f - sprite_w) * 0.5).round(),
            y: (pill.bottom() + PILL_GAP_PX).round(),
            w: sprite_w,
            h: sprite_h,
        };
        let dock = RectF {
            x: (win_w_f - DOCK_WIDTH_PX) * 0.5,
            y: sprite.bottom() + DOCK_GAP_PX,
            w: DOCK_WIDTH_PX,
            h: DOCK_HEIGHT_PX,
        };
        let dock_bridge = RectF {
            x: dock.x,
            y: sprite.bottom() - DOCK_BRIDGE_OVERLAP_PX,
            w: dock.w,
            h: DOCK_GAP_PX + DOCK_BRIDGE_OVERLAP_PX * 2.0,
        };

        Self {
            win_w,
            win_h,
            scale,
            sprite_scale,
            pill,
            sprite,
            dock,
            dock_bridge,
        }
    }

    /// Exact integer cell width (px) for pre-scaled sprite surfaces.
    pub fn sprite_cell_w(&self) -> u32 {
        self.sprite.w.round().max(1.0) as u32
    }

    /// Exact integer cell height (px) for pre-scaled sprite surfaces.
    pub fn sprite_cell_h(&self) -> u32 {
        self.sprite.h.round().max(1.0) as u32
    }

    pub fn dock_button_rect(&self, button: DockButton) -> RectF {
        let seg_w = self.dock.w / 3.0;
        match button {
            DockButton::QuickPrompt => RectF {
                x: self.dock.x,
                y: self.dock.y,
                w: seg_w,
                h: self.dock.h,
            },
            DockButton::VoiceRecord => RectF {
                x: self.dock.x + seg_w,
                y: self.dock.y,
                w: seg_w,
                h: self.dock.h,
            },
            DockButton::Menu => RectF {
                x: self.dock.x + seg_w * 2.0,
                y: self.dock.y,
                w: self.dock.w - seg_w * 2.0,
                h: self.dock.h,
            },
        }
    }

    pub fn dock_button_at(&self, x: f64, y: f64) -> Option<DockButton> {
        if !self.dock.contains(x, y) {
            return None;
        }
        let seg_w = self.dock.w / 3.0;
        let rel_x = x - self.dock.x;
        if rel_x < seg_w {
            Some(DockButton::QuickPrompt)
        } else if rel_x < seg_w * 2.0 {
            Some(DockButton::VoiceRecord)
        } else {
            Some(DockButton::Menu)
        }
    }

    /// Gaze origin (roughly character face/chest center) in window-local coordinates.
    pub fn gaze_anchor_local(&self) -> (f64, f64) {
        (
            self.sprite.x + self.sprite.w * 0.5,
            self.sprite.y + self.sprite.h * 0.38,
        )
    }

    /// Determine which interactive UI region lies under `(x, y)`.
    pub fn hit_test(
        &self,
        x: f64,
        y: f64,
        pill_interactive: bool,
        dock_interactive: bool,
    ) -> Option<HitTarget> {
        if dock_interactive {
            if let Some(btn) = self.dock_button_at(x, y) {
                return Some(HitTarget::Dock(btn));
            }
        }
        if pill_interactive && self.pill.contains(x, y) {
            return Some(HitTarget::StatusPill);
        }
        if self.sprite.contains(x, y) {
            return Some(HitTarget::Sprite);
        }
        None
    }
}

/// Smooth eased fade value for overlay visibility transitions.
#[derive(Copy, Clone, Debug)]
pub struct FadeValue {
    progress: f64,
    target: f64,
    fade_in_ms: f64,
    fade_out_ms: f64,
}

impl FadeValue {
    pub fn new(initial: f64, fade_in_ms: f64, fade_out_ms: f64) -> Self {
        let clamped = initial.clamp(0.0, 1.0);
        Self {
            progress: clamped,
            target: clamped,
            fade_in_ms: fade_in_ms.max(1.0),
            fade_out_ms: fade_out_ms.max(1.0),
        }
    }

    pub fn set_target(&mut self, target: f64) {
        self.target = target.clamp(0.0, 1.0);
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn is_animating(&self) -> bool {
        (self.progress - self.target).abs() > 1e-4
    }

    /// Advance animation by `dt_ms`, returning `true` if opacity changed.
    pub fn step(&mut self, dt_ms: f64) -> bool {
        let diff = self.target - self.progress;
        if diff.abs() <= 1e-6 {
            self.progress = self.target;
            return false;
        }
        let duration = if diff > 0.0 {
            self.fade_in_ms
        } else {
            self.fade_out_ms
        };
        let step = (dt_ms.max(0.0) / duration).min(diff.abs());
        self.progress = (self.progress + diff.signum() * step).clamp(0.0, 1.0);
        true
    }

    /// Cubic smoothstep visual opacity in `0.0..=1.0`.
    pub fn opacity(&self) -> f64 {
        let t = self.progress.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Frame selector for either an animation row or a 16-sector gaze frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpriteRenderFrame {
    Animation { state: AnimationState, frame: u32 },
    Gaze(GazeDirection),
}

/// All dynamic state needed to render one frame of the desktop companion.
pub struct RenderModel<'a> {
    pub sheet: &'a SpriteSheet,
    pub layout: &'a UiLayout,
    pub sprite_frame: SpriteRenderFrame,
    pub pixel_art: bool,
    pub pill_title: &'a str,
    pub pill_subtitle: &'a str,
    pub active_sessions: usize,
    pub pill_opacity: f64,
    pub dock_opacity: f64,
    pub pill_hovered: bool,
    pub hovered_dock: Option<DockButton>,
    pub pressed_dock: Option<DockButton>,
    pub active_dock: Option<DockButton>,
}

/// Paint the complete ARGB32 desktop companion: top status pill, sprite, and bottom floating dock.
pub fn render_companion(cr: &Context, model: &RenderModel<'_>) {
    // Clear previous frame completely so semi-transparent pixels never accumulate.
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = cr.paint();
    cr.set_operator(cairo::Operator::Over);

    if model.pill_opacity > 0.005 {
        draw_status_pill(cr, model);
    }

    draw_sprite(cr, model);

    if model.dock_opacity > 0.005 {
        draw_floating_dock(cr, model);
    }
}

fn draw_sprite(cr: &Context, model: &RenderModel<'_>) {
    let (row, col) = match model.sprite_frame {
        SpriteRenderFrame::Animation { state, frame } => {
            let count = model.sheet.frame_count(state);
            let col = frame % count;
            let row = state.row().min(model.sheet.rows().saturating_sub(1));
            (row, col)
        }
        SpriteRenderFrame::Gaze(dir) => {
            let row = dir.row().min(model.sheet.rows().saturating_sub(1));
            let col = dir.col().min(model.sheet.cols().saturating_sub(1));
            (row, col)
        }
    };

    let cell_w = model.sheet.cell_width();
    let cell_h = model.sheet.cell_height();
    let target_w = model.layout.sprite_cell_w();
    let target_h = model.layout.sprite_cell_h();
    let exact_1to1 = cell_w == target_w && cell_h == target_h;

    let _ = cr.save();
    cr.translate(model.layout.sprite.x.round(), model.layout.sprite.y.round());
    if !exact_1to1 {
        cr.scale(
            model.layout.sprite.w / (cell_w as f64),
            model.layout.sprite.h / (cell_h as f64),
        );
    }

    cr.rectangle(0.0, 0.0, cell_w as f64, cell_h as f64);
    cr.clip();

    let offset_x = -((col * cell_w) as f64);
    let offset_y = -((row * cell_h) as f64);
    if cr
        .set_source_surface(model.sheet.surface(), offset_x, offset_y)
        .is_ok()
    {
        let source = cr.source();
        let filter = if exact_1to1 || (model.pixel_art && model.layout.sprite_scale >= 0.99) {
            Filter::Nearest
        } else {
            Filter::Good
        };
        source.set_filter(filter);
        source.set_extend(Extend::None);
        let _ = cr.paint();
    }

    let _ = cr.restore();
}

fn draw_status_pill(cr: &Context, model: &RenderModel<'_>) {
    let pill = model.layout.pill;
    let alpha = model.pill_opacity.clamp(0.0, 1.0);
    let radius = pill.h * 0.5;

    // Soft outer drop shadow.
    for (spread, dy, shadow_a) in [(3.0, 2.5, 0.14), (1.5, 1.5, 0.20)] {
        rounded_rect_path(
            cr,
            pill.x - spread * 0.5,
            pill.y + dy - spread * 0.25,
            pill.w + spread,
            pill.h + spread * 0.75,
            radius + spread * 0.5,
        );
        cr.set_source_rgba(0.0, 0.0, 0.0, shadow_a * alpha);
        let _ = cr.fill();
    }

    // Subtle dark vertical translucent capsule fill.
    let grad = LinearGradient::new(0.0, pill.y, 0.0, pill.bottom());
    grad.add_color_stop_rgba(0.0, 36.0 / 255.0, 38.0 / 255.0, 44.0 / 255.0, 0.87 * alpha);
    grad.add_color_stop_rgba(1.0, 21.0 / 255.0, 23.0 / 255.0, 27.0 / 255.0, 0.90 * alpha);
    rounded_rect_path(cr, pill.x, pill.y, pill.w, pill.h, radius);
    let _ = cr.set_source(&grad);
    let _ = cr.fill_preserve();

    // Crisp 1px border rim (subtle highlight on hover).
    let border_alpha = if model.pill_hovered { 0.30 } else { 0.18 } * alpha;
    cr.set_source_rgba(1.0, 1.0, 1.0, border_alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Text layout inside capsule.
    let pad_x = 22.0;
    let mut title_max_w = (pill.w - pad_x * 2.0).max(40.0);

    if model.active_sessions > 1 {
        let badge_text = format!("• {} active", model.active_sessions);
        let badge_layout = create_text_layout(cr, &badge_text, 10.5, pango::Weight::Bold, None);
        let (text_w, text_h) = badge_layout.pixel_size();
        let badge_pad_x = 7.0;
        let badge_w = (text_w as f64) + badge_pad_x * 2.0;
        let badge_h = (text_h as f64 + 4.0).clamp(16.0, 20.0);
        let badge_x = pill.right() - pad_x - badge_w;
        let badge_y = pill.y + 9.0;

        rounded_rect_path(cr, badge_x, badge_y, badge_w, badge_h, badge_h * 0.5);
        cr.set_source_rgba(110.0 / 255.0, 180.0 / 255.0, 1.0, 0.18 * alpha);
        let _ = cr.fill();

        cr.set_source_rgba(159.0 / 255.0, 208.0 / 255.0, 1.0, 0.96 * alpha);
        cr.move_to(
            badge_x + badge_pad_x,
            badge_y + (badge_h - text_h as f64) * 0.5,
        );
        show_text_layout(cr, &badge_layout);

        title_max_w = (title_max_w - badge_w - 8.0).max(40.0);
    }

    let title_layout = create_text_layout(
        cr,
        model.pill_title,
        13.2,
        pango::Weight::Bold,
        Some(title_max_w),
    );
    cr.set_source_rgba(243.0 / 255.0, 245.0 / 255.0, 248.0 / 255.0, alpha);
    cr.move_to(pill.x + pad_x, pill.y + 9.5);
    show_text_layout(cr, &title_layout);

    let sub_max_w = (pill.w - pad_x * 2.0).max(40.0);
    let subtitle_layout = create_text_layout(
        cr,
        model.pill_subtitle,
        11.8,
        pango::Weight::Normal,
        Some(sub_max_w),
    );
    cr.set_source_rgba(215.0 / 255.0, 220.0 / 255.0, 228.0 / 255.0, 0.72 * alpha);
    cr.move_to(pill.x + pad_x, pill.y + 28.5);
    show_text_layout(cr, &subtitle_layout);
}

fn draw_floating_dock(cr: &Context, model: &RenderModel<'_>) {
    let dock = model.layout.dock;
    let alpha = model.dock_opacity.clamp(0.0, 1.0);
    let radius = dock.h * 0.5;

    // Soft outer drop shadow.
    for (spread, dy, shadow_a) in [(2.5, 2.0, 0.16), (1.0, 1.0, 0.22)] {
        rounded_rect_path(
            cr,
            dock.x - spread * 0.5,
            dock.y + dy - spread * 0.25,
            dock.w + spread,
            dock.h + spread * 0.75,
            radius + spread * 0.5,
        );
        cr.set_source_rgba(0.0, 0.0, 0.0, shadow_a * alpha);
        let _ = cr.fill();
    }

    // Dark translucent capsule body.
    rounded_rect_path(cr, dock.x, dock.y, dock.w, dock.h, radius);
    cr.set_source_rgba(16.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, 0.90 * alpha);
    let _ = cr.fill();

    // Active popover highlight + hover / press highlight clipped to capsule shape.
    if model.active_dock.is_some() || model.pressed_dock.is_some() || model.hovered_dock.is_some() {
        let _ = cr.save();
        rounded_rect_path(cr, dock.x, dock.y, dock.w, dock.h, radius);
        cr.clip();

        if let Some(open_btn) = model.active_dock {
            let seg = model.layout.dock_button_rect(open_btn);
            cr.rectangle(seg.x, seg.y, seg.w, seg.h);
            cr.set_source_rgba(102.0 / 255.0, 168.0 / 255.0, 1.0, 0.22 * alpha);
            let _ = cr.fill();
        }

        if let Some(active_btn) = model.pressed_dock.or(model.hovered_dock) {
            let seg = model.layout.dock_button_rect(active_btn);
            let highlight_a = if model.pressed_dock == Some(active_btn) {
                0.20
            } else {
                0.11
            } * alpha;
            cr.rectangle(seg.x, seg.y, seg.w, seg.h);
            cr.set_source_rgba(1.0, 1.0, 1.0, highlight_a);
            let _ = cr.fill();
        }
        let _ = cr.restore();
    }

    // Crisp 1px capsule border.
    rounded_rect_path(cr, dock.x, dock.y, dock.w, dock.h, radius);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.13 * alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Two subtle vertical segment dividers.
    let seg_w = dock.w / 3.0;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * alpha);
    cr.set_line_width(1.0);
    for idx in [1.0, 2.0] {
        let div_x = (dock.x + seg_w * idx).round() + 0.5;
        cr.move_to(div_x, dock.y + 10.0);
        cr.line_to(div_x, dock.bottom() - 10.0);
        let _ = cr.stroke();
    }

    // Vector icons for the 3 dock buttons.
    for btn in [DockButton::QuickPrompt, DockButton::VoiceRecord, DockButton::Menu] {
        let rect = model.layout.dock_button_rect(btn);
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let is_open = model.active_dock == Some(btn);
        let active = is_open || model.hovered_dock == Some(btn) || model.pressed_dock == Some(btn);
        let icon_alpha = (if active { 1.0 } else { 0.88 }) * alpha;

        if is_open {
            cr.set_source_rgba(168.0 / 255.0, 212.0 / 255.0, 1.0, icon_alpha);
        } else {
            cr.set_source_rgba(240.0 / 255.0, 243.0 / 255.0, 248.0 / 255.0, icon_alpha);
        }
        cr.set_line_width(1.7);
        cr.set_line_cap(LineCap::Round);
        cr.set_line_join(LineJoin::Round);

        match btn {
            DockButton::QuickPrompt => draw_compose_icon(cr, cx, cy),
            DockButton::VoiceRecord => draw_waveform_icon(cr, cx, cy),
            DockButton::Menu => draw_chevron_up_icon(cr, cx, cy),
        }
    }
}

fn draw_compose_icon(cr: &Context, cx: f64, cy: f64) {
    // Rounded box with an open top-right corner.
    let left = cx - 6.5;
    let right = cx + 5.5;
    let top = cy - 5.0;
    let bottom = cy + 6.5;
    let r = 2.4;

    cr.new_sub_path();
    cr.move_to(cx + 0.5, top);
    cr.line_to(left + r, top);
    cr.arc_negative(left + r, top + r, r, -PI * 0.5, PI);
    cr.line_to(left, bottom - r);
    cr.arc_negative(left + r, bottom - r, r, PI, PI * 0.5);
    cr.line_to(right - r, bottom);
    cr.arc_negative(right - r, bottom - r, r, PI * 0.5, 0.0);
    cr.line_to(right, cy - 0.5);
    let _ = cr.stroke();

    // Diagonal compose stroke from top-right inward.
    cr.move_to(cx + 6.5, cy - 6.0);
    cr.line_to(cx - 0.5, cy + 1.0);
    let _ = cr.stroke();
}

fn draw_waveform_icon(cr: &Context, cx: f64, cy: f64) {
    let bars = [
        (-6.4, 4.0),
        (-3.2, 10.0),
        (0.0, 15.0),
        (3.2, 9.0),
        (6.4, 4.0),
    ];
    for (dx, height) in bars {
        let x = cx + dx;
        let half = height * 0.5;
        cr.move_to(x, cy - half);
        cr.line_to(x, cy + half);
        let _ = cr.stroke();
    }
}

fn draw_chevron_up_icon(cr: &Context, cx: f64, cy: f64) {
    cr.move_to(cx - 4.5, cy + 2.0);
    cr.line_to(cx, cy - 2.5);
    cr.line_to(cx + 4.5, cy + 2.0);
    let _ = cr.stroke();
}

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let radius = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - radius, y + radius, radius, -PI * 0.5, 0.0);
    cr.arc(x + w - radius, y + h - radius, radius, 0.0, PI * 0.5);
    cr.arc(x + radius, y + h - radius, radius, PI * 0.5, PI);
    cr.arc(x + radius, y + radius, radius, PI, PI * 1.5);
    cr.close_path();
}

fn create_text_layout(
    cr: &Context,
    text: &str,
    pixel_size: f64,
    weight: pango::Weight,
    max_width_px: Option<f64>,
) -> pango::Layout {
    let layout: pango::Layout = unsafe { from_glib_full(pango_cairo_create_layout(cr.to_raw_none())) };

    let mut desc = pango::FontDescription::from_string("Sans");
    desc.set_weight(weight);
    desc.set_absolute_size(pixel_size * (pango::SCALE as f64));
    layout.set_font_description(Some(&desc));
    layout.set_single_paragraph_mode(true);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    if let Some(max_w) = max_width_px {
        layout.set_width((max_w * (pango::SCALE as f64)).round() as i32);
    }
    layout.set_text(text);
    layout
}

fn show_text_layout(cr: &Context, layout: &pango::Layout) {
    unsafe {
        pango_cairo_show_layout(cr.to_raw_none(), layout.to_glib_none().0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pets::spritesheet::{GRID_COLS, V2_ROWS};
    use gtk::cairo::{Format, ImageSurface};
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-canvas-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn synthetic_v2_sheet(root: &std::path::Path) -> SpriteSheet {
        let mut img = RgbaImage::new(GRID_COLS * CELL_WIDTH, V2_ROWS * CELL_HEIGHT);
        for row in [0, 3, 4, 7, 9, 10] {
            for col in 0..4 {
                let bx = col * CELL_WIDTH;
                let by = row * CELL_HEIGHT;
                for y in 40..190 {
                    for x in 56..136 {
                        let color = if row >= 9 {
                            [90, 170, 255, 255]
                        } else {
                            [220, 120, 80, 255]
                        };
                        img.put_pixel(bx + x, by + y, Rgba(color));
                    }
                }
            }
        }
        let path = root.join("sheet.png");
        img.save_with_format(&path, ImageFormat::Png).unwrap();
        SpriteSheet::load(&path).unwrap()
    }

    fn region_has_visible_pixels(surface: &mut ImageSurface, rect: RectF) -> bool {
        let w = surface.width();
        let h = surface.height();
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let x0 = (rect.x.floor() as i32).clamp(0, w);
        let y0 = (rect.y.floor() as i32).clamp(0, h);
        let x1 = (rect.right().ceil() as i32).clamp(0, w);
        let y1 = (rect.bottom().ceil() as i32).clamp(0, h);

        for y in y0..y1 {
            let row = &data[(y as usize) * stride..];
            for x in x0..x1 {
                let off = (x as usize) * 4;
                let px = u32::from_ne_bytes(row[off..off + 4].try_into().unwrap());
                if (px >> 24) > 8 {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn layout_centers_components_and_hit_tests_cleanly() {
        let layout = UiLayout::compute(1.0);
        assert_eq!(layout.win_w, 304);
        assert_eq!(layout.win_h, 254);
        assert_eq!(layout.sprite.w, 111.0);
        assert_eq!(layout.sprite.h, 120.0);
        assert_eq!(layout.sprite.x.fract(), 0.0);
        assert_eq!(layout.sprite.y.fract(), 0.0);
        assert!(layout.pill.bottom() < layout.sprite.y);
        assert!(layout.sprite.bottom() < layout.dock.y);

        // Bridge connects sprite bottom to dock top without a dead gap.
        assert!(layout.dock_bridge.y <= layout.sprite.bottom());
        assert!(layout.dock_bridge.bottom() >= layout.dock.y);

        assert_eq!(
            layout.dock_button_at(layout.dock.x + 10.0, layout.dock.y + 20.0),
            Some(DockButton::QuickPrompt)
        );
        assert_eq!(
            layout.dock_button_at(layout.dock.x + 69.0, layout.dock.y + 20.0),
            Some(DockButton::VoiceRecord)
        );
        assert_eq!(
            layout.dock_button_at(layout.dock.x + 125.0, layout.dock.y + 20.0),
            Some(DockButton::Menu)
        );
        assert_eq!(layout.dock_button_at(layout.dock.x - 1.0, layout.dock.y + 20.0), None);

        assert_eq!(
            layout.hit_test(layout.pill.x + 20.0, layout.pill.y + 20.0, false, false),
            None
        );
        assert_eq!(
            layout.hit_test(layout.pill.x + 20.0, layout.pill.y + 20.0, true, false),
            Some(HitTarget::StatusPill)
        );
        assert_eq!(
            layout.hit_test(layout.dock.x + 120.0, layout.dock.y + 20.0, true, true),
            Some(HitTarget::Dock(DockButton::Menu))
        );
        assert_eq!(
            layout.hit_test(layout.sprite.x + 55.0, layout.sprite.y + 60.0, true, true),
            Some(HitTarget::Sprite)
        );
    }

    #[test]
    fn fade_value_transitions_smoothly_between_targets() {
        let mut fade = FadeValue::new(0.0, 180.0, 220.0);
        assert_eq!(fade.opacity(), 0.0);
        assert!(!fade.is_animating());

        fade.set_target(1.0);
        assert!(fade.is_animating());
        assert!(fade.step(90.0));
        let mid = fade.opacity();
        assert!(mid > 0.4 && mid < 0.6, "expected smooth mid fade, got {mid}");

        assert!(fade.step(100.0));
        assert_eq!(fade.opacity(), 1.0);
        assert!(!fade.is_animating());

        fade.set_target(0.0);
        assert!(fade.step(220.0));
        assert_eq!(fade.opacity(), 0.0);
        assert!(!fade.is_animating());
    }

    #[test]
    fn renders_offscreen_pill_cjk_badge_gaze_and_dock_cleanly() {
        let root = temp_dir("render");
        let sheet = synthetic_v2_sheet(&root);
        let layout = UiLayout::compute(1.0);
        let mut surface = ImageSurface::create(Format::ARgb32, layout.win_w, layout.win_h).unwrap();

        // 1. Full overlay: CJK title + multi-session badge + hovered dock + gaze frame.
        {
            let cr = Context::new(&surface).unwrap();
            render_companion(
                &cr,
                &RenderModel {
                    sheet: &sheet,
                    layout: &layout,
                    sprite_frame: SpriteRenderFrame::Gaze(GazeDirection::from_sector(2)),
                    pixel_art: false,
                    pill_title: "洛琪希 — Complete milestone 3 with a very long title",
                    pill_subtitle: "Running command",
                    active_sessions: 2,
                    pill_opacity: 1.0,
                    dock_opacity: 1.0,
                    pill_hovered: true,
                    hovered_dock: Some(DockButton::VoiceRecord),
                    pressed_dock: None,
                    active_dock: Some(DockButton::QuickPrompt),
                },
            );
        }

        assert!(region_has_visible_pixels(&mut surface, layout.pill));
        assert!(region_has_visible_pixels(&mut surface, layout.sprite));
        assert!(region_has_visible_pixels(&mut surface, layout.dock));

        // 2. Hidden overlays (0.0 opacity): only sprite pixels remain.
        {
            let cr = Context::new(&surface).unwrap();
            render_companion(
                &cr,
                &RenderModel {
                    sheet: &sheet,
                    layout: &layout,
                    sprite_frame: SpriteRenderFrame::Animation {
                        state: AnimationState::Idle,
                        frame: 0,
                    },
                    pixel_art: true,
                    pill_title: "洛琪希",
                    pill_subtitle: "Idle",
                    active_sessions: 0,
                    pill_opacity: 0.0,
                    dock_opacity: 0.0,
                    pill_hovered: false,
                    hovered_dock: None,
                    pressed_dock: None,
                    active_dock: None,
                },
            );
        }

        assert!(!region_has_visible_pixels(&mut surface, layout.pill));
        assert!(region_has_visible_pixels(&mut surface, layout.sprite));
        assert!(!region_has_visible_pixels(&mut surface, layout.dock));

        let _ = fs::remove_dir_all(&root);
    }
}
