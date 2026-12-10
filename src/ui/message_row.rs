//! One row of the message list. A `gtk::ListView` builds a screenful of
//! these and binds each to whichever message scrolls into view, so a row is
//! a plain widget tree filled synchronously on bind: a relm4 component's
//! update lands a frame later, and a recycled row would show the message it
//! held before for that frame.
//!
//! Also here: the list's model (`MessageModel`, which makes a row's item only
//! when the view asks for it), the swipe surface and the face lookups.

use std::collections::HashMap;
use std::rc::Rc;

use crate::config::ListColumn;
use crate::i18n::i18n;
use crate::models::Message;

mod build;
mod faces;
mod labels;
mod model;
mod palette;
mod refresh;
mod row;
mod shared;
mod swipe;

pub(crate) use labels::{chip_box, pill_chip, tag_menu_entries};
pub(crate) use model::{MessageModel, RowItem};
pub(crate) use shared::{
    factory, header_factory, make_spare_rows, RowLook, RowShared, SnoozedRows,
};
pub(crate) use swipe::SwipeSurface;
// The row diff and the swipe math are tested from the list's tests.
#[cfg(test)]
pub(crate) use model::{row_edits, section_starts, swap_wanted, RowEdit};
#[cfg(test)]
pub(crate) use swipe::swipe_progress_px;

#[derive(Debug, Clone, Copy)]
pub(crate) enum RowAction {
    Reply,
    ReplyAll,
    Forward,
    /// Open a copy of the message in the composer as a message of its own
    /// (#232) — same recipients, subject, body and files, nothing tying it
    /// to the original.
    EditAsNew,
    /// Open a template (#360) in the composer to change it: saving puts it
    /// back in the Templates folder.
    EditTemplate,
    ToggleStar,
    ToggleRead,
    Spam,
    /// The reverse, for a message in Junk (#168): tell the server it is
    /// wanted and put it back in the Inbox.
    NotSpam,
    Archive,
    Delete,
    /// Put a message from Trash or Junk back in its account's Inbox (#138).
    MoveToInbox,
    ViewSource,
    /// Save the message whole, as a .eml file (#398).
    SaveAsFile,
    AddContact,
    /// Start a new filter from the message's sender and subject.
    CreateFilter,
    /// A choice from the Snooze menu (#527).
    Snooze(crate::ui::later::SnoozeChoice),
}

/// A full swipe (#swipe): also `AdwSwipeable`'s reported `distance`, the px
/// one full drag (progress ±1.0) spans.
pub(super) const SWIPE_MAX: f64 = 120.0;

/// How far a thread member's node dot reaches past the start of the row's
/// content box (`.thread-node`: 8px wide, pulled 5px out by its negative
/// margin, plus a 2px masking ring), where it sits centred on the group's
/// rail. The last reply's rail stub reaches 2px the same way. The swipe
/// surface's clip leaves this much room on that side, or both come out cut
/// in half.
const THREAD_NODE_REACH: f32 = 8.0;
/// The single line's name columns, in pixels (#334): wide enough for most
/// names, and fixed so the columns after them line up.
const SENDER_COLUMN_PX: i32 = 160;
/// The tags' column on one line (#443): fixed like the names, so a row
/// without tags puts the columns after it where a row with them does.
const TAGS_COLUMN_PX: i32 = 90;
/// The star's and the paperclip's size on a single line.
const LINE_ICON_PX: i32 = 12;
/// The replied column's width: its two arrows and the gap between them.
pub(super) const REPLIED_PX: i32 = 2 * LINE_ICON_PX + 2;

/// The width a single-line column takes (#334) unless it narrows to fit:
/// negative for a date, which is as wide as its text.
pub(super) fn default_width(column: ListColumn) -> i32 {
    match column {
        ListColumn::Sender => SENDER_COLUMN_PX,
        ListColumn::Tags => TAGS_COLUMN_PX,
        _ => -1,
    }
}

/// Whether a column has a width of its own to fit: the sender, the tags
/// and the date, but not the subject, which takes the rest.
pub(super) fn resizable(column: ListColumn) -> bool {
    matches!(
        column,
        ListColumn::Sender | ListColumn::Tags | ListColumn::Date
    )
}

/// The width a column takes in `look`.
fn column_width(look: &RowLook, column: ListColumn) -> i32 {
    look.widths
        .get(&column)
        .copied()
        .unwrap_or_else(|| default_width(column))
}

/// Distance past which the indicator reads as "armed" (full color) — purely
/// a visual cue; `AdwSwipeTracker` makes the real commit decision on
/// release, factoring in velocity too.
pub(super) const SWIPE_ARM: f64 = 72.0;

/// The commit exit (#swipe): a released swipe that cleared `SWIPE_ARM` flies
/// the row off the side it was dragged to over this long, while the row's
/// Revealer closes its height over the same span — so the strip fills, the
/// message leaves, and the list shuts over the gap in one movement instead of
/// the row blinking out. Matches the Revealer's own transition duration.
const SWIPE_EXIT_MS: u32 = 200;
/// An action that leaves the row where it is (no Archive folder configured,
/// say) would strand it collapsed and off-screen, so the exit is put back
/// this long after the action if the row is still here.
const SWIPE_RESTORE_MS: u64 = 600;

