//! The desktop's calendar and contacts applications: finding them, opening
//! them, and showing the sidebar rows that open them only while they exist
//! (DESIGN.md, "Sidebar"). Linux has
//! no "default calendar" setting, so the default is read the way a file
//! manager would: the application that opens `.ics` (or `.vcf`) files, as
//! long as it calls itself a calendar (or contact manager). A sandbox sees
//! none of the host's applications, so a Flatpak or a snap knows only
//! GNOME's own two, which it reaches by name.

use adw::prelude::*;

use crate::i18n::i18n;
use gtk::gio;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// One way of starting GNOME Contacts, tried in [`launch_gnome_contacts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// D-Bus activation of `org.gnome.Contacts`, a DBusActivatable
    /// GApplication: from a Flatpak (no `gnome-contacts` on its path), an
    /// AppImage (whose libraries a child would inherit) and a native build.
    Activate,
    /// snapd's desktop launcher (`desktop-launch` plug), which opens a
    /// desktop entry of the host: a strictly confined snap may neither talk
    /// to `org.gnome.Contacts` nor run a host program.
    SnapLauncher,
    /// Running `gnome-contacts`, where it is on the path.
    Command,
}

/// The ways to try, in order. No `flatpak-spawn --host` in a Flatpak:
/// reaching it needs `--talk-name=org.freedesktop.Flatpak`, a "run anything
/// on the host" permission not worth holding for a button.
fn ways(flatpak: bool, snap: bool) -> &'static [Way] {
    match (flatpak, snap) {
        (true, _) => &[Way::Activate],
        (false, true) => &[Way::SnapLauncher, Way::Activate],
        (false, false) => &[Way::Activate, Way::Command],
    }
}

/// Launch the GNOME Contacts application of the desktop.
pub(crate) fn launch_gnome_contacts() {
    launch_gnome(Companion::Contacts);
}

/// Launch GNOME's own application for `kind`, by the ways the package
/// allows, off the main thread: each way is a D-Bus call that waits for the
/// application to start and answer, and a slow start froze the window.
fn launch_gnome(kind: Companion) {
    std::thread::spawn(move || launch_gnome_now(kind));
}

/// [`launch_gnome`]'s work, blocking.
fn launch_gnome_now(kind: Companion) {
    for way in ways(crate::desktop::platform::is_flatpak(), is_snap()) {
        let tried = match way {
            Way::Activate => activate_host(kind.gnome().bus_name),
            Way::SnapLauncher => open_desktop_entry_from_snap(kind.gnome().entries),
            Way::Command => run_command(kind.gnome().command),
        };
        match tried {
            Ok(()) => return,
            Err(e) => tracing::debug!("{}, {way:?}: {e}", kind.gnome().bus_name),
        }
    }
    tracing::warn!("could not open {}", kind.gnome().bus_name);
}

fn run_command(command: &str) -> Result<(), Box<dyn std::error::Error>> {
    let app = gtk::gio::AppInfo::create_from_commandline(
        command,
        None,
        gtk::gio::AppInfoCreateFlags::NONE,
    )?;
    app.launch(&[], gtk::gio::AppLaunchContext::NONE)?;
    Ok(())
}

/// Ask snapd's user daemon to open one of an application's desktop entries
/// (`io.snapcraft.PrivilegedDesktopLauncher.OpenDesktopEntry`, allowed by
/// the `desktop-launch` plug).
fn open_desktop_entry_from_snap(entries: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let conn = zbus::blocking::Connection::session()?;
    let mut last: Option<zbus::Error> = None;
    for entry in entries {
        match conn.call_method(
            Some("io.snapcraft.Launcher"),
            "/io/snapcraft/PrivilegedDesktopLauncher",
            Some("io.snapcraft.PrivilegedDesktopLauncher"),
            "OpenDesktopEntry",
            &(*entry,),
        ) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or_else(|| "no entry".into(), |e| e.into()))
}

