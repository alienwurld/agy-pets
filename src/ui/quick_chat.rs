use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use agy_pets::config::expand_tilde;
use gtk::glib;
use gtk::prelude::*;
use serde::{Deserialize, Serialize};

use crate::platform::x11;
use crate::ui::menu::{self, PopoverPlacement};

/// Environment variable overriding the optional local Antigravity prompt bridge socket path.
pub const BRIDGE_SOCKET_ENV_VAR: &str = "AGY_PETS_BRIDGE_SOCKET";
/// Environment variable overriding the `agy` CLI executable path.
pub const AGY_CLI_ENV_VAR: &str = "AGY_CLI_PATH";

const BRIDGE_WRITE_TIMEOUT: Duration = Duration::from_millis(150);
const BRIDGE_READ_TIMEOUT: Duration = Duration::from_millis(500);
const CONVERSATION_CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const CONVERSATION_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const CONVERSATION_READ_TIMEOUT: Duration = Duration::from_secs(8);
const CONVERSATION_META_CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
const CONVERSATION_META_WRITE_TIMEOUT: Duration = Duration::from_secs(1);
const CONVERSATION_META_READ_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HTTP_RESPONSE_BYTES: usize = 1024 * 1024;
const DEFAULT_HINT_TEXT: &str = "Enter to send · Esc to close";

/// Runtime context supplied to `PromptDispatcher` backends.
#[derive(Debug, Clone, Default)]
pub struct PromptContext {
    pub workspace_dir: Option<PathBuf>,
    pub workspace_name: Option<String>,
    pub conversation_id: Option<String>,
    pub project_id: Option<String>,
    pub ls_address: Option<String>,
    pub csrf_token: Option<String>,
    pub model: Option<String>,
    pub agy_cli_path: Option<PathBuf>,
    pub bridge_socket: Option<PathBuf>,
    pub focus_chat_shortcut: Option<String>,
    pub submit_chat_shortcut: Option<String>,
    pub clipboard_prepared: bool,
    pub clipboard_paste_probe: Option<x11::ClipboardPasteProbe>,
}

/// Active dispatch transport used by `PromptDispatcher`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchBackend {
    ConversationService,
    LocalBridge,
    AgyCli,
    AntigravityWindow,
    Unavailable,
}

impl DispatchBackend {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::ConversationService => "Antigravity API",
            Self::LocalBridge => "Bridge",
            Self::AgyCli => "agy CLI",
            Self::AntigravityWindow => "Antigravity",
            Self::Unavailable => "Not connected",
        }
    }
}

/// Successful prompt dispatch outcome shown in popover feedback and status pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchOutcome {
    pub backend: DispatchBackend,
    pub message: String,
    pub focused_window: bool,
}

/// Pluggable prompt transport backend.
pub trait PromptBackend: Send + Sync {
    fn kind(&self) -> DispatchBackend;
    fn is_available(&self, ctx: &PromptContext) -> bool;
    fn dispatch(&self, prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String>;
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateConversationRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    prompt: [PromptTextItem<'a>; 1],
}

#[derive(Debug, Serialize)]
struct PromptTextItem<'a> {
    text: &'a str,
}

#[derive(Debug, Deserialize)]
struct ConnectErrorReply {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GetConversationRequest<'a> {
    conversation_id: &'a str,
}

#[derive(Debug, Deserialize)]
struct GetConversationResponse {
    #[serde(default)]
    annotations: Option<ConversationAnnotations>,
    #[serde(default)]
    conversation: Option<ConversationEnvelope>,
}

#[derive(Debug, Deserialize)]
struct ConversationEnvelope {
    #[serde(default)]
    annotations: Option<ConversationAnnotations>,
}

#[derive(Debug, Deserialize)]
struct ConversationAnnotations {
    #[serde(default)]
    title: Option<String>,
}

/// Fetch the authoritative conversation title (`annotations.title`) from Antigravity's
/// local `ConversationService/GetConversation` endpoint. Intentionally ignores `state.summary`
/// because live responses store the raw user prompt there.
pub fn fetch_conversation_title(
    ls_address: &str,
    csrf_token: &str,
    conversation_id: &str,
) -> Result<Option<String>, String> {
    let conv_id = conversation_id.trim();
    if conv_id.is_empty() || conv_id == "default" {
        return Ok(None);
    }

    let addr = ConversationServiceBackend::normalize_address(ls_address)
        .ok_or_else(|| "Antigravity server address unavailable".to_string())?;
    let token = csrf_token.trim();
    if token.is_empty() || token.contains('\r') || token.contains('\n') {
        return Err("Antigravity CSRF token unavailable".to_string());
    }

    let payload = GetConversationRequest {
        conversation_id: conv_id,
    };
    let body = serde_json::to_vec(&payload)
        .map_err(|e| format!("failed to serialize GetConversation payload: {e}"))?;

    let mut request = format!(
        "POST /product.v1.ConversationService/GetConversation HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Content-Type: application/json\r\n\
         Connect-Protocol-Version: 1\r\n\
         x-antigravity-csrf-token: {token}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(&body);

    let mut stream =
        ConversationServiceBackend::connect_stream_with_timeout(addr, CONVERSATION_META_CONNECT_TIMEOUT)?;
    let _ = stream.set_write_timeout(Some(CONVERSATION_META_WRITE_TIMEOUT));
    let _ = stream.set_read_timeout(Some(CONVERSATION_META_READ_TIMEOUT));
    stream
        .write_all(&request)
        .map_err(|e| format!("failed requesting conversation metadata from Antigravity: {e}"))?;
    let _ = stream.flush();

    let mut raw_resp = Vec::with_capacity(1024);
    let mut limited = stream.take(MAX_HTTP_RESPONSE_BYTES as u64);
    limited
        .read_to_end(&mut raw_resp)
        .map_err(|e| format!("failed reading Antigravity conversation metadata: {e}"))?;

    let (status, resp_body) = parse_http_response(&raw_resp)?;
    if !(200..300).contains(&status) {
        let detail = serde_json::from_slice::<ConnectErrorReply>(&resp_body)
            .ok()
            .and_then(|err| err.message)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());

        return match detail {
            Some(msg) => Err(format!("Antigravity returned HTTP {status}: {msg}")),
            None => Err(format!("Antigravity returned HTTP {status}")),
        };
    }

    let parsed: GetConversationResponse = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("failed to parse GetConversation response: {e}"))?;
    let raw_title = parsed
        .annotations
        .and_then(|a| a.title)
        .or_else(|| parsed.conversation.and_then(|c| c.annotations).and_then(|a| a.title));
    let normalized = raw_title.and_then(|t| {
        let collapsed: Vec<&str> = t.split_whitespace().collect();
        if collapsed.is_empty() {
            None
        } else {
            Some(collapsed.join(" "))
        }
    });
    Ok(normalized)
}

