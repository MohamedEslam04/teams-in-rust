//! "Open an issue on GitHub" after "Report a problem": the new-issue page of the bug form
//! (`.github/ISSUE_TEMPLATE/bug_report.yml`) with the version, the system and the report's file
//! name filled in. Nothing is uploaded: the user attaches the report on the page themselves.

use crate::updater::REPO_URL;

/// The new-issue page for a problem report saved at `report` (`""`: none was saved).
pub(super) fn issue_url(report: &str) -> String {
    issue_url_for(
        report,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn issue_url_for(report: &str, version: &str, os: &str, arch: &str) -> String {
    let os = match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        other => other,
    };
    let file = std::path::Path::new(report)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut url = format!(
        "{REPO_URL}/issues/new?template=bug_report.yml&version={}&os={}",
        encode(version),
        encode(&format!("{os} ({arch})"))
    );
    if !file.is_empty() {
        url.push_str("&report=");
        url.push_str(&encode(&file));
    }
    url
}

/// Percent-encodes everything but the unreserved characters of RFC 3986.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_fills_the_version_the_system_and_the_report_name() {
        let url = issue_url_for(
            "/home/me/Downloads/ironteams-report-2026-12-08.tar.gz",
            "0.2.16",
            "linux",
            "x86_64",
        );
        assert_eq!(
            url,
            "https://github.com/MohamedEslam04/teams-in-rust/issues/new?template=bug_report.yml\
             &version=0.2.16&os=Linux%20%28x86_64%29\
             &report=ironteams-report-2026-12-08.tar.gz"
        );
    }

    #[test]
    fn only_the_file_name_of_the_report_leaves_the_computer() {
        let url = issue_url_for(
            r"C:\Users\Dana Ali\Downloads\r.tar.gz",
            "1.0.0",
            "windows",
            "aarch64",
        );
        // On Linux a backslash is not a separator: the whole text is one name, still encoded.
        if cfg!(windows) {
            assert!(url.ends_with("&report=r.tar.gz"), "{url}");
        }
        assert!(url.contains("&os=Windows%20%28aarch64%29"), "{url}");
        let home = issue_url_for("/home/dana/Downloads/r.tar.gz", "1.0.0", "macos", "aarch64");
        assert!(!home.contains("dana"), "{home}");
        assert!(home.contains("&os=macOS%20%28aarch64%29"), "{home}");
    }

    #[test]
    fn without_a_report_the_link_has_no_report_field() {
        let url = issue_url_for("", "1.0.0", "linux", "x86_64");
        assert!(!url.contains("report="), "{url}");
    }

    #[test]
    fn reserved_characters_are_encoded() {
        assert_eq!(encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }
}
