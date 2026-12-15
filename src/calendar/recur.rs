//! Repeating events: which days an `RRULE` (RFC 5545 §3.3.10) lands on.
//!
//! Evolution Data Server hands out a repeating event as one master object
//! with its rule; turning the rule into occurrences is the client's job
//! (libecal does it with libical, which a Rust client does not have). The
//! agenda only needs the next few days, so this covers what calendars
//! actually write: the four common frequencies, `INTERVAL`, `COUNT`,
//! `UNTIL`, `BYDAY` with or without an ordinal ("2TU", "-1FR"),
//! `BYMONTHDAY`, `BYMONTH`, `BYSETPOS` (Outlook's "last weekday of the
//! month") and `WKST`. A rule that leans on anything else (`BYYEARDAY`,
//! `BYWEEKNO`, a time-of-day part, a frequency under a day) is shown by its
//! first occurrence only, rather than guessed at.
//!
//! Days only: an occurrence keeps the clock reading of the event's start,
//! and the caller places that reading in the event's zone.

use chrono::{Datelike, Duration, NaiveDate, Weekday};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// A parsed `RRULE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    freq: Freq,
    interval: u32,
    pub(crate) count: Option<u32>,
    /// `UNTIL` as written; the caller resolves it, since it may be UTC.
    pub(crate) until: Option<String>,
    by_day: Vec<(Option<i32>, Weekday)>,
    by_month_day: Vec<i32>,
    by_month: Vec<u32>,
    by_set_pos: Vec<i32>,
    week_start: Weekday,
    /// Holds a part this module does not follow: first occurrence only.
    unsupported: bool,
}

/// Read an `RRULE` value ("FREQ=WEEKLY;BYDAY=MO,WE"); `None` when it names
/// no frequency at all.
pub(crate) fn parse(rrule: &str) -> Option<Rule> {
    let mut rule = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        by_month_day: Vec::new(),
        by_month: Vec::new(),
        by_set_pos: Vec::new(),
        week_start: Weekday::Mon,
        unsupported: false,
    };
    let mut freq = None;
    for part in rrule.trim().trim_start_matches("RRULE:").split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let ints = || {
            value
                .split(',')
                .filter_map(|v| v.trim().parse::<i32>().ok())
                .collect::<Vec<_>>()
        };
        match key.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match value.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => {
                        rule.unsupported = true;
                        Freq::Daily
                    }
                })
            }
            "INTERVAL" => rule.interval = value.parse().unwrap_or(1).max(1),
            "COUNT" => rule.count = value.parse().ok(),
            "UNTIL" => rule.until = Some(value.to_string()),
            "BYDAY" => {
                for d in value.split(',') {
                    match by_day(d.trim()) {
                        Some(entry) => rule.by_day.push(entry),
                        None => rule.unsupported = true,
                    }
                }
            }
            "BYMONTHDAY" => rule.by_month_day = ints(),
            "BYMONTH" => {
                rule.by_month = ints()
                    .into_iter()
                    .filter_map(|m| u32::try_from(m).ok())
                    .collect()
            }
            "BYSETPOS" => rule.by_set_pos = ints(),
            "WKST" => rule.week_start = weekday(value).unwrap_or(Weekday::Mon),
            _ => rule.unsupported = true,
        }
    }
    rule.freq = freq?;
    Some(rule)
}

/// "MO", "2TU", "-1FR".
fn by_day(text: &str) -> Option<(Option<i32>, Weekday)> {
    let split = text.len().checked_sub(2)?;
    let (ord, day) = text.split_at(split);
    let ord = match ord.trim_start_matches('+') {
        "" => None,
        n => Some(n.parse::<i32>().ok().filter(|n| *n != 0)?),
    };
    Some((ord, weekday(day)?))
}

