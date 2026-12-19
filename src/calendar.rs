//! The agenda: the next days' events from the desktop's calendars, for the
//! sidebar's Agenda section (DESIGN.md, "Agenda"; mockups 53 and 54).
//!
//! The events come from Evolution Data Server, where GNOME Calendar keeps
//! them (`eds`): the same calendars, local or online, with their names and
//! colours. The agenda only reads them; an invitation answered in the
//! reader is the one thing Tegami Mail writes there (`store`). This module turns what a calendar
//! hands out (one object per event, a repeating one with its rule and its
//! exceptions) into the occurrences that fall in the window shown, which is
//! the part a client is expected to do itself (`recur`).

mod demo;
mod eds;
pub(crate) mod recur;
pub(crate) mod store;

use chrono::{Datelike, NaiveDate};
use gtk::glib;

use crate::mail::invite::{components, EventProps, Stamp, TimeZoneSpec};
use crate::models::InvitePerson;

pub(crate) use demo::{demo_calendars, demo_events};
pub(crate) use eds::fetch;

/// How far ahead the agenda looks: today and the next six days.
pub(crate) const DAYS_AHEAD: i64 = 7;

/// One occurrence of an event, as the agenda shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Occurrence {
    pub(crate) uid: String,
    pub(crate) summary: String,
    pub(crate) location: String,
    pub(crate) description: String,
    /// Unix seconds; an all-day event runs from local midnight to the
    /// midnight after its last day.
    pub(crate) start: i64,
    pub(crate) end: i64,
    pub(crate) all_day: bool,
    /// The calendar's name, its account's, and its colour ("#62a0ea").
    pub(crate) calendar: String,
    pub(crate) account: String,
    pub(crate) color: String,
    pub(crate) organizer: Option<InvitePerson>,
    pub(crate) attendees: Vec<InvitePerson>,
}

impl Occurrence {
    /// Under way at `now`.
    pub(crate) fn ongoing(&self, now: i64) -> bool {
        !self.all_day && self.start <= now && now < self.end
    }
}

/// Where a calendar's events go once read: its name, account and colour.
#[derive(Debug, Clone, Default)]
pub(crate) struct CalendarInfo {
    pub(crate) name: String,
    pub(crate) account: String,
    pub(crate) color: String,
}

/// The occurrences of one calendar's events that overlap `[from, to)`.
/// `ics` is the calendar's objects and the zones they name, in one
/// iCalendar document.
pub(crate) fn occurrences(
    ics: &str,
    calendar: &CalendarInfo,
    from: i64,
    to: i64,
) -> Vec<Occurrence> {
    let parsed = components(ics);
    let zones = &parsed.zones;
    let (masters, exceptions): (Vec<&EventProps>, Vec<&EventProps>) = parsed
        .events
        .iter()
        .partition(|e| e.recurrence_stamp.is_none());
    let mut out = Vec::new();
    for master in masters {
        // The exceptions of this series, by the start they replace.
        let replaced: Vec<(i64, &EventProps)> = exceptions
            .iter()
            .filter(|e| e.uid == master.uid)
            .filter_map(|e| Some((e.recurrence_stamp.as_ref()?.resolve(zones)?, *e)))
            .collect();
        for (start, end) in starts(master, zones, to) {
            if replaced.iter().any(|(at, _)| *at == start) {
                continue;
            }
            if end > from && start < to && !cancelled(master) {
                out.push(occurrence(master, start, end, calendar));
            }
        }
    }
    // An exception stands on its own: moved, renamed, or called off.
    for e in exceptions {
        let (Some(start), Some(end)) = e.span(zones) else {
            continue;
        };
        if end > from && start < to && !cancelled(e) {
            out.push(occurrence(e, start, end, calendar));
        }
    }
    out
}

fn cancelled(e: &EventProps) -> bool {
    e.status.eq_ignore_ascii_case("CANCELLED")
}

fn occurrence(e: &EventProps, start: i64, end: i64, calendar: &CalendarInfo) -> Occurrence {
    Occurrence {
        uid: e.uid.clone(),
        summary: e.summary.clone(),
        location: e.location.clone(),
        description: e.description.clone(),
        start,
        end,
        all_day: e.start.as_ref().is_some_and(|s| s.date_only),
        calendar: calendar.name.clone(),
        account: calendar.account.clone(),
        color: calendar.color.clone(),
        organizer: e.organizer.clone(),
        attendees: e.attendees.clone(),
    }
}

