//! "Make a test call" (Settings > Devices): a call with Teams' echo bot, which plays a prompt,
//! records the caller and plays it back, then hangs up.
//!
//! Ported from rusty-teams (MIT; `signaling.rs` `echo_bot_add_body`, `ensure_echo_bot_thread`,
//! `callee_gate.rs` `EchoWatch`), verified live there (`ROADMAP.md` "Test call (Echo bot)",
//! `scripts/call-echo-e2e.mjs`):
//! 1. the conversation is placed ringing nobody, in the `UserInitiatedTestCall` scenario with no
//!    dial-out ([`test_call_body`]); the media server answers it;
//! 2. once the call runs, the bot is added on the conversation's `addParticipantAndModality`
//!    link, naming the 1:1 chat with it as `groupChat` ([`echo_bot_request`]); that chat is
//!    found under one of its two ids ([`echo_bot_threads`]) or created ([`echo_chat_body`]);
//! 3. the call ends when the bot leaves the roster ([`EchoWatch`]).
//!
//! The bot is `28:cf28171e-…` (rusty-teams' proven one); `docs/research/calls.md` once named
//! `8:echo123`, the Skype echo service, which is not it. UNVERIFIED live in IronTeams.

use super::call_ops::add_participant_request;
use super::{CallSession, bodies};
use crate::types::Links;
use crate::{Modality, Result, SdpBlob};
use serde_json::{Value, json};

/// Teams' echo bot.
pub const ECHO_BOT_MRI: &str = "28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0";

/// The conversation of a test call: rings nobody (`participants.to` empty, no dial-out) in Teams'
/// `UserInitiatedTestCall` scenario.
pub fn test_call_body(s: &CallSession, offer: &SdpBlob, modalities: &[Modality]) -> Value {
    let mut b = bodies::place_call_body(s, &[], None, offer, modalities);
    b["conversationRequest"]["scenario"] = json!("UserInitiatedTestCall");
    b["conversationRequest"]["suppressDialout"] = json!(true);
    b
}

/// `POST addParticipantAndModality` (the conversation's link, else under `controller`): the echo
/// bot into the running test call, with the 1:1 chat with it (`thread`). As rusty-teams sends it,
/// without a display name.
pub fn echo_bot_request(
    s: &CallSession,
    links: &Links,
    controller: &str,
    thread: &str,
) -> (String, Value) {
    let (url, mut body) =
        add_participant_request(s, links, controller, ECHO_BOT_MRI, "", Some(thread));
    if let Some(to) = body["participants"]["to"][0].as_object_mut() {
        to.remove("displayName");
    }
    (url, body)
}

/// The two ids the 1:1 chat of `me` (an `8:orgid:` MRI) with the echo bot can have, ours first.
/// `None` for any other kind of account.
pub fn echo_bot_threads(me: &str) -> Option<[String; 2]> {
    let oid = me.strip_prefix("8:orgid:")?;
    let bot = ECHO_BOT_MRI.trim_start_matches("28:");
    Some([
        format!("19:{oid}_{bot}@unq.gbl.spaces"),
        format!("19:{bot}_{oid}@unq.gbl.spaces"),
    ])
}

/// `POST <chat service>/v1/threads`: the 1:1 chat of `me` with the echo bot, as a unique-roster
/// chat (creating it again finds the same chat).
pub fn echo_chat_body(me: &str) -> Value {
    json!({
        "members": [{"id": me, "role": "Admin"}, {"id": ECHO_BOT_MRI, "role": "Admin"}],
        "properties": {
            "threadType": "chat",
            "fixedRoster": true,
            "uniquerosterthread": true,
            "chatFilesIndexId": "2",
        },
    })
}

/// Whether the echo bot left the call: true once a roster that had it has it no more.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EchoWatch {
    seen: bool,
}

impl EchoWatch {
    /// Reads the roster's MRIs; true when the bot was seen before and is not among them.
    pub fn bot_left<'a>(&mut self, mris: impl IntoIterator<Item = &'a str>) -> bool {
        if mris.into_iter().any(|m| m == ECHO_BOT_MRI) {
            self.seen = true;
            return false;
        }
        self.seen
    }

    /// Whether the bot was in the call at some point (it is a test call).
    pub fn seen(&self) -> bool {
        self.seen
    }
}

impl super::NgcClient {
    /// Places a test call ([`test_call_body`]). The media answer comes later on the
    /// `call/acceptance` or `call/mediaAnswer` callback, as for a placed call.
    pub async fn place_test_call(
        &self,
        s: &CallSession,
        offer: &SdpBlob,
        modalities: &[Modality],
    ) -> Result<bodies::Conversation> {
        let body = test_call_body(s, offer, modalities);
        let r = self
            .post(
                "place_test_call",
                s,
                &self.endpoints.conversation_service_url,
                &body,
            )
            .await?;
        bodies::parse_conversation(&r.body, r.location.as_deref())
    }

    /// Adds the echo bot to the running test call ([`echo_bot_request`]).
    pub async fn add_echo_bot(
        &self,
        s: &CallSession,
        links: &Links,
        controller: &str,
        thread: &str,
    ) -> Result<()> {
        let (url, body) = echo_bot_request(s, links, controller, thread);
        self.post("add_echo_bot", s, &url, &body).await.map(drop)
    }
}
