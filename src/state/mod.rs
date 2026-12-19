pub use agy_pets::state::events::{HookEvent, HookEventKind};
pub use agy_pets::state::tool_labels;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::pets::spritesheet::AnimationState;
use tool_labels::{
    format_stop_error_subtitle, format_tool_error_subtitle_with_error, format_tool_subtitle,
    is_review_tool, is_waiting_tool, ToolPhase,
};

pub const WAVING_DURATION: Duration = Duration::from_millis(2000);
pub const POST_TOOL_ERROR_DURATION: Duration = Duration::from_millis(2500);
pub const STOP_SUCCESS_DURATION: Duration = Duration::from_millis(4000);
pub const STOP_ERROR_DURATION: Duration = Duration::from_millis(4500);
pub const STOP_WAITING_DURATION: Duration = Duration::from_millis(5000);
pub const STOP_CANCELED_DURATION: Duration = Duration::from_millis(2000);
pub const STALE_SESSION_TIMEOUT: Duration = Duration::from_secs(300);
pub const MAX_ACTIVITY_ENTRIES: usize = 30;

const DEFAULT_CONVERSATION_ID: &str = "default";

/// Semantic category for entries displayed in the `╻┃╻` activity feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    SessionStart,
    Thinking,
    Tool,
    Error,
    Completed,
    Stopped,
    Prompt,
}

/// Single recent activity item recorded by the state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityEntry {
    pub conversation_id: String,
    pub project_name: Option<String>,
    pub summary: String,
    pub kind: ActivityKind,
    pub timestamp: Instant,
}

/// Public snapshot of a tracked Antigravity session for UI popovers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub conversation_id: String,
    pub task_title: Option<String>,
    pub project_name: Option<String>,
    pub workspace_path: Option<String>,
    pub subtitle: String,
    pub active: bool,
    pub focused: bool,
    pub animation: AnimationState,
    pub last_updated: Instant,
}

/// Snapshot of what the desktop companion should currently render and display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetViewState {
    pub animation: AnimationState,
    pub task_title: Option<String>,
    pub project_name: Option<String>,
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
    workspace_path: Option<String>,
    project_id: Option<String>,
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
    activity_log: VecDeque<ActivityEntry>,
}

impl StateMachine {
    pub fn new(initial_animation: AnimationState) -> Self {
        Self {
            sessions: HashMap::new(),
            focused_session_id: None,
            default_animation: initial_animation,
            activity_log: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
        }
    }

    /// Apply an incoming lifecycle event and return the updated view state.
    pub fn apply_event(&mut self, event: HookEvent, now: Instant) -> PetViewState {
        let conv_id = normalize_single_line(&event.conversation_id)
            .unwrap_or_else(|| DEFAULT_CONVERSATION_ID.to_string());

        let event_workspace_path = event
            .workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('\n') && !s.contains('\r'))
            .map(ToString::to_string);
        let event_user_input = event
            .last_user_input
            .as_deref()
            .and_then(normalize_single_line);

        let (project_name, entry_kind, entry_summary) = {
            let session = self
                .sessions
                .entry(conv_id.clone())
                .or_insert_with(|| SessionState {
                    active: false,
                    animation: AnimationState::Idle,
                    revert_at: None,
                    project_name: None,
                    workspace_path: None,
                    project_id: None,
                    task_title: None,
                    subtitle: "Idle".to_string(),
                    last_updated: now,
                });

            session.last_updated = now;

            if let Some(workspace) = event.workspace_name.as_deref().and_then(normalize_single_line)
            {
                session.project_name = Some(workspace);
            }

            if let Some(ws_path) = event_workspace_path {
                session.workspace_path = Some(ws_path);
            }

            if let Some(proj_id) = event
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains('\n') && !s.contains('\r'))
                .map(ToString::to_string)
            {
                session.project_id = Some(proj_id);
            }

            if let Some(title) = event
                .conversation_title
                .as_deref()
                .and_then(normalize_single_line)
            {
                session.task_title = Some(title);
            }

