//! A link clicked in a message (`Cmd::OpenUrl`): what each kind does.
//!
//! - a Teams link (`teams_link::parse`: `/l/chat`, `/l/channel`, `/l/message`, a meeting join, ...)
//!   goes through the same router as a launch with a link (`deep_link`, `Cmd::OpenLink`), so it
//!   opens in IronTeams; a Teams link with no screen here (apps, files) the router sends to the
//!   browser;
//! - any other `http(s)` link and `mailto:` open in the desktop's browser and mail client;
//! - `tel:` opens the Calls page with the number in its box and the dial pad open (`dial::open_tel`);
//!   where IronTeams cannot call numbers the number is copied and the notice says why;
//! - `sip:` is a person's address: it is read as a call link to them, which opens their chat
//!   (Call is one press away; a link never rings anyone by itself);
//! - the app's own `kelma-media:` and `kelma-file:` links play a voice message or a video, and open
//!   a file card; `kelma-loop:` opens a Loop component in the Loop view; `kelma-person:` (a mention,
//!   `markdown::link_mentions`) opens the person's profile card. A message's own words open that
//!   card next to the click themselves (`atoms/message_text.slint`); this is for the other places.
//!
//! Nothing is registered with the operating system for `tel:`, `sip:` or `mailto:`: only a link
//! inside a message is acted on. Logs carry the kind only, never the link, number or address.

use super::Engine;
use crate::teams_link;
use std::sync::Arc;

/// What a clicked link is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind<'a> {
    /// `kelma-media:<url>`.
    Media(&'a str),
    /// `kelma-file:<chip>`.
    File(&'a str),
    /// `kelma-loop:<component>`.
    Loop(&'a str),
    /// `kelma-person:<mri>`, a person's MRI (`8:…`).
    Person(&'a str),
    /// A Teams link the router reads.
    Teams,
    /// Any other web link.
    Web,
    /// `mailto:`.
    Mail,
    /// `tel:` with this number.
    Phone(String),
    /// `sip:` with this address.
    Sip(String),
    /// Anything else (a `tel:` without a number, a `sip:` without an address, other schemes).
    Ignored,
}

pub(super) fn kind(url: &str) -> Kind<'_> {
    if let Some(media) = url.strip_prefix("kelma-media:") {
        return Kind::Media(media);
    }
    if let Some(chip) = url.strip_prefix("kelma-file:") {
        return Kind::File(chip);
    }
    if let Some(component) = url.strip_prefix("kelma-loop:") {
        return Kind::Loop(component);
    }
    if let Some(mri) = url.strip_prefix(crate::markdown::PERSON_LINK) {
        return if mri.starts_with("8:") {
            Kind::Person(mri)
        } else {
            Kind::Ignored
        };
    }
    let lower = url.trim_start().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return if teams_link::parse(url).is_some() {
            Kind::Teams
        } else {
            Kind::Web
        };
    }
    if lower.starts_with("mailto:") {
        return Kind::Mail;
    }
    if let Some(number) = teams_link::tel_number(url) {
        return Kind::Phone(number);
    }
    if let Some(address) = teams_link::sip_address(url) {
        return Kind::Sip(address);
    }
    Kind::Ignored
}

impl Engine {
    pub(super) async fn open_url(self: &Arc<Self>, url: &str) -> anyhow::Result<()> {
        match kind(url) {
            Kind::Media(media) => self.play_media(media).await?,
            Kind::File(chip) => self.open_file_chip(chip).await,
            Kind::Loop(component) => self.open_loop(component),
            Kind::Person(mri) => {
                tracing::info!("link: a mention, opening the person's card");
                self.profile_in(mri.to_owned(), false).await?;
            }
            // Boxed: a link to a message reaches `handle` again through the thread it opens.
            Kind::Teams => Box::pin(self.open_link(url)).await?,
            Kind::Web | Kind::Mail => {
                let _ = crate::external::open(url);
            }
            Kind::Phone(_) => self.open_tel(url),
            Kind::Sip(address) => {
                tracing::info!("link: a sip address, opening the person's chat");
                Box::pin(self.open_link(&teams_link::call_link_for(&address))).await?;
            }
            Kind::Ignored => tracing::debug!("link: a scheme IronTeams does not open"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_teams_link_is_routed_in_app_and_other_web_links_go_to_the_browser() {
        for url in [
            "https://teams.microsoft.com/l/chat/19%3Aabc%40thread.v2/0",
            "https://teams.cloud.microsoft/l/message/19%3Aabc%40thread.tacv2/1700000000000",
            "https://teams.live.com/l/meetup-join/19%3Ameeting_x%40thread.v2/0",
        ] {
            assert_eq!(kind(url), Kind::Teams, "{url}");
        }
        assert_eq!(kind("https://example.com/l/chat/x"), Kind::Web);
        assert_eq!(
            kind("http://teams.microsoft.com.evil.example/l/chat/x"),
            Kind::Web
        );
        assert_eq!(kind("HTTPS://Example.com"), Kind::Web);
    }

    #[test]
    fn a_loop_component_link_is_the_apps_own() {
        assert_eq!(
            kind("kelma-loop:https://contoso.sharepoint.com/:fl:/g/x"),
            Kind::Loop("https://contoso.sharepoint.com/:fl:/g/x")
        );
    }

    #[test]
    fn mail_phone_and_sip_links_are_told_apart() {
        assert_eq!(kind("mailto:ann@example.com"), Kind::Mail);
        assert_eq!(kind("MAILTO:ann@example.com"), Kind::Mail);
        assert_eq!(
            kind("tel:+20-100-123-4567"),
            Kind::Phone("+201001234567".into())
        );
        assert_eq!(
            kind("sip:ann@example.com"),
            Kind::Sip("ann@example.com".into())
        );
        assert_eq!(kind("tel:abc"), Kind::Ignored);
        assert_eq!(kind("sip:nobody"), Kind::Ignored);
        assert_eq!(kind("javascript:alert(1)"), Kind::Ignored);
        assert_eq!(kind("file:///etc/passwd"), Kind::Ignored);
    }

    #[test]
    fn a_mention_opens_the_persons_card_and_nothing_else_does() {
        assert_eq!(
            kind("kelma-person:8:orgid:00000000-0000-0000-0000-000000000001"),
            Kind::Person("8:orgid:00000000-0000-0000-0000-000000000001")
        );
        assert_eq!(kind("kelma-person:"), Kind::Ignored);
        assert_eq!(kind("kelma-person:19:abc@thread.v2"), Kind::Ignored);
    }

    #[test]
    fn the_apps_own_links_keep_their_payload() {
        assert_eq!(kind("kelma-media:https://x/y"), Kind::Media("https://x/y"));
        assert_eq!(kind("kelma-file:exe:z"), Kind::File("exe:z"));
    }
}
