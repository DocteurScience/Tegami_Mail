//! Rebuilding the whole sidebar from its data (`rebuild_normal`), and
//! restyling the unread counts in place.

use super::types::UnifiedRow;
use super::widgets::style_badge;
use super::*;

impl Sidebar {
    /// Rebuild everything and select again what was selected.
    pub(super) fn rebuild(&mut self, widgets: &SidebarWidgets, sender: &ComponentSender<Self>) {
        self.rebuild_normal(&widgets.pinned_box, &widgets.normal_box, sender);
        self.restore_selection();
    }

    /// Rebuild the list: optional unified row, then per-account headers with
    /// animated folder revealers, and refresh the per-account color rules.
    fn rebuild_normal(
        &mut self,
        pinned: &gtk::Box,
        container: &gtk::Box,
        sender: &ComponentSender<Self>,
    ) {
        release_focus(pinned, container);
        let (scroller, saved_scroll) = self.freeze_over_swap(pinned, container);
        self.clear_boxes(pinned, container);
        self.forget_widgets();

        // No accounts yet: show a prompt to add the first one instead of an empty
        // sidebar (the app is blank in this state).
        if self.sections.is_empty() {
            self.build_empty_state(container, sender);
            return;
        }

        let sections = self.sections.clone();
        self.build_compose_bar(pinned, sender);
        self.build_smart_row(container, sender);

        // Favorites, Filters and Tags placed above the accounts,
        // drawn like the unified rows.
        let rows_above = self.placed_rows();
        if !rows_above.is_empty() {
            self.build_unified_run(container, &rows_above, sender);
        }

        // The account sections.
        for (section_idx, section) in sections.iter().enumerate() {
            self.build_account_section(section_idx, section, container, sender);
        }
        if self.collapsed {
            self.build_companion_rows(container, &crate::ui::companion_apps::Companion::ALL);
        } else {
            self.build_agenda(container, sender);
            self.build_companion_rows(container, &[crate::ui::companion_apps::Companion::Contacts]);
        }

        self.load_account_css(&sections);
        self.arm_revealers();
        pin_scroll(scroller, saved_scroll);
    }

