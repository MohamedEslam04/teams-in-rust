//! The NGC conversation service (`epconv`): place a call, join a meeting, take or decline an
//! incoming call, and every later step by POSTing to a link the service handed back.
//!
//! Request and response bodies are pure functions in [`bodies`]; this module only sends them.
//! Every request carries exactly one credential, the IC3 bearer, and goes through
//! [`endpoints::routed_url`], which refuses hosts outside Microsoft's calling plane.

pub mod bodies;
pub mod breakout;
pub mod call_ops;
pub mod callbacks;
pub mod content_sharing;
pub mod controls;
pub mod echo;
pub mod endpoints;
pub mod lobby;
pub mod meeting;
pub mod organizer;
pub mod recorder;
pub mod roster;
pub mod video;

pub use bodies::{Attached, Conversation, MeetingInfo};
pub use call_ops::TransferOutcome;
pub use callbacks::CallbackLinks;
pub use controls::{Controls, HandReceipt};
pub use endpoints::CallingEndpoints;
pub use meeting::{JoinVia, MeetingTarget};
pub use roster::Roster;

use crate::error::{Error, Result};
use crate::invitation;
use crate::types::{CallInvitation, Links, Modality, Participant, SdpBlob};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use teams_proto::Client;
use teams_proto::broker::Audience;

/// Our endpoint in one call, as `participants.from` / `sender` / `acceptedBy` name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEndpoint {
    /// Our MRI (`8:orgid:<oid>`).
    pub mri: String,
    pub display_name: String,
    /// A fresh id per call; also the session id of the call's callback links.
    pub endpoint_id: String,
    pub participant_id: String,
    pub language_id: String,
}

impl LocalEndpoint {
    pub fn wire(&self) -> Value {
        json!({
            "id": self.mri,
            "displayName": self.display_name,
            "endpointId": self.endpoint_id,
            "participantId": self.participant_id,
            "languageId": self.language_id,
        })
    }
}

/// The local state of one call: who we are in it, the callback links we publish for it, the
/// chain id every request of the call shares, and the id of our media leg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSession {
    pub me: LocalEndpoint,
    pub callbacks: CallbackLinks,
    pub chain_id: String,
    pub media_leg_id: String,
}

/// The error of a join target with nothing to join by.
fn no_context() -> Error {
    Error::Protocol("the call has neither a code, a conversation nor a chat to join by".into())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// An error and every error under it, as one line ("error sending request: client error
/// (SendRequest): connection error: connection reset").
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let line = s.to_string();
        if !text.contains(&line) {
            text.push_str(": ");
            text.push_str(&line);
        }
        source = s.source();
    }
    text
}

/// The requests sent once more when their connection was lost or the service did not take them
/// ([`resend_wait`]): the media negotiation's (the answer to the other side's offer, our
/// re-offer, its acknowledgement), the mute state and the keep-alive, which the service takes the
/// same way twice. Placing a call or adding a person is never repeated.
fn retries_on_lost_connection(op: &str) -> bool {
    matches!(
        op,
        "media_answer"
            | "media_renegotiation"
            | "media_acknowledgement"
            | "update_endpoint_state"
            | "keep_alive"
    )
}

/// Statuses of a request the service did not take: throttled (429), or a gateway that did not
/// reach it (502, 503, 504). A 500 may have been taken.
const UNTAKEN_STATUSES: [u16; 4] = [429, 502, 503, 504];
/// The wait before such a request goes again when the answer names none.
const RESEND_WAIT: Duration = Duration::from_secs(1);
/// The longest `Retry-After` an in-call request waits for; a longer one is not waited out.
const MAX_RESEND_WAIT: Duration = Duration::from_secs(5);

/// How long to wait before `op`, answered `status` (with `retry_after`, the answer's
/// `Retry-After`), is sent once more; `None` when it is not.
fn resend_wait(op: &str, status: u16, retry_after: Option<Duration>) -> Option<Duration> {
    if !retries_on_lost_connection(op) || !UNTAKEN_STATUSES.contains(&status) {
        return None;
    }
    let wait = retry_after.unwrap_or(RESEND_WAIT);
    (wait <= MAX_RESEND_WAIT).then_some(wait)
}

/// A `Retry-After` header in seconds (the HTTP-date form is not read).
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// How soon a keep-alive that failed is sent again (less when the interval has less room).
const KEEP_ALIVE_RETRY: Duration = Duration::from_secs(15);

/// Whether a request that failed with `e` may succeed if sent again later: no answer at all,
/// a token the service refused (refreshed meanwhile), a timeout, throttling or a server error.
fn transient(e: &Error) -> bool {
    match e {
        Error::Status { status, .. } => matches!(*status, 401 | 408 | 429 | 500..=599),
        Error::Proto(teams_proto::Error::Http(_)) => true,
        _ => false,
    }
}

/// When a keep-alive that failed with `e`, `since_taken` after the last one the service took
/// (or the start), is sent again: while the failure is [`transient`] and the service's interval
/// (`interval_s`, as [`bodies::keep_alive_period`] reads it) has room, after
/// [`KEEP_ALIVE_RETRY`] or half the room left. `None` ends the keep-alive.
fn keep_alive_retry(e: &Error, interval_s: Option<u64>, since_taken: Duration) -> Option<Duration> {
    let interval = Duration::from_secs(interval_s.unwrap_or(2700).max(60));
    let room = interval.checked_sub(since_taken)?;
    let wait = KEEP_ALIVE_RETRY.min(room / 2);
    (transient(e) && wait >= Duration::from_secs(1)).then_some(wait)
}

