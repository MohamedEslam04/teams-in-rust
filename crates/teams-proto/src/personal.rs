//! Personal Microsoft accounts (Teams free, `teams.live.com`): the sign-in, the token requests,
//! the skypetoken exchange and the hosts a personal session talks to.
//!
//! The protocol is the work one with a different dialect: a Microsoft account token, then a
//! skypetoken from `authz/consumer`, then the same chat service API on `msgapi.teams.live.com`.
//! What differs lives here, so the work paths stay as they are; [`crate::client::Client`] routes
//! by [`is_personal_tenant`] of its session.
//!
//! Sign-in is the authorization code flow with PKCE, with the Teams free web client id. The device
//! code is refused for this client and for the Teams audience (docs/spikes/personal-auth.md), so
//! it is not tried. The client is a single-page app: Microsoft accepts only its own redirect,
//! [`WEB_REDIRECT`] (a loopback `http://localhost:<port>/` is refused at the sign-in page with
//! "The provided value for the input parameter 'redirect_uri' is not valid", seen live
//! 2026-12-04; `/v2`, `/v2/` and `/v2/auth` pass that check). So the desktop app opens the sign-in
//! page in a browser window of its own and takes the code from the redirect over DevTools before
//! the Teams page loads, as the work browser sign-in does. Its tokens are redeemed with the web
//! app's `Origin` (a single-page app's code and refresh token are refused without it,
//! AADSTS9002327), and such a refresh token lasts a day at most.

use crate::auth::{self, PollOutcome, SkypeToken, TokenResponse};
use crate::client_info::{CLIENT_VERSION, USER_AGENT};
use crate::error::{Error, Result};
use crate::logsafe;
use crate::reqlog::Req;
use base64::Engine as _;
use reqwest::Method;
use serde_json::Value;
use url::Url;

/// The tenant segment of a personal account's session (the `/consumers` authority). It is how a
/// [`crate::Session`] says it is personal; no work session uses it.
pub const TENANT: &str = "consumers";
/// The tenant id Entra gives every personal Microsoft account (a public constant).
pub const MSA_TENANT_ID: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
/// The Teams free web client (read from a live teams.live.com session, 2026-11-25).
pub const CLIENT_ID: &str = "4b3e8f46-56d3-427f-b1e2-d239b2ea6bca";
/// The v2 endpoints of the `/consumers` authority.
pub const AUTHORITY: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
/// The audience exchanged for a skypetoken, plus a refresh token.
pub const AUTHZ_SCOPE: &str =
    "https://auth.fl.teams.microsoft.com/teams.auth.readwrite offline_access";
/// The sign-in asks for the same audience plus `openid`, the web client's own request.
pub const SIGN_IN_SCOPE: &str =
    "https://auth.fl.teams.microsoft.com/teams.auth.readwrite offline_access openid";
/// The Teams free middle tier (profiles), minted from the same refresh token. UNVERIFIED.
pub const MT_SCOPE: &str = "https://mtsvc.fl.teams.microsoft.com/teams.mt.readwrite offline_access";
/// The consumer skypetoken exchange (the work one is `authsvc/v1.0/authz`).
pub const AUTHZ_URL: &str = "https://teams.live.com/api/auth/v2.0/authz/consumer";
/// The origin of the Teams free web app, sent where the web app's requests carry it.
pub const ORIGIN: &str = "https://teams.live.com";
/// The Teams free chat service, used when the skypetoken answer names none of its own.
pub const CHAT_SERVICE: &str = "https://msgapi.teams.live.com";
/// The chat service path on `teams.live.com` that may also receive the skypetoken.
pub const CHATSVC_PATH: &str = "/api/chatsvc/consumer";
/// The Teams free middle tier. UNVERIFIED.
pub const MIDDLE_TIER: &str = "https://teams.live.com/api/mt";
/// The Teams free presence service, with its version. UNVERIFIED.
pub const PRESENCE: &str = "https://presence.teams.live.com/v1";
/// Where Microsoft sends the browser back with the code: the Teams free web app's own redirect,
/// the one address registered for [`CLIENT_ID`] that the desktop app can catch (see the module
/// docs). The page itself is never loaded.
pub const WEB_REDIRECT: &str = "https://teams.live.com/v2";

