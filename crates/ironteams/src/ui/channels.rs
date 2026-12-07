//! UI-thread side of the channel Posts tab and of Adaptive Cards: fills the `ChannelStore` global
//! and turns card rows into Slint rows (plan 8.4, 8.8).

use super::{UiHandle, img, model, model_sync, msg, post_blocks, rgb, row_fingerprint, styled};
use crate::lists_data::{
    CardCellData, CardInputData, CardRowData, PostData, PostThreadData, ReplierData,
};
use crate::{
    AppWindow, CardButton, CardCell, CardChoice, CardRow, ChannelStore, Msg, PostAuthor, PostItem,
    Replier,
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    /// The Posts tab's model and the print of each card in it (`model_sync`).
    static POSTS: RefCell<Option<model_sync::Synced<PostItem>>> =
        const { RefCell::new(None) };
    /// The thread panel's replies, their prints, and the print of the post above them.
    static THREAD: RefCell<Option<(model_sync::Synced<Msg>, u64)>> =
        const { RefCell::new(None) };
}

fn cell(c: CardCellData) -> CardCell {
    let (image, has_img) = img(&c.pixels);
    let (image_dark, has_img_dark) = img(&c.pixels_dark);
    CardCell {
        plain: c.text.clone().into(),
        text: styled(&c.text),
        stretch: c.stretch,
        size: c.size,
        bold: c.bold,
        tone: c.tone.into(),
        img: image,
        has_img,
        img_dark: image_dark,
        has_img_dark,
        img_size: if c.image_px > 0.0 { c.image_px } else { 40.0 },
    }
}

/// Slint rows for a card (empty when the message has none).
pub(super) fn card_rows(rows: Vec<CardRowData>) -> ModelRc<CardRow> {
    model(
        rows.into_iter()
            .map(|r| {
                let (image, has_img) = img(&r.pixels);
                let input = r.input.unwrap_or(CardInputData {
                    id: String::new(),
                    placeholder: String::new(),
                    value: String::new(),
                    multi: false,
                    multiline: false,
                    choices: Vec::new(),
                });
                CardRow {
                    kind: r.kind.into(),
                    plain: r.text.clone().into(),
                    text: styled(&r.text),
                    label: r.label.into(),
                    size: r.size,
                    bold: r.bold,
                    subtle: r.subtle,
                    tone: r.tone.into(),
                    band: r.band.into(),
                    cells: model(r.cells.into_iter().map(cell).collect()),
                    buttons: model(
                        r.buttons
                            .into_iter()
                            .map(|(title, url, act)| CardButton {
                                title: title.into(),
                                url: url.into(),
                                act,
                            })
                            .collect(),
                    ),
                    img: image,
                    has_img,
                    img_w: r.image_w,
                    img_h: r.image_h,
                    input_id: input.id.into(),
                    placeholder: input.placeholder.into(),
                    value: input.value.into(),
                    multi: input.multi,
                    multiline: input.multiline,
                    choices: model(
                        input
                            .choices
                            .into_iter()
                            .map(|c| CardChoice {
                                title: c.title.into(),
                                on: c.on,
                            })
                            .collect(),
                    ),
                }
            })
            .collect(),
    )
}

fn replier(r: ReplierData) -> Replier {
    let (avatar, has_avatar) = img(&r.avatar);
    Replier {
        name: r.name.into(),
        initials: r.initials.into(),
        color: rgb(r.color),
        avatar,
        has_avatar,
    }
}

fn post(p: PostData) -> PostItem {
    let blocks = post_blocks(&p.post.post_blocks);
    let mut post = msg(p.post);
    post.blocks = blocks;
    PostItem {
        post,
        day: p.day.into(),
        reply_count: p.reply_count,
        repliers: model(p.repliers.into_iter().map(replier).collect()),
        following: p.following,
    }
}

