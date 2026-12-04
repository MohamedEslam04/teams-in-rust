//! Settings › Calls, the Teams half (plans/calls.md K1.4): call forwarding, also ring, the
//! unanswered rule, the call group, delegates and the voicemail settings
//! (`teams_proto::call_settings`).
//!
//! They are read with the other Teams settings, apart: a refusal (no Teams Phone license, a
//! policy) is no error of the page. Every change goes to the engine as
//! [`SettingsCmd::CallRules`]: it looks up a typed name, reads the settings fresh, makes the one
//! change on them, sends it and reads them back, so the page shows what Teams kept (and so undoes
//! a change the page showed at once but Teams refused). The log names the setting and the outcome;
//! people are short ids and phone numbers keep only their last two digits.

use super::*;
use std::collections::HashMap;
use teams_proto::call_settings::{self as cs, Change, Permission, Target, VoiceSettings, Who};

/// Settings › Calls as read from Teams.
#[derive(Debug, Clone, Default)]
pub enum CallRules {
    #[default]
    Unread,
    Read(Box<CallRulesData>),
    /// Teams did not answer them; why, in words.
    Unavailable(String),
}

#[derive(Debug, Clone)]
pub struct CallRulesData {
    pub settings: VoiceSettings,
    /// My MRI: the writes name it.
    pub me: String,
    /// The names of the people the settings name, by MRI.
    pub names: HashMap<String, String>,
}

impl CallRulesData {
    /// What a target shows: the person's name, a number as it is, else the end of the MRI.
    pub fn name_of(&self, target: &str) -> String {
        if let Some(n) = self.names.get(target) {
            return n.clone();
        }
        match cs::who(target) {
            Who::Mri(m) => m.rsplit(':').next().unwrap_or(m.as_str()).to_owned(),
            _ => target.to_owned(),
        }
    }
}

/// The change a `call-rule` command of the page asks for: `[slot, value, text…]`.
pub fn call_change(parts: &[&str]) -> Option<Change> {
    let at = |i: usize| parts.get(i).copied().unwrap_or("");
    let (slot, value, text) = (at(0), at(1), at(2));
    let target = || Target::from_slug(value, text);
    let seconds = || value.parse::<u32>().ok();
    Some(match slot {
        "mode" => match value {
            "ring" => Change::Ring,
            "forward" => Change::ForwardTo(Target::Voicemail),
            _ => return None,
        },
        "forward" => Change::ForwardTo(target()?),
        "also" => Change::AlsoRing(target()?),
        "also-delay" => Change::AlsoRingDelay(seconds()?),
        "unanswered" => Change::Unanswered(target()?),
        "ring-for" => Change::RingFor(seconds()?),
        "group-order" => Change::GroupInOrder(value == "inOrder"),
        "group-add" => Change::GroupAdd(text.trim().to_owned()),
        "group-remove" => Change::GroupRemove(value.to_owned()),
        "vm-rule" => Change::AnswerRule(value.to_owned()),
        "vm-lang" => Change::GreetingLanguage(value.to_owned()),
        "vm-greeting" => Change::Greeting(text.to_owned()),
        "vm-oof-greeting" => Change::OofGreeting(text.to_owned()),
        "vm-oof-always" => Change::OofAlways(value == "1"),
        "vm-oof-replies" => Change::OofWithAutoReplies(value == "1"),
        "delegate-add" => Change::DelegateAdd(text.trim().to_owned()),
        "delegate-remove" => Change::DelegateRemove(value.to_owned()),
        "delegate-perm" => {
            Change::DelegateAllows(value.to_owned(), Permission::from_wire(text)?, at(3) == "1")
        }
        _ => return None,
    })
}

/// The person a typed text names among the people found: the one directory person whose email
/// or name is exactly the text. Never a guess: someone else found for the text (the old "first
/// hit") could be the wrong person to forward calls to or to make a delegate, so then the user is
/// asked to pick from the list.
pub fn choose_person(q: &str, found: &[teams_proto::people::Person]) -> Result<String, String> {
    let q = q.trim();
    let people: Vec<&teams_proto::people::Person> = found
        .iter()
        .filter(|p| matches!(cs::who(&p.mri), Who::Mri(_)))
        .collect();
    let exact: Vec<&&teams_proto::people::Person> = people
        .iter()
        .filter(|p| {
            p.email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(q))
                || p.display_name.to_lowercase() == q.to_lowercase()
        })
        .collect();
    match exact.as_slice() {
        [one] => Ok(one.mri.clone()),
        [] if people.is_empty() => Err(format!("No one in your organization matches “{q}”.")),
        [] => Err(format!(
            "No one is exactly “{q}”. Pick the person from the list."
        )),
        _ => Err(format!(
            "Several people match “{q}”. Pick the person from the list."
        )),
    }
}

