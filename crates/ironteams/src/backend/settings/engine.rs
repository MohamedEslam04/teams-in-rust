use super::*;

impl Engine {
    pub(in super::super) async fn settings_cmd(
        self: &Arc<Self>,
        cmd: SettingsCmd,
    ) -> anyhow::Result<()> {
        match cmd {
            SettingsCmd::Load => self.settings_reload(true).await,
            SettingsCmd::Redraw => {
                self.mark(|d| {
                    d.chats = true;
                    d.messages = true;
                    d.teams = true;
                    d.header = true;
                    d.activity = true;
                });
                // The panels that are not part of the render loop write their times again.
                self.push_calendar();
                self.remind_push();
                self.push_scheduled();
                #[cfg(feature = "calls")]
                self.push_calls_page();
            }
            SettingsCmd::LoadStorage => self.push_storage().await,
            SettingsCmd::ApplyMediaLimit => {
                self.sweep_cache().await;
                self.push_storage().await;
            }
            SettingsCmd::DeleteUpdateBackups => self.delete_update_backups().await?,
            SettingsCmd::RemoveTicketLink(prefix, workspace) => {
                self.tickets_remove(&prefix, &workspace);
            }
            SettingsCmd::RefreshLicense => {
                let r = self.refresh_license().await.map_err(|e| e.to_string());
                self.ui.settings_license(r);
            }
            SettingsCmd::Apply(req) => {
                // One write at a time, in the order they were made: the settings bag is written
                // whole, so an older write landing last would undo a newer one.
                let turn = self.settings_writes.lock().await;
                let r = if self.offline.load(Ordering::Relaxed) {
                    Err(anyhow::anyhow!("Not available offline."))
                } else {
                    self.client
                        .send_planned(&req)
                        .await
                        .map_err(anyhow::Error::from)
                };
                drop(turn);
                match r {
                    Ok(_) => self.ui.settings_notice("Saved to Teams.".into()),
                    Err(e) => {
                        tracing::warn!(%e, "settings write failed");
                        self.ui
                            .settings_notice(format!("Teams did not take the change: {e}"));
                    }
                }
                self.settings_reload(true).await;
            }
            SettingsCmd::SetAutoReplies(replies) => {
                let turn = self.settings_writes.lock().await;
                let r = self.set_auto_replies(&replies).await;
                drop(turn);
                // Before the read: the editor closes, so the read fills it from the mailbox.
                self.ui.settings_oof_done(r);
                self.settings_reload(false).await;
            }
            SettingsCmd::CallRules(change) => self.set_call_rule(change).await,
            SettingsCmd::ChangePhoto => self.change_photo().await,
            SettingsCmd::RemovePhoto => self.remove_photo().await,
            SettingsCmd::SetOpenChatAt(at) => {
                self.cfg.lock().unwrap().open_chat_at = at;
                self.save_cfg();
            }
            SettingsCmd::SetStatus(..)
            | SettingsCmd::SetWorkLocation(_)
            | SettingsCmd::SetStatusNote(..) => {
                let turn = self.settings_writes.lock().await;
                let r = self.set_my_presence(&cmd).await;
                drop(turn);
                // My status decides whether my reads are kept back: read it again now.
                if r.is_ok() && matches!(cmd, SettingsCmd::SetStatus(..)) {
                    crate::backend::people_presence::refresh_mine();
                }
                if let Err(e) = r {
                    tracing::warn!(%e, "could not change my status");
                    let why = format!("Could not change your status: {e}");
                    // The menu showed the picked status at once: it goes back.
                    if matches!(cmd, SettingsCmd::SetStatus(..)) {
                        self.ui.settings_status_failed(why.clone());
                    }
                    self.ui.settings_notice(why);
                }
                self.settings_reload(false).await;
            }
        }
        Ok(())
    }

    /// Reads the Teams-side settings and shows them, unless a newer read started meanwhile (an
    /// older read can see the bag from before the latest write). `remember` keeps the
    /// notification settings for the banners.
    pub(in super::super) async fn settings_reload(self: &Arc<Self>, remember: bool) {
        let ticket = self.settings_reads.fetch_add(1, Ordering::SeqCst) + 1;
        let data = self.settings_read().await;
        if self.settings_reads.load(Ordering::SeqCst) != ticket {
            return;
        }
        if remember {
            remember_notification_settings(data.notifications.clone());
            remember_priority_people(data.priority.iter().map(|(m, _)| m.clone()).collect());
        }
        // The Translate links of the messages follow what was just read or written.
        if let Some(t) = &data.translation {
            self.set_translate_settings(t.settings.clone());
        }
        self.ui.settings_server(data);
    }

