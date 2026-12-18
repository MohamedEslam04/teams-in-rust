//! The user-action trail: one log line for each meaningful action the UI sends to the engine, so
//! a bug report shows what the user did right before a problem. Every command passes
//! [`Engine::dispatch`], which calls [`log`] first.
//!
//! Privacy: ids shortened, lengths and kinds only, never message text, names, file names,
//! search words or links. Typing, scrolling and per-keystroke commands are left out; the busy
//! ones among the grouped commands log at DEBUG.
//!
//! The crash trail (docs/designs/crash-reports.md): the top-level names ([`name`]) of the last
//! [`TRAIL_LEN`] commands logged at INFO, never their payload, kept in memory for crash reports
//! ([`recent`]). [`COMMANDS`] is the closed list of names a trail can hold; the Worker accepts
//! no other (`api/crash/codes.json`).

use super::{Cmd, call};
use std::collections::VecDeque;
use std::fmt::{self, Write};
use std::sync::{Mutex, PoisonError, TryLockError};

/// How many command names the crash trail keeps.
pub(crate) const TRAIL_LEN: usize = 20;

/// Every name a crash trail can hold: the commands [`describe`] can log at INFO, including those
/// of optional features, sorted.
pub(crate) const COMMANDS: &[&str] = &[
    "Activity",
    "AddFile",
    "Apps",
    "AttachFile",
    "AttachImage",
    "Calendar",
    "Call",
    "CallsPage",
    "Channels",
    "ClearAllCache",
    "ClearMediaCache",
    "Clip",
    "ComposerApps",
    "CopyLink",
    "Delete",
    "Dictation",
    "DirectCall",
    "DiscardSend",
    "Drive",
    "Edit",
    "Engage",
    "Find",
    "ForwardBegin",
    "ForwardSend",
    "Gif",
    "JumpNewest",
    "Lists",
    "MarkAllRead",
    "MarkChatUnread",
    "MarkUnread",
    "McpAccess",
    "Media",
    "OpenThread",
    "OpenUrl",
    "PasteImage",
    "People",
    "Pin",
    "QuickReply",
    "Quit",
    "React",
    "Remind",
    "Reply",
    "RetrySend",
    "SaveEdit",
    "Scheduled",
    "SelectChannel",
    "SelectChat",
    "Send",
    "SendLoop",
    "SetEnterSends",
    "Settings",
    "Speech",
    "Teams",
    "ToggleFavorite",
    "ToggleSave",
    "Undo",
    "Viewer",
    "Voice",
];

/// The last command names, oldest first.
struct Ring(Mutex<VecDeque<&'static str>>);

impl Ring {
    const fn new() -> Ring {
        Ring(Mutex::new(VecDeque::new()))
    }

    fn push(&self, name: &'static str) {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if names.len() >= TRAIL_LEN {
            names.pop_front();
        }
        names.push_back(name);
    }

    /// The names, oldest first; empty when another thread holds the lock (the panic hook must
    /// never wait).
    fn recent(&self) -> Vec<&'static str> {
        match self.0.try_lock() {
            Ok(names) => names.iter().copied().collect(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().iter().copied().collect(),
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }
}

static TRAIL: Ring = Ring::new();

/// Logs what the user did through `cmd`, if it is worth a line.
pub(super) fn log(cmd: &Cmd) {
    let Some((quiet, line)) = describe(cmd) else {
        return;
    };
    if quiet {
        tracing::debug!(target: "ironteams::user", "user: {line}");
    } else {
        tracing::info!(target: "ironteams::user", "user: {line}");
        remember(cmd, &TRAIL);
    }
}

/// Adds the name of a command logged at INFO to the trail; a name outside [`COMMANDS`] is left
/// out, so a trail never holds a name the Worker refuses.
fn remember(cmd: &Cmd, ring: &Ring) {
    let name = name(cmd);
    if COMMANDS.binary_search(&name).is_ok() {
        ring.push(name);
    }
}

/// The names of the last commands logged at INFO, oldest first, at most [`TRAIL_LEN`]. Never
/// blocks: empty while another thread adds one.
pub(crate) fn recent() -> Vec<&'static str> {
    TRAIL.recent()
}

