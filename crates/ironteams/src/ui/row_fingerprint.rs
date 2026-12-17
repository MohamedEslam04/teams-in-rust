//! A cheap fingerprint of a message row's view data.
//!
//! The message list is rebuilt from the backend on every render (an avatar decoded, a reaction
//! came in, someone's presence changed...). Turning every row into Slint types again (markdown
//! parse, nested models) and writing it to the model notifies every binding of every row, so a
//! long list stutters while it scrolls. Comparing fingerprints tells which rows really changed.
//!
//! `MsgData` is destructured without `..`: adding a field to it fails to compile here until the
//! fingerprint covers it, so a changed field can never be skipped silently.

use crate::data::{
    ChatData, FileData, ImgData, LinkData, LoopData, MeetingCardData, MsgData, Pixels, ReactData,
    SegmentData, TileData, VideoClipData, VoiceData,
};
use crate::lists_data::{CardCellData, CardRowData, PostData, ReplierData};
use std::hash::{Hash, Hasher};

/// Pixel buffers are shared, not copied: the same buffer is the same picture. A new decode is a
/// new buffer (the old one stays alive in the row until it is replaced), so its address differs.
fn pixels(h: &mut impl Hasher, p: &Option<Pixels>) {
    match p {
        None => 0u8.hash(h),
        Some(p) => {
            1u8.hash(h);
            p.width().hash(h);
            p.height().hash(h);
            (p.as_slice().as_ptr() as usize).hash(h);
        }
    }
}

fn float(h: &mut impl Hasher, f: f32) {
    f.to_bits().hash(h);
}

fn image(h: &mut impl Hasher, i: &ImgData) {
    let ImgData {
        url,
        x,
        y,
        w,
        h: ht,
        overflow,
        pixels: px,
    } = i;
    url.hash(h);
    for f in [x, y, w, ht] {
        float(h, *f);
    }
    overflow.hash(h);
    pixels(h, px);
}

fn file(h: &mut impl Hasher, f: &FileData) {
    let FileData {
        name,
        url,
        ext,
        place,
        detail,
    } = f;
    (name, url, ext, place, detail).hash(h);
}

fn reaction(h: &mut impl Hasher, r: &ReactData) {
    let ReactData {
        key,
        emoji,
        name,
        count,
        mine,
        names,
        people,
    } = r;
    (key, emoji, name, count, mine, names).hash(h);
    for p in people {
        let crate::data::ReactorData {
            name,
            initials,
            color,
            avatar,
        } = p;
        (name, initials, color).hash(h);
        pixels(h, avatar);
    }
}

fn link(h: &mut impl Hasher, l: &LinkData) {
    let LinkData {
        url,
        title,
        description,
        domain,
        thumb,
    } = l;
    (url, title, description, domain).hash(h);
    pixels(h, thumb);
}

fn loop_card(h: &mut impl Hasher, l: &LoopData) {
    let LoopData { url, title } = l;
    (url, title).hash(h);
}

fn segments(h: &mut impl Hasher, segments: &[SegmentData]) {
    segments.len().hash(h);
    for s in segments {
        let SegmentData { text, low, t0_ms } = s;
        (text, low, t0_ms).hash(h);
    }
}

fn voice(h: &mut impl Hasher, v: &VoiceData) {
    let VoiceData {
        key,
        url,
        duration_ms,
        peaks,
        unplayed,
        failed,
        stt_state,
        whisper,
        stt_warn,
        stt_progress,
        stt_error,
        stt_engine,
        stt_phase,
        stt_note,
        teams,
        can_transcribe,
    } = v;
    (
        key,
        url,
        duration_ms,
        unplayed,
        failed,
        stt_state,
        stt_warn,
        stt_progress,
        stt_error,
        can_transcribe,
    )
        .hash(h);
    (stt_engine, stt_phase, stt_note).hash(h);
    for p in peaks {
        float(h, *p);
    }
    segments(h, whisper);
    segments(h, teams);
}

fn video(h: &mut impl Hasher, v: &VideoClipData) {
    let VideoClipData {
        key,
        url,
        duration_ms,
        thumb,
    } = v;
    (key, url, duration_ms).hash(h);
    pixels(h, thumb);
}

