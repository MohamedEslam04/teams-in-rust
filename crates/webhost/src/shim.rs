//! Host side of the TeamsJS protocol (`@microsoft/teams-js` 2.x).
//!
//! A web host window is a top-level page, so teams-js finds no parent window and falls back to
//! its "frameless" transport: it calls `window.nativeInterface.framelessPostMessage(json)` and
//! expects replies through `window.onNativeMessage({ data })`. The injected script
//! ([`SHIM_JS`]) forwards those strings to Rust over a CDP binding, and [`handle`] turns each
//! request into a reply, an [`AppEvent`] and, for `authentication.getAuthToken`, a
//! [`TokenRequest`] for the caller's token callback. Everything here is pure (no browser).
//!
//! Wire format (teams-js `communication.js`, `messageObjects.js`):
//! - request: `{ id, uuidAsString, func, args, apiVersionTag, timestamp, ... }`
//! - response: `{ id, uuidAsString, args }` (matched by `uuidAsString`, else by `id`)
//! - host event: `{ func, args }`, for example `{ func: "themeChange", args: ["dark"] }`

use serde_json::{Value, json};

/// Name of the CDP binding the shim posts teams-js messages to.
pub const TEAMS_BINDING: &str = "__ironteamsTeams";
/// Name of the CDP binding behind `window.ironteams.invoke`.
pub const BRIDGE_BINDING: &str = "__ironteamsBridge";

/// Injected into every document before its own scripts run. It defines `window.ironteams.invoke`
/// (the generic bridge) and, when `window.__ironteamsShim` is set first, `window.nativeInterface`.
pub const SHIM_JS: &str = include_str!("shim.js");

/// The `clientSupportedSDKVersion` the host reports in the `initialize` reply.
pub const HOST_SDK_VERSION: &str = "2.59.0";

/// teams-js `ErrorCode.NOT_SUPPORTED_ON_PLATFORM`.
pub const NOT_SUPPORTED: i64 = 100;
/// teams-js `ErrorCode.PERMISSION_REQUIRED`: the user has not granted the app the permission.
const PERMISSION_REQUIRED: i64 = 1000;
/// teams-js `ErrorCode.INTERNAL_ERROR`.
pub const INTERNAL_ERROR: i64 = 500;
/// teams-js `ErrorCode.INVALID_ARGUMENTS`.
const INVALID_ARGUMENTS: i64 = 4000;

/// A device permission an app can be granted (the manifest's `devicePermissions`, switched per
/// app in the Store settings). Anything not granted is refused, see [`allows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Camera and microphone: `getUserMedia`, teams-js `media` and `video`.
    Media,
    /// `navigator.geolocation`, teams-js `location`.
    Geolocation,
    /// The Notification API, teams-js `notifications`.
    Notifications,
    /// Web MIDI.
    Midi,
    /// Opening links outside the app: teams-js `app.openLink` / `executeDeepLink`.
    OpenExternal,
}

impl Capability {
    pub const ALL: [Capability; 5] = [
        Capability::Media,
        Capability::Geolocation,
        Capability::Notifications,
        Capability::Midi,
        Capability::OpenExternal,
    ];

    /// The manifest spelling, which is also what [`ShimConfig::granted`] holds.
    pub fn name(self) -> &'static str {
        match self {
            Capability::Media => "media",
            Capability::Geolocation => "geolocation",
            Capability::Notifications => "notifications",
            Capability::Midi => "midi",
            Capability::OpenExternal => "openExternal",
        }
    }

    /// The browser permissions (CDP `PermissionType`) that go with it.
    fn browser_permissions(self) -> &'static [&'static str] {
        match self {
            Capability::Media => &["audioCapture", "videoCapture"],
            Capability::Geolocation => &["geolocation"],
            Capability::Notifications => &["notifications"],
            Capability::Midi => &["midi"],
            Capability::OpenExternal => &[],
        }
    }
}

/// Whether `granted` (manifest spellings, any case) contains `cap`. Nothing granted means
/// nothing allowed.
pub fn allows(granted: &[String], cap: Capability) -> bool {
    granted.iter().any(|g| g.eq_ignore_ascii_case(cap.name()))
}

/// The permission a teams-js call needs, or `None` for calls that need none.
pub fn capability_for_call(func: &str) -> Option<Capability> {
    let starts = |p: &str| func.starts_with(p);
    if starts("media.") || starts("video.") || matches!(func, "selectMedia" | "getMedia") {
        Some(Capability::Media)
    } else if starts("location.") || matches!(func, "getLocation" | "showLocation") {
        Some(Capability::Geolocation)
    } else if starts("notifications.") {
        Some(Capability::Notifications)
    } else if matches!(func, "executeDeepLink" | "app.openLink") {
        Some(Capability::OpenExternal)
    } else {
        None
    }
}

/// The CDP `Browser.grantPermissions` list for a granted set: only what was granted.
pub fn browser_permissions(granted: &[String]) -> Vec<&'static str> {
    Capability::ALL
        .into_iter()
        .filter(|c| allows(granted, *c))
        .flat_map(|c| c.browser_permissions().iter().copied())
        .collect()
}

/// What `getContext` reports. Field names follow the teams-js legacy `Context`.
#[derive(Clone, Debug)]
pub struct HostContext {
    pub app_id: String,
    pub entity_id: String,
    pub sub_entity_id: Option<String>,
    pub user_object_id: String,
    pub user_principal_name: String,
    pub user_display_name: String,
    pub tenant_id: String,
    /// `default`, `dark` or `contrast`.
    pub theme: String,
    /// BCP 47, for example `en-us` or `ar-sa`.
    pub locale: String,
    pub app_session_id: String,
    /// Reported as `app.host.name`. Apps commonly check for `Teams`.
    pub host_name: String,
    /// The meeting the app runs in (side panel or stage), else `None`.
    pub meeting: Option<MeetingContext>,
}

/// The meeting a side panel or stage app runs in, as Teams reports it in the context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeetingContext {
    /// The meeting chat's thread (`19:meeting_…@thread.v2`), reported as `chatId`.
    pub chat_id: String,
    /// The chat message the meeting hangs on (channel meetings); `0` or empty otherwise.
    pub message_id: String,
    /// Whether the app may ask to share its content to the meeting stage.
    pub can_share_to_stage: bool,
}

impl MeetingContext {
    /// Teams' context `meetingId`: base64 of `0#<thread>#<message id or 0>` (the web client's
    /// meeting tab context, read 2026-12-03).
    pub fn meeting_id(&self) -> String {
        use base64::Engine as _;
        let thread = self.chat_id.split(';').next().unwrap_or_default();
        let message = if self.message_id.is_empty() {
            "0"
        } else {
            self.message_id.as_str()
        };
        base64::engine::general_purpose::STANDARD.encode(format!("0#{thread}#{message}"))
    }
}

/// Where the app is shown, reported as teams-js `frameContext`. teams-js only lets the meeting
/// calls (`meeting.shareAppContentToStage`, …) run in a side panel or on the stage, and
/// `authentication.notifySuccess` only in a sign-in window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameContext {
    /// A personal or chat tab, a task module.
    #[default]
    Content,
    /// The meeting's side panel.
    SidePanel,
    /// The meeting stage.
    MeetingStage,
    /// The sign-in window `authentication.authenticate` opens.
    Authentication,
}

impl FrameContext {
    /// The teams-js spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            FrameContext::Content => "content",
            FrameContext::SidePanel => "sidePanel",
            FrameContext::MeetingStage => "meetingStage",
            FrameContext::Authentication => "authentication",
        }
    }

    fn in_meeting(self) -> bool {
        matches!(self, FrameContext::SidePanel | FrameContext::MeetingStage)
    }
}

impl Default for HostContext {
    fn default() -> Self {
        HostContext {
            app_id: String::new(),
            entity_id: String::new(),
            sub_entity_id: None,
            user_object_id: String::new(),
            user_principal_name: String::new(),
            user_display_name: String::new(),
            tenant_id: String::new(),
            theme: "default".into(),
            locale: "en-us".into(),
            app_session_id: uuid::Uuid::new_v4().to_string(),
            host_name: "Teams".into(),
            meeting: None,
        }
    }
}

