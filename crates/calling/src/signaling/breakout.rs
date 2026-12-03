//! Breakout rooms, the participant side: which room the organizer assigned us to, when it opens
//! and closes, and where the way back to the main meeting is.
//!
//! A room is a meeting of its own (its own thread and join link). Moving into it means leaving
//! the main meeting's call and joining the room's; coming back is the reverse. The service tells
//! a participant about a move in two ways, both read here:
//!
//! - **The assignment** ([`assignment`]): the main meeting's `localParticipantUpdate` carries
//!   `breakoutDetails.mainMeetingProperties` with `breakoutRoomVersion` and
//!   `assignedBreakoutRooms[0]` (`name`, `isOpen`, `meetingJoinUrl`, `moveJitter`). A [`Tracker`]
//!   turns the changes into moves the way Teams web does: a room that opens moves us in, a room
//!   that closes (or is taken away) sends us back, another open room moves us across.
//! - **The invite** ([`invite`]): a `replaces` call whose `invitationData.breakoutRoomData` says
//!   `isRoomInvite` (with `meetingName`) or `isMainMeetingInvite`, `relatedMeetingCoords` (the
//!   meeting to join) and `shouldAutoAcceptInvite`.
//!
//! Inside a room, its `conversationUpdate` carries `meetingDetails.breakoutDetails` with
//! `breakoutRoomProperties` (`mainMeetingJoinUrl`, `remainingRoomDuration` as `[-]hh:mm:ss`,
//! `isRoomAutoJoinEnabled`) and `additionalData` (`allowJoinBackToMainMeeting`, a JSON string or
//! an object, its values `"true"` or `true`): [`room_info`]. A room that the organizer closes
//! ends our call with `callControllerSubCode` 4097, one whose timer ran out with 5030
//! ([`room_closed`]).
//!
//! Sources: rusty-teams `crates/calling/src/breakout.rs` (MIT, parsing unit tested there, not run
//! live) and the Teams web client's code (read for facts, not copied): the move rules
//! ([`decide`]), the sub codes, the duration format and the `additionalData` flag.
//!
//! UNVERIFIED live in IronTeams: every shape here. No capture of a real move exists yet; the first
//! live test needs an organizer who opens rooms.

use serde_json::Value;
use std::time::Duration;

/// The meeting a move goes to when the room has no name.
pub const A_ROOM: &str = "a breakout room";

/// `callControllerSubCode` of a room call the organizer closed (Teams web: `isRoomEndedByOrganizer`).
pub const CLOSED_BY_ORGANIZER: i64 = 4097;
/// `callControllerSubCode` of a room call whose timer ran out (`isRoomEndedByTimerExpiration`).
pub const CLOSED_BY_TIMER: i64 = 5030;

/// The room the organizer assigned us to, as the main meeting shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub name: String,
    pub open: bool,
    /// The room's own `/l/meetup-join/` link.
    pub join_url: String,
}

/// One `mainMeetingProperties` reading: its version and our room, if we have one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub version: u64,
    pub room: Option<Room>,
}

/// Where a move goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// Into a room (from the main meeting, or from another room).
    Room { name: String, join_url: String },
    /// Back to the main meeting.
    Main,
}

/// The first value named `key`, searching the body depth first.
fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|x| find_key(x, key))),
        Value::Array(items) => items.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// A flag as Teams sends it: a boolean, or the text `"true"` / `"false"` (any case).
