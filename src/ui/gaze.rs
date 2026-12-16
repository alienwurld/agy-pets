use std::f64::consts::{PI, TAU};
use std::time::{Duration, Instant};

use crate::pets::spritesheet::V1_ROWS;

pub const GAZE_SECTORS: u32 = 16;
pub const GAZE_MIN_RADIUS_PX: f64 = 24.0;
pub const GAZE_MAX_RADIUS_PX: f64 = 340.0;
pub const GAZE_HYSTERESIS_RAD: f64 = 0.045;
pub const GAZE_IDLE_RELEASE: Duration = Duration::from_millis(1400);

const SECTOR_STEP_RAD: f64 = TAU / (GAZE_SECTORS as f64);
const GAZE_SMOOTH_SPEED: f64 = 16.0;

/// Discrete 16-direction cursor gaze sector for v2 (11-row) spritesheets.
/// Sector `0` points North (up) and increases clockwise in 22.5° steps through sector `15` (NNW).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GazeDirection(u8);

impl GazeDirection {
    /// Construct from a sector index modulo 16.
    pub fn from_sector(sector: u32) -> Self {
        Self((sector % GAZE_SECTORS) as u8)
    }

    #[allow(dead_code)]
    pub fn sector(self) -> u32 {
        self.0 as u32
    }

    /// Spritesheet row (`9` for sectors 0..=7, `10` for sectors 8..=15).
    pub fn row(self) -> u32 {
        V1_ROWS + (self.0 as u32 / 8)
    }

    /// Spritesheet column (`0..=7`).
    pub fn col(self) -> u32 {
        self.0 as u32 % 8
    }

    /// Map a clockwise angle in radians (`0` = North) to the nearest sector.
    pub fn from_angle(angle: f64) -> Self {
        if !angle.is_finite() {
            return Self(0);
        }
        let norm = angle.rem_euclid(TAU);
        let sector = ((norm / SECTOR_STEP_RAD).round() as u32) % GAZE_SECTORS;
        Self::from_sector(sector)
    }

    /// Map a clockwise angle with angular hysteresis around `previous`.
    pub fn from_angle_with_hysteresis(angle: f64, previous: Option<Self>) -> Self {
        let Some(prev) = previous else {
            return Self::from_angle(angle);
        };
        if !angle.is_finite() {
            return prev;
        }
        let norm = angle.rem_euclid(TAU);
        let prev_center = (prev.0 as f64) * SECTOR_STEP_RAD;
        let diff = (norm - prev_center + PI).rem_euclid(TAU) - PI;

        if diff.abs() <= (SECTOR_STEP_RAD * 0.5) + GAZE_HYSTERESIS_RAD {
            prev
        } else {
            Self::from_angle(norm)
        }
    }

    /// Map a pointer delta `(dx, dy)` relative to the sprite gaze anchor to the nearest sector.
    #[allow(dead_code)]
    pub fn from_delta(dx: f64, dy: f64) -> Self {
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return Self(0);
        }
        // `atan2(dx, -dy)` measures clockwise from North (dx = 0, dy < 0 -> angle 0).
        Self::from_angle(dx.atan2(-dy))
    }

    /// Map `(dx, dy)` with angular hysteresis around `previous` to prevent flicker on boundaries.
    #[allow(dead_code)]
    pub fn from_delta_with_hysteresis(dx: f64, dy: f64, previous: Option<Self>) -> Self {
        let Some(prev) = previous else {
            return Self::from_delta(dx, dy);
        };
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return prev;
        }
        Self::from_angle_with_hysteresis(dx.atan2(-dy), Some(prev))
    }
}

/// Stateful cursor gaze tracker with continuous angular slewing, deadzone, hysteresis,
/// and idle release.
#[derive(Debug, Default)]
pub struct GazeTracker {
    last_pointer: Option<(i32, i32)>,
    last_moved_at: Option<Instant>,
    last_update_at: Option<Instant>,
    current_angle: Option<f64>,
    target_angle: Option<f64>,
    current: Option<GazeDirection>,
}