/// True when a session's tenant segment is a personal account's: `consumers` or the Microsoft
/// account tenant id. A work account's tenant is `organizations` or its directory id.
pub fn is_personal_tenant(tenant: &str) -> bool {
    tenant.eq_ignore_ascii_case(TENANT) || tenant.eq_ignore_ascii_case(MSA_TENANT_ID)
}

/// `bytes` random bytes from the system, in URL-safe base64 without padding: every character is
/// one PKCE allows.
fn random_urlsafe(bytes: usize) -> Result<String> {
    use ring::rand::SecureRandom;
    let mut buf = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| Error::Auth("the system gave no random numbers for the sign-in".into()))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

/// The PKCE `S256` challenge of `verifier` (RFC 7636): its SHA-256 in URL-safe base64 without
/// padding.
pub fn pkce_challenge(verifier: &str) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash.as_ref())
}

/// A personal-account sign-in in progress: the browser opens [`SignIn::authorize_url`] and comes
/// back to [`SignIn::redirect_uri`] (caught before the page loads) with a code, which the token
/// request redeems with the verifier.
///
/// The verifier and the state leave this value only in the token request; its debug print shows
/// neither.
pub struct SignIn {
    state: String,
    verifier: String,
    redirect_uri: String,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

impl SignIn {
    /// A new sign-in that comes back to [`WEB_REDIRECT`], with a fresh verifier and state.
    pub fn new() -> Result<SignIn> {
        Ok(SignIn::with(
            &random_urlsafe(16)?,
            &random_urlsafe(32)?,
            WEB_REDIRECT,
        ))
    }

    fn with(state: &str, verifier: &str, redirect_uri: &str) -> SignIn {
        SignIn {
            state: state.into(),
            verifier: verifier.into(),
            redirect_uri: redirect_uri.into(),
        }
    }

    /// Where the browser comes back to.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// The Microsoft sign-in page for a personal account. It holds no secret (the challenge is a
    /// hash, the state a nonce), so it may be shown for the user to paste.
    pub fn authorize_url(&self) -> String {
        let challenge = pkce_challenge(&self.verifier);
        let params = [
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("scope", SIGN_IN_SCOPE),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", self.state.as_str()),
            ("response_mode", "query"),
        ];
        let base = format!("{AUTHORITY}/authorize");
        match Url::parse_with_params(&base, params) {
            Ok(u) => u.into(),
            Err(_) => base,
        }
    }

    /// The code in the query the browser brought back. An `error` becomes the same error a
    /// refused token request gives; an answer whose `state` is not this sign-in's is refused. No
    /// error text carries the code.
    pub fn code_from_query(&self, query: &str) -> Result<String> {
        let (mut code, mut state, mut error, mut description) = (None, None, None, None);
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()).into_owned() {
            match k.as_str() {
                "code" => code = Some(v),
                "state" => state = Some(v),
                "error" => error = Some(v),
                "error_description" => description = Some(v),
                _ => {}
            }
        }
        if let Some(err) = error {
            let v = serde_json::json!({ "error_description": description.unwrap_or_default() });
            return Err(auth::auth_failure(&err, &v));
        }
        if state.as_deref() != Some(self.state.as_str()) {
            tracing::warn!("personal sign-in: the answer is not for this sign-in (state), ignored");
            return Err(Error::Auth(
                "the sign-in answer does not belong to this sign-in (state mismatch)".into(),
            ));
        }
        code.filter(|c| !c.is_empty())
            .ok_or_else(|| Error::Auth("the sign-in page answered with no code".into()))
    }

