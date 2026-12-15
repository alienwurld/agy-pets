pub use agy_pets::state::events::{HookEvent, HookEventKind};
pub use agy_pets::state::tool_labels;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::pets::spritesheet::AnimationState;
use tool_labels::{format_tool_error_subtitle, format_tool_subtitle, is_review_tool, ToolPhase};

pub const WAVING_DURATION: Duration = Duration::from_millis(2000);
pub const POST_TOOL_ERROR_DURATION: Duration = Duration::from_millis(2500);
pub const STOP_SUCCESS_DURATION: Duration = Duration::from_millis(2500);
pub const STOP_ERROR_DURATION: Duration = Duration::from_millis(3000);
pub const STOP_CANCELED_DURATION: Duration = Duration::from_millis(2000);
pub const STALE_SESSION_TIMEOUT: Duration = Duration::from_secs(300);

const DEFAULT_CONVERSATION_ID: &str = "default";

/// Snapshot of what the desktop companion should currently render and display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetViewState {
    pub animation: AnimationState,
    pub task_title: Option<String>,
    pub subtitle: Option<String>,
    pub active_sessions: usize,
    pub focused_session_id: Option<String>,
    pub is_idle: bool,
}

#[derive(Debug, Clone)]
struct SessionState {
    active: bool,
    animation: AnimationState,
    revert_at: Option<(Instant, AnimationState)>,
    project_name: Option<String>,
    task_title: Option<String>,
    subtitle: String,
    last_updated: Instant,
}

/// Multi-session Antigravity lifecycle state machine driving pet animations and subtitles.
#[derive(Debug)]
pub struct StateMachine {
    sessions: HashMap<String, SessionState>,
    focused_session_id: Option<String>,
    default_animation: AnimationState,
}

impl StateMachine {
    pub fn new(initial_animation: AnimationState) -> Self {
        Self {
            sessions: HashMap::new(),
            focused_session_id: None,
            default_animation: initial_animation,
        }
    }

    /// Apply an incoming lifecycle event and return the updated view state.
    pub fn apply_event(&mut self, event: HookEvent, now: Instant) -> PetViewState {
        let conv_id = normalize_single_line(&event.conversation_id)
            .unwrap_or_else(|| DEFAULT_CONVERSATION_ID.to_string());

        let session = self
            .sessions
            .entry(conv_id.clone())
            .or_insert_with(|| SessionState {
                active: false,
                animation: AnimationState::Idle,
                revert_at: None,
                project_name: None,
                task_title: None,
                subtitle: "Idle".to_string(),
                last_updated: now,
            });

        session.last_updated = now;

        if let Some(workspace) = event.workspace_name.as_deref().and_then(normalize_single_line) {
            session.project_name = Some(workspace);
        }

        if let Some(user_input) = event
            .last_user_input
            .as_deref()
            .and_then(normalize_single_line)
        {
            session.task_title = Some(user_input);
        }

        match event.kind {
            HookEventKind::SessionStart => {
                session.active = false;
                session.animation = AnimationState::Waving;
                session.revert_at = Some((now + WAVING_DURATION, AnimationState::Idle));
                session.subtitle = match &session.project_name {
                    Some(project) => format!("Ready in {project}"),
                    None => "Ready".to_string(),
                };
            }
            HookEventKind::PreInvocation => {
                session.active = true;
                session.animation = AnimationState::Running;
                session.revert_at = None;
                session.subtitle = "Thinking...".to_string();
            }
            HookEventKind::PreToolUse => {
                session.active = true;
                session.revert_at = None;
                let tool_name = event.tool_name.as_deref().unwrap_or("");
                session.animation = if is_review_tool(tool_name) {
                    AnimationState::Review
                } else {
                    AnimationState::Running
                };
                session.subtitle = format_tool_subtitle(
                    tool_name,
                    event.tool_target.as_deref(),
                    ToolPhase::Pre,
                );
            }
            HookEventKind::PostToolUse => {
                session.active = true;
                let has_error = event
                    .error
                    .as_deref()
                    .is_some_and(|err| !err.trim().is_empty());

                if has_error {
                    session.animation = AnimationState::Failed;
                    session.revert_at =
                        Some((now + POST_TOOL_ERROR_DURATION, AnimationState::Running));
                    session.subtitle = format_tool_error_subtitle(event.tool_name.as_deref());
                } else {
                    session.revert_at = None;
                    if let Some(tool_name) = event.tool_name.as_deref() {
                        session.animation = if is_review_tool(tool_name) {
                            AnimationState::Review
                        } else {
                            AnimationState::Running
                        };
                        session.subtitle = format_tool_subtitle(
                            tool_name,
                            event.tool_target.as_deref(),
                            ToolPhase::Post,
                        );
                    } else {
                        session.animation = AnimationState::Running;
                    }
                }
            }
            HookEventKind::Stop => {
                session.active = false;
                let reason = event
                    .termination_reason
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                let has_error = event
                    .error
                    .as_deref()
                    .is_some_and(|err| !err.trim().is_empty())
                    || reason == "ERROR"
                    || reason == "MAX_TOKEN_BUDGET_EXCEEDED";

                if has_error {
                    session.animation = AnimationState::Failed;
                    session.revert_at = Some((now + STOP_ERROR_DURATION, AnimationState::Idle));
                    session.subtitle = "Error".to_string();
                } else if reason == "USER_CANCELED" {
                    session.animation = AnimationState::Waiting;
                    session.revert_at = Some((now + STOP_CANCELED_DURATION, AnimationState::Idle));
                    session.subtitle = "Stopped".to_string();
                } else {
                    session.animation = AnimationState::Jumping;
                    session.revert_at = Some((now + STOP_SUCCESS_DURATION, AnimationState::Idle));
                    session.subtitle = "Completed".to_string();
                }
            }
        }

        self.focused_session_id = Some(conv_id);
        self.view_state()
    }

