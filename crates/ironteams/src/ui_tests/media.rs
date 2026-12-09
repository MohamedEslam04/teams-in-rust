//! Chat media (plan chat 9.5 to 9.7) driven through the real window: the image grid and viewer
//! navigation, Save, Translate with "See original", and link preview cards. The `MediaStore`
//! commands are wired to the engine the way `main.rs` wires them; there is no network, so
//! downloads are handed to the engine by hand.

use super::*;
use crate::backend::MediaCmd;
use crate::{ImageItem, MediaStore};
use serde_json::json;
use store::MessageRow;
use teams_proto::images::FetchedImage;

const CHAT: &str = "19:backend@thread.v2";
const OTHER: &str = "8:orgid:00000000-0000-0000-0000-000000000002";

fn wire(h: &Harness) {
    let run = h.runner();
    h.app.global::<MediaStore>().on_command(move |name, arg| {
        if let Some(c) = MediaCmd::parse(&name, &arg) {
            run(Cmd::Media(c));
        }
    });
}

fn ms(app: &AppWindow) -> MediaStore<'_> {
    app.global::<MediaStore>()
}

fn put(h: &Harness, id: &str, html: &str, props: serde_json::Value) {
    h.engine.test_store(|st| {
        st.upsert_message(&MessageRow {
            id: id.into(),
            conversation_id: CHAT.into(),
            parent_id: None,
            sender_mri: OTHER.into(),
            sender_name: "Ahmed Ali".into(),
            compose_ms: 1_795_000_000_000
                + id.len() as i64 * 1000
                + id.bytes().map(i64::from).sum::<i64>(),
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: html.into(),
            client_message_id: None,
            reactions_json: props.to_string(),
        })
        .unwrap();
    });
}

fn pics(n: usize) -> String {
    (1..=n)
        .map(|i| {
            format!(r#"<p><img src="https://pics.invalid/{i}.png" width="400" height="300"></p>"#)
        })
        .collect()
}

fn row(app: &AppWindow, id: &str) -> Msg {
    app.get_messages()
        .iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no row {id}"))
}

/// Presses the button with this label by its accessibility default action (what a screen reader
/// does); a mock click does not reach the rows of the message list in this harness.
fn click_label(app: &AppWindow, label: &str) {
    let el = find_label(app, label)
        .into_iter()
        .find(|e| e.accessible_role() == Some(testing::AccessibleRole::Button))
        .unwrap_or_else(|| panic!("no button labelled {label:?}"));
    el.invoke_accessible_default_action();
}

/// A mock click on a button outside the message list (the viewer's toolbar).
fn tap(app: &AppWindow, label: &str) {
    find_label(app, label)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .mock_single_click(PointerEventButton::Left);
}

fn cells(app: &AppWindow, id: &str) -> Vec<ImageItem> {
    row(app, id).images.iter().collect()
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

// ---- 9.5 grid and viewer -------------------------------------------------------------

#[test]
fn several_pictures_form_a_grid_with_a_more_badge() {
    let h = Harness::new();
    wire(&h);
    put(&h, "p2", &pics(2), json!({}));
    put(&h, "p6", &pics(6), json!({}));
    h.select(CHAT);

    let two = cells(&h.app, "p2");
    assert_eq!(two.len(), 2);
    assert_eq!(two[0].y, two[1].y, "two pictures sit side by side");
    assert_eq!(two[0].w, two[1].w);
    assert!(two[1].x > two[0].x);
    let m = row(&h.app, "p2");
    assert!(m.grid_w > 0.0 && m.grid_h > 0.0);

    let six = cells(&h.app, "p6");
    assert_eq!(six.len(), 4, "a grid shows four cells");
    assert_eq!(six[3].overflow, 2, "the last cell says +2");
    assert_eq!(six[0].overflow, 0);
}

/// A message with a picture between its lines (sent so by IronTeams' composer or by Teams) keeps
/// it there: the row's parts are the text before it, the picture's own grid and the text after
/// it, and nothing is left for the grid under the text. Pictures that only end the message stay
/// that grid.
#[test]
fn a_picture_between_lines_is_a_part_of_the_text_in_its_place() {
    let h = Harness::new();
    wire(&h);
    put(
        &h,
        "mid",
        &format!(
            "<p>https://a.example/x</p><p>one</p><p>two</p>{}<p>after</p>",
            pics(1)
        ),
        json!({}),
    );
    put(&h, "end", &format!("<p>text</p>{}", pics(2)), json!({}));
    h.select(CHAT);

    let m = row(&h.app, "mid");
    let parts: Vec<_> = m.parts.iter().collect();
    let kinds: Vec<&str> = parts
        .iter()
        .map(|p| match (p.is_code, p.is_images) {
            (true, _) => "code",
            (_, true) => "pictures",
            _ => "text",
        })
        .collect();
    assert_eq!(kinds, ["text", "pictures", "text"]);
    let placed: Vec<ImageItem> = parts[1].images.iter().collect();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].url, "https://pics.invalid/1.png");
    assert!(parts[1].grid_w > 0.0 && parts[1].grid_h > 0.0);
    assert!(m.images.iter().next().is_none(), "nothing under the text");

    let end = row(&h.app, "end");
    assert_eq!(end.parts.iter().count(), 0, "the text is one run");
    assert_eq!(cells(&h.app, "end").len(), 2, "the grid under the text");
}

