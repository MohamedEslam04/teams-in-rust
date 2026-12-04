//! Classifies the differences between one response's shape and the endpoint's baseline.
//!
//! *Breaking*: a `reads` path that is `always` in the baseline is absent while its parent object
//! is present, or its kinds no longer include any of the baseline's non-null kinds; or an `enums`
//! field has a value the registry does not list. *Informational*: every other difference (a new
//! field, a field missing or changed that is not `always` or not in `reads`). An absent parent,
//! an empty array or `null` is no evidence for the fields below it.

use std::borrow::Cow;
use std::mem::discriminant;

use serde_json::Value;

use super::Change;
use super::shape::{ANY_KEY, Field, Kinds, Shape};
use crate::endpoints::{EndpointSpec, ReadStep, parse_read_path};

/// One difference of a response from the baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    /// Where, in the `reads` path syntax (`conversations[].lastMessage`; `$` is the root).
    pub path: String,
    pub change: Change,
    /// A difference the parser may break on (before the N-in-a-row rule).
    pub breaking: bool,
}

/// The differences of one response: `seen` is its shape (built with the baseline, so collapsed
/// maps line up), `value` the response itself, used only for `enums`.
pub fn compare(spec: &EndpointSpec, baseline: &Shape, seen: &Shape, value: &Value) -> Vec<Diff> {
    let checks = checks(spec, baseline, seen, value);
    let mut diffs: Vec<Diff> = checks
        .iter()
        .filter_map(|c| match &c.outcome {
            Outcome::Broken(change) => Some(Diff {
                path: c.path.clone(),
                change: change.clone(),
                breaking: true,
            }),
            Outcome::NoEvidence | Outcome::Fine => None,
        })
        .collect();
    diffs.extend(informational(baseline, seen, &checks));
    diffs
}

/// The result of one breaking check on one response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The response says nothing about the path (its parent is absent, an empty array, `null`).
    NoEvidence,
    /// The path is as the baseline has it.
    Fine,
    Broken(Change),
}

/// A breaking check of one `reads` or `enums` path.
#[derive(Clone, Debug)]
pub(crate) struct Check {
    pub path: String,
    pub outcome: Outcome,
}

/// The breaking checks: one per `reads` path and one per `enums` path that parses.
pub(crate) fn checks(
    spec: &EndpointSpec,
    baseline: &Shape,
    seen: &Shape,
    value: &Value,
) -> Vec<Check> {
    let mut out = Vec::new();
    for path in spec.reads {
        let Ok(steps) = parse_read_path(path) else {
            continue;
        };
        out.push(Check {
            path: format_path(&steps),
            outcome: check_read(&steps, baseline, seen),
        });
    }
    for (path, known) in spec.enums {
        let Ok(steps) = parse_read_path(path) else {
            continue;
        };
        let mut values = Vec::new();
        scalars(value, &steps, &mut values);
        let outcome = if values.is_empty() {
            Outcome::NoEvidence
        } else if values.iter().all(|v| {
            let v: &str = v;
            known.contains(&v)
        }) {
            Outcome::Fine
        } else {
            Outcome::Broken(Change::UnknownEnumValue)
        };
        out.push(Check {
            path: format_path(&steps),
            outcome,
        });
    }
    out
}

/// Every difference of `seen` from `baseline` that no check in `checks` reports as broken.
pub(crate) fn informational(baseline: &Shape, seen: &Shape, checks: &[Check]) -> Vec<Diff> {
    let mut all = Vec::new();
    walk(baseline, seen, &mut String::new(), &mut all);
    all.retain(|d| {
        !checks.iter().any(|c| {
            c.path == d.path
                && matches!(&c.outcome, Outcome::Broken(b) if discriminant(b) == discriminant(&d.change))
        })
    });
    all
}

/// The node at `steps` below `node`, if the shape has one.
fn descend<'a>(mut node: &'a Shape, steps: &[ReadStep]) -> Option<&'a Shape> {
    for step in steps {
        node = match step {
            ReadStep::Key(name) => &node.fields.get(name.as_str())?.shape,
            ReadStep::AnyKey => &node.fields.get(ANY_KEY)?.shape,
            ReadStep::Items => node.items.as_deref()?,
        };
    }
    Some(node)
}

fn check_read(steps: &[ReadStep], baseline: &Shape, seen: &Shape) -> Outcome {
    let Some((last, parents)) = steps.split_last() else {
        return Outcome::NoEvidence;
    };
    // A path the baseline does not have cannot break (the registry test catches it); a parent
    // this response does not have is no evidence.
    let (Some(base_parent), Some(seen_parent)) =
        (descend(baseline, parents), descend(seen, parents))
    else {
        return Outcome::NoEvidence;
    };
    match last {
        ReadStep::Key(name) => check_field(
            base_parent.fields.get(name.as_str()),
            seen_parent,
            name,
            true,
        ),
        // An empty map is no evidence, like an empty array.
        ReadStep::AnyKey => {
            check_field(base_parent.fields.get(ANY_KEY), seen_parent, ANY_KEY, false)
        }
        ReadStep::Items => match (&base_parent.items, &seen_parent.items) {
            (Some(b), Some(s)) => check_kinds(b.kinds, s.kinds),
            _ => Outcome::NoEvidence,
        },
    }
}

