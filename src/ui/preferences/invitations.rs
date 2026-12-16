//! Settings → Messages → Invitations: the calendar an accepted invitation
//! is written in (docs/DESIGN.md, "Agenda").

use super::rows::middle_ellipsize;
use super::*;

/// The Invitations group, or nothing when there is no calendar to write in
/// (no Evolution Data Server): the reader then hands invitations to the
/// calendar application, as before, and there is nothing to choose.
///
/// The first choice, Automatic, is the default: the calendar of the account
/// the invitation came to, else Personal (`calendar::store::pick`).
pub(super) fn group(
    init: &PrefInit,
    sender: &ComponentSender<Preferences>,
) -> Option<adw::PreferencesGroup> {
    if init.calendars.is_empty() {
        return None;
    }
    let group = adw::PreferencesGroup::new();
    group.set_title(&i18n("Invitations"));
    let row = adw::ComboRow::new();
    row.set_title(&i18n("Add accepted invitations to"));
    row.set_subtitle(&i18n(
        "Automatic uses the calendar of the account that received it.",
    ));
    let mut labels = vec![i18n("Automatic")];
    labels.extend(init.calendars.iter().map(|c| {
        i18n_f(
            "{calendar} ({account})",
            &[("calendar", &c.name), ("account", &c.account)],
        )
    }));
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&refs)));
    let selected = init
        .calendars
        .iter()
        .position(|c| c.uid == init.invite_calendar)
        .map_or(0, |i| i + 1);
    row.set_selected(selected as u32);
    middle_ellipsize(&row);
    let uids: Vec<String> = init.calendars.iter().map(|c| c.uid.clone()).collect();
    let sender = sender.clone();
    row.connect_selected_notify(move |row| {
        let uid = match row.selected() {
            0 => String::new(),
            i => uids.get(i as usize - 1).cloned().unwrap_or_default(),
        };
        let _ = sender.output(PrefOutput::SetInviteCalendar(uid));
    });
    group.add(&row);
    Some(group)
}
