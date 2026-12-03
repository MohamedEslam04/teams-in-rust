//! Breakout rooms, the organizer side: list a meeting's rooms, create N of them, assign people,
//! open and close them, set the timer and whether participants are moved automatically or may
//! return to the main meeting, and send an announcement to every room.
//!
//! The service is the Teams middle tier's `beta/breakoutRoom` (Teams web's `breakoutRoom` API:
//! service `MiddleTier`, auth source `CMDStable`, which sends no skypetoken). Each path ends in
//! the main meeting's coordinates, `<tenantId>/<organizerId>/<threadId>/<messageId>` with every
//! `:` of the thread written `_`; a change carries `?newVersion=<n>`, the rooms' version it
//! expects (`breakoutRoomVersion` of the participant update). Facts read from the Teams web
//! client's code (not copied).
//!
//! UNVERIFIED: all of it. No organizer has run these from IronTeams; the token (our Spaces one,
//! as for [`crate::meeting_options`]) is a guess, and so is the version a change should name. The
//! participant side (`calling::signaling::breakout`) does not depend on any of this.

use crate::broker::Audience;
use crate::client::Client;
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::{Value, json};

/// The region of the URLs when the middle tier's own is not known.
const FALLBACK_REGION: &str = "emea";

/// A meeting as the service addresses it (the main meeting, or one room).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coordinates {
    pub tenant_id: String,
    pub organizer_id: String,
    /// `19:meeting_...@thread.v2`.
    pub thread_id: String,
    /// `"0"` for a meeting chat.
    pub message_id: String,
}

impl Coordinates {
    fn wire_thread(&self) -> String {
        self.thread_id.replace(':', "_")
    }

    fn message(&self) -> &str {
        if self.message_id.is_empty() {
            "0"
        } else {
            &self.message_id
        }
    }

    /// The path tail: `<tenant>/<organizer>/<thread with _>/<message>`.
    pub fn path(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.tenant_id,
            self.organizer_id,
            self.wire_thread(),
            self.message()
        )
    }

    /// A room in a request body.
    pub fn body(&self) -> Value {
        json!({
            "tenantId": self.tenant_id,
            "organizerId": self.organizer_id,
            "threadId": self.wire_thread(),
            "messageId": self.message(),
        })
    }
}

/// The rooms' settings (Teams' "Room settings").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomSettings {
    /// The rooms' timer in minutes; `None` for no timer.
    pub minutes: Option<u32>,
    /// Participants may go back to the main meeting themselves.
    pub allow_return: bool,
    /// Participants are moved into their room as it opens (else they are asked).
    pub move_automatically: bool,
    /// Participants pick their own room.
    pub self_select: bool,
}

/// One room's people for an assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomPeople {
    pub room: Coordinates,
    pub name: String,
    /// The people's MRIs (`8:orgid:<oid>`).
    pub people: Vec<String>,
}

/// One operation of the organizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// The rooms with their people.
    List,
    /// Create this many rooms (Teams names them Room 1, Room 2, ...).
    Create(u32),
    /// Put these people in these rooms (the assignment, manual or one made automatically).
    Assign(Vec<RoomPeople>),
    Open(Vec<Coordinates>),
    Close(Vec<Coordinates>),
    Settings(RoomSettings),
    /// A message to every room.
    Announce {
        room_threads: Vec<String>,
        message: String,
    },
    DeleteAll,
}

/// The request one [`Op`] sends: its method, the path under the middle tier, and its body.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub name: &'static str,
    pub method: Method,
    /// `beta/breakoutRoom/...`, relative to the middle tier (`.../api/mt/<region>/`).
    pub path: String,
    pub body: Option<Value>,
}

/// `hh:mm:00`, as Teams sends a room timer.
fn duration(minutes: u32) -> String {
    format!("{:02}:{:02}:00", minutes / 60, minutes % 60)
}

