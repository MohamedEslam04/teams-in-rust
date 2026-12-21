//! Authenticated client: owns tokens, refreshes them before they expire, and sends requests
//! with the right headers for each backend.

use crate::auth::{self, DeviceCode, SkypeToken};
use crate::broker::{AppToken, Audience, TokenCache};
use crate::client_info::{
    AUTHORITY, CLIENT_ID, RESOURCE_CSA, RESOURCE_GRAPH, RESOURCE_PRESENCE, RESOURCE_SPACES,
    USER_AGENT, scope_for,
};
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::http::{
    Backend, Tokens, backend_of, backend_of_personal, headers_for, headers_for_personal,
};
use crate::logsafe;
use crate::personal;
use crate::reqlog::{Expected, Req};
use crate::shared_read::SharedRead;
use reqwest::Method;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::Mutex;
use url::Url;

/// What an app persists to resume a session: store `refresh_token` in the system keyring and
/// `epid` anywhere (it is not secret).
#[derive(Clone)]
pub struct Session {
    pub tenant: String,
    pub refresh_token: String,
    /// Endpoint id, a UUID reused across runs so Teams does not hit its endpoint limit.
    pub epid: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("tenant", &self.tenant)
            .field("epid", &self.epid)
            .finish_non_exhaustive()
    }
}

/// Generates a new endpoint id.
pub fn new_epid() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct State {
    tokens: Tokens,
    refresh_token: String,
    /// Earliest expiry across the tokens we hold.
    /// Wall-clock expiry. `Instant` would stop during system suspend and miss expiry after sleep.
    expires_at: SystemTime,
    chat_service: String,
    middle_tier: String,
    presence: String,
    /// `regionGtms.mcpService`, when the skypetoken answer has it.
    mcp_service: Option<String>,
    /// `regionGtms.groupsServiceV2`, when the skypetoken answer has it (the group photo).
    groups_service: Option<String>,
    /// The geography the `regionGtms` hosts name (`SkypeToken::geo`).
    geo: Option<String>,
    region: Option<String>,
    /// Tokens for every other audience, minted on first use.
    cache: TokenCache,
    /// Personal account: the token service wanted the Teams free `Origin` last time, so the next
    /// token request starts with it.
    personal_origin: bool,
    /// Personal account: the middle-tier token was refused once, so it is not asked for again in
    /// this run (every refused token request counts against the account).
    personal_mt_refused: bool,
    /// Personal account: the middle tier refused a profile picture (401), so no other one is
    /// asked for in this run: each would be refused the same way.
    personal_avatars_refused: bool,
    /// Personal account: where profile pictures are read ([`personal::image_service`]); empty
    /// until the first refresh.
    image_service: String,
    /// Personal account: the picture cookie of the current skypetoken. Kept in memory only.
    image_cookie: ImageCookie,
    /// Microsoft rejected this session's refresh token ([`session_rejection`]): every later
    /// token request answers this error without the network until a new sign-in is adopted.
    lost: Option<Error>,
}

/// The cookie the Teams free picture service wants with every picture
/// ([`personal::image_cookie_request`]). Never printed, logged or saved.
#[derive(Clone, PartialEq)]
enum ImageCookie {
    /// Not asked for since the last skypetoken.
    Unknown,
    /// The `Cookie` header value.
    Have(String),
    /// Asked for and not given: not asked again until the next skypetoken.
    Failed,
}

/// Request body for [`Client::request_raw_as`].
pub enum RawBody<'a> {
    None,
    Json(&'a Value),
    /// A content type and the bytes to send.
    Bytes(&'a str, Vec<u8>),
}

/// Response of [`Client::request_raw_as`].
pub struct RawResponse {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
}

/// Per directory id: whether Graph said the person has no manager (`Client::no_manager`).
pub(crate) type ManagerSlots =
    std::sync::Mutex<std::collections::HashMap<String, Arc<Mutex<bool>>>>;

/// Authenticated Teams client. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    tenant: String,
    epid: String,
    /// A personal (Teams free) account: its session's tenant is a personal one
    /// ([`personal::is_personal_tenant`]). Fixed for the client's life.
    personal: bool,
    state: Arc<Mutex<State>>,
    /// Held while the picture cookie is asked for, so pictures drawn together ask once.
    image_cookie_setup: Arc<Mutex<()>>,
    /// Delve answered 403 in every region: it refuses this account (a guest, say), so no later
    /// person card asks it in this run ([`Client::loki_details`]).
    pub(crate) loki_refused: Arc<std::sync::atomic::AtomicBool>,
    /// Held by the one person card that asks Delve first, until Delve's answer to this account is
    /// known (`loki_settled`), so cards drawn together send one probe, not one each.
    pub(crate) loki_probe: Arc<Mutex<()>>,
    /// Delve's answer to this account is known: it answered a request, or refused in every region.
    pub(crate) loki_settled: Arc<std::sync::atomic::AtomicBool>,
    /// Per person (directory id): whether Graph said they have no manager (404), kept for the run.
    /// The lock is held across the lookup, so lookups of one person made together send one request.
    pub(crate) no_manager: Arc<ManagerSlots>,
    /// The `users/ME/properties` bag as last read ([`Client::user_properties`]). The lock is
    /// held across the read, so reads made together send one request.
    pub(crate) property_bag: Arc<Mutex<PropertyBag>>,
    /// The two answers of the chat aggregator's team list, shared by the callers that ask for
    /// them together ([`Client::snapshot`], [`Client::teams_and_channels_recent`]).
    pub(crate) csa_reads: Arc<CsaReads>,
    /// True while the session is lost (`State::lost`), for the app to sign in again
    /// ([`Client::session_lost`]).
    session_lost: Arc<tokio::sync::watch::Sender<bool>>,
    /// Held while the tokens are refreshed, so callers that find them due together (every request
    /// after a wake from sleep) send one refresh: each refresh is up to five token requests, and
    /// refused ones count against the account.
    refreshing: Arc<Mutex<()>>,
}

/// The last answers of `GET csa/api/v1/teams/users/me` (chats and teams) and `.../v3/...` (teams
/// with their list state). Each is about 750 KB, so a start that asks for them from several places
/// sends one request of each.
#[derive(Default)]
pub(crate) struct CsaReads {
    pub(crate) snapshot: SharedRead<Value>,
    pub(crate) teams: SharedRead<Value>,
}

/// The last read of the `users/ME/properties` bag and when it answered.
#[derive(Default)]
pub(crate) struct PropertyBag {
    pub(crate) read: Option<(std::time::Instant, Value)>,
}

/// Installs the rustls crypto provider once (both reqwest and the websocket use rustls). It is
/// ring, the provider the WebRTC stack needs anyway; reqwest has no built-in one
/// (`rustls-no-provider`), so a client built before this call panics.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn build_http() -> Result<reqwest::Client> {
    install_crypto_provider();
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // Close idle connections before the servers or a suspend do, so fewer requests start on
        // a dead one.
        .pool_idle_timeout(Duration::from_secs(50))
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()?)
}

/// Wait before a read that got no answer is sent again.
const RESEND_DELAY: Duration = Duration::from_millis(300);

/// The wait a `Retry-After` header asks for, when it is a number of seconds. The other form
/// (an HTTP date), an empty or a broken value give none.
fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    retry_after_secs(value)
}

fn retry_after_secs(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// An answer of [`Client::request_answer`]: what the callers of [`Client::request`] read.
struct Answer {
    status: u16,
    text: String,
    location: Option<String>,
    retry_after: Option<Duration>,
}

/// True when a request that failed with `err` may be sent again as it is: a read (GET or HEAD)
/// whose connection failed or broke before an answer. A timeout is not resent: the server may be
/// slow, and a second wait doubles the delay.
fn resend_safe(method: &Method, err: &reqwest::Error) -> bool {
    (*method == Method::GET || *method == Method::HEAD)
        && (err.is_connect() || err.is_request())
        && !err.is_timeout()
}

/// Seconds before expiry at which tokens are refreshed.
const REFRESH_MARGIN: Duration = Duration::from_secs(300);

/// True when tokens expiring at `expires_at` must be refreshed at wall-clock time `now`.
fn refresh_due(expires_at: SystemTime, now: SystemTime) -> bool {
    expires_at <= now + REFRESH_MARGIN
}

/// True when `url` is an https URL on the host of `aud`. Loki also runs per region, as
/// `nam.loki.delve.office.com`, and takes the same token. App tokens are for the app, not for
/// IronTeams's own requests, so an app audience owns nothing, except the Power Platform
/// resources (`Audience::power_platform`), which own the environment hosts of the connectivity
/// API.
fn audience_owns(aud: &Audience, url: &Url) -> bool {
    if let Audience::App(resource) = aud {
        return crate::broker::POWER_PLATFORM_RESOURCES.contains(&resource.as_str())
            && url.scheme() == "https"
            && url.host_str().is_some_and(|h| {
                h.to_ascii_lowercase()
                    .ends_with(".environment.api.powerplatform.com")
            });
    }
    // The provisioning token is minted for `templates.teams.microsoft.com` but sent to the
    // `/fabric/` path of the main Teams host.
    if *aud == Audience::Templates {
        return url.scheme() == "https"
            && url.host_str().map(str::to_ascii_lowercase).as_deref()
                == Some("teams.microsoft.com")
            && url.path().starts_with("/fabric/");
    }
    // The meeting content service is on the Teams web hosts (`regionGtms.mcpService`); its
    // resource is an app id, not a host.
    if *aud == Audience::MeetingContent {
        return url.scheme() == "https"
            && matches!(
                url.host_str().map(str::to_ascii_lowercase).as_deref(),
                Some("teams.microsoft.com" | "teams.cloud.microsoft")
            )
            && url.path().starts_with("/api/mcps/");
    }
    // The meeting options service is on the Teams web hosts too (`/api/mt/<region>/` plus
    // `/beta/meetings/v1/options/`), and takes the Spaces token (`meeting_options`); so, as a
    // guess, does the breakout rooms service (`/beta/breakoutRoom/`, `breakout_rooms`).
    if *aud == Audience::Spaces
        && url.scheme() == "https"
        && matches!(
            url.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("teams.microsoft.com" | "teams.cloud.microsoft")
        )
        && url.path().starts_with("/api/mt/")
        && (url.path().contains("/beta/meetings/v1/options/")
            || url.path().contains("/beta/breakoutRoom/"))
    {
        return true;
    }
    // Teams web sends the presence token to the regional unified presence service
    // (`regionGtms.presenceUPS`, under `/ups/` on the Teams web host), not to the resource host.
    if *aud == Audience::Presence
        && url.scheme() == "https"
        && matches!(
            url.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("teams.microsoft.com" | "teams.cloud.microsoft")
        )
        && url.path().starts_with("/ups/")
    {
        return true;
    }
    let Ok(res) = Url::parse(&aud.resource()) else {
        return false;
    };
    let (Some(host), Some(want)) = (url.host_str(), res.host_str()) else {
        return false;
    };
    let (host, want) = (host.to_ascii_lowercase(), want.to_ascii_lowercase());
    url.scheme() == "https"
        && (host == want
            || (*aud == Audience::Loki && host.ends_with(&format!(".{want}")))
            || api_host(aud) == Some(host.as_str()))
}

/// True when `url` is a work Teams service that a personal account has no use for: a host the
/// work table gives credentials and the personal table does not. A link on any other host is not
/// refused (it goes without credentials, as for a work account).
fn refused_for_personal(url: &Url) -> bool {
    backend_of_personal(url) == Backend::Other && backend_of(url) != Backend::Other
}

/// True when `url` is a Teams free call that its service refuses for every personal account (seen
/// live 2026-12-04): the scheduled drafts (`/v1/users/ME/drafts` answers 501 "feature not
/// flighted") and the priority access list (`breakthroughlist`, and its `manage` write, answers
/// 405 "MethodNotAllowed"). Like [`refused_for_personal`] it is never sent; the caller gets
/// [`Error::NotForPersonal`].
fn unsupported_for_personal(url: &Url) -> bool {
    let path = url.path();
    match backend_of_personal(url) {
        Backend::ChatService => path.contains("/v1/users/ME/drafts"),
        Backend::TeamsApi => path.contains("/beta/userSettings/breakthroughlist"),
        _ => false,
    }
}

/// [`auth::refresh`] with an optional `claims` request parameter (conditional access).
async fn mint_with_claims(
    http: &reqwest::Client,
    tenant: &str,
    refresh_token: &str,
    resource: &str,
    claims: Option<&str>,
) -> Result<auth::TokenResponse> {
    let scope = scope_for(resource);
    let mut form = vec![
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("scope", scope.as_str()),
    ];
    if let Some(c) = claims {
        form.push(("claims", c));
    }
    let url = format!("{AUTHORITY}/{tenant}/oauth2/v2.0/token");
    let req = http.post(&url).header("User-Agent", USER_AGENT).form(&form);
    let mut rq = Req::begin_str(&Method::POST, &url, 1);
    let resp = rq.send(req).await?;
    let body = rq.text(resp).await?;
    let outcome = auth::parse_token_response(&body).inspect_err(|e| {
        tracing::warn!(resource = %logsafe::text(resource), reason = %logsafe::text(&e.to_string()), "app token rejected");
    })?;
    match outcome {
        auth::PollOutcome::Done(t) => Ok(t),
        _ => Err(Error::Auth(
            "unexpected pending response to a refresh".into(),
        )),
    }
}

/// [`Client::mcp_service`] of a state.
fn mcps_of(st: &State) -> String {
    match &st.mcp_service {
        Some(u) => u.clone(),
        None => crate::recaps::mcps_base(st.geo.as_deref(), &st.middle_tier),
    }
}

/// The API host of an audience whose token resource is not the host that serves the API.
fn api_host(aud: &Audience) -> Option<&'static str> {
    match aud {
        Audience::Flow => Some("api.flow.microsoft.com"),
        Audience::OneNote => Some("www.onenote.com"),
        Audience::Engage => Some("engage.cloud.microsoft"),
        _ => None,
    }
}

