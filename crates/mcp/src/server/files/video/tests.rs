use super::fixture::{Spec, movie, renamed_codec, video_tables};
use super::*;

fn sample(pts: u64, sync: bool) -> Sample {
    Sample {
        offset: 0,
        size: 0,
        dts: pts,
        duration: 1,
        pts,
        sync,
    }
}

/// Samples at times 0, 1, 2, ... with a sync sample every `every`.
fn run(n: usize, every: usize) -> Vec<Sample> {
    (0..n).map(|i| sample(i as u64, i % every == 0)).collect()
}

#[test]
fn the_boxes_are_walked_with_their_sizes_and_a_bad_size_ends_the_walk() {
    let mut data = Vec::new();
    data.extend_from_slice(&12u32.to_be_bytes());
    data.extend_from_slice(b"free");
    data.extend_from_slice(b"abcd");
    // A 64-bit size.
    data.extend_from_slice(&1u32.to_be_bytes());
    data.extend_from_slice(b"wide");
    data.extend_from_slice(&18u64.to_be_bytes());
    data.extend_from_slice(b"xy");
    // A size past the end.
    data.extend_from_slice(&999u32.to_be_bytes());
    data.extend_from_slice(b"mdat");
    let found: Vec<([u8; 4], Vec<u8>)> = boxes(&data).map(|(k, b)| (k, b.to_vec())).collect();
    assert_eq!(
        found,
        [(*b"free", b"abcd".to_vec()), (*b"wide", b"xy".to_vec())]
    );
    // Size 0 runs to the end; sizes under the header stop.
    let mut end = 0u32.to_be_bytes().to_vec();
    end.extend_from_slice(b"mdat123");
    assert_eq!(boxes(&end).next().unwrap().1, b"123");
    let mut small = 4u32.to_be_bytes().to_vec();
    small.extend_from_slice(b"free");
    assert_eq!(boxes(&small).count(), 0);
    assert_eq!(boxes(&[0, 0, 1]).count(), 0);
}

#[test]
fn nal_units_get_start_codes_and_a_length_past_the_sample_ends_it() {
    let mut out = Vec::new();
    annex_b(&[0, 0, 0, 2, 0x65, 0xAA, 0, 0, 0, 1, 0x41], 4, &mut out);
    assert_eq!(out, [0, 0, 0, 1, 0x65, 0xAA, 0, 0, 0, 1, 0x41]);
    let mut out = Vec::new();
    annex_b(&[0, 1, 0x67, 0, 9, 1, 2], 2, &mut out);
    assert_eq!(out, [0, 0, 0, 1, 0x67], "the second unit runs past the end");
    let mut out = Vec::new();
    annex_b(&[1, 2, 3], 7, &mut out);
    assert!(out.is_empty());
}

#[test]
fn the_sample_tables_give_offsets_times_and_sync_samples() {
    let t = Tables {
        fixed_size: 0,
        count: 5,
        sizes: vec![10, 20, 30, 40, 50],
        chunk_offsets: vec![100, 1000],
        // Chunk 1 holds 3 samples, chunk 2 the rest.
        stsc: vec![(1, 3), (2, 2)],
        stts: vec![(5, 512)],
        ctts: vec![(1, 1024), (4, 0)],
        stss: Some(vec![1, 4]),
    };
    let s = samples(&t, 2000).unwrap();
    let offsets: Vec<usize> = s.iter().map(|x| x.offset).collect();
    assert_eq!(offsets, [100, 110, 130, 1000, 1040]);
    assert_eq!(s[1].dts, 512);
    assert_eq!(s[0].pts, 1024);
    assert_eq!(s[4].pts, 2048);
    let sync: Vec<bool> = s.iter().map(|x| x.sync).collect();
    assert_eq!(sync, [true, false, false, true, false]);
}

#[test]
fn tables_that_disagree_or_run_past_the_file_end_the_samples_without_a_panic() {
    let t = Tables {
        fixed_size: 100,
        count: 4,
        chunk_offsets: vec![0],
        stsc: vec![(1, 4)],
        stts: vec![(4, 1)],
        ..Tables::default()
    };
    assert_eq!(
        samples(&t, 250).unwrap().len(),
        2,
        "the file ends after two"
    );
    let short_times = Tables {
        stts: vec![(1, 1)],
        ..t.clone()
    };
    assert_eq!(samples(&short_times, 1000).unwrap().len(), 1);
    let no_sizes = Tables {
        fixed_size: 0,
        sizes: vec![],
        ..t.clone()
    };
    assert!(samples(&no_sizes, 1000).unwrap().is_empty());
    let huge = Tables {
        fixed_size: u32::MAX,
        count: u32::MAX,
        ..t.clone()
    };
    assert_eq!(samples(&huge, 1000), None, "over the sample cap");
    let far = Tables {
        chunk_offsets: vec![u64::MAX],
        ..t
    };
    assert!(samples(&far, 1000).is_none_or(|s| s.is_empty()));
    assert_eq!(samples(&Tables::default(), 0), Some(vec![]));
}

