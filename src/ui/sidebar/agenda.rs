//! The Agenda section under the accounts (DESIGN.md, "Agenda"; mockups 53
//! and 54): the heading that opens the calendar application, the coming
//! events grouped by day, and the popover a click on one opens.
//!
//! The events are the app's to read (`crate::calendar`); the section only
//! shows them. Its list is refilled in place, never through a sidebar
//! rebuild: it changes every minute an event starts or ends, and a rebuild
//! would close what the user has open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::types::chevron_icon;
use super::*;
use crate::calendar::Occurrence;
use crate::ui::companion_apps::{self, Companion};

/// The most events listed: a glance at what is next, not a calendar.
const LIMIT: usize = 6;

/// The section's widgets, kept to refill the list in place.
pub(super) struct AgendaWidgets {
    heading: gtk::ListBoxRow,
    chevron: gtk::Button,
    revealer: gtk::Revealer,
    list: gtk::ListBox,
    /// Each list row's event, `None` for a day's heading.
    rows: Rc<RefCell<Vec<Option<Occurrence>>>>,
    /// Whether there is something to list: keeps the heading when no
    /// calendar application was found.
    has_events: Rc<Cell<bool>>,
}

/// What the list last showed — every event as drawn, and whether it was
/// under way — so that a read of the calendars that brings the same events,
/// in whatever order, leaves the list alone rather than rebuilding it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Drawn {
    day: (i32, i32),
    rows: Vec<(Occurrence, bool)>,
}

impl Sidebar {
    /// The Agenda heading and its list, in the expanded sidebar.
    pub(super) fn build_agenda(&mut self, container: &gtk::Box, sender: &ComponentSender<Self>) {
        let head = gtk::ListBox::new();
        head.set_selection_mode(gtk::SelectionMode::None);
        head.add_css_class("navigation-sidebar");
        head.add_css_class("companion-apps");

        let heading = gtk::ListBoxRow::new();
        let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        hbox.add_css_class("folder-row");
        let img = gtk::Image::from_icon_name(Companion::Calendar.icon_name());
        img.add_css_class("folder-icon");
        pin_icon_size(&img);
        hbox.append(&img);
        let label = gtk::Label::new(Some(&Companion::Calendar.label()));
        label.set_hexpand(true);
        label.set_halign(gtk::Align::Start);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.add_css_class("account-name");
        hbox.append(&label);

        // Opens the application: the heading itself folds the list.
        let open = gtk::Button::from_icon_name("adw-external-link-symbolic");
        open.add_css_class("flat");
        open.add_css_class("sidebar-heading-button");
        open.set_valign(gtk::Align::Center);
        let tip = Companion::Calendar.tooltip();
        open.set_tooltip_text(Some(&tip));
        open.update_property(&[gtk::accessible::Property::Label(&tip)]);
        open.connect_clicked(|_| companion_apps::open(Companion::Calendar));
        companion_apps::watch(&open, Some(Companion::Calendar));
        hbox.append(&open);

        let chevron = gtk::Button::from_icon_name(chevron_icon(self.agenda_expanded));
        chevron.add_css_class("flat");
        chevron.add_css_class("chevron-btn");
        chevron.set_valign(gtk::Align::Center);
        let fold_tip = i18n("Show or hide the coming events");
        chevron.set_tooltip_text(Some(&fold_tip));
        chevron.update_property(&[gtk::accessible::Property::Label(&fold_tip)]);
        let s = sender.input_sender().clone();
        chevron.connect_clicked(move |_| {
            let _ = s.send(SidebarInput::ToggleAgendaExpand);
        });
        hbox.append(&chevron);
        heading.set_child(Some(&hbox));
        head.append(&heading);
        let s = sender.input_sender().clone();
        head.connect_row_activated(move |_, _| {
            let _ = s.send(SidebarInput::ToggleAgendaExpand);
        });

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        list.add_css_class("agenda-list");
        let rows: Rc<RefCell<Vec<Option<Occurrence>>>> = Rc::new(RefCell::new(Vec::new()));
        let shown = rows.clone();
        let s = sender.clone();
        list.connect_row_activated(move |_, row| {
            let event = usize::try_from(row.index())
                .ok()
                .and_then(|i| shown.borrow().get(i).cloned().flatten());
            if let Some(event) = event {
                event_popover(row, &event, &s);
            }
        });
        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_child(Some(&list));

        let has_events = Rc::new(Cell::new(false));
        companion_apps::watch_or(
            &heading,
            Some(Companion::Calendar),
            Some(has_events.clone()),
        );
        container.append(&head);
        container.append(&revealer);
        self.agenda_widgets = Some(AgendaWidgets {
            heading,
            chevron,
            revealer,
            list,
            rows,
            has_events,
        });
        self.agenda_drawn = None;
        self.fill_agenda(false);
    }

