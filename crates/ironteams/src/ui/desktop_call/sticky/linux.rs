//! Every workspace, and above the other apps, on Linux. The window is made always-on-top, but that
//! is asked before the window manager knows the window, so it is asked again here (KWin dropped
//! it, seen live). The window runs on X11 (XWayland on a Wayland session), but not every
//! desktop reads the X11 hint for it:
//!
//! - KDE ignores it (KWin 6.8, probed): a KWin script, loaded over D-Bus, sets `onAllDesktops`.
//! - Sway and Hyprland have their own "sticky" and "pin", through their sockets.
//! - The others (GNOME, XFCE, Cinnamon, MATE, i3...) read `_NET_WM_DESKTOP` and
//!   `_NET_WM_STATE_STICKY`. It is also what is tried when one of the above fails, and in a
//!   Flatpak, whose sandbox reaches neither KWin nor the sockets.
//!
//! All of it runs on a thread of its own: nothing here waits on the UI thread.

use super::failed;
use std::error::Error;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

type Outcome = Result<(), Box<dyn Error>>;

/// How long the window manager has to take the new window in.
const SETTLE: Duration = Duration::from_secs(3);
/// How often it is asked again until then.
const ASK_EVERY: Duration = Duration::from_millis(100);
/// How long a D-Bus or socket answer may take.
const ANSWER: Duration = Duration::from_secs(5);

/// What the choice of a way depends on.
#[derive(Default)]
struct Session<'a> {
    /// `XDG_CURRENT_DESKTOP`: names separated by colons.
    desktop: &'a str,
    /// In a Flatpak.
    sandboxed: bool,
    /// `SWAYSOCK`.
    sway: &'a str,
    /// `HYPRLAND_INSTANCE_SIGNATURE`.
    hyprland: &'a str,
    /// `XDG_RUNTIME_DIR`.
    runtime: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
enum Way {
    KWin,
    Sway(PathBuf),
    Hyprland(PathBuf),
    X11,
}

/// The way for this session. The desktop's name goes first: `SWAYSOCK` may be left in the
/// environment by an earlier session.
fn choose(s: &Session) -> Way {
    if s.sandboxed {
        Way::X11
    } else if s.desktop.split(':').any(|d| d.eq_ignore_ascii_case("kde")) {
        Way::KWin
    } else if !s.hyprland.is_empty() && !s.runtime.is_empty() {
        let dir = Path::new(s.runtime).join("hypr").join(s.hyprland);
        Way::Hyprland(dir.join(".socket.sock"))
    } else if !s.sway.is_empty() {
        Way::Sway(s.sway.into())
    } else {
        Way::X11
    }
}

/// Puts our X11 window `id`, titled `caption`, on every workspace and above the other apps (Sway's
/// sticky and Hyprland's pinned windows float above already). Returns at once.
pub(super) fn stick(id: u32, caption: String) {
    let spawned = std::thread::Builder::new()
        .name("call-window-sticky".into())
        .spawn(move || run(id, &caption));
    if let Err(e) = spawned {
        failed(e);
    }
}

fn run(id: u32, caption: &str) {
    let env = |name| std::env::var(name).unwrap_or_default();
    let runtime = env("XDG_RUNTIME_DIR");
    let way = choose(&Session {
        desktop: &env("XDG_CURRENT_DESKTOP"),
        sandboxed: Path::new("/.flatpak-info").exists(),
        sway: &env("SWAYSOCK"),
        hyprland: &env("HYPRLAND_INSTANCE_SIGNATURE"),
        runtime: &runtime,
    });
    let pid = std::process::id();
    let done = match &way {
        Way::KWin => kwin(&runtime, pid, caption),
        Way::Sway(socket) => sway(socket, pid, caption),
        Way::Hyprland(socket) => hyprland(socket, pid, caption),
        Way::X11 => x11(id),
    };
    match done {
        Ok(()) => tracing::info!(?way, "desktop call window asked onto every workspace"),
        Err(e) => {
            failed(format!("{way:?}: {e}"));
            if way != Way::X11
                && let Err(e) = x11(id)
            {
                tracing::debug!(error = %e, "desktop call window: the X11 hint failed too");
            }
        }
    }
}

