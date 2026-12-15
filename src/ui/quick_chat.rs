use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use agy_pets::config::expand_tilde;
use gtk::gdk;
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
const DEFAULT_HINT_TEXT: &str = "Enter to send · Esc to close";

/// Runtime context supplied to `PromptDispatcher` backends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptContext {
    pub workspace_dir: Option<PathBuf>,
    pub conversation_id: Option<String>,
    pub agy_cli_path: Option<PathBuf>,
    pub bridge_socket: Option<PathBuf>,
}

/// Active dispatch transport used by `PromptDispatcher`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchBackend {
    LocalBridge,
    AgyCli,
    ClipboardFocus,
}

impl DispatchBackend {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::LocalBridge => "Bridge",
            Self::AgyCli => "agy CLI",
            Self::ClipboardFocus => "Copy & Focus",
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
pub trait PromptBackend {
    fn kind(&self) -> DispatchBackend;
    fn is_available(&self, ctx: &PromptContext) -> bool;
    fn dispatch(&self, prompt: &str, ctx: &PromptContext) -> Result<DispatchOutcome, String>;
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

type ClipboardCopyFn = Box<dyn Fn(&str) -> Result<(), String>>;
type FocusWindowFn = Box<dyn Fn() -> bool>;

/// Fallback backend: copies the prompt to the clipboard and focuses Antigravity.
pub struct ClipboardFocusBackend {
    copy_fn: ClipboardCopyFn,
    focus_fn: FocusWindowFn,
}

impl ClipboardFocusBackend {
    pub fn gtk_default() -> Self {
        Self {
            copy_fn: Box::new(|text| {
                let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
                clipboard.set_text(text);
                clipboard.store();
                Ok(())
            }),
            focus_fn: Box::new(x11::focus_antigravity_window),
        }
    }

    #[cfg(test)]
    pub fn with_hooks<C, F>(copy_fn: C, focus_fn: F) -> Self
    where
        C: Fn(&str) -> Result<(), String> + 'static,
        F: Fn() -> bool + 'static,
    {
        Self {
            copy_fn: Box::new(copy_fn),
            focus_fn: Box::new(focus_fn),
        }
    }
}

impl PromptBackend for ClipboardFocusBackend {
    fn kind(&self) -> DispatchBackend {
        DispatchBackend::ClipboardFocus
    }

    fn is_available(&self, _ctx: &PromptContext) -> bool {
        true
    }

    fn dispatch(&self, prompt: &str, _ctx: &PromptContext) -> Result<DispatchOutcome, String> {
        (self.copy_fn)(prompt)?;
        let focused = (self.focus_fn)();
        let message = if focused {
            "Copied & focused Antigravity — paste to send".to_string()
        } else {
            "Copied to clipboard — paste in Antigravity".to_string()
        };
        Ok(DispatchOutcome {
            backend: DispatchBackend::ClipboardFocus,
            message,
            focused_window: focused,
        })
    }
}

/// Ordered chain of prompt dispatch backends (`LocalBridge` -> `AgyCli` -> `ClipboardFocus`).
pub struct PromptDispatcher {
    backends: Vec<Box<dyn PromptBackend>>,
}

impl PromptDispatcher {
    pub fn default_chain() -> Self {
        Self {
            backends: vec![
                Box::new(LocalBridgeBackend),
                Box::new(AgyCliBackend),
                Box::new(ClipboardFocusBackend::gtk_default()),
            ],
        }
    }

    #[cfg(test)]
    pub fn with_backends(backends: Vec<Box<dyn PromptBackend>>) -> Self {
        Self { backends }
    }

    pub fn preferred_backend(&self, ctx: &PromptContext) -> DispatchBackend {
        self.backends
            .iter()
            .find(|b| b.is_available(ctx))
            .map(|b| b.kind())
            .unwrap_or(DispatchBackend::ClipboardFocus)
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

        Err(last_err.unwrap_or_else(|| "No prompt dispatch backend available".to_string()))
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
            feedback_lbl,
        };
        popover.reposition(anchor_rect_root);
        popover.window.present();
        popover.entry.grab_focus();
        popover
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
    use std::cell::RefCell;
    use std::os::unix::net::UnixListener;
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
        calls: Rc<RefCell<Vec<String>>>,
    }

    impl PromptBackend for StubBackend {
        fn kind(&self) -> DispatchBackend {
            self.kind
        }

