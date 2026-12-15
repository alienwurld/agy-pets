use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::ipc::protocol::{decode_reply, encode_message, IpcMessage, IpcReply, MAX_LINE_BYTES};

const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_millis(200);

/// Error returned when dispatching a synchronous CLI control command to the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    DaemonUnavailable(String),
    Protocol(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DaemonUnavailable(msg) | Self::Protocol(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ControlError {}

/// Send one control `IpcMessage` over `socket_path` and wait up to `read_timeout` for an optional `IpcReply`.
/// Returns `Ok(None)` if the peer closes cleanly without emitting a reply line.
pub fn send_control_message(
    socket_path: &Path,
    msg: &IpcMessage,
    read_timeout: Duration,
) -> Result<Option<IpcReply>, ControlError> {
    let mut stream = UnixStream::connect(socket_path).map_err(|err| {
        if matches!(
            err.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        ) {
            ControlError::DaemonUnavailable(format!(
                "agy-pets daemon is not listening on {}: {err}",
                socket_path.display()
            ))
        } else {
            ControlError::Protocol(format!(
                "failed to connect to {}: {err}",
                socket_path.display()
            ))
        }
    })?;

    let _ = stream.set_write_timeout(Some(CONTROL_WRITE_TIMEOUT));
    let _ = stream.set_read_timeout(Some(read_timeout));

    let payload = encode_message(msg).map_err(ControlError::Protocol)?;
    stream
        .write_all(&payload)
        .and_then(|_| stream.flush())
        .map_err(|e| ControlError::Protocol(format!("failed to write IPC request: {e}")))?;

    let _ = stream.shutdown(Shutdown::Write);

    let mut reader = BufReader::new(stream.take((MAX_LINE_BYTES + 1) as u64));
    let mut line = String::new();
    let bytes_read = reader
        .read_line(&mut line)
        .map_err(|e| ControlError::Protocol(format!("failed to read IPC reply: {e}")))?;

    if bytes_read == 0 {
        return Ok(None);
    }

    if line.len() > MAX_LINE_BYTES && !line.ends_with('\n') {
        return Err(ControlError::Protocol(format!(
            "IPC reply exceeded {MAX_LINE_BYTES}-byte limit"
        )));
    }

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let reply = decode_reply(trimmed).map_err(ControlError::Protocol)?;
    Ok(Some(reply))
}
