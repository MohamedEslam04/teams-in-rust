//! The shape of a JSON response: the tree of field names and value kinds, with no values.
//!
//! A node holds the set of kinds seen at its position (a field that is a string in one response
//! and `null` in another has kinds `{string, null}`), the item node of an array (an empty array
//! adds no evidence about its items) and the fields of an object. Each field counts how many
//! times its parent object was seen and how many times the field was present; it is `always`
//! when the two are equal. Merging adds the counts, so a merge of many responses tells an
//! optional field from one that is always sent.
//!
//! Object keys that are ids ([`crate::logsafe::is_id_like_key`]: MRIs, GUIDs, emails) are merged
//! into one field named `<key>`. When more than half of an object's keys are id-like, the whole
//! object is a map and every key goes into `<key>`. Where the baseline has `<key>`, the position
//! stays collapsed: only the keys the baseline names stay named, so a map does not switch
//! representation between responses.
//!
//! Two file formats: the baseline format ([`Baseline`], committed in `api/baselines/`) holds
//! `always` and the kinds; the observed format ([`Observed`], the serde form of [`Shape`]) keeps
//! the raw counts, so merges across sessions stay exact. The printers at the end
//! ([`Shape::to_text`], [`Shape::to_value`], [`Printer`]) are for the command-line tool.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::logsafe::is_id_like_key;

/// The field name that stands for every id-like key of an object.
pub const ANY_KEY: &str = "<key>";

/// The kind of a JSON value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ValueKind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
}

impl ValueKind {
    /// Every kind, in the order a kind set is written.
    pub const ALL: [ValueKind; 6] = [
        ValueKind::Null,
        ValueKind::Bool,
        ValueKind::Number,
        ValueKind::String,
        ValueKind::Array,
        ValueKind::Object,
    ];

    /// The kind of `value`.
    pub fn of(value: &Value) -> ValueKind {
        match value {
            Value::Null => ValueKind::Null,
            Value::Bool(_) => ValueKind::Bool,
            Value::Number(_) => ValueKind::Number,
            Value::String(_) => ValueKind::String,
            Value::Array(_) => ValueKind::Array,
            Value::Object(_) => ValueKind::Object,
        }
    }

    /// The name in files and log lines (`string`).
    pub fn as_str(self) -> &'static str {
        match self {
            ValueKind::Null => "null",
            ValueKind::Bool => "bool",
            ValueKind::Number => "number",
            ValueKind::String => "string",
            ValueKind::Array => "array",
            ValueKind::Object => "object",
        }
    }

    /// The kind named `name`.
    pub fn parse(name: &str) -> Option<ValueKind> {
        ValueKind::ALL.into_iter().find(|k| k.as_str() == name)
    }

    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// A set of [`ValueKind`]s. Written as a list of names (`["string", "null"]`), in the order of
/// [`ValueKind::ALL`]; shown as `null|string`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Kinds(u8);

impl Kinds {
    /// The empty set.
    pub const NONE: Kinds = Kinds(0);

    /// The set of `kinds`.
    pub fn of(kinds: &[ValueKind]) -> Kinds {
        let mut set = Kinds::NONE;
        for k in kinds {
            set.insert(*k);
        }
        set
    }

    pub fn insert(&mut self, kind: ValueKind) {
        self.0 |= kind.bit();
    }

    pub fn contains(self, kind: ValueKind) -> bool {
        self.0 & kind.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn union(self, other: Kinds) -> Kinds {
        Kinds(self.0 | other.0)
    }

    /// Whether the two sets share a kind.
    pub fn intersects(self, other: Kinds) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether every kind of `self` is in `other`.
    pub fn is_subset(self, other: Kinds) -> bool {
        self.0 & !other.0 == 0
    }

    /// The set without `null`.
    pub fn without_null(self) -> Kinds {
        Kinds(self.0 & !ValueKind::Null.bit())
    }

    /// The kinds in the order of [`ValueKind::ALL`].
    pub fn iter(self) -> impl Iterator<Item = ValueKind> {
        ValueKind::ALL
            .into_iter()
            .filter(move |k| self.contains(*k))
    }
}

impl fmt::Display for Kinds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("none");
        }
        for (i, k) in self.iter().enumerate() {
            if i > 0 {
                f.write_str("|")?;
            }
            f.write_str(k.as_str())?;
        }
        Ok(())
    }
}

