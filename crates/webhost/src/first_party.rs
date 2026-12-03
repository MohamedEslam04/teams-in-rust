//! The first-party SSO allowlist: which `https://` resources a Microsoft-owned app may get a token
//! for through `authentication.getAuthToken` (plan S3.5, gap APP-1).
//!
//! Facts (the Teams web client's host code and config, read 2026-12-03, no code copied):
//! - for a non-full-trust app Teams serves the manifest's `webApplicationInfo.resource`, `api://`
//!   or `https://`, when its host is the host of the page that asks;
//! - a full-trust (first-party) app may ask for any resource, except the apps the config's
//!   `restrictedFullTrustOverrides` limits to a list (`requireOriginMatch` ties some of them to
//!   the page's host); `whitelistedAuthExternalResources` is `https://graph.microsoft.com`.
//!
//! IronTeams is stricter than "any resource". A Microsoft-owned app ([`ShimConfig::first_party`],
//! the service's `isMicrosoftOwned`) gets:
//! - its own manifest resource;
//! - the shared Microsoft resources in [`SHARED`] (Graph, the Office augmentation loop);
//! - a SharePoint or OneDrive tenant root (`https://<tenant>[-my].sharepoint.com`), where
//!   Whiteboard, Loop and Forms keep their files;
//! - an `https://` resource on the host of the page that asks.
//!
//! Never: the Teams, Skype and chat services, Exchange/Outlook and the substrate (mail), sign-in
//! and Azure management, whatever the manifest says. A token for one of those would let a page
//! act as the Teams client itself. UNVERIFIED: whether Entra issues these tokens to the Teams
//! client id for every app (the live check is per app, see `plans/store-and-apps.md` S3.5).

use crate::shim::ShimConfig;

/// Resources every Microsoft-owned app may ask for, besides its own.
pub const SHARED: &[&str] = &[
    "https://graph.microsoft.com",
    "https://augloop.office.com/v2",
];

/// Hosts no app token is ever minted for (exact host, or any host under a `.`-prefixed entry).
const NEVER: &[&str] = &[
    "api.spaces.skype.com",
    ".skype.com",
    "teams.microsoft.com",
    ".teams.microsoft.com",
    "teams.cloud.microsoft",
    ".teams.cloud.microsoft",
    "ic3.teams.office.com",
    ".teams.office.com",
    "outlook.office.com",
    "outlook.office365.com",
    "substrate.office.com",
    "login.microsoftonline.com",
    "login.windows.net",
    "management.azure.com",
    "management.core.windows.net",
];

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim_end_matches('/'))
}

/// Whether `resource` is one of the [`SHARED`] resources.
pub fn shared(resource: &str) -> bool {
    SHARED.iter().any(|s| same(s, resource))
}

fn never(host: &str) -> bool {
    NEVER.iter().any(|n| match n.strip_prefix('.') {
        Some(suffix) => host.ends_with(&format!(".{suffix}")),
        None => host == *n,
    })
}

/// `https://<tenant>.sharepoint.com` or `https://<tenant>-my.sharepoint.com`, the root only.
fn sharepoint_root(host: &str, path: &str) -> bool {
    matches!(path, "" | "/")
        && host
            .strip_suffix(".sharepoint.com")
            .is_some_and(|label| !label.is_empty() && !label.contains('.'))
}

