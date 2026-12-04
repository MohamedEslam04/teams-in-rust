//! The endpoint registry (`teams_proto::endpoints`) keeps its promises: stable ids, one entry per
//! method and path, `reads` and `enums` paths that parse, and `doc` anchors that exist.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use teams_proto::endpoints::{Endpoint, EndpointSpec, ReadStep, parse_read_path};

fn specs() -> Vec<&'static EndpointSpec> {
    Endpoint::ALL
        .iter()
        .map(|e| e.spec().expect("a declared endpoint has a spec"))
        .collect()
}

/// `chat_list`, `message_send`: lowercase words joined by one underscore, at least two words.
fn is_snake_case_id(id: &str) -> bool {
    let words: Vec<&str> = id.split('_').collect();
    words.len() >= 2
        && words.iter().all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && w.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        })
}

#[test]
fn the_registry_declares_endpoints() {
    assert!(
        Endpoint::ALL.len() > 50,
        "{} endpoints",
        Endpoint::ALL.len()
    );
}

#[test]
fn ids_are_unique_and_snake_case() {
    let mut seen = HashSet::new();
    for s in specs() {
        assert!(is_snake_case_id(s.id), "not snake case: {:?}", s.id);
        assert!(seen.insert(s.id), "duplicate id {:?}", s.id);
    }
}

#[test]
fn the_label_of_an_endpoint_is_its_id() {
    for e in Endpoint::ALL {
        assert_eq!(e.label(), e.spec().unwrap().id);
    }
}

#[test]
fn the_label_only_variants_have_no_spec() {
    assert!(Endpoint::Graph("group mail").spec().is_none());
    assert_eq!(Endpoint::Graph("group mail").label(), "group mail");
    let probe = Endpoint::Probe("probe");
    assert!(probe.spec().is_none());
    assert_eq!(probe.label(), "probe");
    assert!(!Endpoint::ALL.contains(&probe));
}

#[test]
fn there_is_one_endpoint_per_method_and_path_template() {
    let mut seen: HashMap<(&str, &[&str], &str), &str> = HashMap::new();
    for s in specs() {
        assert!(s.path.starts_with('/'), "{}: path {:?}", s.id, s.path);
        assert!(!s.hosts.is_empty(), "{}: no host", s.id);
        assert!(
            s.hosts.iter().all(|h| !h.is_empty() && !h.contains('/')),
            "{}: bad host in {:?}",
            s.id,
            s.hosts
        );
        let key = (s.method.as_str(), s.hosts, s.path);
        if let Some(other) = seen.insert(key, s.id) {
            panic!(
                "{} and {other} are the same {} {}",
                s.id,
                s.method.as_str(),
                s.path
            );
        }
    }
}