    /// Bring the list up to date with the events and the time: a day
    /// heading for each day, and each event under way marked as such.
    ///
    /// Only the person's own fold `animate`s: the sidebar is rebuilt several
    /// times as the accounts load, and the events arrive after it shows, so
    /// a section that slid open each time made the sidebar jump at start.
    pub(super) fn fill_agenda(&mut self, animate: bool) {
        let Some(w) = self.agenda_widgets.as_ref() else {
            return;
        };
        let now = crate::datefmt::now();
        let events = crate::calendar::upcoming(self.agenda.clone(), now, LIMIT);
        let drawn = Drawn {
            day: crate::datefmt::day_key(now),
            rows: events.iter().map(|e| (e.clone(), e.ongoing(now))).collect(),
        };
        let any = !events.is_empty();
        w.has_events.set(any);
        w.heading
            .set_visible(any || companion_apps::found(Companion::Calendar));
        w.chevron.set_visible(any);
        w.chevron.set_icon_name(chevron_icon(self.agenda_expanded));
        // The screen reader hears whether the list is open, not only that
        // the button folds it.
        w.chevron
            .update_state(&[gtk::accessible::State::Expanded(Some(self.agenda_expanded))]);
        set_revealed(&w.revealer, any && self.agenda_expanded, animate);
        if self.agenda_drawn.as_ref() == Some(&drawn) {
            return;
        }
        // An event's details are open: the row they hang from stays until
        // they close, and the next tick redraws.
        if popover_open(&w.list) {
            return;
        }
        // The new rows go in before the old ones leave, and the sidebar's
        // scroll position is put back: emptied first, the list shrank for
        // a moment and the sidebar jumped to keep within it.
        let scroll = scrolled_parent(&w.list).map(|s| (s.vadjustment(), s.vadjustment().value()));
        let old: Vec<gtk::ListBoxRow> = (0..).map_while(|i| w.list.row_at_index(i)).collect();
        let mut rows = Vec::new();
        let mut last_day = None;
        for event in events {
            let day = crate::datefmt::day_key(event.start.max(now));
            if last_day != Some(day) {
                last_day = Some(day);
                w.list.append(&day_heading(event.start.max(now), now));
                rows.push(None);
            }
            w.list.append(&event_row(&event, now));
            rows.push(Some(event));
        }
        for row in old {
            w.list.remove(&row);
        }
        if let Some((adjustment, value)) = scroll {
            adjustment.set_value(value);
        }
        *w.rows.borrow_mut() = rows;
        self.agenda_drawn = Some(drawn);
    }

    pub(super) fn on_set_agenda(&mut self, events: Vec<Occurrence>) {
        // Whether anything visible changed is `fill_agenda`'s to decide:
        // calendars are read in no set order.
        self.agenda = events;
        self.fill_agenda(false);
    }

    pub(super) fn on_toggle_agenda(&mut self, sender: &ComponentSender<Self>) {
        self.agenda_expanded = !self.agenda_expanded;
        self.fill_agenda(true);
        let _ = sender.output(SidebarOutput::AgendaOpen(self.agenda_expanded));
    }

    pub(super) fn on_set_agenda_open(&mut self, open: bool) {
        if self.agenda_expanded != open {
            self.agenda_expanded = open;
            self.fill_agenda(false);
        }
    }
}

/// Open or fold the list, sliding only when `animate`.
fn set_revealed(revealer: &gtk::Revealer, reveal: bool, animate: bool) {
    if revealer.reveals_child() == reveal {
        return;
    }
    if !animate {
        revealer.set_transition_type(gtk::RevealerTransitionType::None);
    }
    revealer.set_reveal_child(reveal);
    revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
}

/// Whether one of the list's events has its details open.
fn popover_open(list: &gtk::ListBox) -> bool {
    (0..).map_while(|i| list.row_at_index(i)).any(|row| {
        let mut child = row.first_child();
        while let Some(c) = child {
            if c.downcast_ref::<gtk::Popover>()
                .is_some_and(|p| p.is_visible())
            {
                return true;
            }
            child = c.next_sibling();
        }
        false
    })
}

