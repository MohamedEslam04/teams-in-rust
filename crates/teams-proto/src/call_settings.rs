//! Call answering rules and voicemail settings (Teams "Settings › Calls"; plans/calls.md K1.4):
//! call forwarding, "Also ring" (simultaneous ring), the unanswered-call rule, the call group,
//! delegates and the voicemail settings.
//!
//! Where they live, as read from the Teams web client's code (facts only, nothing copied):
//!
//! * Read: `POST {mt}/beta/users/useraggregatesettings` with `{"voiceAdminSettings": true}`.
//!   The answer's `voiceAdminSettings.value` holds `callRedirectionSettings` (forwarding,
//!   unanswered, call group, recent targets), `electedSettings` (the `vm*` voicemail fields),
//!   `delegationSettings` (`userDelegates.delegates`, `userDelegators.delegators`) and
//!   `isEvEnabled` (a Teams Phone license). rusty-teams (MIT, `chatsvc/src/sound_settings.rs`)
//!   reads its ringtones from the same answer. The web client also has
//!   `GET {mt}/beta/usersettings/{mri}/voicesettings` (the same object, used for delegators);
//!   [`parse`] takes either answer.
//! * Forwarding, also ring, unanswered and the call group:
//!   `POST {mt}/beta/usersettings/{mri}/callredirectionsettings` with the whole
//!   `callRedirectionSettings` object. A `DoNothing` target type is left out of the body, as the
//!   web client does. The web client checks a combination before it sends it ([`check`] here).
//! * Voicemail: `POST {mt}/beta/usersettings/{mri}/voicemailsettings` with the `vm*` fields
//!   (`vmCallAnswerRule`, `vmAudioLang`, `vmDefaultGreetingPromptOverwrite` the text-to-speech
//!   greeting, `vmDefaultOofGreetingPromptOverwrite`, `vmUseOof`, `vmUseAutoRepliesForOof`, …).
//! * Delegates: `POST {mt}/beta/usersettings/{mri}/delegate` with `{userMri, isActive,
//!   allowedActions}`; `PATCH .../delegate/{delegate mri}` with `{isActive, allowedActions}`;
//!   `DELETE .../delegate/{delegate mri}`.
//! * Recording a greeting is a call to one's own voicemail (the web client starts a call to the
//!   user's own id with `isVoicemail`), not a settings write, so it is not here. Uploading a
//!   greeting file exists only for call queues and auto attendants (admin).
//!
//! Every request goes to the middle tier with the Teams token and the skypetoken
//! ([`crate::http::headers_for`], `TeamsApi`), the pair the web client sends.
//!
//! UNVERIFIED: no live capture of any of these on an account (the test account has no Teams Phone
//! license); the field names, verbs and paths are from the web client's code. A person target is
//! an MRI (`8:orgid:…`, the web client tells people from numbers by that prefix); a phone number is
//! sent as typed, without spaces (the `+` E.164 form is assumed).
//!
//! Nothing here sends a write: [`plan`] returns a [`PlannedRequest`].

use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::user_settings::PlannedRequest;
use reqwest::Method;
use serde_json::{Map, Value, json};

/// Most people in a call group.
pub const MAX_GROUP: usize = 25;
/// A call group rings in order only with this many people or more…
pub const IN_ORDER_MIN: usize = 2;
/// …and this many or fewer; otherwise everyone rings at once.
pub const IN_ORDER_MAX: usize = 5;
/// How long a call rings before the unanswered rule takes it, when nothing says.
pub const DEFAULT_RING_FOR: u32 = 20;
/// The answers to "When a call goes to voicemail" (`vmCallAnswerRule`).
pub const ANSWER_RULES: [&str; 5] = [
    "RegularVoicemail",
    "VoicemailWithTransferOption",
    "PromptOnly",
    "PromptOnlyWithTransfer",
    "DeclineCall",
];

/// The wire target types (`CallForwardingTargetType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetType {
    Voicemail,
    SingleTarget,
    MyDelegates,
    Group,
    DoNothing,
}

impl TargetType {
    pub fn wire(self) -> &'static str {
        match self {
            TargetType::Voicemail => "Voicemail",
            TargetType::SingleTarget => "SingleTarget",
            TargetType::MyDelegates => "MyDelegates",
            TargetType::Group => "Group",
            TargetType::DoNothing => "DoNothing",
        }
    }

    /// Any case; a missing or unknown type is `DoNothing`.
    pub fn parse(s: &str) -> TargetType {
        [
            TargetType::Voicemail,
            TargetType::SingleTarget,
            TargetType::MyDelegates,
            TargetType::Group,
        ]
        .into_iter()
        .find(|t| t.wire().eq_ignore_ascii_case(s))
        .unwrap_or(TargetType::DoNothing)
    }
}

/// Where a rule sends a call, as the user picks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Nowhere (`DoNothing`, the rule is off).
    Nobody,
    Voicemail,
    /// One person (an MRI), a phone number, or (before the engine looks it up) a name or email.
    Person(String),
    Delegates,
    CallGroup,
}

