//! The words of a member line ("Ahmed added Sara and Omar"), made when the line is drawn: a row
//! stored long ago gets them too, and a name that arrives later redraws it. An id is never shown.

use super::Engine;
use super::util::is_bot_mri;
use std::collections::HashMap;
use std::sync::Arc;
use store::MessageRow;
use teams_proto::thread_activity::{MemberChange, MemberLine, parse_members};

/// A list names everyone up to this many people, a longer one only the first `NAMED`.
const NAME_ALL: usize = 4;
const NAMED: usize = 3;

/// "Sara", "Sara and Omar", "Sara, Omar and 9 others"; `None` when no name is known. The user
/// comes first, as `me` ("You" or "you").
fn list(
    line: &MemberLine,
    me_mri: &str,
    me: &str,
    names: &HashMap<String, String>,
) -> Option<String> {
    let mut known: Vec<&str> = Vec::new();
    if line.who.iter().any(|m| m.mri == me_mri) {
        known.push(me);
    }
    let others = line.who.iter().filter(|m| m.mri != me_mri);
    known.extend(others.filter_map(|m| names.get(&m.mri).map(String::as_str)));
    if known.is_empty() {
        return None;
    }
    let total = line.who.len();
    if known.len() < total || total > NAME_ALL {
        known.truncate(NAMED);
    }
    let last = match total - known.len() {
        0 => known.pop()?.to_owned(),
        1 => "1 other".to_owned(),
        n => format!("{n} others"),
    };
    if known.is_empty() {
        return Some(last);
    }
    Some(format!("{} and {last}", known.join(", ")))
}

/// The sentence of `line` with the names known (by MRI). `None` when it would name nobody: the
/// line keeps the plain sentence of its type.
fn sentence(line: &MemberLine, me: &str, names: &HashMap<String, String>) -> Option<String> {
    let subject = list(line, me, "You", names);
    let by = line.by.as_deref().and_then(|b| {
        if b == me {
            Some("You")
        } else {
            names.get(b).map(String::as_str)
        }
    });
    let were = if line.who.len() > 1 || line.who[0].mri == me {
        "were"
    } else {
        "was"
    };
    let object = || {
        list(line, me, "you", names).unwrap_or_else(|| match line.who.as_slice() {
            [one] if is_bot_mri(&one.mri) => "an app".into(),
            [_] => "a member".into(),
            all => format!("{} members", all.len()),
        })
    };
    Some(match (line.change, by) {
        (MemberChange::Joined, _) => format!("{} joined", subject?),
        (MemberChange::Left, _) => format!("{} left the chat", subject?),
        (MemberChange::Added, Some(by)) => format!("{by} added {}", object()),
        (MemberChange::Added, None) => format!("{} {were} added to the chat", subject?),
        (MemberChange::Removed, Some(by)) => format!("{by} removed {}", object()),
        // Not said who did it: they may as well have left.
        (MemberChange::Removed, None) if line.by.is_none() => {
            format!("{} left the chat", subject?)
        }
        (MemberChange::Removed, None) => format!("{} {were} removed from the chat", subject?),
    })
}

impl Engine {
    /// What the member line `r` says with people's names; `None` for other rows and while nobody
    /// in it is known. The people not known yet are looked up once, in the background, and the
    /// messages are drawn again when they arrive (`fetch_names`).
    pub(super) fn member_line(self: &Arc<Self>, r: &MessageRow) -> Option<String> {
        let line = parse_members(&r.message_type, &r.content_html)?;
        let ids: Vec<String> = line
            .by
            .iter()
            .chain(line.who.iter().map(|m| &m.mri))
            .filter(|m| **m != self.me)
            .cloned()
            .collect();
        let known = self.store.lock().unwrap().display_names(&ids);
        // Never an id, not even one that was stored or sent as somebody's name.
        let readable = |mri: &str, name: &str| !name.trim().is_empty() && name.trim() != mri;
        let mut names: HashMap<String, String> = known
            .unwrap_or_default()
            .into_iter()
            .filter(|(mri, name)| readable(mri, name))
            .collect();
        for m in &line.who {
            if let Some(name) = m.name.as_ref().filter(|n| readable(&m.mri, n)) {
                names.entry(m.mri.clone()).or_insert_with(|| name.clone());
            }
        }
        let missing = ids.into_iter().filter(|m| !names.contains_key(m)).collect();
        self.fetch_names(missing);
        sentence(&line, &self.me, &names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::thread_activity::Member;

    const ME: &str = "8:orgid:me";

    fn said(change: MemberChange, by: Option<&str>, who: &[&str]) -> Option<String> {
        let line = MemberLine {
            change,
            by: by.map(Into::into),
            who: who
                .iter()
                .map(|m| Member {
                    mri: (*m).into(),
                    name: None,
                })
                .collect(),
        };
        let names = [
            ("8:a", "Ahmed"),
            ("8:s", "Sara"),
            ("8:o", "Omar"),
            ("8:m", "Mona"),
            ("8:h", "Hany"),
        ]
        .map(|(m, n)| (m.to_string(), n.to_string()));
        sentence(&line, ME, &names.into())
    }

    #[test]
    fn a_list_names_four_people_and_counts_the_rest_of_a_longer_one() {
        use MemberChange::Added;
        let by = Some("8:a");
        for (who, expected) in [
            (vec!["8:s", "8:o", "8:m"], "Ahmed added Sara, Omar and Mona"),
            (
                vec!["8:s", "8:o", "8:m", "8:h"],
                "Ahmed added Sara, Omar, Mona and Hany",
            ),
            (
                vec!["8:s", "8:o", "8:m", "8:h", ME],
                "Ahmed added you, Sara, Omar and 2 others",
            ),
            (vec!["8:s", "8:x"], "Ahmed added Sara and 1 other"),
            (vec!["8:x", "8:y"], "Ahmed added 2 members"),
            (vec!["28:x"], "Ahmed added an app"),
        ] {
            assert_eq!(said(Added, by, &who).as_deref(), Some(expected));
        }
    }

    #[test]
    fn who_did_it_may_be_unknown_or_unsaid() {
        use MemberChange::{Added, Joined, Left, Removed};
        for (change, by, who, expected) in [
            (
                Added,
                Some("8:x"),
                vec!["8:s"],
                "Sara was added to the chat",
            ),
            (Added, Some("8:x"), vec![ME], "You were added to the chat"),
            (
                Added,
                None,
                vec!["8:s", "8:o"],
                "Sara and Omar were added to the chat",
            ),
            (
                Removed,
                Some("8:x"),
                vec!["8:s"],
                "Sara was removed from the chat",
            ),
            (Removed, None, vec!["8:s"], "Sara left the chat"),
            (Removed, Some(ME), vec!["8:s"], "You removed Sara"),
            (Joined, None, vec!["8:s", ME], "You and Sara joined"),
            (Left, None, vec![ME], "You left the chat"),
        ] {
            assert_eq!(said(change, by, &who).as_deref(), Some(expected));
        }
        assert_eq!(said(Joined, None, &["8:x"]), None);
        assert_eq!(said(Added, Some("8:x"), &["8:y"]), None);
    }
}
