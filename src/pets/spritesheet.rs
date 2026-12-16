use std::path::Path;

use gtk::cairo::{Format, ImageSurface};
use image::imageops::{crop_imm, resize, FilterType};
use image::{ImageReader, Rgba, RgbaImage};

pub const CELL_WIDTH: u32 = 192;
pub const CELL_HEIGHT: u32 = 208;
pub const GRID_COLS: u32 = 8;
pub const V1_ROWS: u32 = 9;
pub const V2_ROWS: u32 = 11;

const HIT_BAND_HEIGHT: u32 = 8;
const HIT_BAND_PADDING: i32 = 2;
const ALPHA_THRESHOLD: u8 = 16;
const FRAME_DETECT_ALPHA_THRESHOLD: u8 = 8;
const DOWNSCALE_SHARPEN_AMOUNT: f64 = 0.55;

/// Sprite sheet animation rows (rows 0–8 common to v1 and v2 Codex layouts).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AnimationState {
    Idle,
    RunningRight,
    RunningLeft,
    Waving,
    Jumping,
    Failed,
    Waiting,
    Running,
    Review,
}

const ALL_STATES: [AnimationState; 9] = [
    AnimationState::Idle,
    AnimationState::RunningRight,
    AnimationState::RunningLeft,
    AnimationState::Waving,
    AnimationState::Jumping,
    AnimationState::Failed,
    AnimationState::Waiting,
    AnimationState::Running,
    AnimationState::Review,
];

impl AnimationState {
    pub fn all() -> &'static [Self] {
        &ALL_STATES
    }

    pub fn row(self) -> u32 {
        match self {
            Self::Idle => 0,
            Self::RunningRight => 1,
            Self::RunningLeft => 2,
            Self::Waving => 3,
            Self::Jumping => 4,
            Self::Failed => 5,
            Self::Waiting => 6,
            Self::Running => 7,
            Self::Review => 8,
        }
    }

    pub fn from_row(row: u32) -> Option<Self> {
        match row {
            0 => Some(Self::Idle),
            1 => Some(Self::RunningRight),
            2 => Some(Self::RunningLeft),
            3 => Some(Self::Waving),
            4 => Some(Self::Jumping),
            5 => Some(Self::Failed),
            6 => Some(Self::Waiting),
            7 => Some(Self::Running),
            8 => Some(Self::Review),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::RunningRight => "running-right",
            Self::RunningLeft => "running-left",
            Self::Waving => "waving",
            Self::Jumping => "jumping",
            Self::Failed => "failed",
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Review => "review",
        }
    }

    pub fn default_frames(self) -> u32 {
        match self {
            Self::Idle => 6,
            Self::RunningRight => 8,
            Self::RunningLeft => 8,
            Self::Waving => 4,
            Self::Jumping => 5,
            Self::Failed => 8,
            Self::Waiting => 6,
            Self::Running => 6,
            Self::Review => 6,
        }
    }

    pub fn frame_interval_ms(self) -> u64 {
        match self {
            Self::Idle | Self::Waiting | Self::Review => 105, // ~9.5 FPS
            Self::Waving | Self::Failed => 95,                // ~10.5 FPS
            Self::RunningRight | Self::RunningLeft | Self::Jumping | Self::Running => 80, // 12.5 FPS
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "running-right" | "running_right" => Some(Self::RunningRight),
            "running-left" | "running_left" => Some(Self::RunningLeft),
            "waving" | "wave" => Some(Self::Waving),
            "jumping" | "jump" => Some(Self::Jumping),
            "failed" | "fail" | "error" => Some(Self::Failed),
            "waiting" | "wait" => Some(Self::Waiting),
            "running" | "working" => Some(Self::Running),
            "review" | "reviewing" => Some(Self::Review),
            _ => None,
        }
    }
}

/// Clickable silhouette band rectangle in unscaled cell coordinates (`192 × 208`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct HitRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

const FULL_CELL_RECT: HitRect = HitRect {
    x: 0,
    y: 0,
    width: CELL_WIDTH as i32,
    height: CELL_HEIGHT as i32,
};

/// Normalization transform aligning a v2 gaze row's scale and anchor to the idle sprite.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GazeRowTransform {
    pub scale: f64,
    pub src_cx: f64,
    pub src_bottom: f64,
    pub dst_cx: f64,
    pub dst_bottom: f64,
}

impl GazeRowTransform {
    pub const fn identity() -> Self {
        let cx = (CELL_WIDTH as f64) * 0.5;
        let bottom = CELL_HEIGHT as f64;
        Self {
            scale: 1.0,
            src_cx: cx,
            src_bottom: bottom,
            dst_cx: cx,
            dst_bottom: bottom,
        }
    }
}