/// The pictures on screen take more than the image cache's budget (a channel post with two
/// screenshots among other pictures): each picture is decoded once and stays, instead of every
/// decoded picture pushing out another one on screen, which a render then asks for again, which
/// pushes out the next one, forever (the pictures flickered between the picture and the grey
/// placeholder, and the decodes kept the CPU busy).
#[test]
fn pictures_on_screen_over_the_cache_budget_are_decoded_once_and_stay() {
    let h = Harness::new();
    let tmp = tempfile::tempdir().unwrap();
    h.engine.test_set_cache_paths(session::Paths {
        config_dir: tmp.path().join("config"),
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
    });
    // Room for three of the eight pictures: 100 x 100 pixels decode to 40 000 bytes each.
    h.engine.test_image_budget(3 * 40_100);
    let mut urls = Vec::new();
    for m in 1..=4 {
        let mut html = String::new();
        for i in 1..=2 {
            let url = format!("https://pics.invalid/m{m}-{i}.png");
            h.engine.test_keep_img(&url, &png(100, 100));
            html += &format!(r#"<p><img src="{url}" width="400" height="300"></p>"#);
            urls.push(url);
        }
        put(&h, &format!("g{m}"), &html, json!({}));
    }
    let pump = |h: &Harness| {
        h.rt.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            h.engine.render_dirty();
        });
    };
    let loaded = |h: &Harness| {
        (1..=4)
            .flat_map(|m| cells(&h.app, &format!("g{m}")))
            .filter(|c| c.loaded)
            .count()
    };
    h.select(CHAT);

    // The kept pictures are read and decoded in the background; each one marks the messages,
    // and the next render reads the cache again. Wait until nothing changes any more.
    let (mut rounds, mut stable, mut last) = (0, 0, u64::MAX);
    while rounds < 100 && stable < 5 {
        pump(&h);
        let decoded = h.engine.test_images_decoded();
        stable = if decoded == last { stable + 1 } else { 0 };
        last = decoded;
        rounds += 1;
    }
    assert_eq!(
        h.engine.test_images_decoded(),
        urls.len() as u64,
        "each picture is decoded once ({rounds} rounds)"
    );
    assert_eq!(loaded(&h), urls.len(), "every picture shows");
    // More renders (a reaction, a presence change) ask for nothing again.
    for _ in 0..5 {
        h.engine.test_mark_messages();
        pump(&h);
    }
    assert_eq!(h.engine.test_images_decoded(), urls.len() as u64);
    assert_eq!(loaded(&h), urls.len());
}

