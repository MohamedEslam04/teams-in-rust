//! Teams links: `msteams:` URLs and the https deep links (`teams.microsoft.com/l/...`) that open
//! in the Teams client, sorted by what IronTeams does with each.
//!
//! Pure text in, a [`TeamsLink`] out: nothing here touches the network, the store or the UI
//! (`backend::deep_link` acts on the result). A link that is not on a Teams host is not a Teams
//! link at all (`None`), so nothing else can be made to open through this path.
//!
//! The forms Teams hands out:
//! - `msteams:/l/...` and `msteams://teams.microsoft.com/l/...`, what the Teams web pages and the
//!   desktop "Open in app" buttons use;
//! - `https://teams.microsoft.com/l/...` (also `teams.cloud.microsoft`, `teams.live.com`);
//! - the older `/_#/l/...` and `/v2/?...#/l/...` forms that carry the route in the fragment;
//! - the `/dl/launcher/launcher.html?url=%2F_%23%2Fl%2Fmeetup-join%2F...` links of meeting invites.

/// The Teams hosts a link may name (the same three as `render::is_meeting_link`).
const HOSTS: [&str; 3] = [
    "teams.microsoft.com",
    "teams.cloud.microsoft",
    "teams.live.com",
];
/// The host of a `msteams:` link that names none.
const DEFAULT_HOST: &str = "teams.microsoft.com";
/// The most people a link may name; more are dropped.
const MAX_USERS: usize = 50;

/// What a Teams link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamsLink {
    /// A meeting join link (`/l/meetup-join/...`, `/meet/<code>`) as an https URL: the pre-join
    /// screen.
    Meeting { url: String },
    /// An existing chat (`/l/chat/19:...@thread.v2/...`).
    Chat { id: String },
    /// A chat with these people (`/l/chat/0/0?users=...`): emails, object ids or MRIs. `topic` is
    /// the `topicName` of a new group.
    ChatWith {
        users: Vec<String>,
        topic: Option<String>,
    },
    /// A channel (`/l/channel/<id>/<name>`).
    Channel { id: String, name: String },
    /// A message in a chat or channel (`/l/message/<id>/<message>`). `parent` is the thread root
    /// of a channel reply, `time_ms` the `createdTime` (else the message id, which is a time).
    Message {
        conv: String,
        id: String,
        parent: Option<String>,
        time_ms: Option<i64>,
    },
    /// A team (`/l/team/<general channel>/conversations`): its General channel.
    Team { channel: String },
    /// A call to these people (`/l/call/0/0?users=...`).
    Call { users: Vec<String>, video: bool },
    /// A Teams link IronTeams has no screen for (apps, tabs, tasks, files, anything unknown): the
    /// browser opens `url`. `what` names the kind for the log.
    Browser { url: String, what: String },
}

impl TeamsLink {
    /// The kind, for the log.
    pub fn kind(&self) -> &'static str {
        match self {
            TeamsLink::Meeting { .. } => "meeting",
            TeamsLink::Chat { .. } => "chat",
            TeamsLink::ChatWith { .. } => "chat-with",
            TeamsLink::Channel { .. } => "channel",
            TeamsLink::Message { .. } => "message",
            TeamsLink::Team { .. } => "team",
            TeamsLink::Call { .. } => "call",
            TeamsLink::Browser { .. } => "browser",
        }
    }

    /// What the log may say about the link's ids: each one cut short ([`short_id`]), people only
    /// as a count. Never a name, an email or a whole id.
    pub fn log_ids(&self) -> String {
        match self {
            TeamsLink::Meeting { url } => short_id(&decode(meeting_id(url), false)),
            TeamsLink::Chat { id } => short_id(id),
            TeamsLink::ChatWith { users, .. } | TeamsLink::Call { users, .. } => {
                format!("{} people", users.len())
            }
            TeamsLink::Channel { id, .. } => short_id(id),
            TeamsLink::Message { conv, id, .. } => {
                format!("{} / {}", short_id(conv), short_id(id))
            }
            TeamsLink::Team { channel } => short_id(channel),
            TeamsLink::Browser { what, .. } => what.clone(),
        }
    }
}

