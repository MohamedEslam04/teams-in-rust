//! The organizer and presenter controls of a live meeting: each [`Moderate`] becomes one request
//! of `calling::signaling::organizer`, and its effect comes back in the roster (a server mute, a
//! spotlight, the person gone). Each is logged at info with its action, the person's shortened id
//! and the service's status, never a name.

use super::*;
use crate::backend::call::{BOT_PREFIX, Moderate, YOU_ENDED_MEETING, short_id};
use calling::signaling::organizer::{Moderation, moderation_request};
use calling::signaling::roster::MeetingRole;
use teams_proto::meeting_options::MeetingRef;

impl Call {
    /// Carries out `m`. Returns true when the meeting was ended for everyone: the call is over
    /// (the ended screen already says so).
    pub(super) async fn moderate(&mut self, m: Moderate, sink: &EventSink) -> bool {
        if m == Moderate::NoUnmute {
            self.no_unmute(sink);
            return false;
        }
        let who = m.target().map(short_id).unwrap_or_default();
        let name = m
            .target()
            .map(|mri| self.person_name(mri))
            .unwrap_or_default();
        let Some(op) = moderation(&m, &self.roster, &self.s.me.mri) else {
            tracing::info!(action = m.action(), %who, "organizer action: nothing to do");
            return false;
        };
        let sent = match moderation_request(
            &self.s,
            &self.links,
            &self.controller,
            &mut self.controls,
            &op,
        ) {
            Ok(request) => self.ngc.moderate(&self.s, &request).await,
            Err(e) => Err(e),
        };
        match sent {
            Ok(status) => {
                tracing::info!(action = m.action(), %who, status, "organizer action");
                match m {
                    // The service's conversation update says so too (UNVERIFIED that it comes).
                    Moderate::Lock(on) => sink.send(Event::Locked(on)),
                    Moderate::EndForAll => {
                        sink.send(Event::Ended(YOU_ENDED_MEETING.into()));
                        return true;
                    }
                    _ => {}
                }
            }
            Err(e) => {
                // The status only: a refusal's body may echo the person's name.
                let status = match &e {
                    calling::Error::Status { status, .. } => *status,
                    _ => 0,
                };
                let why = if status == 0 {
                    e.to_string()
                } else {
                    String::new()
                };
                tracing::info!(action = m.action(), %who, status, %why, "organizer action refused");
                sink.send(Event::Error(m.failed(&name)));
            }
        }
        false
    }
}

impl Call {
    /// Mute all's "Don't allow attendees to unmute": the meeting option `AttendeeRestrictions`
    /// with the mic off and the camera as it was (read first, then the one change written), as
    /// rusty-teams writes it (live there). In the background: the options service is not the
    /// call's.
    fn no_unmute(&self, sink: &EventSink) {
        let Some(meeting) = self.meeting_ref.clone() else {
            tracing::info!(
                action = "no_unmute",
                "organizer action: no meeting options here"
            );
            sink.send(Event::Error(Moderate::NoUnmute.failed("")));
            return;
        };
        let (client, sink) = (self.hub.client.clone(), sink.clone());
        tokio::spawn(async move {
            match attendees_muted(&client, &meeting).await {
                Ok(()) => tracing::info!(action = "no_unmute", "organizer action"),
                Err(e) => {
                    // The status only: a refusal's body may name the meeting.
                    let status = match &e {
                        teams_proto::Error::Status { status, .. } => *status,
                        _ => 0,
                    };
                    tracing::info!(action = "no_unmute", status, "organizer action refused");
                    sink.send(Event::Error(Moderate::NoUnmute.failed("")));
                }
            }
        });
    }
}

/// Writes `meeting`'s attendee mic off, keeping the other options as they are.
async fn attendees_muted(client: &Client, meeting: &MeetingRef) -> teams_proto::Result<()> {
    let now = client.meeting_options(meeting).await?;
    let mut edited = now.clone();
    edited.attendee_mic = false;
    for change in now.changes(&edited) {
        client.set_meeting_option(meeting, &change).await?;
    }
    Ok(())
}