impl GazeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset gaze state (e.g. when entering an active non-idle state or dragging).
    pub fn reset(&mut self) {
        self.last_pointer = None;
        self.last_moved_at = None;
        self.last_update_at = None;
        self.current_angle = None;
        self.target_angle = None;
        self.current = None;
    }

    /// Return the currently held gaze direction without querying the pointer.
    #[allow(dead_code)]
    pub fn current(&self) -> Option<GazeDirection> {
        self.current
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.current.is_some()
    }

    /// Returns `true` only while smoothly turning between a previous angle and target angle.
    pub fn is_slewing(&self) -> bool {
        match (self.current_angle, self.target_angle) {
            (Some(cur), Some(tgt)) => {
                let diff = (tgt - cur + PI).rem_euclid(TAU) - PI;
                diff.abs() > 0.03
            }
            _ => false,
        }
    }

    /// Update gaze direction given root `pointer` coordinates and global `anchor` coordinates.
    pub fn update(
        &mut self,
        pointer: (i32, i32),
        anchor: (f64, f64),
        now: Instant,
    ) -> Option<GazeDirection> {
        let dt = self
            .last_update_at
            .map(|prev| now.saturating_duration_since(prev).as_secs_f64().clamp(0.0, 0.1))
            .unwrap_or(0.016);
        self.last_update_at = Some(now);

        if self.last_pointer != Some(pointer) {
            self.last_pointer = Some(pointer);
            self.last_moved_at = Some(now);
        }

        let stationary_timed_out = self
            .last_moved_at
            .is_some_and(|moved| now.saturating_duration_since(moved) >= GAZE_IDLE_RELEASE);

        let dx = (pointer.0 as f64) - anchor.0;
        let dy = (pointer.1 as f64) - anchor.1;
        let dist = dx.hypot(dy);

        if stationary_timed_out
            || !dist.is_finite()
            || dist > GAZE_MAX_RADIUS_PX
            || dist < GAZE_MIN_RADIUS_PX
        {
            self.current = None;
            self.current_angle = None;
            self.target_angle = None;
            return None;
        }

        let target = dx.atan2(-dy).rem_euclid(TAU);
        self.target_angle = Some(target);
        let next_angle = match self.current_angle {
            Some(cur) => {
                let diff = (target - cur + PI).rem_euclid(TAU) - PI;
                let alpha = 1.0 - (-GAZE_SMOOTH_SPEED * dt).exp();
                (cur + diff * alpha).rem_euclid(TAU)
            }
            None => target,
        };
        self.current_angle = Some(next_angle);

        let next_dir = GazeDirection::from_angle_with_hysteresis(next_angle, self.current);
        self.current = Some(next_dir);
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_16_directions_clockwise_to_rows_9_and_10() {
        for sector in 0..GAZE_SECTORS {
            let angle = (sector as f64) * SECTOR_STEP_RAD;
            let dx = 120.0 * angle.sin();
            let dy = -120.0 * angle.cos();
            let dir = GazeDirection::from_delta(dx, dy);
            assert_eq!(dir.sector(), sector, "mismatch for sector {sector}");
            let expected_row = if sector < 8 { 9 } else { 10 };
            let expected_col = sector % 8;
            assert_eq!((dir.row(), dir.col()), (expected_row, expected_col));
        }

        // Verify cardinal sanity points directly.
        assert_eq!(GazeDirection::from_delta(0.0, -100.0).sector(), 0); // North
        assert_eq!(GazeDirection::from_delta(100.0, 0.0).sector(), 4); // East
        assert_eq!(GazeDirection::from_delta(0.0, 100.0).sector(), 8); // South
        assert_eq!(GazeDirection::from_delta(-100.0, 0.0).sector(), 12); // West
    }

    #[test]
    fn hysteresis_prevents_flicker_near_boundaries() {
        let prev = Some(GazeDirection::from_sector(0));
        // Sector 0/1 boundary is at 11.25 deg; 13 deg stays on sector 0 thanks to hysteresis.
        let slightly_past_boundary = (13.0_f64).to_radians();
        let dx = 100.0 * slightly_past_boundary.sin();
        let dy = -100.0 * slightly_past_boundary.cos();
        assert_eq!(
            GazeDirection::from_delta_with_hysteresis(dx, dy, prev),
            GazeDirection::from_sector(0)
        );

        // Moving decisively into sector 1 (18 deg) switches to sector 1.
        let clearly_sector_1 = (18.0_f64).to_radians();
        let dx2 = 100.0 * clearly_sector_1.sin();
        let dy2 = -100.0 * clearly_sector_1.cos();
        assert_eq!(
            GazeDirection::from_delta_with_hysteresis(dx2, dy2, prev),
            GazeDirection::from_sector(1)
        );
    }

    #[test]
    fn tracker_handles_deadzone_max_radius_slewing_and_stationary_release() {
        let mut tracker = GazeTracker::new();
        let anchor = (500.0, 500.0);
        let t0 = Instant::now();

        // Far outside GAZE_MAX_RADIUS_PX -> None.
        assert_eq!(tracker.update((950, 500), anchor, t0), None);

        // Within active ring to the East -> sector 4.
        assert_eq!(
            tracker.update((620, 500), anchor, t0 + Duration::from_millis(50)),
            Some(GazeDirection::from_sector(4))
        );
        assert!(tracker.is_active());

        // Jumping pointer to West (sector 12) slews smoothly through intermediate sectors rather than snapping in 1 tick.
        let mut seen = Vec::new();
        for step in 1..=25 {
            let t = t0 + Duration::from_millis(50 + step * 16);
            if let Some(dir) = tracker.update((380, 500), anchor, t) {
                if step == 1 {
                    assert!(tracker.is_slewing());
                }
                if seen.last() != Some(&dir.sector()) {
                    seen.push(dir.sector());
                }
            }
        }
        assert!(
            seen.len() >= 2,
            "expected smooth slew across intermediate sectors, got {seen:?}"
        );
        assert_eq!(seen.last().copied(), Some(12));
        assert!(!tracker.is_slewing());

        // Entering center deadzone (< 24px) cleanly releases sideways gaze.
        let t_dead = t0 + Duration::from_millis(300);
        assert_eq!(tracker.update((504, 504), anchor, t_dead), None);

        // Re-engage North, then wait stationary >= GAZE_IDLE_RELEASE.
        let t_north = t0 + Duration::from_millis(350);
        assert_eq!(
            tracker.update((500, 400), anchor, t_north),
            Some(GazeDirection::from_sector(0))
        );
        assert_eq!(
            tracker.update((500, 400), anchor, t_north + GAZE_IDLE_RELEASE),
            None
        );

        // Moving pointer slightly re-engages gaze.
        assert_eq!(
            tracker.update((500, 390), anchor, t_north + GAZE_IDLE_RELEASE + Duration::from_millis(50)),
            Some(GazeDirection::from_sector(0))
        );

        tracker.reset();
        assert_eq!(tracker.current(), None);
        assert!(!tracker.is_active());
    }
}