/// The page's box a person change came from (`SettingsStore.field-error-key`), so a refusal
/// shows under it; "" for the other changes.
pub fn person_slot(change: &Change) -> &'static str {
    match change {
        Change::ForwardTo(Target::Person(_)) => "cs-forward",
        Change::AlsoRing(Target::Person(_)) => "cs-also",
        Change::Unanswered(Target::Person(_)) => "cs-unanswered",
        Change::GroupAdd(_) => "cs-group-add",
        Change::DelegateAdd(_) => "cs-delegate-add",
        _ => "",
    }
}

/// What the page calls each thing a delegate may do.
pub fn delegate_permission_label(p: Permission) -> &'static str {
    match p {
        Permission::MakeCalls => "Make calls for me",
        Permission::ReceiveCalls => "Take my calls",
        Permission::ManageSettings => "Change my call settings",
    }
}

/// The greeting languages offered: Teams voicemail languages that many people use, by code,
/// and the one set now when it is another.
pub fn greeting_languages(current: &str) -> Vec<(String, String)> {
    const LANGS: [(&str, &str); 15] = [
        ("ar-EG", "Arabic (Egypt)"),
        ("ar-SA", "Arabic (Saudi Arabia)"),
        ("zh-CN", "Chinese (Simplified)"),
        ("en-AU", "English (Australia)"),
        ("en-IN", "English (India)"),
        ("en-GB", "English (United Kingdom)"),
        ("en-US", "English (United States)"),
        ("fr-CA", "French (Canada)"),
        ("fr-FR", "French (France)"),
        ("de-DE", "German"),
        ("it-IT", "Italian"),
        ("ja-JP", "Japanese"),
        ("pt-BR", "Portuguese (Brazil)"),
        ("es-MX", "Spanish (Mexico)"),
        ("es-ES", "Spanish (Spain)"),
    ];
    let mut out: Vec<(String, String)> = LANGS
        .iter()
        .map(|(c, n)| (c.to_string(), n.to_string()))
        .collect();
    if !current.is_empty() && !out.iter().any(|(c, _)| c.eq_ignore_ascii_case(current)) {
        out.push((current.to_owned(), current.to_owned()));
    }
    out
}

/// A failed read or write in words for the page (numbers in the answer are kept: the page is the
/// user's own).
pub fn call_rules_error(e: &teams_proto::Error) -> String {
    match e {
        teams_proto::Error::Status {
            status: 401 | 403, ..
        } => "Teams refused: your account may need a Teams Phone license, or a policy blocks it."
            .into(),
        teams_proto::Error::Status { status: 404, .. } => {
            "Teams has no call settings for your account.".into()
        }
        other => teams_proto::logsafe::text(&other.to_string()),
    }
}

/// An error for the log: short, with numbers masked.
fn log_error(e: &dyn std::fmt::Display) -> String {
    cs::mask_digits(&teams_proto::logsafe::text(&e.to_string()))
}

