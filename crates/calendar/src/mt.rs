//! Reading the calendar of a Teams free (personal) account from the Teams middle tier.
//!
//! Teams free has no Graph calendar: its web client reads
//! `GET {middle tier}/beta/me/calendarEvents?StartDate={ISO}&EndDate={ISO}` and answers
//! `{"type": "Microsoft.Teams.MiddleTier.Calendar.Contracts.Models.CalendarEvent", "value": [...]}`
//! (docs/spikes/teams-free-rail-features.md). The answer is the events of the range, series
//! already expanded; there is no delta, so the caller reads the visible range again. The item
//! shape was NOT observed live (the test account has no events): the parser follows the field
//! list of the web client (`CalendarEventSelectFields`) and reads what it cannot be sure of
//! tolerantly. UNVERIFIED live.

use reqwest::Method;
use serde_json::Value;
use teams_proto::endpoints::Endpoint;
use teams_proto::time::parse_iso_ms;
use teams_proto::{Client, Result};

use crate::api::Calendar;
use crate::event::{Attendee, AttendeeKind, Event, Response, SeriesType, ShowAs};
use crate::range::format_iso_ms;
use crate::tz::local_to_utc_ms;

const DAY_MS: i64 = 86_400_000;

/// The URL of the events of `[start_ms, end_ms)` under the middle tier `base`
/// (`https://teams.live.com/api/mt`).
pub fn mt_view_url(base: &str, start_ms: i64, end_ms: i64) -> String {
    format!(
        "{}/beta/me/calendarEvents?StartDate={}&EndDate={}",
        base.trim_end_matches('/'),
        format_iso_ms(start_ms),
        format_iso_ms(end_ms)
    )
}