impl UiHandle {
    fn channel_store(&self, f: impl FnOnce(ChannelStore<'_>) + Send + 'static) {
        self.run(move |w: AppWindow| f(w.global::<ChannelStore>()));
    }

    /// The post cards of the open channel. `anchor`: older posts were added above, and the card
    /// at that index (the one that was first) stays where it was.
    ///
    /// The cards are patched into the model the list already has (`model_sync`): a new model each
    /// time made the list build every card again and jump, for every avatar or reply count.
    pub fn posts(&self, posts: Vec<PostData>, newest_top: bool, anchor: Option<usize>) {
        self.channel_store(move |s| {
            let rows = posts
                .into_iter()
                .map(|p| ((p.post.id.clone(), row_fingerprint::of_post(&p)), p))
                .collect();
            POSTS.with(|cell| {
                let mut cell = cell.borrow_mut();
                let (m, prints) =
                    cell.get_or_insert_with(|| (Rc::new(VecModel::default()), vec![]));
                // The model shown is another (a test, or the store's default): start from it empty.
                if !model_sync::is_shown(&s.get_posts(), m) {
                    m.set_vec(vec![]);
                    prints.clear();
                    s.set_posts(ModelRc::from(m.clone()));
                }
                model_sync::patch(m, prints, rows, post);
            });
            s.set_newest_top(newest_top);
            s.set_active(true);
            if let Some(i) = anchor {
                s.set_anchor_index(i as i32);
                s.set_anchor_tick(s.get_anchor_tick() + 1);
            }
        });
    }

    /// The Posts tab's author filter: `filter` is "" (all posts), "me" or a person's MRI, whose
    /// name is `name`; `authors` are the people (MRI and name) whose posts are loaded.
    pub fn post_filter(&self, filter: String, name: String, authors: Vec<(String, String)>) {
        self.channel_store(move |s| {
            s.set_author_filter(filter.into());
            s.set_author_filter_name(name.into());
            // Every render sends the list: an open menu keeps its rows when nothing changed.
            let shown: Vec<(String, String)> = s
                .get_authors()
                .iter()
                .map(|a| (a.mri.to_string(), a.name.to_string()))
                .collect();
            if shown != authors {
                s.set_authors(model(
                    authors
                        .into_iter()
                        .map(|(mri, name)| PostAuthor {
                            mri: mri.into(),
                            name: name.into(),
                        })
                        .collect(),
                ));
            }
        });
    }

    /// The thread open in the panel (the panel shows it while its id is the open one). Every
    /// render of the channel sends it: the post is written only when it changed and the replies
    /// are patched (`model_sync`), so the panel's rows are not built again under the reader.
    pub fn post_thread(&self, t: PostThreadData) {
        self.channel_store(move |s| {
            let print = row_fingerprint::of(&t.post);
            let rows = t
                .replies
                .into_iter()
                .map(|r| ((r.id.clone(), row_fingerprint::of(&r)), r))
                .collect();
            THREAD.with(|cell| {
                let mut cell = cell.borrow_mut();
                let ((m, prints), post_print) =
                    cell.get_or_insert_with(|| ((Rc::new(VecModel::default()), vec![]), u64::MAX));
                if *post_print != print || s.get_thread_post().id != t.post.id.as_str() {
                    *post_print = print;
                    s.set_thread_post(msg(t.post));
                }
                if !model_sync::is_shown(&s.get_thread_replies(), m) {
                    m.set_vec(vec![]);
                    prints.clear();
                    s.set_thread_replies(ModelRc::from(m.clone()));
                }
                model_sync::patch(m, prints, rows, msg);
            });
        });
    }

    /// The open conversation shows no post cards (a chat, or a thread).
    pub fn posts_inactive(&self) {
        // A landing sent for a list that was never built is not pending for a later one.
        self.channel_store(|s| {
            s.set_active(false);
            s.set_landed_tick(s.get_land_tick());
        });
    }

    /// A jump landed on the card at `index` of the posts just pushed ("Jump to first"): the list
    /// scrolls to it (`land-index`, `land-tick`).
    pub fn posts_land(&self, index: usize) {
        self.channel_store(move |s| {
            s.set_land_index(index as i32);
            s.set_land_tick(s.get_land_tick() + 1);
        });
    }
}
