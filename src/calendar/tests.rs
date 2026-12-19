use super::*;

/// Unix seconds of a UTC date-time.
fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(y, mo, d)
        .unwrap()
        .and_hms_opt(h, mi, 0)
        .unwrap()
        .and_utc()
        .timestamp()
}

fn cal() -> CalendarInfo {
    CalendarInfo {
        name: "Work".into(),
        account: "a@example.org".into(),
        color: "#3584e4".into(),
    }
}

fn doc(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n")
}

const WEEKLY: &str = "BEGIN:VEVENT\r\n\
UID:standup\r\n\
SUMMARY:Stand-up\r\n\
DTSTART;TZID=/freeassociation.sourceforge.net/Europe/Paris:20261001T090000\r\n\
DTEND;TZID=/freeassociation.sourceforge.net/Europe/Paris:20261001T093000\r\n\
RRULE:FREQ=WEEKLY;BYDAY=TH\r\n\
EXDATE;TZID=/freeassociation.sourceforge.net/Europe/Paris:20261015T090000\r\n\
END:VEVENT\r\n";

#[test]
fn a_weekly_meeting_keeps_its_clock_time_across_the_change_to_winter_time() {
    // Summer time ends on 25 October 2026: 09:00 in Paris is 07:00 UTC
    // before and 08:00 after.
    let got = occurrences(
        &doc(WEEKLY),
        &cal(),
        utc(2026, 10, 20, 0, 0),
        utc(2026, 11, 3, 0, 0),
    );
    let starts: Vec<i64> = got.iter().map(|o| o.start).collect();
    assert_eq!(
        starts,
        vec![utc(2026, 10, 22, 7, 0), utc(2026, 10, 29, 8, 0)]
    );
    assert_eq!(got[0].end - got[0].start, 1_800);
    assert_eq!(got[0].calendar, "Work");
}

#[test]
fn an_excluded_date_and_a_moved_occurrence() {
    let moved = "BEGIN:VEVENT\r\n\
UID:standup\r\n\
RECURRENCE-ID;TZID=Europe/Paris:20261008T090000\r\n\
SUMMARY:Stand-up (moved)\r\n\
DTSTART;TZID=Europe/Paris:20261009T110000\r\n\
DTEND;TZID=Europe/Paris:20261009T113000\r\n\
END:VEVENT\r\n";
    let got = occurrences(
        &doc(&format!("{WEEKLY}{moved}")),
        &cal(),
        utc(2026, 10, 6, 0, 0),
        utc(2026, 10, 17, 0, 0),
    );
    let seen: Vec<(&str, i64)> = got.iter().map(|o| (o.summary.as_str(), o.start)).collect();
    // The 8th moved to the 9th; the 15th excluded.
    assert_eq!(seen, vec![("Stand-up (moved)", utc(2026, 10, 9, 9, 0))]);
}

#[test]
fn a_cancelled_occurrence_is_left_out() {
    let cancelled = "BEGIN:VEVENT\r\n\
UID:standup\r\n\
RECURRENCE-ID;TZID=Europe/Paris:20261022T090000\r\n\
STATUS:CANCELLED\r\n\
DTSTART;TZID=Europe/Paris:20261022T090000\r\n\
DTEND;TZID=Europe/Paris:20261022T093000\r\n\
END:VEVENT\r\n";
    let got = occurrences(
        &doc(&format!("{WEEKLY}{cancelled}")),
        &cal(),
        utc(2026, 10, 20, 0, 0),
        utc(2026, 10, 24, 0, 0),
    );
    assert!(got.is_empty(), "{got:?}");
}

#[test]
fn an_all_day_event_runs_to_the_next_midnight() {
    let birthday = doc("BEGIN:VEVENT\r\nUID:b\r\nSUMMARY:Birthday\r\n\
DTSTART;VALUE=DATE:19901102\r\nRRULE:FREQ=YEARLY\r\nEND:VEVENT\r\n");
    let got = occurrences(
        &birthday,
        &cal(),
        utc(2026, 10, 30, 0, 0),
        utc(2026, 11, 6, 0, 0),
    );
    assert_eq!(got.len(), 1);
    assert!(got[0].all_day);
    assert_eq!(got[0].end - got[0].start, 86_400);
}