/// The part of a meeting URL that names the meeting: the segment after `meetup-join/` or `meet/`.
fn meeting_id(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.rsplit_once("meetup-join/")
        .or_else(|| path.rsplit_once("/meet/"))
        .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
        .unwrap_or("")
}

/// The first characters of an id and an ellipsis: enough to tell two apart in a log, not enough
/// to find the chat.
pub fn short_id(id: &str) -> String {
    const KEEP: usize = 8;
    let mut chars = id.chars();
    let head: String = chars.by_ref().take(KEEP).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Whether `arg`, a command-line argument, is a link this module reads (a `msteams:` URL or an
/// https URL on a Teams host): a launch with one hands it to the running instance.
pub fn is_link_arg(arg: &str) -> bool {
    parse(arg).is_some()
}

/// Reads a link. `None` when it is not a `msteams:` URL or an https URL on a Teams host.
pub fn parse(input: &str) -> Option<TeamsLink> {
    let parts = split(input.trim())?;
    Some(classify(&parts))
}

/// A link cut into host, path and query, nothing decoded yet.
#[derive(Debug, PartialEq, Eq)]
struct Parts {
    host: &'static str,
    /// Without the leading `/`.
    path: String,
    query: String,
}

/// The scheme of `s` (up to the first `:`) when it equals `scheme`, ignoring case, and what
/// follows it.
fn after_scheme<'a>(s: &'a str, scheme: &str) -> Option<&'a str> {
    let head = s.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &s[scheme.len()..])
        .and_then(|r| r.strip_prefix(':'))
}

fn split(input: &str) -> Option<Parts> {
    split_at_depth(input, 0)
}

/// `authority/path?query#fragment` into the authority and what follows it. An empty authority
/// (`msteams:///l/...`) is the default host.
fn authority_and_tail(s: &str) -> (&str, &str) {
    let (authority, tail) = s.split_at(s.find(['/', '?', '#']).unwrap_or(s.len()));
    (
        if authority.is_empty() {
            DEFAULT_HOST
        } else {
            authority
        },
        tail,
    )
}

/// `depth` stops a launcher link whose `url` is a launcher link from looping.
fn split_at_depth(input: &str, depth: u8) -> Option<Parts> {
    let (authority, tail) = if let Some(rest) = after_scheme(input, "msteams") {
        // `msteams:https://...` and `msteams://teams.microsoft.com/l/...` name the host,
        // `msteams:/l/...` and `msteams:l/...` do not.
        let named = match after_scheme(rest, "https") {
            Some(inner) => inner.strip_prefix("//"),
            None => rest.strip_prefix("//"),
        };
        match named {
            Some(named) => authority_and_tail(named),
            None => (DEFAULT_HOST, rest),
        }
    } else {
        authority_and_tail(after_scheme(input, "https")?.strip_prefix("//")?)
    };
    let host = HOSTS.iter().find(|h| authority.eq_ignore_ascii_case(h))?;
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (tail, None),
    };
    let (path, query) = before_fragment
        .split_once('?')
        .unwrap_or((before_fragment, ""));
    let path = path.trim_start_matches('/');
    // The route in the fragment: `/_#/l/...` and `/v2/?meetingjoin=true#/l/...`.
    if let Some(fragment) = fragment.filter(|f| f.starts_with('/'))
        && matches!(path.trim_end_matches('/'), "" | "_" | "v2")
    {
        let (path, query) = fragment.split_once('?').unwrap_or((fragment, ""));
        return Some(Parts {
            host,
            path: path.trim_start_matches('/').to_owned(),
            query: query.to_owned(),
        });
    }
    // A meeting invite's launcher page: the real route is its `url` parameter.
    if depth == 0
        && path.eq_ignore_ascii_case("dl/launcher/launcher.html")
        && let Some(url) = query_get(query, "url")
        && url.starts_with('/')
    {
        return split_at_depth(&format!("https://{host}{url}"), depth + 1);
    }
    Some(Parts {
        host,
        path: path.to_owned(),
        query: query.to_owned(),
    })
}