/// The request for `op` on the meeting `main`, expecting the rooms' `version` (a change only).
pub fn request(main: &Coordinates, op: &Op, version: Option<u64>) -> Request {
    let at = main.path();
    let v = version.map_or_else(String::new, |v| format!("?newVersion={v}"));
    let listed = |list: &[Coordinates]| -> Vec<Value> {
        list.iter()
            .map(|c| json!({"coordinates": c.body()}))
            .collect()
    };
    let (name, method, path, body) = match op {
        Op::List => ("list", Method::GET, format!("bulk/{at}"), None),
        Op::Create(n) => (
            "create",
            Method::POST,
            format!("{at}{v}"),
            Some(json!({"breakoutRoomConfigurations": {"roomCount": n}, "preconfiguration": []})),
        ),
        Op::Assign(list) => {
            let body: Vec<Value> = list
                .iter()
                .map(|r| {
                    json!({
                        "coordinates": r.room.body(),
                        "roomName": r.name,
                        "participants": r.people.iter().map(|m| json!({"mri": m})).collect::<Vec<_>>(),
                        "settings": {"restrictChatAccess": false},
                    })
                })
                .collect();
            (
                "assign",
                Method::PUT,
                format!("bulk/{at}{v}"),
                Some(Value::Array(body)),
            )
        }
        Op::Open(list) => (
            "open",
            Method::POST,
            format!("open/{at}{v}"),
            Some(json!({"rooms": listed(list), "useNewTimerFlow": true})),
        ),
        Op::Close(list) => (
            "close",
            Method::POST,
            format!("close/{at}{v}"),
            Some(json!({"rooms": listed(list)})),
        ),
        Op::Settings(s) => (
            "settings",
            Method::PUT,
            format!("settings/{at}{v}"),
            Some(json!({
                "allowUsersToSelectBreakoutRoom": s.self_select,
                "roomDuration": s.minutes.map(duration).unwrap_or_default(),
                "managers": [],
                "extensionData": {
                    "allowJoinBackToMainMeeting": s.allow_return.to_string(),
                    "allowMoveParticipantsAutomatically": s.move_automatically.to_string(),
                },
            })),
        ),
        Op::Announce {
            room_threads,
            message,
        } => (
            "announce",
            Method::POST,
            format!("announce/{at}"),
            Some(json!({"roomThreadIds": room_threads, "message": message})),
        ),
        Op::DeleteAll => (
            "delete all",
            Method::DELETE,
            format!("rooms/all/{at}{v}"),
            None,
        ),
    };
    Request {
        name,
        method,
        path: format!("beta/breakoutRoom/{path}"),
        body,
    }
}

/// One room of a list answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub name: String,
    pub coordinates: Coordinates,
    pub people: Vec<String>,
}

/// The rooms of a list or create answer (`breakoutRoomMeetings`, `breakoutMeetings` or
/// `breakoutRooms`, each room with its `threadId`, `messageId`, `roomName` and `participants`;
/// the tenant and organizer are the answer's own unless the room names them).
pub fn rooms(answer: &Value) -> Vec<Room> {
    let list = ["breakoutRoomMeetings", "breakoutMeetings", "breakoutRooms"]
        .iter()
        .find_map(|k| answer[*k].as_array());
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    list.into_iter()
        .flatten()
        .filter(|r| r["threadId"].is_string())
        .map(|r| {
            let or = |k: &str| {
                if r[k].is_string() {
                    text(&r[k])
                } else {
                    text(&answer[k])
                }
            };
            let thread = text(&r["threadId"]);
            Room {
                name: text(&r["roomName"]),
                coordinates: Coordinates {
                    tenant_id: or("tenantId"),
                    organizer_id: or("organizerId"),
                    // Teams writes the thread back with its `:` (only the first `_` was one).
                    thread_id: match thread.strip_prefix("19_") {
                        Some(rest) => format!("19:{rest}"),
                        None => thread,
                    },
                    message_id: text(&r["messageId"]),
                },
                people: r["participants"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p["mri"].as_str().map(str::to_owned))
                    .collect(),
            }
        })
        .collect()
}

/// The region of a middle tier URL (`https://teams.microsoft.com/api/mt/emea` is `emea`).
fn region_of(middle_tier: &str) -> &str {
    middle_tier
        .split_once("/api/mt/")
        .map(|(_, region)| region.trim_matches('/'))
        .filter(|region| !region.is_empty() && !region.contains('/'))
        .unwrap_or(FALLBACK_REGION)
}

impl Client {
    /// Sends one organizer operation on the meeting `main`. Returns the service's answer (`Null`
    /// when it has no body). Errors: [`Error::Status`] for a refusal (401/403: our token, or we
    /// are not an organizer).
    pub async fn breakout_rooms(
        &self,
        main: &Coordinates,
        op: &Op,
        version: Option<u64>,
    ) -> Result<Value> {
        let r = request(main, op, version);
        let region = region_of(&self.middle_tier().await).to_owned();
        let url = format!("https://teams.microsoft.com/api/mt/{region}/{}", r.path);
        let (status, text) = self
            .request_as(&Audience::Spaces, r.method, &url, r.body.as_ref(), &[])
            .await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("breakout rooms", status, &text));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting() -> Coordinates {
        Coordinates {
            tenant_id: "t".into(),
            organizer_id: "o".into(),
            thread_id: "19:meeting_abc@thread.v2".into(),
            message_id: String::new(),
        }
    }

