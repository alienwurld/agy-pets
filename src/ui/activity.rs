use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;

use crate::state::{ActivityEntry, ActivityKind, SessionSummary};
use crate::ui::menu::{self, PopoverPlacement};

/// Snapshot of tracked sessions and recent activity shown in the `╻┃╻` popover.
#[derive(Debug, Clone)]
pub struct ActivitySnapshot {
    pub sessions: Vec<SessionSummary>,
    pub entries: Vec<ActivityEntry>,
    pub now: Instant,
}

/// User actions emitted from the `╻┃╻` Activity popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityAction {
    FocusSession(String),
    FocusAntigravity,
    OpenQuickPrompt,
    ClearHistory,
}

/// Format an elapsed duration as a compact relative timestamp (`now`, `12s`, `3m`, `2h`, `1d`).
pub fn format_relative_age(age: Duration) -> String {
    let secs = age.as_secs();
    if secs < 5 {
        "now".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

/// Floating borderless `╻┃╻` Activity / Live Status popover.
#[derive(Clone)]
pub struct ActivityPopover {
    window: gtk::Window,
}

impl ActivityPopover {
    pub fn open<F, C>(
        parent: &gtk::Window,
        snapshot: &ActivitySnapshot,
        anchor_rect_root: (i32, i32, i32, i32),
        on_action: F,
        on_close: C,
    ) -> Self
    where
        F: Fn(ActivityAction) + 'static,
        C: Fn() + 'static,
    {
        let window = menu::create_popover_window(parent, "agy-pets activity", on_close);
        let popover = Self { window };
        popover.refresh(snapshot, anchor_rect_root, on_action);
        popover.window.present();
        popover
    }

    pub fn refresh<F>(
        &self,
        snapshot: &ActivitySnapshot,
        anchor_rect_root: (i32, i32, i32, i32),
        on_action: F,
    ) where
        F: Fn(ActivityAction) + 'static,
    {
        if let Some(existing) = self.window.child() {
            self.window.remove(&existing);
        }

        populate_activity_contents(&self.window, snapshot, on_action);
        self.window.show_all();
        self.reposition(anchor_rect_root);
    }

    pub fn reposition(&self, anchor_rect_root: (i32, i32, i32, i32)) {
        menu::reposition_popover_window(
            &self.window,
            anchor_rect_root,
            320,
            140,
            PopoverPlacement::PreferAbove,
        );
    }

    pub fn close(&self) {
        self.window.hide();
        let win = self.window.clone();
        glib::idle_add_local_once(move || win.close());
    }
}

fn populate_activity_contents<F>(
    window: &gtk::Window,
    snapshot: &ActivitySnapshot,
    on_action: F,
) where
    F: Fn(ActivityAction) + 'static,
{
    let callback: Rc<dyn Fn(ActivityAction)> = Rc::new(on_action);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.style_context().add_class("agy-popover-card");
    card.set_size_request(320, -1);

    // Header row: Activity title + active/recent count + optional Clear button
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
    title_box.set_hexpand(true);

    let title_lbl = gtk::Label::new(Some("Activity"));
    title_lbl.set_xalign(0.0);
    title_lbl.style_context().add_class("agy-popover-title");

    let active_count = snapshot.sessions.iter().filter(|s| s.active).count();
    let entry_count = snapshot.entries.len();
    let sub_text = match (active_count, entry_count) {
        (0, 0) if snapshot.sessions.is_empty() => "No active sessions".to_string(),
        (0, 0) => "Idle".to_string(),
        (0, n) => format!("Idle · {n} recent"),
        (a, 0) => format!("{a} active"),
        (a, n) => format!("{a} active · {n} recent"),
    };
    let sub_lbl = gtk::Label::new(Some(&sub_text));
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub_lbl.style_context().add_class("agy-popover-sub");

    title_box.pack_start(&title_lbl, false, false, 0);
    title_box.pack_start(&sub_lbl, false, false, 0);
    header.pack_start(&title_box, true, true, 0);

    if !snapshot.entries.is_empty() {
        let clear_btn = gtk::Button::with_label("Clear");
        clear_btn.set_relief(gtk::ReliefStyle::None);
        clear_btn.set_tooltip_text(Some("Clear recent activity feed"));
        clear_btn.style_context().add_class("agy-icon-btn");
        {
            let cb = Rc::clone(&callback);
            clear_btn.connect_clicked(move |_| cb(ActivityAction::ClearHistory));
        }
        header.pack_end(&clear_btn, false, false, 0);
    }

    card.pack_start(&header, false, false, 0);

    // Optional tracked sessions list
    if !snapshot.sessions.is_empty() {
        let sessions_heading = gtk::Label::new(Some("SESSIONS"));
        sessions_heading.set_xalign(0.0);
        sessions_heading.style_context().add_class("agy-popover-section");
        card.pack_start(&sessions_heading, false, false, 0);

        let sessions_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        for session in snapshot.sessions.iter().take(5) {
            let row_btn = gtk::Button::new();
            row_btn.set_relief(gtk::ReliefStyle::None);
            row_btn.style_context().add_class("agy-pet-row");
            if session.focused {
                row_btn.style_context().add_class("agy-pet-row-active");
            }

            let row_inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let dot = gtk::Label::new(Some(if session.active { "●" } else { "○" }));
            dot.set_valign(gtk::Align::Start);
            dot.style_context().add_class(if session.active {
                "agy-dot-active"
            } else {
                "agy-dot-idle"
            });

            let text_col = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text_col.set_hexpand(true);

            let primary = session
                .task_title
                .as_deref()
                .or(session.project_name.as_deref())
                .unwrap_or("Session");
            let title = gtk::Label::new(Some(primary));
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);

            let sub = match session.project_name.as_deref() {
                Some(proj) if session.task_title.is_some() => {
                    format!("{proj} · {}", session.subtitle)
                }
                _ => session.subtitle.clone(),
            };
            let sub_lbl = gtk::Label::new(Some(&sub));
            sub_lbl.set_xalign(0.0);
            sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            sub_lbl.style_context().add_class("agy-pet-meta");

            text_col.pack_start(&title, false, false, 0);
            text_col.pack_start(&sub_lbl, false, false, 0);

            row_inner.pack_start(&dot, false, false, 0);
            row_inner.pack_start(&text_col, true, true, 0);
            row_btn.add(&row_inner);

            let cb = Rc::clone(&callback);
            let conv_id = session.conversation_id.clone();
            row_btn.connect_clicked(move |_| cb(ActivityAction::FocusSession(conv_id.clone())));
            sessions_box.pack_start(&row_btn, false, false, 0);
        }

        if snapshot.sessions.len() > 3 {
            let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
            sc.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            sc.set_propagate_natural_height(true);
            sc.set_max_content_height(132);
            sc.style_context().add_class("agy-popover-scroll");
            sc.add(&sessions_box);
            card.pack_start(&sc, false, false, 0);
        } else {
            card.pack_start(&sessions_box, false, false, 0);
        }

        menu::add_popover_separator(&card);
    }

    // Recent activity feed section
    let feed_heading = gtk::Label::new(Some("RECENT ACTIVITY"));
    feed_heading.set_xalign(0.0);
    feed_heading.style_context().add_class("agy-popover-section");
    card.pack_start(&feed_heading, false, false, 0);

    if snapshot.entries.is_empty() {
        let empty = gtk::Label::new(Some(
            "No recent Antigravity activity yet.\nStart a conversation or click Quick Prompt.",
        ));
        empty.set_xalign(0.0);
        empty.set_line_wrap(true);
        empty.style_context().add_class("agy-empty-state");
        card.pack_start(&empty, false, false, 0);
    } else {
        let scrolled = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_max_content_height(200);
        scrolled.style_context().add_class("agy-popover-scroll");

        let feed_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for entry in &snapshot.entries {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.style_context().add_class("agy-activity-row");

            let (glyph, dot_class) = kind_glyph_and_class(entry.kind);
            let icon = gtk::Label::new(Some(glyph));
            icon.set_width_chars(2);
            icon.style_context().add_class(dot_class);

            let summary = gtk::Label::new(Some(&entry.summary));
            summary.set_xalign(0.0);
            summary.set_hexpand(true);
            summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
            summary.style_context().add_class("agy-activity-summary");

            let age = format_relative_age(snapshot.now.saturating_duration_since(entry.timestamp));
            let age_lbl = gtk::Label::new(Some(&age));
            age_lbl.set_xalign(1.0);
            age_lbl.style_context().add_class("agy-activity-time");

            row.pack_start(&icon, false, false, 0);
            row.pack_start(&summary, true, true, 0);
            row.pack_end(&age_lbl, false, false, 0);
            feed_list.pack_start(&row, false, false, 0);
        }

        scrolled.add(&feed_list);
        card.pack_start(&scrolled, false, false, 0);
    }

    menu::add_popover_separator(&card);

    // Footer actions
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    footer.set_homogeneous(true);

    let prompt_btn = gtk::Button::with_label("Quick Prompt");
    prompt_btn.set_relief(gtk::ReliefStyle::None);
    prompt_btn.style_context().add_class("agy-action-btn");
    {
        let cb = Rc::clone(&callback);
        prompt_btn.connect_clicked(move |_| cb(ActivityAction::OpenQuickPrompt));
    }

    let focus_btn = gtk::Button::with_label("Focus Antigravity");
    focus_btn.set_relief(gtk::ReliefStyle::None);
    focus_btn.style_context().add_class("agy-action-btn");
    {
        let cb = Rc::clone(&callback);
        focus_btn.connect_clicked(move |_| cb(ActivityAction::FocusAntigravity));
    }

    footer.pack_start(&prompt_btn, true, true, 0);
    footer.pack_start(&focus_btn, true, true, 0);
    card.pack_start(&footer, false, false, 0);

    window.add(&card);
}

fn kind_glyph_and_class(kind: ActivityKind) -> (&'static str, &'static str) {
    match kind {
        ActivityKind::Tool => ("▸", "agy-dot-prompt"),
        ActivityKind::Thinking | ActivityKind::SessionStart => ("●", "agy-dot-active"),
        ActivityKind::Completed => ("✓", "agy-dot-active"),
        ActivityKind::Error => ("✕", "agy-dot-error"),
        ActivityKind::Stopped => ("⏸", "agy-dot-idle"),
        ActivityKind::Prompt => ("✎", "agy-dot-prompt"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_relative_ages_across_scales() {
        assert_eq!(format_relative_age(Duration::from_secs(0)), "now");
        assert_eq!(format_relative_age(Duration::from_secs(4)), "now");
        assert_eq!(format_relative_age(Duration::from_secs(5)), "5s");
        assert_eq!(format_relative_age(Duration::from_secs(59)), "59s");
        assert_eq!(format_relative_age(Duration::from_secs(60)), "1m");
        assert_eq!(format_relative_age(Duration::from_secs(3599)), "59m");
        assert_eq!(format_relative_age(Duration::from_secs(3600)), "1h");
        assert_eq!(format_relative_age(Duration::from_secs(86399)), "23h");
        assert_eq!(format_relative_age(Duration::from_secs(86400)), "1d");
        assert_eq!(format_relative_age(Duration::from_secs(260_000)), "3d");
    }
}