impl Serialize for Kinds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(ValueKind::as_str))
    }
}

impl<'de> Deserialize<'de> for Kinds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        let mut set = Kinds::NONE;
        for name in &names {
            let kind = ValueKind::parse(name)
                .ok_or_else(|| D::Error::custom(format!("unknown kind {name:?}")))?;
            set.insert(kind);
        }
        Ok(set)
    }
}

/// One node of a shape. Its serde form is the observed format (with counts).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    /// The kinds seen at this position.
    pub kinds: Kinds,
    /// How many times this position held an object.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub objects: u64,
    /// The node of the items, when an array here had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<Shape>>,
    /// The fields of the objects seen here, by name (`<key>` for the id-like keys).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Field>,
}

/// A field of an object node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    /// How many times the parent object was seen since this field first appeared there (the
    /// parent's whole count after a merge).
    pub seen: u64,
    /// How many of those times the field was present.
    pub present: u64,
    #[serde(flatten)]
    pub shape: Shape,
}

impl Field {
    /// Present every time its parent object was present.
    pub fn always(&self) -> bool {
        self.present == self.seen
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Shape {
    /// The shape of one value.
    pub fn of(value: &Value) -> Shape {
        let mut shape = Shape::default();
        shape.add(value, None);
        shape
    }

    /// Adds one value at this position. `baseline` is the baseline's node for the same position:
    /// where it has `<key>`, the keys it does not name are collapsed whatever they look like.
    pub fn add(&mut self, value: &Value, baseline: Option<&Shape>) {
        self.kinds.insert(ValueKind::of(value));
        match value {
            Value::Array(items) => {
                let item_baseline = baseline.and_then(|b| b.items.as_deref());
                for item in items {
                    self.items
                        .get_or_insert_with(Box::default)
                        .add(item, item_baseline);
                }
            }
            Value::Object(map) => self.add_object(map, baseline),
            _ => {}
        }
    }

    fn add_object(&mut self, map: &Map<String, Value>, baseline: Option<&Shape>) {
        self.objects += 1;
        let objects = self.objects;
        // Every field known here: its parent was seen once more.
        for field in self.fields.values_mut() {
            field.seen += 1;
        }
        let sticky = baseline.filter(|b| b.fields.contains_key(ANY_KEY));
        let collapse_all = sticky.is_none() && {
            let ids = map.keys().filter(|k| is_id_like_key(k)).count();
            ids * 2 > map.len()
        };
        let mut any_key = false;
        for (key, value) in map {
            let collapsed = key == ANY_KEY
                || match sticky {
                    Some(b) => !b.fields.contains_key(key.as_str()),
                    None => collapse_all || is_id_like_key(key),
                };
            let name = if collapsed { ANY_KEY } else { key.as_str() };
            any_key |= collapsed;
            let child = baseline.and_then(|b| b.fields.get(name)).map(|f| &f.shape);
            // `<key>` counts once per object, after the loop; a named key once here.
            let present = u64::from(!collapsed);
            if let Some(field) = self.fields.get_mut(name) {
                field.present += present;
                field.shape.add(value, child);
            } else {
                let mut field = Field {
                    seen: objects,
                    present,
                    shape: Shape::default(),
                };
                field.shape.add(value, child);
                self.fields.insert(name.to_owned(), field);
            }
        }
        if any_key && let Some(field) = self.fields.get_mut(ANY_KEY) {
            field.present += 1;
        }
    }

    /// Merges `other` into this shape: kinds are united, items and fields merged, counts added.
    pub fn merge(&mut self, other: &Shape) {
        self.kinds = self.kinds.union(other.kinds);
        if let Some(theirs) = &other.items {
            if let Some(ours) = self.items.as_mut() {
                ours.merge(theirs);
            } else {
                self.items = Some(theirs.clone());
            }
        }
        // A field only here was absent every time `other` saw an object.
        for (name, field) in &mut self.fields {
            if !other.fields.contains_key(name) {
                field.seen += other.objects;
            }
        }
        for (name, theirs) in &other.fields {
            if let Some(ours) = self.fields.get_mut(name) {
                ours.seen += theirs.seen;
                ours.present += theirs.present;
                ours.shape.merge(&theirs.shape);
            } else {
                // A field only there was absent every time this shape saw an object.
                let mut field = theirs.clone();
                field.seen += self.objects;
                self.fields.insert(name.clone(), field);
            }
        }
        self.objects += other.objects;
    }

    /// The tree as indented lines, one per position: `name: kinds`, with `optional` for a field
    /// that was not always present. The root is `$`, array items `[]`.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        self.text_lines("$", None, 0, &mut out);
        out
    }

    fn text_lines(&self, name: &str, always: Option<bool>, indent: usize, out: &mut String) {
        let note = if always == Some(false) {
            " optional"
        } else {
            ""
        };
        let pad = " ".repeat(indent);
        out.push_str(&format!("{pad}{name}: {}{note}\n", self.kinds));
        if let Some(items) = &self.items {
            items.text_lines("[]", None, indent + 2, out);
        }
        for (key, field) in &self.fields {
            field
                .shape
                .text_lines(key, Some(field.always()), indent + 2, out);
        }
    }

    /// The tree as JSON in the baseline format (`always` and kinds, no counts).
    pub fn to_value(&self) -> Value {
        serde_json::to_value(BaselineNode::from(self)).unwrap_or(Value::Null)
    }
}

/// A baseline file: `api/baselines/<endpoint>.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "BaselineFile", from = "BaselineFile")]
pub struct Baseline {
    /// The endpoint id.
    pub endpoint: String,
    /// The day this shape was first observed (`2026-12-10`); changes only with the shape.
    pub first_observed: String,
    /// The shape. Read from a file, a field has the counts 1/1 when `always`, 1/0 otherwise.
    pub shape: Shape,
}

/// The local observed file of one endpoint: the merged shape with its counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    /// The endpoint id.
    pub endpoint: String,
    pub shape: Shape,
}