#[test]
fn a_video_is_cut_into_moments_by_its_length() {
    assert_eq!(frame_count(10_000, 300), FRAMES_PER_CALL);
    assert_eq!(frame_count(60_000, 1800), 12);
    assert_eq!(frame_count(3_600_000, 100_000), MAX_FRAMES);
    assert_eq!(frame_count(2_000, 3), 3, "never more moments than pictures");
    // Each moment is the middle of its stretch.
    let times: Vec<u64> = (0..4).map(|i| moment(i, 4, 800)).collect();
    assert_eq!(times, [100, 300, 500, 700]);
    assert_eq!(moment(0, 0, 800), 0);
    assert!(moment(1, 2, u64::MAX) > u64::MAX / 2, "no overflow");
}

#[test]
fn the_sample_on_screen_is_the_latest_shown_by_then() {
    // Presentation order differs from decode order (B-frames).
    let s = vec![
        sample(0, true),
        sample(30, false),
        sample(10, false),
        sample(20, false),
    ];
    assert_eq!(shown_at(&s, 15), 2);
    assert_eq!(shown_at(&s, 25), 3);
    assert_eq!(shown_at(&s, 99), 1);
    let late = vec![sample(5, true), sample(6, false)];
    assert_eq!(shown_at(&late, 1), 0, "before the first: the first shown");
    assert_eq!(sync_before(&run(30, 10), 25), 20);
    assert_eq!(sync_before(&run(30, 10), 20), 20);
    assert_eq!(sync_before(&[sample(0, false)], 0), 0);
    assert_eq!(sync_before(&[], 3), 0);
}

#[test]
fn moments_are_decoded_from_their_sync_sample_or_on_from_the_last_one() {
    let s = run(100, 25);
    let steps = plan(&s, &[5, 12, 60], 50, 600);
    assert_eq!(
        steps,
        [
            Step {
                feed: 0..6,
                fresh: true,
                shown: 5
            },
            // On from 5: the same run since the sync sample 0.
            Step {
                feed: 6..13,
                fresh: false,
                shown: 12
            },
            // Its own sync sample (50) is after 12: a fresh start.
            Step {
                feed: 50..61,
                fresh: true,
                shown: 60
            },
        ]
    );
    // The same sample twice: the picture again, nothing decoded.
    let again = plan(&s, &[5, 5], 50, 600);
    assert_eq!(again[1].feed, 6..6);
    assert_eq!(again[1].shown, 5);
}

#[test]
fn a_moment_far_from_its_sync_sample_and_the_budget_cut_the_decoding_short() {
    let s = run(1000, 500);
    // 400 samples on from the sync sample, but 100 at most: the 100th is shown.
    let steps = plan(&s, &[400], 100, 600);
    assert_eq!(
        steps,
        [Step {
            feed: 0..100,
            fresh: true,
            shown: 99
        }]
    );
    // The budget runs out: the second moment gets what is left, the third nothing.
    let steps = plan(&s, &[50, 120, 600], 1000, 100);
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1].feed, 51..100);
}

#[test]
fn codecs_are_named() {
    assert_eq!(video_name(*b"avc1"), "H.264");
    assert_eq!(video_name(*b"hvc1"), "HEVC (H.265)");
    assert_eq!(video_name(*b"vp09"), "VP9");
    assert_eq!(video_name(*b"zzzz"), "the zzzz codec");
    assert_eq!(video_name([0, 1, 2, 3]), "an unknown codec");
    assert_eq!(sound_name(*b"mp4a", Some(0x40)), "AAC");
    assert_eq!(sound_name(*b"mp4a", Some(0x6B)), "MP3");
    assert_eq!(sound_name(*b"Opus", None), "Opus");
    assert_eq!(clock(65_000), "1:05");
    assert_eq!(clock(3_723_000), "1:02:03");
}

#[test]
fn an_h264_video_gives_its_facts_its_pictures_and_its_sound() {
    let bytes = movie(Spec::default());
    let (v, sound) = read(&bytes, 1, true).unwrap();
    assert_eq!(v.facts.duration_ms, 4_000);
    assert_eq!(v.facts.size, Some((64, 48)));
    assert_eq!(v.facts.video.as_deref(), Some("H.264"));
    assert_eq!(v.facts.sound.as_deref(), Some("AAC"));
    assert_eq!(v.facts.bytes, bytes.len());
    assert_eq!((v.first, v.tried, v.count), (1, 6, 6));
    assert_eq!(v.note, None);
    assert_eq!(v.sound_note, None);
    assert_eq!(v.frames.len(), 6, "every moment decoded");
    let times: Vec<u64> = v.frames.iter().map(|f| f.at_ms).collect();
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
    assert!(times[0] < 500 && times[5] > 3_000, "{times:?}");
    for f in &v.frames {
        assert_eq!(f.picture.mime, "image/jpeg");
        assert_eq!((f.picture.width, f.picture.height), (64, 48));
    }
    // A later picture is brighter: the moments are really different pictures.
    let brightness = |f: &Frame| {
        let img = image::load_from_memory(&f.picture.bytes)
            .unwrap()
            .to_luma8();
        img.pixels().map(|p| u64::from(p.0[0])).sum::<u64>() / u64::from(img.width() * img.height())
    };
    assert!(brightness(&v.frames[5]) > brightness(&v.frames[0]) + 50);
    // The sound alone decodes as the engines decode it, as long as the voice clip.
    let sound = sound.unwrap();
    assert!(sound.len() < bytes.len());
    let clip = voice::decode(stt::SPEED_TEST_CLIP).unwrap().duration();
    let got = voice::decode(&sound).unwrap().duration();
    assert!(
        got.abs_diff(clip) < Duration::from_millis(100),
        "{got:?} {clip:?}"
    );
    let (again, _) = read(&sound, 1, true).unwrap();
    assert_eq!(again.facts.video, None, "no pictures in the sound file");
}

