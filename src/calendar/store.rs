//! Invitations and the calendars Evolution Data Server keeps
//! (docs/DESIGN.md, "Agenda"): which calendars can take an event, where an
//! invitation already is, and handing one over through `ReceiveObjects`,
//! which adds, updates or removes the event as the iTIP method says (what
//! Evolution itself does with an invitation).
//!
//! Blocking; the app calls these off the UI thread.

use std::collections::HashMap;

use gtk::glib::prelude::*;

use super::eds::{account_name, connect, with_calendar};
use crate::contacts::registry::{data_source_disabled, registry_sources};
use crate::desktop::platform::keyfile_value;
use crate::models::Invite;

/// Milliseconds a calendar has to answer a lookup.
const LOOKUP_TIMEOUT: i32 = 5_000;
/// Milliseconds a calendar has to take an event: a remote one (CalDAV,
/// Google, Exchange) writes to its server before it answers.
const WRITE_TIMEOUT: i32 = 30_000;
/// `E_CAL_OPERATION_FLAG_DISABLE_ITIP_MESSAGE`: the answer has already left
/// by mail, so a server that sends answers itself is asked not to send a
/// second one.
const NO_ITIP_MESSAGE: u32 = 1 << 4;
/// The calendar EDS makes on every computer, "Personal" in GNOME Calendar.
const PERSONAL: &str = "system-calendar";

/// A calendar an invitation can go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CalendarChoice {
    /// The EDS source UID.
    pub(crate) uid: String,
    pub(crate) name: String,
    /// The account it belongs to, as GNOME Calendar names it: an address
    /// for an online account, "On this computer" for a local one.
    pub(crate) account: String,
}

/// Where an invitation already is: the calendar, and the event as that
/// calendar has it (its revision, and the reader's answer on it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    /// The calendar's source UID.
    pub(crate) calendar: String,
    pub(crate) name: String,
    pub(crate) event: Invite,
}

/// The calendars an invitation can be added to; empty when Evolution Data
/// Server is not there.
pub(crate) fn writable() -> Vec<CalendarChoice> {
    let Some(sources) = registry_sources() else {
        return Vec::new();
    };
    let by_uid: HashMap<&str, &str> = sources
        .iter()
        .map(|(_, uid, data)| (uid.as_str(), data.as_str()))
        .collect();
    let mut out: Vec<CalendarChoice> = sources
        .iter()
        .filter(|(_, _, data)| takes_events(data))
        .map(|(_, uid, data)| CalendarChoice {
            uid: uid.clone(),
            name: keyfile_value(data, "Data Source", "DisplayName").unwrap_or_default(),
            account: account_name(data, &by_uid),
        })
        .collect();
    out.sort_by(|a, b| (&a.account, &a.name).cmp(&(&b.account, &b.name)));
    out
}

/// A calendar that can hold an invitation: switched on, and none of the
/// calendars EDS fills by itself — the weather, the contacts' birthdays —
/// nor a web calendar, which is a read-only subscription.
pub(super) fn takes_events(data: &str) -> bool {
    data.contains("[Calendar]")
        && !data_source_disabled(data)
        && !matches!(
            keyfile_value(data, "Calendar", "BackendName").as_deref(),
            Some("weather" | "contacts" | "webcal")
        )
}

/// Where the event `uid` already is, if anywhere: every calendar is looked
/// in, the ones hidden in GNOME Calendar too, since a server (Google,
/// Microsoft) often files an invitation on its own as it arrives. `Err`
/// when Evolution Data Server cannot be reached.
pub(crate) fn find(uid: &str) -> Result<Option<Place>, String> {
    let sources = registry_sources().ok_or("Evolution Data Server is not available")?;
    let (conn, dest) = connect()?;
    let query = format!(
        "(uid? \"{}\")",
        uid.replace('\\', "\\\\").replace('"', "\\\"")
    );
    for (_, source, data) in &sources {
        if !data.contains("[Calendar]") || data_source_disabled(data) {
            continue;
        }
        if keyfile_value(data, "Calendar", "BackendName").as_deref() == Some("weather") {
            continue;
        }
        let found = with_calendar(&conn, &dest, source, LOOKUP_TIMEOUT, |call| {
            let reply = call("GetObjectList", Some(&(query.as_str(),).to_variant()))?;
            let (objects,): (Vec<String>,) = reply.get().ok_or("odd GetObjectList reply")?;
            Ok(objects.into_iter().find_map(|o| read_back(&o)))
        });
        match found {
            Ok(Some(event)) => {
                return Ok(Some(Place {
                    calendar: source.clone(),
                    name: keyfile_value(data, "Data Source", "DisplayName").unwrap_or_default(),
                    event,
                }))
            }
            Ok(None) => {}
            Err(e) => tracing::debug!("invitation lookup: calendar {source}: {e}"),
        }
    }
    Ok(None)
}

