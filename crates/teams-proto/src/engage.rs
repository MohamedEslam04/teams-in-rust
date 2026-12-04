//! Viva Engage (Yammer): Communities and storyline posts, over `api.yammer.com` with the
//! `Audience::Yammer` token. Communities are read, and written (post, reply, like) through the
//! Yammer REST API's own message calls: `POST messages.json` with `group_id` (a post) or
//! `replied_to_id` (a reply), and `POST` / `DELETE messages/liked_by/current.json` (like,
//! unlike). The writes are UNVERIFIED: built from the public Yammer REST reference and checked
//! only against request-shape tests, never sent live (docs/protocol.md, Viva Engage).

use crate::broker::Audience;
use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::time::parse_iso_ms;
use reqwest::Method;
use serde_json::{Value, json};

/// Base of the Yammer REST API.
pub const YAMMER_V1: &str = "https://api.yammer.com/api/v1";

/// A community the user belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Community {
    pub id: u64,
    pub name: String,
    pub description: String,
    /// `public` or `private`.
    pub privacy: String,
    pub members: u32,
    /// The company-wide community ("All Company").
    pub is_company_wide: bool,
    pub last_message_ms: i64,
    pub web_url: String,
}

/// One post (or reply) of a community feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngagePost {
    pub id: u64,
    pub thread_id: u64,
    /// The post this one replies to.
    pub replied_to_id: Option<u64>,
    pub sender_id: u64,
    pub sender_name: String,
    pub created_ms: i64,
    pub text: String,
    /// The rich (HTML) body, empty when the post has only a plain one.
    pub rich: String,
    pub likes: u32,
    pub attachments: u32,
    /// Messages in the thread (the post and its replies) according to the thread reference;
    /// 0 when the answer carries no thread statistics.
    pub thread_messages: u32,
    pub web_url: String,
    /// I like it: the answer's `meta.current_user_id` is among `liked_by.names` (UNVERIFIED that
    /// Engage always lists the viewer there).
    pub liked_by_me: bool,
}

/// Yammer writes times as `2026/09/20 08:53:00 +0000`.
pub fn parse_yammer_time(s: &str) -> Option<i64> {
    let (date, rest) = s.trim().split_once(' ')?;
    let (clock, offset) = rest.split_once(' ').unwrap_or((rest, "+0000"));
    if offset.len() != 5 {
        return None;
    }
    let iso = format!(
        "{}T{clock}{}:{}",
        date.replace('/', "-"),
        &offset[..3],
        &offset[3..]
    );
    parse_iso_ms(&iso)
}

/// Parses `GET groups.json?mine=1`.
pub fn parse_communities(v: &Value) -> Vec<Community> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            Some(Community {
                id: g.get("id")?.as_u64()?,
                name: g
                    .get("full_name")
                    .or_else(|| g.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                description: g
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                privacy: g
                    .get("privacy")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                members: g
                    .pointer("/stats/members")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32,
                is_company_wide: g
                    .get("company_group")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                last_message_ms: g
                    .pointer("/stats/last_message_at")
                    .and_then(Value::as_str)
                    .and_then(parse_yammer_time)
                    .unwrap_or_default(),
                web_url: g
                    .get("web_url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

/// Parses `GET messages/in_group/<id>.json`: `messages` plus the users in `references`.
pub fn parse_feed(v: &Value) -> Vec<EngagePost> {
    let name_of = |id: u64| {
        v.get("references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|r| {
                r.get("type").and_then(Value::as_str) == Some("user")
                    && r.get("id").and_then(Value::as_u64) == Some(id)
            })
            .and_then(|r| r.get("full_name").and_then(Value::as_str))
            .unwrap_or_default()
            .to_string()
    };
    let thread_messages = |id: u64| {
        v.get("references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|r| {
                r.get("type").and_then(Value::as_str) == Some("thread")
                    && r.get("id").and_then(Value::as_u64) == Some(id)
            })
            .and_then(|r| r.pointer("/stats/updates").and_then(Value::as_u64))
            .unwrap_or(0) as u32
    };
    let me = v.pointer("/meta/current_user_id").and_then(Value::as_u64);
    let liked_by_me = |m: &Value| {
        me.is_some_and(|me| {
            m.pointer("/liked_by/names")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|n| n.get("user_id").and_then(Value::as_u64) == Some(me))
        })
    };
    v.get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let sender_id = m.get("sender_id").and_then(Value::as_u64).unwrap_or(0);
            Some(EngagePost {
                id: m.get("id")?.as_u64()?,
                thread_id: m.get("thread_id").and_then(Value::as_u64).unwrap_or(0),
                replied_to_id: m.get("replied_to_id").and_then(Value::as_u64),
                sender_name: name_of(sender_id),
                sender_id,
                created_ms: m
                    .get("created_at")
                    .and_then(Value::as_str)
                    .and_then(parse_yammer_time)
                    .unwrap_or_default(),
                text: m
                    .pointer("/body/plain")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                rich: m
                    .pointer("/body/rich")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                thread_messages: thread_messages(
                    m.get("thread_id").and_then(Value::as_u64).unwrap_or(0),
                ),
                likes: m
                    .pointer("/liked_by/count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32,
                attachments: m
                    .get("attachments")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len) as u32,
                web_url: m
                    .get("web_url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                liked_by_me: liked_by_me(m),
            })
        })
        .collect()
}

