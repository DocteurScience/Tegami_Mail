//! Dates and times in the format the system asks for (#32).
//!
//! Tegami Mail's UI is English, but a date is not English: someone whose desktop is set
//! to German expects 23.08.2026 and 14:03, not 08/23/2026 and 2:03 PM. Chrono
//! formats dates by pattern only — it has no notion of a locale — so the patterns
//! it was given were hard-coded American, whatever the machine was set to.
//!
//! GLib does know: `g_date_time_format` reads `LC_TIME`, so `%x` is the locale's
//! own date, `%b` its month names, and `%p` empty wherever the clock is 24-hour.
//! Those three are all it takes to follow the system while keeping Tegami Mail's own
//! layout — the list still shows "23. Aug, 14:03" where it showed "Aug 23, 2:03
//! PM", rather than surrendering the arrangement to `%c`.
//!
//! The locale is read once. It cannot change under a running process without the
//! environment changing, which does not happen while the app is up.

use gtk::glib;
use std::sync::{Mutex, OnceLock};

/// A local `glib::DateTime`, or `None` for a timestamp outside its range.
fn local(ts: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_local(ts).ok()
}

fn fmt(dt: &glib::DateTime, pattern: &str) -> String {
    let text = dt
        .format(pattern)
        .map(|s| s.to_string())
        .unwrap_or_default();
    // Some locales pad a field ("%b" is " 8月" in Japanese), which doubles up
    // against the space this pattern already puts there.
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the day is written before the month (23.08. rather than 08/23).
fn day_first() -> bool {
    static DAY_FIRST: OnceLock<bool> = OnceLock::new();
    *DAY_FIRST.get_or_init(|| {
        // A date whose day and month can't be confused for one another: whichever
        // number the locale prints first is the field it puts first.
        day_first_from_probe(&order_probe())
    })
}

fn day_first_from_probe(probe: &str) -> bool {
    match (probe.find("25"), probe.find("12")) {
        (Some(day), Some(month)) => day < month,
        // No recognisable date: keep the arrangement Tegami Mail has always used.
        _ => false,
    }
}

/// Whether the year is written first, as Japanese and Chinese locales do.
fn year_first() -> bool {
    static YEAR_FIRST: OnceLock<bool> = OnceLock::new();
    *YEAR_FIRST.get_or_init(|| year_first_from_probe(&order_probe()))
}

fn year_first_from_probe(probe: &str) -> bool {
    match (probe.find("2026"), probe.find("25"), probe.find("12")) {
        (Some(year), Some(day), Some(month)) => year < day && year < month,
        _ => false,
    }
}

/// What a day-first locale writes after the day: German has "23. Aug", British
/// and French "23 Aug". The locale's own date says which — 23.08.2026 against
/// 23/08/2026.
fn day_suffix() -> &'static str {
    static SUFFIX: OnceLock<bool> = OnceLock::new();
    if *SUFFIX.get_or_init(|| order_probe().contains("25.")) {
        "."
    } else {
        ""
    }
}

/// The locale's written form of 25 December 2026, from which its field order and
/// separators are read.
fn order_probe() -> String {
    static PROBE: OnceLock<String> = OnceLock::new();
    PROBE
        .get_or_init(|| {
            glib::DateTime::from_utc(2026, 12, 25, 12, 0, 0.0)
                .ok()
                .map(|d| fmt(&d, "%x"))
                .unwrap_or_default()
        })
        .clone()
}

/// Whether the clock runs on a 12-hour dial: the desktop's own setting first (GNOME's Time
/// Format, which the locale knows nothing about, #173), then what the
/// locale writes. Re-read now and then so a change in Settings shows up
/// without a restart.
fn ampm() -> bool {
    static CACHE: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = *cache {
        if at.elapsed() < std::time::Duration::from_secs(30) {
            return v;
        }
    }
    let v = desktop_ampm().unwrap_or_else(locale_ampm);
    *cache = Some((std::time::Instant::now(), v));
    v
}

/// The desktop's clock format (GNOME's Time Format): `None` where the
/// desktop has no such setting.
fn desktop_ampm() -> Option<bool> {
    match crate::desktop::session::setting("org.gnome.desktop.interface", "clock-format")?.as_str()
    {
        "12h" => Some(true),
        "24h" => Some(false),
        _ => None,
    }
}

