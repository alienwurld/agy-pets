use std::env;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::state::events::HookEvent;

/// Optional environment variable overriding the default Unix domain socket path.
pub const SOCKET_ENV_VAR: &str = "AGY_PETS_SOCKET";

/// Maximum NDJSON line / buffered partial payload length accepted per IPC client (64 KiB).
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// NDJSON message envelope exchanged over `~/.cache/agy-pets/ipc.sock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    HookEvent(Box<HookEvent>),
    SelectPet { pet_id: String },
    ReloadPets,
    Quit,
}

/// Optional synchronous NDJSON reply returned by the daemon for control requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcReply {
    pub ok: bool,
    pub message: String,
}

impl IpcReply {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
        }
    }
}

/// Return the default IPC socket path (`~/.cache/agy-pets/ipc.sock`).
pub fn default_socket_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(env::temp_dir)
        .join("agy-pets")
        .join("ipc.sock")
}

/// Resolve the socket path from an explicit CLI override, `AGY_PETS_SOCKET`, or the default path.
pub fn resolve_socket_path(override_path: Option<&Path>) -> PathBuf {
    if let Some(path) = override_path {
        return path.to_path_buf();
    }

    if let Ok(env_path) = env::var(SOCKET_ENV_VAR) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    default_socket_path()
}

/// Serialize an `IpcMessage` into a single newline-delimited JSON line.
pub fn encode_message(msg: &IpcMessage) -> Result<Vec<u8>, String> {
    let mut bytes =
        serde_json::to_vec(msg).map_err(|e| format!("failed to serialize IPC message: {e}"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Deserialize a single JSON line into an `IpcMessage`.
pub fn decode_message(line: &str) -> Result<IpcMessage, String> {
    serde_json::from_str::<IpcMessage>(line)
        .map_err(|e| format!("failed to parse IPC message: {e}"))
}

/// Serialize an `IpcReply` into a single newline-delimited JSON line.
pub fn encode_reply(reply: &IpcReply) -> Result<Vec<u8>, String> {
    let mut bytes =
        serde_json::to_vec(reply).map_err(|e| format!("failed to serialize IPC reply: {e}"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Deserialize a single JSON line into an `IpcReply`.
pub fn decode_reply(line: &str) -> Result<IpcReply, String> {
    serde_json::from_str::<IpcReply>(line).map_err(|e| format!("failed to parse IPC reply: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::events::HookEventKind;

    #[test]
    fn round_trips_all_ipc_message_variants_and_replies() {
        let messages = vec![
            IpcMessage::HookEvent(Box::new(HookEvent {
                kind: HookEventKind::PreToolUse,
                conversation_id: "conv-123".to_string(),
                workspace_name: Some("agy-pets".to_string()),
                workspace_path: Some("/home/user/projects/agy-pets".to_string()),
                last_user_input: Some("Implement milestone 2".to_string()),
                tool_name: Some("read_file".to_string()),
                tool_target: Some("src/main.rs".to_string()),
                error: None,
                termination_reason: None,
                fully_idle: None,
                awaiting_user_input: false,
                ls_address: None,
                csrf_token: None,
                project_id: None,
                conversation_title: None,
            })),
            IpcMessage::HookEvent(Box::new(HookEvent {
                kind: HookEventKind::SessionStart,
                conversation_id: "conv-env".to_string(),
                workspace_name: Some("agy-pets".to_string()),
                workspace_path: Some("/home/user/projects/agy-pets".to_string()),
                last_user_input: None,
                tool_name: None,
                tool_target: None,
                error: None,
                termination_reason: None,
                fully_idle: None,
                awaiting_user_input: false,
                ls_address: Some("localhost:41234".to_string()),
                csrf_token: Some("csrf-secret".to_string()),
                project_id: Some("proj-99".to_string()),
                conversation_title: Some("Fixing Codex Task Title Display".to_string()),
            })),
            IpcMessage::SelectPet {
                pet_id: "roxy-migurdia".to_string(),
            },
            IpcMessage::ReloadPets,
            IpcMessage::Quit,
        ];

        for msg in messages {
            let encoded = encode_message(&msg).unwrap();
            assert!(encoded.ends_with(b"\n"));
            let line = std::str::from_utf8(&encoded).unwrap().trim_end();
            let decoded = decode_message(line).unwrap();
            assert_eq!(decoded, msg);
        }

        for reply in [
            IpcReply::ok("Switched pet to roxy-migurdia"),
            IpcReply::err("unknown pet 'missing'"),
        ] {
            let encoded = encode_reply(&reply).unwrap();
            assert!(encoded.ends_with(b"\n"));
            let line = std::str::from_utf8(&encoded).unwrap().trim_end();
            let decoded = decode_reply(line).unwrap();
            assert_eq!(decoded, reply);
        }
    }
}
