//! Keys IronTeams grabs itself, through the `global-hotkey` crate: `RegisterHotKey` on Windows,
//! Carbon's `RegisterEventHotKey` on macOS (no Accessibility or Input Monitoring permission) and
//! `XGrabKey` on X11.
//!
//! [`Native`] must be made and used on the UI thread: on Windows the presses arrive as
//! `WM_HOTKEY` on a hidden window of the thread that made it, through that thread's message loop
//! (winit's); on macOS the Carbon handler runs on the main run loop. On X11 the crate runs its own
//! thread. A press reaches the callback given to the first [`Native::new`] of the process, on
//! that thread (Windows, macOS) or the X11 one.

use crate::{Action, Combo, Os, Status};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Mutex, Once, OnceLock};

type Sink = Box<dyn Fn(Action) + Send + Sync>;

/// Where presses go: the callback of the first [`Native::new`].
static SINK: OnceLock<Sink> = OnceLock::new();
/// The registered hot keys' ids and their actions.
static ROUTES: Mutex<Vec<(u32, Action)>> = Mutex::new(Vec::new());
/// global-hotkey takes one event handler per process.
static HANDLER: Once = Once::new();

fn route(id: u32) -> Option<Action> {
    let routes = ROUTES.lock().ok()?;
    routes.iter().find(|(r, _)| *r == id).map(|(_, a)| *a)
}

fn set_routes(routes: Vec<(u32, Action)>) {
    if let Ok(mut r) = ROUTES.lock() {
        *r = routes;
    }
}

/// The registered keys of this process.
pub struct Native {
    manager: GlobalHotKeyManager,
    held: Vec<HotKey>,
}

impl Native {
    /// Starts listening. Fails on Linux without an X server: global-hotkey's X11 thread would end
    /// quietly and every key would look registered.
    pub fn new(sink: impl Fn(Action) + Send + Sync + 'static) -> Result<Native, String> {
        #[cfg(target_os = "linux")]
        if let Err(e) = x11rb::connect(None) {
            return Err(format!("no X server: {e}"));
        }
        let _ = SINK.set(Box::new(sink));
        HANDLER.call_once(|| {
            GlobalHotKeyEvent::set_event_handler(Some(|ev: GlobalHotKeyEvent| {
                if ev.state() != HotKeyState::Pressed {
                    return;
                }
                match (route(ev.id()), SINK.get()) {
                    (Some(action), Some(sink)) => sink(action),
                    _ => tracing::debug!(id = ev.id(), "global shortcuts: a press of no action"),
                }
            }));
        });
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        Ok(Native {
            manager,
            held: Vec::new(),
        })
    }

    /// Lets go of every key, then registers `keys`. Says per action whether it worked.
    pub fn apply(&mut self, keys: &[(Action, Combo)], os: Os) -> Vec<(Action, Status)> {
        self.clear();
        let mut routes = Vec::new();
        let statuses = keys
            .iter()
            .map(|(action, combo)| {
                let status = match combo.hotkey() {
                    None => Status::Failed,
                    Some(h) => match self.manager.register(h) {
                        Ok(()) => {
                            self.held.push(h);
                            routes.push((h.id(), *action));
                            Status::Active(combo.display(os))
                        }
                        Err(global_hotkey::Error::AlreadyRegistered(_)) => Status::Taken,
                        Err(e) => {
                            tracing::warn!(action = action.id(), error = %e, "global shortcuts: could not register");
                            Status::Failed
                        }
                    },
                };
                (*action, status)
            })
            .collect();
        set_routes(routes);
        statuses
    }

    /// Lets go of every key.
    pub fn clear(&mut self) {
        set_routes(Vec::new());
        for h in self.held.drain(..) {
            if let Err(e) = self.manager.unregister(h) {
                tracing::debug!(error = %e, "global shortcuts: could not let go of a key");
            }
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.clear();
    }
}
