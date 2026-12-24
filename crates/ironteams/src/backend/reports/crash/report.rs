//! The crash report: what leaves the app after a panic or a freeze
//! (docs/designs/crash-reports.md, "Wire contract").
//!
//! Every field is an enum value, a number, a value from a closed list (`site`, `trail`) or a
//! value in a fixed format (`install`, `app_version`): there is no field for log text, a panic
//! message, a name or an account id. `deny_unknown_fields` keeps it so when a report is read
//! back. [`PendingReport`] is what waits on the device until it can be sent: it has no install
//! id and names its run, so it never reads as a [`CrashReport`].

use serde::{Deserialize, Serialize};

/// The report format version, the `v` field.
pub const VERSION: u32 = 1;
/// The `site` of a panic in code that is neither the workspace's nor public (see [`site_from`]).
pub const DEPENDENCY: &str = "<dependency>";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Panic,
    Freeze,
}

/// Which side froze.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The Slint event loop thread.
    Ui,
    /// The backend's tokio runtime.
    Runtime,
}

/// How long a freeze lasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bucket {
    #[serde(rename = "20-60s")]
    UpToAMinute,
    #[serde(rename = "1-5m")]
    UpToFiveMinutes,
    #[serde(rename = "over-5m")]
    OverFiveMinutes,
    /// The run ended while frozen (no clean exit).
    #[serde(rename = "killed")]
    Killed,
    /// The machine slept during the freeze, or the run ended cleanly before it was measured.
    #[serde(rename = "unknown")]
    Unknown,
}

impl Bucket {
    /// The bucket of a freeze that ended after `secs` seconds without a beat.
    pub fn of_secs(secs: u64) -> Bucket {
        match secs {
            0..60 => Bucket::UpToAMinute,
            60..300 => Bucket::UpToFiveMinutes,
            _ => Bucket::OverFiveMinutes,
        }
    }
}

/// The kind of account the window runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Work,
    Personal,
    /// Works in an organisation that is not its home.
    Guest,
}

impl AccountKind {
    /// `guest` first (the account tag's rule), then `personal` for a Microsoft consumer
    /// account, else `work`.
    pub fn of(personal: bool, guest: bool) -> AccountKind {
        if guest {
            AccountKind::Guest
        } else if personal {
            AccountKind::Personal
        } else {
            AccountKind::Work
        }
    }
}

/// One report, exactly as it is sent and as it is kept in the local record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashReport {
    /// The format version ([`VERSION`]).
    pub v: u32,
    /// 32 lowercase hex characters, new each month (`reports::install_id`).
    pub install: String,
    /// The semver of the version that crashed.
    pub app_version: String,
    /// `linux`, `windows` or `macos`.
    pub os: String,
    /// `x86_64` or `aarch64`.
    pub arch: String,
    pub account_kind: AccountKind,
    pub kind: Kind,
    /// Panic only: the file, from the repository root, or [`DEPENDENCY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// Panic only: the line, 1 to 999999.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Panic only: whether the run it happened in never reached its clean exit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fatal: Option<bool>,
    /// Freeze only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// Freeze only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<Bucket>,
    /// The names of the last commands (`trail::COMMANDS`), oldest first, at most 20.
    pub trail: Vec<String>,
}

impl CrashReport {
    /// The identity of the problem, as the Worker's `crashKey` makes it:
    /// `crash:panic:<site>` or `crash:freeze:<side>`. No line, no version.
    pub fn key(&self) -> String {
        match (self.kind, &self.site, self.side) {
            (Kind::Panic, Some(site), _) => format!("crash:panic:{site}"),
            (Kind::Freeze, _, Some(Side::Ui)) => "crash:freeze:ui".into(),
            (Kind::Freeze, _, Some(Side::Runtime)) => "crash:freeze:runtime".into(),
            // Not a report the pipeline builds.
            (Kind::Panic, None, _) => "crash:panic:".into(),
            (Kind::Freeze, _, None) => "crash:freeze:".into(),
        }
    }
}