            let (entry_kind, entry_summary) = match event.kind {
                HookEventKind::SessionStart => {
                    session.active = false;
                    session.animation = AnimationState::Waving;
                    session.revert_at = Some((now + WAVING_DURATION, AnimationState::Idle));
                    session.subtitle = match &session.project_name {
                        Some(project) => format!("Ready in {project}"),
                        None => "Ready".to_string(),
                    };
                    (ActivityKind::SessionStart, session.subtitle.clone())
                }
                HookEventKind::PreInvocation => {
                    session.active = true;
                    session.animation = AnimationState::Running;
                    session.revert_at = None;
                    session.subtitle = "Thinking...".to_string();
                    let summary = match &event_user_input {
                        Some(title) => format!("Prompt: {title}"),
                        None => "Thinking...".to_string(),
                    };
                    (ActivityKind::Thinking, summary)
                }
                HookEventKind::PreToolUse => {
                    session.active = true;
                    session.revert_at = None;
                    let tool_name = event.tool_name.as_deref().unwrap_or("");
                    session.animation = if is_waiting_tool(tool_name) {
                        AnimationState::Waiting
                    } else if is_review_tool(tool_name) {
                        AnimationState::Review
                    } else {
                        AnimationState::Running
                    };
                    session.subtitle = format_tool_subtitle(
                        tool_name,
                        event.tool_target.as_deref(),
                        ToolPhase::Pre,
                    );
                    (ActivityKind::Tool, session.subtitle.clone())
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
                        session.subtitle = format_tool_error_subtitle_with_error(
                            event.tool_name.as_deref(),
                            event.error.as_deref(),
                        );
                        (ActivityKind::Error, session.subtitle.clone())
                    } else if event.awaiting_user_input {
                        session.animation = AnimationState::Waiting;
                        session.revert_at = None;
                        session.subtitle = "Waiting for feedback".to_string();
                        (ActivityKind::Tool, session.subtitle.clone())
                    } else if event.tool_name.as_deref().is_some_and(is_waiting_tool) {
                        session.animation = AnimationState::Running;
                        session.revert_at = None;
                        session.subtitle = "Thinking...".to_string();
                        (ActivityKind::Thinking, session.subtitle.clone())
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
                        (ActivityKind::Tool, session.subtitle.clone())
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
                    let has_error_text = event
                        .error
                        .as_deref()
                        .is_some_and(|err| !err.trim().is_empty());
                    let is_error_reason = matches!(
                        reason.as_str(),
                        "ERROR"
                            | "MAX_TOKEN_BUDGET_EXCEEDED"
                            | "MAX_INVOCATIONS"
                            | "MAX_FORCED_INVOCATIONS"
                            | "TERMINAL_CUSTOM_HOOK"
                    ) || reason.contains("ERROR")
                        || reason.contains("FAIL")
                        || reason.contains("QUOTA")
                        || reason.contains("LIMIT")
                        || reason.contains("EXCEEDED")
                        || reason.contains("TIMEOUT")
                        || reason.contains("EXHAUSTED");

                    if has_error_text || is_error_reason {
                        session.animation = AnimationState::Failed;
                        session.revert_at = Some((now + STOP_ERROR_DURATION, AnimationState::Idle));
                        session.subtitle =
                            format_stop_error_subtitle(event.error.as_deref(), &reason);
                        (ActivityKind::Error, session.subtitle.clone())
                    } else if reason == "USER_CANCELED" {
                        session.animation = AnimationState::Waiting;
                        session.revert_at =
                            Some((now + STOP_CANCELED_DURATION, AnimationState::Idle));
                        session.subtitle = "Stopped".to_string();
                        (ActivityKind::Stopped, session.subtitle.clone())
                    } else if reason == "TERMINAL_STEP_TYPE" {
                        session.animation = AnimationState::Waiting;
                        session.revert_at =
                            Some((now + STOP_WAITING_DURATION, AnimationState::Idle));
                        session.subtitle = "Waiting for you".to_string();
                        (ActivityKind::Stopped, session.subtitle.clone())
                    } else if event.fully_idle == Some(false) {
                        session.animation = AnimationState::Waiting;
                        session.revert_at =
                            Some((now + STOP_WAITING_DURATION, AnimationState::Idle));
                        session.subtitle = "Waiting on tasks".to_string();
                        (ActivityKind::Stopped, session.subtitle.clone())
                    } else {
                        session.animation = AnimationState::Review;
                        session.revert_at =
                            Some((now + STOP_SUCCESS_DURATION, AnimationState::Idle));
                        session.subtitle = "Completed".to_string();
                        (ActivityKind::Completed, session.subtitle.clone())
                    }
                }
            };

