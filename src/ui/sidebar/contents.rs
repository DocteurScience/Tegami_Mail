//! What the app hands the sidebar: its contents (a rebuild), unread counts
//! and the small states of the outbox, attachments, busy and offline rows.

use super::*;

impl Sidebar {
    /// `msg` is the `SetContents` the router hands over whole: its nineteen
    /// fields are the sidebar's contents and configuration.
    pub(super) fn on_set_contents(
        &mut self,
        msg: SidebarInput,
        widgets: &SidebarWidgets,
        sender: ComponentSender<Self>,
    ) {
        let SidebarInput::SetContents {
            mut sections,
            favorite_folders,
            tags,
            smart_folders,
        } = msg
        else {
            // Only SetContents is routed here.
            return;
        };
        // Order each account's folders essential-first, then custom, so
        // the essential/custom split lines up with row indices (the main
        // list holds indices 0..E, the custom list E..), each part in
        // the user's own order where they set one.
        for s in &mut sections {
            s.folders = order_folders(
                std::mem::take(&mut s.folders),
                &s.folder_order,
                s.folder_sort,
            );
        }
        // The same contents again (accounts reconnecting, folders listed
        // anew, a refresh): only the counts may differ, and they change in
        // place. A rebuild would swap every row under the pointer, dropping
        // its hover and showing the freeze-frame for a moment.
        let key = contents_key(&sections, &favorite_folders, &tags, &smart_folders);
        if self.built_contents.as_deref() == Some(key.as_str()) {
            self.on_set_unread(unread_of(&sections, &favorite_folders));
            return;
        }
        self.built_contents = Some(key);
        // Seed the tree's collapsed nodes from the persisted state;
        // later chevron clicks flip the local copy.
        self.tree_collapsed = sections
            .iter()
            .map(|s| (s.account.id, s.tree_collapsed.iter().cloned().collect()))
            .collect();
        self.sections = sections;
        self.favorite_folders = favorite_folders;
        self.tags = tags;
        self.smart_folders = smart_folders;
        self.settle_selection();
        self.rebuild(widgets, &sender);
    }

    /// The selection after new contents: a row that is gone falls back to
    /// the default view, and a folder that left a section stays the open
    /// folder, highlighted on its account's own row.
    fn settle_selection(&mut self) {
        // The open smart folder was deleted: fall back to the
        // default view.
        if let Sel::Smart(id) = &self.selected {
            if !self.smart_folders.iter().any(|(i, _)| i == id) {
                self.selected = Sel::None;
            }
        }
        // The open tag was removed (or its account): fall back to
        // the default view.
        if let Sel::Tag(acc, kw) = &self.selected {
            let gone = !self.tags.iter().any(|t| t.keyword.eq_ignore_ascii_case(kw))
                || acc.is_some_and(|a| !self.sections.iter().any(|s| s.account.id == a));
            if gone {
                self.selected = Sel::None;
            }
        }
        if self.selected == Sel::UnifiedFavorites && !self.favorites_shown() {
            self.selected = Sel::None;
        }
        if self.selected == Sel::UnifiedTags && !self.unified_tags_shown() {
            self.selected = Sel::None;
        }
        // A folder taken out of Favorites is still the open folder.
        if let Sel::Favorite(acc, path) = &self.selected {
            if !self
                .favorite_folders
                .iter()
                .any(|r| r.account_id == *acc && r.folder.path == *path)
            {
                self.selected = Sel::Folder(*acc, path.clone());
            }
        }
    }

    /// New Outbox counts. An account's row comes and goes with its count,
    /// so the sidebar is rebuilt only when an account's count crosses zero;
    /// otherwise the badges change in place.
    pub(super) fn on_set_outbox_counts(
        &mut self,
        counts: HashMap<u32, u32>,
        widgets: &SidebarWidgets,
        sender: ComponentSender<Self>,
    ) {
        let counts: HashMap<u32, u32> = counts.into_iter().filter(|(_, n)| *n > 0).collect();
        if self.outbox_counts == counts {
            return;
        }
        let rows_change = outbox_rows_change(&self.outbox_counts, &counts);
        self.outbox_counts = counts;
        if rows_change {
            // Leaving an Outbox selected when its row disappears would
            // strand the view on an empty list.
            if let Sel::Outbox(id) = self.selected {
                if !self.outbox_counts.contains_key(&id) {
                    self.selected = Sel::None;
                }
            }
            self.rebuild(widgets, &sender);
            return;
        }
        for (id, (_, row, badge)) in &self.outbox_lists {
            let count = self.outbox_counts.get(id).copied().unwrap_or(0);
            super::rebuild::set_outbox_count(row, badge, count);
        }
    }