fn weekday(text: &str) -> Option<Weekday> {
    Some(match text.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

/// The periods walked before giving up on a rule that never reaches the
/// window: daily since well before any calendar the agenda will meet.
const MAX_PERIODS: u32 = 40_000;

/// The days `rule` lands on from `start` (the event's first day, always an
/// occurrence) up to and including `last`, in order. `until` is the rule's
/// `UNTIL` already brought to the event's own calendar.
pub(crate) fn days(
    rule: &Rule,
    start: NaiveDate,
    until: Option<NaiveDate>,
    last: NaiveDate,
) -> Vec<NaiveDate> {
    let mut out = vec![start];
    if rule.unsupported {
        return out.into_iter().filter(|d| *d <= last).collect();
    }
    let stop = until.map_or(last, |u| u.min(last));
    let mut produced: u32 = 1;
    let full = |produced: u32| rule.count.is_some_and(|c| produced >= c);
    'periods: for period in 0..MAX_PERIODS {
        let Some((candidates, period_start)) = candidates(rule, start, period) else {
            break;
        };
        if period_start > stop {
            break;
        }
        for day in candidates {
            if day <= start {
                continue;
            }
            if day > stop || full(produced) {
                break 'periods;
            }
            out.push(day);
            produced += 1;
        }
        if full(produced) {
            break;
        }
    }
    out.retain(|d| *d <= last);
    out
}

/// The days of the `period`-th period after the start's own, and that
/// period's first day; `None` once the calendar runs out.
fn candidates(rule: &Rule, start: NaiveDate, period: u32) -> Option<(Vec<NaiveDate>, NaiveDate)> {
    let step = i64::from(period) * i64::from(rule.interval);
    let mut days: Vec<NaiveDate> = match rule.freq {
        Freq::Daily => {
            let day = start.checked_add_signed(Duration::days(step))?;
            let keep = (rule.by_month.is_empty() || rule.by_month.contains(&day.month()))
                && (rule.by_month_day.is_empty() || month_day_matches(&rule.by_month_day, day))
                && (rule.by_day.is_empty() || rule.by_day.iter().any(|(_, w)| *w == day.weekday()));
            return Some((if keep { vec![day] } else { Vec::new() }, day));
        }
        Freq::Weekly => {
            let back = (7 + start.weekday().num_days_from_monday()
                - rule.week_start.num_days_from_monday())
                % 7;
            let first = start
                .checked_sub_signed(Duration::days(i64::from(back)))?
                .checked_add_signed(Duration::weeks(step))?;
            let wanted: Vec<Weekday> = if rule.by_day.is_empty() {
                vec![start.weekday()]
            } else {
                rule.by_day.iter().map(|(_, w)| *w).collect()
            };
            let days: Vec<NaiveDate> = (0..7)
                .filter_map(|i| first.checked_add_signed(Duration::days(i)))
                .filter(|d| wanted.contains(&d.weekday()))
                .filter(|d| rule.by_month.is_empty() || rule.by_month.contains(&d.month()))
                .collect();
            return Some((set_pos(rule, days), first));
        }
        Freq::Monthly => {
            let months = i64::from(start.month0()) + step;
            let year = start.year() + i32::try_from(months / 12).ok()?;
            let month = u32::try_from(months % 12).ok()? + 1;
            let first = NaiveDate::from_ymd_opt(year, month, 1)?;
            if !rule.by_month.is_empty() && !rule.by_month.contains(&month) {
                return Some((Vec::new(), first));
            }
            return Some((
                set_pos(rule, in_month(rule, year, month, start.day())),
                first,
            ));
        }
        Freq::Yearly => {
            let year = start.year() + i32::try_from(step).ok()?;
            let months: Vec<u32> = if rule.by_month.is_empty() {
                vec![start.month()]
            } else {
                rule.by_month.clone()
            };
            months
                .into_iter()
                .flat_map(|m| in_month(rule, year, m, start.day()))
                .collect()
        }
    };
    days.sort();
    days.dedup();
    let first = NaiveDate::from_ymd_opt(start.year() + i32::try_from(step).ok()?, 1, 1)?;
    Some((set_pos(rule, days), first))
}

/// The days of one month the rule picks: its `BYMONTHDAY`s, its `BYDAY`s
/// (every such weekday, or the n-th from either end), or the start's own
/// day of the month, which a short month skips.
fn in_month(rule: &Rule, year: i32, month: u32, start_day: u32) -> Vec<NaiveDate> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Vec::new();
    };
    let all: Vec<NaiveDate> = first
        .iter_days()
        .take_while(|d| d.month() == month)
        .collect();
    let mut days: Vec<NaiveDate> = if !rule.by_month_day.is_empty() {
        all.iter()
            .copied()
            .filter(|d| month_day_matches(&rule.by_month_day, *d))
            .filter(|d| {
                rule.by_day.is_empty() || rule.by_day.iter().any(|(_, w)| *w == d.weekday())
            })
            .collect()
    } else if !rule.by_day.is_empty() {
        let mut picked = Vec::new();
        for (ord, wd) in &rule.by_day {
            let same: Vec<NaiveDate> = all.iter().copied().filter(|d| d.weekday() == *wd).collect();
            match ord {
                None => picked.extend(same),
                Some(n) if *n > 0 => picked.extend(same.get(*n as usize - 1).copied()),
                Some(n) => {
                    let back = n.unsigned_abs() as usize;
                    if back <= same.len() {
                        picked.push(same[same.len() - back]);
                    }
                }
            }
        }
        picked
    } else {
        NaiveDate::from_ymd_opt(year, month, start_day)
            .into_iter()
            .collect()
    };
    days.sort();
    days.dedup();
    days
}

