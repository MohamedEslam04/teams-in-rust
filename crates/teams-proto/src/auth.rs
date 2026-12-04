//! Sign-in: OAuth device code, the browser sign-in (authorization code with PKCE), refresh
//! tokens and the skypetoken exchange.

use crate::client_info::{
    AUTHORITY, CLIENT_ID, FALLBACK_CHAT_SERVICE, FALLBACK_MIDDLE_TIER, FALLBACK_PRESENCE,
    NATIVE_CLIENT_REDIRECT, RESOURCE_SPACES, USER_AGENT, scope_for,
};
use crate::error::{Error, Result};
use crate::logsafe;
use crate::reqlog::Req;
use base64::Engine;
use reqwest::Method;
use serde_json::Value;
use std::time::Duration;

/// A pending device-code sign-in. Show `user_code` and `verification_url` to the user.
#[derive(Debug, Clone)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub interval_s: u64,
    pub expires_in_s: u64,
    pub message: String,
}

/// An OAuth token response.
#[derive(Clone)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in_s: u64,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponse")
            .field("expires_in_s", &self.expires_in_s)
            .finish_non_exhaustive()
    }
}

/// Result of one device-code poll.
#[derive(Debug)]
pub enum PollOutcome {
    /// The user has not finished signing in yet.
    Pending,
    /// Poll less often.
    SlowDown,
    /// Signed in.
    Done(TokenResponse),
}

/// Result of the skypetoken exchange, including where this user's chat data lives.
#[derive(Clone)]
pub struct SkypeToken {
    pub token: String,
    pub expires_in_s: u64,
    /// Chat service base URL, e.g. `https://emea.ng.msg.teams.microsoft.com`.
    pub chat_service: String,
    /// Middle-tier base URL, e.g. `https://teams.microsoft.com/api/mt/emea`.
    pub middle_tier: String,
    /// Presence service base URL with its version, e.g.
    /// `https://teams.cloud.microsoft/ups/noam/v1` (`regionGtms.presenceUPS`).
    pub presence: String,
    /// Meeting content service base URL (`regionGtms.mcpService`), e.g.
    /// `https://teams.microsoft.com/api/mcps/eu`. Absent from some answers.
    pub mcp_service: Option<String>,
    /// The groups service base URL (`regionGtms.groupsServiceV2`) that holds a group chat's
    /// picture. Absent from some answers.
    pub groups_service: Option<String>,
    /// The picture service (`regionGtms.mtImageService`) a personal (Teams free) session loads
    /// profile pictures from, when the answer names one. The work sign-in does not read it.
    pub image_service: Option<String>,
    /// The service geography (`emea`, `amer`, `apac`) named by the `regionGtms` hosts that carry
    /// one (see [`geo_of`]), for guessing the meeting content service when it is not named.
    pub geo: Option<String>,
    pub region: Option<String>,
}

impl std::fmt::Debug for SkypeToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkypeToken")
            .field("expires_in_s", &self.expires_in_s)
            .field("chat_service", &self.chat_service)
            .field("middle_tier", &self.middle_tier)
            .field("presence", &self.presence)
            .field("mcp_service", &self.mcp_service)
            .field("geo", &self.geo)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// Numbers in Microsoft responses are sometimes sent as strings.
fn num(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

/// A `regionGtms` URL: a string, or (in the consumer answer) an object with `endpointUrl`.
fn url_of(v: Option<&Value>) -> Option<String> {
    s(v).or_else(|| s(v?.get("endpointUrl")))
}

/// The service geography named by the `regionGtms` hosts that carry one: CSA
/// (`…/api/csa/emea`), presence (`…/ups/emea`), teams and channels (`…/api/mt/emea`), calling
/// (`api-emea.flightproxy…`), then the chat service and AMS when their host names a geography
/// rather than a country. The middle tier is not asked: its partition need not be where the
/// data lives (the reference answer pairs `mt/part/amer-03` with `csa/emea` and `mcps/eu`).
fn geo_of(gtms: Option<&Value>) -> Option<String> {
    const KEYS: [&str; 7] = [
        "chatSvcAggAfd",
        "presenceUPS",
        "teamsAndChannelsService",
        "calling_conversationServiceUrl",
        "chatService",
        "chatServiceAfd",
        "ams",
    ];
    const GEOS: [&str; 4] = ["emea", "amer", "noam", "apac"];
    let g = gtms?;
    KEYS.iter().filter_map(|k| url_of(g.get(*k))).find_map(|u| {
        u.split(|c: char| !c.is_ascii_alphanumeric())
            .find(|part| GEOS.contains(part))
            .map(str::to_owned)
    })
}

/// The AADSTS errors Microsoft documents as a policy of the organization refusing the sign-in
/// (<https://learn.microsoft.com/entra/identity-platform/reference-error-codes>), with the name
/// and a short description for the copy-and-report button. 50199 (confirm the app) and 53004
/// (register for multi-factor) are not blocks, and 50076/50079 ask for multi-factor, not refuse.
const POLICY_BLOCKS: [(u32, &str, &str); 7] = [
    (
        50131,
        "ConditionalAccessFailed",
        "A Conditional Access check failed (device state, suspicious activity or an access policy).",
    ),
    (
        53000,
        "DeviceNotCompliant",
        "Conditional Access requires a compliant device.",
    ),
    (
        53001,
        "DeviceNotDomainJoined",
        "Conditional Access requires a domain-joined device.",
    ),
    (
        53002,
        "ApplicationUsedIsNotAnApprovedApp",
        "Conditional Access allows only approved apps.",
    ),
    (
        53003,
        "BlockedByConditionalAccess",
        "Access has been blocked by Conditional Access policies.",
    ),
    (
        530032,
        "BlockedByConditionalAccessOnSecurityPolicy",
        "A tenant security policy blocks this request.",
    ),
    (
        530035,
        "BlockedBySecurityDefaults",
        "Access has been blocked by security defaults.",
    ),
];

/// Microsoft's name for `code` when it is one of the policy blocks, else `None`.
pub fn policy_block_name(code: u32) -> Option<&'static str> {
    POLICY_BLOCKS.iter().find(|b| b.0 == code).map(|b| b.1)
}