/// An object as a calendar returns it — a bare `VEVENT`, or a whole
/// document when the event has moved occurrences — read as an invitation.
pub(crate) fn read_back(object: &str) -> Option<Invite> {
    let object = object.trim();
    if object.to_ascii_uppercase().starts_with("BEGIN:VCALENDAR") {
        crate::mail::invite::parse(object)
    } else {
        crate::mail::invite::parse(&format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{object}\r\nEND:VCALENDAR\r\n"
        ))
    }
}

/// Hand `ics` (see [`crate::mail::invite::calendar_copy`]) to the calendar
/// `calendar`.
pub(crate) fn receive(calendar: &str, ics: &str) -> Result<(), String> {
    let (conn, dest) = connect()?;
    with_calendar(&conn, &dest, calendar, WRITE_TIMEOUT, |call| {
        call("ReceiveObjects", Some(&(ics, NO_ITIP_MESSAGE).to_variant())).map(|_| ())
    })
}

/// The calendar a new invitation goes to: the one chosen in Settings while
/// it is still there; else the calendar of the account that received the
/// invitation (the one named after the address first, as Google names its
/// main calendar); else Personal; else the first there is.
pub(crate) fn pick<'a>(
    chosen: &str,
    addresses: &[String],
    calendars: &'a [CalendarChoice],
) -> Option<&'a CalendarChoice> {
    if !chosen.is_empty() {
        if let Some(c) = calendars.iter().find(|c| c.uid == chosen) {
            return Some(c);
        }
    }
    let ours = |c: &&CalendarChoice| addresses.iter().any(|a| a.eq_ignore_ascii_case(&c.account));
    calendars
        .iter()
        .filter(ours)
        .find(|c| addresses.iter().any(|a| a.eq_ignore_ascii_case(&c.name)))
        .or_else(|| calendars.iter().find(ours))
        .or_else(|| calendars.iter().find(|c| c.uid == PERSONAL))
        .or_else(|| calendars.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cal(uid: &str, name: &str, account: &str) -> CalendarChoice {
        CalendarChoice {
            uid: uid.into(),
            name: name.into(),
            account: account.into(),
        }
    }

    #[test]
    fn the_calendar_follows_the_setting_then_the_account() {
        let cals = vec![
            cal("system-calendar", "Personal", "On this computer"),
            cal("g-holidays", "Holidays", "ada@gmail.com"),
            cal("g-main", "ada@gmail.com", "ada@gmail.com"),
            cal("nc-work", "Work", "ada@cloud.example.org"),
        ];
        let me = |a: &str| vec![a.to_string()];
        // The setting, while the calendar is there.
        assert_eq!(
            pick("nc-work", &me("ada@gmail.com"), &cals).unwrap().uid,
            "nc-work"
        );
        // A calendar removed since: back to choosing.
        assert_eq!(
            pick("gone", &me("ada@gmail.com"), &cals).unwrap().uid,
            "g-main"
        );
        // The account's main calendar, whatever the case of the address.
        assert_eq!(pick("", &me("Ada@Gmail.com"), &cals).unwrap().uid, "g-main");
        // The account's only calendar, named otherwise.
        assert_eq!(
            pick("", &me("ada@cloud.example.org"), &cals).unwrap().uid,
            "nc-work"
        );
        // An account with no calendar: Personal.
        assert_eq!(
            pick("", &me("ada@work.example"), &cals).unwrap().uid,
            "system-calendar"
        );
        // No Personal either: the first.
        assert_eq!(
            pick("", &me("x@y.z"), &cals[1..]).unwrap().uid,
            "g-holidays"
        );
        assert!(pick("", &me("x@y.z"), &[]).is_none());
    }

    #[test]
    fn only_calendars_people_write_in_take_events() {
        let src = |backend: &str| {
            format!(
                "[Data Source]\nDisplayName=X\nEnabled=true\n\n[Calendar]\nBackendName={backend}\n"
            )
        };
        assert!(takes_events(&src("caldav")));
        assert!(takes_events(&src("local")));
        assert!(!takes_events(&src("weather")));
        assert!(!takes_events(&src("contacts")));
        assert!(!takes_events(&src("webcal")));
        assert!(!takes_events(
            "[Data Source]\nDisplayName=X\n\n[Address Book]\nBackendName=local\n"
        ));
        assert!(!takes_events(
            &src("local").replace("Enabled=true", "Enabled=false")
        ));
    }

    /// A calendar returns a bare VEVENT, or a document when the event has
    /// exceptions; both read back as the event.
    #[test]
    fn objects_read_back_as_the_event() {
        let event = "BEGIN:VEVENT\r\nUID:abc\r\nSEQUENCE:3\r\nSUMMARY:Review\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT";
        let read = read_back(event).unwrap();
        assert_eq!((read.uid.as_str(), read.sequence), ("abc", 3));
        assert_eq!(read.attendees[0].status, "ACCEPTED");
        let doc = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{event}\r\nEND:VCALENDAR\r\n");
        assert_eq!(read_back(&doc).unwrap().uid, "abc");
        assert!(read_back("BEGIN:VTODO\r\nUID:t\r\nEND:VTODO").is_none());
    }
}