/// Whether a request failed because its connection went away (reset, closed, aborted), not
/// because the service answered.
fn connection_lost(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    [
        "connection reset",
        "connection closed",
        "connection aborted",
        "broken pipe",
        "incomplete message",
        "unexpected eof",
    ]
    .iter()
    .any(|s| e.contains(s))
}

/// A media leg id shaped like the web client's: 32 upper-case hex digits.
fn new_media_leg_id() -> String {
    uuid::Uuid::new_v4().simple().to_string().to_uppercase()
}

impl CallSession {
    /// A session for a call we place or a meeting we join. `surl` is the calling trouter's.
    pub fn new(surl: &str, mri: &str, display_name: &str) -> Self {
        let endpoint_id = new_id();
        CallSession {
            callbacks: CallbackLinks::new(surl, &endpoint_id),
            me: LocalEndpoint {
                mri: mri.to_owned(),
                display_name: display_name.to_owned(),
                endpoint_id,
                participant_id: new_id(),
                language_id: "en-US".into(),
            },
            chain_id: new_id(),
            media_leg_id: new_media_leg_id(),
        }
    }

    /// A session to answer `inv`: we take the participant id the invitation gave us, the call id
    /// as chain id, and the caller's media leg id.
    pub fn for_invitation(surl: &str, mri: &str, display_name: &str, inv: &CallInvitation) -> Self {
        let mut s = Self::new(surl, mri, display_name);
        if let Some(p) = invitation::own_participant_id(inv) {
            s.me.participant_id = p.to_owned();
        }
        s.chain_id = inv.call_id.clone();
        if let Some(leg) = invitation::media_leg_id(inv) {
            s.media_leg_id = leg.to_owned();
        }
        s
    }
}

/// A response of the conversation service.
#[derive(Debug, Clone)]
pub struct NgcResponse {
    pub status: u16,
    /// The `Location` header (some answers name the conversation controller only there).
    pub location: Option<String>,
    /// The JSON body, `Null` when empty.
    pub body: Value,
}

/// One request to the conversation service and what came back, for `--dump` /
/// `IRONTEAMS_CALL_DUMP`. The bodies hold real ids and SDPs with addresses: keep them local.
#[derive(Debug)]
pub struct Exchange<'a> {
    pub op: &'a str,
    pub method: &'a str,
    pub url: &'a str,
    pub request: Option<&'a Value>,
    /// The HTTP status; 0 when the request never got an answer.
    pub status: u16,
    /// The answer body, or the transport error.
    pub response: &'a str,
}