/// The first AADSTS number in `text` (`AADSTS53003: ...`).
pub fn aadsts_code(text: &str) -> Option<u32> {
    let i = text.find("AADSTS")? + "AADSTS".len();
    let digits: String = text[i..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The error for a token service answer that carries `error`. The message keeps the error name and
/// the first line of the description (the rest is trace and correlation ids). A policy block gets
/// its own variant; the AADSTS code is logged, nothing else of the answer is.
pub(crate) fn auth_failure(err: &str, v: &Value) -> Error {
    let desc = s(v.get("error_description")).unwrap_or_default();
    let first_line = desc.lines().next().unwrap_or_default().to_string();
    let detail = format!("{err}: {first_line}");
    let code = aadsts_code(&first_line).or_else(|| {
        v.get("error_codes")?
            .as_array()?
            .first()?
            .as_u64()
            .and_then(|c| u32::try_from(c).ok())
    });
    let block = code.and_then(|c| POLICY_BLOCKS.iter().find(|b| b.0 == c));
    if let Some(c) = code {
        tracing::info!(
            aadsts = c,
            error = err,
            policy_block = block.is_some(),
            "sign-in refused"
        );
    }
    match block {
        Some(&(code, name, summary)) => Error::PolicyBlocked {
            code,
            name,
            summary,
            detail,
        },
        None => Error::Auth(detail),
    }
}

/// Parses the device-code start response.
pub fn parse_device_code(body: &str) -> Result<DeviceCode> {
    let v: Value = serde_json::from_str(body)?;
    if let Some(err) = s(v.get("error")) {
        return Err(auth_failure(&err, &v));
    }
    Ok(DeviceCode {
        device_code: s(v.get("device_code")).ok_or_else(|| Error::Auth("no device_code".into()))?,
        user_code: s(v.get("user_code")).ok_or_else(|| Error::Auth("no user_code".into()))?,
        verification_url: s(v.get("verification_url"))
            .or_else(|| s(v.get("verification_uri")))
            .unwrap_or_else(|| "https://microsoft.com/devicelogin".into()),
        interval_s: num(v.get("interval")).unwrap_or(5).max(1),
        expires_in_s: num(v.get("expires_in")).unwrap_or(900),
        message: s(v.get("message")).unwrap_or_default(),
    })
}

/// Parses a token endpoint response (device-code poll or refresh).
pub fn parse_token_response(body: &str) -> Result<PollOutcome> {
    let v: Value = serde_json::from_str(body)?;
    if let Some(err) = s(v.get("error")) {
        return match err.as_str() {
            "authorization_pending" => Ok(PollOutcome::Pending),
            "slow_down" => Ok(PollOutcome::SlowDown),
            "expired_token" | "code_expired" => Err(Error::DeviceCodeExpired),
            _ => Err(auth_failure(&err, &v)),
        };
    }
    Ok(PollOutcome::Done(TokenResponse {
        access_token: s(v.get("access_token"))
            .ok_or_else(|| Error::Auth("no access_token".into()))?,
        refresh_token: s(v.get("refresh_token")),
        expires_in_s: num(v.get("expires_in")).unwrap_or(3600),
    }))
}

/// A browser sign-in in progress: the authorization-code flow with PKCE for the Teams client,
/// for an organization whose policy refuses the device code. The browser opens
/// [`BrowserSignIn::authorize_url`] and ends on [`NATIVE_CLIENT_REDIRECT`] with a code, which
/// [`exchange_code`] redeems for the same kind of refresh token the device code gives.
///
/// The verifier and the state never leave this value except in the token request; its debug
/// print shows neither.
pub struct BrowserSignIn {
    tenant: String,
    state: String,
    verifier: String,
}

impl std::fmt::Debug for BrowserSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserSignIn")
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

/// `bytes` random bytes from the system, in URL-safe base64 without padding.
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

impl BrowserSignIn {
    /// A new sign-in for `tenant` (`organizations` or a tenant id), with a fresh verifier and
    /// state.
    pub fn new(tenant: &str) -> Result<BrowserSignIn> {
        Ok(BrowserSignIn::with(
            tenant,
            &random_urlsafe(24)?,
            &random_urlsafe(32)?,
        ))
    }

    fn with(tenant: &str, state: &str, verifier: &str) -> BrowserSignIn {
        BrowserSignIn {
            tenant: tenant.into(),
            state: state.into(),
            verifier: verifier.into(),
        }
    }

    /// The tenant segment the sign-in runs in.
    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    /// Where the browser starts: the Microsoft sign-in page, asking for a code for the Teams
    /// client and the `api.spaces.skype.com` scope. `select_account` lets the user pick the
    /// account (the browser profile is new, so nothing is picked for them).
    pub fn authorize_url(&self) -> String {
        let base = format!("{AUTHORITY}/{}/oauth2/v2.0/authorize", self.tenant);
        let scope = scope_for(RESOURCE_SPACES);
        let challenge = pkce_challenge(&self.verifier);
        let params = [
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", NATIVE_CLIENT_REDIRECT),
            ("response_mode", "query"),
            ("scope", scope.as_str()),
            ("state", self.state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ];
        match url::Url::parse_with_params(&base, params) {
            Ok(u) => u.into(),
            // The tenant comes from the config; one that breaks the address fails at the page.
            Err(_) => base,
        }
    }

    /// The code in the address the sign-in page redirected to. An `error` in it becomes the
    /// same error the device code gives (a policy block keeps its AADSTS code); an answer whose
    /// `state` is not this sign-in's is refused. No error text carries the code.
    pub fn code_from_redirect(&self, redirected: &str) -> Result<String> {
        let url = url::Url::parse(redirected).map_err(|_| {
            Error::Auth("the sign-in page answered with an address that cannot be read".into())
        })?;
        let fragment = url.fragment().unwrap_or_default().to_string();
        let pairs = url
            .query_pairs()
            .into_owned()
            .chain(url::form_urlencoded::parse(fragment.as_bytes()).into_owned());
        let (mut code, mut state, mut error, mut description) = (None, None, None, None);
        for (k, v) in pairs {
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
            return Err(auth_failure(&err, &v));
        }
        if state.as_deref() != Some(self.state.as_str()) {
            tracing::warn!("browser sign-in: the answer is not for this sign-in (state), ignored");
            return Err(Error::Auth(
                "the sign-in answer does not belong to this sign-in (state mismatch)".into(),
            ));
        }
        code.filter(|c| !c.is_empty())
            .ok_or_else(|| Error::Auth("the sign-in page answered with no code".into()))
    }

    /// The token request that redeems `code`: the same redirect and the verifier.
    fn exchange_form(&self, code: &str) -> Vec<(&'static str, String)> {
        vec![
            ("client_id", CLIENT_ID.into()),
            ("grant_type", "authorization_code".into()),
            ("code", code.into()),
            ("redirect_uri", NATIVE_CLIENT_REDIRECT.into()),
            ("code_verifier", self.verifier.clone()),
            ("scope", scope_for(RESOURCE_SPACES)),
        ]
    }
}

/// Parses the `authsvc/v1.0/authz` response.
pub fn parse_authz(body: &str) -> Result<SkypeToken> {
    let v: Value = serde_json::from_str(body)?;
    let tokens = v.get("tokens");
    let token = tokens
        .and_then(|t| t.get("skypeToken"))
        .or_else(|| v.get("skypeToken").and_then(|t| t.get("skypetoken")))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            let msg = s(v.get("message")).or_else(|| {
                v.pointer("/status/text")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
            Error::Auth(format!(
                "authz returned no skype token: {}",
                msg.unwrap_or_default()
            ))
        })?
        .to_string();
    let expires_in_s = num(tokens.and_then(|t| t.get("expiresIn"))).unwrap_or(3600);
    let region = s(v.get("region"));
    let gtms = v.get("regionGtms");
    let trim = |u: String| u.trim_end_matches('/').to_string();
    let chat_service = s(gtms.and_then(|g| g.get("chatService")))
        .map(trim)
        .or_else(|| {
            region
                .as_ref()
                .map(|r| format!("https://{r}.ng.msg.teams.microsoft.com"))
        })
        .unwrap_or_else(|| FALLBACK_CHAT_SERVICE.into());
    let middle_tier = s(gtms.and_then(|g| g.get("middleTier")))
        .map(trim)
        .or_else(|| {
            region
                .as_ref()
                .map(|r| format!("https://teams.microsoft.com/api/mt/{r}"))
        })
        .unwrap_or_else(|| FALLBACK_MIDDLE_TIER.into());
    // Teams web sends presence to the regional unified presence service; the global host
    // refuses this client's presence token.
    let presence = s(gtms.and_then(|g| g.get("presenceUPS")))
        .map(|u| format!("{}/v1", trim(u)))
        .unwrap_or_else(|| FALLBACK_PRESENCE.into());
    // The middle tier's partition is not where the meetings live (an EMEA tenant can have an
    // `amer` middle tier), so the meeting content service comes from its own key.
    let mcp_service = url_of(gtms.and_then(|g| g.get("mcpService"))).map(trim);
    let groups_service = url_of(gtms.and_then(|g| g.get("groupsServiceV2"))).map(trim);
    if let Some(Value::Object(g)) = gtms {
        // Key names only: the values are this account's hosts.
        let keys: Vec<&str> = g.keys().map(String::as_str).collect();
        tracing::debug!(?keys, "authz regionGtms");
    }
    Ok(SkypeToken {
        token,
        expires_in_s,
        chat_service,
        middle_tier,
        presence,
        mcp_service,
        groups_service,
        image_service: None,
        geo: geo_of(gtms),
        region,
    })
}

/// A failed sign-in step goes in the log whatever the log level, with the reason (the token
/// service's error code and text, scrubbed of anything token-like).
fn warn_sign_in(what: &str, e: &Error) {
    tracing::warn!(reason = %logsafe::text(&e.to_string()), "{what}");
}

fn token_url(tenant: &str, v2: bool) -> String {
    if v2 {
        format!("{AUTHORITY}/{tenant}/oauth2/v2.0/token")
    } else {
        format!("{AUTHORITY}/{tenant}/oauth2/token")
    }
}

/// Starts a device-code sign-in.
pub async fn start_device_code(http: &reqwest::Client, tenant: &str) -> Result<DeviceCode> {
    let url = format!("{AUTHORITY}/{tenant}/oauth2/devicecode");
    let req = http
        .post(&url)
        .header("User-Agent", USER_AGENT)
        .form(&[("client_id", CLIENT_ID), ("resource", RESOURCE_SPACES)]);
    let mut rq = Req::begin_str(&Method::POST, &url, 1);
    let resp = rq.send(req).await?;
    let body = rq.text(resp).await?;
    parse_device_code(&body).inspect_err(|e| warn_sign_in("device code request failed", e))
}

/// Polls until the user finishes signing in, the code expires, or sign-in fails.
pub async fn poll_device_code(
    http: &reqwest::Client,
    tenant: &str,
    dc: &DeviceCode,
) -> Result<TokenResponse> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(dc.expires_in_s);
    let mut interval = dc.interval_s;
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        if tokio::time::Instant::now() > deadline {
            return Err(Error::DeviceCodeExpired);
        }
        let url = token_url(tenant, false);
        let req = http.post(&url).header("User-Agent", USER_AGENT).form(&[
            ("client_id", CLIENT_ID),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("code", dc.device_code.as_str()),
        ]);
        let mut rq = Req::begin_str(&Method::POST, &url, 1);
        let resp = rq.send(req).await?;
        let body = rq.text(resp).await?;
        match parse_token_response(&body).inspect_err(|e| warn_sign_in("sign-in poll failed", e))? {
            PollOutcome::Pending => {}
            PollOutcome::SlowDown => interval += 5,
            PollOutcome::Done(t) => return Ok(t),
        }
    }
}

/// Redeems the code of a browser sign-in for tokens (v2 endpoint, no `Origin` header: with one
/// the answer would be a single-page-app refresh token that lasts 24 hours).
pub async fn exchange_code(
    http: &reqwest::Client,
    sign_in: &BrowserSignIn,
    code: &str,
) -> Result<TokenResponse> {
    let url = token_url(&sign_in.tenant, true);
    let req = http
        .post(&url)
        .header("User-Agent", USER_AGENT)
        .form(&sign_in.exchange_form(code));
    let mut rq = Req::begin_str(&Method::POST, &url, 1);
    let resp = rq.send(req).await?;
    let body = rq.text(resp).await?;
    match parse_token_response(&body)
        .inspect_err(|e| warn_sign_in("browser sign-in code exchange failed", e))?
    {
        PollOutcome::Done(t) => Ok(t),
        _ => Err(Error::Auth(
            "unexpected pending response to a code exchange".into(),
        )),
    }
}

/// Exchanges a refresh token for an access token for `resource`.
pub async fn refresh(
    http: &reqwest::Client,
    tenant: &str,
    refresh_token: &str,
    resource: &str,
) -> Result<TokenResponse> {
    let scope = scope_for(resource);
    let url = token_url(tenant, true);
    let req = http.post(&url).header("User-Agent", USER_AGENT).form(&[
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("scope", scope.as_str()),
    ]);
    let mut rq = Req::begin_str(&Method::POST, &url, 1);
    let resp = rq.send(req).await?;
    let body = rq.text(resp).await?;
    let outcome = parse_token_response(&body).inspect_err(|e| {
        tracing::warn!(resource = %logsafe::text(resource), reason = %logsafe::text(&e.to_string()), "token refresh rejected");
    })?;
    match outcome {
        PollOutcome::Done(t) => Ok(t),
        _ => Err(Error::Auth(
            "unexpected pending response to a refresh".into(),
        )),
    }
}

/// Exchanges the `api.spaces.skype.com` access token for a skypetoken.
pub async fn skypetoken(http: &reqwest::Client, spaces_access_token: &str) -> Result<SkypeToken> {
    let url = "https://teams.microsoft.com/api/authsvc/v1.0/authz";
    let req = http
        .post(url)
        .header("User-Agent", USER_AGENT)
        .header("Authorization", format!("Bearer {spaces_access_token}"))
        .header("Accept", "application/json; ver=1.0")
        .header("Content-Length", "0");
    let mut rq = Req::begin_str(&Method::POST, url, 1);
    let resp = rq.send(req).await?;
    let status = resp.status().as_u16();
    let body = rq.text(resp).await?;
    if status >= 400 {
        let e = Error::status("authz", status, &body);
        warn_sign_in("skypetoken exchange failed", &e);
        return Err(e);
    }
    parse_authz(&body).inspect_err(|e| warn_sign_in("skypetoken answer not understood", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_code_accepts_string_numbers() {
        let dc = parse_device_code(
            r#"{"user_code":"GRUE55CDY","device_code":"DC","verification_url":"https://microsoft.com/devicelogin",
                "expires_in":"900","interval":"5","message":"To sign in..."}"#,
        )
        .unwrap();
        assert_eq!(dc.user_code, "GRUE55CDY");
        assert_eq!(dc.interval_s, 5);
        assert_eq!(dc.expires_in_s, 900);
    }

    #[test]
    fn device_code_v2_uri_field() {
        let dc = parse_device_code(
            r#"{"user_code":"A","device_code":"B","verification_uri":"https://login.microsoft.com/device","expires_in":600,"interval":1}"#,
        )
        .unwrap();
        assert_eq!(dc.verification_url, "https://login.microsoft.com/device");
    }

    #[test]
    fn token_poll_states() {
        assert!(matches!(
            parse_token_response(r#"{"error":"authorization_pending"}"#).unwrap(),
            PollOutcome::Pending
        ));
        assert!(matches!(
            parse_token_response(r#"{"error":"slow_down"}"#).unwrap(),
            PollOutcome::SlowDown
        ));
        assert!(matches!(
            parse_token_response(r#"{"error":"expired_token"}"#),
            Err(Error::DeviceCodeExpired)
        ));
        assert!(matches!(
            parse_token_response(r#"{"error":"invalid_grant","error_description":"AADSTS70000: bad\r\nTrace ID: x"}"#),
            Err(Error::Auth(m)) if m == "invalid_grant: AADSTS70000: bad"
        ));
        match parse_token_response(
            r#"{"access_token":"AT","refresh_token":"RT","expires_in":"3599"}"#,
        )
        .unwrap()
        {
            PollOutcome::Done(t) => {
                assert_eq!(t.access_token, "AT");
                assert_eq!(t.refresh_token.as_deref(), Some("RT"));
                assert_eq!(t.expires_in_s, 3599);
                assert!(!format!("{t:?}").contains("AT"));
            }
            other => panic!("{other:?}"),
        }
    }

    // Error bodies in the shape the token service documents (ids are made up). The device-code
    // start answers 400 with this body when a policy blocks the flow; the poll answers the same
    // way once the user finishes signing in on a blocked account.
    const START_BLOCKED_BY_CA: &str = r#"{"error":"invalid_request","error_description":"AADSTS53003: Access has been blocked by Conditional Access policies. The access policy does not allow token issuance.\r\nTrace ID: 00000000-0000-0000-0000-000000000001\r\nCorrelation ID: 00000000-0000-0000-0000-000000000002\r\nTimestamp: 2026-11-24 10:00:00Z","error_codes":[53003],"timestamp":"2026-11-24 10:00:00Z","trace_id":"00000000-0000-0000-0000-000000000001","correlation_id":"00000000-0000-0000-0000-000000000002","error_uri":"https://login.microsoftonline.com/error?code=53003"}"#;
    const POLL_BLOCKED_BY_SECURITY_POLICY: &str = r#"{"error":"access_denied","error_description":"AADSTS530032: The tenant admin has configured a security policy that blocks this request.\r\nTrace ID: x","error_codes":[530032]}"#;
    // 50199 only asks the user to confirm the app: not a block. 70018 is a mistyped user code.
    const POLL_CONFIRMATION_PROMPT: &str = r#"{"error":"interaction_required","error_description":"AADSTS50199: For security reasons, user confirmation is required for this request.\r\nTrace ID: x","error_codes":[50199]}"#;
    const START_BAD_USER_CODE: &str = r#"{"error":"invalid_grant","error_description":"AADSTS70018: Invalid verification code due to User typing in wrong user code for device code flow.","error_codes":[70018]}"#;

    #[test]
    fn device_code_start_blocked_by_conditional_access_is_a_policy_block() {
        let e = parse_device_code(START_BLOCKED_BY_CA).unwrap_err();
        let (code, name) = e.policy_block().expect("a policy block");
        assert_eq!(code, 53003);
        assert_eq!(name, "BlockedByConditionalAccess");
        // The text other code reads stays what it was: error name and the first line.
        assert_eq!(
            e.to_string(),
            "auth: invalid_request: AADSTS53003: Access has been blocked by Conditional Access policies. The access policy does not allow token issuance."
        );
    }

    #[test]
    fn token_poll_blocked_by_a_security_policy_is_a_policy_block() {
        let e = parse_token_response(POLL_BLOCKED_BY_SECURITY_POLICY).unwrap_err();
        assert_eq!(e.policy_block().map(|(c, _)| c), Some(530032));
    }

    #[test]
    fn other_sign_in_failures_are_not_policy_blocks() {
        let e = parse_token_response(POLL_CONFIRMATION_PROMPT).unwrap_err();
        assert!(e.policy_block().is_none());
        assert!(matches!(e, Error::Auth(m) if m.starts_with("interaction_required: AADSTS50199")));
        let e = parse_device_code(START_BAD_USER_CODE).unwrap_err();
        assert!(e.policy_block().is_none());
        assert!(matches!(e, Error::Auth(_)));
        // No AADSTS number at all.
        let e = parse_token_response(r#"{"error":"invalid_grant","error_description":"bad"}"#)
            .unwrap_err();
        assert!(e.policy_block().is_none());
    }

    #[test]
    fn the_code_comes_from_the_description_or_else_error_codes() {
        assert_eq!(aadsts_code("x: AADSTS53003: y"), Some(53003));
        assert_eq!(aadsts_code("AADSTS: none"), None);
        assert_eq!(aadsts_code("no code"), None);
        // A description without the number still has it in `error_codes`.
        let e = parse_token_response(
            r#"{"error":"access_denied","error_description":"blocked","error_codes":[53003]}"#,
        )
        .unwrap_err();
        assert_eq!(e.policy_block().map(|(c, _)| c), Some(53003));
    }

    /// The codes Microsoft documents as policy blocks (reference-error-codes). 50199 and 53004
    /// (register for multi-factor) are not among them.
    #[test]
    fn the_policy_block_list() {
        for c in [53000, 53001, 53002, 53003, 530032, 530035, 50131] {
            assert!(policy_block_name(c).is_some(), "{c}");
        }
        for c in [50199, 53004, 70016, 70018, 50076, 700082] {
            assert!(policy_block_name(c).is_none(), "{c}");
        }
    }

    // ---- the browser sign-in (authorization code with PKCE) ----

    fn browser_sign_in() -> BrowserSignIn {
        BrowserSignIn::with("organizations", "STATE-1", "VERIFIER-abc_123")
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
    fn a_new_browser_sign_in_has_a_fresh_verifier_and_state() {
        let a = BrowserSignIn::new("organizations").unwrap();
        let b = BrowserSignIn::new("organizations").unwrap();
        // 32 random bytes in URL-safe base64 without padding: 43 characters (RFC 7636 asks for
        // 43 to 128 of [A-Za-z0-9-._~]).
        assert_eq!(a.verifier.len(), 43);
        let unreserved = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        assert!(a.verifier.chars().all(unreserved), "{}", a.verifier.len());
        assert!(a.state.len() >= 22 && a.state.chars().all(unreserved));
        assert_ne!(a.verifier, b.verifier);
        assert_ne!(a.state, b.state);
        assert_eq!(a.tenant(), "organizations");
        // Neither secret shows in a debug print.
        let dbg = format!("{a:?}");
        assert!(
            !dbg.contains(&a.verifier) && !dbg.contains(&a.state),
            "{dbg}"
        );
    }

    #[test]
    fn the_authorize_address_asks_the_teams_client_for_a_code_with_pkce() {
        let b = browser_sign_in();
        let url = url::Url::parse(&b.authorize_url()).unwrap();
        assert_eq!(
            url.as_str().split('?').next().unwrap(),
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize"
        );
        let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
        let want = [
            ("client_id", CLIENT_ID.to_string()),
            ("response_type", "code".into()),
            ("redirect_uri", NATIVE_CLIENT_REDIRECT.into()),
            ("response_mode", "query".into()),
            ("scope", scope_for(RESOURCE_SPACES)),
            ("state", "STATE-1".into()),
            ("code_challenge", pkce_challenge("VERIFIER-abc_123")),
            ("code_challenge_method", "S256".into()),
            ("prompt", "select_account".into()),
        ];
        for (k, v) in &want {
            assert_eq!(q.get(*k), Some(v), "{k}");
        }
        assert_eq!(q.len(), want.len(), "{q:?}");
        // The verifier stays here: only its hash goes to the browser.
        assert!(!b.authorize_url().contains("VERIFIER"));
    }

    #[test]
    fn the_code_comes_from_the_redirect_when_the_state_matches() {
        let b = browser_sign_in();
        let at = |q: &str| format!("{NATIVE_CLIENT_REDIRECT}{q}");
        assert_eq!(
            b.code_from_redirect(&at("?code=0.AXo-code%2Bpart&state=STATE-1&session_state=x"))
                .unwrap(),
            "0.AXo-code+part"
        );
        // A fragment answer reads the same.
        assert_eq!(
            b.code_from_redirect(&at("#code=C2&state=STATE-1")).unwrap(),
            "C2"
        );
        // Another sign-in's answer (or a forged one) is refused.
        let e = b
            .code_from_redirect(&at("?code=C&state=OTHER"))
            .unwrap_err();
        assert!(matches!(e, Error::Auth(m) if m.contains("state")));
        let e = b.code_from_redirect(&at("?code=C")).unwrap_err();
        assert!(matches!(e, Error::Auth(_)));
        // No code at all.
        let e = b.code_from_redirect(&at("?state=STATE-1")).unwrap_err();
        assert!(matches!(e, Error::Auth(m) if m.contains("no code")));
        assert!(b.code_from_redirect("not an address").is_err());
        // The error text never carries the code.
        let e = b
            .code_from_redirect(&at("?code=SECRETCODE&state=OTHER"))
            .unwrap_err();
        assert!(!e.to_string().contains("SECRETCODE"));
    }

    #[test]
    fn a_refusal_in_the_redirect_is_classified_like_the_device_code() {
        let b = browser_sign_in();
        let blocked = format!(
            "{NATIVE_CLIENT_REDIRECT}?error=access_denied&error_description=AADSTS53003%3a+Access+has+been+blocked+by+Conditional+Access+policies.%0d%0aTrace+ID%3a+x&state=STATE-1"
        );
        let e = b.code_from_redirect(&blocked).unwrap_err();
        assert_eq!(e.policy_block().map(|(c, _)| c), Some(53003));
        // The user cancelling is not a block.
        let cancelled = format!(
            "{NATIVE_CLIENT_REDIRECT}?error=access_denied&error_description=AADSTS65004%3a+User+declined+to+consent&state=STATE-1"
        );
        let e = b.code_from_redirect(&cancelled).unwrap_err();
        assert!(e.policy_block().is_none());
        assert!(
            matches!(e, Error::Auth(m) if m == "access_denied: AADSTS65004: User declined to consent")
        );
    }

    #[test]
    fn the_code_exchange_sends_the_verifier_and_the_same_redirect() {
        let b = browser_sign_in();
        let form: std::collections::HashMap<&str, String> =
            b.exchange_form("THE-CODE").into_iter().collect();
        assert_eq!(form["client_id"], CLIENT_ID);
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["code"], "THE-CODE");
        assert_eq!(form["redirect_uri"], NATIVE_CLIENT_REDIRECT);
        assert_eq!(form["code_verifier"], "VERIFIER-abc_123");
        assert_eq!(form["scope"], scope_for(RESOURCE_SPACES));
        assert_eq!(form.len(), 6);
    }

    /// The answer of the spike (2026-11-24, shape only): a native-client refresh token with no
    /// `refresh_token_expires_in`. A policy refusal at the exchange is a block as well.
    #[test]
    fn the_code_exchange_answer_is_a_token_response() {
        let ok = r#"{"token_type":"Bearer","scope":"https://api.spaces.skype.com/user_impersonation https://api.spaces.skype.com/.default","expires_in":8010,"ext_expires_in":8010,"access_token":"AT","refresh_token":"RT","foci":"1"}"#;
        match parse_token_response(ok).unwrap() {
            PollOutcome::Done(t) => {
                assert_eq!(t.refresh_token.as_deref(), Some("RT"));
                assert_eq!(t.expires_in_s, 8010);
            }
            other => panic!("{other:?}"),
        }
        let e = parse_token_response(START_BLOCKED_BY_CA).unwrap_err();
        assert_eq!(e.policy_block().map(|(c, _)| c), Some(53003));
    }

    #[test]
    fn authz_with_region_gtms() {
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"SKY","expiresIn":86399,"tokenType":"SkypeToken"},"region":"emea","partition":"emea02",
                "regionGtms":{"chatService":"https://emea.ng.msg.teams.microsoft.com/","middleTier":"https://teams.microsoft.com/api/mt/emea"}}"#,
        )
        .unwrap();
        assert_eq!(t.token, "SKY");
        assert_eq!(t.expires_in_s, 86399);
        assert_eq!(t.chat_service, "https://emea.ng.msg.teams.microsoft.com");
        assert_eq!(t.middle_tier, "https://teams.microsoft.com/api/mt/emea");
        assert!(!format!("{t:?}").contains("SKY"));
        assert_eq!(t.presence, FALLBACK_PRESENCE);
    }

    #[test]
    fn authz_reads_the_regional_presence_service() {
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},"region":"amer",
                "regionGtms":{"presenceUPS":"https://teams.cloud.microsoft/ups/noam/"}}"#,
        )
        .unwrap();
        assert_eq!(t.presence, "https://teams.cloud.microsoft/ups/noam/v1");
    }

    /// The meeting content service has its own key: an EMEA tenant may have an `amer` middle
    /// tier (shape of the reference capture).
    #[test]
    fn authz_reads_the_meeting_content_service() {
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},"region":"emea",
                "regionGtms":{"middleTier":"https://teams.microsoft.com/api/mt/part/amer-03",
                "mcpService":"https://teams.microsoft.com/api/mcps/eu/"}}"#,
        )
        .unwrap();
        assert_eq!(
            t.mcp_service.as_deref(),
            Some("https://teams.microsoft.com/api/mcps/eu")
        );
        let t = parse_authz(r#"{"tokens":{"skypeToken":"S","expiresIn":100}}"#).unwrap();
        assert_eq!(t.mcp_service, None);
        assert_eq!(t.geo, None);
    }

    /// The group photo service has its own key, a string or the consumer answer's object.
    #[test]
    fn authz_reads_the_groups_service() {
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},
                "regionGtms":{"groupsServiceV2":"https://groups.example/api/"}}"#,
        )
        .unwrap();
        assert_eq!(
            t.groups_service.as_deref(),
            Some("https://groups.example/api")
        );
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},
                "regionGtms":{"groupsServiceV2":{"endpointUrl":"https://g.example"}}}"#,
        )
        .unwrap();
        assert_eq!(t.groups_service.as_deref(), Some("https://g.example"));
        let t = parse_authz(r#"{"tokens":{"skypeToken":"S","expiresIn":100}}"#).unwrap();
        assert_eq!(t.groups_service, None);
    }

    /// Without `mcpService`, the geography comes from the hosts that name one, not from the
    /// middle tier's partition (the reference answer: `amer-03` middle tier, `emea` CSA and
    /// presence, a country code in the chat service).
    #[test]
    fn authz_reads_the_geography_from_the_hosts_that_carry_it() {
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},"region":"amer",
                "regionGtms":{"chatService":"https://at.ng.msg.teams.microsoft.com",
                "middleTier":"https://teams.microsoft.com/api/mt/part/amer-03",
                "chatSvcAggAfd":"https://teams.microsoft.com/api/csa/emea",
                "presenceUPS":"https://teams.microsoft.com/ups/emea"}}"#,
        )
        .unwrap();
        assert_eq!(t.mcp_service, None);
        assert_eq!(t.geo.as_deref(), Some("emea"));
        // Calling's flight proxy host, and the consumer answer's object form.
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},
                "regionGtms":{"calling_conversationServiceUrl":"https://api-apac.flightproxy.teams.microsoft.com/api/v2/epconv",
                "mcpService":{"endpointUrl":"https://teams.microsoft.com/api/mcps/ap"}}}"#,
        )
        .unwrap();
        assert_eq!(t.geo.as_deref(), Some("apac"));
        assert_eq!(
            t.mcp_service.as_deref(),
            Some("https://teams.microsoft.com/api/mcps/ap")
        );
        // A country code is not a geography.
        let t = parse_authz(
            r#"{"tokens":{"skypeToken":"S","expiresIn":100},
                "regionGtms":{"chatService":"https://at.ng.msg.teams.microsoft.com"}}"#,
        )
        .unwrap();
        assert_eq!(t.geo, None);
    }

    #[test]
    fn authz_falls_back_to_region_then_default() {
        let t = parse_authz(r#"{"tokens":{"skypeToken":"S","expiresIn":"100"},"region":"amer"}"#)
            .unwrap();
        assert_eq!(t.chat_service, "https://amer.ng.msg.teams.microsoft.com");
        let t = parse_authz(r#"{"skypeToken":{"skypetoken":"S"}}"#).unwrap();
        assert_eq!(t.chat_service, FALLBACK_CHAT_SERVICE);
        assert!(parse_authz(r#"{"status":{"code":403,"text":"denied"}}"#).is_err());
    }
}