    /// The code in the address the sign-in page redirected to ([`Self::redirect_uri`] with a
    /// query). Another address is refused; errors never carry the code.
    pub fn code_from_redirect(&self, redirected: &str) -> Result<String> {
        let (Ok(got), Ok(want)) = (Url::parse(redirected), Url::parse(&self.redirect_uri)) else {
            return Err(Error::Auth(
                "the sign-in came back to an address that does not parse".into(),
            ));
        };
        let same = got.scheme() == want.scheme()
            && got.host_str() == want.host_str()
            && got.port_or_known_default() == want.port_or_known_default()
            && got.path().trim_end_matches('/') == want.path().trim_end_matches('/');
        if !same {
            return Err(Error::Auth(
                "the sign-in came back to another address".into(),
            ));
        }
        self.code_from_query(got.query().unwrap_or_default())
    }

    /// The token request that redeems `code`: the same redirect, the verifier and the scope.
    pub(crate) fn exchange_form(&self, code: &str) -> Vec<(&'static str, String)> {
        vec![
            ("client_id", CLIENT_ID.into()),
            ("grant_type", "authorization_code".into()),
            ("code", code.into()),
            ("redirect_uri", self.redirect_uri.clone()),
            ("code_verifier", self.verifier.clone()),
            ("scope", SIGN_IN_SCOPE.into()),
        ]
    }
}

/// The token request that redeems `refresh_token` for `scope`.
pub(crate) fn refresh_form(refresh_token: &str, scope: &str) -> Vec<(&'static str, String)> {
    vec![
        ("client_id", CLIENT_ID.into()),
        ("grant_type", "refresh_token".into()),
        ("refresh_token", refresh_token.into()),
        ("scope", scope.into()),
    ]
}

/// Whether a token answer is the single-page-app refusal that asks for the web app's origin
/// (AADSTS9002327: tokens for a single-page app may only be redeemed cross-origin).
pub fn needs_origin(body: &str) -> bool {
    auth::aadsts_code(body) == Some(9002327)
}