/// Sees every [`Exchange`] of an [`NgcClient`].
pub type ExchangeObserver = Arc<dyn Fn(&Exchange<'_>) + Send + Sync>;

/// Client for the NGC conversation service, on top of a signed-in [`teams_proto::Client`].
#[derive(Clone)]
pub struct NgcClient {
    client: Client,
    endpoints: CallingEndpoints,
    observer: Option<ExchangeObserver>,
}

impl NgcClient {
    pub fn new(client: Client, endpoints: CallingEndpoints) -> Self {
        NgcClient {
            client,
            endpoints,
            observer: None,
        }
    }

    /// Reports every request and its answer to `observer` (protocol debugging).
    pub fn with_observer(mut self, observer: ExchangeObserver) -> Self {
        self.observer = Some(observer);
        self
    }

    fn observe(
        &self,
        op: &str,
        method: &Method,
        url: &str,
        request: Option<&Value>,
        status: u16,
        response: &str,
    ) {
        if let Some(o) = &self.observer {
            o(&Exchange {
                op,
                method: method.as_str(),
                url,
                request,
                status,
                response,
            });
        }
    }

    /// Reads the calling endpoints from authz (teams-proto keeps only the chat ones), then builds
    /// the client.
    pub async fn discover(client: Client) -> Result<Self> {
        let spaces = client.token_for(&Audience::Spaces).await?;
        let req = client
            .http()
            .post(endpoints::AUTHZ_URL)
            .header("User-Agent", teams_proto::client_info::USER_AGENT)
            .header("Authorization", format!("Bearer {spaces}"))
            .header("Accept", "application/json; ver=1.0")
            .header("Content-Length", "0");
        let mut rq = teams_proto::reqlog::Req::begin_str(&Method::POST, endpoints::AUTHZ_URL, 1);
        let resp = rq.send(req).await.map_err(teams_proto::Error::from)?;
        let status = resp.status().as_u16();
        let body = rq.text(resp).await.map_err(teams_proto::Error::from)?;
        if !(200..300).contains(&status) {
            return Err(status_error("authz", status, &body));
        }
        Ok(Self::new(client, endpoints::parse_authz(&body)?))
    }

    pub fn endpoints(&self) -> &CallingEndpoints {
        &self.endpoints
    }

    /// Sends one call-control request to `url` (routed through the flightproxy when it names a
    /// backend). The IC3 token is minted here and sent by hand: `Client::request_as` only attaches
    /// a bearer for the audience's own host.
    pub async fn send(
        &self,
        op: &'static str,
        s: &CallSession,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<NgcResponse> {
        self.send_with(op, s, method, url, body, &[]).await
    }

    /// [`Self::send`] with `extra` headers (a content-sharing session's correlation id).
    pub async fn send_with(
        &self,
        op: &'static str,
        s: &CallSession,
        method: Method,
        url: &str,
        body: Option<&Value>,
        extra: &[(&'static str, &str)],
    ) -> Result<NgcResponse> {
        let target = endpoints::routed_url(url)?;
        let mut ic3 = self.client.token_for(&Audience::Ic3).await?;
        let message_id = new_id();
        let started = std::time::Instant::now();
        let mut retried = false;
        let mut refreshed = false;
        let mut resent = false;
        let mut attempt = 0;
        let (resp, rq) = loop {
            attempt += 1;
            let mut req = self.client.http().request(method.clone(), &target);
            for (k, v) in endpoints::call_headers(&self.endpoints, &s.chain_id, &message_id, &ic3) {
                req = req.header(k, v);
            }
            for (k, v) in extra {
                req = req.header(*k, *v);
            }
            req = match body {
                Some(b) => req.body(serde_json::to_vec(b)?),
                None => req.header("Content-Length", "0"),
            };
            let mut rq = teams_proto::reqlog::Req::begin_str(&method, &target, attempt);
            let r = match rq.send(req).await {
                Ok(r) => r,
                Err(e) => {
                    let why = error_chain(&e);
                    self.observe(op, &method, &target, body, 0, &why);
                    // A pooled connection the server or the network had dropped (live
                    // 2026-11-26: the media answer waited 7-15 s, then "connection reset"):
                    // once more, on a new connection. A request that never connected never
                    // arrived, whatever it was.
                    let lost = retries_on_lost_connection(op) && connection_lost(&why);
                    if !retried && (lost || e.is_connect()) {
                        retried = true;
                        tracing::info!(op, error = %why, "connection lost: request sent again");
                        continue;
                    }
                    tracing::warn!(
                        op,
                        %method,
                        call = %crate::diag::short(&s.chain_id),
                        latency_ms = started.elapsed().as_millis() as u64,
                        error = %teams_proto::logsafe::text(&why),
                        "ngc request failed"
                    );
                    return Err(teams_proto::Error::from(e).into());
                }
            };
            let status = r.status().as_u16();
            // The IC3 token was refused mid-call (expired by the service's clock, or revoked):
            // every later request of the call, keep-alive included, would fail the same way.
            // The service took nothing, so any request goes again with fresh tokens.
            if status == 401 && !refreshed {
                refreshed = true;
                let text = r.text().await.unwrap_or_default();
                self.observe(op, &method, &target, body, status, &text);
                tracing::warn!(
                    op,
                    "ngc request: 401, tokens refreshed and the request sent again"
                );
                self.client.refresh_all().await?;
                ic3 = self.client.token_for(&Audience::Ic3).await?;
                continue;
            }
            if !resent && let Some(wait) = resend_wait(op, status, retry_after(r.headers())) {
                resent = true;
                let text = r.text().await.unwrap_or_default();
                self.observe(op, &method, &target, body, status, &text);
                tracing::info!(op, status, ?wait, "ngc request not taken: sent again");
                tokio::time::sleep(wait).await;
                continue;
            }
            break (r, rq);
        };
        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = rq.text(resp).await.map_err(teams_proto::Error::from)?;
        self.observe(op, &method, &target, body, status, &text);
        // Every request of a call, with its status and how long it took (retries included): a
        // call's few requests are what its log is read from. The call is its chain id, short.
        tracing::info!(
            op,
            %method,
            status,
            latency_ms = started.elapsed().as_millis() as u64,
            call = %crate::diag::short(&s.chain_id),
            "ngc request"
        );
        if !(200..300).contains(&status) {
            return Err(status_error(op, status, &text));
        }
        let body = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text)?
        };
        Ok(NgcResponse {
            status,
            location,
            body,
        })
    }

    async fn post(
        &self,
        op: &'static str,
        s: &CallSession,
        url: &str,
        body: &Value,
    ) -> Result<NgcResponse> {
        self.send(op, s, Method::POST, url, Some(body)).await
    }

    fn link<'a>(links: &'a Links, name: &str) -> Result<&'a str> {
        links
            .get(name)
            .ok_or_else(|| Error::Protocol(format!("no '{name}' link")))
    }

    /// Places a call to `to` (one person: a direct 1:1 call). The answer comes later on the
    /// `call/acceptance` callback (see [`crate::invitation::CallEvent::Accepted`]).
    pub async fn place_call(
        &self,
        s: &CallSession,
        to: &[Participant],
        thread_id: Option<&str>,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<Conversation> {
        let body = bodies::place_call_body(s, to, thread_id, offer, modalities);
        let r = self
            .post(
                "place_call",
                s,
                &self.endpoints.conversation_service_url,
                &body,
            )
            .await?;
        bodies::parse_conversation(&r.body, r.location.as_deref())
    }

    /// Joins a meeting by thread + `meetingInfo`, in one POST. The media answer comes later on the
    /// `call/mediaAnswer` or `call/acceptance` callback.
    pub async fn join_meeting(
        &self,
        s: &CallSession,
        meeting: &MeetingInfo,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<Conversation> {
        let body = bodies::join_meeting_body(s, meeting, offer, modalities);
        let r = self
            .post(
                "join_meeting",
                s,
                &self.endpoints.conversation_service_url,
                &body,
            )
            .await?;
        bodies::parse_conversation(&r.body, r.location.as_deref())
    }

    /// Joins a meeting by code (mautrix-teams' two steps): open the conversation by
    /// `meetingData`, then post the media to its controller with the `meetingData` the answer
    /// returned (it carries the short passcode the media step needs). Works for a meeting outside
    /// our tenant, such as a meet-now hosted by a personal account.
    pub async fn join_meeting_by_code(
        &self,
        s: &CallSession,
        meeting_data: &Value,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<Conversation> {
        let open = bodies::code_join_body(s, meeting_data, None);
        let r = self
            .post(
                "join_by_code",
                s,
                &self.endpoints.conversation_service_url,
                &open,
            )
            .await?;
        let opened = bodies::parse_conversation(&r.body, r.location.as_deref())?;
        let data = opened
            .raw
            .get("meetingData")
            .filter(|d| d.as_object().is_some_and(|m| !m.is_empty()))
            .unwrap_or(meeting_data);
        let media = bodies::code_join_body(s, data, Some((offer, modalities)));
        let r = self
            .post("join_by_code_media", s, &opened.controller, &media)
            .await?;
        Ok(merge(opened, &r))
    }

    /// Joins a running conversation by its URL (`activeMeetup.conversationUrl`), posting the media
    /// join to it the way a conversation controller takes it. UNVERIFIED: no reference joins an
    /// active meetup by its URL; prefer [`Self::join_meeting_by_code`] when a code is known.
    pub async fn join_conversation_url(
        &self,
        s: &CallSession,
        conversation_url: &str,
        meeting: &MeetingTarget,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<Conversation> {
        let body = match (meeting.meeting_data(), meeting.meeting_info()) {
            (Some(data), _) => bodies::code_join_body(s, &data, Some((offer, modalities))),
            (None, Some(info)) => bodies::join_meeting_body(s, &info, offer, modalities),
            (None, None) => match meeting.thread_id.as_deref() {
                Some(thread) => {
                    bodies::join_chat_call_body(s, thread, &meeting.message_id, offer, modalities)
                }
                None => return Err(no_context()),
            },
        };
        let r = self
            .post("join_conversation_url", s, conversation_url, &body)
            .await?;
        bodies::parse_conversation(&r.body, r.location.as_deref()).or_else(|_| {
            Ok(Conversation {
                controller: conversation_url.to_owned(),
                links: bodies::parse_links(&r.body["links"]),
                raw: r.body,
            })
        })
    }

    /// Joins `meeting` the best-supported way ([`MeetingTarget::join_via`]): by code when it has
    /// one (works across tenants), else by thread + `meetingInfo`, else by the running
    /// conversation's URL, else by the chat's thread alone (a call in a 1:1 or group chat).
    pub async fn join(
        &self,
        s: &CallSession,
        meeting: &MeetingTarget,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<Conversation> {
        match meeting.join_via() {
            JoinVia::Code => {
                let data = meeting.meeting_data().ok_or_else(no_context)?;
                self.join_meeting_by_code(s, &data, offer, modalities).await
            }
            JoinVia::Info => {
                let info = meeting.meeting_info().ok_or_else(no_context)?;
                self.join_meeting(s, &info, offer, modalities).await
            }
            JoinVia::ConversationUrl => {
                let url = meeting.conversation_url.as_deref().ok_or_else(no_context)?;
                self.join_conversation_url(s, url, meeting, offer, modalities)
                    .await
            }
            JoinVia::Chat => {
                let thread = meeting.thread_id.as_deref().ok_or_else(no_context)?;
                let body =
                    bodies::join_chat_call_body(s, thread, &meeting.message_id, offer, modalities);
                let r = self
                    .post(
                        "join_chat_call",
                        s,
                        &self.endpoints.conversation_service_url,
                        &body,
                    )
                    .await?;
                bodies::parse_conversation(&r.body, r.location.as_deref())
            }
            JoinVia::Nothing => Err(no_context()),
        }
    }

    /// Claims a forked incoming call (`attach`) and joins its conversation. Returns the leg's links
    /// (`acceptance`, `callLeg`, `mediaAnswer`, `progress`, ...).
    pub async fn attach(&self, s: &CallSession, inv: &CallInvitation) -> Result<Links> {
        self.attach_with(s, inv, false).await.map(|a| a.links)
    }

    /// [`Self::attach`], asking for the caller's offer when `require_media` (a ring that came
    /// without `mediaContent`). The offer, if the service sends it, is in [`Attached::offer`].
    pub async fn attach_with(
        &self,
        s: &CallSession,
        inv: &CallInvitation,
        require_media: bool,
    ) -> Result<Attached> {
        let url = Self::link(&inv.links, "attach")?;
        let body = bodies::attach_body(s, invitation::conversation_controller(inv), require_media);
        let r = self.post("attach", s, url, &body).await?;
        bodies::parse_attach(&r.body)
    }

    /// [`Self::attach`] with OUR offer in it (see [`bodies::attach_offer_body`]; UNVERIFIED).
    pub async fn attach_with_offer(
        &self,
        s: &CallSession,
        inv: &CallInvitation,
        offer: &SdpBlob,
    ) -> Result<Attached> {
        let url = Self::link(&inv.links, "attach")?;
        let body = bodies::attach_offer_body(s, invitation::conversation_controller(inv), offer);
        let r = self.post("attach", s, url, &body).await?;
        bodies::parse_attach(&r.body)
    }

    /// Tells the caller we ring (`progress`).
    pub async fn send_ringing(&self, s: &CallSession, links: &Links) -> Result<()> {
        let url = Self::link(links, "progress")?;
        self.post("progress", s, url, &bodies::progress_body(s))
            .await
            .map(drop)
    }

    /// Accepts a call on its `acceptance` link with our SDP answer. Returns the established
    /// leg's links (`callLeg`, `mediaRenegotiation`, ...).
    pub async fn accept(
        &self,
        s: &CallSession,
        links: &Links,
        modalities: &[Modality],
        answer: &SdpBlob,
    ) -> Result<Links> {
        let url = Self::link(links, "acceptance")?;
        let r = self
            .post(
                "accept",
                s,
                url,
                &bodies::acceptance_body(s, modalities, answer),
            )
            .await?;
        Ok(bodies::parse_acceptance_links(&r.body))
    }

    /// Accepts a multi-party call's ring with `answer`, declaring its video lines `mids` as a
    /// meeting join declares its own ([`bodies::participant_acceptance_body`]). UNVERIFIED live.
    pub async fn accept_as_participant(
        &self,
        s: &CallSession,
        links: &Links,
        modalities: &[Modality],
        answer: &SdpBlob,
        mids: &[String],
    ) -> Result<Links> {
        let url = Self::link(links, "acceptance")?;
        let r = self
            .post(
                "accept_as_participant",
                s,
                url,
                &bodies::participant_acceptance_body(s, modalities, answer, mids),
            )
            .await?;
        Ok(bodies::parse_acceptance_links(&r.body))
    }

    /// Accepts a call that came without an offer, with OUR offer (the offerer path, UNVERIFIED
    /// live; see [`bodies::offer_acceptance_body`]). Returns the leg's links and the caller's
    /// answer when the acknowledgement carries it inline; otherwise it arrives on our
    /// `call/mediaAnswer/` callback.
    pub async fn accept_with_offer(
        &self,
        s: &CallSession,
        links: &Links,
        modalities: &[Modality],
        offer: &SdpBlob,
    ) -> Result<(Links, Option<SdpBlob>)> {
        let url = Self::link(links, "acceptance")?;
        let r = self
            .post(
                "accept_with_offer",
                s,
                url,
                &bodies::offer_acceptance_body(s, modalities, offer),
            )
            .await?;
        Ok((
            bodies::parse_acceptance_links(&r.body),
            bodies::parse_inline_answer(&r.body),
        ))
    }

    /// Accepts after our offer went out on its own (`mediaContent: null`; UNVERIFIED). Returns
    /// the leg's links and any answer the acknowledgement carries inline.
    pub async fn accept_without_media(
        &self,
        s: &CallSession,
        links: &Links,
        modalities: &[Modality],
    ) -> Result<(Links, Option<SdpBlob>)> {
        let url = Self::link(links, "acceptance")?;
        let r = self
            .post(
                "accept_without_media",
                s,
                url,
                &bodies::mediafree_acceptance_body(s, modalities),
            )
            .await?;
        Ok((
            bodies::parse_acceptance_links(&r.body),
            bodies::parse_inline_answer(&r.body),
        ))
    }

    /// Posts OUR offer as a `mediaNegotiation` to `url` (the attach answer's `newOffer`; see
    /// [`bodies::negotiation_body`]). Returns the answer when it comes inline; otherwise it
    /// arrives on our `call/mediaAnswer/` callback.
    pub async fn send_offer(
        &self,
        s: &CallSession,
        url: &str,
        modalities: &[Modality],
        offer: &SdpBlob,
    ) -> Result<Option<SdpBlob>> {
        let body = bodies::negotiation_body(s, modalities, offer);
        let r = self.post("new_offer", s, url, &body).await?;
        Ok(bodies::parse_inline_answer(&r.body))
    }

    /// The whole incoming path: attach when the invitation has no `acceptance` of its own (a
    /// forked invite), report ringing, then accept. Returns the established leg's links merged
    /// over the attach links.
    pub async fn accept_invitation(
        &self,
        s: &CallSession,
        inv: &CallInvitation,
        modalities: &[Modality],
        answer: &SdpBlob,
    ) -> Result<Links> {
        let mut links = if inv.links.get("acceptance").is_some() {
            inv.links.clone()
        } else {
            self.attach(s, inv).await?
        };
        if links.get("progress").is_some()
            && let Err(e) = self.send_ringing(s, &links).await
        {
            tracing::warn!(%e, "reporting the call as ringing failed");
        }
        let accepted = self.accept(s, &links, modalities, answer).await?;
        links.0.extend(accepted.0);
        Ok(links)
    }

    /// Declines a ringing call (603) on its `reject`/`rejection` link, else its `callLeg`.
    pub async fn reject(&self, s: &CallSession, links: &Links) -> Result<()> {
        let (method, url, body) = bodies::reject_request(links)
            .ok_or_else(|| Error::Protocol("no link to decline the call on".into()))?;
        self.send("reject", s, method, &url, Some(&body))
            .await
            .map(drop)
    }

    /// Declines the ringing invitation `inv`: on its `reject` link; when that answers 405 (live:
    /// it does not take our POST) by attaching the leg and ending it; a call that is already gone
    /// counts as declined.
    pub async fn decline(&self, s: &CallSession, inv: &CallInvitation) -> Result<()> {
        if bodies::reject_request(&inv.links).is_some() {
            match self.reject(s, &inv.links).await {
                Ok(()) => return Ok(()),
                Err(e) => match bodies::after_reject_failure(&e) {
                    bodies::DeclineNext::Gone => return Ok(()),
                    bodies::DeclineNext::AttachAndEndLeg => {
                        tracing::info!(%e, "the reject link refused; declining through the call leg");
                    }
                    bodies::DeclineNext::Failed => return Err(e),
                },
            }
        }
        let links = match self.attach(s, inv).await {
            Ok(links) => links,
            Err(e) if bodies::after_reject_failure(&e) == bodies::DeclineNext::Gone => {
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        match self.reject(s, &links).await {
            Err(e) if bodies::after_reject_failure(&e) == bodies::DeclineNext::Gone => Ok(()),
            other => other,
        }
    }

    /// Sends our answer to a media offer on its `mediaAnswer` link; returns the call leg links its
    /// response names (none for most answers).
    pub async fn send_media_answer(
        &self,
        s: &CallSession,
        url: &str,
        modalities: &[Modality],
        answer: &SdpBlob,
    ) -> Result<Links> {
        let body = bodies::media_answer_body(s, modalities, answer);
        let r = self.post("media_answer", s, url, &body).await?;
        // After a media server's restart its answer may name the new leg's links (rusty-teams
        // absorbs them as the leg's); later re-offers go there.
        Ok(crate::invitation::nested_links(&r.body))
    }

    /// Leaves the call: the conversation's `leave` link when there is one, else ends the leg
    /// (`DELETE callLeg`, the only leg-shaped link an incoming 1:1 call hands out).
    pub async fn hang_up(&self, s: &CallSession, links: &Links) -> Result<()> {
        if let Some(url) = links.get("leave") {
            return self
                .post("leave", s, url, &bodies::leave_body(s))
                .await
                .map(drop);
        }
        let url = Self::link(links, "callLeg")?;
        self.send(
            "end_call_leg",
            s,
            Method::DELETE,
            url,
            Some(&bodies::call_leg_end_body()),
        )
        .await
        .map(drop)
    }

    /// Leaves via the conversation controller (`<controller>/leave`), for a conversation whose
    /// answer named no `leave` link (mautrix-teams does this).
    pub async fn leave_controller(&self, s: &CallSession, controller: &str) -> Result<()> {
        let url = insert_path(controller, "/leave");
        self.post("leave", s, &url, &bodies::leave_body(s))
            .await
            .map(drop)
    }

    /// Mutes or unmutes us as the service sees it (`updateEndpointState`; see [`controls`]).
    /// The caller stops or resumes sending microphone audio itself (sending
    /// [`crate::audio::OPUS_SILENCE`] in its place: a call sending no RTP is ended by the service).
    pub async fn set_muted(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        controls: &mut Controls,
        muted: bool,
    ) -> Result<()> {
        let (url, body) = controls.mute_request(s, links, controller, muted);
        self.post_mute_state("set", s, &url, &body, controls).await
    }

    /// Posts an `updateEndpointState` and logs what we told the service: the app logged no mute
    /// change at all, so a live mismatch (others saw us muted while we talked, 2026-11-30) left
    /// no trace of what was sent.
    async fn post_mute_state(
        &self,
        why: &'static str,
        s: &CallSession,
        url: &str,
        body: &Value,
        controls: &Controls,
    ) -> Result<()> {
        let (muted, sequence) = (controls.muted(), controls.endpoint_sequence());
        let r = self
            .post("update_endpoint_state", s, url, body)
            .await
            .inspect_err(|e| {
                tracing::info!(why, muted, sequence, sent_to = %url, %e, "mute state: refused");
            })?;
        tracing::info!(
            why,
            muted,
            sequence,
            sent_to = %url,
            status = r.status,
            endpoint = %s.me.endpoint_id,
            "mute state"
        );
        Ok(())
    }

    /// Publishes our current mute state again (after joining, and after the lobby admits us).
    pub async fn repeat_muted(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        controls: &mut Controls,
    ) -> Result<()> {
        let (url, body) = controls.repeat_mute_request(s, links, controller);
        self.post_mute_state("repeat", s, &url, &body, controls)
            .await
    }

    /// Raises our hand (`publishState`). Returns the service's receipt, also kept in `controls`.
    pub async fn raise_hand(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        controls: &mut Controls,
    ) -> Result<HandReceipt> {
        let (url, body) = controls.raise_hand_request(s, links, controller);
        let r = self.post("publish_state", s, &url, &body).await?;
        let receipt = controls::parse_hand_receipt(&r.body);
        controls.hand_raised(&receipt);
        Ok(receipt)
    }

    /// Lowers our hand (`removeState`): the one we raised, else `roster_hand` (the `stateId` the
    /// roster shows for us). Returns false when there was no hand to lower.
    pub async fn lower_hand(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        controls: &mut Controls,
        roster_hand: Option<&str>,
    ) -> Result<bool> {
        let Some((url, body)) = controls.lower_hand_request(s, links, controller, roster_hand)
        else {
            return Ok(false);
        };
        self.post("remove_state", s, &url, &body)
            .await
            .map(|_| true)
    }

    /// Sends a live reaction everyone in the meeting sees float up (`POST
    /// <conversation>/sendMessage`, as Teams web does; see [`controls`]). Each send is logged at
    /// info with the service's status, the URL's path (never its query or a token), the start of
    /// the answer and the ids `from` named, so a live run shows where it went, whether the service
    /// took it and as whom (the receiver's `receiveMessage` names the same ids); a refusal comes
    /// back as the error.
    pub async fn send_reaction(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        reaction: controls::Reaction,
    ) -> Result<()> {
        let (url, body) = controls::reaction_request(s, links, controller, reaction);
        let to = url.split('?').next().unwrap_or_default().to_owned();
        let r = self
            .post("send_message", s, &url, &body)
            .await
            .inspect_err(|e| {
                let controller_known = !controller.is_empty();
                tracing::info!(%to, controller_known, %e, "reaction refused");
            })?;
        let answer: String = r.body.to_string().chars().take(200).collect();
        tracing::info!(
            reaction = reaction.wire_name(),
            status = r.status,
            %to,
            %answer,
            participant = %s.me.participant_id,
            endpoint = %s.me.endpoint_id,
            "reaction sent"
        );
        Ok(())
    }

    /// Rings `mri` into the call (`addParticipant`, or `addParticipantAndModality` naming
    /// `group_thread`; see [`call_ops`]). The outcome comes on the
    /// `conversation/addParticipantSuccess` or `addParticipantFailure` callback.
    pub async fn add_participant(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        mri: &str,
        display_name: &str,
        group_thread: Option<&str>,
    ) -> Result<()> {
        let (url, body) = call_ops::add_participant_request(
            s,
            links,
            controller,
            mri,
            display_name,
            group_thread,
        );
        self.post("add_participant", s, &url, &body).await.map(drop)
    }

    /// Lets `mri` in from the lobby (`admit`; see [`lobby`]). The outcome comes on the
    /// `conversation/admitParticipantSuccess` or `admitParticipantFailure` callback.
    pub async fn admit(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        mri: &str,
        display_name: &str,
    ) -> Result<()> {
        let (url, body) = lobby::admit_request(s, links, controller, mri, display_name);
        self.post("admit", s, &url, &body).await.map(drop)
    }

    /// Re-offers our media on the same peer connection (hold and resume; see [`call_ops`]) on
    /// the leg's `mediaRenegotiation` link. Returns the answer when it comes inline; otherwise
    /// it arrives on our `call/mediaAnswer/` callback.
    pub async fn renegotiate(
        &self,
        s: &CallSession,
        links: &Links,
        modalities: &[Modality],
        offer: &SdpBlob,
    ) -> Result<Option<SdpBlob>> {
        let url = Self::link(links, "mediaRenegotiation")?;
        let body = bodies::renegotiation_body(s, modalities, offer, false);
        let r = self.post("media_renegotiation", s, url, &body).await?;
        Ok(bodies::parse_inline_answer(&r.body))
    }

    /// Acknowledges a media answer we applied (an empty POST on its `mediaAcknowledgement` link,
    /// as rusty-teams does).
    pub async fn acknowledge_media(&self, s: &CallSession, url: &str) -> Result<()> {
        self.send("media_acknowledgement", s, Method::POST, url, None)
            .await
            .map(drop)
    }

    /// Transfers the call to `target` (an MRI; blind, "Transfer now"). The outcome comes on
    /// `call/transferCompletion` ([`call_ops::parse_transfer_completion`]).
    pub async fn transfer(&self, s: &CallSession, links: &Links, target: &str) -> Result<()> {
        let (url, body) = call_ops::transfer_request(s, links, target)
            .ok_or_else(|| Error::Protocol("this call has no 'transfer' link".into()))?;
        self.post("transfer", s, &url, &body).await.map(drop)
    }

    /// One keep-alive (see [`bodies::keep_alive_request`]).
    /// Asks the meeting to make us the presenter of its content-sharing session (`POST
    /// <addModality>`, UNVERIFIED). The grant may be in the answer or come on a callback
    /// ([`content_sharing::SharingSession::read`] reads either).
    pub async fn start_content_sharing(
        &self,
        s: &CallSession,
        add_modality: &str,
        correlation_id: &str,
        identifier: &str,
    ) -> Result<NgcResponse> {
        let body = content_sharing::start_body(s, identifier);
        self.send_with(
            "contentSharingStart",
            s,
            Method::POST,
            add_modality,
            Some(&body),
            &[(content_sharing::CORRELATION_HEADER, correlation_id)],
        )
        .await
    }

    /// Gives the content-sharing session back on ITS `leave` link (never the call's).
    pub async fn leave_content_sharing(
        &self,
        s: &CallSession,
        session: &content_sharing::SharingSession,
    ) -> Result<()> {
        let url = session
            .leave()
            .ok_or_else(|| Error::Protocol("the sharing session has no 'leave' link".into()))?;
        let body = content_sharing::leave_body(s);
        self.post_content_sharing("contentSharingLeave", s, url, session, &body)
            .await?;
        Ok(())
    }

    /// One POST of a content-sharing session, with its correlation header.
    pub async fn post_content_sharing(
        &self,
        op: &'static str,
        s: &CallSession,
        url: &str,
        session: &content_sharing::SharingSession,
        body: &Value,
    ) -> Result<NgcResponse> {
        self.send_with(
            op,
            s,
            Method::POST,
            url,
            Some(body),
            &[(content_sharing::CORRELATION_HEADER, &session.correlation_id)],
        )
        .await
    }

    pub async fn keep_alive(&self, s: &CallSession, links: &Links) -> Result<()> {
        let (url, body) = bodies::keep_alive_request(links)
            .ok_or_else(|| Error::Protocol("no keep-alive link".into()))?;
        self.post("keep_alive", s, &url, &body).await.map(drop)
    }

    /// Keeps the call alive until a keep-alive is refused, or fails for longer than the service's
    /// interval allows ([`keep_alive_retry`]); abort the task to stop it.
    pub async fn run_keep_alive(
        &self,
        s: &CallSession,
        links: &Links,
        interval_s: Option<u64>,
    ) -> Result<()> {
        let period = bodies::keep_alive_period(interval_s);
        let mut taken = tokio::time::Instant::now();
        let mut wait = period;
        loop {
            tokio::time::sleep(wait).await;
            match self.keep_alive(s, links).await {
                Ok(()) => {
                    taken = tokio::time::Instant::now();
                    wait = period;
                }
                Err(e) => match keep_alive_retry(&e, interval_s, taken.elapsed()) {
                    Some(again) => {
                        tracing::warn!(%e, ?again, "keep-alive failed: sent again soon");
                        wait = again;
                    }
                    None => return Err(e),
                },
            }
        }
    }
}

fn status_error(op: &'static str, status: u16, body: &str) -> Error {
    Error::Status {
        op,
        status,
        body: body.chars().take(400).collect(),
    }
}

/// `<base><suffix>?<query>`, as mautrix-teams addresses controller operations.
fn insert_path(url: &str, suffix: &str) -> String {
    match url.split_once('?') {
        Some((base, query)) => format!("{}{suffix}?{query}", base.trim_end_matches('/')),
        None => format!("{}{suffix}", url.trim_end_matches('/')),
    }
}

/// A join's second answer can name a new controller and more links.
fn merge(opened: Conversation, joined: &NgcResponse) -> Conversation {
    match bodies::parse_conversation(&joined.body, joined.location.as_deref()) {
        Ok(j) => {
            let mut links = opened.links;
            links.0.extend(j.links.0);
            Conversation {
                controller: j.controller,
                links,
                raw: j.raw,
            }
        }
        Err(_) => {
            let mut c = opened;
            c.links
                .0
                .extend(bodies::parse_links(&joined.body["links"]).0);
            c
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Live 2026-11-26: the answer to the other side's camera offer failed on a dropped pooled
    // connection and showed "The media update was refused." instead of being sent again.
    #[test]
    fn a_media_request_on_a_lost_connection_is_sent_again() {
        let live = "http: error sending request: client error (SendRequest): connection error: connection reset";
        assert!(connection_lost(live));
        assert!(connection_lost(
            "connection closed before message completed"
        ));
        assert!(connection_lost("Broken pipe (os error 32)"));
        assert!(!connection_lost("media_answer: status 403: Forbidden"));
        assert!(!connection_lost("operation timed out"));
        assert!(retries_on_lost_connection("media_answer"));
        assert!(retries_on_lost_connection("media_renegotiation"));
        assert!(retries_on_lost_connection("update_endpoint_state"));
        assert!(!retries_on_lost_connection("place_call"));
        assert!(!retries_on_lost_connection("add_participant"));
    }

    // A keep-alive that met a dropped pooled connection ended `run_keep_alive` for good, and
    // the service ended the call once the interval lapsed with no keep-alive.
    #[test]
    fn a_keep_alive_on_a_lost_connection_is_sent_again() {
        assert!(retries_on_lost_connection("keep_alive"));
    }

    // Throttled (429) or not reached by a gateway (502, 503, 504): the service did not take the
    // request, so the in-call requests it takes the same way twice are sent once more.
    #[test]
    fn a_throttled_or_unreached_in_call_request_is_sent_again() {
        let second = Duration::from_secs(1);
        for status in [429, 502, 503, 504] {
            assert_eq!(
                resend_wait("update_endpoint_state", status, None),
                Some(second),
                "{status}"
            );
        }
        assert_eq!(
            resend_wait("media_answer", 503, Some(Duration::from_secs(3))),
            Some(Duration::from_secs(3))
        );
        // A wait longer than a call can hold a request for: not sent again.
        assert_eq!(
            resend_wait("media_answer", 429, Some(Duration::from_secs(60))),
            None
        );
        // A 500 may have been taken; a 4xx will be refused again.
        assert_eq!(resend_wait("keep_alive", 500, None), None);
        assert_eq!(resend_wait("keep_alive", 404, None), None);
        // Placing a call or adding a person is never repeated.
        assert_eq!(resend_wait("place_call", 503, None), None);
        assert_eq!(resend_wait("add_participant", 429, None), None);
    }

    // One failed keep-alive ended the call's keep-alive for good (`run_keep_alive` returned):
    // a transient failure is sent again while the service's interval since the last keep-alive
    // it took has room; a refusal (the conversation is gone) ends it.
    #[test]
    fn a_failed_keep_alive_is_sent_again_while_the_interval_has_room() {
        let unavailable = Error::Status {
            op: "keep_alive",
            status: 503,
            body: String::new(),
        };
        let gone = Error::Status {
            op: "keep_alive",
            status: 404,
            body: String::new(),
        };
        // Default interval 2700 s, the keep-alive went at 2430 s: 270 s of room.
        let at = Duration::from_secs(2430);
        assert_eq!(
            keep_alive_retry(&unavailable, None, at),
            Some(KEEP_ALIVE_RETRY)
        );
        assert_eq!(keep_alive_retry(&gone, None, at), None);
        assert_eq!(
            keep_alive_retry(&Error::Protocol("no keep-alive link".into()), None, at),
            None
        );
        // The interval has lapsed: too late.
        assert_eq!(
            keep_alive_retry(&unavailable, None, Duration::from_secs(2700)),
            None
        );
        // A short interval (60 s, sent at 54 s) waits half of what is left.
        assert_eq!(
            keep_alive_retry(&unavailable, Some(60), Duration::from_secs(54)),
            Some(Duration::from_secs(3))
        );
        assert!(transient(&Error::Status {
            op: "keep_alive",
            status: 401,
            body: String::new(),
        }));
        assert!(!transient(&gone));
    }

    #[test]
    fn an_error_chain_is_one_line() {
        #[derive(Debug)]
        struct E(&'static str, Option<Box<E>>);
        impl std::fmt::Display for E {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for E {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|e| e as _)
            }
        }
        let e = E(
            "error sending request",
            Some(Box::new(E("connection reset", None))),
        );
        assert_eq!(error_chain(&e), "error sending request: connection reset");
    }

    #[test]
    fn controller_operations_keep_the_query() {
        assert_eq!(
            insert_path("https://c/conv/1?i=3", "/leave"),
            "https://c/conv/1/leave?i=3"
        );
        assert_eq!(
            insert_path("https://c/conv/1/", "/leave"),
            "https://c/conv/1/leave"
        );
    }
}