    /// Advance temporary reaction timers and expire stale active sessions.
    /// Returns `true` if the visible `PetViewState` changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.view_state();

        for session in self.sessions.values_mut() {
            if let Some((deadline, next_anim)) = session.revert_at {
                if now >= deadline {
                    session.animation = next_anim;
                    session.revert_at = None;
                }
            }

            let needs_stale_decay = session.active
                || (session.animation != AnimationState::Idle && session.revert_at.is_none());
            if needs_stale_decay
                && now.saturating_duration_since(session.last_updated) >= STALE_SESSION_TIMEOUT
            {
                session.active = false;
                session.animation = AnimationState::Idle;
                session.revert_at = None;
                session.subtitle = "Idle".to_string();
            }
        }

        let after = self.view_state();
        before != after
    }

    /// Return the earliest future deadline at which `tick()` should next run.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;

        for session in self.sessions.values() {
            if let Some((deadline, _)) = session.revert_at {
                earliest = Some(earliest.map_or(deadline, |cur| cur.min(deadline)));
            }

            let needs_stale_decay = session.active
                || (session.animation != AnimationState::Idle && session.revert_at.is_none());
            if needs_stale_decay {
                let stale_at = session.last_updated + STALE_SESSION_TIMEOUT;
                earliest = Some(earliest.map_or(stale_at, |cur| cur.min(stale_at)));
            }
        }

        earliest
    }

    /// Compute the current `PetViewState` from tracked sessions.
    pub fn view_state(&self) -> PetViewState {
        let active_sessions = self.sessions.values().filter(|s| s.active).count();

        let selected = self
            .focused_session_id
            .as_ref()
            .and_then(|id| {
                self.sessions
                    .get(id)
                    .filter(|s| s.active || s.revert_at.is_some())
                    .map(|s| (id.as_str(), s))
            })
            .or_else(|| {
                self.sessions
                    .iter()
                    .filter(|(_, s)| s.active)
                    .max_by(|(id_a, a), (id_b, b)| {
                        a.last_updated
                            .cmp(&b.last_updated)
                            .then_with(|| id_a.cmp(id_b))
                    })
                    .map(|(id, s)| (id.as_str(), s))
            })
            .or_else(|| {
                self.focused_session_id
                    .as_ref()
                    .and_then(|id| self.sessions.get(id).map(|s| (id.as_str(), s)))
            });

        match selected {
            Some((id, session)) => PetViewState {
                animation: session.animation,
                task_title: session.task_title.clone(),
                subtitle: Some(session.subtitle.clone()),
                active_sessions,
                focused_session_id: Some(id.to_string()),
                is_idle: !session.active && session.animation == AnimationState::Idle,
            },
            None => PetViewState {
                animation: self.default_animation,
                task_title: None,
                subtitle: None,
                active_sessions: 0,
                focused_session_id: None,
                is_idle: self.default_animation == AnimationState::Idle,
            },
        }
    }

    /// Cycle focus among currently active sessions in deterministic order.
    pub fn cycle_focused_session(&mut self) -> Option<String> {
        let mut active_ids: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.active)
            .map(|(id, _)| id.clone())
            .collect();

        if active_ids.is_empty() {
            return None;
        }

        active_ids.sort();

        let next_idx = match self
            .focused_session_id
            .as_deref()
            .and_then(|cur| active_ids.iter().position(|id| id == cur))
        {
            Some(idx) => (idx + 1) % active_ids.len(),
            None => 0,
        };

        let next = active_ids[next_idx].clone();
        self.focused_session_id = Some(next.clone());
        Some(next)
    }
}