/// Every (start, end) of an event up to `to`: its own, and for a repeating
/// one each day its rule lands on, at the start's clock reading in the
/// start's zone (so a weekly 9 o'clock stays at 9 across a clock change),
/// less its `EXDATE`s.
fn starts(e: &EventProps, zones: &[TimeZoneSpec], to: i64) -> Vec<(i64, i64)> {
    let (Some(first), Some(first_end)) = e.span(zones) else {
        return Vec::new();
    };
    let length = (first_end - first).max(0);
    let Some(stamp) = e.start.as_ref() else {
        return Vec::new();
    };
    let rule = (!e.rrule.is_empty())
        .then(|| recur::parse(e.rrule.trim_start_matches("RRULE:")))
        .flatten();
    let Some(rule) = rule else {
        return vec![(first, first_end)];
    };
    let Some(start_day) = date_of(stamp) else {
        return vec![(first, first_end)];
    };
    let Some(last_day) = local_day(to, stamp, zones) else {
        return vec![(first, first_end)];
    };
    let until = rule
        .until
        .as_deref()
        .and_then(|u| until_day(u, stamp, zones));
    let excluded: Vec<i64> = e.exdates.iter().filter_map(|x| x.resolve(zones)).collect();
    recur::days(&rule, start_day, until, last_day)
        .into_iter()
        .filter_map(|day| {
            let at = stamp
                .on(day.year(), day.month() as i32, day.day() as i32)
                .resolve(zones)?;
            (!excluded.contains(&at)).then_some((at, at + length))
        })
        .collect()
}

fn date_of(stamp: &Stamp) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(
        stamp.y,
        u32::try_from(stamp.mo).ok()?,
        u32::try_from(stamp.d).ok()?,
    )
}

/// The day `ts` falls on in the zone of `stamp`.
fn local_day(ts: i64, stamp: &Stamp, zones: &[TimeZoneSpec]) -> Option<NaiveDate> {
    let tz = stamp.time_zone(zones)?;
    let dt = glib::DateTime::from_unix_utc(ts)
        .ok()?
        .to_timezone(&tz)
        .ok()?;
    NaiveDate::from_ymd_opt(
        dt.year(),
        u32::try_from(dt.month()).ok()?,
        u32::try_from(dt.day_of_month()).ok()?,
    )
}

/// `UNTIL` as a day in the event's own zone: written in UTC (as RFC 5545
/// asks when the start names a zone) it can fall on the day before there.
fn until_day(until: &str, stamp: &Stamp, zones: &[TimeZoneSpec]) -> Option<NaiveDate> {
    let u = Stamp::parse(until)?;
    if u.utc {
        local_day(u.resolve(zones)?, stamp, zones)
    } else {
        date_of(&u)
    }
}

/// The agenda's window from `now`: local midnight today to midnight
/// [`DAYS_AHEAD`] days later.
pub(crate) fn window(now: i64) -> (i64, i64) {
    let from = glib::DateTime::from_unix_local(now)
        .ok()
        .and_then(|d| {
            glib::DateTime::from_local(d.year(), d.month(), d.day_of_month(), 0, 0, 0.0).ok()
        })
        .map_or(now, |d| d.to_unix());
    let to = glib::DateTime::from_unix_local(from)
        .ok()
        .and_then(|d| d.add_days(DAYS_AHEAD as i32).ok())
        .map_or(from + DAYS_AHEAD * 86_400, |d| d.to_unix());
    (from, to)
}

/// What the agenda lists at `now`: the events not yet over, soonest first,
/// all-day ones ahead of a day's timed ones, at most `limit`.
pub(crate) fn upcoming(mut events: Vec<Occurrence>, now: i64, limit: usize) -> Vec<Occurrence> {
    events.retain(|e| e.end > now);
    events.sort_by(|a, b| {
        crate::datefmt::day_key(a.start.max(now))
            .cmp(&crate::datefmt::day_key(b.start.max(now)))
            .then(b.all_day.cmp(&a.all_day))
            .then(a.start.cmp(&b.start))
            .then(a.summary.cmp(&b.summary))
            // Down to the last field, so that the same events read in
            // another order come out the same and the sidebar is not
            // redrawn for nothing.
            .then(a.end.cmp(&b.end))
            .then(a.calendar.cmp(&b.calendar))
            .then(a.uid.cmp(&b.uid))
    });
    events.dedup_by(|a, b| a.uid == b.uid && a.start == b.start && a.calendar == b.calendar);
    events.truncate(limit);
    events
}

#[cfg(test)]
mod tests;