/// Activate a host application over the session bus (the standard
/// `org.freedesktop.Application.Activate` a GApplication exposes, at the
/// object path its bus name gives).
fn activate_host(bus_name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let conn = zbus::blocking::Connection::session()?;
    let platform_data: std::collections::HashMap<String, zbus::zvariant::Value> =
        std::collections::HashMap::new();
    conn.call_method(
        Some(bus_name),
        format!("/{}", bus_name.replace('.', "/")).as_str(),
        Some("org.freedesktop.Application"),
        "Activate",
        &(platform_data,),
    )?;
    Ok(())
}

/// The two applications Tegami Mail sits beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Companion {
    Calendar,
    Contacts,
}

/// How GNOME's own application for a [`Companion`] is reached by name.
struct Gnome {
    /// Its D-Bus name, which a Flatpak needs a `--talk-name` for.
    bus_name: &'static str,
    /// Its desktop entries: installed with the system or as a Flatpak, and
    /// as a snap.
    entries: &'static [&'static str],
    command: &'static str,
}

impl Companion {
    pub(crate) const ALL: [Companion; 2] = [Companion::Calendar, Companion::Contacts];

    /// The freedesktop.org category an application of this kind declares.
    fn category(self) -> &'static str {
        match self {
            Companion::Calendar => "Calendar",
            Companion::Contacts => "ContactManagement",
        }
    }

    /// The file types whose default application is taken for this kind's.
    fn mime_types(self) -> &'static [&'static str] {
        match self {
            Companion::Calendar => &["text/calendar"],
            Companion::Contacts => &["text/vcard", "text/x-vcard"],
        }
    }

    fn gnome(self) -> Gnome {
        match self {
            Companion::Calendar => Gnome {
                bus_name: "org.gnome.Calendar",
                entries: &[
                    "org.gnome.Calendar.desktop",
                    "gnome-calendar_gnome-calendar.desktop",
                ],
                command: "gnome-calendar",
            },
            Companion::Contacts => Gnome {
                bus_name: "org.gnome.Contacts",
                entries: &[
                    "org.gnome.Contacts.desktop",
                    "gnome-contacts_gnome-contacts.desktop",
                ],
                command: "gnome-contacts",
            },
        }
    }

    pub(crate) fn icon_name(self) -> &'static str {
        match self {
            Companion::Calendar => "x-office-calendar-symbolic",
            Companion::Contacts => "x-office-address-book-symbolic",
        }
    }

    /// The row's name.
    pub(crate) fn label(self) -> String {
        match self {
            Companion::Calendar => i18n("Calendar"),
            Companion::Contacts => i18n("Contacts"),
        }
    }

    /// What the row does, for its tooltip and screen readers.
    pub(crate) fn tooltip(self) -> String {
        match self {
            Companion::Calendar => i18n("Open calendar"),
            Companion::Contacts => i18n("Open contacts"),
        }
    }
}

/// An installed application, as far as choosing one goes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    id: String,
    categories: Vec<String>,
}

