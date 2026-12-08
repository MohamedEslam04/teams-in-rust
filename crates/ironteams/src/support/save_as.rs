//! Where "Save as" starts: the folder the user saved to last, else the Downloads folder.
//!
//! The folder is kept in a one-line file next to the preferences (`last_save_folder`), so every
//! save dialog of the app (a file card, a picture, a OneDrive file, a calendar file) opens in the
//! place the user chose the time before. [`ask_format`] also lets the user save an audio file or a
//! picture in another format (the `convert` crate), and [`write_as`] writes the result.

use std::path::{Path, PathBuf};

/// The file in the config folder that holds the last folder saved to.
const FILE: &str = "last_save_folder";

/// The folder a save dialog opens in.
pub(crate) fn start_dir() -> PathBuf {
    let config = session::Paths::new().ok().map(|p| p.config_dir);
    start_dir_in(config.as_deref())
}

/// A save dialog for `name`, opened in [`start_dir`], for callers that go on themselves (the
/// calendar save). The caller says what it saved with [`remember`] once the user has picked a place.
pub(crate) fn dialog(name: &str) -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new()
        .set_directory(start_dir())
        .set_file_name(name)
}

/// Where a file is saved and in which format.
pub(crate) struct Pick {
    pub(crate) path: PathBuf,
    pub(crate) format: convert::Format,
}

/// The notice for a conversion that failed (translated by `NoticeBanner`); the file is not written.
pub(crate) const CONVERT_FAILED: &str = "Couldn't convert this file. Save the original instead.";

/// Asks where to save `name`: the native Save dialog, opened in [`start_dir`], with the name
/// filled in; an audio file or a picture gets the formats of `convert::offered` as the dialog's
/// file types, `Original` first, anything else the plain dialog. `None` when the user cancels
/// (and in demo mode and tests, which have no dialog). The folder chosen is kept for the next
/// dialog. The format is decided by the extension of the path chosen
/// (`convert::format_for`), because not every platform says which file type was picked: typing
/// `.mp3`, or picking MP3 where the platform changes the extension, saves an MP3; an extension that
/// is none of the offered ones saves the original bytes.
pub(crate) async fn ask_format(name: &str) -> Option<Pick> {
    if crate::external::suppressed() {
        return None;
    }
    let formats = convert::offered(name);
    let mut picker = dialog(name);
    if formats.len() > 1 {
        let own = convert::extension(name);
        for format in &formats {
            let extensions = match format {
                convert::Format::Original => vec![own.as_str()],
                other => other.extensions().to_vec(),
            };
            picker = picker.add_filter(format.label(), extensions.as_slice());
        }
    }
    let path = picker.save_file().await?.path().to_path_buf();
    remember(&path);
    let format = convert::format_for(name, &path);
    Some(Pick { path, format })
}

/// Writes `bytes` to `path` in `format`: converted first (slow for audio: call it from a blocking
/// task), then written to a temporary file beside `path` and renamed into place, so a failure
/// leaves no half-written file.
pub(crate) fn write_as(path: &Path, bytes: Vec<u8>, format: convert::Format) -> anyhow::Result<()> {
    let bytes = convert::convert(bytes, format).map_err(|err| {
        tracing::warn!(%err, ?format, "save: conversion failed");
        anyhow::anyhow!(CONVERT_FAILED)
    })?;
    write_atomic(path, &bytes)?;
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let result = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Keeps the folder of `saved` (a file the user chose) for the next dialog. A failure only means
/// the next dialog opens in Downloads again.
pub(crate) fn remember(saved: &Path) {
    if let Some(folder) = saved.parent() {
        remember_folder(folder);
    }
}

/// Keeps `folder` (one the user picked to save several files into) for the next dialog.
pub(crate) fn remember_folder(folder: &Path) {
    if let Ok(paths) = session::Paths::new() {
        remember_in(&paths.config_dir, folder);
    }
}

/// The remembered folder if it still exists, else the Downloads folder.
fn start_dir_in(config: Option<&Path>) -> PathBuf {
    config
        .and_then(|c| std::fs::read_to_string(c.join(FILE)).ok())
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .unwrap_or_else(diag::default_output_dir)
}

fn remember_in(config: &Path, folder: &Path) {
    if folder.as_os_str().is_empty() {
        return;
    }
    let result = std::fs::create_dir_all(config)
        .and_then(|()| std::fs::write(config.join(FILE), folder.to_string_lossy().as_bytes()));
    if let Err(err) = result {
        tracing::debug!(%err, "could not remember the save folder");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ironteams-save-as-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_save_writes_the_file_and_leaves_no_part_file() {
        let dir = temp("write");
        let target = dir.join("a.bin");
        write_as(&target, b"bytes".to_vec(), convert::Format::Original).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"bytes");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.bin"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_conversion_writes_nothing_and_says_so_plainly() {
        let dir = temp("convert-fails");
        let target = dir.join("a.mp3");
        let err = write_as(&target, b"not audio".to_vec(), convert::Format::Mp3).unwrap_err();
        assert_eq!(err.to_string(), CONVERT_FAILED);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_leaves_no_part_file_and_keeps_the_old_file() {
        let dir = temp("write-fails");
        // A directory where the file should go: the rename fails after the part file is written.
        let target = dir.join("taken");
        std::fs::create_dir(&target).unwrap();
        assert!(write_as(&target, b"x".to_vec(), convert::Format::Original).is_err());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["taken"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_is_converted_when_saved_under_another_extension() {
        let dir = temp("png-to-jpg");
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb([10, 200, 30]),
        ));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let name = "a.png";
        let chosen = dir.join("a.jpg");
        let format = convert::format_for(name, &chosen);
        write_as(&chosen, png.into_inner(), format).unwrap();
        let written = std::fs::read(&chosen).unwrap();
        assert_eq!(
            image::guess_format(&written).unwrap(),
            image::ImageFormat::Jpeg
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_remembered_starts_in_downloads() {
        let config = temp("none");
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        assert_eq!(start_dir_in(None), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn the_folder_saved_to_last_is_where_the_next_dialog_starts() {
        let config = temp("kept-config");
        let chosen = temp("kept-folder");
        remember_in(&config, &chosen);
        assert_eq!(start_dir_in(Some(&config)), chosen);
        let other = temp("kept-other");
        remember_in(&config, &other);
        assert_eq!(start_dir_in(Some(&config)), other);
        for d in [config, chosen, other] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_folder_that_is_gone_falls_back_to_downloads() {
        let config = temp("gone-config");
        let chosen = temp("gone-folder");
        remember_in(&config, &chosen);
        std::fs::remove_dir_all(&chosen).unwrap();
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn a_damaged_file_falls_back_to_downloads() {
        let config = temp("bad");
        std::fs::write(config.join(FILE), "\n").unwrap();
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }
}
