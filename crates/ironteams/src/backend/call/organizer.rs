//! The organizer and presenter controls of a meeting as the call window asks for them: mute
//! someone or everyone, remove someone, deny a person in the lobby, spotlight, lower hands, lock,
//! roles and End meeting. The live driver turns each into a request
//! (`calling::signaling::organizer`); the result shows through the roster.
//!
//! Who may: a presenter or an organizer mutes, removes, denies, spotlights and lowers hands; only
//! an organizer (or co-organizer) locks the meeting, changes roles and ends it for everyone, as in
//! Teams.

/// What the call window's organizer controls ask (`mod-*` commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moderate {
    /// The tile menu's "Mute participant" (an MRI).
    Mute(String),
    /// The People panel's "Mute all": everyone else in the call.
    MuteAll,
    /// "Remove from meeting".
    Remove(String),
    /// The lobby row's "Deny".
    Deny(String),
    /// "Spotlight for everyone".
    Spotlight(String),
    /// "Stop spotlighting".
    StopSpotlight(String),
    /// "Lower hand" on someone else's tile.
    LowerHand(String),
    /// "Lower all hands".
    LowerAllHands,
    /// Mute all's "Don't allow attendees to unmute": the meeting option `AttendeeRestrictions`
    /// with the mic off, the camera as it was (rusty-teams writes it, live there).
    NoUnmute,
    /// "Lock the meeting" (`true`) or "Unlock the meeting".
    Lock(bool),
    /// The Leave menu's "End meeting".
    EndForAll,
    /// "Make a presenter" / "Make an attendee" (`false`).
    Role { mri: String, presenter: bool },
}

impl Moderate {
    /// A `CallStore.command(name, argument)` whose name starts with `mod-`.
    pub fn parse(name: &str, arg: &str) -> Option<Moderate> {
        let mri = || (!arg.is_empty()).then(|| arg.to_owned());
        Some(match name {
            "mod-mute" => Moderate::Mute(mri()?),
            "mod-mute-all" => Moderate::MuteAll,
            "mod-remove" => Moderate::Remove(mri()?),
            "mod-deny" => Moderate::Deny(mri()?),
            "mod-spotlight" => Moderate::Spotlight(mri()?),
            "mod-stop-spotlight" => Moderate::StopSpotlight(mri()?),
            "mod-lower-hand" => Moderate::LowerHand(mri()?),
            "mod-lower-hands" => Moderate::LowerAllHands,
            "mod-no-unmute" => Moderate::NoUnmute,
            "mod-lock" => Moderate::Lock(arg == "on"),
            "mod-end" => Moderate::EndForAll,
            "mod-presenter" => Moderate::Role {
                mri: mri()?,
                presenter: true,
            },
            "mod-attendee" => Moderate::Role {
                mri: mri()?,
                presenter: false,
            },
            _ => return None,
        })
    }

    /// The person it is about, if one.
    pub fn target(&self) -> Option<&str> {
        match self {
            Moderate::Mute(m)
            | Moderate::Remove(m)
            | Moderate::Deny(m)
            | Moderate::Spotlight(m)
            | Moderate::StopSpotlight(m)
            | Moderate::LowerHand(m)
            | Moderate::Role { mri: m, .. } => Some(m),
            Moderate::MuteAll
            | Moderate::LowerAllHands
            | Moderate::NoUnmute
            | Moderate::Lock(_)
            | Moderate::EndForAll => None,
        }
    }

    /// Its name in the log.
    pub fn action(&self) -> &'static str {
        match self {
            Moderate::Mute(_) => "mute",
            Moderate::MuteAll => "mute_all",
            Moderate::Remove(_) => "remove",
            Moderate::Deny(_) => "deny",
            Moderate::Spotlight(_) => "spotlight",
            Moderate::StopSpotlight(_) => "stop_spotlight",
            Moderate::LowerHand(_) => "lower_hand",
            Moderate::LowerAllHands => "lower_all_hands",
            Moderate::NoUnmute => "no_unmute",
            Moderate::Lock(true) => "lock",
            Moderate::Lock(false) => "unlock",
            Moderate::EndForAll => "end_for_all",
            Moderate::Role {
                presenter: true, ..
            } => "make_presenter",
            Moderate::Role {
                presenter: false, ..
            } => "make_attendee",
        }
    }

    /// Only an organizer may (not a presenter).
    pub fn organizer_only(&self) -> bool {
        matches!(
            self,
            Moderate::Lock(_) | Moderate::EndForAll | Moderate::Role { .. } | Moderate::NoUnmute
        )
    }

    /// Whether we may, with our role in the meeting (`organizer`, `presenter`, `attendee` or
    /// empty when the roster names none).
    pub fn allowed(&self, role: &str) -> bool {
        match role {
            "organizer" => true,
            "presenter" => !self.organizer_only(),
            _ => false,
        }
    }

    /// The call's error when the service refused it (`name`: the person it is about).
    pub fn failed(&self, name: &str) -> String {
        match self {
            Moderate::Mute(_) => format!("Couldn't mute {name}."),
            Moderate::MuteAll => "Couldn't mute everyone.".into(),
            Moderate::Remove(_) => format!("Couldn't remove {name} from the meeting."),
            Moderate::Deny(_) => format!("Couldn't deny {name} entry."),
            Moderate::Spotlight(_) => format!("Couldn't spotlight {name}."),
            Moderate::StopSpotlight(_) => format!("Couldn't stop spotlighting {name}."),
            Moderate::LowerHand(_) => format!("Couldn't lower {name}'s hand."),
            Moderate::LowerAllHands => "Couldn't lower all hands.".into(),
            Moderate::NoUnmute => "Couldn't stop attendees from unmuting.".into(),
            Moderate::Lock(true) => "Couldn't lock the meeting.".into(),
            Moderate::Lock(false) => "Couldn't unlock the meeting.".into(),
            Moderate::EndForAll => "Couldn't end the meeting for everyone.".into(),
            Moderate::Role {
                presenter: true, ..
            } => format!("Couldn't make {name} a presenter."),
            Moderate::Role {
                presenter: false, ..
            } => format!("Couldn't make {name} an attendee."),
        }
    }
}