/// A person's Viva Engage profile, for the Storyline tab's header card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngageUser {
    pub id: u64,
    pub name: String,
    pub followers: u32,
    pub following: u32,
    /// Messages the person posted (`stats.updates`).
    pub posts: u32,
}

/// Parses `GET users/by_email.json`: an array of users, of which the first is taken.
pub fn parse_engage_user(v: &Value) -> Option<EngageUser> {
    let u = v.as_array().and_then(|a| a.first()).unwrap_or(v);
    let stat = |k: &str| {
        u.pointer(&format!("/stats/{k}"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32
    };
    Some(EngageUser {
        id: u.get("id")?.as_u64()?,
        name: u
            .get("full_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        followers: stat("followers"),
        following: stat("following"),
        posts: stat("updates"),
    })
}

/// `GET users/by_email.json?email=<email>` (UNVERIFIED, see docs/protocol.md).
pub fn engage_user_url(email: &str) -> String {
    let enc = url::form_urlencoded::byte_serialize(email.as_bytes()).collect::<String>();
    format!("{YAMMER_V1}/users/by_email.json?email={enc}")
}

/// `GET messages/from_user/<id>.json?limit=<n>`: the person's newest posts (UNVERIFIED).
pub fn engage_user_posts_url(user_id: u64, limit: u32) -> String {
    format!("{YAMMER_V1}/messages/from_user/{user_id}.json?limit={limit}")
}

/// Body of a storyline post: a post on our own profile feed, with no community.
/// Not verified live (a storyline post is public to the company).
pub fn storyline_body(text: &str) -> Value {
    json!({"body": text, "is_storyline_post": true})
}

/// One write to Viva Engage: what is sent, built (and refused) before any request goes out.
#[derive(Debug, Clone, PartialEq)]
pub struct EngageWrite {
    pub method: Method,
    pub url: String,
    pub body: Option<Value>,
}

fn message_write(text: &str, field: &str, id: u64) -> Result<EngageWrite> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::Protocol("an Engage message needs text".into()));
    }
    if id == 0 {
        return Err(Error::Protocol(format!(
            "an Engage message needs a {field}"
        )));
    }
    Ok(EngageWrite {
        method: Method::POST,
        url: format!("{YAMMER_V1}/messages.json"),
        body: Some(json!({"body": text, field: id})),
    })
}

/// A new post in community `community_id` (UNVERIFIED). A post always names its community:
/// without `group_id` the REST API may put it in All Company.
pub fn post_write(community_id: u64, text: &str) -> Result<EngageWrite> {
    message_write(text, "group_id", community_id)
}

