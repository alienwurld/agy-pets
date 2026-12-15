use gtk::cairo::{self, Context, Extend, Filter};

use crate::pets::spritesheet::{AnimationState, SpriteSheet, CELL_HEIGHT, CELL_WIDTH};

/// Paint a single scaled sprite frame onto a transparent Cairo surface.
pub fn draw_sprite_frame(
    cr: &Context,
    sheet: &SpriteSheet,
    state: AnimationState,
    frame: u32,
    scale: f64,
    pixel_art: bool,
) {
    // Clear previous frame completely so semi-transparent pixels never accumulate.
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = cr.paint();
    cr.set_operator(cairo::Operator::Over);

    let count = sheet.frame_count(state);
    let col = frame % count;
    let row = state.row().min(sheet.rows().saturating_sub(1));

    let _ = cr.save();
    cr.scale(scale, scale);
    cr.rectangle(0.0, 0.0, CELL_WIDTH as f64, CELL_HEIGHT as f64);
    cr.clip();

    let offset_x = -((col * CELL_WIDTH) as f64);
    let offset_y = -((row * CELL_HEIGHT) as f64);
    if cr.set_source_surface(sheet.surface(), offset_x, offset_y).is_ok() {
        let source = cr.source();
        source.set_filter(if pixel_art {
            Filter::Nearest
        } else {
            Filter::Good
        });
        source.set_extend(Extend::None);
        let _ = cr.paint();
    }

    let _ = cr.restore();
}
