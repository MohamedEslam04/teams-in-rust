//! Calling phone numbers (PSTN, plans/calls.md CALL-4): the number as the NGC service names it,
//! what was dialled turned into E.164, why a tenant refused the call, and phone numbers kept out
//! of the log.
//!
//! A phone number is a participant like a person: its MRI is `4:` and the number in E.164
//! (`4:+15550100000`), the prefix the Teams web client names `Pstn` (its MRI kinds read
//! `Pstn="4:"`, `PstnExtension=";ext="`; a contact's phone becomes `4:` plus the number without
//! dashes or spaces). It is placed with the same conversation POST as a 1:1 call
//! ([`crate::signaling::NgcClient::place_call`]): one participant in `participants.to`, the
//! offer marked `requiredFeatures: nonByPass` (the web client marks every offer that is not a
//! meeting's), `pstnContent` as every call sends it, and no 1:1 chat (a number has none).
//!
//! Only a Teams Phone licence (Enterprise Voice with a Calling Plan, Operator Connect or Direct
//! Routing) lets a user call a number; the service refuses the others. How exactly is UNVERIFIED
//! (no tenant with and without the licence was captured): the web client's slimcore maps the
//! refusal to `EnterprisePstnForbidden` / `PstnNumberForbidden`, which [`refusal`] reads from a
//! 403 or the phrase. Emergency numbers are never dialled ([`crate::emergency`]).

use crate::emergency;

/// The MRI prefix of a phone number.
pub const PREFIX: &str = "4:";

/// What the user is told when the tenant refuses a call to a number.
pub const NO_LICENCE: &str = "You need a Teams Phone licence to call phone numbers. Ask your admin, or use your phone for this call.";
/// What the user is told when the service says the number does not exist.
pub const INVALID_NUMBER: &str = "That number can't be called. Check it and try again.";

/// The MRI of an E.164 number (`+15550100000` gives `4:+15550100000`).
pub fn mri(e164: &str) -> String {
    format!("{PREFIX}{e164}")
}

/// Whether `mri` is a phone number's.
pub fn is_pstn(mri: &str) -> bool {
    mri.starts_with(PREFIX)
}

/// Why a dialled number cannot be called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialError {
    /// Nothing that reads as a phone number.
    NotANumber,
    /// An emergency number: IronTeams never dials one.
    Emergency,
    /// A national number, and no country to read it in.
    NoCountry,
    /// Too short or too long for an E.164 number (7 to 15 digits with the country code).
    Length,
}

impl DialError {
    /// What the user is told.
    pub fn message(&self) -> &'static str {
        match self {
            Self::NotANumber => "That isn't a phone number.",
            Self::Emergency => emergency::REFUSAL,
            Self::NoCountry => "Add the country code: start the number with +.",
            Self::Length => "That number is too short or too long.",
        }
    }
}

/// The number `dialled` in E.164 (`+` and 7 to 15 digits). Spaces, dashes, dots and brackets are
/// dropped. A number that starts with `+` or `00` is international; any other is national, read
/// in the country whose calling code is `country` (`"20"`, `"1"`): its trunk `0` goes (Italy keeps
/// it), and in North America a leading `1` is the country code already. An emergency number is
/// refused before anything else.
pub fn normalise(dialled: &str, country: Option<&str>) -> Result<String, DialError> {
    let raw = dialled.trim();
    if emergency::is_emergency_number(raw) {
        return Err(DialError::Emergency);
    }
    let mut digits = String::new();
    let mut plus = false;
    for c in raw.chars() {
        match c {
            '+' if digits.is_empty() && !plus => plus = true,
            '0'..='9' => digits.push(c),
            ' ' | '-' | '.' | '(' | ')' | '\u{a0}' => {}
            _ => return Err(DialError::NotANumber),
        }
    }
    if digits.is_empty() {
        return Err(DialError::NotANumber);
    }
    let international = if plus {
        digits
    } else if let Some(rest) = digits.strip_prefix("00") {
        rest.to_owned()
    } else {
        let cc = country
            .map(|c| c.trim_start_matches('+'))
            .filter(|c| !c.is_empty() && c.chars().all(|d| d.is_ascii_digit()))
            .ok_or(DialError::NoCountry)?;
        national(cc, &digits)
    };
    if !(7..=15).contains(&international.len()) {
        return Err(DialError::Length);
    }
    Ok(format!("+{international}"))
}

