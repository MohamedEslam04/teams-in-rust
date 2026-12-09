//! Files from this computer that a drafted message carries (`draft_message`'s `attachments`).
//!
//! A draft names each file by its path, its size and a SHA-256 of its bytes, all taken when the
//! draft is made, and the preview lists them so the user approves exactly those files. Sending
//! reads each file again and refuses one whose bytes changed. Hidden files and folders, app
//! settings folders, system folders and key files are never taken, whatever the AI asks: a
//! message must not carry a secret because a model named its path.

use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

/// The most files one message carries.
pub const MAX_FILES: usize = 10;
/// The largest file a message carries: the whole file is read into memory to upload it.
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// The largest picture shown inside the message; a larger one goes as a file.
pub const MAX_INLINE_PICTURE_BYTES: u64 = 10 * 1024 * 1024;
/// The width Teams draws an inline picture at, at most (the desktop app's composer's).
pub const INLINE_WIDTH: u32 = 400;

/// Picture types Teams shows inside a message and the server can measure.
const INLINE_PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
/// Key, certificate and password-store files: never sent.
const SECRET_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "kdbx", "keychain", "keystore", "jks", "ppk", "gpg", "asc", "ovpn",
];
/// SSH private keys by their usual names.
const SECRET_NAMES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
/// Folders of a system's own files (first part of the path, lowercase).
const SYSTEM_ROOTS: &[&str] = &[
    "etc",
    "proc",
    "sys",
    "dev",
    "boot",
    "root",
    "var",
    "usr",
    "bin",
    "sbin",
    "lib",
    "lib64",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "system",
    "library",
];

/// One file a draft carries, as it was when the draft was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    /// The file, with links resolved.
    pub path: PathBuf,
    /// The name it is sent under (its file name).
    pub name: String,
    pub size: u64,
    /// SHA-256 of its bytes, lowercase hex.
    pub sha256: String,
    /// `Some((width, height))` as drawn in the message (at most [`INLINE_WIDTH`] wide) when it
    /// is shown inside the message; `None` for a file card.
    pub inline: Option<(u32, u32)>,
}

/// Checks the files a draft names and freezes them. Every refusal names the file and why.
pub fn prepare(paths: &[String], home: Option<&Path>) -> Result<Vec<Upload>, String> {
    if paths.len() > MAX_FILES {
        return Err(format!("a message carries at most {MAX_FILES} files"));
    }
    let mut out: Vec<Upload> = Vec::with_capacity(paths.len());
    for raw in paths {
        let u = prepare_one(raw.trim(), home)?;
        if out.iter().any(|o| o.path == u.path) {
            return Err(format!("{} is named twice", u.name));
        }
        out.push(u);
    }
    Ok(out)
}

fn prepare_one(raw: &str, home: Option<&Path>) -> Result<Upload, String> {
    if raw.is_empty() {
        return Err("an attachment path is empty".into());
    }
    let given = Path::new(raw);
    if !given.is_absolute() {
        return Err(format!(
            "{raw}: give the full path of the file (for example /home/you/report.pdf or C:\\Users\\you\\report.pdf)"
        ));
    }
    // Refused by what was asked for, before following links, and again by where it leads.
    refused(given, home).map_or(Ok(()), |why| Err(format!("{raw}: {why}")))?;
    let path = std::fs::canonicalize(given).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{raw}: no such file"),
        std::io::ErrorKind::PermissionDenied => format!("{raw}: IronTeams may not read it"),
        _ => format!("{raw}: cannot be read ({e})"),
    })?;
    refused(&path, home).map_or(Ok(()), |why| Err(format!("{raw}: {why}")))?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("{raw}: cannot be read ({e})"))?;
    if !meta.is_file() {
        return Err(format!("{raw}: not a file (a folder cannot be sent)"));
    }
    let size = meta.len();
    if size == 0 {
        return Err(format!("{raw}: the file is empty"));
    }
    if size > MAX_FILE_BYTES {
        return Err(format!(
            "{raw}: {} is larger than the {} a message can carry",
            human_size(size),
            human_size(MAX_FILE_BYTES)
        ));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| format!("{raw}: the file has no name"))?;
    let sha256 = hash_file(&path).map_err(|e| format!("{raw}: cannot be read ({e})"))?;
    let inline = inline_size(&path, &name, size);
    Ok(Upload {
        path,
        name,
        size,
        sha256,
        inline,
    })
}

