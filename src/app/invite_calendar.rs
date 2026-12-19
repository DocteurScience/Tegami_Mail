//! Invitations and the reader's calendars (docs/DESIGN.md, "Agenda"):
//! where a meeting already is, and writing it there when it is accepted,
//! updated or called off. The answer to the organizer is `invites`'s; this
//! is the other half, which Evolution Data Server makes possible. Without
//! it (no calendar to write in), the banner hands the meeting to the
//! calendar application as before.

use std::collections::HashMap;

use relm4::prelude::*;

use crate::calendar::store::{self, Place};
use crate::i18n::i18n_f;
use crate::models::{Invite, Message, Rsvp};
use crate::ui::message_view::MessageViewInput;
use crate::ui::message_window::MessageWindowInput;

use super::model::AppModel;
use super::msg::AppMsg;

/// What a write to a calendar did, for the notice that says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalendarWrite {
    Added,
    Updated,
    Removed,
}

impl AppModel {
    /// The calendars an invitation can go to, as just read (at start, every
    /// few minutes, each time the window comes back). The same list again
    /// changes nothing. A new one may hold or have lost a meeting: every
    /// invitation asked about is looked up again, the banners keeping what
    /// they show until the answer. Clearing what was known instead left
    /// each banner open offering "Add to calendar" for a meeting already
    /// there, until the message was opened again.
    pub(super) fn set_calendars(&mut self, calendars: Vec<store::CalendarChoice>) {
        if calendars == self.calendars {
            return;
        }
        self.calendars = calendars;
        if self.calendars.is_empty() {
            // Evolution Data Server gone: nothing is known to be anywhere.
            self.invite_places.clear();
        }
        let asked: Vec<String> = self.invite_asked.iter().cloned().collect();
        for uid in asked {
            self.look_up_invite(&uid, true);
        }
        self.send_invite_places();
    }

    /// Tell the readers where each meeting looked up is, and whether there
    /// is a calendar to write in at all.
    pub(super) fn send_invite_places(&self) {
        let places: HashMap<String, Option<Place>> = self.invite_places.clone();
        let ready = !self.calendars.is_empty();
        self.message_view.emit(MessageViewInput::SetInvitePlaces {
            places: places.clone(),
            ready,
        });
        self.popouts_emit(|| MessageWindowInput::SetInvitePlaces {
            places: places.clone(),
            ready,
        });
    }

    /// Find out, off the main thread, which calendar holds the meeting
    /// `uid`, once (`again` after a write, keeping what the banner shows
    /// until the answer): the banner then says so, and offers an update or
    /// a removal rather than a second copy.
    pub(super) fn look_up_invite(&mut self, uid: &str, again: bool) {
        if uid.is_empty() {
            return;
        }
        // Remembered even before the calendars are read: they are looked
        // in once they are (`set_calendars`).
        self.invite_asked.insert(uid.to_string());
        if self.calendars.is_empty()
            || (!again && self.invite_places.contains_key(uid))
            || !self.invite_lookups.insert(uid.to_string())
        {
            return;
        }
        let uid = uid.to_string();
        let sender = self.self_sender.clone();
        if super::demo::demo_mode() {
            // The demo has no calendars to look in: what it filed itself
            // (see `write_invite`) stays where it was put.
            let place = self.invite_places.get(&uid).cloned().flatten();
            let _ = sender.send(AppMsg::InvitePlaceFound(uid, place.map(Box::new)));
            return;
        }
        std::thread::spawn(move || {
            let place = store::find(&uid).unwrap_or_else(|e| {
                tracing::debug!("invitation lookup: {e}");
                None
            });
            let _ = sender.send(AppMsg::InvitePlaceFound(uid, place.map(Box::new)));
        });
    }

    /// Write the meeting in a calendar after an answer: accepted or maybe,
    /// it is added (or updated where it already is) with that answer;
    /// declined, the copy already there takes the answer, and Evolution
    /// Data Server keeps it as declined or drops it, as its setting says.
    /// A declined meeting that is in no calendar stays out of them.
    pub(super) fn file_answer(&mut self, message: &Message, invite: &Invite, rsvp: Rsvp) {
        if self.calendars.is_empty() || invite.ics.is_empty() {
            return;
        }
        let place = self.invite_places.get(&invite.uid).cloned().flatten();
        if rsvp == Rsvp::Declined && place.is_none() {
            return;
        }
        self.write_invite(message, invite, Some(rsvp.partstat()), "REQUEST", place);
    }