impl Target {
    /// `none`, `voicemail`, `person`, `delegates`, `group`.
    pub fn slug(&self) -> &'static str {
        match self {
            Target::Nobody => "none",
            Target::Voicemail => "voicemail",
            Target::Person(_) => "person",
            Target::Delegates => "delegates",
            Target::CallGroup => "group",
        }
    }

    /// The target for `slug`, with `who` for a person.
    pub fn from_slug(slug: &str, who: &str) -> Option<Target> {
        Some(match slug {
            "none" => Target::Nobody,
            "voicemail" => Target::Voicemail,
            "person" => Target::Person(who.trim().to_owned()),
            "delegates" => Target::Delegates,
            "group" => Target::CallGroup,
            _ => return None,
        })
    }

    fn of(t: TargetType, target: &str) -> Target {
        match t {
            TargetType::Voicemail => Target::Voicemail,
            TargetType::SingleTarget => Target::Person(target.to_owned()),
            TargetType::MyDelegates => Target::Delegates,
            TargetType::Group => Target::CallGroup,
            TargetType::DoNothing => Target::Nobody,
        }
    }

    fn wire_type(&self) -> TargetType {
        match self {
            Target::Nobody => TargetType::DoNothing,
            Target::Voicemail => TargetType::Voicemail,
            Target::Person(_) => TargetType::SingleTarget,
            Target::Delegates => TargetType::MyDelegates,
            Target::CallGroup => TargetType::Group,
        }
    }
}

/// What typed text names: a person's MRI, a phone number (separators removed), or a name or
/// email the engine still has to look up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Empty,
    Mri(String),
    Number(String),
    Query(String),
}

/// Reads typed text as a [`Who`]. A number may have spaces, dashes, dots and brackets, and a
/// leading `+`; it keeps 3 to 15 digits (E.164 is at most 15). A `tel:` prefix is dropped.
pub fn who(text: &str) -> Who {
    let t = text.trim();
    if t.is_empty() {
        return Who::Empty;
    }
    if t.len() > 2 && t.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("8:")) {
        return Who::Mri(t.to_owned());
    }
    let bare = t.strip_prefix("tel:").unwrap_or(t);
    let (plus, rest) = match bare.strip_prefix('+') {
        Some(r) => ("+", r),
        None => ("", bare),
    };
    let separators = |c: char| matches!(c, ' ' | '-' | '.' | '(' | ')');
    if rest.chars().all(|c| c.is_ascii_digit() || separators(c)) {
        let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
        if (3..=15).contains(&digits.len()) {
            return Who::Number(format!("{plus}{digits}"));
        }
    }
    Who::Query(t.to_owned())
}

/// A target or a typed text for the log: an MRI as `..` and its last 6 characters, a phone
/// number with every digit but the last two masked, anything else (a name or email) as
/// `<person>`.
pub fn mask(target: &str) -> String {
    match who(target) {
        Who::Empty => String::new(),
        Who::Mri(m) => {
            let tail: String = m
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("..{tail}")
        }
        Who::Number(n) => mask_digits_in(&n, 0),
        Who::Query(_) => "<person>".to_owned(),
    }
}

/// `text` with every run of at least `min_run` digits masked but its last two digits (`min_run`
/// 0 masks every run). For server answers that may echo a number back into the log.
pub fn mask_digits(text: &str) -> String {
    mask_digits_in(text, 6)
}

