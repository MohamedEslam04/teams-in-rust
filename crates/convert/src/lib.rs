//! The format a saved file is written in. Saving an audio file or a picture offers a choice
//! (audio: Original, MP3, WAV; pictures: Original, PNG, JPG, WebP); everything else is saved as it
//! is. Pure functions over bytes: no UI, no network, no files.
//!
//! - [`offered`]: the formats the Save dialog lists for a file name, `Original` first.
//! - [`format_for`]: the format a chosen path means, by its extension (`Original` for an
//!   extension that is not one of the offered formats).
//! - [`convert`]: the bytes in that format; `Original`, or a file already in the format, comes
//!   back unchanged.

mod audio;
mod picture;

/// What went wrong turning a file into another format.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The file could not be read as audio or as a picture.
    #[error("cannot read the file: {0}")]
    Decode(String),
    /// The target format could not be written.
    #[error("cannot write the format: {0}")]
    Encode(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// What a file name says the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Picture,
    Other,
}

/// A format a file can be saved in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// The bytes as they came.
    Original,
    Mp3,
    Wav,
    Png,
    Jpg,
    WebP,
}

const AUDIO: &[&str] = &["opus", "ogg", "oga", "m4a", "mp3", "wav"];
const PICTURES: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

impl Format {
    /// The word the Save dialog shows for it.
    pub fn label(self) -> &'static str {
        match self {
            Format::Original => "Original",
            Format::Mp3 => "MP3",
            Format::Wav => "WAV",
            Format::Png => "PNG",
            Format::Jpg => "JPG",
            Format::WebP => "WebP",
        }
    }

    /// The file extensions that mean this format (none for `Original`).
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Original => &[],
            Format::Mp3 => &["mp3"],
            Format::Wav => &["wav"],
            Format::Png => &["png"],
            Format::Jpg => &["jpg", "jpeg"],
            Format::WebP => &["webp"],
        }
    }
}

/// The lowercase extension of a file name or path, `""` when it has none.
pub fn extension(file_name: &str) -> String {
    std::path::Path::new(file_name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Audio, a picture, or anything else, by the extension of `file_name`.
pub fn kind_of(file_name: &str) -> Kind {
    let ext = extension(file_name);
    if AUDIO.contains(&ext.as_str()) {
        Kind::Audio
    } else if PICTURES.contains(&ext.as_str()) {
        Kind::Picture
    } else {
        Kind::Other
    }
}

/// The formats to offer for saving `file_name`: `Original` first, then the formats of its kind
/// other than the one it already is. Only `Original` for everything that is not audio or a
/// picture (the dialog then shows no format choice).
pub fn offered(file_name: &str) -> Vec<Format> {
    let targets: &[Format] = match kind_of(file_name) {
        Kind::Audio => &[Format::Mp3, Format::Wav],
        Kind::Picture => &[Format::Png, Format::Jpg, Format::WebP],
        Kind::Other => &[],
    };
    let own = extension(file_name);
    let mut out = vec![Format::Original];
    out.extend(
        targets
            .iter()
            .copied()
            .filter(|f| !f.extensions().contains(&own.as_str())),
    );
    out
}

/// The format `chosen` (the path picked in the Save dialog) asks for when saving a file that was
/// called `source_name`: the offered format whose extension `chosen` has, else `Original`, so an
/// unknown extension keeps the file's own bytes.
pub fn format_for(source_name: &str, chosen: &std::path::Path) -> Format {
    let ext = extension(&chosen.to_string_lossy());
    offered(source_name)
        .into_iter()
        .find(|f| f.extensions().contains(&ext.as_str()))
        .unwrap_or(Format::Original)
}

/// `bytes` in `format`. `Original`, and a file that already is in the format, are returned as
/// they are. Slow for audio: run it off the UI thread.
pub fn convert(bytes: Vec<u8>, format: Format) -> Result<Vec<u8>> {
    match format {
        Format::Original => Ok(bytes),
        Format::Mp3 | Format::Wav => audio::convert(bytes, format),
        Format::Png | Format::Jpg | Format::WebP => picture::convert(bytes, format),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn audio_offers_original_mp3_and_wav() {
        for name in ["voice.opus", "a.OGG", "clip.m4a"] {
            assert_eq!(
                offered(name),
                [Format::Original, Format::Mp3, Format::Wav],
                "{name}"
            );
        }
    }

    #[test]
    fn a_file_is_not_offered_the_format_it_already_is() {
        assert_eq!(offered("song.mp3"), [Format::Original, Format::Wav]);
        assert_eq!(offered("song.wav"), [Format::Original, Format::Mp3]);
        assert_eq!(
            offered("a.jpeg"),
            [Format::Original, Format::Png, Format::WebP]
        );
        assert_eq!(
            offered("a.JPG"),
            [Format::Original, Format::Png, Format::WebP]
        );
    }

    #[test]
    fn pictures_offer_original_png_jpg_and_webp() {
        for name in ["a.png", "a.webp", "a.gif", "a.bmp"] {
            let all = offered(name);
            assert_eq!(all[0], Format::Original, "{name}");
            assert!(all.len() >= 3, "{name}");
        }
        assert_eq!(
            offered("a.gif"),
            [Format::Original, Format::Png, Format::Jpg, Format::WebP]
        );
    }

    #[test]
    fn everything_else_offers_only_the_original() {
        for name in ["clip.mp4", "report.docx", "bundle.zip", "noextension", ""] {
            assert_eq!(offered(name), [Format::Original], "{name}");
            assert_eq!(kind_of(name), Kind::Other, "{name}");
        }
    }

    #[test]
    fn the_extension_of_the_chosen_path_picks_the_format() {
        let pick = |name: &str, chosen: &str| format_for(name, Path::new(chosen));
        assert_eq!(pick("v.opus", "/home/me/v.mp3"), Format::Mp3);
        assert_eq!(pick("v.opus", "/home/me/v.WAV"), Format::Wav);
        assert_eq!(pick("v.opus", "/home/me/v.opus"), Format::Original);
        assert_eq!(pick("a.png", "/x/a.jpg"), Format::Jpg);
        assert_eq!(pick("a.png", "/x/a.jpeg"), Format::Jpg);
        assert_eq!(pick("a.png", "/x/a.webp"), Format::WebP);
    }

    #[test]
    fn an_unknown_extension_keeps_the_original() {
        let pick = |name: &str, chosen: &str| format_for(name, Path::new(chosen));
        assert_eq!(pick("v.opus", "/x/v.xyz"), Format::Original);
        assert_eq!(pick("v.opus", "/x/v"), Format::Original);
        // A picture's target is not an audio file's.
        assert_eq!(pick("v.opus", "/x/v.png"), Format::Original);
        assert_eq!(pick("a.png", "/x/a.mp3"), Format::Original);
        // A file of another kind never converts, whatever the name chosen.
        assert_eq!(pick("report.docx", "/x/report.mp3"), Format::Original);
    }

    #[test]
    fn unknown_input_and_original_come_back_unchanged() {
        let bytes = b"not audio and not a picture".to_vec();
        assert_eq!(convert(bytes.clone(), Format::Original).unwrap(), bytes);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_not_a_bad_file() {
        let junk = b"definitely not a media file".to_vec();
        for f in [
            Format::Mp3,
            Format::Wav,
            Format::Png,
            Format::Jpg,
            Format::WebP,
        ] {
            assert!(convert(junk.clone(), f).is_err(), "{f:?}");
        }
    }
}