#[test]
fn zones_the_system_knows_are_not_asked_for() {
    let objects = vec![
        "DTSTART;TZID=Europe/Paris:20261001T090000".to_string(),
        "DTSTART;TZID=/freeassociation.sourceforge.net/Europe/Berlin:20261001T090000".to_string(),
        "DTSTART;TZID=\"W. Europe Standard Time\":20261001T090000".to_string(),
    ];
    assert_eq!(
        eds::unknown_zones(&objects),
        vec!["W. Europe Standard Time"]
    );
}

#[test]
fn the_weather_and_unticked_calendars_are_not_read() {
    let cal = |extra: &str| {
        format!(
            "[Data Source]\nDisplayName=X\nEnabled=true\n\n[Calendar]\nBackendName=caldav\n{extra}"
        )
    };
    assert!(eds::shown(&cal("Color=#62a0ea\nSelected=true\n")));
    assert!(!eds::shown(&cal("Selected=false\n")));
    assert!(!eds::shown(
        "[Data Source]\nDisplayName=Weather\n\n[Calendar]\nBackendName=weather\n"
    ));
    assert!(!eds::shown(
        "[Data Source]\nDisplayName=Book\n\n[Address Book]\nBackendName=local\n"
    ));
}

#[test]
fn a_calendar_is_named_after_its_account() {
    let account = "[Data Source]\nDisplayName=Google\n\n[Collection]\nBackendName=google\nIdentity=me@gmail.com\n";
    let calendar = "[Data Source]\nDisplayName=Me\nParent=acc\n\n[Calendar]\nBackendName=caldav\n";
    let local =
        "[Data Source]\nDisplayName=Personal\nParent=local-stub\n\n[Calendar]\nBackendName=local\n";
    let stub = "[Data Source]\nDisplayName=On This Computer\n";
    let sources: std::collections::HashMap<&str, &str> = [("acc", account), ("local-stub", stub)]
        .into_iter()
        .collect();
    assert_eq!(eds::account_name(calendar, &sources), "me@gmail.com");
    assert_eq!(
        eds::account_name(local, &sources),
        crate::i18n::i18n("On this computer")
    );
}

#[test]
fn the_agenda_drops_what_is_over_and_puts_all_day_events_first() {
    let now = utc(2026, 10, 29, 9, 42);
    let ev = |summary: &str, start: i64, end: i64, all_day: bool| Occurrence {
        uid: summary.into(),
        summary: summary.into(),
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
    };
    let list = upcoming(
        vec![
            ev("Later", now + 3_600, now + 7_200, false),
            ev("Over", now - 7_200, now - 3_600, false),
            ev("Now", now - 600, now + 600, false),
        ],
        now,
        2,
    );
    let names: Vec<&str> = list.iter().map(|o| o.summary.as_str()).collect();
    assert_eq!(names, vec!["Now", "Later"]);
    assert!(list[0].ongoing(now));
    assert!(!list[1].ongoing(now));
}

/// The same events read in another order — calendars answer in none in
/// particular — list the same, even when two share a title and an hour:
/// the sidebar compares lists to skip redrawing, and a reordered one made
/// it jump at every read.
#[test]
fn the_same_events_in_any_order_list_the_same() {
    let now = utc(2026, 10, 29, 9, 42);
    let ev = |uid: &str, calendar: &str| Occurrence {
        uid: uid.into(),
        summary: "Stand-up".into(),
        location: String::new(),
        description: String::new(),
        start: now + 600,
        end: now + 1_200,
        all_day: false,
        calendar: calendar.into(),
        account: String::new(),
        color: String::new(),
        organizer: None,
        attendees: Vec::new(),
    };
    let a = vec![ev("1", "Work"), ev("2", "Home"), ev("3", "Work")];
    let mut b = a.clone();
    b.reverse();
    assert_eq!(upcoming(a, now, 6), upcoming(b, now, 6));
}
