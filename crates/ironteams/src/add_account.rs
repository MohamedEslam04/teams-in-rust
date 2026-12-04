//! "Add account" in Settings: a real sign-in for the kind the user picks, run beside the account
//! that is open. The device code (work), the browser (work, for an organization that refuses
//! the code) or the browser of a personal Microsoft account (Teams free) signs in with an
//! endpoint id of its own; the label of the account comes from who signed in (the sign-in name,
//! else the display name), and the new account is saved with its token without becoming the
//! active one: Settings offers "Switch now" (the relaunch switch, `ui::settings::switch`). An
//! account that is already in the config only gets a fresh token (and is switched to).
//!
//! The sign-in runs on a thread of its own with a small runtime and reports through a channel
//! that Settings reads on a timer (`ui::settings::add`), so the dialog shows the code or the
//! browser step, an error, and stops it with Cancel.

use crate::ui::settings::{AddKind, AddProgress, AddSession};
use std::sync::mpsc::{Sender, channel};
use teams_proto::Client;

/// Who signed in, as far as it is known.
struct Identity {
    mri: String,
    name: Option<String>,
    email: Option<String>,
    epid: String,
    personal: bool,
}

/// Starts the sign-in for `kind` on a thread of its own.
pub fn start(kind: AddKind) -> AddSession {
    let (tx, rx) = channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tracing::info!(?kind, "add account: starting");
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                let _ = tx.send(AddProgress::Failed(format!("Sign-in failed: {err}")));
                return;
            }
        };
        rt.block_on(async {
            tokio::select! {
                done = run(kind, &tx) => {
                    let last = match done {
                        Ok(added) => added,
                        Err(err) => {
                            tracing::warn!(%err, "add account: sign-in failed");
                            AddProgress::Failed(crate::sign_in_failure::describe(&err).message)
                        }
                    };
                    let _ = tx.send(last);
                }
                _ = stopped => tracing::info!("add account: cancelled"),
            }
        });
    });
    let stop = std::sync::Mutex::new(Some(stop));
    AddSession {
        progress: rx,
        cancel: Box::new(move || {
            if let Some(s) = stop.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = s.send(());
            }
        }),
    }
}

async fn run(kind: AddKind, tx: &Sender<AddProgress>) -> anyhow::Result<AddProgress> {
    // The new account signs in as a fresh one: its own endpoint id, the default tenant.
    let cfg = session::Config::default();
    let client = match kind {
        AddKind::Work => {
            let tx = tx.clone();
            Client::sign_in_device_code(&cfg.tenant, &cfg.epid, move |dc| {
                let _ = tx.send(AddProgress::Code {
                    user_code: dc.user_code.clone(),
                    url: dc.verification_url.clone(),
                });
            })
            .await?
        }
        AddKind::WorkBrowser => {
            crate::fresh_sign_in::browser_client(&cfg, || {
                let _ = tx.send(AddProgress::Browser { url: String::new() });
            })
            .await?
        }
        AddKind::Personal => {
            crate::fresh_sign_in::forget_adding_profile(&session::Paths::new()?.data_dir);
            crate::fresh_sign_in::personal_client(
                &cfg,
                crate::fresh_sign_in::ADDING_PROFILE,
                || {
                    let _ = tx.send(AddProgress::Browser { url: String::new() });
                },
            )
            .await?
        }
    };
    let _ = tx.send(AddProgress::Saving);
    let mri = client.self_mri().await?;
    let profile = client
        .profiles(std::slice::from_ref(&mri))
        .await
        .ok()
        .and_then(|p| p.into_iter().next());
    let id = Identity {
        mri,
        name: profile
            .as_ref()
            .map(|p| p.display_name.clone())
            .filter(|n| !n.is_empty()),
        email: profile.and_then(|p| p.upn.or(p.email)),
        epid: cfg.epid.clone(),
        personal: kind == AddKind::Personal,
    };
    let paths = session::Paths::new()?;
    let (label, existed) = paths.update_config(|c| record(c, &id))?;
    if id.personal {
        crate::fresh_sign_in::adopt_personal_profile(&paths.data_dir, &label);
    }
    // The token goes under the account's own label. The running account's is saved by its
    // engine, so a sign-in to it only switches.
    let saved = paths.load_config()?;
    if !(existed && saved.account == label) {
        let mut as_account = saved.clone();
        as_account.switch_account(&label)?;
        session::persist(&as_account, &client).await?;
    }
    tracing::info!(existed, personal = id.personal, "add account: added");
    Ok(AddProgress::Added {
        name: id.name.unwrap_or_else(|| label.clone()),
        email: id.email.unwrap_or_default(),
        label,
        existed,
    })
}