/// Asks until `ask` says it is done, for as long as the window manager has.
fn until(mut ask: impl FnMut() -> Result<bool, Box<dyn Error>>) -> Outcome {
    let started = std::time::Instant::now();
    while !ask()? {
        if started.elapsed() >= SETTLE {
            return Err("the window manager did not show the window".into());
        }
        std::thread::sleep(ASK_EVERY);
    }
    Ok(())
}

// --- KWin ---

/// A JavaScript string of `text`: everything but ASCII letters, digits and spaces as `\uXXXX`, so
/// nothing in it can end the string.
fn js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for unit in text.encode_utf16() {
        match u8::try_from(unit) {
            Ok(c) if c.is_ascii_alphanumeric() || c == b' ' => out.push(c.into()),
            _ => out.push_str(&format!("\\u{unit:04x}")),
        }
    }
    out.push('"');
    out
}

/// The KWin script: our window on all desktops and kept above, whether KWin has it already or gets it while the
/// script is loaded. KWin may add to a caption (" <2>"), so its start is compared. `clientList` and
/// `clientAdded` are Plasma 5's names.
fn kwin_script(pid: u32, caption: &str) -> String {
    let title = js_string(caption);
    format!(
        r#"(function () {{
    function stick(w) {{
        if (w && w.pid === {pid} && String(w.caption).indexOf({title}) === 0) {{
            w.onAllDesktops = true;
            w.keepAbove = true;
        }}
    }}
    (workspace.windowAdded || workspace.clientAdded).connect(stick);
    var all = workspace.windowList ? workspace.windowList() : workspace.clientList();
    for (var i = 0; i < all.length; i++) {{
        stick(all[i]);
    }}
}})();
"#
    )
}

fn kwin(runtime: &str, pid: u32, caption: &str) -> Outcome {
    if runtime.is_empty() {
        return Err("no XDG_RUNTIME_DIR for the KWin script".into());
    }
    // KWin refuses a second script of the same name, and a call can open the window twice within
    // the time a script stays loaded.
    static RUN: AtomicU32 = AtomicU32::new(0);
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let name = format!("ironteams-call-window-{pid}-{n}");
    let dir = Path::new(runtime).join("ironteams");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let file = dir.join(format!("{name}.js"));
    std::fs::write(&file, kwin_script(pid, caption))?;
    let done = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| rt.block_on(run_kwin_script(&file, &name)));
    let _ = std::fs::remove_file(&file);
    done
}

async fn run_kwin_script(file: &Path, name: &str) -> Outcome {
    const KWIN: Option<&str> = Some("org.kde.KWin");
    const SCRIPTING: Option<&str> = Some("org.kde.kwin.Scripting");
    const SCRIPT: Option<&str> = Some("org.kde.kwin.Script");
    let file = file.to_str().ok_or("the script's path is not UTF-8")?;
    let conn = zbus::connection::Builder::session()?
        .method_timeout(ANSWER)
        .build()
        .await?;
    let id: i32 = conn
        .call_method(KWIN, "/Scripting", SCRIPTING, "loadScript", &(file, name))
        .await?
        .body()
        .deserialize()?;
    if id < 0 {
        return Err("KWin did not load the script".into());
    }
    let mut ran = conn
        .call_method(KWIN, format!("/Scripting/Script{id}"), SCRIPT, "run", &())
        .await;
    if ran.is_err() {
        // The script's path in older Plasma 5 versions.
        ran = conn
            .call_method(KWIN, format!("/{id}"), SCRIPT, "run", &())
            .await;
    }
    if ran.is_ok() {
        tokio::time::sleep(SETTLE).await;
    }
    conn.call_method(KWIN, "/Scripting", SCRIPTING, "unloadScript", &(name,))
        .await?;
    ran?;
    Ok(())
}

// --- Sway ---

