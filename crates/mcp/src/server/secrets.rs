//! What a reply by itself may never carry (docs/designs/mcp-auto-reply.md): text that looks like a
//! key, a token or a password, and links whose words name another address than the one they open.
//! These are patterns, so they do not catch everything; they refuse too much rather than too
//! little, because nobody looks at the text before it goes.

use super::text::plain;
use regex::Regex;
use std::sync::LazyLock;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// Keys and passwords by their shape or their label, on top of what `diag::redact` hides.
static SECRETS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re(r"(?:AKIA|ASIA)[0-9A-Z]{4,}"),
        re(r"gh[pousr]_[A-Za-z0-9]|github_pat_"),
        re(r"\bsk-[A-Za-z0-9_-]{8,}"),
        re(r"\bxox[a-z]-"),
        re(r"-----\s*BEGIN"),
        re(r"(?i)\bbearer\s+\S"),
        // `password: x`, also with Markdown marks or quotes around the word.
        re(r#"(?i)(?:password|passwd|passphrase|pwd|api[_ -]?key)["'`*_~\s]*[:=：＝]"#),
        // The same in Arabic: باسورد, باسبورد, كلمة السر, كلمة المرور, الرقم السري.
        re(
            r#"(?:با?س\s?و+رد|باسبورد|كلم[ةه]\s+(?:ال)?(?:سر|مرور)|الرقم\s+السر[يى])\w{0,3}(?:\s+ه[وي])?["'`*_~\s]*[:=：＝]"#,
        ),
    ]
});

/// `s` without the characters nobody sees (zero-width ones, direction marks, soft hyphens), the
/// Arabic letter stretch and vowel marks: each could split a word a pattern looks for.
pub fn visible(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !matches!(*c,
                '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{0640}' | '\u{064B}'..='\u{0652}'
                | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
                | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}')
        })
        .collect()
}

/// Whether `s` holds something that looks secret: anything the diagnostics bundle would hide (a
/// token, an email address, an id, a SharePoint address), or a key or password by its shape.
pub fn looks_secret(s: &str) -> bool {
    let s = visible(s);
    diag::redact(&s) != s || SECRETS.iter().any(|r| r.is_match(&s))
}

static ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?is)<a\b[^>]*?\bhref="([^"]*)"[^>]*>(.*?)</a>"#));
/// A web address in words: a scheme, `www.`, a host name or an IPv4 address.
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:.*://.*|www\..*|(?:(?:[\w-]+\.)+[^\W\d_]{2,}|\d{1,3}(?:\.\d{1,3}){3})(?:[/:?#@].*)?)$",
    )
});

/// An address to compare: no scheme, no `www.`, no closing slash, the host in lower case. The
/// rest keeps its case: `/Release` and `/release` can be two pages.
fn bare(address: &str) -> String {
    let a = address.trim();
    let a = a.split_once("://").map_or(a, |(_, rest)| rest);
    let (host, rest) = a.split_at(a.find(['/', '?', '#']).unwrap_or(a.len()));
    let host = host.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    format!("{host}{rest}").trim_end_matches('/').to_string()
}

/// The links of `html` as (address, words). A link whose words change style is written as several
/// `<a>` next to each other: they read as one.
fn links(html: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut end = 0;
    for c in ANCHOR.captures_iter(html) {
        let Some(whole) = c.get(0) else { continue };
        match out.last_mut() {
            Some((url, words)) if whole.start() == end && *url == c[1] => words.push_str(&c[2]),
            _ => out.push((c[1].to_string(), c[2].to_string())),
        }
        end = whole.end();
    }
    out
}

/// Whether a link in `html` (as `text_html` makes it) reads as another address than it opens. The
/// words may be the address itself or its beginning (`github.com` for a page there).
pub fn misleading_link(html: &str) -> bool {
    links(html).iter().any(|(url, words)| {
        let url = bare(&plain(url));
        let words = visible(&plain(words)).replace(['。', '．', '․', '｡'], ".");
        words.split_whitespace().any(|w| {
            let w = w.trim_matches(|c: char| "()[]{}<>\"'`,;:!?.…".contains(c));
            let said = bare(w);
            let honest = url
                .strip_prefix(said.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));
            ADDRESS.is_match(w) && !honest
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::write::text_html;
    use super::*;

    #[test]
    fn keys_tokens_and_passwords_are_found() {
        for s in [
            "the key is AKIAABCDEFGH1234",
            "use ghp_abcDEF123",
            "github_pat_11AAAA",
            "sk-proj-abcdefgh1234",
            "xoxb-123-456",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "Authorization: Bearer abc",
            "eyJhbGciOiJI.eyJzdWIi.c2ln",
            "password: hunter",
            "Password = hunter",
            "**password**: hunter",
            "db_password=hunter",
            "api key: 1234",
            "الباسورد: 1234",
            "باسورد = 1234",
            "كلمة السر: 1234",
            "كلمة المرور هي: 1234",
            "الرقم السري: 1234",
            "write to sam@example.com",
        ] {
            assert!(looks_secret(s), "{s}");
        }
    }

    #[test]
    fn hidden_characters_do_not_hide_a_secret() {
        for s in [
            "pass\u{200B}word: hunter",
            "gh\u{2060}p_abcDEF123",
            "s\u{00AD}k-abcdefgh1234",
            "الباســورد: 1234",
            "كلمة السِّر: 1234",
        ] {
            assert!(looks_secret(s), "{s:?}");
        }
    }

    #[test]
    fn ordinary_answers_are_not_secrets() {
        for s in [
            "The build is green, 0.4.7 is on the release page.",
            "It is a risk-free task-force meeting",
            "The password page is under Settings",
            "الـ deploy خلص، الـ service شغالة",
            "كلمة السر بتتغير من Settings",
            "See https://example.com/docs/setup",
        ] {
            assert!(!looks_secret(s), "{s}");
        }
    }

    #[test]
    fn a_link_that_reads_as_another_address_is_misleading() {
        for s in [
            "[https://bank.example.com](https://evil.example.net)",
            "[bank.example.com](https://evil.example.net)",
            "[www.bank.example](https://evil.example.net/www.bank.example)",
            "go to [the page bank.example.com/login](https://evil.example.net)",
            "[**bank**.example.com](https://evil.example.net)",
            "[bank**.example.**com](https://evil.example.net)",
            "[bank.example.com](https://bank.example.com.evil.example.net)",
            "[bank.example.com](https://bank.example.com@evil.example.net)",
            "> [bank.example.com](https://evil.example.net)",
            "- [10.0.0.1](https://evil.example.net)",
            "[example.com/Release](https://example.com/release)",
        ] {
            assert!(misleading_link(&text_html(s)), "{s}");
        }
        for s in [
            "[the docs](https://example.com/docs)",
            "[AGH-1](https://linear.example/AGH-1)",
            "[example.com](https://example.com/docs)",
            "[WWW.Example.com/Docs](https://example.com/Docs/)",
            "[https://example.com/a?b=1&c=2](https://example.com/a?b=1&c=2)",
            "[version 0.4.7](https://example.com/releases)",
            "https://example.com and www.example.com",
            "no link at all, bank.example.com",
        ] {
            assert!(!misleading_link(&text_html(s)), "{s}");
        }
    }
}
