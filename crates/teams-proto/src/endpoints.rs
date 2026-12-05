//! The registry of the internal endpoints that [`Client::json`](crate::client::Client::json) and
//! [`Client::json_as`](crate::client::Client::json_as) send to.
//!
//! One [`Endpoint`] per method plus path template. A next-page or continuation URL reuses the
//! first page's endpoint, and a function that sends to the work host or the consumer host with the
//! same path is one endpoint with two hosts. Several callers can therefore share one variant (a
//! text message, a card and a voice message are all `message_send`).
//!
//! The `id` is stable snake case, `<area>_<noun>` or `<area>_<verb>_<noun>`. It is the error
//! context of a failed request (`message_send: HTTP 403 ...`), so it also appears in logs.
//!
//! Two variants carry only a label: [`Endpoint::Graph`] for Microsoft Graph calls, which are
//! described by Microsoft and never by this registry, and [`Endpoint::Probe`] for discovery calls
//! of `ironteams-cli` to endpoints that are not declared here yet. A test in the `ironteams` crate
//! fails when the probe variant is used outside `crates/ironteams-cli`.
//!
//! Hosts and paths here are templates for the reference (`<region>`, `{conversation}`), not
//! values to build requests from.

/// The HTTP method of an endpoint. A local enum, so that a spec can be a `static`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    /// The method as written on the wire (`GET`).
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
        }
    }
}

/// What the registry knows about one endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointSpec {
    /// Stable snake-case id: log text, file names, the `operationId` of the generated reference.
    pub id: &'static str,
    pub method: HttpMethod,
    /// Host patterns, such as `<region>.ng.msg.teams.microsoft.com`. Both the work and the
    /// consumer host when one endpoint has both.
    pub hosts: &'static [&'static str],
    /// Path template, such as `/v1/users/ME/conversations/{conversation}/messages`.
    pub path: &'static str,
    /// The JSON paths the parser reads (syntax in [`parse_read_path`]). Empty until the endpoint
    /// has a baseline.
    pub reads: &'static [&'static str],
    /// For fields the app matches on: the field's path and the values it knows.
    pub enums: &'static [(&'static str, &'static [&'static str])],
    /// True for the endpoints whose shapes may be committed as baselines.
    pub export: bool,
    /// An anchor in `docs/protocol.md` or `docs/protocol-calls.md`.
    pub doc: Option<&'static str>,
    /// The source files that parse this endpoint's answer, paths from the repository root. They
    /// are listed in the reference as `x-parser`; empty when not filled in.
    pub parser: &'static [&'static str],
}

/// One step of a `reads` path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadStep {
    /// A field of an object.
    Key(String),
    /// Every key of a collapsed map (`<key>`).
    AnyKey,
    /// Every item of an array (`[]`).
    Items,
}

/// Parses a `reads` or `enums` path.
///
/// Segments are separated by `.`. A segment is a field name, `<key>` (every key of a collapsed
/// map) or a quoted field name, followed by any number of `[]` (every item of an array). A field
/// name containing `.`, `[`, `]`, `<`, `>` or `"` is quoted as `["@odata.nextLink"]`. A path
/// starting with `[]` addresses a response whose root is an array.
pub fn parse_read_path(path: &str) -> Result<Vec<ReadStep>, String> {
    if path.is_empty() {
        return Err("empty path".into());
    }
    let mut steps = Vec::new();
    let mut rest = path;
    let mut first = true;
    loop {
        // The name of the segment.
        if let Some(quoted) = rest.strip_prefix("[\"") {
            let end = quoted
                .find("\"]")
                .ok_or_else(|| format!("unclosed quoted key in {path:?}"))?;
            if end == 0 {
                return Err(format!("empty quoted key in {path:?}"));
            }
            steps.push(ReadStep::Key(quoted[..end].to_owned()));
            rest = &quoted[end + 2..];
        } else if let Some(after) = rest.strip_prefix("<key>") {
            steps.push(ReadStep::AnyKey);
            rest = after;
        } else {
            let end = rest
                .find(['.', '[', ']', '<', '>', '"'])
                .unwrap_or(rest.len());
            if end == 0 {
                // Only the root array may have no name.
                if !(first && rest.starts_with("[]")) {
                    return Err(format!("missing name in {path:?}"));
                }
            } else {
                steps.push(ReadStep::Key(rest[..end].to_owned()));
                rest = &rest[end..];
            }
        }
        // The array markers of the segment.
        while let Some(after) = rest.strip_prefix("[]") {
            steps.push(ReadStep::Items);
            rest = after;
        }
        first = false;
        if rest.is_empty() {
            return Ok(steps);
        }
        match rest.strip_prefix('.') {
            Some(after) if !after.is_empty() => rest = after,
            _ => return Err(format!("unexpected {rest:?} in {path:?}")),
        }
    }
}