#[test]
fn the_viewer_opens_on_the_clicked_picture_and_steps_through_them() {
    let h = Harness::new();
    wire(&h);
    put(&h, "p3", &pics(3), json!({}));
    h.select(CHAT);

    click_label(&h.app, "Open image 2");
    assert!(ms(&h.app).get_viewer_open());
    assert_eq!(ms(&h.app).get_viewer_count(), 3);
    assert_eq!(ms(&h.app).get_viewer_index(), 1, "opens on the clicked one");
    assert_eq!(ms(&h.app).get_viewer_title(), "Image");

    click_label(&h.app, "Next image");
    assert_eq!(ms(&h.app).get_viewer_index(), 2);
    assert!(
        find_label(&h.app, "Next image").is_empty(),
        "no Next on the last picture"
    );
    click_label(&h.app, "Previous image");
    click_label(&h.app, "Previous image");
    assert_eq!(ms(&h.app).get_viewer_index(), 0);
    assert!(
        find_label(&h.app, "Previous image").is_empty(),
        "no Previous on the first picture"
    );

    // The arrow keys and Escape work too.
    key(&h.app, Key::RightArrow, true);
    key(&h.app, Key::RightArrow, false);
    assert_eq!(ms(&h.app).get_viewer_index(), 1);
    key(&h.app, Key::Escape, true);
    key(&h.app, Key::Escape, false);
    assert!(!ms(&h.app).get_viewer_open(), "Escape closes the viewer");
}

#[test]
fn a_downloaded_picture_shows_and_an_answer_for_a_left_picture_is_dropped() {
    let h = Harness::new();
    wire(&h);
    put(&h, "p2", &pics(2), json!({}));
    h.select(CHAT);
    click_label(&h.app, "Open image 1");
    assert!(
        !ms(&h.app).get_viewer_loaded(),
        "loading until the bytes arrive"
    );

    let first = h.engine.test_viewer_seq();
    click_label(&h.app, "Next image");
    let bytes = png(8, 6);
    // The answer for the first picture arrives late.
    h.engine.viewer_done(
        first,
        Some(FetchedImage {
            bytes: bytes.clone(),
            content_type: "image/png".into(),
            url: "https://pics.invalid/1.png".into(),
        }),
        crate::backend::decode_for_test(&bytes),
    );
    assert!(!ms(&h.app).get_viewer_loaded(), "a stale answer is ignored");

    let second = h.engine.test_viewer_seq();
    h.engine.viewer_done(
        second,
        Some(FetchedImage {
            bytes: bytes.clone(),
            content_type: "image/png".into(),
            url: "https://pics.invalid/2.png".into(),
        }),
        crate::backend::decode_for_test(&bytes),
    );
    assert!(ms(&h.app).get_viewer_loaded());
    let size = ms(&h.app).get_viewer_image().size();
    assert_eq!((size.width, size.height), (8, 6));
    assert!(find_label(&h.app, "Zoom in").len() == 1);
    tap(&h.app, "Zoom in");
    assert!(h.engine.test_viewer_holds_bytes());
    tap(&h.app, "Close viewer");
    assert!(!ms(&h.app).get_viewer_open());
    // The full-size picture is let go of with the viewer: the downloaded bytes in the engine
    // and the decoded pixels in the window.
    assert!(!h.engine.test_viewer_holds_bytes());
    let size = ms(&h.app).get_viewer_image().size();
    assert_eq!((size.width, size.height), (0, 0));
}