    pub(super) fn on_set_smart_unread(&mut self, counts: HashMap<String, u32>) {
        for (id, badge) in &self.smart_badges {
            let n = counts.get(id).copied().unwrap_or(0);
            badge.set_label(&n.to_string());
            badge.set_visible(n > 0);
        }
        self.smart_unread = counts;
        if let Some(w) = self.kind_widgets.get(&UnifiedRow::Smart) {
            if let Some(b) = &w.badge {
                let total = self.row_unread(UnifiedRow::Smart);
                b.set_label(&total.to_string());
                b.set_visible(total > 0 && !self.row_shown_open(UnifiedRow::Smart));
            }
        }
    }

    /// The tags' unread counts arrived: their badges change in place, and
    /// the Tags row's folded total with them.
    pub(super) fn on_set_tag_unread(&mut self, counts: HashMap<String, u32>) {
        for (keyword, badge) in &self.tag_badges {
            let n = counts.get(keyword).copied().unwrap_or(0);
            badge.set_label(&n.to_string());
            badge.set_visible(n > 0);
        }
        self.tag_unread = counts;
        if let Some(w) = self.kind_widgets.get(&UnifiedRow::Tags) {
            if let Some(b) = &w.badge {
                let total = self.row_unread(UnifiedRow::Tags);
                b.set_label(&total.to_string());
                b.set_visible(total > 0 && !self.row_shown_open(UnifiedRow::Tags));
            }
        }
    }

    pub(super) fn on_set_unread(&mut self, folders: HashMap<(u32, u32), u32>) {
        // Mirror the fresh counts into every row list too, so a
        // rebuild draws them right (the account folders are done
        // below).
        let fresh = |aid: u32, fid: u32, cur: u32| folders.get(&(aid, fid)).copied().unwrap_or(cur);
        for r in self.favorite_folders.iter_mut() {
            r.folder.unread = fresh(r.account_id, r.folder.id, r.folder.unread);
        }
        for s in &mut self.sections {
            let aid = s.account.id;
            for f in &mut s.filtered {
                f.unread = fresh(aid, f.id, f.unread);
            }
        }
        for ((aid, fid), label) in self
            .folder_badges
            .iter()
            .chain(self.kind_widgets.values().flat_map(|w| &w.row_badges))
        {
            let n = folders.get(&(*aid, *fid)).copied().unwrap_or(0);
            label.set_text(&n.to_string());
            label.set_visible(n > 0);
        }
        for (row, w) in &self.kind_widgets {
            let total: u32 = w
                .row_badges
                .keys()
                .map(|k| folders.get(k).copied().unwrap_or(0))
                .sum();
            if let Some(b) = &w.badge {
                b.set_text(&total.to_string());
                b.set_visible(total > 0 && !self.row_shown_open(*row) && self.chip_shown(*row));
            }
        }
        // Keep the avatar-circle badges in sync too. They only show while
        // the account is collapsed (toggled live in ToggleCollapseLocal),
        // so we just refresh the number and re-apply that visibility rule.
        for section in &self.sections {
            if let Some(label) = self.account_circle_badges.get(&section.account.id) {
                let n = section
                    .folders
                    .iter()
                    .find(|f| f.kind == FolderKind::Inbox)
                    .and_then(|f| folders.get(&(section.account.id, f.id)))
                    .copied()
                    .unwrap_or(0);
                label.set_text(&n.to_string());
                label.set_visible(self.account_shown_folded(section) && n > 0);
            }
        }
        // Persist the fresh counts into `sections` as well. Otherwise the
        // next rebuild_normal (e.g. toggling the sidebar collapse) recreates
        // every badge from the folder unread values captured at the last
        // SetContents, reverting in-place updates — so a read inbox's chip
        // reappears on collapse. Keep `sections` a faithful mirror.
        for section in &mut self.sections {
            for folder in &mut section.folders {
                folder.unread = folders
                    .get(&(section.account.id, folder.id))
                    .copied()
                    .unwrap_or(0);
            }
        }
    }

