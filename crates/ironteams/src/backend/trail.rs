//! The user-action trail: one log line for each meaningful action the UI sends to the engine, so
//! a bug report shows what the user did right before a problem. Every command passes
//! [`Engine::dispatch`], which calls [`log`] first.
//!
//! Privacy: ids shortened, lengths and kinds only, never message text, names, file names,
//! search words or links. Typing, scrolling and per-keystroke commands are left out; the busy
//! ones among the grouped commands log at DEBUG.

use super::{Cmd, call};
use std::fmt::{self, Write};

/// Logs what the user did through `cmd`, if it is worth a line.
pub(super) fn log(cmd: &Cmd) {
    let Some((quiet, line)) = describe(cmd) else {
        return;
    };
    if quiet {
        tracing::debug!(target: "ironteams::user", "user: {line}");
    } else {
        tracing::info!(target: "ironteams::user", "user: {line}");
    }
}

/// `(quiet, line)` for an action worth logging; `quiet` ones go to DEBUG.
fn describe(cmd: &Cmd) -> Option<(bool, String)> {
    let loud = |s: String| Some((false, s));
    let quiet = |s: String| Some((true, s));
    match cmd {
        Cmd::SelectChat(id) => loud(format!("open chat conv={}", short_conv(id))),
        Cmd::SelectChannel(id, _) => loud(format!("open channel conv={}", short_conv(id))),
        Cmd::Send(text, subject) => loud(format!(
            "send message len={} subject={}",
            text.chars().count(),
            !subject.is_empty()
        )),
        Cmd::QuickReply(target, text) => loud(format!(
            "send quick reply conv={} len={}",
            short_conv(target),
            text.chars().count()
        )),
        Cmd::SendLoop(html) => loud(format!("send loop paragraph len={}", html.len())),
        Cmd::SaveEdit(text) => loud(format!("save edit len={}", text.chars().count())),
        Cmd::React(_, key) => loud(format!("react key={key}")),
        Cmd::ForwardBegin(_) => loud("forward begin".into()),
        Cmd::ForwardSend(_) => loud("forward send".into()),
        Cmd::OpenUrl(_) => loud("open link".into()),
        Cmd::AddFile(_) => loud("attach dropped file".into()),
        Cmd::ToggleTeam(_) => quiet("toggle team".into()),
        Cmd::EmojiUsed(_) => quiet("insert emoji".into()),
        Cmd::SetEnterSends(on) => loud(format!("set enter sends={on}")),
        Cmd::ToggleFavorite(_) => loud("toggle favorite".into()),
        Cmd::Reply(_) => loud("reply".into()),
        Cmd::Edit(_) => loud("edit message".into()),
        Cmd::Delete(_) => loud("delete message".into()),
        Cmd::Undo(_) => loud("undo".into()),
        Cmd::OpenThread(_) => loud("open thread".into()),
        Cmd::AttachImage => loud("attach image".into()),
        Cmd::AttachFile => loud("attach file".into()),
        Cmd::PasteImage => loud("paste image".into()),
        Cmd::CopyLink(_) => loud("copy link".into()),
        Cmd::ToggleSave(_) => loud("toggle save".into()),
        Cmd::Pin(_) => loud("pin".into()),
        Cmd::MarkUnread(_) => loud("mark message unread".into()),
        Cmd::MarkChatUnread(_) => loud("mark chat unread".into()),
        Cmd::MarkAllRead => loud("mark all read".into()),
        Cmd::RetrySend(_) => loud("retry failed send".into()),
        Cmd::DiscardSend(_) => loud("discard failed send".into()),
        Cmd::JumpNewest => loud("jump to newest".into()),
        Cmd::ClearMediaCache => loud("clear media cache".into()),
        Cmd::ClearAllCache => loud("clear all cached data".into()),
        Cmd::Quit(_) => loud("quit".into()),
        Cmd::Call(c) => Some(call_line(c)),
        #[cfg(feature = "calls")]
        Cmd::DirectCall(c) => Some(direct_call_line(c)),
        Cmd::Calendar(c) => group("calendar", c),
        Cmd::Activity(c) => group("activity", c),
        Cmd::Find(c) => group("find", c),
        Cmd::People(c) => group("people", c),
        Cmd::Teams(c) => group("teams", c),
        Cmd::Settings(c) => group("settings", c),
        Cmd::Drive(c) => group("files", c),
        Cmd::Viewer(c) => group("viewer", c),
        Cmd::Engage(c) => group("engage", c),
        Cmd::Gif(c) => group("gif", c),
        Cmd::Lists(c) => group("chat list", c),
        Cmd::Channels(c) => group("channel", c),
        Cmd::Media(c) => group("media", c),
        Cmd::Apps(c) => group("apps", c),
        Cmd::Remind(c) => group("reminders", c),
        Cmd::Voice(c) => group("voice message", c),
        Cmd::Speech(c) => group("speech", c),
        Cmd::Dictation(c) => group("dictation", c),
        Cmd::Clip(c) => group("video clip", c),
        Cmd::ComposerApps(c) => group("composer apps", c),
        Cmd::McpAccess(c) => group("ai access", c),
        Cmd::Scheduled(c) => group("scheduled", c),
        #[cfg(feature = "calls")]
        Cmd::CallsPage(c) => group("calls page", c),
        // Typing, scrolling, drafts, search boxes and the like: not actions worth a line.
        _ => None,
    }
}

