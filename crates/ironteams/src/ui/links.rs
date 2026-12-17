//! The links of a message's words (`LinkStore`, `ui/stores/link_store.slint`): what the address
//! pill and the link menu say about one.

use crate::{AppWindow, LinkStore};
use slint::{ComponentHandle, SharedString};

/// The address to show for `url`: the link itself, or "" for the app's own links (a mention, a
/// voice message, a file or Loop card), which lead nowhere outside it.
fn address(url: &str) -> &str {
    if url.starts_with("kelma-") { "" } else { url }
}

/// The site of a web link ("contoso.sharepoint.com"), "" for a mail or phone link.
fn host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn wire(window: &AppWindow) {
    let links = window.global::<LinkStore>();
    links.on_address(|url| address(&url).into());
    links.on_host(|url| host(&url).into());
    links.on_words(|text, url| SharedString::from(text.link_text(&url).unwrap_or_default()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_own_links_have_no_address_to_show() {
        for url in [
            "https://example.com/a?b=c#d",
            "mailto:someone@example.com",
            "tel:+10000000000",
        ] {
            assert_eq!(address(url), url);
        }
        for own in [
            "",
            "kelma-person:8:orgid:00000000-0000-0000-0000-000000000001",
            "kelma-media:https://x.example/v",
            "kelma-loop:https://x.example/l",
        ] {
            assert_eq!(address(own), "");
        }
    }

    #[test]
    fn the_host_is_the_site_of_a_web_link_only() {
        assert_eq!(
            host("https://user@docs.example.com:8080/a"),
            "docs.example.com"
        );
        assert_eq!(host("mailto:someone@example.com"), "");
        assert_eq!(host("not a link"), "");
    }

    #[test]
    fn the_words_of_a_link_are_the_ones_it_is_written_on() {
        let text = slint::StyledText::from_markdown(
            "first line\n\nsee [the **rollback** plan](https://example.com/plan) and \
             [the docs](https://example.com/docs)",
        )
        .unwrap();
        assert_eq!(
            text.link_text("https://example.com/plan"),
            Some("the rollback plan")
        );
        assert_eq!(text.link_text("https://example.com/docs"), Some("the docs"));
        assert_eq!(text.link_text("https://example.com/other"), None);
    }
}