fn locale_ampm() -> bool {
    static AMPM: OnceLock<bool> = OnceLock::new();
    *AMPM.get_or_init(|| {
        // Ask for one o'clock in the afternoon in the locale's own time format.
        // Not `%p`: nearly every locale defines AM/PM strings whether or not it
        // uses them, so a non-empty `%p` said "12-hour" for British and German
        // clocks alike. What the locale writes for 13:00 does not.
        let probe = glib::DateTime::from_utc(2026, 12, 25, 13, 0, 0.0)
            .ok()
            .map(|d| fmt(&d, "%X"))
            .unwrap_or_default();
        ampm_from_probe(&probe)
    })
}

/// A whole hour on the clock in use: "8:00" or "8:00 AM", for labels
/// that name a time of day (Send Later's presets).
pub(crate) fn clock_label(hour: u32) -> String {
    let Ok(dt) = glib::DateTime::from_local(2026, 1, 1, hour as i32, 0, 0.0) else {
        return format!("{hour}:00");
    };
    if ampm() {
        fmt(&dt, "%-I:%M %p")
    } else {
        fmt(&dt, "%H:%M")
    }
}

fn ampm_from_probe(probe: &str) -> bool {
    // A 24-hour clock writes the hour as 13; a 12-hour one writes 1 and a marker.
    !probe.contains("13") && !probe.is_empty()
}

/// The time of day, without seconds: "2:03 PM" or "14:03", as the locale has it.
pub(crate) fn time(ts: i64) -> String {
    let Some(dt) = local(ts) else {
        return String::new();
    };
    if ampm() {
        fmt(&dt, "%-I:%M %p")
    } else {
        fmt(&dt, "%H:%M")
    }
}

/// Day and month, no year: "Aug 23" or "23. Aug".
pub(crate) fn day_month(ts: i64) -> String {
    let Some(dt) = local(ts) else {
        return String::new();
    };
    let text = if day_first() {
        fmt(&dt, &format!("%-d{} %b", day_suffix()))
    } else {
        fmt(&dt, "%b %-d")
    };
    text.trim().to_string()
}

/// Day, month and year: "Aug 23, 2026" or "23. Aug 2026".
///
/// Tegami Mail's own arrangement, with the locale's field order and month names rather
/// than the locale's written date (`%x`, which is all digits). A date is read at
/// a glance in a list of mail, and "Aug 23" is quicker to place than "08/23" —
/// the point of #32 was that the *order* and the *clock* were American, not that
/// the month should stop being spelled.
pub(crate) fn day_month_year(ts: i64) -> String {
    let Some(dt) = local(ts) else {
        return String::new();
    };
    let text = if year_first() {
        fmt(&dt, "%Y %b %-d")
    } else if day_first() {
        fmt(&dt, &format!("%-d{} %b %Y", day_suffix()))
    } else {
        fmt(&dt, "%b %-d, %Y")
    };
    text.trim().to_string()
}