    /// The translation settings and the translator's languages. A refusal leaves the section
    /// without them (the language list alone failing leaves it with the settings).
    async fn read_translation(self: &Arc<Self>) -> Option<Translation> {
        let c = &self.client;
        let (settings, languages) = tokio::join!(
            teams_proto::translate::settings(c),
            teams_proto::translate::languages(c, "en"),
        );
        let settings = settings
            .inspect_err(
                |e| tracing::warn!(%e, "settings: could not read the translation settings"),
            )
            .ok()?;
        let languages = languages
            .inspect_err(|e| match e {
                teams_proto::Error::NotForPersonal => {
                    tracing::debug!("settings: no translator languages for a Teams (free) account")
                }
                e => tracing::warn!(%e, "settings: could not read the translator languages"),
            })
            .unwrap_or_default();
        Some(Translation {
            settings,
            languages,
        })
    }

    /// The network part of the status and work location commands.
    pub(super) async fn set_my_presence(self: &Arc<Self>, cmd: &SettingsCmd) -> anyhow::Result<()> {
        if self.offline.load(Ordering::Relaxed) {
            anyhow::bail!("Not available offline.");
        }
        let c = &self.client;
        match cmd {
            SettingsCmd::SetStatus(s, _) if s.is_empty() => {
                c.reset_presence().await?;
                crate::backend::status_back::remember_set("", None);
            }
            SettingsCmd::SetStatus(s, until) => {
                let a = teams_proto::presence::Availability::from_wire(s)
                    .ok_or_else(|| anyhow::anyhow!("unknown status {s}"))?;
                c.set_presence(a, until.as_deref()).await?;
                crate::backend::status_back::remember_set(s, until.as_deref());
            }
            SettingsCmd::SetStatusNote(text, until, show) => {
                c.set_status_note(text.trim(), until.as_deref(), *show)
                    .await?
            }
            SettingsCmd::SetWorkLocation(w) => {
                let pin = work_location_pin(w)
                    .ok_or_else(|| anyhow::anyhow!("unknown work location {w}"))?;
                ::calendar::set_work_location(c, pin, end_of_today_ms()).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// The network part of saving my automatic replies; the error is in words for the editor.
    async fn set_auto_replies(
        self: &Arc<Self>,
        replies: &::calendar::AutoReplies,
    ) -> Result<(), String> {
        if self.offline.load(Ordering::Relaxed) {
            return Err("Not available offline.".into());
        }
        ::calendar::set_automatic_replies(&self.client, replies)
            .await
            .map_err(|e| {
                tracing::warn!(%e, "settings: could not save the automatic replies");
                oof_error_text(&e, true)
            })
    }

    /// The network part of "Refresh license and restart". Never runs offline (demo mode has no
    /// credentials, and the tests have no engine).
    pub(super) async fn refresh_license(self: &Arc<Self>) -> anyhow::Result<()> {
        if self.offline.load(Ordering::Relaxed) {
            anyhow::bail!("Not available offline.");
        }
        self.client.refresh_all().await?;
        let cfg = self.cfg.lock().unwrap().clone();
        session::persist(&cfg, &self.client).await?;
        Ok(())
    }

    /// Keeps the notification settings up to date for the desktop notifications: read at start
    /// and every ten minutes (a read of the properties bag, no write).
    pub(in super::super) fn start_notify_prefs(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            loop {
                match us::properties(&e.client).await {
                    Ok(p) => remember_notification_settings(Some(
                        NotificationSettings::from_properties(&p),
                    )),
                    Err(err) => tracing::debug!(%err, "notification settings not read"),
                }
                if let Ok(v) = us::contacts(&e.client, ContactList::Priority).await {
                    remember_priority_people(v);
                }
                tokio::time::sleep(std::time::Duration::from_secs(600)).await;
            }
        });
    }

    pub(super) fn display_name(&self, mri: &str) -> String {
        self.store
            .lock()
            .unwrap()
            .user(mri)
            .ok()
            .flatten()
            .map(|u| u.display_name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| mri.rsplit(':').next().unwrap_or(mri).to_string())
    }

    /// Saves the organizations Teams listed for this account in the config, so "Accounts and
    /// orgs" lists them for this account in every window and after a switch. A guest invitation
    /// not accepted yet is left out. For a personal account the list comes from the Teams free
    /// middle tier (UNVERIFIED, docs/accounts/orgs.md); a refusal there leaves the saved list.
    fn remember_orgs(&self, tenants: &[Tenant]) {
        let Some(paths) = self.cache_paths() else {
            return;
        };
        let label = self.config().account;
        let orgs: Vec<session::OrgRef> = tenants
            .iter()
            .filter(|t| t.invitation_redeemed)
            .map(session::OrgRef::from)
            .collect();
        let count = orgs.len();
        match paths.update_config(|c| Ok(c.set_account_orgs(&label, orgs))) {
            Ok(true) => tracing::info!(orgs = count, "settings: organizations saved"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "settings: organizations not saved"),
        }
    }

    pub(super) async fn settings_read(self: &Arc<Self>) -> ServerData {
        let c = &self.client;
        let mut d = ServerData {
            offline: self.offline.load(Ordering::Relaxed),
            chat_service: c.chat_service().await,
            middle_tier: c.middle_tier().await,
            me_name: self.my_name.clone(),
            ..Default::default()
        };
        if d.offline {
            return d;
        }
        let me = vec![self.me.clone()];
        // Teams free has no priority access list (its service answers 405): not asked, not
        // shown (the Privacy page leaves the section out).
        let personal = c.is_personal();
        let no_mailbox = self.calendar_no_mailbox();
        let (
            props,
            blocked,
            priority,
            tenants,
            profile,
            presence,
            installed,
            oof,
            translation,
            calls,
        ) = tokio::join!(
            us::properties(c),
            us::contacts(c, ContactList::Blocked),
            async {
                if personal {
                    Ok(Vec::new())
                } else {
                    us::contacts(c, ContactList::Priority).await
                }
            },
            c.tenants(),
            c.profiles(&me),
            c.get_presence(&me),
            app_store::installed_apps(c),
            async {
                // A guest with no mailbox here has none to read (`Engine::note_no_mailbox`).
                if no_mailbox {
                    None
                } else {
                    Some(::calendar::automatic_replies(c).await)
                }
            },
            self.read_translation(),
            self.read_call_rules(),
        );
        d.calls = calls;
        let mut err = |what: &str, e: &dyn std::fmt::Display| {
            tracing::warn!(%e, "settings: could not read {what}");
            d.errors.push(format!("Could not read {what}."));
        };
        match props {
            Ok(p) => {
                d.notifications = Some(NotificationSettings::from_properties(&p));
                let privacy = us::parse_privacy(&p);
                // The chat's read receipts follow what the account says.
                self.note_receipts_server(privacy.read_receipts);
                d.privacy = Some(privacy);
            }
            Err(e) => err("your Teams settings", &e),
        }
        let named = |v: Vec<String>| -> Vec<(String, String)> {
            v.into_iter()
                .map(|m| {
                    let n = self.display_name(&m);
                    (m, n)
                })
                .collect()
        };
        match blocked {
            Ok(v) => d.blocked = named(v),
            Err(e) => err("blocked contacts", &e),
        }
        match priority {
            Ok(v) => d.priority = named(v),
            Err(e) => err("priority access", &e),
        }
        match tenants {
            Ok(t) => {
                self.remember_orgs(&t);
                d.tenants = Some(t);
            }
            Err(e) => err("your organizations", &e),
        }
        match profile {
            Ok(p) => d.me_email = p.into_iter().next().and_then(|p| p.email),
            Err(e) => err("your profile", &e),
        }
        match presence {
            Ok(p) => {
                if let Some(p) = p.into_iter().next() {
                    // A message whose end has passed is gone, even before the service says so.
                    let note = p.note.filter(|n| {
                        let ends = crate::backend::expiry::note_ends_ms(n.expiry.as_deref());
                        !crate::backend::expiry::note_is_over(ends, teams_proto::time::now_ms())
                    });
                    d.me_status_ends = note
                        .as_ref()
                        .and_then(|n| crate::backend::expiry::note_ends_ms(n.expiry.as_deref()));
                    d.me_status = note.map(|n| n.text).filter(|t| !t.trim().is_empty());
                    d.me_presence = Some(p.availability);
                    d.me_activity = Some(p.activity);
                    d.me_work_location = p.work_location;
                }
            }
            // Teams free has no status to read yet: nothing the page should report.
            Err(teams_proto::Error::NotForPersonal) => {
                tracing::debug!("settings: no status to read for a Teams (free) account");
            }
            Err(e) => err("your status", &e),
        }
        match installed {
            Ok(apps) => {
                let mut asks: Vec<AppAsk> = apps
                    .definitions
                    .values()
                    .filter(|a| !a.device_permissions.is_empty())
                    .map(|a| AppAsk {
                        id: a.id.clone(),
                        name: a.name.clone(),
                        requested: a.device_permissions.clone(),
                    })
                    .collect();
                asks.sort_by(|a, b| a.name.cmp(&b.name));
                d.apps = asks;
            }
            Err(e) => err("your apps", &e),
        }
        // Apart from the other reads: a mailbox that refuses them is no error of the page.
        d.oof = match oof {
            None => Oof::Absent,
            Some(Ok(replies)) => Oof::Read(replies),
            Some(Err(e)) if oof_absent(&e) => {
                tracing::info!(%e, "settings: no automatic replies to offer");
                if e.is_no_mailbox() {
                    self.note_no_mailbox();
                }
                Oof::Absent
            }
            Some(Err(e)) => {
                tracing::info!(%e, "settings: automatic replies not read");
                Oof::Unavailable(oof_error_text(&e, false))
            }
        };
        d.translation = translation;
        if let Some(p) = d.privacy.as_mut() {
            p.blocked = d.blocked.iter().map(|(m, _)| m.clone()).collect();
        }
        d
    }
}