impl Client {
    /// Starts a device-code sign-in. `on_code` is called once with the code to show to the user;
    /// the future resolves when the user has signed in.
    pub async fn sign_in_device_code(
        tenant: &str,
        epid: &str,
        on_code: impl FnOnce(&DeviceCode),
    ) -> Result<Client> {
        let http = build_http()?;
        let dc = auth::start_device_code(&http, tenant).await?;
        on_code(&dc);
        let tok = auth::poll_device_code(&http, tenant, &dc).await?;
        let refresh_token = tok
            .refresh_token
            .clone()
            .ok_or_else(|| Error::Auth("sign-in returned no refresh token".into()))?;
        Self::connect(
            http,
            Session {
                tenant: tenant.into(),
                refresh_token,
                epid: epid.into(),
            },
        )
        .await
    }

    /// Finishes a browser sign-in: takes the code from the address the sign-in page redirected
    /// to and redeems it. The session is the same as a device-code sign-in's (tenant, refresh
    /// token, epid), so storing and resuming it does not change.
    pub async fn sign_in_browser(
        sign_in: &auth::BrowserSignIn,
        epid: &str,
        redirected: &str,
    ) -> Result<Client> {
        let code = sign_in.code_from_redirect(redirected)?;
        let http = build_http()?;
        let tok = auth::exchange_code(&http, sign_in, &code).await?;
        let refresh_token = tok
            .refresh_token
            .ok_or_else(|| Error::Auth("sign-in returned no refresh token".into()))?;
        Self::connect(
            http,
            Session {
                tenant: sign_in.tenant().into(),
                refresh_token,
                epid: epid.into(),
            },
        )
        .await
    }

    /// Finishes a personal Microsoft account (Teams free) sign-in: takes the code from the address
    /// the sign-in page of [`personal::SignIn::authorize_url`] redirected to and redeems it (see
    /// [`personal`]). The client is a single-page app, so the redemption carries its `Origin` from
    /// the start. The session's tenant is [`personal::TENANT`], which is how the client and the
    /// stored session know the kind.
    pub async fn sign_in_personal(
        sign_in: &personal::SignIn,
        epid: &str,
        redirected: &str,
    ) -> Result<Client> {
        let http = build_http()?;
        let code = sign_in.code_from_redirect(redirected)?;
        let (tok, origin) =
            personal::token_request(&http, &sign_in.exchange_form(&code), true).await?;
        let refresh_token = tok
            .refresh_token
            .ok_or_else(|| Error::Auth("sign-in returned no refresh token".into()))?;
        tracing::info!(origin, "personal sign-in: code redeemed");
        let client = Self::unrefreshed(
            http,
            Session {
                tenant: personal::TENANT.into(),
                refresh_token,
                epid: epid.into(),
            },
        );
        client.state.lock().await.personal_origin = origin;
        client.sign_in_stored().await?;
        Ok(client)
    }

    /// True for a personal (Teams free) account's client. Work-only services fail at once with
    /// [`Error::NotForPersonal`] and send nothing.
    pub fn is_personal(&self) -> bool {
        self.personal
    }

    /// The headers a request to `url` carries with `tokens`: the table of this client's account
    /// kind ([`headers_for`] or [`headers_for_personal`]).
    pub fn headers_for(&self, url: &Url, tokens: &Tokens) -> Vec<(&'static str, String)> {
        if self.personal {
            headers_for_personal(url, tokens, &self.epid)
        } else {
            headers_for(url, tokens, &self.epid)
        }
    }

    /// True when this is a personal account and `url` is a work Teams service: the request is not
    /// sent at all (it would go without credentials, answer 401 and start a token refresh).
    fn refuses(&self, url: &Url) -> bool {
        self.personal && (refused_for_personal(url) || unsupported_for_personal(url))
    }

    /// True when this is a personal account whose middle-tier token was not minted (refused, or
    /// not asked yet) and `url` is the Teams free middle tier: the request would go without its
    /// bearer, so it is not sent.
    async fn no_middle_tier_token(&self, url: &Url) -> bool {
        self.personal
            && backend_of_personal(url) == Backend::TeamsApi
            && self.state.lock().await.tokens.spaces.is_none()
    }

    /// True once a personal account's profile picture was refused ([`Client::refuse_avatars`]).
    pub(crate) async fn avatars_refused(&self) -> bool {
        self.state.lock().await.personal_avatars_refused
    }

    /// Remembers for this run that the middle tier refuses this personal account's profile
    /// pictures. True the first time, so the caller says so once.
    pub(crate) async fn refuse_avatars(&self) -> bool {
        !std::mem::replace(&mut self.state.lock().await.personal_avatars_refused, true)
    }

    /// Where a personal account reads profile pictures: the picture service of the last refresh,
    /// or the middle tier before one.
    pub(crate) async fn image_service(&self) -> String {
        let st = self.state.lock().await;
        if st.image_service.is_empty() {
            st.middle_tier.clone()
        } else {
            st.image_service.clone()
        }
    }

    /// The `Cookie` header for a personal account's pictures: asked for once per skypetoken
    /// ([`personal::image_cookie_request`]), then kept in memory. `refused` is a cookie a picture
    /// was just refused with: it is dropped and a new one asked for, unless another picture did
    /// that already. `None` when the service gives none.
    pub(crate) async fn image_cookie(&self, refused: Option<&str>) -> Option<String> {
        let _setup = self.image_cookie_setup.lock().await;
        {
            let mut st = self.state.lock().await;
            if let Some(old) = refused
                && st.image_cookie == ImageCookie::Have(old.to_owned())
            {
                st.image_cookie = ImageCookie::Unknown;
            }
            match &st.image_cookie {
                ImageCookie::Have(c) => return Some(c.clone()),
                ImageCookie::Failed => return None,
                ImageCookie::Unknown => {}
            }
        }
        let got = self.ask_image_cookie().await;
        self.state.lock().await.image_cookie = match &got {
            Some(c) => ImageCookie::Have(c.clone()),
            None => ImageCookie::Failed,
        };
        got
    }