/// The top-level name of a command, without its payload. No `_` arm: a new command needs a
/// decision here and, if [`describe`] logs it at INFO, in [`COMMANDS`].
pub(crate) fn name(cmd: &Cmd) -> &'static str {
    match cmd {
        Cmd::RetryLogin => "RetryLogin",
        Cmd::SelectChat(..) => "SelectChat",
        Cmd::SelectChannel(..) => "SelectChannel",
        Cmd::ToggleTeam(..) => "ToggleTeam",
        Cmd::ToggleFavorite(..) => "ToggleFavorite",
        Cmd::SetFilter(..) => "SetFilter",
        Cmd::Search(..) => "Search",
        Cmd::Send(..) => "Send",
        Cmd::QuickReply(..) => "QuickReply",
        Cmd::TypingTick => "TypingTick",
        Cmd::LoadOlder => "LoadOlder",
        Cmd::LoadNewer => "LoadNewer",
        Cmd::JumpNewest => "JumpNewest",
        Cmd::RowsShown(..) => "RowsShown",
        Cmd::React(..) => "React",
        Cmd::Reply(..) => "Reply",
        Cmd::CancelReply => "CancelReply",
        Cmd::Edit(..) => "Edit",
        Cmd::SaveEdit(..) => "SaveEdit",
        Cmd::Delete(..) => "Delete",
        Cmd::Undo(..) => "Undo",
        Cmd::OpenUrl(..) => "OpenUrl",
        Cmd::OpenLink(..) => "OpenLink",
        Cmd::OpenThread(..) => "OpenThread",
        Cmd::CloseThread => "CloseThread",
        Cmd::AttachImage => "AttachImage",
        Cmd::AttachFile => "AttachFile",
        Cmd::CopyLink(..) => "CopyLink",
        Cmd::ToggleSave(..) => "ToggleSave",
        Cmd::SetImportant(..) => "SetImportant",
        Cmd::SetUrgent(..) => "SetUrgent",
        Cmd::Scheduled(..) => "Scheduled",
        Cmd::Pin(..) => "Pin",
        Cmd::MarkUnread(..) => "MarkUnread",
        Cmd::ForwardBegin(..) => "ForwardBegin",
        Cmd::ForwardSearch(..) => "ForwardSearch",
        Cmd::ForwardToggle(..) => "ForwardToggle",
        Cmd::ForwardSend(..) => "ForwardSend",
        Cmd::ForwardCancel => "ForwardCancel",
        Cmd::SelectBegin(..) => "SelectBegin",
        Cmd::ToggleSelect(..) => "ToggleSelect",
        Cmd::SelectCancel => "SelectCancel",
        Cmd::AtBottom(..) => "AtBottom",
        Cmd::RetrySend(..) => "RetrySend",
        Cmd::DiscardSend(..) => "DiscardSend",
        Cmd::MarkChatUnread(..) => "MarkChatUnread",
        Cmd::MarkAllRead => "MarkAllRead",
        Cmd::Calendar(..) => "Calendar",
        Cmd::Activity(..) => "Activity",
        Cmd::Find(..) => "Find",
        Cmd::People(..) => "People",
        Cmd::Teams(..) => "Teams",
        Cmd::Settings(..) => "Settings",
        Cmd::Drive(..) => "Drive",
        Cmd::Viewer(..) => "Viewer",
        Cmd::Engage(..) => "Engage",
        Cmd::Gif(..) => "Gif",
        Cmd::Lists(..) => "Lists",
        Cmd::Channels(..) => "Channels",
        Cmd::Media(..) => "Media",
        Cmd::Apps(..) => "Apps",
        Cmd::Remind(..) => "Remind",
        Cmd::Waiting(..) => "Waiting",
        Cmd::Voice(..) => "Voice",
        Cmd::Speech(..) => "Speech",
        Cmd::Dictation(..) => "Dictation",
        Cmd::Clip(..) => "Clip",
        Cmd::SendLoop(..) => "SendLoop",
        Cmd::Call(..) => "Call",
        Cmd::MeetingOptions(..) => "MeetingOptions",
        Cmd::ComposerApps(..) => "ComposerApps",
        Cmd::SetEnterSends(..) => "SetEnterSends",
        Cmd::ClearMediaCache => "ClearMediaCache",
        Cmd::ClearAllCache => "ClearAllCache",
        Cmd::DraftEdited(..) => "DraftEdited",
        Cmd::ComposeTo(..) => "ComposeTo",
        Cmd::NoteEdited(..) => "NoteEdited",
        Cmd::McpAccess(..) => "McpAccess",
        Cmd::Quit(..) => "Quit",
        Cmd::InFlight => "InFlight",
        Cmd::EmojiUsed(..) => "EmojiUsed",
        Cmd::SetSkinTone(..) => "SetSkinTone",
        Cmd::PasteImage => "PasteImage",
        Cmd::AddFile(..) => "AddFile",
        Cmd::RemoveAttachment(..) => "RemoveAttachment",
        #[cfg(feature = "calls")]
        Cmd::DirectCall(..) => "DirectCall",
        #[cfg(feature = "calls")]
        Cmd::CallsPage(..) => "CallsPage",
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

    /// Commands [`describe`] logs at INFO.
    fn loud() -> Vec<Cmd> {
        let t = || "text".to_owned();
        vec![
            Cmd::SelectChat(t()),
            Cmd::SelectChannel(t(), t()),
            Cmd::Send(t(), t()),
            Cmd::QuickReply(t(), t()),
            Cmd::SendLoop(t()),
            Cmd::SaveEdit(t()),
            Cmd::React(t(), t()),
            Cmd::ForwardBegin(None),
            Cmd::ForwardSend(t()),
            Cmd::OpenUrl(t()),
            Cmd::AddFile("a.txt".into()),
            Cmd::SetEnterSends(true),
            Cmd::ToggleFavorite(t()),
            Cmd::Reply(t()),
            Cmd::Edit(t()),
            Cmd::Delete(t()),
            Cmd::Undo(1),
            Cmd::OpenThread(t()),
            Cmd::AttachImage,
            Cmd::AttachFile,
            Cmd::PasteImage,
            Cmd::CopyLink(t()),
            Cmd::ToggleSave(t()),
            Cmd::Pin(t()),
            Cmd::MarkUnread(t()),
            Cmd::MarkChatUnread(t()),
            Cmd::MarkAllRead,
            Cmd::RetrySend(t()),
            Cmd::DiscardSend(t()),
            Cmd::JumpNewest,
            Cmd::ClearMediaCache,
            Cmd::ClearAllCache,
            Cmd::Calendar(crate::backend::CalCmd::Peek(t())),
        ]
    }

    /// Commands [`describe`] leaves out or logs at DEBUG.
    fn not_loud() -> Vec<Cmd> {
        vec![
            Cmd::DraftEdited("secret".into()),
            Cmd::TypingTick,
            Cmd::Search("words".into()),
            Cmd::SetFilter("words".into()),
            Cmd::ToggleTeam(0),
            Cmd::EmojiUsed("smile".into()),
            Cmd::LoadOlder,
            Cmd::Find(crate::backend::FindCmd::Search("words".into())),
        ]
    }

    #[test]
    fn the_command_list_is_sorted_and_has_no_duplicates() {
        assert!(COMMANDS.windows(2).all(|w| w[0] < w[1]), "{COMMANDS:?}");
        assert!(COMMANDS.len() <= 100);
        for n in COMMANDS {
            assert!(n.chars().all(|c| c.is_ascii_alphanumeric()), "{n}");
        }
    }

    #[test]
    fn every_command_logged_at_info_is_in_the_list_and_enters_the_trail() {
        let ring = Ring::new();
        for cmd in loud() {
            let (quiet, _) = describe(&cmd).unwrap();
            assert!(!quiet, "{}", name(&cmd));
            assert!(COMMANDS.contains(&name(&cmd)), "{}", name(&cmd));
            remember(&cmd, &ring);
        }
        let want: Vec<&str> = loud()
            .iter()
            .map(name)
            .skip(loud().len() - TRAIL_LEN)
            .collect();
        assert_eq!(ring.recent(), want, "the newest names only, oldest first");
    }

    #[test]
    fn typing_searching_and_debug_commands_never_enter_the_trail() {
        for cmd in not_loud() {
            assert!(
                describe(&cmd).is_none_or(|(quiet, _)| quiet),
                "{}",
                name(&cmd)
            );
        }
    }

    #[test]
    fn the_trail_holds_names_only() {
        let ring = Ring::new();
        remember(&Cmd::Send("secret words".into(), "subject".into()), &ring);
        remember(&Cmd::SelectChat("19:abcdef@thread.v2".into()), &ring);
        assert_eq!(ring.recent(), ["Send", "SelectChat"]);
    }

    #[test]
    fn a_busy_trail_reads_as_empty_instead_of_waiting() {
        let ring = Ring::new();
        ring.push("Send");
        let held = ring.0.lock().unwrap();
        assert!(ring.recent().is_empty());
        drop(held);
        assert_eq!(ring.recent(), ["Send"]);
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
