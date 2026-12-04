fn main() {
    // The commit this binary is built from, for `--version` (scripts/drift-pr.sh compares it with
    // origin/dev). A build without git (a source tarball) can set IRONTEAMS_GIT_SHA itself.
    let sha = std::env::var("IRONTEAMS_GIT_SHA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::process::Command::new("git")
                .args(["rev-parse", "--short=8", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
        })
        .map_or_else(|| "unknown".to_owned(), |s| s.trim().to_owned());
    println!("cargo:rustc-env=IRONTEAMS_GIT_SHA={sha}");
    println!("cargo:rerun-if-env-changed=IRONTEAMS_GIT_SHA");
}
