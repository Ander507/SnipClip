//! What a Linux desktop does differently: clipboard change events and privacy marks on X11 and
//! Wayland, and screenshots through the desktop portal, the only way Wayland allows them.

use std::collections::HashMap;
use std::path::PathBuf;
use x11rb::connection::Connection as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const CLIPBOARD: &str = "CLIPBOARD";
/// KeePassXC, Bitwarden, KDE Wallet and others offer this next to a copied password.
const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";

pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("wayland"))
}

/// Formats on offer. None when neither Wayland nor X11 can tell.
fn clipboard_formats() -> Option<Vec<String>> {
    use wl_clipboard_rs::paste::{get_mime_types, ClipboardType, Error, Seat};
    if is_wayland() {
        match get_mime_types(ClipboardType::Regular, Seat::Unspecified) {
            Ok(types) => return Some(types.into_iter().collect()),
            Err(Error::NoSeats | Error::ClipboardEmpty | Error::NoMimeType) => return Some(vec![]),
            // GNOME offers no such protocol, but mirrors the clipboard to X11
            Err(_) => {}
        }
    }
    X11::open().ok()?.formats(CLIPBOARD).ok()
}

pub fn clipboard_is_private() -> bool {
    clipboard_formats().is_some_and(|formats| formats.iter().any(|f| f == PASSWORD_HINT))
}

/// Calls `on_change` for every copy, until the X connection ends. Refuses where X11 does not see
/// every copy: Wayland desktops other than GNOME only mirror it while an X11 window has focus.
pub fn watch_clipboard(
    ready: impl FnOnce(),
    on_change: impl FnMut(),
) -> Result<(), Box<dyn std::error::Error>> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if !x11_sees_every_copy(is_wayland(), &desktop) {
        return Err("no clipboard events on this desktop".into());
    }
    X11::open()?.watch(CLIPBOARD, ready, on_change)
}

fn x11_sees_every_copy(wayland: bool, desktop: &str) -> bool {
    !wayland || desktop.split(':').any(|d| d.eq_ignore_ascii_case("gnome"))
}

/// A connection with a window that is never shown; X11 needs one to ask for clipboard contents.
struct X11 {
    conn: RustConnection,
    window: Window,
}

impl X11 {
    fn open() -> Result<Self, Box<dyn std::error::Error>> {
        let (conn, screen) = x11rb::connect(None)?;
        let window = conn.generate_id()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            conn.setup().roots[screen].root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        conn.flush()?;
        Ok(Self { conn, window })
    }

    fn atom(&self, name: &str) -> Result<u32, Box<dyn std::error::Error>> {
        Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    fn formats(&self, selection: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let selection = self.atom(selection)?;
        if self.conn.get_selection_owner(selection)?.reply()?.owner == x11rb::NONE {
            return Ok(vec![]);
        }
        let (targets, answer) = (self.atom("TARGETS")?, self.atom("SNIPCLIP_TARGETS")?);
        self.conn
            .convert_selection(self.window, selection, targets, answer, CURRENT_TIME)?;
        self.conn.flush()?;
        // the owner is another app, which may be busy or gone
        let give_up = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < give_up {
            match self.conn.poll_for_event()? {
                Some(Event::SelectionNotify(e)) if e.property == x11rb::NONE => return Ok(vec![]),
                Some(Event::SelectionNotify(_)) => {
                    let list = self
                        .conn
                        .get_property(true, self.window, answer, AtomEnum::ANY, 0, 1024)?
                        .reply()?;
                    return list
                        .value32()
                        .into_iter()
                        .flatten()
                        .map(|atom| {
                            let name = self.conn.get_atom_name(atom)?.reply()?.name;
                            Ok(String::from_utf8_lossy(&name).into_owned())
                        })
                        .collect();
                }
                Some(_) => {}
                None => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        Err("the app that owns the clipboard does not answer".into())
    }

    fn watch(
        &self,
        selection: &str,
        ready: impl FnOnce(),
        mut on_change: impl FnMut(),
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.conn.xfixes_query_version(5, 0)?.reply()?;
        self.conn
            .xfixes_select_selection_input(
                self.window,
                self.atom(selection)?,
                SelectionEventMask::SET_SELECTION_OWNER,
            )?
            .check()?;
        ready();
        loop {
            if let Event::XfixesSelectionNotify(_) = self.conn.wait_for_event()? {
                on_change();
            }
        }
    }
}

/// Let the desktop take a screenshot with its own area picker. None when the user cancels.
/// The file belongs to the caller.
pub fn portal_screenshot() -> Result<Option<PathBuf>, String> {
    portal_screenshot_on(&zbus::blocking::Connection::session().map_err(portal_error)?)
}

fn portal_error(e: zbus::Error) -> String {
    format!("Your desktop could not take a screenshot. It needs xdg-desktop-portal ({e})")
}

fn portal_screenshot_on(
    bus: &zbus::blocking::Connection,
) -> Result<Option<PathBuf>, String> {
    use zbus::blocking::Proxy;
    const PORTAL: &str = "org.freedesktop.portal.Desktop";

    // Listen before asking: the answer can arrive at once
    let token = format!("snipclip{}", uuid::Uuid::new_v4().simple());
    let me = bus.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_"));
    let request = format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        me.unwrap_or_default()
    );
    let mut answers = Proxy::new(bus, PORTAL, request, "org.freedesktop.portal.Request")
        .and_then(|p| p.receive_signal("Response"))
        .map_err(portal_error)?;

    let options: HashMap<&str, Value> = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("interactive", Value::from(true)),
    ]);
    let _: OwnedObjectPath = Proxy::new(
        bus,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
    )
    .and_then(|p| p.call("Screenshot", &("", options)))
    .map_err(portal_error)?;

