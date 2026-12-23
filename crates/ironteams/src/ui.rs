//! UI-thread side: turns view data into Slint models.

mod cal;
pub use appstore::wire as install_apps;
pub use cal::wire as install_calendar;
pub use clip::wire as install_clip;
pub use composer_apps::wire as install_composer_apps;
pub use dictation::wire as install_dictation;
pub use voice::wire as install_voice;

use crate::data::{
    AttachmentData, ChatData, HeaderData, ImgData, InlineImageData, MeetingCardData, MsgData,
    Pixels, RecipientData, Scroll, SegmentData, TeamChannel, TeamData, TileData,
};
use crate::markdown::{PostKind, Segment, TableSeg};
use crate::reactions;
use crate::support::inline_images;
use crate::ui_api::UiHandle;
use crate::{
    AccountStore, AppWindow, AvatarTile, BodyPart, ChannelRow, ChatRow, ComposerEmoji,
    DirectCallStore, EmojiItem, FileItem, ImageItem, InlineImage, InlineImageStore, LinkCard,
    LoopCard, MeetingCard, MeetingPerson, Msg, PendingAttachment, PostBlock, QuoteItem,
    ReactionItem, Reactor, ReaderItem, Recipient, SaveFormatStore, SplitStore, TableCellItem,
    TableRowItem, TeamRow, VideoClipItem, VoiceItem,
};
use slint::{Color, ComponentHandle, Image, Model, ModelRc, SharedString, StyledText, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

pub(crate) mod activity;
pub(crate) mod appstore;
pub(crate) mod call;
mod call_chat;
#[cfg(feature = "calls")]
pub(crate) mod call_direct;
#[cfg(feature = "calls")]
mod call_health;
#[cfg(feature = "calls")]
pub(crate) mod calls_page;
mod channels;
mod chat_note;
mod clip;
mod composer_apps;
pub(crate) mod crash_notice;
pub(crate) mod desktop_call;
mod dictation;
pub(crate) mod drive;
mod engage;
mod find;
mod gifs;
mod links;
mod lists;
pub(crate) mod mcp_access;
mod media;
mod meeting_apps;
mod meeting_options;
pub(crate) mod message_toast;
mod model_sync;
pub(crate) mod motion;
mod ongoing_call;
mod palette;
mod people;
pub(crate) mod pickers;
pub(crate) mod popout;
mod remind;
pub(crate) mod row_fingerprint;
pub(crate) mod settings;
mod share_view;
pub(crate) mod share_window;
mod split;
mod teams;
pub(crate) mod tickets;
pub(crate) mod topbar;
pub(crate) mod viewer;
mod voice;
mod waiting_on_me;

thread_local! {
    static MESSAGES: RefCell<Option<Rc<VecModel<Msg>>>> = const { RefCell::new(None) };
    /// The fingerprint of each row of `MESSAGES` (see `row_fingerprint`), in the same order.
    static MESSAGE_PRINTS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    /// The chat list's sections (favorites, chats, channels) and the print of each row.
    static CHAT_LISTS: RefCell<Vec<model_sync::Synced<ChatRow>>> =
        const { RefCell::new(Vec::new()) };
}

/// Drops what the previous conversation left on screen: its messages, posts, thread panel and
/// live meeting.
fn forget_previous_chat(w: &AppWindow) {
    MESSAGES.with(|cell| {
        if let Some(m) = cell.borrow().as_ref() {
            m.set_vec(vec![]);
        }
    });
    let posts = w.global::<crate::ChannelStore>();
    posts.set_posts(ModelRc::default());
    // The thread panel belongs to the channel it was opened in; its box was the one in use.
    posts.set_thread_id("".into());
    let compose = w.global::<crate::ComposeStore>();
    if compose.get_in_use() == "thread" {
        compose.set_in_use("main".into());
    }
    w.set_current_meeting_live(false);
}

/// A channel's header title is "Team › Channel": its two parts, so the header can cut the team's
/// name and keep the channel's. Anything else (or a title without the separator) gives two empty
/// strings and the header shows the title whole.
pub(crate) fn channel_parts(title: &str, is_channel: bool) -> (&str, &str) {
    match title.split_once(" › ") {
        Some((team, channel)) if is_channel && !team.is_empty() && !channel.is_empty() => {
            (team, channel)
        }
        _ => ("", ""),
    }
}

#[cfg(test)]
mod channel_parts_tests {
    use super::channel_parts;

    #[test]
    fn a_channel_title_splits_into_team_and_channel() {
        assert_eq!(
            channel_parts("Velents Technologies Inc. › code_review", true),
            ("Velents Technologies Inc.", "code_review")
        );
    }

    #[test]
    fn only_a_channel_with_both_parts_splits() {
        assert_eq!(channel_parts("A › B", false), ("", ""));
        assert_eq!(channel_parts("tech only", true), ("", ""));
        assert_eq!(channel_parts(" › B", true), ("", ""));
        assert_eq!(channel_parts("A › ", true), ("", ""));
    }
}

/// The chat the user chose in the search box, shown before the engine has switched to it: its
/// header from the suggestion, a loading state in place of the messages, and no composer (and an
/// empty draft) until the engine's header for it comes, so nothing typed meanwhile reaches the
/// previous chat. `kind` is the header's ("chat" for a person, "group" for a group chat).
pub(crate) fn show_opening(
    w: &AppWindow,
    id: &str,
    title: &str,
    initials: &str,
    color: u32,
    kind: &str,
    person: &str,
) {
    forget_previous_chat(w);
    w.set_opening_id(id.into());
    w.set_current_id(id.into());
    w.set_current_title(title.into());
    w.set_current_team("".into());
    w.set_current_channel("".into());
    w.set_current_initials(initials.into());
    w.set_current_color(rgb(color));
    w.set_current_avatar(Image::default());
    w.set_current_has_avatar(false);
    w.set_current_tiles(ModelRc::default());
    w.set_current_is_channel(false);
    w.set_current_kind(kind.into());
    w.set_current_muted(false);
    w.set_current_person(person.into());
    w.set_current_presence("".into());
    w.set_thread_root("".into());
    w.set_draft("".into());
    w.set_loading_latest(true);
}

fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// A theme token colour, `0xRRGGBBAA`.
fn rgba(c: u32) -> Color {
    Color::from_argb_u8(c as u8, (c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8)
}

fn img(p: &Option<Pixels>) -> (Image, bool) {
    match p {
        Some(px) => (Image::from_rgba8(px.clone()), true),
        None => (Image::default(), false),
    }
}

/// A group chat's avatar tiles (see `TileData`) as the UI draws them (`GroupAvatar`).
fn tiles(t: &[TileData]) -> ModelRc<AvatarTile> {
    if t.is_empty() {
        return ModelRc::default();
    }
    model(
        t.iter()
            .map(|t| {
                let (photo, has_photo) = img(&t.photo);
                AvatarTile {
                    img: photo,
                    has_img: has_photo,
                    initials: t.initials.as_str().into(),
                    tone: rgb(t.color),
                    x: t.x,
                    y: t.y,
                    w: t.w,
                    h: t.h,
                }
            })
            .collect(),
    )
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// The channel rows under a team in the Teams view.
fn channel_rows(channels: Vec<TeamChannel>) -> ModelRc<ChannelRow> {
    model(
        channels
            .into_iter()
            .map(|c| ChannelRow {
                id: c.id.into(),
                name: c.name.into(),
                unread: c.unread,
                hidden: c.hidden,
                private: c.private,
            })
            .collect(),
    )
}

/// Makes section `i` of the chat list (favorites, chats, channels) show `rows`, patching the model
/// it shows (`shown`, put there with `set` when it is not ours).
fn patch_chats(
    i: usize,
    shown: ModelRc<ChatRow>,
    set: impl FnOnce(ModelRc<ChatRow>),
    rows: Vec<ChatData>,
) {
    let rows = rows
        .into_iter()
        .map(|c| ((c.id.clone(), row_fingerprint::of_chat(&c)), c))
        .collect();
    CHAT_LISTS.with(|cell| {
        let mut lists = cell.borrow_mut();
        while lists.len() <= i {
            lists.push((Rc::new(VecModel::default()), vec![]));
        }
        let (m, prints) = &mut lists[i];
        if !model_sync::is_shown(&shown, m) {
            m.set_vec(vec![]);
            prints.clear();
            set(ModelRc::from(m.clone()));
        }
        model_sync::patch(m, prints, rows, chat_row);
    });
}

fn chat_row(c: ChatData) -> ChatRow {
    let (avatar, has_avatar) = img(&c.avatar);
    ChatRow {
        id: c.id.into(),
        // Names and previews come from other people: no bidi control may turn them around.
        title: render::strip_bidi_controls(&c.title).into(),
        preview: render::strip_bidi_controls(&c.preview).into(),
        time: c.time.into(),
        unread: c.unread,
        initials: c.initials.into(),
        color: rgb(c.color),
        avatar,
        has_avatar,
        section: c.section.into(),
        rtl_title: c.rtl_title,
        rtl_preview: c.rtl_preview,
        favorite: c.favorite,
        draft: c.draft,
        mention: c.mention,
        group: c.group,
        muted: c.muted,
        muted_until: c.muted_until.into(),
        channel: c.channel,
        presence: c.presence.into(),
        person: c.person.into(),
        private: c.private,
        kind: c.kind.into(),
        notify: c.notify.into(),
        tiles: tiles(&c.tiles),
    }
}

/// The row to keep in place when older messages land above it: the row that held the top of the
/// view (`top`, tracked by the list as the user scrolls) and `true` to keep the user's offset in
/// it, else the row that was first (`fallback`, `false`).
fn anchor_row(top: &str, valid: bool, ids: &[String], fallback: usize) -> (usize, bool) {
    if valid
        && !top.is_empty()
        && let Some(i) = ids.iter().position(|id| id == top)
    {
        return (i, true);
    }
    (fallback, false)
}

fn styled(markdown: &str) -> StyledText {
    StyledText::from_markdown(markdown).unwrap_or_else(|_| StyledText::from_plain_text(markdown))
}

/// `markdown` as styled text, or `plain` (the message's words) if `StyledText` refuses it: a
/// bubble never shows the raw markers of its message.
fn styled_or(markdown: &str, plain: &str) -> StyledText {
    StyledText::from_markdown(markdown).unwrap_or_else(|_| StyledText::from_plain_text(plain))
}

/// A voice message's transcript as Markdown: its segments joined with spaces, an unsure one in
/// italics as a link to its start (`t0_ms`), which plays from there.
fn transcript_markdown(segments: &[SegmentData]) -> String {
    segments
        .iter()
        .map(|s| {
            let text = crate::markdown::escape(s.text.trim());
            if s.low {
                format!("*[{text}]({})*", s.t0_ms)
            } else {
                text
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A voice message of a chat row. Whisper's text, while it runs or once done, is shown instead
/// of Teams' (D7b) unless the reader picked Teams' once Whisper is done (D7c), so the direction
/// follows the text shown.
fn voice_item(v: crate::data::VoiceData) -> VoiceItem {
    let show_teams = voice::teams_picked(v.key.as_str());
    let shown =
        if matches!(v.stt_state, "running" | "done") && !(show_teams && v.stt_state == "done") {
            &v.whisper
        } else {
            &v.teams
        };
    let plain: Vec<&str> = shown.iter().map(|s| s.text.trim()).collect();
    VoiceItem {
        key: v.key.into(),
        url: v.url.into(),
        duration_ms: v.duration_ms,
        peaks: model(v.peaks),
        unplayed: v.unplayed,
        failed: v.failed,
        stt_state: v.stt_state.into(),
        whisper_text: styled(&transcript_markdown(&v.whisper)),
        stt_warn: v.stt_warn,
        stt_progress: v.stt_progress,
        stt_error: v.stt_error.into(),
        stt_engine: v.stt_engine.into(),
        stt_phase: v.stt_phase.into(),
        stt_note: v.stt_note.into(),
        teams_text: styled(&transcript_markdown(&v.teams)),
        has_teams: !v.teams.is_empty(),
        rtl: render::base_direction(&plain.join(" ")) == render::Dir::Rtl,
        can_transcribe: v.can_transcribe,
        show_teams,
    }
}

/// A cell of a message's picture grid.
fn image_item(i: ImgData) -> ImageItem {
    let (image, loaded) = img(&i.pixels);
    ImageItem {
        url: i.url.into(),
        img: image,
        loaded,
        x: i.x,
        y: i.y,
        w: i.w,
        h: i.h,
        overflow: i.overflow as i32,
    }
}

/// The rows of a table (`BodyPart.rows`, `PostBlock.rows`): each cell with its share of the
/// table's width, the widths of the columns it covers over the widths of them all, so the cells of
/// a column line up from row to row.
fn table_rows(t: &TableSeg) -> ModelRc<TableRowItem> {
    let total = t.widths.iter().sum::<u32>().max(1) as f32;
    model(
        t.rows
            .iter()
            .map(|row| {
                let mut col = 0;
                let cells: Vec<TableCellItem> = row
                    .iter()
                    .map(|c| {
                        let covered: u32 = t.widths.iter().skip(col).take(c.span).sum();
                        col += c.span;
                        TableCellItem {
                            body: styled(&c.md),
                            text: c.text.as_str().into(),
                            rtl: c.rtl,
                            header: c.header,
                            share: covered as f32 / total,
                        }
                    })
                    .collect();
                TableRowItem {
                    cells: model(cells),
                }
            })
            .collect(),
    )
}

/// The characters a table's columns ask for together (`BodyPart.table-chars`).
fn table_chars(t: &TableSeg) -> i32 {
    t.widths.iter().sum::<u32>() as i32
}

/// A run of text, a code block, a table or a run of placed pictures of a message (`Msg.parts`).
/// A run of pictures takes the next grid of `runs` (`MsgData::image_runs`, in the same order).
pub(crate) fn body_part(
    s: &Segment,
    runs: &mut impl Iterator<Item = (Vec<ImgData>, f32, f32)>,
) -> BodyPart {
    match s {
        Segment::Text { md, rtl } => BodyPart {
            body: styled(md),
            rtl: *rtl,
            ..BodyPart::default()
        },
        Segment::Code(code) => BodyPart {
            code: code.as_str().into(),
            is_code: true,
            ..BodyPart::default()
        },
        Segment::Table(t) => BodyPart {
            is_table: true,
            rows: table_rows(t),
            table_chars: table_chars(t),
            ..BodyPart::default()
        },
        Segment::Images(_) => {
            let (cells, grid_w, grid_h) = runs.next().unwrap_or_default();
            BodyPart {
                is_images: true,
                images: model(cells.into_iter().map(image_item).collect()),
                grid_w,
                grid_h,
                ..BodyPart::default()
            }
        }
    }
}

/// The blocks of a channel post's body (`Msg.blocks`).
fn post_blocks(blocks: &[crate::markdown::PostBlock]) -> ModelRc<PostBlock> {
    model(
        blocks
            .iter()
            .map(|b| {
                let (kind, code, marker, depth, level) = match &b.kind {
                    PostKind::Text => ("text", "", "", 0, 0),
                    PostKind::Heading(level) => ("heading", "", "", 0, *level as i32),
                    PostKind::Item { marker, depth } => {
                        ("item", "", marker.as_str(), *depth as i32, 0)
                    }
                    PostKind::Code(code) => ("code", code.as_str(), "", 0, 0),
                    PostKind::Table(_) => ("table", "", "", 0, 0),
                };
                let (rows, table_chars) = match &b.kind {
                    PostKind::Table(t) => (table_rows(t), table_chars(t)),
                    _ => (ModelRc::default(), 0),
                };
                PostBlock {
                    kind: kind.into(),
                    body: if b.md.is_empty() {
                        StyledText::default()
                    } else {
                        styled(&b.md)
                    },
                    code: code.into(),
                    marker: marker.into(),
                    depth,
                    level,
                    rtl: b.rtl,
                    rows,
                    table_chars,
                }
            })
            .collect(),
    )
}

/// Everyone who has seen my newest message: a circle of initials and the full name each. The
/// line under the message draws the first three (`Msg.readers`); the "Seen by" list shows them
/// all (`Msg.reader_list`).
fn readers(names: &[String]) -> Vec<ReaderItem> {
    names
        .iter()
        .filter(|n| !n.trim().is_empty())
        .map(|n| ReaderItem {
            name: n.as_str().into(),
            initials: crate::data::initials(n).into(),
            color: rgb(crate::data::color_for(n)),
        })
        .collect()
}

fn msg(m: MsgData) -> Msg {
    let (avatar, has_avatar) = img(&m.avatar);
    let readers = readers(&m.receipt_readers);
    let subject_rtl = render::text_direction(&m.subject) == Some(render::Dir::Rtl);
    // A message that is only a theme share line gets a chip with a Preview button.
    let (theme_name, theme_nav, theme_content, theme_accent, theme_line) =
        match crate::markdown::theme_chip(&m.plain) {
            Some(t) => {
                let chip_colour = |c: appearance::Rgb| Color::from_rgb_u8(c.r, c.g, c.b);
                (
                    SharedString::from(t.name),
                    chip_colour(t.nav),
                    chip_colour(t.content),
                    chip_colour(t.accent),
                    SharedString::from(t.line),
                )
            }
            None => Default::default(),
        };
    // A message that is only a look share line gets a look chip with a Preview button.
    let (style_name, style_line) = match crate::markdown::style_chip(&m.plain) {
        Some(t) => (SharedString::from(t.name), SharedString::from(t.line)),
        None => Default::default(),
    };
    // Teams lets neither a voice message nor a video clip be edited.
    let uneditable = !m.voices.is_empty() || !m.videos.is_empty();
    Msg {
        id: m.id.into(),
        sender: render::strip_bidi_controls(&m.sender).into(),
        initials: m.initials.into(),
        color: rgb(m.color),
        avatar,
        has_avatar,
        mine: m.mine,
        time: m.time.into(),
        day: m.day.into(),
        show_header: m.show_header,
        edited: m.edited,
        deleted: m.deleted,
        undoable: m.undoable,
        system: m.system,
        subject: m.subject.into(),
        subject_rtl,
        quotes: model(
            m.quotes
                .into_iter()
                .map(|q| QuoteItem {
                    author: render::strip_bidi_controls(&q.author).into(),
                    text: q.text.into(),
                    id: q.id.into(),
                    time: q.time.into(),
                    rtl: q.rtl,
                })
                .collect(),
        ),
        body: styled_or(&m.markdown, &m.plain),
        parts: {
            let mut runs = m.image_runs.into_iter();
            model(m.segments.iter().map(|s| body_part(s, &mut runs)).collect())
        },
        // Filled for channel posts only (`channels::post`): a chat bubble draws `body` or `parts`.
        blocks: ModelRc::default(),
        plain: m.plain.into(),
        rtl: m.rtl,
        images: model(m.images.into_iter().map(image_item).collect()),
        files: model(
            m.files
                .into_iter()
                .map(|f| FileItem {
                    name: f.name.into(),
                    url: f.url.into(),
                    ext: f.ext.into(),
                    place: f.place.into(),
                    detail: f.detail.into(),
                })
                .collect(),
        ),
        reactions: model(
            m.reactions
                .into_iter()
                .map(|r| ReactionItem {
                    key: r.key.into(),
                    emoji: r.emoji.into(),
                    name: r.name.into(),
                    count: r.count,
                    mine: r.mine,
                    names: r.names.into(),
                    people: model(
                        r.people
                            .into_iter()
                            .map(|p| {
                                let (img, has_img) = img(&p.avatar);
                                Reactor {
                                    name: p.name.into(),
                                    initials: p.initials.into(),
                                    color: rgb(p.color),
                                    img,
                                    has_img,
                                }
                            })
                            .collect(),
                    ),
                })
                .collect(),
        ),
        reply_count: m.reply_count,
        pending: m.pending,
        saved: m.saved,
        selected: m.selected,
        failed: m.failed,
        new_above: m.new_above,
        sender_id: m.sender_id.into(),
        presence: m.presence.into(),
        mentions_me: m.mentions_me,
        receipt: m.receipt.into(),
        receipt_names: m.receipt_names.into(),
        acked_by: m.acked_by.into(),
        receipt_compact: m.receipt_compact,
        receipt_side: m.receipt_side,
        flash: m.flash,
        fresh: m.fresh,
        readers: model(readers.iter().take(3).cloned().collect()),
        reader_list: model(readers),
        card: channels::card_rows(m.card),
        headline: m.headline.into(),
        importance: m.importance.into(),
        grid_w: m.grid_w,
        grid_h: m.grid_h,
        translate: m.translate.into(),
        translate_from: m.translate_from.into(),
        links: model(
            m.links
                .into_iter()
                .map(|l| {
                    let (thumb, has_thumb) = img(&l.thumb);
                    LinkCard {
                        url: l.url.into(),
                        title: l.title.into(),
                        description: l.description.into(),
                        domain: l.domain.into(),
                        thumb,
                        has_thumb,
                    }
                })
                .collect(),
        ),
        pinned: m.pinned,
        urls: model(m.urls.into_iter().map(SharedString::from).collect()),
        loops: model(
            m.loops
                .into_iter()
                .map(|l| LoopCard {
                    url: l.url.into(),
                    title: l.title.into(),
                })
                .collect(),
        ),
        joins: model(m.joins.into_iter().map(SharedString::from).collect()),
        voices: model(m.voices.into_iter().map(voice_item).collect()),
        videos: model(
            m.videos
                .into_iter()
                .map(|c| {
                    let (thumb, has_thumb) = img(&c.thumb);
                    VideoClipItem {
                        key: c.key.into(),
                        url: c.url.into(),
                        duration_ms: c.duration_ms,
                        thumb,
                        has_thumb,
                    }
                })
                .collect(),
        ),
        uneditable,
        meeting: model(m.meeting.into_iter().map(meeting_card).collect()),
        theme_name,
        theme_nav,
        theme_content,
        theme_accent,
        theme_line,
        style_name,
        style_line,
    }
}

fn meeting_card(c: MeetingCardData) -> MeetingCard {
    MeetingCard {
        kind: c.kind.into(),
        title: c.title.into(),
        detail: c.detail.into(),
        people: model(
            c.people
                .into_iter()
                .map(|p| MeetingPerson {
                    name: p.name.into(),
                    initials: p.initials.into(),
                    color: rgb(p.color),
                })
                .collect(),
        ),
        more: c.more,
        state: c.state.into(),
        url: c.url.into(),
        recap_chat: c.recap_chat.into(),
        join_chat: c.join_chat.into(),
    }
}

fn recipient(r: RecipientData) -> Recipient {
    Recipient {
        id: r.id.into(),
        title: r.title.into(),
        initials: r.initials.into(),
        color: rgb(r.color),
        picked: r.picked,
    }
}

/// The "More reactions" rows for `query`, in the saved skin tone `tone`.
fn picker_model(query: &str, tone: i32) -> ModelRc<EmojiItem> {
    emoji_model(reactions::picker_items(
        query,
        u8::try_from(tone).unwrap_or(0),
    ))
}

/// Reaction cells as the UI's `EmojiItem` rows.
fn emoji_model(items: Vec<reactions::PickerItem>) -> ModelRc<EmojiItem> {
    model(
        items
            .into_iter()
            .map(|i| EmojiItem {
                key: i.key.into(),
                emoji: i.emoji.into(),
                name: i.name.into(),
            })
            .collect(),
    )
}

/// Wires what the UI thread answers by itself, without the engine: the "More reactions" search.
pub fn install_local(window: &AppWindow) {
    crate::support::watchdog::start_ui();
    crate::loop_compose::install_local(window);
    voice::wire_local(window);
    palette::wire(window);
    find::wire(window);
    links::wire(window);
    message_toast::install_local(window);
    crate::msg_select::wire(window);
    pickers::wire(window);
    drive::wire_checks(window);
    window.set_picker_items(picker_model("", window.get_skin_tone()));
    let weak = window.as_weak();
    window.on_picker_search(move |q| {
        if let Some(w) = weak.upgrade() {
            w.set_picker_items(picker_model(&q, w.get_skin_tone()));
        }
    });
}

/// The buttons of a saved file's notice (`UiHandle::saved_banner`): Open hands the file to the
/// desktop's default app, Show in folder opens the folder it is in.
pub fn wire_saved_banner(window: &AppWindow) {
    window.on_open_saved(|path| {
        if let Err(err) = crate::external::open(path.as_str()) {
            tracing::warn!(%err, "could not open the saved file");
        }
    });
    window.on_show_saved_folder(|path| {
        if let Some(folder) = std::path::Path::new(path.as_str()).parent()
            && let Err(err) = crate::external::open(folder)
        {
            tracing::warn!(%err, "could not open the folder of the saved file");
        }
    });
}

impl UiHandle {
    pub fn login_checking(&self) {
        self.run(|w| w.set_login_state("checking".into()));
    }

    pub fn login_code(&self, code: String, url: String) {
        self.run(move |w| {
            w.set_user_code(code.into());
            w.set_verify_url(url.into());
            w.set_login_state("code".into());
        });
    }

    /// The browser sign-in is waiting for the user to finish in the window it opened.
    pub fn login_browser(&self) {
        self.run(|w| w.set_login_state("browser".into()));
    }

    /// Tells the window which kind of account runs. A personal (Teams free) one hides what Teams
    /// free lacks, shows "coming soon" for what IronTeams has not built for it yet, and has no
    /// call buttons.
    pub fn account_kind(&self, personal: bool) {
        self.run(move |w| {
            w.global::<AccountStore>().set_personal(personal);
            w.set_login_personal_active(personal);
            if personal {
                w.global::<DirectCallStore>().set_available(false);
            }
        });
    }

    /// The sign-in error screen. `kind` picks the plain sentence it says
    /// (`sign_in_failure::Shown::kind`); `err` is the technical text under "Show details".
    /// `report` is what its "Copy details" button copies (the raw error when empty).
    /// `browser_first` makes "Sign in with the browser" the main button (the organization refused
    /// the device code); `personal_account` makes "Sign in with a Teams (free) account" the main
    /// one (the work sign-in refused a personal Microsoft account).
    pub fn login_error(
        &self,
        kind: &'static str,
        err: String,
        report: String,
        browser_first: bool,
        personal_account: bool,
    ) {
        self.run(move |w| {
            w.set_login_personal_account(personal_account);
            w.set_login_error_kind(kind.into());
            w.set_login_error(err.into());
            w.set_login_report(report.into());
            w.set_login_browser_first(browser_first);
            w.set_login_state("error".into());
        });
    }

    /// Shows or hides the sign-in screen's "Use a personal account (Teams free)" link (hidden
    /// while an account that already runs signs in again).
    pub fn login_personal_link(&self, shown: bool) {
        self.run(move |w| w.set_login_personal_link(shown));
    }

    /// The window is signed in: the main UI shows, and with it the crash reports notice when it
    /// is due (`crash_notice`).
    pub fn ready(&self, my_initials: String) {
        self.run(move |w| {
            w.set_me_initials(my_initials.into());
            w.set_login_state("ready".into());
            settings::show_crash_notice(&w);
        });
    }

    /// Shows a transient message for 8 seconds.
    pub fn banner(&self, text: String) {
        self.transient(text, false);
    }

    /// Shows a notice with an Undo button for 5 seconds. The button sends `Cmd::Undo(token)`
    /// (`backend::undo`).
    pub fn undo_toast(&self, text: String, token: u64) {
        self.run(move |w| {
            let shown: SharedString = text.into();
            w.set_banner_browser_help(false);
            settings::undo_banner(&w, shown.to_string(), token);
            let weak = w.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_secs(5), move || {
                if let Some(w) = weak.upgrade()
                    && w.get_banner() == shown
                {
                    w.set_banner(SharedString::new());
                    w.set_banner_action(SharedString::new());
                }
            });
        });
    }

    /// Shows a transient notice (not an error) for 8 seconds.
    pub fn info(&self, text: String) {
        self.transient(text, true);
    }

    /// Opens the "Save as" format menu (`SaveFormatStore`) for the file `name`, listing `labels`
    /// (Original first). The answer comes back as `MediaStore` "save-format" (`main.rs`).
    pub fn save_format_menu(&self, name: String, labels: Vec<String>) {
        self.run(move |w| {
            let store = w.global::<SaveFormatStore>();
            store.set_file_name(name.into());
            let labels: Vec<SharedString> = labels.into_iter().map(Into::into).collect();
            store.set_options(ModelRc::new(VecModel::from(labels)));
            store.set_open(true);
        });
    }

    /// "Saved <file name>" for 15 seconds, in the notice's green with an Open button (the file in
    /// its default app) and a Show in folder one (`NoticeBanner`; the window's `open-saved` and
    /// `show-saved-folder`, wired in `main.rs`). The user can close it.
    pub fn saved_banner(&self, path: std::path::PathBuf) {
        self.run(move |w| {
            let name: SharedString = path
                .file_name()
                .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
                .into_owned()
                .into();
            w.set_banner_browser_help(false);
            w.set_banner_info(false);
            w.set_banner_saved_path(path.to_string_lossy().into_owned().into());
            w.set_banner_action("Open".into());
            w.set_banner(name.clone());
            let weak = w.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_secs(15), move || {
                if let Some(w) = weak.upgrade()
                    && w.get_banner() == name
                    && w.get_banner_action().as_str() == "Open"
                {
                    w.set_banner(SharedString::new());
                    w.set_banner_action(SharedString::new());
                }
            });
        });
    }

    /// The "no browser found" notice with its two buttons, "Choose browser…" and "Get Chrome"
    /// (drawn by `NoticeBanner`, which shows its own translated copy of `text`). It stays until
    /// closed or replaced: the user needs time to pick.
    pub fn banner_browser_help(&self, text: String) {
        self.run(move |w| {
            w.set_banner_action(SharedString::new());
            w.set_banner_info(false);
            w.set_banner(text.into());
            w.set_banner_browser_help(true);
        });
    }

    /// The ffmpeg download offer and its progress (Linux): an info banner that stays until it is
    /// replaced or closed. Its `button`, unless empty, starts the download.
    pub fn ffmpeg_banner(&self, text: String, button: String) {
        self.run(move |w| {
            // The browser notice has its own buttons and text: it must not stay on top of this one.
            w.set_banner_browser_help(false);
            settings::ffmpeg_banner(&w, text, &button);
        });
    }

    fn transient(&self, text: String, info: bool) {
        let text = crate::support::error_text::plain_banner(&text);
        self.run(move |w| {
            let shown: SharedString = text.into();
            w.set_banner_browser_help(false);
            w.set_banner_action(SharedString::new());
            w.set_banner_info(info);
            w.set_banner(shown.clone());
            let weak = w.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_secs(8), move || {
                if let Some(w) = weak.upgrade()
                    && w.get_banner() == shown
                {
                    w.set_banner(SharedString::new());
                }
            });
        });
    }

    pub fn connected(&self, ok: bool) {
        self.run(move |w| {
            let back = ok && !w.get_connected();
            w.set_connected(ok);
            if back {
                settings::network_back(&w);
            }
        });
    }

    /// The first sync after start-up has finished ("While you were away" can show).
    pub fn synced(&self) {
        self.run(|w| w.set_synced(true));
    }

    /// Who is typing in the open chat, and in which chats (dots on their rows).
    pub fn typing(&self, names: Vec<String>, chats: Vec<String>) {
        self.run(move |w| motion::set_typing(&w, &names, &chats));
    }

    pub fn loading_older(&self, on: bool) {
        self.run(move |w| w.set_loading_older(on));
    }

    /// How many messages a jump (to the first message, to a date) has read so far: the loading
    /// line counts them (0 shows the plain line).
    pub fn loading_progress(&self, read: usize) {
        self.run(move |w| w.set_loading_progress(read.min(i32::MAX as usize) as i32));
    }

    /// A jump stopped because a page could not be read, after `read` messages (`None`: no
    /// error): the loading line becomes "Couldn't read older messages (N read)" with Retry.
    pub fn nav_error(&self, read: Option<usize>) {
        let read = read.map_or(-1, |r| r.min(i32::MAX as usize) as i32);
        self.run(move |w| w.set_nav_error(read));
    }

    /// "Jump to first" has nowhere to go: the open chat's first message is the list's top row.
    pub fn at_first(&self, on: bool) {
        self.run(move |w| w.set_at_first(on));
    }

    /// The list holds a window anchored on an older message (a jump's target), not the newest
    /// rows: it asks for newer rows near its bottom edge (`load-newer`) and is never at the
    /// newest message.
    pub fn window_anchored(&self, on: bool) {
        self.run(move |w| w.set_window_anchored(on));
    }

    /// The open chat or channel is reading its newest page.
    pub fn loading_latest(&self, on: bool) {
        self.run(move |w| w.set_loading_latest(on));
    }

    /// The open chat is one the user is not in: `text` replaces its messages and composer (empty
    /// again when the chat is opened anew).
    pub fn unavailable(&self, id: String, text: String) {
        self.run(move |w| {
            w.set_unavailable_id(id.into());
            w.set_unavailable_text(text.into());
        });
    }

    pub fn focus(&self) {
        self.run(|w| w.set_focus_tick(w.get_focus_tick() + 1));
    }

    /// The chips above the composer.
    pub fn attachments(&self, chips: Vec<AttachmentData>) {
        self.run(move |w| {
            w.set_pending_attachments(model(
                chips
                    .into_iter()
                    .map(|c| {
                        let (preview, has_preview) = img(&c.thumb);
                        PendingAttachment {
                            name: c.name.into(),
                            detail: c.detail.into(),
                            is_image: c.is_image,
                            preview,
                            has_preview,
                        }
                    })
                    .collect(),
            ));
            // The pop-out's box shows them while it is the box in use.
            popout::mirror(&w);
        });
    }

    /// The images placed between the composer's lines, by slot.
    pub fn inline_images(&self, images: Vec<InlineImageData>) {
        self.run(move |w| {
            w.global::<InlineImageStore>().set_images(model(
                images
                    .into_iter()
                    .map(|i| InlineImage {
                        preview: img(&i.thumb).0,
                        live: i.live,
                    })
                    .collect(),
            ));
            popout::mirror(&w);
        });
    }

    /// Puts the line of the image in `slot` into a message box at its cursor, and the cursor after
    /// it (docs/designs/composer-inline-images.md): the open chat's box, or with `to` the box of
    /// that second chat (the split pane's or the pop-out window's). The engine hears of the new
    /// text as of any edit, once this update is done (it may be running inside the engine's own
    /// command).
    pub fn insert_inline_image(&self, slot: u32, to: Option<String>) {
        self.run(move |w| {
            if let Some(conv) = &to
                && popout::insert_inline_image(conv, slot)
            {
                return;
            }
            edit_at_caret(&w, to.as_deref(), |draft, caret| {
                inline_images::insert(draft, caret, slot)
            });
        });
    }

    /// Puts dictated `text` into a message box at its cursor, as one edit, and the cursor after it
    /// (`support::dictation_text::insert`): the open chat's box, or with `to` the pop-out window's
    /// or the split pane's box of that chat. The engine sends it only while that box is the one in use, so the cursor is
    /// that box's.
    pub fn insert_dictation(&self, text: String, to: Option<String>) {
        self.run(move |w| {
            if let Some(conv) = &to
                && popout::edit_at_caret(conv, |draft, caret| {
                    crate::support::dictation_text::insert(draft, caret, &text)
                })
            {
                return;
            }
            edit_at_caret(&w, to.as_deref(), |draft, caret| {
                crate::support::dictation_text::insert(draft, caret, &text)
            });
        });
    }

    /// Puts `text` in the message box of the second chat `conv`: the split pane's, the call window's
    /// chat panel's or the pop-out window's, whichever shows it (a restored draft, or a send that could not go out), or the
    /// channel thread panel's box when `conv` is the thread it shows.
    pub fn second_draft(&self, conv: String, text: String) {
        self.run(move |w| {
            if thread_box(&w).as_deref() == Some(conv.as_str()) {
                w.global::<crate::ChannelStore>()
                    .set_thread_text(text.as_str().into());
                return;
            }
            fill_second_boxes(&w, &conv, &text);
        });
    }

    /// Replaces the composer text, with the cursor at its end.
    pub fn set_draft(&self, text: String) {
        self.run(move |w| {
            w.set_draft(text.into());
            w.set_cursor_tick(w.get_cursor_tick() + 1);
        });
    }

    /// The open chat's scheduled messages ("Sending on …" bubbles).
    pub fn scheduled(&self, items: Vec<crate::ui_api::ScheduledData>) {
        self.run(move |w| {
            w.global::<crate::SendStore>().set_scheduled(model(
                items
                    .into_iter()
                    .map(|s| crate::ScheduledItem {
                        id: s.id.into(),
                        label: s.label.into(),
                        text: s.text.into(),
                    })
                    .collect(),
            ));
        });
    }

    /// The composer's "Schedule message" choice: the banner above the box shows it and Send
    /// schedules. `None` clears it. It is the box in use's: the pop-out's has a store of its own.
    pub fn schedule_choice(&self, at_ms: Option<i64>) {
        self.run(move |w| {
            let at = at_ms.map(|m| m.to_string()).unwrap_or_default();
            let label = at_ms
                .map(crate::send_options::when_label)
                .unwrap_or_default();
            if popout::schedule_choice(&w, &at, &label) {
                return;
            }
            let s = w.global::<crate::SendStore>();
            s.set_schedule_at(at.into());
            s.set_schedule_label(label.into());
        });
    }

    /// Saved composer preferences: Enter behavior, emoji skin tone and the recent emoji row.
    pub fn prefs(&self, enter_sends: bool, skin_tone: u8, recent: Vec<String>) {
        self.run(move |w| {
            let recent: Vec<ComposerEmoji> = recent
                .into_iter()
                .map(|ch| ComposerEmoji {
                    ch: ch.into(),
                    name: SharedString::new(),
                })
                .collect();
            w.set_enter_sends(enter_sends);
            w.set_skin_tone(skin_tone.into());
            w.set_recent_emoji(model(recent.clone()));
            // The editor of a sent message is a composer too, and follows the same settings.
            let edit = w.global::<crate::EditStore>();
            edit.set_enter_sends(enter_sends);
            edit.set_skin_tone(skin_tone.into());
            edit.set_recent_emoji(model(recent));
            popout::mirror(&w);
        });
    }

    /// The editor of a sent message opens in its row (`id`) with `text`, or closes (`id` empty).
    pub fn inline_edit(&self, id: String, text: String) {
        self.run(move |w| {
            let edit = w.global::<crate::EditStore>();
            edit.set_draft(text.into());
            if id.is_empty() {
                edit.set_focused(false);
            }
            edit.set_id(id.into());
        });
    }

    pub fn clear_subject(&self) {
        self.run(|w| w.set_post_subject(SharedString::new()));
    }

    pub fn reply_bar(&self, author: String, preview: String, editing: bool) {
        self.run(move |w| {
            w.set_reply_author(render::strip_bidi_controls(&author).into());
            w.set_reply_preview(render::strip_bidi_controls(&preview).into());
            if !editing {
                w.set_editing_id(SharedString::new());
            } else {
                w.set_editing_id("1".into());
            }
        });
    }

    /// Search results and picked recipients of the forward dialog.
    pub fn forward_results(&self, results: Vec<RecipientData>, picked: Vec<RecipientData>) {
        self.run(move |w| {
            w.set_forward_results(model(results.into_iter().map(recipient).collect()));
            w.set_forward_picked(model(picked.into_iter().map(recipient).collect()));
        });
    }

    /// The message was forwarded: close the dialog and leave multi-select mode.
    pub fn forward_done(&self) {
        self.run(|w| {
            w.set_forward_open(false);
            w.set_select_mode(false);
            w.set_select_count(0);
        });
    }

    /// Multi-select mode and how many messages are ticked.
    pub fn selection(&self, mode: bool, count: i32) {
        self.run(move |w| {
            w.set_select_mode(mode);
            w.set_select_count(count);
        });
    }

    /// The fixed sections' rows. `main` ends with the rows of the Meetings section (`section`
    /// "meetings") and then those of the Muted section (`section` "muted"), which the list draws
    /// under their own headers.
    pub fn chats(&self, fav: Vec<ChatData>, main: Vec<ChatData>, chans: Vec<ChatData>) {
        self.run(move |w| {
            let meetings: Vec<_> = main.iter().filter(|c| c.section == "meetings").collect();
            let list = w.global::<crate::ListStore>();
            list.set_meetings_count(meetings.len() as i32);
            list.set_meetings_unread(meetings.iter().filter(|c| c.unread).count() as i32);
            list.set_muted_count(main.iter().filter(|c| c.section == "muted").count() as i32);
            // Patched, not replaced (`model_sync`): every presence change or avatar built every
            // row again, which dropped the hover under the pointer and flickered.
            patch_chats(
                0,
                w.get_chats_favorites(),
                |m| w.set_chats_favorites(m),
                fav,
            );
            patch_chats(1, w.get_chats_main(), |m| w.set_chats_main(m), main);
            patch_chats(
                2,
                w.get_chats_channels(),
                |m| w.set_chats_channels(m),
                chans,
            );
        });
    }

    pub fn teams(&self, teams: Vec<TeamData>) {
        self.run(move |w| {
            w.set_teams(model(
                teams
                    .into_iter()
                    .map(|t| {
                        let (avatar, has_avatar) = img(&t.avatar);
                        TeamRow {
                            id: t.id.into(),
                            name: t.name.into(),
                            initials: t.initials.into(),
                            color: rgb(t.color),
                            avatar,
                            has_avatar,
                            expanded: t.expanded,
                            channels: channel_rows(t.channels),
                            hidden_channels: channel_rows(t.hidden_channels),
                            hidden_channels_open: t.hidden_channels_open,
                            hidden: t.hidden,
                            hidden_teams: t.hidden_teams.min(i32::MAX as usize) as i32,
                            hidden_teams_open: t.hidden_teams_open,
                        }
                    })
                    .collect(),
            ));
        });
    }

    pub fn header(&self, h: HeaderData) {
        self.run(move |w| {
            let opening = w.get_opening_id();
            // The chat chosen in the search box is on screen already: a header for any other
            // chat is one the engine drew before it saw the switch.
            if !opening.is_empty() && opening != h.id.as_str() {
                return;
            }
            let (avatar, has) = img(&h.avatar);
            // The Teams page opens the last channel again; the Chat page the last conversation
            // that was opened outside the Teams page.
            if h.is_channel && h.thread_root.is_empty() {
                w.set_last_channel_id(h.id.as_str().into());
                w.set_last_channel_title(h.title.as_str().into());
            }
            if !h.id.is_empty() && h.thread_root.is_empty() && w.get_view() != "teams" {
                w.set_last_chat_id(h.id.as_str().into());
            }
            // Another conversation never shows the messages (or posts) of the previous one
            // under its header while its own are still being drawn.
            if w.get_current_id() != h.id.as_str() || !opening.is_empty() {
                forget_previous_chat(&w);
            }
            // The engine has switched: the composer comes back.
            w.set_opening_id("".into());
            w.set_current_id(h.id.into());
            let (team, channel) = channel_parts(&h.title, h.is_channel);
            w.set_current_team(team.into());
            w.set_current_channel(channel.into());
            w.set_current_title(h.title.into());
            w.set_current_initials(h.initials.into());
            w.set_current_color(rgb(h.color));
            w.set_current_avatar(avatar);
            w.set_current_has_avatar(has);
            w.set_current_tiles(tiles(&h.tiles));
            w.set_current_is_channel(h.is_channel);
            w.set_current_kind(h.kind.into());
            w.set_current_muted(h.muted);
            w.set_current_person(h.person.into());
            w.set_current_presence(h.presence.into());
            w.set_current_oof(h.oof);
            w.set_current_oof_note(h.oof_note.into());
            w.set_thread_root(h.thread_root.into());
        });
    }

    /// The open chat's meeting is going on (the header's Join is filled).
    pub fn meeting_live(&self, live: bool) {
        self.run(move |w| w.set_current_meeting_live(live));
    }

    /// Replaces the message list, updating rows in place when the ids are unchanged so the
    /// scroll position is kept.
    pub fn messages(&self, msgs: Vec<MsgData>, scroll: Scroll) {
        self.run(move |w| {
            // Rows drawn for the previous chat before the engine saw the switch chosen in the
            // search box do not belong under the chat shown now; its own come after its header.
            if !w.get_opening_id().is_empty() {
                return;
            }
            let started = std::time::Instant::now();
            // Where the user is in the list now, before the rows change.
            let top_id = w.get_msg_top_id().to_string();
            let top_off = w.get_msg_top_off();
            // The row was recorded where the view is now (not before a jump the rows missed).
            let top_valid = (w.get_msg_top_cy() - w.get_msg_view_y()).abs() < 1.0;
            let ids: Vec<String> = if matches!(scroll, Scroll::Anchor(_)) {
                msgs.iter().map(|m| m.id.clone()).collect()
            } else {
                Vec::new()
            };
            let (rows, written) = MESSAGES.with(|cell| {
                let mut cell = cell.borrow_mut();
                let mut written = 0usize;
                let m = cell.get_or_insert_with(|| {
                    let m = Rc::new(VecModel::default());
                    w.set_messages(ModelRc::from(m.clone()));
                    m
                });
                // The rows both lists share (the list window slid by a new message, an older
                // page came in above, a pending message became the sent one) are updated in
                // place and only the rows around them are removed or added: a rebuilt row
                // forgets the pointer resting on it until the pointer moves again, so its photo
                // would not open the hover card.
                let old = m.row_count();
                let new_prints: Vec<u64> = msgs.iter().map(row_fingerprint::of).collect();
                // The model was emptied elsewhere (another conversation opened): nothing is known.
                let mut prints = MESSAGE_PRINTS.with(|p| std::mem::take(&mut *p.borrow_mut()));
                if prints.len() != old {
                    prints = vec![u64::MAX; old];
                }
                let id = |i: usize| m.row_data(i).map(|r| r.id).unwrap_or_default();
                // Where the shared run starts in the old list (a) and in the new one (b).
                let (a, b) = match msgs
                    .first()
                    .and_then(|f| (0..old).find(|&i| id(i) == f.id.as_str()))
                {
                    Some(a) => (a, 0),
                    None => (
                        0,
                        (0..msgs.len())
                            .find(|&j| old > 0 && id(0) == msgs[j].id.as_str())
                            .unwrap_or(msgs.len()),
                    ),
                };
                // My newest message, still pending, that the server's copy replaced is the same
                // row: it is updated in place, so its clock turns into the check with a fade.
                let settled = |k: usize| {
                    k + 1 == old - a
                        && b + k + 1 == msgs.len()
                        && m.row_data(a + k).is_some_and(|o| o.pending && o.mine)
                        && msgs[b + k].mine
                        && !msgs[b + k].pending
                };
                let run = (0..(old - a).min(msgs.len().saturating_sub(b)))
                    .take_while(|&k| id(a + k) == msgs[b + k].id.as_str() || settled(k))
                    .count();
                if run == 0 {
                    written = new_prints.len();
                    m.set_vec(msgs.into_iter().map(msg).collect::<Vec<_>>());
                    prints = new_prints;
                } else {
                    // Keep only the run, then add the new rows before and after it.
                    for _ in 0..a {
                        m.remove(0);
                        prints.remove(0);
                    }
                    for _ in 0..old - a - run {
                        m.remove(run);
                        prints.remove(run);
                    }
                    for (j, x) in msgs.into_iter().enumerate() {
                        if j < b {
                            m.insert(j, msg(x));
                            written += 1;
                            prints.insert(j, new_prints[j]);
                        } else if j < b + run {
                            // A row that did not change is not written: writing it notifies
                            // every binding of the row and parses its text again.
                            if prints[j] != new_prints[j] {
                                m.set_row_data(j, msg(x));
                                written += 1;
                                prints[j] = new_prints[j];
                            }
                        } else {
                            m.push(msg(x));
                            written += 1;
                            prints.push(new_prints[j]);
                        }
                    }
                }
                let rows = prints.len();
                MESSAGE_PRINTS.with(|p| *p.borrow_mut() = prints);
                (rows, written)
            });
            // `rows` shown, `written` of them converted and written to the model (the rest were
            // unchanged): see docs/perf.md.
            tracing::debug!(
                rows,
                written,
                us = started.elapsed().as_micros() as u64,
                "ui_messages"
            );
            match scroll {
                Scroll::Keep => {}
                // The list corrects its own estimate from the divider row's real position.
                Scroll::Divider(i) => {
                    w.set_divider_index(i as i32);
                    w.set_divider_tick(w.get_divider_tick() + 1);
                }
                Scroll::Anchor(i) => {
                    // The row the user had at the top of the view stays there; when it is not
                    // in the list, the row that was first does.
                    let (row, keep_offset) = anchor_row(&top_id, top_valid, &ids, i);
                    let off = if keep_offset { top_off } else { 0.0 };
                    w.set_anchor_index(row as i32);
                    w.set_anchor_off(off);
                    w.set_anchor_tick(w.get_anchor_tick() + 1);
                }
                Scroll::Bottom => {
                    // Two ticks: one now, one after layout settles with images.
                    w.set_scroll_tick(w.get_scroll_tick() + 1);
                    let weak = w.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(150), move || {
                        if let Some(w) = weak.upgrade() {
                            w.set_scroll_tick(w.get_scroll_tick() + 1);
                        }
                    });
                }
            }
        });
    }

    /// Brings the window to the front (a notification was clicked); `compose` also puts the
    /// cursor in the message box.
    pub fn raise(&self, compose: bool) {
        self.run(move |w| {
            crate::tray_wiring::show_and_raise(&w);
            if compose {
                w.set_focus_tick(w.get_focus_tick() + 1);
            }
        });
    }

    /// Brings the window to the front and marks the chat in the chat list without opening it (a
    /// notification was clicked with "Only show it in the list"): nothing is read, no Seen is sent.
    pub fn reveal_chat(&self, id: String) {
        self.run(move |w| {
            crate::tray_wiring::show_and_raise(&w);
            w.invoke_reveal_chat(id.into());
        });
    }

    /// Count shown on the "Jump to newest" button.
    pub fn new_count(&self, n: usize) {
        self.run(move |w| w.set_new_count(n as i32));
    }

    /// The row of the "New messages" divider in the open list (`None`: no divider) and the count
    /// of messages from others from there on: the "↑ New messages" button shows them while the
    /// divider is above the view.
    pub fn unread_mark(&self, row: Option<usize>, count: usize) {
        self.run(move |w| {
            w.set_unread_index(row.map_or(-1, |i| i as i32));
            w.set_unread_count(count as i32);
        });
    }
}

/// The message box an edit goes to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BoxAt {
    Main,
    Split,
    Call,
}

impl BoxAt {
    fn draft(self, w: &AppWindow) -> SharedString {
        match self {
            BoxAt::Main => w.get_draft(),
            BoxAt::Split => w.global::<SplitStore>().get_draft(),
            BoxAt::Call => w.global::<crate::CallChatStore>().get_draft(),
        }
    }

    fn set_draft(self, w: &AppWindow, text: SharedString) {
        match self {
            BoxAt::Main => w.set_draft(text),
            BoxAt::Split => w.global::<SplitStore>().set_draft(text),
            BoxAt::Call => w.global::<crate::CallChatStore>().set_draft(text),
        }
    }
}

/// The box of the second chat `conv` in this window: the call window's chat panel or the split
/// pane, whichever shows it (the panel first while it is the box in use, or when the pane shows
/// another chat). `None` when neither does.
fn second_box(w: &AppWindow, conv: &str) -> Option<BoxAt> {
    let call = w.global::<crate::CallChatStore>();
    let split = w.global::<SplitStore>();
    let call_shows = call.get_open() && call.get_conv_id().as_str() == conv;
    let split_shows = split.get_conv_id().as_str() == conv;
    let call_in_use = w.global::<crate::ComposeStore>().get_in_use() == "call";
    match (call_shows, split_shows) {
        (true, true) if !call_in_use => Some(BoxAt::Split),
        (true, _) => Some(BoxAt::Call),
        (false, true) => Some(BoxAt::Split),
        (false, false) => None,
    }
}

/// Replaces the text of a message box (the open chat's, or with `to` the box of that second chat
/// in the call window's chat panel or the split pane; nothing when neither shows it) by what
/// `edit` makes of it and of the box's
/// cursor (`InlineImageStore.caret`, the box in use's), and puts the cursor where `edit` says. The
/// engine hears of the new text as of any edit, once this update is done (it may be running
/// inside the engine's own command).
fn edit_at_caret(
    w: &AppWindow,
    to: Option<&str>,
    edit: impl FnOnce(&str, usize) -> (String, usize),
) {
    if let Some(conv) = to
        && thread_box(w).as_deref() == Some(conv)
    {
        edit_thread_box(w, edit);
        return;
    }
    let target = match to {
        None => BoxAt::Main,
        Some(conv) => match second_box(w, conv) {
            Some(t) => t,
            None => return,
        },
    };
    let draft = target.draft(w);
    let store = w.global::<InlineImageStore>();
    let caret = usize::try_from(store.get_caret()).unwrap_or(0);
    let (text, caret) = edit(&draft, caret);
    let caret = i32::try_from(caret).unwrap_or(i32::MAX);
    target.set_draft(w, text.into());
    // Read by the next insert at once, before the composer reports its cursor.
    store.set_caret(caret);
    store.set_place(caret);
    store.set_place_tick(store.get_place_tick() + 1);
    let weak = w.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(w) = weak.upgrade() {
            w.invoke_draft_edited(target.draft(&w));
        }
    });
}

