//! "Status back to automatic when you act": the pure rules, shared by the desktop app and the MCP
//! server (two processes, the same decision).
//!
//! A status the user set by hand to Be right back or Appear away says "I am not here". When the
//! user then sends a message, takes or places a call or joins a meeting, they are here, so the
//! status is reset (the same reset as the status menu's "Reset status": Teams then shows
//! Available, In a call, In a meeting or Out of office by itself). Busy, Do not disturb and
//! Appear offline are never touched, and neither is an automatic status.
//!
//! The service has no "hand-set" flag in a presence read, so it is told apart the way
//! [`crate::presence`] readers already do: Be right back is only ever set by hand, and "Appear
//! away" is availability `Away` with the activity `Away` (an idle Away has the activity
//! `Inactive`).

/// A status the user set by hand that says they are away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandSet {
    BeRightBack,
    AppearAway,
}

impl HandSet {
    /// The availability the service takes when this status is set again.
    pub fn availability(self) -> &'static str {
        match self {
            HandSet::BeRightBack => "BeRightBack",
            HandSet::AppearAway => "Away",
        }
    }

    /// The status in words, as the status menu names it.
    pub fn label(self) -> &'static str {
        match self {
            HandSet::BeRightBack => "Be right back",
            HandSet::AppearAway => "Appear away",
        }
    }

    /// The status from the availability the service takes (`BeRightBack`, `Away`).
    pub fn from_availability(availability: &str) -> Option<HandSet> {
        match availability {
            "BeRightBack" => Some(HandSet::BeRightBack),
            "Away" => Some(HandSet::AppearAway),
            _ => None,
        }
    }
}

/// Whether my presence, as the service shows it (`availability`, `activity`), is a hand-set
/// Be right back or Appear away.
pub fn hand_set(availability: &str, activity: &str) -> Option<HandSet> {
    match availability.strip_suffix("Idle").unwrap_or(availability) {
        "BeRightBack" => Some(HandSet::BeRightBack),
        "Away" if activity == "Away" => Some(HandSet::AppearAway),
        _ => None,
    }
}

/// What the user did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A new message or a reply sent from the app, in a chat or a channel.
    SendMessage,
    /// A message sent through the MCP `send_draft` (only a message draft, never a reaction, pin
    /// or presence draft).
    McpSend,
    AnswerCall,
    PlaceCall,
    JoinMeeting,
    /// A reaction: not an action that brings the user back.
    React,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::SendMessage => "send message",
            Action::McpSend => "send message (mcp)",
            Action::AnswerCall => "answer call",
            Action::PlaceCall => "place call",
            Action::JoinMeeting => "join meeting",
            Action::React => "reaction",
        }
    }

    fn brings_back(self) -> bool {
        !matches!(self, Action::React)
    }
}

/// Why the status stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The action does not count (a reaction).
    ActionDoesNotCount,
    /// Busy, Do not disturb, Appear offline, Available or an automatic status.
    NotAwayByHand,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Reason::ActionDoesNotCount => "the action does not count",
            Reason::NotAwayByHand => "the status is not a hand-set Be right back or Appear away",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Clear the hand-set status; it was this one.
    Reset(HandSet),
    Leave(Reason),
}

/// What to do with my status when `action` happens, given my presence as the service shows it.
pub fn decide(availability: &str, activity: &str, action: Action) -> Decision {
    if !action.brings_back() {
        return Decision::Leave(Reason::ActionDoesNotCount);
    }
    match hand_set(availability, activity) {
        Some(status) => Decision::Reset(status),
        None => Decision::Leave(Reason::NotAwayByHand),
    }
}

/// The result of "Undo": the status to set again, or nothing when it has run out meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restore {
    /// Set the status again, ending at this time (ms) or never.
    Set(Option<i64>),
    /// It had an end that is past: nothing to bring back.
    Expired,
}

/// Undo puts the previous hand-set status back with its previous end (`until_ms`, `None` for
/// never); one whose end passed meanwhile is not brought back.
pub fn restore(until_ms: Option<i64>, now_ms: i64) -> Restore {
    match until_ms {
        Some(end) if end <= now_ms => Restore::Expired,
        other => Restore::Set(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTIONS: [Action; 5] = [
        Action::SendMessage,
        Action::McpSend,
        Action::AnswerCall,
        Action::PlaceCall,
        Action::JoinMeeting,
    ];

    #[test]
    fn a_hand_set_be_right_back_is_reset_by_every_action_that_counts() {
        for a in ACTIONS {
            assert_eq!(
                decide("BeRightBack", "BeRightBack", a),
                Decision::Reset(HandSet::BeRightBack),
                "{a:?}"
            );
        }
    }

    #[test]
    fn a_hand_set_appear_away_is_reset_by_every_action_that_counts() {
        for a in ACTIONS {
            assert_eq!(
                decide("Away", "Away", a),
                Decision::Reset(HandSet::AppearAway),
                "{a:?}"
            );
        }
    }

    #[test]
    fn busy_do_not_disturb_offline_and_automatic_statuses_stay() {
        let stays = [
            ("Busy", ""),
            ("BusyIdle", ""),
            ("DoNotDisturb", ""),
            ("Offline", "OffWork"),
            ("Available", ""),
            ("AvailableIdle", ""),
            ("PresenceUnknown", ""),
            ("", ""),
            // Away because the user went idle, not because they chose it.
            ("Away", "Inactive"),
            ("Away", ""),
        ];
        for (availability, activity) in stays {
            for a in ACTIONS {
                assert_eq!(
                    decide(availability, activity, a),
                    Decision::Leave(Reason::NotAwayByHand),
                    "{availability}/{activity} {a:?}"
                );
            }
        }
    }

    #[test]
    fn a_reaction_leaves_even_a_hand_set_status() {
        assert_eq!(
            decide("BeRightBack", "BeRightBack", Action::React),
            Decision::Leave(Reason::ActionDoesNotCount)
        );
        assert_eq!(
            decide("Away", "Away", Action::React),
            Decision::Leave(Reason::ActionDoesNotCount)
        );
    }

    #[test]
    fn the_idle_variant_of_be_right_back_is_still_be_right_back() {
        assert_eq!(hand_set("BeRightBackIdle", ""), Some(HandSet::BeRightBack));
    }

    #[test]
    fn undo_restores_a_status_with_no_end_or_an_end_ahead() {
        assert_eq!(restore(None, 1_000), Restore::Set(None));
        assert_eq!(restore(Some(2_000), 1_000), Restore::Set(Some(2_000)));
    }

    #[test]
    fn undo_does_not_restore_a_status_that_ran_out() {
        assert_eq!(restore(Some(1_000), 1_000), Restore::Expired);
        assert_eq!(restore(Some(500), 1_000), Restore::Expired);
    }

    #[test]
    fn a_status_comes_back_from_its_availability() {
        assert_eq!(
            HandSet::from_availability("BeRightBack"),
            Some(HandSet::BeRightBack)
        );
        assert_eq!(
            HandSet::from_availability("Away"),
            Some(HandSet::AppearAway)
        );
        assert_eq!(HandSet::from_availability("Busy"), None);
        assert_eq!(HandSet::BeRightBack.label(), "Be right back");
        assert_eq!(HandSet::AppearAway.availability(), "Away");
    }
}