fn meeting(h: &mut impl Hasher, m: &MeetingCardData) {
    let MeetingCardData {
        kind,
        title,
        detail,
        people,
        more,
        state,
        url,
        recap_chat,
        join_chat,
    } = m;
    (kind, title, detail, more, state, url, recap_chat, join_chat).hash(h);
    for p in people {
        (&p.name, &p.initials, p.color).hash(h);
    }
}

fn cell(h: &mut impl Hasher, c: &CardCellData) {
    let CardCellData {
        text,
        stretch,
        size,
        bold,
        tone,
        pixels: px,
        pixels_dark: dark,
        image_px,
    } = c;
    (text, bold, tone).hash(h);
    float(h, *stretch);
    float(h, *size);
    float(h, *image_px);
    pixels(h, px);
    pixels(h, dark);
}

fn card_row(h: &mut impl Hasher, r: &CardRowData) {
    let CardRowData {
        kind,
        text,
        label,
        size,
        bold,
        subtle,
        tone,
        band,
        cells,
        buttons,
        input,
        pixels: px,
        image_w,
        image_h,
    } = r;
    (kind, text, label, bold, subtle, tone, band, buttons, input).hash(h);
    float(h, *size);
    float(h, *image_w);
    float(h, *image_h);
    for c in cells {
        cell(h, c);
    }
    pixels(h, px);
}

/// The fingerprint of a chat list row.
pub(crate) fn of_chat(c: &ChatData) -> u64 {
    let ChatData {
        id,
        title,
        preview,
        time,
        unread,
        initials,
        color,
        avatar,
        section,
        rtl_title,
        rtl_preview,
        favorite,
        draft,
        mention,
        group,
        muted,
        muted_until,
        channel,
        presence,
        person,
        private,
        kind,
        notify,
        tiles,
    } = c;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        id,
        title,
        preview,
        time,
        initials,
        section,
        presence,
        person,
        kind,
        notify,
        muted_until,
    )
        .hash(&mut h);
    (
        unread,
        color,
        rtl_title,
        rtl_preview,
        favorite,
        draft,
        mention,
        group,
        muted,
        channel,
        private,
    )
        .hash(&mut h);
    pixels(&mut h, avatar);
    tiles.len().hash(&mut h);
    for t in tiles {
        tile(&mut h, t);
    }
    h.finish()
}

/// A group avatar's tile: its photo (see `pixels`), initials, colour and place.
fn tile(h: &mut impl Hasher, t: &TileData) {
    let TileData {
        photo,
        initials,
        color,
        x,
        y,
        w,
        h: height,
    } = t;
    initials.hash(h);
    color.hash(h);
    for f in [x, y, w, height] {
        float(h, *f);
    }
    pixels(h, photo);
}

/// The fingerprint of a channel's post card: the post, its day divider and its replies summary.
pub(crate) fn of_post(p: &PostData) -> u64 {
    let PostData {
        post,
        day,
        reply_count,
        repliers,
        following,
    } = p;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    of(post).hash(&mut h);
    day.hash(&mut h);
    reply_count.hash(&mut h);
    following.hash(&mut h);
    for r in repliers {
        let ReplierData {
            name,
            initials,
            color,
            avatar,
        } = r;
        name.hash(&mut h);
        initials.hash(&mut h);
        color.hash(&mut h);
        pixels(&mut h, avatar);
    }
    h.finish()
}