#[test]
fn save_writes_the_picture_where_the_user_chose() {
    let h = Harness::new();
    wire(&h);
    put(&h, "p1", &pics(1), json!({}));
    h.select(CHAT);
    click_label(&h.app, "Open image 1");

    let dir = std::env::temp_dir().join(format!("ironteams-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Nothing is saved while the picture is still loading.
    assert!(h.engine.viewer_save_source().is_none());

    let bytes = png(4, 4);
    h.engine.viewer_done(
        h.engine.test_viewer_seq(),
        Some(FetchedImage {
            bytes: bytes.clone(),
            content_type: "image/png".into(),
            url: "https://pics.invalid/1.png".into(),
        }),
        crate::backend::decode_for_test(&bytes),
    );
    // The dialog starts with the picture's name and its type's extension.
    let (image, name) = h.engine.viewer_save_source().expect("loaded");
    assert_eq!(name, "1.png");
    let chosen = dir.join("holiday.png");
    let saved = h
        .rt
        .block_on(
            h.engine
                .viewer_save_to(image.clone(), chosen.clone(), convert::Format::Original),
        )
        .unwrap();
    assert_eq!(saved, chosen);
    assert_eq!(std::fs::read(&chosen).unwrap(), bytes);
    assert!(
        ms(&h.app)
            .get_viewer_status()
            .starts_with("Saved holiday.png")
    );
    // Saved under another picture format, the file is written in it.
    let as_jpg = dir.join("holiday.jpg");
    let format = convert::format_for(&name, &as_jpg);
    assert_eq!(format, convert::Format::Jpg);
    h.rt.block_on(h.engine.viewer_save_to(image, as_jpg.clone(), format))
        .unwrap();
    assert_eq!(
        image::guess_format(&std::fs::read(&as_jpg).unwrap()).unwrap(),
        image::ImageFormat::Jpeg
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_saved_file_says_so_in_green_and_offers_open_and_show_in_folder() {
    let h = Harness::new();
    crate::ui::wire_saved_banner(&h.app);
    let ui = crate::ui_api::UiHandle::new(h.app.as_weak());
    let file = std::path::PathBuf::from("/home/me/Documents/AUD-0014.opus");
    ui.saved_banner(file.clone());
    // The notice carries the file name; the window turns it into "Saved <name>".
    assert_eq!(h.app.get_banner().as_str(), "AUD-0014.opus");
    assert_eq!(h.app.get_banner_action().as_str(), "Open");
    assert!(!h.app.get_banner_info());
    assert!(!h.app.get_banner_browser_help());
    assert_eq!(
        h.app.get_banner_saved_path().as_str(),
        file.to_str().unwrap()
    );
    assert!(!find_label(&h.app, "Open").is_empty());
    assert!(!find_label(&h.app, "Show in folder").is_empty());

    // Open hands over the file, Show in folder the folder it is in.
    click_label(&h.app, "Open");
    click_label(&h.app, "Show in folder");
    let opened = crate::external::suppressed_targets();
    assert!(
        opened
            .iter()
            .any(|t| t == "/home/me/Documents/AUD-0014.opus")
    );
    assert!(opened.iter().any(|t| t == "/home/me/Documents"));

    // Any other notice replaces it: no buttons, back to the plain look.
    ui.banner("Something else".into());
    assert_eq!(h.app.get_banner_action().as_str(), "");
    assert!(find_label(&h.app, "Show in folder").is_empty());
}

// ---- 9.6 translate -------------------------------------------------------------------

#[test]
fn a_message_in_another_language_offers_translate_and_shows_the_original_again() {
    let h = Harness::new();
    wire(&h);
    put(
        &h,
        "de1",
        "<p>Guten Morgen zusammen</p>",
        json!({"g": "de"}),
    );
    put(&h, "en1", "<p>Good morning</p>", json!({"g": "en"}));
    put(&h, "none1", "<p>No stamp</p>", json!({}));
    h.select(CHAT);

    assert_eq!(row(&h.app, "de1").translate, "offer");
    assert_eq!(
        row(&h.app, "en1").translate,
        "can",
        "menu only: the language is the user's"
    );
    assert_eq!(row(&h.app, "none1").translate, "can");

    // The translation arrives (the call itself needs the network).
    h.engine
        .test_translation("de1", "<p>Good morning everyone</p>", "de");
    h.engine.render_dirty();
    let m = row(&h.app, "de1");
    assert_eq!(m.translate, "shown");
    assert_eq!(m.translate_from, "German");
    assert_eq!(
        m.plain, "Good morning everyone",
        "the body is the translation"
    );

    click_label(&h.app, "See original");
    let m = row(&h.app, "de1");
    assert_eq!(m.translate, "offer");
    assert_eq!(m.plain, "Guten Morgen zusammen");

    // Translate again: the cached translation shows without another call.
    click_label(&h.app, "Translate message");
    assert_eq!(row(&h.app, "de1").plain, "Good morning everyone");
}

#[test]
fn translate_that_cannot_reach_the_service_says_so_and_can_be_retried() {
    let h = Harness::new();
    wire(&h);
    put(&h, "de1", "<p>Guten Morgen</p>", json!({"g": "de"}));
    h.select(CHAT);

    click_label(&h.app, "Translate message");
    assert_eq!(row(&h.app, "de1").translate, "failed");
    assert_eq!(
        row(&h.app, "de1").plain,
        "Guten Morgen",
        "the original stays"
    );
    assert!(!find_label(&h.app, "Retry translation").is_empty());
}

// ---- 9.7 link previews ---------------------------------------------------------------

#[test]
fn a_message_with_a_preview_shows_a_card_that_opens_the_link() {
    let h = Harness::new();
    wire(&h);
    put(
        &h,
        "l1",
        r#"<p>see <a href="https://www.rust-lang.org/">this</a></p>"#,
        json!({"l": [{
            "u": "https://www.rust-lang.org/",
            "t": "Rust Programming Language",
            "d": "A language empowering everyone.",
            "i": "https://urlp.asm.skype.com/v1/url/image/Thumbnail?url=x",
        }]}),
    );
    h.select(CHAT);
    let m = row(&h.app, "l1");
    assert_eq!(m.links.row_count(), 1);
    let c = m.links.row_data(0).unwrap();
    assert_eq!(c.title, "Rust Programming Language");
    assert_eq!(c.domain, "rust-lang.org");
    assert!(!c.has_thumb, "the thumbnail follows when it is downloaded");

    let opened = Log::default();
    let o = opened.clone();
    h.app
        .on_open_url(move |u| o.borrow_mut().push(u.to_string()));
    click_label(&h.app, "Open link Rust Programming Language");
    assert_eq!(
        *opened.borrow(),
        vec!["https://www.rust-lang.org/".to_string()]
    );
}

#[test]
fn a_file_chip_sends_its_type_and_address_so_settings_can_choose_where_it_opens() {
    let h = Harness::new();
    wire(&h);
    put(
        &h,
        "f1",
        "<p>the plan</p>",
        json!({"f": [{
            "name": "plan.docx",
            "url": "https://contoso.sharepoint.com/sites/t/plan.docx",
            "type": "docx",
        }]}),
    );
    h.select(CHAT);
    let opened = Log::default();
    let o = opened.clone();
    h.app
        .on_open_url(move |u| o.borrow_mut().push(u.to_string()));
    click_label(&h.app, "Open plan.docx");
    assert_eq!(
        *opened.borrow(),
        vec!["kelma-file:DOCX:https://contoso.sharepoint.com/sites/t/plan.docx".to_string()]
    );
}

// ---- Save as: the format menu and the voice message's Save ------------------------------

fn save_format(app: &AppWindow) -> crate::SaveFormatStore<'_> {
    app.global::<crate::SaveFormatStore>()
}

fn options(app: &AppWindow) -> Vec<String> {
    save_format(app)
        .get_options()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[test]
fn a_file_with_only_its_original_format_skips_the_menu() {
    let h = Harness::new();
    for name in ["clip.mp4", "report.docx", "bundle.zip"] {
        let format = h.rt.block_on(h.engine.pick_format(name));
        assert_eq!(format, Some(convert::Format::Original), "{name}");
        assert!(!save_format(&h.app).get_open(), "{name}");
    }
}

#[test]
fn audio_and_pictures_ask_for_a_format_first_and_the_pick_names_the_file() {
    let h = Harness::new();
    let engine = h.engine.clone();
    let app = &h.app;
    // Audio: Original, MP3, WAV; the pick is what the Save dialog then starts with.
    let (picked, ()) = h.rt.block_on(async {
        tokio::join!(engine.pick_format("AUD-1.m4a"), async {
            assert!(save_format(app).get_open());
            assert_eq!(save_format(app).get_file_name(), "AUD-1.m4a");
            assert_eq!(options(app), ["Original", "MP3", "WAV"]);
            engine
                .clone()
                .handle(Cmd::Media(MediaCmd::SaveFormat("MP3".into())))
                .await;
        })
    });
    assert_eq!(picked, Some(convert::Format::Mp3));
    assert_eq!(
        convert::with_extension("AUD-1.m4a", picked.unwrap()),
        "AUD-1.mp3"
    );
    // A picture: the formats other than its own.
    let (picked, ()) = h.rt.block_on(async {
        tokio::join!(engine.pick_format("photo.png"), async {
            assert_eq!(options(app), ["Original", "JPG", "WebP"]);
            engine
                .clone()
                .handle(Cmd::Media(MediaCmd::SaveFormat("WebP".into())))
                .await;
        })
    });
    assert_eq!(picked, Some(convert::Format::WebP));
    assert_eq!(
        convert::with_extension("photo.png", picked.unwrap()),
        "photo.webp"
    );
    // Original is the first row and stays the file as it is.
    let (picked, ()) = h.rt.block_on(async {
        tokio::join!(engine.pick_format("AUD-1.m4a"), async {
            engine
                .clone()
                .handle(Cmd::Media(MediaCmd::SaveFormat("Original".into())))
                .await;
        })
    });
    assert_eq!(picked, Some(convert::Format::Original));
}

#[test]
fn closing_the_menu_saves_nothing() {
    let h = Harness::new();
    let engine = h.engine.clone();
    let (picked, ()) = h.rt.block_on(async {
        tokio::join!(engine.pick_format("a.png"), async {
            engine
                .clone()
                .handle(Cmd::Media(MediaCmd::SaveFormat(String::new())))
                .await;
        })
    });
    assert_eq!(picked, None);
}

/// A tiny 16-bit mono WAV of a tone.
fn wav(rate: u32, frames: u32) -> Vec<u8> {
    let data: Vec<u8> = (0..frames)
        .flat_map(|i| {
            let s =
                ((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16;
            s.to_le_bytes()
        })
        .collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn saving_a_voice_message_writes_the_file_in_the_format_chosen() {
    let h = Harness::new();
    let source = wav(44_100, 13_000);
    h.engine.test_speech_audio("voice-1", &source);
    let dir = std::env::temp_dir().join(format!("ironteams-voice-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let url = "https://media.invalid/v1/objects/voice-1/views/audio";

    // MP3: converted from the recording the player holds, no second download.
    let mp3 = dir.join("Voice message.mp3");
    let saved =
        h.rt.block_on(
            h.engine
                .voice_write("voice-1", url, mp3.clone(), convert::Format::Mp3),
        )
        .unwrap();
    assert_eq!(saved, mp3);
    let bytes = std::fs::read(&mp3).unwrap();
    assert!(
        bytes.starts_with(b"ID3") || (bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0),
        "not an MP3: {:02x?}",
        &bytes[..4]
    );
    // Original: the recording as it came.
    let original = dir.join("Voice message.m4a");
    h.rt.block_on(h.engine.voice_write(
        "voice-1",
        url,
        original.clone(),
        convert::Format::Original,
    ))
    .unwrap();
    assert_eq!(std::fs::read(&original).unwrap(), source);
    // A recording that cannot be read leaves no file and says so plainly.
    h.engine.test_speech_audio("voice-2", b"not audio");
    let broken = dir.join("broken.mp3");
    let err =
        h.rt.block_on(
            h.engine
                .voice_write("voice-2", url, broken.clone(), convert::Format::Mp3),
        )
        .unwrap_err();
    assert_eq!(err.to_string(), crate::support::save_as::CONVERT_FAILED);
    assert!(!broken.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_message_menu_sends_a_voice_save_with_the_message_and_recording() {
    assert_eq!(
        MediaCmd::parse("voice-save", "m1\u{1f}k1\u{1f}https://x.invalid/o/k1"),
        Some(MediaCmd::VoiceSave {
            msg: "m1".into(),
            key: "k1".into(),
            url: "https://x.invalid/o/k1".into(),
        })
    );
    assert_eq!(
        MediaCmd::parse("save-format", "MP3"),
        Some(MediaCmd::SaveFormat("MP3".into()))
    );
    assert_eq!(MediaCmd::parse("voice-save", "only-one"), None);
}
