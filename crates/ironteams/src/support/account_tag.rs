//! Which account and organization this window runs, for its title, its tray entry and its
//! notifications, so IronTeams windows open side by side ("Open in new window") can be told
//! apart (docs/accounts/orgs.md). Empty while only one account is signed in: nothing changes for
//! a user with one account.

use std::sync::OnceLock;

static TAG: OnceLock<Tag> = OnceLock::new();

/// What a window says about the account it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tag {
    /// The organization or the person.
    pub(crate) text: String,
    /// The account works in an organization it is a guest of ("(Guest)" after the name in the
    /// window title), so a work window and a guest window of the same organization name differ.
    pub(crate) guest: bool,
}

/// The tag of `cfg`'s active account: the organization it works in (as "Accounts and orgs" names
/// it), or the person's name for a personal account in its own tenant; `None` when the config has
/// one usable account and this is not a window of its own.
pub(crate) fn of(cfg: &session::Config, own_window: bool) -> Option<Tag> {
    if cfg.usable_accounts().count() < 2 && !own_window {
        return None;
    }
    let mut cfg = cfg.clone();
    cfg.sync_active();
    let a = cfg.active_account()?;
    let org = if cfg.is_personal() {
        None
    } else {
        a.orgs.iter().find(|o| {
            o.tenant_id == cfg.tenant
                || (o.is_home && cfg.tenant == teams_proto::client_info::DEFAULT_TENANT)
        })
    };
    // As "Accounts and orgs" marks it: not the home organization, and one that has a name.
    let guest = org.is_some_and(|o| !o.is_home && !o.name.trim().is_empty());
    let text = [
        org.map(|o| o.name.clone()),
        a.display_name.clone(),
        a.upn.clone(),
    ]
    .into_iter()
    .flatten()
    .find(|n| !n.trim().is_empty())
    .unwrap_or_else(|| a.label.clone());
    Some(Tag { text, guest })
}

/// Remembers this process's tag, once at start.
pub(crate) fn set(tag: Option<Tag>) {
    if let Some(t) = tag {
        let _ = TAG.set(t);
    }
}

/// Whether this process's account works in an organization it is a guest of.
pub(crate) fn is_guest() -> bool {
    TAG.get().is_some_and(|t| t.guest)
}

/// This process's tag, "" for none.
pub(crate) fn get() -> &'static str {
    TAG.get().map_or("", |t| t.text.as_str())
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
        assert_eq!(text(of(&cfg, true)).as_deref(), Some("default"));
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
            text(of(&cfg, false)).as_deref(),
            Some("Velents Technologies Inc.")
        );
        cfg.switch_account("home").unwrap();
        cfg.display_name = Some("Mohamed Eslam".into());
        assert_eq!(text(of(&cfg, false)).as_deref(), Some("Mohamed Eslam"));
        assert_eq!(tagged("Sara", "Contoso"), "Sara · Contoso");
        assert_eq!(tagged("Sara", ""), "Sara");
    }

    fn text(tag: Option<Tag>) -> Option<String> {
        tag.map(|t| t.text)
    }

    #[test]
    fn a_guest_window_has_the_organization_name_of_the_work_window_and_says_guest() {
        let velents = |home: bool| session::OrgRef {
            tenant_id: "velents".into(),
            name: "Velents Technologies Inc.".into(),
            is_home: home,
        };
        let mut cfg = session::Config::default();
        cfg.normalize();
        cfg.add_personal_account("home").unwrap();
        cfg.set_account_orgs("default", vec![velents(true)]);
        cfg.set_account_orgs("home", vec![velents(false)]);
        // The work window: the organization, not a guest.
        let work = of(&cfg, true).unwrap();
        assert_eq!(work.text, "Velents Technologies Inc.");
        assert!(!work.guest);
        // The same personal account in its own tenant: the person, not a guest.
        cfg.switch_account("home").unwrap();
        cfg.display_name = Some("Mohamed Eslam".into());
        let own = of(&cfg, true).unwrap();
        assert_eq!((own.text.as_str(), own.guest), ("Mohamed Eslam", false));
        // The personal account as a guest of the same organization: the same name, marked.
        cfg.switch_tenant("velents").unwrap();
        let guest = of(&cfg, true).unwrap();
        assert_eq!(guest.text, work.text);
        assert!(guest.guest);
    }
}
