use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::glib;

use super::{decode_message, encode_reply, IpcMessage, IpcReply, MAX_LINE_BYTES};

type MessageHandler = Rc<dyn Fn(IpcMessage) -> Option<IpcReply>>;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ReadStatus {
    NeedMore,
    Finished,
}

/// Non-blocking Unix domain socket listener attached directly to the GLib main loop.
pub struct IpcServer {
    socket_path: PathBuf,
    listener_source: Option<glib::SourceId>,
}

impl IpcServer {
    /// Bind `socket_path` and invoke `on_message` without sending replies back to clients.
    #[cfg(test)]
    pub fn start<F>(socket_path: PathBuf, on_message: F) -> Result<Self, String>
    where
        F: Fn(IpcMessage) + 'static,
    {
        Self::start_with_reply(socket_path, move |msg| {
            on_message(msg);
            None
        })
    }

    /// Bind `socket_path`, replace any stale dead socket file, and register accept/read callbacks
    /// on the default GLib `MainContext` (zero background polling threads), optionally sending an
    /// `IpcReply` line back to the client when `on_message` returns `Some(reply)`.
    pub fn start_with_reply<F>(socket_path: PathBuf, on_message: F) -> Result<Self, String>
    where
        F: Fn(IpcMessage) -> Option<IpcReply> + 'static,
    {
        if let Some(parent) = socket_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "failed to create socket directory {}: {e}",
                    parent.display()
                )
            })?;
        }

        prepare_socket_path(&socket_path)?;

        let listener = UnixListener::bind(&socket_path)
            .map_err(|e| format!("failed to bind Unix socket {}: {e}", socket_path.display()))?;
        let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("failed to set listener non-blocking: {e}"))?;

        let handler: MessageHandler = Rc::new(on_message);
        let fd = listener.as_raw_fd();

        let listener_source = glib::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
            accept_pending_clients(&listener, &handler);
            glib::ControlFlow::Continue
        });

        Ok(Self {
            socket_path,
            listener_source: Some(listener_source),
        })
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Some(source_id) = self.listener_source.take() {
            source_id.remove();
        }
        if let Err(err) = fs::remove_file(&self.socket_path) {
            if err.kind() != io::ErrorKind::NotFound {
                eprintln!(
                    "warning: failed to remove IPC socket {}: {err}",
                    self.socket_path.display()
                );
            }
        }
    }
}

fn prepare_socket_path(socket_path: &Path) -> Result<(), String> {
    if socket_path.symlink_metadata().is_err() {
        return Ok(());
    }

    if UnixStream::connect(socket_path).is_ok() {
        return Err(format!(
            "another agy-pets daemon is already listening on {}",
            socket_path.display()
        ));
    }

    fs::remove_file(socket_path).map_err(|e| {
        format!(
            "failed to remove stale socket {}: {e}",
            socket_path.display()
        )
    })
}

fn accept_pending_clients(listener: &UnixListener, handler: &MessageHandler) {
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Err(err) = stream.set_nonblocking(true) {
                    eprintln!("warning: failed to configure IPC client non-blocking: {err}");
                    continue;
                }

                let mut buf = Vec::with_capacity(512);
                if read_client_available(&mut stream, &mut buf, handler) == ReadStatus::NeedMore {
                    let client_fd = stream.as_raw_fd();
                    let client_handler = Rc::clone(handler);
                    glib::unix_fd_add_local(
                        client_fd,
                        glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
                        move |_, cond| {
                            let status =
                                read_client_available(&mut stream, &mut buf, &client_handler);
                            if status == ReadStatus::Finished
                                || cond.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR)
                            {
                                glib::ControlFlow::Break
                            } else {
                                glib::ControlFlow::Continue
                            }
                        },
                    );
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            Err(err) => {
                eprintln!("warning: IPC accept error: {err}");
                break;
            }
        }
    }
}

fn read_client_available(
    stream: &mut UnixStream,
    buf: &mut Vec<u8>,
    handler: &MessageHandler,
) -> ReadStatus {
    let mut chunk = [0u8; 4096];

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                flush_trailing_fragment(stream, buf, handler);
                return ReadStatus::Finished;
            }
            Ok(n) => {
                if buf.len() + n > MAX_LINE_BYTES {
                    eprintln!(
                        "warning: IPC client exceeded {MAX_LINE_BYTES}-byte line limit; closing"
                    );
                    buf.clear();
                    return ReadStatus::Finished;
                }

                buf.extend_from_slice(&chunk[..n]);
                drain_complete_lines(stream, buf, handler);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return ReadStatus::NeedMore,
            Err(err) => {
                eprintln!("warning: IPC read error: {err}");
                return ReadStatus::Finished;
            }
        }
    }
}