fn mask_digits_in(text: &str, min_run: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let run = i - start;
            if run >= min_run {
                for (k, c) in chars[start..i].iter().enumerate() {
                    out.push(if k + 2 >= run { *c } else { '*' });
                }
            } else {
                out.extend(&chars[start..i]);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Forwarding, also ring, the unanswered rule and the call group (`callRedirectionSettings`).
#[derive(Debug, Clone, PartialEq)]
pub struct Redirection {
    /// `callForwardingSettings.isEnabled`.
    pub forward_enabled: bool,
    /// `forwardingType` is `Immediate` (forward); otherwise `Simultaneous` (also ring).
    pub immediate: bool,
    pub forward: Target,
    /// Seconds before the also-ring target rings.
    pub forward_delay: u32,
    pub unanswered_enabled: bool,
    pub unanswered: Target,
    /// Seconds a call rings before the unanswered rule takes it.
    pub ring_for: u32,
    pub safe_forward: bool,
    pub group_in_order: bool,
    /// MRIs and numbers, in ring order.
    pub group: Vec<String>,
    /// The object as read, so a write keeps the fields this module does not know.
    raw: Map<String, Value>,
}

/// "When I get a call".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// Calls ring me (maybe someone else too: [`Redirection::also_ring`]).
    Ring,
    /// Calls are forwarded at once.
    Forward(Target),
}

impl Redirection {
    pub fn incoming(&self) -> Incoming {
        if self.forward_enabled && self.immediate {
            Incoming::Forward(self.forward.clone())
        } else {
            Incoming::Ring
        }
    }

    /// Who also rings while calls ring me.
    pub fn also_ring(&self) -> Target {
        if self.forward_enabled && !self.immediate {
            self.forward.clone()
        } else {
            Target::Nobody
        }
    }

    pub fn unanswered_target(&self) -> Target {
        if self.unanswered_enabled {
            self.unanswered.clone()
        } else {
            Target::Nobody
        }
    }

    /// False while calls are forwarded at once (except to delegates): nothing rings here, so
    /// no call goes unanswered.
    pub fn unanswered_applies(&self) -> bool {
        !matches!(self.incoming(), Incoming::Forward(t) if t != Target::Delegates)
    }

    fn from_raw(raw: Map<String, Value>) -> Redirection {
        let f = raw
            .get("callForwardingSettings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let u = raw
            .get("unansweredCallSettings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let g = raw
            .get("callGroupDetails")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let text = |o: &Map<String, Value>, k: &str| {
            o.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_bool);
        let secs = |o: &Map<String, Value>, k: &str| {
            o.get(k)
                .and_then(Value::as_u64)
                .map(|n| n.min(u64::from(u32::MAX)) as u32)
        };
        let forward_enabled = flag(&f, "isEnabled").unwrap_or(false);
        // No type: an enabled rule forwards (the web client reads it so).
        let kind = text(&f, "forwardingType");
        let immediate = if kind.is_empty() {
            forward_enabled
        } else {
            kind.eq_ignore_ascii_case("Immediate")
        };
        // An empty unanswered object is Teams' default: voicemail after 20 seconds.
        let u_empty = u.is_empty();
        Redirection {
            forward_enabled,
            immediate,
            forward: Target::of(
                TargetType::parse(&text(&f, "targetType")),
                &text(&f, "target"),
            ),
            forward_delay: secs(&f, "delaySeconds").unwrap_or(0),
            unanswered_enabled: flag(&u, "isEnabled").unwrap_or(u_empty),
            unanswered: if u_empty {
                Target::Voicemail
            } else {
                Target::of(
                    TargetType::parse(&text(&u, "targetType")),
                    &text(&u, "target"),
                )
            },
            ring_for: secs(&u, "delaySeconds").unwrap_or(DEFAULT_RING_FOR),
            safe_forward: flag(&u, "safeForward").unwrap_or(false),
            group_in_order: text(&g, "callOrder").eq_ignore_ascii_case("inOrder"),
            group: g
                .get("targets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            raw,
        }
    }
}

/// The voicemail settings (`electedSettings`, the `vm*` fields).
#[derive(Debug, Clone, PartialEq)]
pub struct Voicemail {
    pub enabled: bool,
    /// One of [`ANSWER_RULES`] (or what Teams sent).
    pub answer_rule: String,
    /// The greeting language, `en-US`.
    pub language: String,
    /// The text-to-speech greeting; empty for the default greeting.
    pub greeting: String,
    pub oof_greeting: String,
    /// Play the out-of-office greeting all the time.
    pub oof_always: bool,
    /// Play it while Outlook automatic replies are on.
    pub oof_with_auto_replies: bool,
    /// A transfer target is set (the two "transfer" answer rules need one).
    pub has_transfer_target: bool,
    raw: Map<String, Value>,
}

impl Voicemail {
    fn from_raw(raw: Map<String, Value>) -> Voicemail {
        let text = |k: &str| {
            raw.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag = |k: &str| raw.get(k).and_then(Value::as_bool).unwrap_or(false);
        Voicemail {
            enabled: flag("vmEnabled"),
            answer_rule: text("vmCallAnswerRule"),
            language: text("vmAudioLang"),
            greeting: text("vmDefaultGreetingPromptOverwrite"),
            oof_greeting: text("vmDefaultOofGreetingPromptOverwrite"),
            oof_always: flag("vmUseOof"),
            oof_with_auto_replies: flag("vmUseAutoRepliesForOof"),
            has_transfer_target: raw
                .get("vmTransferTarget")
                .is_some_and(|t| t.as_object().is_some_and(|o| !o.is_empty())),
            raw,
        }
    }
}

/// What a delegate may do for me.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    MakeCalls,
    ReceiveCalls,
    ManageSettings,
}

impl Permission {
    pub const ALL: [Permission; 3] = [
        Permission::MakeCalls,
        Permission::ReceiveCalls,
        Permission::ManageSettings,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Permission::MakeCalls => "makeCalls",
            Permission::ReceiveCalls => "receiveCalls",
            Permission::ManageSettings => "manageSettings",
        }
    }

    pub fn from_wire(s: &str) -> Option<Permission> {
        Permission::ALL.into_iter().find(|p| p.wire() == s)
    }
}

/// One delegate (or delegator).
#[derive(Debug, Clone, PartialEq)]
pub struct Delegate {
    pub mri: String,
    pub active: bool,
    pub make_calls: bool,
    pub receive_calls: bool,
    pub manage_settings: bool,
    allowed: Map<String, Value>,
}

impl Delegate {
    fn from_json(v: &Value) -> Option<Delegate> {
        let mri = v.get("userMri")?.as_str()?.to_owned();
        let allowed = v
            .get("allowedActions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let can = |p: Permission| {
            allowed
                .get(p.wire())
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Some(Delegate {
            mri,
            active: v.get("isActive").and_then(Value::as_bool).unwrap_or(true),
            make_calls: can(Permission::MakeCalls),
            receive_calls: can(Permission::ReceiveCalls),
            manage_settings: can(Permission::ManageSettings),
            allowed,
        })
    }

    pub fn allows(&self, p: Permission) -> bool {
        match p {
            Permission::MakeCalls => self.make_calls,
            Permission::ReceiveCalls => self.receive_calls,
            Permission::ManageSettings => self.manage_settings,
        }
    }
}

/// Everything Settings › Calls shows from Teams.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceSettings {
    pub redirection: Redirection,
    /// `None` when Teams sent no voicemail settings.
    pub voicemail: Option<Voicemail>,
    pub delegates: Vec<Delegate>,
    /// The people I am a delegate for.
    pub delegators: Vec<Delegate>,
    /// A Teams Phone license (`isEvEnabled`), when the answer says.
    pub ev_enabled: Option<bool>,
}

impl VoiceSettings {
    /// Every MRI the settings name (targets, the call group, delegates), once each, for names.
    pub fn people(&self) -> Vec<String> {
        let r = &self.redirection;
        let mut out: Vec<String> = Vec::new();
        let mut add = |s: &str| {
            if matches!(who(s), Who::Mri(_)) && !out.iter().any(|o| o == s) {
                out.push(s.to_owned());
            }
        };
        if let Target::Person(p) = &r.forward {
            add(p);
        }
        if let Target::Person(p) = &r.unanswered {
            add(p);
        }
        for g in &r.group {
            add(g);
        }
        for d in self.delegates.iter().chain(&self.delegators) {
            add(&d.mri);
        }
        out
    }
}

/// The read: `POST {mt}/beta/users/useraggregatesettings` for the voice settings.
pub fn read_request(middle_tier: &str) -> PlannedRequest {
    PlannedRequest {
        endpoint: Endpoint::SettingsGetAggregate,
        method: Method::POST,
        url: format!("{middle_tier}/beta/users/useraggregatesettings"),
        body: Some(json!({ "voiceAdminSettings": true })),
    }
}

/// Parses the aggregate answer (`voiceAdminSettings.value`), or a `voicesettings` answer (the
/// object itself). An answer without any voice settings is an error.
pub fn parse(body: &Value) -> Result<VoiceSettings> {
    let v = match body.get("voiceAdminSettings") {
        Some(a) => a.get("value").unwrap_or(a),
        None => body,
    };
    let Some(o) = v.as_object() else {
        return Err(Error::Protocol("no voice settings in the answer".into()));
    };
    let known = [
        "callRedirectionSettings",
        "electedSettings",
        "delegationSettings",
    ];
    if !known.iter().any(|k| o.contains_key(*k)) {
        let why = o
            .get("resultCode")
            .and_then(Value::as_str)
            .map(|c| format!("voice settings answered {c}"))
            .unwrap_or_else(|| "no voice settings in the answer".into());
        return Err(Error::Protocol(why));
    }
    let redirection = Redirection::from_raw(
        o.get("callRedirectionSettings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    );
    let voicemail = o
        .get("electedSettings")
        .and_then(Value::as_object)
        .cloned()
        .map(Voicemail::from_raw);
    let list = |p: &str| -> Vec<Delegate> {
        o.get("delegationSettings")
            .and_then(|d| d.pointer(p))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Delegate::from_json)
            .collect()
    };
    Ok(VoiceSettings {
        redirection,
        voicemail,
        delegates: list("/userDelegates/delegates"),
        delegators: list("/userDelegators/delegators"),
        ev_enabled: o.get("isEvEnabled").and_then(Value::as_bool),
    })
}

impl Client {
    /// My call answering rules, call group, delegates and voicemail settings.
    pub async fn call_settings(&self) -> Result<VoiceSettings> {
        let r = read_request(&self.middle_tier().await);
        let v = self
            .json(r.endpoint, r.method, &r.url, r.body.as_ref())
            .await?;
        parse(&v)
    }
}

/// One change in Settings › Calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Calls ring me (forwarding and also ring off).
    Ring,
    /// Forward every call at once.
    ForwardTo(Target),
    /// While calls ring me, also ring someone ([`Target::Nobody`]: no one).
    AlsoRing(Target),
    /// Seconds before the also-ring target rings.
    AlsoRingDelay(u32),
    /// Where an unanswered call goes ([`Target::Nobody`]: nowhere, it keeps ringing).
    Unanswered(Target),
    /// Seconds before a call counts as unanswered.
    RingFor(u32),
    /// Ring the call group in order (else everyone at once).
    GroupInOrder(bool),
    GroupAdd(String),
    GroupRemove(String),
    /// `vmCallAnswerRule`.
    AnswerRule(String),
    /// `vmAudioLang`.
    GreetingLanguage(String),
    /// The text-to-speech greeting; empty for the default greeting.
    Greeting(String),
    OofGreeting(String),
    OofAlways(bool),
    OofWithAutoReplies(bool),
    DelegateAdd(String),
    DelegateRemove(String),
    DelegateAllows(String, Permission, bool),
}

impl Change {
    /// The setting's name for the log.
    pub fn name(&self) -> &'static str {
        match self {
            Change::Ring => "ring-me",
            Change::ForwardTo(_) => "forward-to",
            Change::AlsoRing(_) => "also-ring",
            Change::AlsoRingDelay(_) => "also-ring-delay",
            Change::Unanswered(_) => "unanswered",
            Change::RingFor(_) => "ring-for",
            Change::GroupInOrder(_) => "group-order",
            Change::GroupAdd(_) => "group-add",
            Change::GroupRemove(_) => "group-remove",
            Change::AnswerRule(_) => "voicemail-answer-rule",
            Change::GreetingLanguage(_) => "greeting-language",
            Change::Greeting(_) => "greeting",
            Change::OofGreeting(_) => "oof-greeting",
            Change::OofAlways(_) => "oof-always",
            Change::OofWithAutoReplies(_) => "oof-with-auto-replies",
            Change::DelegateAdd(_) => "delegate-add",
            Change::DelegateRemove(_) => "delegate-remove",
            Change::DelegateAllows(..) => "delegate-permission",
        }
    }

    /// What the change is set to, safe for the log (people and numbers masked, greeting texts
    /// as their length only).
    pub fn log_value(&self) -> String {
        let target = |t: &Target| match t {
            Target::Person(p) => format!("person {}", mask(p)),
            t => t.slug().to_owned(),
        };
        match self {
            Change::Ring => String::new(),
            Change::ForwardTo(t) | Change::AlsoRing(t) | Change::Unanswered(t) => target(t),
            Change::AlsoRingDelay(n) | Change::RingFor(n) => format!("{n}s"),
            Change::GroupInOrder(b) | Change::OofAlways(b) | Change::OofWithAutoReplies(b) => {
                b.to_string()
            }
            Change::GroupAdd(p)
            | Change::GroupRemove(p)
            | Change::DelegateAdd(p)
            | Change::DelegateRemove(p) => mask(p),
            Change::AnswerRule(s) | Change::GreetingLanguage(s) => s.clone(),
            Change::Greeting(s) | Change::OofGreeting(s) => format!("{} chars", s.chars().count()),
            Change::DelegateAllows(p, perm, on) => format!("{} {}={on}", mask(p), perm.wire()),
        }
    }

    /// A name or email typed for a person that still has to be looked up.
    pub fn person_query(&self) -> Option<&str> {
        let q = |s: &str| matches!(who(s), Who::Query(_));
        match self {
            Change::ForwardTo(Target::Person(p))
            | Change::AlsoRing(Target::Person(p))
            | Change::Unanswered(Target::Person(p))
            | Change::GroupAdd(p)
            | Change::DelegateAdd(p)
                if q(p) =>
            {
                Some(p.as_str())
            }
            _ => None,
        }
    }

    /// The change with its looked-up person (`mri`) in place of the typed text.
    pub fn with_person(self, mri: &str) -> Change {
        let p = || Target::Person(mri.to_owned());
        match self {
            Change::ForwardTo(Target::Person(_)) => Change::ForwardTo(p()),
            Change::AlsoRing(Target::Person(_)) => Change::AlsoRing(p()),
            Change::Unanswered(Target::Person(_)) => Change::Unanswered(p()),
            Change::GroupAdd(_) => Change::GroupAdd(mri.to_owned()),
            Change::DelegateAdd(_) => Change::DelegateAdd(mri.to_owned()),
            other => other,
        }
    }
}

/// A person or number for a rule, or why not.
fn person(text: &str) -> std::result::Result<String, String> {
    match who(text) {
        Who::Mri(m) => Ok(m),
        Who::Number(n) => Ok(n),
        Who::Empty => Err("Type a name, an email address or a phone number.".into()),
        Who::Query(q) => Err(format!("“{q}” was not looked up yet.")),
    }
}

fn obj<'a>(o: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = o
        .entry(key.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    v.as_object_mut().expect("just made an object")
}

/// Sets `targetType` and `target` of a rule; `DoNothing` leaves the type out.
fn set_target(rule: &mut Map<String, Value>, t: &Target) -> std::result::Result<(), String> {
    match t {
        Target::Nobody => {
            rule.remove("targetType");
            rule.insert("target".into(), Value::Null);
        }
        Target::Person(p) => {
            let p = person(p)?;
            rule.insert("targetType".into(), json!(TargetType::SingleTarget.wire()));
            rule.insert("target".into(), json!(p));
        }
        t => {
            rule.insert("targetType".into(), json!(t.wire_type().wire()));
            rule.insert("target".into(), Value::Null);
        }
    }
    Ok(())
}

fn type_of(rule: &Map<String, Value>) -> TargetType {
    TargetType::parse(
        rule.get("targetType")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )
}

fn flag(rule: &Map<String, Value>, key: &str) -> bool {
    rule.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn secs(rule: &Map<String, Value>, key: &str) -> u64 {
    rule.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// The rules the web client checks before it saves a redirection (else it refuses to send).
pub fn check(o: &Map<String, Value>) -> std::result::Result<(), String> {
    let empty = Map::new();
    let f = o
        .get("callForwardingSettings")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let u = o
        .get("unansweredCallSettings")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let has_target = |r: &Map<String, Value>| {
        r.get("target")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty())
    };
    // Forwarding to delegates needs the unanswered rule fully on (with a target that is not
    // the delegates) or fully off.
    let delegates_ok = || {
        let (on, safe, t) = (flag(u, "isEnabled"), flag(u, "safeForward"), type_of(u));
        let fully_on = on && safe && !matches!(t, TargetType::DoNothing | TargetType::MyDelegates);
        let fully_off = !on && !safe && t == TargetType::DoNothing;
        if fully_on || fully_off {
            Ok(())
        } else {
            Err("Calls for your delegates need the unanswered rule set with them.".to_owned())
        }
    };
    if flag(f, "isEnabled") {
        let t = type_of(f);
        if t == TargetType::DoNothing {
            return Err("Pick where your calls go.".into());
        }
        let immediate = f
            .get("forwardingType")
            .and_then(Value::as_str)
            .is_some_and(|k| k.eq_ignore_ascii_case("Immediate"));
        if immediate {
            if secs(f, "delaySeconds") != 0 {
                return Err("Forwarded calls can't wait before they forward.".into());
            }
            if flag(u, "isEnabled") && t != TargetType::MyDelegates {
                return Err("Forwarded calls can't also have an unanswered rule.".into());
            }
        } else if t == TargetType::Voicemail {
            return Err("Voicemail can't ring at the same time as you.".into());
        }
        if t == TargetType::SingleTarget && !has_target(f) {
            return Err("Pick the person or number your calls go to.".into());
        }
        if t == TargetType::MyDelegates {
            delegates_ok()?;
        }
    }
    if flag(u, "isEnabled") {
        let t = type_of(u);
        if t == TargetType::DoNothing {
            return Err("Pick where unanswered calls go.".into());
        }
        if t == TargetType::SingleTarget && !has_target(u) {
            return Err("Pick the person or number unanswered calls go to.".into());
        }
        if t == TargetType::Voicemail && secs(u, "delaySeconds") == 0 {
            return Err("Calls must ring a while before they go to voicemail.".into());
        }
    }
    Ok(())
}

/// The request that makes `change`, built on `s` (the settings as last read), or why not, in
/// words for the page. `me` is my MRI.
pub fn plan(
    middle_tier: &str,
    me: &str,
    s: &VoiceSettings,
    change: &Change,
) -> std::result::Result<PlannedRequest, String> {
    let base = format!("{middle_tier}/beta/usersettings/{me}");
    match change {
        Change::Ring
        | Change::ForwardTo(_)
        | Change::AlsoRing(_)
        | Change::AlsoRingDelay(_)
        | Change::Unanswered(_)
        | Change::RingFor(_)
        | Change::GroupInOrder(_)
        | Change::GroupAdd(_)
        | Change::GroupRemove(_) => {
            let body = redirection_body(&s.redirection, change)?;
            Ok(PlannedRequest {
                endpoint: Endpoint::CallSettingsSetRedirection,
                method: Method::POST,
                url: format!("{base}/callredirectionsettings"),
                body: Some(body),
            })
        }
        Change::AnswerRule(_)
        | Change::GreetingLanguage(_)
        | Change::Greeting(_)
        | Change::OofGreeting(_)
        | Change::OofAlways(_)
        | Change::OofWithAutoReplies(_) => {
            let vm = s.voicemail.as_ref().ok_or_else(|| {
                "Teams did not send your voicemail settings, so they can't change here.".to_owned()
            })?;
            Ok(PlannedRequest {
                endpoint: Endpoint::CallSettingsSetVoicemail,
                method: Method::POST,
                url: format!("{base}/voicemailsettings"),
                body: Some(voicemail_body(vm, change)?),
            })
        }
        Change::DelegateAdd(p) => {
            let mri = match who(p) {
                Who::Mri(m) => m,
                Who::Number(_) => return Err("A delegate is a person, not a phone number.".into()),
                _ => person(p)?,
            };
            if mri.eq_ignore_ascii_case(me) {
                return Err("You can't be your own delegate.".into());
            }
            if s.delegates.iter().any(|d| d.mri.eq_ignore_ascii_case(&mri)) {
                return Err("This person is already your delegate.".into());
            }
            Ok(PlannedRequest {
                endpoint: Endpoint::CallSettingsAddDelegate,
                method: Method::POST,
                url: format!("{base}/delegate"),
                body: Some(json!({
                    "userMri": mri,
                    "isActive": true,
                    "allowedActions": {"makeCalls": true, "receiveCalls": true, "manageSettings": false},
                })),
            })
        }
        Change::DelegateRemove(mri) => {
            if !s.delegates.iter().any(|d| &d.mri == mri) {
                return Err("This person is not your delegate.".into());
            }
            Ok(PlannedRequest {
                endpoint: Endpoint::CallSettingsRemoveDelegate,
                method: Method::DELETE,
                url: format!("{base}/delegate/{mri}"),
                body: None,
            })
        }
        Change::DelegateAllows(mri, perm, on) => {
            let d = s
                .delegates
                .iter()
                .find(|d| &d.mri == mri)
                .ok_or_else(|| "This person is not your delegate.".to_owned())?;
            let mut allowed = d.allowed.clone();
            for p in Permission::ALL {
                allowed
                    .entry(p.wire().to_owned())
                    .or_insert(json!(d.allows(p)));
            }
            allowed.insert(perm.wire().into(), json!(on));
            Ok(PlannedRequest {
                endpoint: Endpoint::CallSettingsUpdateDelegate,
                method: Method::PATCH,
                url: format!("{base}/delegate/{mri}"),
                body: Some(json!({"isActive": d.active, "allowedActions": allowed})),
            })
        }
    }
}

/// The whole redirection object with `change` made, checked like the web client checks it.
fn redirection_body(r: &Redirection, change: &Change) -> std::result::Result<Value, String> {
    let mut o = r.raw.clone();
    o.remove("__typename");
    for k in [
        "callForwardingSettings",
        "unansweredCallSettings",
        "callGroupDetails",
        "favoriteTargets",
    ] {
        obj(&mut o, k).remove("__typename");
    }
    if r.raw
        .get("unansweredCallSettings")
        .is_none_or(|u| u.as_object().is_none_or(Map::is_empty))
    {
        // Teams' default rule, written out.
        let u = obj(&mut o, "unansweredCallSettings");
        u.insert("isEnabled".into(), json!(true));
        u.insert("targetType".into(), json!("Voicemail"));
        u.insert("target".into(), Value::Null);
        u.insert("delaySeconds".into(), json!(DEFAULT_RING_FOR));
        u.insert("safeForward".into(), json!(false));
    }
    match change {
        Change::Ring | Change::AlsoRing(Target::Nobody) => {
            let f = obj(&mut o, "callForwardingSettings");
            f.insert("isEnabled".into(), json!(false));
            f.insert("forwardingType".into(), json!("Simultaneous"));
            f.insert("delaySeconds".into(), json!(0));
            set_target(f, &Target::Nobody)?;
            // Forwarding had switched the unanswered rule off: back on, unless it was "do nothing".
            let u = obj(&mut o, "unansweredCallSettings");
            if !flag(u, "isEnabled") && type_of(u) != TargetType::DoNothing {
                u.insert("isEnabled".into(), json!(true));
            }
        }
        Change::ForwardTo(t) => {
            if *t == Target::Nobody {
                return redirection_body(r, &Change::Ring);
            }
            let f = obj(&mut o, "callForwardingSettings");
            f.insert("isEnabled".into(), json!(true));
            f.insert("forwardingType".into(), json!("Immediate"));
            f.insert("delaySeconds".into(), json!(0));
            set_target(f, t)?;
            if *t != Target::Delegates {
                obj(&mut o, "unansweredCallSettings").insert("isEnabled".into(), json!(false));
            }
        }
        Change::AlsoRing(t) => {
            if *t == Target::Voicemail {
                return Err("Voicemail can't ring at the same time as you.".into());
            }
            let was_also = r.forward_enabled && !r.immediate;
            let f = obj(&mut o, "callForwardingSettings");
            f.insert("isEnabled".into(), json!(true));
            f.insert("forwardingType".into(), json!("Simultaneous"));
            if !was_also {
                f.insert("delaySeconds".into(), json!(0));
            }
            set_target(f, t)?;
            let u = obj(&mut o, "unansweredCallSettings");
            if !flag(u, "isEnabled") && type_of(u) != TargetType::DoNothing {
                u.insert("isEnabled".into(), json!(true));
            }
        }
        Change::AlsoRingDelay(n) => {
            if !(r.forward_enabled && !r.immediate) {
                return Err("Pick who also rings first.".into());
            }
            obj(&mut o, "callForwardingSettings").insert("delaySeconds".into(), json!(n));
        }
        Change::Unanswered(t) => {
            if !r.unanswered_applies() {
                return Err(
                    "Your calls are forwarded, so none go unanswered here. Let calls ring you first."
                        .into(),
                );
            }
            let u = obj(&mut o, "unansweredCallSettings");
            if *t == Target::Nobody {
                u.insert("isEnabled".into(), json!(false));
                u.insert("safeForward".into(), json!(false));
            } else {
                u.insert("isEnabled".into(), json!(true));
                if secs(u, "delaySeconds") == 0 {
                    u.insert("delaySeconds".into(), json!(DEFAULT_RING_FOR));
                }
            }
            set_target(u, t)?;
        }
        Change::RingFor(n) => {
            if *n == 0 {
                return Err("Calls must ring a while before they go anywhere else.".into());
            }
            obj(&mut o, "unansweredCallSettings").insert("delaySeconds".into(), json!(n));
        }
        Change::GroupInOrder(in_order) => {
            let n = r.group.len();
            if *in_order && !(IN_ORDER_MIN..=IN_ORDER_MAX).contains(&n) {
                return Err(format!(
                    "Ringing in order takes {IN_ORDER_MIN} to {IN_ORDER_MAX} people."
                ));
            }
            obj(&mut o, "callGroupDetails")
                .insert("callOrder".into(), json!(order_wire(*in_order)));
        }
        Change::GroupAdd(p) => {
            let p = person(p)?;
            if r.group.iter().any(|g| g.eq_ignore_ascii_case(&p)) {
                return Err("This person is already in your call group.".into());
            }
            if r.group.len() >= MAX_GROUP {
                return Err(format!("A call group holds at most {MAX_GROUP} people."));
            }
            let mut targets = r.group.clone();
            targets.push(p);
            set_group(&mut o, r, targets);
        }
        Change::GroupRemove(p) => {
            if !r.group.contains(p) {
                return Err("This person is not in your call group.".into());
            }
            let targets = r.group.iter().filter(|g| *g != p).cloned().collect();
            set_group(&mut o, r, targets);
        }
        _ => unreachable!("not a redirection change"),
    }
    // Delegates answering calls need the unanswered rule fully on or fully off.
    let forward_to_delegates = {
        let f = obj(&mut o, "callForwardingSettings");
        flag(f, "isEnabled") && type_of(f) == TargetType::MyDelegates
    };
    if forward_to_delegates {
        let u = obj(&mut o, "unansweredCallSettings");
        let on = flag(u, "isEnabled")
            && !matches!(type_of(u), TargetType::DoNothing | TargetType::MyDelegates);
        u.insert("isEnabled".into(), json!(on));
        u.insert("safeForward".into(), json!(on));
        if !on {
            u.remove("targetType");
            u.insert("target".into(), Value::Null);
        }
    }
    // A `DoNothing` type is left out, as the web client sends it.
    for k in ["callForwardingSettings", "unansweredCallSettings"] {
        let rule = obj(&mut o, k);
        if rule
            .get("targetType")
            .and_then(Value::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("DoNothing"))
        {
            rule.remove("targetType");
        }
    }
    check(&o)?;
    Ok(Value::Object(o))
}

fn order_wire(in_order: bool) -> &'static str {
    if in_order { "inOrder" } else { "simultaneous" }
}

/// The group's new members; a group that no longer fits ringing in order rings everyone at once.
fn set_group(o: &mut Map<String, Value>, r: &Redirection, targets: Vec<String>) {
    let in_order = r.group_in_order && (IN_ORDER_MIN..=IN_ORDER_MAX).contains(&targets.len());
    let g = obj(o, "callGroupDetails");
    g.insert("targets".into(), json!(targets));
    if r.group_in_order != in_order || !g.contains_key("callOrder") {
        g.insert("callOrder".into(), json!(order_wire(in_order)));
    }
    g.entry("delaySeconds".to_owned()).or_insert(json!(0));
}

/// The `vm*` fields with `change` made.
fn voicemail_body(vm: &Voicemail, change: &Change) -> std::result::Result<Value, String> {
    let mut o: Map<String, Value> = vm
        .raw
        .iter()
        .filter(|(k, _)| k.starts_with("vm"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let (key, value) = match change {
        Change::AnswerRule(rule) => {
            let Some(rule) = ANSWER_RULES.iter().find(|r| r.eq_ignore_ascii_case(rule)) else {
                return Err(format!("“{rule}” is not a voicemail answer Teams knows."));
            };
            if rule.contains("Transfer") && !vm.has_transfer_target {
                return Err(
                    "Letting callers transfer needs a transfer number, which is set in Teams."
                        .into(),
                );
            }
            o.insert("vmEnabled".into(), json!(true));
            ("vmCallAnswerRule", json!(rule))
        }
        Change::GreetingLanguage(code) => {
            let Some(code) = language_code(code) else {
                return Err(format!("“{code}” is not a language code such as en-US."));
            };
            ("vmAudioLang", json!(code))
        }
        Change::Greeting(text) => ("vmDefaultGreetingPromptOverwrite", json!(text.trim())),
        Change::OofGreeting(text) => ("vmDefaultOofGreetingPromptOverwrite", json!(text.trim())),
        Change::OofAlways(on) => ("vmUseOof", json!(on)),
        Change::OofWithAutoReplies(on) => ("vmUseAutoRepliesForOof", json!(on)),
        _ => unreachable!("not a voicemail change"),
    };
    o.insert(key.into(), value);
    Ok(Value::Object(o))
}

/// `ar-eg` → `ar-EG`, the form the web client writes; `None` for anything else than
/// `xx-YY` (two or three letters, two letters).
pub fn language_code(code: &str) -> Option<String> {
    let (lang, region) = code.trim().split_once('-')?;
    let letters = |s: &str, n: std::ops::RangeInclusive<usize>| {
        n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())
    };
    (letters(lang, 2..=3) && letters(region, 2..=2)).then(|| {
        format!(
            "{}-{}",
            lang.to_ascii_lowercase(),
            region.to_ascii_uppercase()
        )
    })
}

#[cfg(test)]
mod tests;
