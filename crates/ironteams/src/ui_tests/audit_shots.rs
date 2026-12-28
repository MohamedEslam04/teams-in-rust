//! Pictures of every screen the fake data can reach, for the UI audit (docs/ui-audit-2026-12-03.md):
//! the real window drawn by Slint's software renderer and saved as PNG files. Run by
//! .github/workflows/ui-shots.yml (the `audit-shots` artifact). By hand:
//! `IRONTEAMS_SHOTS_DIR=/tmp/shots cargo test -p ironteams --bin ironteams -- --ignored --exact ui_tests::audit_shots::all_screens_to_png`.
//!
//! Each scene is drawn at 900x600, 1280x800 and 1920x1080 in English, and the main and call
//! scenes again at 1280x800 in Arabic (right to left). Files: `<area>-<scene>-<w>x<h>[-ar].png`,
//! area `login`, `main`, `dlg` (dialogs, menus, pages other than chat) or `call`. The names, titles
//! and emails are long on purpose (40+ characters, Arabic too), to show where text is cut.
//!
//! `IRONTEAMS_SHOTS_ONLY=<prefix>` draws only the scenes whose name starts with the prefix.
//!
//! A scene that panics (a label that changed, a missing element) is written to `failures.txt` and
//! the others go on: the run is for pictures, not a check.

use super::settings::{Home, env};
use super::settings_shots::{ShotPlatform, settle, shoot};
use super::theme_shots::{color, message};
use super::*;
use crate::backend::{Ctx, DEFAULT_PREFS, build};
use crate::ui::settings::install;
use crate::{
    ActivityRow, AppCard, AppNav, AppRow, AppsStore, CalForm, CalStore, CallAbsent, CallCaption,
    CallChatStore, CallFound, CallHealthRow, CallHealthStore, CallHistoryItem, CallPerson,
    CallStore, CallsPageStore, ChannelRow, ChannelStore, ChatHeaderStore, ChatRow, DirectCallStore,
    DriveRow, DriveStore, FlowRow, FlowTemplateRow, FlowsStore, MeetingAppRow, MeetingAppsStore,
    MeetingOptionsStore, MessageToastStore, PaletteStore, PeopleStore, PersonItem, PostItem,
    SettingsStore, TeamRow, TeamsStore, ToastCard, TopBarStore, VideoFxStore,
};
use serde_json::json;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::{Image, PhysicalSize, Rgb8Pixel};
use std::panic::{AssertUnwindSafe, catch_unwind};

const SIZES: [(u32, u32); 3] = [(900, 600), (1280, 800), (1920, 1080)];
const HOUR: i64 = 3_600_000;

// Long on purpose: names, titles and emails that must elide or wrap, never overflow.
const LONG_NAME: &str = "Alexandria Konstantinopoulou-Vandersteenhoven (Contractor)";
const LONG_EMAIL: &str =
    "alexandria.konstantinopoulou-vandersteenhoven@contoso-engineering.onmicrosoft.com";
const LONG_GROUP: &str = "Quarterly Infrastructure Migration Working Group - EMEA and APAC";
const LONG_MEETING: &str =
    "Weekly cross-team sync on the payments platform migration, rollback plan and on-call handover";
const AR_NAME: &str = "محمد عبد الرحمن إسماعيل الشربيني من فريق الهندسة";
const AR_GROUP: &str = "مجموعة عمل ترحيل البنية التحتية الفصلية لفرق الشرق الأوسط";
const LONG_PREVIEW: &str = "Ahmed: can you please review the cache invalidation PR before the release branch is cut tonight, it blocks three other teams";

/// What a scene's setup gets: the window, its size and whether the scene runs in Arabic.
pub(super) struct S<'a> {
    pub(super) app: &'a AppWindow,
    pub(super) win: &'a MinimalSoftwareWindow,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) ar: bool,
}

/// Draws without keeping the picture: Slint makes what an `if` or a timer adds when it first
/// draws it.
pub(super) fn warm(win: &MinimalSoftwareWindow, w: u32, h: u32) {
    win.set_size(PhysicalSize::new(w, h));
    let mut buf = vec![Rgb8Pixel::default(); (w * h) as usize];
    win.request_redraw();
    win.draw_if_needed(|r| {
        r.render(&mut buf, w as usize);
    });
}

pub(super) fn warm_settle(s: &S) {
    warm(s.win, s.w, s.h);
    settle();
    warm(s.win, s.w, s.h);
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn strings(v: &[&str]) -> ModelRc<SharedString> {
    model(v.iter().map(|s| SharedString::from(*s)).collect())
}

fn initials(name: &str) -> SharedString {
    crate::data::initials(name).into()
}

fn chat(id: &str, title: &str, kind: &str, preview: &str, time: &str) -> ChatRow {
    ChatRow {
        id: id.into(),
        title: title.into(),
        preview: preview.into(),
        time: time.into(),
        initials: initials(title),
        color: color(title),
        section: "chats".into(),
        kind: kind.into(),
        group: kind == "group",
        rtl_title: title.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)),
        rtl_preview: preview
            .chars()
            .any(|c| ('\u{600}'..='\u{6ff}').contains(&c)),
        ..Default::default()
    }
}

fn chats() -> Vec<ChatRow> {
    vec![
        ChatRow {
            unread: true,
            mention: true,
            ..chat("c1", LONG_GROUP, "group", LONG_PREVIEW, "09:40")
        },
        ChatRow {
            presence: "Available".into(),
            ..chat(
                "c2",
                LONG_NAME,
                "chat",
                "Great, thanks! See you at the demo tomorrow morning.",
                "Tue",
            )
        },
        ChatRow {
            unread: true,
            ..chat(
                "c3",
                AR_NAME,
                "chat",
                "تمام، هبعتلك الملف بعد الاجتماع على طول",
                "Mon",
            )
        },
        chat(
            "c4",
            AR_GROUP,
            "group",
            "منى: التصميمات الجديدة اترفعت على الدرايف",
            "Mar 7",
        ),
        ChatRow {
            draft: true,
            ..chat(
                "c5",
                LONG_MEETING,
                "meeting",
                "Draft: I will share the slides after",
                "Mar 6",
            )
        },
        ChatRow {
            muted: true,
            ..chat("c6", "Sara Hassan", "chat", "You: ok", "Mar 5")
        },
        chat(
            "c7",
            "Omar Khaled",
            "chat",
            "You: see you at the demo",
            "Mar 4",
        ),
        chat(
            "c8",
            "Design Crit",
            "group",
            "Mona: new mockups are up",
            "Mar 3",
        ),
    ]
}

fn messages() -> Vec<Msg> {
    let mention = r#"<p>Hi <span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Karim Nabil</span>, can you review the cache PR today?</p>"#;
    let long_link = "<p>The plan: <a href=\"https://contoso.sharepoint.com/sites/engineering/Shared%20Documents/Infrastructure/Migration/2026-Q4/rollback-plan-and-on-call-handover-final-v7.docx\">https://contoso.sharepoint.com/sites/engineering/Shared%20Documents/Infrastructure/Migration/2026-Q4/rollback-plan-and-on-call-handover-final-v7.docx</a></p>";
    let mut v = vec![
        Msg {
            day: "Wednesday, March 12".into(),
            ..message(
                "m1",
                LONG_NAME,
                false,
                "09:15",
                "<p>Morning all, the build is green again.</p>",
            )
        },
        Msg {
            mentions_me: true,
            ..message("m2", "Ahmed Ali", false, "09:40", mention)
        },
        message(
            "m3",
            AR_NAME,
            false,
            "09:41",
            "<p>صباح الخير، الملف جاهز للمراجعة ومحتاج موافقة قبل الساعة خمسة</p>",
        ),
        Msg {
            reactions: model(vec![crate::ReactionItem {
                key: "like".into(),
                emoji: "👍".into(),
                name: "Like".into(),
                count: 2,
                mine: true,
                names: "You, Sara Hassan".into(),
                people: ModelRc::default(),
            }]),
            ..message(
                "m4",
                "Me",
                true,
                "09:42",
                "<p>On it, thanks for the ping.</p>",
            )
        },
        message("m5", "Sara Hassan", false, "09:52", long_link),
        message(
            "m6",
            "Me",
            true,
            "09:53",
            "<p>Supercalifragilisticexpialidocious_identifier_without_any_spaces_that_must_wrap_somewhere_in_the_bubble_or_be_cut_cleanly</p>",
        ),
    ];
    v[2].rtl = true;
    v
}

/// A message whose ticket ids of the prefix `AGH` (workspace `acme`) are links, made the way the
/// app makes a body (`backend::msg_memo::parse`).
fn ticket_message(id: &str, sender: &str, mine: bool, time: &str, html: &str) -> Msg {
    let mut tickets = render::TicketMap::default();
    tickets.learn("AGH", "acme");
    let mut rich = render::parse_teams_html(html);
    render::linkify(&mut rich);
    render::linkify_tickets(&mut rich, &tickets);
    let r = crate::markdown::render_blocks(&rich);
    Msg {
        body: slint::StyledText::from_markdown(&r.markdown)
            .unwrap_or_else(|_| slint::StyledText::from_plain_text(&r.plain)),
        plain: r.plain.into(),
        ..message(id, sender, mine, time, html)
    }
}

/// The open chat with one message of mine: Arabic words over a picture narrower than them.
pub(super) fn words_over_a_picture(app: &AppWindow) {
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(160, 240);
    px.make_mut_slice()
        .fill(slint::Rgba8Pixel::new(90, 110, 190, 255));
    let picture = crate::ImageItem {
        url: "https://pics.invalid/note.png".into(),
        img: slint::Image::from_rgba8(px),
        loaded: true,
        w: 160.,
        h: 240.,
        ..Default::default()
    };
    let words = "<p>الـ note نزلت على test</p><p>بتظهر تحت Agent instructions و Knowledge لما تختار Read and change، فاضل تجرب Edit على مفتاح شغال معاه Read and change عشان كل اللي على test معمولهم revoke</p>";
    app.set_messages(model(vec![Msg {
        rtl: true,
        images: model(vec![picture]),
        grid_w: 160.,
        grid_h: 240.,
        ..message("m1", "Sara Hassan", true, "10:23", words)
    }]));
}