/// Puts `text` in the box of every second chat that shows `conv`: the split pane's, the call
/// window's chat panel's and the pop-out window's.
fn fill_second_boxes(w: &AppWindow, conv: &str, text: &str) {
    let split = w.global::<SplitStore>();
    if split.get_open() && split.get_conv_id().as_str() == conv {
        split.set_draft(text.into());
        split.set_cursor_tick(split.get_cursor_tick() + 1);
    }
    let call = w.global::<crate::CallChatStore>();
    if call.get_open() && call.get_conv_id().as_str() == conv {
        call.set_draft(text.into());
        call.set_cursor_tick(call.get_cursor_tick() + 1);
    }
    popout::set_draft(conv, text);
}

/// The chat of the channel thread panel's message box while the panel is open: its thread,
/// `<channel>;messageid=<root>` (the engine's `channels::thread_box_conv`).
fn thread_box(w: &AppWindow) -> Option<String> {
    let root = w.global::<crate::ChannelStore>().get_thread_id();
    (!root.is_empty()).then(|| format!("{};messageid={root}", w.get_current_id()))
}

/// [`edit_at_caret`] for the thread panel's box: at its cursor while it is the box in use, else
/// at the end of its text. Its text is the panel's only (no stored draft), so the engine is not
/// told.
fn edit_thread_box(w: &AppWindow, edit: impl FnOnce(&str, usize) -> (String, usize)) {
    let cs = w.global::<crate::ChannelStore>();
    let draft = cs.get_thread_text();
    let store = w.global::<InlineImageStore>();
    let in_use = w.global::<crate::ComposeStore>().get_in_use() == "thread";
    let caret = if in_use {
        usize::try_from(store.get_caret()).unwrap_or(0)
    } else {
        draft.len()
    };
    let (text, caret) = edit(&draft, caret);
    cs.set_thread_text(text.into());
    if in_use {
        let caret = i32::try_from(caret).unwrap_or(i32::MAX);
        store.set_caret(caret);
        store.set_place(caret);
        store.set_place_tick(store.get_place_tick() + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{SegmentData, msg, readers, transcript_markdown, voice_item};
    use crate::ui::row_fingerprint::sample_row;

    #[test]
    fn a_theme_line_gets_a_chip_and_a_malformed_line_none() {
        const LINE: &str = "ironteams-theme:1:Night shift:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";
        let chip = msg(sample_row("1", LINE));
        assert_eq!(chip.theme_name, "Night shift");
        assert_eq!(chip.theme_line, LINE);
        assert_eq!(chip.theme_nav, slint::Color::from_rgb_u8(0x1d, 0x2b, 0x45));
        assert_eq!(
            chip.theme_accent,
            slint::Color::from_rgb_u8(0x2f, 0x6f, 0xd6)
        );
        let inside = format!("look: {LINE}");
        for text in [
            "plain words",
            inside.as_str(),
            "ironteams-theme:1:Night shift:#1d2b45",
        ] {
            assert_eq!(msg(sample_row("2", text)).theme_name, "", "{text}");
        }
    }

    #[test]
    fn a_look_line_gets_a_look_chip_and_a_malformed_line_none() {
        const LINE: &str = "ironteams-style:1:My calm:sh=3;sp=2;ed=lines";
        let chip = msg(sample_row("1", LINE));
        assert_eq!(chip.style_name, "My calm");
        assert_eq!(chip.style_line, LINE);
        assert_eq!(chip.theme_name, "", "a look line is not a theme line");
        let inside = format!("look: {LINE}");
        for text in [
            "plain words",
            inside.as_str(),
            "ironteams-style:1:My calm:sh",
        ] {
            assert_eq!(msg(sample_row("2", text)).style_name, "", "{text}");
        }
    }

    #[test]
    fn a_voice_message_or_a_video_clip_is_marked_uneditable() {
        use crate::data::{VideoClipData, VoiceData};
        let text = msg(sample_row("1", "words"));
        assert!(!text.uneditable, "a text message can be edited");
        let mut voice = sample_row("2", "");
        voice.voices.push(VoiceData {
            key: "0-a".into(),
            url: "https://x.example/v1/objects/0-a/views/audio".into(),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: "none",
            whisper: vec![],
            stt_warn: false,
            stt_progress: 0,
            stt_error: String::new(),
            stt_engine: "",
            stt_phase: "",
            stt_note: String::new(),
            teams: vec![],
            can_transcribe: true,
        });
        assert!(msg(voice).uneditable, "a voice message");
        let mut clip = sample_row("3", "");
        clip.videos.push(VideoClipData {
            key: "0-b".into(),
            url: "https://x.example/v1/objects/0-b/views/video".into(),
            duration_ms: 5_000,
            thumb: None,
        });
        assert!(msg(clip).uneditable, "a video clip");
    }

    #[test]
    fn a_transcript_joins_its_segments_and_links_the_unsure_ones_to_their_start() {
        let seg = |text: &str, low, t0_ms| SegmentData {
            text: text.into(),
            low,
            t0_ms,
        };
        assert_eq!(transcript_markdown(&[]), "");
        assert_eq!(
            transcript_markdown(&[
                seg(" The build is green. ", false, 0),
                seg("Maybe [twice]", true, 2_400),
                seg("2*3", false, 5_000),
            ]),
            r"The build is green. *[Maybe \[twice\]](2400)* 2\*3"
        );
    }

    #[test]
    fn a_voice_message_with_teams_text_carries_it_and_its_direction() {
        use crate::data::VoiceData;
        let voice = |teams: Vec<SegmentData>| VoiceData {
            key: "0-a".into(),
            url: "https://x.example/v1/objects/0-a/views/audio".into(),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: "none",
            whisper: vec![],
            stt_warn: false,
            stt_progress: 0,
            stt_error: String::new(),
            stt_engine: "",
            stt_phase: "",
            stt_note: String::new(),
            teams,
            can_transcribe: true,
        };
        let seg = |text: &str| SegmentData {
            text: text.into(),
            low: false,
            t0_ms: 0,
        };
        let english = voice_item(voice(vec![seg("Hello there."), seg("See you.")]));
        assert!(english.has_teams);
        assert!(!english.rtl);
        assert_eq!(english.stt_state, "none");
        assert!(english.can_transcribe);
        let drawn = format!("{:?}", english.teams_text);
        assert!(drawn.contains("Hello there. See you."), "{drawn}");
        let arabic = voice_item(voice(vec![seg("مرحبا بكم")]));
        assert!(arabic.rtl);
        let none = voice_item(voice(vec![]));
        assert!(!none.has_teams);
        assert!(!none.rtl);
    }

    #[test]
    fn whispers_text_once_running_or_done_sets_the_direction_and_carries_its_state() {
        use crate::data::VoiceData;
        let seg = |text: &str, low| SegmentData {
            text: text.into(),
            low,
            t0_ms: 1_200,
        };
        let voice = |state: &'static str| VoiceData {
            key: "0-a".into(),
            url: "https://x.example/v1/objects/0-a/views/audio".into(),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: state,
            whisper: vec![seg("مرحبا بكم", false), seg("maybe", true)],
            stt_warn: true,
            stt_progress: 40,
            stt_error: "Transcription failed.".into(),
            stt_engine: "whisper",
            stt_phase: "",
            stt_note: String::new(),
            teams: vec![seg("Hello there.", false)],
            can_transcribe: true,
        };
        for state in ["running", "done"] {
            let v = voice_item(voice(state));
            assert!(v.rtl, "{state}: Whisper's Arabic text is shown");
            assert_eq!(v.stt_state, state);
            let drawn = format!("{:?}", v.whisper_text);
            assert!(drawn.contains("مرحبا بكم"), "{drawn}");
        }
        for state in ["none", "queued", "failed"] {
            assert!(
                !voice_item(voice(state)).rtl,
                "{state}: Teams' text is shown"
            );
        }
        let v = voice_item(voice("failed"));
        assert!(v.stt_warn);
        assert_eq!(v.stt_progress, 40);
        assert_eq!(v.stt_error, "Transcription failed.");
    }

    #[test]
    fn every_reader_reaches_the_model_with_a_full_name() {
        let names: Vec<String> = [
            "Reader One",
            "Reader Two",
            "Reader Three",
            "Reader Four",
            "Reader Five",
        ]
        .iter()
        .map(|n| n.to_string())
        .collect();
        let r = readers(&names);
        let got: Vec<String> = r.iter().map(|x| x.name.to_string()).collect();
        assert_eq!(got, names, "every one of the five is there");
        let initials: Vec<String> = r.iter().map(|x| x.initials.to_string()).collect();
        assert_eq!(initials, ["RO", "RT", "RT", "RF", "RF"]);
        assert!(readers(&[]).is_empty(), "a 1:1 chat names nobody");
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::anchor_row;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_row_at_the_top_of_the_view_is_kept_with_its_offset() {
        let rows = ids(&["o1", "o2", "a", "b", "c"]);
        assert_eq!(anchor_row("b", true, &rows, 2), (3, true));
    }

    #[test]
    fn without_a_tracked_row_the_first_row_is_kept() {
        let rows = ids(&["o1", "o2", "a", "b"]);
        assert_eq!(anchor_row("", true, &rows, 2), (2, false));
        assert_eq!(anchor_row("gone", true, &rows, 2), (2, false));
    }

    #[test]
    fn a_row_recorded_before_a_jump_is_not_trusted() {
        let rows = ids(&["o1", "a", "b"]);
        assert_eq!(anchor_row("b", false, &rows, 1), (1, false));
    }
}