/// Why `path` is never sent, if it is not.
fn refused(path: &Path, home: Option<&Path>) -> Option<&'static str> {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts
        .iter()
        .any(|p| p.starts_with('.') && p != "." && p != "..")
    {
        return Some("IronTeams does not send hidden files or files in hidden folders");
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case("AppData")) {
        return Some("IronTeams does not send files from app settings folders");
    }
    let in_home = home.is_some_and(|h| path.starts_with(h));
    if let Some(h) = home
        && path.starts_with(h.join("Library"))
    {
        return Some("IronTeams does not send files from app settings folders");
    }
    if !in_home
        && let Some(first) = parts.first()
        && SYSTEM_ROOTS.contains(&first.to_ascii_lowercase().as_str())
    {
        return Some("IronTeams does not send system files");
    }
    let name = parts
        .last()
        .map(|n| n.to_ascii_lowercase())
        .unwrap_or_default();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if SECRET_EXTENSIONS.contains(&ext)
        || SECRET_NAMES
            .iter()
            .any(|s| name == *s || name.starts_with(&format!("{s}.")))
    {
        return Some("IronTeams does not send key, certificate or password files");
    }
    None
}

fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The size a picture is drawn at inside the message, when it is one Teams shows inline.
fn inline_size(path: &Path, name: &str, size: u64) -> Option<(u32, u32)> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if !INLINE_PICTURES.contains(&ext.as_str()) || size > MAX_INLINE_PICTURE_BYTES {
        return None;
    }
    let (w, h) = image::image_dimensions(path).ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some(if w > INLINE_WIDTH {
        (INLINE_WIDTH, (h * INLINE_WIDTH / w).max(1))
    } else {
        (w, h)
    })
}

/// Checks, without keeping its bytes, that `u` is still as it was when the draft was made.
pub fn verify(u: &Upload) -> Result<(), String> {
    let same = std::fs::metadata(&u.path)
        .ok()
        .filter(|m| m.len() == u.size)
        .and_then(|_| hash_file(&u.path).ok())
        .is_some_and(|h| h == u.sha256);
    if same { Ok(()) } else { Err(changed(u)) }
}

fn changed(u: &Upload) -> String {
    format!(
        "{} changed or was moved after the draft was made, so nothing was sent. Draft it again and show the user the new draft.",
        u.name
    )
}

/// The bytes of `u` at send time, refused when the file changed since the draft was made.
pub fn read_checked(u: &Upload) -> Result<Vec<u8>, String> {
    let data = std::fs::read(&u.path).map_err(|e| {
        format!(
            "{} could not be read ({e}); nothing more was sent. Draft it again.",
            u.name
        )
    })?;
    if data.len() as u64 != u.size || hex(&Sha256::digest(&data)) != u.sha256 {
        return Err(changed(u));
    }
    Ok(data)
}

/// `1.2 MB`, `340 KB`, `12 bytes`.
pub fn human_size(n: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    if n >= MB {
        format!("{:.1} MB", n as f64 / MB as f64)
    } else if n >= KB {
        format!("{} KB", n.div_ceil(KB))
    } else {
        format!("{n} bytes")
    }
}