impl Engine {
    /// My call settings, with the names of the people they name (the store's, else the
    /// middle tier's).
    pub(super) async fn read_call_rules(self: &Arc<Self>) -> CallRules {
        let c = &self.client;
        let settings = match c.call_settings().await {
            Ok(s) => s,
            Err(e) => {
                tracing::info!(error = %log_error(&e), "call settings: not read");
                return CallRules::Unavailable(call_rules_error(&e));
            }
        };
        let mut names = HashMap::new();
        let mut unknown = Vec::new();
        for m in settings.people() {
            let known = self
                .store
                .lock()
                .unwrap()
                .user(&m)
                .ok()
                .flatten()
                .map(|u| u.display_name)
                .filter(|n| !n.is_empty());
            match known {
                Some(n) => {
                    names.insert(m, n);
                }
                None => unknown.push(m),
            }
        }
        if !unknown.is_empty() {
            match c.profiles(&unknown).await {
                Ok(ps) => names.extend(ps.into_iter().map(|p| (p.mri, p.display_name))),
                Err(e) => tracing::debug!(error = %log_error(&e), "call settings: names not read"),
            }
        }
        let r = &settings.redirection;
        let incoming = if r.forward_enabled && r.immediate {
            "forward"
        } else {
            "ring"
        };
        let also_ring = r.also_ring().slug();
        let unanswered = r.unanswered_target().slug();
        tracing::info!(
            incoming,
            also_ring,
            unanswered,
            group = r.group.len(),
            delegates = settings.delegates.len(),
            voicemail = settings.voicemail.is_some(),
            "call settings: read"
        );
        CallRules::Read(Box::new(CallRulesData {
            settings,
            me: self.me.clone(),
            names,
        }))
    }

    /// Makes one change, says how it went, and reads the settings back.
    pub(super) async fn set_call_rule(self: &Arc<Self>, change: Change) {
        let (name, value) = (change.name(), change.log_value());
        let slot = person_slot(&change);
        let turn = self.settings_writes.lock().await;
        let r = self.send_call_rule(change).await;
        drop(turn);
        match r {
            Ok(()) => {
                tracing::info!(setting = name, value = %value, outcome = "saved", "call settings: changed");
                self.ui.settings_notice("Saved to Teams.".into());
            }
            Err(why) => {
                tracing::info!(setting = name, value = %value, outcome = "not saved", reason = %cs::mask_digits(&why), "call settings: change not saved");
                if slot.is_empty() {
                    self.ui
                        .settings_notice(format!("Teams did not take the change: {why}"));
                } else {
                    // Under the box the person was picked in.
                    self.ui.settings_notice(String::new());
                    self.ui.settings_field_error(slot.into(), why);
                }
            }
        }
        // The page shows what Teams kept: the change, or what was there before.
        self.settings_reload(false).await;
    }

    async fn send_call_rule(self: &Arc<Self>, change: Change) -> Result<(), String> {
        if self.offline.load(Ordering::Relaxed) {
            return Err("Not available offline.".into());
        }
        let query = change.person_query().map(str::to_owned);
        let change = match query {
            Some(q) => {
                let mri = self.look_up_person(&q).await?;
                change.with_person(&mri)
            }
            None => change,
        };
        let c = &self.client;
        // Fresh, so a change made elsewhere since the page was read is kept.
        let s = c.call_settings().await.map_err(|e| call_rules_error(&e))?;
        let req = cs::plan(&c.middle_tier().await, &self.me, &s, &change)?;
        c.send_planned(&req)
            .await
            .map_err(|e| call_rules_error(&e))?;
        Ok(())
    }