pub(super) fn open_chat(app: &AppWindow) {
    app.set_view("chat".into());
    app.set_synced(true);
    app.set_connected(true);
    app.set_chats_main(model(chats()));
    app.set_current_id("c1".into());
    app.set_current_title(LONG_GROUP.into());
    app.set_current_initials("QI".into());
    app.set_current_color(color(LONG_GROUP));
    app.set_current_kind("group".into());
    app.set_messages(model(messages()));
}

fn person(name: &str) -> PersonItem {
    PersonItem {
        id: name.into(),
        name: name.into(),
        subtitle: LONG_EMAIL.into(),
        initials: initials(name),
        color: color(name),
        kind: "person".into(),
        presence: "Available".into(),
        ..Default::default()
    }
}

fn people_items() -> Vec<PersonItem> {
    vec![
        person(LONG_NAME),
        person(AR_NAME),
        person("Sara Hassan"),
        person("Omar Khaled"),
        person("Mona Said"),
    ]
}

fn post(id: &str, sender: &str, time: &str, html: &str) -> PostItem {
    PostItem {
        post: message(id, sender, false, time, html),
        ..Default::default()
    }
}

fn open_teams(app: &AppWindow) {
    app.set_view("teams".into());
    app.set_synced(true);
    app.set_connected(true);
    let ch = |id: &str, name: &str, unread: bool, private: bool| ChannelRow {
        id: id.into(),
        name: name.into(),
        unread,
        hidden: false,
        private,
    };
    let team = |id: &str, name: &str, expanded: bool, channels: Vec<ChannelRow>| TeamRow {
        id: id.into(),
        name: name.into(),
        initials: initials(name),
        color: color(name),
        avatar: Image::default(),
        has_avatar: false,
        expanded,
        channels: model(channels),
        ..Default::default()
    };
    app.set_teams(model(vec![
        team(
            "t1",
            "Contoso Engineering Platform and Developer Experience Guild",
            true,
            vec![
                ch("g1", "General", false, false),
                ch(
                    "g2",
                    "incident-response-and-postmortems-for-the-payments-platform",
                    true,
                    true,
                ),
                ch("g3", "Announcements", false, false),
                ch("g4", "قناة النقاشات العامة للفريق", true, false),
            ],
        ),
        team("t2", AR_GROUP, false, vec![]),
        team("t3", "Design Crit", false, vec![]),
    ]));
    let channel = "g2";
    app.set_current_id(channel.into());
    app.set_current_title(
        "Contoso Engineering Platform and Developer Experience Guild › incident-response-and-postmortems-for-the-payments-platform".into(),
    );
    app.set_current_initials("CE".into());
    app.set_current_color(color("Contoso"));
    app.set_current_kind("channel".into());
    app.set_current_is_channel(true);
    let cs = app.global::<ChannelStore>();
    let mut posts = vec![
        PostItem {
            day: "Tuesday, March 11".into(),
            ..post(
                "p1",
                LONG_NAME,
                "16:20",
                "<p>Postmortem draft for the outage of March 10 is ready for review. Please add your timeline entries before Friday.</p>",
            )
        },
        post(
            "p2",
            AR_NAME,
            "09:05",
            "<p>تم تحديث خطة الرجوع للنسخة السابقة، برجاء المراجعة</p>",
        ),
        post("p3", "Omar Khaled", "09:40", "<p>Short one.</p>"),
    ];
    posts[1].post.rtl = true;
    cs.set_posts(model(posts));
    cs.set_author_filter("".into());
    cs.set_author_filter_name("".into());
    cs.set_active(true);
    cs.set_thread_id("".into());
}

fn calendar(app: &AppWindow, view: ::calendar::View) {
    calendar_with(app, view, true);
}

/// The calendar page, with the day's events or, for the empty state, with none.
fn calendar_with(app: &AppWindow, view: ::calendar::View, with_events: bool) {
    let day = ::calendar::Date::new(2026, 11, 18);
    let at = |h: &str| json!({"dateTime": format!("2026-11-18T{h}:00.0000000"), "timeZone": "UTC"});
    let ev = |id: &str, from: &str, to: &str| json!({"id": id, "subject": id, "start": at(from), "end": at(to)});
    let events = if with_events {
        ::calendar::parse_events(&json!({ "value": [
            ev("Stand-up", "09:00", "09:15"),
            ev(LONG_MEETING, "10:00", "10:30"),
            ev("Overlapping review of the quarterly roadmap", "10:00", "11:00"),
            ev("اجتماع مراجعة خطة الربع القادم مع فريق المنتج", "12:30", "13:30"),
            ev("Sprint review", "15:00", "16:00"),
        ]}))
    } else {
        Vec::new()
    };
    let refs: Vec<&::calendar::Event> = events.iter().collect();
    let data = build(
        &refs,
        &Ctx {
            date: day,
            view,
            scale: 30,
            now_ms: day.midnight_ms() + 11 * HOUR,
            first_day: ::calendar::Weekday::Monday,
            mini_anchor: day,
            off: &|_| 0,
            prefs: &DEFAULT_PREFS,
        },
    );
    UiHandle::new(app.as_weak()).calendar(data);
    app.set_view("calendar".into());
}

fn call_person(name: &str) -> CallPerson {
    CallPerson {
        id: name.into(),
        name: name.into(),
        initials: initials(name),
        listed: true,
        role: "attendee".into(),
        ..Default::default()
    }
}

fn meeting_people() -> Vec<CallPerson> {
    vec![
        CallPerson {
            me: true,
            role: "organizer".into(),
            ..call_person("Karim Nabil")
        },
        CallPerson {
            speaking: true,
            badge: "External".into(),
            ..call_person(LONG_NAME)
        },
        CallPerson {
            muted: true,
            ..call_person(AR_NAME)
        },
        CallPerson {
            hand: true,
            ..call_person("Sara Hassan")
        },
        call_person("Omar Khaled"),
        CallPerson {
            role: "presenter".into(),
            ..call_person("Bo Ström")
        },
        call_person("Ada Lovelace"),
        CallPerson {
            reaction: "❤️".into(),
            reaction_name: "Heart".into(),
            ..call_person("Mona Said")
        },
        CallPerson {
            lobby: true,
            badge: "Guest".into(),
            ..call_person("Guest user with a very long display name from outside")
        },
    ]
}

fn meeting(app: &AppWindow) {
    let people = meeting_people();
    let in_call: Vec<CallPerson> = people.iter().filter(|p| !p.lobby).cloned().collect();
    let s = app.global::<CallStore>();
    s.set_kind("meeting".into());
    s.set_title(LONG_MEETING.into());
    s.set_my_name("Karim Nabil".into());
    s.set_my_initials("ME".into());
    s.set_timer("1:12:34".into());
    s.set_chat_id("c5".into());
    s.set_can_share(true);
    s.set_camera_available(true);
    s.set_can_camera(true);
    s.set_in_call(in_call.len() as i32);
    s.set_in_lobby(1);
    s.set_speaker_people(model(in_call));
    s.set_people(model(people));
    s.set_invited(model(vec![CallAbsent {
        id: "x1".into(),
        name: "Invited person with a really long name that does not fit".into(),
        initials: "IP".into(),
        status: "No response".into(),
        listed: true,
        ..Default::default()
    }]));
    s.set_chat_people(model(vec![CallAbsent {
        id: "x2".into(),
        name: AR_NAME.into(),
        initials: "مع".into(),
        listed: true,
        ..Default::default()
    }]));
    s.set_can_admit(true);
    s.set_can_moderate(true);
    s.set_can_organize(true);
    s.set_hands_up(true);
    s.set_can_share_invite(true);
    s.set_recording(true);
    s.set_transcribing(true);
    s.set_mics(strings(&[
        "Default - Built-in Audio Analog Stereo (Family 17h/19h HD Audio Controller)",
        "Jabra Evolve2 85 Hands-Free headset microphone",
    ]));
    s.set_speakers(strings(&[
        "Default - Built-in Audio Analog Stereo (Family 17h/19h HD Audio Controller)",
        "HDMI / DisplayPort 2 Output (Navi 21/23 HDMI/DP Audio Controller)",
    ]));
    s.set_view_mode("gallery".into());
    s.set_phase("connected".into());
}

fn direct_call(app: &AppWindow) {
    let s = app.global::<CallStore>();
    s.set_kind("direct".into());
    s.set_title(LONG_NAME.into());
    s.set_my_name("Karim Nabil".into());
    s.set_my_initials("ME".into());
    s.set_timer("04:12".into());
    s.set_chat_id("c2".into());
    s.set_can_share(true);
    s.set_camera_available(true);
    s.set_can_camera(true);
    let people = vec![
        CallPerson {
            me: true,
            ..call_person("Karim Nabil")
        },
        CallPerson {
            speaking: true,
            ..call_person(LONG_NAME)
        },
    ];
    s.set_in_call(2);
    s.set_speaker_people(model(people.clone()));
    s.set_people(model(people));
    s.set_phase("connected".into());
}

/// Closes an open PopupWindow (a chat row's or the chat header's menu): Escape, then a press on
/// the top bar's empty edge outside any menu.
fn close_popups(app: &AppWindow) {
    for _ in 0..2 {
        key(app, Key::Escape, true);
        key(app, Key::Escape, false);
    }
    let at = LogicalPosition::new(
        app.window().size().width as f32 / 2. / app.window().scale_factor(),
        2.,
    );
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Left,
    });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: at,
        button: PointerEventButton::Left,
    });
    app.window().dispatch_event(WindowEvent::PointerExited);
}

/// Back to the chat view with nothing open over it.
/// Applies an appearance setting the way Settings does (`theme light`, `high-contrast on`).
fn look(app: &AppWindow, name: &str, value: &str) {
    app.global::<SettingsStore>()
        .invoke_command(name.into(), value.into());
}