/// The day of the week, abbreviated as the locale has it and with a capital
/// ("Tue", "Mar."): what a list row shows for mail of the last few days
/// (mockup 01).
pub(crate) fn weekday_short(ts: i64) -> String {
    let Some(dt) = local(ts) else {
        return String::new();
    };
    let day = fmt(&dt, "%a");
    let mut chars = day.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Month and year: "March 2019", for the list's scrollbar.
pub(crate) fn month_year(ts: i64) -> String {
    local(ts).map_or_else(String::new, |dt| fmt(&dt, "%B %Y"))
}

/// Date and time together, for the reader's header and printed pages.
pub(crate) fn date_time(ts: i64) -> String {
    if local(ts).is_none() {
        return String::new();
    }
    crate::i18n::i18n_f(
        "{date} at {time}",
        &[("date", &day_month_year(ts)), ("time", &time(ts))],
    )
}

/// Date and time for a message card's second line (mockups 02 and 03):
/// "9 Oct, 06:53", the year only when it is not this one (`now`'s).
pub(crate) fn card_date_time(ts: i64, now: i64) -> String {
    if local(ts).is_none() {
        return String::new();
    }
    let date = if year(ts) == year(now) {
        day_month(ts)
    } else {
        day_month_year(ts)
    };
    crate::i18n::i18n_f("{date}, {time}", &[("date", &date), ("time", &time(ts))])
}

/// The day an event falls on, with its weekday: "Monday, 2 Nov 2026".
/// An appointment is placed by its weekday more than by its date, which is
/// why a calendar invitation names it and a message list does not.
fn weekday_date(ts: i64) -> String {
    let Some(dt) = local(ts) else {
        return String::new();
    };
    let day = day_month_year(ts);
    match fmt(&dt, "%A") {
        w if w.is_empty() => day,
        w => format!("{w}, {day}"),
    }
}

/// When an event runs: "Monday, 2 Nov 2026 · 09:00 – 10:00", or the two
/// dates when it spans days, or the day alone when it takes all of one.
///
/// `end` at or before `start` (an event written with no end) shows the
/// start alone rather than a range that goes backwards.
pub(crate) fn event_span(start: i64, end: i64, all_day: bool) -> String {
    if local(start).is_none() {
        return String::new();
    }
    if all_day {
        // An all-day event ends at midnight on the day *after* the last one
        // it covers, so a single day arrives as a 24-hour range.
        let last = end - 86_400;
        if last > start && day_key(last) != day_key(start) {
            return format!("{} – {}", weekday_date(start), weekday_date(last));
        }
        return weekday_date(start);
    }
    if end <= start {
        return format!("{} · {}", weekday_date(start), time(start));
    }
    if day_key(end) == day_key(start) {
        return format!("{} · {} – {}", weekday_date(start), time(start), time(end));
    }
    format!(
        "{} {} – {} {}",
        weekday_date(start),
        time(start),
        weekday_date(end),
        time(end)
    )
}

/// The year a timestamp falls in, locally.
pub(crate) fn year(ts: i64) -> i32 {
    local(ts).map(|dt| dt.year()).unwrap_or_default()
}

/// The local calendar day a timestamp falls on, as (year, day-of-year).
pub(crate) fn day_key(ts: i64) -> (i32, i32) {
    local(ts)
        .map(|dt| (dt.year(), dt.day_of_year()))
        .unwrap_or_default()
}

/// The local midnights that start today, yesterday, the last 7 days and the
/// last 14 days, today included in both (#435). Counted in calendar days,
/// so a day an hour short or long for daylight saving still starts at
/// midnight.
pub(crate) fn day_starts(now: i64) -> [i64; 4] {
    let midnight = local(now).and_then(|dt| {
        glib::DateTime::new(
            &dt.timezone(),
            dt.year(),
            dt.month(),
            dt.day_of_month(),
            0,
            0,
            0.0,
        )
        .ok()
    });
    let Some(midnight) = midnight else {
        let today = now - now.rem_euclid(86_400);
        return [
            today,
            today - 86_400,
            today - 6 * 86_400,
            today - 13 * 86_400,
        ];
    };
    let back = |days: i32| {
        midnight
            .add_days(-days)
            .map(|d| d.to_unix())
            .unwrap_or(i64::MIN)
    };
    [midnight.to_unix(), back(1), back(6), back(13)]
}

/// Where the list's date headings start, counted back from now (#435):
/// local midnights for today, yesterday, this week and last week, the
/// week starting on the locale's first day, and the month now is in, as
/// (year, month).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SectionStarts {
    pub(crate) today: i64,
    pub(crate) yesterday: i64,
    pub(crate) this_week: i64,
    pub(crate) last_week: i64,
    pub(crate) month: (i32, u32),
}

/// The headings' starts for `now` (see [`SectionStarts`]). Counted in
/// calendar days, so a day an hour short or long for daylight saving still
/// starts at midnight.
pub(crate) fn section_starts(now: i64) -> SectionStarts {
    let [today, yesterday, ..] = day_starts(now);
    let weekday = local(now).map_or(1, |dt| dt.day_of_week().rem_euclid(7) as u32);
    let into_week = (weekday + 7 - first_weekday()) % 7;
    let back = |days: u32| {
        local(today)
            .and_then(|d| d.add_days(-(days as i32)).ok())
            .map_or(today - i64::from(days) * 86_400, |d| d.to_unix())
    };
    SectionStarts {
        today,
        yesterday,
        this_week: back(into_week),
        last_week: back(into_week + 7),
        month: month_key(now),
    }
}

/// The local (year, month) a timestamp falls in, month 1 to 12.
pub(crate) fn month_key(ts: i64) -> (i32, u32) {
    local(ts).map_or((1970, 1), |dt| (dt.year(), dt.month() as u32))
}

