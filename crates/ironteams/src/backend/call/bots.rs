//! Live captions, recording and transcription of a live call (More › Record and transcribe,
//! More › Language and speech): every one goes through Microsoft's recorder bot, which this
//! invites once and then commands (`calling::signaling::recorder`). The meeting's recording and
//! transcription state come back for everyone in conversation updates. A refusal by the service
//! is shown as the call's error banner, with the service's own words when it gives some.
//!
//! Caption text arrives on the media's data channel, not here: `live.rs` reads it
//! (docs/protocol-calls.md, "Caption text").
//!
//! The captions' languages (`caption_language.rs`): the meeting's spoken language goes with the
//! bot's invitation, and as a `setLanguage` command when the user picks one while the bot runs
//! the captions; a translation of our captions goes once the bot has a command URL. The bot's
//! roster entry says which spoken language runs ([`Event::CaptionLanguage`]).

use super::probe::{CallProbe, outcome as probe_outcome};
use super::{Control, Event, EventSink};
use calling::Links;
use calling::signaling::recorder::{
    BotStep, CommandContext, LanguageCommand, RecorderBot, RecorderCommand, RecorderFlow,
    RecordingState, chat_thread_id, command_body, language_command_body, new_correlation_id,
    recorder_bot, recording_file_name, refusal,
};
use calling::signaling::{CallSession, NgcClient};
use serde_json::{Value, json};

/// The recorder bot's side of one call.
pub(super) struct Bots {
    flow: RecorderFlow,
    bot: Option<RecorderBot>,
    state: RecordingState,
    /// The chat the bot is invited into.
    thread: Option<String>,
    /// A call that is no meeting (1:1) invites the bot with `addParticipant`.
    threadless: bool,
    /// The meeting's spoken language for the bot's invitation (empty: the service's default).
    spoken: String,
    /// Language commands waiting for the bot to listen, in the order asked.
    languages: Vec<LanguageCommand>,
    /// The spoken language the bot last said it runs, and one not yet told to the window.
    reported: Option<String>,
    report: Option<String>,
}

impl Bots {
    pub(super) fn new(thread: Option<String>, meeting: bool) -> Self {
        Bots {
            flow: RecorderFlow::default(),
            bot: None,
            state: RecordingState::default(),
            thread,
            threadless: !meeting,
            spoken: String::new(),
            languages: Vec::new(),
            reported: None,
            report: None,
        }
    }

    /// Queues a More command. False when `c` is none.
    pub(super) fn ask(&mut self, c: &Control) -> bool {
        let cmd = match c {
            Control::Captions(on) => RecorderCommand::Captions(*on),
            Control::Recording(on) => RecorderCommand::Recording(*on),
            Control::Transcription(on) => RecorderCommand::Transcription(*on),
            Control::CaptionLanguage { code, apply } => {
                self.spoken.clone_from(code);
                if *apply && !code.is_empty() {
                    self.queue(LanguageCommand::Meeting(code.clone()));
                }
                return true;
            }
            Control::CaptionTranslation(lang) => {
                self.queue(LanguageCommand::Subtitle(lang.clone()));
                return true;
            }
            _ => return false,
        };
        self.flow.request(cmd);
        true
    }

    /// A language command replaces a waiting one of its kind: only the latest choice goes.
    fn queue(&mut self, cmd: LanguageCommand) {
        let same = |a: &LanguageCommand| std::mem::discriminant(a) == std::mem::discriminant(&cmd);
        self.languages.retain(|a| !same(a));
        self.languages.push(cmd);
    }

    /// A roster delta or snapshot: where the bot is.
    pub(super) fn roster(&mut self, body: &Value) {
        match recorder_bot(body) {
            None => {}
            Some(None) => {
                self.bot = None;
                self.flow.bot_left();
            }
            Some(Some(b)) => {
                if b.spoken_language.is_some() && b.spoken_language != self.reported {
                    self.reported.clone_from(&b.spoken_language);
                    self.report.clone_from(&b.spoken_language);
                }
                self.bot = Some(b);
            }
        }
    }

