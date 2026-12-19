use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::config;
use crate::ipc::protocol::{encode_message, IpcMessage};
use crate::state::events::{HookEvent, HookEventKind};
use crate::state::tool_labels::basename_of;

const WRITE_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_STDIN_BYTES: u64 = 4 * 1024 * 1024;
const AUTOSTART_DEBOUNCE: Duration = Duration::from_secs(3);
const MAX_TEXT_CHARS: usize = 200;
const MAX_PATH_CHARS: usize = 512;

const TOOL_TARGET_KEYS: &[&str] = &[
    "Path",
    "path",
    "TargetFile",
    "file_path",
    "AbsolutePath",
    "DirectoryPath",
    "SearchPath",
    "toolSummary",
    "CommandLine",
    "command",
    "query",
    "Query",
    "Url",
    "url",
    "Role",
    "TypeName",
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHookPayload {
    hook_event_name: Option<String>,
    conversation_id: Option<String>,
    workspace_paths: Option<Vec<String>>,
    cwd: Option<String>,
    last_user_input: Option<String>,
    conversation_title: Option<String>,
    title: Option<String>,
    tool_call: Option<RawToolCall>,
    error: Option<String>,
    termination_reason: Option<String>,
    fully_idle: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawToolCall {
    name: Option<String>,
    args: Option<serde_json::Value>,
}

/// Configuration for `agy-pets emit`.
#[derive(Debug, Clone)]
pub struct EmitOptions {
    pub socket_path: PathBuf,
    pub allow_auto_start: bool,
    pub config_path: Option<PathBuf>,
}

/// Result of dispatching a hook event (used by tests and diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitOutcome {
    Ignored,
    Sent,
    AutoStarted,
    AutoStartDebounced,
    DaemonUnavailable,
}

/// Entrypoint for `agy-pets emit`: reads stdin JSON, forwards compact NDJSON to the daemon
/// (optionally auto-starting it), and **always** writes `{}` to stdout so Antigravity turns
/// are never stalled or blocked.
pub fn run_emit(opts: &EmitOptions) {
    let mut input = String::new();
    let _ = io::stdin()
        .take(MAX_STDIN_BYTES)
        .read_to_string(&mut input);

    let _ = emit_payload_str(&input, opts);

    println!("{{}}");
    let _ = io::stdout().flush();
}

/// Parse an Antigravity camelCase hook JSON payload into a compact `HookEvent`.
pub fn parse_hook_payload(raw_json: &str) -> Option<HookEvent> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return None;
    }

    let raw: RawHookPayload = serde_json::from_str(trimmed).ok()?;
    let kind = raw
        .hook_event_name
        .as_deref()
        .and_then(HookEventKind::from_hook_name)
        .or_else(|| infer_kind_from_payload(&raw))?;

    let conversation_id = raw
        .conversation_id
        .as_deref()
        .and_then(|s| compact_text(s, MAX_TEXT_CHARS))
        .unwrap_or_else(|| "default".to_string());

    let workspace_path = raw
        .workspace_paths
        .as_deref()
        .and_then(|paths| {
            paths
                .iter()
                .find_map(|p| sanitize_path_text(p, MAX_PATH_CHARS))
        })
        .or_else(|| {
            raw.cwd
                .as_deref()
                .and_then(|p| sanitize_path_text(p, MAX_PATH_CHARS))
        });

    let workspace_name = raw
        .workspace_paths
        .as_deref()
        .and_then(|paths| {
            paths
                .iter()
                .find_map(|p| basename_of(p))
                .map(ToString::to_string)
        })
        .or_else(|| {
            raw.cwd
                .as_deref()
                .and_then(basename_of)
                .map(ToString::to_string)
        })
        .and_then(|s| compact_text(&s, MAX_TEXT_CHARS));

    let last_user_input = raw
        .last_user_input
        .as_deref()
        .and_then(|s| compact_text(s, MAX_TEXT_CHARS));

    let conversation_title = raw
        .conversation_title
        .as_deref()
        .or(raw.title.as_deref())
        .and_then(|s| compact_text(s, MAX_TEXT_CHARS));

    let (tool_name, tool_target, awaiting_user_input) = match raw.tool_call {
        Some(tc) => {
            let name = tc
                .name
                .as_deref()
                .and_then(|s| compact_text(s, MAX_TEXT_CHARS));
            let target = tc.args.as_ref().and_then(extract_tool_target);
            let awaiting = tc
                .args
                .as_ref()
                .is_some_and(extract_awaiting_user_input);
            (name, target, awaiting)
        }
        None => (None, None, false),
    };

    let error = raw
        .error
        .as_deref()
        .and_then(|s| compact_text(s, MAX_TEXT_CHARS));

    let termination_reason = raw
        .termination_reason
        .as_deref()
        .and_then(|s| compact_text(s, MAX_TEXT_CHARS));

    Some(HookEvent {
        kind,
        conversation_id,
        workspace_name,
        workspace_path,
        last_user_input,
        tool_name,
        tool_target,
        error,
        termination_reason,
        fully_idle: raw.fully_idle,
        awaiting_user_input,
        ls_address: None,
        csrf_token: None,
        project_id: None,
        conversation_title,
    })
}