/// Default subtitle for an initial CLI `--state` before any Antigravity hook arrives.
pub fn default_state_subtitle(state: AnimationState) -> &'static str {
    match state {
        AnimationState::Idle => "Idle",
        AnimationState::RunningRight | AnimationState::RunningLeft => "Wandering",
        AnimationState::Waving => "Ready",
        AnimationState::Jumping => "Completed",
        AnimationState::Failed => "Error",
        AnimationState::Waiting => "Waiting",
        AnimationState::Running => "Thinking...",
        AnimationState::Review => "Reviewing...",
    }
}

fn normalize_single_line(raw: &str) -> Option<String> {
    let collapsed: Vec<&str> = raw.split_whitespace().collect();
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: HookEventKind, conv: &str) -> HookEvent {
        HookEvent {
            kind,
            conversation_id: conv.to_string(),
            workspace_name: None,
            last_user_input: None,
            tool_name: None,
            tool_target: None,
            error: None,
            termination_reason: None,
            fully_idle: None,
        }
    }

    #[test]
    fn full_turn_lifecycle_transitions_and_timers() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        // Initial view uses default animation.
        let initial = sm.view_state();
        assert_eq!(initial.animation, AnimationState::Idle);
        assert_eq!(initial.active_sessions, 0);
        assert!(initial.is_idle);

        // SessionStart -> Waving -> Idle after 2s
        let mut start = event(HookEventKind::SessionStart, "c1");
        start.workspace_name = Some("agy-pets".to_string());
        let v = sm.apply_event(start, t0);
        assert_eq!(v.animation, AnimationState::Waving);
        assert_eq!(v.subtitle.as_deref(), Some("Ready in agy-pets"));
        assert!(!v.is_idle);

        assert!(!sm.tick(t0 + Duration::from_millis(1999)));
        assert!(sm.tick(t0 + WAVING_DURATION));
        let v = sm.view_state();
        assert_eq!(v.animation, AnimationState::Idle);
        assert!(v.is_idle);

        // PreInvocation -> Running ("Thinking...")
        let t1 = t0 + Duration::from_secs(3);
        let mut pre_inv = event(HookEventKind::PreInvocation, "c1");
        pre_inv.last_user_input = Some("  Implement\n  milestone 2  ".to_string());
        let v = sm.apply_event(pre_inv, t1);
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.task_title.as_deref(), Some("Implement milestone 2"));
        assert_eq!(v.subtitle.as_deref(), Some("Thinking..."));
        assert_eq!(v.active_sessions, 1);

        // PreToolUse(read_file) -> Review ("Reading main.rs")
        let t2 = t1 + Duration::from_millis(200);
        let mut read_ev = event(HookEventKind::PreToolUse, "c1");
        read_ev.tool_name = Some("read_file".to_string());
        read_ev.tool_target = Some("/repo/src/main.rs".to_string());
        let v = sm.apply_event(read_ev, t2);
        assert_eq!(v.animation, AnimationState::Review);
        assert_eq!(v.subtitle.as_deref(), Some("Reading main.rs"));

        // PreToolUse(run_command) -> Running ("Running command")
        let t3 = t2 + Duration::from_millis(200);
        let mut cmd_ev = event(HookEventKind::PreToolUse, "c1");
        cmd_ev.tool_name = Some("run_command".to_string());
        cmd_ev.tool_target = Some("cargo test".to_string());
        let v = sm.apply_event(cmd_ev, t3);
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.subtitle.as_deref(), Some("Running command"));

        // PostToolUse(read_file, ok) -> Review ("Reading main.rs")
        let t3b = t3 + Duration::from_millis(150);
        let mut post_read = event(HookEventKind::PostToolUse, "c1");
        post_read.tool_name = Some("read_file".to_string());
        post_read.tool_target = Some("/repo/src/main.rs".to_string());
        let v = sm.apply_event(post_read, t3b);
        assert_eq!(v.animation, AnimationState::Review);
        assert_eq!(v.subtitle.as_deref(), Some("Reading main.rs"));

        // PostToolUse(run_command, ok) -> Running ("Ran command")
        let t4 = t3 + Duration::from_millis(300);
        let mut post_ok = event(HookEventKind::PostToolUse, "c1");
        post_ok.tool_name = Some("run_command".to_string());
        post_ok.error = Some("   ".to_string());
        let v = sm.apply_event(post_ok, t4);
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.subtitle.as_deref(), Some("Ran command"));

        // PostToolUse(run_command, error) -> Failed ("Command failed") -> Running after 2.5s
        let t5 = t4 + Duration::from_millis(300);
        let mut post_err = event(HookEventKind::PostToolUse, "c1");
        post_err.tool_name = Some("run_command".to_string());
        post_err.error = Some("exit status 1".to_string());
        let v = sm.apply_event(post_err, t5);
        assert_eq!(v.animation, AnimationState::Failed);
        assert_eq!(v.subtitle.as_deref(), Some("Command failed"));

        assert!(sm.tick(t5 + POST_TOOL_ERROR_DURATION));
        assert_eq!(sm.view_state().animation, AnimationState::Running);

        // Stop(NO_TOOL_CALL) -> Jumping ("Completed") -> Idle after 2.5s
        let t6 = t5 + Duration::from_secs(3);
        let mut stop_ok = event(HookEventKind::Stop, "c1");
        stop_ok.termination_reason = Some("NO_TOOL_CALL".to_string());
        stop_ok.error = Some(String::new());
        let v = sm.apply_event(stop_ok, t6);
        assert_eq!(v.animation, AnimationState::Jumping);
        assert_eq!(v.subtitle.as_deref(), Some("Completed"));
        assert_eq!(v.active_sessions, 0);

        assert!(sm.tick(t6 + STOP_SUCCESS_DURATION));
        let v = sm.view_state();
        assert_eq!(v.animation, AnimationState::Idle);
        assert!(v.is_idle);
    }

    #[test]
    fn stop_error_and_canceled_transitions() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        let mut stop_err = event(HookEventKind::Stop, "c-err");
        stop_err.termination_reason = Some("ERROR".to_string());
        let v = sm.apply_event(stop_err, t0);
        assert_eq!(v.animation, AnimationState::Failed);
        assert_eq!(v.subtitle.as_deref(), Some("Error"));
        assert!(!sm.tick(t0 + Duration::from_millis(2999)));
        assert!(sm.tick(t0 + STOP_ERROR_DURATION));
        assert_eq!(sm.view_state().animation, AnimationState::Idle);

        let t1 = t0 + Duration::from_secs(5);
        let mut stop_cancel = event(HookEventKind::Stop, "c-cancel");
        stop_cancel.termination_reason = Some("USER_CANCELED".to_string());
        stop_cancel.error = Some("".to_string());
        let v = sm.apply_event(stop_cancel, t1);
        assert_eq!(v.animation, AnimationState::Waiting);
        assert_eq!(v.subtitle.as_deref(), Some("Stopped"));
        assert!(sm.tick(t1 + STOP_CANCELED_DURATION));
        assert_eq!(sm.view_state().animation, AnimationState::Idle);
    }

    #[test]
    fn multi_session_fallback_and_cycling() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        let mut a = event(HookEventKind::PreInvocation, "alpha");
        a.last_user_input = Some("Alpha task".to_string());
        sm.apply_event(a, t0);

        let t1 = t0 + Duration::from_secs(1);
        let mut b = event(HookEventKind::PreToolUse, "beta");
        b.last_user_input = Some("Beta task".to_string());
        b.tool_name = Some("read_file".to_string());
        b.tool_target = Some("lib.rs".to_string());
        let v = sm.apply_event(b, t1);
        assert_eq!(v.active_sessions, 2);
        assert_eq!(v.focused_session_id.as_deref(), Some("beta"));
        assert_eq!(v.animation, AnimationState::Review);

        // Cycling switches between sorted active sessions ("alpha", "beta").
        assert_eq!(sm.cycle_focused_session().as_deref(), Some("alpha"));
        assert_eq!(
            sm.view_state().focused_session_id.as_deref(),
            Some("alpha")
        );
        assert_eq!(sm.cycle_focused_session().as_deref(), Some("beta"));

        // Beta finishes -> jumps for 2.5s, then falls back to still-active alpha.
        let t2 = t1 + Duration::from_secs(1);
        let mut b_stop = event(HookEventKind::Stop, "beta");
        b_stop.termination_reason = Some("NO_TOOL_CALL".to_string());
        let v = sm.apply_event(b_stop, t2);
        assert_eq!(v.active_sessions, 1);
        assert_eq!(v.animation, AnimationState::Jumping);
        assert_eq!(v.focused_session_id.as_deref(), Some("beta"));

        assert!(sm.tick(t2 + STOP_SUCCESS_DURATION));
        let v = sm.view_state();
        assert_eq!(v.focused_session_id.as_deref(), Some("alpha"));
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.task_title.as_deref(), Some("Alpha task"));
    }

    #[test]
    fn stale_active_session_decays_to_idle() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        sm.apply_event(event(HookEventKind::PreInvocation, "stuck"), t0);
        assert_eq!(sm.next_deadline(), Some(t0 + STALE_SESSION_TIMEOUT));
        assert!(!sm.tick(t0 + STALE_SESSION_TIMEOUT - Duration::from_secs(1)));

        assert!(sm.tick(t0 + STALE_SESSION_TIMEOUT));
        let v = sm.view_state();
        assert_eq!(v.animation, AnimationState::Idle);
        assert_eq!(v.active_sessions, 0);
        assert_eq!(v.subtitle.as_deref(), Some("Idle"));
        assert!(v.is_idle);
        assert_eq!(sm.next_deadline(), None);
    }
}