/// A month's name as a heading: "November", or "November 2025" for a month
/// of another year. The standalone form (`%OB`), which languages that
/// decline month names use on their own, capitalised as a heading is.
pub(crate) fn month_heading((year, month): (i32, u32), with_year: bool) -> String {
    let Ok(dt) = glib::DateTime::from_local(year, month as i32, 1, 12, 0, 0.0) else {
        return String::new();
    };
    let name = fmt(&dt, "%OB");
    let mut chars = name.chars();
    let name: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => return String::new(),
    };
    if with_year {
        format!("{name} {year}")
    } else {
        name
    }
}

/// The weekday a timestamp falls on, locally, 0 for Sunday to 6 for
/// Saturday.
pub(crate) fn weekday(ts: i64) -> u32 {
    local(ts).map_or(0, |dt| dt.day_of_week().rem_euclid(7) as u32)
}

/// A weekday's full name as a heading, capitalised: "Wednesday",
/// "Mercredi". `day` is 0 for Sunday to 6 for Saturday.
pub(crate) fn weekday_heading(day: u32) -> String {
    // Sunday 29 November 2026, then the days after it.
    let Some(dt) = glib::DateTime::from_local(2026, 11, 29, 12, 0, 0.0)
        .and_then(|sunday| sunday.add_days((day % 7) as i32))
        .ok()
    else {
        return String::new();
    };
    let name = fmt(&dt, "%A");
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The day weeks start on in the locale, 0 for Sunday to 6 for Saturday:
/// Monday in France, Sunday in the United States. Read once.
pub(crate) fn first_weekday() -> u32 {
    static FIRST: OnceLock<u32> = OnceLock::new();
    *FIRST.get_or_init(|| locale_first_weekday().unwrap_or(1))
}

/// glibc's answer, from `LC_TIME`: the first weekday counted from 1 on the
/// day its week-1 date falls on (Sunday 30 November 1997 or Monday 1
/// December 1997). The libc crate names neither item, so their numbers are
/// glibc's: `_NL_TIME_WEEK_1STDAY` and `_NL_TIME_FIRST_WEEKDAY`.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn locale_first_weekday() -> Option<u32> {
    const WEEK_1STDAY: libc::nl_item = (libc::LC_TIME << 16) | 102;
    const FIRST_WEEKDAY: libc::nl_item = (libc::LC_TIME << 16) | 104;
    // SAFETY: called after i18n::init set the locale, on the main thread;
    // the first item is a word stored in the pointer, the second a pointer
    // to a byte, both owned by the C library.
    let (week1, first) = unsafe {
        let week1 = libc::nl_langinfo(WEEK_1STDAY) as usize as u32;
        let first = libc::nl_langinfo(FIRST_WEEKDAY);
        (week1, if first.is_null() { 0 } else { *first as u8 })
    };
    first_weekday_from(week1, first)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn locale_first_weekday() -> Option<u32> {
    None
}

/// [`locale_first_weekday`] from glibc's two values, or `None` for values
/// it does not use.
fn first_weekday_from(week1: u32, first: u8) -> Option<u32> {
    let base = match week1 {
        19971130 => 0,
        19971201 => 1,
        _ => return None,
    };
    (1..=7)
        .contains(&first)
        .then(|| (base + u32::from(first) - 1) % 7)
}

/// Now, as a timestamp. The demo's mail is dated in October 2025; a
/// showcase can set the clock it is read against with `TEGAMI_DEMO_NOW`
/// (Unix seconds).
pub(crate) fn now() -> i64 {
    static DEMO_NOW: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    let demo = DEMO_NOW.get_or_init(|| {
        std::env::var_os("TEGAMI_DEMO")?;
        std::env::var("TEGAMI_DEMO_NOW").ok()?.parse().ok()
    });
    if let Some(ts) = demo {
        return *ts;
    }
    glib::DateTime::now_local()
        .map(|d| d.to_unix())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// glibc's week-1 day and first weekday give the day weeks start on:
    /// Monday for France (Sunday-based, second day), Sunday for the United
    /// States, and nothing for values glibc does not use.
    #[test]
    fn first_weekday_follows_glibc() {
        assert_eq!(first_weekday_from(19971130, 2), Some(1));
        assert_eq!(first_weekday_from(19971130, 1), Some(0));
        assert_eq!(first_weekday_from(19971201, 1), Some(1));
        assert_eq!(first_weekday_from(19971130, 7), Some(6));
        assert_eq!(first_weekday_from(19971130, 0), None);
        assert_eq!(first_weekday_from(42, 2), None);
    }

    /// A weekday heading names the day, capitalised, and the seven differ.
    #[test]
    fn weekday_headings_name_the_day() {
        let names: Vec<String> = (0..7).map(weekday_heading).collect();
        for n in &names {
            assert!(n.chars().next().is_some_and(char::is_uppercase), "{n}");
        }
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), 7);
        // 30 November 2026 is a Monday.
        let monday = glib::DateTime::from_local(2026, 11, 30, 12, 0, 0.0).unwrap();
        assert_eq!(weekday(monday.to_unix()), 1);
    }

    /// A month heading is the month's name, capitalised, with its year only
    /// when asked.
    #[test]
    fn month_headings_name_the_month() {
        let plain = month_heading((2026, 11), false);
        let dated = month_heading((2025, 11), true);
        assert!(
            plain.chars().next().is_some_and(char::is_uppercase),
            "{plain}"
        );
        assert_eq!(dated, format!("{plain} 2025"));
    }

    /// An event's line says the weekday, and only shows a range when there
    /// is one to show. The wording is the locale's; the shape is not.
    #[test]
    fn an_events_span_reads_as_one_line() {
        // Nine in the morning, local, whatever zone the test runs in: the
        // arithmetic below then stays inside the day it started in.
        let day = glib::DateTime::from_unix_local(1_793_600_000).expect("a date");
        let start = glib::DateTime::new(
            &glib::TimeZone::local(),
            day.year(),
            day.month(),
            day.day_of_month(),
            9,
            0,
            0.0,
        )
        .expect("nine o'clock")
        .to_unix();

        let hour = event_span(start, start + 3600, false);
        assert!(hour.contains('–'), "a range within one day: {hour}");
        assert!(hour.contains('·'), "date and times are separated: {hour}");
        assert_eq!(hour.matches('·').count(), 1, "{hour}");

        // No end at all: the start, and no range that goes backwards.
        let point = event_span(start, 0, false);
        assert!(!point.contains('–'), "{point}");

        // All day: the date alone, even though the event runs to midnight.
        let day = event_span(start, start + 86_400, true);
        assert!(!day.contains('–'), "{day}");
        assert!(
            !day.contains('·'),
            "no time of day on an all-day event: {day}"
        );

        // Two days: both dates.
        let two = event_span(start, start + 2 * 86_400, true);
        assert!(two.contains('–'), "{two}");

        // Unreadable: nothing rather than a made-up date.
        assert_eq!(event_span(i64::MAX, i64::MAX, false), "");
    }

    #[test]
    fn the_locales_field_order_is_read_from_its_own_date() {
        // Whatever the separators, whichever number comes first wins.
        assert!(day_first_from_probe("25.12.2026"));
        assert!(day_first_from_probe("25/12/26"));
        assert!(!day_first_from_probe("12/25/2026"));
        assert!(!day_first_from_probe("2026-12-25"));
        // Nothing recognisable: keep Tegami Mail's own arrangement rather than guess.
        assert!(!day_first_from_probe(""));
        assert!(!day_first_from_probe("Freitag"));
    }

    #[test]
    fn a_year_first_locale_is_recognised() {
        assert!(year_first_from_probe("2026年12月25日"));
        assert!(year_first_from_probe("2026-12-25"));
        assert!(!year_first_from_probe("25.12.2026"));
        assert!(!year_first_from_probe("12/25/2026"));
        assert!(!year_first_from_probe(""));
    }

    #[test]
    fn the_clock_is_read_from_what_the_locale_writes_for_one_in_the_afternoon() {
        // 24-hour locales, whatever their separators.
        assert!(!ampm_from_probe("13:00:00"));
        assert!(!ampm_from_probe("13.00.00 Uhr"));
        // 12-hour ones.
        assert!(ampm_from_probe("1:00:00 PM"));
        assert!(ampm_from_probe("午後1:00:00"));
        // Nothing to go on: 24-hour, which is what the rest of the world uses.
        assert!(!ampm_from_probe(""));
    }

    #[test]
    fn a_timestamp_out_of_range_formats_to_nothing() {
        assert_eq!(time(i64::MIN), "");
        assert_eq!(day_month(i64::MIN), "");
        assert_eq!(day_month_year(i64::MIN), "");
        assert_eq!(date_time(i64::MIN), "");
    }
}
