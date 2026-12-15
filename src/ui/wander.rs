use std::time::{Duration, Instant};

use crate::pets::spritesheet::AnimationState;

pub const WANDER_TICK_MS: u64 = 50;
pub const WANDER_SPEED_PX_PER_SEC: f64 = 48.0;
pub const WANDER_MIN_PAUSE: Duration = Duration::from_secs(8);
pub const WANDER_MAX_PAUSE: Duration = Duration::from_secs(16);
pub const WANDER_MIN_STEP_PX: i32 = 80;
pub const WANDER_MAX_STEP_PX: i32 = 220;

const MIN_EDGE_ROOM_PX: i32 = 24;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WanderStep {
    pub next_x: Option<i32>,
    pub animation_changed: bool,
}

#[derive(Copy, Clone, Debug)]
enum WanderPhase {
    Resting { resume_at: Instant },
    Walking { pos_x: f64, target_x: i32 },
}

/// Optional gentle horizontal desktop wandering controller when the pet is idle.
#[derive(Debug)]
pub struct IdleWander {
    phase: WanderPhase,
    rng_state: u64,
}

impl IdleWander {
    pub fn new(now: Instant) -> Self {
        // Seed deterministically enough per process/start without extra dependencies.
        let seed = (std::process::id() as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ 0xD1B5_4A32_D192_ED03;
        let mut wander = Self {
            phase: WanderPhase::Resting { resume_at: now },
            rng_state: seed.max(1),
        };
        let initial_pause = wander.random_pause();
        wander.phase = WanderPhase::Resting {
            resume_at: now + initial_pause,
        };
        wander
    }

    /// Pause wandering and schedule a fresh idle delay from `now`.
    pub fn pause_and_reset(&mut self, now: Instant) -> bool {
        let was_walking = self.is_walking();
        let pause = self.random_pause();
        self.phase = WanderPhase::Resting {
            resume_at: now + pause,
        };
        was_walking
    }

    pub fn is_walking(&self) -> bool {
        matches!(self.phase, WanderPhase::Walking { .. })
    }

    /// Return the walking animation (`RunningLeft` / `RunningRight`) while walking, or `None` while resting.
    pub fn animation(&self) -> Option<AnimationState> {
        match self.phase {
            WanderPhase::Resting { .. } => None,
            WanderPhase::Walking { pos_x, target_x } => {
                if (target_x as f64) < pos_x {
                    Some(AnimationState::RunningLeft)
                } else {
                    Some(AnimationState::RunningRight)
                }
            }
        }
    }

    /// Return the delay until `tick()` should next run: `50ms` while walking, or the remaining pause while resting.
    pub fn next_wake_delay(&self, now: Instant) -> Duration {
        match self.phase {
            WanderPhase::Walking { .. } => Duration::from_millis(WANDER_TICK_MS),
            WanderPhase::Resting { resume_at } => resume_at.saturating_duration_since(now),
        }
    }

    /// Advance wandering state by `dt` within `[min_x, max_x]`.
    pub fn tick(
        &mut self,
        now: Instant,
        current_win_x: i32,
        min_x: i32,
        max_x: i32,
        dt: Duration,
    ) -> WanderStep {
        if min_x >= max_x {
            let was_walking = self.pause_and_reset(now);
            return WanderStep {
                next_x: None,
                animation_changed: was_walking,
            };
        }

        match self.phase {
            WanderPhase::Resting { resume_at } => {
                if now < resume_at {
                    return WanderStep {
                        next_x: None,
                        animation_changed: false,
                    };
                }

                let cur = current_win_x.clamp(min_x, max_x);
                if let Some(target_x) = self.pick_target(cur, min_x, max_x) {
                    self.phase = WanderPhase::Walking {
                        pos_x: cur as f64,
                        target_x,
                    };
                    WanderStep {
                        next_x: (cur != current_win_x).then_some(cur),
                        animation_changed: true,
                    }
                } else {
                    let pause = self.random_pause();
                    self.phase = WanderPhase::Resting {
                        resume_at: now + pause,
                    };
                    WanderStep {
                        next_x: None,
                        animation_changed: false,
                    }
                }
            }
            WanderPhase::Walking {
                mut pos_x,
                mut target_x,
            } => {
                target_x = target_x.clamp(min_x, max_x);
                pos_x = pos_x.clamp(min_x as f64, max_x as f64);

                let delta = (target_x as f64) - pos_x;
                let max_step = WANDER_SPEED_PX_PER_SEC * dt.as_secs_f64().max(0.0);

                if delta.abs() <= max_step || delta.abs() < 0.5 {
                    let pause = self.random_pause();
                    self.phase = WanderPhase::Resting {
                        resume_at: now + pause,
                    };
                    return WanderStep {
                        next_x: (target_x != current_win_x).then_some(target_x),
                        animation_changed: true,
                    };
                }

                let next_pos = pos_x + delta.signum() * max_step;
                self.phase = WanderPhase::Walking {
                    pos_x: next_pos,
                    target_x,
                };
                let rounded = (next_pos.round() as i32).clamp(min_x, max_x);
                WanderStep {
                    next_x: (rounded != current_win_x).then_some(rounded),
                    animation_changed: false,
                }
            }
        }
    }

    fn pick_target(&mut self, current_x: i32, min_x: i32, max_x: i32) -> Option<i32> {
        let left_room = current_x - min_x;
        let right_room = max_x - current_x;
        if left_room <= 0 && right_room <= 0 {
            return None;
        }

        let go_right = if left_room == 0
            || (left_room < MIN_EDGE_ROOM_PX && right_room >= MIN_EDGE_ROOM_PX)
        {
            true
        } else if right_room == 0
            || (right_room < MIN_EDGE_ROOM_PX && left_room >= MIN_EDGE_ROOM_PX)
        {
            false
        } else {
            (self.next_u64() & 1) == 0
        };

        let available = if go_right { right_room } else { left_room };
        let min_step = WANDER_MIN_STEP_PX.min(available);
        let max_step = WANDER_MAX_STEP_PX.min(available);
        let step = self.random_range_i32(min_step, max_step).max(1);

        let target = if go_right {
            (current_x + step).min(max_x)
        } else {
            (current_x - step).max(min_x)
        };
        (target != current_x).then_some(target)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x.max(1);
        self.rng_state
    }

    fn random_range_i32(&mut self, low: i32, high: i32) -> i32 {
        if low >= high {
            return low;
        }
        let span = (high - low + 1) as u64;
        low + (self.next_u64() % span) as i32
    }

    fn random_pause(&mut self) -> Duration {
        let min_ms = WANDER_MIN_PAUSE.as_millis() as u64;
        let max_ms = WANDER_MAX_PAUSE.as_millis() as u64;
        let span = max_ms.saturating_sub(min_ms) + 1;
        Duration::from_millis(min_ms + (self.next_u64() % span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_then_walks_within_bounds_and_returns_to_rest() {
        let t0 = Instant::now();
        let mut wander = IdleWander::new(t0);
        assert!(!wander.is_walking());
        assert_eq!(wander.animation(), None);

        let delay = wander.next_wake_delay(t0);
        assert!(delay >= WANDER_MIN_PAUSE && delay <= WANDER_MAX_PAUSE);

        // Before pause expires, nothing happens.
        let early = wander.tick(
            t0 + Duration::from_secs(1),
            1000,
            100,
            1500,
            Duration::from_millis(50),
        );
        assert_eq!(
            early,
            WanderStep {
                next_x: None,
                animation_changed: false
            }
        );

        // Once pause expires near the right edge, it reverses left (`RunningLeft`).
        let wake_at = t0 + delay;
        let start = wander.tick(wake_at, 1495, 100, 1500, Duration::from_millis(50));
        assert!(start.animation_changed);
        assert!(wander.is_walking());
        assert_eq!(wander.animation(), Some(AnimationState::RunningLeft));
        assert_eq!(
            wander.next_wake_delay(wake_at),
            Duration::from_millis(WANDER_TICK_MS)
        );

        // Step repeatedly until arrival back to rest.
        let mut cur_x = start.next_x.unwrap_or(1495);
        let mut cur_t = wake_at;
        let mut arrived = false;
        for _ in 0..200 {
            cur_t += Duration::from_millis(WANDER_TICK_MS);
            let step = wander.tick(
                cur_t,
                cur_x,
                100,
                1500,
                Duration::from_millis(WANDER_TICK_MS),
            );
            if let Some(nx) = step.next_x {
                assert!((100..=1500).contains(&nx));
                cur_x = nx;
            }
            if step.animation_changed && !wander.is_walking() {
                arrived = true;
                break;
            }
        }
        assert!(arrived, "wander should arrive at target and rest");
        assert_eq!(wander.animation(), None);
        assert!((100..=1500).contains(&cur_x));
    }

    #[test]
    fn supports_multi_monitor_negative_and_positive_offsets_and_pause_reset() {
        let t0 = Instant::now();
        let mut wander = IdleWander::new(t0);
        let wake = t0 + wander.next_wake_delay(t0);

        // Left-monitor negative coordinates near left edge (-1900 in [-1904, -320]) -> walks right.
        let step = wander.tick(wake, -1900, -1904, -320, Duration::from_millis(50));
        assert!(step.animation_changed);
        assert_eq!(wander.animation(), Some(AnimationState::RunningRight));

        let next = wander.tick(
            wake + Duration::from_millis(500),
            -1900,
            -1904,
            -320,
            Duration::from_millis(500),
        );
        assert!(next.next_x.is_some_and(|x| x > -1900 && x <= -320));

        // Interrupting resets cleanly to resting.
        assert!(wander.pause_and_reset(wake + Duration::from_secs(1)));
        assert!(!wander.is_walking());
        assert_eq!(wander.animation(), None);
    }
}