/// Decoded Codex spritesheet backed by a single premultiplied ARGB32 Cairo surface.
pub struct SpriteSheet {
    surface: ImageSurface,
    cols: u32,
    rows: u32,
    cell_width: u32,
    cell_height: u32,
    has_gaze: bool,
    row_frame_counts: Vec<u32>,
    row_hit_rects: Vec<Vec<HitRect>>,
    stable_hit_rects: Vec<HitRect>,
    gaze_transforms: [GazeRowTransform; 2],
}

impl SpriteSheet {
    /// Decode a `.webp` or `.png` spritesheet at native `192 × 208` cell resolution.
    #[allow(dead_code)]
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_scaled(path, CELL_WIDTH, CELL_HEIGHT, false)
    }

    /// Decode a `.webp` or `.png` spritesheet, pre-scaling non-empty cells once into a crisp
    /// premultiplied ARGB32 Cairo surface with baked v2 gaze normalization.
    pub fn load_scaled(
        path: &Path,
        target_cell_w: u32,
        target_cell_h: u32,
        pixel_art: bool,
    ) -> Result<Self, String> {
        let reader = ImageReader::open(path)
            .map_err(|e| format!("failed to open {}: {e}", path.display()))?
            .with_guessed_format()
            .map_err(|e| format!("failed to inspect image {}: {e}", path.display()))?;

        let img = reader
            .decode()
            .map_err(|e| format!("failed to decode {}: {e}", path.display()))?
            .to_rgba8();

        let cols = img.width() / CELL_WIDTH;
        let rows = img.height() / CELL_HEIGHT;
        if cols == 0 || rows == 0 {
            return Err(format!(
                "spritesheet {} is too small ({}x{}, expected at least {}x{})",
                path.display(),
                img.width(),
                img.height(),
                CELL_WIDTH,
                CELL_HEIGHT
            ));
        }

        let anim_rows = rows.min(V1_ROWS);
        let mut row_frame_counts = Vec::with_capacity(anim_rows as usize);
        let mut row_hit_rects = Vec::with_capacity(anim_rows as usize);

        for row in 0..anim_rows {
            let detected = detect_row_frame_count(&img, row, cols);
            let count = AnimationState::from_row(row)
                .map(|st| detected.min(st.default_frames()))
                .unwrap_or(detected)
                .max(1);
            let rects = extract_row_hit_rects(&img, row, count);
            row_frame_counts.push(count);
            row_hit_rects.push(rects);
        }

        let idle_frames = row_frame_counts.first().copied().unwrap_or(1);
        let (_, gaze_transforms) = compute_gaze_normalization(&img, cols, rows, idle_frames);
        let stable_hit_rects = extract_unified_hit_rects(&img, anim_rows, &row_frame_counts);
        let has_gaze = rows >= V2_ROWS;

        let dst_cw = target_cell_w.max(1);
        let dst_ch = target_cell_h.max(1);
        let surface = build_scaled_cairo_surface(
            &img,
            cols,
            rows,
            has_gaze,
            &gaze_transforms,
            dst_cw,
            dst_ch,
            pixel_art,
        )?;
        drop(img);

        Ok(Self {
            surface,
            cols,
            rows,
            cell_width: dst_cw,
            cell_height: dst_ch,
            has_gaze,
            row_frame_counts,
            row_hit_rects,
            stable_hit_rects,
            gaze_transforms,
        })
    }

    pub fn surface(&self) -> &ImageSurface {
        &self.surface
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn cell_width(&self) -> u32 {
        self.cell_width
    }

    pub fn cell_height(&self) -> u32 {
        self.cell_height
    }

    pub fn has_gaze(&self) -> bool {
        self.has_gaze
    }

    #[allow(dead_code)]
    pub fn gaze_transform(&self, row: u32) -> GazeRowTransform {
        if self.has_gaze && (row == V1_ROWS || row == V1_ROWS + 1) {
            self.gaze_transforms[(row - V1_ROWS) as usize]
        } else {
            GazeRowTransform::identity()
        }
    }

    pub fn frame_count(&self, state: AnimationState) -> u32 {
        self.row_frame_counts
            .get(state.row() as usize)
            .copied()
            .unwrap_or(1)
            .max(1)
    }

    #[allow(dead_code)]
    pub fn hit_rects(&self, state: AnimationState) -> &[HitRect] {
        self.row_hit_rects
            .get(state.row() as usize)
            .map(Vec::as_slice)
            .filter(|rects| !rects.is_empty())
            .unwrap_or(std::slice::from_ref(&FULL_CELL_RECT))
    }

    /// Unified silhouette hit rectangles across all animation states so X11 input shapes
    /// remain invariant during hover transitions and never cause enter/leave oscillation.
    pub fn stable_hit_rects(&self) -> &[HitRect] {
        if self.stable_hit_rects.is_empty() {
            std::slice::from_ref(&FULL_CELL_RECT)
        } else {
            &self.stable_hit_rects
        }
    }

    pub fn layout_label(&self) -> String {
        if self.cols == GRID_COLS && self.rows == V2_ROWS {
            format!("v2 ({}x{})", self.cols, self.rows)
        } else if self.cols == GRID_COLS && self.rows == V1_ROWS {
            format!("v1 ({}x{})", self.cols, self.rows)
        } else {
            format!("custom ({}x{})", self.cols, self.rows)
        }
    }
}