    /// Sends the web app's picture cookie request. Logs its outcome once (status and cookie
    /// count only).
    async fn ask_image_cookie(&self) -> Option<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let (url, headers) = personal::image_cookie_request(&self.image_service().await, &id);
        let parsed = Url::parse(&url).ok()?;
        // The tokens go to the Teams free middle tier only.
        if !self.personal || backend_of_personal(&parsed) != Backend::TeamsApi {
            return None;
        }
        self.ensure_fresh().await.ok()?;
        let tokens = self.tokens().await;
        tokens.spaces.as_ref()?;
        let mut req = self.http.post(parsed.clone()).header("Content-Length", "0");
        for (k, v) in self.headers_for(&parsed, &tokens) {
            req = req.header(k, v);
        }
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let mut rq = Req::begin(&Method::POST, &parsed, 1);
        let resp = match rq.send(req).await {
            Ok(resp) => resp,
            Err(e) => {
                tracing::info!(err = %logsafe::text(&e.to_string()), "personal account: picture cookie not asked");
                return None;
            }
        };
        let status = resp.status().as_u16();
        let cookie = personal::cookie_header(resp.headers());
        let _ = rq.bytes(resp).await;
        let count = cookie.as_deref().map_or(0, |c| c.split("; ").count());
        tracing::info!(
            status,
            cookies = count,
            "personal account: picture cookie asked"
        );
        cookie.filter(|_| (200..300).contains(&status))
    }

    /// Resumes a session from a stored refresh token.
    pub async fn resume(session: Session) -> Result<Client> {
        Self::connect(build_http()?, session).await
    }

    /// A client for a stored session, without touching the network. Its tokens are due, so the
    /// first request refreshes them; [`Client::sign_in_stored`] does that up front.
    pub fn restore(session: Session) -> Result<Client> {
        Ok(Self::unrefreshed(build_http()?, session))
    }

    /// Refreshes every token of a [`Client::restore`]d client: the network half of
    /// [`Client::resume`].
    pub async fn sign_in_stored(&self) -> Result<()> {
        self.refresh_all().await?;
        // Once per start: where Meeting Recaps will look (a host, never a token).
        let st = self.state.lock().await;
        let from = if st.mcp_service.is_some() {
            "regionGtms.mcpService"
        } else if st.geo.is_some() {
            "regionGtms geography"
        } else {
            "middle tier"
        };
        tracing::debug!(base = %mcps_of(&st), from, "meeting content service");
        Ok(())
    }

    /// Takes over the session of `other` (a new sign-in of the same tenant), so every clone of
    /// this client uses its tokens from now on.
    pub async fn adopt(&self, other: Client) {
        if other.personal != self.personal {
            // Never expected (one account kind per process): keep the session this client has.
            tracing::error!("a sign-in of another account kind was not taken over");
            return;
        }
        let mut theirs = other.state.lock().await;
        let mut mine = self.state.lock().await;
        std::mem::swap(&mut *mine, &mut *theirs);
        // A lost session ends here: the new sign-in's state is not lost.
        self.session_lost.send_replace(mine.lost.is_some());
    }

    /// Changes to true when Microsoft rejects this session's refresh token on any refresh (the
    /// periodic one, the one after a 401, the live connection's): the app signs in again and
    /// [`Client::adopt`]s the new sign-in, which sets it back to false. Until then every token
    /// request answers the rejection without the network.
    pub fn session_lost(&self) -> tokio::sync::watch::Receiver<bool> {
        self.session_lost.subscribe()
    }

    async fn connect(http: reqwest::Client, session: Session) -> Result<Client> {
        let client = Self::unrefreshed(http, session);
        client.sign_in_stored().await?;
        Ok(client)
    }

    fn unrefreshed(http: reqwest::Client, session: Session) -> Client {
        let state = State {
            tokens: Tokens::default(),
            refresh_token: session.refresh_token,
            expires_at: SystemTime::UNIX_EPOCH,
            chat_service: String::new(),
            middle_tier: String::new(),
            presence: String::new(),
            mcp_service: None,
            groups_service: None,
            geo: None,
            region: None,
            cache: TokenCache::default(),
            // The Teams free client is a single-page app: its refresh tokens are redeemed with
            // the web app's origin, so the first refresh carries it instead of being refused.
            personal_origin: personal::is_personal_tenant(&session.tenant),
            personal_mt_refused: false,
            personal_avatars_refused: false,
            image_service: String::new(),
            image_cookie: ImageCookie::Unknown,
            lost: None,
        };
        Client {
            http,
            personal: personal::is_personal_tenant(&session.tenant),
            tenant: session.tenant,
            epid: session.epid,
            state: Arc::new(Mutex::new(state)),
            image_cookie_setup: Arc::default(),
            loki_refused: Arc::default(),
            loki_probe: Arc::default(),
            loki_settled: Arc::default(),
            no_manager: Arc::default(),
            property_bag: Arc::default(),
            csa_reads: Arc::default(),
            session_lost: Arc::new(tokio::sync::watch::Sender::new(false)),
            refreshing: Arc::default(),
        }
    }

    /// A client with no credentials, for demo mode and tests. Every network call fails.
    pub fn offline(epid: &str) -> Result<Client> {
        let state = State {
            tokens: Tokens::default(),
            refresh_token: String::new(),
            expires_at: SystemTime::now() + Duration::from_secs(365 * 24 * 3600),
            chat_service: "https://offline.invalid".into(),
            middle_tier: "https://offline.invalid".into(),
            presence: "https://offline.invalid".into(),
            mcp_service: None,
            groups_service: None,
            geo: None,
            region: None,
            cache: TokenCache::default(),
            personal_origin: false,
            personal_mt_refused: false,
            personal_avatars_refused: false,
            image_service: String::new(),
            image_cookie: ImageCookie::Unknown,
            lost: None,
        };
        Ok(Client {
            http: build_http()?,
            tenant: String::new(),
            epid: epid.into(),
            personal: false,
            state: Arc::new(Mutex::new(state)),
            image_cookie_setup: Arc::default(),
            loki_refused: Arc::default(),
            loki_probe: Arc::default(),
            loki_settled: Arc::default(),
            no_manager: Arc::default(),
            property_bag: Arc::default(),
            csa_reads: Arc::default(),
            session_lost: Arc::new(tokio::sync::watch::Sender::new(false)),
            refreshing: Arc::default(),
        })
    }

    /// Refreshes every access token and the skypetoken. The Spaces token is requested first, with
    /// the stored refresh token; then the CSA, Presence and Graph tokens are requested at the same
    /// time, each with the refresh token Spaces returned, and the skypetoken exchange (which needs
    /// only the Spaces token) overlaps them. A lost session sends nothing
    /// ([`Client::session_lost`]).
    pub async fn refresh_all(&self) -> Result<()> {
        self.refresh_all_with(|| Box::pin(self.refresh_network()))
            .await
    }

    /// [`Client::refresh_all`] with its network half given as `refresh`: answers a lost session's
    /// rejection without calling it, and marks the session lost when it fails with a rejection.
    /// Public for the app's tests.
    #[doc(hidden)]
    pub async fn refresh_all_with<F, Fut>(&self, refresh: F) -> Result<()>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.refresh_once(|_| false, refresh).await
    }

    /// Runs `refresh` (the network half of [`Client::refresh_all`]) one caller at a time, unless
    /// `done` says, once this caller holds the refresh lock, that the refresh it waited for is no
    /// longer needed (another caller refreshed meanwhile). A lost session answers its rejection
    /// without calling `refresh`; a rejection marks the session lost.
    async fn refresh_once<D, F, Fut>(&self, done: D, refresh: F) -> Result<()>
    where
        D: FnOnce(&State) -> bool,
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let _one = self.refreshing.lock().await;
        let used = {
            let st = self.state.lock().await;
            if let Some(lost) = &st.lost {
                return Err(copy_rejection(lost));
            }
            if done(&st) {
                return Ok(());
            }
            st.refresh_token.clone()
        };
        let r = refresh().await;
        if let Err(e) = &r
            && let Some(rejection) = session_rejection(e)
        {
            let mut st = self.state.lock().await;
            // A new sign-in adopted meanwhile has another refresh token: it was not refused.
            if st.refresh_token == used && st.lost.is_none() {
                tracing::warn!(reason = %logsafe::text(&e.to_string()), "session rejected, sign-in needed");
                st.lost = Some(rejection);
                self.session_lost.send_replace(true);
            }
        }
        r
    }

    /// The token requests of [`Client::refresh_all`].
    async fn refresh_network(&self) -> Result<()> {
        if self.personal {
            return Box::pin(self.refresh_personal()).await;
        }
        let stored = self.state.lock().await.refresh_token.clone();
        let http = &self.http;
        let Fetched {
            spaces,
            csa,
            presence,
            graph,
            sky,
            rt,
        } = Box::pin(fetch_tokens(
            stored,
            |resource, rt| async move { auth::refresh(http, &self.tenant, &rt, resource).await },
            |spaces_token| async move { auth::skypetoken(http, &spaces_token).await },
        ))
        // Boxed: four requests in flight at once make a large future, and this one is awaited
        // from nearly every request the app sends (`ensure_fresh`); inline it would grow every
        // caller's stack frame (the engine's test threads overflowed their stacks).
        .await
        .inspect_err(|e| {
            tracing::warn!(reason = %logsafe::text(&e.to_string()), "token refresh failed");
        })?;
        // The newest refresh token: CSA's, else the one Spaces returned (else the stored one).
        let rt = csa.refresh_token.clone().unwrap_or(rt);
        let min_s = [
            Some(spaces.expires_in_s),
            Some(csa.expires_in_s),
            presence.as_ref().map(|p| p.expires_in_s),
            graph.as_ref().map(|g| g.expires_in_s),
            Some(sky.expires_in_s),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(3600);
        let now = SystemTime::now();
        let mut st = self.state.lock().await;
        st.refresh_token = rt;
        st.cache.clear();
        st.cache.put(
            &Audience::Spaces,
            spaces.access_token.clone(),
            now,
            spaces.expires_in_s,
        );
        st.cache.put(
            &Audience::Csa,
            csa.access_token.clone(),
            now,
            csa.expires_in_s,
        );
        if let Some(p) = &presence {
            st.cache.put(
                &Audience::Presence,
                p.access_token.clone(),
                now,
                p.expires_in_s,
            );
        }
        if let Some(g) = &graph {
            st.cache.put(
                &Audience::Graph,
                g.access_token.clone(),
                now,
                g.expires_in_s,
            );
        }
        st.tokens = Tokens {
            skype: Some(sky.token),
            spaces: Some(spaces.access_token),
            csa: Some(csa.access_token),
            presence: presence.map(|p| p.access_token),
            graph: graph.map(|g| g.access_token),
        };
        st.expires_at = SystemTime::now() + Duration::from_secs(min_s);
        st.chat_service = sky.chat_service;
        st.middle_tier = sky.middle_tier;
        st.presence = sky.presence;
        st.mcp_service = sky.mcp_service;
        st.groups_service = sky.groups_service;
        st.geo = sky.geo;
        st.region = sky.region;
        tracing::info!(chat_service = %st.chat_service, region = ?st.region, ttl_s = min_s, "tokens refreshed");
        Ok(())
    }

    /// [`Client::refresh_all`] of a personal account: the Teams free token from the stored
    /// refresh token, its skypetoken, then (optional) the middle-tier token. Two or three token
    /// requests, never a work audience.
    async fn refresh_personal(&self) -> Result<()> {
        let (stored, origin, mt_refused) = {
            let st = self.state.lock().await;
            (
                st.refresh_token.clone(),
                st.personal_origin,
                st.personal_mt_refused,
            )
        };
        let (auth_tok, origin) = personal::token_request(
            &self.http,
            &personal::refresh_form(&stored, personal::AUTHZ_SCOPE),
            origin,
        )
        .await
        .inspect_err(|e| {
            tracing::warn!(reason = %logsafe::text(&e.to_string()), "personal token refresh failed");
        })?;
        let mut rt = auth_tok.refresh_token.clone().unwrap_or(stored);
        let sky = personal::skypetoken(&self.http, &auth_tok.access_token).await?;
        let mut mt = None;
        let mut mt_refused_now = mt_refused;
        if !mt_refused {
            match personal::token_request(
                &self.http,
                &personal::refresh_form(&rt, personal::MT_SCOPE),
                origin,
            )
            .await
            {
                Ok((t, _)) => {
                    if let Some(new_rt) = t.refresh_token.clone() {
                        rt = new_rt;
                    }
                    mt = Some(t);
                }
                // A refusal is not asked again this run; a network error is, next time.
                Err(e) => {
                    mt_refused_now = matches!(e, Error::Auth(_) | Error::PolicyBlocked { .. });
                    tracing::info!(reason = %logsafe::text(&e.to_string()), "personal middle-tier token not minted, profiles stay unnamed");
                }
            }
        }
        let min_s = [
            Some(auth_tok.expires_in_s),
            Some(sky.expires_in_s),
            mt.as_ref().map(|t| t.expires_in_s),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(3600);
        let mut st = self.state.lock().await;
        st.refresh_token = rt;
        st.personal_origin = origin;
        st.personal_mt_refused = mt_refused_now;
        st.cache.clear();
        st.tokens = Tokens {
            skype: Some(sky.token),
            spaces: mt.map(|t| t.access_token),
            csa: None,
            presence: None,
            graph: None,
        };
        st.expires_at = SystemTime::now() + Duration::from_secs(min_s);
        st.chat_service = sky.chat_service;
        st.middle_tier = sky.middle_tier;
        st.presence = sky.presence;
        st.mcp_service = None;
        st.geo = None;
        st.region = sky.region;
        let image_service = personal::image_service(sky.image_service.as_deref());
        if st.image_service != image_service {
            let host = |u: &str| {
                Url::parse(u)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default()
            };
            // Hosts only: a path can carry a partition, never a token.
            tracing::info!(
                host = %host(image_service.as_str()),
                named = ?sky.image_service.as_deref().map(host),
                "personal account: picture service"
            );
            st.image_service = image_service;
        }
        // A new skypetoken: the picture cookie is asked for again with it.
        st.image_cookie = ImageCookie::Unknown;
        tracing::info!(chat_service = %st.chat_service, middle_tier = st.tokens.spaces.is_some(), ttl_s = min_s, "personal account tokens refreshed");
        Ok(())
    }

    /// Refreshes tokens if any of them expires soon. Callers that find them due together send
    /// one refresh: the others wait for it and find the tokens fresh.
    pub async fn ensure_fresh(&self) -> Result<()> {
        self.ensure_fresh_with(|| Box::pin(self.refresh_network()))
            .await
    }

    /// [`Client::ensure_fresh`] with its network half given as `refresh`.
    async fn ensure_fresh_with<F, Fut>(&self, refresh: F) -> Result<()>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let due = refresh_due(self.state.lock().await.expires_at, SystemTime::now());
        if !due {
            return Ok(());
        }
        self.refresh_once(|st| !refresh_due(st.expires_at, SystemTime::now()), refresh)
            .await
    }

    /// The refresh after a request sent with `used` was answered 401: none when the tokens
    /// changed since (another caller refreshed while it was on its way), so a burst of 401s
    /// sends one refresh.
    async fn refresh_after_401(&self, used: &Tokens) -> Result<()> {
        self.refresh_after_401_with(used, || Box::pin(self.refresh_network()))
            .await
    }

    /// [`Client::refresh_after_401`] with its network half given as `refresh`.
    async fn refresh_after_401_with<F, Fut>(&self, used: &Tokens, refresh: F) -> Result<()>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.refresh_once(
            |st| st.tokens.skype != used.skype || st.tokens.spaces != used.spaces,
            refresh,
        )
        .await
    }

    /// An access token for `aud`, minted with the refresh token on first use and again shortly
    /// before it expires (wall clock). The rotated refresh token replaces the stored one.
    pub async fn token_for(&self, aud: &Audience) -> Result<String> {
        if self.personal {
            return Err(Error::NotForPersonal);
        }
        let rt = {
            let st = self.state.lock().await;
            if let Some(t) = st.cache.get(aud, SystemTime::now()) {
                return Ok(t);
            }
            if let Some(lost) = &st.lost {
                return Err(copy_rejection(lost));
            }
            st.refresh_token.clone()
        };
        let tok = auth::refresh(&self.http, &self.tenant, &rt, &aud.resource()).await?;
        let mut st = self.state.lock().await;
        if let Some(new_rt) = tok.refresh_token {
            st.refresh_token = new_rt;
        }
        st.cache.put(
            aud,
            tok.access_token.clone(),
            SystemTime::now(),
            tok.expires_in_s,
        );
        tracing::debug!(audience = %aud.resource(), ttl_s = tok.expires_in_s, "token minted");
        Ok(tok.access_token)
    }

    /// A token for a Teams app's own resource (app single sign-on), minted from the session's
    /// refresh token with the Teams client id, as Teams does: the app's Entra registration
    /// pre-authorizes the Teams client ids for its `api://<domain>/<app id>`. Cached per
    /// resource like the other audiences. `claims` (a conditional access challenge, JSON) is
    /// passed to the token request and skips the cache. Checking that the asking app owns
    /// `resource` is the caller's job (`webhost::shim::check_token_request`).
    pub async fn app_token(&self, resource: &str, claims: Option<&str>) -> Result<AppToken> {
        if self.personal {
            return Err(Error::NotForPersonal);
        }
        let aud = Audience::app(resource)
            .ok_or_else(|| Error::Protocol(format!("not an app resource: {resource:?}")))?;
        let rt = {
            let st = self.state.lock().await;
            if claims.is_none()
                && let Some((access_token, expires_at)) = st.cache.entry(&aud, SystemTime::now())
            {
                return Ok(AppToken {
                    access_token,
                    expires_at,
                });
            }
            if let Some(lost) = &st.lost {
                return Err(copy_rejection(lost));
            }
            st.refresh_token.clone()
        };
        let tok = mint_with_claims(&self.http, &self.tenant, &rt, resource, claims).await?;
        let now = SystemTime::now();
        let mut st = self.state.lock().await;
        if let Some(new_rt) = tok.refresh_token {
            st.refresh_token = new_rt;
        }
        st.cache
            .put(&aud, tok.access_token.clone(), now, tok.expires_in_s);
        tracing::debug!(audience = %resource, ttl_s = tok.expires_in_s, "app token minted");
        Ok(AppToken {
            access_token: tok.access_token,
            expires_at: now + Duration::from_secs(tok.expires_in_s),
        })
    }

    /// Sends a request with a bearer token for `aud`. The token is only attached when `url` is
    /// an https URL on the audience's own host, so it can never leak elsewhere. Retries once
    /// with a fresh token after a 401.
    pub async fn request_as(
        &self,
        aud: &Audience,
        method: Method,
        url: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<(u16, String)> {
        let body = body.map_or(RawBody::None, RawBody::Json);
        let r = self.request_raw_as(aud, method, url, body, extra).await?;
        Ok((r.status, String::from_utf8_lossy(&r.body).into_owned()))
    }

    /// [`Client::request_as`] with a raw body and a raw response (status, headers, bytes), for
    /// file content and for calls whose answer is a header (`Location` of an async monitor).
    pub async fn request_raw_as(
        &self,
        aud: &Audience,
        method: Method,
        url: &str,
        body: RawBody<'_>,
        extra: &[(&str, &str)],
    ) -> Result<RawResponse> {
        let parsed = match Url::parse(url) {
            Ok(parsed) => parsed,
            Err(e) => return Err(self.bad_url(&e, Some(url)).await),
        };
        if self.personal {
            return Err(Error::NotForPersonal);
        }
        if !audience_owns(aud, &parsed) {
            return Err(Error::Protocol(format!(
                "{url} is not a host of {}",
                aud.resource()
            )));
        }
        for attempt in 0..2 {
            let token = self.token_for(aud).await?;
            let mut req = self
                .http
                .request(method.clone(), parsed.clone())
                .header("User-Agent", crate::client_info::USER_AGENT)
                .header("Authorization", format!("Bearer {token}"));
            for (k, v) in extra {
                req = req.header(*k, *v);
            }
            req = match &body {
                RawBody::Json(b) => req.json(*b),
                RawBody::Bytes(content_type, data) => {
                    req.header("Content-Type", *content_type).body(data.clone())
                }
                RawBody::None if method == Method::POST || method == Method::PUT => {
                    req.header("Content-Length", "0")
                }
                RawBody::None => req,
            };
            let mut rq = Req::begin(&method, &parsed, attempt + 1);
            let resp = rq.send(req).await?;
            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 {
                rq.done(None);
                tracing::warn!(audience = %aud.resource(), "401, minting a new token");
                self.state.lock().await.cache.invalidate(aud);
                continue;
            }
            let headers = resp.headers().clone();
            return Ok(RawResponse {
                status,
                headers,
                body: rq.bytes(resp).await?,
            });
        }
        unreachable!("loop returns on second attempt")
    }

    /// [`Client::request_as`] that parses a JSON response; non-2xx statuses become errors. A
    /// parsed 2xx answer is handed to [`crate::drift::observe`].
    pub async fn json_as(
        &self,
        endpoint: Endpoint,
        aud: &Audience,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        let body = body.map_or(RawBody::None, RawBody::Json);
        let r = self.request_raw_as(aud, method, url, body, &[]).await?;
        let text = String::from_utf8_lossy(&r.body).into_owned();
        if !(200..300).contains(&r.status) {
            let wait = retry_after_header(&r.headers);
            return Err(Error::status_retry(endpoint.label(), r.status, &text, wait));
        }
        if text.trim().is_empty() {
            Ok(Value::Null)
        } else {
            let value: Value = serde_json::from_str(&text)?;
            crate::drift::observe(endpoint, &value);
            Ok(value)
        }
    }

    /// Current session data to persist (the refresh token rotates).
    pub async fn session(&self) -> Session {
        Session {
            tenant: self.tenant.clone(),
            refresh_token: self.state.lock().await.refresh_token.clone(),
            epid: self.epid.clone(),
        }
    }

    /// Endpoint id of this client.
    pub fn epid(&self) -> &str {
        &self.epid
    }

    /// The error for a request URL that does not parse. A URL with no host at all is what a
    /// service host that the first token refresh has not set yet leaves behind
    /// (`chat_service()`, `middle_tier()` and `presence_service()` are empty until then, and every
    /// URL is formatted from one of them): that is [`Error::NotReady`], and nothing was sent.
    /// After the refresh the same URL is a bug of the caller, so it stays a protocol error. `url`
    /// is left out of the text where it may carry a secret (`None`).
    async fn bad_url(&self, e: &url::ParseError, url: Option<&str>) -> Error {
        if matches!(e, url::ParseError::RelativeUrlWithoutBase)
            && self.state.lock().await.chat_service.is_empty()
        {
            return Error::NotReady;
        }
        match url {
            Some(url) => Error::Protocol(format!("bad url {url}: {e}")),
            None => Error::Protocol(format!("bad url: {e}")),
        }
    }

    /// Chat service base URL for this user's region.
    pub async fn chat_service(&self) -> String {
        self.state.lock().await.chat_service.clone()
    }

    /// Middle-tier base URL for this user's region.
    pub async fn middle_tier(&self) -> String {
        self.state.lock().await.middle_tier.clone()
    }

    /// The meeting content service (`regionGtms.mcpService`), or one guessed from the geography
    /// of the other hosts when the skypetoken answer did not name it (see
    /// [`crate::recaps::mcps_base`]).
    pub async fn mcp_service(&self) -> String {
        mcps_of(&*self.state.lock().await)
    }

    /// The groups service (`regionGtms.groupsServiceV2`) that holds a group chat's picture, when
    /// the skypetoken answer names it.
    pub async fn groups_service(&self) -> Option<String> {
        self.state.lock().await.groups_service.clone()
    }

    /// Presence service base URL (with `/v1`) for this user's region.
    pub async fn presence_service(&self) -> String {
        self.state.lock().await.presence.clone()
    }

    /// A snapshot of the current tokens (for the trouter connection).
    pub async fn tokens(&self) -> Tokens {
        self.state.lock().await.tokens.clone()
    }

    /// The underlying HTTP client.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Sends a request with credentials for its backend. Retries once after a 401 by refreshing.
    pub async fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<(u16, String)> {
        let (status, text, _) = self.request_location(method, url, body, extra).await?;
        Ok((status, text))
    }

    /// [`Client::request`] that also returns the `Location` response header, which is where the
    /// chat service reports the id of a thread it just created.
    pub async fn request_location(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<(u16, String, Option<String>)> {
        let a = self.request_answer(method, url, body, extra, None).await?;
        Ok((a.status, a.text, a.location))
    }

    /// [`Client::request_location`] that also keeps the `Retry-After` header.
    async fn request_answer(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
        expected: Option<Expected>,
    ) -> Result<Answer> {
        // Before the refresh: a URL built on a service host that is not known yet has none, and
        // refreshing here would only start a second refresh beside the one that is running.
        let parsed = match Url::parse(url) {
            Ok(parsed) => parsed,
            Err(e) => return Err(self.bad_url(&e, Some(url)).await),
        };
        if self.refuses(&parsed) || self.no_middle_tier_token(&parsed).await {
            return Err(Error::NotForPersonal);
        }
        self.ensure_fresh().await?;
        let mut refreshed = false;
        let mut resent = false;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let tokens = self.tokens().await;
            let mut req = self.http.request(method.clone(), parsed.clone());
            for (k, v) in self.headers_for(&parsed, &tokens) {
                req = req.header(k, v);
            }
            for (k, v) in extra {
                req = req.header(*k, *v);
            }
            req = match body {
                Some(b) => req.json(b),
                None if method == Method::POST || method == Method::PUT => {
                    req.header("Content-Length", "0")
                }
                None => req,
            };
            let mut rq = Req::begin(&method, &parsed, attempt);
            if let Some(expected) = expected {
                rq.expect(expected);
            }
            let resp = match rq.send(req).await {
                Ok(resp) => resp,
                // A pooled connection the server or a suspend dropped fails at once with "error
                // sending request". A read is safe to send again on a fresh connection; a write
                // is not (it may have arrived), so it reports the error.
                Err(e) if !resent && resend_safe(&method, &e) => {
                    tracing::warn!(req = %rq.label(), "request failed, sending it once more");
                    resent = true;
                    tokio::time::sleep(RESEND_DELAY).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let status = resp.status().as_u16();
            // A personal account refreshes for its chat service only: a refresh is two or three
            // token requests, and the other Teams free hosts are not known to take its tokens.
            let refreshes = !self.personal || backend_of_personal(&parsed) == Backend::ChatService;
            if status == 401 && !refreshed && refreshes {
                rq.done(None);
                tracing::warn!(req = %rq.label(), "401, refreshing tokens");
                refreshed = true;
                self.refresh_after_401(&tokens).await?;
                continue;
            }
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let retry_after = retry_after_header(resp.headers());
            let text = rq.text(resp).await?;
            return Ok(Answer {
                status,
                text,
                location,
                retry_after,
            });
        }
    }

    /// Sends a request and parses a JSON response; non-2xx statuses become errors. A parsed 2xx
    /// answer is handed to [`crate::drift::observe`].
    pub async fn json(
        &self,
        endpoint: Endpoint,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        self.json_expecting(endpoint, method, url, body, None).await
    }

    /// [`Client::json`] for a caller that expects some failing answers (the Teams free feed that
    /// does not exist yet answers 404): `expected` names them, and the request log writes them at
    /// `debug` instead of `warn` ([`Req::expect`]). The answer is still an error for the caller.
    pub async fn json_expecting(
        &self,
        endpoint: Endpoint,
        method: Method,
        url: &str,
        body: Option<&Value>,
        expected: Option<Expected>,
    ) -> Result<Value> {
        let a = self
            .request_answer(method, url, body, &[], expected)
            .await?;
        if !(200..300).contains(&a.status) {
            return Err(Error::status_retry(
                endpoint.label(),
                a.status,
                &a.text,
                a.retry_after,
            ));
        }
        // A property written: the bag read before it is out of date.
        if endpoint == Endpoint::UserSetProperty {
            self.property_bag.lock().await.read = None;
        }
        let text = a.text;
        if text.trim().is_empty() {
            Ok(Value::Null)
        } else {
            let value: Value = serde_json::from_str(&text)?;
            crate::drift::observe(endpoint, &value);
            Ok(value)
        }
    }

    /// Downloads bytes (images, avatars) with credentials for the URL's backend plus `extra` headers.
    pub async fn bytes(
        &self,
        url: &str,
        extra: &[(&str, String)],
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        self.bytes_ending_at(url, extra, max_bytes, |_| true).await
    }

    /// A Teams free picture fetched the way the web app's `<img>` loads it: with the picture
    /// cookie alone, no bearer token or skypetoken (the live service answered 401 to the picture
    /// with those headers, cookie included).
    pub(crate) async fn bytes_with_cookie_only(
        &self,
        url: &str,
        cookie: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        let parsed = match Url::parse(url) {
            Ok(parsed) => parsed,
            Err(e) => return Err(self.bad_url(&e, None).await),
        };
        if self.refuses(&parsed) {
            return Err(Error::NotForPersonal);
        }
        let req = self
            .http
            .get(parsed.clone())
            .header("User-Agent", crate::client_info::USER_AGENT)
            .header(
                "Accept",
                "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
            )
            .header("Referer", "https://teams.live.com/")
            .header("Cookie", cookie);
        let mut rq = Req::begin(&Method::GET, &parsed, 1);
        let resp = rq.send(req).await?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Error::status("download", status, ""));
        }
        let too_large = || Error::Protocol(format!("{DOWNLOAD_TOO_LARGE} {max_bytes} bytes"));
        if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(too_large());
        }
        let data = rq.bytes(resp).await?;
        if data.len() > max_bytes {
            return Err(too_large());
        }
        Ok(data)
    }

    /// [`Client::bytes`] for a caller that takes an answer only from an address `ends_at`
    /// accepts: an answer that redirects brought from anywhere else is an error, and its body is
    /// never read. An answer whose stated length is over `max_bytes` is refused before its body
    /// is read.
    pub(crate) async fn bytes_ending_at(
        &self,
        url: &str,
        extra: &[(&str, String)],
        max_bytes: usize,
        ends_at: fn(&str) -> bool,
    ) -> Result<Vec<u8>> {
        match self
            .download_ending_at(url, extra, max_bytes, ends_at)
            .await?
        {
            Download::Body { data, .. } => Ok(data),
            Download::NotModified => Err(Error::status("download", 304, "")),
        }
    }

    /// [`Client::bytes_ending_at`] that also reads the answer's validators and takes a 304 as an
    /// answer, for a caller that sends `If-None-Match` or `If-Modified-Since` in `extra`.
    pub(crate) async fn download_ending_at(
        &self,
        url: &str,
        extra: &[(&str, String)],
        max_bytes: usize,
        ends_at: fn(&str) -> bool,
    ) -> Result<Download> {
        let parsed = match Url::parse(url) {
            Ok(parsed) => parsed,
            Err(e) => return Err(self.bad_url(&e, None).await),
        };
        if self.refuses(&parsed) || self.no_middle_tier_token(&parsed).await {
            return Err(Error::NotForPersonal);
        }
        self.ensure_fresh().await?;
        let tokens = self.tokens().await;
        let mut req = self.http.get(parsed.clone());
        for (k, v) in self.headers_for(&parsed, &tokens) {
            req = req.header(k, v);
        }
        for (k, v) in extra {
            req = req.header(*k, v);
        }
        let mut rq = Req::begin(&Method::GET, &parsed, 1);
        let resp = rq.send(req).await?;
        if !ends_at(resp.url().as_str()) {
            return Err(Error::Protocol(
                "a download was redirected off its allowed hosts".into(),
            ));
        }
        let status = resp.status().as_u16();
        if status == 304 {
            return Ok(Download::NotModified);
        }
        if !(200..300).contains(&status) {
            return Err(Error::status("download", status, ""));
        }
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let (etag, last_modified) = (header("etag"), header("last-modified"));
        let too_large = || Error::Protocol(format!("{DOWNLOAD_TOO_LARGE} {max_bytes} bytes"));
        if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(too_large());
        }
        let data = rq.bytes(resp).await?;
        if data.len() > max_bytes {
            return Err(too_large());
        }
        Ok(Download::Body {
            data,
            etag,
            last_modified,
        })
    }
}