fn drain_complete_lines(stream: &mut UnixStream, buf: &mut Vec<u8>, handler: &MessageHandler) {
    while let Some(newline_pos) = buf.iter().position(|&b| b == b'\n') {
        let line_bytes: Vec<u8> = buf.drain(..=newline_pos).collect();
        let raw_line = &line_bytes[..line_bytes.len() - 1];
        dispatch_raw_line(stream, raw_line, handler);
    }
}

fn flush_trailing_fragment(stream: &mut UnixStream, buf: &mut Vec<u8>, handler: &MessageHandler) {
    if !buf.is_empty() {
        let trailing = std::mem::take(buf);
        dispatch_raw_line(stream, &trailing, handler);
    }
}

fn dispatch_raw_line(stream: &mut UnixStream, raw_line: &[u8], handler: &MessageHandler) {
    let Ok(text) = std::str::from_utf8(raw_line) else {
        eprintln!("warning: ignoring non-UTF8 IPC payload");
        return;
    };

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }

    match decode_message(trimmed) {
        Ok(msg) => {
            if let Some(reply) = handler(msg) {
                if let Ok(bytes) = encode_reply(&reply) {
                    write_reply_best_effort(stream, &bytes);
                }
            }
        }
        Err(err) => eprintln!("warning: {err}"),
    }
}