fn cell_opaque_bbox(img: &RgbaImage, col: u32, row: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = col * CELL_WIDTH;
    let y0 = row * CELL_HEIGHT;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for dy in 0..CELL_HEIGHT {
        let y = y0 + dy;
        for dx in 0..CELL_WIDTH {
            if img.get_pixel(x0 + dx, y)[3] >= ALPHA_THRESHOLD {
                min_x = min_x.min(dx);
                min_y = min_y.min(dy);
                max_x = max_x.max(dx + 1);
                max_y = max_y.max(dy + 1);
                found = true;
            }
        }
    }

    found.then_some((min_x, min_y, max_x, max_y))
}

fn median_f64(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    Some(values[values.len() / 2])
}

fn row_bbox_medians(img: &RgbaImage, row: u32, frame_count: u32) -> Option<(f64, f64, f64, f64)> {
    let mut widths = Vec::new();
    let mut heights = Vec::new();
    let mut bottoms = Vec::new();
    let mut cxs = Vec::new();

    for col in 0..frame_count {
        if let Some((x0, y0, x1, y1)) = cell_opaque_bbox(img, col, row) {
            widths.push((x1 - x0) as f64);
            heights.push((y1 - y0) as f64);
            bottoms.push(y1 as f64);
            cxs.push((x0 + x1) as f64 * 0.5);
        }
    }

    Some((
        median_f64(&mut widths)?,
        median_f64(&mut heights)?,
        median_f64(&mut bottoms)?,
        median_f64(&mut cxs)?,
    ))
}

#[allow(clippy::type_complexity)]
fn compute_gaze_normalization(
    img: &RgbaImage,
    cols: u32,
    rows: u32,
    idle_frames: u32,
) -> (Option<(f64, f64, f64)>, [GazeRowTransform; 2]) {
    let mut transforms = [GazeRowTransform::identity(), GazeRowTransform::identity()];
    let Some((_, ref_h, ref_bottom, ref_cx)) = row_bbox_medians(img, 0, idle_frames) else {
        return (None, transforms);
    };
    let idle_metrics = Some((ref_h, ref_bottom, ref_cx));

    if rows < V2_ROWS || ref_h <= 0.0 {
        return (idle_metrics, transforms);
    }

    for (idx, row) in [V1_ROWS, V1_ROWS + 1].into_iter().enumerate() {
        let Some((med_w, med_h, med_bottom, med_cx)) = row_bbox_medians(img, row, cols) else {
            continue;
        };
        if med_h <= 0.0 {
            continue;
        }

        let mut scale = if med_h < ref_h * 0.85 {
            ((ref_h * 0.96) / med_h).clamp(1.0, 1.5)
        } else {
            1.0
        };
        if med_w > 0.0 {
            let max_width_scale = ((CELL_WIDTH as f64 - 8.0) / med_w).max(1.0);
            scale = scale.min(max_width_scale);
        }

        let dst_cx = if (med_cx - ref_cx).abs() <= 16.0 {
            ref_cx
        } else {
            med_cx
        };

        transforms[idx] = GazeRowTransform {
            scale,
            src_cx: med_cx,
            src_bottom: med_bottom,
            dst_cx,
            dst_bottom: ref_bottom,
        };
    }

    (idle_metrics, transforms)
}

fn detect_row_frame_count(img: &RgbaImage, row: u32, cols: u32) -> u32 {
    let mut count = 0;
    for col in 0..cols {
        if cell_has_visible_pixels(img, col, row) {
            count += 1;
        } else {
            break;
        }
    }
    count.max(1)
}

