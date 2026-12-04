//! Which account and organization this window runs, for its title, its tray entry and its
//! notifications, so IronTeams windows open side by side ("Open in new window") can be told
//! apart (docs/accounts/orgs.md). Empty while only one account is signed in: nothing changes for
//! a user with one account.

use std::sync::OnceLock;

static TAG: OnceLock<String> = OnceLock::new();

/// The tag of `cfg`'s active account: the organization it works in (as "Accounts and orgs" names
/// it), or the person's name for a personal account in its own tenant; `None` when the config has
/// one usable account and this is not a window of its own.
pub(crate) fn of(cfg: &session::Config, own_window: bool) -> Option<String> {
    if cfg.usable_accounts().count() < 2 && !own_window {
        return None;
    }
    let mut cfg = cfg.clone();
    cfg.sync_active();
    let a = cfg.active_account()?;
    let org = if cfg.is_personal() {
        None
    } else {
        a.orgs
            .iter()
            .find(|o| {
                o.tenant_id == cfg.tenant
                    || (o.is_home && cfg.tenant == teams_proto::client_info::DEFAULT_TENANT)
            })
            .map(|o| o.name.clone())
    };
    [org, a.display_name.clone(), a.upn.clone()]
        .into_iter()
        .flatten()
        .find(|n| !n.trim().is_empty())
        .or_else(|| Some(a.label.clone()))
}

/// Remembers this process's tag, once at start.
pub(crate) fn set(tag: Option<String>) {
    if let Some(t) = tag {
        let _ = TAG.set(t);
    }
}

/// This process's tag, "" for none.
pub(crate) fn get() -> &'static str {
    TAG.get().map_or("", String::as_str)
}

/// `text` with the tag after it ("Sara · Contoso"), or `text` alone without one.
pub(crate) fn tagged(text: &str, tag: &str) -> String {
    if tag.is_empty() {
        text.to_owned()
    } else {
        format!("{text} · {tag}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_account_has_no_tag_and_two_name_the_organization_or_the_person() {
        let mut cfg = session::Config::default();
        cfg.normalize();
        assert_eq!(of(&cfg, false), None);
        // A window of its own always says which account it runs.
        assert_eq!(of(&cfg, true).as_deref(), Some("default"));
        cfg.add_personal_account("home").unwrap();
        cfg.set_account_orgs(
            "default",
            vec![session::OrgRef {
                tenant_id: "velents".into(),
                name: "Velents Technologies Inc.".into(),
                is_home: true,
            }],
        );
        assert_eq!(
            of(&cfg, false).as_deref(),
            Some("Velents Technologies Inc.")
        );
        cfg.switch_account("home").unwrap();
        cfg.display_name = Some("Mohamed Eslam".into());
        assert_eq!(of(&cfg, false).as_deref(), Some("Mohamed Eslam"));
        assert_eq!(tagged("Sara", "Contoso"), "Sara · Contoso");
        assert_eq!(tagged("Sara", ""), "Sara");
    }
}
