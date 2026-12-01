//! Adding a person to a 1:1 call, as Teams does it: the call becomes a group call with a group
//! chat of its own, instead of everyone ending up in the 1:1 chat's call (seen live 2026-12-01).
//!
//! The invite box's pick in a call of a 1:1 chat first creates a new group chat with everyone in
//! the call and the added person (the engine's [`GroupChatMaker`]), then rings the person with
//! that chat's thread (`addParticipantAndModality` with `groupChat`, see
//! `calling::signaling::call_ops`). From then on the call is the group chat's: the window's title
//! and Chat, and the chat headers' live-call strips ([`CallManager::moved_from`]). Adding more
//! people names the same thread ([`CallModel::group_thread`]). When the chat cannot be created the
//! person is added to the 1:1 call as before, and the log says so. Meetings keep their own path.
//! UNVERIFIED live: that the service ties the call to the new chat.

use super::*;
use std::future::Future;
use std::pin::Pin;

/// A group chat being created: its id and title once made.
pub type NewGroupChat = Pin<Box<dyn Future<Output = anyhow::Result<(String, String)>> + Send>>;

/// Creates a group chat with these people (MRIs, without us) ([`CallManager::set_group_chats`]).
pub(super) type GroupChatMaker = Arc<dyn Fn(Vec<String>) -> NewGroupChat + Send + Sync>;

/// A 1:1 chat's id (`19:<oid>_<oid>@unq.gbl.spaces`).
pub fn is_one_on_one_chat(id: &str) -> bool {
    id.starts_with("19:") && id.ends_with("@unq.gbl.spaces")
}

/// The other person of the 1:1 chat `chat` (an MRI), when `me` is one of its two people.
#[cfg(any(test, feature = "calls"))]
fn one_on_one_peer(chat: &str, me: &str) -> Option<String> {
    let pair = chat.strip_prefix("19:")?.strip_suffix("@unq.gbl.spaces")?;
    let (a, b) = pair.split_once('_')?;
    let mine = me.strip_prefix("8:orgid:")?;
    let other = if a.eq_ignore_ascii_case(mine) {
        b
    } else if b.eq_ignore_ascii_case(mine) {
        a
    } else {
        return None;
    };
    Some(format!("8:orgid:{other}"))
}

impl CallModel {
    /// The group chat an add names (`addParticipantAndModality`): the chat of a call that is a
    /// group chat's (escalated, or rung from a group chat). `None` for a 1:1 chat's call and for
    /// a meeting (which keeps its own path).
    pub(super) fn group_thread(&self) -> Option<String> {
        #[cfg(any(test, feature = "calls"))]
        if matches!(self.kind, CallKind::Direct { .. })
            && self.chat_id.starts_with("19:")
            && !is_one_on_one_chat(&self.chat_id)
            && !is_meeting_chat(&self.chat_id)
        {
            return Some(self.chat_id.clone());
        }
        None
    }

    /// Who the new group chat holds when adding `adding` (an MRI) to a running call of a 1:1
    /// chat: everyone else in the call (the roster without us, bots and the lobby; the 1:1 chat's
    /// other person while the roster names nobody) and `adding`. `None` when the add needs no new
    /// chat (a group or meeting call), or the call's people are not known. `me`: our MRI.
    pub(super) fn group_chat_members(&self, adding: &str, me: &str) -> Option<Vec<String>> {
        #[cfg(any(test, feature = "calls"))]
        {
            let one_on_one = self.chat_id.is_empty() || is_one_on_one_chat(&self.chat_id);
            if !self.phase.active() || !matches!(self.kind, CallKind::Direct { .. }) || !one_on_one
            {
                return None;
            }
            let mut members: Vec<String> = Vec::new();
            for p in &self.roster {
                if !p.me && !p.lobby && !p.is_bot() && !p.mri.is_empty() && p.mri != me {
                    // One person can be in the call on two devices.
                    if !members.contains(&p.mri) {
                        members.push(p.mri.clone());
                    }
                }
            }
            if members.is_empty() {
                members.extend(one_on_one_peer(&self.chat_id, me));
            }
            if members.is_empty() {
                return None;
            }
            if !members.iter().any(|m| m == adding) {
                members.push(adding.to_owned());
            }
            // A group chat needs two people besides us.
            (members.len() >= 2).then_some(members)
        }
        #[cfg(not(any(test, feature = "calls")))]
        {
            let _ = (adding, me);
            None
        }
    }

    /// The call of the 1:1 chat `from` is now the group chat `chat`'s (named `title`): the
    /// window's title and Chat, and the strips of both chats follow. False when the call ended
    /// or is another call by now.
    pub(super) fn escalated(&mut self, from: &str, chat: &str, title: &str) -> bool {
        #[cfg(any(test, feature = "calls"))]
        if self.phase.active()
            && self.chat_id == from
            && matches!(self.kind, CallKind::Direct { .. })
        {
            self.former_chat = std::mem::replace(&mut self.chat_id, chat.to_owned());
            self.kind = CallKind::Direct {
                peer_name: title.to_owned(),
                chat_id: chat.to_owned(),
            };
            return true;
        }
        let _ = (from, chat, title);
        false
    }
}

impl CallManager {
    /// How a group chat is created for a 1:1 call that becomes a group call (the engine's: the
    /// chat service, and the chat list). Without one, adds go to the 1:1 call as before.
    pub fn set_group_chats(
        &self,
        make: impl Fn(Vec<String>) -> NewGroupChat + Send + Sync + 'static,
    ) {
        *self.shared.group_chats.lock().unwrap() = Some(Arc::new(make));
    }

    /// Our running call was escalated away from the 1:1 chat `chat` (it is a group chat's call
    /// now), so that chat's header must not offer it.
    pub fn moved_from(&self, chat: &str) -> bool {
        let m = self.shared.model.lock().unwrap();
        m.phase.active() && !chat.is_empty() && m.former_chat == chat
    }

    /// The invite box's pick (`mri`): "Calling …" shows at once; in a call of a 1:1 chat the
    /// group chat is created first (the returned rest, which waits on the network), else the
    /// person is rung now. `me`: our MRI.
    pub(in super::super) fn invite(&self, mri: &str, me: &str) -> Option<Rest> {
        let (control, members, from) = {
            let mut m = self.shared.model.lock().unwrap();
            let members = m.group_chat_members(mri, me);
            (m.invite(mri, Instant::now()), members, m.chat_id.clone())
        };
        self.shared.push();
        let control = control?;
        let make = self.shared.group_chats.lock().unwrap().clone();
        let (Some(members), Some(make)) = (members, make) else {
            self.shared.control(control);
            return None;
        };
        let manager = self.clone();
        in_order::rest(async move {
            let control = match make(members).await {
                Ok((chat, title)) => {
                    let moved = manager
                        .shared
                        .model
                        .lock()
                        .unwrap()
                        .escalated(&from, &chat, &title);
                    // The call ended (or another one runs) while the chat was being created.
                    if !moved {
                        return Ok(());
                    }
                    tracing::info!(%chat, "1:1 call escalated: its group chat is created, adding with it");
                    manager.shared.push();
                    match control {
                        Control::AddPerson { mri, name, .. } => Control::AddPerson {
                            mri,
                            name,
                            thread: Some(chat),
                        },
                        other => other,
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        "no group chat for the 1:1 call ({err:#}); adding the person to the 1:1 call instead"
                    );
                    control
                }
            };
            manager.shared.control(control);
            Ok(())
        })
    }
}