/// Shim settings for one window.
#[derive(Clone, Debug, Default)]
pub struct ShimConfig {
    pub context: HostContext,
    /// Origins (`https://app.example.com`) whose pages may talk to the host. Messages from any
    /// other origin are dropped, so a page the app navigates to cannot ask for tokens. Empty
    /// means the origin of the URL passed to `open`.
    pub allowed_origins: Vec<String>,
    /// The app's `webApplicationInfo.resource` (`api://<domain>/<app id>`). When set, it is the
    /// only resource `getAuthToken` serves, as in Teams; when not, the one resource the app
    /// asks for. Either way it must be on the page's own domain, see [`check_token_request`].
    pub sso_resource: Option<String>,
    /// The manifest's `validDomains` (`contoso.com`, `*.contoso.com`, `localhost:3000`): other
    /// domains an app resource may name besides the page's own host.
    pub valid_domains: Vec<String>,
    /// The device permissions the user granted this app, as [`Capability::name`] spellings.
    /// Empty means none: the shim refuses the matching teams-js calls ([`handle`]) and the
    /// page's own browser APIs (`shim.js`).
    pub granted: Vec<String>,
    /// Where the app is shown (`initialize` and `getContext` report it).
    pub frame_context: FrameContext,
    /// A Microsoft-owned app (the service's `isMicrosoftOwned`): it may also get tokens for the
    /// reviewed first-party resources, see [`crate::first_party`].
    pub first_party: bool,
}

impl ShimConfig {
    /// The config for one app tab: `tab_url` is the tab's (already expanded) URL. Shim calls are
    /// accepted from the tab's origin and from the exact https hosts the manifest's
    /// `valid_domains` name. A wildcard entry (`*.contoso.com`) names no single origin, so it
    /// only widens the app resource check ([`check_token_request`]), never who may talk to the
    /// host.
    pub fn for_app(
        context: HostContext,
        tab_url: &str,
        sso_resource: Option<String>,
        valid_domains: Vec<String>,
        granted: Vec<String>,
    ) -> ShimConfig {
        let mut allowed_origins: Vec<String> = origin_of(tab_url).into_iter().collect();
        for d in &valid_domains {
            let plain = !d.is_empty()
                && d.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
            if let Some(o) = plain.then(|| origin_of(&format!("https://{d}"))).flatten()
                && !allowed_origins.iter().any(|a| same_origin(a, &o))
            {
                allowed_origins.push(o);
            }
        }
        ShimConfig {
            context,
            allowed_origins,
            sso_resource,
            valid_domains,
            granted,
            frame_context: FrameContext::Content,
            first_party: false,
        }
    }
}

/// The origin (`https://host[:port]`) of an http(s) URL, or `None` for anything else.
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization())
}

/// An `authentication.getAuthToken` call, for the caller's token callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRequest {
    pub resources: Vec<String>,
    pub claims: Vec<String>,
    pub silent: bool,
    pub tenant_id: Option<String>,
    /// Origin of the page that asked (taken from the CDP execution context, not the page).
    pub origin: String,
}

/// Where a reply goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTo {
    pub id: i64,
    pub uuid: Option<String>,
}

/// App lifecycle and requests the UI may act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    /// `app.notifyAppLoaded`.
    Loaded,
    /// `app.notifySuccess`: hide the loading indicator.
    Success,
    /// `app.notifyFailure`.
    Failure { reason: String, message: String },
    /// `app.notifyExpectedFailure`.
    ExpectedFailure { reason: String, message: String },
    /// `app.openLink` / `executeDeepLink`.
    OpenLink(String),
    /// A call refused because the user has not granted the app `permission`.
    PermissionDenied { call: String, permission: String },
    /// `tasks.completeTask` (teams-js `tasks.submitTask`, `dialog.url.submit`): the task module
    /// was submitted with this result (`null` when it gave none).
    TaskSubmit(Value),
    /// A call the shim does not implement (answered with "not supported").
    Unsupported(String),
}

/// An `authentication.authenticate` call: the app's sign-in page, to open in a window of its own
/// whose `authentication.notifySuccess` (or `notifyFailure`) answers the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthRequest {
    /// The page, with `{oauthRedirectMethod}` and `{authId}` filled.
    pub url: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// A meeting call the shim cannot answer by itself: the window's host callback answers it with
/// [`host_response`].
#[derive(Clone, Debug, PartialEq)]
pub enum HostRequest {
    /// `meeting.shareAppContentToStage`: show `url`, a page of the app's own origins, on the
    /// meeting stage. `options` is teams-js `shareOptions` (`{sharingProtocol}`), or null.
    ShareToStage { url: String, options: Value },
    /// `meeting.stopSharingAppContentToStage`.
    StopSharingToStage,
    /// `meeting.getAppContentStageSharingState`: answered with `{isAppSharing}`.
    StageSharingState,
}

/// A teams-js `SdkError` (`{errorCode, message}`), for the meeting calls' answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdkError {
    pub code: i64,
    pub message: String,
}

/// Result of handling one message from the page.
#[derive(Debug, Default, PartialEq)]
pub struct Handled {
    /// Response to deliver now with [`deliver_js`].
    pub reply: Option<Value>,
    pub event: Option<AppEvent>,
    /// A token to fetch; answer it with [`token_response`].
    pub token: Option<(TokenRequest, ReplyTo)>,
    /// A sign-in window to open; answer it with [`token_response`] (same `[ok, result]` shape)
    /// once the window reports, or `Err("CancelledByUser")` when it closes first.
    pub auth: Option<(AuthRequest, ReplyTo)>,
    /// In a sign-in window: the result it reports (`notifySuccess`) or its failure reason.
    pub auth_result: Option<Result<String, String>>,
    /// A meeting call for the host callback; answer it with [`host_response`].
    pub host: Option<(HostRequest, ReplyTo)>,
}

