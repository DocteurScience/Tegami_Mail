//! The demo mode's agenda (TEGAMI_DEMO): a few events around the moment the
//! demo runs, so screenshots show the section as mockups 53 and 54 do, with
//! one meeting under way.

use super::Occurrence;
use crate::models::InvitePerson;

const BLUE: &str = "#3584e4";
const GREEN: &str = "#2ec27e";
const ORANGE: &str = "#e66100";

fn person(name: &str, email: &str) -> InvitePerson {
    InvitePerson {
        name: name.into(),
        email: email.into(),
        status: "ACCEPTED".into(),
        rsvp: false,
        resource: false,
    }
}

/// The demo's events, placed from `now`: one under way, two later today,
/// one tomorrow morning and an all-day event the day after.
pub(crate) fn demo_events(now: i64) -> Vec<Occurrence> {
    let (today, _) = super::window(now);
    let day = 86_400;
    let at = |days: i64, hour: i64, minute: i64| today + days * day + hour * 3_600 + minute * 60;
    let mk = |summary: &str, start: i64, end: i64, all_day: bool, calendar: &str, color: &str| {
        Occurrence {
            uid: format!("demo-{summary}"),
            summary: summary.into(),
            location: String::new(),
            description: String::new(),
            start,
            end,
            all_day,
            calendar: calendar.into(),
            account: "jason@example.org".into(),
            color: color.into(),
            organizer: None,
            attendees: Vec::new(),
        }
    };
    let quarter = now - now.rem_euclid(900);
    let mut review = mk(
        "Design review",
        quarter + 4 * 3_600,
        quarter + 5 * 3_600 + 1_800,
        false,
        "Work",
        BLUE,
    );
    review.location = "Lovelace room, 2nd floor".into();
    review.description =
        "Walk through the new mockups; the presentation moves to the afternoon.".into();
    review.organizer = Some(person("Camille Moreau", "camille@example.org"));
    review.attendees = vec![
        person("Camille Moreau", "camille@example.org"),
        person("Julien Perrin", "julien@example.org"),
        person("Jason M.", "jason@example.org"),
        person("Sophie Laurent", "sophie@example.org"),
        person("Nicolas Bernard", "nicolas@example.org"),
    ];
    vec![
        mk(
            "Team stand-up",
            quarter - 900,
            quarter + 1_800,
            false,
            "Work",
            GREEN,
        ),
        review,
        mk(
            "Call with Julien Perrin",
            quarter + 7 * 3_600,
            quarter + 7 * 3_600 + 1_800,
            false,
            "Work",
            BLUE,
        ),
        mk(
            "Dentist",
            at(1, 9, 0),
            at(1, 9, 45),
            false,
            "Personal",
            ORANGE,
        ),
        mk(
            "Linux meetup",
            at(2, 0, 0),
            at(3, 0, 0),
            true,
            "Personal",
            GREEN,
        ),
    ]
}

/// The demo's calendars an invitation can go to: the personal one and a
/// work account's.
pub(crate) fn demo_calendars() -> Vec<super::store::CalendarChoice> {
    use super::store::CalendarChoice;
    vec![
        CalendarChoice {
            uid: "system-calendar".into(),
            name: crate::i18n::i18n("Personal"),
            account: crate::i18n::i18n("On this computer"),
        },
        CalendarChoice {
            uid: "demo-work".into(),
            name: "Work".into(),
            account: "jason@example.org".into(),
        },
    ]
}
