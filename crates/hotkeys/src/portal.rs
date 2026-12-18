//! The XDG GlobalShortcuts portal (`org.freedesktop.portal.GlobalShortcuts`): global shortcuts on
//! Wayland, where an app cannot grab keys. The desktop owns the keys: IronTeams names its actions
//! and suggests a key for each (`preferred_trigger`); the desktop asks the user to confirm the
//! first time (KDE shows a dialog), remembers the choice and reports the key it gave. The user
//! changes the keys in the desktop's own settings, which version 2 of the portal opens
//! (`ConfigureShortcuts`). KDE Plasma has it; GNOME from 48; Sway and other wlroots desktops do
//! not.
//!
//! [`start`] runs one session on the app's tokio runtime until [`Control::stop`] or the
//! [`Control`] is dropped, and tells the app what happened through the callback ([`Event`]).

use crate::{Action, Combo, Status};
use ashpd::desktop::global_shortcuts::{
    BindShortcutsOptions, ConfigureShortcutsOptions, GlobalShortcuts, NewShortcut,
};
use ashpd::desktop::{CreateSessionOptions, ResponseError};
use futures_util::StreamExt;
use tokio::sync::mpsc;

/// What the portal session tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// No GlobalShortcuts portal on this desktop; the reason is for the log.
    Unavailable(String),
    /// The keys the desktop gave (again after the user changed them in its settings).
    /// `configurable`: the desktop can open its own shortcut settings.
    Bound {
        statuses: Vec<(Action, Status)>,
        configurable: bool,
    },
    /// The user said no in the desktop's dialog.
    Denied,
    /// The session failed in another way; the reason is for the log.
    Failed(String),
    /// A key was pressed.
    Pressed(Action),
}

/// One action as the portal is asked for it.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub action: Action,
    /// What the desktop's settings and dialog show for it (translated by the app).
    pub description: String,
    /// The key suggested; the desktop may give another one, or none.
    pub preferred: Combo,
}

enum Msg {
    Configure,
    Stop,
}

/// The app's end of a running session. Dropping it ends the session.
pub struct Control {
    tx: mpsc::UnboundedSender<Msg>,
}

impl Control {
    /// Opens the desktop's own settings for these shortcuts (portal version 2).
    pub fn configure(&self) {
        let _ = self.tx.send(Msg::Configure);
    }