/// Handles one `framelessPostMessage` string sent from a page of `origin`.
pub fn handle(cfg: &ShimConfig, raw: &str, origin: &str) -> Handled {
    if !cfg.allowed_origins.iter().any(|o| same_origin(o, origin)) {
        tracing::debug!(origin, "teams-js message from a disallowed origin dropped");
        return Handled::default();
    }
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        tracing::debug!("webhost: a teams-js message was not valid JSON");
        return Handled::default();
    };
    let (Some(id), Some(func)) = (msg["id"].as_i64(), msg["func"].as_str()) else {
        tracing::debug!("webhost: a teams-js message had no id or function name");
        return Handled::default();
    };
    let to = ReplyTo {
        id,
        uuid: msg["uuidAsString"].as_str().map(str::to_string),
    };
    let args = msg["args"].as_array().cloned().unwrap_or_default();
    let arg = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let reply = |args: Value| Handled {
        reply: Some(response(&to, args)),
        ..Handled::default()
    };
    let event = |event: AppEvent| Handled {
        event: Some(event),
        ..Handled::default()
    };
    if let Some(cap) = capability_for_call(func)
        && !allows(&cfg.granted, cap)
    {
        tracing::info!(
            func,
            permission = cap.name(),
            "teams-js call refused: not granted"
        );
        let message = format!(
            "the user has not granted this app the {} permission",
            cap.name()
        );
        // `executeDeepLink` is answered as [success, reason]; the rest as an SDK error.
        let args = if cap == Capability::OpenExternal {
            json!([false, message])
        } else {
            json!([{ "errorCode": PERMISSION_REQUIRED, "message": message }])
        };
        return Handled {
            event: Some(AppEvent::PermissionDenied {
                call: func.to_string(),
                permission: cap.name().to_string(),
            }),
            ..reply(args)
        };
    }
    match func {
        "initialize" => reply(json!([
            cfg.frame_context.as_str(),
            "desktop",
            runtime_config(cfg.frame_context).to_string(),
            HOST_SDK_VERSION
        ])),
        "getContext" => reply(json!([legacy_context(&cfg.context, cfg.frame_context)])),
        "authentication.getUser" => reply(user_profile(&cfg.context)),
        "authentication.authenticate" if cfg.frame_context != FrameContext::Authentication => {
            match auth_request(&args) {
                Ok(request) => Handled {
                    auth: Some((request, to)),
                    ..Handled::default()
                },
                Err(reason) => reply(json!([false, reason])),
            }
        }
        // The sign-in window reports; one-way, the window then closes itself.
        "authentication.authenticate.success"
            if cfg.frame_context == FrameContext::Authentication =>
        {
            Handled {
                auth_result: Some(Ok(result_text(args.first()))),
                ..Handled::default()
            }
        }
        "authentication.authenticate.failure"
            if cfg.frame_context == FrameContext::Authentication =>
        {
            let reason = result_text(args.first());
            Handled {
                auth_result: Some(Err(if reason.is_empty() {
                    "Failed".into()
                } else {
                    reason
                })),
                ..Handled::default()
            }
        }
        // Whiteboard's own host messages (teams-js `sendCustomMessage`, no answer awaited):
        // `loadingCallback [loaded, message]` and `criticalError [...]`.
        "loadingCallback" => {
            if args.first().is_some_and(truthy) {
                event(AppEvent::Success)
            } else {
                event(AppEvent::Failure {
                    reason: "loadingCallback".into(),
                    message: result_text(args.get(1)),
                })
            }
        }
        "criticalError" => event(AppEvent::Failure {
            reason: "criticalError".into(),
            message: Value::Array(args.clone()).to_string(),
        }),
        "meeting.getAppContentStageSharingCapabilities" if cfg.frame_context.in_meeting() => {
            let can = cfg
                .context
                .meeting
                .as_ref()
                .is_some_and(|m| m.can_share_to_stage);
            reply(json!([null, { "doesAppHaveSharePermission": can }]))
        }
        "meeting.shareAppContentToStage" if cfg.frame_context.in_meeting() => {
            match share_request(cfg, &args) {
                Ok(request) => Handled {
                    host: Some((request, to)),
                    ..Handled::default()
                },
                Err(e) => reply(host_args(Err(e))),
            }
        }
        "meeting.stopSharingAppContentToStage" if cfg.frame_context.in_meeting() => Handled {
            host: Some((HostRequest::StopSharingToStage, to)),
            ..Handled::default()
        },
        "meeting.getAppContentStageSharingState" if cfg.frame_context.in_meeting() => Handled {
            host: Some((HostRequest::StageSharingState, to)),
            ..Handled::default()
        },
        "authentication.getAuthToken" => {
            let strings = |v: Option<&Value>| -> Vec<String> {
                v.and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| s.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let request = TokenRequest {
                resources: strings(args.first()),
                claims: strings(args.get(1)),
                silent: args.get(2).and_then(Value::as_bool).unwrap_or(false),
                tenant_id: args.get(3).and_then(Value::as_str).map(str::to_string),
                origin: origin.to_string(),
            };
            Handled {
                token: Some((request, to)),
                ..Handled::default()
            }
        }
        "appInitialization.appLoaded" => event(AppEvent::Loaded),
        "appInitialization.success" => event(AppEvent::Success),
        "appInitialization.failure" => event(AppEvent::Failure {
            reason: arg(0),
            message: arg(1),
        }),
        "appInitialization.expectedFailure" => event(AppEvent::ExpectedFailure {
            reason: arg(0),
            message: arg(1),
        }),
        // One-way messages: handler registrations and the unload handshake.
        "registerHandler" | "readyToUnload" => Handled::default(),
        "executeDeepLink" => Handled {
            event: Some(AppEvent::OpenLink(arg(0))),
            ..reply(json!([true]))
        },
        // One-way: the page does not wait for an answer, the window closes.
        "tasks.completeTask" => event(AppEvent::TaskSubmit(
            args.first().cloned().unwrap_or(Value::Null),
        )),
        other => Handled {
            event: Some(AppEvent::Unsupported(other.to_string())),
            ..reply(json!([{
                "errorCode": NOT_SUPPORTED,
                "message": format!("{other} is not supported by IronTeams"),
            }]))
        },
    }
}

fn same_origin(a: &str, b: &str) -> bool {
    a.trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim_end_matches('/'))
}

fn response(to: &ReplyTo, args: Value) -> Value {
    let mut r = json!({ "id": to.id, "args": args });
    if let Some(uuid) = &to.uuid {
        r["uuidAsString"] = json!(uuid);
    }
    r
}

/// The runtime the host reports: only what the shim answers, so teams-js' own `isSupported()`
/// checks keep apps from calling the rest. `meeting` only in a side panel or on the stage.
fn runtime_config(frame: FrameContext) -> Value {
    let mut supports = json!({ "authentication": {} });
    if frame.in_meeting() {
        supports["meeting"] = json!({});
    }
    json!({
        "apiVersion": 4,
        "hostVersionsInfo": {
            "adaptiveCardSchemaVersion": { "majorVersion": 1, "minorVersion": 5 }
        },
        "isLegacyTeams": false,
        "supports": supports,
    })
}

/// `authentication.getUser`: the signed-in user's profile, with the claim names of the id token
/// Teams answers with (`oid`, `tid`, `upn`, `name`, ...). UNVERIFIED against Teams' own answer
/// beyond the fields Whiteboard reads (`oid`, `tid`, `upn`, `unique_name`, `name`).
fn user_profile(c: &HostContext) -> Value {
    if c.user_object_id.is_empty() || c.tenant_id.is_empty() {
        return json!([false, "IronTeams does not know the signed-in user yet"]);
    }
    let upn = &c.user_principal_name;
    json!([true, {
        "oid": c.user_object_id,
        "tid": c.tenant_id,
        "upn": upn,
        "unique_name": upn,
        "preferred_username": upn,
        "name": c.user_display_name,
    }])
}

/// The `authentication.authenticate` arguments `[url, width, height, isExternal]` as a sign-in
/// window to open, or the reason it is refused. teams-js sends an absolute URL; the page must be
/// https. Sign-in in the system browser (`isExternal`) needs Teams' `auth-callback` deep link,
/// which IronTeams does not take, so it is refused.
fn auth_request(args: &[Value]) -> Result<AuthRequest, String> {
    if args.get(3).and_then(Value::as_bool) == Some(true) {
        return Err("IronTeams cannot sign in through an external browser yet".into());
    }
    let url = args
        .first()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace("{oauthRedirectMethod}", "web")
        .replace("{authId}", &uuid::Uuid::new_v4().to_string());
    let page = url::Url::parse(&url)
        .ok()
        .filter(|u| u.scheme() == "https" && u.host_str().is_some())
        .ok_or_else(|| "the sign-in page must be an https address".to_string())?;
    let size = |i: usize| {
        args.get(i)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (100..=4000).contains(n))
    };
    Ok(AuthRequest {
        url: page.to_string(),
        width: size(1),
        height: size(2),
    })
}

/// `meeting.shareAppContentToStage [url, shareOptions]` as a host request. Like Teams, only a
/// page of the app's own origins can go on the stage, and only when sharing is allowed.
fn share_request(cfg: &ShimConfig, args: &[Value]) -> Result<HostRequest, SdkError> {
    let allowed = cfg
        .context
        .meeting
        .as_ref()
        .is_some_and(|m| m.can_share_to_stage);
    if !allowed {
        return Err(SdkError {
            code: PERMISSION_REQUIRED,
            message: "this app cannot share to the meeting stage".into(),
        });
    }
    let url = args.first().and_then(Value::as_str).unwrap_or_default();
    let own = url::Url::parse(url).is_ok_and(|u| u.scheme() == "https")
        && origin_of(url).is_some_and(|o| cfg.allowed_origins.iter().any(|a| same_origin(a, &o)));
    if !own {
        return Err(SdkError {
            code: INVALID_ARGUMENTS,
            message: "the stage can only show an https page of the app itself".into(),
        });
    }
    Ok(HostRequest::ShareToStage {
        url: url.to_string(),
        options: args.get(1).cloned().unwrap_or(Value::Null),
    })
}

/// The answer to a [`HostRequest`]: teams-js meeting callbacks take `(error, result)`.
pub fn host_response(to: &ReplyTo, result: Result<Value, SdkError>) -> Value {
    response(to, host_args(result))
}

fn host_args(result: Result<Value, SdkError>) -> Value {
    match result {
        Ok(v) => json!([null, v]),
        Err(e) => json!([{ "errorCode": e.code, "message": e.message }, null]),
    }
}