fn check_field(base: Option<&Field>, seen_parent: &Shape, name: &str, can_miss: bool) -> Outcome {
    let Some(base) = base.filter(|f| f.always()) else {
        return Outcome::NoEvidence;
    };
    if seen_parent.objects == 0 {
        return Outcome::NoEvidence;
    }
    match seen_parent.fields.get(name).filter(|f| f.present > 0) {
        Some(field) => check_kinds(base.shape.kinds, field.shape.kinds),
        None if can_miss => Outcome::Broken(Change::Missing),
        None => Outcome::NoEvidence,
    }
}

/// `null` is no evidence; any shared non-null kind is fine.
fn check_kinds(base: Kinds, seen: Kinds) -> Outcome {
    let (base_nn, seen_nn) = (base.without_null(), seen.without_null());
    if base_nn.is_empty() || seen_nn.is_empty() {
        Outcome::NoEvidence
    } else if base_nn.intersects(seen_nn) {
        Outcome::Fine
    } else {
        Outcome::Broken(Change::KindChanged {
            from: base,
            to: seen,
        })
    }
}

/// The scalar values at `steps` in `value` (strings as they are, numbers and booleans as text).
/// They are compared in memory and never leave this module.
fn scalars<'a>(value: &'a Value, steps: &[ReadStep], out: &mut Vec<Cow<'a, str>>) {
    let Some((step, rest)) = steps.split_first() else {
        match value {
            Value::String(s) => out.push(Cow::Borrowed(s)),
            Value::Number(n) => out.push(Cow::Owned(n.to_string())),
            Value::Bool(b) => out.push(Cow::Owned(b.to_string())),
            Value::Null | Value::Array(_) | Value::Object(_) => {}
        }
        return;
    };
    match (step, value) {
        (ReadStep::Key(name), Value::Object(map)) => {
            if let Some(v) = map.get(name.as_str()) {
                scalars(v, rest, out);
            }
        }
        (ReadStep::AnyKey, Value::Object(map)) => {
            for v in map.values() {
                scalars(v, rest, out);
            }
        }
        (ReadStep::Items, Value::Array(items)) => {
            for v in items {
                scalars(v, rest, out);
            }
        }
        _ => {}
    }
}

/// The informational walk: kinds that the baseline does not have, fields missing while their
/// parent object is present, fields the baseline does not have.
fn walk(base: &Shape, seen: &Shape, path: &mut String, out: &mut Vec<Diff>) {
    if !seen.kinds.is_subset(base.kinds) {
        out.push(Diff {
            path: shown(path),
            change: Change::KindChanged {
                from: base.kinds,
                to: seen.kinds,
            },
            breaking: false,
        });
    }
    if let (Some(b), Some(s)) = (&base.items, &seen.items) {
        let len = path.len();
        path.push_str("[]");
        walk(b, s, path, out);
        path.truncate(len);
    }
    if seen.objects == 0 {
        return;
    }
    for (name, base_field) in &base.fields {
        let len = path.len();
        push_key(path, name);
        match seen.fields.get(name).filter(|f| f.present > 0) {
            Some(seen_field) => walk(&base_field.shape, &seen_field.shape, path, out),
            // An empty map is no evidence.
            None if name != ANY_KEY => out.push(Diff {
                path: path.clone(),
                change: Change::Missing,
                breaking: false,
            }),
            None => {}
        }
        path.truncate(len);
    }
    for name in seen.fields.keys() {
        if !base.fields.contains_key(name) {
            let len = path.len();
            push_key(path, name);
            out.push(Diff {
                path: path.clone(),
                change: Change::Added,
                breaking: false,
            });
            path.truncate(len);
        }
    }
}

/// The path as shown: `$` for the root.
fn shown(path: &str) -> String {
    if path.is_empty() {
        "$".to_owned()
    } else {
        path.to_owned()
    }
}

/// Appends a field name in the `reads` syntax: `.name`, `.<key>`, or `.["a.b"]` for a name with
/// a character the syntax uses.
fn push_key(path: &mut String, name: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    let quote =
        name != ANY_KEY && (name.is_empty() || name.contains(['.', '[', ']', '<', '>', '"']));
    if quote {
        path.push_str("[\"");
        path.push_str(name);
        path.push_str("\"]");
    } else {
        path.push_str(name);
    }
}

/// A parsed path written back in its canonical form.
pub(crate) fn format_path(steps: &[ReadStep]) -> String {
    let mut path = String::new();
    for step in steps {
        match step {
            ReadStep::Key(name) => push_key(&mut path, name),
            ReadStep::AnyKey => push_key(&mut path, ANY_KEY),
            ReadStep::Items => path.push_str("[]"),
        }
    }
    shown(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_written_back_as_they_parse() {
        for p in [
            "conversations[].lastMessage",
            "[].id",
            "members.<key>.role",
            r#"["@odata.nextLink"]"#,
            r#"value[].["a.b"].c"#,
        ] {
            assert_eq!(format_path(&parse_read_path(p).unwrap()), p);
        }
    }
}