    /// Keep the scroll offset: rebuilding otherwise snaps the sidebar to the
    /// top. Then freeze the sidebar's last-rendered pixels over the swap
    /// (see below). Returns the scroller and the offset to restore.
    fn freeze_over_swap(
        &mut self,
        pinned: &gtk::Box,
        container: &gtk::Box,
    ) -> (Option<gtk::ScrolledWindow>, Option<f64>) {
        // Keep the scroll offset: rebuilding otherwise snaps the sidebar to
        // the top — felt on every folder drag-and-drop, whose optimistic move
        // rebuilds immediately under the pointer.
        let scroller = container
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>();
        let saved_scroll = scroller.as_ref().map(|s| s.vadjustment().value());
        // Freeze the sidebar's last-rendered pixels over the swap: even with
        // the scroll pinned, tearing down and recreating every row can
        // shimmer for a frame. The snapshot covers the rebuild and lifts a
        // few frames later, once the fresh tree has painted beneath it —
        // identical pixels, so the crossover is invisible. The snapshot is of
        // the overlay's whole child (pinned block + scroller + footer),
        // matching the area the freeze-frame Picture stretches over.
        //
        // A toggle between the full sidebar and the icon rail is different:
        // the pane's width animates underneath the snapshot for 200ms (the
        // app's `animate_sidebar`), so the snapshot keeps the width it was
        // taken at (never stretched to the moving pane — that was a visible
        // smear of every icon) and fades out over the same 200ms while the
        // fresh rows, centred in the pane as it moves, come through beneath.
        let rail_toggle = self.built_collapsed != self.collapsed;
        self.built_collapsed = self.collapsed;
        if let (Some(freeze), Some(area)) = (self.freeze_frame.clone(), pinned.parent()) {
            if container.first_child().is_some() || pinned.first_child().is_some() {
                use gtk::gdk::prelude::PaintableExt;
                // Take before skipping: the fade's done handler clears the
                // same slot, so the borrow must be over by then.
                let fading = self.freeze_fade.borrow_mut().take();
                if let Some(prev) = fading {
                    prev.skip();
                }
                let pending = self.freeze_timer.borrow_mut().take();
                if let Some(prev) = pending {
                    prev.remove();
                }
                let live = gtk::WidgetPaintable::new(Some(&area));
                freeze.set_paintable(Some(&live.current_image()));
                freeze.set_size_request(area.width().max(1), -1);
                freeze.set_opacity(1.0);
                freeze.set_visible(true);
                if rail_toggle {
                    let target = adw::CallbackAnimationTarget::new({
                        let freeze = freeze.clone();
                        move |v| freeze.set_opacity(v)
                    });
                    let anim = adw::TimedAnimation::new(&freeze, 1.0, 0.0, 200, target);
                    anim.set_easing(adw::Easing::EaseOutCubic);
                    anim.connect_done({
                        let freeze = freeze.clone();
                        let slot = self.freeze_fade.clone();
                        move |_| {
                            slot.borrow_mut().take();
                            freeze.set_visible(false);
                            freeze.set_opacity(1.0);
                        }
                    });
                    *self.freeze_fade.borrow_mut() = Some(anim.clone());
                    anim.play();
                } else {
                    let timer =
                        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(80), {
                            let freeze = freeze.clone();
                            let slot = self.freeze_timer.clone();
                            move || {
                                slot.borrow_mut().take();
                                freeze.set_visible(false);
                            }
                        });
                    *self.freeze_timer.borrow_mut() = Some(timer);
                }
            }
        }
        (scroller, saved_scroll)
    }

    /// Empty the two boxes, and style them for the icon rail when it is on.
    fn clear_boxes(&self, pinned: &gtk::Box, container: &gtk::Box) {
        while let Some(child) = pinned.first_child() {
            pinned.remove(&child);
        }
        while let Some(child) = container.first_child() {
            container.remove(&child);
        }
        if self.collapsed {
            pinned.add_css_class("rail-collapsed");
            container.add_css_class("rail-collapsed");
        } else {
            pinned.remove_css_class("rail-collapsed");
            container.remove_css_class("rail-collapsed");
        }
        // Unread dots in place of counts in the icon rail: a style on the
        // rail's containers, so every mini chip built below shrinks to a
        // dot without each builder knowing.
        for w in [pinned, container] {
            if self.collapsed {
                w.add_css_class("rail-dots");
            } else {
                w.remove_css_class("rail-dots");
            }
        }
    }

    /// Drop every widget handle of the previous build.
    fn forget_widgets(&mut self) {
        self.revealers.clear();
        self.chevrons.clear();
        self.folder_lists.clear();
        self.custom_folder_lists.clear();
        self.custom_revealers.clear();
        self.custom_chevrons.clear();
        self.outbox_lists.clear();
        self.agenda_widgets = None;
        self.folder_badges.clear();
        self.tree_chevrons.clear();
        self.tree_row_revealers.clear();
        self.main_folders.clear();
        self.main_row_revealers.clear();
        self.account_circle_badges.clear();
        self.tag_sections.clear();
        self.kind_widgets.clear();
    }

    /// The prompt shown instead of an empty sidebar while there are no
    /// accounts.
    fn build_empty_state(&self, container: &gtk::Box, sender: &ComponentSender<Self>) {
        let s = sender.clone();
        let add = gtk::Button::new();
        add.add_css_class("suggested-action");
        add.add_css_class("pill");
        add.set_valign(gtk::Align::Center);
        add.set_halign(gtk::Align::Center);
        add.connect_clicked(move |_| {
            let _ = s.output(SidebarOutput::AddAccount);
        });
        if self.collapsed {
            add.set_icon_name("list-add-symbolic");
            add.set_tooltip_text(Some(i18n("Add account").as_str()));
            add.set_margin_top(12);
            container.append(&add);
        } else {
            let label_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            label_box.append(&gtk::Image::from_icon_name("list-add-symbolic"));

            let add_label = gtk::Label::new(Some(i18n("Add first account").as_str()));
            add_label.set_wrap(true);
            add_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            add_label.set_justify(gtk::Justification::Center);
            add_label.set_xalign(0.5);
            add_label.set_hexpand(true);
            label_box.append(&add_label);

            add.set_halign(gtk::Align::Fill);
            add.set_child(Some(&label_box));
            let empty = gtk::Box::new(gtk::Orientation::Vertical, 12);
            empty.set_valign(gtk::Align::Start);
            empty.set_margin_top(36);
            empty.set_margin_start(16);
            empty.set_margin_end(16);
            let hint = gtk::Label::new(Some(i18n("No accounts yet").as_str()));
            hint.add_css_class("dim-label");
            empty.append(&hint);
            empty.append(&add);
            container.append(&empty);
        }
    }

    fn build_compose_bar(&mut self, pinned: &gtk::Box, sender: &ComponentSender<Self>) {
        // The collapsed rail's header only has room for the menu button, so
        // Refresh stacks here instead, directly below it. Expanded, Refresh
        // is in the app's header bar and this bar is empty.
        {
            let bar = gtk::Box::new(
                if self.collapsed {
                    gtk::Orientation::Vertical
                } else {
                    gtk::Orientation::Horizontal
                },
                0,
            );

            self.sync_stack = None;
            self.sync_spinner = None;
            self.sync_button = None;
            if self.collapsed {
                // Refresh, showing a spinner while any account syncs.
                let refresh = gtk::Button::new();
                refresh
                    .set_tooltip_text(Some(i18n("Refresh or long-press for Status Bar").as_str()));
                refresh.add_css_class("flat");
                refresh.set_valign(gtk::Align::Center);
                refresh.set_halign(gtk::Align::Center);
                let stack = gtk::Stack::new();
                stack.set_transition_type(gtk::StackTransitionType::Crossfade);
                let icon = gtk::Image::from_icon_name("view-refresh-symbolic");
                stack.add_named(&icon, Some("icon"));
                let spinner = gtk::Spinner::new();
                spinner.set_spinning(self.busy);
                stack.add_named(&spinner, Some("spinner"));
                stack.set_visible_child_name(if self.busy { "spinner" } else { "icon" });
                refresh.set_child(Some(&stack));
                let s = sender.clone();
                refresh.connect_clicked(move |_| {
                    let _ = s.output(SidebarOutput::RefreshRequested);
                });
                // Long-press reveals the status bar (same as the header
                // refresh); claiming the sequence suppresses the click.
                let long = gtk::GestureLongPress::new();
                let s = sender.clone();
                long.connect_pressed(move |gesture, _, _| {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let _ = s.output(SidebarOutput::StatusBarRequested);
                });
                refresh.add_controller(long);
                crate::ui::show_refresh_offline(&refresh, self.offline);
                bar.append(&refresh);
                self.sync_button = Some(refresh);
                self.sync_stack = Some(stack);
                self.sync_spinner = Some(spinner);
            }

            // New Message is in the list's header bar, at the start of the
            // list it adds to (docs/DESIGN.md, "Header bars"); the sidebar no
            // longer has a button of its own for it, so there is one way to
            // do it.
            pinned.append(&bar);
        }
    }

    /// The smart folders (#417), at the head of the scrolling sidebar, built
    /// like the Favorites and Tags rows. (The unified section of every
    /// account's Inbox, Starred, Sent… went with the redesign, owner's
    /// decision in docs/SUIVI.md.)
    fn build_smart_row(&mut self, container: &gtk::Box, sender: &ComponentSender<Self>) {
        if !self.smart_folders.is_empty() {
            self.build_unified_run(container, &[UnifiedRow::Smart], sender);
        }
    }

    /// Rows that open the desktop's own applications, under the accounts:
    /// Contacts after the Agenda section, or both icons in the rail. They
    /// are activated, never selected, and each shows only while its
    /// application is installed (companion_apps).
    fn build_companion_rows(
        &self,
        container: &gtk::Box,
        kinds: &[crate::ui::companion_apps::Companion],
    ) {
        use crate::ui::companion_apps;
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        if self.collapsed {
            list.add_css_class("companion-apps");
        }
        for &kind in kinds {
            let row = gtk::ListBoxRow::new();
            let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            hbox.add_css_class("folder-row");
            let img = gtk::Image::from_icon_name(kind.icon_name());
            img.add_css_class("folder-icon");
            pin_icon_size(&img);
            hbox.append(&img);
            let tip = kind.tooltip();
            if self.collapsed {
                hbox.set_halign(gtk::Align::Center);
            } else {
                let label = gtk::Label::new(Some(&kind.label()));
                label.set_hexpand(true);
                label.set_halign(gtk::Align::Start);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.add_css_class("account-name");
                hbox.append(&label);
                // Says it leaves Tegami Mail, as Settings' external rows do.
                let out = gtk::Image::from_icon_name("adw-external-link-symbolic");
                out.add_css_class("dim-label");
                hbox.append(&out);
            }
            row.set_tooltip_text(Some(&tip));
            row.update_property(&[gtk::accessible::Property::Label(&tip)]);
            row.set_child(Some(&hbox));
            companion_apps::watch(&row, Some(kind));
            list.append(&row);
        }
        let watched = match kinds {
            [one] => Some(*one),
            _ => None,
        };
        let kinds = kinds.to_vec();
        list.connect_row_activated(move |_, row| {
            if let Some(kind) = usize::try_from(row.index()).ok().and_then(|i| kinds.get(i)) {
                companion_apps::open(*kind);
            }
        });
        companion_apps::watch(&list, watched);
        container.append(&list);
    }

    /// Account `id`'s "Outbox" row, while messages wait in it (sending
    /// failed, offline, or scheduled), under its main folders: the sending
    /// account is where a stuck message is looked for. A message on its
    /// normal way out (Undo's delay, then the send) is not counted, so a
    /// plain send no longer makes a row appear and shift the sidebar.
    pub(super) fn outbox_row(
        &mut self,
        id: u32,
        sender: &ComponentSender<Self>,
    ) -> Option<gtk::ListBox> {
        let count = self.outbox_counts.get(&id).copied().filter(|n| *n > 0)?;
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.add_css_class("navigation-sidebar");

        let row = gtk::ListBoxRow::new();
        let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        hbox.add_css_class("folder-row");
        let img = gtk::Image::from_icon_name("mail-send-symbolic");
        img.add_css_class("folder-icon");
        pin_icon_size(&img);
        let badge = if self.collapsed {
            // In the rail the count rides the icon's corner, as a folder's.
            hbox.set_halign(gtk::Align::Center);
            let (overlay, badge) = super::widgets::with_unread_overlay(&img, count);
            hbox.append(&overlay);
            badge
        } else {
            hbox.append(&img);
            let label = gtk::Label::new(Some(i18n("Outbox").as_str()));
            label.set_hexpand(true);
            label.set_halign(gtk::Align::Start);
            hbox.append(&label);
            let badge = gtk::Label::new(Some(&count.to_string()));
            style_badge(&badge, 5);
            hbox.append(&badge);
            badge
        };
        row.set_child(Some(&hbox));
        set_outbox_count(&row, &badge, count);
        list.append(&row);

        let s = sender.clone();
        let quiet = self.quiet.clone();
        list.connect_row_selected(move |_, row| {
            if quiet.get() {
                return;
            }
            if row.is_some() {
                s.input(SidebarInput::OutboxRowSelected(id));
            }
        });
        self.outbox_lists.insert(id, (list.clone(), row, badge));
        Some(list)
    }

    fn load_account_css(&self, sections: &[SectionData]) {
        // Per-account avatar colors (background + readable text), and the
        // ring every account circle wears. The ring stands a pixel off the
        // disc: flush against a disc of its own color it would only make
        // the disc bigger.
        let mut css = String::new();
        for s in sections {
            let text = crate::color::readable_text(&s.color);
            css.push_str(&format!(
                ".acct-color-{0} {{ background-color: {1}; }} \
                 .acct-color-{0} label {{ color: {2}; }} \
                 .acct-tint-{0} {{ color: {1}; }} \
                 .acct-ring-{0} {{ outline: 2px solid {1}; outline-offset: 1px; }}\n",
                s.account.id, s.color, text
            ));
        }
        self.color_provider.load(css);
    }

    fn arm_revealers(&self) {
        // The revealers were built with no transition so the rebuilt content
        // reaches full height in the very first layout pass; hand them their
        // real animation back once that pass is done, for user toggles.
        {
            let revs: Vec<gtk::Revealer> = self
                .revealers
                .values()
                .chain(self.custom_revealers.values())
                .chain(self.tree_row_revealers.values().flatten())
                .cloned()
                .chain(self.tag_sections.values().map(|w| w.revealer.clone()))
                .chain(self.kind_widgets.values().map(|w| w.revealer.clone()))
                .collect();
            gtk::glib::idle_add_local_once(move || {
                for r in &revs {
                    r.set_transition_duration(200);
                }
            });
        }
    }
}

