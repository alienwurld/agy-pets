use serde::{Deserialize, Serialize};

/// Supported Antigravity lifecycle hook event types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEventKind {
    SessionStart,
    PreInvocation,
    PreToolUse,
    PostToolUse,
    Stop,
}

impl HookEventKind {
    /// Parse an Antigravity `hookEventName` (camelCase or snake_case, case-insensitive).
    pub fn from_hook_name(name: &str) -> Option<Self> {
        let normalized: String = name
            .trim()
            .chars()
            .filter(|c| *c != '_' && *c != '-')
            .flat_map(|c| c.to_lowercase())
            .collect();

        match normalized.as_str() {
            "sessionstart" => Some(Self::SessionStart),
            "preinvocation" => Some(Self::PreInvocation),
            "pretooluse" => Some(Self::PreToolUse),
            "posttooluse" => Some(Self::PostToolUse),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// Compact normalized lifecycle event transferred from `agy-pets-emit` to the companion daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEvent {
    pub kind: HookEventKind,
    pub conversation_id: String,
    #[serde(default)]
    pub workspace_name: Option<String>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub last_user_input: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_target: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub termination_reason: Option<String>,
    #[serde(default)]
    pub fully_idle: Option<bool>,
    #[serde(default)]
    pub awaiting_user_input: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ls_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csrf_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_title: Option<String>,
}

impl HookEvent {
    /// Return `true` if this event may spawn an unstarted companion daemon.
    pub fn should_auto_start(&self) -> bool {
        matches!(
            self.kind,
            HookEventKind::SessionStart | HookEventKind::PreInvocation
        )
    }

    /// CLI `--state` argument passed when auto-starting the companion for this hook event.
    pub fn auto_start_initial_state_name(&self) -> &'static str {
        match self.kind {
            HookEventKind::SessionStart => "waving",
            HookEventKind::PreInvocation => "running",
            _ => "idle",
        }
    }
}