            (session.project_name.clone(), entry_kind, entry_summary)
        };

        self.push_activity(ActivityEntry {
            conversation_id: conv_id.clone(),
            project_name,
            summary: entry_summary,
            kind: entry_kind,
            timestamp: now,
        });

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
                project_name: session.project_name.clone(),
                subtitle: Some(session.subtitle.clone()),
                active_sessions,
                focused_session_id: Some(id.to_string()),
                is_idle: !session.active && session.animation == AnimationState::Idle,
            },
            None => PetViewState {
                animation: self.default_animation,
                task_title: None,
                project_name: None,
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

    /// Snapshot all tracked sessions sorted by active first, newest update, then ID.
    pub fn sessions_snapshot(&self) -> Vec<SessionSummary> {
        let mut items: Vec<SessionSummary> = self
            .sessions
            .iter()
            .map(|(id, s)| SessionSummary {
                conversation_id: id.clone(),
                task_title: s.task_title.clone(),
                project_name: s.project_name.clone(),
                workspace_path: s.workspace_path.clone(),
                subtitle: s.subtitle.clone(),
                active: s.active,
                focused: self.focused_session_id.as_deref() == Some(id.as_str()),
                animation: s.animation,
                last_updated: s.last_updated,
            })
            .collect();

        items.sort_by(|a, b| {
            b.active
                .cmp(&a.active)
                .then_with(|| b.last_updated.cmp(&a.last_updated))
                .then_with(|| a.conversation_id.cmp(&b.conversation_id))
        });
        items
    }

    /// Return up to `limit` most recent activity entries (newest first).
    pub fn recent_activity(&self, limit: usize) -> Vec<ActivityEntry> {
        self.activity_log.iter().take(limit).cloned().collect()
    }

    /// Focus a tracked session by conversation ID, returning `true` if found.
    pub fn focus_session(&mut self, conversation_id: &str) -> bool {
        if self.sessions.contains_key(conversation_id) {
            self.focused_session_id = Some(conversation_id.to_string());
            true
        } else {
            false
        }
    }

    /// Update a tracked session's authoritative task title (`annotations.title`).
    /// Returns `true` if the session existed and its stored title changed.
    pub fn set_conversation_title(&mut self, conversation_id: &str, title: &str) -> bool {
        let Some(conv_id) = normalize_single_line(conversation_id) else {
            return false;
        };
        let Some(normalized_title) = normalize_single_line(title) else {
            return false;
        };
        let Some(session) = self.sessions.get_mut(&conv_id) else {
            return false;
        };
        if session.task_title.as_deref() == Some(normalized_title.as_str()) {
            return false;
        }
        session.task_title = Some(normalized_title);
        true
    }

    /// Return `true` if the tracked session already has an authoritative task title.
    pub fn session_has_title(&self, conversation_id: &str) -> bool {
        let Some(conv_id) = normalize_single_line(conversation_id) else {
            return false;
        };
        self.sessions
            .get(&conv_id)
            .is_some_and(|s| s.task_title.is_some())
    }

    /// Return the workspace project name stored for a specific session.
    pub fn session_project_name(&self, conversation_id: &str) -> Option<String> {
        let conv_id = normalize_single_line(conversation_id)?;
        self.sessions
            .get(&conv_id)
            .and_then(|s| s.project_name.clone())
    }

    /// Return `true` if any session other than `conversation_id` already owns `title`.
    pub fn is_title_owned_by_other_session(&self, conversation_id: &str, title: &str) -> bool {
        let Some(conv_id) = normalize_single_line(conversation_id) else {
            return false;
        };
        let Some(normalized_title) = normalize_single_line(title) else {
            return false;
        };
        self.sessions
            .iter()
            .any(|(id, s)| id != &conv_id && s.task_title.as_deref() == Some(normalized_title.as_str()))
    }

    /// Return the number of currently active sessions.
    pub fn active_session_count(&self) -> usize {
        self.sessions.values().filter(|s| s.active).count()
    }

    /// Return the currently focused session ID, if any.
    pub fn focused_session_id(&self) -> Option<&str> {
        self.focused_session_id.as_deref()
    }

    /// Return the workspace directory path of the focused (or most recently updated) session.
    pub fn active_workspace_path(&self) -> Option<PathBuf> {
        let focused_path = self
            .focused_session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .and_then(|s| s.workspace_path.as_deref())
            .map(PathBuf::from);
        if focused_path.is_some() {
            return focused_path;
        }

        self.sessions
            .iter()
            .filter(|(_, s)| s.workspace_path.is_some())
            .max_by(|(id_a, a), (id_b, b)| {
                a.last_updated
                    .cmp(&b.last_updated)
                    .then_with(|| id_a.cmp(id_b))
            })
            .and_then(|(_, s)| s.workspace_path.as_deref())
            .map(PathBuf::from)
    }

    /// Return the workspace project name of the focused (or most recently updated) session.
    pub fn active_workspace_name(&self) -> Option<String> {
        let focused_name = self
            .focused_session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .and_then(|s| s.project_name.clone());
        if focused_name.is_some() {
            return focused_name;
        }

        self.sessions
            .iter()
            .filter(|(_, s)| s.project_name.is_some())
            .max_by(|(id_a, a), (id_b, b)| {
                a.last_updated
                    .cmp(&b.last_updated)
                    .then_with(|| id_a.cmp(id_b))
            })
            .and_then(|(_, s)| s.project_name.clone())
    }

    /// Return the Antigravity project ID of the focused (or most recently updated) session.
    pub fn active_project_id(&self) -> Option<String> {
        let focused_id = self
            .focused_session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .and_then(|s| s.project_id.clone());
        if focused_id.is_some() {
            return focused_id;
        }

        self.sessions
            .iter()
            .filter(|(_, s)| s.project_id.is_some())
            .max_by(|(id_a, a), (id_b, b)| {
                a.last_updated
                    .cmp(&b.last_updated)
                    .then_with(|| id_a.cmp(id_b))
            })
            .and_then(|(_, s)| s.project_id.clone())
    }

    /// Record a local companion activity item (such as dispatching a quick prompt).
    pub fn record_local_activity(&mut self, summary: String, kind: ActivityKind, now: Instant) {
        let project_name = self.active_workspace_name();
        self.push_activity(ActivityEntry {
            conversation_id: "quick-chat".to_string(),
            project_name,
            summary,
            kind,
            timestamp: now,
        });
    }

    /// Clear all recorded recent activity entries.
    pub fn clear_activity(&mut self) {
        self.activity_log.clear();
    }

    fn push_activity(&mut self, entry: ActivityEntry) {
        self.activity_log.push_front(entry);
        while self.activity_log.len() > MAX_ACTIVITY_ENTRIES {
            self.activity_log.pop_back();
        }
    }
}

