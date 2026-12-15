use std::f64::consts::{PI, TAU};
use std::time::{Duration, Instant};

use crate::pets::spritesheet::V1_ROWS;

pub const GAZE_SECTORS: u32 = 16;
pub const GAZE_MIN_RADIUS_PX: f64 = 18.0;
pub const GAZE_MAX_RADIUS_PX: f64 = 360.0;
pub const GAZE_HYSTERESIS_RAD: f64 = 0.06;
pub const GAZE_IDLE_RELEASE: Duration = Duration::from_secs(3);

const SECTOR_STEP_RAD: f64 = TAU / (GAZE_SECTORS as f64);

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

    /// Map a pointer delta `(dx, dy)` relative to the sprite gaze anchor to the nearest sector.
    pub fn from_delta(dx: f64, dy: f64) -> Self {
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return Self(0);
        }
        // `atan2(dx, -dy)` measures clockwise from North (dx = 0, dy < 0 -> angle 0).
        let angle = dx.atan2(-dy).rem_euclid(TAU);
        let sector = ((angle / SECTOR_STEP_RAD).round() as u32) % GAZE_SECTORS;
        Self::from_sector(sector)
    }

    /// Map `(dx, dy)` with angular hysteresis around `previous` to prevent flicker on boundaries.
    pub fn from_delta_with_hysteresis(dx: f64, dy: f64, previous: Option<Self>) -> Self {
        let Some(prev) = previous else {
            return Self::from_delta(dx, dy);
        };
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return prev;
        }

        let angle = dx.atan2(-dy).rem_euclid(TAU);
        let prev_center = (prev.0 as f64) * SECTOR_STEP_RAD;
        let diff = (angle - prev_center + PI).rem_euclid(TAU) - PI;

        if diff.abs() <= (SECTOR_STEP_RAD * 0.5) + GAZE_HYSTERESIS_RAD {
            prev
        } else {
            Self::from_delta(dx, dy)
        }
    }
}

/// Stateful cursor gaze tracker with radius clamping, deadzone, hysteresis, and idle release.
#[derive(Debug, Default)]
pub struct GazeTracker {
    last_pointer: Option<(i32, i32)>,
    last_moved_at: Option<Instant>,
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
        self.current = None;
    }

    /// Return the currently held gaze direction without querying the pointer.
    #[allow(dead_code)]
    pub fn current(&self) -> Option<GazeDirection> {
        self.current
    }

    /// Update gaze direction given root `pointer` coordinates and global `anchor` coordinates.
    pub fn update(
        &mut self,
        pointer: (i32, i32),
        anchor: (f64, f64),
        now: Instant,
    ) -> Option<GazeDirection> {
        if self.last_pointer != Some(pointer) {
            self.last_pointer = Some(pointer);
            self.last_moved_at = Some(now);
        }

        if self
            .last_moved_at
            .is_some_and(|moved| now.saturating_duration_since(moved) >= GAZE_IDLE_RELEASE)
        {
            self.current = None;
            return None;
        }

        let dx = (pointer.0 as f64) - anchor.0;
        let dy = (pointer.1 as f64) - anchor.1;
        let dist = dx.hypot(dy);

        if !dist.is_finite() || dist > GAZE_MAX_RADIUS_PX {
            self.current = None;
            return None;
        }

        if dist < GAZE_MIN_RADIUS_PX {
            return self.current;
        }

        let next = GazeDirection::from_delta_with_hysteresis(dx, dy, self.current);
        self.current = Some(next);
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
    fn tracker_handles_deadzone_max_radius_and_stationary_release() {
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

        // Entering deadzone (< 18px) preserves previous sector rather than snapping wildly.
        assert_eq!(
            tracker.update((504, 504), anchor, t0 + Duration::from_millis(100)),
            Some(GazeDirection::from_sector(4))
        );

        // Stationary pointer for 3s releases gaze back to idle animation.
        assert_eq!(
            tracker.update((504, 504), anchor, t0 + Duration::from_millis(100) + GAZE_IDLE_RELEASE),
            None
        );

        // Moving pointer slightly re-engages gaze.
        assert_eq!(
            tracker.update((500, 400), anchor, t0 + Duration::from_secs(4)),
            Some(GazeDirection::from_sector(0))
        );

        tracker.reset();
        assert_eq!(tracker.current(), None);
    }
}