impl Calendar {
    /// Every event of a Teams free account that overlaps `[start_ms, end_ms)`. Read-only.
    pub async fn view_personal(client: &Client, start_ms: i64, end_ms: i64) -> Result<Vec<Event>> {
        let started = std::time::Instant::now();
        let url = mt_view_url(&client.middle_tier().await, start_ms, end_ms);
        let result = client
            .json(Endpoint::CalendarEventsGet, Method::GET, &url, None)
            .await
            .map(|page| parse_mt_events(&page));
        match &result {
            Ok(events) => tracing::info!(
                count = events.len(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "calendar: fetched the Teams free events"
            ),
            Err(e) => tracing::warn!(
                err = %crate::graph::err_kind(e),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "calendar: fetching the Teams free events failed"
            ),
        }
        result
    }
}

/// Parses `{"value": [...]}` (or a bare array) of the middle tier. Items without an id are
/// skipped.
pub fn parse_mt_events(page: &Value) -> Vec<Event> {
    let items = page.get("value").unwrap_or(page);
    let Some(items) = items.as_array() else {
        return Vec::new();
    };
    let events: Vec<Event> = items.iter().filter_map(parse_mt_event).collect();
    if events.len() < items.len() {
        tracing::warn!(
            skipped = items.len() - events.len(),
            total = items.len(),
            "calendar: Teams free events without an id skipped"
        );
    }
    events
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The first non-empty of `keys`, as text.
fn first_text(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| text(v, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

/// A time with an explicit offset (`Z`, `+02:00`) is read as written; one without is wall time in
/// `zone` (the event's `eventTimeZone`, UTC when missing or unknown).
fn time_ms(s: &str, zone: &str) -> Option<i64> {
    let s = s.trim();
    let explicit = s.ends_with(['Z', 'z']) || s.get(19..).is_some_and(|r| r.contains(['+', '-']));
    if explicit {
        return parse_iso_ms(s);
    }
    local_to_utc_ms(s, zone).or_else(|| local_to_utc_ms(s, "UTC"))
}

/// The calendar day an all-day time names, as UTC midnight: the date as written, whatever the
/// zone, because an all-day event is a date and not an instant.
fn day_ms(s: &str) -> Option<i64> {
    let date = s.trim().get(..10)?;
    parse_iso_ms(&format!("{date}T00:00:00Z"))
}

fn show_as(s: &str) -> ShowAs {
    match s.to_ascii_lowercase().as_str() {
        "free" => ShowAs::Free,
        "tentative" => ShowAs::Tentative,
        "busy" => ShowAs::Busy,
        "oof" | "outofoffice" => ShowAs::Oof,
        "workingelsewhere" => ShowAs::WorkingElsewhere,
        _ => ShowAs::Unknown,
    }
}

fn response(s: &str) -> Response {
    match s.to_ascii_lowercase().as_str() {
        "organizer" => Response::Organizer,
        "accepted" | "accept" => Response::Accepted,
        "tentativelyaccepted" | "tentative" => Response::Tentative,
        "declined" | "decline" => Response::Declined,
        "notresponded" => Response::NotResponded,
        _ => Response::None,
    }
}

fn series_type(v: &Value, master: Option<&str>) -> SeriesType {
    match text(v, "eventType").to_ascii_lowercase().as_str() {
        "occurrence" => SeriesType::Occurrence,
        "exception" => SeriesType::Exception,
        "recurringmaster" | "seriesmaster" => SeriesType::SeriesMaster,
        "" if master.is_some() => SeriesType::Occurrence,
        _ => SeriesType::Single,
    }
}

/// An attendee is an object (address and name at the top or under `emailAddress`) or just an
/// address.
fn attendee(a: &Value) -> Option<Attendee> {
    if let Some(addr) = a.as_str() {
        let addr = addr.trim();
        return (!addr.is_empty()).then(|| Attendee {
            name: String::new(),
            email: addr.to_string(),
            response: Response::None,
            kind: AttendeeKind::Required,
        });
    }
    let inner = a.get("emailAddress").unwrap_or(&Value::Null);
    let email = [first_text(a, &["address", "email"]), text(inner, "address")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let name = [first_text(a, &["name", "displayName"]), text(inner, "name")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if email.is_empty() && name.is_empty() {
        return None;
    }
    let status = a.get("status").unwrap_or(&Value::Null);
    let answer = [
        first_text(a, &["response", "responseType"]),
        text(status, "response"),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    Some(Attendee {
        name,
        email,
        response: response(&answer),
        kind: match text(a, "type").to_ascii_lowercase().as_str() {
            "optional" => AttendeeKind::Optional,
            "resource" => AttendeeKind::Resource,
            _ => AttendeeKind::Required,
        },
    })
}

/// The place: a plain string, or an object with a `displayName`.
fn location(v: &Value) -> String {
    match v.get("location") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(o @ Value::Object(_)) => first_text(o, &["displayName", "name"]),
        _ => String::new(),
    }
}

/// Parses one middle-tier event. `None` when it has no id.
pub(crate) fn parse_mt_event(v: &Value) -> Option<Event> {
    let id = first_text(
        v,
        &["objectId", "iCalUid", "iCalUId", "cleanGlobalObjectId"],
    );
    if id.is_empty() {
        return None;
    }
    let zone = text(v, "eventTimeZone");
    let zone = if zone.is_empty() { "UTC" } else { &zone };
    let is_all_day = flag(v, "isAllDayEvent");
    let (start, end) = (text(v, "startTime"), text(v, "endTime"));
    let (start_ms, end_ms) = if is_all_day {
        let s = day_ms(&start)
            .or_else(|| time_ms(&start, zone))
            .unwrap_or(0);
        let e = day_ms(&end).filter(|e| *e > s).unwrap_or(s + DAY_MS);
        (s, e)
    } else {
        let s = time_ms(&start, zone).unwrap_or_else(|| {
            tracing::warn!(
                zone,
                "calendar: Teams free event start is unreadable, using 0"
            );
            0
        });
        (s, time_ms(&end, zone).unwrap_or(s))
    };
    let series_master_id = Some(text(v, "seriesMasterId")).filter(|s| !s.is_empty());
    let kind = series_type(v, series_master_id.as_deref());
    let join_url = [
        "joinOnlineMeetingUrl",
        "skypeTeamsMeetingUrl",
        "shortOnlineMeetingJoinUrl",
        "onlineMeetingConfLink",
    ]
    .iter()
    .map(|k| text(v, k))
    .find(|u| u.starts_with("https://"));
    let mut my = response(&text(v, "myResponseType"));
    if my == Response::None && flag(v, "isOrganizer") {
        my = Response::Organizer;
    }
    let reminder_minutes = flag(v, "isReminderSet")
        .then(|| v.get("reminderMinutesBeforeStart").and_then(Value::as_u64))
        .flatten()
        .and_then(|m| u32::try_from(m).ok());
    Some(Event {
        id,
        ical_uid: first_text(v, &["iCalUid", "iCalUId", "cleanGlobalObjectId"]),
        event_type: kind,
        series_master_id,
        subject: text(v, "subject"),
        start_ms,
        end_ms,
        is_all_day,
        show_as: show_as(&text(v, "showAs")),
        response: my,
        is_cancelled: flag(v, "isCancelled"),
        sensitivity_private: flag(v, "isPrivate"),
        categories: v
            .get("categories")
            .and_then(Value::as_array)
            .map(|c| {
                c.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        organizer_name: text(v, "organizerName"),
        organizer_email: text(v, "organizerAddress"),
        location: location(v),
        is_online_meeting: flag(v, "isOnlineMeeting") || join_url.is_some(),
        join_url,
        web_link: String::new(),
        is_recurring: kind != SeriesType::Single,
        body_preview: text(v, "bodyPreview"),
        attendees: v
            .get("attendees")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(attendee).collect())
            .unwrap_or_default(),
        reminder_minutes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Built from the field list of the web client's `CalendarEventSelectFields` (the spike), with
    /// invented values: no real data.
    fn meeting() -> Value {
        json!({
            "objectId": "AAMkAGE-example-1",
            "iCalUid": "040000008200E00074C5B7101A82E008-example",
            "cleanGlobalObjectId": "clean-example-1",
            "subject": "Project sync",
            "startTime": "2026-12-07T09:00:00",
            "endTime": "2026-12-07T09:30:00",
            "eventTimeZone": "UTC",
            "eventType": "Single",
            "isAllDayEvent": false,
            "isCancelled": false,
            "isOnlineMeeting": true,
            "isOrganizer": false,
            "isPrivate": false,
            "isReminderSet": true,
            "reminderMinutesBeforeStart": 10,
            "joinOnlineMeetingUrl": "https://teams.live.com/meet/9876543210123",
            "shortOnlineMeetingJoinUrl": "https://teams.live.com/meet/short",
            "location": "Online",
            "myResponseType": "Accepted",
            "organizerName": "Sam Example",
            "organizerAddress": "sam@example.test",
            "showAs": "Busy",
            "bodyPreview": "Agenda: roadmap",
            "categories": ["Blue category"],
            "attendees": [
                {"name": "Alex Example", "address": "alex@example.test", "type": "Required", "response": "Accepted"},
                {"emailAddress": {"name": "Room 4", "address": "room4@example.test"}, "type": "Resource"}
            ]
        })
    }

    #[test]
    fn the_url_names_the_range_in_the_form_the_web_client_uses() {
        assert_eq!(
            mt_view_url(
                "https://teams.live.com/api/mt/",
                1_795_564_800_000,
                1_796_169_600_000
            ),
            "https://teams.live.com/api/mt/beta/me/calendarEvents?StartDate=2026-11-25T00:00:00.000Z&EndDate=2026-12-02T00:00:00.000Z"
        );
    }

    #[test]
    fn a_meeting_maps_every_field_the_calendar_shows() {
        let page = json!({
            "type": "Microsoft.Teams.MiddleTier.Calendar.Contracts.Models.CalendarEvent",
            "value": [meeting()]
        });
        let e = &parse_mt_events(&page)[0];
        assert_eq!(e.id, "AAMkAGE-example-1");
        assert_eq!(e.ical_uid, "040000008200E00074C5B7101A82E008-example");
        assert_eq!(e.subject, "Project sync");
        assert_eq!(e.start_ms, parse_iso_ms("2026-12-07T09:00:00Z").unwrap());
        assert_eq!(e.end_ms, parse_iso_ms("2026-12-07T09:30:00Z").unwrap());
        assert!(!e.is_all_day && !e.is_cancelled && !e.sensitivity_private);
        assert_eq!(e.event_type, SeriesType::Single);
        assert!(!e.is_recurring);
        assert_eq!(e.show_as, ShowAs::Busy);
        assert_eq!(e.response, Response::Accepted);
        assert_eq!(e.organizer_name, "Sam Example");
        assert_eq!(e.organizer_email, "sam@example.test");
        assert_eq!(e.location, "Online");
        assert!(e.is_online_meeting);
        assert_eq!(
            e.join_url.as_deref(),
            Some("https://teams.live.com/meet/9876543210123")
        );
        assert_eq!(e.body_preview, "Agenda: roadmap");
        assert_eq!(e.categories, ["Blue category"]);
        assert_eq!(e.reminder_minutes, Some(10));
        assert_eq!(e.attendees.len(), 2);
        assert_eq!(e.attendees[0].name, "Alex Example");
        assert_eq!(e.attendees[0].email, "alex@example.test");
        assert_eq!(e.attendees[0].response, Response::Accepted);
        assert_eq!(e.attendees[0].kind, AttendeeKind::Required);
        assert_eq!(e.attendees[1].email, "room4@example.test");
        assert_eq!(e.attendees[1].kind, AttendeeKind::Resource);
    }

    #[test]
    fn a_time_without_an_offset_is_read_in_the_event_zone_and_one_with_an_offset_as_written() {
        let mut v = meeting();
        v["eventTimeZone"] = json!("Africa/Cairo");
        v["startTime"] = json!("2026-12-07T09:00:00.0000000");
        v["endTime"] = json!("2026-12-07T09:30:00+02:00");
        let e = parse_mt_event(&v).unwrap();
        // Cairo is UTC+2 in December.
        assert_eq!(e.start_ms, parse_iso_ms("2026-12-07T07:00:00Z").unwrap());
        assert_eq!(e.end_ms, parse_iso_ms("2026-12-07T07:30:00Z").unwrap());
        // A zone the table does not know falls back to UTC.
        v["eventTimeZone"] = json!("Nowhere/Land");
        v["endTime"] = json!("2026-12-07T09:30:00Z");
        let e = parse_mt_event(&v).unwrap();
        assert_eq!(e.start_ms, parse_iso_ms("2026-12-07T09:00:00Z").unwrap());
    }

    #[test]
    fn an_all_day_event_is_a_date_from_midnight_to_the_next_midnight() {
        let v = json!({
            "objectId": "all-day-1",
            "subject": "Holiday",
            "isAllDayEvent": true,
            "startTime": "2026-12-25T00:00:00",
            "endTime": "2026-12-26T00:00:00",
            "eventTimeZone": "Africa/Cairo",
            "showAs": "Free"
        });
        let e = parse_mt_event(&v).unwrap();
        assert!(e.is_all_day);
        assert_eq!(e.start_ms, parse_iso_ms("2026-12-25T00:00:00Z").unwrap());
        assert_eq!(e.end_ms, parse_iso_ms("2026-12-26T00:00:00Z").unwrap());
        assert_eq!(e.show_as, ShowAs::Free);
        // An end that is missing or not after the start makes it one day long.
        let mut one = v.clone();
        one["endTime"] = json!("2026-12-25T00:00:00");
        assert_eq!(
            parse_mt_event(&one).unwrap().end_ms,
            parse_iso_ms("2026-12-26T00:00:00Z").unwrap()
        );
    }

    #[test]
    fn answers_organizer_cancelled_private_and_recurring_events_map_to_the_model() {
        let mut v = meeting();
        v["myResponseType"] = json!("None");
        v["isOrganizer"] = json!(true);
        v["isCancelled"] = json!(true);
        v["isPrivate"] = json!(true);
        v["eventType"] = json!("Occurrence");
        v["seriesMasterId"] = json!("master-1");
        let e = parse_mt_event(&v).unwrap();
        assert_eq!(e.response, Response::Organizer);
        assert!(e.is_cancelled && e.sensitivity_private && e.is_recurring);
        assert_eq!(e.event_type, SeriesType::Occurrence);
        assert_eq!(e.series_master_id.as_deref(), Some("master-1"));
        for (wire, want) in [
            ("TentativelyAccepted", Response::Tentative),
            ("Declined", Response::Declined),
            ("NotResponded", Response::NotResponded),
            ("Organizer", Response::Organizer),
        ] {
            v["myResponseType"] = json!(wire);
            assert_eq!(parse_mt_event(&v).unwrap().response, want, "{wire}");
        }
        for (wire, want) in [
            ("Free", ShowAs::Free),
            ("Tentative", ShowAs::Tentative),
            ("Oof", ShowAs::Oof),
            ("WorkingElsewhere", ShowAs::WorkingElsewhere),
            ("Surprise", ShowAs::Unknown),
        ] {
            v["showAs"] = json!(wire);
            assert_eq!(parse_mt_event(&v).unwrap().show_as, want, "{wire}");
        }
    }

    #[test]
    fn the_join_link_is_the_first_teams_one_and_an_event_without_one_is_not_online() {
        let mut v = meeting();
        v["joinOnlineMeetingUrl"] = json!("");
        assert_eq!(
            parse_mt_event(&v).unwrap().join_url.as_deref(),
            Some("https://teams.live.com/meet/short")
        );
        v["shortOnlineMeetingJoinUrl"] = json!(null);
        v["isOnlineMeeting"] = json!(false);
        v["onlineMeetingConfLink"] = json!("not a link");
        let e = parse_mt_event(&v).unwrap();
        assert_eq!(e.join_url, None);
        assert!(!e.is_online_meeting);
    }

    #[test]
    fn a_missing_or_unset_reminder_is_none_and_a_location_object_reads() {
        let mut v = meeting();
        v["isReminderSet"] = json!(false);
        v["location"] = json!({"displayName": "Cafe"});
        let e = parse_mt_event(&v).unwrap();
        assert_eq!(e.reminder_minutes, None);
        assert_eq!(e.location, "Cafe");
    }

    #[test]
    fn items_without_an_id_are_skipped_and_an_empty_range_is_empty() {
        let page = json!({"value": [{"subject": "no id"}, meeting()]});
        assert_eq!(parse_mt_events(&page).len(), 1);
        // The empty answer of an account with no events.
        let empty = json!({"type": "Microsoft.Teams.MiddleTier.Calendar.Contracts.Models.CalendarEvent", "value": []});
        assert!(parse_mt_events(&empty).is_empty());
        assert!(parse_mt_events(&Value::Null).is_empty());
        // The id falls back to the iCalendar uid.
        let v = json!({"iCalUid": "uid-only", "startTime": "2026-12-07T09:00:00Z", "endTime": "2026-12-07T10:00:00Z"});
        assert_eq!(parse_mt_event(&v).unwrap().id, "uid-only");
    }
}
