//! Settings › Calls, the Teams half: shows the call answering rules, the call group, delegates
//! and the voicemail settings (`SettingsStore.cs-*`), and sends the page's `call-rule` commands
//! to the engine. The page shows a pick at once; the engine's read-back (or, refused here,
//! [`push_server`] again) puts back what Teams has. Without an engine (tests) a change is a dry
//! run, shown like the others but logged by name only (it can hold a phone number).

use super::*;
use crate::backend::settings::{
    CallRules, call_change, delegate_permission_label, greeting_languages, person_slot,
};
use teams_proto::call_settings::{self as cs, Incoming, Permission, Target};

/// One `call-rule` command: `[slot, value, text…]`.
pub(super) fn call_rule(shared: &Shared, w: &AppWindow, parts: &[&str]) {
    let Some(change) = call_change(parts) else {
        return;
    };
    let mut c = shared.borrow_mut();
    let read = c.server.as_ref().and_then(|d| match &d.calls {
        CallRules::Read(r) => Some((d.middle_tier.clone(), r.clone())),
        _ => None,
    });
    let Some((mt, data)) = read else {
        notice(
            w,
            "Your call settings were not read from Teams, so nothing can change.",
        );
        push_server(w, &c);
        return;
    };
    // What Teams would refuse is refused at once (a typed name is looked up by the engine first).
    let planned = change
        .person_query()
        .is_none()
        .then(|| cs::plan(&mt, &data.me, &data.settings, &change));
    let slot = person_slot(&change);
    if let Some(Err(why)) = &planned {
        tracing::info!(
            setting = change.name(),
            "settings: call settings change refused before sending"
        );
        if slot.is_empty() {
            notice(w, why.clone());
        } else {
            field_error(w, slot, why.clone());
        }
        push_server(w, &c);
        return;
    }
    if let Some(tx) = c.tx.clone() {
        tracing::info!(setting = change.name(), value = %change.log_value(), "settings: call settings change sent to the engine");
        let _ = tx.send(Cmd::Settings(SettingsCmd::CallRules(change)));
        notice(w, "Saving to Teams…");
        return;
    }
    match planned {
        Some(Ok(req)) => {
            tracing::info!(setting = change.name(), value = %change.log_value(), "settings: dry run, not sent to Teams");
            let text = st::dry_run_text(&req);
            let first = text.lines().next().unwrap_or_default().to_string();
            c.dry_runs.insert(0, text);
            c.dry_runs.truncate(5);
            w.global::<SettingsStore>()
                .set_dry_runs(model(c.dry_runs.iter().map(s).collect()));
            notice(
                w,
                format!("Dry run: Teams was not changed. IronTeams would send {first}"),
            );
        }
        _ => field_error(
            w,
            slot,
            "IronTeams looks people up once it is signed in to Teams.",
        ),
    }
    // Teams still has the old value: show it again.
    push_server(w, &c);
}

/// Fills the `cs-*` properties from what was read (`None`: nothing read yet).
pub(super) fn push_call_rules(g: &SettingsStore<'_>, d: Option<&ServerData>) {
    let data = match d.map(|d| (d.offline, &d.calls)) {
        Some((_, CallRules::Read(data))) => data,
        other => {
            let (state, note) = match other {
                Some((true, _)) => (
                    "unavailable",
                    "Offline: your call settings were not read.".to_owned(),
                ),
                Some((_, CallRules::Unavailable(why))) => ("unavailable", why.clone()),
                _ => (
                    "reading",
                    "Reading your call settings from Teams…".to_owned(),
                ),
            };
            g.set_cs_state(s(state));
            g.set_cs_note(s(note));
            g.set_cs_vm(false);
            return;
        }
    };
    let st = &data.settings;
    let r = &st.redirection;
    g.set_cs_state(s("ready"));
    g.set_cs_note(s(if st.ev_enabled == Some(false) {
        "Your account has no Teams Phone license, so Teams may refuse some of these."
    } else {
        ""
    }));
    let who = |t: &Target| match t {
        Target::Person(p) => data.name_of(p),
        _ => String::new(),
    };
    match r.incoming() {
        Incoming::Forward(t) => {
            g.set_cs_mode(s("forward"));
            g.set_cs_forward(s(t.slug()));
            g.set_cs_forward_who(s(who(&t)));
        }
        Incoming::Ring => {
            g.set_cs_mode(s("ring"));
            g.set_cs_forward(s("voicemail"));
            g.set_cs_forward_who(s(""));
        }
    }
    let also = r.also_ring();
    g.set_cs_also(s(also.slug()));
    g.set_cs_also_who(s(who(&also)));
    g.set_cs_also_delay(s(r.forward_delay.to_string()));
    let unanswered = r.unanswered_target();
    g.set_cs_unanswered(s(unanswered.slug()));
    g.set_cs_unanswered_who(s(who(&unanswered)));
    g.set_cs_ring_for(s(r.ring_for.to_string()));
    g.set_cs_unanswered_applies(r.unanswered_applies());
    g.set_cs_group(model(
        r.group
            .iter()
            .map(|m| SPerson {
                mri: s(m.as_str()),
                name: s(data.name_of(m)),
            })
            .collect(),
    ));
    g.set_cs_group_order(s(if r.group_in_order {
        "inOrder"
    } else {
        "simultaneous"
    }));
    g.set_cs_delegates(model(
        st.delegates
            .iter()
            .map(|d| SAppPerm {
                app: s(d.mri.as_str()),
                name: s(data.name_of(&d.mri)),
                perms: model(
                    Permission::ALL
                        .into_iter()
                        .map(|p| SToggle {
                            key: s(p.wire()),
                            label: s(delegate_permission_label(p)),
                            hint: s(""),
                            on: d.allows(p),
                            enabled: true,
                        })
                        .collect(),
                ),
            })
            .collect(),
    ));
    let bosses: Vec<String> = st.delegators.iter().map(|d| data.name_of(&d.mri)).collect();
    g.set_cs_delegators(s(if bosses.is_empty() {
        String::new()
    } else {
        format!("You are a delegate for {}.", bosses.join(", "))
    }));
    match &st.voicemail {
        Some(vm) => {
            g.set_cs_vm(true);
            g.set_cs_vm_rule(s(vm.answer_rule.as_str()));
            g.set_cs_vm_lang(s(vm.language.as_str()));
            g.set_cs_vm_langs(model(
                greeting_languages(&vm.language)
                    .into_iter()
                    .map(|(v, l)| SOption { v: s(v), l: s(l) })
                    .collect(),
            ));
            g.set_cs_vm_greeting(s(vm.greeting.as_str()));
            g.set_cs_vm_oof_greeting(s(vm.oof_greeting.as_str()));
            g.set_cs_vm_oof_always(vm.oof_always);
            g.set_cs_vm_oof_replies(vm.oof_with_auto_replies);
        }
        None => g.set_cs_vm(false),
    }
}