/// The meeting call window: every command but the window-size one. Ids are shortened.
fn call_line(c: &call::CallCmd) -> (bool, String) {
    use call::CallCmd as C;
    let name = variant(c);
    let line = match c {
        C::JoinChat(id) | C::JoinOngoing(id) => format!("call {name} conv={}", short_conv(id)),
        C::PrejoinMic(on) | C::PrejoinAudio(on) | C::PrejoinCamera(on) => {
            format!("call {name} on={on}")
        }
        C::Captions(on) | C::Recording(on) | C::Transcription(on) | C::VideoPreview(on) => {
            format!("call {name} on={on}")
        }
        C::Invite(who) | C::Transfer(who) | C::Admit(who) | C::PersonCard(who) => {
            format!("call {name} who={}", short_who(who))
        }
        _ => format!("call {name}"),
    };
    (is_quiet(&name), line)
}

#[cfg(feature = "calls")]
fn direct_call_line(c: &super::DirectCallCmd) -> (bool, String) {
    use super::DirectCallCmd as C;
    let name = variant(c);
    let line = match c {
        C::DialChat(id) | C::DialVideo(id) | C::ShareScreen(id) => {
            format!("1:1 call {name} conv={}", short_conv(id))
        }
        C::DialPerson(who) => format!("1:1 call {name} who={}", short_who(who)),
        C::Accept { video } => format!("1:1 call {name} video={video}"),
        _ => format!("1:1 call {name}"),
    };
    (is_quiet(&name), line)
}

/// A grouped command: its group and the variant's name, no payload.
fn group(what: &str, c: &impl fmt::Debug) -> Option<(bool, String)> {
    let name = variant(c);
    Some((is_quiet(&name), format!("{what} {name}")))
}

/// Variants named for what they carry on every key press, scroll or refresh: DEBUG only.
fn is_quiet(name: &str) -> bool {
    const NOISY: &[&str] = &[
        "Query", "Search", "Suggest", "Seek", "Mention", "Redraw", "Refresh", "Load", "View",
        "Hover", "Filter", "Nav", "Select", "Sort", "Move", "Find",
    ];
    NOISY.iter().any(|n| name.contains(n))
}

/// The variant name of a derived `Debug` value, without its payload (which may be text): the
/// writer stops the formatting as soon as the name is out.
fn variant(c: &impl fmt::Debug) -> String {
    struct Head(String);
    impl Write for Head {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.push_str(s);
            if self.0.len() >= 40 {
                Err(fmt::Error)
            } else {
                Ok(())
            }
        }
    }
    let mut head = Head(String::new());
    let _ = write!(head, "{c:?}");
    head.0
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

/// A conversation id short enough for a log line: its first characters after the `19:` prefix.
fn short_conv(id: &str) -> String {
    id.strip_prefix("19:")
        .unwrap_or(id)
        .chars()
        .take(8)
        .collect()
}

/// A person's MRI, as the last six characters (`..15b1d8`).
fn short_who(mri: &str) -> String {
    let n = mri.chars().count();
    format!(
        "..{}",
        mri.chars().skip(n.saturating_sub(6)).collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_logs_its_length_and_never_its_text() {
        let (quiet, line) = describe(&Cmd::Send("secret words".into(), String::new())).unwrap();
        assert!(!quiet);
        assert_eq!(line, "send message len=12 subject=false");
    }

    #[test]
    fn a_chat_is_named_by_a_short_id() {
        let (_, line) = describe(&Cmd::SelectChat("19:abcdef0123456789@thread.v2".into())).unwrap();
        assert_eq!(line, "open chat conv=abcdef01");
    }

    #[test]
    fn an_undo_is_logged_without_its_number() {
        let (quiet, line) = describe(&Cmd::Undo(42)).unwrap();
        assert!(!quiet);
        assert_eq!(line, "undo");
    }

    #[test]
    fn typing_is_not_an_action() {
        assert!(describe(&Cmd::DraftEdited("hi".into())).is_none());
        assert!(describe(&Cmd::TypingTick).is_none());
    }

    #[test]
    fn a_grouped_command_logs_its_name_without_its_payload() {
        let (quiet, line) = describe(&Cmd::Calendar(crate::backend::CalCmd::Peek(
            "event-id".into(),
        )))
        .unwrap();
        assert_eq!(line, "calendar Peek");
        assert!(!quiet);
        let (quiet, _) =
            describe(&Cmd::Find(crate::backend::FindCmd::Search("words".into()))).unwrap();
        assert!(quiet);
    }
}
