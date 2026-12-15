use std::process::Command;

use gtk::gdk;
use gtk::prelude::*;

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

/// Focus the Antigravity desktop window via `wmctrl`, returning `true` if activated.
pub fn focus_antigravity_window() -> bool {
    let output = match Command::new("wmctrl").arg("-lx").output() {
        Ok(out) if out.status.success() => out,
        _ => return false,
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(win_id) = parse_antigravity_window_id(&stdout) else {
        return false;
    };

    matches!(
        Command::new("wmctrl").args(["-ia", &win_id]).status(),
        Ok(status) if status.success()
    )
}

/// Extract the X11 window ID of an Antigravity window from `wmctrl -lx` output.
pub(crate) fn parse_antigravity_window_id(wmctrl_output: &str) -> Option<String> {
    let mut fallback_id: Option<String> = None;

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
        if class_lower.contains("antigravity") {
            return Some(win_id.to_string());
        }

        if fallback_id.is_none() && title.to_ascii_lowercase().contains("antigravity") {
            fallback_id = Some(win_id.to_string());
        }
    }

    fallback_id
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
    }
}
