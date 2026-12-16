//! Reading the calendars Evolution Data Server keeps, over D-Bus: which
//! calendars there are (the source registry), and the events of each that
//! fall in the agenda's window.
//!
//! Each call is bounded (GIO's timeout, as for the address books in
//! `contacts::registry`): a calendar whose server hangs leaves the agenda
//! without it, not stuck. Blocking; the app calls [`fetch`] off the UI
//! thread.

use std::collections::HashMap;

use gtk::gio;
use gtk::glib;
use gtk::glib::prelude::*;

use super::{occurrences, window, CalendarInfo, Occurrence};
use crate::contacts::eds_write::{dest_from_service_files, remembered};
use crate::contacts::registry::{data_source_disabled, registry_sources};
use crate::desktop::platform::keyfile_value;
use crate::i18n::i18n;

const FACTORY_PATH: &str = "/org/gnome/evolution/dataserver/CalendarFactory";
const FACTORY_IFACE: &str = "org.gnome.evolution.dataserver.CalendarFactory";
const CAL_IFACE: &str = "org.gnome.evolution.dataserver.Calendar";
/// Milliseconds a calendar has to answer one call.
const TIMEOUT: i32 = 5_000;

/// The events of every calendar shown in GNOME Calendar that overlap the
/// agenda's window from `now`; `None` when Evolution Data Server cannot be
/// reached at all (no calendars to show, rather than none planned).
pub(crate) fn fetch(now: i64) -> Option<Vec<Occurrence>> {
    let sources = registry_sources()?;
    let calendars = calendars(&sources);
    if calendars.is_empty() {
        return Some(Vec::new());
    }
    let dest = factory_dest()?;
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let (from, to) = window(now);
    let query = format!(
        "(occur-in-time-range? (make-time \"{}\") (make-time \"{}\"))",
        iso(from)?,
        iso(to)?
    );
    let mut out = Vec::new();
    for (uid, info) in &calendars {
        match read_calendar(&conn, &dest, uid, &query) {
            Ok(ics) => out.extend(occurrences(&ics, info, from, to)),
            Err(e) => tracing::warn!("agenda: calendar {uid} not read: {e}"),
        }
    }
    tracing::info!(
        "agenda: {} events from {} calendars",
        out.len(),
        calendars.len()
    );
    Some(out)
}

/// The calendars to read, by source UID: enabled, ticked in GNOME Calendar
/// (the source's `Selected`), and not the weather forecast, which is a
/// calendar to Evolution and not one anybody plans in.
fn calendars(sources: &[(String, String, String)]) -> Vec<(String, CalendarInfo)> {
    let by_uid: HashMap<&str, &str> = sources
        .iter()
        .map(|(_, uid, data)| (uid.as_str(), data.as_str()))
        .collect();
    sources
        .iter()
        .filter(|(_, _, data)| shown(data))
        .map(|(_, uid, data)| {
            (
                uid.clone(),
                CalendarInfo {
                    name: keyfile_value(data, "Data Source", "DisplayName").unwrap_or_default(),
                    account: account_name(data, &by_uid),
                    color: keyfile_value(data, "Calendar", "Color").unwrap_or_default(),
                },
            )
        })
        .collect()
}

/// A source the agenda reads: a calendar, switched on, selected.
pub(super) fn shown(data: &str) -> bool {
    data.contains("[Calendar]")
        && !data_source_disabled(data)
        && keyfile_value(data, "Calendar", "Selected").as_deref() != Some("false")
        && keyfile_value(data, "Calendar", "BackendName").as_deref() != Some("weather")
}

/// The account a calendar belongs to, as GNOME Calendar names it: the
/// account's address or name, walked up the source's parents; "On this
/// computer" for a local one.
pub(super) fn account_name(data: &str, sources: &HashMap<&str, &str>) -> String {
    let mut current = data;
    for _ in 0..4 {
        let Some(parent) = keyfile_value(current, "Data Source", "Parent") else {
            break;
        };
        let Some(parent_data) = sources.get(parent.as_str()) else {
            break;
        };
        if let Some(identity) = keyfile_value(parent_data, "Collection", "Identity") {
            return identity;
        }
        if parent != "local-stub" {
            if let Some(name) = keyfile_value(parent_data, "Data Source", "DisplayName") {
                return name;
            }
        }
        current = parent_data;
    }
    i18n("On this computer")
}