/// A list about to go keeps no keyboard focus: GTK would hand it to the
/// first list left, and a list selects the row it focuses, opening that
/// row over the folder on screen. A folder's menu (Add to
/// Favorites, #367) rebuilds right under its own list.
fn release_focus(pinned: &gtk::Box, container: &gtk::Box) {
    if let Some(root) = container.root() {
        let doomed = root
            .focus()
            .is_some_and(|f| [pinned, container].iter().any(|b| f.is_ancestor(*b)));
        if doomed {
            root.set_focus(None::<&gtk::Widget>);
        }
    }
}

fn pin_scroll(scroller: Option<gtk::ScrolledWindow>, saved_scroll: Option<f64>) {
    // Restore the scroll offset before anything paints: an idle-time
    // restore let one frame render at the top first — a visible flash on
    // every rebuild. The adjustment's `changed` signal fires while the
    // fresh rows are being measured (same layout pass), so pinning the
    // value there means no frame ever shows the wrong offset. The pin
    // holds through the freeze-frame window — layout can keep settling
    // for a few frames — then a timer finalises and disconnects.
    if let (Some(pos), Some(scroller)) = (saved_scroll, scroller) {
        if pos > 0.0 {
            let adj = scroller.vadjustment();
            adj.set_value(pos);
            let handler: std::rc::Rc<std::cell::RefCell<Option<gtk::glib::SignalHandlerId>>> =
                std::rc::Rc::new(std::cell::RefCell::new(None));
            *handler.borrow_mut() = Some(adj.connect_changed(move |adj| {
                adj.set_value(pos);
            }));
            let adj = scroller.vadjustment();
            let handler = handler.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
                adj.set_value(pos);
                if let Some(id) = handler.borrow_mut().take() {
                    adj.disconnect(id);
                }
            });
        }
    }
}

/// An Outbox row's count: its badge, and the tooltip and accessible name
/// that say what it counts.
pub(super) fn set_outbox_count(row: &gtk::ListBoxRow, badge: &gtk::Label, count: u32) {
    badge.set_label(&count.to_string());
    let tip = crate::i18n::ni18n_f(
        "Outbox: {n} message waiting to be sent",
        "Outbox: {n} messages waiting to be sent",
        count,
        &[("n", &count.to_string())],
    );
    row.set_tooltip_text(Some(&tip));
    row.update_property(&[gtk::accessible::Property::Label(&tip)]);
}