/// A reply to message `replied_to` (UNVERIFIED): it joins that message's thread and community.
pub fn reply_write(replied_to: u64, text: &str) -> Result<EngageWrite> {
    message_write(text, "replied_to_id", replied_to)
}

/// Like (`POST`) or unlike (`DELETE`) message `message_id` as the signed-in user (UNVERIFIED).
pub fn like_write(message_id: u64, like: bool) -> EngageWrite {
    EngageWrite {
        method: if like { Method::POST } else { Method::DELETE },
        url: format!("{YAMMER_V1}/messages/liked_by/current.json?message_id={message_id}"),
        body: None,
    }
}

/// The Viva Engage GraphQL endpoint (the web app's `hosts.graphql`).
pub const ENGAGE_GRAPHQL: &str = "https://engage.cloud.microsoft/graphql";

/// The Engage web app's read-only `StorylineSettingsClients` query, copied from its public
/// bundle with its persisted-query hash (docs/research/storyline.md).
pub const STORYLINE_SETTINGS_QUERY: &str = "query StorylineSettingsClients {\n  viewer {\n    user {\n      wallFeed {\n        viewerCanStartThread\n      }\n    }\n  }\n  settings {\n    stories {\n      viewerCanAccessStories\n    }\n    storyline {\n      viewerCanAccessStoryline\n      viewerCanPostStorylineAnnouncement\n      canUseDelegateTeamsOnStoryline\n      viewerCanPromoteConversationInStoryline\n      isStorylineMultiTenantOrganizationEnabled\n    }\n  }\n}";
const STORYLINE_SETTINGS_SHA256: &str =
    "c920dbda9957329ab0fd5dc6238fbb3382500d170745e3abc60c8699e8ab15db";

/// What the viewer may do with their storyline, from `StorylineSettingsClients`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StorylineSettings {
    pub can_access_storyline: bool,
    /// `viewer.user.wallFeed.viewerCanStartThread`: the viewer may post to their storyline.
    pub can_post: bool,
    pub can_post_announcement: bool,
    pub can_access_stories: bool,
}

/// Body of the `StorylineSettingsClients` request: the query text plus its persisted-query hash.
pub fn storyline_settings_body() -> Value {
    json!({
        "operationName": "StorylineSettingsClients",
        "query": STORYLINE_SETTINGS_QUERY,
        "variables": {},
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": STORYLINE_SETTINGS_SHA256}},
    })
}

/// Reads a `StorylineSettingsClients` answer. GraphQL errors, or a missing `settings.storyline`,
/// are an error.
pub fn parse_storyline_settings(v: &Value) -> Result<StorylineSettings> {
    if let Some(errs) = v["errors"].as_array().filter(|e| !e.is_empty()) {
        let msgs: Vec<&str> = errs.iter().filter_map(|e| e["message"].as_str()).collect();
        return Err(Error::Protocol(format!(
            "storyline settings: {}",
            msgs.join("; ")
        )));
    }
    let d = &v["data"];
    let st = &d["settings"]["storyline"];
    if !st.is_object() {
        return Err(Error::Protocol(
            "storyline settings: no settings.storyline in the answer".into(),
        ));
    }
    let b = |x: &Value| x.as_bool().unwrap_or(false);
    Ok(StorylineSettings {
        can_access_storyline: b(&st["viewerCanAccessStoryline"]),
        can_post: b(&d["viewer"]["user"]["wallFeed"]["viewerCanStartThread"]),
        can_post_announcement: b(&st["viewerCanPostStorylineAnnouncement"]),
        can_access_stories: b(&d["settings"]["stories"]["viewerCanAccessStories"]),
    })
}

/// Storyline posting stays off until the GraphQL draft route is verified (plan T2.9).
const STORYLINE_POST_DISABLED: bool = true;

impl Client {
    /// The communities we belong to.
    pub async fn communities(&self) -> Result<Vec<Community>> {
        let v = self
            .json_as(
                Endpoint::EngageListCommunities,
                &Audience::Yammer,
                Method::GET,
                &format!("{YAMMER_V1}/groups.json?mine=1"),
                None,
            )
            .await?;
        Ok(parse_communities(&v))
    }