/// The calendar factory's versioned bus name (`…Calendar8`).
fn factory_dest() -> Option<String> {
    remembered("org.gnome.evolution.dataserver.Calendar", || {
        dest_from_service_files("evolution.dataserver.Calendar", |n| n.contains("Calendar"))
    })
}

/// `20261029T000000Z`: the form `make-time` reads.
fn iso(ts: i64) -> Option<String> {
    glib::DateTime::from_unix_utc(ts)
        .ok()?
        .format("%Y%m%dT%H%M%SZ")
        .ok()
        .map(|s| s.to_string())
}

/// Open calendar `uid`, hand `work` a way to call its methods, and close it
/// again whatever happened: each OpenCalendar is a client of its own on the
/// calendar's side, and one left open would pile up at every refresh.
/// `timeout` bounds each call, in milliseconds.
pub(super) fn with_calendar<T>(
    conn: &gio::DBusConnection,
    dest: &str,
    uid: &str,
    timeout: i32,
    work: impl FnOnce(
        &dyn Fn(&str, Option<&glib::Variant>) -> Result<glib::Variant, String>,
    ) -> Result<T, String>,
) -> Result<T, String> {
    let call = |bus: &str, path: &str, iface: &str, method: &str, args: Option<&glib::Variant>| {
        conn.call_sync(
            Some(bus),
            path,
            iface,
            method,
            args,
            None,
            gio::DBusCallFlags::NONE,
            timeout,
            gio::Cancellable::NONE,
        )
        .map_err(|e| e.to_string())
    };
    let opened = call(
        dest,
        FACTORY_PATH,
        FACTORY_IFACE,
        "OpenCalendar",
        Some(&(uid,).to_variant()),
    )?;
    let (path, bus): (String, String) = opened.get().ok_or("odd OpenCalendar reply")?;
    let on_calendar =
        |method: &str, args: Option<&glib::Variant>| call(&bus, &path, CAL_IFACE, method, args);
    let result = on_calendar("Open", None).and_then(|_| work(&on_calendar));
    let _ = on_calendar("Close", None);
    result
}

/// The session bus and the calendar factory's name, or why not.
pub(super) fn connect() -> Result<(gio::DBusConnection, String), String> {
    let dest = factory_dest().ok_or("Evolution Data Server is not available")?;
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    Ok((conn, dest))
}

/// One calendar's objects in the window, with the zones they name that the
/// system does not know (a calendar keeps those itself), as one document.
fn read_calendar(
    conn: &gio::DBusConnection,
    dest: &str,
    uid: &str,
    query: &str,
) -> Result<String, String> {
    with_calendar(conn, dest, uid, TIMEOUT, |call| {
        let reply = call("GetObjectList", Some(&(query,).to_variant()))?;
        let (objects,): (Vec<String>,) = reply.get().ok_or("odd GetObjectList reply")?;
        let mut doc = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for tzid in unknown_zones(&objects) {
            match call("GetTimezone", Some(&(tzid.as_str(),).to_variant())) {
                Ok(z) => {
                    if let Some((zone,)) = z.get::<(String,)>() {
                        doc.push_str(zone.trim());
                        doc.push_str("\r\n");
                    }
                }
                Err(e) => tracing::debug!("agenda: zone {tzid}: {e}"),
            }
        }
        for object in &objects {
            doc.push_str(object.trim());
            doc.push_str("\r\n");
        }
        doc.push_str("END:VCALENDAR\r\n");
        Ok(doc)
    })
}

/// The `TZID`s the objects name that the system's zone database does not
/// know, each once.
pub(super) fn unknown_zones(objects: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for object in objects {
        for part in object.split("TZID=").skip(1) {
            let id = match part.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next().unwrap_or(""),
                None => part.split([':', ';']).next().unwrap_or(""),
            };
            let id = id.trim();
            if id.is_empty() || out.iter().any(|o| o == id) {
                continue;
            }
            let known = glib::TimeZone::from_identifier(Some(id)).is_some()
                || crate::mail::invite::olson_name(id)
                    .is_some_and(|n| glib::TimeZone::from_identifier(Some(n)).is_some());
            if !known {
                out.push(id.to_string());
            }
        }
    }
    out
}