pub(super) fn reset(app: &AppWindow) {
    close_popups(app);
    // The dark theme, without high contrast, unless a scene changed it.
    let theme = app.global::<crate::Theme>();
    if theme.get_high_contrast() {
        look(app, "high-contrast", "off");
    }
    if !theme.get_dark() {
        look(app, "theme", "dark");
    }
    app.set_login_error_kind("".into());
    app.set_login_browser_first(false);
    app.set_login_personal_account(false);
    app.set_login_personal_active(false);
    let s = app.global::<CallStore>();
    s.set_menu("".into());
    s.set_panel("".into());
    s.set_minimized(false);
    s.set_fullscreen(false);
    s.set_feedback_open(false);
    s.set_captions(false);
    s.set_sharing(false);
    s.set_has_content(false);
    s.set_presenter("".into());
    s.set_error("".into());
    s.set_notice("".into());
    s.set_ended("".into());
    s.set_held(false);
    s.set_held_name("".into());
    s.set_sound_off(false);
    s.set_other_device(false);
    s.set_breakout_room("".into());
    s.set_breakout_offer("".into());
    s.set_breakout_left("".into());
    s.set_control_mode("".into());
    s.set_recording(false);
    s.set_transcribing(false);
    s.set_view_mode("gallery".into());
    s.set_phase("".into());
    app.global::<VideoFxStore>().set_open(false);
    let cc = app.global::<CallChatStore>();
    cc.set_open(false);
    cc.set_toast_name("".into());
    cc.set_toast_text("".into());
    let hs = app.global::<CallHealthStore>();
    hs.set_unstable(false);
    let d = app.global::<DirectCallStore>();
    d.set_incoming_open(false);
    d.set_incoming_shown(true);
    d.set_incoming_waiting(false);
    d.set_incoming_status("".into());
    d.set_outgoing_open(false);
    let p = app.global::<PeopleStore>();
    p.set_card_open(false);
    p.set_profile_open(false);
    p.set_new_chat_open(false);
    p.set_participants_open(false);
    p.set_leave_confirm("".into());
    app.global::<ChatHeaderStore>()
        .set_remove_history("".into());
    app.global::<crate::ListStore>().set_dialog("".into());
    app.global::<crate::FindStore>().set_chat_tab("chat".into());
    app.set_filter("all".into());
    let st = app.global::<SettingsStore>();
    if st.get_open() {
        st.invoke_close();
    }
    st.set_profile_open(false);
    app.global::<TopBarStore>().set_more_open(false);
    app.global::<PaletteStore>().set_open(false);
    app.global::<MeetingOptionsStore>().set_open(false);
    app.global::<MessageToastStore>()
        .set_toasts(ModelRc::default());
    app.global::<CalStore>().invoke_close_all();
    app.global::<CalForm>().set_open(false);
    app.global::<DriveStore>().set_dialog("".into());
    app.global::<TeamsStore>().set_dialog("".into());
    app.global::<AppsStore>().set_form_title("".into());
    // Another chat and back: the message list forgets where the keyboard was.
    app.set_current_id("".into());
    app.global::<TeamsStore>().set_open(false);
    app.global::<TeamsStore>().set_error("".into());
    app.global::<TeamsStore>().set_filter("all".into());
    app.global::<CallsPageStore>().set_error("".into());
    app.global::<CallsPageStore>().set_filter("all".into());
    app.set_activity_filter("all".into());
    app.set_menu_open(false);
    app.set_menu_keyboard(false);
    app.set_menu_link_url("".into());
    app.set_menu_link_host("".into());
    app.set_menu_link_text("".into());
    app.set_menu_image_url("".into());
    app.set_select_mode(false);
    app.set_picker_open(false);
    app.global::<PeopleStore>().set_pinned(ModelRc::default());
    app.global::<SettingsStore>()
        .set_message_style("bubbles".into());
    app.set_forward_open(false);
    app.set_shortcuts_open(false);
    app.set_banner("".into());
    app.set_reply_author("".into());
    app.set_reply_preview("".into());
    app.set_draft("".into());
    app.set_login_state("ready".into());
    app.set_current_is_channel(false);
    app.set_view("chat".into());
    settle();
}

pub(super) type Setup = Box<dyn Fn(&S)>;

/// Row `i` of the open message menu, top to bottom (the same in English and Arabic).
fn message_menu_row(app: &AppWindow, i: usize) -> ElementHandle {
    let mut v: Vec<_> = ElementHandle::find_by_element_type_name(app, "MenuItem").collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v.swap_remove(i)
}

/// A scene: its file name, whether it is drawn again in Arabic, and how it is set up.
pub(super) struct Scene {
    pub(super) name: String,
    pub(super) ar: bool,
    pub(super) setup: Setup,
}

/// The Workflows screen opened from a channel: the list, or (`details`) a webhook flow's
/// Details page with its run history.
fn workflows(app: &AppWindow, details: bool) {
    let f = app.global::<FlowsStore>();
    let row = |id: &str, title: &str, kind: &str, on: bool| FlowRow {
        id: id.into(),
        title: title.into(),
        kind: kind.into(),
        actions: 1,
        modified: "March 12".into(),
        on,
        selected: false,
    };
    f.set_flows(model(vec![
        row("flow-5", "Send webhook alerts to Design", "Webhook", true),
        row("flow-6", LONG_MEETING, "Webhook", false),
        row("flow-4", "Send my weekly status", "Manual button", true),
    ]));
    let card = |id: &str, title: &str, description: &str, native: bool| FlowTemplateRow {
        id: id.into(),
        title: title.into(),
        description: description.into(),
        native,
    };
    f.set_templates(model(vec![
        card(
            "t1",
            "Send webhook alerts to a channel",
            "Get updates in Teams from tools like GitHub, Zapier, or any apps compatible with webhook",
            true,
        ),
        card(
            "t2",
            "Send webhook alerts to a chat",
            "Post webhook alerts from your tools to a group chat",
            true,
        ),
        card(
            "t3",
            "Post to a channel when an email arrives from a long list of senders",
            "Share important emails with your team",
            false,
        ),
        card(
            "t4",
            "Notify a channel about new Forms responses",
            "Post each new Microsoft Forms response to a channel",
            false,
        ),
    ]));
    f.set_templates_state("".into());
    f.set_can_scratch(true);
    f.set_create_open(false);
    f.set_created(false);
    f.set_environment("Demo (default)".into());
    f.set_scope_mode("here".into());
    f.set_scope_name("Design › Alerts".into());
    f.set_loading(false);
    f.set_busy_text("".into());
    f.set_notice("".into());
    f.set_status("".into());
    f.set_menu_id("".into());
    f.set_renaming(false);
    f.set_rename_error("".into());
    f.set_details(details);
    if details {
        f.set_selected_id("flow-5".into());
        f.set_selected_name("Send webhook alerts to Design".into());
        f.set_selected_flow(row(
            "flow-5",
            "Send webhook alerts to Design",
            "Webhook",
            true,
        ));
        f.set_selected_on(true);
        f.set_can_toggle(true);
        f.set_can_copy_link(true);
        f.set_can_edit(true);
        f.set_can_run(false);
        f.set_how_to_run("webhook".into());
        let run = |id: &str, when: &str, status: &str, tone: &str| AppRow {
            id: id.into(),
            title: when.into(),
            subtitle: "4 s".into(),
            meta: "When a Teams webhook request is received".into(),
            badge: status.into(),
            tone: tone.into(),
            ..Default::default()
        };
        f.set_runs(model(vec![
            run("r1", "Today 09:41", "Succeeded", "ok"),
            run("r2", "Yesterday 18:02", "Failed", "bad"),
            run("r3", "March 10 08:00", "Succeeded", "ok"),
        ]));
    } else {
        f.set_runs(model(vec![]));
    }
    app.set_view("workflows".into());
}

/// The create form of the webhook template: opened from a channel (`fixed`, the team and channel
/// shown), or from the app bar with the pickers (the team picked, the channel not yet, Save
/// pressed: the hint shows).
fn workflows_create(app: &AppWindow, fixed: bool) {
    workflows(app, false);
    let f = app.global::<FlowsStore>();
    let nav = |k: &str, l: &str| AppNav {
        key: k.into(),
        label: l.into(),
        count: "".into(),
    };
    f.set_create_title("Send webhook alerts to a channel".into());
    f.set_create_description(
        "Get updates in Teams from tools like GitHub, Zapier, or any apps compatible with webhook"
            .into(),
    );
    f.set_create_fixed(fixed);
    f.set_create_name_error("".into());
    f.set_create_saving(false);
    f.set_create_error("".into());
    f.set_create_error_action("".into());
    f.set_create_team("Design".into());
    f.set_create_team_id("g1".into());
    f.set_create_teams(model(vec![
        nav("g1", "Design"),
        nav("g2", LONG_GROUP),
        nav("g3", AR_GROUP),
    ]));
    f.set_create_channels(model(vec![nav("c1", "Alerts"), nav("c2", "General")]));
    if fixed {
        f.set_create_name("Send webhook alerts to Alerts".into());
        f.set_create_channel("Alerts".into());
        f.set_create_channel_id("c1".into());
        f.set_create_pick_error("".into());
    } else {
        f.set_create_name("Send webhook alerts to a channel".into());
        f.set_create_channel("".into());
        f.set_create_channel_id("".into());
        f.set_create_pick_error("Pick a team and a channel.".into());
    }
    f.set_create_open(true);
}

/// The first icon button of the composer's toolbar (the lowest row of icon buttons, leftmost).
fn composer_button(app: &AppWindow) -> ElementHandle {
    let buttons: Vec<_> = ElementHandle::find_by_element_type_name(app, "IconButton")
        .filter(|e| e.size().height > 0. && !label(e).is_empty())
        .collect();
    let bottom = buttons
        .iter()
        .map(|e| e.absolute_position().y)
        .fold(f32::MIN, f32::max);
    buttons
        .into_iter()
        .filter(|e| (e.absolute_position().y - bottom).abs() < 2.)
        .min_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("an icon button in the composer's toolbar")
}