/// A teams-js result argument as text: a string as it is, anything else as JSON, nothing as "".
fn result_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn legacy_context(c: &HostContext, frame: FrameContext) -> Value {
    let mut ctx = json!({
        "frameContext": frame.as_str(),
        "hostClientType": "desktop",
        "hostName": c.host_name,
        "appId": c.app_id,
        "entityId": c.entity_id,
        "subEntityId": c.sub_entity_id,
        "userObjectId": c.user_object_id,
        "userPrincipalName": c.user_principal_name,
        "loginHint": c.user_principal_name,
        "userDisplayName": c.user_display_name,
        "tid": c.tenant_id,
        "theme": c.theme,
        "locale": c.locale,
        "appSessionId": c.app_session_id,
        "isFullScreen": false,
        "isMultiWindow": true,
    });
    // teams-js 2.x turns these into `meeting.id` and `chat.id`.
    if let Some(m) = &c.meeting {
        ctx["meetingId"] = json!(m.meeting_id());
        ctx["chatId"] = json!(m.chat_id);
    }
    ctx
}

/// Checks a `getAuthToken` request before anything is minted and returns it with `resources`
/// set to the one resource to mint. An app token may only go to the app's own origin:
///
/// - one resource per request: the manifest's [`ShimConfig::sso_resource`] when known (an app
///   may then only ask for that one), else the single resource the app asked for;
/// - it has the tab SSO form `api://<domain>/<app id>` (or `/botid-<id>`); forms without a domain
///   (`api://<app id>`, `api://botid-<id>`) cannot be tied to a page, and `https://…` resources
///   go only to Microsoft-owned apps, under the reviewed allowlist of [`crate::first_party`];
/// - the page is https and `<domain>` (with its port, 443 when none) is the page's host and
///   port, or one of [`ShimConfig::valid_domains`];
/// - a requested tenant must be the signed-in one.
///
/// The `Err` is the reason given to the app.
pub fn check_token_request(
    cfg: &ShimConfig,
    mut req: TokenRequest,
) -> Result<TokenRequest, String> {
    let tenant = &cfg.context.tenant_id;
    if let Some(t) = req.tenant_id.as_deref().filter(|t| !t.is_empty())
        && !tenant.is_empty()
        && !t.eq_ignore_ascii_case(tenant)
    {
        return Err(format!("IronTeams cannot get tokens for tenant {t}"));
    }
    let resource = match (&cfg.sso_resource, req.resources.as_slice()) {
        (Some(own), []) => own.clone(),
        (Some(own), [asked]) if asked == own => own.clone(),
        // A Microsoft app may ask for more than its own: `first_party::check` decides.
        (Some(_), [asked]) if cfg.first_party => asked.clone(),
        (Some(own), _) => return Err(format!("this app can only get a token for {own}")),
        (None, [asked]) => asked.clone(),
        (None, []) => return Err("no resource: the app has no webApplicationInfo.resource".into()),
        (None, _) => return Err("IronTeams gets a token for one resource at a time".into()),
    };
    if cfg.first_party && resource.starts_with("https://") {
        crate::first_party::check(cfg, &resource, &req.origin)?;
        req.resources = vec![resource];
        return Ok(req);
    }
    let (host, port) = app_resource_authority(&resource)?;
    let page = url::Url::parse(&req.origin)
        .ok()
        .filter(|u| u.scheme() == "https")
        .ok_or_else(|| {
            format!(
                "app tokens are only given to https pages, not {}",
                req.origin
            )
        })?;
    let same_page = page.host_str().map(str::to_ascii_lowercase).as_deref() == Some(host.as_str())
        && page.port_or_known_default() == Some(port.unwrap_or(443));
    let authority = match port {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let valid_domain = cfg.valid_domains.iter().any(|d| {
        let d = d.to_ascii_lowercase();
        match d.strip_prefix('*') {
            // `*.contoso.com`: exactly one more label, and only without a port.
            Some(suffix) => {
                port.is_none()
                    && suffix.starts_with('.')
                    && suffix.len() > 1
                    && host
                        .strip_suffix(suffix)
                        .is_some_and(|label| !label.is_empty() && !label.contains('.'))
            }
            None => d == authority,
        }
    });
    if !same_page && !valid_domain {
        return Err(format!(
            "the app resource {resource} is not on the domain of this page ({})",
            req.origin
        ));
    }
    req.resources = vec![resource];
    Ok(req)
}

/// `(host, port)` of an `api://<domain>[:port]/<app id>` resource.
fn app_resource_authority(resource: &str) -> Result<(String, Option<u16>), String> {
    let bad = || format!("{resource:?} is not an app resource of the form api://<domain>/<app id>");
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | ':');
    if !resource.chars().all(plain) {
        return Err(bad());
    }
    let u = url::Url::parse(resource).map_err(|_| bad())?;
    let host = u.host_str().ok_or_else(bad)?.to_ascii_lowercase();
    let app_id = u.path().trim_start_matches('/');
    if u.scheme() != "api" || !u.username().is_empty() || u.password().is_some() {
        return Err(bad());
    }
    if app_id.is_empty() || app_id.ends_with('/') {
        return Err(format!(
            "{resource} has no domain, so IronTeams cannot tell which page it belongs to"
        ));
    }
    Ok((host, u.port()))
}

/// The `claims` request parameter for a token: the JSON objects among teams-js `claims`
/// (conditional access challenges) merged into one, or `None`. Entries that are not JSON
/// objects are ignored.
pub fn merge_claims(claims: &[String]) -> Option<String> {
    fn merge(into: &mut serde_json::Map<String, Value>, from: serde_json::Map<String, Value>) {
        for (k, v) in from {
            match (into.get_mut(&k), v) {
                (Some(Value::Object(a)), Value::Object(b)) => merge(a, b),
                (_, v) => {
                    into.insert(k, v);
                }
            }
        }
    }
    let mut out = serde_json::Map::new();
    for c in claims {
        if let Ok(Value::Object(o)) = serde_json::from_str(c) {
            merge(&mut out, o);
        }
    }
    (!out.is_empty()).then(|| Value::Object(out).to_string())
}