    let answer = answers.next().ok_or("the desktop closed the connection")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) =
        answer.body().deserialize().map_err(portal_error)?;
    match code {
        0 => {}
        1 => return Ok(None),
        _ => return Err("Your desktop could not take the screenshot".into()),
    }
    let uri = results
        .get("uri")
        .and_then(|v| v.downcast_ref::<&str>().ok())
        .ok_or("the desktop returned no screenshot")?;
    tauri::Url::parse(uri)
        .ok()
        .and_then(|u| u.to_file_path().ok())
        .map(Some)
        .ok_or_else(|| format!("unexpected screenshot location: {uri}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xproto::{PropMode, SelectionNotifyEvent, SELECTION_NOTIFY_EVENT};
    use x11rb::wrapper::ConnectionExt as _;

    /// Own `selection` and offer `formats`, without touching the real clipboard.
    fn offer(selection: &str, formats: &[&str]) {
        let x = X11::open().unwrap();
        let name = x.atom(selection).unwrap();
        let formats: Vec<u32> = formats.iter().map(|f| x.atom(f).unwrap()).collect();
        x.conn.set_selection_owner(x.window, name, CURRENT_TIME).unwrap().check().unwrap();
        std::thread::spawn(move || loop {
            let Ok(Event::SelectionRequest(r)) = x.conn.wait_for_event() else {
                continue;
            };
            x.conn
                .change_property32(PropMode::REPLACE, r.requestor, r.property, AtomEnum::ATOM, &formats)
                .unwrap();
            let done = SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: r.time,
                requestor: r.requestor,
                selection: r.selection,
                target: r.target,
                property: r.property,
            };
            x.conn.send_event(false, r.requestor, EventMask::NO_EVENT, done).unwrap();
            x.conn.flush().unwrap();
        });
    }

    #[test]
    #[ignore = "needs an X server"]
    fn formats_on_offer_are_read_from_x11() {
        assert!(X11::open().unwrap().formats("SNIPCLIP_TEST_NONE").unwrap().is_empty());
        offer("SNIPCLIP_TEST_A", &["UTF8_STRING", PASSWORD_HINT]);
        assert_eq!(
            X11::open().unwrap().formats("SNIPCLIP_TEST_A").unwrap(),
            ["UTF8_STRING", PASSWORD_HINT]
        );
    }

    #[test]
    #[ignore = "needs an X server"]
    fn every_copy_is_reported() {
        let (seen, changes) = std::sync::mpsc::channel();
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            X11::open()
                .unwrap()
                .watch("SNIPCLIP_TEST_B", || ready.send(()).unwrap(), || seen.send(()).unwrap())
                .unwrap()
        });
        started.recv().unwrap();
        for _ in 0..2 {
            offer("SNIPCLIP_TEST_B", &["UTF8_STRING"]);
            changes.recv_timeout(std::time::Duration::from_secs(2)).expect("change reported");
        }
    }

    #[test]
    fn x11_events_are_trusted_only_where_they_are_complete() {
        assert!(x11_sees_every_copy(false, "KDE"));
        assert!(x11_sees_every_copy(true, "ubuntu:GNOME"));
        assert!(!x11_sees_every_copy(true, "KDE"));
        assert!(!x11_sees_every_copy(true, "sway"));
    }

    /// Stands in for the desktop: answers with `code` and a file.
    struct Portal(u32);

    #[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
    impl Portal {
        async fn screenshot(
            &self,
            _parent: &str,
            options: HashMap<String, OwnedValue>,
            #[zbus(header)] header: zbus::message::Header<'_>,
            #[zbus(connection)] bus: &zbus::Connection,
        ) -> OwnedObjectPath {
            assert!(options["interactive"].downcast_ref::<bool>().unwrap());
            let sender = header.sender().unwrap().trim_start_matches(':').replace('.', "_");
            let token = options["handle_token"].downcast_ref::<&str>().unwrap();
            let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let results = HashMap::from([("uri", Value::from("file:///tmp/My%20shot.png"))]);
            bus.emit_signal(
                None::<&str>,
                path.as_str(),
                "org.freedesktop.portal.Request",
                "Response",
                &(self.0, results),
            )
            .await
            .unwrap();
            OwnedObjectPath::try_from(path).unwrap()
        }
    }

    // Run under `dbus-run-session`, or a real desktop would be asked for a screenshot.
    #[test]
    #[ignore = "needs a private D-Bus session"]
    fn the_portal_screenshot_is_found_and_cancelling_is_not_an_error() {
        for (code, expected) in [(0, Some(PathBuf::from("/tmp/My shot.png"))), (1, None)] {
            let _portal = zbus::blocking::connection::Builder::session()
                .unwrap()
                .name("org.freedesktop.portal.Desktop")
                .unwrap()
                .serve_at("/org/freedesktop/portal/desktop", Portal(code))
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(portal_screenshot().unwrap(), expected);
        }
    }
}