/// Dispatches prompts directly into Antigravity's local `ConversationService/CreateConversation` API.
#[derive(Debug, Default)]
pub struct ConversationServiceBackend;

impl ConversationServiceBackend {
    fn normalize_address(raw: &str) -> Option<&str> {
        let trimmed = raw
            .trim()
            .strip_prefix("http://")
            .unwrap_or(raw.trim())
            .trim_end_matches('/');
        if trimmed.is_empty() || trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('/') {
            None
        } else {
            Some(trimmed)
        }
    }

    fn connect_stream(addr: &str) -> Result<TcpStream, String> {
        Self::connect_stream_with_timeout(addr, CONVERSATION_CONNECT_TIMEOUT)
    }

    fn connect_stream_with_timeout(addr: &str, timeout: Duration) -> Result<TcpStream, String> {
        let addrs: Vec<_> = addr
            .to_socket_addrs()
            .map_err(|e| format!("failed to resolve Antigravity address '{addr}': {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("no socket addresses resolved for '{addr}'"));
        }

        let mut last_err = None;
        for sock_addr in addrs {
            match TcpStream::connect_timeout(&sock_addr, timeout) {
                Ok(stream) => return Ok(stream),
                Err(err) => last_err = Some(err),
            }
        }

        Err(format!(
            "failed to connect to Antigravity ({addr}): {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "connection refused".to_string())
        ))
    }
}

impl PromptBackend for ConversationServiceBackend {
    fn kind(&self) -> DispatchBackend {
        DispatchBackend::ConversationService
    }

    fn is_available(&self, ctx: &PromptContext) -> bool {
        let has_addr = ctx
            .ls_address
            .as_deref()
            .and_then(Self::normalize_address)
            .is_some();
        let has_token = ctx
            .csrf_token
            .as_deref()
            .map(str::trim)
            .is_some_and(|t| !t.is_empty() && !t.contains('\r') && !t.contains('\n'));
        has_addr && has_token
    }

    fn dispatch(&self, prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String> {
        let addr = ctx
            .ls_address
            .as_deref()
            .and_then(Self::normalize_address)
            .ok_or_else(|| "Antigravity server address unavailable".to_string())?;
        let token = ctx
            .csrf_token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.contains('\r') && !t.contains('\n'))
            .ok_or_else(|| "Antigravity CSRF token unavailable".to_string())?;

        let payload = CreateConversationRequest {
            project_id: ctx
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            model: ctx
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            prompt: [PromptTextItem { text: prompt }],
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|e| format!("failed to serialize CreateConversation payload: {e}"))?;

        let mut request = format!(
            "POST /product.v1.ConversationService/CreateConversation HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Content-Type: application/json\r\n\
             Connect-Protocol-Version: 1\r\n\
             x-antigravity-csrf-token: {token}\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(&body);

        let mut stream = Self::connect_stream(addr)?;
        let _ = stream.set_write_timeout(Some(CONVERSATION_WRITE_TIMEOUT));
        let _ = stream.set_read_timeout(Some(CONVERSATION_READ_TIMEOUT));
        stream
            .write_all(&request)
            .map_err(|e| format!("failed sending prompt to Antigravity: {e}"))?;
        let _ = stream.flush();

        let mut raw_resp = Vec::with_capacity(1024);
        let mut limited = stream.take(MAX_HTTP_RESPONSE_BYTES as u64);
        limited
            .read_to_end(&mut raw_resp)
            .map_err(|e| format!("failed reading Antigravity response: {e}"))?;

        let (status, resp_body) = parse_http_response(&raw_resp)?;
        if (200..300).contains(&status) {
            return Ok(DispatchOutcome {
                backend: DispatchBackend::ConversationService,
                message: "Sent to Antigravity".to_string(),
                focused_window: false,
            });
        }

        let detail = serde_json::from_slice::<ConnectErrorReply>(&resp_body)
            .ok()
            .and_then(|err| err.message)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());

        match detail {
            Some(msg) => Err(format!("Antigravity returned HTTP {status}: {msg}")),
            None => Err(format!("Antigravity returned HTTP {status}")),
        }
    }
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let (header_bytes, body_raw) = if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
    {
        (&raw[..pos], &raw[pos + 4..])
    } else if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
        (&raw[..pos], &raw[pos + 2..])
    } else {
        return Err("invalid HTTP response from Antigravity".to_string());
    };