    /// The newest posts of a community, newest first. `older_than` is the id of the oldest post
    /// of the previous page.
    pub async fn community_feed(
        &self,
        community_id: u64,
        limit: u32,
        older_than: Option<u64>,
    ) -> Result<Vec<EngagePost>> {
        let mut url = format!("{YAMMER_V1}/messages/in_group/{community_id}.json?limit={limit}");
        if let Some(o) = older_than {
            url.push_str(&format!("&older_than={o}"));
        }
        let v = self
            .json_as(
                Endpoint::EngageGetCommunityFeed,
                &Audience::Yammer,
                Method::GET,
                &url,
                None,
            )
            .await?;
        Ok(parse_feed(&v))
    }

    /// A person's Viva Engage profile (counts for the Storyline tab), found by email; `None`
    /// when Engage does not know the address. Read only, UNVERIFIED (docs/protocol.md).
    pub async fn engage_user(&self, email: &str) -> Result<Option<EngageUser>> {
        let v = self
            .json_as(
                Endpoint::EngageGetUser,
                &Audience::Yammer,
                Method::GET,
                &engage_user_url(email),
                None,
            )
            .await?;
        Ok(parse_engage_user(&v))
    }

    /// The newest posts of a person, newest first. Read only, UNVERIFIED (docs/protocol.md).
    pub async fn engage_user_posts(&self, user_id: u64, limit: u32) -> Result<Vec<EngagePost>> {
        let v = self
            .json_as(
                Endpoint::EngageGetUserPosts,
                &Audience::Yammer,
                Method::GET,
                &engage_user_posts_url(user_id, limit),
                None,
            )
            .await?;
        Ok(parse_feed(&v))
    }

    async fn engage_write(&self, endpoint: Endpoint, w: EngageWrite) -> Result<Value> {
        self.json_as(
            endpoint,
            &Audience::Yammer,
            w.method,
            &w.url,
            w.body.as_ref(),
        )
        .await
    }

    /// Posts `text` to a community (UNVERIFIED, see the module docs). Returns the new post as
    /// the answer lists it.
    pub async fn community_post(&self, community_id: u64, text: &str) -> Result<Vec<EngagePost>> {
        let v = self
            .engage_write(
                Endpoint::EngageCreateMessage,
                post_write(community_id, text)?,
            )
            .await?;
        Ok(parse_feed(&v))
    }

    /// Replies `text` to message `replied_to` (UNVERIFIED). Returns the reply as the answer lists
    /// it.
    pub async fn community_reply(&self, replied_to: u64, text: &str) -> Result<Vec<EngagePost>> {
        let v = self
            .engage_write(
                Endpoint::EngageCreateMessage,
                reply_write(replied_to, text)?,
            )
            .await?;
        Ok(parse_feed(&v))
    }

    /// Likes or unlikes a message (UNVERIFIED).
    pub async fn engage_like(&self, message_id: u64, like: bool) -> Result<()> {
        let endpoint = if like {
            Endpoint::EngageLikeMessage
        } else {
            Endpoint::EngageUnlikeMessage
        };
        self.engage_write(endpoint, like_write(message_id, like))
            .await
            .map(drop)
    }

    /// What the viewer may do with their storyline. Read only: one GraphQL query.
    pub async fn storyline_settings(&self) -> Result<StorylineSettings> {
        let v = self
            .json_as(
                Endpoint::EngageQueryGraphql,
                &Audience::Engage,
                Method::POST,
                ENGAGE_GRAPHQL,
                Some(&storyline_settings_body()),
            )
            .await?;
        parse_storyline_settings(&v)
    }

