//! The generic pinned downloader: one file from an HTTPS URL, checked against a compiled-in
//! SHA-256 and size.
//!
//! The ffmpeg download (`ffmpeg_tool.rs`) and the speech-to-text downloads (helper builds and
//! models, docs/designs/speech-to-text.md, Technical Plan section 2) use it. The caller owns the
//! pin and every user-facing sentence: [`DownloadError`] carries no text.
//!
//! - HTTPS only. Up to [`MAX_REDIRECTS`] redirects are followed, to any HTTPS host: the SHA-256
//!   pin gives the integrity, so a CDN move does not break a download.
//! - The partial file is `<dest>.part`. A run that finds one hashes it first, then asks for the
//!   rest with `Range` from the pinned URL (never from an earlier redirect target: signed CDN URLs
//!   expire). A `206` reply continues; a `200` reply starts over.
//! - The SHA-256 is computed while writing and the size must be exact. Free disk space must cover
//!   the missing bytes plus 10% before anything is requested.
//! - Cancel and network errors keep `.part`; a wrong hash or a too-long body deletes it; success
//!   renames it to `<dest>`.
//! - Nothing is downloaded when `crate::external::suppressed()` (tests and demo mode), unless the
//!   caller hands in its own client through [`DownloadEnv`] (the tests' loopback server).

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Redirects followed before a download gives up.
const MAX_REDIRECTS: usize = 5;
/// Extra free space asked for on top of the bytes still to come, in percent.
const SPACE_MARGIN_PERCENT: u64 = 10;

/// One pinned file.
pub(crate) struct PinnedFile<'a> {
    pub url: &'a str,
    /// SHA-256 of the whole file, lower-case hex.
    pub sha256: &'a str,
    /// Exact size in bytes.
    pub bytes: u64,
}

/// Why a download did not end with the pinned file. The log has the details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadError {
    /// No answer, a refused, redirected-too-often or cut-short download; `.part` is kept.
    Network,
    /// The bytes are not the pinned file (wrong hash or too long); `.part` is deleted.
    Damaged,
    /// A file or folder could not be read or written.
    Disk,
    /// Less free space than the rest of the file needs (plus 10%).
    NoSpace { free: u64, needed: u64 },
    /// `cancel` was set; `.part` is kept.
    Cancelled,
}

/// What a download talks to: real in the app, replaced in tests.
pub(crate) struct DownloadEnv {
    /// Refuse a plain-http URL, first or after a redirect.
    pub https_only: bool,
    /// Free bytes for a new file in a directory.
    pub free_space: fn(&Path) -> std::io::Result<u64>,
    /// A ready client (tests); `None` builds the real one.
    pub client: Option<reqwest::Client>,
}

impl DownloadEnv {
    pub(crate) fn real() -> Self {
        DownloadEnv {
            https_only: true,
            free_space,
            client: None,
        }
    }
}

/// The client builder the real downloads use (`https_only` as given). Tests add `.resolve(..)` to
/// it and pass the built client in [`DownloadEnv::client`].
pub(crate) fn client_builder(https_only: bool) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent("IronTeams")
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if https_only && attempt.url().scheme() != "https" {
                attempt.error("redirect to an address that is not https")
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
}

/// The partial file of `dest`.
fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

fn network(err: reqwest::Error) -> DownloadError {
    tracing::warn!(%err, "download failed");
    DownloadError::Network
}

fn disk(err: std::io::Error) -> DownloadError {
    tracing::warn!(%err, "download: could not read or write");
    DownloadError::Disk
}

/// Returns when `cancel` is set.
async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The hash state and length of what `part` holds already, ready to continue; a missing file is
/// an empty start, and one longer than the pin is deleted.
fn hash_part(part: &Path, pinned_bytes: u64) -> Result<(Sha256, u64), DownloadError> {
    let mut hasher = Sha256::new();
    let mut file = match std::fs::File::open(part) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((hasher, 0)),
        Err(e) => return Err(disk(e)),
    };
    let len = file.metadata().map_err(disk)?.len();
    if len > pinned_bytes {
        tracing::warn!(
            len,
            "download: the partial file is longer than the pin; starting over"
        );
        drop(file);
        std::fs::remove_file(part).map_err(disk)?;
        return Ok((Sha256::new(), 0));
    }
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(disk(e)),
        }
    }
    Ok((hasher, len))
}