/// Attach Antigravity `ConversationService` environment context (`ANTIGRAVITY_LS_ADDRESS`,
/// `ANTIGRAVITY_CSRF_TOKEN`, `ANTIGRAVITY_PROJECT_ID`) from the hook process environment.
pub fn attach_antigravity_env(event: &mut HookEvent) {
    attach_antigravity_env_from(event, |key| env::var(key).ok());
}

fn attach_antigravity_env_from<F>(event: &mut HookEvent, lookup: F)
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(addr) = lookup("ANTIGRAVITY_LS_ADDRESS")
        .as_deref()
        .and_then(|s| sanitize_path_text(s, MAX_PATH_CHARS))
    {
        event.ls_address = Some(addr);
    }
    if let Some(token) = lookup("ANTIGRAVITY_CSRF_TOKEN")
        .as_deref()
        .and_then(|s| sanitize_path_text(s, MAX_PATH_CHARS))
    {
        event.csrf_token = Some(token);
    }
    if let Some(proj) = lookup("ANTIGRAVITY_PROJECT_ID")
        .as_deref()
        .and_then(|s| sanitize_path_text(s, MAX_PATH_CHARS))
    {
        event.project_id = Some(proj);
    }
}

/// Dispatch an in-memory JSON payload string to the companion socket (or auto-start the daemon).
pub fn emit_payload_str(raw_json: &str, opts: &EmitOptions) -> EmitOutcome {
    let Some(mut event) = parse_hook_payload(raw_json) else {
        return EmitOutcome::Ignored;
    };
    attach_antigravity_env(&mut event);

    let Ok(bytes) = encode_message(&IpcMessage::HookEvent(Box::new(event.clone()))) else {
        return EmitOutcome::Ignored;
    };

    if send_to_socket(&opts.socket_path, &bytes).is_ok() {
        return EmitOutcome::Sent;
    }

    if !opts.allow_auto_start
        || !event.should_auto_start()
        || !config::auto_start_from_hooks(opts.config_path.as_deref())
    {
        return EmitOutcome::DaemonUnavailable;
    }

    if !has_gui_display() {
        return EmitOutcome::DaemonUnavailable;
    }

    let stamp_path = autostart_stamp_path(&opts.socket_path);
    if is_debounced(&stamp_path, SystemTime::now()) {
        return EmitOutcome::AutoStartDebounced;
    }

    let _ = touch_stamp(&stamp_path);
    match spawn_detached_daemon(&opts.socket_path, event.auto_start_initial_state_name()) {
        Ok(()) => EmitOutcome::AutoStarted,
        Err(_) => EmitOutcome::DaemonUnavailable,
    }
}

fn infer_kind_from_payload(raw: &RawHookPayload) -> Option<HookEventKind> {
    if raw.termination_reason.is_some() {
        Some(HookEventKind::Stop)
    } else if raw.tool_call.is_some() {
        Some(HookEventKind::PreToolUse)
    } else {
        None
    }
}

fn extract_tool_target(args: &serde_json::Value) -> Option<String> {
    let obj = args.as_object()?;
    for key in TOOL_TARGET_KEYS {
        if let Some(val) = obj.get(*key).and_then(|v| v.as_str()) {
            if let Some(compacted) = compact_text(val, MAX_TEXT_CHARS) {
                return Some(compacted);
            }
        }
    }
    None
}