    fn room(n: &str) -> Coordinates {
        Coordinates {
            thread_id: format!("19:meeting_{n}@thread.v2"),
            message_id: "0".into(),
            ..meeting()
        }
    }

    #[test]
    fn each_operation_names_the_main_meeting_and_the_version() {
        let m = meeting();
        assert_eq!(
            request(&m, &Op::List, None).path,
            "beta/breakoutRoom/bulk/t/o/19_meeting_abc@thread.v2/0"
        );
        let create = request(&m, &Op::Create(3), Some(4));
        assert_eq!(create.method, Method::POST);
        assert_eq!(
            create.path,
            "beta/breakoutRoom/t/o/19_meeting_abc@thread.v2/0?newVersion=4"
        );
        assert_eq!(
            create.body.unwrap()["breakoutRoomConfigurations"]["roomCount"],
            3
        );
        let open = request(&m, &Op::Open(vec![room("r1")]), Some(5));
        assert!(open.path.starts_with("beta/breakoutRoom/open/t/o/"));
        assert_eq!(
            open.body.unwrap()["rooms"][0]["coordinates"]["threadId"],
            "19_meeting_r1@thread.v2"
        );
        let close = request(&m, &Op::Close(vec![room("r1")]), Some(6));
        assert!(close.path.starts_with("beta/breakoutRoom/close/"));
        assert!(close.path.ends_with("?newVersion=6"));
        let gone = request(&m, &Op::DeleteAll, Some(7));
        assert_eq!(gone.method, Method::DELETE);
        assert!(gone.path.starts_with("beta/breakoutRoom/rooms/all/"));
    }

    #[test]
    fn settings_send_the_timer_and_the_flags_as_teams_does() {
        let s = RoomSettings {
            minutes: Some(75),
            allow_return: true,
            move_automatically: false,
            self_select: false,
        };
        let r = request(&meeting(), &Op::Settings(s), Some(1));
        assert_eq!(r.method, Method::PUT);
        let b = r.body.unwrap();
        assert_eq!(b["roomDuration"], "01:15:00");
        assert_eq!(b["extensionData"]["allowJoinBackToMainMeeting"], "true");
        assert_eq!(
            b["extensionData"]["allowMoveParticipantsAutomatically"],
            "false"
        );
        let none = request(&meeting(), &Op::Settings(RoomSettings::default()), None);
        assert_eq!(none.body.unwrap()["roomDuration"], "");
    }

    #[test]
    fn assignments_and_announcements_carry_their_rooms() {
        let assign = Op::Assign(vec![RoomPeople {
            room: room("r1"),
            name: "Room 1".into(),
            people: vec!["8:orgid:a".into()],
        }]);
        let r = request(&meeting(), &assign, Some(2));
        assert_eq!(r.method, Method::PUT);
        assert!(r.path.starts_with("beta/breakoutRoom/bulk/"));
        let b = r.body.unwrap();
        assert_eq!(b[0]["roomName"], "Room 1");
        assert_eq!(b[0]["participants"][0]["mri"], "8:orgid:a");
        let say = Op::Announce {
            room_threads: vec!["19:meeting_r1@thread.v2".into()],
            message: "Five minutes left".into(),
        };
        let r = request(&meeting(), &say, None);
        assert_eq!(
            r.path,
            "beta/breakoutRoom/announce/t/o/19_meeting_abc@thread.v2/0"
        );
        assert_eq!(r.body.unwrap()["message"], "Five minutes left");
    }

    #[test]
    fn a_list_answer_gives_each_room_its_coordinates_and_people() {
        let answer = json!({"tenantId": "t", "organizerId": "o", "breakoutRoomMeetings": [
            {"roomName": "Room 1", "threadId": "19_meeting_r1@thread.v2", "messageId": "0",
             "participants": [{"mri": "8:orgid:a"}, {"upn": "b@x"}]},
            {"roomName": "Room 2", "threadId": "19:meeting_r2@thread.v2", "organizerId": "o2"},
            {"roomName": "broken"}]});
        let list = rooms(&answer);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].coordinates, room("r1"));
        assert_eq!(list[0].people, ["8:orgid:a"]);
        assert_eq!(list[1].coordinates.thread_id, "19:meeting_r2@thread.v2");
        assert_eq!(list[1].coordinates.organizer_id, "o2");
        assert!(rooms(&json!({})).is_empty());
    }

    #[test]
    fn the_region_is_the_middle_tiers() {
        assert_eq!(region_of("https://teams.microsoft.com/api/mt/amer"), "amer");
        assert_eq!(region_of(""), FALLBACK_REGION);
    }
}