/// The scrolled window the sidebar scrolls in, if the list is in one.
fn scrolled_parent(list: &gtk::ListBox) -> Option<gtk::ScrolledWindow> {
    list.ancestor(gtk::ScrolledWindow::static_type())
        .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
}

/// "Today", "Tomorrow", or the weekday and date ("Sat 31 Oct").
fn day_heading(ts: i64, now: i64) -> gtk::ListBoxRow {
    let text = day_name(ts, now);
    let label = gtk::Label::new(Some(&text));
    label.set_xalign(0.0);
    label.add_css_class("agenda-day");
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);
    row.set_can_focus(false);
    row.set_child(Some(&label));
    row
}

pub(super) fn day_name(ts: i64, now: i64) -> String {
    let day = crate::datefmt::day_key(ts);
    if day == crate::datefmt::day_key(now) {
        return i18n("Today");
    }
    if day == crate::datefmt::day_key(next_day(now)) {
        return i18n("Tomorrow");
    }
    let text = gtk::glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format("%a %e %b").ok())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    capitalized(&text)
}

/// The same clock time a calendar day after `ts`: 23 or 25 hours on the
/// days the clocks change, where adding 24 hours named the wrong
/// "Tomorrow" for an hour.
fn next_day(ts: i64) -> i64 {
    gtk::glib::DateTime::from_unix_local(ts)
        .and_then(|d| d.add_days(1))
        .map_or(ts + 86_400, |d| d.to_unix())
}

/// "sam. 31 oct." as a heading: "Sam. 31 oct.".
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The second line of an event's row: "14:00 – 15:30", "All day", or for
/// one under way "until 10:00" (beside the Now badge).
pub(super) fn when_text(event: &Occurrence, now: i64) -> String {
    if event.all_day {
        return i18n("All day");
    }
    if event.ongoing(now) {
        return i18n_f(
            "until {time}",
            &[("time", &crate::datefmt::time(event.end))],
        );
    }
    if event.end <= event.start {
        return crate::datefmt::time(event.start);
    }
    i18n_f(
        "{start} – {end}",
        &[
            ("start", &crate::datefmt::time(event.start)),
            ("end", &crate::datefmt::time(event.end)),
        ],
    )
}

/// When an event runs, in the popover: "Today, 14:00 – 15:30", "Tomorrow,
/// all day", or both dates for one that spans days.
fn when_long(event: &Occurrence) -> String {
    let now = crate::datefmt::now();
    let last = if event.all_day {
        event.end - 86_400
    } else {
        event.end
    };
    if crate::datefmt::day_key(last.max(event.start)) != crate::datefmt::day_key(event.start) {
        return capitalized(&crate::datefmt::event_span(
            event.start,
            event.end,
            event.all_day,
        ));
    }
    let time = if event.all_day {
        i18n("all day")
    } else {
        when_text(event, event.start - 1)
    };
    i18n_f(
        "{day}, {time}",
        &[("day", &day_name(event.start, now)), ("time", &time)],
    )
}

/// An event's row: its calendar's colour, its title, and when.
fn event_row(event: &Occurrence, now: i64) -> gtk::ListBoxRow {
    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    hbox.add_css_class("agenda-event");
    hbox.append(&colour_bar(&event.color, 32));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::new(Some(&event.summary));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&title);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let ongoing = event.ongoing(now);
    if ongoing {
        let badge = gtk::Label::new(Some(&i18n("Now")));
        badge.add_css_class("agenda-now");
        line.append(&badge);
    }
    let when = gtk::Label::new(Some(&when_text(event, now)));
    when.set_xalign(0.0);
    when.set_ellipsize(gtk::pango::EllipsizeMode::End);
    when.add_css_class("agenda-when");
    line.append(&when);
    text.append(&line);
    hbox.append(&text);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&hbox));
    let spoken = if ongoing {
        i18n_f(
            "{title}, now, {when}",
            &[("title", &event.summary), ("when", &when_text(event, now))],
        )
    } else {
        i18n_f(
            "{title}, {when}",
            &[("title", &event.summary), ("when", &when_text(event, now))],
        )
    };
    row.update_property(&[gtk::accessible::Property::Label(&spoken)]);
    row.set_tooltip_text(Some(&event.summary));
    row
}

