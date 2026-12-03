//! Per-host request header policy.
//!
//! Each Teams backend expects a different token and header set. [`headers_for`] is a pure
//! function so the policy can be unit-tested without network access. A personal (Teams free)
//! session has its own table, [`headers_for_personal`]: its tokens go only to the Teams free hosts,
//! and the work hosts get none of them (nor do the Teams free hosts get a work session's).

use crate::client_info::{CLIENT_NAME, CLIENT_VERSION, TEAMS_ORIGIN, USER_AGENT};
use crate::personal;
use url::Url;

/// Access tokens currently held by a session. `None` means "not available".
#[derive(Clone, Default)]
pub struct Tokens {
    /// Skype token from the authz exchange.
    pub skype: Option<String>,
    /// Bearer token for `api.spaces.skype.com`.
    pub spaces: Option<String>,
    /// Bearer token for `chatsvcagg.teams.microsoft.com`.
    pub csa: Option<String>,
    /// Bearer token for `presence.teams.microsoft.com`.
    pub presence: Option<String>,
    /// Bearer token for `graph.microsoft.com` (OneDrive file upload).
    pub graph: Option<String>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print token values.
        f.debug_struct("Tokens")
            .field("skype", &self.skype.is_some())
            .field("spaces", &self.spaces.is_some())
            .field("csa", &self.csa.is_some())
            .field("presence", &self.presence.is_some())
            .field("graph", &self.graph.is_some())
            .finish()
    }
}

/// Which kind of backend a URL belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Chat service (`*.ng.msg.teams.microsoft.com` or `teams.microsoft.com/api/chatsvc`).
    ChatService,
    /// Chat service aggregator under `teams.microsoft.com/api/csa`.
    Csa,
    /// Middle tier and other `teams.microsoft.com` APIs.
    TeamsApi,
    /// Presence service.
    Presence,
    /// Trouter (real-time) endpoints.
    Trouter,
    /// AMS / async gateway (images and files).
    Ams,
    /// Microsoft Graph (OneDrive uploads and sharing).
    Graph,
    /// Anything else: no credentials are attached.
    Other,
}

/// Classifies a URL into a [`Backend`].
pub fn backend_of(url: &Url) -> Backend {
    let host = url.host_str().unwrap_or_default();
    let path = url.path();
    if host.ends_with("msg.teams.microsoft.com")
        || (host == "teams.microsoft.com" && path.starts_with("/api/chatsvc"))
    {
        Backend::ChatService
    } else if host == "teams.microsoft.com" && path.starts_with("/api/csa") {
        Backend::Csa
    } else if host == "teams.microsoft.com" {
        Backend::TeamsApi
    } else if host == "presence.teams.microsoft.com" {
        Backend::Presence
    } else if host.ends_with("trouter.teams.microsoft.com") || host.ends_with("trouter.skype.com") {
        Backend::Trouter
    } else if host.ends_with("asm.skype.com") || host.ends_with("asyncgw.teams.microsoft.com") {
        Backend::Ams
    } else if host == "graph.microsoft.com" {
        Backend::Graph
    } else {
        Backend::Other
    }
}