/// Puts the signed-in account in the config: the account with the same MRI when there is one
/// (its sign-in name and endpoint id are refreshed), else a new one next to the others. Nothing
/// becomes active. Returns the label and whether the account existed.
fn record(cfg: &mut session::Config, id: &Identity) -> session::Result<(String, bool)> {
    cfg.sync_active();
    let known = cfg
        .usable_accounts()
        .find(|a| a.self_mri.as_deref() == Some(id.mri.as_str()))
        .map(|a| a.label.clone());
    let existed = known.is_some();
    let label = match known {
        Some(l) => l,
        None => {
            let label = free_label(cfg, &label_for(id.email.as_deref(), id.name.as_deref()));
            if id.personal {
                cfg.add_personal_account(&label)?;
            } else {
                cfg.add_account(&label)?;
            }
            session::allow_account_tokens(&label);
            label
        }
    };
    if let Some(a) = cfg.accounts.iter_mut().find(|a| a.label == label) {
        a.self_mri = Some(id.mri.clone());
        if id.name.is_some() {
            a.display_name = id.name.clone();
        }
        if id.email.is_some() {
            a.upn = id.email.clone();
        }
        a.epid = id.epid.clone();
    }
    Ok((label, existed))
}

/// A keyring label from the sign-in name (else the display name): letters, digits, `.`, `_` and
/// `-`, at most 64 characters. Anything else becomes `-`; nothing left says `account`.
fn label_for(email: Option<&str>, name: Option<&str>) -> String {
    let source = email.filter(|e| !e.is_empty()).or(name).unwrap_or_default();
    let label: String = source
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() {
        "account".into()
    } else {
        label.to_string()
    }
}

/// `base`, or `base-2`, `base-3`, ... when that label is taken (kept within 64 characters).
fn free_label(cfg: &session::Config, base: &str) -> String {
    let mut label = base.to_string();
    let mut n = 1;
    while cfg.account_by_label(&label).is_some() {
        n += 1;
        let suffix = format!("-{n}");
        let keep: String = base.chars().take(64 - suffix.len()).collect();
        label = format!("{keep}{suffix}");
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(mri: &str, email: Option<&str>, personal: bool) -> Identity {
        Identity {
            mri: mri.into(),
            name: Some("Sam Example".into()),
            email: email.map(str::to_owned),
            epid: "11111111-2222-3333-4444-555555555555".into(),
            personal,
        }
    }

    #[test]
    fn the_label_comes_from_the_sign_in_name_then_the_display_name() {
        assert_eq!(
            label_for(Some("sam@example.invalid"), Some("Sam")),
            "sam-example.invalid"
        );
        assert_eq!(label_for(None, Some("Sam Example")), "Sam-Example");
        assert_eq!(label_for(Some(""), None), "account");
        assert_eq!(label_for(Some("@@@"), None), "account");
        assert_eq!(label_for(Some("a".repeat(100).as_str()), None).len(), 64);
    }

    #[test]
    fn a_new_account_is_added_beside_the_active_one_and_not_activated() {
        let mut cfg = session::Config::default();
        let work = cfg.account.clone();
        let (label, existed) = record(
            &mut cfg,
            &id("8:orgid:aaa", Some("sam@example.invalid"), false),
        )
        .unwrap();
        assert!(!existed);
        assert_eq!(label, "sam-example.invalid");
        assert_eq!(cfg.account, work, "the open account stays active");
        let a = cfg.account_by_label(&label).unwrap();
        assert!(!a.is_personal());
        assert_eq!(a.self_mri.as_deref(), Some("8:orgid:aaa"));
        assert_eq!(a.display_name.as_deref(), Some("Sam Example"));
        assert_eq!(a.upn.as_deref(), Some("sam@example.invalid"));
        assert_eq!(a.epid, "11111111-2222-3333-4444-555555555555");
    }

    #[test]
    fn a_personal_account_is_added_as_teams_free() {
        let mut cfg = session::Config::default();
        let (label, _) = record(
            &mut cfg,
            &id("8:live:sam", Some("sam@outlook.invalid"), true),
        )
        .unwrap();
        assert!(cfg.account_by_label(&label).unwrap().is_personal());
        assert!(!cfg.is_personal(), "the active work account is unchanged");
    }

    #[test]
    fn signing_in_again_finds_the_account_by_who_it_is() {
        let mut cfg = session::Config::default();
        let (first, _) = record(
            &mut cfg,
            &id("8:orgid:aaa", Some("sam@example.invalid"), false),
        )
        .unwrap();
        let (again, existed) = record(
            &mut cfg,
            &id("8:orgid:aaa", Some("sam@example.invalid"), false),
        )
        .unwrap();
        assert!(existed);
        assert_eq!(first, again);
        assert_eq!(cfg.usable_accounts().count(), 2, "no second entry");
    }

    #[test]
    fn two_people_with_one_name_get_two_labels() {
        let mut cfg = session::Config::default();
        let (a, _) = record(&mut cfg, &id("8:orgid:aaa", None, false)).unwrap();
        let (b, _) = record(&mut cfg, &id("8:orgid:bbb", None, false)).unwrap();
        assert_eq!(a, "Sam-Example");
        assert_eq!(b, "Sam-Example-2");
    }
}
