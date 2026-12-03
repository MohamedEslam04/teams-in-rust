//! Text that is safe to put in the log file. The log lives on disk for weeks and goes into the
//! problem report, so a URL is logged without its query string (pre-signed links carry their
//! secret there) and a server's answer is logged short, with token-like runs masked.

/// The longest server text that is logged, in characters.
const MAX_TEXT: usize = 200;

/// `url` without the query string and the fragment. Scheme, host and path stay.
pub fn url(url: &str) -> String {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].to_owned()
}

/// The path of a request for the log: words of the API (`conversations`, `messages`, `v1`,
/// `beta`) stay, every other segment (an id, a conversation id, a file name, a user) becomes
/// `..` and the last few characters of it, the way the call log writes `who=..15b1d8`. The query
/// string is dropped. Cut at 160 characters.
pub fn path(path: &str) -> String {
    let end = path.find(['?', '#']).unwrap_or(path.len());
    let mut out = path[..end]
        .split('/')
        .map(segment)
        .collect::<Vec<_>>()
        .join("/");
    if let Some((cut, _)) = out.char_indices().nth(160) {
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

/// A host name for the log. A tenant's own host (`contoso-my.sharepoint.com`,
/// `contoso.onmicrosoft.com`) loses its first label and an address is not written.
pub fn host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return "<ip>".to_owned();
    }
    for tenant_domain in [".sharepoint.com", ".onmicrosoft.com"] {
        if let Some(first) = host.strip_suffix(tenant_domain)
            && !first.contains('.')
        {
            return format!("<tenant>{tenant_domain}");
        }
    }
    host
}