async fn post_token(
    http: &reqwest::Client,
    form: &[(&'static str, String)],
    with_origin: bool,
) -> Result<String> {
    let url = format!("{AUTHORITY}/token");
    let mut req = http.post(&url).header("User-Agent", USER_AGENT).form(form);
    if with_origin {
        req = req.header("Origin", ORIGIN);
    }
    let mut rq = Req::begin_str(&Method::POST, &url, 1);
    let resp = rq.send(req).await?;
    Ok(rq.text(resp).await?)
}

/// Sends one token request: without `Origin` unless `origin_first`, and once more with it only
/// when the answer is the single-page-app refusal ([`needs_origin`]). Never more than two
/// requests: every refused token request counts against the account. Returns the tokens and
/// whether `Origin` was sent, so the next request starts with what worked.
pub(crate) async fn token_request(
    http: &reqwest::Client,
    form: &[(&'static str, String)],
    origin_first: bool,
) -> Result<(TokenResponse, bool)> {
    let mut with_origin = origin_first;
    let mut body = post_token(http, form, with_origin).await?;
    if !with_origin && needs_origin(&body) {
        tracing::info!("personal sign-in: the token service wants the Teams free origin");
        with_origin = true;
        body = post_token(http, form, true).await?;
    }
    let outcome = auth::parse_token_response(&body).inspect_err(|e| {
        tracing::warn!(reason = %logsafe::text(&e.to_string()), "personal account token refused");
    })?;
    match outcome {
        PollOutcome::Done(t) => Ok((t, with_origin)),
        _ => Err(Error::Auth(
            "unexpected pending answer to a token request".into(),
        )),
    }
}

/// Whether the skypetoken may go to the chat service at `base`: https on the default port and
/// exactly `msgapi.teams.live.com`, or `teams.live.com` under [`CHATSVC_PATH`]. Exact matches only,
/// never a suffix, so a host named in the authz answer cannot pull the token elsewhere.
pub fn chat_host_allowed(base: &str) -> bool {
    let Ok(u) = Url::parse(base) else {
        return false;
    };
    if u.scheme() != "https" || u.port().is_some() || !u.username().is_empty() {
        return false;
    }
    match u.host_str() {
        Some("msgapi.teams.live.com") => true,
        Some("teams.live.com") => under(u.path(), CHATSVC_PATH),
        _ => false,
    }
}

/// Whether `path` is `prefix` or below it (`/api/mt` matches `/api/mt/beta`, not `/api/mtx`).
pub(crate) fn under(path: &str, prefix: &str) -> bool {
    let p = path.trim_end_matches('/');
    p == prefix || p.starts_with(&format!("{prefix}/"))
}

/// A `regionGtms` URL: a string, or an object with `endpointUrl`.
fn gtms_url(v: Option<&Value>) -> Option<String> {
    let v = v?;
    v.as_str()
        .or_else(|| v.get("endpointUrl").and_then(Value::as_str))
        .map(|s| s.trim_end_matches('/').to_string())
}

fn num(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Parses the `authz/consumer` answer. The token is read where the work answer has it
/// (`tokens.skypeToken`) or where the Skype answer does (`skypeToken.skypetoken`). The chat
/// service is `regionGtms.chatService` when it is a Teams free chat host ([`chat_host_allowed`]),
/// else [`CHAT_SERVICE`]; the middle tier and presence are the Teams free ones. A work host is
/// never used: a personal session must not fall back to the work services. UNVERIFIED shape:
/// fabricated from the spike's key names until the live check.
pub fn parse_authz(body: &str) -> Result<SkypeToken> {
    let v: Value = serde_json::from_str(body)?;
    let token = v
        .pointer("/tokens/skypeToken")
        .or_else(|| v.pointer("/skypeToken/skypetoken"))
        .or_else(|| v.get("skypeToken").filter(|t| t.is_string()))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::Auth("the Teams free sign-in returned no skype token".into()))?
        .to_string();
    let expires_in_s = num(v.pointer("/tokens/expiresIn"))
        .or_else(|| num(v.pointer("/skypeToken/expiresIn")))
        .or_else(|| num(v.pointer("/skypeToken/expires_in")))
        .unwrap_or(3600);
    let gtms = v.get("regionGtms");
    if let Some(Value::Object(g)) = gtms {
        // Key names only: the values are this account's hosts.
        let keys: Vec<&str> = g.keys().map(String::as_str).collect();
        tracing::debug!(?keys, "personal authz regionGtms");
    }
    let chat_service = gtms_url(gtms.and_then(|g| g.get("chatService")))
        .filter(|u| chat_host_allowed(u))
        .unwrap_or_else(|| CHAT_SERVICE.into());
    Ok(SkypeToken {
        token,
        expires_in_s,
        chat_service,
        middle_tier: MIDDLE_TIER.into(),
        presence: PRESENCE.into(),
        mcp_service: None,
        groups_service: None,
        image_service: gtms_url(gtms.and_then(|g| g.get("mtImageService"))),
        geo: None,
        region: v.get("region").and_then(Value::as_str).map(str::to_owned),
    })
}

/// The picture service of a personal session: `regionGtms.mtImageService` (`named`) when it is
/// on the Teams free middle tier, the only place its tokens go
/// ([`crate::http::backend_of_personal`]); else [`MIDDLE_TIER`], where the web app's middle-tier
/// requests go.
pub fn image_service(named: Option<&str>) -> String {
    named
        .filter(|u| {
            Url::parse(u).is_ok_and(|u| {
                crate::http::backend_of_personal(&u) == crate::http::Backend::TeamsApi
            })
        })
        .map(|u| u.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| MIDDLE_TIER.into())
}

/// `POST <image service>/beta/imageauth/cookie`: the Teams free web app's request for the cookie
/// its `<img>` tags load profile pictures with (`persistTokenToAMS`, middle-tier case, while its
/// `life` config keeps `enableProfilePicturesWithObjectId` off). It carries the middle-tier
/// bearer, the skypetoken (`requireSkypetokenForMT`), no body, and these headers; `id` is one
/// fresh UUID for the three request ids.
pub fn image_cookie_request(
    image_service: &str,
    id: &str,
) -> (String, [(&'static str, String); 5]) {
    (
        format!(
            "{}/beta/imageauth/cookie",
            image_service.trim_end_matches('/')
        ),
        [
            ("Content-Type", "application/x-www-form-urlencoded".into()),
            ("RequestId", id.into()),
            ("CorrelationId", id.into()),
            ("TransactionId", id.into()),
            ("x-ms-client-type", "web".into()),
        ],
    )
}

/// The `Cookie` header that sends back what the `Set-Cookie` headers of `headers` set: each
/// cookie's `name=value`, without its attributes. `None` when they set none.
pub fn cookie_header(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let pairs: Vec<&str> = headers
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .map(str::trim)
        .filter(|p| {
            p.split_once('=')
                .is_some_and(|(name, _)| !name.trim().is_empty())
        })
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

/// The headers the Teams free web app sends with its skypetoken exchange, besides the bearer
/// token. Without `x-ms-client-type` the exchange answers 400 "Client-Type header missing or
/// invalid"; the web app sends "web" there when its configuration names no other client type.
fn authz_headers() -> [(&'static str, &'static str); 7] {
    [
        ("User-Agent", USER_AGENT),
        ("Accept", "application/json; ver=1.0"),
        ("Origin", ORIGIN),
        ("x-ms-client-type", "web"),
        ("x-ms-client-version", CLIENT_VERSION),
        ("ms-teams-authz-type", "ExplicitLogin"),
        ("claimsChallengeCapable", "true"),
    ]
}

/// Exchanges a Teams free access token for a skypetoken, with the headers of the web app.
pub(crate) async fn skypetoken(http: &reqwest::Client, access_token: &str) -> Result<SkypeToken> {
    let mut req = http
        .post(AUTHZ_URL)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Content-Length", "0");
    for (name, value) in authz_headers() {
        req = req.header(name, value);
    }
    let mut rq = Req::begin_str(&Method::POST, AUTHZ_URL, 1);
    let resp = rq.send(req).await?;
    let status = resp.status().as_u16();
    let body = rq.text(resp).await?;
    if status >= 400 {
        let e = Error::status("personal authz", status, &logsafe::text(&body));
        tracing::warn!(status, "personal skypetoken exchange failed");
        // A refused token is a sign-in to do again, like a refused refresh token.
        return Err(if status == 401 {
            Error::Auth(e.to_string())
        } else {
            e
        });
    }
    parse_authz(&body).inspect_err(|e| {
        tracing::warn!(reason = %logsafe::text(&e.to_string()), "personal skypetoken answer not understood");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_picture_service_is_the_named_one_only_on_the_teams_free_middle_tier() {
        assert_eq!(
            image_service(Some("https://teams.live.com/api/mt/part/amer-01/")),
            "https://teams.live.com/api/mt/part/amer-01"
        );
        for other in [
            None,
            Some("https://teams.microsoft.com/api/mt/emea"),
            Some("https://evil.example/api/mt"),
            Some("https://teams.live.com/api/chatsvc/consumer"),
            Some("http://teams.live.com/api/mt"),
            Some("not a url"),
        ] {
            assert_eq!(image_service(other), MIDDLE_TIER, "{other:?}");
        }
    }

    #[test]
    fn the_authz_answer_names_the_picture_service() {
        let sky = parse_authz(
            r#"{"tokens":{"skypeToken":"T","expiresIn":3600},"regionGtms":{"mtImageService":{"endpointUrl":"https://teams.live.com/api/mt/"}}}"#,
        )
        .unwrap();
        assert_eq!(
            sky.image_service.as_deref(),
            Some("https://teams.live.com/api/mt")
        );
        let sky = parse_authz(r#"{"tokens":{"skypeToken":"T"}}"#).unwrap();
        assert_eq!(sky.image_service, None);
    }

    #[test]
    fn the_picture_cookie_request_is_the_web_apps() {
        let (url, headers) = image_cookie_request("https://teams.live.com/api/mt/", "ID-1");
        assert_eq!(url, "https://teams.live.com/api/mt/beta/imageauth/cookie");
        let get = |n: &str| {
            headers
                .iter()
                .find(|(k, _)| *k == n)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("x-ms-client-type"), Some("web"));
        assert_eq!(
            get("Content-Type"),
            Some("application/x-www-form-urlencoded")
        );
        for id in ["RequestId", "CorrelationId", "TransactionId"] {
            assert_eq!(get(id), Some("ID-1"), "{id}");
        }
    }

    #[test]
    fn the_cookie_header_keeps_each_name_and_value_only() {
        use reqwest::header::{HeaderMap, HeaderValue, SET_COOKIE};
        let mut h = HeaderMap::new();
        assert_eq!(cookie_header(&h), None);
        h.append(
            SET_COOKIE,
            HeaderValue::from_static("authtoken=abc=; path=/; secure; HttpOnly"),
        );
        h.append(SET_COOKIE, HeaderValue::from_static("other=1; Max-Age=60"));
        h.append(SET_COOKIE, HeaderValue::from_static("=nameless; path=/"));
        assert_eq!(
            cookie_header(&h).as_deref(),
            Some("authtoken=abc=; other=1")
        );
    }

    #[test]
    fn the_skypetoken_exchange_names_the_web_client_type() {
        let h = authz_headers();
        let get = |n: &str| h.iter().find(|(k, _)| *k == n).map(|(_, v)| *v);
        assert_eq!(get("x-ms-client-type"), Some("web"));
        assert_eq!(get("Origin"), Some(ORIGIN));
        assert_eq!(get("ms-teams-authz-type"), Some("ExplicitLogin"));
        assert_eq!(get("x-ms-client-version"), Some(CLIENT_VERSION));
    }

    fn sign_in() -> SignIn {
        SignIn::with("STATE-1", "VERIFIER-abc_123", WEB_REDIRECT)
    }

    #[test]
    fn the_personal_tenants_are_consumers_and_the_msa_tenant_id() {
        assert!(is_personal_tenant("consumers"));
        assert!(is_personal_tenant("CONSUMERS"));
        assert!(is_personal_tenant(MSA_TENANT_ID));
        assert!(!is_personal_tenant("organizations"));
        assert!(!is_personal_tenant("72f988bf-86f1-41af-91ab-2d7cd011db47"));
        assert!(!is_personal_tenant(""));
        assert!(!is_personal_tenant("common"));
    }

    /// The example of RFC 7636, appendix B.
    #[test]
    fn the_pkce_challenge_is_the_rfc_7636_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_new_sign_in_has_a_fresh_verifier_and_state() {
        let a = SignIn::new().unwrap();
        let b = SignIn::new().unwrap();
        // 32 random bytes in URL-safe base64 without padding: 43 characters (RFC 7636 asks for
        // 43 to 128 of [A-Za-z0-9-._~]).
        assert_eq!(a.verifier.len(), 43);
        let unreserved = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        assert!(a.verifier.chars().all(unreserved));
        assert!(a.state.len() >= 22 && a.state.chars().all(unreserved));
        assert_ne!(a.verifier, b.verifier);
        assert_ne!(a.state, b.state);
        assert_eq!(a.redirect_uri(), "https://teams.live.com/v2");
        let dbg = format!("{a:?}");
        assert!(
            !dbg.contains(&a.verifier) && !dbg.contains(&a.state),
            "{dbg}"
        );
    }

    #[test]
    fn the_code_comes_from_the_teams_free_redirect_only() {
        let s = SignIn::with("STATE-1", "VERIFIER-abc_123", WEB_REDIRECT);
        assert_eq!(
            s.code_from_redirect("https://teams.live.com/v2?code=C0DE&state=STATE-1")
                .unwrap(),
            "C0DE"
        );
        assert_eq!(
            s.code_from_redirect("https://teams.live.com/v2/?code=C0DE&state=STATE-1")
                .unwrap(),
            "C0DE"
        );
        for other in [
            "https://teams.live.com/v2/auth?code=C0DE&state=STATE-1",
            "https://evil.example/v2?code=C0DE&state=STATE-1",
            "http://teams.live.com/v2?code=C0DE&state=STATE-1",
            "not an address",
        ] {
            let err = s.code_from_redirect(other).unwrap_err().to_string();
            assert!(!err.contains("C0DE"), "{err}");
        }
        assert!(
            s.code_from_redirect("https://teams.live.com/v2?code=C0DE&state=OTHER")
                .is_err()
        );
        let refused = s
            .code_from_redirect(
                "https://teams.live.com/v2?error=access_denied&error_description=no&state=STATE-1",
            )
            .unwrap_err();
        assert!(
            matches!(refused, Error::Auth(_) | Error::PolicyBlocked { .. }),
            "{refused:?}"
        );
    }

    #[test]
    fn the_authorize_address_asks_the_teams_free_client_for_a_code_with_pkce() {
        let s = sign_in();
        let url = Url::parse(&s.authorize_url()).unwrap();
        assert_eq!(
            url.as_str().split('?').next().unwrap(),
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize"
        );
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let want = [
            ("client_id", CLIENT_ID.to_string()),
            ("response_type", "code".into()),
            ("redirect_uri", WEB_REDIRECT.into()),
            ("scope", SIGN_IN_SCOPE.into()),
            ("code_challenge", pkce_challenge("VERIFIER-abc_123")),
            ("code_challenge_method", "S256".into()),
            ("state", "STATE-1".into()),
            ("response_mode", "query".into()),
        ];
        for (k, v) in &want {
            assert_eq!(q.get(*k), Some(v), "{k}");
        }
        assert_eq!(q.len(), want.len(), "{q:?}");
        // The verifier stays here: only its hash goes to the browser.
        assert!(!s.authorize_url().contains("VERIFIER"));
        assert_eq!(CLIENT_ID, "4b3e8f46-56d3-427f-b1e2-d239b2ea6bca");
    }

    #[test]
    fn the_code_comes_from_the_answer_when_the_state_matches() {
        let s = sign_in();
        assert_eq!(
            s.code_from_query("code=M.C5_x%2Bpart&state=STATE-1")
                .unwrap(),
            "M.C5_x+part"
        );
        let e = s.code_from_query("code=C&state=OTHER").unwrap_err();
        assert!(matches!(e, Error::Auth(ref m) if m.contains("state")));
        assert!(s.code_from_query("code=C").is_err());
        let e = s.code_from_query("state=STATE-1").unwrap_err();
        assert!(matches!(e, Error::Auth(ref m) if m.contains("no code")));
        // The error text never carries the code.
        let e = s
            .code_from_query("code=SECRETCODE&state=OTHER")
            .unwrap_err();
        assert!(!e.to_string().contains("SECRETCODE"));
    }

    #[test]
    fn a_refusal_in_the_answer_is_an_auth_error() {
        let s = sign_in();
        let e = s
            .code_from_query(
                "error=access_denied&error_description=The+user+has+denied+access.&state=STATE-1",
            )
            .unwrap_err();
        assert!(
            matches!(e, Error::Auth(ref m) if m == "access_denied: The user has denied access."),
            "{e}"
        );
    }

    #[test]
    fn the_code_exchange_sends_the_verifier_and_the_same_redirect() {
        let form: HashMap<&str, String> = sign_in().exchange_form("THE-CODE").into_iter().collect();
        assert_eq!(form["client_id"], CLIENT_ID);
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["code"], "THE-CODE");
        assert_eq!(form["redirect_uri"], WEB_REDIRECT);
        assert_eq!(form["code_verifier"], "VERIFIER-abc_123");
        assert_eq!(form["scope"], SIGN_IN_SCOPE);
        assert_eq!(form.len(), 6);
    }

    #[test]
    fn a_refresh_asks_the_teams_free_client_for_one_scope() {
        let form: HashMap<&str, String> = refresh_form("RT", AUTHZ_SCOPE).into_iter().collect();
        assert_eq!(form["client_id"], CLIENT_ID);
        assert_eq!(form["grant_type"], "refresh_token");
        assert_eq!(form["refresh_token"], "RT");
        assert_eq!(
            form["scope"],
            "https://auth.fl.teams.microsoft.com/teams.auth.readwrite offline_access"
        );
        assert_eq!(form.len(), 4);
    }

    #[test]
    fn only_the_single_page_app_refusal_asks_for_the_origin() {
        let spa = r#"{"error":"invalid_request","error_description":"AADSTS9002327: Tokens issued for the 'Single-Page Application' client-type may only be redeemed via cross-origin requests.\r\nTrace ID: x","error_codes":[9002327]}"#;
        assert!(needs_origin(spa));
        let bad_grant = r#"{"error":"invalid_grant","error_description":"AADSTS70000: The provided value for the 'code' parameter is not valid."}"#;
        assert!(!needs_origin(bad_grant));
        // A word such as "origin" in another refusal is not enough.
        assert!(!needs_origin(
            r#"{"error":"invalid_request","error_description":"AADSTS50011: The redirect URI origin is not registered."}"#
        ));
        assert!(!needs_origin(""));
    }

    #[test]
    fn the_skypetoken_goes_only_to_the_teams_free_chat_hosts() {
        for ok in [
            "https://msgapi.teams.live.com",
            "https://msgapi.teams.live.com/",
            "https://teams.live.com/api/chatsvc/consumer",
            "https://teams.live.com/api/chatsvc/consumer/v1",
        ] {
            assert!(chat_host_allowed(ok), "{ok}");
        }
        for no in [
            "http://msgapi.teams.live.com",
            "https://msgapi.teams.live.com:8443",
            "https://msgapi.teams.live.com.evil.example",
            "https://evilmsgapi.teams.live.com",
            "https://teams.live.com/api/mt",
            "https://teams.live.com/api/chatsvc/consumerx",
            "https://emea.ng.msg.teams.microsoft.com",
            "https://user@msgapi.teams.live.com",
            "not a url",
        ] {
            assert!(!chat_host_allowed(no), "{no}");
        }
    }

    /// Fabricated from the spike's key names (`regionGtms` values as `{endpointUrl}` objects):
    /// UNVERIFIED until the live check records the real answer.
    const FABRICATED_AUTHZ: &str = r#"{
        "skypeToken": {"skypetoken": "SKYPE-TOKEN", "expiresIn": 86399},
        "region": "emea",
        "regionGtms": {
            "chatService": {"endpointUrl": "https://teams.live.com/api/chatsvc/consumer/"},
            "middleTier": "https://teams.microsoft.com/api/mt/emea",
            "presence": "https://presence.teams.microsoft.com"
        }
    }"#;

    #[test]
    fn the_authz_answer_names_a_teams_free_chat_service_and_never_a_work_host() {
        let t = parse_authz(FABRICATED_AUTHZ).unwrap();
        assert_eq!(t.token, "SKYPE-TOKEN");
        assert_eq!(t.expires_in_s, 86399);
        assert_eq!(
            t.chat_service,
            "https://teams.live.com/api/chatsvc/consumer"
        );
        // The work hosts in the answer are not used.
        assert_eq!(t.middle_tier, MIDDLE_TIER);
        assert_eq!(t.presence, PRESENCE);
        assert_eq!(t.region.as_deref(), Some("emea"));
        assert!(t.mcp_service.is_none());
        // The work answer's shape reads too; a work chat host in it gives the default.
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"T2","expiresIn":"3600"},"regionGtms":{"chatService":"https://emea.ng.msg.teams.microsoft.com"}}"#,
        )
        .unwrap();
        assert_eq!(t.token, "T2");
        assert_eq!(t.expires_in_s, 3600);
        assert_eq!(t.chat_service, CHAT_SERVICE);
        // No region information at all: the Teams free defaults, never the work fallbacks.
        let t = parse_authz(r#"{"skypeToken":"T3"}"#).unwrap();
        assert_eq!(t.chat_service, CHAT_SERVICE);
        assert_eq!(t.expires_in_s, 3600);
    }

    #[test]
    fn an_authz_answer_without_a_token_is_an_auth_error() {
        for body in [
            r#"{}"#,
            r#"{"skypeToken":{"skypetoken":""}}"#,
            r#"{"tokens":{}}"#,
        ] {
            assert!(matches!(parse_authz(body), Err(Error::Auth(_))), "{body}");
        }
        assert!(parse_authz("<html>").is_err());
    }
}