    /// A conversation update: the meeting chat, and the recording and transcription state.
    pub(super) fn conversation(&mut self, body: &Value) -> Vec<Event> {
        if self.thread.is_none() {
            self.thread = chat_thread_id(body);
        }
        let change = self.state.apply(body);
        let mut out = Vec::new();
        out.extend(change.recording.map(Event::Recording));
        out.extend(change.transcription.map(Event::Transcribing));
        out
    }

    /// The bot's invitation was refused (`addParticipantFailure`).
    pub(super) fn bot_refused(&mut self, body: &Value) -> Vec<Event> {
        let why = refusal(body)
            .map(|r| r.text())
            .unwrap_or_else(|| "the service didn't let the recorder join".into());
        self.drop_all(&why)
    }

    fn drop_all(&mut self, why: &str) -> Vec<Event> {
        self.flow
            .bot_failed()
            .into_iter()
            .flat_map(|cmd| refused(cmd, why))
            .collect()
    }

    /// Sends whatever can go now: the bot's invitation, or commands once it has a command URL.
    /// The transcript probe, when on, hears of each step and its outcome (and the recorder token
    /// is minted on its own first, so its failure is told apart).
    pub(super) async fn step(
        &mut self,
        ngc: &NgcClient,
        s: &CallSession,
        links: &Links,
        controller: &str,
        sink: &EventSink,
        probe: Option<&CallProbe>,
    ) {
        if let Some(lang) = self.report.take() {
            sink.send(Event::CaptionLanguage(lang));
        }
        loop {
            match self.flow.next(self.bot.as_ref()) {
                BotStep::Wait => break,
                BotStep::AddBot => {
                    if let Some(p) = probe {
                        let minted = ngc.recorder_token().await;
                        p.event("bot_token", probe_outcome(&minted, json!({})));
                        p.event(
                            "bot_add_sent",
                            json!({
                                "has_thread": self.thread.is_some(),
                                "threadless": self.threadless,
                                "spoken_language": self.spoken,
                            }),
                        );
                    }
                    let added = match self.thread.clone() {
                        Some(t) => {
                            let added = ngc
                                .add_recorder_bot(
                                    s,
                                    links,
                                    controller,
                                    &t,
                                    self.threadless,
                                    &self.spoken,
                                )
                                .await;
                            if let Some(p) = probe {
                                p.event("bot_add_result", probe_outcome(&added, json!({})));
                            }
                            added.map_err(|e| reason(&e))
                        }
                        None => Err("this call has no chat for the recorder".to_owned()),
                    };
                    if let Err(why) = added {
                        tracing::warn!(%why, "recorder bot not invited");
                        for ev in self.drop_all(&why) {
                            sink.send(ev);
                        }
                        return;
                    }
                }
                BotStep::Send(url, cmd) => {
                    let now = chrono::Utc::now();
                    let timestamp = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    let file_name =
                        recording_file_name("", &now.format("%Y%m%d_%H%M%S").to_string());
                    let correlation_id = new_correlation_id();
                    let ctx = CommandContext {
                        timestamp: &timestamp,
                        meeting_title: "",
                        file_name: &file_name,
                        correlation_id: &correlation_id,
                        spoken_language: &self.spoken,
                    };
                    let body = command_body(cmd, s, &ctx);
                    let sent = ngc.recorder_command(s, &url, body).await;
                    if let Some(p) = probe {
                        let fields = json!({"command": format!("{cmd:?}")});
                        p.event("bot_command", probe_outcome(&sent, fields));
                    }
                    if let Err(e) = sent {
                        tracing::warn!(%e, ?cmd, "recorder command refused");
                        for ev in refused(cmd, &reason(&e)) {
                            sink.send(ev);
                        }
                    } else if let RecorderCommand::Captions(on) = cmd {
                        let published = ngc.set_caption_preference(s, links, controller, on).await;
                        if let Some(p) = probe {
                            let fields = json!({ "captions": on });
                            p.event("caption_preference", probe_outcome(&published, fields));
                        }
                        if let Err(e) = published {
                            tracing::warn!(%e, "caption preference not published");
                        }
                    }
                }
            }
        }
        let Some((url, ready)) = ready_languages(&mut self.languages, self.bot.as_ref()) else {
            return;
        };
        for cmd in ready {
            let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let body = language_command_body(&cmd, s, &timestamp);
            let sent = ngc.recorder_command(s, &url, body).await;
            if let Some(p) = probe {
                let fields = json!({"command": format!("{cmd:?}")});
                p.event("bot_language", probe_outcome(&sent, fields));
            }
            if let Err(e) = sent {
                tracing::warn!(%e, ?cmd, "captions language refused");
                sink.send(Event::Error(language_refused(&cmd, &reason(&e))));
            }
        }
    }
}

