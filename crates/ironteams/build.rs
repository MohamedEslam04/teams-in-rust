fn main() {
    // The commit this binary is built from, for the first line of the log. A build without git
    // (a source tarball) can set IRONTEAMS_GIT_SHA itself.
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
    // Debug info lets the UI tests (src/ui_tests.rs) find elements by id. Release builds skip it.
    let debug = std::env::var("PROFILE").as_deref() != Ok("release");
    // The `.po` catalogues under translations/<lang>/LC_MESSAGES/ironteams.po are compiled in, so the
    // app needs no gettext at run time (plan X1.2). `@tr("...")` strings keep their English
    // source text until a language is selected (src/language.rs). The messages have no
    // per-component context, so a string used on several screens is translated once.
    let config = slint_build::CompilerConfiguration::new()
        .with_debug_info(debug)
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("compile ui/app.slint");
    windows_resources();
}

/// Puts the app icon and name inside IronTeams.exe. Without them Windows shows a blank icon
/// for the file, the Start menu and desktop shortcuts and a pinned taskbar button, which all
/// take the icon from the .exe, and Task Manager names the process by the crate description.
/// `app.ico` is the 16-256 px render of the app SVG (packaging/release/icons.sh makes the same
/// for the installers). The target, not the host, decides: build.rs runs on the host.
fn windows_resources() {
    println!("cargo:rerun-if-changed=app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("app.ico")
        .set("FileDescription", "IronTeams")
        .set("ProductName", "IronTeams");
    res.compile()
        .expect("embed the Windows icon and version information");
}