/// Presses Tab until the keyboard focus ring is on an icon button.
fn tab_to_icon_button(app: &AppWindow) {
    for _ in 0..120 {
        key(app, Key::Tab, true);
        key(app, Key::Tab, false);
        settle();
        let on_button = ElementHandle::find_by_element_id(app, "FocusRing::ring")
            .filter(|r| r.size().width > 0.)
            .any(|r| {
                let (rp, rs) = (r.absolute_position(), r.size());
                ElementHandle::find_by_element_type_name(app, "IconButton").any(|b| {
                    let (bp, bs) = (b.absolute_position(), b.size());
                    bs.width > 0.
                        && (rp.x - (bp.x - 3.)).abs() < 1.
                        && (rp.y - (bp.y - 3.)).abs() < 1.
                        && (rs.width - (bs.width + 6.)).abs() < 1.
                })
            });
        if on_button {
            return;
        }
    }
    panic!("Tab did not reach an icon button");
}

pub(super) fn scene(name: &str, ar: bool, setup: impl Fn(&S) + 'static) -> Scene {
    Scene {
        name: name.into(),
        ar,
        setup: Box::new(setup),
    }
}

pub(super) fn scenes() -> Vec<Scene> {
    let mut v = vec![
        // ---- Sign-in ----
        scene("login-checking", true, |s| {
            s.app.set_login_state("checking".into())
        }),
        scene("login-code", true, |s| {
            s.app.set_user_code("ABCD-EFGH".into());
            s.app.set_verify_url(
                "https://microsoft.com/devicelogin?client=ironteams-desktop-long-query".into(),
            );
            s.app.set_login_state("code".into());
        }),
        scene("login-browser", true, |s| {
            s.app.set_login_state("browser".into())
        }),
        scene("login-error", true, |s| {
            s.app.set_login_error("AADSTS50076: Due to a configuration change made by your administrator, or because you moved to a new location, you must use multi-factor authentication to access '5e3ce6c0-2b1f-4285-8d4b-75ee78787346'. Trace ID: 0b3c1a52-8f3e-4b0a-9c1d-2e4f5a6b7c8d Correlation ID: 1f2e3d4c-5b6a-7980-1a2b-3c4d5e6f7a8b Timestamp: 2026-12-03 09:41:12Z".into());
            s.app.set_login_report(
                "ironteams 0.2.4 linux x86_64\nstep: token exchange\nhttp 400 invalid_grant\n"
                    .into(),
            );
            s.app.set_login_state("error".into());
        }),
        // The sign-in screens in the light theme and in high contrast (`reset` gives the dark
        // theme back), a personal account's window step and an error with its details open.
        scene("login-code-light", true, |s| {
            look(s.app, "theme", "light");
            s.app.set_user_code("ABCD-EFGH".into());
            s.app
                .set_verify_url("https://microsoft.com/devicelogin".into());
            s.app.set_login_state("code".into());
        }),
        scene("login-browser-personal-light", true, |s| {
            look(s.app, "theme", "light");
            s.app.set_login_personal_active(true);
            s.app.set_login_state("browser".into());
        }),
        scene("login-error-details-light", true, |s| {
            look(s.app, "theme", "light");
            s.app.set_login_error("AADSTS50076: Due to a configuration change made by your administrator, or because you moved to a new location, you must use multi-factor authentication to access '5e3ce6c0-2b1f-4285-8d4b-75ee78787346'. Trace ID: 0b3c1a52-8f3e-4b0a-9c1d-2e4f5a6b7c8d Correlation ID: 1f2e3d4c-5b6a-7980-1a2b-3c4d5e6f7a8b Timestamp: 2026-12-03 09:41:12Z".into());
            s.app.set_login_error_kind("blocked-browser".into());
            s.app.set_login_state("error".into());
            warm_settle(s);
            ElementHandle::find_by_element_id(s.app, "LoginView::dt")
                .next()
                .expect("Show details")
                .mock_single_click(PointerEventButton::Left);
        }),
        scene("login-code-hc", false, |s| {
            look(s.app, "high-contrast", "on");
            s.app.set_user_code("ABCD-EFGH".into());
            s.app
                .set_verify_url("https://microsoft.com/devicelogin".into());
            s.app.set_login_state("code".into());
        }),
        scene("login-error-personal-hc", false, |s| {
            look(s.app, "high-contrast", "on");
            s.app
                .set_login_error("AADSTS50020: personal account".into());
            s.app.set_login_personal_account(true);
            s.app.set_login_state("error".into());
        }),
        // ---- Main shell: chat ----
        scene("main-chat", true, |s| open_chat(s.app)),
        scene("main-chat-composer-reply", true, |s| {
            open_chat(s.app);
            s.app.set_reply_author(LONG_NAME.into());
            s.app.set_reply_preview(LONG_PREVIEW.into());
            s.app.set_draft("A long draft that keeps going to show how the composer grows when the text is longer than one line of the box, with an Arabic part: هذا نص تجريبي طويل".into());
        }),
        scene("main-chat-banner", true, |s| {
            open_chat(s.app);
            s.app.set_banner("You're offline. Messages you send will go out when IronTeams can reach Microsoft Teams again; some chats may be out of date.".into());
            s.app.set_banner_action("Retry".into());
        }),
        scene("main-chat-none-open", true, |s| {
            open_chat(s.app);
            s.app.set_current_id("".into());
        }),
        scene("main-chat-1to1-long", true, |s| {
            open_chat(s.app);
            s.app.set_current_id("c2".into());
            s.app.set_current_title(LONG_NAME.into());
            // The header's picture is the person's, not the group's `open_chat` left behind.
            s.app.set_current_initials(initials(LONG_NAME));
            s.app.set_current_color(color(LONG_NAME));
            s.app.set_current_kind("chat".into());
            s.app.set_current_person(LONG_NAME.into());
            s.app.set_current_presence("Available".into());
        }),
        scene("main-message-menu", true, |s| {
            open_chat(s.app);
            s.app.set_menu_msg(messages().swap_remove(1));
            s.app.set_menu_x(s.w as f32 * 0.45);
            s.app.set_menu_y(s.h as f32 * 0.35);
            s.app.set_menu_open(true);
        }),
        // Opened from the keyboard, with "Remind me ›" open beside it.
        scene("main-message-menu-submenu", true, |s| {
            open_chat(s.app);
            s.app.set_menu_msg(messages().swap_remove(1));
            s.app.set_menu_x(s.w as f32 * 0.3);
            s.app.set_menu_y(s.h as f32 * 0.1);
            s.app.set_menu_keyboard(true);
            s.app.set_menu_open(true);
            warm_settle(s);
            message_menu_row(s.app, 8).mock_single_click(PointerEventButton::Left);
        }),
        // At the bottom right corner: the menu and its submenu flip to the left and up.
        scene("main-message-menu-edge", true, |s| {
            open_chat(s.app);
            s.app.set_menu_msg(messages().swap_remove(1));
            s.app.set_menu_x(s.w as f32 - 12.);
            s.app.set_menu_y(s.h as f32 - 12.);
            s.app.set_menu_open(true);
            warm_settle(s);
            message_menu_row(s.app, 8).mock_single_click(PointerEventButton::Left);
        }),
        // A right click on one link: that link's menu.
        scene("main-message-menu-link", true, |s| {
            open_chat(s.app);
            s.app.set_menu_msg(messages().swap_remove(1));
            s.app.set_menu_link_url(
                "https://contoso.sharepoint.com/sites/engineering/rollback-plan.docx".into(),
            );
            s.app.set_menu_link_host("contoso.sharepoint.com".into());
            s.app.set_menu_link_text("the rollback plan".into());
            s.app.set_menu_x(s.w as f32 * 0.45);
            s.app.set_menu_y(s.h as f32 * 0.35);
            s.app.set_menu_open(true);
        }),
        // A right click on the second of three pictures: that picture's menu.
        scene("main-picture-menu", true, |s| {
            open_chat(s.app);
            let picture = |i: u32| {
                let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(160, 110);
                px.make_mut_slice().fill(slint::Rgba8Pixel::new(
                    60 + i as u8 * 50,
                    110,
                    190 - i as u8 * 40,
                    255,
                ));
                crate::ImageItem {
                    url: format!("https://pics.invalid/{i}.png").into(),
                    img: slint::Image::from_rgba8(px),
                    loaded: true,
                    x: i as f32 * 164.,
                    w: 160.,
                    h: 110.,
                    ..Default::default()
                }
            };
            let mut v = messages();
            v.push(Msg {
                images: model((0..3).map(picture).collect()),
                grid_w: 488.,
                grid_h: 110.,
                ..message(
                    "m7",
                    "Sara Hassan",
                    false,
                    "09:55",
                    "<p>The three options</p>",
                )
            });
            s.app.set_messages(model(v));
            warm_settle(s);
            let name = if s.ar {
                "فتح الصورة 2"
            } else {
                "Open image 2"
            };
            let e = ElementHandle::find_by_accessible_label(s.app, name)
                .next()
                .expect("the second picture");
            super::link_hover::right_click(s.app, {
                let (p, z) = (e.absolute_position(), e.size());
                LogicalPosition::new(p.x + z.width / 2., p.y + z.height / 2.)
            });
            assert_eq!(s.app.get_menu_image_url(), "https://pics.invalid/1.png");
        }),
        // The pointer on a link: its address in the corner.
        scene("main-link-address", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            let mut texts: Vec<_> =
                ElementHandle::find_by_element_type_name(s.app, "MessageText").collect();
            texts.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
            // The message before the newest is a long link.
            let t = &texts[texts.len() - 2];
            let (p, z) = (t.absolute_position(), t.size());
            s.app.window().dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(p.x + z.width / 2., p.y + z.height / 2.),
            });
            assert_ne!(s.app.global::<crate::LinkStore>().get_hovered_url(), "");
        }),
        // The message list and the composer for the keyboard and screen readers (message surface
        // fixes): the keyboard's ring and hover bar, the menu opened by its key, a deleted
        // message with Undo, an empty chat, a mention in Flat, a code block, the reaction picker
        // and the pinned banner, the states of a row and the formatting bar.
        scene("main-chat-keyboard-focus", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            s.app.set_msg_focus_tick(s.app.get_msg_focus_tick() + 1);
            warm_settle(s);
            for _ in 0..3 {
                key(s.app, "j", true);
                key(s.app, "j", false);
            }
        }),
        scene("main-chat-keyboard-menu", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            s.app.set_msg_focus_tick(s.app.get_msg_focus_tick() + 1);
            warm_settle(s);
            for _ in 0..2 {
                key(s.app, "j", true);
                key(s.app, "j", false);
            }
            key(s.app, Key::Menu, true);
            key(s.app, Key::Menu, false);
        }),
        scene("main-chat-deleted-undo", true, |s| {
            open_chat(s.app);
            let mut v = messages();
            v[3].deleted = true;
            v[3].undoable = true;
            s.app.set_messages(model(v));
        }),
        scene("main-chat-empty", true, |s| {
            open_chat(s.app);
            s.app.set_loading_latest(false);
            s.app.set_messages(ModelRc::default());
        }),
        scene("main-chat-flat-mention", true, |s| {
            open_chat(s.app);
            s.app
                .global::<SettingsStore>()
                .set_message_style("flat".into());
        }),
        scene("main-chat-compact-mention", true, |s| {
            open_chat(s.app);
            s.app
                .global::<SettingsStore>()
                .set_message_style("compact".into());
        }),
        // Ticket ids of a learned prefix are links that keep their words: in the middle of an
        // Arabic sentence and at the end of an English line (docs/designs/ticket-links.md).
        scene("main-chat-ticket-links", true, |s| {
            open_chat(s.app);
            let mut v = messages();
            v.push(ticket_message(
                "t1",
                AR_NAME,
                false,
                "10:41",
                "<p>خلصت AGH-340 ومستني review من حد</p>",
            ));
            v.push(ticket_message(
                "t2",
                "Omar Khaled",
                false,
                "10:55",
                "<p>Retry did not help on staging, the repro is in agh-12</p>",
            ));
            s.app.set_messages(model(v));
        }),
        // Settings > Chats > Ticket links with learned pairs and one conflict.
        scene("dlg-settings-chats-tickets", true, |s| {
            s.app.global::<SettingsStore>().invoke_show("chats".into());
            let row =
                |prefix: &str, workspace: &str, seen: u32, conflict: bool| render::TicketRow {
                    prefix: prefix.into(),
                    workspace: workspace.into(),
                    seen,
                    conflict,
                };
            UiHandle::new(s.app.as_weak()).ticket_links(vec![
                row("AGH", "acme", 14, false),
                row("CPS", "acme", 3, false),
                row("OPS", "acme", 5, true),
                row("OPS", "acme-labs", 1, true),
            ]);
        }),
        scene("main-chat-code-block", true, |s| {
            open_chat(s.app);
            let code = (0..40)
                .map(|i| format!("let line_{i} = compute({i});"))
                .collect::<Vec<_>>()
                .join("\n");
            let mut v = messages();
            v[0].parts = model(vec![crate::BodyPart {
                code: code.into(),
                is_code: true,
                ..Default::default()
            }]);
            s.app.set_messages(model(v));
        }),
        scene("main-chat-row-states", true, |s| {
            open_chat(s.app);
            let mut v = messages();
            v[0].importance = "urgent".into();
            v[1].translate = "failed".into();
            v[5].failed = true;
            v[3].receipt = "seen".into();
            v[3].receipt_names = "Sara Hassan, Ahmed Ali".into();
            s.app.set_messages(model(v));
        }),
        scene("main-chat-select-mode", true, |s| {
            open_chat(s.app);
            s.app.set_select_mode(true);
        }),
        scene("main-chat-reaction-picker", true, |s| {
            open_chat(s.app);
            s.app.set_picker_msg_id("m2".into());
            s.app.set_picker_x(s.w as f32 * 0.4);
            s.app.set_picker_y(s.h as f32 * 0.3);
            s.app.set_picker_open(true);
        }),
        scene("main-chat-pinned", true, |s| {
            open_chat(s.app);
            s.app.global::<PeopleStore>().set_pinned(model(vec![
                crate::PinnedItem {
                    id: "m1".into(),
                    sender: "Sara Hassan".into(),
                    preview: "Morning all, the build is green again.".into(),
                },
                crate::PinnedItem {
                    id: "m3".into(),
                    sender: AR_NAME.into(),
                    preview: "صباح الخير، الملف جاهز للمراجعة".into(),
                },
            ]));
        }),
        scene("main-chat-format-bar", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            ElementHandle::find_by_element_type_name(s.app, "FormatToggle")
                .next()
                .expect("the formatting toggle")
                .mock_single_click(PointerEventButton::Left);
            warm_settle(s);
        }),
        // ---- Main shell: other pages ----
        scene("main-teams", true, |s| open_teams(s.app)),
        scene("main-activity", true, |s| {
            let row =
                |id: &str, title: &str, badge: &str, preview: &str, loc: &str, unread: bool| {
                    ActivityRow {
                        id: id.into(),
                        title: title.into(),
                        initials: initials(title),
                        color: color(title),
                        badge: badge.into(),
                        unread,
                        preview: preview.into(),
                        time: "09:41".into(),
                        location: loc.into(),
                        rtl_preview: preview
                            .chars()
                            .any(|c| ('\u{600}'..='\u{6ff}').contains(&c)),
                        ..Default::default()
                    }
                };
            s.app.set_activity_items(model(vec![
                row("a1", LONG_NAME, "@", LONG_PREVIEW, "Contoso Engineering Platform and Developer Experience Guild › incident-response", true),
                row("a2", AR_NAME, "↩", "رد على رسالتك: تمام هنراجعها بكرة الصبح", "In chat with محمد عبد الرحمن", true),
                row("a3", "Sara Hassan", "👍", "Liked your message", "In chat with Sara Hassan", false),
                ActivityRow {
                    call_mri: "8:orgid:1".into(),
                    ..row("a4", "Omar Khaled", "📞", "Missed call", "", false)
                },
            ]));
            s.app.set_activity_selected("a1".into());
            s.app.set_activity_preview_id("a1".into());
            s.app.set_activity_preview_title(LONG_GROUP.into());
            s.app.set_activity_preview_location(
                "Contoso Engineering › incident-response-and-postmortems".into(),
            );
            s.app.set_activity_preview(model(messages()));
            s.app.set_view("activity".into());
        }),
        scene("main-calendar-day", true, |s| {
            calendar(s.app, ::calendar::View::Day(1))
        }),
        scene("main-calendar-week", true, |s| {
            calendar(s.app, ::calendar::View::WorkWeek)
        }),
        scene("main-calendar-month", true, |s| {
            calendar(s.app, ::calendar::View::Month)
        }),
        scene("main-calendar-empty", true, |s| {
            calendar_with(s.app, ::calendar::View::WorkWeek, false)
        }),
        scene("main-calls", true, |s| {
            let cp = s.app.global::<CallsPageStore>();
            let h = |id: &str, name: &str, dir: &str, outcome: &str, missed: bool, group: bool| {
                CallHistoryItem {
                    id: id.into(),
                    mri: id.into(),
                    name: name.into(),
                    initials: initials(name),
                    color: color(name),
                    direction: dir.into(),
                    outcome: outcome.into(),
                    missed,
                    when: "Yesterday 18:42".into(),
                    duration: "1h 12m 3s".into(),
                    group,
                    ..Default::default()
                }
            };
            cp.set_available(true);
            cp.set_history(model(vec![
                h("h1", LONG_NAME, "incoming", "Missed", true, false),
                h("h2", AR_NAME, "outgoing", "Answered", false, false),
                h("h3", LONG_GROUP, "incoming", "Answered", false, true),
                h("h4", "Sara Hassan", "outgoing", "No answer", false, false),
            ]));
            s.app.set_view("calls".into());
        }),
        // ---- Page states: nothing to list, and a list that failed to load ----
        scene("main-activity-empty", true, |s| {
            s.app.set_activity_items(ModelRc::default());
            s.app.set_activity_selected("".into());
            s.app.set_view("activity".into());
        }),
        scene("main-activity-nomatch", true, |s| {
            s.app.set_activity_items(ModelRc::default());
            s.app.set_activity_selected("".into());
            s.app.set_activity_filter("unread".into());
            s.app.set_view("activity".into());
        }),
        scene("main-calls-empty", true, |s| {
            let cp = s.app.global::<CallsPageStore>();
            cp.set_available(true);
            cp.set_history(ModelRc::default());
            cp.set_error("".into());
            cp.set_filter("missed".into());
            s.app.set_view("calls".into());
        }),
        scene("main-calls-error", true, |s| {
            let cp = s.app.global::<CallsPageStore>();
            cp.set_available(true);
            cp.set_history(ModelRc::default());
            cp.set_filter("all".into());
            cp.set_error("Your call history could not be loaded.".into());
            s.app.set_view("calls".into());
        }),
        scene("dlg-teams-page-empty", true, |s| {
            let t = s.app.global::<TeamsStore>();
            t.set_teams(ModelRc::default());
            t.set_loading(false);
            t.set_tab("teams".into());
            t.set_filter("all".into());
            t.set_query("".into());
            t.set_error("".into());
            t.set_open(true);
        }),
        scene("dlg-teams-page-error", true, |s| {
            let t = s.app.global::<TeamsStore>();
            t.set_teams(ModelRc::default());
            t.set_loading(false);
            t.set_tab("teams".into());
            t.set_filter("owned".into());
            t.set_error("Teams could not be loaded. Check your connection and try again; if it keeps failing, sign out and in again.".into());
            t.set_open(true);
        }),
        scene("main-onedrive", true, |s| {
            let d = s.app.global::<DriveStore>();
            let row = |i: i32, name: &str, kind: &str, folder: bool| DriveRow {
                id: format!("d{i}").into(),
                name: name.into(),
                kind: kind.into(),
                modified: "March 12, 2026 09:41".into(),
                modified_by: LONG_NAME.into(),
                size: if folder {
                    "12 items".into()
                } else {
                    "1.2 MB".into()
                },
                location: "My files › Infrastructure › Migration".into(),
                is_folder: folder,
                index: i,
                ..Default::default()
            };
            d.set_section("files".into());
            d.set_title("My files".into());
            d.set_crumbs(strings(&[
                "My files",
                "Infrastructure and platform engineering",
                "Migration 2026 Q4",
                "Rollback plans",
            ]));
            d.set_rows(model(vec![
                row(
                    0,
                    "Infrastructure migration archive for the 2026 fiscal year",
                    "folder",
                    true,
                ),
                row(
                    1,
                    "rollback-plan-and-on-call-handover-final-v7-reviewed-by-legal.docx",
                    "word",
                    false,
                ),
                row(2, "خطة الترحيل النهائية للربع الرابع.xlsx", "excel", false),
                row(3, "notes.md", "markdown", false),
            ]));
            d.set_item_count(4);
            s.app.set_view("onedrive".into());
        }),
        scene("main-apps-store", true, |s| {
            let a = s.app.global::<AppsStore>();
            let card = |id: &str, name: &str, dev: &str, blurb: &str| AppCard {
                id: id.into(),
                name: name.into(),
                developer: dev.into(),
                blurb: blurb.into(),
                meta: "Personal app, Chat, Meeting".into(),
                letter: name.chars().next().unwrap().to_string().into(),
                color: color(name),
                ..Default::default()
            };
            let cards = vec![
                card(
                    "a1",
                    "Polly - Polls, Surveys and Quizzes for Teams Meetings",
                    "Polly Technologies Incorporated International",
                    "Engage your team with polls, surveys and quizzes right in chats, channels and meetings, with results in real time.",
                ),
                card("a2", "Planner", "Microsoft Corporation", "Tasks"),
                card(
                    "a3",
                    "تطبيق إدارة المهام والمشاريع للفرق",
                    "شركة البرمجيات العربية",
                    "نظّم مهام فريقك وتابع التقدم من داخل المحادثات والقنوات.",
                ),
                card("a4", "Jira Cloud", "Atlassian", "Create and track issues"),
            ];
            a.set_popular(model(cards.clone()));
            a.set_org_apps(model(cards.clone()));
            a.set_cards(model(cards));
            a.set_store_page("home".into());
            s.app.set_view("store".into());
        }),
        scene("main-workflows-channel", true, |s| {
            workflows(s.app, false);
        }),
        scene("main-workflows-menu", false, |s| {
            workflows(s.app, false);
            warm_settle(s);
            ElementHandle::find_by_accessible_label(
                s.app,
                "More options for Send webhook alerts to Design",
            )
            .find(|e| e.size().height > 0.)
            .expect("the row's more button")
            .mock_single_click(PointerEventButton::Left);
            let f = s.app.global::<FlowsStore>();
            f.set_menu_id("flow-5".into());
            let nav = |k: &str, l: &str| AppNav {
                key: k.into(),
                label: l.into(),
                count: "".into(),
            };
            f.set_menu(model(vec![
                nav("flow-edit", "Edit"),
                nav("flow-manage", "Manage"),
                nav("flow-copy-link", "Copy webhook link"),
                nav("flow-toggle", "Turn off"),
                nav("flow-details", "Details"),
                nav("flow-delete", "Delete"),
            ]));
        }),
        scene("main-workflows-details", true, |s| {
            workflows(s.app, true);
        }),
        scene("main-workflows-create-form", true, |s| {
            workflows_create(s.app, true);
        }),
        scene("main-workflows-create-pick", true, |s| {
            workflows_create(s.app, false);
        }),
        scene("main-workflows-create-error", false, |s| {
            workflows_create(s.app, true);
            let f = s.app.global::<FlowsStore>();
            f.set_create_error("Workflows has no Microsoft Teams connection for this account yet. Open Power Automate once and connect Microsoft Teams, then try again.".into());
            f.set_create_error_action("connection".into());
        }),
        scene("main-workflows-created", true, |s| {
            workflows(s.app, true);
            let f = s.app.global::<FlowsStore>();
            f.set_created(true);
            f.set_runs(model(vec![]));
            f.set_status("This flow has not run yet.".into());
        }),
        scene("main-workflows-templates-loading", false, |s| {
            workflows(s.app, false);
            let f = s.app.global::<FlowsStore>();
            f.set_templates(model(vec![]));
            f.set_templates_state("loading".into());
        }),
        scene("main-workflows-rename", false, |s| {
            workflows(s.app, true);
            let f = s.app.global::<FlowsStore>();
            f.set_renaming(true);
            f.set_rename_error("Give the workflow a name.".into());
        }),
        // ---- Dialogs, menus, popovers ----
        scene("dlg-profile-menu", true, |s| {
            open_chat(s.app);
            let st = s.app.global::<SettingsStore>();
            st.set_me_name(LONG_NAME.into());
            st.set_me_email(LONG_EMAIL.into());
            st.set_me_initials("AK".into());
            st.set_me_status(
                "Working from the Alexandria office until the migration is done, ping me on Teams"
                    .into(),
            );
            st.invoke_open_profile();
        }),
        scene("dlg-more-menu", true, |s| {
            open_chat(s.app);
            s.app.global::<TopBarStore>().set_more_open(true);
        }),
        scene("dlg-new-chat", true, |s| {
            open_chat(s.app);
            let p = s.app.global::<PeopleStore>();
            p.set_new_chat_to(model(vec![person(LONG_NAME), person(AR_NAME)]));
            p.set_new_chat_results(model(people_items()));
            p.set_new_chat_open(true);
        }),
        scene("dlg-profile-card", true, |s| {
            open_chat(s.app);
            let p = s.app.global::<PeopleStore>();
            p.set_card(person(LONG_NAME));
            p.set_card_email(LONG_EMAIL.into());
            p.set_card_job_title(
                "Principal Site Reliability Engineer, Payments Platform Infrastructure".into(),
            );
            p.set_card_department("Engineering - Platform and Developer Experience".into());
            p.set_card_location("Alexandria, Egypt (Building 4, Floor 12, Desk 1207)".into());
            p.set_card_presence("Available".into());
            p.set_card_presence_label("Available".into());
            p.set_card_note("Out until Monday. For anything urgent about the migration, contact the on-call engineer in #incident-response.".into());
            p.set_card_phone("+20 100 123 4567".into());
            p.set_anchor_x(320.);
            p.set_anchor_y(160.);
            p.set_anchor_w(32.);
            p.set_anchor_h(32.);
            p.set_card_by_hover(false);
            p.set_card_open(true);
        }),
        scene("dlg-profile-modal", true, |s| {
            open_chat(s.app);
            let p = s.app.global::<PeopleStore>();
            p.set_card(person(LONG_NAME));
            p.set_card_email(LONG_EMAIL.into());
            p.set_card_job_title(
                "Principal Site Reliability Engineer, Payments Platform Infrastructure".into(),
            );
            p.set_card_department("Engineering - Platform and Developer Experience".into());
            p.set_card_location("Alexandria, Egypt (Building 4, Floor 12, Desk 1207)".into());
            p.set_card_manager_person(person(AR_NAME));
            p.set_card_reports(model(people_items()));
            p.set_card_reports_count(5);
            p.set_profile_open(true);
        }),
        scene("dlg-participants", true, |s| {
            open_chat(s.app);
            let p = s.app.global::<PeopleStore>();
            p.set_members(model(people_items()));
            p.set_participants_open(true);
        }),
        scene("dlg-meeting-options", true, |s| {
            open_chat(s.app);
            let m = s.app.global::<MeetingOptionsStore>();
            m.set_loaded(true);
            m.set_editable(true);
            m.set_can_save(true);
            m.set_bypass("EveryoneInSameAndFederatedCompany".into());
            m.set_presenters("Everyone".into());
            m.set_chat("InMeeting".into());
            m.set_attendee_mic(true);
            m.set_attendee_camera(true);
            m.set_reactions(true);
            m.set_open(true);
        }),
        scene("dlg-shortcuts", true, |s| {
            open_chat(s.app);
            s.app.set_shortcuts_open(true);
        }),
        scene("dlg-palette", true, |s| {
            open_chat(s.app);
            s.app.global::<PaletteStore>().set_open(true);
        }),
        scene("dlg-forward", true, |s| {
            open_chat(s.app);
            s.app.set_forward_preview_author(LONG_NAME.into());
            s.app.set_forward_preview_text(LONG_PREVIEW.into());
            s.app.set_forward_open(true);
        }),
        scene("dlg-leave-chat", true, |s| {
            open_chat(s.app);
            s.app.global::<PeopleStore>().set_leave_confirm("c1".into());
        }),
        scene("dlg-remove-history", true, |s| {
            open_chat(s.app);
            s.app
                .global::<ChatHeaderStore>()
                .set_remove_history("c1".into());
        }),
        // Wave 6a: the Teams dialogs name what they do, and read right to left.
        scene("dlg-teams-confirm", true, |s| {
            open_teams(s.app);
            let t = s.app.global::<TeamsStore>();
            t.set_confirm_text(
                format!("Delete {LONG_GROUP}? Its group stays in the recycle bin for 30 days.")
                    .into(),
            );
            t.set_confirm_command("team-delete".into());
            t.set_confirm_arg("t1".into());
            t.set_dialog("confirm".into());
        }),
        scene("dlg-teams-new-channel", true, |s| {
            open_teams(s.app);
            let t = s.app.global::<TeamsStore>();
            t.set_d_team_name(LONG_GROUP.into());
            t.set_dialog("new-channel".into());
        }),
        scene("dlg-meet-now", true, |s| {
            calendar(s.app, ::calendar::View::Day(1));
            s.app.global::<CalStore>().invoke_ask(
                "meet-now".into(),
                "Meet now".into(),
                "Starts a Teams meeting right away and gives you the link.".into(),
                "Meeting title (optional)".into(),
                LONG_MEETING.into(),
                "".into(),
                "Start meeting".into(),
            );
        }),
        // Area C: the forms with the shared pickers, and a refusal shown where it belongs.
        scene("dlg-event-form", true, |s| {
            calendar(s.app, ::calendar::View::Day(1));
            let f = s.app.global::<CalForm>();
            f.set_heading("New event".into());
            f.set_subject(LONG_MEETING.into());
            f.set_required(
                format!(
                    "Ada Lovelace <ada@contoso.com>, {LONG_NAME} <{LONG_EMAIL}>, sara@contoso.com"
                )
                .into(),
            );
            f.set_start_date("2026-11-18".into());
            f.set_start_time("9:30 AM".into());
            f.set_end_date("2026-11-18".into());
            f.set_end_time("9:00 AM".into());
            f.set_error("The end is before the start".into());
            f.set_error_field("end-before".into());
            f.set_open(true);
        }),
        scene("dlg-calendar-forward", true, |s| {
            calendar(s.app, ::calendar::View::Day(1));
            let c = s.app.global::<CalStore>();
            c.invoke_ask(
                "forward".into(),
                "Forward".into(),
                "Send this event to people who are not invited yet.".into(),
                "To".into(),
                "Message (optional)".into(),
                "".into(),
                "Forward".into(),
            );
            c.set_prompt_text1(
                format!("Ada Lovelace <ada@contoso.com>, {AR_NAME} <m@contoso.com>").into(),
            );
        }),
        scene("dlg-calendar-propose", true, |s| {
            calendar(s.app, ::calendar::View::Day(1));
            s.app.global::<CalStore>().invoke_ask(
                "propose".into(),
                "Propose a new time".into(),
                "Suggest another time to Ada Lovelace.".into(),
                "New start".into(),
                "New end".into(),
                "Decline the meeting instead of tentative".into(),
                "Send proposal".into(),
            );
        }),
        scene("dlg-onedrive-new-link", true, |s| {
            s.app.set_view("onedrive".into());
            let d = s.app.global::<DriveStore>();
            d.set_prompt_kind("new-link".into());
            d.set_prompt_title("New link".into());
            d.set_prompt_text("Plan?".into());
            d.set_prompt_text2("not a link".into());
            d.set_dialog("prompt".into());
            warm_settle(s);
            // OK shows why the dialog stays open.
            if let Some(ok) = ElementHandle::find_by_accessible_label(s.app, "OK").find(|e| {
                e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button)
            }) {
                ok.invoke_accessible_default_action();
            }
        }),
        scene("dlg-lists-item", true, |s| {
            let a = s.app.global::<AppsStore>();
            a.set_form_body("".into());
            a.set_form_label1("Title".into());
            a.set_form_kind1("text".into());
            a.set_form_text1(LONG_MEETING.into());
            a.set_form_label2("Done".into());
            a.set_form_kind2("boolean".into());
            a.set_form_text2("yes".into());
            a.set_form_label3("Due".into());
            a.set_form_kind3("dateTime".into());
            a.set_form_text3("2026-11-25".into());
            a.set_form_confirm("Add".into());
            a.set_form_title("New item in Launch tasks".into());
        }),
        scene("dlg-message-toasts", true, |s| {
            open_chat(s.app);
            let t = |id: i32, kind: &str, title: &str, sender: &str, text: &str| ToastCard {
                id,
                kind: kind.into(),
                conversation: "c1".into(),
                target: "c1".into(),
                message: "m1".into(),
                title: title.into(),
                sender: sender.into(),
                text: text.into(),
                initials: initials(title),
                color: color(title),
                can_reply: true,
                can_mute: true,
                rtl_text: text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)),
                ..Default::default()
            };
            s.app.global::<MessageToastStore>().set_toasts(model(vec![
                t(1, "message", LONG_GROUP, "Ahmed Ali:", LONG_PREVIEW),
                t(
                    2,
                    "message",
                    AR_NAME,
                    "",
                    "تمام، هبعتلك الملف بعد الاجتماع على طول",
                ),
            ]));
        }),
        // ---- Calls ----
        scene("call-incoming-1to1", true, |s| {
            open_chat(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_incoming_name(LONG_NAME.into());
            d.set_incoming_initials("AK".into());
            d.set_incoming_video(true);
            d.set_incoming_status("".into());
            d.set_incoming_open(true);
        }),
        scene("call-incoming-1to1-arabic-name", true, |s| {
            open_chat(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_incoming_name(AR_NAME.into());
            d.set_incoming_initials("مع".into());
            d.set_incoming_video(false);
            d.set_incoming_status("Connecting…".into());
            d.set_incoming_open(true);
        }),
        scene("call-incoming-waiting", true, |s| {
            open_chat(s.app);
            direct_call(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_incoming_name(LONG_NAME.into());
            d.set_incoming_initials("AK".into());
            d.set_incoming_waiting(true);
            d.set_incoming_open(true);
        }),
        scene("call-incoming-group", true, |s| {
            open_chat(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_incoming_name(LONG_GROUP.into());
            d.set_incoming_initials("QI".into());
            d.set_incoming_video(false);
            d.set_incoming_open(true);
        }),
        scene("call-incoming-card", true, |s| {
            open_chat(s.app);
            s.app
                .global::<MessageToastStore>()
                .set_toasts(model(vec![ToastCard {
                    id: 1,
                    kind: "call".into(),
                    conversation: "c1".into(),
                    title: LONG_GROUP.into(),
                    sender: "".into(),
                    text: "Incoming group call".into(),
                    initials: "QI".into(),
                    color: color(LONG_GROUP),
                    ..Default::default()
                }]));
        }),
        scene("call-outgoing-ringing", true, |s| {
            open_chat(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_outgoing_name(LONG_NAME.into());
            d.set_outgoing_initials("AK".into());
            d.set_outgoing_status("Ringing…".into());
            d.set_outgoing_over(false);
            d.set_outgoing_open(true);
        }),
        scene("call-outgoing-arabic-over", true, |s| {
            open_chat(s.app);
            let d = s.app.global::<DirectCallStore>();
            d.set_outgoing_name(AR_NAME.into());
            d.set_outgoing_initials("مع".into());
            d.set_outgoing_status("No answer".into());
            d.set_outgoing_over(true);
            d.set_outgoing_open(true);
        }),
        scene("call-prejoin", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_phase("prejoin".into());
        }),
        scene("call-lobby", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_phase("lobby".into());
        }),
        scene("call-connecting", false, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_phase("connecting".into());
        }),
        scene("call-1to1", true, |s| direct_call(s.app)),
        scene("call-meeting-gallery", true, |s| meeting(s.app)),
        scene("call-meeting-speaker", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_view_mode("speaker".into());
        }),
        scene("call-meeting-people", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_panel("people".into());
        }),
        scene("call-meeting-more", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_panel("more".into());
        }),
        scene("call-share-stage", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_presenter(LONG_NAME.into());
            c.set_has_content(true);
            c.set_view_mode("content".into());
        }),
        scene("call-we-share", true, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_sharing(true);
        }),
        scene("call-health", true, |s| {
            meeting(s.app);
            let h = s.app.global::<CallHealthStore>();
            let r = |label: &str, value: &str, heading: bool, warn: bool| CallHealthRow {
                label: label.into(),
                value: value.into(),
                heading,
                warn,
            };
            h.set_waiting(false);
            h.set_unstable(true);
            h.set_rows(model(vec![
                r("Network", "", true, false),
                r("Round-trip time", "412 ms", false, true),
                r(
                    "Packet loss (received, last 10 seconds)",
                    "7.4 %",
                    false,
                    true,
                ),
                r("Audio", "", true, false),
                r("Codec", "opus/48000/2 (in-band FEC, DTX on)", false, false),
                r("Jitter", "38 ms", false, false),
                r("Video", "", true, false),
                r(
                    "Resolution received",
                    "1280x720 at 15 fps (limited by bandwidth)",
                    false,
                    true,
                ),
            ]));
            s.app.global::<CallStore>().set_panel("health".into());
        }),
        scene("call-captions", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_caption_lines(model(vec![
                CallCaption {
                    speaker: LONG_NAME.into(),
                    text: "So the plan is to move the payment workers to the new queue on Tuesday, keep the legacy retry table for one more week, and only then drop it once we have confirmed nothing reads from it anymore.".into(),
                },
                CallCaption {
                    speaker: AR_NAME.into(),
                    text: "تمام، بس محتاجين نتأكد إن خطة الرجوع جاهزة قبل كده".into(),
                },
            ]));
            c.set_caption_label(
                "Spoken: English (United States) · Translating to: Arabic (Egypt)".into(),
            );
            c.set_captions(true);
        }),
        scene("call-meeting-chat", true, |s| {
            meeting(s.app);
            let cc = s.app.global::<CallChatStore>();
            cc.set_conv_id("c5".into());
            cc.set_title(LONG_MEETING.into());
            cc.set_kind("meeting".into());
            cc.set_messages(model(messages()));
            cc.set_open(true);
            s.app.global::<CallStore>().set_panel("chat".into());
        }),
        scene("call-chat-toast", false, |s| {
            meeting(s.app);
            let cc = s.app.global::<CallChatStore>();
            cc.set_toast_name(LONG_NAME.into());
            cc.set_toast_text(LONG_PREVIEW.into());
        }),
        scene("call-keypad", true, |s| {
            direct_call(s.app);
            s.app.global::<CallStore>().set_menu("keypad".into());
        }),
        scene("call-transfer", true, |s| {
            direct_call(s.app);
            let c = s.app.global::<CallStore>();
            c.set_found(model(vec![
                CallFound {
                    id: "f1".into(),
                    name: LONG_NAME.into(),
                    subtitle: LONG_EMAIL.into(),
                    initials: "AK".into(),
                },
                CallFound {
                    id: "f2".into(),
                    name: AR_NAME.into(),
                    subtitle: "مهندس برمجيات أول".into(),
                    initials: "مع".into(),
                },
            ]));
            c.set_menu("transfer".into());
        }),
        scene("call-breakout", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_breakout_room("Room 3 - Database migration and rollback planning (EMEA)".into());
            c.set_breakout_left("04:59".into());
            c.set_can_return(true);
        }),
        scene("call-breakout-offer", false, |s| {
            meeting(s.app);
            s.app
                .global::<CallStore>()
                .set_breakout_offer("Room 7 - Payments platform on-call handover and retro".into());
        }),
        scene("call-meeting-apps", true, |s| {
            meeting(s.app);
            let r = |id: &str, name: &str, app: &str, hosted: bool| MeetingAppRow {
                id: id.into(),
                name: name.into(),
                app: app.into(),
                hosted,
            };
            s.app.global::<MeetingAppsStore>().set_apps(model(vec![
                r("w", "Whiteboard", "", true),
                r(
                    "p",
                    "Polls for the quarterly planning and retrospective session",
                    "Microsoft Forms",
                    true,
                ),
                r("n", "ملاحظات الاجتماع", "Loop", false),
            ]));
            s.app.global::<CallStore>().set_panel("apps".into());
        }),
        scene("call-video-effects", false, |s| {
            meeting(s.app);
            s.app.global::<VideoFxStore>().set_open(true);
        }),
        scene("call-banners", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_notice("This meeting is being recorded and transcribed. By attending, you agree to be included in the recording and transcript; see the organizer's privacy policy for details.".into());
            c.set_error("The microphone 'Jabra Evolve2 85 Hands-Free headset microphone' stopped working. Pick another one in the audio menu.".into());
            c.set_held_name(LONG_NAME.into());
            c.set_other_device(true);
            c.set_control_mode("incoming".into());
            c.set_control_name(LONG_NAME.into());
        }),
        scene("call-reconnecting", false, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_phase("reconnecting".into());
        }),
        scene("call-held-1to1", false, |s| {
            direct_call(s.app);
            s.app.global::<CallStore>().set_held(true);
        }),
        scene("call-ended", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_ended(
                "The organizer ended the meeting for everyone. You can rejoin if it starts again."
                    .into(),
            );
            c.set_can_rejoin(true);
            c.set_phase("ended".into());
        }),
        scene("call-feedback", true, |s| {
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            c.set_ended("You left the meeting".into());
            c.set_phase("ended".into());
            c.set_feedback_open(true);
        }),
        scene("call-mini", true, |s| {
            open_chat(s.app);
            meeting(s.app);
            let c = s.app.global::<CallStore>();
            let people = meeting_people();
            c.set_mini_people(model(people.into_iter().take(4).collect()));
            c.set_mini_more(4);
            c.set_minimized(true);
        }),
        scene("call-fullscreen", false, |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_fullscreen(true);
        }),
    ];
    // The call bar's dropdowns and cards, each opened on a meeting.
    for menu in [
        "devices",
        "view",
        "react",
        "leave",
        "camera",
        "share-picker",
        "share",
    ] {
        v.push(scene(&format!("call-menu-{menu}"), true, move |s| {
            meeting(s.app);
            s.app.global::<CallStore>().set_menu(menu.into());
        }));
    }
    // The chat list and the shell (UI audit wave 5): the open chat against a hovered row, a
    // filter with no match, the communities, and the small dialogs.
    v.extend(vec![
        scene("main-chat-list-hover", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            let rows: Vec<_> = ElementHandle::find_by_element_type_name(s.app, "ChatItem")
                .filter(|e| e.size().height > 0.)
                .collect();
            let row = &rows[1];
            let p = row.absolute_position();
            let z = row.size();
            s.app.window().dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(p.x + z.width / 2., p.y + z.height / 2.),
            });
        }),
        scene("main-chat-list-filter-empty", true, |s| {
            open_chat(s.app);
            s.app.set_chats_main(model(vec![]));
            s.app.set_filter("unread".into());
        }),
        scene("main-chat-list-communities", true, |s| {
            open_chat(s.app);
            s.app
                .global::<crate::TeamsStore>()
                .set_communities(model(vec![
                    crate::TCommunity {
                        id: "1".into(),
                        name: "All Company".into(),
                        initials: initials("All Company"),
                        color: color("1"),
                        ..Default::default()
                    },
                    crate::TCommunity {
                        id: "2".into(),
                        name: AR_GROUP.into(),
                        initials: initials(AR_GROUP),
                        color: color("2"),
                        ..Default::default()
                    },
                ]));
            s.app.set_filter("communities".into());
        }),
        scene("dlg-leave-channel", true, |s| {
            open_chat(s.app);
            let ls = s.app.global::<crate::ListStore>();
            ls.set_dialog_target("c1".into());
            ls.set_dialog("leave-channel".into());
        }),
        scene("dlg-section-name", true, |s| {
            open_chat(s.app);
            let ls = s.app.global::<crate::ListStore>();
            ls.set_dialog_text("Projects".into());
            ls.set_dialog("new-section".into());
        }),
    ]);
    // Settings, every page.
    for page in [
        "general",
        "chats",
        "accounts",
        "privacy",
        "notifications",
        "appearance",
        "accessibility",
        "shortcuts",
        "devices",
        "calls",
        "files",
        "storage",
        "speech",
        "permissions",
        "about",
    ] {
        v.push(scene(
            &format!("dlg-settings-{page}"),
            page == "general" || page == "calls",
            move |s| {
                s.app.global::<SettingsStore>().invoke_show(page.into());
            },
        ));
    }
    // The app's one tooltip, the keyboard focus ring and the light palette (UI audit 2026-12-17,
    // wave 1). The tip shows 500 ms after the pointer rests on a button: `warm_settle` waits a
    // second after the setup.
    v.extend(vec![
        scene("main-tooltip", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            hover(s.app, &composer_button(s.app));
        }),
        scene("main-tooltip-light", true, |s| {
            look(s.app, "theme", "light");
            open_chat(s.app);
            warm_settle(s);
            hover(s.app, &composer_button(s.app));
        }),
        scene("main-chat-light", true, |s| {
            look(s.app, "theme", "light");
            open_chat(s.app);
        }),
        scene("main-calendar-week-light", true, |s| {
            look(s.app, "theme", "light");
            calendar(s.app, ::calendar::View::WorkWeek)
        }),
        scene("main-calendar-month-light", false, |s| {
            look(s.app, "theme", "light");
            calendar(s.app, ::calendar::View::Month)
        }),
        scene("dlg-profile-card-dnd", false, |s| {
            open_chat(s.app);
            let p = s.app.global::<PeopleStore>();
            p.set_card(person(LONG_NAME));
            p.set_card_presence("DoNotDisturb".into());
            p.set_card_presence_label("Do not disturb".into());
            p.set_anchor_x(320.);
            p.set_anchor_y(160.);
            p.set_anchor_w(32.);
            p.set_anchor_h(32.);
            p.set_card_by_hover(false);
            p.set_card_open(true);
        }),
    ]);
    // Popup menus last: a PopupWindow is closed by `close_popups`, and should one stay open it
    // can only cover the scenes after it.
    v.extend(vec![
        scene("main-chat-item-menu", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            let row = ElementHandle::find_by_element_type_name(s.app, "ChatItem")
                .find(|e| e.size().height > 0.)
                .expect("a chat row");
            row.mock_single_click(PointerEventButton::Right);
        }),
        scene("main-chat-list-more-filters", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            ElementHandle::find_by_accessible_label(s.app, "More filters")
                .next()
                .expect("the More chip")
                .mock_single_click(PointerEventButton::Left);
        }),
        scene("main-chat-item-menu-snooze", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            let row = ElementHandle::find_by_element_type_name(s.app, "ChatItem")
                .find(|e| e.size().height > 0.)
                .expect("a chat row");
            row.mock_single_click(PointerEventButton::Right);
            warm_settle(s);
            ElementHandle::find_by_accessible_label(s.app, "Snooze")
                .find(|e| e.type_name().as_deref() == Some("MenuItem"))
                .expect("the Snooze row")
                .mock_single_click(PointerEventButton::Left);
        }),
        scene("main-chat-header-menu", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            ElementHandle::find_by_element_type_name(s.app, "HeaderMoreButton")
                .find(|e| e.size().height > 0.)
                .expect("the header's more button")
                .mock_single_click(PointerEventButton::Left);
        }),
        // The keyboard focus stays on the button for the scenes after this one (nothing takes it
        // back), so it is the last; the next pass starts with a sign-in screen, which drops it.
        scene("main-focus-ring", true, |s| {
            open_chat(s.app);
            warm_settle(s);
            tab_to_icon_button(s.app);
        }),
    ]);
    v
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-shots.yml"]
fn all_screens_to_png() {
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
    window.set_size(PhysicalSize::new(1280, 800));

    let home = Home::new("audit-shots");
    let log = Log::default();
    let tokens = Arc::new(session::MemoryStore::default());
    let app = AppWindow::new().unwrap();
    crate::ui::install_local(&app);
    crate::composer::wire(&app);
    app.set_login_state("ready".into());
    app.set_me_initials("ME".into());
    install(&app, None, env(&home, &log, tokens));
    app.show().unwrap();
    let lang = |tag: &str| {
        crate::language::apply(&appearance::GeneralPrefs {
            language: Some(tag.into()),
            ..Default::default()
        })
    };
    app.global::<SettingsStore>()
        .invoke_command("theme".into(), "dark".into());

    let mut failures = Vec::new();
    let mut count = 0;
    let scenes = scenes();
    for ar in [false, true] {
        lang(if ar { "ar" } else { "en" });
        // `IRONTEAMS_SHOTS_ONLY=main-chat-` draws only the scenes whose name starts with it.
        let only = std::env::var("IRONTEAMS_SHOTS_ONLY").unwrap_or_default();
        for sc in scenes
            .iter()
            .filter(|sc| (!ar || sc.ar) && sc.name.starts_with(only.as_str()))
        {
            let sizes: &[(u32, u32)] = if ar { &[(1280, 800)] } else { &SIZES };
            for &(w, h) in sizes {
                let file = format!("{}-{w}x{h}{}.png", sc.name, if ar { "-ar" } else { "" });
                let r = catch_unwind(AssertUnwindSafe(|| {
                    reset(&app);
                    warm(&window, w, h);
                    let s = S {
                        app: &app,
                        win: &window,
                        w,
                        h,
                        ar,
                    };
                    let _ = s.ar;
                    (sc.setup)(&s);
                    warm_settle(&s);
                    shoot(&window, w, h, false, &dir.join(&file));
                }));
                match r {
                    Ok(()) => count += 1,
                    Err(e) => {
                        let why = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default();
                        eprintln!("FAILED {file}: {why}");
                        failures.push(format!("{file}: {why}"));
                    }
                }
            }
        }
    }
    let _ = catch_unwind(AssertUnwindSafe(|| reset(&app)));
    std::fs::write(dir.join("failures.txt"), failures.join("\n")).unwrap();
    eprintln!("{count} pictures, {} failures", failures.len());
    assert!(count > 0, "no picture was drawn");
}