fn extract_awaiting_user_input(args: &serde_json::Value) -> bool {
    let Some(obj) = args.as_object() else {
        return false;
    };
    if obj
        .get("RequestFeedback")
        .or_else(|| obj.get("requestFeedback"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return true;
    }
    obj.get("ArtifactMetadata")
        .or_else(|| obj.get("artifactMetadata"))
        .and_then(|m| m.as_object())
        .and_then(|m| {
            m.get("RequestFeedback")
                .or_else(|| m.get("requestFeedback"))
                .and_then(|v| v.as_bool())
        })
        == Some(true)
}

fn sanitize_path_text(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let truncated: String = trimmed.chars().take(max_chars).collect();
    Some(truncated)
}

fn compact_text(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed: Vec<&str> = raw.split_whitespace().collect();
    if collapsed.is_empty() {
        return None;
    }

    let joined = collapsed.join(" ");
    let mut chars = joined.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    Some(truncated)
}

fn send_to_socket(socket_path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket_path)?;
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    stream.write_all(bytes)
}

fn has_gui_display() -> bool {
    env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn autostart_stamp_path(socket_path: &Path) -> PathBuf {
    match socket_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => parent.join("autostart.stamp"),
        None => env::temp_dir().join("agy-pets-autostart.stamp"),
    }
}

fn is_debounced(stamp_path: &Path, now: SystemTime) -> bool {
    let Ok(meta) = fs::metadata(stamp_path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    match now.duration_since(modified) {
        Ok(age) => age < AUTOSTART_DEBOUNCE,
        Err(_) => false,
    }
}

fn touch_stamp(stamp_path: &Path) -> io::Result<()> {
    if let Some(parent) = stamp_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(stamp_path)?;
    file.write_all(b"1")
}

fn resolve_daemon_exe() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    if exe.file_name().and_then(|n| n.to_str()) == Some("agy-pets-emit") {
        let sibling = exe.with_file_name("agy-pets");
        if sibling.is_file() {
            return Ok(sibling);
        }
        return Ok(PathBuf::from("agy-pets"));
    }
    Ok(exe)
}