        fn is_available(&self, _ctx: &PromptContext) -> bool {
            self.available
        }

        fn dispatch(&self, prompt: &str, _ctx: &PromptContext) -> Result<DispatchOutcome, String> {
            self.calls.borrow_mut().push(prompt.to_string());
            match &self.result {
                Ok(msg) => Ok(DispatchOutcome {
                    backend: self.kind,
                    message: msg.clone(),
                    focused_window: self.kind == DispatchBackend::ClipboardFocus,
                }),
                Err(err) => Err(err.clone()),
            }
        }
    }

    #[test]
    fn dispatcher_rejects_empty_prompt_and_respects_priority_and_fallback() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let ctx = PromptContext::default();

        // 1. Bridge available and succeeds -> prefers Bridge without touching fallbacks.
        let dispatcher = PromptDispatcher::with_backends(vec![
            Box::new(StubBackend {
                kind: DispatchBackend::LocalBridge,
                available: true,
                result: Ok("ok-bridge".to_string()),
                calls: Rc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::AgyCli,
                available: true,
                result: Ok("ok-cli".to_string()),
                calls: Rc::clone(&calls),
            }),
        ]);
        assert_eq!(
            dispatcher.preferred_backend(&ctx),
            DispatchBackend::LocalBridge
        );
        assert!(dispatcher.dispatch("   \n\t ", &ctx).is_err());
        assert!(calls.borrow().is_empty());

        let outcome = dispatcher.dispatch("  hello world  ", &ctx).unwrap();
        assert_eq!(outcome.backend, DispatchBackend::LocalBridge);
        assert_eq!(outcome.message, "ok-bridge");
        assert_eq!(calls.borrow().as_slice(), &["hello world"]);

        // 2. Bridge fails at dispatch -> falls back to AgyCli, skipping unavailable Clipboard.
        calls.borrow_mut().clear();
        let fallback_dispatcher = PromptDispatcher::with_backends(vec![
            Box::new(StubBackend {
                kind: DispatchBackend::LocalBridge,
                available: true,
                result: Err("bridge down".to_string()),
                calls: Rc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::AgyCli,
                available: false,
                result: Ok("skipped".to_string()),
                calls: Rc::clone(&calls),
            }),
            Box::new(StubBackend {
                kind: DispatchBackend::ClipboardFocus,
                available: true,
                result: Ok("copied".to_string()),
                calls: Rc::clone(&calls),
            }),
        ]);
        let outcome = fallback_dispatcher.dispatch("fix tests", &ctx).unwrap();
        assert_eq!(outcome.backend, DispatchBackend::ClipboardFocus);
        assert_eq!(calls.borrow().as_slice(), &["fix tests", "fix tests"]);
    }

    #[test]
    fn local_bridge_backend_dispatches_and_handles_replies_and_missing_socket() {
        let root = temp_dir("bridge");
        let sock_path = root.join("bridge.sock");

        let backend = LocalBridgeBackend;
        let ctx = PromptContext {
            workspace_dir: Some(PathBuf::from("/tmp/repo")),
            conversation_id: Some("conv-42".to_string()),
            agy_cli_path: None,
            bridge_socket: Some(sock_path.clone()),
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
            conversation_id: None,
            agy_cli_path: Some(bin_path),
            bridge_socket: None,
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

    #[test]
    fn clipboard_focus_backend_copies_and_reports_focus_state() {
        let copied = Rc::new(RefCell::new(None::<String>));
        let ctx = PromptContext::default();

        let focused_backend = ClipboardFocusBackend::with_hooks(
            {
                let copied = Rc::clone(&copied);
                move |text| {
                    *copied.borrow_mut() = Some(text.to_string());
                    Ok(())
                }
            },
            || true,
        );
        assert!(focused_backend.is_available(&ctx));
        let out1 = focused_backend.dispatch("hello pet", &ctx).unwrap();
        assert_eq!(out1.backend, DispatchBackend::ClipboardFocus);
        assert!(out1.focused_window);
        assert!(out1.message.contains("focused"));
        assert_eq!(copied.borrow().as_deref(), Some("hello pet"));

        let unfocused_backend = ClipboardFocusBackend::with_hooks(|_| Ok(()), || false);
        let out2 = unfocused_backend.dispatch("hello pet", &ctx).unwrap();
        assert!(!out2.focused_window);
        assert!(out2.message.contains("clipboard"));
    }
}
