//! Sending a voice message the way Teams mobile does.
//!
//! The recording (AAC in MP4, `.m4a`) is uploaded to the media service (AMS) as an audio object
//! that the conversation may read. The message is `RichText/Html` whose body is only an
//! `InputExtension` span; its `properties.cards` (a JSON *string*) holds one audio card,
//! `{cardClientId, contentType: "application/vnd.microsoft.card.audio", content: {duration,
//! media: [{url}]}}`, the `cardClientId` matching the span's `itemid`. `amsreferences` names the
//! object so it stays attached to the message.
//!
//! Evidence: the raw JSON of voice messages Teams mobile sent (body, card, the ISO-8601 whole
//! second `duration` and the `views/audio` URL; recorded in `docs/protocol.md`). Incoming, the
//! same card is read by [`crate::cards::attachments_html`].
//!
//! Teams' own transcript of a voice message: an object whose metadata (`GET …/v1/objects/<id>`)
//! has `contents.transcript_info` has one at `…/v1/objects/<id>/views/transcript`, as WebVTT
//! with one cue per sentence. Teams mobile uploads have it; objects with a `filename` field never
//! do (checked live on 2026-11-30, `docs/designs/speech-to-text.md`, D7).

use crate::ams::AMS_VIEW_HOST;
use crate::chatsvc::encode_conversation;
use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::images::ams_base;
use crate::mentions::outgoing_body;
use crate::recaps::{Cue, parse_vtt};
use reqwest::Method;
use serde_json::{Value, json};

/// The content type of a voice message card.
pub const AUDIO_CARD: &str = "application/vnd.microsoft.card.audio";
/// Largest object metadata read: a small JSON document.
const MAX_METADATA_BYTES: usize = 256 * 1024;
/// Largest transcript read.
const MAX_TRANSCRIPT_BYTES: usize = 1024 * 1024;