    /// The banner's Add to calendar, Update in calendar and Remove from
    /// calendar. Add without a calendar to write in opens the meeting in
    /// the calendar application instead (`open_invite_in_calendar`).
    pub(super) fn calendar_action(
        &mut self,
        message: &Message,
        invite: &Invite,
        action: crate::ui::message_view::InviteAction,
    ) {
        use crate::ui::message_view::InviteAction;
        let place = self.invite_places.get(&invite.uid).cloned().flatten();
        let mine = self.addresses_of(message.account_id);
        // The answer the reader has given, which an update keeps.
        let answer = self
            .invite_answers
            .iter()
            .find(|a| a.key == invite.key())
            .map(|a| a.status.clone())
            .or_else(|| {
                place
                    .as_ref()
                    .and_then(|p| p.event.me(&mine).map(|me| me.status.clone()))
            });
        match action {
            InviteAction::RemoveFromCalendar => {
                if place.is_some() {
                    self.write_invite(message, invite, None, "CANCEL", place);
                }
            }
            InviteAction::UpdateInCalendar | InviteAction::AddToCalendar => {
                self.write_invite(message, invite, answer.as_deref(), "REQUEST", place);
            }
            InviteAction::Answer(_) => {}
        }
    }

    /// Hand the meeting to its calendar — the one it is in, else the one
    /// chosen for invitations — off the main thread, and say how it went.
    fn write_invite(
        &mut self,
        message: &Message,
        invite: &Invite,
        partstat: Option<&str>,
        method: &'static str,
        place: Option<Place>,
    ) {
        let mine = self.addresses_of(message.account_id);
        let (calendar, name) = match &place {
            Some(p) => (p.calendar.clone(), p.name.clone()),
            None => match store::pick(&self.invite_calendar, &mine, &self.calendars) {
                Some(c) => (c.uid.clone(), c.name.clone()),
                None => return,
            },
        };
        let what = match (method, &place) {
            ("CANCEL", _) => CalendarWrite::Removed,
            (_, Some(_)) => CalendarWrite::Updated,
            (_, None) => CalendarWrite::Added,
        };
        let ics = crate::mail::invite::calendar_copy(&invite.ics, &mine, partstat, method);
        let uid = invite.uid.clone();
        let sender = self.self_sender.clone();
        if super::demo::demo_mode() {
            let filed = (method != "CANCEL")
                .then(|| crate::calendar::store::read_back(&ics))
                .flatten()
                .map(|event| Place {
                    calendar,
                    name: name.clone(),
                    event,
                });
            self.invite_places.insert(uid.clone(), filed);
            let _ = sender.send(AppMsg::InviteWritten {
                uid,
                calendar: name,
                what,
                error: None,
            });
            return;
        }
        std::thread::spawn(move || {
            let error = store::receive(&calendar, &ics).err();
            let _ = sender.send(AppMsg::InviteWritten {
                uid,
                calendar: name,
                what,
                error,
            });
        });
    }

    /// The addresses `account_id` answers to (see `identities_map`).
    fn addresses_of(&self, account_id: u32) -> Vec<String> {
        self.identities_map()
            .remove(&account_id)
            .unwrap_or_default()
    }

    /// The messages the router sends here (see `AppModel::route`).
    pub(super) fn on_invite_calendar(&mut self, msg: AppMsg) {
        match msg {
            AppMsg::InvitePlaceFound(uid, place) => {
                self.invite_lookups.remove(&uid);
                self.invite_places.insert(uid, place.map(|p| *p));
                self.send_invite_places();
            }
            AppMsg::InviteWritten {
                uid,
                calendar,
                what,
                error,
            } => {
                match error {
                    None => self.notice(match what {
                        CalendarWrite::Added => i18n_f(
                            "Added to your calendar {calendar}.",
                            &[("calendar", &calendar)],
                        ),
                        CalendarWrite::Updated => i18n_f(
                            "Updated in your calendar {calendar}.",
                            &[("calendar", &calendar)],
                        ),
                        CalendarWrite::Removed => i18n_f(
                            "Removed from your calendar {calendar}.",
                            &[("calendar", &calendar)],
                        ),
                    }),
                    Some(e) => {
                        tracing::warn!("invitation not written in {calendar}: {e}");
                        self.notice_error(i18n_f(
                            "The calendar {calendar} could not be changed: {error}",
                            &[("calendar", &calendar), ("error", &e)],
                        ));
                    }
                }
                // Where the meeting is now, for the banner.
                self.look_up_invite(&uid, true);
            }
            _ => unreachable!("not routed to on_invite_calendar"),
        }
    }
}