/// The calendar's colour as a thin rounded bar; the accent colour when the
/// calendar names none.
fn colour_bar(color: &str, height: i32) -> gtk::DrawingArea {
    let bar = gtk::DrawingArea::new();
    bar.set_content_width(4);
    bar.set_content_height(height);
    bar.set_valign(gtk::Align::Center);
    let rgba = gtk::gdk::RGBA::parse(color).ok();
    bar.set_draw_func(move |area, cr, w, h| {
        let c = rgba.unwrap_or_else(|| {
            #[allow(deprecated)]
            area.style_context()
                .lookup_color("accent_bg_color")
                .unwrap_or(gtk::gdk::RGBA::new(0.21, 0.52, 0.89, 1.0))
        });
        let (w, h) = (f64::from(w), f64::from(h));
        let r = (w / 2.0).min(2.0);
        cr.new_sub_path();
        cr.arc(w - r, r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(w - r, h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(
            r,
            h - r,
            r,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        );
        cr.arc(
            r,
            r,
            r,
            std::f64::consts::PI,
            3.0 * std::f64::consts::FRAC_PI_2,
        );
        cr.close_path();
        cr.set_source_rgba(
            f64::from(c.red()),
            f64::from(c.green()),
            f64::from(c.blue()),
            f64::from(c.alpha()),
        );
        let _ = cr.fill();
    });
    bar
}

/// The popover a click on an event opens (mockup 54): when, where, which
/// calendar, who, the note, and the two ways on: writing to the people
/// invited, and the calendar application.
fn event_popover(row: &gtk::ListBoxRow, event: &Occurrence, sender: &ComponentSender<Sidebar>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.add_css_class("agenda-popover");

    let title_line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    title_line.append(&colour_bar(&event.color, 20));
    let title = gtk::Label::new(Some(&event.summary));
    title.add_css_class("title-4");
    title.set_xalign(0.0);
    title.set_wrap(true);
    title.set_max_width_chars(32);
    title_line.append(&title);
    body.append(&title_line);

    let fact = |icon: &str, text: &str, secondary: Option<&str>| {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let img = gtk::Image::from_icon_name(icon);
        img.add_css_class("agenda-fact-icon");
        img.set_valign(gtk::Align::Start);
        line.append(&img);
        let label = gtk::Label::new(None);
        let markup = match secondary {
            Some(more) if !more.is_empty() => format!(
                "{} <span alpha=\"75%\">· {}</span>",
                gtk::glib::markup_escape_text(text),
                gtk::glib::markup_escape_text(more)
            ),
            _ => gtk::glib::markup_escape_text(text).to_string(),
        };
        label.set_markup(&markup);
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_max_width_chars(36);
        line.append(&label);
        line
    };
    body.append(&fact("alarm-symbolic", &when_long(event), None));
    if !event.location.is_empty() {
        body.append(&fact("find-location-symbolic", &event.location, None));
    }
    if !event.calendar.is_empty() {
        body.append(&fact(
            Companion::Calendar.icon_name(),
            &event.calendar,
            Some(&event.account),
        ));
    }
    let people = attendee_names(event);
    if !people.is_empty() {
        body.append(&fact("system-users-symbolic", &people_line(&people), None));
    }
    if !event.description.is_empty() {
        let note = gtk::Label::new(Some(&short_note(&event.description)));
        note.add_css_class("agenda-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.set_max_width_chars(40);
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        body.append(&note);
    }

    let popover = gtk::Popover::new();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_margin_top(8);
    let addresses = write_to(event);
    if !addresses.is_empty() {
        let write = gtk::Button::with_label(&i18n("Write to attendees"));
        let s = sender.clone();
        let p = popover.downgrade();
        write.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            let _ = s.output(SidebarOutput::WriteTo(addresses.clone()));
        });
        buttons.append(&write);
    }
    if companion_apps::found(Companion::Calendar) {
        let open = gtk::Button::new();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        inner.append(&gtk::Label::new(Some(&i18n("Open in Calendar"))));
        inner.append(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        open.set_child(Some(&inner));
        let p = popover.downgrade();
        open.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            companion_apps::open(Companion::Calendar);
        });
        buttons.append(&open);
    }
    if buttons.first_child().is_some() {
        body.append(&buttons);
    }

    popover.set_child(Some(&body));
    popover.set_position(gtk::PositionType::Right);
    popover.set_parent(row);
    popover.connect_closed(|p| {
        // Unparented once it has had its close animation.
        let p = p.clone();
        gtk::glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

/// The people on the event other than resources, organizer first, each by
/// name when it has one.
fn attendee_names(event: &Occurrence) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let people = event.organizer.iter().chain(event.attendees.iter());
    for p in people.filter(|p| !p.resource) {
        let name = if p.name.is_empty() {
            p.email.clone()
        } else {
            p.name.clone()
        };
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// "Camille Moreau, Julien Perrin and 2 others".
pub(super) fn people_line(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => i18n_f(
            "{first} and {second}",
            &[("first", &names[0]), ("second", &names[1])],
        ),
        n => crate::i18n::ni18n_f(
            "{first}, {second} and {n} other",
            "{first}, {second} and {n} others",
            (n - 2) as u32,
            &[
                ("first", &names[0]),
                ("second", &names[1]),
                ("n", &(n - 2).to_string()),
            ],
        ),
    }
}

/// The addresses a message to the attendees goes to: everyone on the
/// event but rooms and equipment, as "Name <address>". The app leaves the
/// user's own addresses out.
fn write_to(event: &Occurrence) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for p in event.organizer.iter().chain(event.attendees.iter()) {
        if p.resource || !p.email.contains('@') {
            continue;
        }
        if !out.iter().any(|(_, e)| e.eq_ignore_ascii_case(&p.email)) {
            out.push((p.name.clone(), p.email.clone()));
        }
    }
    out
}

/// An event's note, cut to a few lines: the calendar has the rest.
pub(super) fn short_note(text: &str) -> String {
    const MAX: usize = 240;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(4)
        .collect();
    let joined = lines.join("\n");
    if joined.chars().count() <= MAX {
        return joined;
    }
    let cut: String = joined.chars().take(MAX).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(start: i64, end: i64, all_day: bool) -> Occurrence {
        Occurrence {
            uid: "u".into(),
            summary: "Review".into(),
            location: String::new(),
            description: String::new(),
            start,
            end,
            all_day,
            calendar: String::new(),
            account: String::new(),
            color: String::new(),
            organizer: None,
            attendees: Vec::new(),
        }
    }

    #[test]
    fn an_event_under_way_says_until_when() {
        let start = 1_761_730_000;
        let e = event(start, start + 1_800, false);
        let until = when_text(&e, start + 60);
        assert!(until.contains(&crate::datefmt::time(start + 1_800)));
        assert_ne!(until, when_text(&e, start - 60));
        assert_eq!(
            when_text(&event(start, start + 86_400, true), start),
            i18n("All day")
        );
    }

    #[test]
    fn today_and_tomorrow_are_named() {
        let now = 1_761_730_920;
        assert_eq!(day_name(now + 60, now), i18n("Today"));
        assert_eq!(day_name(now + 86_400, now), i18n("Tomorrow"));
        let later = day_name(now + 3 * 86_400, now);
        assert!(
            later.chars().next().is_some_and(|c| !c.is_lowercase()),
            "{later}"
        );
    }

    /// A day on is a calendar day, whatever the clocks do: the night of
    /// 29 March 2026 is an hour short in Paris.
    #[test]
    fn the_next_day_is_a_calendar_day() {
        let now = 1_761_730_920;
        assert_eq!(
            crate::datefmt::day_key(next_day(now)),
            crate::datefmt::day_key(now + 86_400)
        );
        let at = |ts: i64| gtk::glib::DateTime::from_unix_local(ts).unwrap();
        let before = 1_774_731_600; // 28 March 2026, 21:00 UTC
        assert_eq!(at(next_day(before)).hour(), at(before).hour());
    }

    #[test]
    fn many_people_are_counted_after_the_first_two() {
        let names: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        assert_eq!(people_line(&names[..1]), "A");
        assert!(people_line(&names).contains('2'));
        assert!(people_line(&names[..2]).contains('B'));
    }

    #[test]
    fn a_long_note_is_cut() {
        let long = "word ".repeat(100);
        let note = short_note(&long);
        assert!(note.ends_with('…'));
        assert!(note.chars().count() <= 241);
        assert_eq!(short_note("one\n\n two \nthree"), "one\ntwo\nthree");
    }
}