#[derive(Serialize, Deserialize)]
struct BaselineFile {
    endpoint: String,
    first_observed: String,
    shape: BaselineNode,
}

#[derive(Serialize, Deserialize)]
struct BaselineNode {
    kinds: Kinds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<Box<BaselineNode>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, BaselineField>,
}

#[derive(Serialize, Deserialize)]
struct BaselineField {
    always: bool,
    #[serde(flatten)]
    node: BaselineNode,
}

impl From<&Shape> for BaselineNode {
    fn from(shape: &Shape) -> Self {
        BaselineNode {
            kinds: shape.kinds,
            items: shape
                .items
                .as_deref()
                .map(|i| Box::new(BaselineNode::from(i))),
            fields: shape
                .fields
                .iter()
                .map(|(name, f)| {
                    let field = BaselineField {
                        always: f.always(),
                        node: BaselineNode::from(&f.shape),
                    };
                    (name.clone(), field)
                })
                .collect(),
        }
    }
}

impl From<BaselineNode> for Shape {
    fn from(node: BaselineNode) -> Self {
        Shape {
            kinds: node.kinds,
            objects: u64::from(node.kinds.contains(ValueKind::Object)),
            items: node.items.map(|i| Box::new(Shape::from(*i))),
            fields: node
                .fields
                .into_iter()
                .map(|(name, f)| {
                    let field = Field {
                        seen: 1,
                        present: u64::from(f.always),
                        shape: Shape::from(f.node),
                    };
                    (name, field)
                })
                .collect(),
        }
    }
}

impl From<Baseline> for BaselineFile {
    fn from(b: Baseline) -> Self {
        BaselineFile {
            endpoint: b.endpoint,
            first_observed: b.first_observed,
            shape: BaselineNode::from(&b.shape),
        }
    }
}

impl From<BaselineFile> for Baseline {
    fn from(f: BaselineFile) -> Self {
        Baseline {
            endpoint: f.endpoint,
            first_observed: f.first_observed,
            shape: Shape::from(f.shape),
        }
    }
}

