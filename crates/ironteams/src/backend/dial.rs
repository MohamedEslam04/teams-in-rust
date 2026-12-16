//! Calling phone numbers from the app (plans/calls.md CALL-4, DL-3): the Calls page's dial pad,
//! `tel:` links, and what a tenant's refusal leaves behind.
//!
//! A `tel:` link (a profile's phone, a number in a message) opens the Calls page with the number
//! in its box and the dial pad open, ready for Call; where IronTeams cannot call numbers (a
//! personal account, a build without calls, or a tenant that refused one for want of a Teams
//! Phone licence in this run) the number is copied instead, and the banner says why.
//!
//! A national number is read in the country of `IRONTEAMS_DIAL_COUNTRY` (a calling code such as
//! `20`, or a region such as `EG`), else the locale's region (`LC_ALL`, `LC_MESSAGES`, `LANG`);
//! the number goes out in E.164 (`calling::pstn::normalise`). Numbers are logged masked, last two
//! digits only.

use super::Engine;
use std::sync::Arc;

/// What the banner says when a `tel:` link's number was copied rather than dialled.
pub(super) const COPIED: &str =
    "IronTeams can't call phone numbers here, so the number was copied.";

/// The number of a `tel:` link (RFC 3966) without `tel:`: its parameters (`;ext=`,
/// `;phone-context=`) dropped, `%xx` escapes decoded, separators (`-`, `.`, spaces, brackets)
/// dropped. Empty when it names no number.
pub(super) fn tel_number(raw: &str) -> String {
    let raw = raw.strip_prefix("tel:").unwrap_or(raw);
    let number = raw.split(';').next().unwrap_or_default();
    let mut out = String::new();
    let mut chars = number.chars();
    while let Some(c) = chars.next() {
        let c = if c == '%' {
            let hex: String = chars.by_ref().take(2).collect();
            match u8::from_str_radix(&hex, 16) {
                Ok(b) if b.is_ascii() => char::from(b),
                _ => continue,
            }
        } else {
            c
        };
        match c {
            '+' if out.is_empty() => out.push(c),
            '0'..='9' => out.push(c),
            _ => {}
        }
    }
    if out.chars().any(|c| c.is_ascii_digit()) {
        out
    } else {
        String::new()
    }
}

/// The calling code national numbers are read in: `IRONTEAMS_DIAL_COUNTRY`, else the locale's
/// region; `None` when neither names one (a number then needs its `+`).
#[cfg(feature = "calls")]
pub(super) fn country() -> Option<String> {
    if let Ok(setting) = compat::var("IRONTEAMS_DIAL_COUNTRY") {
        return calling::pstn::country_code(&setting);
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| compat::var(v).ok())
        .find(|l| !l.is_empty())
        .and_then(|l| calling::pstn::country_code_of_locale(&l))
}

/// Why the account `me` cannot call numbers, if it cannot: a personal (consumer) account never
/// has a Teams Phone licence; a work account whose tenant `refused` one (in this run) has none.
#[cfg(feature = "calls")]
pub(super) fn unavailable(me: &str, refused: bool) -> Option<&'static str> {
    if me.starts_with("8:live:") {
        Some("Calling phone numbers needs a work account with a Teams Phone licence.")
    } else if refused {
        Some(calling::pstn::NO_LICENCE)
    } else {
        None
    }
}

/// A refusal in the answer to the ring of a number (`place_call`'s HTTP error).
#[cfg(feature = "calls")]
pub(super) fn refusal_of_error(e: &calling::Error) -> Option<calling::pstn::Refusal> {
    match e {
        calling::Error::Status { status, body, .. } => {
            calling::pstn::refusal(i64::from(*status), body)
        }
        _ => None,
    }
}

/// A refusal in a callback of a number's call before it connected (`call/rejection`,
/// `call/end`, `conversationEnd`).
#[cfg(feature = "calls")]
pub(super) fn refusal_of_event(
    ev: &calling::invitation::CallEvent,
) -> Option<calling::pstn::Refusal> {
    use calling::invitation::CallEvent;
    match ev {
        CallEvent::Rejected(r) | CallEvent::Ended(r) => {
            let refusal = calling::pstn::refusal(r.code, &r.phrase);
            if refusal.is_some() {
                tracing::info!(
                    code = r.code,
                    sub_code = r.sub_code,
                    phrase = %calling::pstn::scrub(&r.phrase),
                    "a call to a number was refused"
                );
            }
            refusal
        }
        _ => None,
    }
}

impl Engine {
    /// A `tel:` link: the Calls page with the number ready to call, or the number copied where
    /// IronTeams cannot call it.
    pub(super) fn open_tel(self: &Arc<Self>, raw: &str) {
        let number = tel_number(raw);
        if number.is_empty() {
            self.ui
                .banner("That phone link has no number in it.".into());
            return;
        }
        #[cfg(feature = "calls")]
        if self.pstn_unavailable().is_none() {
            tracing::info!(number = %calling::pstn::mask(&number), "tel: link to the dial pad");
            self.prefill_dial(&number);
            self.ui.show_view("calls");
            return;
        }
        let copied = arboard::Clipboard::new().and_then(|mut c| c.set_text(number.clone()));
        match copied {
            Ok(()) => self.ui.banner(COPIED.into()),
            Err(err) => self.ui.banner(format!("Couldn't copy the number: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tel_link_gives_its_number_without_parameters_or_separators() {
        assert_eq!(tel_number("tel:+1-555-010-0000"), "+15550100000");
        assert_eq!(tel_number("+20 100 123 4567"), "+201001234567");
        assert_eq!(tel_number("tel:%2B44%2020%207946%200000"), "+442079460000");
        assert_eq!(tel_number("tel:7946;phone-context=example.com"), "7946");
        assert_eq!(tel_number("tel:+15550100000;ext=12"), "+15550100000");
        assert_eq!(tel_number("tel:(0100) 123.4567"), "01001234567");
        assert_eq!(tel_number("tel:"), "");
        assert_eq!(tel_number("tel:+"), "");
        assert_eq!(tel_number("tel:%zz"), "");
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_personal_account_or_a_refusing_tenant_cannot_call_numbers_and_says_why() {
        assert!(unavailable("8:live:someone", false).is_some());
        assert_eq!(unavailable("8:orgid:a", false), None);
        assert_eq!(
            unavailable("8:orgid:a", true),
            Some(calling::pstn::NO_LICENCE)
        );
        let end = |code, phrase: &str| {
            calling::invitation::CallEvent::Ended(calling::invitation::EndReason {
                code,
                sub_code: 0,
                phrase: phrase.into(),
            })
        };
        assert_eq!(
            refusal_of_event(&end(403, "No Teams Phone license")),
            Some(calling::pstn::Refusal::Licence)
        );
        // A bare 403 is not taken for a missing licence (edge #6).
        assert_eq!(refusal_of_event(&end(403, "Forbidden")), None);
        assert_eq!(refusal_of_event(&end(486, "Busy")), None);
        let status = |body: &str| calling::Error::Status {
            op: "place_call",
            status: 403,
            body: body.into(),
        };
        assert_eq!(
            refusal_of_error(&status(r#"{"phrase":"PstnCallingNotAllowed"}"#)),
            Some(calling::pstn::Refusal::Licence)
        );
        assert_eq!(refusal_of_error(&status("")), None);
        assert_eq!(
            refusal_of_error(&calling::Error::Protocol("x".into())),
            None
        );
    }
}