fn cell_has_visible_pixels(img: &RgbaImage, col: u32, row: u32) -> bool {
    let x0 = col * CELL_WIDTH;
    let y0 = row * CELL_HEIGHT;
    for y in y0..y0 + CELL_HEIGHT {
        for x in x0..x0 + CELL_WIDTH {
            if img.get_pixel(x, y)[3] >= FRAME_DETECT_ALPHA_THRESHOLD {
                return true;
            }
        }
    }
    false
}

fn extract_row_hit_rects(img: &RgbaImage, row: u32, frame_count: u32) -> Vec<HitRect> {
    let mut rects: Vec<HitRect> = Vec::new();
    let y_base = row * CELL_HEIGHT;

    let mut band_y = 0;
    while band_y < CELL_HEIGHT {
        let band_h = HIT_BAND_HEIGHT.min(CELL_HEIGHT - band_y);
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        let mut found = false;

        for frame in 0..frame_count {
            let x_base = frame * CELL_WIDTH;
            for dy in 0..band_h {
                let y = y_base + band_y + dy;
                for dx in 0..CELL_WIDTH {
                    let alpha = img.get_pixel(x_base + dx, y)[3];
                    if alpha >= ALPHA_THRESHOLD {
                        min_x = min_x.min(dx);
                        max_x = max_x.max(dx);
                        found = true;
                    }
                }
            }
        }

        if found {
            let x = (min_x as i32 - HIT_BAND_PADDING).max(0);
            let right = (max_x as i32 + 1 + HIT_BAND_PADDING).min(CELL_WIDTH as i32);
            let width = right - x;
            let y = band_y as i32;
            let height = band_h as i32;

            if let Some(prev) = rects.last_mut() {
                if prev.x == x && prev.width == width && prev.y + prev.height == y {
                    prev.height += height;
                    band_y += HIT_BAND_HEIGHT;
                    continue;
                }
            }

            rects.push(HitRect {
                x,
                y,
                width,
                height,
            });
        }

        band_y += HIT_BAND_HEIGHT;
    }

    if rects.is_empty() {
        rects.push(FULL_CELL_RECT);
    }
    rects
}

fn extract_unified_hit_rects(
    img: &RgbaImage,
    anim_rows: u32,
    row_frame_counts: &[u32],
) -> Vec<HitRect> {
    let mut rects: Vec<HitRect> = Vec::new();
    let mut band_y = 0;
    while band_y < CELL_HEIGHT {
        let band_h = HIT_BAND_HEIGHT.min(CELL_HEIGHT - band_y);
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        let mut found = false;

        for row in 0..anim_rows {
            let y_base = row * CELL_HEIGHT;
            let frame_count = row_frame_counts.get(row as usize).copied().unwrap_or(1);
            for frame in 0..frame_count {
                let x_base = frame * CELL_WIDTH;
                for dy in 0..band_h {
                    let y = y_base + band_y + dy;
                    for dx in 0..CELL_WIDTH {
                        let alpha = img.get_pixel(x_base + dx, y)[3];
                        if alpha >= ALPHA_THRESHOLD {
                            min_x = min_x.min(dx);
                            max_x = max_x.max(dx);
                            found = true;
                        }
                    }
                }
            }
        }

        if found {
            let x = (min_x as i32 - HIT_BAND_PADDING).max(0);
            let right = (max_x as i32 + 1 + HIT_BAND_PADDING).min(CELL_WIDTH as i32);
            let width = right - x;
            let y = band_y as i32;
            let height = band_h as i32;

            if let Some(prev) = rects.last_mut() {
                if prev.x == x && prev.width == width && prev.y + prev.height == y {
                    prev.height += height;
                    band_y += HIT_BAND_HEIGHT;
                    continue;
                }
            }

            rects.push(HitRect {
                x,
                y,
                width,
                height,
            });
        }

        band_y += HIT_BAND_HEIGHT;
    }

    if rects.is_empty() {
        rects.push(FULL_CELL_RECT);
    }
    rects
}