    /// Posts to our storyline. Disabled: the REST body is a guess the Engage client never sends,
    /// and without a group it may land in All Company (docs/research/storyline.md). The real
    /// route is the Engage GraphQL `createUserWallMessage`, which is not built yet.
    pub async fn post_storyline(&self, text: &str) -> Result<Vec<EngagePost>> {
        if STORYLINE_POST_DISABLED {
            return Err(Error::Protocol(
                "storyline posting is disabled until the Engage GraphQL route is verified".into(),
            ));
        }
        if text.trim().is_empty() {
            return Err(Error::Protocol("a storyline post needs text".into()));
        }
        let v = self
            .json_as(
                Endpoint::EngageCreateMessage,
                &Audience::Yammer,
                Method::POST,
                &format!("{YAMMER_V1}/messages.json"),
                Some(&storyline_body(text)),
            )
            .await?;
        Ok(parse_feed(&v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yammer_times() {
        assert_eq!(
            parse_yammer_time("2026/09/20 08:53:00 +0000"),
            parse_iso_ms("2026-09-20T08:53:00Z")
        );
        assert_eq!(
            parse_yammer_time("2026/09/20 10:53:00 +0200"),
            parse_iso_ms("2026-09-20T08:53:00Z")
        );
        assert_eq!(parse_yammer_time("nonsense"), None);
        assert_eq!(parse_yammer_time(""), None);
    }

    #[test]
    fn parses_communities() {
        let c = parse_communities(&json!([
            {"id": 11, "name": "all", "full_name": "All Company", "description": "d",
             "privacy": "public", "company_group": true, "web_url": "https://x/y",
             "stats": {"members": 50, "last_message_at": "2026/09/20 08:53:00 +0000"}},
            {"name": "no id"}
        ]));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "All Company");
        assert_eq!((c[0].members, c[0].is_company_wide), (50, true));
        assert!(c[0].last_message_ms > 0);
        assert!(parse_communities(&json!({})).is_empty());
    }

    #[test]
    fn parses_a_feed_with_sender_names() {
        let posts = parse_feed(&json!({
            "messages": [
                {"id": 5, "thread_id": 5, "sender_id": 9, "replied_to_id": null,
                 "created_at": "2026/09/20 08:53:00 +0000",
                 "body": {"plain": "hello", "rich": "<b>hello</b>"},
                 "liked_by": {"count": 2}, "attachments": [{}], "web_url": "https://x/5"},
                {"id": 6, "thread_id": 5, "sender_id": 10, "replied_to_id": 5, "body": {}},
                {"sender_id": 9}
            ],
            "references": [
                {"type": "user", "id": 9, "full_name": "Ann Example"},
                {"type": "thread", "id": 9, "full_name": "not a user"},
                {"type": "thread", "id": 5, "stats": {"updates": 3}}
            ]
        }));
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].sender_name, "Ann Example");
        assert_eq!(posts[0].text, "hello");
        assert_eq!((posts[0].likes, posts[0].attachments), (2, 1));
        assert_eq!(posts[0].rich, "<b>hello</b>");
        assert_eq!((posts[0].thread_messages, posts[1].thread_messages), (3, 3));
        assert_eq!(posts[1].replied_to_id, Some(5));
        assert_eq!(posts[1].sender_name, "");
    }

    #[test]
    fn parses_an_engage_user_and_builds_the_read_urls() {
        let u = parse_engage_user(&json!([
            {"id": 42, "full_name": "Ann Example",
             "stats": {"followers": 12, "following": 3, "updates": 7}},
            {"id": 43}
        ]))
        .unwrap();
        assert_eq!(
            u,
            EngageUser {
                id: 42,
                name: "Ann Example".into(),
                followers: 12,
                following: 3,
                posts: 7,
            }
        );
        assert_eq!(parse_engage_user(&json!([])), None);
        assert_eq!(parse_engage_user(&json!([{"full_name": "no id"}])), None);
        assert_eq!(
            engage_user_url("ann+x@example.com"),
            "https://api.yammer.com/api/v1/users/by_email.json?email=ann%2Bx%40example.com"
        );
        assert_eq!(
            engage_user_posts_url(42, 20),
            "https://api.yammer.com/api/v1/messages/from_user/42.json?limit=20"
        );
    }