#[test]
fn read_paths_parse() {
    use ReadStep::{AnyKey, Items, Key};
    let key = |s: &str| Key(s.to_owned());
    assert_eq!(
        parse_read_path("conversations[].lastMessage"),
        Ok(vec![key("conversations"), Items, key("lastMessage")])
    );
    assert_eq!(parse_read_path("[].id"), Ok(vec![Items, key("id")]));
    assert_eq!(parse_read_path("[][]"), Ok(vec![Items, Items]));
    assert_eq!(
        parse_read_path("members.<key>.role"),
        Ok(vec![key("members"), AnyKey, key("role")])
    );
    assert_eq!(
        parse_read_path(r#"["@odata.nextLink"]"#),
        Ok(vec![key("@odata.nextLink")])
    );
    assert_eq!(
        parse_read_path(r#"value[].["a.b"].c"#),
        Ok(vec![key("value"), Items, key("a.b"), key("c")])
    );
    for bad in [
        "", ".", "a.", ".a", "a..b", "a b[", "a]", "a[", "<key", "<other>", "a.[", r#"[""]"#,
        r#"["x"#, "[]x", "a[]b",
    ] {
        assert!(parse_read_path(bad).is_err(), "{bad:?} should not parse");
    }
}

#[test]
fn reads_and_enums_paths_parse() {
    for s in specs() {
        for path in s.reads {
            parse_read_path(path).unwrap_or_else(|e| panic!("{}: reads: {e}", s.id));
        }
        for (path, values) in s.enums {
            parse_read_path(path).unwrap_or_else(|e| panic!("{}: enums: {e}", s.id));
            assert!(!values.is_empty(), "{}: no values for {path}", s.id);
        }
    }
}

/// The GitHub anchor of each heading of a Markdown file: lowercase, punctuation dropped, spaces
/// become hyphens, a repeated heading gets `-1`, `-2`, ... A line that holds `<a id="name"></a>`
/// (or `<a name="name">`) adds the anchor `name`: the registry's `doc` links use those for
/// sections whose heading would give a long or unstable anchor (emoji, dates, code).
fn anchors(markdown: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut in_fence = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            for marker in ["<a id=\"", "<a name=\""] {
                if let Some((_, rest)) = line.split_once(marker)
                    && let Some((name, _)) = rest.split_once('"')
                {
                    out.insert(name.to_owned());
                }
            }
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if in_fence || hashes == 0 || hashes > 6 || !line[hashes..].starts_with(' ') {
            continue;
        }
        let base: String = line[hashes..]
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
            .map(|c| if c == ' ' { '-' } else { c })
            .collect();
        let n = counts.entry(base.clone()).or_insert(0);
        out.insert(if *n == 0 {
            base.clone()
        } else {
            format!("{base}-{n}")
        });
        *n += 1;
    }
    out
}

#[test]
fn anchors_follow_the_github_rules() {
    let a = anchors(
        "# Teams chat protocol notes\n## Sign-in ✅ 2026-11-18\n## Chat service (`<chatService>`)\n\
         ```\n# not a heading\n```\n## Sign-in ✅ 2026-11-18\n",
    );
    assert!(a.contains("teams-chat-protocol-notes"));
    assert!(a.contains("sign-in--2026-11-18"));
    assert!(a.contains("sign-in--2026-11-18-1"));
    assert!(a.contains("chat-service-chatservice"));
    assert!(!a.contains("not-a-heading"));
}

#[test]
fn explicit_anchors_count() {
    let a = anchors(
        "<a id=\"chat-service\"></a>\n\n## Chat service ✅\n<a name=\"old-style\"></a>\n\
         ```\n<a id=\"in-a-fence\"></a>\n```\n",
    );
    assert!(a.contains("chat-service") && a.contains("old-style"));
    assert!(a.contains("chat-service-"));
    assert!(!a.contains("in-a-fence"));
}

#[test]
fn doc_anchors_exist_in_the_protocol_notes() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let files = ["protocol.md", "protocol-calls.md"];
    let found: Vec<(&str, HashSet<String>)> = files
        .iter()
        .map(|f| {
            let text =
                fs::read_to_string(docs.join(f)).unwrap_or_else(|e| panic!("read docs/{f}: {e}"));
            (*f, anchors(&text))
        })
        .collect();
    assert!(
        found.iter().all(|(_, a)| !a.is_empty()),
        "no headings found in docs/protocol*.md"
    );
    for s in specs() {
        let Some(doc) = s.doc else { continue };
        // `protocol-calls.md#anchor` names the file; a bare `anchor` may be in either.
        let (only, anchor) = match doc.split_once('#') {
            Some((file, anchor)) => (Some(file), anchor),
            None => (None, doc),
        };
        let exists = found
            .iter()
            .filter(|(f, _)| only.is_none_or(|o| o == *f))
            .any(|(_, a)| a.contains(anchor));
        assert!(
            exists,
            "{}: doc anchor {doc:?} is not a heading in {files:?}",
            s.id
        );
    }
}

#[test]
fn parser_files_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut listed = 0;
    for s in specs() {
        for file in s.parser {
            listed += 1;
            assert!(
                root.join(file).is_file(),
                "{}: parser file {file:?} does not exist (path from the repository root)",
                s.id
            );
        }
    }
    assert!(listed > 0, "no endpoint lists its parser files");
}