#[test]
fn a_longer_video_pages_through_its_moments() {
    let bytes = movie(Spec {
        frames: 120,
        fps: 2,
        keyframe_every: 30,
        sound: false,
        ..Spec::default()
    });
    // 60 seconds: 12 moments, 6 per call.
    let (first, sound) = read(&bytes, 1, true).unwrap();
    assert_eq!((first.first, first.tried, first.count), (1, 6, 12));
    assert_eq!(sound, None);
    assert_eq!(
        first.sound_note.as_deref(),
        Some("This video has no sound.")
    );
    let (second, _) = read(&bytes, 7, false).unwrap();
    assert_eq!((second.first, second.tried), (7, 6));
    assert_eq!(second.frames.len(), 6);
    assert!(second.frames[0].at_ms > first.frames[5].at_ms);
    assert_eq!(second.sound_note, None, "the sound was not asked for");
    let past = read(&bytes, 13, false).unwrap_err();
    assert_eq!(past.outcome, "missing");
    assert_eq!(
        past.text,
        "This video is shown as 12 pictures; there is no picture 13."
    );
}

#[test]
fn a_codec_iron_teams_cannot_decode_still_gives_the_facts_and_the_sound() {
    let bytes = renamed_codec(movie(Spec::default()), b"hvc1");
    let (v, sound) = read(&bytes, 1, true).unwrap();
    assert_eq!(v.facts.video.as_deref(), Some("HEVC (H.265)"));
    assert_eq!(v.facts.duration_ms, 4_000);
    assert!(v.frames.is_empty());
    assert_eq!(
        v.note.as_deref(),
        Some(
            "This video uses HEVC (H.265), which IronTeams cannot decode yet, so it has no pictures here."
        )
    );
    assert!(sound.is_some(), "its sound is still offered");
}

#[test]
fn a_sound_only_file_has_no_pictures_but_its_sound() {
    let (v, sound) = read(stt::SPEED_TEST_CLIP, 1, true).unwrap();
    assert_eq!(v.facts.video, None);
    assert_eq!(v.facts.sound.as_deref(), Some("AAC"));
    assert_eq!(
        v.note.as_deref(),
        Some("This file has no pictures, only sound.")
    );
    assert!(sound.is_some());
}

#[test]
fn bytes_that_are_no_video_are_unreadable() {
    for junk in [&b""[..], b"hello, this is text", &[0u8; 64]] {
        let e = read(junk, 1, true).unwrap_err();
        assert_eq!(e.outcome, "unreadable");
        assert_eq!(e.text, NOT_A_VIDEO);
    }
}

#[test]
fn a_damaged_video_never_panics() {
    let good = movie(Spec {
        frames: 12,
        ..Spec::default()
    });
    // Cut short, and with bytes flipped all over it, including its tables.
    let moov = good.windows(4).rposition(|w| w == b"moov").unwrap();
    let mut damaged: Vec<Vec<u8>> = (1..20)
        .map(|i| good[..good.len() * i / 20].to_vec())
        .collect();
    for i in 0..60 {
        let mut b = good.clone();
        let at = (i * 7919) % b.len();
        b[at] ^= 0xFF;
        let in_moov = moov + (i * 31) % (b.len() - moov);
        b[in_moov] ^= 0x5A;
        damaged.push(b);
    }
    for b in &damaged {
        // Any answer but a panic.
        let _ = read(b, 1, true);
        let _ = read(b, 4, false);
    }
}

#[test]
fn a_damaged_sample_table_gives_a_note_not_an_error() {
    let good = movie(Spec {
        sound: false,
        ..Spec::default()
    });
    let t = video_tables(&good);
    assert!(samples(&t, good.len()).is_some_and(|s| s.len() == 40));
    let broken = Tables {
        chunk_offsets: vec![u64::MAX],
        ..t
    };
    assert!(samples(&broken, good.len()).is_none_or(|s| s.is_empty()));
}