fn write_reply_best_effort(stream: &mut UnixStream, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        match stream.write(bytes) {
            Ok(0) => break,
            Ok(n) => bytes = &bytes[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                break;
            }
            Err(err) => {
                eprintln!("warning: failed to write IPC reply: {err}");
                break;
            }
        }
    }
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::client::{send_control_message, ControlError};
    use crate::state::{HookEvent, HookEventKind};
    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    // GLib's default MainContext can only be acquired by one test thread at a time.
    static GLIB_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-ipc-server-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_event(conv_id: &str) -> IpcMessage {
        IpcMessage::HookEvent(Box::new(HookEvent {
            kind: HookEventKind::PreInvocation,
            conversation_id: conv_id.to_string(),
            workspace_name: Some("agy-pets".to_string()),
            workspace_path: None,
            last_user_input: Some("Test task".to_string()),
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
        }))
    }

    #[test]
    fn delivers_single_multi_and_fragmented_ndjson_and_cleans_up_socket() {
        let _guard = GLIB_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = temp_dir("delivery");
        let sock_path = root.join("ipc.sock");

        let main_loop = glib::MainLoop::new(None, false);
        let received: Rc<RefCell<Vec<IpcMessage>>> = Rc::new(RefCell::new(Vec::new()));

        let received_cb = Rc::clone(&received);
        let loop_cb = main_loop.clone();
        let server = IpcServer::start(sock_path.clone(), move |msg| {
            let mut items = received_cb.borrow_mut();
            items.push(msg);
            if items.len() == 4 {
                loop_cb.quit();
            }
        })
        .unwrap();

        let timeout_loop = main_loop.clone();
        let timeout_id = glib::timeout_add_local_once(Duration::from_secs(3), move || {
            timeout_loop.quit();
        });

        let client_sock = sock_path.clone();
        let client_thread = thread::spawn(move || {
            // 1. Two messages in one write
            let m1 = super::super::encode_message(&sample_event("c1")).unwrap();
            let m2 = super::super::encode_message(&IpcMessage::SelectPet {
                pet_id: "fern".to_string(),
            })
            .unwrap();
            let mut s1 = UnixStream::connect(&client_sock).unwrap();
            let mut batch = Vec::new();
            batch.extend_from_slice(&m1);
            batch.extend_from_slice(&m2);
            s1.write_all(&batch).unwrap();
            drop(s1);

            // 2. Fragmented JSON across two writes + trailing Quit
            let m3 = super::super::encode_message(&sample_event("c2")).unwrap();
            let split = m3.len() / 2;
            let mut s2 = UnixStream::connect(&client_sock).unwrap();
            s2.write_all(&m3[..split]).unwrap();
            s2.flush().unwrap();
            thread::sleep(Duration::from_millis(25));
            s2.write_all(&m3[split..]).unwrap();
            let m4 = super::super::encode_message(&IpcMessage::Quit).unwrap();
            s2.write_all(&m4).unwrap();
            s2.flush().unwrap();
        });

        main_loop.run();
        client_thread.join().unwrap();

        let msgs = received.borrow();
        assert_eq!(msgs.len(), 4, "expected 4 IPC messages, got {:?}", *msgs);
        assert_eq!(msgs[0], sample_event("c1"));
        assert_eq!(
            msgs[1],
            IpcMessage::SelectPet {
                pet_id: "fern".to_string()
            }
        );
        assert_eq!(msgs[2], sample_event("c2"));
        assert_eq!(msgs[3], IpcMessage::Quit);

        if msgs.len() == 4 {
            timeout_id.remove();
        }
        drop(msgs);
        drop(server);
        assert!(!sock_path.exists(), "Drop should remove socket file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replaces_stale_socket_and_rejects_live_duplicate_daemon() {
        let _guard = GLIB_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = temp_dir("stale");
        let sock_path = root.join("ipc.sock");

        // Create and drop a dead listener leaving a stale socket file on disk.
        let stale_listener = UnixListener::bind(&sock_path).unwrap();
        drop(stale_listener);
        assert!(sock_path.exists());

        let server = IpcServer::start(sock_path.clone(), |_| {}).unwrap();
        let err = match IpcServer::start(sock_path.clone(), |_| {}) {
            Ok(_) => panic!("second daemon on active socket should fail"),
            Err(err) => err,
        };
        assert!(err.contains("already listening"), "unexpected error: {err}");

        drop(server);
        assert!(!sock_path.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn control_client_receives_replies_and_handles_missing_daemon() {
        let _guard = GLIB_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = temp_dir("control-reply");
        let sock_path = root.join("ipc.sock");

        // Missing socket maps cleanly to DaemonUnavailable.
        let missing_res = send_control_message(
            &sock_path,
            &IpcMessage::Quit,
            Duration::from_millis(200),
        );
        assert!(matches!(missing_res, Err(ControlError::DaemonUnavailable(_))));

        let main_loop = glib::MainLoop::new(None, false);
        let loop_quit = main_loop.clone();
        let server = IpcServer::start_with_reply(sock_path.clone(), move |msg| match msg {
            IpcMessage::HookEvent(_) => None,
            IpcMessage::SelectPet { pet_id } => {
                if pet_id == "shaula" {
                    Some(IpcReply::ok("Switched pet to shaula"))
                } else {
                    Some(IpcReply::err(format!("unknown pet '{pet_id}'")))
                }
            }
            IpcMessage::ReloadPets => Some(IpcReply::ok("Reloaded 3 pets")),
            IpcMessage::Quit => {
                let l = loop_quit.clone();
                glib::idle_add_local_once(move || l.quit());
                Some(IpcReply::ok("Stopping agy-pets daemon"))
            }
        })
        .unwrap();

        let timeout_loop = main_loop.clone();
        let timeout_id = glib::timeout_add_local_once(Duration::from_secs(3), move || {
            timeout_loop.quit();
        });

        let client_sock = sock_path.clone();
        let client_thread = thread::spawn(move || {
            let r_hook = send_control_message(
                &client_sock,
                &sample_event("c-hook"),
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(r_hook, None);

            let r_ok = send_control_message(
                &client_sock,
                &IpcMessage::SelectPet {
                    pet_id: "shaula".to_string(),
                },
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(r_ok, Some(IpcReply::ok("Switched pet to shaula")));

            let r_err = send_control_message(
                &client_sock,
                &IpcMessage::SelectPet {
                    pet_id: "missing".to_string(),
                },
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(r_err, Some(IpcReply::err("unknown pet 'missing'")));

            let r_reload = send_control_message(
                &client_sock,
                &IpcMessage::ReloadPets,
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(r_reload, Some(IpcReply::ok("Reloaded 3 pets")));

            let r_quit = send_control_message(
                &client_sock,
                &IpcMessage::Quit,
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(r_quit, Some(IpcReply::ok("Stopping agy-pets daemon")));
        });

        main_loop.run();
        client_thread.join().unwrap();
        timeout_id.remove();
        drop(server);
        let _ = fs::remove_dir_all(&root);
    }
}
