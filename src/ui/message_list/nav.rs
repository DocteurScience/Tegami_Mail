//! The selection and the keyboard: positions, the cursor, focus, and
//! stepping through conversations.

use super::layout::hold_top;
use super::threading::thread_slot;
use super::types::{MessageListInput, MessageListOutput, SelectionProbe};
use super::MessageList;
use crate::ui::message_row::Slot;
use adw::prelude::*;
use relm4::prelude::*;

impl MessageList {
    pub(crate) fn selection_probe(&self) -> SelectionProbe {
        SelectionProbe {
            selection: self.shared.selection.clone(),
            model: self.shared.model.clone(),
        }
    }

    /// The row the keyboard is on, if it is on one.
    pub(super) fn cursor_position(&self) -> Option<usize> {
        self.shared
            .bound_rows()
            .into_iter()
            .find(|r| r.has_focus_within())
            .and_then(|r| r.position())
    }

    /// The selected rows' positions, in list order.
    pub(super) fn selected_positions(&self) -> Vec<usize> {
        let set = self.shared.selection.selection();
        match gtk::BitsetIter::init_first(&set) {
            Some((iter, first)) => std::iter::once(first)
                .chain(iter)
                .map(|p| p as usize)
                .collect(),
            None => Vec::new(),
        }
    }

    pub(super) fn keys_at(&self, positions: &[usize]) -> Vec<(u32, u32)> {
        positions
            .iter()
            .filter_map(|&p| self.shown.get(p).map(|m| (m.account_id, m.id)))
            .collect()
    }

    pub(super) fn slots_at(&self, positions: &[usize]) -> Vec<Slot> {
        positions
            .iter()
            .filter_map(|&p| self.shown.get(p).map(|m| thread_slot(m)))
            .collect()
    }

    /// Select exactly these rows, telling GTK only if that changes anything.
    pub(super) fn select_positions(&self, positions: &[usize]) {
        let mut wanted: Vec<usize> = positions
            .iter()
            .copied()
            .filter(|&p| p < self.shown.len())
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted == self.selected_positions() {
            return;
        }
        let set = gtk::Bitset::new_empty();
        for p in &wanted {
            set.add(*p as u32);
        }
        let mask = gtk::Bitset::new_range(0, self.shown.len() as u32);
        self.shared.selection.set_selection(&set, &mask);
    }

    /// Select row `idx` and put the keyboard focus on it.
    ///
    /// Focus matters after a removal: GTK would otherwise pick a fallback of
    /// its own, which can be the top of the list — and moving focus scrolls
    /// the viewport with it, so the list appears to jump away from where the
    /// user was working (#19). Taking focus deliberately also means the
    /// single-key shortcuts carry on from the row that is now selected.
    pub(super) fn select_and_focus(&self, idx: usize) {
        if idx < self.shown.len() {
            self.shared.selection.select_item(idx as u32, false);
            self.focus_row(idx);
        }
    }

    /// Bring row `idx` into view and give it the keyboard. Scrolling with
    /// FOCUS only moves the list's own focus item; the keyboard follows it
    /// only when the list already has it.
    pub(super) fn focus_row(&self, idx: usize) {
        if idx < self.shown.len() {
            self.list_view
                .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
            self.reveal_first_heading(idx);
            self.list_view.grab_focus();
        }
    }

    /// A `scroll_to` the first row lines it up with the top, leaving the
    /// date heading over it out of sight (#435): the list goes back to its
    /// very top once laid out.
    pub(super) fn reveal_first_heading(&self, idx: usize) {
        if let (0, true, Some(s)) = (idx, self.day_headings, &self.scroller) {
            hold_top(&s.vadjustment(), &self.shared);
        }
    }

    /// End Gmail's checking (#392): the row now selected, if it is one, opens.
    pub(super) fn stop_checking(&mut self, sender: &ComponentSender<Self>) {
        if std::mem::take(&mut self.checking) {
            let _ = sender.output(MessageListOutput::Checked(None));
            // Told even when GTK's selection stays as it was: a lone checked
            // row is selected already, and opening it changes nothing there.
            sender.input(MessageListInput::SelectionChanged);
        }
    }

    /// The row `delta` conversations away from `from`, clamped to the list,
    /// as Gmail's j and k move between conversations (#392): every row is
    /// one. From no row, the first step lands on the top or the bottom one.
    pub(super) fn conversation_step(&self, from: Option<usize>, delta: i32) -> usize {
        let last = self.shown.len().saturating_sub(1) as i64;
        match from.filter(|&p| p as i64 <= last) {
            None if delta > 0 => 0,
            None => last as usize,
            Some(pos) => (pos as i64 + i64::from(delta)).clamp(0, last) as usize,
        }
    }

    /// [`Self::advance_index`], and the direction back to down: a
    /// shortcut's "up" steers the one removal it came with.
    pub(super) fn spend_direction(&mut self, idx: usize) -> usize {
        let next = self.advance_index(idx);
        self.nav_direction = 1;
        next
    }

    /// Where deletion advances to, once the row at `idx` is gone; see
    /// [`next_after_removal`].
    pub(super) fn advance_index(&self, idx: usize) -> usize {
        next_after_removal(idx, self.shown.len(), self.nav_direction)
    }

    /// Put keyboard focus on row `idx` without touching selection — the
    /// counterpart to `select_and_focus` for a row that wasn't the one being
    /// viewed. Used when a removed row held focus but wasn't the viewed
    /// message (e.g. deleted via its own row action while browsing further
    /// down the list).
    pub(super) fn focus_only(&self, idx: usize) {
        self.focus_row(idx);
        self.hide_focus_ring();
    }

    /// Drop the window's focus-visible flag after a *programmatic* focus grab:
    /// the reclaimed row keeps keyboard focus (arrow keys resume from it), but
    /// no accent focus ring appears around a row the user never navigated to.
    /// The next real key press turns the ring back on, as normal.
    pub(super) fn hide_focus_ring(&self) {
        if let Some(win) = self
            .list_view
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok())
        {
            win.set_focus_visible(false);
        }
    }

    /// Re-apply the whole selection (the viewed message plus any multi-selected
    /// rows) so it persists across rebuilds — background syncs included — until
    /// the user clicks away.
    pub(super) fn select_current(&self) {
        let positions: Vec<usize> = self
            .selected_ids
            .iter()
            .filter_map(|key| self.shown.iter().position(|m| (m.account_id, m.id) == *key))
            .collect();
        self.select_positions(&positions);
    }
}

/// The row to go on to once the row at `idx` has gone and `len` are left:
/// the one that took its place, the one above it when `direction` says up,
/// and the last row when the removed one was the last.
pub(super) fn next_after_removal(idx: usize, len: usize, direction: i32) -> usize {
    let next = if direction < 0 {
        idx.saturating_sub(1)
    } else {
        idx
    };
    next.min(len.saturating_sub(1))
}

#[cfg(test)]
mod removal_tests {
    use super::next_after_removal;

    #[test]
    fn removal_goes_on_to_the_row_below() {
        assert_eq!(next_after_removal(3, 10, 1), 3);
        assert_eq!(next_after_removal(9, 9, 1), 8);
        assert_eq!(next_after_removal(0, 0, 1), 0);
    }

    #[test]
    fn a_shortcut_going_up_takes_the_row_above() {
        assert_eq!(next_after_removal(3, 10, -1), 2);
        assert_eq!(next_after_removal(0, 10, -1), 0);
    }
}