/// The Sway command for our window. The title is a regular expression in quotes: anything in it
/// but letters, digits and spaces becomes `.` (any character).
fn sway_command(pid: u32, caption: &str) -> String {
    let title: String = caption
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' {
                c
            } else {
                '.'
            }
        })
        .collect();
    // Only a floating window can be sticky.
    format!("[pid={pid} title=\"^{title}$\"] floating enable, sticky enable")
}

/// One RUN_COMMAND message of the i3/Sway protocol: the magic, the length, the type (0), the text.
fn sway_message(command: &str) -> Vec<u8> {
    let mut m = b"i3-ipc".to_vec();
    m.extend_from_slice(&(command.len() as u32).to_ne_bytes());
    m.extend_from_slice(&0u32.to_ne_bytes());
    m.extend_from_slice(command.as_bytes());
    m
}

/// Whether every command of a RUN_COMMAND reply succeeded (none does while no window matches).
fn sway_succeeded(reply: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(reply)
        .ok()
        .and_then(|v| {
            let all = v.as_array()?;
            Some(!all.is_empty() && all.iter().all(|r| r["success"] == true))
        })
        .unwrap_or(false)
}

fn connect(socket: &Path) -> std::io::Result<UnixStream> {
    let s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(ANSWER))?;
    s.set_write_timeout(Some(ANSWER))?;
    Ok(s)
}

fn sway(socket: &Path, pid: u32, caption: &str) -> Outcome {
    let message = sway_message(&sway_command(pid, caption));
    until(|| {
        let mut s = connect(socket)?;
        s.write_all(&message)?;
        let mut header = [0u8; 14];
        s.read_exact(&mut header)?;
        let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]);
        let mut reply = Vec::new();
        s.take(len.into()).read_to_end(&mut reply)?;
        Ok(sway_succeeded(&reply))
    })
}

// --- Hyprland ---

/// What puts our window on every workspace, from the answer to `j/clients`: `None` while Hyprland
/// does not list the window. Both dispatchers toggle, so each is left out when its state is right
/// already. Each step in the Lua form of today's Hyprland, then in the form before it.
fn hyprland_steps(clients: &str, pid: u32, caption: &str) -> Option<Vec<[String; 2]>> {
    let clients: serde_json::Value = serde_json::from_str(clients).ok()?;
    let ours = clients
        .as_array()?
        .iter()
        .find(|c| c["pid"] == pid && c["title"] == caption)?;
    let address = ours["address"].as_str()?;
    let hex = address.strip_prefix("0x")?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let step = |lua: &str, old: &str| {
        [
            format!("dispatch hl.dsp.window.{lua}({{ window = \"address:0x{hex}\" }})"),
            format!("dispatch {old} address:0x{hex}"),
        ]
    };
    let mut steps = Vec::new();
    // Only a floating window can be pinned.
    if ours["floating"] != true {
        steps.push(step("float", "togglefloating"));
    }
    if ours["pinned"] != true {
        steps.push(step("pin", "pin"));
    }
    Some(steps)
}

/// One request, one connection: Hyprland answers and closes it.
fn hyprland_ask(socket: &Path, request: &str) -> std::io::Result<String> {
    let mut s = connect(socket)?;
    s.write_all(request.as_bytes())?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    Ok(reply)
}

fn hyprland(socket: &Path, pid: u32, caption: &str) -> Outcome {
    let mut steps = Vec::new();
    until(|| {
        let clients = hyprland_ask(socket, "j/clients")?;
        let found = hyprland_steps(&clients, pid, caption);
        let there = found.is_some();
        steps = found.unwrap_or_default();
        Ok(there)
    })?;
    for [lua, old] in steps {
        if hyprland_ask(socket, &lua)?.trim() != "ok" {
            let reply = hyprland_ask(socket, &old)?;
            if reply.trim() != "ok" {
                return Err(format!("Hyprland refused: {}", reply.trim()).into());
            }
        }
    }
    Ok(())
}

// --- X11 hints ---