impl Candidate {
    fn of(app: &gio::AppInfo) -> Option<Candidate> {
        let desktop = app.downcast_ref::<gio::DesktopAppInfo>()?;
        Some(Candidate {
            id: app.id()?.to_string(),
            categories: desktop
                .categories()
                .map(|c| {
                    c.split(';')
                        .filter(|c| !c.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    fn is(&self, category: &str) -> bool {
        self.categories.iter().any(|c| c == category)
    }
}

/// Which application to open for `category`: the default for its file
/// types when it is one, else another that is; among those, a dedicated one
/// first. Evolution calls itself a calendar and a contact manager too, but
/// it is a mail client: opened from here, it would open on its mail, so it
/// is taken only when it is the default or nothing else is installed.
fn pick(category: &str, defaults: &[Candidate], installed: &[Candidate]) -> Option<String> {
    let fits = |c: &&Candidate| c.is(category);
    let dedicated = |c: &&Candidate| c.is(category) && !c.is("Email");
    defaults
        .iter()
        .find(fits)
        .or_else(|| installed.iter().find(dedicated))
        .or_else(|| installed.iter().find(fits))
        .map(|c| c.id.clone())
}

/// Where an application for a [`Companion`] was found, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// A desktop entry this process can launch.
    Entry(String),
    /// GNOME's own application, reached by name from a sandbox.
    Gnome,
}

/// Look for each kind's application, the way the package allows.
fn find(kind: Companion) -> Option<Found> {
    if crate::desktop::platform::is_flatpak() {
        return gnome_on_bus(kind).then_some(Found::Gnome);
    }
    if is_snap() {
        // A snap may not be allowed to list the bus; GNOME's button is then
        // shown on trust, as Settings' "Open Contacts" always was.
        return gnome_on_bus_or_unknown(kind).then_some(Found::Gnome);
    }
    let defaults: Vec<Candidate> = kind
        .mime_types()
        .iter()
        .filter_map(|t| gio::AppInfo::default_for_type(t, false))
        .filter_map(|a| Candidate::of(&a))
        .collect();
    let installed: Vec<Candidate> = gio::AppInfo::all()
        .iter()
        .filter(|a| a.should_show())
        .filter_map(Candidate::of)
        .collect();
    pick(kind.category(), &defaults, &installed).map(Found::Entry)
}

fn is_snap() -> bool {
    std::env::var_os("SNAP").is_some_and(|v| !v.is_empty())
}

/// GNOME's application for `kind` can be started or is running: a Flatpak's
/// bus proxy lists only the names it may talk to.
fn gnome_on_bus(kind: Companion) -> bool {
    bus_names().is_some_and(|names| names.iter().any(|n| n == kind.gnome().bus_name))
}

fn gnome_on_bus_or_unknown(kind: Companion) -> bool {
    bus_names().is_none_or(|names| names.iter().any(|n| n == kind.gnome().bus_name))
}

/// The session bus's activatable and current names, or `None` when the bus
/// will not say.
fn bus_names() -> Option<Vec<String>> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::fdo::DBusProxy::new(&conn).ok()?;
    let mut names: Vec<String> = proxy
        .list_activatable_names()
        .ok()?
        .into_iter()
        .map(|n| n.to_string())
        .collect();
    if let Ok(running) = proxy.list_names() {
        names.extend(running.into_iter().map(|n| n.to_string()));
    }
    Some(names)
}

thread_local! {
    /// What [`refresh`] last found, and the widgets it shows or hides.
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// A widget shown while an application is there, or (`also`) while
/// something else of its own says it should be.
struct Watched {
    kind: Option<Companion>,
    widget: glib::WeakRef<gtk::Widget>,
    also: Option<Rc<Cell<bool>>>,
}

#[derive(Default)]
struct State {
    found: [Option<Found>; 2],
    /// A widget for one kind, or (`None`) for either: the rows' list,
    /// hidden when neither application is there.
    watched: Vec<Watched>,
    /// Watches installs and removals, once.
    monitor: Option<gio::AppInfoMonitor>,
}

fn slot(kind: Companion) -> usize {
    kind as usize
}

/// Find the applications again and show the buttons that have one.
fn refresh() {
    let found = Companion::ALL.map(find);
    tracing::info!("companion apps: {found:?}");
    STATE.with_borrow_mut(|s| {
        s.found = found;
        s.watched.retain(|w| w.widget.upgrade().is_some());
        for watched in &s.watched {
            if let Some(w) = watched.widget.upgrade() {
                w.set_visible(
                    s.shows(watched.kind) || watched.also.as_ref().is_some_and(|a| a.get()),
                );
            }
        }
    });
}

impl State {
    fn shows(&self, kind: Option<Companion>) -> bool {
        match kind {
            Some(k) => self.found[slot(k)].is_some(),
            None => self.found.iter().any(Option::is_some),
        }
    }
}

/// Show `widget` only while the application for `kind` (or, for `None`,
/// either) is installed. The first call looks, once the window has had its
/// first frame, and again whenever applications are installed or removed.
pub(crate) fn watch(widget: &impl IsA<gtk::Widget>, kind: Option<Companion>) {
    watch_or(widget, kind, None);
}

/// [`watch`], and shown as well while `also` holds: the Agenda heading
/// stays while there are events to list, application or not. Whoever
/// changes `also` sets the widget's visibility with [`found`] itself.
pub(crate) fn watch_or(
    widget: &impl IsA<gtk::Widget>,
    kind: Option<Companion>,
    also: Option<Rc<Cell<bool>>>,
) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    let extra = also.as_ref().is_some_and(|a| a.get());
    let (shown, first) = STATE.with_borrow_mut(|s| {
        s.watched.push(Watched {
            kind,
            widget: widget.downgrade(),
            also,
        });
        let first = s.monitor.is_none();
        if first {
            let monitor = gio::AppInfoMonitor::get();
            monitor.connect_changed(|_| refresh());
            s.monitor = Some(monitor);
        }
        (s.shows(kind), first)
    });
    widget.set_visible(shown || extra);
    if first {
        glib::idle_add_local_once(refresh);
    }
}

/// Whether the application for `kind` has been found.
pub(crate) fn found(kind: Companion) -> bool {
    STATE.with_borrow(|s| s.found[slot(kind)].is_some())
}

/// Open the application for `kind`: the one found, else GNOME's own by the
/// ways the package allows (Settings' "Open Contacts" button calls this
/// before any header has looked).
pub(crate) fn open(kind: Companion) {
    let found = STATE.with_borrow(|s| s.found[slot(kind)].clone());
    match found {
        Some(Found::Entry(id)) => {
            let launched = gio::DesktopAppInfo::new(&id)
                .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::NotFound, &id))
                .and_then(|app| app.launch(&[], gio::AppLaunchContext::NONE));
            match launched {
                Ok(()) => tracing::info!("companion apps: opened {id}"),
                Err(e) => {
                    tracing::warn!("companion apps: {id} did not start ({e})");
                    launch_gnome(kind);
                }
            }
        }
        Some(Found::Gnome) | None => launch_gnome(kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_package_tries_the_ways_it_is_allowed() {
        assert_eq!(ways(true, false), &[Way::Activate]);
        assert_eq!(ways(false, true), &[Way::SnapLauncher, Way::Activate]);
        assert_eq!(ways(false, false), &[Way::Activate, Way::Command]);
    }

    fn app(id: &str, categories: &str) -> Candidate {
        Candidate {
            id: id.to_string(),
            categories: categories.split(';').map(str::to_string).collect(),
        }
    }

    #[test]
    fn the_default_calendar_is_taken_when_it_is_one() {
        let korganizer = app("org.kde.korganizer.desktop", "Qt;KDE;Office;Calendar");
        let gnome = app("org.gnome.Calendar.desktop", "GNOME;GTK;Utility;Calendar");
        assert_eq!(
            pick(
                "Calendar",
                std::slice::from_ref(&korganizer),
                &[gnome, korganizer.clone()]
            ),
            Some("org.kde.korganizer.desktop".into())
        );
    }

    #[test]
    fn a_default_that_is_no_calendar_is_passed_over() {
        let editor = app(
            "org.gnome.TextEditor.desktop",
            "GNOME;GTK;Utility;TextEditor",
        );
        let evolution = app(
            "org.gnome.Evolution.desktop",
            "Office;Email;Calendar;ContactManagement",
        );
        let gnome = app("org.gnome.Calendar.desktop", "GNOME;GTK;Utility;Calendar");
        assert_eq!(
            pick("Calendar", &[editor], &[evolution.clone(), gnome]),
            Some("org.gnome.Calendar.desktop".into())
        );
        assert_eq!(
            pick("ContactManagement", &[], &[evolution]),
            Some("org.gnome.Evolution.desktop".into())
        );
        assert_eq!(pick("Calendar", &[], &[]), None);
    }

    #[test]
    fn gnome_apps_are_found_at_their_bus_path() {
        assert_eq!(Companion::Calendar.gnome().bus_name, "org.gnome.Calendar");
        assert_eq!(slot(Companion::Calendar), 0);
        assert_eq!(slot(Companion::Contacts), 1);
    }
}
