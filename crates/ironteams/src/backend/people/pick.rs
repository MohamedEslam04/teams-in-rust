//! The shared people picker's search (`ui/molecules/person_picker.slint`): calendar attendees,
//! calendar sharing, call forwarding and delegates, and the other places a person is picked.
//! Each picker names itself (`box`); only the newest search is answered, so a slow answer for
//! "Ad" never replaces the one for "Ada".

use super::*;
use crate::data::PickData;
use std::sync::atomic::{AtomicU64, Ordering};

/// The newest search: an answer to an older one is dropped.
static SEQ: AtomicU64 = AtomicU64::new(0);

/// The picker and the text of a `pick-query` argument (`box\u{1f}text`).
pub(super) fn split_pick_query(arg: &str) -> (&str, &str) {
    arg.split_once('\u{1f}').unwrap_or(("", arg))
}

/// The suggestions shown for people found: directory people only (an MRI), each once.
pub(super) fn pick_items(found: Vec<Person>) -> Vec<(Person, String)> {
    let mut seen = BTreeSet::new();
    found
        .into_iter()
        .filter(|p| p.mri.starts_with("8:") && seen.insert(p.mri.clone()))
        .map(|p| {
            let detail = p
                .job_title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| p.email.clone())
                .unwrap_or_default();
            (p, detail)
        })
        .collect()
}

impl Engine {
    pub(super) async fn person_pick_query(self: &Arc<Self>, arg: &str) -> anyhow::Result<()> {
        let (pick_box, text) = split_pick_query(arg);
        let (pick_box, text) = (pick_box.to_owned(), text.to_owned());
        let seq = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let q = text.trim();
        if q.chars().count() < 2 {
            self.ui.person_pick(pick_box, text, Vec::new());
            return Ok(());
        }
        let found = match self.client.search_people(&self.me, q).await {
            Ok(f) => f,
            Err(e) => {
                tracing::info!(picker = %pick_box, error = %teams_proto::logsafe::text(&e.to_string()), "people picker: search failed");
                Vec::new()
            }
        };
        if SEQ.load(Ordering::SeqCst) != seq {
            return Ok(());
        }
        let items: Vec<PickData> = pick_items(found)
            .into_iter()
            .map(|(p, detail)| PickData {
                avatar: self.avatar(&p.mri),
                id: p.mri,
                name: p.display_name,
                email: p.email.unwrap_or_default(),
                detail,
            })
            .collect();
        tracing::debug!(picker = %pick_box, found = items.len(), "people picker: answered");
        self.ui.person_pick(pick_box, text, items);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(mri: &str, name: &str, email: Option<&str>, title: Option<&str>) -> Person {
        Person {
            mri: mri.into(),
            display_name: name.into(),
            email: email.map(str::to_owned),
            job_title: title.map(str::to_owned),
            department: None,
        }
    }

    #[test]
    fn the_argument_names_the_picker_and_the_text() {
        assert_eq!(
            split_pick_query("cal-required\u{1f}Ada"),
            ("cal-required", "Ada")
        );
        assert_eq!(split_pick_query("Ada"), ("", "Ada"));
    }

    #[test]
    fn suggestions_are_directory_people_once_with_a_second_line() {
        let items = pick_items(vec![
            person(
                "8:orgid:a",
                "Ada",
                Some("ada@contoso.com"),
                Some("Engineer"),
            ),
            person(
                "8:orgid:a",
                "Ada",
                Some("ada@contoso.com"),
                Some("Engineer"),
            ),
            person("8:orgid:b", "Bob", Some("bob@contoso.com"), Some(" ")),
            person("28:bot", "A bot", None, None),
        ]);
        let shown: Vec<(&str, &str)> = items
            .iter()
            .map(|(p, d)| (p.mri.as_str(), d.as_str()))
            .collect();
        assert_eq!(
            shown,
            vec![("8:orgid:a", "Engineer"), ("8:orgid:b", "bob@contoso.com")]
        );
    }
}