/// The window managers' client messages (EWMH), sent once the window is on screen: before that
/// the window manager does not know the window and drops them.
fn x11(id: u32) -> Outcome {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask, MapState};
    /// `_NET_WM_DESKTOP`: all desktops.
    const ALL: u32 = u32::MAX;
    /// `_NET_WM_STATE`: add this state.
    const ADD: u32 = 1;
    /// Both: the request comes from an application.
    const APPLICATION: u32 = 1;

    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let mut gone = false;
    until(|| match conn.get_window_attributes(id)?.reply() {
        Ok(a) => Ok(a.map_state == MapState::VIEWABLE),
        // Closed meanwhile: nothing left to do.
        Err(_) => {
            gone = true;
            Ok(true)
        }
    })?;
    if gone {
        return Ok(());
    }
    let atom = |name: &str| -> Result<u32, Box<dyn Error>> {
        Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    };
    let sticky = atom("_NET_WM_STATE_STICKY")?;
    let above = atom("_NET_WM_STATE_ABOVE")?;
    for (kind, data) in [
        ("_NET_WM_DESKTOP", [ALL, APPLICATION, 0, 0, 0]),
        ("_NET_WM_STATE", [ADD, sticky, above, APPLICATION, 0]),
    ] {
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            ClientMessageEvent::new(32, id, atom(kind)?, data),
        )?
        .check()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kde_goes_through_kwin_whatever_an_earlier_session_left_behind() {
        let s = Session {
            desktop: "KDE",
            sway: "/run/user/1000/sway.sock",
            hyprland: "abc",
            runtime: "/run/user/1000",
            ..Session::default()
        };
        assert_eq!(choose(&s), Way::KWin);
        let s = Session {
            desktop: "nobara:kde",
            ..Session::default()
        };
        assert_eq!(choose(&s), Way::KWin);
    }

    #[test]
    fn sway_and_hyprland_go_through_their_sockets() {
        let s = Session {
            desktop: "sway:wlroots",
            sway: "/run/user/1000/sway.sock",
            ..Session::default()
        };
        assert_eq!(choose(&s), Way::Sway("/run/user/1000/sway.sock".into()));
        let s = Session {
            desktop: "Hyprland",
            hyprland: "abc",
            runtime: "/run/user/1000",
            ..Session::default()
        };
        assert_eq!(
            choose(&s),
            Way::Hyprland("/run/user/1000/hypr/abc/.socket.sock".into())
        );
    }

    #[test]
    fn every_other_desktop_and_a_flatpak_get_the_x11_hints() {
        for desktop in [
            "",
            "GNOME",
            "ubuntu:GNOME",
            "XFCE",
            "X-Cinnamon",
            "MATE",
            "i3",
        ] {
            let s = Session {
                desktop,
                ..Session::default()
            };
            assert_eq!(choose(&s), Way::X11, "{desktop:?}");
        }
        let s = Session {
            desktop: "KDE",
            sandboxed: true,
            ..Session::default()
        };
        assert_eq!(choose(&s), Way::X11);
    }

    #[test]
    fn the_kwin_script_names_our_window_only() {
        let js = kwin_script(4242, "IronTeams call");
        assert!(js.contains("w.pid === 4242"), "{js}");
        assert!(js.contains(r#"indexOf("IronTeams call") === 0"#), "{js}");
        assert!(js.contains("w.onAllDesktops = true;"), "{js}");
        assert!(js.contains("w.keepAbove = true;"), "{js}");
        // The braces of `format!` came out single.
        assert_eq!(js.matches('{').count(), js.matches('}').count());
        assert!(!js.contains("{{") && !js.contains("}}"), "{js}");
    }

    #[test]
    fn a_caption_cannot_leave_the_kwin_script_s_string() {
        let quoted = js_string("a\"; evil(); \\ \n");
        let inner = &quoted[1..quoted.len() - 1];
        assert!(!inner.contains(['"', '\n', ';', '(']), "{quoted}");
        assert_eq!(js_string("a\"b"), r#""a\u0022b""#);
        assert_eq!(js_string("\u{645}"), r#""\u0645""#);
        assert_eq!(js_string("\u{1f4de}"), r#""\ud83d\udcde""#);
    }

    #[test]
    fn the_sway_command_floats_and_sticks_our_window() {
        assert_eq!(
            sway_command(42, "IronTeams call"),
            r#"[pid=42 title="^IronTeams call$"] floating enable, sticky enable"#
        );
        // Nothing in a title ends the quotes, the criteria or the command.
        assert_eq!(
            sway_command(42, "a\"]; exec x"),
            r#"[pid=42 title="^a... exec x$"] floating enable, sticky enable"#
        );
        assert!(sway_command(42, "مكالمة IronTeams").contains("^مكالمة IronTeams$"));
    }

    #[test]
    fn a_sway_message_has_the_protocol_s_header() {
        let m = sway_message("nop");
        assert_eq!(&m[..6], b"i3-ipc");
        assert_eq!(&m[6..10], &3u32.to_ne_bytes());
        assert_eq!(&m[10..14], &0u32.to_ne_bytes());
        assert_eq!(&m[14..], b"nop");
    }

    #[test]
    fn a_sway_reply_counts_only_when_every_command_succeeded() {
        assert!(sway_succeeded(br#"[{"success":true},{"success":true}]"#));
        assert!(!sway_succeeded(
            br#"[{"success":false,"error":"No matching node."}]"#
        ));
        assert!(!sway_succeeded(b"[]"));
        assert!(!sway_succeeded(b""));
    }

    #[test]
    fn hyprland_floats_and_pins_our_window_and_never_toggles_it_back() {
        let clients = |floating: bool, pinned: bool| {
            format!(
                r#"[{{"address":"0x1","pid":42,"title":"IronTeams","floating":false,"pinned":false}},
                    {{"address":"0xbeef","pid":42,"title":"IronTeams call","floating":{floating},"pinned":{pinned}}}]"#
            )
        };
        let pin = [
            r#"dispatch hl.dsp.window.pin({ window = "address:0xbeef" })"#.to_string(),
            "dispatch pin address:0xbeef".to_string(),
        ];
        let float = [
            r#"dispatch hl.dsp.window.float({ window = "address:0xbeef" })"#.to_string(),
            "dispatch togglefloating address:0xbeef".to_string(),
        ];
        let steps = |f, p| hyprland_steps(&clients(f, p), 42, "IronTeams call");
        assert_eq!(steps(false, false), Some(vec![float, pin.clone()]));
        assert_eq!(steps(true, false), Some(vec![pin]));
        assert_eq!(steps(true, true), Some(vec![]));
        // Not listed yet, another process's window, or no list.
        assert_eq!(hyprland_steps("[]", 42, "IronTeams call"), None);
        assert_eq!(
            hyprland_steps(&clients(true, false), 7, "IronTeams call"),
            None
        );
        assert_eq!(hyprland_steps("nope", 42, "IronTeams call"), None);
    }

    /// The real thing on X11: a window that is mapped but not taken in yet ends up on all of the
    /// window manager's desktops and kept above.
    #[test]
    #[ignore = "needs an X server and a window manager (ci.yml runs it with Xvfb and openbox)"]
    fn an_x11_window_manager_shows_the_window_on_every_desktop() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, WindowClass};
        let (conn, screen) = x11rb::connect(None).unwrap();
        let screen = &conn.setup().roots[screen];
        let id = conn.generate_id().unwrap();
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            id,
            screen.root,
            0,
            0,
            360,
            280,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )
        .unwrap();
        conn.map_window(id).unwrap().check().unwrap();
        let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
        let (desktop, client_list) = (atom(b"_NET_WM_DESKTOP"), atom(b"_NET_CLIENT_LIST"));
        let read = |window, property| {
            let r = conn
                .get_property(false, window, property, AtomEnum::ANY, 0, 64)
                .unwrap()
                .reply()
                .unwrap();
            r.value32().map(Vec::from_iter).unwrap_or_default()
        };
        x11(id).unwrap();
        until(|| Ok(read(id, desktop) == [u32::MAX])).unwrap();
        let (state, above) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_ABOVE"));
        until(|| Ok(read(id, state).contains(&above))).unwrap();
        assert!(read(screen.root, client_list).contains(&id));
    }
}