#[inline]
pub(crate) fn rgba_to_premultiplied_argb32(r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 0 {
        0
    } else if a == 255 {
        (0xffu32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    } else {
        let a32 = a as u32;
        let r_pre = (r as u32 * a32 + 127) / 255;
        let g_pre = (g as u32 * a32 + 127) / 255;
        let b_pre = (b as u32 * a32 + 127) / 255;
        (a32 << 24) | (r_pre << 16) | (g_pre << 8) | b_pre
    }
}

#[allow(clippy::too_many_arguments)]
fn build_scaled_cairo_surface(
    img: &RgbaImage,
    cols: u32,
    rows: u32,
    has_gaze: bool,
    gaze_transforms: &[GazeRowTransform; 2],
    dst_cw: u32,
    dst_ch: u32,
    pixel_art: bool,
) -> Result<ImageSurface, String> {
    let surf_w = i32::try_from(cols * dst_cw)
        .map_err(|_| format!("scaled surface width {} exceeds i32", cols * dst_cw))?;
    let surf_h = i32::try_from(rows * dst_ch)
        .map_err(|_| format!("scaled surface height {} exceeds i32", rows * dst_ch))?;

    let mut surface = ImageSurface::create(Format::ARgb32, surf_w, surf_h)
        .map_err(|e| format!("failed to create Cairo ImageSurface ({surf_w}x{surf_h}): {e}"))?;
    let stride = usize::try_from(surface.stride())
        .map_err(|_| "invalid negative Cairo surface stride".to_string())?;

    let filter = if pixel_art && dst_ch >= CELL_HEIGHT {
        FilterType::Nearest
    } else {
        FilterType::Lanczos3
    };
    let should_sharpen = dst_ch < CELL_HEIGHT && matches!(filter, FilterType::Lanczos3);

    {
        let mut dst = surface
            .data()
            .map_err(|e| format!("failed to map Cairo surface data: {e}"))?;

        for row in 0..rows {
            let gaze_tf = if has_gaze && (row == V1_ROWS || row == V1_ROWS + 1) {
                let tf = gaze_transforms[(row - V1_ROWS) as usize];
                let non_identity = (tf.scale - 1.0).abs() > 1e-4
                    || (tf.dst_cx - tf.src_cx).abs() > 0.5
                    || (tf.dst_bottom - tf.src_bottom).abs() > 0.5;
                non_identity.then_some(tf)
            } else {
                None
            };

            for col in 0..cols {
                if !cell_has_visible_pixels(img, col, row) {
                    continue;
                }

                let sub = crop_imm(img, col * CELL_WIDTH, row * CELL_HEIGHT, CELL_WIDTH, CELL_HEIGHT);
                let mut cell_img = if let Some(tf) = gaze_tf {
                    scale_gaze_cell(&sub.to_image(), tf, dst_cw, dst_ch, filter)
                } else if dst_cw == CELL_WIDTH && dst_ch == CELL_HEIGHT {
                    sub.to_image()
                } else {
                    resize(&*sub, dst_cw, dst_ch, filter)
                };

                if should_sharpen {
                    sharpen_cell_rgb(&mut cell_img, DOWNSCALE_SHARPEN_AMOUNT);
                }

                blit_rgba_cell_to_argb32(&cell_img, &mut dst, stride, col * dst_cw, row * dst_ch);
            }
        }
    }

    Ok(surface)
}

fn scale_gaze_cell(
    src_cell: &RgbaImage,
    tf: GazeRowTransform,
    dst_cw: u32,
    dst_ch: u32,
    filter: FilterType,
) -> RgbaImage {
    let sx = (dst_cw as f64) / (CELL_WIDTH as f64);
    let sy = (dst_ch as f64) / (CELL_HEIGHT as f64);
    let sw = ((CELL_WIDTH as f64) * tf.scale * sx).round().max(1.0) as u32;
    let sh = ((CELL_HEIGHT as f64) * tf.scale * sy).round().max(1.0) as u32;
    let resized = resize(src_cell, sw, sh, filter);

    let ox = (tf.dst_cx * sx - tf.src_cx * tf.scale * sx).round() as i32;
    let oy = (tf.dst_bottom * sy - tf.src_bottom * tf.scale * sy).round() as i32;

    let mut out = RgbaImage::new(dst_cw, dst_ch);
    let dst_w_i = dst_cw as i32;
    let dst_h_i = dst_ch as i32;

    for ry in 0..sh {
        let dy = oy + ry as i32;
        if dy < 0 || dy >= dst_h_i {
            continue;
        }
        for rx in 0..sw {
            let dx = ox + rx as i32;
            if dx < 0 || dx >= dst_w_i {
                continue;
            }
            let px = *resized.get_pixel(rx, ry);
            if px[3] > 0 {
                out.put_pixel(dx as u32, dy as u32, px);
            }
        }
    }
    out
}

/// Alpha-aware 4-neighbor RGB unsharp pass: sharpens interior details without dark edge halos.
fn sharpen_cell_rgb(cell: &mut RgbaImage, amount: f64) {
    let w = cell.width();
    let h = cell.height();
    if w < 2 || h < 2 || amount <= 0.0 {
        return;
    }
    let src = cell.clone();

    for y in 0..h {
        for x in 0..w {
            let [r, g, b, a] = src.get_pixel(x, y).0;
            if a < 32 {
                continue;
            }

            let mut sr = 0.0;
            let mut sg = 0.0;
            let mut sb = 0.0;
            let mut sw = 0.0;

            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0 && nx < w as i32 && ny >= 0 && ny < h as i32 {
                    let [nr, ng, nb, na] = src.get_pixel(nx as u32, ny as u32).0;
                    if na >= 32 {
                        let wt = (na as f64) / 255.0;
                        sr += (nr as f64) * wt;
                        sg += (ng as f64) * wt;
                        sb += (nb as f64) * wt;
                        sw += wt;
                    }
                }
            }

            if sw > 0.0 {
                let ar = sr / sw;
                let ag = sg / sw;
                let ab = sb / sw;
                let nr = (r as f64 + amount * (r as f64 - ar)).round().clamp(0.0, 255.0) as u8;
                let ng = (g as f64 + amount * (g as f64 - ag)).round().clamp(0.0, 255.0) as u8;
                let nb = (b as f64 + amount * (b as f64 - ab)).round().clamp(0.0, 255.0) as u8;
                cell.put_pixel(x, y, Rgba([nr, ng, nb, a]));
            }
        }
    }
}