    #[test]
    fn storyline_settings_body_is_the_read_only_query() {
        let b = storyline_settings_body();
        assert_eq!(b["operationName"], "StorylineSettingsClients");
        let q = b["query"].as_str().unwrap();
        assert!(q.starts_with("query StorylineSettingsClients {"));
        assert!(!q.contains("mutation"));
        assert_eq!(
            b["extensions"]["persistedQuery"]["sha256Hash"],
            STORYLINE_SETTINGS_SHA256
        );
    }

    #[test]
    fn storyline_settings_parse() {
        let v = json!({"data": {
            "viewer": {"user": {"wallFeed": {"viewerCanStartThread": true}}},
            "settings": {
                "stories": {"viewerCanAccessStories": false},
                "storyline": {"viewerCanAccessStoryline": true,
                    "viewerCanPostStorylineAnnouncement": false}
            }
        }});
        assert_eq!(
            parse_storyline_settings(&v).unwrap(),
            StorylineSettings {
                can_access_storyline: true,
                can_post: true,
                can_post_announcement: false,
                can_access_stories: false,
            }
        );
        // No wall feed (storyline off for the user): cannot post.
        let v = json!({"data": {"viewer": {"user": {"wallFeed": null}},
            "settings": {"storyline": {"viewerCanAccessStoryline": false}}}});
        assert!(!parse_storyline_settings(&v).unwrap().can_post);
        let e = json!({"errors": [{"message": "PersistedQueryNotFound"}]});
        assert!(
            parse_storyline_settings(&e)
                .unwrap_err()
                .to_string()
                .contains("PersistedQueryNotFound")
        );
        assert!(parse_storyline_settings(&json!({"data": {}})).is_err());
    }

    #[test]
    fn a_feed_says_which_posts_i_liked() {
        let posts = parse_feed(&json!({
            "messages": [
                {"id": 5, "liked_by": {"count": 2, "names": [{"user_id": 9}, {"user_id": 4}]}},
                {"id": 6, "liked_by": {"count": 1, "names": [{"user_id": 9}]}},
                {"id": 7}
            ],
            "meta": {"current_user_id": 4}
        }));
        assert_eq!(
            posts.iter().map(|p| p.liked_by_me).collect::<Vec<_>>(),
            [true, false, false]
        );
        // No current user in the answer: nothing is marked.
        let posts = parse_feed(&json!({
            "messages": [{"id": 5, "liked_by": {"count": 1, "names": [{"user_id": 4}]}}]
        }));
        assert!(!posts[0].liked_by_me);
    }

    #[test]
    fn a_community_post_names_its_community() {
        let w = post_write(42, "  Hello all  ").unwrap();
        assert_eq!(w.method, Method::POST);
        assert_eq!(w.url, "https://api.yammer.com/api/v1/messages.json");
        assert_eq!(w.body, Some(json!({"body": "Hello all", "group_id": 42})));
        // Never a post without a community: that could land in All Company.
        assert!(post_write(0, "hi").is_err());
        assert!(post_write(42, " \n ").is_err());
    }

    #[test]
    fn a_reply_names_the_post_it_answers() {
        let w = reply_write(77, "Thanks!").unwrap();
        assert_eq!(w.method, Method::POST);
        assert_eq!(w.url, "https://api.yammer.com/api/v1/messages.json");
        assert_eq!(
            w.body,
            Some(json!({"body": "Thanks!", "replied_to_id": 77}))
        );
        assert!(reply_write(0, "hi").is_err());
        assert!(reply_write(77, "").is_err());
    }

    #[test]
    fn like_and_unlike_are_one_url_with_two_methods() {
        let like = like_write(77, true);
        assert_eq!(like.method, Method::POST);
        assert_eq!(
            like.url,
            "https://api.yammer.com/api/v1/messages/liked_by/current.json?message_id=77"
        );
        assert_eq!(like.body, None);
        let unlike = like_write(77, false);
        assert_eq!(unlike.method, Method::DELETE);
        assert_eq!(unlike.url, like.url);
    }

    #[test]
    fn storyline_body_marks_the_post() {
        let b = storyline_body("hi");
        assert_eq!(b["body"], "hi");
        assert_eq!(b["is_storyline_post"], true);
    }
}