fn flag(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

fn non_empty(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Our room from a `localParticipantUpdate` (or any body holding `mainMeetingProperties`).
/// `None` when the body says nothing about breakout rooms; `room: None` when it lists no room
/// for us (none assigned, or the rooms were deleted).
pub fn assignment(body: &Value) -> Option<Assignment> {
    let props = find_key(body, "mainMeetingProperties").filter(|v| v.is_object())?;
    let room = props["assignedBreakoutRooms"]
        .as_array()
        .and_then(|rooms| rooms.first())
        .and_then(|r| {
            Some(Room {
                name: non_empty(&r["name"]).unwrap_or_else(|| A_ROOM.to_owned()),
                open: flag(&r["isOpen"]).unwrap_or(false),
                join_url: non_empty(&r["meetingJoinUrl"])?,
            })
        });
    Some(Assignment {
        version: props["breakoutRoomVersion"].as_u64().unwrap_or(0),
        room,
    })
}

/// Teams web's move rule between the room we were assigned (`prev`) and the one we are now
/// (`next`): a room that opens (or appears open) moves us in, an open room that closes or goes
/// away sends us back, and another open room moves us across. Anything else is no move.
pub fn decide(prev: Option<&Room>, next: Option<&Room>) -> Option<Move> {
    let to_room = |r: &Room| Move::Room {
        name: r.name.clone(),
        join_url: r.join_url.clone(),
    };
    match (prev, next) {
        (None, Some(n)) if n.open => Some(to_room(n)),
        (Some(p), Some(n)) if !p.open && n.open => Some(to_room(n)),
        (Some(p), Some(n)) if p.open && n.open && !same_meeting(&p.join_url, &n.join_url) => {
            Some(to_room(n))
        }
        (Some(p), Some(n)) if p.open && !n.open => Some(Move::Main),
        (Some(p), None) if p.open => Some(Move::Main),
        _ => None,
    }
}

/// The thread of a `/l/meetup-join/` link (`19:meeting_...@thread.v2`).
pub fn thread_of_link(link: &str) -> Option<String> {
    super::meeting::meeting_from_join_url(link)?.thread_id
}

/// Whether two join links name the same meeting: the same thread (one may be the assignment's
/// link and the other one built from an invite's coordinates), else the same text.
pub fn same_meeting(a: &str, b: &str) -> bool {
    match (thread_of_link(a), thread_of_link(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Follows the main meeting's assignments and says when one moves us. An older version than the
/// last one seen changes nothing (updates may arrive out of order).
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    version: Option<u64>,
    last: Option<Room>,
}

impl Tracker {
    pub fn apply(&mut self, a: Assignment) -> Option<Move> {
        if self.version.is_some_and(|v| a.version < v) {
            return None;
        }
        self.version = Some(a.version);
        let prev = std::mem::replace(&mut self.last, a.room);
        decide(prev.as_ref(), self.last.as_ref())
    }

    /// We came back from this open room by choice: seeing it open again is no move (the window
    /// offers "Join room" instead).
    pub fn left_by_choice(&mut self, join_url: &str) {
        self.last = Some(Room {
            name: String::new(),
            open: true,
            join_url: join_url.to_owned(),
        });
    }

    /// The room we are assigned to now, if it is open (for "Join room").
    pub fn open_room(&self) -> Option<&Room> {
        self.last.as_ref().filter(|r| r.open)
    }
}

/// A room or main-meeting invite (a `replaces` call naming the meeting to move to).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// The room's name; `None` for the main meeting.
    pub room: Option<String>,
    /// The meeting to join, as a `/l/meetup-join/` link.
    pub join_url: String,
    /// `shouldAutoAcceptInvite`: move without asking (Teams' default).
    pub auto: bool,
}

/// Reads a room or main-meeting invite from a push. `None` when the push is not one.
pub fn invite(body: &Value) -> Option<Invite> {
    let data = find_key(body, "breakoutRoomData").filter(|v| v.is_object())?;
    let main = flag(&data["isMainMeetingInvite"]).unwrap_or(false);
    if !main && !flag(&data["isRoomInvite"]).unwrap_or(false) {
        return None;
    }
    let join_url = coords_url(&data["relatedMeetingCoords"])?;
    Some(Invite {
        room: (!main).then(|| non_empty(&data["meetingName"]).unwrap_or_else(|| A_ROOM.to_owned())),
        join_url,
        auto: flag(&data["shouldAutoAcceptInvite"]).unwrap_or(true),
    })
}

/// `19_meeting_x@thread.v2` (the form in coordinates) back to `19:meeting_x@thread.v2`, with
/// Teams web's sovereign-cloud prefixes (`19_gcch_...` is `19:gcch:...`).
fn thread_of(coord: &str) -> Option<String> {
    let rest = coord
        .strip_prefix("19_")
        .or_else(|| coord.strip_prefix("19:"))?;
    for cloud in ["gcch", "dod", "gal", "fr"] {
        if let Some(tail) = rest.strip_prefix(cloud).and_then(|t| t.strip_prefix('_')) {
            return Some(format!("19:{cloud}:{tail}"));
        }
    }
    Some(format!("19:{rest}"))
}

/// A meeting's join link from its coordinates: `<tenantId>/<organizerId>/<thread>/<messageId>`
/// (the thread's first `:` written `_`), or an object with those four fields.
fn coords_url(v: &Value) -> Option<String> {
    let (tenant, organizer, thread, message) = match v {
        Value::String(s) => {
            let mut parts = s.split('/');
            (
                parts.next()?.to_owned(),
                parts.next()?.to_owned(),
                parts.next()?.to_owned(),
                parts.next().unwrap_or("0").to_owned(),
            )
        }
        Value::Object(_) => (
            non_empty(&v["tenantId"])?,
            non_empty(&v["organizerId"])?,
            non_empty(&v["threadId"])?,
            non_empty(&v["messageId"]).unwrap_or_else(|| "0".to_owned()),
        ),
        _ => return None,
    };
    if tenant.is_empty() || organizer.is_empty() {
        return None;
    }
    let thread = thread_of(&thread)?;
    Some(join_url(&thread, &message, &tenant, &organizer))
}

/// A `/l/meetup-join/` link that [`super::meeting::meeting_from_join_url`] reads back.
pub fn join_url(thread: &str, message: &str, tenant: &str, organizer: &str) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let message = if message.is_empty() { "0" } else { message };
    let context = serde_json::json!({"Tid": tenant, "Oid": organizer}).to_string();
    format!(
        "https://teams.microsoft.com/l/meetup-join/{}/{}?context={}",
        enc(thread),
        enc(message),
        enc(&context)
    )
}

/// What a room's own conversation says about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomInfo {
    /// The main meeting's join link (`mainMeetingJoinUrl`).
    pub main_join_url: Option<String>,
    /// How long the room has left (`remainingRoomDuration`), when it has a timer.
    pub remaining: Option<Duration>,
    /// The organizer lets participants go back to the main meeting themselves.
    pub can_return: Option<bool>,
}

/// Reads a room's `breakoutRoomProperties` from its conversation (the join answer or a
/// `conversationUpdate`). `None` when the body is not a room's (or says nothing about it).
pub fn room_info(body: &Value) -> Option<RoomInfo> {
    let details = find_key(body, "breakoutDetails").filter(|v| v.is_object())?;
    let props = details
        .get("breakoutRoomProperties")
        .filter(|v| v.is_object())?;
    let remaining = match &props["remainingRoomDurationMs"] {
        Value::Number(n) => n.as_u64().map(Duration::from_millis),
        _ => match &props["remainingRoomDuration"] {
            Value::Number(n) => n.as_u64().map(Duration::from_secs),
            Value::String(s) => parse_duration(s),
            _ => None,
        },
    };
    let extra = match &details["additionalData"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    };
    let can_return = flag(&extra["allowJoinBackToMainMeeting"])
        .or_else(|| flag(&props["allowJoinBackToMainMeeting"]));
    Some(RoomInfo {
        main_join_url: non_empty(&props["mainMeetingJoinUrl"]),
        remaining,
        can_return,
    })
}

/// `[-]hh:mm:ss`, as Teams formats a room's time left; a negative one is no time left.
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (negative, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let mut parts = s.split(':').map(|p| p.trim().parse::<u64>().ok());
    let (h, m, sec) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() {
        return None;
    }
    Some(if negative {
        Duration::ZERO
    } else {
        Duration::from_secs(h * 3600 + m * 60 + sec)
    })
}

/// Why a room call ended, when the room was closed under us (the organizer, or its timer).
pub fn room_closed(sub_code: i64) -> bool {
    matches!(sub_code, CLOSED_BY_ORGANIZER | CLOSED_BY_TIMER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signaling::meeting::meeting_from_join_url;
    use serde_json::json;

    const ROOM_URL: &str = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Room1abc%40thread.v2/0?context=%7b%22Tid%22%3a%22tenant-1%22%2c%22Oid%22%3a%22org-1%22%7d";
    const ROOM2_URL: &str = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Room2%40thread.v2/0?context=%7b%22Tid%22%3a%22tenant-1%22%2c%22Oid%22%3a%22org-1%22%7d";

    fn update(open: bool, version: u64, url: &str) -> Value {
        json!({"breakoutDetails": {"mainMeetingProperties": {
            "breakoutRoomVersion": version,
            "breakoutRoomManagers": [],
            "allBreakoutRooms": [{"name": "Room 1", "isOpen": open, "meetingJoinUrl": url}],
            "assignedBreakoutRooms": [{"name": "Room 1", "isOpen": open, "meetingJoinUrl": url,
                "invitees": [{"id": "8:orgid:me"}], "eTag": "1", "moveJitter": 3}],
        }}})
    }

    fn unassigned(version: u64) -> Value {
        json!({"breakoutDetails": {"mainMeetingProperties": {
            "breakoutRoomVersion": version, "assignedBreakoutRooms": []}}})
    }

    #[test]
    fn the_assignment_is_read_from_the_participant_update() {
        let a = assignment(&update(true, 5, ROOM_URL)).unwrap();
        assert_eq!(a.version, 5);
        assert_eq!(
            a.room,
            Some(Room {
                name: "Room 1".into(),
                open: true,
                join_url: ROOM_URL.into()
            })
        );
        assert_eq!(assignment(&unassigned(2)).unwrap().room, None);
        assert!(assignment(&json!({"other": 1})).is_none());
        // A room without a name still moves us.
        let nameless = json!({"mainMeetingProperties": {"assignedBreakoutRooms": [
            {"isOpen": "true", "meetingJoinUrl": ROOM_URL}]}});
        let a = assignment(&nameless).unwrap();
        assert_eq!(a.room.unwrap().name, A_ROOM);
        assert_eq!(a.version, 0);
    }

    #[test]
    fn an_opening_room_moves_us_in_once_and_its_closing_sends_us_back() {
        let mut t = Tracker::default();
        assert_eq!(
            t.apply(assignment(&update(false, 1, ROOM_URL)).unwrap()),
            None
        );
        assert_eq!(
            t.apply(assignment(&update(true, 2, ROOM_URL)).unwrap()),
            Some(Move::Room {
                name: "Room 1".into(),
                join_url: ROOM_URL.into()
            })
        );
        assert_eq!(
            t.apply(assignment(&update(true, 3, ROOM_URL)).unwrap()),
            None
        );
        assert_eq!(
            t.apply(assignment(&update(false, 4, ROOM_URL)).unwrap()),
            Some(Move::Main)
        );
        assert!(
            t.apply(assignment(&update(true, 5, ROOM_URL)).unwrap())
                .is_some()
        );
        // The rooms deleted while ours was open: back to the main meeting.
        assert_eq!(
            t.apply(assignment(&unassigned(6)).unwrap()),
            Some(Move::Main)
        );
    }

    #[test]
    fn a_late_joiner_moves_into_an_open_room_and_a_reassignment_moves_across() {
        let mut t = Tracker::default();
        assert!(matches!(
            t.apply(assignment(&update(true, 7, ROOM_URL)).unwrap()),
            Some(Move::Room { .. })
        ));
        let across = t.apply(assignment(&update(true, 8, ROOM2_URL)).unwrap());
        assert_eq!(
            across,
            Some(Move::Room {
                name: "Room 1".into(),
                join_url: ROOM2_URL.into()
            })
        );
    }

    #[test]
    fn older_versions_and_a_room_left_by_choice_do_not_move_us() {
        let mut t = Tracker::default();
        assert!(
            t.apply(assignment(&update(true, 9, ROOM_URL)).unwrap())
                .is_some()
        );
        assert_eq!(
            t.apply(assignment(&update(false, 4, ROOM_URL)).unwrap()),
            None
        );
        let mut back = Tracker::default();
        back.left_by_choice(ROOM_URL);
        assert_eq!(
            back.apply(assignment(&update(true, 1, ROOM_URL)).unwrap()),
            None
        );
        assert_eq!(back.open_room().map(|r| r.name.as_str()), Some("Room 1"));
        // It closes and opens again: that is a new opening.
        assert_eq!(
            back.apply(assignment(&update(false, 2, ROOM_URL)).unwrap()),
            Some(Move::Main)
        );
        assert!(
            back.apply(assignment(&update(true, 3, ROOM_URL)).unwrap())
                .is_some()
        );
        assert!(back.open_room().is_some());
    }

    fn invite_body(room: bool, main: bool, coords: Value) -> Value {
        json!({"callNotification": {"callType": "replaces", "invitationData": {"breakoutRoomData": {
            "isRoomInvite": room, "isMainMeetingInvite": main, "meetingName": "Room 2",
            "relatedMeetingCoords": coords, "shouldAutoAcceptInvite": true, "correlationId": "c"}},
            "meetingInfo": {"tenantId": "tenant-1", "organizerId": "org-1"}}})
    }

    #[test]
    fn a_room_invite_names_the_room_and_a_main_invite_sends_us_back() {
        let coords = json!("tenant-1/org-1/19_meeting_Room2@thread.v2/0");
        let moved = invite(&invite_body(true, false, coords.clone())).unwrap();
        assert_eq!(moved.room.as_deref(), Some("Room 2"));
        assert!(moved.auto);
        let target = meeting_from_join_url(&moved.join_url).unwrap();
        assert_eq!(
            target.thread_id.as_deref(),
            Some("19:meeting_Room2@thread.v2")
        );
        assert_eq!(target.tenant_id.as_deref(), Some("tenant-1"));
        assert_eq!(target.organizer_id.as_deref(), Some("org-1"));
        assert_eq!(target.message_id, "0");
        let back = invite(&invite_body(false, true, coords.clone())).unwrap();
        assert_eq!(back.room, None);
        assert!(invite(&invite_body(false, false, coords)).is_none());
        assert!(invite(&json!({"callNotification": {}})).is_none());
    }

    #[test]
    fn invite_coordinates_may_be_an_object_and_auto_accept_may_be_off() {
        let coords = json!({"tenantId": "t", "organizerId": "o",
            "threadId": "19_gcch_meeting_x@thread.v2", "messageId": "0"});
        let mut body = invite_body(true, false, coords);
        body["callNotification"]["invitationData"]["breakoutRoomData"]["shouldAutoAcceptInvite"] =
            json!(false);
        let moved = invite(&body).unwrap();
        assert!(!moved.auto);
        let target = meeting_from_join_url(&moved.join_url).unwrap();
        assert_eq!(
            target.thread_id.as_deref(),
            Some("19:gcch:meeting_x@thread.v2")
        );
        assert!(invite(&invite_body(true, false, json!("t/o"))).is_none());
        assert!(invite(&invite_body(true, false, json!("t/o/nonsense/0"))).is_none());
    }

    #[test]
    fn a_built_link_and_the_assignment_link_name_the_same_room() {
        let built = join_url("19:meeting_Room1abc@thread.v2", "0", "tenant-1", "org-1");
        assert!(same_meeting(&built, ROOM_URL));
        assert!(!same_meeting(ROOM2_URL, ROOM_URL));
        assert!(same_meeting("x", "x"));
        let mut t = Tracker::default();
        t.left_by_choice(&built);
        assert_eq!(
            t.apply(assignment(&update(true, 1, ROOM_URL)).unwrap()),
            None
        );
    }

    #[test]
    fn the_room_assignment_link_is_a_join_link() {
        let target = meeting_from_join_url(ROOM_URL).unwrap();
        assert_eq!(
            target.thread_id.as_deref(),
            Some("19:meeting_Room1abc@thread.v2")
        );
        assert_eq!(target.organizer_id.as_deref(), Some("org-1"));
    }

    #[test]
    fn a_room_says_its_way_back_its_time_left_and_whether_we_may_go_back() {
        let update = json!({"meetingDetails": {"breakoutDetails": {
            "breakoutRoomProperties": {"mainMeetingJoinUrl": ROOM_URL,
                "remainingRoomDuration": "00:09:30", "isRoomAutoJoinEnabled": true},
            "additionalData": "{\"allowJoinBackToMainMeeting\":\"True\"}"}}});
        let info = room_info(&update).unwrap();
        assert_eq!(info.main_join_url.as_deref(), Some(ROOM_URL));
        assert_eq!(info.remaining, Some(Duration::from_secs(570)));
        assert_eq!(info.can_return, Some(true));
        let seconds = json!({"breakoutDetails": {"breakoutRoomProperties": {
            "remainingRoomDuration": 600}, "additionalData": {"allowJoinBackToMainMeeting": false}}});
        let info = room_info(&seconds).unwrap();
        assert_eq!(info.remaining, Some(Duration::from_secs(600)));
        assert_eq!(info.can_return, Some(false));
        assert_eq!(info.main_join_url, None);
        let ms = json!({"breakoutDetails": {"breakoutRoomProperties": {
            "remainingRoomDurationMs": 61_000, "remainingRoomDuration": "00:05:00"}}});
        assert_eq!(
            room_info(&ms).unwrap().remaining,
            Some(Duration::from_secs(61))
        );
        // The main meeting's own update is not a room's.
        assert!(room_info(&json!({"breakoutDetails": {"mainMeetingProperties": {}}})).is_none());
        assert!(room_info(&json!({"meetingDetails": {}})).is_none());
    }

    #[test]
    fn durations_read_as_teams_writes_them() {
        assert_eq!(parse_duration("01:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_duration("-00:00:05"), Some(Duration::ZERO));
        assert_eq!(parse_duration("10:00"), None);
        assert_eq!(parse_duration("aa"), None);
        assert_eq!(parse_duration("1:2:3:4"), None);
    }

    #[test]
    fn a_closed_room_ends_with_its_own_sub_codes() {
        assert!(room_closed(4097));
        assert!(room_closed(5030));
        assert!(!room_closed(5000));
        assert!(!room_closed(0));
    }
}