/// The fingerprint of one row: equal data gives an equal value.
pub(crate) fn of(m: &MsgData) -> u64 {
    let MsgData {
        id,
        sender,
        initials,
        color,
        avatar,
        mine,
        time,
        day,
        show_header,
        edited,
        deleted,
        undoable,
        system,
        subject,
        quotes,
        markdown,
        segments,
        image_runs,
        post_blocks,
        plain,
        rtl,
        images,
        files,
        reactions,
        reply_count,
        pending,
        saved,
        selected,
        failed,
        new_above,
        sender_id,
        presence,
        mentions_me,
        receipt,
        receipt_names,
        receipt_readers,
        receipt_compact,
        receipt_side,
        flash,
        fresh,
        card,
        headline,
        importance,
        acked_by,
        grid_w,
        grid_h,
        translate,
        translate_from,
        links,
        pinned,
        urls,
        loops,
        joins,
        voices,
        videos,
        meeting: meet,
    } = m;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let h = &mut h;
    (
        id,
        sender,
        initials,
        color,
        mine,
        time,
        day,
        show_header,
        edited,
        deleted,
        system,
    )
        .hash(h);
    (
        subject,
        quotes,
        markdown,
        segments,
        post_blocks,
        plain,
        rtl,
        reply_count,
    )
        .hash(h);
    (
        pending,
        saved,
        selected,
        failed,
        new_above,
        sender_id,
        presence,
        mentions_me,
    )
        .hash(h);
    (
        receipt,
        receipt_names,
        receipt_readers,
        receipt_compact,
        receipt_side,
        flash,
        fresh,
        headline,
        importance,
    )
        .hash(h);
    (
        translate,
        translate_from,
        pinned,
        urls,
        joins,
        acked_by,
        undoable,
    )
        .hash(h);
    float(h, *grid_w);
    float(h, *grid_h);
    pixels(h, avatar);
    for i in images {
        image(h, i);
    }
    for (cells, w, ht) in image_runs {
        float(h, *w);
        float(h, *ht);
        for i in cells {
            image(h, i);
        }
    }
    for f in files {
        file(h, f);
    }
    for r in reactions {
        reaction(h, r);
    }
    for r in card {
        card_row(h, r);
    }
    for l in links {
        link(h, l);
    }
    for l in loops {
        loop_card(h, l);
    }
    for v in voices {
        voice(h, v);
    }
    for v in videos {
        video(h, v);
    }
    for m in meet {
        meeting(h, m);
    }
    h.finish()
}