/// The waiting language commands that can go to `bot` now (taken out of `waiting`): a
/// translation once it has a command URL, the meeting's language once it also runs the captions.
fn ready_languages(
    waiting: &mut Vec<LanguageCommand>,
    bot: Option<&RecorderBot>,
) -> Option<(String, Vec<LanguageCommand>)> {
    let bot = bot?;
    let url = bot.command_url.clone()?;
    let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(waiting)
        .into_iter()
        .partition(|c| bot.captions || matches!(c, LanguageCommand::Subtitle(_)));
    *waiting = wait;
    (!ready.is_empty()).then_some((url, ready))
}

/// What the call window hears when a language command was refused for `why`.
fn language_refused(cmd: &LanguageCommand, why: &str) -> String {
    match cmd {
        LanguageCommand::Meeting(_) => format!("Couldn't change the spoken language: {why}"),
        LanguageCommand::Subtitle(Some(_)) => format!(
            "Couldn't translate your captions: {why}. Translated captions need Teams Premium."
        ),
        LanguageCommand::Subtitle(None) => format!("Couldn't turn off the translation: {why}"),
    }
}

/// What the call window hears when `cmd` was refused for `why`.
fn refused(cmd: RecorderCommand, why: &str) -> Vec<Event> {
    let what = match cmd {
        RecorderCommand::Captions(true) => "turn on live captions",
        RecorderCommand::Captions(false) => "turn off live captions",
        RecorderCommand::Recording(true) => "start recording",
        RecorderCommand::Recording(false) => "stop recording",
        RecorderCommand::Transcription(true) => "start transcription",
        RecorderCommand::Transcription(false) => "stop transcription",
    };
    let mut out = Vec::new();
    if cmd == RecorderCommand::Captions(true) {
        out.push(Event::Captions(false));
    }
    out.push(Event::Error(format!("Couldn't {what}: {why}")));
    out
}