fn classify(parts: &Parts) -> TeamsLink {
    let url = canonical_url(parts);
    let segments: Vec<String> = parts
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| decode(s, false))
        .collect();
    let seg = |i: usize| segments.get(i).map(String::as_str).unwrap_or("");
    let q = |name: &str| query_get(&parts.query, name).filter(|v| !v.is_empty());
    let browser = |what: &str| TeamsLink::Browser {
        url: url.clone(),
        what: what.to_owned(),
    };
    if seg(0).eq_ignore_ascii_case("meet") {
        return if seg(1).is_empty() {
            browser("meet")
        } else {
            TeamsLink::Meeting { url }
        };
    }
    if !seg(0).eq_ignore_ascii_case("l") {
        return browser("other");
    }
    let kind = seg(1).to_ascii_lowercase();
    match kind.as_str() {
        "meetup-join" if !seg(2).is_empty() => TeamsLink::Meeting { url },
        "chat" => {
            let id = seg(2);
            if is_thread(id) {
                TeamsLink::Chat { id: id.to_owned() }
            } else {
                match users(&parts.query) {
                    users if !users.is_empty() => TeamsLink::ChatWith {
                        users,
                        topic: q("topicName"),
                    },
                    _ => browser("chat"),
                }
            }
        }
        "channel" if is_thread(seg(2)) => TeamsLink::Channel {
            id: seg(2).to_owned(),
            name: seg(3).to_owned(),
        },
        "message" if is_thread(seg(2)) && is_digits(seg(3)) => {
            let id = seg(3).to_owned();
            TeamsLink::Message {
                conv: seg(2).to_owned(),
                parent: q("parentMessageId").filter(|p| is_digits(p) && *p != id),
                time_ms: q("createdTime")
                    .and_then(|t| t.parse().ok())
                    .or_else(|| id.parse().ok()),
                id,
            }
        }
        "team" if is_thread(seg(2)) => TeamsLink::Team {
            channel: seg(2).to_owned(),
        },
        "call" => match users(&parts.query) {
            users if !users.is_empty() => TeamsLink::Call {
                users,
                video: q("withVideo").is_some_and(|v| v.eq_ignore_ascii_case("true")),
            },
            _ => browser("call"),
        },
        "entity" | "app" => browser("app"),
        "file" | "stage" | "task" | "meeting-chat" => browser(&kind),
        _ => browser("other"),
    }
}

/// The https URL a Teams link stands for, for the pre-join screen and the browser.
fn canonical_url(parts: &Parts) -> String {
    let mut url = format!("https://{}/{}", parts.host, parts.path);
    if !parts.query.is_empty() {
        url.push('?');
        url.push_str(&parts.query);
    }
    url
}

/// The MRI of a person a link names when the link says it: `8:orgid:<oid>` as it is, a bare object
/// id (a GUID) as `8:orgid:<oid>`. An email needs the directory, so it is `None` here.
pub fn user_mri(user: &str) -> Option<String> {
    let user = user.trim();
    if user.starts_with("8:") && user.len() > 2 {
        return Some(user.to_owned());
    }
    let groups: Vec<&str> = user.split('-').collect();
    let is_guid = groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, len)| g.len() == len && g.bytes().all(|b| b.is_ascii_hexdigit()));
    is_guid.then(|| format!("8:orgid:{}", user.to_ascii_lowercase()))
}

/// The phone number of a `tel:` link (`tel:+20-100-123-4567;phone-context=x`): its digits with a
/// leading `+` kept, the visual separators and the parameters left out. `None` when the link is
/// not `tel:` or holds fewer than 3 or more than 15 digits.
pub fn tel_number(url: &str) -> Option<String> {
    let rest = strip_scheme(url, "tel:")?;
    let number = decode(rest.split(';').next().unwrap_or(""), false);
    let mut out = String::new();
    for (i, c) in number.trim().chars().enumerate() {
        match c {
            '+' if i == 0 => out.push(c),
            '0'..='9' => out.push(c),
            ' ' | '.' | '-' | '(' | ')' => {}
            _ => return None,
        }
    }
    (3..=15)
        .contains(&out.chars().filter(char::is_ascii_digit).count())
        .then_some(out)
}

