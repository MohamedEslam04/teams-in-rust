//! Pictures of a channel's Posts tab, for a human reviewing the design without running the app:
//! the real window drawn by Slint's software renderer and saved as PNG files, in the dark and the
//! light theme. Run by .github/workflows/ui-shots.yml (the `settings-shots` artifact). By hand:
//! `IRONTEAMS_SHOTS_DIR=/tmp/shots cargo test -p ironteams --bin ironteams -- --ignored --exact ui_tests::channel_shots::channel_screens_to_png`.
//!
//! Files: `<theme>-<screen>[-<width>].png` for `posts`, `posts-empty-filter`, `posts-filtered`,
//! `thread` (1440 and 1100 wide), `thread-mention` (the @ picker of the panel's composer) and
//! `posts-filter-menu` (the author filter's menu). The window is 1440x900 unless the name says.
//!
//! Like `theme_shots`, nothing goes through the engine: the models are filled by hand with fixed
//! text and times, so the pictures do not depend on the day, the machine or the network.

use super::settings::{Home, env};
use super::settings_shots::{ShotPlatform, settle, shoot};
use super::theme_shots::{color, message};
use super::*;
use crate::ui::settings::install;
use crate::{
    ChannelRow, ChannelStore, PeopleStore, PersonItem, PostAuthor, PostItem, ReactionItem, Replier,
    SettingsStore, TeamRow,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::{Image, PhysicalSize, Rgb8Pixel};

const W: u32 = 1440;
const H: u32 = 900;
const CHANNEL: &str = "19:tech@thread.tacv2";
const AHMED: &str = "8:orgid:00000000-0000-0000-0000-000000000001";

const PR: &str = "https://github.com/Velents-Technologies-UG/velentsAgents/pull/1333";
const ISSUE: &str = "https://linear.app/velents/issue/CPS-1234/migrate-the-notification-worker-to-the-new-queue-and-drop-the-legacy-retry-table";

fn link(url: &str) -> String {
    format!(r#"<a href="{url}">{url}</a>"#)
}

fn replier(name: &str) -> Replier {
    Replier {
        name: name.into(),
        initials: crate::data::initials(name).into(),
        color: color(name),
        avatar: Image::default(),
        has_avatar: false,
    }
}

fn like(count: i32, mine: bool) -> ReactionItem {
    ReactionItem {
        key: "like".into(),
        emoji: "👍".into(),
        name: "Like".into(),
        count,
        mine,
        names: "You, Sara Hassan".into(),
        people: ModelRc::default(),
    }
}

fn post(id: &str, sender: &str, mine: bool, time: &str, html: &str) -> PostItem {
    PostItem {
        post: message(id, sender, mine, time, html),
        ..Default::default()
    }
}

/// The replies a card summarises: how many, and who (the newest writer first).
fn replies(count: i32, who: &[&str]) -> (i32, ModelRc<Replier>) {
    let people = who.iter().map(|n| replier(n)).collect::<Vec<_>>();
    (count, ModelRc::new(VecModel::from(people)))
}

fn posts() -> Vec<PostItem> {
    let mention = r#"<p>Hi <span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Mohamed Eslam</span>, can you look at the failing deploy check before the standup?</p>"#;
    let queue = format!(
        "<p>The ticket for the queue migration is here, with the plan and the rollback steps: {}</p>",
        link(ISSUE)
    );
    let (c1, r1) = replies(3, &["Sara Hassan", "Omar Khaled", "Mona Said"]);
    let (c2, r2) = replies(2, &["Ahmed Ali", "Omar Khaled"]);
    let (c4, r4) = replies(1, &["Sara Hassan"]);
    let mut v = vec![
        PostItem {
            day: "Tuesday, March 11".into(),
            reply_count: c1,
            repliers: r1,
            ..post(
                "p1",
                "Ahmed Ali",
                false,
                "16:20",
                &format!("<p>Review please: {}</p>", link(PR)),
            )
        },
        PostItem {
            day: "Wednesday, March 12".into(),
            reply_count: c2,
            repliers: r2,
            ..post("p2", "Sara Hassan", false, "09:05", &queue)
        },
        post("p3", "Omar Khaled", false, "09:40", mention),
        PostItem {
            reply_count: c4,
            repliers: r4,
            ..post(
                "p4",
                "Me",
                true,
                "10:12",
                "<p>Thanks all. I will merge the queue change after lunch, and keep the old table for a week.</p>",
            )
        },
    ];
    v[2].post.mentions_me = true;
    v[3].post.reactions = ModelRc::new(VecModel::from(vec![like(2, true)]));
    v
}

fn by_author(posts: Vec<PostItem>, name: &str) -> Vec<PostItem> {
    posts
        .into_iter()
        .filter(|p| p.post.sender == name)
        .collect()
}

fn people() -> Vec<PostAuthor> {
    [
        (AHMED, "Ahmed Ali"),
        (
            "8:orgid:00000000-0000-0000-0000-000000000003",
            "Sara Hassan",
        ),
        (
            "8:orgid:00000000-0000-0000-0000-000000000004",
            "Omar Khaled",
        ),
    ]
    .into_iter()
    .map(|(mri, name)| PostAuthor {
        mri: mri.into(),
        name: name.into(),
    })
    .collect()
}

fn thread_replies() -> Vec<Msg> {
    let mention = r#"<p><span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Mahmod Harby</span> could you check the retry table before we drop it?</p>"#;
    let mut v = vec![
        message(
            "r1",
            "Sara Hassan",
            false,
            "09:20",
            "<p>ثانية لو دة الابديت ف امسح الفنكشن احسن</p>",
        ),
        message(
            "r2",
            "Omar Khaled",
            false,
            "09:31",
            &format!(
                "<p>{}</p>",
                link(
                    "https://github.com/Velents-Technologies-UG/velentsAgents/pull/1333/files#diff-3f9a0c1d6b7e2a54c8d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6"
                )
            ),
        ),
        message(
            "r3",
            "Me",
            true,
            "09:44",
            "<p>Looks fine to me, I only renamed the worker.</p>",
        ),
        message("r4", "Ahmed Ali", false, "10:02", mention),
    ];
    v[0].rtl = true;
    v[1].reactions = ModelRc::new(VecModel::from(vec![like(1, false)]));
    v
}

fn mention_people() -> Vec<PersonItem> {
    [
        ("Mahmod Harby", "Backend"),
        ("Mariam Fathy", "Design"),
        ("Mazen Tarek", "Product"),
        ("Marwa Adel", "QA"),
    ]
    .into_iter()
    .map(|(name, subtitle)| PersonItem {
        id: name.into(),
        name: name.into(),
        subtitle: subtitle.into(),
        initials: crate::data::initials(name).into(),
        color: color(name),
        kind: "person".into(),
        ..Default::default()
    })
    .collect()
}

/// The channel open in the Teams view with its Posts tab; `posts` are the cards.
fn open_channel(app: &AppWindow, posts: Vec<PostItem>) {
    app.set_view("teams".into());
    app.set_synced(true);
    app.set_connected(true);
    let channel = |id: &str, name: &str, unread: bool| ChannelRow {
        id: id.into(),
        name: name.into(),
        unread,
        hidden: false,
        private: false,
    };
    app.set_teams(ModelRc::new(VecModel::from(vec![
        TeamRow {
            id: "t1".into(),
            name: "Contoso Ltd.".into(),
            initials: "CL".into(),
            color: color("Contoso Ltd."),
            avatar: Image::default(),
            has_avatar: false,
            expanded: true,
            channels: ModelRc::new(VecModel::from(vec![
                channel("g1", "General", false),
                channel(CHANNEL, "tech only", true),
                channel("g3", "Announcements", false),
            ])),
            ..Default::default()
        },
        TeamRow {
            id: "t2".into(),
            name: "Design Crit".into(),
            initials: "DC".into(),
            color: color("Design Crit"),
            avatar: Image::default(),
            has_avatar: false,
            expanded: false,
            channels: ModelRc::default(),
            ..Default::default()
        },
    ])));
    app.set_current_id(CHANNEL.into());
    app.set_current_title("Contoso Ltd. › tech only".into());
    app.set_current_initials("CL".into());
    app.set_current_color(color("Contoso Ltd."));
    app.set_current_kind("channel".into());
    app.set_current_is_channel(true);
    let cs = app.global::<ChannelStore>();
    cs.set_posts(ModelRc::new(VecModel::from(posts)));
    cs.set_authors(ModelRc::new(VecModel::from(people())));
    cs.set_author_filter("".into());
    cs.set_author_filter_name("".into());
    cs.set_active(true);
    close_thread(app);
}

fn close_thread(app: &AppWindow) {
    let cs = app.global::<ChannelStore>();
    cs.set_thread_id("".into());
    cs.set_thread_text("".into());
    app.global::<PeopleStore>()
        .set_mention_items(ModelRc::default());
}

/// The thread of the post "p2" open beside the posts, with its replies.
fn open_thread(app: &AppWindow) {
    let cs = app.global::<ChannelStore>();
    cs.set_thread_post(posts().swap_remove(1).post);
    cs.set_thread_replies(ModelRc::new(VecModel::from(thread_replies())));
    cs.set_thread_id("p2".into());
}

/// Draws the window without keeping the picture: Slint makes what an `if` or a timer adds (the
/// thread panel, which slides in after a timer) when it first draws it.
fn warm_up(window: &MinimalSoftwareWindow, w: u32, h: u32) {
    window.set_size(PhysicalSize::new(w, h));
    let mut buf = vec![Rgb8Pixel::default(); (w * h) as usize];
    window.request_redraw();
    window.draw_if_needed(|r| {
        r.render(&mut buf, w as usize);
    });
}

/// The text box of the thread panel's composer.
fn thread_input(app: &AppWindow) -> ElementHandle {
    let panel = ElementHandle::find_by_element_type_name(app, "ThreadPanel")
        .next()
        .expect("the thread panel");
    let left = panel.absolute_position().x;
    ElementHandle::find_by_element_id(app, "Composer::composer-input")
        .find(|e| e.absolute_position().x >= left)
        .expect("the panel's composer")
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-shots.yml"]
fn channel_screens_to_png() {
    let dir = std::path::PathBuf::from(
        std::env::var_os("IRONTEAMS_SHOTS_DIR").expect("set IRONTEAMS_SHOTS_DIR to a directory"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        !PLATFORM_SET.replace(true),
        "draw the pictures on a thread of their own"
    );
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(ShotPlatform(window.clone()))).unwrap();
    window.set_size(PhysicalSize::new(W, H));

    let home = Home::new("channel-shots");
    let log = Log::default();
    let tokens = Arc::new(session::MemoryStore::default());
    let app = AppWindow::new().unwrap();
    crate::ui::install_local(&app);
    crate::composer::wire(&app);
    app.set_login_state("ready".into());
    app.set_me_initials("ME".into());
    install(&app, None, env(&home, &log, tokens));
    app.show().unwrap();
    crate::language::apply(&appearance::GeneralPrefs {
        language: Some("en".into()),
        ..Default::default()
    });
    let settings = app.global::<SettingsStore>();
    let shot = |name: &str, w: u32, h: u32| {
        warm_up(&window, w, h);
        settle();
        warm_up(&window, w, h);
        shoot(&window, w, h, false, &dir.join(format!("{name}.png")));
    };

    for theme in ["dark", "light"] {
        // Applying the look also sets the colour mentions are drawn in, so the posts below are
        // made after it.
        settings.invoke_command("theme".into(), theme.into());
        assert_eq!(app.global::<crate::Theme>().get_dark(), theme == "dark");
        let cs = app.global::<ChannelStore>();

        open_channel(&app, posts());
        shot(&format!("{theme}-posts"), W, H);

        // The filter on one author, and on one with no post loaded.
        cs.set_author_filter(AHMED.into());
        cs.set_author_filter_name("Ahmed Ali".into());
        cs.set_posts(ModelRc::new(VecModel::from(by_author(
            posts(),
            "Ahmed Ali",
        ))));
        shot(&format!("{theme}-posts-filtered"), W, H);
        cs.set_posts(ModelRc::default());
        shot(&format!("{theme}-posts-empty-filter"), W, H);

        // The thread beside the posts, wide and narrow.
        open_channel(&app, posts());
        open_thread(&app);
        shot(&format!("{theme}-thread-{W}"), W, H);
        shot(&format!("{theme}-thread-1100"), 1100, 800);

        // "@ma" typed in the panel's composer: the picker of the channel's people opens above it.
        warm_up(&window, W, H);
        app.global::<PeopleStore>()
            .set_mention_items(ModelRc::new(VecModel::from(mention_people())));
        app.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        let input = thread_input(&app);
        input.mock_single_click(PointerEventButton::Left);
        type_text(&app, "@ma");
        shot(&format!("{theme}-thread-mention"), W, H);

        // The author filter's menu, opened by clicking its chip.
        open_channel(&app, posts());
        warm_up(&window, W, H);
        settle();
        ElementHandle::find_by_accessible_label(&app, "Filter posts")
            .next()
            .expect("the filter chip")
            .mock_single_click(PointerEventButton::Left);
        shot(&format!("{theme}-posts-filter-menu"), W, H);
        key(&app, Key::Escape, true);
        key(&app, Key::Escape, false);
        settle();
    }
}
