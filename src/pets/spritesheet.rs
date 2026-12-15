use std::path::Path;

use gtk::cairo::{Format, ImageSurface};
use image::{ImageReader, RgbaImage};

pub const CELL_WIDTH: u32 = 192;
pub const CELL_HEIGHT: u32 = 208;
pub const GRID_COLS: u32 = 8;
pub const V1_ROWS: u32 = 9;
pub const V2_ROWS: u32 = 11;

const HIT_BAND_HEIGHT: u32 = 8;
const HIT_BAND_PADDING: i32 = 2;
const ALPHA_THRESHOLD: u8 = 16;
const FRAME_DETECT_ALPHA_THRESHOLD: u8 = 8;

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
            Self::Idle | Self::Waving | Self::Waiting | Self::Review => 125, // 8 FPS
            Self::RunningRight
            | Self::RunningLeft
            | Self::Jumping
            | Self::Failed
            | Self::Running => 100, // 10 FPS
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

/// Decoded Codex spritesheet backed by a single premultiplied ARGB32 Cairo surface.
pub struct SpriteSheet {
    surface: ImageSurface,
    cols: u32,
    rows: u32,
    has_gaze: bool,
    row_frame_counts: Vec<u32>,
    row_hit_rects: Vec<Vec<HitRect>>,
}

impl SpriteSheet {
    /// Decode a `.webp` or `.png` spritesheet into a premultiplied ARGB32 Cairo surface,
    /// detect per-row frame counts, and extract per-row silhouette hit rectangles.
    pub fn load(path: &Path) -> Result<Self, String> {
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
            let count = detect_row_frame_count(&img, row, cols);
            let rects = extract_row_hit_rects(&img, row, count);
            row_frame_counts.push(count);
            row_hit_rects.push(rects);
        }

        let surface = rgba_to_cairo_surface(&img)?;
        drop(img);

        Ok(Self {
            surface,
            cols,
            rows,
            has_gaze: rows >= V2_ROWS,
            row_frame_counts,
            row_hit_rects,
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

    pub fn has_gaze(&self) -> bool {
        self.has_gaze
    }

    pub fn frame_count(&self, state: AnimationState) -> u32 {
        self.row_frame_counts
            .get(state.row() as usize)
            .copied()
            .unwrap_or(1)
            .max(1)
    }

    pub fn hit_rects(&self, state: AnimationState) -> &[HitRect] {
        self.row_hit_rects
            .get(state.row() as usize)
            .map(Vec::as_slice)
            .filter(|rects| !rects.is_empty())
            .unwrap_or(std::slice::from_ref(&FULL_CELL_RECT))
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

    fn read_self_rss_kb() -> Option<u64> {
        let raw = fs::read_to_string("/proc/self/statm").ok()?;
        let resident_pages: u64 = raw.split_whitespace().nth(1)?.parse().ok()?;
        Some(resident_pages * 4)
    }
}