/// The address of a `sip:` or `sips:` link (`sip:ann@example.com;transport=tls`): `user@host`
/// without the parameters. `None` when it is not one or has no user and host.
pub fn sip_address(url: &str) -> Option<String> {
    let rest = strip_scheme(url, "sip:").or_else(|| strip_scheme(url, "sips:"))?;
    let address = decode(rest.split([';', '?']).next().unwrap_or(""), false);
    let (user, host) = address.trim().split_once('@')?;
    let sane = |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    (sane(user) && sane(host) && !host.contains('@')).then(|| format!("{user}@{host}"))
}

/// A Teams call link to one person's address (`/l/call/0/0?users=...`), which the router
/// ([`parse`]) reads as a call to them: IronTeams opens their chat, where Call is one press away.
pub fn call_link_for(address: &str) -> String {
    let mut users = String::new();
    for b in address.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            users.push(b as char);
        } else {
            users.push_str(&format!("%{b:02X}"));
        }
    }
    format!("https://{DEFAULT_HOST}/l/call/0/0?users={users}")
}

/// What follows `scheme` (`tel:`, compared without case) at the start of `url`.
fn strip_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    let url = url.trim();
    let head = url.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &url[scheme.len()..])
}

/// A chat or channel id: `19:...@thread.v2`, `19:...@unq.gbl.spaces`, `48:notes`.
fn is_thread(id: &str) -> bool {
    (id.starts_with("19:") || id.starts_with("48:")) && id.len() > 3
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The people of `users=a,b`: trimmed, without repeats, at most [`MAX_USERS`].
fn users(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for user in query_get(query, "users").unwrap_or_default().split(',') {
        let user = user.trim();
        if !user.is_empty() && !out.iter().any(|u| u.eq_ignore_ascii_case(user)) {
            out.push(user.to_owned());
        }
    }
    out.truncate(MAX_USERS);
    out
}

/// The decoded value of the first `name=` in `query` (the name compared without case).
fn query_get(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        decode(key, true)
            .eq_ignore_ascii_case(name)
            .then(|| decode(value, true))
    })
}