    pub(super) fn on_set_busy(&mut self, busy: bool) {
        self.busy = busy;
        if let Some(sp) = &self.sync_spinner {
            sp.set_spinning(busy);
        }
        if let Some(stack) = &self.sync_stack {
            stack.set_visible_child_name(if busy { "spinner" } else { "icon" });
        }
    }

    pub(super) fn on_set_offline(&mut self, offline: bool) {
        self.offline = offline;
        if let Some(button) = &self.sync_button {
            crate::ui::show_refresh_offline(button, offline);
        }
    }
}

/// What a SetContents draws, the unread counts left out (they are updated
/// in place): two equal keys build the same rows.
fn contents_key(
    sections: &[SectionData],
    favorites: &[UnifiedFolderRef],
    tags: &[crate::config::Tag],
    smart: &[(String, String)],
) -> String {
    let mut sections = sections.to_vec();
    for s in &mut sections {
        for f in s.folders.iter_mut().chain(s.filtered.iter_mut()) {
            f.unread = 0;
        }
    }
    let mut favorites = favorites.to_vec();
    for r in &mut favorites {
        r.folder.unread = 0;
    }
    format!("{sections:?}\n{favorites:?}\n{tags:?}\n{smart:?}")
}

/// Every count a SetContents carries, keyed as `on_set_unread` takes them.
fn unread_of(sections: &[SectionData], favorites: &[UnifiedFolderRef]) -> HashMap<(u32, u32), u32> {
    let mut counts = HashMap::new();
    for s in sections {
        for f in s.folders.iter().chain(&s.filtered) {
            counts.insert((s.account.id, f.id), f.unread);
        }
    }
    for r in favorites {
        counts.insert((r.account_id, r.folder.id), r.folder.unread);
    }
    counts
}

#[cfg(test)]
mod key_tests {
    use super::*;
    use crate::models::{Account, FolderKind};

    fn section(unread: u32, name: &str) -> SectionData {
        SectionData {
            account: Account {
                id: 1,
                name: "A".into(),
                email: "a@example.org".into(),
                label: "a@example.org".into(),
                accent: "#000000".into(),
            },
            folders: vec![Folder {
                id: 1,
                account_id: 1,
                name: name.into(),
                path: "INBOX".into(),
                kind: FolderKind::Inbox,
                unread,
            }],
            collapsed: false,
            custom_expanded: false,
            color: "#000000".into(),
            tree_collapsed: Vec::new(),
            folder_order: Vec::new(),
            hierarchy: super::super::tree::Hierarchy {
                delimiter: '/',
                namespace: String::new(),
            },
            folder_sort: Default::default(),
            own_folder_sort: None,
            default_folder_sort: Default::default(),
            filtered: Vec::new(),
            has_filters: false,
            tags_expanded: false,
            gmail: false,
        }
    }

    #[test]
    fn only_the_counts_changing_keeps_the_rows() {
        let a = contents_key(&[section(3, "Inbox")], &[], &[], &[]);
        let b = contents_key(&[section(9, "Inbox")], &[], &[], &[]);
        let c = contents_key(&[section(3, "Boîte")], &[], &[], &[]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(
            unread_of(&[section(9, "Inbox")], &[]).get(&(1, 1)),
            Some(&9)
        );
    }
}

/// Whether going from `old` to `new` Outbox counts (accounts with none left
/// out) adds or removes an account's Outbox row.
fn outbox_rows_change(old: &HashMap<u32, u32>, new: &HashMap<u32, u32>) -> bool {
    old.len() != new.len() || old.keys().any(|k| !new.contains_key(k))
}

#[cfg(test)]
mod outbox_tests {
    use super::outbox_rows_change;
    use std::collections::HashMap;

    #[test]
    fn only_an_account_starting_or_emptying_its_outbox_rebuilds() {
        let counts = |pairs: &[(u32, u32)]| pairs.iter().copied().collect::<HashMap<_, _>>();
        assert!(!outbox_rows_change(&counts(&[(1, 1)]), &counts(&[(1, 3)])));
        assert!(outbox_rows_change(&counts(&[]), &counts(&[(1, 1)])));
        assert!(outbox_rows_change(&counts(&[(1, 1)]), &counts(&[])));
        assert!(outbox_rows_change(&counts(&[(1, 1)]), &counts(&[(2, 1)])));
    }
}