/// What [`Client::download_ending_at`] got.
pub(crate) enum Download {
    /// 304: the copy the caller's validators describe is still the current one.
    NotModified,
    Body {
        data: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// The start of the [`Error::Protocol`] text `Client::bytes` gives for a download over its cap.
/// A larger answer stays larger: callers use this to tell it from a failure worth a retry.
pub const DOWNLOAD_TOO_LARGE: &str = "download larger than";

/// What one token refresh got from the network.
struct Fetched {
    spaces: auth::TokenResponse,
    csa: auth::TokenResponse,
    /// Optional: some tenants do not grant it (the skypetoken stands in).
    presence: Option<auth::TokenResponse>,
    /// Optional: only file upload needs it.
    graph: Option<auth::TokenResponse>,
    sky: SkypeToken,
    /// The refresh token the CSA, Presence and Graph requests used: Spaces', else the stored one.
    rt: String,
}

/// A copy of `e` when it says Microsoft rejected the session (expired or revoked refresh token,
/// changed password, a sign-in policy): only a new sign-in gets past it. The token service's own
/// "try again later" answers (`temporarily_unavailable`, `server_error`) are not rejections, nor is
/// anything that is not the token service's answer.
pub fn session_rejection(e: &Error) -> Option<Error> {
    match e {
        Error::Auth(msg)
            if !msg.starts_with("temporarily_unavailable") && !msg.starts_with("server_error") =>
        {
            Some(Error::Auth(msg.clone()))
        }
        Error::PolicyBlocked { .. } => Some(copy_rejection(e)),
        _ => None,
    }
}

/// A copy of a rejection kept in `State::lost` (an `Auth` or a `PolicyBlocked` error).
fn copy_rejection(e: &Error) -> Error {
    match e {
        Error::PolicyBlocked {
            code,
            name,
            summary,
            detail,
        } => Error::PolicyBlocked {
            code: *code,
            name,
            summary,
            detail: detail.clone(),
        },
        Error::Auth(msg) => Error::Auth(msg.clone()),
        other => Error::Auth(other.to_string()),
    }
}

/// Requests the Spaces token with the `stored` refresh token (`refresh` sends one request for a
/// resource and a refresh token). Then the CSA, Presence and Graph tokens are requested
/// concurrently, each with the refresh token Spaces returned (the stored one if it returned none),
/// and the skypetoken (`authz`, given the Spaces access token) is requested alongside them.
/// Errors are reported in the order the requests used to run one after the other: Spaces, CSA,
/// then the skypetoken; Presence and Graph failures are dropped.
async fn fetch_tokens<R, RF, A, AF>(stored: String, refresh: R, authz: A) -> Result<Fetched>
where
    R: Fn(&'static str, String) -> RF,
    RF: std::future::Future<Output = Result<auth::TokenResponse>>,
    A: FnOnce(String) -> AF,
    AF: std::future::Future<Output = Result<SkypeToken>>,
{
    let spaces = refresh(RESOURCE_SPACES, stored.clone()).await?;
    let rt = spaces.refresh_token.clone().unwrap_or(stored);
    let (csa, presence, graph, sky) = tokio::join!(
        refresh(RESOURCE_CSA, rt.clone()),
        refresh(RESOURCE_PRESENCE, rt.clone()),
        refresh(RESOURCE_GRAPH, rt.clone()),
        authz(spaces.access_token.clone()),
    );
    let csa = csa?;
    let sky = sky?;
    Ok(Fetched {
        spaces,
        csa,
        presence: presence.ok(),
        graph: graph.ok(),
        sky,
        rt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(tenant: &str) -> Session {
        Session {
            tenant: tenant.into(),
            refresh_token: "RT".into(),
            epid: "e".into(),
        }
    }

    #[test]
    fn the_kind_of_a_client_comes_from_its_session() {
        assert!(Client::restore(session("consumers")).unwrap().is_personal());
        assert!(
            !Client::restore(session("organizations"))
                .unwrap()
                .is_personal()
        );
        assert!(
            !Client::restore(session("72f988bf-86f1-41af-91ab-2d7cd011db47"))
                .unwrap()
                .is_personal()
        );
        assert!(!Client::offline("e").unwrap().is_personal());
    }

    #[test]
    fn a_personal_client_refuses_the_work_services_and_sends_its_own() {
        let u = |s: &str| Url::parse(s).unwrap();
        for work in [
            "https://teams.microsoft.com/api/csa/api/v1/teams/users/me",
            "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/conversations",
            "https://teams.microsoft.com/api/mt/emea/beta/users/fetchShortProfile",
            "https://graph.microsoft.com/v1.0/me/drive",
            "https://presence.teams.microsoft.com/v1/presence/getpresence/",
        ] {
            assert!(refused_for_personal(&u(work)), "{work}");
        }
        for ok in [
            "https://msgapi.teams.live.com/v1/users/ME/conversations",
            "https://teams.live.com/api/mt/beta/users/fetchShortProfile",
            "https://us-api.asm.skype.com/v1/objects/0-x/views/imgo",
            // A link in a message goes out without credentials, as for a work account.
            "https://example.com/picture.png",
        ] {
            assert!(!refused_for_personal(&u(ok)), "{ok}");
        }
    }

    #[tokio::test]
    async fn a_personal_client_sends_no_call_its_service_refuses_for_every_account() {
        let c = Client::restore(session("consumers")).unwrap();
        for (method, url) in [
            (
                Method::GET,
                "https://msgapi.teams.live.com/v1/users/ME/drafts?view=msnp24Equivalent&pageSize=200",
            ),
            (
                Method::POST,
                "https://msgapi.teams.live.com/v1/users/ME/drafts",
            ),
            (
                Method::GET,
                "https://teams.live.com/api/mt/beta/userSettings/breakthroughlist",
            ),
            (
                Method::POST,
                "https://teams.live.com/api/mt/beta/userSettings/breakthroughlist/manage",
            ),
        ] {
            let e = c.request(method, url, None, &[]).await.unwrap_err();
            assert!(matches!(e, Error::NotForPersonal), "{url}: {e}");
        }
        // The same paths are the work account's to use, and the other Teams free calls stay.
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(!unsupported_for_personal(&u(
            "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/drafts"
        )));
        assert!(!unsupported_for_personal(&u(
            "https://msgapi.teams.live.com/v1/users/ME/conversations"
        )));
        assert!(!unsupported_for_personal(&u(
            "https://teams.live.com/api/mt/beta/userSettings/blocklist"
        )));
    }

    #[tokio::test]
    async fn a_personal_client_sends_nothing_to_a_work_service() {
        let c = Client::restore(session("consumers")).unwrap();
        let e = c
            .request(
                Method::GET,
                "https://teams.microsoft.com/api/csa/api/v1/teams/users/me",
                None,
                &[],
            )
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NotForPersonal), "{e}");
        let e = c.token_for(&Audience::Graph).await.unwrap_err();
        assert!(matches!(e, Error::NotForPersonal), "{e}");
        let e = c
            .bytes(
                "https://teams.microsoft.com/api/mt/emea/beta/users/x/profilepicturev2",
                &[],
                10,
            )
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NotForPersonal), "{e}");
    }

    /// A personal client with fresh tokens on the Teams free middle tier, as after a sign-in.
    async fn signed_in_personal(mt_token: bool) -> Client {
        let c = Client::restore(session("consumers")).unwrap();
        {
            let mut st = c.state.lock().await;
            st.tokens.skype = Some("SK".into());
            st.tokens.spaces = mt_token.then_some("MT".to_string());
            st.middle_tier = personal::MIDDLE_TIER.into();
            st.expires_at = SystemTime::now() + Duration::from_secs(3600);
        }
        c
    }

    #[tokio::test]
    async fn a_personal_picture_without_a_middle_tier_token_is_not_sent() {
        let c = signed_in_personal(false).await;
        let e = c
            .bytes(
                "https://teams.live.com/api/mt/beta/users/8:live:x/profilepicturev2",
                &[],
                10,
            )
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NotForPersonal), "{e}");
    }

    #[tokio::test]
    async fn the_picture_cookie_is_kept_until_it_is_refused() {
        let c = signed_in_personal(true).await;
        c.state.lock().await.image_cookie = ImageCookie::Have("a=1".into());
        assert_eq!(c.image_cookie(None).await.as_deref(), Some("a=1"));
        // Another cookie than the one held was refused: the held one stays.
        assert_eq!(c.image_cookie(Some("old=0")).await.as_deref(), Some("a=1"));
        // A service that gave none is not asked again until the next skypetoken.
        c.state.lock().await.image_cookie = ImageCookie::Failed;
        assert_eq!(c.image_cookie(None).await, None);
    }

    #[tokio::test]
    async fn a_work_client_never_asks_for_the_picture_cookie() {
        let c = Client::restore(session("organizations")).unwrap();
        assert_eq!(c.ask_image_cookie().await, None);
    }

    #[tokio::test]
    async fn a_personal_client_stops_asking_for_pictures_once_refused() {
        let c = signed_in_personal(true).await;
        assert!(c.refuse_avatars().await, "the first refusal is news");
        assert!(!c.refuse_avatars().await, "a second one is not");
        let e = c
            .avatar("8:live:me", "8:live:other", "Other")
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NotForPersonal), "{e}");
    }

    #[test]
    fn retry_after_is_read_as_seconds_only() {
        assert_eq!(retry_after_secs("7"), Some(Duration::from_secs(7)));
        assert_eq!(retry_after_secs(" 120 "), Some(Duration::from_secs(120)));
        assert_eq!(retry_after_secs("0"), Some(Duration::ZERO));
        // The date form, junk and an empty value give none: the caller's own delays apply.
        assert_eq!(retry_after_secs("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(retry_after_secs("soon"), None);
        assert_eq!(retry_after_secs("-3"), None);
        assert_eq!(retry_after_secs(""), None);

        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(retry_after_header(&headers), None, "no header");
        headers.insert(reqwest::header::RETRY_AFTER, "30".parse().unwrap());
        assert_eq!(retry_after_header(&headers), Some(Duration::from_secs(30)));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "Wed, 21 Oct 2026 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after_header(&headers), None);
    }

    #[tokio::test]
    async fn only_a_read_whose_connection_failed_is_sent_again() {
        // Nothing listens on port 1: the connection fails before any answer.
        install_crypto_provider();
        let err = reqwest::Client::new()
            .get("http://127.0.0.1:1/")
            .send()
            .await
            .unwrap_err();
        assert!(resend_safe(&Method::GET, &err));
        assert!(resend_safe(&Method::HEAD, &err));
        assert!(!resend_safe(&Method::POST, &err));
        assert!(!resend_safe(&Method::PUT, &err));
        assert!(!resend_safe(&Method::DELETE, &err));
    }

    #[test]
    fn the_spaces_token_goes_to_the_meeting_options_and_breakout_services_only() {
        let u = |s: &str| Url::parse(s).unwrap();
        for host in ["teams.microsoft.com", "teams.cloud.microsoft"] {
            assert!(audience_owns(
                &Audience::Spaces,
                &u(&format!(
                    "https://{host}/api/mt/emea//beta/meetings/v1/options/t/o/th/0?monarch=true"
                ))
            ));
        }
        assert!(audience_owns(
            &Audience::Spaces,
            &u("https://teams.microsoft.com/api/mt/emea/beta/breakoutRoom/open/t/o/th/0")
        ));
        // Other Teams web paths are not Spaces' (they use the skypetoken or another audience).
        assert!(!audience_owns(
            &Audience::Spaces,
            &u("https://teams.microsoft.com/api/mt/emea/beta/users/fetchShortProfile")
        ));
        assert!(!audience_owns(
            &Audience::Spaces,
            &u("https://teams.microsoft.com.evil.com/api/mt/emea/beta/meetings/v1/options/t")
        ));
        assert!(!audience_owns(
            &Audience::Spaces,
            &u("http://teams.microsoft.com/api/mt/emea/beta/meetings/v1/options/t")
        ));
    }

    #[test]
    fn the_power_platform_tokens_go_to_the_environment_hosts_only() {
        let u = |s: &str| Url::parse(s).unwrap();
        let host =
            "https://default0123.45.environment.api.powerplatform.com/connectivity/connections";
        for aud in Audience::power_platform() {
            assert!(audience_owns(&aud, &u(host)));
            assert!(!audience_owns(&aud, &u(&host.replace("https", "http"))));
            assert!(!audience_owns(
                &aud,
                &u("https://environment.api.powerplatform.com.evil.com/x")
            ));
            assert!(!audience_owns(&aud, &u("https://api.flow.microsoft.com/x")));
        }
        // Any other app resource still owns nothing.
        let other = Audience::app("https://other.example.com/app").unwrap();
        assert!(!audience_owns(&other, &u(host)));
    }

    #[test]
    fn bearer_only_goes_to_the_audience_host() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(audience_owns(
            &Audience::Graph,
            &u("https://graph.microsoft.com/v1.0/me")
        ));
        assert!(audience_owns(
            &Audience::Sydney,
            &u("https://substrate.office.com/m365Copilot/x")
        ));
        assert!(!audience_owns(
            &Audience::Graph,
            &u("http://graph.microsoft.com/v1.0/me")
        ));
        assert!(!audience_owns(
            &Audience::Graph,
            &u("https://graph.microsoft.com.evil.com/")
        ));
        assert!(!audience_owns(
            &Audience::Outlook,
            &u("https://graph.microsoft.com/")
        ));
        // Flow and OneNote mint for one host and are served from another.
        assert!(audience_owns(
            &Audience::Flow,
            &u("https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments")
        ));
        assert!(audience_owns(
            &Audience::OneNote,
            &u("https://www.onenote.com/api/v1.0/me/notes/notebooks")
        ));
        assert!(!audience_owns(
            &Audience::Graph,
            &u("https://api.flow.microsoft.com/")
        ));
        assert!(!audience_owns(
            &Audience::Flow,
            &u("https://www.onenote.com/")
        ));
        // Loki is regional, and only its own domain counts.
        assert!(audience_owns(
            &Audience::Loki,
            &u("https://nam.loki.delve.office.com/api/v2/person")
        ));
        assert!(!audience_owns(
            &Audience::Loki,
            &u("https://nam.loki.delve.office.com.evil.com/")
        ));
        assert!(!audience_owns(
            &Audience::Loki,
            &u("https://evilloki.delve.office.com/")
        ));
        assert!(!audience_owns(
            &Audience::Graph,
            &u("https://nam.graph.microsoft.com/")
        ));
        // The provisioning token only goes to the /fabric/ path of the Teams host.
        assert!(audience_owns(
            &Audience::Templates,
            &u("https://teams.microsoft.com/fabric/emea/templates/api/teams/g/channels")
        ));
        assert!(!audience_owns(
            &Audience::Templates,
            &u("https://teams.microsoft.com/api/mt/emea/beta/teams")
        ));
        assert!(!audience_owns(
            &Audience::Templates,
            &u("https://teams.microsoft.com.evil.com/fabric/x")
        ));
        assert!(!audience_owns(
            &Audience::Templates,
            &u("http://teams.microsoft.com/fabric/x")
        ));
        assert!(!audience_owns(
            &Audience::Teams,
            &u("https://templates.teams.microsoft.com/fabric/x")
        ));
        // The Engage token goes to the Engage GraphQL host, never to the REST API host.
        assert!(audience_owns(
            &Audience::Engage,
            &u("https://engage.cloud.microsoft/graphql")
        ));
        assert!(!audience_owns(
            &Audience::Engage,
            &u("https://engage.cloud.microsoft.evil.com/graphql")
        ));
        assert!(!audience_owns(
            &Audience::Engage,
            &u("https://api.yammer.com/api/v1/messages.json")
        ));
        assert!(!audience_owns(
            &Audience::Yammer,
            &u("https://engage.cloud.microsoft/graphql")
        ));
        // The meeting content token goes to MCPS on the Teams web hosts, nowhere else.
        assert!(audience_owns(
            &Audience::MeetingContent,
            &u("https://teams.microsoft.com/api/mcps/eu/user/meetings/contents?top=1")
        ));
        assert!(audience_owns(
            &Audience::MeetingContent,
            &u("https://teams.cloud.microsoft/api/mcps/eu/x")
        ));
        assert!(!audience_owns(
            &Audience::MeetingContent,
            &u("https://teams.microsoft.com/api/mt/emea/beta/me")
        ));
        assert!(!audience_owns(
            &Audience::MeetingContent,
            &u("https://teams.microsoft.com.evil.com/api/mcps/eu/x")
        ));
        assert!(!audience_owns(
            &Audience::MeetingContent,
            &u("http://teams.microsoft.com/api/mcps/eu/x")
        ));
        // The presence token also goes to the regional unified presence service under `/ups/`.
        assert!(audience_owns(
            &Audience::Presence,
            &u("https://teams.cloud.microsoft/ups/noam/v1/presence/getpresence/")
        ));
        assert!(audience_owns(
            &Audience::Presence,
            &u("https://presence.teams.microsoft.com/v1/me/forceavailability/")
        ));
        assert!(audience_owns(
            &Audience::Presence,
            &u("https://teams.microsoft.com/ups/noam/v1/me/workLocation/")
        ));
        assert!(!audience_owns(
            &Audience::Presence,
            &u("https://teams.microsoft.com/api/mt/emea/beta/me")
        ));
        assert!(!audience_owns(
            &Audience::Presence,
            &u("https://teams.cloud.microsoft/api/csa/x")
        ));
        assert!(!audience_owns(
            &Audience::Presence,
            &u("https://teams.cloud.microsoft.evil.com/ups/noam/v1/x")
        ));
        assert!(!audience_owns(
            &Audience::Presence,
            &u("http://teams.cloud.microsoft/ups/noam/v1/x")
        ));
        assert!(!audience_owns(
            &Audience::Teams,
            &u("https://teams.cloud.microsoft/ups/noam/v1/x")
        ));
        let sp = Audience::sharepoint("contoso-my.sharepoint.com").unwrap();
        assert!(audience_owns(
            &sp,
            &u("https://contoso-my.sharepoint.com/_api/web")
        ));
        assert!(!audience_owns(
            &sp,
            &u("https://contoso.sharepoint.com/_api/web")
        ));
    }

    #[test]
    fn app_audiences_own_no_host() {
        let u = |s: &str| Url::parse(s).unwrap();
        let app = Audience::app("api://app.contoso.com/0d5e1a2b").unwrap();
        assert!(!audience_owns(&app, &u("https://app.contoso.com/api")));
        let graph = Audience::app("https://graph.microsoft.com").unwrap();
        assert!(!audience_owns(
            &graph,
            &u("https://graph.microsoft.com/v1.0/me")
        ));
    }

    #[tokio::test]
    async fn app_token_serves_a_cached_token_and_refuses_bad_resources() {
        let client = Client::offline("epid").unwrap();
        let r = "api://app.contoso.com/0d5e1a2b";
        let exp = {
            let mut st = client.state.lock().await;
            let now = SystemTime::now();
            st.cache
                .put(&Audience::app(r).unwrap(), "CACHED".into(), now, 3600);
            now + Duration::from_secs(3600)
        };
        let t = client.app_token(r, None).await.unwrap();
        assert_eq!(t.access_token, "CACHED");
        assert_eq!(t.expires_at, exp);
        assert!(matches!(
            client.app_token("api://x.com/a openid", None).await,
            Err(Error::Protocol(_))
        ));
    }

    fn stored(rt: &str) -> Session {
        Session {
            tenant: "organizations".into(),
            refresh_token: rt.into(),
            epid: "epid".into(),
        }
    }

    #[tokio::test]
    async fn a_restored_client_has_the_stored_session_and_due_tokens() {
        // No runtime network: this returns at once, offline or not.
        let c = Client::restore(stored("RT")).unwrap();
        assert_eq!(c.session().await.refresh_token, "RT");
        assert!(refresh_due(
            c.state.lock().await.expires_at,
            SystemTime::now()
        ));
    }

    #[tokio::test]
    async fn adopting_a_new_sign_in_reaches_every_clone() {
        let c = Client::restore(stored("OLD")).unwrap();
        let clone = c.clone();
        c.adopt(Client::restore(stored("NEW")).unwrap()).await;
        assert_eq!(clone.session().await.refresh_token, "NEW");
    }

    const EXPIRED: &str = "invalid_grant: AADSTS700082: The refresh token has expired";

    #[tokio::test]
    async fn a_rejected_refresh_loses_the_session_and_later_token_requests_send_nothing() {
        let c = Client::restore(session("organizations")).unwrap();
        let mut lost = c.session_lost();
        assert!(!*lost.borrow_and_update());
        let sent = std::sync::atomic::AtomicUsize::new(0);
        let counter = &sent;
        let refused = move || async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(Error::Auth(EXPIRED.into()))
        };

        let first = c.refresh_all_with(refused).await.unwrap_err();
        assert!(matches!(&first, Error::Auth(m) if m == EXPIRED));
        assert!(lost.has_changed().unwrap(), "the app is told");
        assert!(*lost.borrow_and_update());

        // The periodic refresh, the live connection and the 401 path all stop here now.
        for _ in 0..3 {
            let again = c.refresh_all_with(refused).await.unwrap_err();
            assert!(matches!(&again, Error::Auth(m) if m == EXPIRED), "{again}");
        }
        let minted = c.token_for(&Audience::Graph).await.unwrap_err();
        assert!(
            matches!(&minted, Error::Auth(m) if m == EXPIRED),
            "{minted}"
        );
        assert!(
            c.ensure_fresh().await.is_err(),
            "a due refresh answers the same"
        );
        assert_eq!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "only the first refresh reached the token service"
        );
    }

    #[tokio::test]
    async fn the_token_service_saying_try_later_does_not_lose_the_session() {
        let c = Client::restore(session("organizations")).unwrap();
        for msg in [
            "temporarily_unavailable: AADSTS50196: try again",
            "server_error: AADSTS90033",
        ] {
            let busy = move || async move { Err(Error::Auth(msg.into())) };
            assert!(c.refresh_all_with(busy).await.is_err());
            assert!(!*c.session_lost().borrow(), "{msg}");
        }
        let status = || async { Err(Error::status("authz", 503, "")) };
        assert!(c.refresh_all_with(status).await.is_err());
        assert!(!*c.session_lost().borrow());
        let sent = std::sync::atomic::AtomicBool::new(false);
        let flag = &sent;
        let works = move || async move {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        c.refresh_all_with(works).await.unwrap();
        assert!(sent.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn only_a_rejected_session_counts_as_rejected() {
        assert!(session_rejection(&Error::Auth(EXPIRED.into())).is_some());
        let blocked = Error::PolicyBlocked {
            code: 53003,
            name: "BlockedByConditionalAccess",
            summary: "blocked",
            detail: "access_denied: AADSTS53003".into(),
        };
        assert!(matches!(
            session_rejection(&blocked),
            Some(Error::PolicyBlocked { code: 53003, .. })
        ));
        assert!(session_rejection(&Error::Auth("server_error: x".into())).is_none());
        assert!(session_rejection(&Error::status("authz", 500, "")).is_none());
        assert!(session_rejection(&Error::NotReady).is_none());
    }

    #[tokio::test]
    async fn adopting_a_new_sign_in_ends_a_lost_session() {
        let c = Client::restore(stored("OLD")).unwrap();
        let mut lost = c.session_lost();
        let refused = || async { Err(Error::Auth(EXPIRED.into())) };
        assert!(c.refresh_all_with(refused).await.is_err());
        assert!(*lost.borrow_and_update());

        c.adopt(Client::restore(stored("NEW")).unwrap()).await;
        assert!(lost.has_changed().unwrap());
        assert!(
            !*lost.borrow_and_update(),
            "the app is told the session is back"
        );
        let sent = std::sync::atomic::AtomicBool::new(false);
        let flag = &sent;
        let works = move || async move {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        c.refresh_all_with(works).await.unwrap();
        assert!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            "the new session refreshes over the network again"
        );
    }

    #[tokio::test]
    async fn a_refusal_of_a_session_already_replaced_does_not_lose_the_new_one() {
        let c = Client::restore(stored("OLD")).unwrap();
        let client = &c;
        let late_refusal = move || async move {
            // A new sign-in is adopted while the old refresh token's answer is on its way.
            client.adopt(Client::restore(stored("NEW")).unwrap()).await;
            Err(Error::Auth(EXPIRED.into()))
        };
        assert!(c.refresh_all_with(late_refusal).await.is_err());
        assert!(!*c.session_lost().borrow());
    }

    #[tokio::test]
    async fn callers_that_find_the_tokens_due_together_send_one_refresh() {
        // After a wake from sleep every request finds the tokens due at once.
        let c = Client::restore(stored("RT")).unwrap();
        let sent = std::sync::atomic::AtomicUsize::new(0);
        let (client, counter) = (&c, &sent);
        let refresh = move || async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // The token service takes a moment: the other callers arrive meanwhile.
            tokio::time::sleep(Duration::from_millis(50)).await;
            client.state.lock().await.expires_at = SystemTime::now() + Duration::from_secs(3600);
            Ok(())
        };
        let answers = tokio::join!(
            c.ensure_fresh_with(refresh),
            c.ensure_fresh_with(refresh),
            c.ensure_fresh_with(refresh),
            c.ensure_fresh_with(refresh),
            c.ensure_fresh_with(refresh),
            c.ensure_fresh_with(refresh),
        );
        for answer in [
            answers.0, answers.1, answers.2, answers.3, answers.4, answers.5,
        ] {
            answer.unwrap();
        }
        assert_eq!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one refresh for every caller"
        );
    }

    #[tokio::test]
    async fn a_401_after_another_caller_refreshed_sends_no_second_refresh() {
        let c = Client::restore(stored("RT")).unwrap();
        let sent = std::sync::atomic::AtomicUsize::new(0);
        let counter = &sent;
        let refresh = move || async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        let used = Tokens {
            skype: Some("OLD".into()),
            ..Tokens::default()
        };
        c.state.lock().await.tokens = used.clone();
        // The request went with the tokens the client still holds: they are refreshed.
        c.refresh_after_401_with(&used, refresh).await.unwrap();
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Another caller's refresh replaced them while this request was on its way.
        c.state.lock().await.tokens.skype = Some("NEW".into());
        c.refresh_after_401_with(&used, refresh).await.unwrap();
        assert_eq!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the request is sent again with the new tokens, no second refresh"
        );
    }

    #[test]
    fn refresh_due_uses_wall_clock_margin() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let exp = t0 + Duration::from_secs(3600);
        assert!(!refresh_due(exp, t0));
        assert!(!refresh_due(exp, t0 + Duration::from_secs(3600 - 301)));
        assert!(refresh_due(exp, t0 + Duration::from_secs(3600 - 300)));
        // Eight hours of suspend: wall clock moved on, so the tokens are due.
        assert!(refresh_due(exp, t0 + Duration::from_secs(8 * 3600)));
    }

    fn token(access: &str, rotated: Option<&str>) -> auth::TokenResponse {
        auth::TokenResponse {
            access_token: access.into(),
            refresh_token: rotated.map(str::to_owned),
            expires_in_s: 3600,
        }
    }

    fn skype() -> SkypeToken {
        SkypeToken {
            token: "sky".into(),
            expires_in_s: 3600,
            chat_service: String::new(),
            middle_tier: String::new(),
            presence: String::new(),
            mcp_service: None,
            groups_service: None,
            image_service: None,
            geo: None,
            region: None,
        }
    }

    #[tokio::test]
    async fn spaces_comes_first_and_the_other_three_are_in_flight_together() {
        // CSA, Presence and Graph wait until all three are pending, as a server that answers
        // only then would: one after the other, none would ever be answered. Spaces is answered
        // alone and first, with a rotated refresh token that the other three must use.
        let gate = Arc::new(tokio::sync::Barrier::new(3));
        let spaces_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let refresh = |resource: &'static str, rt: String| {
            let gate = gate.clone();
            let spaces_done = spaces_done.clone();
            async move {
                if resource == RESOURCE_SPACES {
                    assert_eq!(rt, "STORED", "Spaces gets the stored refresh token");
                    spaces_done.store(true, std::sync::atomic::Ordering::SeqCst);
                    return Ok(token(resource, Some("FROM-SPACES")));
                }
                assert!(
                    spaces_done.load(std::sync::atomic::Ordering::SeqCst),
                    "{resource} was requested before Spaces answered"
                );
                assert_eq!(rt, "FROM-SPACES", "{resource} gets Spaces' refresh token");
                gate.wait().await;
                Ok(token(resource, None))
            }
        };
        let authz = |spaces: String| async move {
            assert_eq!(
                spaces, RESOURCE_SPACES,
                "the skypetoken gets the Spaces token"
            );
            Ok(skype())
        };
        let got = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_tokens("STORED".into(), refresh, authz),
        )
        .await
        .expect("the three requests were sent one after the other")
        .unwrap();
        assert_eq!(got.spaces.access_token, RESOURCE_SPACES);
        assert_eq!(got.csa.access_token, RESOURCE_CSA);
        assert_eq!(got.presence.unwrap().access_token, RESOURCE_PRESENCE);
        assert_eq!(got.graph.unwrap().access_token, RESOURCE_GRAPH);
        assert_eq!(got.sky.token, "sky");
        assert_eq!(got.rt, "FROM-SPACES");
    }

    #[tokio::test]
    async fn without_a_rotated_token_from_spaces_the_stored_one_is_used() {
        let refresh = |resource: &'static str, rt: String| async move {
            assert_eq!(rt, "STORED");
            Ok(token(resource, None))
        };
        let authz = |_: String| async { Ok(skype()) };
        let got = fetch_tokens("STORED".into(), refresh, authz).await.unwrap();
        assert_eq!(got.rt, "STORED");
    }

    #[tokio::test]
    async fn presence_and_graph_are_optional_and_the_others_are_not() {
        let only = |bad: &'static str| {
            move |resource: &'static str, _rt: String| async move {
                if resource == bad {
                    Err(Error::Auth("no access_token".into()))
                } else {
                    Ok(token(resource, None))
                }
            }
        };
        let authz = |_: String| async { Ok(skype()) };
        let got = fetch_tokens("RT".into(), only(RESOURCE_PRESENCE), authz)
            .await
            .unwrap();
        assert!(got.presence.is_none() && got.graph.is_some());
        let got = fetch_tokens("RT".into(), only(RESOURCE_GRAPH), authz)
            .await
            .unwrap();
        assert!(got.presence.is_some() && got.graph.is_none());
        assert!(
            fetch_tokens("RT".into(), only(RESOURCE_SPACES), authz)
                .await
                .is_err()
        );
        assert!(
            fetch_tokens("RT".into(), only(RESOURCE_CSA), authz)
                .await
                .is_err()
        );
        let sky_fails = |_: String| async { Err(Error::NotSignedIn) };
        assert!(
            matches!(
                fetch_tokens("RT".into(), only(RESOURCE_GRAPH), sky_fails).await,
                Err(Error::NotSignedIn)
            ),
            "a failed skypetoken exchange fails the refresh"
        );
    }

    #[tokio::test]
    async fn failures_are_reported_in_the_order_the_requests_used_to_run() {
        // Spaces is asked first and a failure stops the rest, as when the requests ran in turn.
        let refresh = |resource: &'static str, _rt: String| async move {
            Err::<auth::TokenResponse, _>(Error::Auth(format!("bad {resource}")))
        };
        let authz = |_: String| async { Ok(skype()) };
        let err = fetch_tokens("RT".into(), refresh, authz)
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&err, Error::Auth(m) if m.contains(RESOURCE_SPACES)),
            "{err}"
        );
    }

    /// A client restored from the saved session whose first refresh has not answered: no service
    /// host yet, as between a cache-first start and `go_online`. Its refresh token is empty, so a
    /// request that reached the token service would fail with an `Auth` or `Http` error instead.
    fn before_the_first_refresh() -> Client {
        Client::restore(Session {
            tenant: String::new(),
            refresh_token: String::new(),
            epid: "test".into(),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn scheduled_messages_before_the_first_refresh_is_not_ready_and_sends_nothing() {
        let c = before_the_first_refresh();
        assert_eq!(c.chat_service().await, "", "no host before the refresh");
        let err = c.scheduled_messages().await.err().unwrap();
        assert!(matches!(err, Error::NotReady), "{err:?}");
        assert!(err.is_transient());
    }

    #[tokio::test]
    async fn every_request_built_on_a_service_host_is_not_ready_before_the_first_refresh() {
        // The guard is in the shared request path, not in one feature's call: the chat service,
        // middle tier and presence hosts are all empty until the refresh answers.
        let c = before_the_first_refresh();
        let err = c.messages("48:notes", None, 30).await.err().unwrap();
        assert!(matches!(err, Error::NotReady), "messages: {err:?}");
        let err = c
            .consumption_horizons("19:a@thread.v2")
            .await
            .err()
            .unwrap();
        assert!(matches!(err, Error::NotReady), "horizons: {err:?}");
        let err = c
            .conversation_live_call("19:a@thread.v2")
            .await
            .err()
            .unwrap();
        assert!(matches!(err, Error::NotReady), "live call: {err:?}");
        let err = c.bytes("/v1/objects/x", &[], 1024).await.err().unwrap();
        assert!(matches!(err, Error::NotReady), "bytes: {err:?}");
        let err = c
            .request_raw_as(
                &Audience::Graph,
                Method::GET,
                "/v1.0/me",
                RawBody::None,
                &[],
            )
            .await
            .err()
            .unwrap();
        assert!(matches!(err, Error::NotReady), "raw: {err:?}");
    }

    #[tokio::test]
    async fn only_a_missing_host_before_the_refresh_is_not_ready() {
        let relative = Url::parse("/v1/users/ME/drafts").unwrap_err();
        let empty_host = Url::parse("https://").unwrap_err();
        let before = before_the_first_refresh();
        assert!(matches!(
            before.bad_url(&relative, Some("/x")).await,
            Error::NotReady
        ));
        assert!(matches!(
            before.bad_url(&relative, None).await,
            Error::NotReady
        ));
        // Another way a URL can be bad stays a protocol error, with or without the URL in it.
        assert!(
            matches!(before.bad_url(&empty_host, Some("https://")).await, Error::Protocol(m) if m.starts_with("bad url https://"))
        );
        assert!(
            matches!(before.bad_url(&empty_host, None).await, Error::Protocol(m) if m.starts_with("bad url:"))
        );
        // After the refresh a URL with no host is a bug of the caller, not a start-up gap.
        let after = Client::offline("test").unwrap();
        assert!(
            matches!(after.bad_url(&relative, Some("/x")).await, Error::Protocol(m) if m.starts_with("bad url /x"))
        );
    }
}