/// The service's reason in an error answer, else its status.
fn reason(e: &calling::Error) -> String {
    match e {
        calling::Error::Status { status, body, .. } => serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| refusal(&v))
            .map(|r| r.text())
            .unwrap_or_else(|| format!("the service answered HTTP {status}")),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calling::signaling::recorder::RECORDER_BOT_MRI;
    use serde_json::json;

    #[test]
    fn a_refused_start_names_what_failed_and_turns_captions_back_off() {
        assert_eq!(
            refused(RecorderCommand::Captions(true), "no"),
            [
                Event::Captions(false),
                Event::Error("Couldn't turn on live captions: no".into())
            ]
        );
        assert_eq!(
            refused(RecorderCommand::Recording(true), "policy"),
            [Event::Error("Couldn't start recording: policy".into())]
        );
    }

    #[test]
    fn the_reason_is_the_services_own_words_when_it_gives_some() {
        let status = |body: &str| calling::Error::Status {
            op: "recorder_command",
            status: 403,
            body: body.into(),
        };
        assert_eq!(
            reason(&status(
                r#"{"code": 403, "subCode": 1, "phrase": "Disabled by policy"}"#
            )),
            "Disabled by policy (403/1)"
        );
        assert_eq!(reason(&status("")), "the service answered HTTP 403");
    }

    #[test]
    fn a_refused_invitation_reports_every_command_that_waited() {
        let mut b = Bots::new(Some("19:meeting_x@thread.v2".into()), true);
        assert!(b.ask(&Control::Recording(true)));
        assert!(b.ask(&Control::Captions(true)));
        assert!(!b.ask(&Control::Leave));
        assert_eq!(b.flow.next(None), BotStep::AddBot);
        let events = b.bot_refused(&json!({"code": 403, "phrase": "Not allowed"}));
        assert_eq!(
            events,
            [
                Event::Error("Couldn't start recording: Not allowed (403/0)".into()),
                Event::Captions(false),
                Event::Error("Couldn't turn on live captions: Not allowed (403/0)".into()),
            ]
        );
    }

    fn listening(captions: bool) -> RecorderBot {
        RecorderBot {
            command_url: Some("https://x.teams.microsoft.com/c".into()),
            captions,
            recording: false,
            spoken_language: None,
            transcript_initiator: None,
        }
    }

    #[test]
    fn a_picked_language_waits_for_the_captions_and_only_the_latest_goes() {
        let mut b = Bots::new(Some("19:meeting_x@thread.v2".into()), true);
        // Before the captions start: the language goes with the invitation, not as a change.
        assert!(b.ask(&Control::CaptionLanguage {
            code: "ar-sa".into(),
            apply: false
        }));
        assert_eq!(b.spoken, "ar-sa");
        assert!(b.languages.is_empty());
        assert!(b.ask(&Control::CaptionLanguage {
            code: "fr-fr".into(),
            apply: true
        }));
        assert!(b.ask(&Control::CaptionLanguage {
            code: "de-de".into(),
            apply: true
        }));
        assert!(b.ask(&Control::CaptionTranslation(Some("en".into()))));
        assert_eq!(ready_languages(&mut b.languages, None), None, "no bot yet");
        // A bot with a command URL but no captions running takes the translation only.
        let (_, ready) = ready_languages(&mut b.languages, Some(&listening(false))).unwrap();
        assert_eq!(ready, [LanguageCommand::Subtitle(Some("en".into()))]);
        let (url, ready) = ready_languages(&mut b.languages, Some(&listening(true))).unwrap();
        assert_eq!(url, "https://x.teams.microsoft.com/c");
        assert_eq!(ready, [LanguageCommand::Meeting("de-de".into())]);
        assert_eq!(
            ready_languages(&mut b.languages, Some(&listening(true))),
            None,
            "all sent"
        );
    }

    #[test]
    fn the_bots_spoken_language_is_reported_once_per_change() {
        let mut b = Bots::new(None, true);
        let with = |lang: &str| {
            json!({"participants": {RECORDER_BOT_MRI: {"version": 1, "state": "active",
            "endpoints": {"e": {"endpointMetadata": {"commandUrl": "https://x.teams.microsoft.com/c",
                "spokenLanguage": lang}}}}}})
        };
        b.roster(&with("ar-sa"));
        assert_eq!(b.report.take().as_deref(), Some("ar-sa"));
        b.roster(&with("AR-SA"));
        assert_eq!(b.report, None, "the same language");
        b.roster(&with("en-us"));
        assert_eq!(b.report.as_deref(), Some("en-us"));
    }

    #[test]
    fn a_refused_translation_says_it_needs_premium() {
        assert_eq!(
            language_refused(&LanguageCommand::Subtitle(Some("fr".into())), "403"),
            "Couldn't translate your captions: 403. Translated captions need Teams Premium."
        );
        assert_eq!(
            language_refused(&LanguageCommand::Meeting("fr-fr".into()), "no"),
            "Couldn't change the spoken language: no"
        );
    }

    #[test]
    fn the_roster_and_conversation_updates_feed_the_bot_and_the_state() {
        let mut b = Bots::new(None, false);
        let joined = json!({"participants": {RECORDER_BOT_MRI: {"version": 1, "state": "active",
            "endpoints": {"e": {"endpointMetadata": {"commandUrl": "https://x.teams.microsoft.com/c"}}}}}});
        b.roster(&joined);
        assert!(b.bot.is_some());
        let events = b.conversation(&json!({
            "activeModalities": {"groupChat": {"threadId": "19:a@thread.v2"}},
            "meetingStates": {"cloudRecording": {"value": {"State": "Active"}, "sequenceNumber": 1}}
        }));
        assert_eq!(events, [Event::Recording(true)]);
        assert_eq!(b.thread.as_deref(), Some("19:a@thread.v2"));
        b.roster(&json!({"participants": {RECORDER_BOT_MRI: {"version": 2, "state": "inactive"}}}));
        assert!(b.bot.is_none());
    }
}