/// The work and consumer chat service. Paths are relative to the host.
const CHAT: &[&str] = &[
    "<region>.ng.msg.teams.microsoft.com",
    "msgapi.teams.live.com",
];
/// The middle tier. The work host serves it under `/api/mt/<region>`; the consumer host has no
/// region segment.
const MT: &[&str] = &["teams.microsoft.com", "teams.live.com"];
/// The chat service aggregator (CSA) and the other services under `teams.microsoft.com`.
const CSA: &[&str] = &["teams.microsoft.com"];
const TROUTER: &[&str] = &["go.trouter.teams.microsoft.com"];
const YAMMER: &[&str] = &["api.yammer.com"];

/// `or_default!(default; value)` is `value`, `or_default!(default;)` is `default`: the optional
/// fields of an `endpoints!` entry.
macro_rules! or_default {
    ($default:expr;) => {
        $default
    };
    ($default:expr; $value:expr) => {
        $value
    };
}

macro_rules! endpoints {
    (
        $(
            $(#[$meta:meta])*
            $variant:ident {
                id: $id:literal,
                method: $method:ident,
                hosts: $hosts:expr,
                path: $path:literal
                // The optional fields, in this order: `reads`, `enums`, `export`, `doc`, `parser`.
                $(, reads: $reads:expr)?
                $(, enums: $enums:expr)?
                $(, export: $export:expr)?
                $(, doc: $doc:literal)?
                $(, parser: $parser:expr)?
                $(,)?
            }
        ),+ $(,)?
    ) => {
        /// An endpoint of the registry, or a label for a call that is not described by it.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Endpoint {
            $(
                $(#[$meta])*
                $variant,
            )+
            /// A Microsoft Graph call. The label is the error context.
            Graph(&'static str),
            /// A discovery call of `ironteams-cli` to an endpoint that is not declared yet. The
            /// label is the error context.
            Probe(&'static str),
        }

        impl Endpoint {
            /// Every declared endpoint (not the label-only variants).
            pub const ALL: &'static [Endpoint] = &[$(Endpoint::$variant),+];

            /// The registry entry, or `None` for [`Endpoint::Graph`] and [`Endpoint::Probe`].
            pub fn spec(self) -> Option<&'static EndpointSpec> {
                match self {
                    $(
                        Endpoint::$variant => {
                            static SPEC: EndpointSpec = EndpointSpec {
                                id: $id,
                                method: HttpMethod::$method,
                                hosts: $hosts,
                                path: $path,
                                reads: or_default!(&[]; $($reads)?),
                                enums: or_default!(&[]; $($enums)?),
                                export: or_default!(false; $($export)?),
                                doc: or_default!(None; $(Some($doc))?),
                                parser: or_default!(&[]; $($parser)?),
                            };
                            Some(&SPEC)
                        }
                    )+
                    Endpoint::Graph(_) | Endpoint::Probe(_) => None,
                }
            }

            /// The id of a declared endpoint, the label of a [`Endpoint::Graph`] or
            /// [`Endpoint::Probe`]. It is the context of an error from a failed request.
            pub fn label(self) -> &'static str {
                match self {
                    $( Endpoint::$variant => $id, )+
                    Endpoint::Graph(label) | Endpoint::Probe(label) => label,
                }
            }
        }
    };
}

endpoints! {
    // ---- Chat service: conversations ----

    /// `GET /v1/users/ME/conversations`: the conversations active since a time.
    ConversationList {
        id: "conversation_list", method: Get, hosts: CHAT,
        path: "/v1/users/ME/conversations",
        // `model::conversation_from_json`. Left out because only some conversations carry them:
        // `properties.consumptionHorizonBookmark` (a manual "Mark as unread"),
        // `properties.lastimreceivedtime` and `threadProperties.productThreadType`.
        reads: &[
            "conversations",
            "conversations[].id",
            "conversations[].threadProperties.threadType",
            "conversations[].threadProperties.topic",
            "conversations[].lastMessage.id",
            "conversations[].lastMessage.from",
            "conversations[].lastMessage.composetime",
            "conversations[].lastMessage.messagetype",
            "conversations[].lastMessage.content",
            "conversations[].properties.consumptionhorizon",
        ],
        // The values of `conversation_kind`'s `threadType` and the chat-list sections.
        enums: &[(
            "conversations[].threadProperties.threadType",
            &["chat", "meeting", "space", "topic", "streamofnotes"],
        )],
        export: true,
        doc: "protocol.md#chat-service",
        parser: &["crates/teams-proto/src/model.rs"],
    },
    /// `GET /v1/users/ME/conversations/{conversation}`: one conversation and its properties (a
    /// chat, a channel, the activity feed).
    ConversationGet {
        id: "conversation_get", method: Get, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}"
    },
    /// `PUT .../{conversation}/properties?name=...`: one property of our own view of a
    /// conversation (`consumptionhorizon`, `favorite`, `channelNotificationSettings`, ...).
    ConversationSetProperty {
        id: "conversation_set_property", method: Put, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/properties"
    },
    /// `PUT .../{conversation}/rcmetadata/{root}`: the follow flag of a channel thread and the
    /// saved flag of a message.
    ConversationSetRcmetadata {
        id: "conversation_set_rcmetadata", method: Put, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/rcmetadata/{root}"
    },

    // ---- Chat service: messages ----

    /// `GET .../{conversation}/messages`: a page of history, also the system conversations
    /// (activity, mentions, saved, followed threads, call log).
    MessageList {
        id: "message_list", method: Get, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages",
        // `model::message_from_json` for a conversation's history, plus the page link the call
        // history follows (`calling::history`). The system feeds (activity, saved, followed
        // threads) read more of `messages[].properties`; those paths vary by feed, so they are
        // not listed. `properties.*` of a plain history page is optional for the same reason.
        reads: &[
            "messages",
            "messages[].id",
            "messages[].from",
            "messages[].composetime",
            "messages[].messagetype",
            "messages[].content",
            "messages[].conversationLink",
            "_metadata.backwardLink",
        ],
        export: true,
        doc: "protocol.md#chat-service",
        parser: &["crates/teams-proto/src/model.rs", "crates/calling/src/history.rs"],
    },
    /// `POST .../{conversation}/messages`: every kind of message we post (text, mentions, cards,
    /// quote replies, files, voice, video clips, typing indicators).
    MessageSend {
        id: "message_send", method: Post, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages",
        // Not exported: every caller (text, mentions, cards, quote replies, files, voice, video
        // clips, typing) drops the answer once it is 2xx, so the app reads nothing from it and
        // there is nothing breaking to detect. `tests/baselines.rs` also asks every baselined
        // endpoint for a non-empty `reads`, so it gets `export: true` only when the app starts
        // reading a field of the answer. It stays declared for the reference and the error text.
        doc: "protocol.md#chat-service"
    },
    /// `POST .../{conversation}/messages/forward`.
    MessageForward {
        id: "message_forward", method: Post, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages/forward"
    },
    /// `PUT .../messages/{message}`: edits a message.
    MessageEdit {
        id: "message_edit", method: Put, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages/{message}"
    },
    /// `DELETE .../messages/{message}`: a soft delete.
    MessageDelete {
        id: "message_delete", method: Delete, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages/{message}"
    },
    /// `PUT .../messages/{message}/properties?name=...`: a reaction, the read flag of an activity
    /// item, the follow emotion of a post, the link previews.
    MessageSetProperty {
        id: "message_set_property", method: Put, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages/{message}/properties"
    },
    /// `DELETE .../messages/{message}/properties?name=...`: removes a reaction, undoes a delete.
    MessageDeleteProperty {
        id: "message_delete_property", method: Delete, hosts: CHAT,
        path: "/v1/users/ME/conversations/{conversation}/messages/{message}/properties"
    },

    // ---- Chat service: threads ----

    /// `GET /v1/threads/{thread}`: a thread (chat, team or channel) with its properties and
    /// members.
    ThreadGet {
        id: "thread_get", method: Get, hosts: CHAT,
        path: "/v1/threads/{thread}"
    },
    /// `PUT /v1/threads/{thread}/properties?name=...`: the topic, the archival level, the
    /// channel settings.
    ThreadSetProperty {
        id: "thread_set_property", method: Put, hosts: CHAT,
        path: "/v1/threads/{thread}/properties"
    },
    /// `GET /v1/threads/{thread}/members`: the roster of a team or channel.
    ThreadListMembers {
        id: "thread_list_members", method: Get, hosts: CHAT,
        path: "/v1/threads/{thread}/members"
    },
    /// `PUT /v1/threads/{thread}/members`: adds people to a group chat.
    ThreadAddMembers {
        id: "thread_add_members", method: Put, hosts: CHAT,
        path: "/v1/threads/{thread}/members"
    },
    /// `PUT /v1/threads/{thread}/members/{member}`: a member's own state in a thread (the
    /// interest in a channel).
    ThreadSetMember {
        id: "thread_set_member", method: Put, hosts: CHAT,
        path: "/v1/threads/{thread}/members/{member}"
    },
    /// `DELETE /v1/threads/{thread}/members/{member}`: removes a member, or leaves.
    ThreadRemoveMember {
        id: "thread_remove_member", method: Delete, hosts: CHAT,
        path: "/v1/threads/{thread}/members/{member}"
    },
    /// `GET /v1/threads/{thread}/consumptionhorizons`: where each member has read up to.
    ThreadGetConsumptionHorizons {
        id: "thread_get_consumption_horizons", method: Get, hosts: CHAT,
        path: "/v1/threads/{thread}/consumptionhorizons"
    },

    // ---- Chat service: our own properties and drafts ----

    /// `GET /v1/users/ME/properties`: the property bag (settings, privacy flags, `skypeName`).
    UserGetProperties {
        id: "user_get_properties", method: Get, hosts: CHAT,
        path: "/v1/users/ME/properties"
    },
    /// `PUT /v1/users/ME/properties?name=...`: one property of the bag.
    UserSetProperty {
        id: "user_set_property", method: Put, hosts: CHAT,
        path: "/v1/users/ME/properties"
    },
    /// `POST /v1/users/ME/drafts`: schedules a message.
    DraftCreate {
        id: "draft_create", method: Post, hosts: CHAT,
        path: "/v1/users/ME/drafts"
    },
    /// `GET /v1/users/ME/drafts`: the messages waiting to be sent.
    DraftList {
        id: "draft_list", method: Get, hosts: CHAT,
        path: "/v1/users/ME/drafts"
    },
    /// `DELETE /v1/users/ME/drafts/{draft}`: cancels a scheduled message.
    DraftDelete {
        id: "draft_delete", method: Delete, hosts: CHAT,
        path: "/v1/users/ME/drafts/{draft}"
    },

    // ---- Chat service aggregator ----

    /// `GET /api/csa/api/v1/teams/users/me`: teams, channels and chat metadata.
    CsaGetSnapshot {
        id: "csa_get_snapshot", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/users/me"
    },
    /// `GET /api/csa/api/v3/teams/users/me`: teams and channels with their list state.
    CsaGetTeams {
        id: "csa_get_teams", method: Get, hosts: CSA,
        path: "/api/csa/api/v3/teams/users/me",
        // `teams::parse_teams` and `parse_channel`. Left out because they are optional or of
        // varying type: `description`, `smtpAddress`, `isTenantWide`, `isCollapsed`,
        // `isArchived`, `isDeleted`, `isPinned`, `isMuted`, `isMember`, `isModerator`,
        // `isShared`, `membershipType`, `creationTime`, and `channelType` (a number or a string).
        reads: &[
            "teams",
            "teams[].id",
            "teams[].displayName",
            "teams[].isFavorite",
            "teams[].memberRoleString",
            "teams[].teamSiteInformation.groupId",
            "teams[].membershipSummary.totalMemberCount",
            "teams[].channels",
            "teams[].channels[].id",
            "teams[].channels[].displayName",
            "teams[].channels[].isFavorite",
            "teams[].channels[].isGeneral",
        ],
        export: true,
        doc: "protocol.md#csa-teams-list",
        parser: &["crates/teams-proto/src/teams.rs"],
    },
    /// `GET .../teams/users/me/conversationFolders`: the sections of the chat list.
    CsaGetConversationFolders {
        id: "csa_get_conversation_folders", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/users/me/conversationFolders"
    },
    /// `GET .../teams/users/me/pinnedChannels`.
    CsaGetPinnedChannels {
        id: "csa_get_pinned_channels", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/users/me/pinnedChannels"
    },
    /// `GET .../chats/{chat}/pinbar`: the messages pinned in a chat.
    CsaGetPinbar {
        id: "csa_get_pinbar", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/chats/{chat}/pinbar"
    },
    /// `POST .../chats/{chat}/pinbar`: pins a message.
    CsaPinMessage {
        id: "csa_pin_message", method: Post, hosts: CSA,
        path: "/api/csa/api/v1/chats/{chat}/pinbar"
    },
    /// `DELETE .../chats/{chat}/pinbar`: unpins a message.
    CsaUnpinMessage {
        id: "csa_unpin_message", method: Delete, hosts: CSA,
        path: "/api/csa/api/v1/chats/{chat}/pinbar"
    },
    /// `GET .../teams/{team}/tags`.
    TagList {
        id: "tag_list", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/{team}/tags"
    },
    /// `GET .../teams/users/me/teams/tagCards`: the tags of every team we are in.
    TagListCards {
        id: "tag_list_cards", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/users/me/teams/tagCards"
    },
    /// `POST .../teams/{team}/tags`.
    TagCreate {
        id: "tag_create", method: Post, hosts: CSA,
        path: "/api/csa/api/v1/teams/{team}/tags"
    },
    /// `DELETE .../teams/{team}/tags/{tag}`.
    TagDelete {
        id: "tag_delete", method: Delete, hosts: CSA,
        path: "/api/csa/api/v1/teams/{team}/tags/{tag}"
    },
    /// `GET .../teams/{team}/tags/{tag}/members`.
    TagListMembers {
        id: "tag_list_members", method: Get, hosts: CSA,
        path: "/api/csa/api/v1/teams/{team}/tags/{tag}/members"
    },
    /// `POST .../teams/{team}/memberTags?action=add|delete`: adds people to tags, takes them out.
    TagUpdateMembers {
        id: "tag_update_members", method: Post, hosts: CSA,
        path: "/api/csa/api/v1/teams/{team}/memberTags"
    },

    // ---- Middle tier ----

    /// `GET .../beta/users/tenants`: the home and guest tenants.
    TenantList {
        id: "tenant_list", method: Get, hosts: MT,
        path: "/api/mt/{region}/beta/users/tenants"
    },
    /// `POST .../beta/users/fetchShortProfile`: display names for a list of MRIs.
    ProfileFetchShort {
        id: "profile_fetch_short", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/users/fetchShortProfile",
        // `mt::parse_profiles`. `jobTitle`, `department`, `userPrincipalName`, `userType` and
        // `tenantId` are optional (and `searchV2` answers `resolvedUsers` instead of `value`).
        reads: &[
            "value",
            "value[].mri",
            "value[].displayName",
            "value[].email",
        ],
        export: true,
        doc: "protocol.md#profiles-and-avatars",
        parser: &["crates/teams-proto/src/mt.rs"],
    },
    /// `POST .../beta/users/searchV2`: the middle tier's people search.
    PeopleSearchMt {
        id: "people_search_mt", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/users/searchV2"
    },
    /// `POST /search/api/v1/suggestions?scenario=peoplepicker.newChat`: the Substrate people
    /// suggestions of the new-chat picker (the primary people search; `people_search_mt` is its
    /// fallback). Sent with `request_as` (the Substrate audience), not `json`, so `people.rs` hands
    /// the answer to `drift::observe` itself.
    PeopleSearchSubstrate {
        id: "people_search_substrate", method: Post, hosts: &["substrate.office.com"],
        path: "/search/api/v1/suggestions",
        // `people::parse_people_suggestions`. An entry needs an `MRI` or an
        // `ExternalDirectoryObjectId` (the first is used when both are there). Left out because
        // they are optional: `GivenName`, `Surname`, `JobTitle`, `Department`,
        // `UserPrincipalName`.
        reads: &[
            "Groups",
            "Groups[].Suggestions",
            "Groups[].Suggestions[].MRI",
            "Groups[].Suggestions[].ExternalDirectoryObjectId",
            "Groups[].Suggestions[].DisplayName",
            "Groups[].Suggestions[].EmailAddresses",
        ],
        export: true,
        doc: "protocol.md#people-search",
        parser: &["crates/teams-proto/src/people.rs"],
    },
    /// `POST .../beta/commands/com.microsoft.teamspace.inputextension.giphy/execute`.
    GifSearch {
        id: "gif_search", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/commands/com.microsoft.teamspace.inputextension.giphy/execute"
    },
    /// `POST .../beta/me/calendarEvents/privateMeeting/schedulingService/create`: an instant
    /// meeting.
    MeetingCreateNow {
        id: "meeting_create_now", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/me/calendarEvents/privateMeeting/schedulingService/create"
    },
    /// `GET .../beta/me/calendarEvents?StartDate=&EndDate=`: the events of a date range (Teams
    /// free, which has no Graph calendar).
    CalendarEventsGet {
        id: "calendar_events_get", method: Get, hosts: MT,
        path: "/api/mt/{region}/beta/me/calendarEvents"
    },
    /// `POST .../beta/users/useraggregatesettings`: reads settings groups (voice settings, the
    /// translation settings).
    SettingsGetAggregate {
        id: "settings_get_aggregate", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/users/useraggregatesettings"
    },
    /// `PATCH .../beta/users/languageAccountSettings`: the translation settings.
    SettingsSetLanguageAccount {
        id: "settings_set_language_account", method: Patch, hosts: MT,
        path: "/api/mt/{region}/beta/users/languageAccountSettings"
    },
    /// `GET .../beta/userSettings/blocklist`: the people we blocked.
    BlocklistGet {
        id: "blocklist_get", method: Get, hosts: MT,
        path: "/api/mt/{region}/beta/userSettings/blocklist"
    },
    /// `POST .../beta/userSettings/blocklist/manage`: blocks or unblocks one person.
    BlocklistManage {
        id: "blocklist_manage", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/userSettings/blocklist/manage"
    },
    /// `GET .../beta/userSettings/breakthroughlist`: the people who reach us in Do not disturb.
    BreakthroughlistGet {
        id: "breakthroughlist_get", method: Get, hosts: MT,
        path: "/api/mt/{region}/beta/userSettings/breakthroughlist"
    },
    /// `POST .../beta/userSettings/breakthroughlist/manage`: adds or removes one person.
    BreakthroughlistManage {
        id: "breakthroughlist_manage", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/userSettings/breakthroughlist/manage"
    },
    /// `POST .../beta/usersettings/{user}/callredirectionsettings`.
    CallSettingsSetRedirection {
        id: "call_settings_set_redirection", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/usersettings/{user}/callredirectionsettings"
    },
    /// `POST .../beta/usersettings/{user}/voicemailsettings`.
    CallSettingsSetVoicemail {
        id: "call_settings_set_voicemail", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/usersettings/{user}/voicemailsettings"
    },
    /// `POST .../beta/usersettings/{user}/delegate`.
    CallSettingsAddDelegate {
        id: "call_settings_add_delegate", method: Post, hosts: MT,
        path: "/api/mt/{region}/beta/usersettings/{user}/delegate"
    },
    /// `PATCH .../beta/usersettings/{user}/delegate/{delegate}`.
    CallSettingsUpdateDelegate {
        id: "call_settings_update_delegate", method: Patch, hosts: MT,
        path: "/api/mt/{region}/beta/usersettings/{user}/delegate/{delegate}"
    },
    /// `DELETE .../beta/usersettings/{user}/delegate/{delegate}`.
    CallSettingsRemoveDelegate {
        id: "call_settings_remove_delegate", method: Delete, hosts: MT,
        path: "/api/mt/{region}/beta/usersettings/{user}/delegate/{delegate}"
    },

    // ---- Presence ----

    /// `POST .../v1/presence/getpresence/`: the availability of a list of people. Sent with
    /// `Client::request_as` (the presence audience), not `json`, so `presence.rs` hands the
    /// answer to `drift::observe` itself. The work host serves it under `/ups/{geo}` (the
    /// regional unified presence service); the consumer host has no such prefix.
    PresenceGet {
        id: "presence_get", method: Post,
        hosts: &["teams.microsoft.com", "teams.cloud.microsoft", "presence.teams.live.com"],
        path: "/ups/{geo}/v1/presence/getpresence/",
        // `presence::parse_presence`. The note, the out-of-office flag and note and the work
        // location are optional, and `workLocation` is a string or an object.
        reads: &[
            "[].mri",
            "[].presence",
            "[].presence.availability",
            "[].presence.activity",
        ],
        // What `Availability::from_wire` knows (it strips a trailing `Idle`), and the value the
        // service sends for a person it cannot resolve.
        enums: &[(
            "[].presence.availability",
            &[
                "Available",
                "AvailableIdle",
                "Away",
                "BeRightBack",
                "Busy",
                "BusyIdle",
                "DoNotDisturb",
                "Offline",
                "PresenceUnknown",
            ],
        )],
        export: true,
        doc: "protocol.md#presence-read",
        parser: &["crates/teams-proto/src/presence.rs"],
    },

    // ---- Real-time push ----

    /// `POST /v4/a`: allocates a trouter connection (chat and calling).
    TrouterAllocate {
        id: "trouter_allocate", method: Post, hosts: TROUTER,
        path: "/v4/a",
        // `trouter::allocate` and `calling::ngc_trouter::allocate`.
        reads: &["socketio", "surl", "ccid", "connectparams"],
        export: true,
        doc: "protocol.md#trouter",
        parser: &["crates/teams-proto/src/trouter.rs", "crates/calling/src/ngc_trouter.rs"],
    },
    /// `POST /registrar/prod/V2/registrations`: registers an endpoint for push (chat and
    /// calling).
    TrouterRegister {
        id: "trouter_register", method: Post, hosts: CSA,
        path: "/registrar/prod/V2/registrations"
    },

    // ---- Media ----

    /// `POST /v1/objects/`: creates an upload object in the async media service.
    AmsCreateObject {
        id: "ams_create_object", method: Post, hosts: &["as-prod.asyncgw.teams.microsoft.com"],
        path: "/v1/objects/",
        // `ams::upload_object`: the id of the object it then uploads the bytes to.
        reads: &["id"],
        export: true,
        doc: "protocol.md#ams",
        parser: &["crates/teams-proto/src/ams.rs"],
    },

    // ---- Viva Engage ----

    /// `GET /api/v1/groups.json`: the communities we belong to.
    EngageListCommunities {
        id: "engage_list_communities", method: Get, hosts: YAMMER,
        path: "/api/v1/groups.json"
    },
    /// `GET /api/v1/messages/in_group/{community}.json`: a community feed.
    EngageGetCommunityFeed {
        id: "engage_get_community_feed", method: Get, hosts: YAMMER,
        path: "/api/v1/messages/in_group/{community}.json"
    },
    /// `GET /api/v1/users/by_email.json`.
    EngageGetUser {
        id: "engage_get_user", method: Get, hosts: YAMMER,
        path: "/api/v1/users/by_email.json"
    },
    /// `GET /api/v1/messages/from_user/{user}.json`.
    EngageGetUserPosts {
        id: "engage_get_user_posts", method: Get, hosts: YAMMER,
        path: "/api/v1/messages/from_user/{user}.json"
    },
    /// `POST /api/v1/messages.json`: a post, a reply or a storyline post.
    EngageCreateMessage {
        id: "engage_create_message", method: Post, hosts: YAMMER,
        path: "/api/v1/messages.json"
    },
    /// `POST /api/v1/messages/liked_by/current.json`.
    EngageLikeMessage {
        id: "engage_like_message", method: Post, hosts: YAMMER,
        path: "/api/v1/messages/liked_by/current.json"
    },
    /// `DELETE /api/v1/messages/liked_by/current.json`.
    EngageUnlikeMessage {
        id: "engage_unlike_message", method: Delete, hosts: YAMMER,
        path: "/api/v1/messages/liked_by/current.json"
    },
    /// `POST /graphql`: the Engage GraphQL endpoint (storyline settings).
    EngageQueryGraphql {
        id: "engage_query_graphql", method: Post, hosts: &["engage.cloud.microsoft"],
        path: "/graphql"
    },

    // ---- Power Automate ----

    /// `GET /providers/Microsoft.ProcessSimple/environments`.
    FlowListEnvironments {
        id: "flow_list_environments", method: Get, hosts: &["api.flow.microsoft.com"],
        path: "/providers/Microsoft.ProcessSimple/environments"
    },
    /// `GET .../environments/{environment}/flows`.
    FlowList {
        id: "flow_list", method: Get, hosts: &["api.flow.microsoft.com"],
        path: "/providers/Microsoft.ProcessSimple/environments/{environment}/flows"
    },
    /// `GET .../environments/{environment}/flows/{flow}/runs`.
    FlowListRuns {
        id: "flow_list_runs", method: Get, hosts: &["api.flow.microsoft.com"],
        path: "/providers/Microsoft.ProcessSimple/environments/{environment}/flows/{flow}/runs"
    },
    /// `POST .../environments/{environment}/flows/{flow}/triggers/manual/listCallbackUrl`: the
    /// link of a webhook flow. The answer is a secret: it is read by `Client::flow_callback_url`
    /// and never goes through `json_as`, so drift does not see it and nothing logs it.
    FlowListCallbackUrl {
        id: "flow_list_callback_url", method: Post, hosts: &["api.flow.microsoft.com"],
        path: "/providers/Microsoft.ProcessSimple/environments/{environment}/flows/{flow}/triggers/manual/listCallbackUrl"
    },

    // ---- Meeting recaps ----

    /// `GET /api/mcps/{geo}/user/meetings/contents`: meetings with a recording or transcript.
    RecapListMeetings {
        id: "recap_list_meetings", method: Get, hosts: CSA,
        path: "/api/mcps/{geo}/user/meetings/contents"
    },
    /// `GET /_api/v2.1/drives/{drive}/items/{item}/media/transcripts`: the transcripts of a
    /// recording, on the tenant's SharePoint host.
    RecapListTranscripts {
        id: "recap_list_transcripts", method: Get, hosts: &["<tenant>.sharepoint.com"],
        path: "/_api/v2.1/drives/{drive}/items/{item}/media/transcripts"
    },
}