/// The media object id in an AMS URL (`…/v1/objects/<id>/views/audio`), reduced to the
/// characters a file name may hold (ASCII letters, digits and `-`); `"media"` when the URL names
/// no object. It names a voice message's cached files and its transcript.
pub fn object_id(url: &str) -> String {
    url.split("/objects/")
        .nth(1)
        .unwrap_or("media")
        .split('/')
        .next()
        .unwrap_or("media")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// True when an object's metadata says Teams made a transcript of it (`contents.transcript_info`).
pub fn has_teams_transcript(metadata: &Value) -> bool {
    metadata
        .pointer("/contents/transcript_info")
        .is_some_and(|v| !v.is_null())
}

/// The cues of a `views/transcript` answer.
fn transcript_cues(body: &[u8]) -> Vec<Cue> {
    parse_vtt(&String::from_utf8_lossy(body))
}

/// `PT15S`: a length in whole seconds, as the card states it (at least one second).
pub fn iso_seconds(duration_ms: u64) -> String {
    format!("PT{}S", (duration_ms.div_ceil(1000)).max(1))
}

/// The URL a voice message card points at for an uploaded audio object.
pub fn audio_url(object_id: &str) -> String {
    format!("https://{AMS_VIEW_HOST}/v1/objects/{object_id}/views/audio")
}

/// The card's id: 32 hex digits made from the client message id, so a retry sends the same one.
fn card_id(client_message_id: &str) -> String {
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for b in client_message_id.bytes() {
        h = (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("{h:032x}")
}

/// The request body of a voice message pointing at the audio object `object_id`.
pub fn voice_message_body(
    object_id: &str,
    duration_ms: u64,
    display_name: &str,
    client_message_id: &str,
) -> Value {
    let id = card_id(client_message_id);
    let html = format!(
        r#"<div><span itemid="{id}" itemscope="" itemtype="http://schema.skype.com/InputExtension"></span></div>"#
    );
    let mut b = outgoing_body(&html, display_name, client_message_id, None, &[], None);
    if !b["properties"].is_object() {
        b["properties"] = json!({});
    }
    let cards = json!([{
        "cardClientId": id,
        "content": {
            "duration": iso_seconds(duration_ms),
            "media": [{ "url": audio_url(object_id) }],
        },
        "contentType": AUDIO_CARD,
    }]);
    b["properties"]["cards"] = Value::String(cards.to_string());
    b["amsreferences"] = json!([object_id]);
    b
}

/// A voice message that replies to another message: the quote block (`quote_html`, from
/// `render::reply_quote_html`) goes before the card's span in the body, and `qtd_msgs` (from
/// [`crate::chatsvc::quoted_messages_property`]) links it to the original, as a text quote reply
/// does. Teams mobile draws the quote above the player (seen live 2026-12-01).
pub fn voice_reply_body(
    object_id: &str,
    duration_ms: u64,
    display_name: &str,
    client_message_id: &str,
    quote_html: &str,
    qtd_msgs: &str,
) -> Value {
    let mut b = voice_message_body(object_id, duration_ms, display_name, client_message_id);
    let span = b["content"].as_str().unwrap_or_default().to_owned();
    b["content"] = Value::String(format!("{quote_html}{span}"));
    b["properties"]["qtdMsgs"] = Value::String(qtd_msgs.to_owned());
    b
}

/// The quote a voice message replies with: its quote block and its `qtdMsgs` property.
#[derive(Debug, Clone, Copy)]
pub struct VoiceQuote<'a> {
    pub html: &'a str,
    pub qtd_msgs: &'a str,
}

impl Client {
    /// Sends a voice message whose recording is the uploaded audio object `object_id`, as a
    /// reply when `quote` is given. A retry with the same `client_message_id` does not post a
    /// second message.
    pub async fn send_voice_as(
        &self,
        conversation_id: &str,
        object_id: &str,
        duration_ms: u64,
        display_name: &str,
        client_message_id: &str,
        quote: Option<VoiceQuote<'_>>,
    ) -> Result<()> {
        let url = format!(
            "{}/v1/users/ME/conversations/{}/messages",
            self.chat_service().await,
            encode_conversation(conversation_id)
        );
        let body = match quote {
            Some(q) => voice_reply_body(
                object_id,
                duration_ms,
                display_name,
                client_message_id,
                q.html,
                q.qtd_msgs,
            ),
            None => voice_message_body(object_id, duration_ms, display_name, client_message_id),
        };
        self.json(Endpoint::MessageSend, Method::POST, &url, Some(&body))
            .await
            .map(|_| ())
    }

    /// Teams' own transcript of the voice message at `audio_url` (its `views/audio` URL): `None`
    /// when the object's metadata has no `contents.transcript_info` or the view answers "not
    /// found". Both requests go through [`Client::download_media`], so the token goes to AMS
    /// hosts only.
    pub async fn voice_teams_transcript(&self, audio_url: &str) -> Result<Option<Vec<Cue>>> {
        let base = ams_base(audio_url)
            .ok_or_else(|| Error::Protocol("not an AMS object address".into()))?;
        let metadata = self.download_media(&base, MAX_METADATA_BYTES).await?;
        if !has_teams_transcript(&serde_json::from_slice(&metadata)?) {
            return Ok(None);
        }
        match self
            .download_media(&format!("{base}/views/transcript"), MAX_TRANSCRIPT_BYTES)
            .await
        {
            Ok(body) => Ok(Some(transcript_cues(&body))),
            Err(Error::Status { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::{VoiceClip, attachments_html, split_voice};

    #[test]
    fn the_object_id_is_the_id_in_the_url_and_safe_as_a_file_name() {
        assert_eq!(
            object_id("https://us-api.asm.skype.com/v1/objects/0-eus-d1-b83a/views/audio"),
            "0-eus-d1-b83a"
        );
        assert_eq!(object_id("https://h/v1/objects/../../etc/views/audio"), "");
        assert_eq!(object_id("https://h/no-object-here"), "media");
    }

    #[test]
    fn the_metadata_says_whether_teams_has_a_transcript() {
        // A Teams mobile upload: `transcript_info` and no `filename`.
        let mobile = json!({
            "type": "pish/audio",
            "contents": { "audio": { "length": 41_000 }, "transcript_info": { "length": 15 } },
        });
        assert!(has_teams_transcript(&mobile));
        // An upload with a file name: no `transcript_info`, so no transcript.
        let named = json!({
            "type": "pish/audio",
            "filename": "voice-message.m4a",
            "contents": { "audio": { "length": 9_000 } },
        });
        assert!(!has_teams_transcript(&named));
        assert!(!has_teams_transcript(
            &json!({ "contents": { "transcript_info": null } })
        ));
        assert!(!has_teams_transcript(&json!({})));
    }

    #[test]
    fn the_transcript_view_is_read_as_cues() {
        // Synthetic: one cue per sentence, as Teams writes it, behind a byte order mark.
        let vtt = "\u{feff}WEBVTT\r\n\r\n1\r\n00:00:00.000 --> 00:00:02.400\r\nThe build is green again.\r\n\r\n2\r\n00:00:02.400 --> 00:00:05.100\r\nPlease review the pull request\r\nbefore lunch.\r\n";
        let cues = transcript_cues(vtt.as_bytes());
        assert_eq!(cues.len(), 2, "{cues:?}");
        assert_eq!(cues[0].start_ms, 0);
        assert_eq!(cues[0].text, "The build is green again.");
        assert_eq!(cues[1].start_ms, 2_400);
        assert_eq!(cues[1].text, "Please review the pull request before lunch.");
        assert!(transcript_cues(b"WEBVTT\n\n").is_empty());
    }

    #[test]
    fn the_transcript_lives_next_to_the_audio_view() {
        let url = audio_url("0-weu-d3-abc");
        let base = ams_base(&url).unwrap();
        assert_eq!(
            base,
            format!("https://{AMS_VIEW_HOST}/v1/objects/0-weu-d3-abc")
        );
        assert_eq!(object_id(&url), "0-weu-d3-abc");
    }

    #[test]
    fn lengths_are_whole_seconds_rounded_up() {
        assert_eq!(iso_seconds(0), "PT1S");
        assert_eq!(iso_seconds(14_200), "PT15S");
        assert_eq!(iso_seconds(15_000), "PT15S");
        assert_eq!(iso_seconds(61_000), "PT61S");
    }

    #[test]
    fn the_body_is_what_teams_mobile_sends() {
        let b = voice_message_body("0-x-y", 14_200, "Me", "1795092143150");
        assert_eq!(b["messagetype"], "RichText/Html");
        assert_eq!(b["clientmessageid"], "1795092143150");
        assert_eq!(b["amsreferences"], json!(["0-x-y"]));
        let cards: Value =
            serde_json::from_str(b["properties"]["cards"].as_str().unwrap()).unwrap();
        let card = &cards[0];
        assert_eq!(card["contentType"], AUDIO_CARD);
        assert_eq!(card["content"]["duration"], "PT15S");
        assert_eq!(card["content"]["media"][0]["url"], audio_url("0-x-y"));
        // The span in the body names the card.
        let id = card["cardClientId"].as_str().unwrap();
        assert_eq!(id.len(), 32);
        assert!(
            b["content"]
                .as_str()
                .unwrap()
                .contains(&format!("itemid=\"{id}\""))
        );
        // The same message id gives the same card id (a retry), another one does not.
        let again = voice_message_body("0-x-y", 14_200, "Me", "1795092143150");
        assert_eq!(again["properties"]["cards"], b["properties"]["cards"]);
        let other = voice_message_body("0-x-y", 14_200, "Me", "1795092143151");
        assert_ne!(other["properties"]["cards"], b["properties"]["cards"]);
    }

    #[test]
    fn a_voice_reply_carries_the_quote_before_the_card_and_the_quote_property() {
        let quote = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="9"><p itemprop="preview">hi</p></blockquote>"#;
        let plain = voice_message_body("0-x-y", 9_000, "Me", "1");
        let b = voice_reply_body("0-x-y", 9_000, "Me", "1", quote, "[{\"messageId\":\"9\"}]");
        let content = b["content"].as_str().unwrap();
        assert!(content.starts_with(quote));
        assert!(content.ends_with(plain["content"].as_str().unwrap()));
        assert_eq!(b["properties"]["qtdMsgs"], "[{\"messageId\":\"9\"}]");
        // The card is the same as without the quote.
        assert_eq!(b["properties"]["cards"], plain["properties"]["cards"]);
        assert_eq!(b["amsreferences"], plain["amsreferences"]);
    }

    #[test]
    fn our_own_card_reads_back_as_a_voice_message() {
        let b = voice_message_body("0-x-y", 9_000, "Me", "1");
        let cards: Value =
            serde_json::from_str(b["properties"]["cards"].as_str().unwrap()).unwrap();
        let (_, clips) = split_voice(&attachments_html(&cards).unwrap()).unwrap();
        assert_eq!(
            clips,
            [VoiceClip {
                url: audio_url("0-x-y"),
                duration_ms: 9_000
            }]
        );
    }
}