/// `BYMONTHDAY` counts from the month's end when negative (-1 the last day).
fn month_day_matches(wanted: &[i32], day: NaiveDate) -> bool {
    let len = days_in_month(day.year(), day.month()) as i32;
    let d = day.day() as i32;
    wanted
        .iter()
        .any(|w| *w == d || (*w < 0 && len + 1 + *w == d))
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|n| n.pred_opt()).map_or(31, |d| d.day())
}

/// `BYSETPOS`: the n-th of a period's days (from the end when negative).
fn set_pos(rule: &Rule, mut days: Vec<NaiveDate>) -> Vec<NaiveDate> {
    days.sort();
    days.dedup();
    if rule.by_set_pos.is_empty() {
        return days;
    }
    let len = days.len() as i32;
    let mut out: Vec<NaiveDate> = rule
        .by_set_pos
        .iter()
        .filter_map(|p| {
            let i = if *p > 0 { p - 1 } else { len + p };
            usize::try_from(i).ok().and_then(|i| days.get(i)).copied()
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn run(rrule: &str, start: NaiveDate, last: NaiveDate) -> Vec<NaiveDate> {
        let rule = parse(rrule).unwrap();
        let until = rule.until.as_deref().and_then(|u| {
            let s = crate::mail::invite::Stamp::parse(u)?;
            NaiveDate::from_ymd_opt(s.y, s.mo as u32, s.d as u32)
        });
        days(&rule, start, until, last)
    }

    #[test]
    fn a_weekly_meeting_on_two_days() {
        // Thursday 1 October 2026, Mondays and Thursdays.
        assert_eq!(
            run("FREQ=WEEKLY;BYDAY=MO,TH", d(2026, 10, 1), d(2026, 10, 12)),
            vec![
                d(2026, 10, 1),
                d(2026, 10, 5),
                d(2026, 10, 8),
                d(2026, 10, 12)
            ]
        );
    }

    #[test]
    fn every_other_week_counts_from_the_first() {
        assert_eq!(
            run("FREQ=WEEKLY;INTERVAL=2", d(2026, 10, 1), d(2026, 10, 31)),
            vec![d(2026, 10, 1), d(2026, 10, 15), d(2026, 10, 29)]
        );
    }

    #[test]
    fn count_and_until_end_the_series() {
        assert_eq!(
            run("FREQ=DAILY;COUNT=3", d(2026, 10, 1), d(2026, 10, 31)),
            vec![d(2026, 10, 1), d(2026, 10, 2), d(2026, 10, 3)]
        );
        assert_eq!(
            run(
                "FREQ=DAILY;UNTIL=20261003T080000Z",
                d(2026, 10, 1),
                d(2026, 10, 31)
            ),
            vec![d(2026, 10, 1), d(2026, 10, 2), d(2026, 10, 3)]
        );
    }

    #[test]
    fn the_second_tuesday_and_the_last_friday() {
        assert_eq!(
            run("FREQ=MONTHLY;BYDAY=2TU", d(2026, 10, 13), d(2026, 12, 31)),
            vec![d(2026, 10, 13), d(2026, 11, 10), d(2026, 12, 8)]
        );
        assert_eq!(
            run("FREQ=MONTHLY;BYDAY=-1FR", d(2026, 10, 30), d(2026, 12, 31)),
            vec![d(2026, 10, 30), d(2026, 11, 27), d(2026, 12, 25)]
        );
    }

    #[test]
    fn outlooks_last_weekday_of_the_month() {
        assert_eq!(
            run(
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
                d(2026, 10, 30),
                d(2026, 12, 31)
            ),
            vec![d(2026, 10, 30), d(2026, 11, 30), d(2026, 12, 31)]
        );
    }

    #[test]
    fn the_31st_skips_short_months_and_birthdays_come_yearly() {
        assert_eq!(
            run("FREQ=MONTHLY", d(2026, 10, 31), d(2027, 1, 31)),
            vec![d(2026, 10, 31), d(2026, 12, 31), d(2027, 1, 31)]
        );
        assert_eq!(
            run("FREQ=YEARLY", d(1990, 11, 2), d(2026, 11, 5)).last(),
            Some(&d(2026, 11, 2))
        );
    }

    #[test]
    fn a_rule_not_followed_keeps_its_first_occurrence() {
        assert_eq!(
            run("FREQ=YEARLY;BYWEEKNO=20", d(2026, 5, 11), d(2027, 12, 31)),
            vec![d(2026, 5, 11)]
        );
        assert!(parse("BYDAY=MO").is_none());
    }
}