    let header_text = std::str::from_utf8(header_bytes)
        .map_err(|_| "non-UTF8 HTTP headers from Antigravity".to_string())?;
    let mut lines = header_text.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| "empty HTTP response from Antigravity".to_string())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("malformed HTTP status line '{status_line}'"))?;

    let is_chunked = lines.any(|line| {
        if let Some((name, val)) = line.split_once(':') {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
        } else {
            false
        }
    });

    let body = if is_chunked {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };

    Ok((status, body))
}

fn decode_chunked_body(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(eol) = input.windows(2).position(|w| w == b"\r\n") {
        let size_line = std::str::from_utf8(&input[..eol])
            .map_err(|_| "invalid chunked encoding from Antigravity".to_string())?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| format!("invalid HTTP chunk size '{hex_part}'"))?;
        input = &input[eol + 2..];
        if chunk_len == 0 {
            break;
        }
        if input.len() < chunk_len {
            out.extend_from_slice(input);
            break;
        }
        out.extend_from_slice(&input[..chunk_len]);
        input = &input[chunk_len..];
        if input.starts_with(b"\r\n") {
            input = &input[2..];
        }
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
struct BridgeSendPrompt<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    prompt: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conversation_id: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct BridgeReply {
    ok: bool,
    #[serde(default)]
    message: Option<String>,
}

/// Dispatches prompts over an optional local Antigravity prompt bridge Unix socket.
#[derive(Debug, Default)]
pub struct LocalBridgeBackend;

impl LocalBridgeBackend {
    pub fn resolve_socket_path(ctx: &PromptContext) -> PathBuf {
        if let Some(path) = ctx.bridge_socket.as_ref() {
            return path.clone();
        }
        if let Ok(raw) = env::var(BRIDGE_SOCKET_ENV_VAR) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return expand_tilde(trimmed);
            }
        }
        dirs::cache_dir()
            .unwrap_or_else(env::temp_dir)
            .join("agy-pets")
            .join("bridge.sock")
    }
}

impl PromptBackend for LocalBridgeBackend {
    fn kind(&self) -> DispatchBackend {
        DispatchBackend::LocalBridge
    }

    fn is_available(&self, ctx: &PromptContext) -> bool {
        let sock = Self::resolve_socket_path(ctx);
        sock.exists() && UnixStream::connect(&sock).is_ok()
    }

    fn dispatch(&self, prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String> {
        let sock = Self::resolve_socket_path(ctx);
        let mut stream = UnixStream::connect(&sock)
            .map_err(|e| format!("local bridge unavailable ({}): {e}", sock.display()))?;
        let _ = stream.set_write_timeout(Some(BRIDGE_WRITE_TIMEOUT));
        let _ = stream.set_read_timeout(Some(BRIDGE_READ_TIMEOUT));

        let payload = BridgeSendPrompt {
            msg_type: "send_prompt",
            prompt,
            workspace_dir: ctx
                .workspace_dir
                .as_ref()
                .map(|p| p.display().to_string()),
            conversation_id: ctx.conversation_id.as_deref(),
        };
        let mut bytes = serde_json::to_vec(&payload)
            .map_err(|e| format!("failed to serialize bridge prompt: {e}"))?;
        bytes.push(b'\n');

        stream
            .write_all(&bytes)
            .map_err(|e| format!("failed writing to local bridge: {e}"))?;
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Write);

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => Ok(DispatchOutcome {
                backend: DispatchBackend::LocalBridge,
                message: "Sent via Antigravity bridge".to_string(),
                focused_window: false,
            }),
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    return Ok(DispatchOutcome {
                        backend: DispatchBackend::LocalBridge,
                        message: "Sent via Antigravity bridge".to_string(),
                        focused_window: false,
                    });
                }
                match serde_json::from_str::<BridgeReply>(trimmed) {
                    Ok(reply) if reply.ok => Ok(DispatchOutcome {
                        backend: DispatchBackend::LocalBridge,
                        message: reply
                            .message
                            .filter(|m| !m.trim().is_empty())
                            .unwrap_or_else(|| "Sent via Antigravity bridge".to_string()),
                        focused_window: false,
                    }),
                    Ok(reply) => Err(reply
                        .message
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| "Antigravity bridge rejected prompt".to_string())),
                    Err(_) => Ok(DispatchOutcome {
                        backend: DispatchBackend::LocalBridge,
                        message: "Sent via Antigravity bridge".to_string(),
                        focused_window: false,
                    }),
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(DispatchOutcome {
                    backend: DispatchBackend::LocalBridge,
                    message: "Sent via Antigravity bridge".to_string(),
                    focused_window: false,
                })
            }
            Err(err) => Err(format!("bridge reply failed: {err}")),
        }
    }
}

/// Dispatches prompts via `agy -p "<prompt>"` detached in the active workspace directory.
#[derive(Debug, Default)]
pub struct AgyCliBackend;

