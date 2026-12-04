//! The problem report: what leaves the app when it confirms a breaking API change.
//!
//! Every field comes from a closed set (design goal G2): a version, a month-long random id,
//! the app's version, the OS, the account kind, a registry endpoint id, one of its read paths,
//! the kind of change and, for a changed kind, the two kind sets. No text, value, host or log
//! line can be in it, because the type has no field for one. `deny_unknown_fields` keeps it so
//! when a report is read back.

use serde::{Deserialize, Serialize};
use teams_proto::drift::{Change, DriftEvent};

/// The report format version, the `v` field.
pub const VERSION: u32 = 1;

/// One report, exactly as it is sent and as it is kept in the local record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProblemReport {
    /// The format version ([`VERSION`]).
    pub v: u32,
    /// 32 lowercase hex characters, new each month (see `install_id`).
    pub install: String,
    /// The app's semver.
    pub app_version: String,
    /// `linux`, `windows` or `macos`.
    pub os: String,
    /// `work` or `personal`.
    pub account_kind: String,
    /// A registry endpoint id (`conversation_list`).
    pub endpoint: String,
    /// One of the endpoint's `reads` or `enums` paths (`conversations[].id`).
    pub path: String,
    /// `missing`, `kind_changed` or `unknown_enum_value`.
    pub change: String,
    /// The baseline's kinds joined with `|` (`null|string`): only for `kind_changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The answer's kinds joined with `|`: only for `kind_changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

impl ProblemReport {
    /// The report for a confirmed breaking difference. `account_kind` is the `work` or
    /// `personal` value the drift store gets, `install` the id from `install_id::current`.
    /// The sink only ever gets breaking differences; an informational one (`added`) would give
    /// a report the Worker rejects.
    pub fn from_drift(event: &DriftEvent, account_kind: &str, install: &str) -> ProblemReport {
        let (from, to) = match &event.change {
            Change::KindChanged { from, to } => (Some(from.to_string()), Some(to.to_string())),
            _ => (None, None),
        };
        ProblemReport {
            v: VERSION,
            install: install.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            os: std::env::consts::OS.to_owned(),
            account_kind: account_kind.to_owned(),
            endpoint: event.endpoint.to_owned(),
            path: event.path.clone(),
            change: event.change.name().to_owned(),
            from,
            to,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use teams_proto::drift::{Kind, Kinds, ValueKind};

    const INSTALL: &str = "0123456789abcdef0123456789abcdef";

    fn event(change: Change) -> DriftEvent {
        DriftEvent {
            endpoint: "conversation_list",
            kind: Kind::Breaking,
            path: "conversations[].id".into(),
            change,
        }
    }

    #[test]
    fn a_missing_field_gives_the_plain_fields() {
        let r = ProblemReport::from_drift(&event(Change::Missing), "work", INSTALL);
        assert_eq!(r.v, 1);
        assert_eq!(r.install, INSTALL);
        assert_eq!(r.app_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(r.os, std::env::consts::OS);
        assert_eq!(r.account_kind, "work");
        assert_eq!(r.endpoint, "conversation_list");
        assert_eq!(r.path, "conversations[].id");
        assert_eq!(r.change, "missing");
        assert_eq!((r.from, r.to), (None, None));
    }

    #[test]
    fn an_unknown_enum_value_has_no_kinds() {
        let r = ProblemReport::from_drift(&event(Change::UnknownEnumValue), "personal", INSTALL);
        assert_eq!(r.change, "unknown_enum_value");
        assert_eq!(r.account_kind, "personal");
        assert_eq!((r.from, r.to), (None, None));
    }

    #[test]
    fn a_changed_kind_joins_the_kind_names_with_a_bar() {
        let change = Change::KindChanged {
            from: Kinds::of(&[ValueKind::Null, ValueKind::String]),
            to: Kinds::of(&[ValueKind::Number]),
        };
        let r = ProblemReport::from_drift(&event(change), "work", INSTALL);
        assert_eq!(r.change, "kind_changed");
        assert_eq!(r.from.as_deref(), Some("null|string"));
        assert_eq!(r.to.as_deref(), Some("number"));
    }

    #[test]
    fn from_and_to_are_left_out_of_the_json_unless_the_kind_changed() {
        let r = ProblemReport::from_drift(&event(Change::Missing), "work", INSTALL);
        let json: Value = serde_json::to_value(&r).unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(!keys.contains(&"from") && !keys.contains(&"to"), "{keys:?}");
        assert_eq!(keys.len(), 8);
    }

    #[test]
    fn the_json_round_trips() {
        let change = Change::KindChanged {
            from: Kinds::of(&[ValueKind::String]),
            to: Kinds::of(&[ValueKind::Null, ValueKind::Object]),
        };
        for change in [Change::Missing, Change::UnknownEnumValue, change] {
            let r = ProblemReport::from_drift(&event(change), "work", INSTALL);
            let text = serde_json::to_string(&r).unwrap();
            assert_eq!(serde_json::from_str::<ProblemReport>(&text).unwrap(), r);
        }
    }

    #[test]
    fn an_unknown_field_is_rejected() {
        let r = ProblemReport::from_drift(&event(Change::Missing), "work", INSTALL);
        let mut json = serde_json::to_value(&r).unwrap();
        json["message"] = json!("hello");
        assert!(serde_json::from_value::<ProblemReport>(json).is_err());
    }

    #[test]
    fn a_missing_required_field_is_rejected() {
        let r = ProblemReport::from_drift(&event(Change::Missing), "work", INSTALL);
        let mut json = serde_json::to_value(&r).unwrap();
        json.as_object_mut().unwrap().remove("endpoint");
        assert!(serde_json::from_value::<ProblemReport>(json).is_err());
    }
}
