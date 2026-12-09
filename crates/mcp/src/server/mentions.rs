//! @mentions in a drafted message (`draft_message`'s `mentions`). The AI names people by id and
//! writes `@Name` in the text where each one goes; this finds those tokens and turns them into the
//! mention spans and `properties.mentions` Teams needs to show the name and notify the person
//! (`teams_proto::mentions`, as the desktop app's composer sends them). Pure: the gateway looks
//! up the names and the members.

use teams_proto::mentions::{Mention, MentionKind, mention_html};

/// The most people one message mentions.
pub const MAX_MENTIONS: usize = 20;

/// Private-use markers around a placeholder, so the text goes through the normal text to HTML
/// conversion (which escapes it) and the placeholders become spans afterwards.
const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';

/// Someone a draft mentions, with the name Teams knows them by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub mri: String,
    pub name: String,
    pub kind: MentionKind,
}

/// The text with each mention token swapped for a placeholder, and the mentions in text order
/// (their `item_id` is the index).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub text: String,
    pub mentions: Vec<Mention>,
}

/// Where `token` first starts a word in `text` (not `me@Sara`), is not followed by more letters
/// and does not overlap a span already taken.
fn find(text: &str, token: &str, taken: &[(usize, usize, usize)]) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(rel) = text[from..].find(token) {
        let start = from + rel;
        let end = start + token.len();
        let word_start = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        let word_end = text[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        let free = !taken.iter().any(|&(s, t, _)| start < t && s < end);
        if word_start && word_end && free {
            return Some((start, end));
        }
        from = start + 1; // `@` is one byte, so this is a character boundary
    }
    None
}

/// Finds `@<full name>`, else `@<first name>`, for every person and swaps it for a placeholder.
/// A person whose token is not in the text is an error that says what to write.
pub fn place(text: &str, people: &[Who]) -> Result<Placed, String> {
    if people.len() > MAX_MENTIONS {
        return Err(format!("a message mentions at most {MAX_MENTIONS} people"));
    }
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (i, w) in people.iter().enumerate() {
        if people[..i].iter().any(|o| o.mri == w.mri) {
            return Err(format!("{} is mentioned twice", w.name));
        }
        let first = w.name.split_whitespace().next().unwrap_or(&w.name);
        let found = [w.name.trim(), first]
            .iter()
            .filter(|n| !n.is_empty())
            .find_map(|n| find(text, &format!("@{n}"), &spans));
        match found {
            Some((start, end)) => spans.push((start, end, i)),
            None => {
                return Err(format!(
                    "write @{} in the text where {} is mentioned",
                    w.name.trim(),
                    w.name.trim()
                ));
            }
        }
    }
    spans.sort_by_key(|&(start, ..)| start);
    let mut out = String::with_capacity(text.len());
    let mut mentions = Vec::with_capacity(spans.len());
    let mut at = 0;
    for (n, &(start, end, i)) in spans.iter().enumerate() {
        out.push_str(&text[at..start]);
        out.push(OPEN);
        out.push_str(&n.to_string());
        out.push(CLOSE);
        at = end;
        mentions.push(Mention {
            item_id: n as u32,
            mri: people[i].mri.clone(),
            // The words written after `@`: what the message shows, as in Teams.
            display_name: text[start + 1..end].to_string(),
            kind: people[i].kind,
        });
    }
    out.push_str(&text[at..]);
    Ok(Placed {
        text: out,
        mentions,
    })
}

/// The person id a name stands for among `known` (person id, name; repeats allowed): the one
/// whose whole name it is, ignoring case and a leading `@`, else the one whose first name it is.
/// No one, or two people, is an error that says what to do; `place` says where IronTeams looked.
pub fn resolve_name(name: &str, known: &[(String, String)], place: &str) -> Result<String, String> {
    let want = name.trim().trim_start_matches('@').trim().to_lowercase();
    if want.is_empty() {
        return Err("an empty name cannot be mentioned".into());
    }
    let fits = |test: &dyn Fn(&str) -> bool| {
        let mut ids: Vec<&(String, String)> = known
            .iter()
            .filter(|(_, n)| test(&n.trim().to_lowercase()))
            .collect();
        ids.sort();
        ids.dedup_by(|a, b| a.0 == b.0);
        ids
    };
    let mut found = fits(&|n| n == want);
    if found.is_empty() {
        found = fits(&|n| n.split_whitespace().next() == Some(want.as_str()));
    }
    match found.as_slice() {
        [(id, _)] => Ok(id.clone()),
        [] => Err(format!(
            "nobody named {} among {place}: give their person id (find_people)",
            name.trim()
        )),
        many => Err(format!(
            "{} could be {}: give the person id of the one you mean",
            name.trim(),
            many.iter()
                .map(|(id, n)| format!("{n} ({id})"))
                .collect::<Vec<_>>()
                .join(" or ")
        )),
    }
}