fn spawn_detached_daemon(socket_path: &Path, initial_state: &str) -> io::Result<()> {
    let exe = resolve_daemon_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("daemon")
        .arg("--socket")
        .arg(socket_path)
        .arg("--state")
        .arg(initial_state)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Start a fresh session so the Antigravity hook runner does not wait on or signal the daemon.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let _child = cmd.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use std::time::{Instant, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-emitter-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parses_all_five_hook_payloads_and_strips_large_content() {
        let session_start = r#"{
            "conversationId": "conv-1",
            "workspacePaths": ["/home/user/projects/agy-pets"],
            "hookEventName": "SessionStart",
            "cwd": "/home/user/projects/agy-pets"
        }"#;
        let ev = parse_hook_payload(session_start).unwrap();
        assert_eq!(ev.kind, HookEventKind::SessionStart);
        assert_eq!(ev.conversation_id, "conv-1");
        assert_eq!(ev.workspace_name.as_deref(), Some("agy-pets"));
        assert_eq!(
            ev.workspace_path.as_deref(),
            Some("/home/user/projects/agy-pets")
        );
        assert!(ev.should_auto_start());

        // Paths with internal spaces must be preserved intact in workspace_path.
        let spaced_path_payload = r#"{
            "conversationId": "conv-spaces",
            "cwd": "  /home/user/My Projects/agy pets  ",
            "hookEventName": "SessionStart"
        }"#;
        let spaced_ev = parse_hook_payload(spaced_path_payload).unwrap();
        assert_eq!(spaced_ev.workspace_name.as_deref(), Some("agy pets"));
        assert_eq!(
            spaced_ev.workspace_path.as_deref(),
            Some("/home/user/My Projects/agy pets")
        );

        let pre_inv = r#"{
            "conversationId": "conv-1",
            "lastUserInput": "Fix the\nfailing test",
            "conversationTitle": "  Fix failing\n  test  ",
            "hookEventName": "PreInvocation"
        }"#;
        let ev = parse_hook_payload(pre_inv).unwrap();
        assert_eq!(ev.kind, HookEventKind::PreInvocation);
        assert_eq!(ev.last_user_input.as_deref(), Some("Fix the failing test"));
        assert_eq!(ev.conversation_title.as_deref(), Some("Fix failing test"));
        assert!(ev.should_auto_start());

        let title_fallback = r#"{
            "conversationId": "conv-2",
            "title": "  Short   Task Title  ",
            "hookEventName": "SessionStart"
        }"#;
        let ev_title = parse_hook_payload(title_fallback).unwrap();
        assert_eq!(
            ev_title.conversation_title.as_deref(),
            Some("Short Task Title")
        );

        // Giant write_file Content must NOT leak into tool_target; Path takes priority.
        let huge_content = "x".repeat(50_000);
        let pre_tool = format!(
            r#"{{
                "conversationId": "conv-1",
                "hookEventName": "PreToolUse",
                "toolCall": {{
                    "id": "toolu_01",
                    "name": "write_file",
                    "args": {{
                        "Content": "{huge_content}",
                        "Path": "/home/user/projects/agy-pets/src/lib.rs"
                    }}
                }}
            }}"#
        );
        let ev = parse_hook_payload(&pre_tool).unwrap();
        assert_eq!(ev.kind, HookEventKind::PreToolUse);
        assert_eq!(ev.tool_name.as_deref(), Some("write_file"));
        assert_eq!(
            ev.tool_target.as_deref(),
            Some("/home/user/projects/agy-pets/src/lib.rs")
        );
        assert!(!ev.awaiting_user_input);
        assert!(!ev.should_auto_start());

        let feedback_post_tool = r#"{
            "conversationId": "conv-1",
            "hookEventName": "PostToolUse",
            "toolCall": {
                "name": "write_file",
                "args": {
                    "Path": "/tmp/plan.md",
                    "ArtifactMetadata": { "RequestFeedback": true, "UserFacing": true }
                }
            }
        }"#;
        let feedback_ev = parse_hook_payload(feedback_post_tool).unwrap();
        assert!(feedback_ev.awaiting_user_input);

        let post_tool = r#"{
            "conversationId": "conv-1",
            "hookEventName": "PostToolUse",
            "toolCall": { "name": "run_command", "args": { "CommandLine": "cargo test" } },
            "error": "exit status 1"
        }"#;
        let ev = parse_hook_payload(post_tool).unwrap();
        assert_eq!(ev.kind, HookEventKind::PostToolUse);
        assert_eq!(ev.error.as_deref(), Some("exit status 1"));

        let stop = r#"{
            "conversationId": "conv-1",
            "hookEventName": "Stop",
            "terminationReason": "NO_TOOL_CALL",
            "error": "",
            "fullyIdle": true
        }"#;
        let ev = parse_hook_payload(stop).unwrap();
        assert_eq!(ev.kind, HookEventKind::Stop);
        assert_eq!(ev.termination_reason.as_deref(), Some("NO_TOOL_CALL"));
        assert_eq!(ev.error, None);
        assert_eq!(ev.fully_idle, Some(true));
    }

    #[test]
    fn ignores_empty_or_malformed_json() {
        assert_eq!(parse_hook_payload(""), None);
        assert_eq!(parse_hook_payload("   \n "), None);
        assert_eq!(parse_hook_payload("{not json"), None);
        assert_eq!(parse_hook_payload(r#"{"hookEventName":"Unknown"}"#), None);
    }

    #[test]
    fn sends_ndjson_over_unix_socket_quickly() {
        let root = temp_dir("roundtrip");
        let sock_path = root.join("ipc.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = io::BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            crate::ipc::protocol::decode_message(line.trim()).unwrap()
        });

        let opts = EmitOptions {
            socket_path: sock_path.clone(),
            allow_auto_start: false,
            config_path: None,
        };
        let payload = r#"{
            "conversationId": "conv-rt",
            "hookEventName": "PreToolUse",
            "toolCall": { "name": "read_file", "args": { "Path": "src/main.rs" } }
        }"#;

        let t0 = Instant::now();
        let outcome = emit_payload_str(payload, &opts);
        let elapsed = t0.elapsed();

        assert_eq!(outcome, EmitOutcome::Sent);
        assert!(
            elapsed < Duration::from_millis(50),
            "emit took {:?}",
            elapsed
        );

        let received = server_thread.join().unwrap();
        match received {
            IpcMessage::HookEvent(ev) => {
                assert_eq!(ev.conversation_id, "conv-rt");
                assert_eq!(ev.tool_name.as_deref(), Some("read_file"));
                assert_eq!(ev.tool_target.as_deref(), Some("src/main.rs"));
            }
            other => panic!("unexpected IPC message: {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn autostart_gating_and_debounce_checks() {
        let root = temp_dir("autostart");
        let sock_path = root.join("missing.sock");
        let cfg_path = root.join("config.toml");

        fs::write(&cfg_path, "auto_start_from_hooks = false\n").unwrap();

        let start_payload = r#"{"conversationId":"c1","hookEventName":"SessionStart"}"#;
        let stop_payload =
            r#"{"conversationId":"c1","hookEventName":"Stop","terminationReason":"NO_TOOL_CALL"}"#;

        // 1. Disabled by CLI option
        assert_eq!(
            emit_payload_str(
                start_payload,
                &EmitOptions {
                    socket_path: sock_path.clone(),
                    allow_auto_start: false,
                    config_path: None,
                }
            ),
            EmitOutcome::DaemonUnavailable
        );

        // 2. Disabled by config.toml
        assert_eq!(
            emit_payload_str(
                start_payload,
                &EmitOptions {
                    socket_path: sock_path.clone(),
                    allow_auto_start: true,
                    config_path: Some(cfg_path.clone()),
                }
            ),
            EmitOutcome::DaemonUnavailable
        );

        // 3. Stop / PostToolUse never auto-start even when enabled
        fs::write(&cfg_path, "auto_start_from_hooks = true\n").unwrap();
        assert_eq!(
            emit_payload_str(
                stop_payload,
                &EmitOptions {
                    socket_path: sock_path.clone(),
                    allow_auto_start: true,
                    config_path: Some(cfg_path.clone()),
                }
            ),
            EmitOutcome::DaemonUnavailable
        );

        // 4. Stamp file debouncing
        let stamp = autostart_stamp_path(&sock_path);
        assert!(!is_debounced(&stamp, SystemTime::now()));
        touch_stamp(&stamp).unwrap();
        assert!(is_debounced(&stamp, SystemTime::now()));
        assert!(!is_debounced(
            &stamp,
            SystemTime::now() + AUTOSTART_DEBOUNCE + Duration::from_millis(10)
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn attaches_antigravity_env_fields_and_ignores_blank_or_multiline() {
        let mut ev = parse_hook_payload(
            r#"{"conversationId":"c-env","hookEventName":"SessionStart"}"#,
        )
        .unwrap();
        assert_eq!(ev.ls_address, None);
        assert_eq!(ev.csrf_token, None);
        assert_eq!(ev.project_id, None);

        attach_antigravity_env_from(&mut ev, |key| match key {
            "ANTIGRAVITY_LS_ADDRESS" => Some("  localhost:45678  ".to_string()),
            "ANTIGRAVITY_CSRF_TOKEN" => Some("tok-123".to_string()),
            "ANTIGRAVITY_PROJECT_ID" => Some("proj-abc".to_string()),
            _ => None,
        });
        assert_eq!(ev.ls_address.as_deref(), Some("localhost:45678"));
        assert_eq!(ev.csrf_token.as_deref(), Some("tok-123"));
        assert_eq!(ev.project_id.as_deref(), Some("proj-abc"));

        let mut ev_bad = parse_hook_payload(
            r#"{"conversationId":"c-env2","hookEventName":"SessionStart"}"#,
        )
        .unwrap();
        attach_antigravity_env_from(&mut ev_bad, |key| match key {
            "ANTIGRAVITY_LS_ADDRESS" => Some("   ".to_string()),
            "ANTIGRAVITY_CSRF_TOKEN" => Some("line1\nline2".to_string()),
            "ANTIGRAVITY_PROJECT_ID" => Some("\r".to_string()),
            _ => None,
        });
        assert_eq!(ev_bad.ls_address, None);
        assert_eq!(ev_bad.csrf_token, None);
        assert_eq!(ev_bad.project_id, None);
    }
}
