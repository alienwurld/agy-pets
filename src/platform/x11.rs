use std::ffi::{c_char, c_int, c_uchar, c_uint, c_ulong, c_void, CString};
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::prelude::*;

/// Tracks clipboard read requests performed while pasting into Antigravity's chat input.
#[derive(Clone, Debug)]
pub struct ClipboardPasteProbe {
    pub read_count: Arc<AtomicUsize>,
    pub expected_owner: Option<u32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum PasteProbeStatus {
    Confirmed,
    ExternalClipboardManager,
    NotRead,
}

pub(crate) fn evaluate_paste_probe(
    reads_before: usize,
    reads_after: usize,
    expected_owner: Option<u32>,
    current_owner: Option<u32>,
) -> PasteProbeStatus {
    if reads_after > reads_before {
        PasteProbeStatus::Confirmed
    } else if reads_before > 0 && expected_owner.is_some() && current_owner != expected_owner {
        PasteProbeStatus::ExternalClipboardManager
    } else {
        PasteProbeStatus::NotRead
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct XcbWindowInfo {
    pub(crate) id: u32,
    pub(crate) wm_class: String,
    pub(crate) title: String,
}

const XCB_ATOM_NONE: u32 = 0;
const XCB_ATOM_CARDINAL: u32 = 6;
const XCB_ATOM_STRING: u32 = 31;
const XCB_ATOM_WINDOW: u32 = 33;
const XCB_ATOM_WM_NAME: u32 = 39;
const XCB_ATOM_WM_CLASS: u32 = 67;
const XCB_CLIENT_MESSAGE: u8 = 33;
const XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY: u32 = 524_288;
const XCB_EVENT_MASK_SUBSTRUCTURE_REDIRECT: u32 = 1_048_576;
const XCB_CONFIG_WINDOW_STACK_MODE: u16 = 64;
const XCB_STACK_MODE_ABOVE: u32 = 0;
const XCB_INPUT_FOCUS_POINTER_ROOT: u8 = 1;
const XCB_CURRENT_TIME: u32 = 0;

#[repr(C)]
struct XcbScreen {
    root: u32,
}

#[repr(C)]
struct XcbScreenIterator {
    data: *mut XcbScreen,
    rem: c_int,
    index: c_int,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct XcbCookie {
    sequence: c_uint,
}

#[repr(C)]
struct XcbInternAtomReply {
    response_type: u8,
    pad0: u8,
    sequence: u16,
    length: u32,
    atom: u32,
}

#[repr(C)]
struct XcbGetPropertyReply {
    response_type: u8,
    format: u8,
    sequence: u16,
    length: u32,
    type_: u32,
    bytes_after: u32,
    value_len: u32,
    pad0: [u8; 12],
}

#[repr(C)]
struct XcbGetSelectionOwnerReply {
    response_type: u8,
    pad0: u8,
    sequence: u16,
    length: u32,
    owner: u32,
}

#[repr(C)]
struct XcbClientMessageEvent {
    response_type: u8,
    format: u8,
    sequence: u16,
    window: u32,
    type_: u32,
    data: [u32; 5],
}

struct XcbConnection {
    _lib: DlHandle,
    conn: *mut c_void,
    root: u32,
    disconnect: unsafe extern "C" fn(*mut c_void),
    flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    intern_atom: unsafe extern "C" fn(*mut c_void, u8, u16, *const c_char) -> XcbCookie,
    intern_atom_reply:
        unsafe extern "C" fn(*mut c_void, XcbCookie, *mut *mut c_void) -> *mut XcbInternAtomReply,
    get_property:
        unsafe extern "C" fn(*mut c_void, u8, u32, u32, u32, u32, u32) -> XcbCookie,
    get_property_reply:
        unsafe extern "C" fn(*mut c_void, XcbCookie, *mut *mut c_void) -> *mut XcbGetPropertyReply,
    get_property_value: unsafe extern "C" fn(*const XcbGetPropertyReply) -> *mut c_void,
    get_property_value_length: unsafe extern "C" fn(*const XcbGetPropertyReply) -> c_int,
    get_selection_owner: unsafe extern "C" fn(*mut c_void, u32) -> XcbCookie,
    get_selection_owner_reply: unsafe extern "C" fn(
        *mut c_void,
        XcbCookie,
        *mut *mut c_void,
    ) -> *mut XcbGetSelectionOwnerReply,
    send_event: unsafe extern "C" fn(*mut c_void, u8, u32, u32, *const c_char) -> XcbCookie,
    map_window: unsafe extern "C" fn(*mut c_void, u32) -> XcbCookie,
    configure_window: unsafe extern "C" fn(*mut c_void, u32, u16, *const c_void) -> XcbCookie,
    set_input_focus: unsafe extern "C" fn(*mut c_void, u8, u32, u32) -> XcbCookie,
}

impl Drop for XcbConnection {
    fn drop(&mut self) {
        if !self.conn.is_null() {
            unsafe {
                (self.disconnect)(self.conn);
            }
        }
    }
}

impl XcbConnection {
    fn connect() -> Result<Self, String> {
        unsafe {
            let lib_raw = libc::dlopen(
                c"libxcb.so.1".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if lib_raw.is_null() {
                return Err("libxcb.so.1 unavailable".to_string());
            }
            let lib = DlHandle(lib_raw);

            let xcb_connect: unsafe extern "C" fn(*const c_char, *mut c_int) -> *mut c_void =
                load_dl_symbol(lib.0, b"xcb_connect\0")?;
            let xcb_connection_has_error: unsafe extern "C" fn(*mut c_void) -> c_int =
                load_dl_symbol(lib.0, b"xcb_connection_has_error\0")?;
            let xcb_disconnect: unsafe extern "C" fn(*mut c_void) =
                load_dl_symbol(lib.0, b"xcb_disconnect\0")?;
            let xcb_get_setup: unsafe extern "C" fn(*mut c_void) -> *const c_void =
                load_dl_symbol(lib.0, b"xcb_get_setup\0")?;
            let xcb_setup_roots_iterator: unsafe extern "C" fn(
                *const c_void,
            ) -> XcbScreenIterator =
                load_dl_symbol(lib.0, b"xcb_setup_roots_iterator\0")?;
            let xcb_screen_next: unsafe extern "C" fn(*mut XcbScreenIterator) =
                load_dl_symbol(lib.0, b"xcb_screen_next\0")?;
            let flush: unsafe extern "C" fn(*mut c_void) -> c_int =
                load_dl_symbol(lib.0, b"xcb_flush\0")?;
            let intern_atom: unsafe extern "C" fn(*mut c_void, u8, u16, *const c_char) -> XcbCookie =
                load_dl_symbol(lib.0, b"xcb_intern_atom\0")?;
            let intern_atom_reply: unsafe extern "C" fn(
                *mut c_void,
                XcbCookie,
                *mut *mut c_void,
            ) -> *mut XcbInternAtomReply =
                load_dl_symbol(lib.0, b"xcb_intern_atom_reply\0")?;
            let get_property: unsafe extern "C" fn(
                *mut c_void,
                u8,
                u32,
                u32,
                u32,
                u32,
                u32,
            ) -> XcbCookie = load_dl_symbol(lib.0, b"xcb_get_property\0")?;
            let get_property_reply: unsafe extern "C" fn(
                *mut c_void,
                XcbCookie,
                *mut *mut c_void,
            ) -> *mut XcbGetPropertyReply =
                load_dl_symbol(lib.0, b"xcb_get_property_reply\0")?;
            let get_property_value: unsafe extern "C" fn(*const XcbGetPropertyReply) -> *mut c_void =
                load_dl_symbol(lib.0, b"xcb_get_property_value\0")?;
            let get_property_value_length: unsafe extern "C" fn(
                *const XcbGetPropertyReply,
            ) -> c_int = load_dl_symbol(lib.0, b"xcb_get_property_value_length\0")?;
            let get_selection_owner: unsafe extern "C" fn(*mut c_void, u32) -> XcbCookie =
                load_dl_symbol(lib.0, b"xcb_get_selection_owner\0")?;
            let get_selection_owner_reply: unsafe extern "C" fn(
                *mut c_void,
                XcbCookie,
                *mut *mut c_void,
            ) -> *mut XcbGetSelectionOwnerReply =
                load_dl_symbol(lib.0, b"xcb_get_selection_owner_reply\0")?;
            let send_event: unsafe extern "C" fn(
                *mut c_void,
                u8,
                u32,
                u32,
                *const c_char,
            ) -> XcbCookie = load_dl_symbol(lib.0, b"xcb_send_event\0")?;
            let map_window: unsafe extern "C" fn(*mut c_void, u32) -> XcbCookie =
                load_dl_symbol(lib.0, b"xcb_map_window\0")?;
            let configure_window: unsafe extern "C" fn(
                *mut c_void,
                u32,
                u16,
                *const c_void,
            ) -> XcbCookie = load_dl_symbol(lib.0, b"xcb_configure_window\0")?;
            let set_input_focus: unsafe extern "C" fn(*mut c_void, u8, u32, u32) -> XcbCookie =
                load_dl_symbol(lib.0, b"xcb_set_input_focus\0")?;

            let mut screen_nbr: c_int = 0;
            let conn = xcb_connect(ptr::null(), &mut screen_nbr);
            if conn.is_null() {
                return Err("xcb_connect returned null".to_string());
            }
            if xcb_connection_has_error(conn) != 0 {
                xcb_disconnect(conn);
                return Err("XCB connection failed".to_string());
            }

            let setup = xcb_get_setup(conn);
            if setup.is_null() {
                xcb_disconnect(conn);
                return Err("xcb_get_setup returned null".to_string());
            }

            let mut iter = xcb_setup_roots_iterator(setup);
            let mut idx = 0;
            while idx < screen_nbr && iter.rem > 1 {
                xcb_screen_next(&mut iter);
                idx += 1;
            }
            if iter.rem <= 0 || iter.data.is_null() {
                xcb_disconnect(conn);
                return Err("no XCB screen available".to_string());
            }
            let root = (*iter.data).root;

            Ok(Self {
                _lib: lib,
                conn,
                root,
                disconnect: xcb_disconnect,
                flush,
                intern_atom,
                intern_atom_reply,
                get_property,
                get_property_reply,
                get_property_value,
                get_property_value_length,
                get_selection_owner,
                get_selection_owner_reply,
                send_event,
                map_window,
                configure_window,
                set_input_focus,
            })
        }
    }

    fn intern_atom(&self, name: &str) -> Option<u32> {
        let len = u16::try_from(name.len()).ok()?;
        unsafe {
            let cookie = (self.intern_atom)(self.conn, 0, len, name.as_ptr().cast::<c_char>());
            let mut err: *mut c_void = ptr::null_mut();
            let reply = (self.intern_atom_reply)(self.conn, cookie, &mut err);
            if !err.is_null() {
                libc::free(err);
            }
            if reply.is_null() {
                return None;
            }
            let atom = (*reply).atom;
            libc::free(reply.cast::<c_void>());
            if atom == XCB_ATOM_NONE {
                None
            } else {
                Some(atom)
            }
        }
    }

    fn get_property_u32_vec(&self, win: u32, prop: u32, prop_type: u32) -> Option<Vec<u32>> {
        unsafe {
            let cookie = (self.get_property)(self.conn, 0, win, prop, prop_type, 0, 4096);
            let mut err: *mut c_void = ptr::null_mut();
            let reply = (self.get_property_reply)(self.conn, cookie, &mut err);
            if !err.is_null() {
                libc::free(err);
            }
            if reply.is_null() {
                return None;
            }
            let result = if (*reply).format == 32 {
                let byte_len = (self.get_property_value_length)(reply).max(0) as usize;
                let count = byte_len / std::mem::size_of::<u32>();
                let ptr = (self.get_property_value)(reply).cast::<u32>();
                if count == 0 || ptr.is_null() {
                    Some(Vec::new())
                } else {
                    Some(std::slice::from_raw_parts(ptr, count).to_vec())
                }
            } else {
                None
            };
            libc::free(reply.cast::<c_void>());
            result
        }
    }

    fn get_property_bytes(&self, win: u32, prop: u32, prop_type: u32) -> Option<Vec<u8>> {
        unsafe {
            let cookie = (self.get_property)(self.conn, 0, win, prop, prop_type, 0, 4096);
            let mut err: *mut c_void = ptr::null_mut();
            let reply = (self.get_property_reply)(self.conn, cookie, &mut err);
            if !err.is_null() {
                libc::free(err);
            }
            if reply.is_null() {
                return None;
            }
            let result = if (*reply).format == 8 {
                let byte_len = (self.get_property_value_length)(reply).max(0) as usize;
                let ptr = (self.get_property_value)(reply).cast::<u8>();
                if byte_len == 0 || ptr.is_null() {
                    Some(Vec::new())
                } else {
                    Some(std::slice::from_raw_parts(ptr, byte_len).to_vec())
                }
            } else {
                None
            };
            libc::free(reply.cast::<c_void>());
            result
        }
    }

    fn window_class(&self, win: u32) -> String {
        let Some(bytes) = self.get_property_bytes(win, XCB_ATOM_WM_CLASS, XCB_ATOM_STRING) else {
            return String::new();
        };
        bytes
            .split(|&b| b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<_>>()
            .join(".")
    }

    fn window_title(&self, win: u32, net_wm_name: Option<u32>, utf8_string: Option<u32>) -> String {
        if let Some(atom_name) = net_wm_name {
            let prop_type = utf8_string.unwrap_or(XCB_ATOM_NONE);
            let bytes = self
                .get_property_bytes(win, atom_name, prop_type)
                .filter(|b| !b.is_empty())
                .or_else(|| {
                    self.get_property_bytes(win, atom_name, XCB_ATOM_NONE)
                        .filter(|b| !b.is_empty())
                });
            if let Some(bytes) = bytes {
                let trimmed = bytes.split(|&b| b == 0).next().unwrap_or(&bytes);
                let text = String::from_utf8_lossy(trimmed).trim().to_string();
                if !text.is_empty() {
                    return text;
                }
            }
        }
        if let Some(bytes) = self.get_property_bytes(win, XCB_ATOM_WM_NAME, XCB_ATOM_NONE) {
            let trimmed = bytes.split(|&b| b == 0).next().unwrap_or(&bytes);
            return String::from_utf8_lossy(trimmed).trim().to_string();
        }
        String::new()
    }

    fn list_client_windows(&self) -> Vec<XcbWindowInfo> {
        let net_client_stacking = self.intern_atom("_NET_CLIENT_LIST_STACKING");
        let net_client_list = self.intern_atom("_NET_CLIENT_LIST");
        let net_wm_name = self.intern_atom("_NET_WM_NAME");
        let utf8_string = self.intern_atom("UTF8_STRING");

        let ids = net_client_stacking
            .and_then(|atom| self.get_property_u32_vec(self.root, atom, XCB_ATOM_WINDOW))
            .filter(|v| !v.is_empty())
            .map(|mut v| {
                // _NET_CLIENT_LIST_STACKING is bottom-to-top; reverse so top-most comes first.
                v.reverse();
                v
            })
            .or_else(|| {
                net_client_list
                    .and_then(|atom| self.get_property_u32_vec(self.root, atom, XCB_ATOM_WINDOW))
            })
            .unwrap_or_default();

        let mut windows = Vec::with_capacity(ids.len());
        for id in ids {
            if id == 0 {
                continue;
            }
            let wm_class = self.window_class(id);
            let title = self.window_title(id, net_wm_name, utf8_string);
            if wm_class.is_empty() && title.is_empty() {
                continue;
            }
            windows.push(XcbWindowInfo {
                id,
                wm_class,
                title,
            });
        }
        windows
    }

    fn active_window(&self) -> Option<u32> {
        let atom = self.intern_atom("_NET_ACTIVE_WINDOW")?;
        let vals = self.get_property_u32_vec(self.root, atom, XCB_ATOM_WINDOW)?;
        vals.first().copied().filter(|&id| id != 0)
    }

    fn selection_owner(&self, selection_name: &str) -> Option<u32> {
        let atom = self.intern_atom(selection_name)?;
        unsafe {
            let cookie = (self.get_selection_owner)(self.conn, atom);
            let mut err: *mut c_void = ptr::null_mut();
            let reply = (self.get_selection_owner_reply)(self.conn, cookie, &mut err);
            if !err.is_null() {
                libc::free(err);
            }
            if reply.is_null() {
                return None;
            }
            let owner = (*reply).owner;
            libc::free(reply.cast::<c_void>());
            if owner == 0 {
                None
            } else {
                Some(owner)
            }
        }
    }

    fn send_client_message(&self, target_win: u32, msg_type: u32, data: [u32; 5]) {
        let event = XcbClientMessageEvent {
            response_type: XCB_CLIENT_MESSAGE,
            format: 32,
            sequence: 0,
            window: target_win,
            type_: msg_type,
            data,
        };
        debug_assert_eq!(std::mem::size_of::<XcbClientMessageEvent>(), 32);
        unsafe {
            (self.send_event)(
                self.conn,
                0,
                self.root,
                XCB_EVENT_MASK_SUBSTRUCTURE_REDIRECT | XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY,
                (&event as *const XcbClientMessageEvent).cast::<c_char>(),
            );
        }
    }

    fn activate_window(&self, target_win: u32) {
        let current_desktop = self
            .intern_atom("_NET_CURRENT_DESKTOP")
            .and_then(|atom| self.get_property_u32_vec(self.root, atom, XCB_ATOM_CARDINAL))
            .and_then(|v| v.first().copied());
        let win_desktop = self
            .intern_atom("_NET_WM_DESKTOP")
            .and_then(|atom| self.get_property_u32_vec(target_win, atom, XCB_ATOM_CARDINAL))
            .and_then(|v| v.first().copied());

        if let (Some(wd), Some(atom_cur_desk)) =
            (win_desktop, self.intern_atom("_NET_CURRENT_DESKTOP"))
        {
            if wd != 0xFFFF_FFFF && current_desktop != Some(wd) {
                self.send_client_message(self.root, atom_cur_desk, [wd, XCB_CURRENT_TIME, 0, 0, 0]);
            }
        }

        if let (Some(atom_state), Some(atom_hidden)) = (
            self.intern_atom("_NET_WM_STATE"),
            self.intern_atom("_NET_WM_STATE_HIDDEN"),
        ) {
            self.send_client_message(target_win, atom_state, [0, atom_hidden, 0, 2, 0]);
        }

        let above = XCB_STACK_MODE_ABOVE;
        unsafe {
            (self.map_window)(self.conn, target_win);
            (self.configure_window)(
                self.conn,
                target_win,
                XCB_CONFIG_WINDOW_STACK_MODE,
                (&above as *const u32).cast::<c_void>(),
            );
        }

        if let Some(atom_active) = self.intern_atom("_NET_ACTIVE_WINDOW") {
            let cur_active = self.active_window().unwrap_or(0);
            // source indication = 2 (pager) satisfies EWMH focus-stealing prevention in Muffin/Cinnamon.
            self.send_client_message(
                target_win,
                atom_active,
                [2, XCB_CURRENT_TIME, cur_active, 0, 0],
            );
        }

        unsafe {
            (self.flush)(self.conn);
        }
    }

    fn set_input_focus(&self, target_win: u32) {
        unsafe {
            (self.set_input_focus)(
                self.conn,
                XCB_INPUT_FOCUS_POINTER_ROOT,
                target_win,
                XCB_CURRENT_TIME,
            );
            (self.flush)(self.conn);
        }
    }
}

/// Return the current X11 `CLIPBOARD` selection owner window ID, if any.
pub fn clipboard_selection_owner() -> Option<u32> {
    XcbConnection::connect()
        .ok()?
        .selection_owner("CLIPBOARD")
}

fn is_companion_window(class_lower: &str, title_lower: &str) -> bool {
    class_lower.contains("agy-pets")
        || title_lower.starts_with("agy-pets —")
        || title_lower.starts_with("agy-pets quick")
        || title_lower.starts_with("agy-pets activity")
        || title_lower.starts_with("agy-pets switcher")
}

pub(crate) fn select_antigravity_window_id(
    windows: &[XcbWindowInfo],
    preferred_workspace: Option<&str>,
) -> Option<u32> {
    let mut class_matches: Vec<(u32, String)> = Vec::new();
    let mut title_matches: Vec<(u32, String)> = Vec::new();

    for win in windows {
        let class_lower = win.wm_class.to_ascii_lowercase();
        let title_lower = win.title.to_ascii_lowercase();
        if is_companion_window(&class_lower, &title_lower) {
            continue;
        }
        if class_lower.contains("antigravity") {
            class_matches.push((win.id, title_lower));
        } else if title_lower.contains("antigravity") {
            title_matches.push((win.id, title_lower));
        }
    }

    let candidates = if !class_matches.is_empty() {
        &class_matches
    } else {
        &title_matches
    };

    if let Some(ws) = preferred_workspace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
    {
        if let Some((win_id, _)) = candidates.iter().find(|(_, title)| title.contains(&ws)) {
            return Some(*win_id);
        }
    }

    candidates.first().map(|(win_id, _)| *win_id)
}

/// Monitor or workarea bounding rectangle in X11 root screen coordinates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl From<gdk::Rectangle> for ScreenRect {
    fn from(rect: gdk::Rectangle) -> Self {
        Self {
            x: rect.x(),
            y: rect.y(),
            width: rect.width(),
            height: rect.height(),
        }
    }
}

/// Return the workarea of the monitor containing `(x, y)`, falling back to the primary monitor.
pub fn monitor_workarea_at(x: i32, y: i32) -> Option<ScreenRect> {
    let display = gdk::Display::default()?;
    let monitor = display
        .monitor_at_point(x, y)
        .or_else(|| display.primary_monitor())
        .or_else(|| display.monitor(0))?;
    Some(monitor.workarea().into())
}

/// Return the primary monitor's usable workarea, falling back to monitor 0.
pub fn primary_workarea() -> Option<ScreenRect> {
    let display = gdk::Display::default()?;
    let monitor = display.primary_monitor().or_else(|| display.monitor(0))?;
    Some(monitor.workarea().into())
}

/// Query the current pointer root coordinates across all monitors.
pub fn pointer_root_position() -> Option<(i32, i32)> {
    let display = gdk::Display::default()?;
    let seat = display.default_seat()?;
    let pointer = seat.pointer()?;
    let (_screen, x, y) = pointer.position();
    Some((x, y))
}

/// Clamp a window top-left coordinate so it stays within `area` respecting `margin`.
pub fn clamp_window_to_workarea(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    area: ScreenRect,
    margin: i32,
) -> (i32, i32) {
    let (min_x, max_x) = horizontal_wander_bounds(area, win_w, margin);
    let min_y = area.y + margin.max(0);
    let max_y = (area.y + area.height - win_h - margin.max(0)).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

/// Compute `(min_x, max_x)` horizontal top-left bounds for wandering inside `area`.
pub fn horizontal_wander_bounds(area: ScreenRect, win_w: i32, margin: i32) -> (i32, i32) {
    let safe_margin = margin.max(0);
    let min_x = area.x + safe_margin;
    let max_x = (area.x + area.width - win_w - safe_margin).max(min_x);
    (min_x, max_x)
}

/// Clamp `(x, y)` inside `area` (respecting `edge_margin`) and snap to any edge within `snap_threshold`.
pub fn snap_window_to_workarea_edges(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    area: ScreenRect,
    snap_threshold: i32,
    edge_margin: i32,
) -> (i32, i32) {
    let safe_margin = edge_margin.max(0);
    let (min_x, max_x) = horizontal_wander_bounds(area, win_w, safe_margin);
    let min_y = area.y + safe_margin;
    let max_y = (area.y + area.height - win_h - safe_margin).max(min_y);

    let mut cx = x.clamp(min_x, max_x);
    let mut cy = y.clamp(min_y, max_y);

    if snap_threshold > 0 {
        if (cx - min_x).abs() <= snap_threshold {
            cx = min_x;
        } else if (max_x - cx).abs() <= snap_threshold {
            cx = max_x;
        }

        if (cy - min_y).abs() <= snap_threshold {
            cy = min_y;
        } else if (max_y - cy).abs() <= snap_threshold {
            cy = max_y;
        }
    }

    (cx, cy)
}

/// Reposition a resized window so its horizontal center and bottom edge remain anchored,
/// optionally clamping to `area` with `margin`.
pub fn anchor_resized_window(
    old_rect: ScreenRect,
    new_w: i32,
    new_h: i32,
    area: Option<ScreenRect>,
    margin: i32,
) -> (i32, i32) {
    let nx = old_rect.x + (old_rect.width - new_w) / 2;
    let ny = old_rect.y + (old_rect.height - new_h);
    match area {
        Some(rect) => clamp_window_to_workarea(nx, ny, new_w, new_h, rect, margin),
        None => (nx, ny),
    }
}

/// Focus the Antigravity desktop window (preferring one matching `preferred_workspace`) via `wmctrl`.
pub fn focus_antigravity_window_for(preferred_workspace: Option<&str>) -> bool {
    focus_antigravity_window_id(preferred_workspace).is_some()
}

/// Focus the Antigravity desktop window (preferring `preferred_workspace`) and return its X11 window ID.
pub fn focus_antigravity_window_id(preferred_workspace: Option<&str>) -> Option<String> {
    if let Ok(conn) = XcbConnection::connect() {
        let windows = conn.list_client_windows();
        let win_id = select_antigravity_window_id(&windows, preferred_workspace)?;
        conn.activate_window(win_id);
        return Some(format!("0x{win_id:08x}"));
    }

    let output = match Command::new("wmctrl").arg("-lx").output() {
        Ok(out) if out.status.success() => out,
        _ => return None,
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let win_id = parse_antigravity_window_id_for(&stdout, preferred_workspace)?;

    let ok = matches!(
        Command::new("wmctrl").args(["-ia", &win_id]).status(),
        Ok(status) if status.success()
    );
    if ok {
        Some(win_id)
    } else {
        None
    }
}

/// Query the active Antigravity window's X11 title as a conversation task-title fallback
/// when `ConversationService` credentials are unavailable.
pub fn antigravity_conversation_title(preferred_workspace: Option<&str>) -> Option<String> {
    if let Ok(conn) = XcbConnection::connect() {
        let windows = conn.list_client_windows();
        let active_win_id = conn.active_window();
        let mut active_candidates: Vec<String> = Vec::new();
        let mut other_candidates: Vec<String> = Vec::new();
        for win in windows {
            let class_lower = win.wm_class.to_ascii_lowercase();
            let title_lower = win.title.to_ascii_lowercase();
            if is_companion_window(&class_lower, &title_lower)
                || !class_lower.contains("antigravity")
            {
                continue;
            }
            if active_win_id == Some(win.id) {
                active_candidates.push(win.title);
            } else {
                other_candidates.push(win.title);
            }
        }
        return active_candidates
            .into_iter()
            .chain(other_candidates)
            .find_map(|raw| sanitize_antigravity_window_title(&raw, preferred_workspace));
    }

    let output = match Command::new("wmctrl").arg("-lx").output() {
        Ok(out) if out.status.success() => out,
        _ => return None,
    };
    let active_win_id = Command::new("xprop")
        .args(["-root", "_NET_ACTIVE_WINDOW"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| parse_net_active_window_id(&String::from_utf8_lossy(&out.stdout)));

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_antigravity_window_title_from(&stdout, active_win_id, preferred_workspace)
}

/// Extract a sanitized Antigravity conversation title from `wmctrl -lx` output,
/// checking the currently focused Antigravity window first.
pub(crate) fn parse_antigravity_window_title_from(
    wmctrl_output: &str,
    active_win_id: Option<u64>,
    preferred_workspace: Option<&str>,
) -> Option<String> {
    let mut active_candidates: Vec<String> = Vec::new();
    let mut other_candidates: Vec<String> = Vec::new();

    for line in wmctrl_output.lines() {
        let mut fields = line.split_whitespace();
        let Some(win_id) = fields.next() else {
            continue;
        };
        let Some(_desktop) = fields.next() else {
            continue;
        };
        let Some(wm_class) = fields.next() else {
            continue;
        };
        let _host = fields.next();
        let title: String = fields.collect::<Vec<_>>().join(" ");

        let class_lower = wm_class.to_ascii_lowercase();
        let title_lower = title.to_ascii_lowercase();
        if is_companion_window(&class_lower, &title_lower) || !class_lower.contains("antigravity") {
            continue;
        }

        if active_win_id.is_some() && parse_x11_window_hex(win_id) == active_win_id {
            active_candidates.push(title);
        } else {
            other_candidates.push(title);
        }
    }

    active_candidates
        .into_iter()
        .chain(other_candidates)
        .find_map(|raw| sanitize_antigravity_window_title(&raw, preferred_workspace))
}

fn sanitize_antigravity_window_title(
    raw: &str,
    preferred_workspace: Option<&str>,
) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }

    let lower = collapsed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "antigravity"
            | "google antigravity"
            | "new conversation"
            | "new chat"
            | "new task"
            | "home"
            | "settings"
            | "plugins"
            | "automations"
            | "customizations"
            | "inbox"
            | "projects"
            | "welcome"
    ) {
        return None;
    }

    if lower.ends_with(" - antigravity")
        || lower.ends_with(" — antigravity")
        || lower.ends_with(" | antigravity")
    {
        return None;
    }

    if let Some(ws) = preferred_workspace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
    {
        if lower == ws {
            return None;
        }
    }

    if let Some(prefix) = collapsed.strip_suffix("...") {
        let trimmed = prefix.trim_end();
        if trimmed.is_empty() {
            return None;
        }
        return Some(format!("{trimmed}…"));
    }

    Some(collapsed)
}

/// Extract the X11 window ID of an Antigravity window from `wmctrl -lx` output.
#[cfg(test)]
pub(crate) fn parse_antigravity_window_id(wmctrl_output: &str) -> Option<String> {
    parse_antigravity_window_id_for(wmctrl_output, None)
}

/// Extract the X11 window ID of an Antigravity window from `wmctrl -lx` output,
/// preferring a window whose title contains `preferred_workspace`.
pub(crate) fn parse_antigravity_window_id_for(
    wmctrl_output: &str,
    preferred_workspace: Option<&str>,
) -> Option<String> {
    let mut class_matches: Vec<(String, String)> = Vec::new();
    let mut title_matches: Vec<(String, String)> = Vec::new();

    for line in wmctrl_output.lines() {
        let mut fields = line.split_whitespace();
        let Some(win_id) = fields.next() else {
            continue;
        };
        let Some(_desktop) = fields.next() else {
            continue;
        };
        let Some(wm_class) = fields.next() else {
            continue;
        };
        let _host = fields.next();
        let title: String = fields.collect::<Vec<_>>().join(" ");

        let class_lower = wm_class.to_ascii_lowercase();
        let title_lower = title.to_ascii_lowercase();
        if is_companion_window(&class_lower, &title_lower) {
            continue;
        }

        if class_lower.contains("antigravity") {
            class_matches.push((win_id.to_string(), title_lower));
        } else if title_lower.contains("antigravity") {
            title_matches.push((win_id.to_string(), title_lower));
        }
    }

    let candidates = if !class_matches.is_empty() {
        &class_matches
    } else {
        &title_matches
    };

    if let Some(ws) = preferred_workspace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
    {
        if let Some((win_id, _)) = candidates.iter().find(|(_, title)| title.contains(&ws)) {
            return Some(win_id.clone());
        }
    }

    candidates.first().map(|(win_id, _)| win_id.clone())
}

/// Parsed keyboard shortcut ready for X11 XTest injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyShortcut {
    pub modifiers: Vec<&'static str>,
    pub key: String,
}

/// Parse a human shortcut spec like `"ctrl+m"` or `"ctrl+shift+f5"` into X11 keysym names.
pub fn parse_shortcut(spec: &str) -> Result<KeyShortcut, String> {
    let tokens: Vec<&str> = spec
        .split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("shortcut cannot be empty".to_string());
    }

    let mut modifiers: Vec<&'static str> = Vec::new();
    let mut key: Option<String> = None;

    for (idx, token) in tokens.iter().enumerate() {
        let lower = token.to_ascii_lowercase();
        let mapped_mod = match lower.as_str() {
            "ctrl" | "control" => Some("Control_L"),
            "shift" => Some("Shift_L"),
            "alt" | "mod1" => Some("Alt_L"),
            "super" | "meta" | "mod4" => Some("Super_L"),
            _ => None,
        };

        if let Some(mod_sym) = mapped_mod {
            if idx + 1 == tokens.len() {
                return Err(format!("shortcut '{spec}' is missing a key after modifier '{token}'"));
            }
            if !modifiers.contains(&mod_sym) {
                modifiers.push(mod_sym);
            }
        } else if idx + 1 != tokens.len() {
            return Err(format!(
                "unexpected non-modifier token '{token}' before end of shortcut '{spec}'"
            ));
        } else {
            let normalized_key = normalize_keysym_name(token);
            key = Some(normalized_key);
        }
    }

    let key = key.ok_or_else(|| format!("shortcut '{spec}' must end with a non-modifier key"))?;
    Ok(KeyShortcut { modifiers, key })
}

fn normalize_keysym_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 1 {
        let ch = trimmed.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            return ch.to_ascii_lowercase().to_string();
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(num) = rest.parse::<u8>() {
            if (1..=12).contains(&num) {
                return format!("F{num}");
            }
        }
    }
    match lower.as_str() {
        "esc" | "escape" => "Escape".to_string(),
        "enter" | "return" => "Return".to_string(),
        "insert" | "ins" => "Insert".to_string(),
        "space" => "space".to_string(),
        "tab" => "Tab".to_string(),
        _ => trimmed.to_string(),
    }
}

pub(crate) fn parse_x11_window_hex(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_end_matches(',');
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?;
    u64::from_str_radix(hex, 16).ok()
}

pub(crate) fn parse_net_active_window_id(xprop_output: &str) -> Option<u64> {
    for token in xprop_output.split_whitespace().rev() {
        if let Some(id) = parse_x11_window_hex(token) {
            return Some(id);
        }
    }
    None
}

fn active_window_id() -> Option<u64> {
    if let Ok(conn) = XcbConnection::connect() {
        return conn.active_window().map(u64::from);
    }
    Command::new("xprop")
        .args(["-root", "_NET_ACTIVE_WINDOW"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| parse_net_active_window_id(&String::from_utf8_lossy(&out.stdout)))
}

fn is_window_active(target_win_id: &str) -> bool {
    let Some(target_id) = parse_x11_window_hex(target_win_id) else {
        return false;
    };
    active_window_id() == Some(target_id)
}

fn retry_activate_window(target_win_id: &str, target_id: u64) {
    if let Ok(conn) = XcbConnection::connect() {
        if let Ok(win) = u32::try_from(target_id) {
            conn.activate_window(win);
            conn.set_input_focus(win);
        }
        return;
    }
    let _ = Command::new("wmctrl").args(["-ia", target_win_id]).status();
}

fn wait_for_active_window(target_win_id: &str, max_wait: Duration) -> bool {
    let Some(target_id) = parse_x11_window_hex(target_win_id) else {
        return false;
    };

    let start = Instant::now();
    let deadline = start + max_wait;
    let mut retried = false;

    loop {
        if active_window_id() == Some(target_id) {
            // Give Electron a short moment to route keyboard focus after WM activation.
            thread::sleep(Duration::from_millis(80));
            return true;
        }

        if !retried && start.elapsed() >= Duration::from_millis(250) {
            retried = true;
            retry_activate_window(target_win_id, target_id);
        }

        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_keys_released_x11(max_wait: Duration) {
    unsafe {
        let x11_raw = libc::dlopen(
            c"libX11.so.6".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if x11_raw.is_null() {
            return;
        }
        let x11 = DlHandle(x11_raw);

        let Ok(x_open_display): Result<unsafe extern "C" fn(*const c_char) -> *mut c_void, _> =
            load_dl_symbol(x11.0, b"XOpenDisplay\0")
        else {
            return;
        };
        let Ok(x_close_display): Result<unsafe extern "C" fn(*mut c_void) -> c_int, _> =
            load_dl_symbol(x11.0, b"XCloseDisplay\0")
        else {
            return;
        };
        let Ok(x_string_to_keysym): Result<unsafe extern "C" fn(*const c_char) -> c_ulong, _> =
            load_dl_symbol(x11.0, b"XStringToKeysym\0")
        else {
            return;
        };
        let Ok(x_keysym_to_keycode): Result<unsafe extern "C" fn(*mut c_void, c_ulong) -> c_uchar, _> =
            load_dl_symbol(x11.0, b"XKeysymToKeycode\0")
        else {
            return;
        };
        let Ok(x_query_keymap): Result<unsafe extern "C" fn(*mut c_void, *mut c_char) -> c_int, _> =
            load_dl_symbol(x11.0, b"XQueryKeymap\0")
        else {
            return;
        };

        let dpy_raw = x_open_display(ptr::null());
        if dpy_raw.is_null() {
            return;
        }
        let dpy = XDisplayGuard {
            dpy: dpy_raw,
            close_fn: x_close_display,
        };

        let key_names = [
            "Return",
            "KP_Enter",
            "Control_L",
            "Control_R",
            "Shift_L",
            "Shift_R",
            "Alt_L",
            "Alt_R",
            "Super_L",
            "Super_R",
        ];
        let mut codes = Vec::with_capacity(key_names.len());
        for name in key_names {
            if let Ok(c_name) = CString::new(name) {
                let sym = x_string_to_keysym(c_name.as_ptr());
                if sym != 0 {
                    let code = x_keysym_to_keycode(dpy.dpy, sym);
                    if code != 0 {
                        codes.push(code);
                    }
                }
            }
        }
        if codes.is_empty() {
            return;
        }

        let deadline = Instant::now() + max_wait;
        let mut keys = [0u8; 32];
        loop {
            x_query_keymap(dpy.dpy, keys.as_mut_ptr().cast::<c_char>());
            let any_down = codes.iter().any(|&code| {
                let byte_idx = (code / 8) as usize;
                let bit_mask = 1u8 << (code % 8);
                byte_idx < keys.len() && (keys[byte_idx] & bit_mask) != 0
            });
            if !any_down || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
}

struct DlHandle(*mut c_void);

impl Drop for DlHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                libc::dlclose(self.0);
            }
        }
    }
}

struct XDisplayGuard {
    dpy: *mut c_void,
    close_fn: unsafe extern "C" fn(*mut c_void) -> c_int,
}

impl Drop for XDisplayGuard {
    fn drop(&mut self) {
        if !self.dpy.is_null() {
            unsafe {
                (self.close_fn)(self.dpy);
            }
        }
    }
}

unsafe fn load_dl_symbol<T>(handle: *mut c_void, name: &'static [u8]) -> Result<T, String> {
    let ptr = libc::dlsym(handle, name.as_ptr().cast::<c_char>());
    if ptr.is_null() {
        let sym = std::str::from_utf8(&name[..name.len().saturating_sub(1)]).unwrap_or("?");
        return Err(format!("missing X11 symbol '{sym}'"));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

fn send_key_shortcut_xtest(shortcut: &KeyShortcut) -> Result<(), String> {
    unsafe {
        let x11_raw = libc::dlopen(
            c"libX11.so.6".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if x11_raw.is_null() {
            return Err("libX11.so.6 unavailable".to_string());
        }
        let x11 = DlHandle(x11_raw);

        let xtst_raw = libc::dlopen(
            c"libXtst.so.6".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if xtst_raw.is_null() {
            return Err("libXtst.so.6 unavailable".to_string());
        }
        let xtst = DlHandle(xtst_raw);

        let x_open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void =
            load_dl_symbol(x11.0, b"XOpenDisplay\0")?;
        let x_close_display: unsafe extern "C" fn(*mut c_void) -> c_int =
            load_dl_symbol(x11.0, b"XCloseDisplay\0")?;
        let x_flush: unsafe extern "C" fn(*mut c_void) -> c_int =
            load_dl_symbol(x11.0, b"XFlush\0")?;
        let x_sync: unsafe extern "C" fn(*mut c_void, c_int) -> c_int =
            load_dl_symbol(x11.0, b"XSync\0")?;
        let x_string_to_keysym: unsafe extern "C" fn(*const c_char) -> c_ulong =
            load_dl_symbol(x11.0, b"XStringToKeysym\0")?;
        let x_keysym_to_keycode: unsafe extern "C" fn(*mut c_void, c_ulong) -> c_uchar =
            load_dl_symbol(x11.0, b"XKeysymToKeycode\0")?;
        let xtest_fake_key_event: unsafe extern "C" fn(
            *mut c_void,
            c_uint,
            c_int,
            c_ulong,
        ) -> c_int = load_dl_symbol(xtst.0, b"XTestFakeKeyEvent\0")?;

        let dpy_raw = x_open_display(ptr::null());
        if dpy_raw.is_null() {
            return Err("XOpenDisplay returned null".to_string());
        }
        let dpy = XDisplayGuard {
            dpy: dpy_raw,
            close_fn: x_close_display,
        };

        let resolve_keycode = |sym_name: &str| -> Result<c_uint, String> {
            let c_name = CString::new(sym_name)
                .map_err(|_| format!("invalid keysym name '{sym_name}'"))?;
            let keysym = x_string_to_keysym(c_name.as_ptr());
            if keysym == 0 {
                return Err(format!("unknown X11 keysym '{sym_name}'"));
            }
            let code = x_keysym_to_keycode(dpy.dpy, keysym);
            if code == 0 {
                return Err(format!("no X11 keycode mapped for '{sym_name}'"));
            }
            Ok(c_uint::from(code))
        };

        let mut mod_codes = Vec::with_capacity(shortcut.modifiers.len());
        for m in &shortcut.modifiers {
            mod_codes.push(resolve_keycode(m)?);
        }
        let key_code = resolve_keycode(&shortcut.key)?;

        for &mc in &mod_codes {
            xtest_fake_key_event(dpy.dpy, mc, 1, 0);
        }
        x_sync(dpy.dpy, 0);
        if !mod_codes.is_empty() {
            thread::sleep(Duration::from_millis(20));
        }

        xtest_fake_key_event(dpy.dpy, key_code, 1, 0);
        x_sync(dpy.dpy, 0);
        thread::sleep(Duration::from_millis(25));

        xtest_fake_key_event(dpy.dpy, key_code, 0, 0);
        x_sync(dpy.dpy, 0);
        if !mod_codes.is_empty() {
            thread::sleep(Duration::from_millis(20));
        }

        for &mc in mod_codes.iter().rev() {
            xtest_fake_key_event(dpy.dpy, mc, 0, 0);
        }
        x_flush(dpy.dpy);
        x_sync(dpy.dpy, 0);
        thread::sleep(Duration::from_millis(15));
        Ok(())
    }
}

/// Inject a keyboard shortcut (such as `"ctrl+m"`) on the active X11 display using XTest,
/// falling back to `xdotool` if `libXtst` is unavailable.
pub fn send_key_shortcut(spec: &str) -> Result<(), String> {
    let shortcut = parse_shortcut(spec)?;
    match send_key_shortcut_xtest(&shortcut) {
        Ok(()) => Ok(()),
        Err(xtest_err) => {
            let status = Command::new("xdotool")
                .args(["key", "--clearmodifiers", spec.trim()])
                .status();
            match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(format!(
                    "XTest failed ({xtest_err}); xdotool exited with {s}"
                )),
                Err(err) => Err(format!(
                    "XTest failed ({xtest_err}); xdotool unavailable ({err})"
                )),
            }
        }
    }
}

/// Check whether any Antigravity window is currently open via XCB, falling back to `wmctrl -lx`.
pub fn has_antigravity_window() -> bool {
    if let Ok(conn) = XcbConnection::connect() {
        let windows = conn.list_client_windows();
        return select_antigravity_window_id(&windows, None).is_some();
    }

    let output = match Command::new("wmctrl").arg("-lx").output() {
        Ok(out) if out.status.success() => out,
        _ => return false,
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_antigravity_window_id_for(&stdout, None).is_some()
}

fn try_paste_into_active_chat(
    focus_spec: Option<&str>,
    paste_shortcut: &str,
    wait_timeout: Duration,
    probe: Option<&ClipboardPasteProbe>,
) -> Result<PasteProbeStatus, String> {
    if let Some(sc) = focus_spec {
        send_key_shortcut(sc)?;
        thread::sleep(Duration::from_millis(120));
    }

    send_key_shortcut("ctrl+a")?;
    thread::sleep(Duration::from_millis(60));

    let reads_before = probe
        .map(|p| p.read_count.load(Ordering::SeqCst))
        .unwrap_or(0);
    send_key_shortcut(paste_shortcut)?;

    if let Some(p) = probe {
        let deadline = Instant::now() + wait_timeout;
        loop {
            let reads_now = p.read_count.load(Ordering::SeqCst);
            if reads_now > reads_before {
                return Ok(PasteProbeStatus::Confirmed);
            }
            if Instant::now() >= deadline {
                return Ok(evaluate_paste_probe(
                    reads_before,
                    reads_now,
                    p.expected_owner,
                    clipboard_selection_owner(),
                ));
            }
            thread::sleep(Duration::from_millis(15));
        }
    } else {
        thread::sleep(Duration::from_millis(220));
        Ok(PasteProbeStatus::Confirmed)
    }
}

/// Focus the Antigravity window and paste+submit the clipboard contents into its chat box.
#[cfg(test)]
pub fn focus_antigravity_and_submit_clipboard(
    preferred_workspace: Option<&str>,
    focus_chat_shortcut: Option<&str>,
    submit_shortcut: &str,
) -> Result<(), String> {
    focus_antigravity_and_submit_clipboard_with_probe(
        preferred_workspace,
        focus_chat_shortcut,
        submit_shortcut,
        None,
    )
}

/// Focus the Antigravity window, confirm clipboard paste via `probe` when supplied, and submit.
pub fn focus_antigravity_and_submit_clipboard_with_probe(
    preferred_workspace: Option<&str>,
    focus_chat_shortcut: Option<&str>,
    submit_shortcut: &str,
    probe: Option<&ClipboardPasteProbe>,
) -> Result<(), String> {
    let focus_spec = focus_chat_shortcut
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| !matches!(s.to_ascii_lowercase().as_str(), "none" | "off"));
    if let Some(sc) = focus_spec {
        parse_shortcut(sc)?;
    }
    let submit_spec = submit_shortcut.trim();
    parse_shortcut(submit_spec)?;

    wait_for_keys_released_x11(Duration::from_millis(250));

    let win_id = focus_antigravity_window_id(preferred_workspace)
        .ok_or_else(|| "Antigravity window not found".to_string())?;
    if !wait_for_active_window(&win_id, Duration::from_millis(800)) {
        return Err("Could not focus Antigravity window — prompt copied to clipboard".to_string());
    }
    thread::sleep(Duration::from_millis(80));

    let mut status =
        try_paste_into_active_chat(focus_spec, "ctrl+v", Duration::from_millis(450), probe)?;
    if status == PasteProbeStatus::NotRead {
        if !is_window_active(&win_id) {
            return Err("Antigravity lost focus before paste — prompt copied to clipboard".to_string());
        }
        status =
            try_paste_into_active_chat(focus_spec, "ctrl+v", Duration::from_millis(400), probe)?;
    }
    if status == PasteProbeStatus::NotRead {
        if !is_window_active(&win_id) {
            return Err("Antigravity lost focus before paste — prompt copied to clipboard".to_string());
        }
        status =
            try_paste_into_active_chat(None, "shift+Insert", Duration::from_millis(350), probe)?;
    }

    match status {
        PasteProbeStatus::Confirmed => thread::sleep(Duration::from_millis(140)),
        PasteProbeStatus::ExternalClipboardManager => thread::sleep(Duration::from_millis(200)),
        PasteProbeStatus::NotRead => {
            return Err(
                "Could not paste into Antigravity chat — prompt copied to clipboard".to_string(),
            );
        }
    }

    if !is_window_active(&win_id) {
        return Err("Antigravity lost focus before submit — prompt copied to clipboard".to_string());
    }

    send_key_shortcut(submit_spec)
}

/// Focus the Antigravity window and send its keyboard shortcut (e.g. `ctrl+m` for voice dictation).
pub fn focus_antigravity_and_send_shortcut(
    preferred_workspace: Option<&str>,
    shortcut: &str,
) -> Result<(), String> {
    parse_shortcut(shortcut)?;
    wait_for_keys_released_x11(Duration::from_millis(200));
    let win_id = focus_antigravity_window_id(preferred_workspace)
        .ok_or_else(|| "Antigravity window not found".to_string())?;
    if !wait_for_active_window(&win_id, Duration::from_millis(600)) {
        return Err("Could not focus Antigravity window".to_string());
    }
    send_key_shortcut(shortcut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_bounds_across_primary_and_offset_monitors() {
        let primary = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(horizontal_wander_bounds(primary, 304, 16), (16, 1600));
        assert_eq!(
            clamp_window_to_workarea(-50, 2000, 304, 330, primary, 16),
            (16, 734)
        );

        let right_monitor = ScreenRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert_eq!(
            horizontal_wander_bounds(right_monitor, 304, 24),
            (1944, 4152)
        );
        assert_eq!(
            clamp_window_to_workarea(4500, -10, 304, 330, right_monitor, 24),
            (4152, 24)
        );

        let left_monitor = ScreenRect {
            x: -1920,
            y: 120,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            horizontal_wander_bounds(left_monitor, 304, 16),
            (-1904, -320)
        );
        assert_eq!(
            clamp_window_to_workarea(-2500, 0, 304, 330, left_monitor, 16),
            (-1904, 136)
        );
    }

    #[test]
    fn parses_wmctrl_output_for_antigravity_window_id() {
        let sample = "\
0x02a00003  0 nemo.Nemo              host Home
0x04e00010  0 antigravity.Antigravity host agy-pets - Antigravity
0x05200007  0 firefox.Navigator      host Mozilla Firefox
";
        assert_eq!(
            parse_antigravity_window_id(sample).as_deref(),
            Some("0x04e00010")
        );

        let title_only = "\
0x01c00004  0 code.Code              host Antigravity Workspace
";
        assert_eq!(
            parse_antigravity_window_id(title_only).as_deref(),
            Some("0x01c00004")
        );

        let none_present = "0x05200007  0 firefox.Navigator host Mozilla Firefox\n";
        assert_eq!(parse_antigravity_window_id(none_present), None);

        // Prefers matching workspace title and ignores agy-pets companion windows.
        let multi = "\
0x03a00001  0 agy-pets.Agy-pets        host agy-pets — 洛琪希
0x04e00010  0 antigravity.Antigravity  host other-repo - Antigravity
0x04e00022  0 antigravity.Antigravity  host agy-pets - Antigravity
";
        assert_eq!(
            parse_antigravity_window_id_for(multi, Some("agy-pets")).as_deref(),
            Some("0x04e00022")
        );
        assert_eq!(
            parse_antigravity_window_id_for(multi, Some("missing-repo")).as_deref(),
            Some("0x04e00010")
        );
    }

    #[test]
    fn parses_antigravity_conversation_title_and_filters_generic_or_ide_titles() {
        let live_sample = "\
0x03000003  0 nemo-desktop.Nemo-desktop  epic-alien-pc Desktop
0x05400004  0 antigravity.antigravity    epic-alien-pc Fixing Codex Task Title D...
0x06a00003  0 agy-pets.Agy-pets          epic-alien-pc agy-pets — Gemini-tan
";
        assert_eq!(
            parse_antigravity_window_title_from(live_sample, Some(0x0540_0004), Some("agy-pets"))
                .as_deref(),
            Some("Fixing Codex Task Title D…")
        );

        let full_title = "\
0x05400010  0 antigravity.antigravity    epic-alien-pc UI And UX Polish
";
        assert_eq!(
            parse_antigravity_window_title_from(full_title, None, Some("agy-pets")).as_deref(),
            Some("UI And UX Polish")
        );

        // Multi-window: active Antigravity window takes precedence.
        let multi = "\
0x05400001  0 antigravity.antigravity    host First Conversation
0x05400002  0 antigravity.antigravity    host Second Conversation
";
        assert_eq!(
            parse_antigravity_window_title_from(multi, Some(0x0540_0002), None).as_deref(),
            Some("Second Conversation")
        );

        // Rejects generic app/nav titles, IDE-style titles, workspace-only title, and companion windows.
        let filtered = "\
0x06a00003  0 agy-pets.Agy-pets          host agy-pets — Gemini-tan
0x05400001  0 antigravity.antigravity    host Antigravity
0x05400002  0 antigravity.antigravity    host New Conversation
0x05400003  0 antigravity.antigravity    host agy-pets - Antigravity
0x05400004  0 antigravity.antigravity    host window.rs — agy-pets — Antigravity
0x05400005  0 antigravity.antigravity    host agy-pets
";
        assert_eq!(
            parse_antigravity_window_title_from(filtered, Some(0x0540_0001), Some("agy-pets")),
            None
        );

        // Falls through from generic active window to another Antigravity window with a real title.
        let fallback_second = "\
0x05400001  0 antigravity.antigravity    host New Conversation
0x05400002  0 antigravity.antigravity    host Real Task Title
";
        assert_eq!(
            parse_antigravity_window_title_from(fallback_second, Some(0x0540_0001), None)
                .as_deref(),
            Some("Real Task Title")
        );
    }

    #[test]
    fn parses_shortcuts_and_net_active_window_hex() {
        assert_eq!(
            parse_shortcut("ctrl+m").unwrap(),
            KeyShortcut {
                modifiers: vec!["Control_L"],
                key: "m".to_string(),
            }
        );
        assert_eq!(
            parse_shortcut("Ctrl + Shift + F5").unwrap(),
            KeyShortcut {
                modifiers: vec!["Control_L", "Shift_L"],
                key: "F5".to_string(),
            }
        );
        assert_eq!(
            parse_shortcut("shift+Insert").unwrap(),
            KeyShortcut {
                modifiers: vec!["Shift_L"],
                key: "Insert".to_string(),
            }
        );
        assert_eq!(
            parse_shortcut("ctrl+a").unwrap(),
            KeyShortcut {
                modifiers: vec!["Control_L"],
                key: "a".to_string(),
            }
        );
        assert_eq!(
            parse_shortcut("ctrl+v").unwrap(),
            KeyShortcut {
                modifiers: vec!["Control_L"],
                key: "v".to_string(),
            }
        );
        assert!(parse_shortcut("").is_err());
        assert!(parse_shortcut("ctrl").is_err());
        assert!(parse_shortcut("ctrl+m+k").is_err());

        assert_eq!(
            parse_net_active_window_id("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x4e00022"),
            Some(0x04e0_0022)
        );
        assert_eq!(parse_x11_window_hex("0x04e00022"), Some(0x04e0_0022));
        assert_eq!(
            parse_net_active_window_id("_NET_ACTIVE_WINDOW(WINDOW): not found"),
            None
        );

        // Rejects invalid shortcuts up front before attempting any X11/wmctrl calls.
        assert!(focus_antigravity_and_submit_clipboard(None, Some("ctrl"), "Return").is_err());
        assert!(focus_antigravity_and_submit_clipboard(None, Some("ctrl+l"), "").is_err());
    }

    #[test]
    fn selects_antigravity_window_from_xcb_list_and_evaluates_paste_probe() {
        let windows = vec![
            XcbWindowInfo {
                id: 0x06a0_0003,
                wm_class: "agy-pets.Agy-pets".to_string(),
                title: "agy-pets — Gemini-tan".to_string(),
            },
            XcbWindowInfo {
                id: 0x05e0_0007,
                wm_class: "cinnamon-settings nightlight.cinnamon-settings nightlight".to_string(),
                title: "Night Light".to_string(),
            },
            XcbWindowInfo {
                id: 0x0480_00f2,
                wm_class: "brave-browser.Brave-browser".to_string(),
                title: "Antigravity Docs - Brave".to_string(),
            },
            XcbWindowInfo {
                id: 0x0540_0020,
                wm_class: "antigravity.antigravity".to_string(),
                title: "other-repo - Antigravity".to_string(),
            },
            XcbWindowInfo {
                id: 0x0540_0004,
                wm_class: "antigravity.antigravity".to_string(),
                title: "agy-pets - Antigravity".to_string(),
            },
        ];

        // Prefers WM_CLASS match over title-only match, and top-most stacking order when no workspace matches.
        assert_eq!(
            select_antigravity_window_id(&windows, None),
            Some(0x0540_0020)
        );
        assert_eq!(
            select_antigravity_window_id(&windows, Some("agy-pets")),
            Some(0x0540_0004)
        );
        assert_eq!(
            select_antigravity_window_id(&windows, Some("missing-repo")),
            Some(0x0540_0020)
        );

        // Title-only fallback still ignores companion windows.
        let title_only = vec![
            XcbWindowInfo {
                id: 0x06a0_0009,
                wm_class: "other.Other".to_string(),
                title: "agy-pets quick prompt".to_string(),
            },
            XcbWindowInfo {
                id: 0x01c0_0004,
                wm_class: "code.Code".to_string(),
                title: "Antigravity Workspace".to_string(),
            },
        ];
        assert_eq!(
            select_antigravity_window_id(&title_only, None),
            Some(0x01c0_0004)
        );

        // Paste probe status evaluation.
        assert_eq!(
            evaluate_paste_probe(0, 1, Some(100), Some(100)),
            PasteProbeStatus::Confirmed
        );
        assert_eq!(
            evaluate_paste_probe(1, 2, Some(100), Some(100)),
            PasteProbeStatus::Confirmed
        );
        assert_eq!(
            evaluate_paste_probe(1, 1, Some(100), Some(200)),
            PasteProbeStatus::ExternalClipboardManager
        );
        assert_eq!(
            evaluate_paste_probe(1, 1, Some(100), None),
            PasteProbeStatus::ExternalClipboardManager
        );
        assert_eq!(
            evaluate_paste_probe(0, 0, Some(100), Some(200)),
            PasteProbeStatus::NotRead
        );
        assert_eq!(
            evaluate_paste_probe(1, 1, Some(100), Some(100)),
            PasteProbeStatus::NotRead
        );
    }

    #[test]
    fn snaps_window_to_edges_within_threshold_and_preserves_interior() {
        let primary = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Bounds with margin=8 and 304x340 window: min_x=8, max_x=1608, min_y=8, max_y=732.
        assert_eq!(
            snap_window_to_workarea_edges(20, 22, 304, 340, primary, 16, 8),
            (8, 8)
        );
        assert_eq!(
            snap_window_to_workarea_edges(1595, 720, 304, 340, primary, 16, 8),
            (1608, 732)
        );
        // Interior position stays unchanged.
        assert_eq!(
            snap_window_to_workarea_edges(800, 400, 304, 340, primary, 16, 8),
            (800, 400)
        );

        // Multi-monitor negative/offset coordinates.
        let left_monitor = ScreenRect {
            x: -1920,
            y: 120,
            width: 1920,
            height: 1080,
        };
        // min_x = -1912, max_x = -312, min_y = 128, max_y = 852
        assert_eq!(
            snap_window_to_workarea_edges(-1900, 845, 304, 340, left_monitor, 16, 8),
            (-1912, 852)
        );
    }

    #[test]
    fn anchors_resized_window_by_bottom_center() {
        let area = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Growing from 304x340 at (1500, 700) to 350x390 shifts left by 23 and up by 50.
        assert_eq!(
            anchor_resized_window(
                ScreenRect {
                    x: 1500,
                    y: 700,
                    width: 304,
                    height: 340
                },
                350,
                390,
                Some(area),
                8
            ),
            (1477, 650)
        );
        // Bottom-right corner stays clamped inside workarea.
        assert_eq!(
            anchor_resized_window(
                ScreenRect {
                    x: 1608,
                    y: 732,
                    width: 304,
                    height: 340
                },
                380,
                420,
                Some(area),
                8
            ),
            (1532, 652)
        );
    }
}