/// Headers to attach to a request for `url`.
///
/// Only hosts owned by Teams receive credentials. A URL on any other host gets the
/// user agent only, so a link inside a message can never leak a token.
pub fn headers_for(url: &Url, t: &Tokens, epid: &str) -> Vec<(&'static str, String)> {
    let mut h: Vec<(&'static str, String)> = vec![("User-Agent", USER_AGENT.to_string())];
    let backend = backend_of(url);
    if url.scheme() != "https" || backend == Backend::Other {
        return h;
    }
    h.push(("BehaviorOverride", "redirectAs404".into()));
    h.push(("Accept-Language", "en-US".into()));
    let skype = |h: &mut Vec<(&'static str, String)>| {
        if let Some(s) = &t.skype {
            h.push(("X-Skypetoken", s.clone()));
        }
    };
    let bearer = |h: &mut Vec<(&'static str, String)>, tok: &Option<String>| {
        if let Some(s) = tok {
            h.push(("Authorization", format!("Bearer {s}")));
        }
    };
    match backend {
        Backend::ChatService => {
            skype(&mut h);
            h.push(("X-Stratus-Caller", CLIENT_NAME.into()));
            h.push(("X-Stratus-Request", "abcd1234".into()));
            h.push(("Origin", TEAMS_ORIGIN.into()));
            h.push(("Referer", format!("{TEAMS_ORIGIN}/")));
            h.push(("Accept", "application/json; ver=1.0;".into()));
        }
        Backend::Csa => {
            bearer(&mut h, &t.csa);
            skype(&mut h);
        }
        Backend::TeamsApi => {
            bearer(&mut h, &t.spaces);
            skype(&mut h);
        }
        Backend::Presence => {
            if t.presence.is_some() {
                bearer(&mut h, &t.presence);
            } else {
                skype(&mut h);
            }
            h.push(("x-ms-client-user-agent", "Teams-V2-Desktop".into()));
            h.push(("x-ms-correlation-id", "1".into()));
            h.push(("x-ms-client-version", CLIENT_VERSION.into()));
            h.push(("x-ms-endpoint-id", epid.into()));
        }
        Backend::Trouter => skype(&mut h),
        Backend::Ams => {
            if let Some(s) = &t.skype {
                h.push(("Authorization", format!("skype_token {s}")));
            }
        }
        Backend::Graph => bearer(&mut h, &t.graph),
        Backend::Other => {}
    }
    h
}

/// Classifies a URL of a personal (Teams free) session: exact hosts and path prefixes, https on
/// the default port, never a suffix match on a host (`msgapi.teams.live.com.example` and
/// `evilteams.live.com` get nothing). Every work host is [`Backend::Other`] here. The paths on
/// `teams.live.com` other than the chat service and the middle tier (meeting and invite links in
/// messages) get nothing either.
pub fn backend_of_personal(url: &Url) -> Backend {
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() {
        return Backend::Other;
    }
    let host = url.host_str().unwrap_or_default();
    let path = url.path();
    match host {
        "msgapi.teams.live.com" => Backend::ChatService,
        "teams.live.com" if personal::under(path, personal::CHATSVC_PATH) => Backend::ChatService,
        "teams.live.com" if personal::under(path, "/api/mt") => Backend::TeamsApi,
        "presence.teams.live.com" => Backend::Presence,
        // Pictures and voice messages: the AMS hosts serve both kinds of account.
        h if h.ends_with(".asm.skype.com") => Backend::Ams,
        _ => Backend::Other,
    }
}

/// [`headers_for`] of a personal (Teams free) session. The chat service gets the skypetoken in
/// both headers the web app sends and the Teams free origin; the middle tier its bearer
/// ([`Tokens::spaces`] holds the Teams free middle-tier token); presence the skypetoken.
/// UNVERIFIED beyond the spike's request shape (docs/spikes/personal-auth.md).
pub fn headers_for_personal(url: &Url, t: &Tokens, epid: &str) -> Vec<(&'static str, String)> {
    let mut h: Vec<(&'static str, String)> = vec![("User-Agent", USER_AGENT.to_string())];
    let backend = backend_of_personal(url);
    if backend == Backend::Other {
        return h;
    }
    h.push(("BehaviorOverride", "redirectAs404".into()));
    h.push(("Accept-Language", "en-US".into()));
    let skype = |h: &mut Vec<(&'static str, String)>| {
        if let Some(s) = &t.skype {
            h.push(("X-Skypetoken", s.clone()));
        }
    };
    match backend {
        Backend::ChatService => {
            skype(&mut h);
            if let Some(s) = &t.skype {
                h.push(("Authentication", format!("skypetoken={s}")));
            }
            h.push(("Origin", personal::ORIGIN.into()));
            h.push(("Referer", format!("{}/", personal::ORIGIN)));
            h.push(("Accept", "application/json; ver=1.0;".into()));
        }
        Backend::TeamsApi => {
            if let Some(s) = &t.spaces {
                h.push(("Authorization", format!("Bearer {s}")));
            }
            skype(&mut h);
            h.push(("Origin", personal::ORIGIN.into()));
        }
        Backend::Presence => {
            skype(&mut h);
            h.push(("x-ms-client-version", CLIENT_VERSION.into()));
            h.push(("x-ms-endpoint-id", epid.into()));
        }
        Backend::Ams => {
            if let Some(s) = &t.skype {
                h.push(("Authorization", format!("skype_token {s}")));
            }
        }
        Backend::Csa | Backend::Trouter | Backend::Graph | Backend::Other => {}
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks() -> Tokens {
        Tokens {
            skype: Some("SK".into()),
            spaces: Some("SP".into()),
            csa: Some("CS".into()),
            presence: None,
            graph: Some("GR".into()),
        }
    }
    fn get<'a>(h: &'a [(&'static str, String)], k: &str) -> Option<&'a str> {
        h.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn graph_gets_only_its_bearer() {
        let h = headers_for(
            &u("https://graph.microsoft.com/v1.0/me/drive/root"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("Bearer GR"));
        assert_eq!(get(&h, "X-Skypetoken"), None);
        // Pre-authenticated upload session URLs on SharePoint get no credentials.
        let h = headers_for(
            &u(
                "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/drive/items/1/uploadSession?guid=a",
            ),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), None);
    }

    #[test]
    fn chat_service_gets_skypetoken() {
        let h = headers_for(
            &u("https://emea.ng.msg.teams.microsoft.com/v1/users/ME/conversations"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "X-Skypetoken"), Some("SK"));
        assert_eq!(get(&h, "Origin"), Some("https://teams.microsoft.com"));
        assert_eq!(get(&h, "Authorization"), None);
    }

    #[test]
    fn csa_and_mt_get_their_bearers() {
        let h = headers_for(
            &u("https://teams.microsoft.com/api/csa/api/v1/teams/users/me"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("Bearer CS"));
        let h = headers_for(
            &u("https://teams.microsoft.com/api/mt/emea/beta/users/fetchShortProfile"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("Bearer SP"));
    }

    #[test]
    fn presence_falls_back_to_skypetoken() {
        let h = headers_for(
            &u("https://presence.teams.microsoft.com/v1/presence/getpresence/"),
            &toks(),
            "ep",
        );
        assert_eq!(get(&h, "X-Skypetoken"), Some("SK"));
        assert_eq!(get(&h, "x-ms-endpoint-id"), Some("ep"));
    }

    #[test]
    fn ams_uses_skype_token_scheme() {
        let h = headers_for(
            &u("https://as-api.asm.skype.com/v1/objects/0-x/views/imgo"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("skype_token SK"));
    }

    #[test]
    fn foreign_hosts_and_plain_http_get_no_credentials() {
        for url in [
            "https://example.com/a",
            "http://emea.ng.msg.teams.microsoft.com/v1",
            "https://evil.com/teams.microsoft.com",
        ] {
            let h = headers_for(&u(url), &toks(), "e");
            assert_eq!(h.len(), 1, "{url}");
            assert_eq!(h[0].0, "User-Agent");
        }
    }

    #[test]
    fn personal_chat_service_gets_the_skypetoken_and_the_teams_free_origin() {
        for url in [
            "https://msgapi.teams.live.com/v1/users/ME/conversations",
            "https://teams.live.com/api/chatsvc/consumer/v1/users/ME/properties",
        ] {
            let h = headers_for_personal(&u(url), &toks(), "e");
            assert_eq!(get(&h, "X-Skypetoken"), Some("SK"), "{url}");
            assert_eq!(get(&h, "Authentication"), Some("skypetoken=SK"), "{url}");
            assert_eq!(get(&h, "Origin"), Some("https://teams.live.com"), "{url}");
            assert_eq!(get(&h, "Authorization"), None, "{url}");
        }
        let h = headers_for_personal(
            &u("https://teams.live.com/api/mt/beta/users/x"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("Bearer SP"));
        let h = headers_for_personal(
            &u("https://presence.teams.live.com/v1/presence/getpresence/"),
            &toks(),
            "ep",
        );
        assert_eq!(get(&h, "X-Skypetoken"), Some("SK"));
        assert_eq!(get(&h, "x-ms-endpoint-id"), Some("ep"));
        let h = headers_for_personal(
            &u("https://us-api.asm.skype.com/v1/objects/0-x"),
            &toks(),
            "e",
        );
        assert_eq!(get(&h, "Authorization"), Some("skype_token SK"));
    }

    /// A personal session's tokens never go to a work host, a look-alike host or another path of
    /// teams.live.com; a work session's never go to a Teams free host.
    #[test]
    fn credentials_never_cross_account_kinds() {
        for url in [
            "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/conversations",
            "https://teams.microsoft.com/api/chatsvc/emea/v1/users/ME",
            "https://teams.microsoft.com/api/csa/api/v1/teams/users/me",
            "https://teams.microsoft.com/api/mt/emea/beta/users/x",
            "https://presence.teams.microsoft.com/v1/presence/getpresence/",
            "https://graph.microsoft.com/v1.0/me/drive",
            "https://go.trouter.teams.microsoft.com/v4/a",
            "https://teams.live.com/meet/9312345",
            "https://teams.live.com/l/invite/abc",
            "https://teams.live.com/api/mtx",
            "https://teams.live.com/api/chatsvc/consumerx/v1",
            "https://msgapi.teams.live.com.evil.example/v1",
            "https://evilteams.live.com/api/mt/x",
            "https://msgapi.teams.live.com:8443/v1",
            "http://msgapi.teams.live.com/v1",
            "https://asm.skype.com.evil.example/x",
        ] {
            let h = headers_for_personal(&u(url), &toks(), "e");
            assert_eq!(
                h.len(),
                1,
                "{url}: {:?}",
                h.iter().map(|x| x.0).collect::<Vec<_>>()
            );
            assert_eq!(h[0].0, "User-Agent");
        }
        for url in [
            "https://msgapi.teams.live.com/v1/users/ME/conversations",
            "https://teams.live.com/api/chatsvc/consumer/v1/users/ME",
            "https://teams.live.com/api/mt/beta/users/x",
            "https://presence.teams.live.com/v1/presence/getpresence/",
        ] {
            let h = headers_for(&u(url), &toks(), "e");
            assert_eq!(h.len(), 1, "{url}");
            assert_eq!(backend_of(&u(url)), Backend::Other, "{url}");
        }
    }

    #[test]
    fn debug_never_prints_tokens() {
        assert!(!format!("{:?}", toks()).contains("SK"));
    }
}
