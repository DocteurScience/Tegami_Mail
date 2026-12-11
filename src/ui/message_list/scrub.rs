//! The scrollbar's date: while the list's scrollbar is dragged, a label by
//! its thumb names the month and year of the rows in the middle of the
//! view, as Photos does, so a long folder can be browsed back by the year.
//! It also steadies the thumb's drag: see [`Steady`].

use super::types::MessageListInput;
use super::MessageList;
use crate::ui::message_row::RowShared;
use adw::prelude::*;
use gtk::{gdk, glib};
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How long the label stays once the thumb is let go.
const LINGER: std::time::Duration = std::time::Duration::from_millis(700);

pub(super) fn watch_scrollbar(
    scroller: &gtk::ScrolledWindow,
    shared: &Rc<RowShared>,
    sender: &ComponentSender<MessageList>,
) {
    let Some(overlay) = scroller.parent().and_downcast::<gtk::Overlay>() else {
        return;
    };
    let bar = scroller.vscrollbar();
    let label = gtk::Label::new(None);
    label.add_css_class("list-scrub-date");
    label.set_halign(gtk::Align::End);
    label.set_valign(gtk::Align::Start);
    label.set_margin_end(24);
    label.set_can_target(false);
    overlay.add_overlay(&label);

    // The list holds the whole folder once the pointer reaches the bar,
    // before it is pressed: a thumb shrinking under a drag would throw the
    // list far down.
    let motion = gtk::EventControllerMotion::new();
    let input = sender.input_sender().clone();
    motion.connect_enter(move |_, _, _| {
        let _ = input.send(MessageListInput::ShowWholeList);
    });
    bar.add_controller(motion);

    let range = bar.first_child().and_downcast::<gtk::Range>();
    let scrub = Rc::new(Scrub {
        scroller: scroller.clone(),
        overlay,
        bar: bar.clone(),
        label,
        shared: shared.clone(),
        tick: RefCell::new(None),
        gen: Cell::new(0),
        steady: RefCell::new(None),
    });
    if let Some(range) = range {
        let scrub = scrub.clone();
        range.connect_change_value(move |_, scroll, value| scrub.change_value(scroll, value));
    }
    // Watched, not handled: the bar drags as it always does.
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    let input = sender.input_sender().clone();
    events.connect_event(move |_, event| {
        match event.event_type() {
            gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                let _ = input.send(MessageListInput::ShowWholeList);
                scrub.start();
            }
            gdk::EventType::ButtonRelease
            | gdk::EventType::TouchEnd
            | gdk::EventType::TouchCancel => scrub.stop(),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    bar.add_controller(events);
}

struct Scrub {
    scroller: gtk::ScrolledWindow,
    overlay: gtk::Overlay,
    bar: gtk::Widget,
    label: gtk::Label,
    shared: Rc<RowShared>,
    /// Following the drag, a frame at a time.
    tick: RefCell<Option<gtk::TickCallbackId>>,
    /// Bumped by each press, so a fade from an earlier one leaves it be.
    gen: Cell<u64>,
    /// The drag under way, from the press to the release.
    steady: RefCell<Option<Steady>>,
}

/// The thumb's drag, held steady. The bar turns the pointer into a
/// value against the list's height, but the list only estimates the
/// height of the rows it has not laid out, from those on screen, and the
/// date headings count only once shown. Each value the bar sets brings
/// other rows on screen, so another height, so another value for the same
/// pointer: the rows jumped back and forth while the thumb was held still.
/// Here the value follows the pointer's place along the track alone,
/// against the height the list had when the drag began, and a pointer
/// that has not moved leaves the rows where they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Steady {
    /// Where along the track the pointer was, from 0 to 1.
    at: f64,
    /// The list's height when the drag began.
    upper: f64,
    /// The rows in the list then: rows added since mean another height.
    rows: usize,
}

/// How far, along the track, the pointer has to go to move the rows: well
/// under a pixel of a track, so that only a still pointer is left out.
const STILL: f64 = 1e-4;

impl Steady {
    /// The value for the bar's `value`, worked out against `upper`, or
    /// `None` to leave the rows be. The ends are the list's real ends.
    pub(super) fn value(
        held: &mut Option<Steady>,
        value: f64,
        (lower, upper, page): (f64, f64, f64),
        rows: usize,
    ) -> Option<f64> {
        let span = upper - lower - page;
        if span <= 0.0 {
            return None;
        }
        let at = ((value - lower) / span).clamp(0.0, 1.0);
        let start = Steady { at, upper, rows };
        let steady = match held {
            Some(s) if s.rows == rows => s,
            _ => {
                *held = Some(start);
                return Some(lower + at * span);
            }
        };
        if (at - steady.at).abs() < STILL {
            return None;
        }
        steady.at = at;
        if at >= 1.0 {
            return Some(upper - page);
        }
        Some((lower + at * (steady.upper - lower - page)).min(upper - page))
    }
}

impl Scrub {
    fn start(self: &Rc<Self>) {
        self.gen.set(self.gen.get() + 1);
        self.steady.replace(None);
        if self.tick.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = self.label.add_tick_callback(move |_, _| {
            match weak.upgrade() {
                Some(scrub) => scrub.follow(),
                None => return glib::ControlFlow::Break,
            }
            glib::ControlFlow::Continue
        });
        self.tick.replace(Some(id));
    }

    fn stop(self: &Rc<Self>) {
        self.steady.replace(None);
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        let gen = self.gen.get();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(LINGER, move || {
            if let Some(scrub) = weak.upgrade() {
                if scrub.gen.get() == gen {
                    scrub.label.remove_css_class("shown");
                }
            }
        });
    }

    /// A drag of the thumb sets the value [`Steady`] works out; the bar's
    /// other moves, a page at a time or by the keys, go as they do.
    fn change_value(&self, scroll: gtk::ScrollType, value: f64) -> glib::Propagation {
        if scroll != gtk::ScrollType::Jump || self.tick.borrow().is_none() {
            return glib::Propagation::Proceed;
        }
        let adj = self.scroller.vadjustment();
        let bounds = (adj.lower(), adj.upper(), adj.page_size());
        let rows = self.shared.model.len();
        if let Some(v) = Steady::value(&mut self.steady.borrow_mut(), value, bounds, rows) {
            adj.set_value(v);
        }
        glib::Propagation::Stop
    }

    /// Name the month the middle of the view is in, beside the thumb. A
    /// list in another order than by date has no month to name.
    fn follow(&self) {
        let date = self
            .shared
            .by_date
            .get()
            .then(|| self.middle_date())
            .flatten();
        let Some(ts) = date else {
            self.label.remove_css_class("shown");
            return;
        };
        let text = crate::datefmt::month_year(ts);
        if self.label.label() != text {
            self.label.set_label(&text);
        }
        self.place();
        self.label.add_css_class("shown");
    }

    /// The date of the row across the middle of the view: the row drawn
    /// there, as the view picks it, and its place in the list, rather than
    /// the rows' own idea of where they are, which an earlier binding can
    /// leave behind and which named a month a year off. A date heading
    /// across the middle gives way to the row just below it.
    fn middle_date(&self) -> Option<i64> {
        let view = self.scroller.child()?;
        let x = f64::from(view.width()) / 2.0;
        let middle = f64::from(view.height()) / 2.0;
        let rows = self.shared.bound_rows();
        let flags = gtk::PickFlags::INSENSITIVE | gtk::PickFlags::NON_TARGETABLE;
        [middle, middle + 32.0, middle - 32.0]
            .into_iter()
            .find_map(|y| {
                let hit = view.pick(x, y, flags)?;
                let row = rows.iter().find(|row| {
                    row.widget().is_some_and(|w| {
                        hit == w || hit.is_ancestor(&w) || w.parent() == Some(hit.clone())
                    })
                })?;
                let data = self.shared.model.row(row.position()?)?;
                Some(
                    data.meta
                        .latest_at
                        .as_ref()
                        .map_or(data.msg.timestamp, |l| l.0),
                )
            })
    }

    /// Level with the middle of the thumb as the bar draws it, kept inside
    /// the view. Worked out from the list's height, it moved with each new
    /// estimate of that height while the thumb stood still, and fell short
    /// of the thumb.
    fn place(&self) {
        let Some(bounds) = slider(&self.bar).and_then(|s| s.compute_bounds(&self.overlay)) else {
            return;
        };
        let at = bounds.y() + bounds.height() / 2.0;
        // A measure counts the margins, the one that places the label
        // included: left in, the label's place hung on its last place.
        let height = self.label.measure(gtk::Orientation::Vertical, -1).1
            - self.label.margin_top()
            - self.label.margin_bottom();
        let room = self.overlay.height() - height - 6;
        let top = (at.round() as i32 - height / 2).clamp(6, room.max(6));
        if self.label.margin_top() != top {
            self.label.set_margin_top(top);
        }
    }
}

/// The bar's thumb, which GTK names "slider" in its CSS.
fn slider(bar: &gtk::Widget) -> Option<gtk::Widget> {
    let mut todo = vec![bar.clone()];
    while let Some(w) = todo.pop() {
        if w.css_name() == "slider" {
            return Some(w);
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            todo.push(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::Steady;

    #[test]
    fn a_still_thumb_keeps_the_rows_where_they_are() {
        let mut held = None;
        // The drag begins halfway down a list 10 000 high, 1 000 on screen.
        let v = Steady::value(&mut held, 4500.0, (0.0, 10_000.0, 1000.0), 300);
        assert_eq!(v, Some(4500.0));
        // The list now thinks itself taller: the bar asks for another value
        // for a pointer that stayed put. The rows stay.
        let v = Steady::value(&mut held, 4600.0, (0.0, 10_200.0, 1000.0), 300);
        assert_eq!(v, None);
        // The pointer moves on: the value follows it against the height
        // the drag began with, not the estimate of the moment.
        let v = Steady::value(&mut held, 5520.0, (0.0, 10_200.0, 1000.0), 300);
        assert_eq!(v, Some(5400.0));
        // The end of the track is the end of the list.
        let v = Steady::value(&mut held, 9200.0, (0.0, 10_200.0, 1000.0), 300);
        assert_eq!(v, Some(9200.0));
    }

    #[test]
    fn rows_added_under_the_drag_start_it_afresh() {
        let mut held = None;
        Steady::value(&mut held, 4500.0, (0.0, 10_000.0, 1000.0), 300);
        let v = Steady::value(&mut held, 30_000.0, (0.0, 61_000.0, 1000.0), 3000);
        assert_eq!(v, Some(30_000.0));
        assert_eq!(held.map(|s| s.upper), Some(61_000.0));
    }
}