impl AgyCliBackend {
    pub fn resolve_binary(ctx: &PromptContext) -> Option<PathBuf> {
        if let Some(explicit) = ctx.agy_cli_path.as_ref() {
            if is_executable_file(explicit) {
                return Some(explicit.clone());
            }
        }

        if let Ok(raw) = env::var(AGY_CLI_ENV_VAR) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let candidate = expand_tilde(trimmed);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        if let Some(path_os) = env::var_os("PATH") {
            for dir in env::split_paths(&path_os) {
                let candidate = dir.join("agy");
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        if let Some(home) = dirs::home_dir() {
            let local_bin = home.join(".local").join("bin").join("agy");
            if is_executable_file(&local_bin) {
                return Some(local_bin);
            }
        }

        None
    }
}

impl PromptBackend for AgyCliBackend {
    fn kind(&self) -> DispatchBackend {
        DispatchBackend::AgyCli
    }

    fn is_available(&self, ctx: &PromptContext) -> bool {
        Self::resolve_binary(ctx).is_some()
    }

    fn dispatch(&self, prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String> {
        let bin = Self::resolve_binary(ctx)
            .ok_or_else(|| "agy CLI binary is not available".to_string())?;

        let mut cmd = Command::new(&bin);
        cmd.arg("-p")
            .arg(prompt)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Some(dir) = ctx.workspace_dir.as_ref().filter(|d| d.is_dir()) {
            cmd.current_dir(dir);
        }

        // Detach into its own session so the companion UI never blocks on CLI completion.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }

        cmd.spawn()
            .map_err(|e| format!("failed to launch {}: {e}", bin.display()))?;

        Ok(DispatchOutcome {
            backend: DispatchBackend::AgyCli,
            message: "Dispatched via agy CLI".to_string(),
            focused_window: false,
        })
    }
}

type WindowAvailableFn = Box<dyn Fn() -> bool + Send + Sync>;
type WindowSubmitFn = Box<
    dyn Fn(Option<&str>, Option<&str>, &str, Option<&x11::ClipboardPasteProbe>) -> Result<(), String>
        + Send
        + Sync,
>;

/// Dispatches prompts directly into an open Antigravity window's chat input via X11 focus, paste, and submit.
pub struct AntigravityWindowBackend {
    available_fn: WindowAvailableFn,
    submit_fn: WindowSubmitFn,
}

impl AntigravityWindowBackend {
    pub fn x11_default() -> Self {
        Self {
            available_fn: Box::new(x11::has_antigravity_window),
            submit_fn: Box::new(x11::focus_antigravity_and_submit_clipboard_with_probe),
        }
    }

    #[cfg(test)]
    pub fn with_hooks<A, S>(available_fn: A, submit_fn: S) -> Self
    where
        A: Fn() -> bool + Send + Sync + 'static,
        S: Fn(Option<&str>, Option<&str>, &str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            available_fn: Box::new(available_fn),
            submit_fn: Box::new(move |ws, focus_sc, submit_sc, _probe| {
                submit_fn(ws, focus_sc, submit_sc)
            }),
        }
    }

    #[cfg(test)]
    pub fn with_probe_hooks<A, S>(available_fn: A, submit_fn: S) -> Self
    where
        A: Fn() -> bool + Send + Sync + 'static,
        S: Fn(
                Option<&str>,
                Option<&str>,
                &str,
                Option<&x11::ClipboardPasteProbe>,
            ) -> Result<(), String>
            + Send
            + Sync
            + 'static,
    {
        Self {
            available_fn: Box::new(available_fn),
            submit_fn: Box::new(submit_fn),
        }
    }
}

impl PromptBackend for AntigravityWindowBackend {
    fn kind(&self) -> DispatchBackend {
        DispatchBackend::AntigravityWindow
    }

    fn is_available(&self, _ctx: &PromptContext) -> bool {
        (self.available_fn)()
    }

    fn dispatch(&self, _prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String> {
        if !ctx.clipboard_prepared {
            return Err("clipboard was not prepared for Antigravity chat paste".to_string());
        }

        let submit_sc = ctx.submit_chat_shortcut.as_deref().unwrap_or("Return");
        (self.submit_fn)(
            ctx.workspace_name.as_deref(),
            ctx.focus_chat_shortcut.as_deref(),
            submit_sc,
            ctx.clipboard_paste_probe.as_ref(),
        )?;

        Ok(DispatchOutcome {
            backend: DispatchBackend::AntigravityWindow,
            message: "Sent to Antigravity chat".to_string(),
            focused_window: true,
        })
    }
}

/// Ordered chain of prompt dispatch backends
/// (`ConversationService` -> `LocalBridge` -> `AgyCli` -> `AntigravityWindow`).
pub struct PromptDispatcher {
    backends: Vec<Box<dyn PromptBackend + Send + Sync>>,
}

impl PromptDispatcher {
    pub fn default_chain() -> Self {
        Self {
            backends: vec![
                Box::new(ConversationServiceBackend),
                Box::new(LocalBridgeBackend),
                Box::new(AgyCliBackend),
                Box::new(AntigravityWindowBackend::x11_default()),
            ],
        }
    }

    #[cfg(test)]
    pub fn with_backends(backends: Vec<Box<dyn PromptBackend + Send + Sync>>) -> Self {
        Self { backends }
    }

    pub fn preferred_backend(&self, ctx: &PromptContext) -> DispatchBackend {
        self.backends
            .iter()
            .find(|b| b.is_available(ctx))
            .map(|b| b.kind())
            .unwrap_or(DispatchBackend::Unavailable)
    }

    pub fn dispatch(
        &self,
        raw_prompt: &str,
        ctx: &PromptContext,
    ) -> Result<DispatchOutcome, String> {
        let prompt = raw_prompt.trim();
        if prompt.is_empty() {
            return Err("Prompt cannot be empty".to_string());
        }

        let mut last_err: Option<String> = None;
        for backend in &self.backends {
            if !backend.is_available(ctx) {
                continue;
            }
            match backend.dispatch(prompt, ctx) {
                Ok(outcome) => return Ok(outcome),
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            "Antigravity window not found — open Antigravity first".to_string()
        }))
    }
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Snapshot used to populate the `✎` Quick-Chat popover header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickChatSnapshot {
    pub workspace_name: Option<String>,
    pub backend: DispatchBackend,
}

/// Actions emitted from the `✎` Quick-Chat popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickChatAction {
    Submit(String),
    FocusAntigravity,
}

/// Floating borderless `✎` Quick-Prompt popover positioned cleanly near the dock.
#[derive(Clone)]
pub struct QuickChatPopover {
    window: gtk::Window,
    entry: gtk::Entry,
    send_btn: gtk::Button,
    feedback_lbl: gtk::Label,
}

impl QuickChatPopover {
    pub fn open<F, C>(
        parent: &gtk::Window,
        snapshot: &QuickChatSnapshot,
        anchor_rect_root: (i32, i32, i32, i32),
        on_action: F,
        on_close: C,
    ) -> Self
    where
        F: Fn(QuickChatAction) + 'static,
        C: Fn() + 'static,
    {
        let callback: Rc<dyn Fn(QuickChatAction)> = Rc::new(on_action);
        let window = menu::create_popover_window(parent, "agy-pets quick prompt", on_close);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.style_context().add_class("agy-popover-card");
        card.set_size_request(312, -1);

        // Header row: title + workspace subtitle + backend pill
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
        title_box.set_hexpand(true);

        let title_lbl = gtk::Label::new(Some("Quick Prompt"));
        title_lbl.set_xalign(0.0);
        title_lbl.style_context().add_class("agy-popover-title");

        let sub_text = match snapshot.workspace_name.as_deref() {
            Some(name) => format!("in {name}"),
            None => "Ask Antigravity".to_string(),
        };
        let sub_lbl = gtk::Label::new(Some(&sub_text));
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        sub_lbl.style_context().add_class("agy-popover-sub");

        title_box.pack_start(&title_lbl, false, false, 0);
        title_box.pack_start(&sub_lbl, false, false, 0);

        let backend_lbl = gtk::Label::new(Some(snapshot.backend.badge_label()));
        backend_lbl.set_valign(gtk::Align::Start);
        backend_lbl.style_context().add_class("agy-backend-pill");

        header.pack_start(&title_box, true, true, 0);
        header.pack_end(&backend_lbl, false, false, 0);
        card.pack_start(&header, false, false, 0);

        // Prompt input row
        let input_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Ask Antigravity..."));
        entry.set_hexpand(true);
        entry.style_context().add_class("agy-prompt-entry");

        let send_btn = gtk::Button::with_label("Send");
        send_btn.set_relief(gtk::ReliefStyle::None);
        send_btn.set_sensitive(false);
        send_btn.style_context().add_class("agy-send-btn");

        {
            let btn_change = send_btn.clone();
            entry.connect_changed(move |ed| {
                let has_text = !ed.text().trim().is_empty();
                btn_change.set_sensitive(has_text);
            });
        }
        {
            let cb = Rc::clone(&callback);
            entry.connect_activate(move |ed| {
                let text = ed.text().to_string();
                if !text.trim().is_empty() {
                    cb(QuickChatAction::Submit(text));
                }
            });
        }
        {
            let cb = Rc::clone(&callback);
            let entry_click = entry.clone();
            send_btn.connect_clicked(move |_| {
                let text = entry_click.text().to_string();
                if !text.trim().is_empty() {
                    cb(QuickChatAction::Submit(text));
                }
            });
        }

        input_row.pack_start(&entry, true, true, 0);
        input_row.pack_end(&send_btn, false, false, 0);
        card.pack_start(&input_row, false, false, 0);

        // Footer row: hint/feedback + Focus button
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let feedback_lbl = gtk::Label::new(Some(DEFAULT_HINT_TEXT));
        feedback_lbl.set_xalign(0.0);
        feedback_lbl.set_hexpand(true);
        feedback_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        feedback_lbl.style_context().add_class("agy-popover-sub");

        let focus_btn = gtk::Button::with_label("Focus");
        focus_btn.set_relief(gtk::ReliefStyle::None);
        focus_btn.set_tooltip_text(Some("Focus Antigravity window"));
        focus_btn.style_context().add_class("agy-action-btn");
        {
            let cb = Rc::clone(&callback);
            focus_btn.connect_clicked(move |_| cb(QuickChatAction::FocusAntigravity));
        }

        footer.pack_start(&feedback_lbl, true, true, 0);
        footer.pack_end(&focus_btn, false, false, 0);
        card.pack_start(&footer, false, false, 0);

        window.add(&card);
        window.show_all();

        let popover = Self {
            window,
            entry,
            send_btn,
            feedback_lbl,
        };
        popover.reposition(anchor_rect_root);
        popover.window.present();
        popover.entry.grab_focus();
        popover
    }

    pub fn set_sending(&self, sending: bool) {
        self.entry.set_sensitive(!sending);
        if sending {
            self.send_btn.set_sensitive(false);
            let ctx = self.feedback_lbl.style_context();
            ctx.remove_class("agy-feedback-ok");
            ctx.remove_class("agy-feedback-err");
            ctx.add_class("agy-popover-sub");
            self.feedback_lbl.set_text("Sending to Antigravity...");
        } else {
            let has_text = !self.entry.text().trim().is_empty();
            self.send_btn.set_sensitive(has_text);
            self.entry.grab_focus();
        }
    }

    pub fn show_feedback(&self, ok: bool, message: &str, clear_entry: bool) {
        let ctx = self.feedback_lbl.style_context();
        ctx.remove_class("agy-popover-sub");
        ctx.remove_class("agy-feedback-ok");
        ctx.remove_class("agy-feedback-err");
        ctx.add_class(if ok {
            "agy-feedback-ok"
        } else {
            "agy-feedback-err"
        });
        self.feedback_lbl.set_text(message);
        if clear_entry {
            self.entry.set_text("");
        }
    }

    pub fn reposition(&self, anchor_rect_root: (i32, i32, i32, i32)) {
        menu::reposition_popover_window(
            &self.window,
            anchor_rect_root,
            312,
            108,
            PopoverPlacement::PreferBelow,
        );
    }

    pub fn close(&self) {
        self.window.hide();
        let win = self.window.clone();
        glib::idle_add_local_once(move || win.close());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-quickchat-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    struct StubBackend {
        kind: DispatchBackend,
        available: bool,
        result: Result<String, String>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl PromptBackend for StubBackend {
        fn kind(&self) -> DispatchBackend {
            self.kind
        }

        fn is_available(&self, _ctx: &PromptContext) -> bool {
            self.available
        }

        fn dispatch(&self, prompt: &str, _ctx: &PromptContext) -> Result<DispatchOutcome, String> {
            self.calls.lock().unwrap().push(prompt.to_string());
            match &self.result {
                Ok(msg) => Ok(DispatchOutcome {
                    backend: self.kind,
                    message: msg.clone(),
                    focused_window: false,
                }),
                Err(err) => Err(err.clone()),
            }
        }
    }

    #[test]
    fn dispatcher_rejects_empty_prompt_and_respects_priority_and_fallback() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let ctx = PromptContext::default();

        // 1. ConversationService available and succeeds -> prefers it without touching fallbacks.
        let dispatcher = PromptDispatcher::with_backends(vec![
            Box::new(StubBackend {
                kind: DispatchBackend::ConversationService,
                available: true,
                result: Ok("ok-conv".to_string()),
                calls: Arc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::LocalBridge,
                available: true,
                result: Ok("ok-bridge".to_string()),
                calls: Arc::clone(&calls),
            }),
        ]);
        assert_eq!(
            dispatcher.preferred_backend(&ctx),
            DispatchBackend::ConversationService
        );
        assert!(dispatcher.dispatch("   \n\t ", &ctx).is_err());
        assert!(calls.lock().unwrap().is_empty());

        let outcome = dispatcher.dispatch("  hello world  ", &ctx).unwrap();
        assert_eq!(outcome.backend, DispatchBackend::ConversationService);
        assert_eq!(outcome.message, "ok-conv");
        assert_eq!(calls.lock().unwrap().as_slice(), &["hello world"]);

        // 2. ConversationService fails -> skips unavailable Bridge, falls back to AgyCli.
        calls.lock().unwrap().clear();
        let fallback_dispatcher = PromptDispatcher::with_backends(vec![
            Box::new(StubBackend {
                kind: DispatchBackend::ConversationService,
                available: true,
                result: Err("ls down".to_string()),
                calls: Arc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::LocalBridge,
                available: false,
                result: Ok("skipped".to_string()),
                calls: Arc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::AgyCli,
                available: true,
                result: Ok("ok-cli".to_string()),
                calls: Arc::clone(&calls),
            }),
        ]);
        let outcome = fallback_dispatcher.dispatch("fix tests", &ctx).unwrap();
        assert_eq!(outcome.backend, DispatchBackend::AgyCli);
        assert_eq!(calls.lock().unwrap().as_slice(), &["fix tests", "fix tests"]);

        // 3. No available backend -> reports Unavailable and clear connection error.
        let unavailable = PromptDispatcher::with_backends(vec![Box::new(StubBackend {
            kind: DispatchBackend::ConversationService,
            available: false,
            result: Ok("unused".to_string()),
            calls: Arc::clone(&calls),
        })]);
        assert_eq!(
            unavailable.preferred_backend(&ctx),
            DispatchBackend::Unavailable
        );
        let err = unavailable.dispatch("hello", &ctx).unwrap_err();
        assert!(err.contains("not found") || err.contains("Antigravity"));
    }

    #[test]
    fn antigravity_window_backend_requires_prepared_clipboard_and_invokes_submit_hook() {
        let calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>, String)>::new()));
        let backend = AntigravityWindowBackend::with_hooks(|| true, {
            let calls = Arc::clone(&calls);
            move |ws, focus_sc, submit_sc| {
                calls.lock().unwrap().push((
                    ws.map(ToString::to_string),
                    focus_sc.map(ToString::to_string),
                    submit_sc.to_string(),
                ));
                Ok(())
            }
        });

        let mut ctx = PromptContext {
            workspace_name: Some("agy-pets".to_string()),
            focus_chat_shortcut: Some("ctrl+l".to_string()),
            submit_chat_shortcut: Some("Return".to_string()),
            clipboard_prepared: false,
            ..PromptContext::default()
        };
        assert!(backend.is_available(&ctx));
        assert!(backend.dispatch("hello", &ctx).is_err());
        assert!(calls.lock().unwrap().is_empty());

        ctx.clipboard_prepared = true;
        let out = backend.dispatch("hello", &ctx).unwrap();
        assert_eq!(out.backend, DispatchBackend::AntigravityWindow);
        assert_eq!(out.message, "Sent to Antigravity chat");
        assert!(out.focused_window);
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[(
                Some("agy-pets".to_string()),
                Some("ctrl+l".to_string()),
                "Return".to_string()
            )]
        );
    }

    #[test]
    fn antigravity_window_backend_forwards_clipboard_paste_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let seen = Arc::new(Mutex::new(None::<(usize, Option<u32>)>));
        let backend = AntigravityWindowBackend::with_probe_hooks(|| true, {
            let seen = Arc::clone(&seen);
            move |_ws, _focus_sc, _submit_sc, probe| {
                let captured = probe.map(|p| (p.read_count.load(Ordering::SeqCst), p.expected_owner));
                *seen.lock().unwrap() = captured;
                Ok(())
            }
        });
        let dispatcher = PromptDispatcher::with_backends(vec![Box::new(backend)]);

        let read_count = Arc::new(AtomicUsize::new(3));
        let ctx = PromptContext {
            clipboard_prepared: true,
            clipboard_paste_probe: Some(x11::ClipboardPasteProbe {
                read_count: Arc::clone(&read_count),
                expected_owner: Some(0x06a0_0003),
            }),
            ..PromptContext::default()
        };

        let out = dispatcher.dispatch("hello probe", &ctx).unwrap();
        assert_eq!(out.backend, DispatchBackend::AntigravityWindow);
        assert_eq!(*seen.lock().unwrap(), Some((3, Some(0x06a0_0003))));
    }

    #[test]
    fn conversation_service_backend_posts_create_conversation_and_handles_errors() {
        let backend = ConversationServiceBackend;
        let empty_ctx = PromptContext::default();
        assert!(!backend.is_available(&empty_ctx));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let mut captured = Vec::new();
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request_head = Vec::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    request_head.push(line);
                }
                let mut body = vec![0u8; content_len];
                reader.read_exact(&mut body).unwrap();
                captured.push((request_head, String::from_utf8(body).unwrap()));

                let response = match idx {
                    0 => concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: application/json\r\n",
                        "Content-Length: 23\r\n\r\n",
                        "{\"conversation\":{\"id\":1}}"
                    ),
                    1 => concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: application/json\r\n",
                        "Transfer-Encoding: chunked\r\n\r\n",
                        "2\r\n{}\r\n0\r\n\r\n"
                    ),
                    _ => concat!(
                        "HTTP/1.1 401 Unauthorized\r\n",
                        "Content-Type: application/json\r\n",
                        "Content-Length: 31\r\n\r\n",
                        "{\"message\":\"bad csrf token\"}"
                    ),
                };
                stream.write_all(response.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
            captured
        });

        let ctx = PromptContext {
            project_id: Some("proj-42".to_string()),
            ls_address: Some(format!("http://{addr}/")),
            csrf_token: Some("csrf-xyz".to_string()),
            model: Some("flash".to_string()),
            ..PromptContext::default()
        };
        assert!(backend.is_available(&ctx));

        let ok1 = backend.dispatch("run unit tests", &ctx).unwrap();
        assert_eq!(ok1.backend, DispatchBackend::ConversationService);
        assert_eq!(ok1.message, "Sent to Antigravity");

        let ok2 = backend.dispatch("chunked test", &ctx).unwrap();
        assert_eq!(ok2.backend, DispatchBackend::ConversationService);

        let err = backend.dispatch("bad auth", &ctx).unwrap_err();
        assert!(err.contains("401"));
        assert!(err.contains("bad csrf token"));

        let captured = server.join().unwrap();
        assert_eq!(captured.len(), 3);
        let (head0, body0) = &captured[0];
        assert!(head0[0].starts_with("POST /product.v1.ConversationService/CreateConversation HTTP/1.1"));
        assert!(head0
            .iter()
            .any(|l| l.eq_ignore_ascii_case("Connect-Protocol-Version: 1\r\n")));
        assert!(head0
            .iter()
            .any(|l| l.eq_ignore_ascii_case("x-antigravity-csrf-token: csrf-xyz\r\n")));
        let parsed: serde_json::Value = serde_json::from_str(body0).unwrap();
        assert_eq!(parsed["projectId"], "proj-42");
        assert_eq!(parsed["model"], "flash");
        assert_eq!(parsed["prompt"][0]["text"], "run unit tests");
    }

    #[test]
    fn fetch_conversation_title_parses_annotations_title_and_ignores_summary() {
        // Empty or "default" conversation IDs short-circuit without connecting.
        assert_eq!(
            fetch_conversation_title("127.0.0.1:1", "tok", "").unwrap(),
            None
        );
        assert_eq!(
            fetch_conversation_title("127.0.0.1:1", "tok", "default").unwrap(),
            None
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let mut captured = Vec::new();
            for idx in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request_head = Vec::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    request_head.push(line);
                }
                let mut body = vec![0u8; content_len];
                reader.read_exact(&mut body).unwrap();
                captured.push((request_head, String::from_utf8(body).unwrap()));

                let response = match idx {
                    // 0: top-level annotations.title with extra whitespace/newline
                    0 => {
                        let json = r#"{"id":"conv-1","annotations":{"title":"  Fixing Codex\n  Task Title  "},"state":{"summary":"raw user prompt should be ignored"}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                            json.len()
                        )
                    }
                    // 1: wrapped conversation.annotations.title
                    1 => {
                        let json = r#"{"conversation":{"id":"conv-2","annotations":{"title":"Wrapped Title"}}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                            json.len()
                        )
                    }
                    // 2: missing/empty annotations.title with raw prompt in state.summary -> Ok(None)
                    2 => {
                        let json = r#"{"id":"conv-3","annotations":{"title":"   "},"state":{"summary":"just some raw prompt text"}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                            json.len()
                        )
                    }
                    // 3: chunked encoding
                    3 => {
                        let json = r#"{"annotations":{"title":"Chunked Title"}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{json}\r\n0\r\n\r\n",
                            json.len()
                        )
                    }
                    // 4: non-2xx error with ConnectErrorReply message
                    _ => {
                        let json = r#"{"message":"conversation not found"}"#;
                        format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                            json.len()
                        )
                    }
                };
                stream.write_all(response.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
            captured
        });

        let addr_str = format!("http://{addr}/");
        assert_eq!(
            fetch_conversation_title(&addr_str, "csrf-xyz", "conv-1").unwrap(),
            Some("Fixing Codex Task Title".to_string())
        );
        assert_eq!(
            fetch_conversation_title(&addr_str, "csrf-xyz", "conv-2").unwrap(),
            Some("Wrapped Title".to_string())
        );
        assert_eq!(
            fetch_conversation_title(&addr_str, "csrf-xyz", "conv-3").unwrap(),
            None
        );
        assert_eq!(
            fetch_conversation_title(&addr_str, "csrf-xyz", "conv-4").unwrap(),
            Some("Chunked Title".to_string())
        );
        let err = fetch_conversation_title(&addr_str, "csrf-xyz", "conv-5").unwrap_err();
        assert!(err.contains("404"));
        assert!(err.contains("conversation not found"));

        let captured = server.join().unwrap();
        assert_eq!(captured.len(), 5);
        let (head0, body0) = &captured[0];
        assert!(head0[0].starts_with("POST /product.v1.ConversationService/GetConversation HTTP/1.1"));
        assert!(head0
            .iter()
            .any(|l| l.eq_ignore_ascii_case("Connect-Protocol-Version: 1\r\n")));
        assert!(head0
            .iter()
            .any(|l| l.eq_ignore_ascii_case("x-antigravity-csrf-token: csrf-xyz\r\n")));
        let req_json: serde_json::Value = serde_json::from_str(body0).unwrap();
        assert_eq!(req_json["conversationId"], "conv-1");
    }

    #[test]
    fn local_bridge_backend_dispatches_and_handles_replies_and_missing_socket() {
        let root = temp_dir("bridge");
        let sock_path = root.join("bridge.sock");

        let backend = LocalBridgeBackend;
        let ctx = PromptContext {
            workspace_dir: Some(PathBuf::from("/tmp/repo")),
            conversation_id: Some("conv-42".to_string()),
            bridge_socket: Some(sock_path.clone()),
            ..PromptContext::default()
        };

        // Missing socket is unavailable.
        assert!(!backend.is_available(&ctx));

        // Stale dead socket file is unavailable.
        let dead = UnixListener::bind(&sock_path).unwrap();
        drop(dead);
        assert!(!backend.is_available(&ctx));
        let _ = fs::remove_file(&sock_path);

        // Live listener receiving prompt and returning ok: true.
        let listener = UnixListener::bind(&sock_path).unwrap();
        assert!(backend.is_available(&ctx));

        // Accept the probe connection from is_available first.
        let (_probe, _) = listener.accept().unwrap();

        let server_thread = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            stream
                .write_all(b"{\"ok\":true,\"message\":\"Queued in Antigravity\"}\n")
                .unwrap();
            stream.flush().unwrap();
            drop(stream);

            // Second connection returns ok: false.
            let (mut stream2, _) = listener.accept().unwrap();
            let mut reader2 = BufReader::new(&stream2);
            let mut line2 = String::new();
            reader2.read_line(&mut line2).unwrap();
            stream2
                .write_all(b"{\"ok\":false,\"message\":\"Workspace busy\"}\n")
                .unwrap();
            stream2.flush().unwrap();
            parsed
        });

        let ok_res = backend.dispatch("summarize changes", &ctx).unwrap();
        assert_eq!(ok_res.backend, DispatchBackend::LocalBridge);
        assert_eq!(ok_res.message, "Queued in Antigravity");

        let err_res = backend.dispatch("second prompt", &ctx).unwrap_err();
        assert_eq!(err_res, "Workspace busy");

        let captured = server_thread.join().unwrap();
        assert_eq!(captured["type"], "send_prompt");
        assert_eq!(captured["prompt"], "summarize changes");
        assert_eq!(captured["workspace_dir"], "/tmp/repo");
        assert_eq!(captured["conversation_id"], "conv-42");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn agy_cli_backend_spawns_with_prompt_and_workspace_cwd() {
        let root = temp_dir("agy-cli");
        let work_dir = root.join("my workspace");
        fs::create_dir_all(&work_dir).unwrap();

        let bin_path = root.join("agy");
        let capture_path = root.join("captured.txt");
        let script = format!(
            "#!/usr/bin/env bash\nprintf '%s\\n%s\\n%s\\n' \"$PWD\" \"$1\" \"$2\" > \"{}\"\n",
            capture_path.display()
        );
        fs::write(&bin_path, script).unwrap();
        let mut perms = fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bin_path, perms).unwrap();

        let backend = AgyCliBackend;
        let ctx = PromptContext {
            workspace_dir: Some(work_dir.clone()),
            agy_cli_path: Some(bin_path),
            ..PromptContext::default()
        };
        assert!(backend.is_available(&ctx));

        let outcome = backend.dispatch("build milestone 5", &ctx).unwrap();
        assert_eq!(outcome.backend, DispatchBackend::AgyCli);

        let mut captured = None;
        for _ in 0..50 {
            if let Ok(content) = fs::read_to_string(&capture_path) {
                if !content.is_empty() {
                    captured = Some(content);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }

        let lines: Vec<String> = captured
            .expect("stub agy script should have written capture file")
            .lines()
            .map(ToString::to_string)
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(PathBuf::from(&lines[0]), work_dir);
        assert_eq!(lines[1], "-p");
        assert_eq!(lines[2], "build milestone 5");

        let _ = fs::remove_dir_all(&root);
    }
}
