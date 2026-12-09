# convert

## Overview
The format a saved audio file or picture is written in. Saving offers a choice for audio (Original, MP3, WAV) and pictures (Original, PNG, JPG, WebP); everything else (video, documents, archives) is Original only and is saved as it is. Pure functions over bytes: no UI, no files, no network. The app shows the formats of `offered` in a small menu before the Save dialog (`ironteams/src/backend/save_choice.rs`), opens the dialog with `with_extension`, settles the format with `format_after_dialog`, and writes the result of `convert` through a temporary file (`support/save_as.rs`).

Files:
- `lib.rs`: `Kind`, `Format`, `extension`, `kind_of`, `offered`, `format_for`, `convert`, `Error`.
- `audio.rs`: input to PCM (Ogg Opus, WAV, and AAC-in-MP4, MP3 or Ogg Vorbis through `voice::decode`), then WAV or MP3 out.
- `picture.rs`: pictures through `image` to PNG, JPG or WebP.

## Interface
- `Format {Original, Mp3, Wav, Png, Jpg, WebP}` with `label()` ("Original", "MP3", "WAV", "PNG", "JPG", "WebP") and `extensions()` (none for `Original`; JPG is `jpg` and `jpeg`) [lib.rs:Format].
- `Kind {Audio, Picture, Other}` and `kind_of(file_name) -> Kind` by extension: audio `opus ogg oga m4a mp3 wav`, pictures `png jpg jpeg webp gif bmp` (case ignored) [lib.rs:kind_of].
- `offered(file_name) -> Vec<Format>`: `Original` first, then the targets of the kind (audio: MP3, WAV; pictures: PNG, JPG, WebP) except the format the file already is; only `Original` for `Other` [lib.rs:offered].
- `format_for(source_name, chosen_path) -> Format`: the offered format whose extension the chosen path has, else `Original` [lib.rs:format_for].
- `Format::from_label(label)`: the format a menu label names [lib.rs:Format]. `with_extension(name, format)`: the name with the format's extension (`AUD-1.m4a` as MP3 is `AUD-1.mp3`; `Original` keeps the name) [lib.rs:with_extension].
- `format_after_dialog(source_name, chosen, path) -> Format`: the format picked in the app's menu stands, unless the name was edited inside the Save dialog to another extension that means a format of this file, or back to the file's own extension [lib.rs:format_after_dialog].
- `convert(bytes, format) -> Result<Vec<u8>>`: the bytes in `format`; `Original` and a file already in the format come back unchanged [lib.rs:convert].
- `Error {Decode(String), Encode(String)}`.

## Invariants
- An extension that is not an offered format (or a file of kind `Other`) means `Original`: the bytes are saved untouched [lib.rs:format_for].
- WAV output is 16-bit PCM with the sample rate and channel count of the input (Opus decodes at 48 kHz, an AAC or MP3 file is mixed to mono by `voice::decode`); MP3 output is 128 kbps LAME, joint stereo (mono stays mono), starting with an MP3 frame header [audio.rs:to_wav, to_mp3].
- Ogg Opus is detected by `OpusHead` in the first page and decoded with `opus`; the pre-skip is dropped, only mono and stereo (mapping family 0) are read; a truncated file keeps what was decoded [audio.rs:decode_opus].
- A raw ADTS `.aac` file is not read (symphonia's `adts` is not enabled), so `.aac` is not offered conversions.
- PNG and WebP output is lossless (`image` has no lossy WebP writer); JPG output is quality 92 and has no transparency, so transparent pixels are blended onto white; an animated GIF becomes its first frame [picture.rs].
- A conversion that fails returns `Err` and writes nothing: this crate never touches a file.

## Side Effects
- None. CPU only: audio conversion takes seconds for long files, so callers run it in a blocking task.

## Logging
- None here (`voice::decode` logs its own failures); the caller logs a failed conversion by error text only.

## Verification
- CI only: `cargo test -p convert` (formats offered per kind, target from the extension, WAV header and rate/channels from a generated Ogg Opus file, MP3 header, PNG/JPG/WebP decode back, unknown extension and junk input).

Parent crate contract: [crates](../EGM.md)