/// Printers of one JSON value with its data hidden, for protocol discovery in the command-line
/// tool: structure, kinds and lengths, plus the values of the keys `keep` accepts (enum-like
/// keys such as `type`).
pub struct Printer<'a> {
    /// Whether the string value of a key is shown as it is.
    pub keep: &'a KeepFn<'a>,
    /// How many items of an array are shown.
    pub items: usize,
    /// [`Printer::value`] only: the text for an http(s) URL string (`graph.microsoft.com`), or
    /// `None` when it is not one. Without it a URL is a string like any other.
    pub url_host: Option<&'a UrlHostFn<'a>>,
}

/// [`Printer::keep`]: whether the string value of a key is shown.
pub type KeepFn<'a> = dyn Fn(&str) -> bool + 'a;

/// [`Printer::url_host`]: the text for an http(s) URL string, `None` when it is not one.
pub type UrlHostFn<'a> = dyn Fn(&str) -> Option<String> + 'a;

impl Printer<'_> {
    /// The value with its data replaced: a kept string as it is, a URL as `<url host>`, any
    /// other string `<str N>` (N characters), a number `<num>`; an array as its first
    /// [`Printer::items`] items followed by `"<N items>"`. Booleans and `null` stay.
    pub fn value(&self, v: &Value) -> Value {
        self.value_at(v, "")
    }

    fn value_at(&self, v: &Value, key: &str) -> Value {
        match v {
            Value::String(s) if (self.keep)(key) => Value::String(s.clone()),
            Value::String(s) => {
                let host = self.url_host.and_then(|f| f(s.as_str()));
                Value::String(match host {
                    Some(h) => format!("<url {h}>"),
                    None => format!("<str {}>", s.chars().count()),
                })
            }
            Value::Number(_) => Value::String("<num>".into()),
            Value::Array(a) => {
                let mut out: Vec<Value> = a
                    .iter()
                    .take(self.items)
                    .map(|x| self.value_at(x, key))
                    .collect();
                out.push(Value::String(format!("<{} items>", a.len())));
                Value::Array(out)
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), self.value_at(x, k)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// The value as indented lines, two spaces a level: `key: object(N)`, `key: array(N)`
    /// followed by its first [`Printer::items`] items named `[0]`, `[1]`, ..., a kept string as
    /// `key: "value"`, any other string as `key: string(N)` (N bytes), numbers and booleans as
    /// they are, `key: null`. `key` names the value itself (`$`), `indent` is the first level.
    pub fn text(&self, v: &Value, key: &str, indent: usize) -> String {
        let mut out = String::new();
        self.text_lines(v, key, indent, &mut out);
        out
    }

    fn text_lines(&self, v: &Value, key: &str, indent: usize, out: &mut String) {
        let pad = " ".repeat(indent);
        match v {
            Value::Object(m) => {
                out.push_str(&format!("{pad}{key}: object({})\n", m.len()));
                for (k, x) in m {
                    self.text_lines(x, k, indent + 2, out);
                }
            }
            Value::Array(a) => {
                out.push_str(&format!("{pad}{key}: array({})\n", a.len()));
                for (i, x) in a.iter().take(self.items).enumerate() {
                    self.text_lines(x, &format!("[{i}]"), indent + 2, out);
                }
            }
            Value::String(s) if (self.keep)(key) => out.push_str(&format!("{pad}{key}: {s:?}\n")),
            Value::String(s) => out.push_str(&format!("{pad}{key}: string({})\n", s.len())),
            Value::Number(n) => out.push_str(&format!("{pad}{key}: {n}\n")),
            Value::Bool(b) => out.push_str(&format!("{pad}{key}: {b}\n")),
            Value::Null => out.push_str(&format!("{pad}{key}: null\n")),
        }
    }

    /// The value on one line, names and kinds only: `{a: string, b: array(3), c: {d: null}}`.
    /// Ignores `keep` and `items`.
    pub fn inline(&self, v: &Value) -> String {
        match v {
            Value::Null => "null".into(),
            Value::Bool(_) => "bool".into(),
            Value::Number(_) => "number".into(),
            Value::String(_) => "string".into(),
            Value::Array(a) => format!("array({})", a.len()),
            Value::Object(o) => format!(
                "{{{}}}",
                o.iter()
                    .map(|(k, x)| format!("{k}: {}", self.inline(x)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_are_written_as_names_in_a_fixed_order() {
        let k = Kinds::of(&[ValueKind::String, ValueKind::Null]);
        assert_eq!(serde_json::to_value(k).unwrap(), json!(["null", "string"]));
        assert_eq!(k.to_string(), "null|string");
        let back: Kinds = serde_json::from_value(json!(["string", "null"])).unwrap();
        assert_eq!(back, k);
        assert!(serde_json::from_value::<Kinds>(json!(["text"])).is_err());
        assert_eq!(Kinds::NONE.to_string(), "none");
    }

    #[test]
    fn a_field_counts_its_parent_and_its_presence() {
        let mut s = Shape::of(&json!({"a": 1, "b": "x"}));
        s.merge(&Shape::of(&json!({"a": 2})));
        assert_eq!(s.objects, 2);
        assert_eq!((s.fields["a"].seen, s.fields["a"].present), (2, 2));
        assert_eq!((s.fields["b"].seen, s.fields["b"].present), (2, 1));
        // A field that appears late counts the objects seen before it.
        s.merge(&Shape::of(&json!({"a": 3, "c": true})));
        assert_eq!((s.fields["c"].seen, s.fields["c"].present), (3, 1));
        // Adding a value is the same as merging its shape.
        let mut added = Shape::of(&json!({"a": 1, "b": "x"}));
        added.add(&json!({"a": 2}), None);
        added.add(&json!({"a": 3, "c": true}), None);
        assert_eq!(added, s);
    }

    #[test]
    fn an_empty_object_still_counts_for_later_fields() {
        let mut s = Shape::of(&json!({}));
        s.merge(&Shape::of(&json!({})));
        s.merge(&Shape::of(&json!({"x": 1})));
        assert_eq!((s.fields["x"].seen, s.fields["x"].present), (3, 1));
        assert!(!s.fields["x"].always());
    }

    #[test]
    fn a_partly_id_keyed_object_collapses_only_the_ids() {
        let s = Shape::of(&json!({
            "count": 2, "kind": "x", "next": null,
            "8:orgid:2f0d4b7e-8a7c-4c1e-9d1a-3b5c6d7e8f90": {"role": "Admin"}
        }));
        assert!(s.fields.contains_key("count"));
        assert!(s.fields.contains_key(ANY_KEY));
        assert!(!s.fields.keys().any(|k| k.starts_with("8:")));
    }

    #[test]
    fn a_literal_key_named_like_the_placeholder_counts_once() {
        let s = Shape::of(&json!({"<key>": 1, "ada@contoso.com": 2, "b": 3, "c": 4}));
        let f = &s.fields[ANY_KEY];
        assert_eq!((f.seen, f.present), (1, 1));
    }

    #[test]
    fn the_baseline_format_round_trips_without_counts() {
        let mut s = Shape::of(&json!({"a": [{"b": 1}], "c": "x"}));
        s.merge(&Shape::of(&json!({"a": []})));
        let b = Baseline {
            endpoint: "conversation_list".into(),
            first_observed: "2026-12-10".into(),
            shape: s.clone(),
        };
        let text = serde_json::to_string(&b).unwrap();
        assert!(!text.contains("seen") && !text.contains("present"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["shape"]["fields"]["c"]["always"], json!(false));
        assert_eq!(v["shape"]["fields"]["a"]["always"], json!(true));
        assert_eq!(v["shape"]["fields"]["a"]["kinds"], json!(["array"]));
        assert_eq!(
            v["shape"]["fields"]["a"]["items"]["fields"]["b"],
            json!({"always": true, "kinds": ["number"]})
        );
        let back: Baseline = serde_json::from_str(&text).unwrap();
        assert!(back.shape.fields["a"].always());
        assert!(!back.shape.fields["c"].always());
        // The same shape again gives the same file.
        assert_eq!(serde_json::to_string(&back).unwrap(), text);
        assert_eq!(s.to_value(), v["shape"]);
    }

    #[test]
    fn the_observed_format_keeps_the_counts() {
        let mut s = Shape::of(&json!({"a": 1}));
        s.merge(&Shape::of(&json!({})));
        let o = Observed {
            endpoint: "conversation_list".into(),
            shape: s.clone(),
        };
        let text = serde_json::to_string(&o).unwrap();
        let back: Observed = serde_json::from_str(&text).unwrap();
        assert_eq!(back, o);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["shape"]["fields"]["a"],
            json!({"seen": 2, "present": 1, "kinds": ["number"]})
        );
    }

    #[test]
    fn text_shows_kinds_and_optional_fields() {
        let mut s = Shape::of(&json!({"a": [{"b": "x"}], "c": null}));
        s.merge(&Shape::of(&json!({"a": [], "c": 1})));
        s.merge(&Shape::of(&json!({"a": []})));
        assert_eq!(
            s.to_text(),
            "$: object\n  a: array\n    []: object\n      b: string\n  c: null|number optional\n"
        );
    }

    fn drive_host(s: &str) -> Option<String> {
        let rest = s
            .strip_prefix("https://")
            .or_else(|| s.strip_prefix("http://"))?;
        let host = rest.split('/').next()?;
        Some(if host.ends_with("-my.sharepoint.com") {
            "<tenant>-my.sharepoint.com".into()
        } else {
            host.into()
        })
    }

    /// The format of `ironteams-cli`'s `drive.rs` printer (and its test there).
    #[test]
    fn the_value_printer_keeps_structure_and_enums_but_no_data() {
        let keep = |k: &str| k == "type";
        let p = Printer {
            keep: &keep,
            items: 2,
            url_host: Some(&drive_host),
        };
        let v = json!({
            "value": [
                {"name": "Secret plan.docx", "size": 12, "type": "Word",
                 "sharedBy": {"address": "ada@contoso.com"}, "folder": null},
                {"name": "b"}, {"name": "c"}
            ],
            "@odata.nextLink": "https://graph.microsoft.com/v1.0/x?token=abc",
            "web": "https://contoso-my.sharepoint.com/personal/ada"
        });
        let s = p.value(&v).to_string();
        assert!(!s.contains("Secret") && !s.contains("ada@") && !s.contains("token=abc"));
        assert!(!s.contains("contoso"));
        assert!(s.contains("\"type\":\"Word\""));
        assert!(s.contains("<str 16>") && s.contains("<num>") && s.contains("<3 items>"));
        assert!(s.contains("<url graph.microsoft.com>"));
        assert!(s.contains("<url <tenant>-my.sharepoint.com>"));
        assert!(s.contains("\"folder\":null"));
        assert_eq!(p.value(&v)["value"].as_array().map(Vec::len), Some(3));
    }

    /// The format of the `team.rs`, `store.rs` and `find.rs` printers.
    #[test]
    fn the_text_printer_shows_types_and_lengths() {
        let keep = |k: &str| k == "role";
        let p = Printer {
            keep: &keep,
            items: 1,
            url_host: None,
        };
        // Keys in sorted order: the order of a `serde_json` map depends on its features.
        let v = json!({"a": [{"name": "Ada", "role": "Admin"}, {"x": 1}], "b": true, "n": 3, "z": null});
        assert_eq!(
            p.text(&v, "$", 0),
            "$: object(4)\n  a: array(2)\n    [0]: object(2)\n      name: string(3)\n      \
             role: \"Admin\"\n  b: true\n  n: 3\n  z: null\n"
        );
        assert_eq!(p.text(&json!([]), "answer", 2), "  answer: array(0)\n");
    }

    /// The format of the `settings.rs` printer.
    #[test]
    fn the_inline_printer_shows_names_and_kinds() {
        let never = |_: &str| false;
        let p = Printer {
            keep: &never,
            items: 0,
            url_host: None,
        };
        assert_eq!(
            p.inline(&json!({"a": "x", "b": [1, 2], "c": {"d": null, "e": 1.5, "f": false}})),
            "{a: string, b: array(2), c: {d: null, e: number, f: bool}}"
        );
    }
}