/// A national number with its country code `cc` in front.
fn national(cc: &str, digits: &str) -> String {
    match cc {
        "1" if digits.len() == 11 && digits.starts_with('1') => digits.to_owned(),
        // Italy dials its leading 0 from abroad too.
        "39" => format!("{cc}{digits}"),
        _ => format!("{cc}{}", digits.strip_prefix('0').unwrap_or(digits)),
    }
}

/// Calling codes by ISO 3166 region, for the countries whose national numbers [`normalise`]
/// reads right (a trunk `0`, or none). Russia (trunk `8`), Brazil and Argentina (carrier and
/// mobile prefixes) are left out: there the number needs its `+`.
const CALLING_CODES: &[(&str, &str)] = &[
    ("US", "1"),
    ("CA", "1"),
    ("EG", "20"),
    ("ZA", "27"),
    ("GR", "30"),
    ("NL", "31"),
    ("BE", "32"),
    ("FR", "33"),
    ("ES", "34"),
    ("HU", "36"),
    ("IT", "39"),
    ("RO", "40"),
    ("CH", "41"),
    ("AT", "43"),
    ("GB", "44"),
    ("DK", "45"),
    ("SE", "46"),
    ("NO", "47"),
    ("PL", "48"),
    ("DE", "49"),
    ("MX", "52"),
    ("MY", "60"),
    ("AU", "61"),
    ("ID", "62"),
    ("PH", "63"),
    ("NZ", "64"),
    ("SG", "65"),
    ("TH", "66"),
    ("JP", "81"),
    ("KR", "82"),
    ("VN", "84"),
    ("CN", "86"),
    ("TR", "90"),
    ("IN", "91"),
    ("PK", "92"),
    ("MA", "212"),
    ("DZ", "213"),
    ("TN", "216"),
    ("NG", "234"),
    ("KE", "254"),
    ("PT", "351"),
    ("IE", "353"),
    ("FI", "358"),
    ("UA", "380"),
    ("CZ", "420"),
    ("LB", "961"),
    ("JO", "962"),
    ("KW", "965"),
    ("SA", "966"),
    ("OM", "968"),
    ("AE", "971"),
    ("IL", "972"),
    ("BH", "973"),
    ("QA", "974"),
];

/// The calling code a setting names: a code (`"+20"`, `"20"`) as it is, or an ISO region
/// (`"EG"`, any case) through [`CALLING_CODES`].
pub fn country_code(setting: &str) -> Option<String> {
    let s = setting.trim().trim_start_matches('+');
    if (1..=3).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit()) {
        return Some(s.to_owned());
    }
    CALLING_CODES
        .iter()
        .find(|(region, _)| region.eq_ignore_ascii_case(s))
        .map(|(_, code)| (*code).to_owned())
}

/// The calling code of a POSIX locale's region (`ar_EG.UTF-8` gives `20`); `None` for `C`,
/// `POSIX`, a locale without a region, or a region not in [`CALLING_CODES`].
pub fn country_code_of_locale(locale: &str) -> Option<String> {
    let name = locale.split(['.', '@']).next()?;
    let (_, region) = name.split_once(['_', '-'])?;
    if region.len() != 2 {
        return None;
    }
    country_code(region)
}

/// A phone number as the log may show it: its last two digits only (`…67`).
pub fn mask(number: &str) -> String {
    let digits: Vec<char> = number.chars().filter(char::is_ascii_digit).collect();
    let tail: String = digits[digits.len().saturating_sub(2)..].iter().collect();
    format!("…{tail}")
}