/// Swaps the placeholders in `html` (made from [`Placed::text`]) for mention spans.
pub fn finish(html: &str, mentions: &[Mention]) -> String {
    let mut out = html.to_string();
    for m in mentions {
        let placeholder = format!("{OPEN}{}{CLOSE}", m.item_id);
        out = out.replace(&placeholder, &mention_html(m.item_id, &m.display_name));
    }
    out
}

/// The preview line naming who Teams notifies.
pub fn preview(people: &[Who]) -> String {
    if people.is_empty() {
        return String::new();
    }
    let names: Vec<String> = people
        .iter()
        .map(|w| match w.kind {
            MentionKind::Channel => format!("everyone in the channel ({})", w.name),
            _ => w.name.clone(),
        })
        .collect();
    format!("\nMentions (Teams notifies them): {}", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(mri: &str, name: &str) -> Who {
        Who {
            mri: mri.into(),
            name: name.into(),
            kind: MentionKind::Person,
        }
    }

    #[test]
    fn full_and_first_names_become_mentions_in_text_order() {
        let people = [
            who("8:orgid:b", "Omar Hassan"),
            who("8:orgid:a", "Sara Ali"),
        ];
        let p = place("@Sara Ali and @Omar, please check", &people).unwrap();
        assert_eq!(
            p.text,
            "\u{E000}0\u{E001} and \u{E000}1\u{E001}, please check"
        );
        assert_eq!(p.mentions[0].mri, "8:orgid:a");
        assert_eq!(p.mentions[0].display_name, "Sara Ali");
        assert_eq!(p.mentions[1].mri, "8:orgid:b");
        assert_eq!(p.mentions[1].display_name, "Omar");
        let html = finish(&render::text_to_teams_html(&p.text), &p.mentions);
        assert!(html.contains(r#"itemid="0">Sara Ali</span>"#), "{html}");
        assert!(html.contains(r#"itemid="1">Omar</span>"#), "{html}");
        assert!(!html.contains('\u{E000}'), "{html}");
    }

    #[test]
    fn arabic_names_and_punctuation_around_them_work() {
        let people = [who("8:orgid:a", "سارة علي")];
        let p = place("شكرا،@سارة علي!", &people).unwrap();
        assert_eq!(p.mentions[0].display_name, "سارة علي");
        assert_eq!(p.text, "شكرا،\u{E000}0\u{E001}!");
    }

    #[test]
    fn a_missing_token_says_what_to_write() {
        let people = [who("8:orgid:a", "Sara Ali")];
        assert_eq!(
            place("hi team", &people),
            Err("write @Sara Ali in the text where Sara Ali is mentioned".into())
        );
        // Inside an email address or a longer word it is not a mention.
        assert!(place("mail me@Sara or @Sarah", &people).is_err());
    }

    #[test]
    fn the_same_person_twice_and_too_many_people_are_refused() {
        let people = [who("8:orgid:a", "Sara"), who("8:orgid:a", "Sara")];
        assert!(place("@Sara @Sara", &people).unwrap_err().contains("twice"));
        let many: Vec<Who> = (0..=MAX_MENTIONS)
            .map(|i| who(&format!("8:orgid:{i}"), &format!("P{i}")))
            .collect();
        assert!(place("x", &many).unwrap_err().contains("at most 20"));
    }

    #[test]
    fn two_people_with_the_same_first_name_take_different_tokens() {
        let people = [who("8:orgid:a", "Sara Ali"), who("8:orgid:b", "Sara Omar")];
        let p = place("@Sara Ali and @Sara Omar", &people).unwrap();
        assert_eq!(p.mentions[0].mri, "8:orgid:a");
        assert_eq!(p.mentions[1].mri, "8:orgid:b");
    }

    #[test]
    fn a_name_is_the_one_person_it_fits() {
        let known = vec![
            ("8:orgid:h".to_string(), "Mahmod Harby".to_string()),
            ("8:orgid:n".to_string(), "Nahed Fathy".to_string()),
            ("8:orgid:h".to_string(), "Mahmod Harby".to_string()),
            ("8:orgid:m".to_string(), "Mahmod Ali".to_string()),
        ];
        let r = |n: &str| resolve_name(n, &known, "here");
        assert_eq!(r("Mahmod Harby"), Ok("8:orgid:h".into()));
        assert_eq!(r("@mahmod harby "), Ok("8:orgid:h".into()));
        assert_eq!(r("Nahed"), Ok("8:orgid:n".into()));
        let two = r("Mahmod").unwrap_err();
        assert!(
            two.contains("Mahmod Ali (8:orgid:m)") && two.contains("Mahmod Harby (8:orgid:h)"),
            "{two}"
        );
        assert_eq!(
            r("Zed"),
            Err("nobody named Zed among here: give their person id (find_people)".into())
        );
        assert!(r(" @ ").is_err());
    }

    #[test]
    fn the_preview_names_who_is_notified() {
        let mut ch = who("19:c@thread.tacv2", "General");
        ch.kind = MentionKind::Channel;
        assert_eq!(
            preview(&[who("8:orgid:a", "Sara Ali"), ch]),
            "\nMentions (Teams notifies them): Sara Ali, everyone in the channel (General)"
        );
        assert_eq!(preview(&[]), "");
    }
}
