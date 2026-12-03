//! Teams links opened in IronTeams: `msteams:` URLs and Teams https links, from a launch that was
//! given one or a second launch that handed one over (`instance`), arriving as `Cmd::OpenLink`.
//!
//! Reading a link is `crate::teams_link`; this says what each kind does, reusing the screens that
//! already exist: the pre-join screen of the calendar's Join, the chat list's chats and channels,
//! search's "go to message" and New chat. A kind without a screen of its own (apps, tabs, files,
//! anything unknown) opens in the browser. Every link is logged once at INFO, with its kind and
//! shortened ids and never a name or an email.

use super::Engine;
use crate::teams_link::{self, TeamsLink};
use std::sync::Arc;
use teams_proto::people::Person;

impl Engine {
    pub(super) async fn open_link(self: &Arc<Self>, raw: &str) -> anyhow::Result<()> {
        let Some(link) = teams_link::parse(raw) else {
            tracing::warn!("link: not a Teams link, ignored");
            return Ok(());
        };
        tracing::info!(kind = link.kind(), ids = %link.log_ids(), "link: opening");
        match link {
            TeamsLink::Meeting { url } => {
                // The pre-join screen: the person still presses Join. Without native calls the
                // browser joins.
                if !self.call_prejoin_link("Meeting", &url) {
                    self.link_in_browser(&url, "meeting");
                }
            }
            TeamsLink::Chat { id } => {
                self.ui.show_view("chat");
                self.open_conversation_or(&id, "").await?;
            }
            TeamsLink::Channel { id, name } => {
                self.ui.show_view("chat");
                self.open_conversation_or(&id, &name).await?;
            }
            // The team's General channel: the id in the link is its own.
            TeamsLink::Team { channel } => {
                self.ui.show_view("chat");
                self.open_conversation_or(&channel, "").await?;
            }
            TeamsLink::Message {
                conv,
                id,
                parent,
                time_ms,
            } => {
                self.go_to_message(&conv, &id, time_ms.unwrap_or(0), parent.as_deref())
                    .await?;
            }
            TeamsLink::ChatWith { users, topic } => {
                self.ui.show_view("chat");
                self.open_link_people(&users, topic.as_deref().unwrap_or(""))
                    .await?;
            }
            // A call to people opens their chat, where Call is one press away: a link must not
            // ring someone by itself. With one person, the chat's banner offers the call.
            TeamsLink::Call { users, video } => {
                tracing::info!(video, "link: a call link opens the chat, not the call");
                self.ui.show_view("chat");
                let people = self.open_link_people(&users, "").await?;
                #[cfg(feature = "calls")]
                if let Some((cmd, text, button)) = call_offer(&self.me, &people, video) {
                    tracing::info!(video, "link: the chat's banner offers the call");
                    self.ui.call_link_prompt(text, button, cmd);
                }
                #[cfg(not(feature = "calls"))]
                let _ = people;
            }
            TeamsLink::Browser { url, what } => self.link_in_browser(&url, &what),
        }
        Ok(())
    }

    fn link_in_browser(&self, url: &str, what: &str) {
        match crate::external::open(url) {
            Ok(()) => tracing::info!(what, "link: no screen for it here, opened in the browser"),
            Err(err) => tracing::warn!(%err, what, "link: could not open the browser"),
        }
    }

    /// The chat with the people a link names, or a notice when none of them can be found. Returns
    /// the people found.
    async fn open_link_people(
        self: &Arc<Self>,
        users: &[String],
        topic: &str,
    ) -> anyhow::Result<Vec<Person>> {
        let people = self.link_people(users).await;
        if people.is_empty() {
            self.ui
                .banner("IronTeams could not find the people in that link.".into());
            return Ok(people);
        }
        if people.len() < users.len() {
            tracing::info!(
                named = users.len(),
                found = people.len(),
                "link: some people were not found"
            );
        }
        self.open_chat_with_people(people.clone(), topic).await?;
        Ok(people)
    }

    /// The people a link names: an `8:orgid:` MRI or an object id as it is (with the name the
    /// store knows), an email through the directory. Those that cannot be found are left out.
    async fn link_people(self: &Arc<Self>, users: &[String]) -> Vec<Person> {
        let mut found: Vec<Person> = Vec::new();
        for user in users {
            let person = match teams_link::user_mri(user) {
                Some(mri) => Some(self.known_person(&mri)),
                None => self.person_by_email(user).await,
            };
            if let Some(p) = person
                && !found.iter().any(|f| f.mri == p.mri)
            {
                found.push(p);
            }
        }
        found
    }

    fn known_person(&self, mri: &str) -> Person {
        let user = self.store.lock().unwrap().user(mri).ok().flatten();
        Person {
            mri: mri.to_owned(),
            display_name: user
                .as_ref()
                .map(|u| u.display_name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Someone".into()),
            email: user.and_then(|u| u.email),
            job_title: None,
            department: None,
        }
    }

    /// The directory entry whose email is `email`, when there is exactly that.
    async fn person_by_email(&self, email: &str) -> Option<Person> {
        if !email.contains('@') {
            return None;
        }
        match self.client.search_people(&self.me, email).await {
            Ok(list) => list.into_iter().find(|p| {
                p.email
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(email))
            }),
            Err(err) => {
                tracing::warn!(%err, "link: the directory search failed");
                None
            }
        }
    }
}