/// `text` with every run of five digits or more (a `+` before it included) masked to its last
/// two ([`mask`]): a service's answer or an error that may name the number dialled.
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.chars().filter(char::is_ascii_digit).count() >= 5 {
            out.push_str(&mask(run));
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_digit() || (c == '+' && run.is_empty()) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Why the service refused a call to a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The user has no Teams Phone licence (or the tenant's policy forbids the call).
    Licence,
    /// The number does not exist.
    InvalidNumber,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Licence => NO_LICENCE,
            Self::InvalidNumber => INVALID_NUMBER,
        }
    }
}

/// What a refusal of a call to a number (`code`: an HTTP status or a call end's code, `phrase`:
/// its phrase or body) means, if it is one: a phrase naming a licence or a forbidden PSTN call
/// is [`Refusal::Licence`]; a 404 or 484 (SIP "address incomplete") or a phrase naming an
/// invalid number is [`Refusal::InvalidNumber`]. A 403 alone is not taken for a missing licence:
/// that answer stays for the session and hides number calling, and a 403 has other causes (edge
/// #6). UNVERIFIED: no refusal was captured live.
pub fn refusal(code: i64, phrase: &str) -> Option<Refusal> {
    let p = phrase.to_ascii_lowercase().replace([' ', '_', '-'], "");
    const LICENCE: [&str; 6] = [
        "licen",
        "pstnforbidden",
        "pstncallingnotallowed",
        "notallowedtomakepstn",
        "callingplan",
        "enterprisevoice",
    ];
    const INVALID: [&str; 2] = ["invalidnumber", "numberunavailable"];
    if LICENCE.iter().any(|w| p.contains(w)) {
        Some(Refusal::Licence)
    } else if matches!(code, 404 | 484) || INVALID.iter().any(|w| p.contains(w)) {
        Some(Refusal::InvalidNumber)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signaling::CallSession;
    use crate::signaling::bodies::place_call_body;
    use crate::{Modality, Participant, SdpBlob};

    #[test]
    fn a_number_is_a_4_mri() {
        assert_eq!(mri("+15550100000"), "4:+15550100000");
        assert!(is_pstn("4:+15550100000"));
        assert!(!is_pstn("8:orgid:abc"));
    }

    #[test]
    fn international_numbers_keep_their_digits() {
        for (dialled, want) in [
            ("+20 100 123 4567", "+201001234567"),
            ("+1 (555) 010-0000", "+15550100000"),
            ("0044 20 7946 0000", "+442079460000"),
            ("+44\u{a0}20.7946.0000", "+442079460000"),
        ] {
            assert_eq!(normalise(dialled, None).as_deref(), Ok(want), "{dialled}");
            assert_eq!(
                normalise(dialled, Some("20")).as_deref(),
                Ok(want),
                "{dialled}"
            );
        }
    }

    #[test]
    fn national_numbers_take_the_country_code() {
        assert_eq!(
            normalise("0100 123 4567", Some("20")).as_deref(),
            Ok("+201001234567")
        );
        assert_eq!(
            normalise("020 7946 0000", Some("+44")).as_deref(),
            Ok("+442079460000")
        );
        assert_eq!(
            normalise("(555) 010-0000", Some("1")).as_deref(),
            Ok("+15550100000")
        );
        assert_eq!(
            normalise("1 555 010 0000", Some("1")).as_deref(),
            Ok("+15550100000")
        );
        assert_eq!(
            normalise("06 1234 5678", Some("39")).as_deref(),
            Ok("+390612345678")
        );
        assert_eq!(normalise("0100 123 4567", None), Err(DialError::NoCountry));
    }

    #[test]
    fn emergency_and_malformed_numbers_are_refused() {
        assert_eq!(normalise("911", Some("1")), Err(DialError::Emergency));
        assert_eq!(normalise(" 1 1 2 ", Some("49")), Err(DialError::Emergency));
        assert_eq!(normalise("122", Some("20")), Err(DialError::Emergency));
        assert_eq!(normalise("Ada", Some("20")), Err(DialError::NotANumber));
        assert_eq!(normalise("+", Some("20")), Err(DialError::NotANumber));
        assert_eq!(
            normalise("1+2345678", Some("20")),
            Err(DialError::NotANumber)
        );
        assert_eq!(normalise("+12345", None), Err(DialError::Length));
        assert_eq!(normalise("+1234567890123456", None), Err(DialError::Length));
        assert_eq!(DialError::Emergency.message(), emergency::REFUSAL);
    }

    #[test]
    fn the_country_comes_from_a_setting_or_the_locale() {
        assert_eq!(country_code("+20").as_deref(), Some("20"));
        assert_eq!(country_code("eg").as_deref(), Some("20"));
        assert_eq!(country_code("GB").as_deref(), Some("44"));
        assert_eq!(country_code("RU"), None, "trunk 8: the number needs its +");
        assert_eq!(country_code("2000"), None);
        assert_eq!(country_code_of_locale("ar_EG.UTF-8").as_deref(), Some("20"));
        assert_eq!(country_code_of_locale("en_US").as_deref(), Some("1"));
        assert_eq!(country_code_of_locale("de_DE@euro").as_deref(), Some("49"));
        assert_eq!(country_code_of_locale("C"), None);
        assert_eq!(country_code_of_locale("POSIX"), None);
        assert_eq!(country_code_of_locale("en"), None);
    }

    #[test]
    fn the_log_sees_the_last_two_digits_only() {
        assert_eq!(mask("+201001234567"), "…67");
        assert_eq!(mask("4:+15550100000"), "…00");
        assert_eq!(mask("7"), "…7");
        assert_eq!(
            scrub("place_call: HTTP 403: {\"to\":\"4:+201001234567\",\"code\":403}"),
            "place_call: HTTP 403: {\"to\":\"4:…67\",\"code\":403}"
        );
        assert_eq!(scrub("no number here"), "no number here");
    }

    #[test]
    fn a_refusal_reads_as_no_licence_or_a_bad_number() {
        assert_eq!(refusal(403, ""), None, "a bare 403 names no licence");
        assert_eq!(refusal(403, "Forbidden"), None);
        assert_eq!(
            refusal(403, "User is not licensed for PSTN calling"),
            Some(Refusal::Licence)
        );
        assert_eq!(
            refusal(480, "EnterprisePstnForbidden"),
            Some(Refusal::Licence)
        );
        assert_eq!(refusal(500, "User has no license"), Some(Refusal::Licence));
        assert_eq!(refusal(404, ""), Some(Refusal::InvalidNumber));
        assert_eq!(refusal(484, ""), Some(Refusal::InvalidNumber));
        assert_eq!(
            refusal(480, "Pstn_Invalid_Number"),
            Some(Refusal::InvalidNumber)
        );
        assert_eq!(refusal(486, "Busy here"), None);
        assert_eq!(refusal(0, ""), None);
        assert_eq!(Refusal::Licence.message(), NO_LICENCE);
    }

    /// The ring of a number is a 1:1 call's: the `4:` participant alone, the offer marked
    /// `nonByPass` (the web client marks every offer that is not a meeting's), `pstnContent`,
    /// and no 1:1 chat.
    #[test]
    fn a_number_is_rung_like_a_person_without_a_chat() {
        let s = CallSession::new("https://trouter.example.invalid/x/", "8:orgid:me", "Me");
        let to = Participant {
            mri: mri("+15550100000"),
            display_name: Some("+15550100000".into()),
            ..Participant::default()
        };
        let b = place_call_body(
            &s,
            &[to],
            None,
            &SdpBlob::ngc("v=0\r\n"),
            &[Modality::Audio],
        );
        assert_eq!(b["participants"]["to"][0]["id"], "4:+15550100000");
        assert_eq!(b["groupChat"], serde_json::Value::Null);
        let inv = &b["callInvitation"];
        assert_eq!(inv["callModalities"], serde_json::json!(["Audio"]));
        assert_eq!(inv["mediaContent"]["requiredFeatures"], "nonByPass");
        assert_eq!(inv["pstnContent"]["emergencyCallCountry"], "");
    }
}