/// The preview lines of the files: the user approves these exact files.
pub fn preview(files: &[Upload]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "\nFiles from this computer ({}), sent as they are now:",
        files.len()
    );
    for f in files {
        let how = if f.inline.is_some() {
            "picture, shown in the message"
        } else {
            "file"
        };
        s.push_str(&format!(
            "\n- {} ({}, {how}) from {}",
            f.name,
            human_size(f.size),
            f.path.display()
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, data: &[u8]) -> String {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// A test folder with no hidden part: the system's temporary folder on Linux and macOS
    /// (`/tmp/.tmpXXXX` would be refused as hidden), the working folder on Windows (its
    /// temporary folder is inside `AppData`).
    fn base() -> (tempfile::TempDir, PathBuf) {
        let mut b = tempfile::Builder::new();
        b.prefix("ironteams-upload-test");
        #[cfg(windows)]
        let d = b.tempdir_in(std::env::current_dir().unwrap()).unwrap();
        #[cfg(not(windows))]
        let d = b.tempdir().unwrap();
        let home = std::fs::canonicalize(d.path()).unwrap();
        (d, home)
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::new(w, h);
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_file_and_a_picture_are_frozen_with_size_hash_and_inline_size() {
        let (_d, home) = base();
        let doc = write(&home, "plan.pdf", b"%PDF-1.4 hello");
        let pic = write(&home, "shot.png", &png(800, 600));
        let small = write(&home, "icon.png", &png(40, 20));
        let got = prepare(&[doc, pic, small], Some(&home)).unwrap();
        assert_eq!(got[0].name, "plan.pdf");
        assert_eq!(got[0].size, 14);
        assert_eq!(got[0].sha256.len(), 64);
        assert_eq!(got[0].inline, None);
        assert_eq!(got[1].inline, Some((400, 300)));
        assert_eq!(got[2].inline, Some((40, 20)));
        let p = preview(&got);
        assert!(p.contains("Files from this computer (3)"), "{p}");
        assert!(p.contains("- plan.pdf (14 bytes, file) from "), "{p}");
        assert!(p.contains("- shot.png ("), "{p}");
        assert!(p.contains("picture, shown in the message"), "{p}");
    }

    #[test]
    fn a_file_that_is_not_a_picture_inside_is_sent_as_a_file() {
        let (_d, home) = base();
        let fake = write(&home, "fake.png", b"not a picture");
        assert_eq!(prepare(&[fake], Some(&home)).unwrap()[0].inline, None);
    }

    #[test]
    fn hidden_settings_key_and_system_files_are_refused() {
        let (_d, home) = base();
        let cases = [
            (write(&home, ".ssh/config", b"x"), "hidden"),
            (write(&home, ".env", b"x"), "hidden"),
            (write(&home, "AppData/Roaming/x.txt", b"x"), "app settings"),
            (write(&home, "Library/Prefs/x.txt", b"x"), "app settings"),
            (write(&home, "keys/server.pem", b"x"), "key, certificate"),
            (write(&home, "keys/id_ed25519", b"x"), "key, certificate"),
            (write(&home, "keys/id_rsa.pub", b"x"), "key, certificate"),
            (write(&home, "vault.KDBX", b"x"), "key, certificate"),
        ];
        for (path, why) in cases {
            let e = prepare(std::slice::from_ref(&path), Some(&home)).unwrap_err();
            assert!(e.contains(why), "{path}: {e}");
        }
        #[cfg(unix)]
        {
            let e = prepare(&["/etc/hostname".into()], Some(&home)).unwrap_err();
            assert!(e.contains("system files"), "{e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_hidden_file_is_refused_by_where_it_leads() {
        let (_d, home) = base();
        let secret = write(&home, ".secrets/token.txt", b"x");
        let link = home.join("notes.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let e = prepare(&[link.to_string_lossy().into_owned()], Some(&home)).unwrap_err();
        assert!(e.contains("hidden"), "{e}");
    }

    #[test]
    fn bad_paths_and_lists_say_what_is_wrong() {
        let (_d, home) = base();
        let ok = write(&home, "a.txt", b"a");
        let empty = write(&home, "e.txt", b"");
        let missing = home.join("gone.txt").to_string_lossy().into_owned();
        let folder = home.join("dir");
        std::fs::create_dir_all(&folder).unwrap();
        let check = |paths: Vec<String>, want: &str| {
            let e = prepare(&paths, Some(&home)).unwrap_err();
            assert!(e.contains(want), "{paths:?}: {e}");
        };
        check(vec!["a.txt".into()], "full path");
        check(vec![" ".into()], "empty");
        check(vec![missing], "no such file");
        check(vec![empty], "the file is empty");
        check(vec![folder.to_string_lossy().into_owned()], "not a file");
        check(vec![ok.clone(), ok.clone()], "named twice");
        check(vec![ok; MAX_FILES + 1], "at most 10 files");
    }

    #[test]
    fn sending_refuses_a_file_that_changed_after_the_draft() {
        let (_d, home) = base();
        let p = write(&home, "notes.txt", b"first");
        let u = prepare(std::slice::from_ref(&p), Some(&home))
            .unwrap()
            .remove(0);
        assert_eq!(read_checked(&u).unwrap(), b"first");
        std::fs::write(&p, b"other").unwrap();
        let e = read_checked(&u).unwrap_err();
        assert!(
            e.contains("notes.txt changed or was moved after the draft"),
            "{e}"
        );
        assert_eq!(verify(&u), Err(e));
        std::fs::write(&p, b"first").unwrap();
        assert_eq!(verify(&u), Ok(()));
        std::fs::remove_file(&p).unwrap();
        assert!(read_checked(&u).unwrap_err().contains("could not be read"));
        assert!(verify(&u).unwrap_err().contains("changed or was moved"));
    }

    #[test]
    fn sizes_read_like_people_say_them() {
        assert_eq!(human_size(12), "12 bytes");
        assert_eq!(human_size(1500), "2 KB");
        assert_eq!(human_size(3 * 1024 * 1024 + 200_000), "3.2 MB");
    }
}