/// What a call link's chat banner offers (the command its button sends, the banner's text, the
/// button's label): Call (or Video call) when the link named one person other than us, whose 1:1
/// chat is known. A group link only opens the chat (calls from a group chat are not placed here).
#[cfg(feature = "calls")]
fn call_offer(
    me: &str,
    people: &[Person],
    video: bool,
) -> Option<(super::DirectCallCmd, String, &'static str)> {
    let [p] = people else {
        return None;
    };
    if p.mri == me {
        return None;
    }
    let chat = super::util::one_on_one_chat_id(me, &p.mri)?;
    Some(if video {
        (
            super::DirectCallCmd::DialVideo(chat),
            format!("Video call {}?", p.display_name),
            "Video call",
        )
    } else {
        (
            super::DirectCallCmd::DialChat(chat),
            format!("Call {}?", p.display_name),
            "Call",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Cmd;
    use slint::ComponentHandle;
    use std::sync::atomic::Ordering;
    use store::{ConvKind, ConversationRow};

    const CHANNEL: &str = "19:alerts@thread.tacv2";

    struct Harness {
        _app: crate::AppWindow,
        e: Arc<Engine>,
        rt: tokio::runtime::Runtime,
    }

    impl Harness {
        /// An offline engine that knows one channel.
        fn new() -> Harness {
            let app = crate::ui_tests::new_window();
            let ui = crate::ui_api::UiHandle::new(app.as_weak());
            let store = store::Store::open_in_memory().unwrap();
            store
                .upsert_conversation(&ConversationRow {
                    id: CHANNEL.into(),
                    kind: ConvKind::Channel,
                    title: "Alerts".into(),
                    team_id: Some("team".into()),
                    team_name: Some("Ops".into()),
                    last_activity_ms: 1,
                    last_preview: String::new(),
                    unread: false,
                    favorite: false,
                    read_horizon_ms: 0,
                })
                .unwrap();
            let e = Engine::new(
                teams_proto::Client::offline("test").unwrap(),
                store,
                session::Config::default(),
                ui,
                "8:orgid:00000000-0000-4000-8000-000000000001".into(),
                "Me".into(),
            );
            e.offline.store(true, Ordering::Relaxed);
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            Harness { _app: app, e, rt }
        }

        fn link(&self, url: &str) {
            self.rt.block_on(async {
                self.e.clone().handle(Cmd::OpenLink(url.into())).await;
            });
        }

        /// A link clicked in a message.
        fn click(&self, url: &str) {
            self.rt.block_on(async {
                self.e.clone().handle(Cmd::OpenUrl(url.into())).await;
            });
        }

        fn current(&self) -> Option<String> {
            self.e.view.lock().unwrap().current.clone()
        }
    }

    #[test]
    fn a_channel_link_opens_that_channel() {
        let h = Harness::new();
        assert_eq!(h.current(), None);
        h.link("msteams:/l/channel/19%3Aalerts%40thread.tacv2/Alerts?groupId=g&tenantId=t");
        assert_eq!(h.current().as_deref(), Some(CHANNEL));
    }

    /// Whether the desktop was asked to open something that contains `part` (the record is
    /// shared with the other tests, so each asks about its own text).
    fn opened_anything_with(part: &str) -> bool {
        crate::external::suppressed_targets()
            .iter()
            .any(|t| t.contains(part))
    }

    #[test]
    fn a_teams_link_clicked_in_a_message_opens_in_the_app_not_the_browser() {
        let h = Harness::new();
        h.click(
            "https://teams.microsoft.com/l/channel/19%3Aalerts%40thread.tacv2/Alerts?groupId=dl2-g",
        );
        assert_eq!(h.current().as_deref(), Some(CHANNEL));
        assert!(!opened_anything_with("groupId=dl2-g"), "not in the browser");
    }

    #[test]
    fn another_link_clicked_in_a_message_still_opens_the_browser() {
        let h = Harness::new();
        h.click("https://example.invalid/dl-2-docs");
        h.click("https://example.invalid/l/chat/19%3Aalerts%40thread.tacv2/0");
        assert!(opened_anything_with("https://example.invalid/dl-2-docs"));
        assert!(opened_anything_with(
            "https://example.invalid/l/chat/19%3Aalerts%40thread.tacv2/0"
        ));
        assert_eq!(h.current(), None, "not a Teams host: no chat opened");
    }

    #[test]
    fn a_mail_link_goes_to_the_mail_client() {
        let h = Harness::new();
        h.click("mailto:ann@example.invalid?subject=dl-3");
        assert!(opened_anything_with(
            "mailto:ann@example.invalid?subject=dl-3"
        ));
    }

    #[test]
    fn a_phone_link_cannot_call_so_it_says_so_and_opens_nothing() {
        let h = Harness::new();
        h.click("tel:+20-100-123-4567");
        assert_eq!(
            h._app.get_banner(),
            "IronTeams can't call phone numbers yet. Copied +201001234567."
        );
        assert!(!opened_anything_with("201001234567"));
        assert_eq!(h.current(), None);
    }

    #[test]
    fn a_link_that_is_not_a_number_or_an_address_does_nothing() {
        let h = Harness::new();
        h.click("tel:nope-dl3");
        h.click("sip:nobody-dl3");
        h.click("javascript:alert(1)//dl3");
        assert_eq!(h._app.get_banner(), "");
        assert!(!opened_anything_with("dl3"));
    }

    #[test]
    fn a_team_link_opens_its_general_channel() {
        let h = Harness::new();
        h.link(
            "https://teams.microsoft.com/l/team/19%3Aalerts%40thread.tacv2/conversations?groupId=g",
        );
        assert_eq!(h.current().as_deref(), Some(CHANNEL));
    }

    #[test]
    fn a_chat_link_opens_that_chat_even_when_it_is_not_in_the_list() {
        let h = Harness::new();
        h.link("msteams:/l/chat/19%3Aabc%40thread.v2/0");
        assert_eq!(h.current().as_deref(), Some("19:abc@thread.v2"));
    }

    #[test]
    fn apps_files_and_unknown_links_open_in_the_browser_as_https() {
        let h = Harness::new();
        h.link("msteams:/l/file/abc?fileType=docx");
        h.link("https://teams.microsoft.com/l/entity/appid/entityid?webUrl=x");
        let opened = crate::external::suppressed_targets();
        assert!(
            opened.contains(&"https://teams.microsoft.com/l/file/abc?fileType=docx".to_string()),
            "{opened:?}"
        );
        assert!(
            opened.contains(
                &"https://teams.microsoft.com/l/entity/appid/entityid?webUrl=x".to_string()
            ),
            "{opened:?}"
        );
        assert_eq!(h.current(), None);
    }

    #[test]
    fn a_meeting_link_goes_to_the_pre_join_screen_or_else_the_browser() {
        // The calendar's Join does the same: pre-join, and the browser without native calls.
        let h = Harness::new();
        let url = "https://teams.microsoft.com/l/meetup-join/19%3Ameeting_NzU5%40thread.v2/0?context=%7b%7d";
        h.link(&format!("msteams:{}", url.trim_start_matches("https:")));
        assert!(
            h.e.calls.is_in_meeting(url)
                || crate::external::suppressed_targets().contains(&url.to_string())
        );
    }

    #[test]
    fn what_is_not_a_teams_link_does_nothing() {
        let h = Harness::new();
        let before = crate::external::suppressed_targets().len();
        h.link("https://example.com/l/channel/19%3Aalerts%40thread.tacv2/Alerts");
        h.link("msteams://evil.example/l/file/abc");
        assert_eq!(h.current(), None);
        assert_eq!(crate::external::suppressed_targets().len(), before);
    }

    #[test]
    fn people_in_a_link_are_found_by_mri_or_object_id_and_never_twice() {
        let h = Harness::new();
        let people = h.rt.block_on(h.e.link_people(&[
            "8:orgid:0a1b2c3d-0000-4000-8000-123456789abc".into(),
            "0A1B2C3D-0000-4000-8000-123456789ABC".into(),
            "nobody-without-an-at-sign".into(),
        ]));
        assert_eq!(people.len(), 1);
        assert_eq!(
            people[0].mri,
            "8:orgid:0a1b2c3d-0000-4000-8000-123456789abc"
        );
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_call_link_to_one_person_offers_the_call_and_never_dials() {
        use crate::backend::DirectCallCmd;
        const ME: &str = "8:orgid:00000000-0000-4000-8000-000000000001";
        const ADA: &str = "8:orgid:00000000-0000-4000-8000-0000000000a1";
        let ada = Person {
            mri: ADA.into(),
            display_name: "Ada".into(),
            email: None,
            job_title: None,
            department: None,
        };
        let chat = "19:00000000-0000-4000-8000-000000000001_00000000-0000-4000-8000-0000000000a1@unq.gbl.spaces";
        assert_eq!(
            call_offer(ME, std::slice::from_ref(&ada), false),
            Some((
                DirectCallCmd::DialChat(chat.into()),
                "Call Ada?".into(),
                "Call"
            ))
        );
        assert_eq!(
            call_offer(ME, std::slice::from_ref(&ada), true),
            Some((
                DirectCallCmd::DialVideo(chat.into()),
                "Video call Ada?".into(),
                "Video call"
            ))
        );
        let mut bob = ada.clone();
        bob.mri = "8:orgid:00000000-0000-4000-8000-0000000000b2".into();
        assert_eq!(call_offer(ME, &[ada.clone(), bob], false), None, "a group");
        assert_eq!(call_offer(ME, &[], false), None);
        let me = Person {
            mri: ME.into(),
            ..ada
        };
        assert_eq!(call_offer(ME, &[me], false), None, "not ourselves");
    }
}