/// The request `m` needs, from what the roster shows: everyone else in the call for Mute all
/// (not the lobby, not a bot), the person's name for Remove and Deny, the `stateId` of the
/// spotlight or hand to withdraw. `None` when there is nothing to do (the hand is already down).
fn moderation(m: &Moderate, roster: &Roster, me: &str) -> Option<Moderation> {
    let person = |mri: &str| roster.get(mri);
    Some(match m {
        Moderate::Mute(mri) => Moderation::Mute(vec![mri.clone()]),
        Moderate::MuteAll => {
            let others: Vec<String> = roster
                .participants()
                .iter()
                .filter(|p| p.mri != me && p.presence == Presence::Connected)
                .filter(|p| !p.mri.starts_with(BOT_PREFIX))
                .map(|p| p.mri.clone())
                .collect();
            if others.is_empty() {
                return None;
            }
            Moderation::Mute(others)
        }
        Moderate::Remove(mri) | Moderate::Deny(mri) => Moderation::Remove {
            mri: mri.clone(),
            display_name: person(mri)
                .map(|p| p.display_name.clone())
                .unwrap_or_default(),
        },
        Moderate::Spotlight(mri) => Moderation::Spotlight(mri.clone()),
        Moderate::StopSpotlight(mri) => {
            Moderation::RemoveStates(vec![person(mri)?.spotlight.as_ref()?.state_id.clone()])
        }
        Moderate::LowerHand(mri) => {
            Moderation::RemoveStates(vec![person(mri)?.hand.as_ref()?.state_id.clone()])
        }
        Moderate::LowerAllHands => Moderation::LowerAllHands,
        // The meeting options service, not the conversation (`Call::no_unmute`).
        Moderate::NoUnmute => return None,
        Moderate::Lock(on) => Moderation::Lock(*on),
        Moderate::EndForAll => Moderation::EndForAll,
        Moderate::Role { mri, presenter } => Moderation::Role {
            mri: mri.clone(),
            role: if *presenter {
                MeetingRole::Presenter
            } else {
                MeetingRole::Attendee
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "8:orgid:me";
    const ADA: &str = "8:orgid:ada";
    const GUEST: &str = "8:teamsvisitor:guest";

    fn roster() -> Roster {
        let mut r = Roster::default();
        r.apply(&json!({"participants": {
            ME: {"state": "active", "version": 1, "meetingRole": "organizer",
                "details": {"displayName": "Me"}, "endpoints": {"e0": {"call": {}}}},
            ADA: {"state": "active", "version": 1, "details": {"displayName": "Ada"},
                "publishedStates": [
                    {"stateType": "spotlight", "stateId": "spot-1", "typeRank": 1},
                    {"stateType": "raiseHands", "stateId": "hand-1", "typeRank": 1}
                ],
                "endpoints": {"e1": {"call": {}}}},
            GUEST: {"state": "active", "version": 1, "details": {"displayName": "Guest"},
                "endpoints": {"e2": {"lobby": {}}}},
            "28:bot": {"state": "active", "version": 1, "endpoints": {"e3": {"call": {}}}}
        }}));
        r
    }

    #[test]
    fn mute_all_names_everyone_else_in_the_call() {
        assert_eq!(
            moderation(&Moderate::MuteAll, &roster(), ME),
            Some(Moderation::Mute(vec![ADA.into()])),
            "not us, the lobby or the bot"
        );
        let mut alone = Roster::default();
        alone.apply(
            &json!({"participants": {ME: {"state": "active", "version": 1,
            "endpoints": {"e0": {"call": {}}}}}}),
        );
        assert_eq!(moderation(&Moderate::MuteAll, &alone, ME), None);
    }

    #[test]
    fn deny_and_remove_name_the_person_as_the_roster_does() {
        assert_eq!(
            moderation(&Moderate::Deny(GUEST.into()), &roster(), ME),
            Some(Moderation::Remove {
                mri: GUEST.into(),
                display_name: "Guest".into()
            })
        );
    }

    #[test]
    fn a_spotlight_or_a_hand_is_withdrawn_by_the_state_id_the_roster_shows() {
        let r = roster();
        assert_eq!(
            moderation(&Moderate::StopSpotlight(ADA.into()), &r, ME),
            Some(Moderation::RemoveStates(vec!["spot-1".into()]))
        );
        assert_eq!(
            moderation(&Moderate::LowerHand(ADA.into()), &r, ME),
            Some(Moderation::RemoveStates(vec!["hand-1".into()]))
        );
        assert_eq!(moderation(&Moderate::LowerHand(ME.into()), &r, ME), None);
    }

    #[test]
    fn a_role_change_names_the_wire_role() {
        assert_eq!(
            moderation(
                &Moderate::Role {
                    mri: ADA.into(),
                    presenter: false
                },
                &roster(),
                ME
            ),
            Some(Moderation::Role {
                mri: ADA.into(),
                role: MeetingRole::Attendee
            })
        );
    }
}