/// Every member of each conversation, keyed by its head's (account, id) —
/// so a drag that starts on a conversation row carries the whole thread,
/// as its Delete does (#171).
pub(super) type ThreadDragKeys = HashMap<(u32, u32), Vec<(u32, u32, u32, u32)>>;

/// Where a message sits in the list: its account, folder and id. The id
/// alone is a UID, which only means something inside one folder (#317).
pub(crate) type Slot = (u32, u32, u32);

/// What a row says about its conversation, worked out by the list's rebuild.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RowMeta {
    /// Size of the conversation (thread heads only; 1 or 0 otherwise).
    pub(super) count: usize,
    /// The conversation key, on a row that stands for several messages.
    pub(super) key: Option<(u32, String)>,
    /// The newest member's sender, preview and time (thread heads only):
    /// the row speaks for the conversation's latest message.
    pub(super) from: Option<(String, String)>,
    pub(super) preview: Option<String>,
    pub(super) latest: Option<String>,
    /// When that newest member arrived, and its date header, for a short
    /// date on a one-line row (#334).
    pub(super) latest_at: Option<(i64, String)>,
    /// Any message of the conversation is unread / starred (heads only).
    pub(super) unread: bool,
    pub(super) starred: bool,
    /// The newest member here was replied to / forwarded (heads only): the
    /// row speaks for it, and the arrow says whether it has been answered.
    pub(super) answered: bool,
    pub(super) forwarded: bool,
    /// The conversation's tags, as (keywords, labels), gathered from every
    /// message of it this folder holds (heads only): a tag put on a reply
    /// shows on the row, as it does in the reader's header.
    pub(super) tags: Option<(Vec<String>, Vec<String>)>,
    /// The row's height is open. False only while a reply slides shut
    /// before it is taken out of the list.
    pub(super) revealed: bool,
    /// A reply just put in by opening its conversation: it slides open the
    /// first time it is shown instead of simply appearing.
    pub(super) appear: bool,
    /// The group the row heads, for asking the cache how big it is (#222).
    pub(super) group: Option<(u32, String)>,
    /// A head row past the list's window, described only as far as the
    /// conversation maps need, by this key: the rest is worked out when it
    /// comes on screen (a large folder holds tens of thousands).
    pub(super) pending: Option<(u32, String)>,
}

/// The date heading a row sits under while the list is grouped by date
/// (#435). `None` everywhere when it is not: one section, and no heading.
/// Calendar periods, not rolling ones (owner's decision, 2026-12-02): a
/// heading per day of this week, where the exact day matters most, then
/// last week and one heading per month, so the list stays short further
/// back (owner's decision, 2026-12-09).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DaySection {
    #[default]
    None,
    Today,
    Yesterday,
    /// An earlier day of this week, by its weekday, 0 for Sunday.
    Weekday(u32),
    LastWeek,
    EarlierThisMonth,
    /// An earlier month, as (year, month), and whether its year is this
    /// one, which then goes unsaid.
    Month((i32, u32), bool),
}

impl DaySection {
    /// The section `ts` falls in, given where the headings start
    /// ([`crate::datefmt::section_starts`]). Mail dated ahead of the clock
    /// counts as today's. Yesterday comes before this week, so on a Monday
    /// it is yesterday, not last week.
    pub(crate) fn of(ts: i64, starts: &crate::datefmt::SectionStarts) -> Self {
        if ts >= starts.today {
            return DaySection::Today;
        }
        if ts >= starts.yesterday {
            return DaySection::Yesterday;
        }
        if ts >= starts.this_week {
            return DaySection::Weekday(crate::datefmt::weekday(ts));
        }
        if ts >= starts.last_week {
            return DaySection::LastWeek;
        }
        let month = crate::datefmt::month_key(ts);
        if month == starts.month {
            DaySection::EarlierThisMonth
        } else {
            DaySection::Month(month, month.0 == starts.month.0)
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            DaySection::None => String::new(),
            DaySection::Today => i18n("Today"),
            DaySection::Yesterday => i18n("Yesterday"),
            DaySection::Weekday(day) => crate::datefmt::weekday_heading(day),
            DaySection::LastWeek => i18n("Last week"),
            DaySection::EarlierThisMonth => i18n("Earlier this month"),
            DaySection::Month(month, this_year) => crate::datefmt::month_heading(month, !this_year),
        }
    }
}

/// One row's worth of the list: the message and what the row says about it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowData {
    pub(super) msg: Rc<Message>,
    pub(super) meta: RowMeta,
    /// The date heading it sits under (#435): a conversation's replies share
    /// their head's.
    pub(super) section: DaySection,
}

impl RowData {
    pub(crate) fn slot(&self) -> Slot {
        (self.msg.account_id, self.msg.folder_id, self.msg.id)
    }
}

#[cfg(test)]
mod characterization_tests;