/// A report waiting on the device: written by the panic sink or the freeze hook, sent by a
/// later pass. The install id and `fatal` are added when it is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingReport {
    /// The run that wrote it (`<pid>-<start ms>`): its clean-exit marker decides `fatal`.
    pub run: String,
    pub app_version: String,
    pub account_kind: AccountKind,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// A freeze's bucket, once it ended; none while it lasts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<Bucket>,
    pub trail: Vec<String>,
}

impl PendingReport {
    /// A panic at `file`:`line` with the trail of the moment.
    pub fn panic(run: &str, account_kind: AccountKind, file: &str, line: u32) -> PendingReport {
        PendingReport {
            run: run.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            account_kind,
            kind: Kind::Panic,
            site: Some(site_from(file)),
            line: Some(line.clamp(1, 999_999)),
            side: None,
            bucket: None,
            trail: Vec::new(),
        }
    }

    /// A freeze of `side` that has just begun.
    pub fn freeze(run: &str, account_kind: AccountKind, side: Side) -> PendingReport {
        PendingReport {
            run: run.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            account_kind,
            kind: Kind::Freeze,
            site: None,
            line: None,
            side: Some(side),
            bucket: None,
            trail: Vec::new(),
        }
    }

    /// The report to send. `clean`: the run reached its clean exit. A panic is fatal unless it
    /// did; a freeze with no bucket yet was cut short: `killed` without a clean exit, `unknown`
    /// with one.
    pub fn to_report(&self, install: &str, clean: bool) -> CrashReport {
        let panic = self.kind == Kind::Panic;
        let bucket = self.bucket.unwrap_or(if clean {
            Bucket::Unknown
        } else {
            Bucket::Killed
        });
        CrashReport {
            v: VERSION,
            install: install.to_owned(),
            app_version: self.app_version.clone(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            account_kind: self.account_kind,
            kind: self.kind,
            site: if panic { self.site.clone() } else { None },
            line: if panic { self.line } else { None },
            fatal: panic.then_some(!clean),
            side: if panic { None } else { self.side },
            bucket: (!panic).then_some(bucket),
            trail: self.trail.clone(),
        }
    }
}

/// The `site` of a panic location, with `/` separators and nothing of the local machine: a
/// workspace file as it is (`crates/...`, or a patched dependency's `third_party/...`), `dep:<crate>-<version>/<file>` for a crates.io crate,
/// `std:library/...` for the standard library, and [`DEPENDENCY`] for anything else (a git or
/// private registry dependency, a path that could name the user).
pub fn site_from(file: &str) -> String {
    let path = file.replace('\\', "/");
    let workspace = (path.starts_with("crates/") || path.starts_with("third_party/"))
        && path.ends_with(".rs")
        && !path.split('/').any(|part| part == ".." || part.is_empty());
    if workspace {
        return path;
    }
    public_site(&path).unwrap_or_else(|| DEPENDENCY.to_owned())
}

/// The `dep:` or `std:` form of a path into public code. The Worker accepts the same shapes
/// (`worker/src/crash/validate.ts`); what it would refuse must not be made here, or the report is
/// lost.
fn public_site(path: &str) -> Option<String> {
    if let Some((_, rest)) = path.split_once("/registry/src/index.crates.io-") {
        let (_, in_registry) = rest.split_once('/')?;
        let (krate, file) = in_registry.split_once('/')?;
        return plain_file(file).then(|| format!("dep:{krate}/{file}"));
    }
    let (_, file) = path.strip_prefix("/rustc/")?.split_once('/')?;
    let inside = ["core", "alloc", "std"]
        .iter()
        .find_map(|k| file.strip_prefix(&format!("library/{k}/src/")))?;
    plain_file(inside).then(|| format!("std:{file}"))
}

/// A short relative `.rs` path of lowercase names.
fn plain_file(file: &str) -> bool {
    file.len() <= 120
        && file.strip_suffix(".rs").is_some_and(|stem| {
            stem.split('/').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const INSTALL: &str = "0123456789abcdef0123456789abcdef";

    fn panic_at(file: &str) -> PendingReport {
        let mut p = PendingReport::panic("1-2", AccountKind::Work, file, 212);
        p.trail = vec!["SelectChat".into(), "Send".into()];
        p
    }

    #[test]
    fn a_workspace_path_is_kept_and_anything_else_is_a_dependency() {
        let outbox = "crates/ironteams/src/backend/outbox.rs";
        assert_eq!(site_from(outbox), outbox);
        assert_eq!(site_from(r"crates\ironteams\src\backend\outbox.rs"), outbox);
        let patched = "third_party/i-slint-core-1.19.0-patched/properties.rs";
        assert_eq!(site_from(patched), patched);
        for other in [
            "/home/sara/.cargo/registry/src/my-company-6f17d22bba15001f/secret-1.0.0/src/lib.rs",
            "/home/sara/.cargo/git/checkouts/fork-1a2b/3c4d/src/lib.rs",
            "/home/sara/.cargo/registry/src/index.crates.io-6f17d22bba15001f/tokio-1.48.0/src/../../x.rs",
            "/home/sara/.cargo/registry/src/index.crates.io-6f17d22bba15001f/tokio-1.48.0/src/My File.rs",
            "/rustc/90b35a6239c3d8bdabc530a6a0816f7ff89a0aaf/compiler/rustc_driver/src/lib.rs",
            "/home/sara/src/teams-in-rust/crates/ironteams/src/main.rs",
            "crates/../../etc/passwd.rs",
            "crates/ironteams/build/out.txt",
            "src/main.rs",
            "",
        ] {
            assert_eq!(site_from(other), DEPENDENCY, "{other}");
        }
    }

    #[test]
    fn a_public_crate_or_the_standard_library_is_named_without_the_local_path() {
        for (file, site) in [
            (
                "/home/sara/.cargo/registry/src/index.crates.io-6f17d22bba15001f/tokio-1.48.0/src/runtime/park.rs",
                "dep:tokio-1.48.0/src/runtime/park.rs",
            ),
            (
                r"C:\Users\sara\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\slint-1.14.0\lib.rs",
                "dep:slint-1.14.0/lib.rs",
            ),
            (
                "/rustc/90b35a6239c3d8bdabc530a6a0816f7ff89a0aaf/library/core/src/option.rs",
                "std:library/core/src/option.rs",
            ),
        ] {
            assert_eq!(site_from(file), site, "{file}");
        }
    }

    #[test]
    fn keys_name_the_file_or_the_side_only() {
        let r = panic_at("crates/ironteams/src/backend/outbox.rs").to_report(INSTALL, false);
        assert_eq!(
            r.key(),
            "crash:panic:crates/ironteams/src/backend/outbox.rs"
        );
        let r = panic_at("/opt/vendor/lib.rs").to_report(INSTALL, false);
        assert_eq!(r.key(), "crash:panic:<dependency>");
        let f = PendingReport::freeze("1-2", AccountKind::Work, Side::Ui);
        assert_eq!(f.to_report(INSTALL, false).key(), "crash:freeze:ui");
        let f = PendingReport::freeze("1-2", AccountKind::Work, Side::Runtime);
        assert_eq!(f.to_report(INSTALL, false).key(), "crash:freeze:runtime");
    }

    #[test]
    fn a_panic_is_fatal_unless_its_run_ended_cleanly() {
        let p = panic_at("crates/ironteams/src/main.rs");
        let fatal = p.to_report(INSTALL, false);
        assert_eq!(fatal.fatal, Some(true));
        assert_eq!((fatal.side, fatal.bucket), (None, None));
        assert_eq!(p.to_report(INSTALL, true).fatal, Some(false));
    }

    #[test]
    fn a_freeze_cut_short_is_killed_or_unknown_and_a_measured_one_keeps_its_bucket() {
        let mut f = PendingReport::freeze("1-2", AccountKind::Guest, Side::Ui);
        assert_eq!(f.to_report(INSTALL, false).bucket, Some(Bucket::Killed));
        assert_eq!(f.to_report(INSTALL, true).bucket, Some(Bucket::Unknown));
        f.bucket = Some(Bucket::UpToFiveMinutes);
        let r = f.to_report(INSTALL, false);
        assert_eq!(r.bucket, Some(Bucket::UpToFiveMinutes));
        assert_eq!((r.site, r.line, r.fatal), (None, None, None));
        assert_eq!(r.side, Some(Side::Ui));
        assert_eq!(r.account_kind, AccountKind::Guest);
    }

    #[test]
    fn buckets_by_seconds() {
        assert_eq!(Bucket::of_secs(20), Bucket::UpToAMinute);
        assert_eq!(Bucket::of_secs(59), Bucket::UpToAMinute);
        assert_eq!(Bucket::of_secs(60), Bucket::UpToFiveMinutes);
        assert_eq!(Bucket::of_secs(299), Bucket::UpToFiveMinutes);
        assert_eq!(Bucket::of_secs(300), Bucket::OverFiveMinutes);
    }

    #[test]
    fn the_account_kind_is_guest_first_then_personal() {
        assert_eq!(AccountKind::of(false, false), AccountKind::Work);
        assert_eq!(AccountKind::of(true, false), AccountKind::Personal);
        assert_eq!(AccountKind::of(false, true), AccountKind::Guest);
        assert_eq!(AccountKind::of(true, true), AccountKind::Guest);
    }

    #[test]
    fn a_panic_report_has_exactly_the_panic_fields() {
        let r = panic_at("crates/ironteams/src/main.rs").to_report(INSTALL, false);
        let json = serde_json::to_value(&r).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "account_kind",
                "app_version",
                "arch",
                "fatal",
                "install",
                "kind",
                "line",
                "os",
                "site",
                "trail",
                "v"
            ]
        );
        assert_eq!(json["kind"], "panic");
        assert_eq!(json["account_kind"], "work");
        assert_eq!(json["trail"], json!(["SelectChat", "Send"]));
        assert_eq!(serde_json::from_value::<CrashReport>(json).unwrap(), r);
    }

    #[test]
    fn a_freeze_report_has_exactly_the_freeze_fields() {
        let mut f = PendingReport::freeze("1-2", AccountKind::Personal, Side::Runtime);
        f.bucket = Some(Bucket::OverFiveMinutes);
        let json = serde_json::to_value(f.to_report(INSTALL, true)).unwrap();
        let obj = json.as_object().unwrap();
        for absent in ["site", "line", "fatal"] {
            assert!(!obj.contains_key(absent), "{absent}");
        }
        assert_eq!(json["side"], "runtime");
        assert_eq!(json["bucket"], "over-5m");
        assert_eq!(json["account_kind"], "personal");
    }

    #[test]
    fn an_unknown_or_missing_field_is_refused() {
        let r = panic_at("crates/ironteams/src/main.rs").to_report(INSTALL, false);
        let mut json = serde_json::to_value(&r).unwrap();
        json["message"] = json!("the sky fell");
        assert!(serde_json::from_value::<CrashReport>(json).is_err());
        let mut json = serde_json::to_value(&r).unwrap();
        json.as_object_mut().unwrap().remove("install");
        assert!(serde_json::from_value::<CrashReport>(json).is_err());
        let mut json = serde_json::to_value(&r).unwrap();
        json["bucket"] = json!("forever");
        assert!(serde_json::from_value::<CrashReport>(json).is_err());
    }

    #[test]
    fn a_pending_report_never_reads_as_a_crash_report() {
        let p = panic_at("crates/ironteams/src/main.rs");
        let json: Value = serde_json::to_value(&p).unwrap();
        assert!(json.get("install").is_none());
        assert!(serde_json::from_value::<CrashReport>(json.clone()).is_err());
        assert_eq!(serde_json::from_value::<PendingReport>(json).unwrap(), p);
    }

    #[test]
    fn a_line_is_kept_within_the_contract() {
        let p = PendingReport::panic("1-2", AccountKind::Work, "crates/a/src/b.rs", 0);
        assert_eq!(p.line, Some(1));
        let p = PendingReport::panic("1-2", AccountKind::Work, "crates/a/src/b.rs", 5_000_000);
        assert_eq!(p.line, Some(999_999));
    }
}