/// Checks the finished `part` against the pin and renames it to `dest`.
fn finish(
    pin: &PinnedFile<'_>,
    hasher: Sha256,
    part: &Path,
    dest: &Path,
) -> Result<PathBuf, DownloadError> {
    if format!("{:x}", hasher.finalize()) != pin.sha256 {
        tracing::warn!(url = pin.url, "download: SHA-256 does not match the pin");
        let _ = std::fs::remove_file(part);
        return Err(DownloadError::Damaged);
    }
    std::fs::rename(part, dest).map_err(disk)?;
    Ok(dest.to_owned())
}

/// Downloads `pin` to `dest` (through `<dest>.part`), calling `progress(bytes so far, total)` as
/// bytes arrive. Returns `dest`. Setting `cancel` stops it with [`DownloadError::Cancelled`].
pub(crate) async fn download(
    pin: &PinnedFile<'_>,
    dest: &Path,
    progress: impl Fn(u64, u64) + Sync,
    cancel: &AtomicBool,
    env: &DownloadEnv,
) -> Result<PathBuf, DownloadError> {
    teams_proto::client::install_crypto_provider();
    if env.client.is_none() && crate::external::suppressed() {
        tracing::info!("not downloaded (demo mode or test)");
        return Err(DownloadError::Network);
    }
    let dir = dest.parent().ok_or(DownloadError::Disk)?;
    if !dir.as_os_str().is_empty() {
        std::fs::create_dir_all(dir).map_err(disk)?;
    }
    let part = part_path(dest);
    let (mut hasher, mut have) = {
        let (part, bytes) = (part.clone(), pin.bytes);
        tokio::task::spawn_blocking(move || hash_part(&part, bytes))
            .await
            .unwrap_or(Err(DownloadError::Disk))?
    };
    if have == pin.bytes {
        return finish(pin, hasher, &part, dest);
    }
    let remaining = pin.bytes - have;
    let needed = remaining + remaining * SPACE_MARGIN_PERCENT / 100;
    let probe = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    match (env.free_space)(probe) {
        Ok(free) if free < needed => {
            tracing::warn!(free, needed, "download: not enough free disk space");
            return Err(DownloadError::NoSpace { free, needed });
        }
        Ok(_) => {}
        Err(err) => tracing::warn!(%err, "download: free disk space unknown; going on"),
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    let client = match &env.client {
        Some(client) => client.clone(),
        None => client_builder(env.https_only).build().map_err(network)?,
    };
    // Compressed bodies would not line up with the byte offsets of a resume.
    let mut request = client
        .get(pin.url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if have > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut rq = teams_proto::reqlog::Req::begin_str(&reqwest::Method::GET, pin.url, 1);
    let mut reply = tokio::select! {
        sent = rq.send(request) => sent.map_err(network)?,
        () = cancelled(cancel) => return Err(DownloadError::Cancelled),
    };
    let status = reply.status().as_u16();
    let mut file = if status == 206 && have > 0 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&part)
            .map_err(disk)?
    } else if status == 200 {
        if have > 0 {
            tracing::info!("download: the server sent the whole file; starting over");
            hasher = Sha256::new();
            have = 0;
        }
        std::fs::File::create(&part).map_err(disk)?
    } else {
        tracing::warn!(status, "download refused");
        if status == 416 {
            // The server's file is not the one the partial file was cut from.
            let _ = std::fs::remove_file(&part);
        }
        return Err(DownloadError::Network);
    };
    let mut got = have;
    progress(got, pin.bytes);
    loop {
        let chunk = tokio::select! {
            chunk = reply.chunk() => chunk.map_err(network)?,
            () = cancelled(cancel) => return Err(DownloadError::Cancelled),
        };
        let Some(chunk) = chunk else { break };
        got += chunk.len() as u64;
        if got > pin.bytes {
            tracing::warn!(got, "download: longer than the pinned file");
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(DownloadError::Damaged);
        }
        file.write_all(&chunk).map_err(disk)?;
        hasher.update(&chunk);
        progress(got, pin.bytes);
    }
    if got != pin.bytes {
        tracing::warn!(got, "download cut short");
        return Err(DownloadError::Network);
    }
    rq.done(Some(got as usize));
    file.sync_all().map_err(disk)?;
    drop(file);
    finish(pin, hasher, &part, dest)
}

/// Free bytes for a new file in `dir` (what an unprivileged user can still write).
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // the statvfs field widths differ by platform
pub(crate) fn free_space(dir: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid NUL-terminated string and `stat` is a valid out-pointer; `stat`
    // is read only when statvfs returned 0, which means it filled it in.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        stat.assume_init()
    };
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// Free bytes for a new file in `dir` (what the user's quota still allows).
#[cfg(windows)]
pub(crate) fn free_space(dir: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and `free` is a valid out-pointer; the two other
    // out-pointers are optional and null.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(free)
}

#[cfg(test)]
mod tests;