/// Default subtitle for an initial CLI `--state` before any Antigravity hook arrives.
pub fn default_state_subtitle(state: AnimationState) -> &'static str {
    match state {
        AnimationState::Idle => "Idle",
        AnimationState::RunningRight | AnimationState::RunningLeft => "Wandering",
        AnimationState::Waving => "Ready",
        AnimationState::Jumping => "Happy",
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
            workspace_path: None,
            last_user_input: None,
            tool_name: None,
            tool_target: None,
            error: None,
            termination_reason: None,
            fully_idle: None,
            awaiting_user_input: false,
            ls_address: None,
            csrf_token: None,
            project_id: None,
            conversation_title: None,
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

        // PreInvocation -> Running ("Thinking...") — raw last_user_input must NOT become task_title.
        let t1 = t0 + Duration::from_secs(3);
        let mut pre_inv = event(HookEventKind::PreInvocation, "c1");
        pre_inv.last_user_input = Some("  Implement\n  milestone 2  ".to_string());
        let v = sm.apply_event(pre_inv, t1);
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.task_title, None);
        assert_eq!(v.project_name.as_deref(), Some("agy-pets"));
        assert_eq!(v.subtitle.as_deref(), Some("Thinking..."));
        assert_eq!(v.active_sessions, 1);
        assert!(sm.set_conversation_title("c1", "Implement Milestone 2"));
        assert_eq!(
            sm.view_state().task_title.as_deref(),
            Some("Implement Milestone 2")
        );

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

        // Stop(NO_TOOL_CALL) -> Review ("Completed") -> Idle after STOP_SUCCESS_DURATION
        let t6 = t5 + Duration::from_secs(3);
        let mut stop_ok = event(HookEventKind::Stop, "c1");
        stop_ok.termination_reason = Some("NO_TOOL_CALL".to_string());
        stop_ok.error = Some(String::new());
        let v = sm.apply_event(stop_ok, t6);
        assert_eq!(v.animation, AnimationState::Review);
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
        assert!(!sm.tick(t0 + STOP_ERROR_DURATION - Duration::from_millis(1)));
        assert!(sm.tick(t0 + STOP_ERROR_DURATION));
        assert_eq!(sm.view_state().animation, AnimationState::Idle);

        let t1 = t0 + Duration::from_secs(6);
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
    fn waiting_tools_quota_errors_and_terminal_stop_states() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        // PreToolUse(ask_question) -> Waiting ("Waiting for your answer")
        let mut ask = event(HookEventKind::PreToolUse, "c1");
        ask.tool_name = Some("ask_question".to_string());
        let v = sm.apply_event(ask, t0);
        assert_eq!(v.animation, AnimationState::Waiting);
        assert_eq!(v.subtitle.as_deref(), Some("Waiting for your answer"));

        // PostToolUse(ask_question) -> Running ("Thinking...")
        let mut ask_done = event(HookEventKind::PostToolUse, "c1");
        ask_done.tool_name = Some("ask_question".to_string());
        let v = sm.apply_event(ask_done, t0 + Duration::from_secs(1));
        assert_eq!(v.animation, AnimationState::Running);
        assert_eq!(v.subtitle.as_deref(), Some("Thinking..."));

        // PostToolUse(write_file, awaiting_user_input=true) -> Waiting ("Waiting for feedback")
        let mut plan_feedback = event(HookEventKind::PostToolUse, "c1");
        plan_feedback.tool_name = Some("write_file".to_string());
        plan_feedback.awaiting_user_input = true;
        let v = sm.apply_event(plan_feedback, t0 + Duration::from_secs(2));
        assert_eq!(v.animation, AnimationState::Waiting);
        assert_eq!(v.subtitle.as_deref(), Some("Waiting for feedback"));

        // Stop with quota error -> Failed ("Quota exceeded")
        let mut stop_quota = event(HookEventKind::Stop, "c1");
        stop_quota.termination_reason = Some("ERROR".to_string());
        stop_quota.error = Some("Quota exhausted (HTTP 429)".to_string());
        let v = sm.apply_event(stop_quota, t0 + Duration::from_secs(3));
        assert_eq!(v.animation, AnimationState::Failed);
        assert_eq!(v.subtitle.as_deref(), Some("Quota exceeded"));

        // Stop with MAX_INVOCATIONS -> Failed ("Max steps reached")
        let mut stop_steps = event(HookEventKind::Stop, "c1");
        stop_steps.termination_reason = Some("MAX_INVOCATIONS".to_string());
        let v = sm.apply_event(stop_steps, t0 + Duration::from_secs(4));
        assert_eq!(v.animation, AnimationState::Failed);
        assert_eq!(v.subtitle.as_deref(), Some("Max steps reached"));

        // Stop with TERMINAL_STEP_TYPE -> Waiting ("Waiting for you")
        let mut stop_term = event(HookEventKind::Stop, "c1");
        stop_term.termination_reason = Some("TERMINAL_STEP_TYPE".to_string());
        let v = sm.apply_event(stop_term, t0 + Duration::from_secs(5));
        assert_eq!(v.animation, AnimationState::Waiting);
        assert_eq!(v.subtitle.as_deref(), Some("Waiting for you"));

        // Stop with fully_idle=false -> Waiting ("Waiting on tasks")
        let mut stop_bg = event(HookEventKind::Stop, "c1");
        stop_bg.termination_reason = Some("NO_TOOL_CALL".to_string());
        stop_bg.fully_idle = Some(false);
        let v = sm.apply_event(stop_bg, t0 + Duration::from_secs(6));
        assert_eq!(v.animation, AnimationState::Waiting);
        assert_eq!(v.subtitle.as_deref(), Some("Waiting on tasks"));
    }

    #[test]
    fn multi_session_fallback_and_cycling() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        let mut a = event(HookEventKind::PreInvocation, "alpha");
        a.last_user_input = Some("raw prompt alpha".to_string());
        a.conversation_title = Some("Alpha task".to_string());
        sm.apply_event(a, t0);

        let t1 = t0 + Duration::from_secs(1);
        let mut b = event(HookEventKind::PreToolUse, "beta");
        b.last_user_input = Some("raw prompt beta".to_string());
        b.conversation_title = Some("Beta task".to_string());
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

        // Beta finishes -> reviews for STOP_SUCCESS_DURATION, then falls back to still-active alpha.
        let t2 = t1 + Duration::from_secs(1);
        let mut b_stop = event(HookEventKind::Stop, "beta");
        b_stop.termination_reason = Some("NO_TOOL_CALL".to_string());
        let v = sm.apply_event(b_stop, t2);
        assert_eq!(v.active_sessions, 1);
        assert_eq!(v.animation, AnimationState::Review);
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

    #[test]
    fn activity_feed_records_newest_first_caps_at_max_and_snapshots_sessions() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        let mut start = event(HookEventKind::SessionStart, "alpha");
        start.workspace_name = Some("agy-pets".to_string());
        start.workspace_path = Some("/home/user/projects/agy-pets".to_string());
        start.project_id = Some("proj-alpha".to_string());
        sm.apply_event(start, t0);

        let t1 = t0 + Duration::from_secs(1);
        let mut pre = event(HookEventKind::PreInvocation, "alpha");
        pre.last_user_input = Some("Ship milestone 5".to_string());
        sm.apply_event(pre, t1);

        let t2 = t0 + Duration::from_secs(2);
        let mut beta_start = event(HookEventKind::SessionStart, "beta");
        beta_start.workspace_name = Some("other-repo".to_string());
        beta_start.workspace_path = Some("/home/user/projects/other-repo".to_string());
        beta_start.project_id = Some("proj-beta".to_string());
        sm.apply_event(beta_start, t2);

        let t3 = t0 + Duration::from_secs(3);
        let mut beta_stop = event(HookEventKind::Stop, "beta");
        beta_stop.termination_reason = Some("NO_TOOL_CALL".to_string());
        sm.apply_event(beta_stop, t3);

        // Snapshot sorts active sessions first ("alpha" is active, "beta" is idle).
        let sessions = sm.sessions_snapshot();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].conversation_id, "alpha");
        assert!(sessions[0].active);
        assert!(!sessions[0].focused);
        assert_eq!(sessions[1].conversation_id, "beta");
        assert!(!sessions[1].active);
        assert!(sessions[1].focused);

        assert_eq!(
            sm.active_workspace_path(),
            Some(PathBuf::from("/home/user/projects/other-repo"))
        );
        assert_eq!(sm.active_workspace_name().as_deref(), Some("other-repo"));
        assert_eq!(sm.active_project_id().as_deref(), Some("proj-beta"));

        // Focusing alpha switches workspace resolution and view state.
        assert!(sm.focus_session("alpha"));
        assert!(!sm.focus_session("missing"));
        assert_eq!(
            sm.active_workspace_path(),
            Some(PathBuf::from("/home/user/projects/agy-pets"))
        );
        assert_eq!(sm.active_workspace_name().as_deref(), Some("agy-pets"));
        assert_eq!(sm.active_project_id().as_deref(), Some("proj-alpha"));
        assert_eq!(
            sm.view_state().focused_session_id.as_deref(),
            Some("alpha")
        );

        // Record local prompt activity and verify newest-first order.
        let t4 = t0 + Duration::from_secs(4);
        sm.record_local_activity("Prompt: run tests".to_string(), ActivityKind::Prompt, t4);
        let recent = sm.recent_activity(10);
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0].kind, ActivityKind::Prompt);
        assert_eq!(recent[0].summary, "Prompt: run tests");
        assert_eq!(recent[1].kind, ActivityKind::Completed);
        assert_eq!(recent[3].summary, "Prompt: Ship milestone 5");

        // Cap at MAX_ACTIVITY_ENTRIES.
        for idx in 0..(MAX_ACTIVITY_ENTRIES + 10) {
            let mut ev = event(HookEventKind::PostToolUse, "alpha");
            ev.tool_name = Some("read_file".to_string());
            ev.tool_target = Some(format!("file_{idx}.rs"));
            sm.apply_event(ev, t4 + Duration::from_millis(idx as u64 + 1));
        }
        let capped = sm.recent_activity(100);
        assert_eq!(capped.len(), MAX_ACTIVITY_ENTRIES);
        assert_eq!(
            capped[0].summary,
            format!("Reading file_{}.rs", MAX_ACTIVITY_ENTRIES + 9)
        );

        sm.clear_activity();
        assert!(sm.recent_activity(10).is_empty());
    }

    #[test]
    fn conversation_title_ignores_raw_prompt_and_preserves_resolved_title() {
        let t0 = Instant::now();
        let mut sm = StateMachine::new(AnimationState::Idle);

        // Raw last_user_input must never populate task_title.
        let mut pre = event(HookEventKind::PreInvocation, "conv-title");
        pre.workspace_name = Some("agy-pets".to_string());
        pre.last_user_input = Some("a very long raw user prompt pasted as is".to_string());
        let v = sm.apply_event(pre, t0);
        assert_eq!(v.task_title, None);
        assert_eq!(v.project_name.as_deref(), Some("agy-pets"));
        assert!(!sm.session_has_title("conv-title"));

        // Blank title / unknown session / duplicate updates return false.
        assert!(!sm.set_conversation_title("missing", "Title"));
        assert!(!sm.set_conversation_title("conv-title", "   \n  "));
        assert!(sm.set_conversation_title("conv-title", "  Short\n  Task Title  "));
        assert!(sm.session_has_title("conv-title"));
        assert!(!sm.is_title_owned_by_other_session("conv-title", "Short Task Title"));
        assert!(sm.is_title_owned_by_other_session("other-conv", "Short Task Title"));
        assert_eq!(sm.session_project_name("conv-title").as_deref(), Some("agy-pets"));
        assert_eq!(sm.active_session_count(), 1);
        assert_eq!(sm.focused_session_id(), Some("conv-title"));
        assert_eq!(
            sm.view_state().task_title.as_deref(),
            Some("Short Task Title")
        );
        assert!(!sm.set_conversation_title("conv-title", "Short Task Title"));

        // Follow-up hook event with a new raw prompt preserves resolved task_title.
        let mut follow = event(HookEventKind::PreInvocation, "conv-title");
        follow.last_user_input = Some("another follow-up raw prompt".to_string());
        let v = sm.apply_event(follow, t0 + Duration::from_secs(1));
        assert_eq!(v.task_title.as_deref(), Some("Short Task Title"));
        assert_eq!(
            sm.recent_activity(1)[0].summary,
            "Prompt: another follow-up raw prompt"
        );

        // Explicit conversation_title in a hook payload updates task_title directly.
        let mut titled = event(HookEventKind::PreToolUse, "conv-title");
        titled.conversation_title = Some("Renamed From Hook".to_string());
        titled.tool_name = Some("read_file".to_string());
        titled.tool_target = Some("src/main.rs".to_string());
        let v = sm.apply_event(titled, t0 + Duration::from_secs(2));
        assert_eq!(v.task_title.as_deref(), Some("Renamed From Hook"));
    }
}