/// Checks an `https://` resource a Microsoft-owned app asked for (see the module docs). The
/// `Err` is the reason given to the app.
pub fn check(cfg: &ShimConfig, resource: &str, page_origin: &str) -> Result<(), String> {
    let bad = || format!("{resource:?} is not a resource IronTeams gets tokens for");
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | ':');
    if !resource.chars().all(plain) {
        return Err(bad());
    }
    let u = url::Url::parse(resource).map_err(|_| bad())?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(bad());
    }
    let host = u.host_str().ok_or_else(bad)?.to_ascii_lowercase();
    if never(&host) {
        return Err(format!(
            "IronTeams never gives an app a token for {resource}"
        ));
    }
    let page = url::Url::parse(page_origin)
        .ok()
        .filter(|p| p.scheme() == "https")
        .ok_or_else(|| format!("app tokens are only given to https pages, not {page_origin}"))?;
    let own = cfg
        .sso_resource
        .as_deref()
        .is_some_and(|o| same(o, resource));
    let on_page = page.host_str().map(str::to_ascii_lowercase).as_deref() == Some(host.as_str())
        && page.port_or_known_default() == u.port_or_known_default();
    if own || shared(resource) || sharepoint_root(&host, u.path()) || on_page {
        Ok(())
    } else {
        Err(format!(
            "{resource} is not this app's resource nor one IronTeams shares with Microsoft apps"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shim::{TokenRequest, check_token_request};

    const PAGE: &str = "https://whiteboard.cloud.microsoft";

    fn first_party(own: Option<&str>) -> ShimConfig {
        ShimConfig {
            allowed_origins: vec![PAGE.into()],
            sso_resource: own.map(str::to_owned),
            first_party: true,
            ..ShimConfig::default()
        }
    }

    fn ask(cfg: &ShimConfig, resources: &[&str], origin: &str) -> Result<String, String> {
        let req = TokenRequest {
            resources: resources.iter().map(|r| r.to_string()).collect(),
            claims: Vec::new(),
            silent: true,
            tenant_id: None,
            origin: origin.into(),
        };
        check_token_request(cfg, req).map(|r| {
            assert_eq!(r.resources.len(), 1, "one validated resource");
            r.resources[0].clone()
        })
    }

    #[test]
    fn a_microsoft_app_gets_its_own_https_resource_on_another_host() {
        // Whiteboard's page is on whiteboard.cloud.microsoft, its service on whiteboard.office.com.
        let c = first_party(Some("https://whiteboard.office.com"));
        assert_eq!(
            ask(&c, &[], PAGE),
            Ok("https://whiteboard.office.com".into())
        );
        assert_eq!(
            ask(&c, &["https://whiteboard.office.com"], PAGE),
            Ok("https://whiteboard.office.com".into())
        );
        assert_eq!(
            ask(&c, &["https://whiteboard.office.com/"], PAGE),
            Ok("https://whiteboard.office.com/".into()),
            "a trailing slash is the same resource"
        );
    }

    #[test]
    fn a_microsoft_app_also_gets_the_shared_resources_and_sharepoint() {
        let c = first_party(Some("https://whiteboard.office.com"));
        for r in [
            "https://graph.microsoft.com",
            "https://graph.microsoft.com/",
            "https://augloop.office.com/v2",
            "https://contoso.sharepoint.com",
            "https://contoso-my.sharepoint.com/",
        ] {
            assert_eq!(ask(&c, &[r], PAGE), Ok(r.to_string()), "{r}");
        }
        // Without a manifest resource too, one at a time.
        let c = first_party(None);
        assert!(ask(&c, &["https://graph.microsoft.com"], PAGE).is_ok());
        assert!(ask(&c, &[], PAGE).is_err());
        assert!(
            ask(
                &c,
                &[
                    "https://graph.microsoft.com",
                    "https://augloop.office.com/v2"
                ],
                PAGE
            )
            .is_err()
        );
    }

    #[test]
    fn a_microsoft_app_gets_an_https_resource_on_its_page_host() {
        let c = first_party(None);
        assert!(ask(&c, &["https://whiteboard.cloud.microsoft"], PAGE).is_ok());
        assert!(ask(&c, &["https://whiteboard.cloud.microsoft/api"], PAGE).is_ok());
        assert!(ask(&c, &["https://whiteboard.cloud.microsoft:8443"], PAGE).is_err());
        assert!(ask(&c, &["https://cloud.microsoft"], PAGE).is_err());
    }

    #[test]
    fn the_teams_mail_and_sign_in_services_are_never_served() {
        // Even when a manifest names one.
        for r in [
            "https://api.spaces.skype.com",
            "https://ic3.teams.office.com",
            "https://chatsvcagg.teams.microsoft.com",
            "https://presence.teams.microsoft.com/",
            "https://teams.microsoft.com",
            "https://outlook.office.com",
            "https://outlook.office365.com",
            "https://substrate.office.com",
            "https://login.microsoftonline.com",
            "https://management.azure.com",
        ] {
            let c = first_party(Some(r));
            assert!(ask(&c, &[], PAGE).is_err(), "{r} as the manifest resource");
            let c = first_party(None);
            let e = ask(&c, &[r], PAGE).expect_err(r);
            assert!(e.contains("never"), "{r}: {e}");
        }
    }

    #[test]
    fn other_resources_and_broken_forms_are_refused() {
        let c = first_party(Some("https://whiteboard.office.com"));
        for r in [
            "https://loki.delve.office.com",
            "https://evil.example.com",
            "https://graph.microsoft.com.evil.com",
            "https://contoso.sharepoint.com/sites/x",
            "https://a.b.sharepoint.com",
            "https://.sharepoint.com",
            "https://graph.microsoft.com?x=1",
            "https://user@graph.microsoft.com",
            "http://graph.microsoft.com",
            "00000003-0000-0000-c000-000000000000",
            "https://graph.microsoft.com/.default openid",
        ] {
            assert!(ask(&c, &[r], PAGE).is_err(), "{r}");
        }
        // Only https pages.
        assert!(ask(&c, &[], "http://whiteboard.cloud.microsoft").is_err());
    }

    #[test]
    fn third_party_apps_keep_the_api_resource_rule() {
        // Not Microsoft-owned: https resources stay refused, as before.
        let mut c = first_party(Some("https://whiteboard.office.com"));
        c.first_party = false;
        assert!(ask(&c, &[], PAGE).is_err());
        assert!(ask(&c, &["https://graph.microsoft.com"], PAGE).is_err());
        // A Microsoft app's api:// resource is still tied to the page's domain.
        let c = first_party(Some("api://whiteboard.cloud.microsoft/0d5e"));
        assert!(ask(&c, &[], PAGE).is_ok());
        let c = first_party(Some("api://elsewhere.example.net/0d5e"));
        assert!(ask(&c, &[], PAGE).is_err());
    }
}