fn blit_rgba_cell_to_argb32(cell: &RgbaImage, dst: &mut [u8], stride: usize, dst_x: u32, dst_y: u32) {
    let cw = cell.width() as usize;
    let ch = cell.height() as usize;
    let raw = cell.as_raw();
    let dx0 = dst_x as usize;
    let dy0 = dst_y as usize;

    for y in 0..ch {
        let src_row = &raw[y * cw * 4..(y + 1) * cw * 4];
        let dst_row = &mut dst[(dy0 + y) * stride..];
        for x in 0..cw {
            let soff = x * 4;
            let doff = (dx0 + x) * 4;
            let argb = rgba_to_premultiplied_argb32(
                src_row[soff],
                src_row[soff + 1],
                src_row[soff + 2],
                src_row[soff + 3],
            );
            dst_row[doff..doff + 4].copy_from_slice(&argb.to_ne_bytes());
        }
    }
}

#[cfg(test)]
fn rgba_to_cairo_surface(img: &RgbaImage) -> Result<ImageSurface, String> {
    let width = i32::try_from(img.width())
        .map_err(|_| format!("image width {} exceeds i32", img.width()))?;
    let height = i32::try_from(img.height())
        .map_err(|_| format!("image height {} exceeds i32", img.height()))?;

    let mut surface = ImageSurface::create(Format::ARgb32, width, height)
        .map_err(|e| format!("failed to create Cairo ImageSurface ({width}x{height}): {e}"))?;

    let stride = usize::try_from(surface.stride())
        .map_err(|_| "invalid negative Cairo surface stride".to_string())?;
    let w = img.width() as usize;
    let h = img.height() as usize;
    let src = img.as_raw();

    {
        let mut dst = surface
            .data()
            .map_err(|e| format!("failed to map Cairo surface data: {e}"))?;
        for y in 0..h {
            let src_row = &src[y * w * 4..(y + 1) * w * 4];
            let dst_row = &mut dst[y * stride..y * stride + w * 4];
            for x in 0..w {
                let off = x * 4;
                let argb = rgba_to_premultiplied_argb32(
                    src_row[off],
                    src_row[off + 1],
                    src_row[off + 2],
                    src_row[off + 3],
                );
                dst_row[off..off + 4].copy_from_slice(&argb.to_ne_bytes());
            }
        }
    }

    Ok(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-sheet-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn fill_cell_box(img: &mut RgbaImage, col: u32, row: u32, x0: u32, y0: u32, x1: u32, y1: u32) {
        let base_x = col * CELL_WIDTH;
        let base_y = row * CELL_HEIGHT;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(base_x + x, base_y + y, Rgba([200, 100, 50, 255]));
            }
        }
    }

    fn build_synthetic_sheet(rows: u32) -> RgbaImage {
        let mut img = RgbaImage::new(GRID_COLS * CELL_WIDTH, rows * CELL_HEIGHT);
        // Row 0 (Idle): 6 frames, centered box [60..132, 40..190]
        for col in 0..6 {
            fill_cell_box(&mut img, col, 0, 60, 40, 132, 190);
        }
        // Row 3 (Waving): 4 frames
        for col in 0..4 {
            fill_cell_box(&mut img, col, 3, 50, 50, 140, 180);
        }
        // Row 4 (Jumping): 5 frames
        for col in 0..5 {
            fill_cell_box(&mut img, col, 4, 70, 20, 120, 160);
        }
        img
    }

    #[test]
    fn premultiplied_argb32_math() {
        assert_eq!(rgba_to_premultiplied_argb32(255, 128, 64, 0), 0x0000_0000);
        assert_eq!(rgba_to_premultiplied_argb32(255, 128, 64, 255), 0xffff_8040);
        assert_eq!(rgba_to_premultiplied_argb32(255, 0, 0, 128), 0x8080_0000);
        assert_eq!(rgba_to_premultiplied_argb32(200, 100, 50, 128), 0x8064_3219);
    }

    #[test]
    fn loads_v1_png_and_v2_webp_grids_with_frame_counts_and_hit_rects() {
        let root = temp_dir("grids");

        // v1 (8x9) PNG
        let v1_path = root.join("v1.png");
        build_synthetic_sheet(V1_ROWS)
            .save_with_format(&v1_path, ImageFormat::Png)
            .unwrap();
        let v1 = SpriteSheet::load(&v1_path).unwrap();
        assert_eq!(v1.cols(), 8);
        assert_eq!(v1.rows(), 9);
        assert!(!v1.has_gaze());
        assert_eq!(v1.frame_count(AnimationState::Idle), 6);
        assert_eq!(v1.frame_count(AnimationState::Waving), 4);
        assert_eq!(v1.frame_count(AnimationState::Jumping), 5);
        assert_eq!(v1.frame_count(AnimationState::Running), 1); // empty row falls back to 1

        // v2 (8x11) WebP
        let v2_path = root.join("v2.webp");
        build_synthetic_sheet(V2_ROWS)
            .save_with_format(&v2_path, ImageFormat::WebP)
            .unwrap();
        let v2 = SpriteSheet::load(&v2_path).unwrap();
        assert_eq!(v2.cols(), 8);
        assert_eq!(v2.rows(), 11);
        assert!(v2.has_gaze());
        assert_eq!(v2.frame_count(AnimationState::Idle), 6);

        // Verify silhouette hit rects cover opaque pixels and leave transparent margins click-through.
        let idle_rects = v2.hit_rects(AnimationState::Idle);
        let contains_pt = |px: i32, py: i32| {
            idle_rects
                .iter()
                .any(|r| px >= r.x && px < r.x + r.width && py >= r.y && py < r.y + r.height)
        };
        assert!(contains_pt(96, 100), "center of sprite should be clickable");
        assert!(!contains_pt(10, 10), "top-left transparent padding should be click-through");
        assert!(!contains_pt(180, 100), "right transparent margin should be click-through");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn animation_state_lookup_and_cairo_surface_pixels() {
        assert_eq!(AnimationState::from_name("idle"), Some(AnimationState::Idle));
        assert_eq!(
            AnimationState::from_name("Running_Right"),
            Some(AnimationState::RunningRight)
        );
        assert_eq!(AnimationState::from_name("unknown"), None);

        let mut img = RgbaImage::new(CELL_WIDTH, CELL_HEIGHT);
        img.put_pixel(5, 7, Rgba([255, 0, 0, 128]));
        let mut surface = rgba_to_cairo_surface(&img).unwrap();
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let off = 7 * stride + 5 * 4;
        let pixel = u32::from_ne_bytes(data[off..off + 4].try_into().unwrap());
        assert_eq!(pixel, 0x8080_0000);
    }

    #[test]
    fn replacing_spritesheet_drops_cairo_surface_without_leaking_memory() {
        let root = temp_dir("swap-mem");
        let v1_path = root.join("v1.png");
        let v2_path = root.join("v2.png");
        build_synthetic_sheet(V1_ROWS)
            .save_with_format(&v1_path, ImageFormat::Png)
            .unwrap();
        build_synthetic_sheet(V2_ROWS)
            .save_with_format(&v2_path, ImageFormat::Png)
            .unwrap();

        let mut active = SpriteSheet::load(&v2_path).unwrap();
        assert_eq!(active.cols(), GRID_COLS);
        let baseline_rss_kb = read_self_rss_kb();

        // Swap across v1 and v2 sheets 20 times (~250 MB cumulative if surfaces leaked).
        for idx in 0..20 {
            let next_path = if idx % 2 == 0 { &v1_path } else { &v2_path };
            active = SpriteSheet::load(next_path).unwrap();
            assert_eq!(active.cols(), GRID_COLS);
        }

        let final_rss_kb = read_self_rss_kb();
        if let (Some(before), Some(after)) = (baseline_rss_kb, final_rss_kb) {
            let growth_kb = after.saturating_sub(before);
            assert!(
                growth_kb < 32 * 1024,
                "expected flat RSS across 20 sheet swaps, grew by {growth_kb} KiB"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn caps_extra_idle_cell_and_normalizes_shrunk_gaze_row() {
        let root = temp_dir("gaze-norm");
        let mut img = build_synthetic_sheet(V2_ROWS);
        // Add a 7th trailing non-loop cell in Row 0 (C6) like v2 Codex sheets.
        fill_cell_box(&mut img, 6, 0, 70, 40, 122, 190);
        // Row 9 (gaze 0..7): same height (150px) as idle, slightly shifted cx.
        for col in 0..GRID_COLS {
            fill_cell_box(&mut img, col, 9, 65, 40, 137, 190);
        }
        // Row 10 (gaze 8..15): shrunk height (100px vs 150px idle).
        for col in 0..GRID_COLS {
            fill_cell_box(&mut img, col, 10, 70, 90, 130, 190);
        }

        let path = root.join("v2_norm.png");
        img.save_with_format(&path, ImageFormat::Png).unwrap();
        let sheet = SpriteSheet::load(&path).unwrap();

        assert_eq!(sheet.frame_count(AnimationState::Idle), 6);
        let tf9 = sheet.gaze_transform(9);
        assert_eq!(tf9.scale, 1.0);
        assert_eq!(tf9.dst_cx, 96.0);

        let tf10 = sheet.gaze_transform(10);
        assert!(tf10.scale > 1.2, "expected upscaled row 10, got {}", tf10.scale);
        assert_eq!(tf10.dst_cx, 96.0);
        assert_eq!(tf10.dst_bottom, 190.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_gemini_tan_spritesheet_loads_all_v2_rows_and_scales_cleanly() {
        let sheet_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pets/gemini-tan/spritesheet.png");
        assert!(
            sheet_path.is_file(),
            "missing bundled spritesheet at {}",
            sheet_path.display()
        );

        let sheet = SpriteSheet::load(&sheet_path).unwrap();
        assert_eq!(sheet.cols(), GRID_COLS);
        assert_eq!(sheet.rows(), V2_ROWS);
        assert!(sheet.has_gaze());

        let expected_frames = [
            (AnimationState::Idle, 6),
            (AnimationState::RunningRight, 8),
            (AnimationState::RunningLeft, 8),
            (AnimationState::Waving, 4),
            (AnimationState::Jumping, 5),
            (AnimationState::Failed, 8),
            (AnimationState::Waiting, 6),
            (AnimationState::Running, 6),
            (AnimationState::Review, 6),
        ];
        for (state, count) in expected_frames {
            assert_eq!(
                sheet.frame_count(state),
                count,
                "unexpected frame count for {}",
                state.name()
            );
        }

        let scaled = SpriteSheet::load_scaled(&sheet_path, 111, 120, false).unwrap();
        assert_eq!(scaled.cell_width(), 111);
        assert_eq!(scaled.cell_height(), 120);
        assert_eq!(scaled.surface().width(), (GRID_COLS * 111) as i32);
        assert_eq!(scaled.surface().height(), (V2_ROWS * 120) as i32);
    }

    #[test]
    fn bundled_gemini_tan_stable_hit_rects_cover_body_and_stay_click_through_outside() {
        let sheet_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pets/gemini-tan/spritesheet.png");
        assert!(
            sheet_path.is_file(),
            "missing bundled spritesheet at {}",
            sheet_path.display()
        );

        let sheet = SpriteSheet::load(&sheet_path).unwrap();
        let stable = sheet.stable_hit_rects();
        let contains_pt = |px: i32, py: i32| {
            stable
                .iter()
                .any(|r| px >= r.x && px < r.x + r.width && py >= r.y && py < r.y + r.height)
        };
        assert!(contains_pt(96, 104), "Body center must be in unified hit rects");
        assert!(contains_pt(96, 50), "Head must be in unified hit rects");
        assert!(!contains_pt(2, 2), "Outer top-left corner must remain click-through");
        assert!(!contains_pt(188, 100), "Outer right margin must remain click-through");
    }

    fn read_self_rss_kb() -> Option<u64> {
        let raw = fs::read_to_string("/proc/self/statm").ok()?;
        let resident_pages: u64 = raw.split_whitespace().nth(1)?.parse().ok()?;
        Some(resident_pages * 4)
    }
}