    /// Ends the session: the desktop stops sending the keys.
    pub fn stop(&self) {
        let _ = self.tx.send(Msg::Stop);
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a session on `rt`. `app_id` is registered with the portal first (the host app
/// registry: the desktop then names IronTeams in its dialog, not the terminal it was started from;
/// a second registration on the same connection is refused and logged, which is fine).
pub fn start(
    rt: &tokio::runtime::Handle,
    app_id: Option<String>,
    wanted: Vec<Wanted>,
    events: impl Fn(Event) + Send + Sync + 'static,
) -> Control {
    let (tx, rx) = mpsc::unbounded_channel();
    rt.spawn(run(app_id, wanted, Box::new(events), rx));
    Control { tx }
}

/// Each wanted action's status from the shortcuts the desktop reports (id, key as it shows it).
/// An action the desktop left out, or gave no key, is [`Status::NotBound`].
pub fn statuses<'a>(
    wanted: &[Action],
    bound: impl IntoIterator<Item = (&'a str, &'a str)> + Clone,
) -> Vec<(Action, Status)> {
    wanted
        .iter()
        .map(|a| {
            let key = bound
                .clone()
                .into_iter()
                .find(|(id, _)| *id == a.id())
                .map(|(_, key)| key.trim())
                .filter(|key| !key.is_empty());
            (
                *a,
                key.map_or(Status::NotBound, |k| Status::Active(k.to_owned())),
            )
        })
        .collect()
}

async fn register(id: &str) {
    match ashpd::AppID::try_from(id) {
        Ok(app) => {
            if let Err(e) = ashpd::register_host_app(app).await {
                tracing::info!(%e, "global shortcuts: portal app registration refused (done already, or an older portal)");
            }
        }
        Err(e) => tracing::warn!(%e, id, "global shortcuts: not a valid portal app id"),
    }
}

type Sink = Box<dyn Fn(Event) + Send + Sync>;

async fn run(
    app_id: Option<String>,
    wanted: Vec<Wanted>,
    events: Sink,
    mut rx: mpsc::UnboundedReceiver<Msg>,
) {
    if let Some(id) = app_id {
        register(&id).await;
    }
    let portal = match GlobalShortcuts::new().await {
        Ok(p) => p,
        Err(e) => {
            events(Event::Unavailable(e.to_string()));
            return;
        }
    };
    let session = match portal.create_session(CreateSessionOptions::default()).await {
        Ok(s) => s,
        Err(e) => {
            events(Event::Failed(format!("create session: {e}")));
            return;
        }
    };
    // Listen before binding, so no press or change is missed.
    let (activated, changed) = match (
        portal.receive_activated().await,
        portal.receive_shortcuts_changed().await,
    ) {
        (Ok(a), Ok(c)) => (a, c),
        (Err(e), _) | (_, Err(e)) => {
            events(Event::Failed(format!("signals: {e}")));
            let _ = session.close().await;
            return;
        }
    };
    let mut activated = Box::pin(activated);
    let mut changed = Box::pin(changed);
    let actions: Vec<Action> = wanted.iter().map(|w| w.action).collect();
    let new: Vec<NewShortcut> = wanted
        .iter()
        .map(|w| {
            let trigger = w.preferred.portal_trigger();
            NewShortcut::new(w.action.id(), w.description.clone())
                .preferred_trigger(trigger.as_str())
        })
        .collect();
    let configurable = portal.version() >= 2;
    let bound = portal
        .bind_shortcuts(&session, &new, None, BindShortcutsOptions::default())
        .await
        .and_then(|r| r.response());
    match bound {
        Ok(b) => events(Event::Bound {
            statuses: statuses(
                &actions,
                b.shortcuts()
                    .iter()
                    .map(|s| (s.id(), s.trigger_description())),
            ),
            configurable,
        }),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => {
            events(Event::Denied);
            let _ = session.close().await;
            return;
        }
        Err(e) => {
            events(Event::Failed(format!("bind: {e}")));
            let _ = session.close().await;
            return;
        }
    }
    // A change stream that ended is not polled again (it would answer None at once, forever).
    let mut changes_open = true;
    loop {
        tokio::select! {
            a = activated.next() => match a {
                Some(a) => match Action::from_id(a.shortcut_id()) {
                    Some(action) => events(Event::Pressed(action)),
                    None => tracing::debug!(id = a.shortcut_id(), "global shortcuts: a press of no action"),
                },
                None => {
                    events(Event::Failed("the portal stopped sending presses".into()));
                    break;
                }
            },
            c = changed.next(), if changes_open => match c {
                Some(c) => events(Event::Bound {
                    statuses: statuses(&actions, c.shortcuts().iter().map(|s| (s.id(), s.trigger_description()))),
                    configurable,
                }),
                None => changes_open = false,
            },
            msg = rx.recv() => match msg {
                Some(Msg::Configure) => {
                    if let Err(e) = portal.configure_shortcuts(&session, None, ConfigureShortcutsOptions::default()).await {
                        tracing::warn!(%e, "global shortcuts: the desktop's shortcut settings did not open");
                    }
                }
                Some(Msg::Stop) | None => break,
            },
        }
    }
    let _ = session.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_action_gets_the_key_the_desktop_gave_or_none() {
        let wanted = [Action::Microphone, Action::Camera, Action::Raise];
        let bound = [
            ("microphone", "Ctrl+Alt+Shift+M"),
            ("camera", "  "),
            ("something-else", "Meta+X"),
        ];
        assert_eq!(
            statuses(&wanted, bound.iter().map(|(a, b)| (*a, *b))),
            vec![
                (
                    Action::Microphone,
                    Status::Active("Ctrl+Alt+Shift+M".into())
                ),
                (Action::Camera, Status::NotBound),
                (Action::Raise, Status::NotBound),
            ]
        );
    }
}