/// Whether the path of a request to `host` says nothing private: Microsoft's own services and
/// the few others the app talks to. Any other host is a link from a message or a web page, and
/// its path is not logged.
pub fn is_service_host(host: &str) -> bool {
    const KNOWN: [&str; 12] = [
        "microsoft.com",
        "microsoftonline.com",
        "office.com",
        "office365.com",
        "office.net",
        "skype.com",
        "live.com",
        "sharepoint.com",
        "windows.net",
        "azureedge.net",
        "elevenlabs.io",
        "github.com",
    ];
    let host = host.to_ascii_lowercase();
    KNOWN
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// One path segment: an API word as it is, anything else as `..tail`. An OData call such as
/// `items('abc')` keeps its name and shortens what is inside the brackets.
fn segment(seg: &str) -> String {
    if is_word(seg) {
        return seg.to_owned();
    }
    if let Some((name, rest)) = seg.split_once('(')
        && is_word(name)
    {
        return format!("{name}({})", tail(rest.trim_end_matches([')', ':'])));
    }
    tail(seg)
}

/// An API word: letters (a hyphen or underscore inside, one digit at the end), `$value`, a
/// version such as `v1.0`. A name with a dot, a space or several digits is not one.
fn is_word(seg: &str) -> bool {
    let word = seg.strip_prefix('$').unwrap_or(seg);
    if word.is_empty() {
        return seg.is_empty();
    }
    let version = word.strip_prefix('v').is_some_and(|v| {
        v.split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    let letters = word.len() <= 40
        && word.as_bytes()[0].is_ascii_alphabetic()
        && word
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'_')
        && word.bytes().rev().take_while(u8::is_ascii_digit).count() <= 1;
    version || letters
}

/// `..` and the last characters of an id: its letters and digits only, a conversation id
/// without its `@thread.v2` ending, half of them at most 6 (a short id is not given away).
fn tail(seg: &str) -> String {
    let decoded = percent_decode(seg);
    let id = decoded.split('@').next().unwrap_or_default();
    let chars: Vec<char> = id.chars().filter(char::is_ascii_alphanumeric).collect();
    let n = (chars.len() / 2).min(6);
    format!("..{}", chars[chars.len() - n..].iter().collect::<String>())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A server's text for the log: query strings dropped, anything that looks like a token masked
/// (`Bearer x`, a run of 24 or more letters, digits, `+-_` that has a digit, any run of 40 or
/// more) and at most 200 characters, ending in `...` when it was cut.
pub fn text(text: &str) -> String {
    let clean = mask_secrets(&strip_queries(text));
    match clean.char_indices().nth(MAX_TEXT) {
        Some((cut, _)) => format!("{}...", &clean[..cut]),
        None => clean,
    }
}

/// `?a=b&c=d` inside a text becomes `?...`. A `?` that is only punctuation stays.
fn strip_queries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('?') {
        let (before, after) = rest.split_at(at + 1);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | '<'))
            .unwrap_or(after.len());
        let (query, tail) = after.split_at(end);
        if query.contains('=') {
            out.push_str("...");
        } else {
            out.push_str(query);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn is_secret_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_')
}

/// Replaces token-like runs with `<secret>`. Dots and slashes end a run, so a host name or a path
/// is kept and each part of a JWT is masked on its own.
fn mask_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut after_bearer = false;
    while let Some(first) = rest.chars().next() {
        let end = rest.find(|c| !is_secret_char(c)).unwrap_or(rest.len());
        if end == 0 {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let (run, tail) = rest.split_at(end);
        let digit = run.bytes().any(|b| b.is_ascii_digit());
        if after_bearer || run.len() >= 40 || (run.len() >= 24 && digit) {
            out.push_str("<secret>");
        } else {
            out.push_str(run);
        }
        after_bearer = run.eq_ignore_ascii_case("bearer");
        rest = tail;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_loses_its_query_and_fragment() {
        assert_eq!(
            url("https://a.example/img/p.png?sig=abc&se=1#frag"),
            "https://a.example/img/p.png"
        );
        assert_eq!(
            url("https://a.example/p#only-fragment"),
            "https://a.example/p"
        );
    }

    #[test]
    fn url_without_a_query_is_unchanged() {
        let u = "https://eu-api.asm.skype.com/v1/objects/0-weu-d1-4c5f1b2a3d/views/imgo";
        assert_eq!(url(u), u);
    }

    #[test]
    fn short_plain_text_is_unchanged() {
        let t = "HTTP 403: not allowed to change this event. Why? Ask the organizer.";
        assert_eq!(text(t), t);
        assert_eq!(text(""), "");
    }

    #[test]
    fn long_text_is_cut_with_a_marker() {
        let long = "word ".repeat(100);
        let out = text(&long);
        assert_eq!(out.chars().count(), 203);
        assert!(out.ends_with("..."));
        assert!(out.starts_with("word word"));
    }

    #[test]
    fn the_cut_never_splits_a_character() {
        let long = "é".repeat(500);
        let out = text(&long);
        assert_eq!(out.chars().count(), 203);
    }

    #[test]
    fn a_text_of_exactly_the_limit_is_not_marked() {
        let exact = "a ".repeat(100);
        assert_eq!(text(&exact), exact);
    }

    #[test]
    fn token_like_runs_are_masked() {
        let hex = "0123456789abcdef0123456789abcdef";
        let out = text(&format!("failed with key {hex} for user"));
        assert_eq!(out, "failed with key <secret> for user");
        let b64 = "dGhpcyBpcyBhIHNlY3JldCB0b2tlbiB2YWx1ZSE9";
        assert_eq!(text(&format!("sig={b64}")), "sig=<secret>");
    }

    #[test]
    fn a_jwt_is_masked_part_by_part() {
        let jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        assert_eq!(text(jwt), "<secret>.<secret>.<secret>");
    }

    #[test]
    fn a_bearer_token_is_masked_even_when_short() {
        assert_eq!(
            text("Authorization: Bearer abc123"),
            "Authorization: Bearer <secret>"
        );
        assert_eq!(text("bearer xyz"), "bearer <secret>");
    }

    #[test]
    fn a_query_inside_a_text_is_dropped() {
        assert_eq!(
            text("GET https://h.example/p?x=1&y=2 failed"),
            "GET https://h.example/p?... failed"
        );
    }

    #[test]
    fn long_words_and_hosts_without_digits_are_kept() {
        let t = "https://emea.ng.msg.teams.microsoft.com/v1/users InternalServerErrorOccurred";
        assert_eq!(text(t), t);
    }

    #[test]
    fn a_path_keeps_the_api_words_and_shortens_the_ids() {
        assert_eq!(
            path(
                "/v1/users/ME/conversations/19%3Aabcdef0123456789abcdef%40thread.v2/messages?startTime=1&sig=SECRET"
            ),
            "/v1/users/ME/conversations/..abcdef/messages"
        );
        assert_eq!(
            path("/v1.0/me/drive/items/01ABCDEFGHIJKLMNOP/content"),
            "/v1.0/me/drive/items/..KLMNOP/content"
        );
        assert_eq!(
            path("/api/mt/emea/beta/users/fetchShortProfile"),
            "/api/mt/emea/beta/users/fetchShortProfile"
        );
        assert_eq!(
            path("/tenant/0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0/oauth2/v2.0/token"),
            "/tenant/..d8e9f0/oauth2/v2.0/token"
        );
    }

    #[test]
    fn a_path_never_shows_a_file_name_or_an_address() {
        let out = path("/personal/jane.doe_contoso_com/Documents/Annual%20Report%202026.docx");
        assert!(!out.contains("jane") && !out.contains("Annual"), "{out}");
        assert!(path("/users/jane@contoso.com/photo").starts_with("/users/.."));
        assert!(!path("/users/jane@contoso.com/photo").contains("contoso"));
        assert_eq!(path("/x/items('01ABCDEFGHIJ')/c"), "/x/items(..EFGHIJ)/c");
    }

    #[test]
    fn a_short_id_is_not_given_away() {
        assert_eq!(path("/a/1234"), "/a/..34");
        assert_eq!(path("/a/7"), "/a/..");
    }

    #[test]
    fn a_long_path_is_cut() {
        let long = format!("/{}", "word/".repeat(100));
        assert_eq!(path(&long).chars().count(), 163);
    }

    #[test]
    fn a_tenant_host_loses_its_name_and_an_address_is_hidden() {
        assert_eq!(host("contoso-my.sharepoint.com"), "<tenant>.sharepoint.com");
        assert_eq!(host("contoso.onmicrosoft.com"), "<tenant>.onmicrosoft.com");
        assert_eq!(host("graph.microsoft.com"), "graph.microsoft.com");
        assert_eq!(
            host("emea.ng.msg.teams.microsoft.com"),
            "emea.ng.msg.teams.microsoft.com"
        );
        assert_eq!(host("192.168.1.20"), "<ip>");
        assert_eq!(host("[::1]"), "<ip>");
    }

    #[test]
    fn only_service_hosts_get_their_path_logged() {
        assert!(is_service_host("graph.microsoft.com"));
        assert!(is_service_host("eu-api.asm.skype.com"));
        assert!(is_service_host("teams.microsoft.com"));
        assert!(!is_service_host("evilmicrosoft.com"));
        assert!(!is_service_host("example.org"));
    }
}