/// The reason a failed app token request gives the app, from the sign-in error text. Teams
/// answers with these names, so apps can fall back to their own sign-in popup on consent and
/// multi-factor errors.
pub fn token_failure_reason(error: &str) -> String {
    let codes: Vec<u32> = error
        .match_indices("AADSTS")
        .filter_map(|(i, _)| {
            let digits: String = error[i + 6..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .collect();
    let any = |list: &[u32]| codes.iter().any(|c| list.contains(c));
    let reason = if any(&[50076, 50079]) {
        "resourceRequiresMfa"
    } else if any(&[50173, 70043, 700082]) {
        "tokenRevoked"
    } else if any(&[500011, 65002, 650057]) || error.contains("invalid_resource") {
        "resourceDisabled"
    } else if any(&[65001, 65004])
        || error.contains("consent_required")
        || error.contains("interaction_required")
    {
        "resourceRequiresConsent"
    } else {
        return format!("IronTeams could not get a token: {error}");
    };
    reason.to_string()
}

/// The response to an `authentication.getAuthToken` request.
pub fn token_response(to: &ReplyTo, result: Result<String, String>) -> Value {
    match result {
        Ok(token) => response(to, json!([true, token])),
        Err(reason) => response(to, json!([false, reason])),
    }
}

/// The host event that tells the app the theme changed.
pub fn theme_change(theme: &str) -> Value {
    json!({ "func": "themeChange", "args": [theme] })
}

/// JavaScript that delivers a response or host event to teams-js in the page.
pub fn deliver_js(msg: &Value) -> String {
    format!(
        "window.onNativeMessage&&window.onNativeMessage({})",
        json!({ "data": msg })
    )
}

/// Fills the `{placeholders}` of a tab `contentUrl` (`{locale}`, `{tid}`, `{entityId}`, ...,
/// and in a meeting `{meetingId}` and `{chatId}`). Unknown placeholders are left as they are.
pub fn expand_url(template: &str, ctx: &HostContext) -> String {
    let values = [
        ("locale", ctx.locale.as_str()),
        ("tid", &ctx.tenant_id),
        ("entityId", &ctx.entity_id),
        ("subEntityId", ctx.sub_entity_id.as_deref().unwrap_or("")),
        ("userObjectId", &ctx.user_object_id),
        ("loginHint", &ctx.user_principal_name),
        ("userPrincipalName", &ctx.user_principal_name),
        ("theme", &ctx.theme),
        ("hostClientType", "desktop"),
        ("appSessionId", &ctx.app_session_id),
    ];
    let meeting_id = ctx.meeting.as_ref().map(MeetingContext::meeting_id);
    let chat_id = ctx.meeting.as_ref().map(|m| m.chat_id.as_str());
    let meeting = [("meetingId", meeting_id.as_deref()), ("chatId", chat_id)];
    let values = values
        .into_iter()
        .chain(meeting.into_iter().filter_map(|(k, v)| Some((k, v?))));
    let mut out = template.to_string();
    for (name, value) in values {
        let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
        out = out.replace(&format!("{{{name}}}"), &encoded);
    }
    out
}

/// A `window.ironteams.invoke(payload)` call: `(call id, payload)`.
pub fn parse_bridge(raw: &str) -> Option<(u64, Value)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    Some((v["id"].as_u64()?, v["payload"].clone()))
}

/// JavaScript that settles the promise of bridge call `id`.
pub fn bridge_reply_js(id: u64, result: &Result<Value, String>) -> String {
    let (ok, value) = match result {
        Ok(v) => (true, v.clone()),
        Err(e) => (false, json!(e)),
    };
    format!("window.ironteams&&window.ironteams.__settle({id},{ok},{value})")
}

/// The script injected into every new document.
///
/// `granted` is the app's granted permissions: with `Some`, `shim.js` refuses the page's
/// browser APIs for everything not in it (an empty list refuses them all); with `None` the
/// page is left alone.
pub fn injected_script(shim: bool, title: Option<&str>, granted: Option<&[String]>) -> String {
    let mut s = String::new();
    if shim {
        s.push_str("window.__ironteamsShim=true;");
    }
    if let Some(granted) = granted {
        let names: Vec<&str> = Capability::ALL
            .into_iter()
            .filter(|c| allows(granted, *c))
            .map(Capability::name)
            .collect();
        s.push_str(&format!("window.__ironteamsGranted={};", json!(names)));
    }
    if let Some(t) = title {
        s.push_str(&format!("window.__ironteamsTitle={};", json!(t)));
    }
    s.push_str(SHIM_JS);
    s
}

#[cfg(test)]
#[path = "shim_meeting_tests.rs"]
mod meeting_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ShimConfig {
        ShimConfig {
            context: HostContext {
                app_id: "app-1".into(),
                entity_id: "home".into(),
                user_object_id: "user-oid".into(),
                user_principal_name: "me@contoso.com".into(),
                user_display_name: "Me".into(),
                tenant_id: "tenant-1".into(),
                theme: "dark".into(),
                locale: "ar-sa".into(),
                app_session_id: "session-1".into(),
                ..HostContext::default()
            },
            allowed_origins: vec!["https://app.example.com".into()],
            ..ShimConfig::default()
        }
    }

    fn granting(perms: &[&str]) -> ShimConfig {
        ShimConfig {
            granted: perms.iter().map(|p| p.to_string()).collect(),
            ..cfg()
        }
    }

    const ORIGIN: &str = "https://app.example.com";

    fn request(id: i64, func: &str, args: Value) -> String {
        json!({
            "id": id,
            "uuidAsString": format!("uuid-{id}"),
            "func": func,
            "args": args,
            "apiVersionTag": "v2_app.initialize",
            "timestamp": 1,
        })
        .to_string()
    }

    #[test]
    fn initialize_reports_a_desktop_content_frame_and_a_v4_runtime() {
        let h = handle(
            &cfg(),
            &request(0, "initialize", json!(["2.59.0", 4])),
            ORIGIN,
        );
        let reply = h.reply.expect("initialize is answered");
        assert_eq!(reply["id"], 0);
        assert_eq!(reply["uuidAsString"], "uuid-0");
        let args = reply["args"].as_array().unwrap();
        assert_eq!(args[0], "content");
        assert_eq!(args[1], "desktop");
        let runtime: Value = serde_json::from_str(args[2].as_str().unwrap()).unwrap();
        assert_eq!(runtime["apiVersion"], 4);
        assert!(runtime["supports"]["authentication"].is_object());
        assert_eq!(args[3], HOST_SDK_VERSION);
        assert_eq!(h.event, None);
        assert_eq!(h.token, None);
    }

    #[test]
    fn get_context_returns_the_legacy_context() {
        let h = handle(&cfg(), &request(1, "getContext", json!([])), ORIGIN);
        let reply = h.reply.unwrap();
        assert_eq!(reply["id"], 1);
        let c = &reply["args"][0];
        assert_eq!(c["frameContext"], "content");
        assert_eq!(c["hostClientType"], "desktop");
        assert_eq!(c["theme"], "dark");
        assert_eq!(c["locale"], "ar-sa");
        assert_eq!(c["appId"], "app-1");
        assert_eq!(c["entityId"], "home");
        assert_eq!(c["tid"], "tenant-1");
        assert_eq!(c["userObjectId"], "user-oid");
        assert_eq!(c["userPrincipalName"], "me@contoso.com");
        assert_eq!(c["loginHint"], "me@contoso.com");
        assert_eq!(c["userDisplayName"], "Me");
        assert_eq!(c["appSessionId"], "session-1");
        assert_eq!(c["hostName"], "Teams");
    }

    #[test]
    fn get_auth_token_is_routed_to_the_token_callback() {
        let args = json!([["api://app.example.com/abc"], ["c1"], true, "tenant-1"]);
        let h = handle(
            &cfg(),
            &request(7, "authentication.getAuthToken", args),
            ORIGIN,
        );
        assert_eq!(h.reply, None, "answered later, by the token callback");
        let (req, to) = h.token.expect("token request");
        assert_eq!(
            req,
            TokenRequest {
                resources: vec!["api://app.example.com/abc".into()],
                claims: vec!["c1".into()],
                silent: true,
                tenant_id: Some("tenant-1".into()),
                origin: ORIGIN.into(),
            }
        );
        assert_eq!(
            to,
            ReplyTo {
                id: 7,
                uuid: Some("uuid-7".into())
            }
        );
    }

    #[test]
    fn get_auth_token_without_arguments_is_a_plain_request() {
        let h = handle(
            &cfg(),
            &request(
                8,
                "authentication.getAuthToken",
                json!([null, null, null, null]),
            ),
            ORIGIN,
        );
        let (req, _) = h.token.unwrap();
        assert!(req.resources.is_empty() && req.claims.is_empty());
        assert!(!req.silent);
        assert_eq!(req.tenant_id, None);
    }

    #[test]
    fn token_response_carries_success_and_the_token_or_failure_and_the_reason() {
        let to = ReplyTo {
            id: 7,
            uuid: Some("uuid-7".into()),
        };
        let ok = token_response(&to, Ok("eyJ.token".into()));
        assert_eq!(
            ok,
            json!({"id": 7, "uuidAsString": "uuid-7", "args": [true, "eyJ.token"]})
        );
        let err = token_response(&to, Err("consent required".into()));
        assert_eq!(err["args"], json!([false, "consent required"]));
    }

    fn token_req(resources: &[&str], origin: &str) -> TokenRequest {
        TokenRequest {
            resources: resources.iter().map(|r| r.to_string()).collect(),
            claims: Vec::new(),
            silent: false,
            tenant_id: None,
            origin: origin.into(),
        }
    }

    fn checked(cfg: &ShimConfig, resources: &[&str], origin: &str) -> Result<String, String> {
        check_token_request(cfg, token_req(resources, origin)).map(|r| {
            assert_eq!(r.resources.len(), 1, "one validated resource");
            r.resources[0].clone()
        })
    }

    #[test]
    fn app_resources_on_the_page_origin_are_accepted() {
        let c = cfg();
        for r in [
            "api://app.example.com/0d5e1a2b-3c4d",
            "api://app.example.com/botid-0d5e1a2b-3c4d",
            "api://App.Example.com/0d5e1a2b-3c4d",
        ] {
            assert_eq!(checked(&c, &[r], ORIGIN), Ok(r.to_string()), "{r}");
        }
        assert_eq!(
            checked(
                &c,
                &["api://app.example.com:8443/abc"],
                "https://app.example.com:8443"
            ),
            Ok("api://app.example.com:8443/abc".into())
        );
        assert_eq!(
            checked(
                &c,
                &["api://app.example.com/abc"],
                "https://app.example.com:443"
            ),
            Ok("api://app.example.com/abc".into()),
            "the default port is the same origin"
        );
    }

    #[test]
    fn app_resources_of_another_origin_are_refused() {
        let c = cfg();
        let refused = |resources: &[&str], origin: &str| {
            let e = checked(&c, resources, origin).expect_err(&format!("{resources:?} {origin}"));
            assert!(!e.is_empty());
            e
        };
        // Another host, and lookalikes either way round.
        assert!(refused(&["api://other.example.com/abc"], ORIGIN).contains("app.example.com"));
        refused(&["api://example.com/abc"], ORIGIN);
        refused(&["api://app.example.com.evil.com/abc"], ORIGIN);
        refused(
            &["api://app.example.com/abc"],
            "https://app.example.com.evil.com",
        );
        refused(&["api://evil.com/app.example.com"], ORIGIN);
        refused(&["api://app.example.com@evil.com/abc"], ORIGIN);
        // Plain http, and a port the resource does not name (or the other way round).
        refused(&["api://app.example.com/abc"], "http://app.example.com");
        refused(
            &["api://app.example.com/abc"],
            "https://app.example.com:8443",
        );
        refused(&["api://app.example.com:8443/abc"], ORIGIN);
        // Forms without a domain, first-party resources and broken ones.
        refused(&["api://0d5e1a2b-3c4d"], ORIGIN);
        refused(&["api://botid-0d5e1a2b-3c4d"], ORIGIN);
        refused(&["api://app.example.com"], ORIGIN);
        refused(&["api://app.example.com/"], ORIGIN);
        refused(&["https://graph.microsoft.com"], ORIGIN);
        refused(&["https://app.example.com/abc"], ORIGIN);
        refused(&["api://app.example.com/abc?x=1"], ORIGIN);
        refused(&["api://app.example.com/a b"], ORIGIN);
        refused(&["not a url"], ORIGIN);
        // One resource per request.
        refused(&[], ORIGIN);
        refused(
            &["api://app.example.com/a", "api://app.example.com/b"],
            ORIGIN,
        );
    }

    #[test]
    fn the_manifest_resource_is_the_only_one_served_when_known() {
        let mut c = cfg();
        c.sso_resource = Some("api://app.example.com/abc".into());
        assert_eq!(
            checked(&c, &[], ORIGIN),
            Ok("api://app.example.com/abc".into())
        );
        assert_eq!(
            checked(&c, &["api://app.example.com/abc"], ORIGIN),
            Ok("api://app.example.com/abc".into())
        );
        assert!(checked(&c, &["api://app.example.com/other"], ORIGIN).is_err());
        // The manifest resource is still bound to the page origin.
        c.sso_resource = Some("api://elsewhere.example.net/abc".into());
        assert!(checked(&c, &[], ORIGIN).is_err());
    }

    #[test]
    fn valid_domains_from_the_manifest_extend_the_page_host() {
        let mut c = cfg();
        c.valid_domains = vec!["contoso.com".into(), "*.tabs.contoso.net".into()];
        assert!(checked(&c, &["api://contoso.com/abc"], ORIGIN).is_ok());
        assert!(checked(&c, &["api://a.tabs.contoso.net/abc"], ORIGIN).is_ok());
        assert!(checked(&c, &["api://www.contoso.com/abc"], ORIGIN).is_err());
        assert!(checked(&c, &["api://tabs.contoso.net/abc"], ORIGIN).is_err());
        assert!(checked(&c, &["api://a.tabs.contoso.net.evil.com/abc"], ORIGIN).is_err());
        assert!(checked(&c, &["api://evil-tabs.contoso.net/abc"], ORIGIN).is_err());
        // Still https only.
        assert!(checked(&c, &["api://contoso.com/abc"], "http://app.example.com").is_err());
        // A bare wildcard allows nothing.
        c.valid_domains = vec!["*".into()];
        assert!(checked(&c, &["api://evil.com/abc"], ORIGIN).is_err());
    }

    #[test]
    fn a_token_for_another_tenant_is_refused() {
        let c = cfg();
        let mut req = token_req(&["api://app.example.com/abc"], ORIGIN);
        req.tenant_id = Some("TENANT-1".into());
        assert!(check_token_request(&c, req.clone()).is_ok());
        req.tenant_id = Some("other-tenant".into());
        assert!(check_token_request(&c, req).is_err());
    }

    #[test]
    fn claims_challenges_are_merged_into_one_claims_parameter() {
        assert_eq!(merge_claims(&[]), None);
        assert_eq!(merge_claims(&["email".into(), "".into()]), None, "not json");
        let one = r#"{"access_token":{"acrs":{"essential":true,"value":"c1"}}}"#;
        let merged: Value = serde_json::from_str(&merge_claims(&[one.into()]).unwrap()).unwrap();
        assert_eq!(merged, serde_json::from_str::<Value>(one).unwrap());
        let two = r#"{"access_token":{"xms_cc":{"values":["cp1"]}}}"#;
        let merged: Value =
            serde_json::from_str(&merge_claims(&[one.into(), "junk".into(), two.into()]).unwrap())
                .unwrap();
        assert_eq!(
            merged,
            json!({"access_token": {
                "acrs": {"essential": true, "value": "c1"},
                "xms_cc": {"values": ["cp1"]}
            }})
        );
    }

    #[test]
    fn sign_in_errors_become_teams_js_reasons() {
        let cases = [
            (
                "auth: invalid_grant: AADSTS65001: The user or administrator has not consented",
                "resourceRequiresConsent",
            ),
            (
                "auth: consent_required: AADSTS65004: User declined to consent",
                "resourceRequiresConsent",
            ),
            (
                "auth: interaction_required: AADSTS50158: External security challenge not satisfied",
                "resourceRequiresConsent",
            ),
            (
                "auth: interaction_required: AADSTS50076: Due to a configuration change made by your administrator, you must use multi-factor authentication",
                "resourceRequiresMfa",
            ),
            (
                "auth: invalid_grant: AADSTS50079: Due to a configuration change, you must enroll in multi-factor authentication",
                "resourceRequiresMfa",
            ),
            (
                "auth: invalid_resource: AADSTS500011: The resource principal named api://x.com/abc was not found",
                "resourceDisabled",
            ),
            (
                "auth: invalid_client: AADSTS65002: Consent between first party application and first party resource must be configured via preauthorization",
                "resourceDisabled",
            ),
            (
                "auth: invalid_grant: AADSTS700082: The refresh token has expired due to inactivity",
                "tokenRevoked",
            ),
            (
                "auth: invalid_grant: AADSTS50173: The provided grant has expired due to it being revoked",
                "tokenRevoked",
            ),
        ];
        for (err, reason) in cases {
            assert_eq!(token_failure_reason(err), reason, "{err}");
        }
        let other = token_failure_reason("http: error sending request");
        assert!(other.contains("error sending request"), "{other}");
    }

    #[test]
    fn lifecycle_notifications_become_events_without_a_reply() {
        let c = cfg();
        let cases = [
            (
                "appInitialization.appLoaded",
                json!(["2.59.0"]),
                AppEvent::Loaded,
            ),
            (
                "appInitialization.success",
                json!(["2.59.0"]),
                AppEvent::Success,
            ),
            (
                "appInitialization.failure",
                json!(["AuthFailed", "no token", null]),
                AppEvent::Failure {
                    reason: "AuthFailed".into(),
                    message: "no token".into(),
                },
            ),
            (
                "appInitialization.expectedFailure",
                json!(["PermissionError", "nope"]),
                AppEvent::ExpectedFailure {
                    reason: "PermissionError".into(),
                    message: "nope".into(),
                },
            ),
        ];
        for (func, args, event) in cases {
            let h = handle(&c, &request(3, func, args), ORIGIN);
            assert_eq!(h.reply, None, "{func}");
            assert_eq!(h.event, Some(event), "{func}");
        }
    }

    #[test]
    fn register_handler_needs_no_reply() {
        let h = handle(
            &cfg(),
            &request(4, "registerHandler", json!(["themeChange"])),
            ORIGIN,
        );
        assert_eq!(h, Handled::default());
    }

    #[test]
    fn a_submitted_task_module_is_reported_with_its_result_and_needs_no_reply() {
        // teams-js 1.x `tasks.submitTask` and 2.x `dialog.url.submit` both send this.
        let h = handle(
            &cfg(),
            &request(
                8,
                "tasks.completeTask",
                json!([{"title": "Printer on fire"}, ["app-1"]]),
            ),
            ORIGIN,
        );
        assert_eq!(h.reply, None);
        assert_eq!(
            h.event,
            Some(AppEvent::TaskSubmit(json!({"title": "Printer on fire"})))
        );
        // A task closed without a result reports null; a string result is kept as it is.
        let h = handle(&cfg(), &request(9, "tasks.completeTask", json!([])), ORIGIN);
        assert_eq!(h.event, Some(AppEvent::TaskSubmit(Value::Null)));
        let h = handle(
            &cfg(),
            &request(10, "tasks.completeTask", json!(["done"])),
            ORIGIN,
        );
        assert_eq!(h.event, Some(AppEvent::TaskSubmit(json!("done"))));
        // Only the app's own origins can submit.
        let h = handle(
            &cfg(),
            &request(11, "tasks.completeTask", json!([{}])),
            "https://evil.example.invalid",
        );
        assert_eq!(h, Handled::default());
    }

    #[test]
    fn open_link_is_reported_and_acknowledged() {
        let url = "https://teams.microsoft.com/l/chat/0/0?users=a@b.c";
        let h = handle(
            &granting(&["openExternal"]),
            &request(5, "executeDeepLink", json!([url])),
            ORIGIN,
        );
        assert_eq!(h.event, Some(AppEvent::OpenLink(url.into())));
        assert_eq!(h.reply.unwrap()["args"], json!([true]));
    }

    #[test]
    fn unknown_calls_get_a_not_supported_sdk_error() {
        let h = handle(&cfg(), &request(6, "dialog.url.open", json!([])), ORIGIN);
        let reply = h.reply.unwrap();
        assert_eq!(reply["args"][0]["errorCode"], 100);
        assert_eq!(
            h.event,
            Some(AppEvent::Unsupported("dialog.url.open".into()))
        );
        // A granted permission only lets the call through to the shim: media is still not
        // implemented, so it is "not supported", not "permission denied".
        let h = handle(
            &granting(&["media"]),
            &request(7, "media.captureImage", json!([])),
            ORIGIN,
        );
        assert_eq!(h.reply.unwrap()["args"][0]["errorCode"], 100);
    }

    #[test]
    fn messages_from_other_origins_are_dropped() {
        for func in ["initialize", "getContext", "authentication.getAuthToken"] {
            let h = handle(
                &cfg(),
                &request(1, func, json!([])),
                "https://evil.example.net",
            );
            assert_eq!(h, Handled::default(), "{func}");
        }
    }

    #[test]
    fn malformed_messages_are_ignored() {
        for raw in ["", "nope", "[]", "{\"func\": 3}", "{\"id\": 1}"] {
            assert_eq!(handle(&cfg(), raw, ORIGIN), Handled::default(), "{raw}");
        }
    }

    #[test]
    fn responses_without_uuid_are_matched_by_id() {
        let raw = json!({"id": 2, "func": "getContext", "args": []}).to_string();
        let reply = handle(&cfg(), &raw, ORIGIN).reply.unwrap();
        assert_eq!(reply["id"], 2);
        assert!(reply.get("uuidAsString").is_none_or(Value::is_null));
    }

    #[test]
    fn theme_change_is_a_host_event() {
        assert_eq!(
            theme_change("dark"),
            json!({"func": "themeChange", "args": ["dark"]})
        );
    }

    #[test]
    fn deliver_js_calls_on_native_message_with_the_message_as_data() {
        let msg = json!({"id": 1, "args": ["</script>"]});
        let js = deliver_js(&msg);
        assert!(js.starts_with("window.onNativeMessage&&window.onNativeMessage("));
        assert!(js.contains(&json!({ "data": msg }).to_string()), "{js}");
    }

    #[test]
    fn for_app_allows_the_tab_origin_and_exact_valid_domains_only() {
        let ctx = HostContext::default();
        let cfg = ShimConfig::for_app(
            ctx,
            "https://tabs.contoso.com/home?x=1",
            Some("api://tabs.contoso.com/0d5e".into()),
            vec![
                "tabs.contoso.com".into(),
                "api.contoso.com".into(),
                "*.fabrikam.com".into(),
                "localhost:3000".into(),
                "evil.com/path".into(),
                "".into(),
            ],
            vec![],
        );
        assert_eq!(
            cfg.allowed_origins,
            [
                "https://tabs.contoso.com",
                "https://api.contoso.com",
                "https://localhost:3000"
            ]
        );
        assert_eq!(
            cfg.sso_resource.as_deref(),
            Some("api://tabs.contoso.com/0d5e")
        );
        // The wildcard is kept for the token check.
        assert!(cfg.valid_domains.iter().any(|d| d == "*.fabrikam.com"));
        assert_eq!(origin_of("data:text/html,x"), None);
        assert_eq!(origin_of("not a url"), None);
    }

    #[test]
    fn expand_url_fills_the_known_placeholders() {
        let ctx = cfg().context;
        let url = expand_url(
            "https://x.test/?l={locale}&t={tid}&e={entityId}&u={userObjectId}&h={loginHint}&th={theme}&s={subEntityId}&z={unknown}",
            &ctx,
        );
        assert_eq!(
            url,
            "https://x.test/?l=ar-sa&t=tenant-1&e=home&u=user-oid&h=me%40contoso.com&th=dark&s=&z={unknown}"
        );
    }

    #[test]
    fn bridge_calls_are_parsed_and_settled() {
        assert_eq!(
            parse_bridge(r#"{"id": 4, "payload": {"ping": 1}}"#),
            Some((4, json!({"ping": 1})))
        );
        assert_eq!(parse_bridge("garbage"), None);
        assert_eq!(parse_bridge(r#"{"payload": 1}"#), None);
        let ok = bridge_reply_js(4, &Ok(json!({"pong": 1})));
        assert_eq!(
            ok,
            r#"window.ironteams&&window.ironteams.__settle(4,true,{"pong":1})"#
        );
        let err = bridge_reply_js(5, &Err("boom".into()));
        assert_eq!(
            err,
            r#"window.ironteams&&window.ironteams.__settle(5,false,"boom")"#
        );
    }

    #[test]
    fn allows_only_what_is_granted_and_ignores_case() {
        let g = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!allows(&[], Capability::Media));
        assert!(allows(&g(&["media"]), Capability::Media));
        assert!(allows(
            &g(&["Media", "OPENEXTERNAL"]),
            Capability::OpenExternal
        ));
        assert!(!allows(&g(&["media"]), Capability::Geolocation));
        assert!(!allows(&g(&["bogus"]), Capability::Notifications));
    }

    #[test]
    fn capabilities_use_the_manifest_spelling() {
        let names: Vec<_> = Capability::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(
            names,
            [
                "media",
                "geolocation",
                "notifications",
                "midi",
                "openExternal"
            ]
        );
    }

    #[test]
    fn teams_js_calls_map_to_the_permission_they_need() {
        for f in [
            "media.captureImage",
            "media.selectMedia",
            "media.scanBarCode",
            "video.registerForVideoFrame",
            "selectMedia",
        ] {
            assert_eq!(capability_for_call(f), Some(Capability::Media), "{f}");
        }
        for f in ["location.getLocation", "location.showLocation"] {
            assert_eq!(capability_for_call(f), Some(Capability::Geolocation), "{f}");
        }
        assert_eq!(
            capability_for_call("notifications.showNotification"),
            Some(Capability::Notifications)
        );
        for f in ["executeDeepLink", "app.openLink"] {
            assert_eq!(
                capability_for_call(f),
                Some(Capability::OpenExternal),
                "{f}"
            );
        }
        for f in [
            "initialize",
            "getContext",
            "authentication.getAuthToken",
            "mediaX",
        ] {
            assert_eq!(capability_for_call(f), None, "{f}");
        }
    }

    #[test]
    fn a_call_without_its_permission_gets_permission_required() {
        for (func, need) in [
            ("media.captureImage", "media"),
            ("location.getLocation", "geolocation"),
            ("notifications.showNotification", "notifications"),
        ] {
            let h = handle(&cfg(), &request(9, func, json!([])), ORIGIN);
            let reply = h.reply.expect(func);
            assert_eq!(reply["id"], 9);
            assert_eq!(reply["uuidAsString"], "uuid-9");
            assert_eq!(reply["args"][0]["errorCode"], 1000, "{func}");
            assert!(
                reply["args"][0]["message"].as_str().unwrap().contains(need),
                "{func}"
            );
            assert_eq!(
                h.event,
                Some(AppEvent::PermissionDenied {
                    call: func.into(),
                    permission: need.into()
                })
            );
        }
        // Another permission does not help.
        let h = handle(
            &granting(&["geolocation"]),
            &request(9, "media.captureImage", json!([])),
            ORIGIN,
        );
        assert_eq!(h.reply.unwrap()["args"][0]["errorCode"], 1000);
    }

    #[test]
    fn open_link_without_open_external_is_refused_and_never_reported() {
        let url = "https://evil.example.net/phish";
        let h = handle(&cfg(), &request(5, "executeDeepLink", json!([url])), ORIGIN);
        // `executeDeepLink` is answered as [success, reason]: teams-js rejects with the reason.
        let args = h.reply.unwrap()["args"].clone();
        assert_eq!(args[0], false);
        assert!(args[1].as_str().unwrap().contains("openExternal"));
        assert_eq!(
            h.event,
            Some(AppEvent::PermissionDenied {
                call: "executeDeepLink".into(),
                permission: "openExternal".into()
            }),
            "a refused link must not reach the UI as OpenLink"
        );
    }

    #[test]
    fn browser_permissions_for_cdp_cover_the_granted_set_only() {
        let g = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(browser_permissions(&[]).is_empty());
        assert_eq!(
            browser_permissions(&g(&["media"])),
            ["audioCapture", "videoCapture"]
        );
        assert_eq!(
            browser_permissions(&g(&["geolocation", "notifications", "midi"])),
            ["geolocation", "notifications", "midi"]
        );
        // Opening links is not a browser permission.
        assert!(browser_permissions(&g(&["openExternal"])).is_empty());
        assert!(browser_permissions(&g(&["bogus"])).is_empty());
    }

    #[test]
    fn for_app_carries_the_granted_permissions() {
        let c = ShimConfig::for_app(
            HostContext::default(),
            "https://app.example.com/t",
            None,
            vec![],
            vec!["media".into()],
        );
        assert_eq!(c.granted, ["media"]);
    }

    #[test]
    fn injected_script_hands_the_page_the_granted_list() {
        let g = ["media".to_string(), "Geolocation".into(), "bogus".into()];
        let s = injected_script(true, None, Some(&g));
        // Canonical names only, set before the shim runs.
        assert!(s.starts_with(
            r#"window.__ironteamsShim=true;window.__ironteamsGranted=["media","geolocation"];"#
        ));
        let none = injected_script(true, None, Some(&[]));
        assert!(none.contains("window.__ironteamsGranted=[];"));
        // No list, no enforcement (a plain page).
        assert!(!injected_script(false, None, None).contains("__ironteamsGranted="));
    }

    /// Runs the shim in node against a stub browser and returns what the script printed.
    /// `None` when node is not installed (the test is then skipped).
    fn run_shim_in_node(granted: &[&str], body: &str) -> Option<String> {
        let list: Vec<String> = granted.iter().map(|s| s.to_string()).collect();
        let script = format!(
            r#"
            globalThis.window = globalThis;
            window.top = window;
            window.__ironteamsTeams = function () {{}};
            window.__ironteamsBridge = function () {{}};
            const calls = [];
            const media = {{
              getUserMedia: () => {{ calls.push("getUserMedia"); return Promise.resolve("stream"); }},
              getDisplayMedia: () => {{ calls.push("getDisplayMedia"); return Promise.resolve("screen"); }},
            }};
            const geo = {{
              getCurrentPosition: (ok) => {{ calls.push("geo"); ok({{coords: 1}}); }},
              watchPosition: (ok) => {{ calls.push("watch"); ok({{coords: 1}}); return 7; }},
            }};
            Object.defineProperty(globalThis, "navigator", {{ configurable: true, value: {{
              mediaDevices: media, geolocation: geo,
              requestMIDIAccess: () => {{ calls.push("midi"); return Promise.resolve("midi"); }},
              getUserMedia: () => calls.push("legacy"),
            }} }});
            window.Notification = function () {{ calls.push("Notification"); }};
            Notification.permission = "default";
            Notification.requestPermission = () => Promise.resolve("granted");
            window.document = {{ addEventListener() {{}} }};
            {}
            (async () => {{ {} }})().then(() => console.log("done"));
            "#,
            injected_script(true, None, Some(&list)),
            body
        );
        let dir = tempfile::tempdir().ok()?;
        let path = dir.path().join("shim-test.js");
        std::fs::write(&path, script).ok()?;
        let out = std::process::Command::new("node")
            .arg(&path)
            .output()
            .ok()?;
        assert!(
            out.status.success(),
            "node failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    #[test]
    fn page_apis_refuse_what_was_not_granted() {
        let body = r#"
            const out = [];
            const name = async (p) => { try { await p; return "ok"; } catch (e) { return e.name; } };
            out.push(await name(navigator.mediaDevices.getUserMedia({audio: true})));
            out.push(await name(navigator.mediaDevices.getDisplayMedia()));
            out.push(await new Promise((r) => navigator.geolocation.getCurrentPosition(
              () => r("ok"), (e) => r("code" + e.code))));
            out.push(await new Promise((r) => { navigator.geolocation.watchPosition(
              () => r("ok"), (e) => r("code" + e.code)); }));
            out.push(Notification.permission);
            out.push(await Notification.requestPermission());
            out.push(await name(navigator.requestMIDIAccess()));
            out.push(calls.length === 0 ? "nothing-reached-the-browser" : calls.join(","));
            console.log(out.join(" "));
        "#;
        let Some(out) = run_shim_in_node(&[], body) else {
            eprintln!("node not found: skipping");
            return;
        };
        assert_eq!(
            out,
            "NotAllowedError NotAllowedError code1 code1 denied denied SecurityError nothing-reached-the-browser\ndone"
        );
    }

    #[test]
    fn page_apis_work_for_what_was_granted() {
        let body = r#"
            const out = [];
            out.push(await navigator.mediaDevices.getUserMedia({audio: true}));
            out.push(await navigator.mediaDevices.getDisplayMedia());
            out.push(await new Promise((r) => navigator.geolocation.getCurrentPosition(() => r("ok"), () => r("denied"))));
            out.push(Notification.permission);
            out.push(await Notification.requestPermission());
            out.push(await navigator.requestMIDIAccess());
            console.log(out.join(" "));
        "#;
        let Some(out) = run_shim_in_node(&["media", "geolocation", "notifications", "midi"], body)
        else {
            eprintln!("node not found: skipping");
            return;
        };
        assert_eq!(out, "stream screen ok default granted midi\ndone");
    }

    #[test]
    fn page_apis_are_granted_one_permission_at_a_time() {
        let body = r#"
            const name = async (p) => { try { await p; return "ok"; } catch (e) { return e.name; } };
            console.log(await name(navigator.mediaDevices.getUserMedia({video: true})),
              await new Promise((r) => navigator.geolocation.getCurrentPosition(() => r("ok"), () => r("denied"))));
        "#;
        let Some(out) = run_shim_in_node(&["geolocation"], body) else {
            eprintln!("node not found: skipping");
            return;
        };
        assert_eq!(out, "NotAllowedError ok\ndone");
    }

    #[test]
    fn injected_script_enables_the_shim_and_title_only_when_asked() {
        let with = injected_script(true, Some("Polly \"app\""), None);
        assert!(with.starts_with("window.__ironteamsShim=true;"));
        assert!(with.contains(r#"window.__ironteamsTitle="Polly \"app\"";"#));
        assert!(with.contains(SHIM_JS));
        let without = injected_script(false, None, None);
        assert!(!without.contains("__ironteamsShim=true"));
        assert!(!without.contains("__ironteamsTitle="));
        assert!(without.contains(SHIM_JS));
    }
}