/// A message row with every field filled in, for tests and measurements.
#[cfg(test)]
pub(crate) fn sample_row(id: &str, text: &str) -> MsgData {
    MsgData {
        id: id.into(),
        sender: "Ann".into(),
        initials: "A".into(),
        color: 0x112233,
        avatar: None,
        mine: false,
        time: "10:00".into(),
        day: "Today".into(),
        show_header: true,
        edited: false,
        deleted: false,
        undoable: false,
        system: false,
        subject: String::new(),
        quotes: vec![],
        markdown: text.into(),
        segments: vec![],
        image_runs: vec![],
        post_blocks: vec![],
        plain: text.into(),
        rtl: false,
        images: vec![],
        files: vec![],
        reactions: vec![],
        reply_count: 0,
        pending: false,
        saved: false,
        selected: false,
        failed: false,
        new_above: false,
        sender_id: "8:a".into(),
        presence: String::new(),
        mentions_me: false,
        receipt: String::new(),
        receipt_names: String::new(),
        receipt_readers: vec![],
        receipt_compact: false,
        receipt_side: false,
        flash: false,
        fresh: false,
        card: vec![],
        headline: String::new(),
        importance: String::new(),
        acked_by: String::new(),
        grid_w: 0.0,
        grid_h: 0.0,
        translate: "",
        translate_from: String::new(),
        links: vec![],
        pinned: false,
        urls: vec![],
        loops: vec![],
        joins: vec![],
        voices: vec![],
        videos: vec![],
        meeting: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::ReactData;
    use slint::{Rgba8Pixel, SharedPixelBuffer};

    fn sample() -> MsgData {
        super::sample_row("1", "hello")
    }

    #[test]
    fn a_row_and_its_clone_have_the_same_fingerprint() {
        let a = sample();
        assert_eq!(of(&a), of(&a.clone()));
    }

    #[test]
    fn a_changed_text_flag_or_reaction_changes_the_fingerprint() {
        let base = of(&sample());
        let mut edited = sample();
        edited.markdown = "hello!".into();
        assert_ne!(of(&edited), base);
        let mut pending = sample();
        pending.pending = true;
        assert_ne!(of(&pending), base);
        // A deleted row that can be undone is drawn with its Undo link.
        let mut undoable = sample();
        undoable.undoable = true;
        assert_ne!(of(&undoable), base);
        let mut reacted = sample();
        reacted.reactions.push(ReactData {
            key: "like".into(),
            emoji: "👍".into(),
            name: "Like".into(),
            count: 1,
            mine: false,
            names: "Bob".into(),
            people: vec![],
        });
        assert_ne!(of(&reacted), base);
    }

    #[test]
    fn a_changed_code_block_changes_the_fingerprint() {
        use crate::markdown::Segment;
        let mut a = sample();
        a.segments = vec![Segment::Code("let a = 1;".into())];
        let mut b = sample();
        b.segments = vec![Segment::Code("let a = 2;".into())];
        assert_ne!(of(&a), of(&sample()));
        assert_ne!(of(&a), of(&b));
        assert_eq!(of(&a), of(&a.clone()));
    }

    /// An edit that changes one cell of a table, or only how a cell is aligned, redraws the row.
    #[test]
    fn a_changed_table_cell_changes_the_fingerprint() {
        use crate::markdown::{Segment, TableCellSeg, TableSeg};
        let table = |text: &str, rtl: bool| {
            Segment::Table(TableSeg {
                rows: vec![vec![TableCellSeg {
                    md: text.into(),
                    text: text.into(),
                    rtl,
                    header: false,
                    span: 1,
                }]],
                widths: vec![3],
            })
        };
        let mut a = sample();
        a.segments = vec![table("one", false)];
        let mut b = sample();
        b.segments = vec![table("two", false)];
        let mut c = sample();
        c.segments = vec![table("one", true)];
        assert_ne!(of(&a), of(&sample()));
        assert_ne!(of(&a), of(&b));
        assert_ne!(of(&a), of(&c));
        assert_eq!(of(&a), of(&a.clone()));
    }

    /// A picture placed between the text is drawn from `image_runs`: the row must be rebuilt when
    /// its pixels arrive, or it keeps the grey placeholder.
    #[test]
    fn a_placed_picture_that_is_decoded_changes_the_fingerprint() {
        let cell = |pixels| ImgData {
            url: "https://pics.invalid/1.png".into(),
            x: 0.0,
            y: 0.0,
            w: 40.0,
            h: 30.0,
            overflow: 0,
            pixels,
        };
        let mut waiting = sample();
        waiting.image_runs = vec![(vec![cell(None)], 40.0, 30.0)];
        assert_ne!(of(&waiting), of(&sample()));
        let mut shown = sample();
        shown.image_runs = vec![(
            vec![cell(Some(SharedPixelBuffer::<Rgba8Pixel>::new(4, 3)))],
            40.0,
            30.0,
        )];
        assert_ne!(of(&shown), of(&waiting));
    }

    #[test]
    fn a_decoded_photo_changes_the_fingerprint_but_the_same_buffer_does_not() {
        let base = of(&sample());
        let photo: Pixels = SharedPixelBuffer::<Rgba8Pixel>::new(4, 4);
        let mut a = sample();
        a.avatar = Some(photo.clone());
        let mut b = sample();
        b.avatar = Some(photo);
        assert_ne!(of(&a), base);
        assert_eq!(of(&a), of(&b));
    }

    /// A group chat's avatar tile: a member's photo (or none) at a place.
    fn tile(photo: Option<&Pixels>, initials: &str, x: f32) -> TileData {
        TileData {
            photo: photo.cloned(),
            initials: initials.into(),
            color: 0x5b5fc7,
            x,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        }
    }

    #[test]
    fn a_group_rows_print_follows_its_members_photos() {
        let (old, new): (Pixels, Pixels) =
            (SharedPixelBuffer::new(4, 4), SharedPixelBuffer::new(4, 4));
        let row = |photo: Option<&Pixels>| ChatData {
            id: "19:g@thread.v2".into(),
            kind: "group",
            group: true,
            tiles: vec![tile(photo, "A", 0.0), tile(None, "B", 0.5)],
            ..Default::default()
        };
        assert_eq!(of_chat(&row(Some(&old))), of_chat(&row(Some(&old))));
        assert_ne!(
            of_chat(&row(Some(&old))),
            of_chat(&row(Some(&new))),
            "a new photo draws the row again"
        );
        assert_ne!(
            of_chat(&row(None)),
            of_chat(&row(Some(&old))),
            "an arriving photo draws the row again"
        );
        let other = ChatData {
            tiles: vec![tile(None, "A", 0.0), tile(None, "C", 0.5)],
            ..row(None)
        };
        assert_ne!(of_chat(&row(None)), of_chat(&other), "another member too");
        let glyph = ChatData {
            tiles: Vec::new(),
            ..row(None)
        };
        assert_ne!(
            of_chat(&glyph),
            of_chat(&row(None)),
            "members becoming known"
        );
    }
}