    /// The MRI of the person a typed email (or name) names: only someone whose email or name is
    /// exactly the text (see [`choose_person`]). The page's picker sends MRIs, so this runs for
    /// a typed address.
    async fn look_up_person(self: &Arc<Self>, q: &str) -> Result<String, String> {
        let found = self.client.search_people(&self.me, q).await.map_err(|e| {
            tracing::info!(error = %log_error(&e), "call settings: people search failed");
            format!("Could not look up “{q}”.")
        })?;
        choose_person(q, &found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_commands_become_changes() {
        let c = |p: &[&str]| call_change(p);
        assert_eq!(c(&["mode", "ring"]), Some(Change::Ring));
        assert_eq!(
            c(&["mode", "forward"]),
            Some(Change::ForwardTo(Target::Voicemail))
        );
        assert_eq!(
            c(&["forward", "person", " +1 555 "]),
            Some(Change::ForwardTo(Target::Person("+1 555".into())))
        );
        assert_eq!(
            c(&["also", "group"]),
            Some(Change::AlsoRing(Target::CallGroup))
        );
        assert_eq!(c(&["also-delay", "15"]), Some(Change::AlsoRingDelay(15)));
        assert_eq!(
            c(&["unanswered", "none"]),
            Some(Change::Unanswered(Target::Nobody))
        );
        assert_eq!(c(&["ring-for", "40"]), Some(Change::RingFor(40)));
        assert_eq!(
            c(&["group-order", "inOrder"]),
            Some(Change::GroupInOrder(true))
        );
        assert_eq!(
            c(&["group-add", "", " Ada "]),
            Some(Change::GroupAdd("Ada".into()))
        );
        assert_eq!(
            c(&["vm-lang", "ar-EG"]),
            Some(Change::GreetingLanguage("ar-EG".into()))
        );
        assert_eq!(c(&["vm-oof-always", "1"]), Some(Change::OofAlways(true)));
        assert_eq!(
            c(&["delegate-perm", "8:orgid:d", "manageSettings", "1"]),
            Some(Change::DelegateAllows(
                "8:orgid:d".into(),
                Permission::ManageSettings,
                true
            ))
        );
        assert_eq!(c(&["delegate-perm", "8:orgid:d", "fly", "1"]), None);
        assert_eq!(c(&["ring-for", "soon"]), None);
        assert_eq!(c(&["forward", "elsewhere"]), None);
        assert_eq!(c(&["nonsense"]), None);
    }

    #[test]
    fn a_target_shows_its_name_or_its_number() {
        let data = CallRulesData {
            settings: cs::parse(&serde_json::json!({"callRedirectionSettings": {}})).unwrap(),
            me: "8:orgid:me".into(),
            names: HashMap::from([("8:orgid:ada".to_owned(), "Ada Lovelace".to_owned())]),
        };
        assert_eq!(data.name_of("8:orgid:ada"), "Ada Lovelace");
        assert_eq!(data.name_of("8:orgid:unknown-1234"), "unknown-1234");
        assert_eq!(data.name_of("+15551234567"), "+15551234567");
    }

    #[test]
    fn the_greeting_languages_keep_the_current_one() {
        let l = greeting_languages("en-US");
        assert_eq!(l.len(), 15);
        assert!(l.iter().any(|(c, n)| c == "ar-EG" && n == "Arabic (Egypt)"));
        let l = greeting_languages("nb-NO");
        assert_eq!(l.last().unwrap(), &("nb-NO".to_owned(), "nb-NO".to_owned()));
    }

    fn person(mri: &str, name: &str, email: &str) -> teams_proto::people::Person {
        teams_proto::people::Person {
            mri: mri.into(),
            display_name: name.into(),
            email: Some(email.into()),
            job_title: None,
            department: None,
        }
    }

    #[test]
    fn a_typed_name_is_never_a_guess() {
        let ada = person("8:orgid:ada", "Ada Lovelace", "ada@contoso.com");
        let ada2 = person("8:orgid:ada2", "Ada Lovelace", "ada.l@contoso.com");
        let adam = person("8:orgid:adam", "Adam Smith", "adam@contoso.com");
        // An exact email or name: that person.
        assert_eq!(
            choose_person("ADA@contoso.com", &[adam.clone(), ada.clone()]),
            Ok("8:orgid:ada".to_owned())
        );
        assert_eq!(
            choose_person("ada lovelace", &[adam.clone(), ada.clone()]),
            Ok("8:orgid:ada".to_owned())
        );
        // Found, but nobody is exactly the text: the user has to pick (no first hit taken).
        let e = choose_person("Ad", &[adam.clone(), ada.clone()]).unwrap_err();
        assert!(e.contains("Pick the person from the list"), "{e}");
        // Two people with the same name: ambiguous, the user has to pick.
        let e = choose_person("Ada Lovelace", &[ada, ada2]).unwrap_err();
        assert!(e.contains("Several people match"), "{e}");
        // Nobody.
        let e = choose_person("zed", &[]).unwrap_err();
        assert!(e.contains("No one in your organization"), "{e}");
    }

    #[test]
    fn a_person_change_names_its_box() {
        assert_eq!(
            person_slot(&Change::AlsoRing(Target::Person("x".into()))),
            "cs-also"
        );
        assert_eq!(
            person_slot(&Change::DelegateAdd("x".into())),
            "cs-delegate-add"
        );
        assert_eq!(person_slot(&Change::AlsoRing(Target::CallGroup)), "");
    }

    #[test]
    fn a_refusal_reads_as_a_license_or_policy() {
        let e = teams_proto::Error::status("call settings", 403, "{}");
        assert!(call_rules_error(&e).contains("Teams Phone license"));
    }
}