/// What the call says when the service's `removeParticipantFailure` callback refused a Remove or
/// Deny it had taken (the callback names nobody).
pub const REMOVE_FAILED: &str = "Teams couldn't remove that person from the meeting.";

/// What the ended screen says after our End meeting.
pub const YOU_ENDED_MEETING: &str = "You ended the meeting for everyone.";

/// A person's MRI shortened for the log: its type prefix and the last six characters of its id
/// (`8:orgid:…0000c3`), so a log line tells people apart without naming them.
pub fn short_id(mri: &str) -> String {
    let (kind, id) = mri.rsplit_once(':').unwrap_or(("", mri));
    let n = id.chars().count();
    let tail: String = id.chars().skip(n.saturating_sub(6)).collect();
    let tail = if n > 6 { format!("…{tail}") } else { tail };
    if kind.is_empty() {
        tail
    } else {
        format!("{kind}:{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADA: &str = "8:orgid:00000000-0000-0000-0000-0000000000a2";

    #[test]
    fn each_command_names_its_action_and_person() {
        let cases = [
            ("mod-mute", ADA, Moderate::Mute(ADA.into())),
            ("mod-mute-all", "", Moderate::MuteAll),
            ("mod-remove", ADA, Moderate::Remove(ADA.into())),
            ("mod-deny", ADA, Moderate::Deny(ADA.into())),
            ("mod-spotlight", ADA, Moderate::Spotlight(ADA.into())),
            (
                "mod-stop-spotlight",
                ADA,
                Moderate::StopSpotlight(ADA.into()),
            ),
            ("mod-lower-hand", ADA, Moderate::LowerHand(ADA.into())),
            ("mod-lower-hands", "", Moderate::LowerAllHands),
            ("mod-lock", "on", Moderate::Lock(true)),
            ("mod-lock", "off", Moderate::Lock(false)),
            ("mod-end", "", Moderate::EndForAll),
            ("mod-no-unmute", "", Moderate::NoUnmute),
            (
                "mod-presenter",
                ADA,
                Moderate::Role {
                    mri: ADA.into(),
                    presenter: true,
                },
            ),
            (
                "mod-attendee",
                ADA,
                Moderate::Role {
                    mri: ADA.into(),
                    presenter: false,
                },
            ),
        ];
        for (name, arg, want) in cases {
            assert_eq!(Moderate::parse(name, arg), Some(want), "{name}");
        }
        for name in [
            "mod-mute",
            "mod-remove",
            "mod-deny",
            "mod-spotlight",
            "mod-presenter",
        ] {
            assert_eq!(Moderate::parse(name, ""), None, "{name} needs a person");
        }
        assert_eq!(Moderate::parse("mod-other", ADA), None);
        assert_eq!(Moderate::Mute(ADA.into()).target(), Some(ADA));
        assert_eq!(Moderate::MuteAll.target(), None);
        assert_eq!(Moderate::Lock(false).action(), "unlock");
    }

    #[test]
    fn presenters_moderate_and_only_organizers_lock_end_and_change_roles() {
        let presenter_may = [
            Moderate::Mute(ADA.into()),
            Moderate::MuteAll,
            Moderate::Remove(ADA.into()),
            Moderate::Deny(ADA.into()),
            Moderate::Spotlight(ADA.into()),
            Moderate::StopSpotlight(ADA.into()),
            Moderate::LowerHand(ADA.into()),
            Moderate::LowerAllHands,
        ];
        for m in &presenter_may {
            assert!(m.allowed("organizer") && m.allowed("presenter"), "{m:?}");
            assert!(!m.allowed("attendee") && !m.allowed(""), "{m:?}");
        }
        let organizer_only = [
            Moderate::Lock(true),
            Moderate::EndForAll,
            Moderate::NoUnmute,
            Moderate::Role {
                mri: ADA.into(),
                presenter: true,
            },
        ];
        for m in &organizer_only {
            assert!(m.allowed("organizer"), "{m:?}");
            assert!(!m.allowed("presenter") && !m.allowed("attendee"), "{m:?}");
        }
    }

    #[test]
    fn a_log_line_shows_only_the_end_of_an_id() {
        assert_eq!(short_id(ADA), "8:orgid:…0000a2");
        assert_eq!(
            short_id("8:teamsvisitor:00000000000000000000000000000c01"),
            "8:teamsvisitor:…000c01"
        );
        assert_eq!(short_id("28:bot"), "28:bot");
        assert_eq!(short_id("abcdefgh"), "…cdefgh");
        assert_eq!(short_id(""), "");
    }

    #[test]
    fn a_refusal_says_what_did_not_happen_and_to_whom() {
        assert_eq!(
            Moderate::Remove(ADA.into()).failed("Ada"),
            "Couldn't remove Ada from the meeting."
        );
        assert_eq!(
            Moderate::Deny(ADA.into()).failed("Ada"),
            "Couldn't deny Ada entry."
        );
        assert_eq!(
            Moderate::EndForAll.failed(""),
            "Couldn't end the meeting for everyone."
        );
        assert_eq!(
            Moderate::NoUnmute.failed(""),
            "Couldn't stop attendees from unmuting."
        );
        assert_eq!(Moderate::NoUnmute.action(), "no_unmute");
        assert_eq!(Moderate::NoUnmute.target(), None);
    }
}