/// Percent-decoding (`%3a` to `:`); `plus_is_space` for a query. Bytes that are not UTF-8 become
/// U+FFFD, a `%` not followed by two hex digits stays.
fn decode(s: &str, plus_is_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let pair = bytes.get(i + 1).zip(bytes.get(i + 2));
        match (bytes[i], pair) {
            (b'%', Some((&hi, &lo))) if hex(hi).is_some() && hex(lo).is_some() => {
                out.push((hex(hi).unwrap_or(0) << 4) | hex(lo).unwrap_or(0));
                i += 3;
            }
            (b'+', _) if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tel_link_gives_its_number_without_separators_or_parameters() {
        assert_eq!(
            tel_number("tel:+20-100-123-4567").as_deref(),
            Some("+201001234567")
        );
        assert_eq!(
            tel_number("TEL:+1%20(555)%20010-0000;phone-context=x").as_deref(),
            Some("+15550100000")
        );
        assert_eq!(
            tel_number("tel:0100 123 4567").as_deref(),
            Some("01001234567")
        );
        assert_eq!(tel_number("tel:12"), None, "too short");
        assert_eq!(tel_number("tel:1234567890123456"), None, "too long");
        assert_eq!(tel_number("tel:555-CALL-NOW"), None, "letters");
        assert_eq!(tel_number("tel:"), None);
        assert_eq!(tel_number("https://example.com/tel:5550100"), None);
        assert_eq!(tel_number("mailto:a@b.c"), None);
    }

    #[test]
    fn a_sip_link_gives_the_address() {
        assert_eq!(
            sip_address("sip:ann@example.com").as_deref(),
            Some("ann@example.com")
        );
        assert_eq!(
            sip_address("SIPS:ann%40example.com;transport=tls").as_deref(),
            Some("ann@example.com")
        );
        assert_eq!(
            sip_address("sip:ann@example.com?subject=hi").as_deref(),
            Some("ann@example.com")
        );
        assert_eq!(sip_address("sip:ann"), None, "no host");
        assert_eq!(sip_address("sip:@example.com"), None, "no user");
        assert_eq!(sip_address("sip:"), None);
        assert_eq!(sip_address("tel:+2010012"), None);
    }

    #[test]
    fn a_call_link_for_an_address_reads_back_as_a_call_to_that_address() {
        for address in ["ann@example.com", "ann+tag@example.com"] {
            let link = call_link_for(address);
            assert_eq!(
                parse(&link),
                Some(TeamsLink::Call {
                    users: vec![address.to_owned()],
                    video: false
                }),
                "{link}"
            );
        }
    }

    const CHAT: &str = "19:abc123def456@thread.v2";

    fn kind(url: &str) -> &'static str {
        parse(url)
            .unwrap_or_else(|| panic!("not parsed: {url}"))
            .kind()
    }

    #[test]
    fn a_meeting_join_link_in_every_form() {
        let https = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_NzU5%40thread.v2/0?context=%7b%22Tid%22%3a%221%22%7d";
        let expect = TeamsLink::Meeting { url: https.into() };
        assert_eq!(parse(https), Some(expect.clone()));
        assert_eq!(
            parse(&https.replace("https://teams.microsoft.com/", "msteams:/")),
            Some(expect.clone())
        );
        assert_eq!(
            parse(&https.replace("https:", "msteams:")),
            Some(expect.clone())
        );
        assert_eq!(
            parse(&https.replace("https:", "MSTEAMS:")),
            Some(expect.clone())
        );
        assert_eq!(
            parse(&https.replace(
                "https://teams.microsoft.com",
                "msteams:https://teams.microsoft.com"
            )),
            Some(expect)
        );
    }

    #[test]
    fn the_short_meeting_link_and_the_other_hosts() {
        for url in [
            "https://teams.microsoft.com/meet/1234567890123?p=abc",
            "https://teams.live.com/meet/1234567890123?p=abc",
            "https://teams.cloud.microsoft/l/meetup-join/19%3ameeting_x%40thread.v2/0",
            "msteams://teams.live.com/meet/1234567890123?p=abc",
        ] {
            assert_eq!(kind(url), "meeting", "{url}");
        }
        // The meeting URL keeps its own host and query.
        assert_eq!(
            parse("msteams://teams.live.com/meet/123?p=a%20b"),
            Some(TeamsLink::Meeting {
                url: "https://teams.live.com/meet/123?p=a%20b".into()
            })
        );
        assert_eq!(kind("https://teams.microsoft.com/meet/"), "browser");
    }

    #[test]
    fn the_launcher_and_fragment_forms_of_a_meeting_link() {
        let launcher = "https://teams.microsoft.com/dl/launcher/launcher.html?url=%2F_%23%2Fl%2Fmeetup-join%2F19%3Ameeting_NzU5%40thread.v2%2F0%3Fcontext%3D%257b%257d&type=meetup-join&deeplinkId=x&directDl=true";
        assert_eq!(
            parse(launcher),
            Some(TeamsLink::Meeting {
                url: "https://teams.microsoft.com/l/meetup-join/19:meeting_NzU5@thread.v2/0?context=%7b%7d"
                    .into()
            })
        );
        assert_eq!(
            kind("https://teams.microsoft.com/_#/l/meetup-join/19%3ameeting_x%40thread.v2/0"),
            "meeting"
        );
        assert_eq!(
            kind(
                "https://teams.microsoft.com/v2/?meetingjoin=true#/l/meetup-join/19%3ameeting_x%40thread.v2/0"
            ),
            "meeting"
        );
        // A launcher inside a launcher is not followed twice.
        let nested = "https://teams.microsoft.com/dl/launcher/launcher.html?url=%2Fdl%2Flauncher%2Flauncher.html%3Furl%3D%252Fl%252Fchat%252F0%252F0";
        assert_eq!(kind(nested), "browser");
    }

    #[test]
    fn a_chat_by_id() {
        assert_eq!(
            parse("https://teams.microsoft.com/l/chat/19%3Aabc123def456%40thread.v2/0?tenantId=t"),
            Some(TeamsLink::Chat { id: CHAT.into() })
        );
        assert_eq!(
            parse("msteams:/l/chat/19:abc123def456@thread.v2/conversations"),
            Some(TeamsLink::Chat { id: CHAT.into() })
        );
        assert_eq!(kind("msteams:/l/chat/48:notes/0"), "chat");
    }

    #[test]
    fn a_chat_with_people_and_a_topic() {
        assert_eq!(
            parse(
                "https://teams.microsoft.com/l/chat/0/0?users=ann%40contoso.com,8:orgid:1111,ann@contoso.com&topicName=Q3%20plan+review&message=hi"
            ),
            Some(TeamsLink::ChatWith {
                users: vec!["ann@contoso.com".into(), "8:orgid:1111".into()],
                topic: Some("Q3 plan review".into()),
            })
        );
        assert_eq!(
            parse("msteams:/l/chat/0/0?users=bob@contoso.com"),
            Some(TeamsLink::ChatWith {
                users: vec!["bob@contoso.com".into()],
                topic: None,
            })
        );
        // No id and nobody named: nothing to open.
        assert_eq!(kind("msteams:/l/chat/0/0"), "browser");
        assert_eq!(kind("msteams:/l/chat/0/0?users=,,"), "browser");
    }

    #[test]
    fn a_channel_with_its_name() {
        assert_eq!(
            parse(
                "https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/Release%20plan?groupId=g&tenantId=t"
            ),
            Some(TeamsLink::Channel {
                id: "19:abc@thread.tacv2".into(),
                name: "Release plan".into(),
            })
        );
        assert_eq!(
            parse("msteams:/l/channel/19%3Aabc%40thread.tacv2"),
            Some(TeamsLink::Channel {
                id: "19:abc@thread.tacv2".into(),
                name: String::new(),
            })
        );
        assert_eq!(kind("msteams:/l/channel/xyz/General"), "browser");
    }

    #[test]
    fn a_message_in_a_channel_or_a_chat() {
        assert_eq!(
            parse(
                "https://teams.microsoft.com/l/message/19%3Aabc%40thread.tacv2/1700000000123?tenantId=t&groupId=g&parentMessageId=1699999999000&createdTime=1700000000123&teamName=T&channelName=C"
            ),
            Some(TeamsLink::Message {
                conv: "19:abc@thread.tacv2".into(),
                id: "1700000000123".into(),
                parent: Some("1699999999000".into()),
                time_ms: Some(1700000000123),
            })
        );
        // The message id is a time too; a parent equal to the message is no parent.
        assert_eq!(
            parse(
                "msteams:/l/message/19%3Aabc%40thread.v2/1700000000123?parentMessageId=1700000000123"
            ),
            Some(TeamsLink::Message {
                conv: "19:abc@thread.v2".into(),
                id: "1700000000123".into(),
                parent: None,
                time_ms: Some(1700000000123),
            })
        );
        assert_eq!(
            kind("msteams:/l/message/19%3Aabc%40thread.v2/notanumber"),
            "browser"
        );
        assert_eq!(kind("msteams:/l/message/19%3Aabc%40thread.v2"), "browser");
    }

    #[test]
    fn a_team_and_a_call() {
        assert_eq!(
            parse(
                "https://teams.microsoft.com/l/team/19%3Aabc%40thread.tacv2/conversations?groupId=g&tenantId=t"
            ),
            Some(TeamsLink::Team {
                channel: "19:abc@thread.tacv2".into()
            })
        );
        assert_eq!(
            parse("msteams:/l/call/0/0?users=ann@contoso.com&withVideo=true&source=x"),
            Some(TeamsLink::Call {
                users: vec!["ann@contoso.com".into()],
                video: true
            })
        );
        assert_eq!(
            parse("msteams:/l/call/0/0?users=8:orgid:1111"),
            Some(TeamsLink::Call {
                users: vec!["8:orgid:1111".into()],
                video: false
            })
        );
        assert_eq!(kind("msteams:/l/call/0/0"), "browser");
    }

    #[test]
    fn apps_files_and_the_unknown_go_to_the_browser() {
        let entity = "https://teams.microsoft.com/l/entity/appid/entityid?webUrl=x";
        assert_eq!(
            parse(entity),
            Some(TeamsLink::Browser {
                url: entity.into(),
                what: "app".into()
            })
        );
        for (url, what) in [
            ("msteams:/l/app/appid", "app"),
            ("msteams:/l/file/abc?fileType=docx", "file"),
            ("msteams:/l/task/appid?url=x", "task"),
            ("msteams:/l/somethingnew/x", "other"),
            ("https://teams.microsoft.com/", "other"),
            ("https://teams.microsoft.com/_#/conversations/x", "other"),
        ] {
            match parse(url) {
                Some(TeamsLink::Browser { what: w, .. }) => assert_eq!(w, what, "{url}"),
                other => panic!("{url}: {other:?}"),
            }
        }
        // A msteams: link opened in the browser is the https one, not a link back to us.
        assert_eq!(
            parse("msteams:/l/file/abc?fileType=docx"),
            Some(TeamsLink::Browser {
                url: "https://teams.microsoft.com/l/file/abc?fileType=docx".into(),
                what: "file".into()
            })
        );
    }

    #[test]
    fn what_is_not_a_teams_link() {
        for url in [
            "",
            "hello",
            "https://example.com/l/chat/0/0?users=a@b.c",
            "https://teams.microsoft.com.evil.example/l/meetup-join/x/0",
            "https://evil.example/https://teams.microsoft.com/meet/1",
            "https://user@teams.microsoft.com/meet/1",
            "https://teams.microsoft.com:8443/meet/1",
            "http://teams.microsoft.com/meet/123",
            "teams.microsoft.com/meet/123",
            "msteams://evil.example/l/chat/0/0?users=a@b.c",
            "msteams",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            assert_eq!(parse(url), None, "{url:?}");
            assert!(!is_link_arg(url), "{url:?}");
        }
        assert!(is_link_arg("  msteams:/l/chat/0/0?users=a@b.c  "));
    }

    #[test]
    fn the_log_line_has_short_ids_and_no_people() {
        let link = parse("msteams:/l/message/19%3Aabc123def456%40thread.v2/1700000000123").unwrap();
        assert_eq!(link.kind(), "message");
        assert_eq!(link.log_ids(), "19:abc12… / 17000000…");
        let with = parse("msteams:/l/chat/0/0?users=ann@contoso.com,bob@contoso.com").unwrap();
        assert_eq!(with.log_ids(), "2 people");
        assert!(!with.log_ids().contains("contoso"));
        let meeting = parse("https://teams.microsoft.com/l/meetup-join/19%3ameeting_NzU5ZGE4%40thread.v2/0?context=secret").unwrap();
        assert_eq!(meeting.log_ids(), "19:meeti…");
        assert_eq!(short_id("short"), "short");
        assert_eq!(short_id("12345678"), "12345678");
        assert_eq!(short_id("123456789"), "12345678…");
        assert_eq!(short_id(""), "");
    }

    #[test]
    fn a_person_named_by_object_id_or_mri() {
        assert_eq!(
            user_mri("8:orgid:0a1b2c3d-0000-4000-8000-123456789abc").as_deref(),
            Some("8:orgid:0a1b2c3d-0000-4000-8000-123456789abc")
        );
        assert_eq!(
            user_mri(" 0A1B2C3D-0000-4000-8000-123456789ABC ").as_deref(),
            Some("8:orgid:0a1b2c3d-0000-4000-8000-123456789abc")
        );
        assert_eq!(user_mri("ann@contoso.com"), None);
        assert_eq!(user_mri("8:"), None);
        assert_eq!(user_mri("0a1b2c3d-0000-4000-8000-123456789abz"), None);
        assert_eq!(user_mri("0a1b2c3d00004000800012345678"), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(decode("19%3Aabc%40thread.v2", false), "19:abc@thread.v2");
        assert_eq!(decode("a+b", false), "a+b");
        assert_eq!(decode("a+b", true), "a b");
        assert_eq!(decode("100%", false), "100%");
        assert_eq!(decode("%zz%4", false), "%zz%4");
        assert_eq!(decode("%D9%85", false), "م");
        assert_eq!(decode("%FF", false), "\u{fffd}");
    }
}
