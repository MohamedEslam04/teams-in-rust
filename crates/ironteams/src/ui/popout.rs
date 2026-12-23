//! "Pop out chat": one chat in a second window (`ChatWindow`). The window shares the engine: its
//! send, reactions and links go through the main window's callbacks. Its message box is the main
//! composer: each window has its own copy of every global, so `mirror` copies what the engine shows
//! in the main window's composer stores into the pop-out's, and the pop-out's composer callbacks
//! are forwarded to the main window's (`forward!`), which `main.rs` wired. One chat is popped out
//! at a time; popping out another replaces it. The split view (`split.rs`) shows a second chat the
//! same way, in a pane of the main window.

use super::{UiHandle, img, model, model_sync, msg, rgb, row_fingerprint, settings, tiles};
use crate::backend::Cmd;
use crate::backend::settings::Look;
use crate::data::{HeaderData, MsgData};
use crate::support::inline_images;
use crate::{
    AiAccessStore, AppWindow, CalStore, ChatWindow, ClipStore, ComposeStore, ComposerApps,
    DictationStore, DriveStore, EmojiApi, FormatApi, GifStore, InlineImageStore, LineApi,
    MediaStore, MentionApi, Msg, PeopleStore, SendStore, SettingsStore, SnippetApi, SnippetStore,
    SpellApi, SplitStore, Theme, VoiceRecStore, VoiceStore,
};
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use tokio::sync::mpsc::UnboundedSender;

/// Forwards callbacks of the pop-out's copy of the global `$g` to the main window's copy, which
/// `main.rs` wired: `on_x => invoke_x(arguments)`. A callback that answers gives the main window's
/// answer (the default once the main window is gone).
macro_rules! forward {
    ($cw:expr, $app:expr, $g:ident: $($on:ident => $invoke:ident($($a:ident),*)),+ $(,)?) => {
        $({
            let main = $app.as_weak();
            $cw.global::<$g>().$on(move |$($a),*| {
                main.upgrade()
                    .map(|app| app.global::<$g>().$invoke($($a),*))
                    .unwrap_or_default()
            });
        })+
    };
}

thread_local! {
    static POPOUT: RefCell<Option<ChatWindow>> = const { RefCell::new(None) };
    /// The engine's command channel (`install`), for the pop-out's own Loop paragraph.
    static CMDS: RefCell<Option<UnboundedSender<Cmd>>> = const { RefCell::new(None) };
    /// The popped-out chat's rows and the print of each (`model_sync`).
    static ROWS: RefCell<Option<model_sync::Synced<Msg>>> =
        const { RefCell::new(None) };
    /// The look Settings applied last, for a popout opened later (each window has its own `Theme`).
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// Settings applied a new look: the popout, open or opened later, follows it.
pub(crate) fn popout_apply_look(lk: &Look) {
    LOOK.with(|l| *l.borrow_mut() = Some(lk.clone()));
    POPOUT.with(|p| {
        if let Some(cw) = p.borrow().as_ref() {
            settings::apply_look(&cw.global::<Theme>(), lk);
        }
    });
}

/// Puts a window in the popout slot, as `popout_open` does.
#[cfg(test)]
pub(crate) fn set_popout_for_test(cw: ChatWindow) {
    POPOUT.with(|p| *p.borrow_mut() = Some(cw));
}

/// Runs `f` on the pop-out window, if one is open (and not being set up right now).
fn with_popout(f: impl FnOnce(&ChatWindow)) {
    POPOUT.with(|p| {
        if let Ok(p) = p.try_borrow()
            && let Some(cw) = p.as_ref()
        {
            f(cw);
        }
    });
}

fn new_window(app: &AppWindow) -> Option<ChatWindow> {
    let cw = ChatWindow::new().ok()?;
    let main = app.as_weak();
    let me = cw.as_weak();
    cw.on_send(move |text| {
        if let (Some(app), Some(cw)) = (main.upgrade(), me.upgrade()) {
            // Chat, the importance chosen in this box, text: the engine sends it to this chat.
            let importance = if cw.get_urgent() {
                "urgent"
            } else if cw.get_important() {
                "high"
            } else {
                ""
            };
            let arg = format!("{}\u{1f}{importance}\u{1f}{text}", cw.get_conv_id());
            app.global::<MediaStore>()
                .invoke_command("popout-send".into(), arg.into());
        }
    });
    wire_composer(app, &cw);
    // The AI access chip of this window sets the level through the main window's store.
    let main = app.as_weak();
    let me = cw.as_weak();
    cw.on_ai_set_level(move |level| {
        if let (Some(app), Some(cw)) = (main.upgrade(), me.upgrade()) {
            let arg = format!("{}\t{level}", cw.get_conv_id());
            app.global::<AiAccessStore>()
                .invoke_command("set-level".into(), arg.into());
        }
    });
    let main = app.as_weak();
    cw.on_react(move |id, key| {
        if let Some(app) = main.upgrade() {
            app.invoke_react(id, key);
        }
    });
    let main = app.as_weak();
    cw.on_open_url(move |u| {
        if let Some(app) = main.upgrade() {
            app.invoke_open_url(u);
        }
    });
    // Pictures and translations of the rows run the main window's media commands.
    let main = app.as_weak();
    cw.global::<MediaStore>().on_command(move |name, arg| {
        if let Some(app) = main.upgrade() {
            app.global::<MediaStore>().invoke_command(name, arg);
        }
    });
    // The Join of a meeting link in a message runs the main window's calendar join.
    let main = app.as_weak();
    cw.global::<CalStore>().on_command(move |name, arg| {
        if let Some(app) = main.upgrade() {
            app.global::<CalStore>().invoke_command(name, arg);
        }
    });
    // Ctrl+C on messages selected across (`msg_select`) copies them through the main window.
    crate::msg_select::wire_popout(&cw);
    // A right button going up opens the "…" menu of the message under the pointer, as in the main
    // window: the message text takes the press itself (`MessagePointer` in `message_row.slint`).
    // The left button selects across messages, as in the main window (`msg_select`).
    {
        use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent};
        use slint::winit_030::{EventResult, WinitWindowAccessor};
        let me = cw.as_weak();
        let left = crate::msg_select::Pointer::default();
        let cursor = std::cell::Cell::new(slint::LogicalPosition::default());
        cw.window().on_winit_window_event(move |win, event| {
            if let WindowEvent::CursorMoved { position, .. } = event {
                let p = position.to_logical::<f32>(f64::from(win.scale_factor()));
                cursor.set(slint::LogicalPosition::new(p.x, p.y));
                if let Some(cw) = me.upgrade() {
                    left.moved(&cw.global::<crate::MsgSelect>(), cursor.get());
                }
            }
            if let WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } = event
                && let Some(cw) = me.upgrade()
            {
                let sel = cw.global::<crate::MsgSelect>();
                if *state == ElementState::Pressed {
                    left.pressed(&sel, cursor.get(), false);
                } else {
                    left.released(&sel);
                }
            }
            if let WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } = event
                && let Some(cw) = me.upgrade()
            {
                let p = cw.global::<crate::MessagePointer>();
                p.set_right_clicks(p.get_right_clicks().wrapping_add(1));
            }
            EventResult::Propagate
        });
    }
    let main = app.as_weak();
    cw.window().on_close_requested(move || {
        if let Some(app) = main.upgrade() {
            // Its box is no longer the one in use; the engine forgets it too.
            if app.global::<ComposeStore>().get_in_use() == "popout" {
                set_in_use(&app, "main");
            }
            app.global::<MediaStore>()
                .invoke_command("popout-close".into(), "".into());
        }
        CloseRequestResponse::HideWindow
    });
    Some(cw)
}

/// The pop-out's message box: its callbacks and those of its composer stores go to the main
/// window's, so the engine hears them as it hears the main window's box (the box in use decides
/// which chat they are for, `ComposeStore`). The Loop paragraph is the window's own.
fn wire_composer(app: &AppWindow, cw: &ChatWindow) {
    forward!(cw, app, EmojiApi:
        on_list => invoke_list(a, b, c),
        on_suggest => invoke_suggest(a, b, c),
        on_insert => invoke_insert(a, b, c),
        on_complete => invoke_complete(a, b, c),
    );
    forward!(cw, app, FormatApi:
        on_apply => invoke_apply(a, b, c, d),
        on_undo => invoke_undo(a, b, c),
        on_redo => invoke_redo(a, b, c),
        on_shortcut => invoke_shortcut(a, b, c, d),
        on_preview => invoke_preview(a),
        on_preview_parts => invoke_preview_parts(a),
        on_preview_plain => invoke_preview_plain(a),
        on_has_format => invoke_has_format(a),
    );
    forward!(cw, app, LineApi:
        on_split => invoke_split(a),
        on_join => invoke_join(a),
        on_update => invoke_update(a, b),
        on_line_count => invoke_line_count(a),
        on_line_of => invoke_line_of(a, b),
        on_column_of => invoke_column_of(a, b),
        on_offset_of => invoke_offset_of(a, b, c),
        on_line_length => invoke_line_length(a, b),
        on_splice => invoke_splice(a, b, c, d),
        on_vertical => invoke_vertical(a, b, c),
        on_direction => invoke_direction(a, b),
        on_step => invoke_step(a, b, c, d),
        on_printable => invoke_printable(a),
        on_image_slot => invoke_image_slot(a),
        on_has_images => invoke_has_images(a),
        on_paste_too_long => invoke_paste_too_long(a),
    );
    forward!(cw, app, MentionApi:
        on_active => invoke_active(a, b),
        on_query => invoke_query(a, b),
        on_complete => invoke_complete(a, b, c),
        on_backspace => invoke_backspace(a, b, c),
    );
    forward!(cw, app, SnippetApi:
        on_active => invoke_active(a, b),
        on_matches => invoke_matches(a, b, c),
        on_complete => invoke_complete(a, b, c),
    );
    forward!(cw, app, SpellApi:
        on_check => invoke_check(a, b, c, d),
        on_suggest => invoke_suggest(a),
        on_stable => invoke_stable(a, b),
        on_replace => invoke_replace(a, b, c, d),
        on_add_word => invoke_add_word(a),
    );
    forward!(cw, app, SendStore:
        on_day_label => invoke_day_label(a),
        on_time_label => invoke_time_label(a),
        on_resolve => invoke_resolve(a, b),
        on_when_label => invoke_when_label(a),
        on_parse_time => invoke_parse_time(a),
        on_month_cells => invoke_month_cells(a),
        on_month_title => invoke_month_title(a),
        on_month_of => invoke_month_of(a),
        on_month_ok => invoke_month_ok(a),
        on_command => invoke_command(a, b),
    );
    forward!(cw, app, GifStore: on_command => invoke_command(a, b));
    forward!(cw, app, PeopleStore: on_command => invoke_command(a, b));
    forward!(cw, app, ComposerApps: on_command => invoke_command(a, b));
    forward!(cw, app, ComposeStore: on_choose => invoke_choose(a, b));
    forward!(cw, app, VoiceRecStore:
        on_start => invoke_start(),
        on_pause => invoke_pause(),
        on_resume => invoke_resume(),
        on_discard => invoke_discard(),
        on_send => invoke_send(),
        on_preview_toggle => invoke_preview_toggle(),
        on_preview_seek => invoke_preview_seek(a),
    );
    forward!(cw, app, DictationStore:
        on_toggle => invoke_toggle(),
        on_cancel => invoke_cancel(),
    );
    forward!(cw, app, ClipStore:
        on_open => invoke_open(),
        on_record => invoke_record(),
        on_stop => invoke_stop(),
        on_retake => invoke_retake(),
        on_cancel => invoke_cancel(),
        on_send => invoke_send(),
        on_play_take => invoke_play_take(),
        on_play => invoke_play(a),
    );
    // The send-time picker's quick choices are worked out for the main window's store.
    let (main, me) = (app.as_weak(), cw.as_weak());
    cw.global::<SendStore>().on_refresh(move || {
        if let (Some(app), Some(cw)) = (main.upgrade(), me.upgrade()) {
            let s = app.global::<SendStore>();
            s.invoke_refresh();
            cw.global::<SendStore>().set_quick(s.get_quick());
        }
    });
    // The box's own callbacks, as the main window's composer reports them.
    macro_rules! to_main {
        ($($on:ident => $invoke:ident($($a:ident),*)),+ $(,)?) => {
            $({
                let main = app.as_weak();
                cw.$on(move |$($a),*| {
                    if let Some(app) = main.upgrade() {
                        app.$invoke($($a),*);
                    }
                });
            })+
        };
    }
    to_main!(
        on_draft_edited => invoke_draft_edited(t),
        on_typing_tick => invoke_typing_tick(),
        on_paste_image => invoke_paste_image(),
        on_remove_attachment => invoke_remove_attachment(i),
        on_attach_image => invoke_attach_image(),
        on_attach_file => invoke_attach_file(),
        on_emoji_used => invoke_emoji_used(e),
    );
    // The preferences change in the main window's box too.
    let main = app.as_weak();
    cw.on_set_enter_sends(move |on| {
        if let Some(app) = main.upgrade() {
            app.set_enter_sends(on);
            app.invoke_set_enter_sends(on);
        }
    });
    let main = app.as_weak();
    cw.on_skin_tone_changed(move |t| {
        if let Some(app) = main.upgrade() {
            app.set_skin_tone(t);
            app.invoke_skin_tone_changed(t);
        }
    });
    // "Attach cloud files": the OneDrive picker opens in the main window.
    let main = app.as_weak();
    cw.on_attach_cloud(move || {
        if let Some(app) = main.upgrade() {
            app.global::<DriveStore>()
                .invoke_command("pick-begin".into(), "attach".into());
        }
    });
    crate::loop_compose::install_local(cw);
    if let Some(tx) = CMDS.with(|c| c.borrow().clone()) {
        crate::loop_compose::wire(cw, tx);
    }
}

/// Copies what the engine shows in the main window's composer stores into the pop-out's own
/// copies: the chips, the composer preferences, the voice message and clip recorders, the GIF and
/// apps pickers, the @mention list, the snippets, the spell checker, the images in the text and
/// how messages are drawn.
/// What the pop-out's box changes itself (the chosen send time, the GIF tab, its cursor, its Loop
/// paragraph) stays its own. Run whenever the engine changes one of them.
pub(crate) fn mirror(app: &AppWindow) {
    with_popout(|cw| mirror_into(app, cw));
}

fn mirror_into(app: &AppWindow, cw: &ChatWindow) {
    cw.set_pending_attachments(app.get_pending_attachments());
    cw.set_enter_sends(app.get_enter_sends());
    cw.set_skin_tone(app.get_skin_tone());
    cw.set_recent_emoji(app.get_recent_emoji());
    let (a, b) = (app.global::<VoiceRecStore>(), cw.global::<VoiceRecStore>());
    b.set_state(a.get_state());
    b.set_elapsed_ms(a.get_elapsed_ms());
    b.set_levels(a.get_levels());
    b.set_preview_playing(a.get_preview_playing());
    b.set_preview_ms(a.get_preview_ms());
    b.set_problem(a.get_problem());
    let (a, b) = (app.global::<ClipStore>(), cw.global::<ClipStore>());
    b.set_state(a.get_state());
    b.set_elapsed_ms(a.get_elapsed_ms());
    b.set_limit_ms(a.get_limit_ms());
    b.set_picture(a.get_picture());
    b.set_has_picture(a.get_has_picture());
    b.set_can_record(a.get_can_record());
    b.set_problem(a.get_problem());
    let (a, b) = (app.global::<GifStore>(), cw.global::<GifStore>());
    b.set_items(a.get_items());
    b.set_status(a.get_status());
    let (a, b) = (app.global::<ComposerApps>(), cw.global::<ComposerApps>());
    b.set_open(a.get_open());
    b.set_commands(a.get_commands());
    b.set_command_key(a.get_command_key());
    b.set_command_title(a.get_command_title());
    b.set_app_name(a.get_app_name());
    b.set_placeholder(a.get_placeholder());
    b.set_loading(a.get_loading());
    b.set_searching(a.get_searching());
    b.set_status(a.get_status());
    b.set_results(a.get_results());
    b.set_cards(a.get_cards());
    b.set_note(a.get_note());
    let (a, b) = (app.global::<PeopleStore>(), cw.global::<PeopleStore>());
    b.set_mention_items(a.get_mention_items());
    b.set_mention_loading(a.get_mention_loading());
    b.set_receipts_on(a.get_receipts_on());
    cw.global::<SnippetStore>()
        .set_items(app.global::<SnippetStore>().get_items());
    cw.global::<SpellApi>()
        .set_generation(app.global::<SpellApi>().get_generation());
    cw.global::<InlineImageStore>()
        .set_images(app.global::<InlineImageStore>().get_images());
    let (a, b) = (app.global::<SettingsStore>(), cw.global::<SettingsStore>());
    b.set_check_spelling(a.get_check_spelling());
    b.set_dictation(a.get_dictation());
    cw.global::<VoiceStore>()
        .set_stt_installed(app.global::<VoiceStore>().get_stt_installed());
    message_prefs_into(app, cw);
    dictation_into(app, cw);
}

/// The message style and the photo, time stamp and reaction switches, copied into the pop-out so
/// its rows are drawn as the main window's are. Settings runs it whenever one of them changes.
pub(crate) fn mirror_message_prefs(app: &AppWindow) {
    with_popout(|cw| message_prefs_into(app, cw));
}

fn message_prefs_into(app: &AppWindow, cw: &ChatWindow) {
    let (a, b) = (app.global::<SettingsStore>(), cw.global::<SettingsStore>());
    b.set_message_style(a.get_message_style());
    b.set_show_avatars(a.get_show_avatars());
    b.set_show_timestamps(a.get_show_timestamps());
    b.set_show_reactions(a.get_show_reactions());
}

/// The dictation panel's state (`DictationStore`), copied into the pop-out window: alone, as it
/// changes ten times a second while a dictation runs.
pub(crate) fn mirror_dictation(app: &AppWindow) {
    with_popout(|cw| dictation_into(app, cw));
}

fn dictation_into(app: &AppWindow, cw: &ChatWindow) {
    let (a, b) = (
        app.global::<DictationStore>(),
        cw.global::<DictationStore>(),
    );
    b.set_state(a.get_state());
    b.set_phase(a.get_phase());
    b.set_progress(a.get_progress());
    b.set_elapsed_ms(a.get_elapsed_ms());
    b.set_level(a.get_level());
    b.set_preview(a.get_preview());
    b.set_uncertain(a.get_uncertain());
    b.set_left(a.get_left());
}

/// Shows `which` as the box in use in the main window and in the pop-out.
fn set_in_use(app: &AppWindow, which: &str) {
    app.global::<ComposeStore>().set_in_use(which.into());
    with_popout(|cw| cw.global::<ComposeStore>().set_in_use(which.into()));
}

/// The AI access chip of a second chat `conv`, from the main window's `AiAccessStore`: available
/// when this build has the feature and the chat is a chat, the level of this chat (a
/// conversation that is not in the store's rows is Blocked), and why it is paused.
fn ai_access_of(app: &AppWindow, conv: &str) -> (bool, String, &'static str) {
    let store = app.global::<AiAccessStore>();
    let key = match mcp::Resource::from_conversation_id(conv) {
        Ok(mcp::Resource::Chat(k)) => Some(k),
        _ => None,
    };
    let level = key
        .as_deref()
        .and_then(|k| {
            store
                .get_rows()
                .iter()
                .find(|r| r.id.as_str() == k)
                .map(|r| r.level.to_string())
        })
        .unwrap_or_else(|| "blocked".to_string());
    let paused = if store.get_master_paused() {
        "Paused by master switch"
    } else if store.get_account_paused() {
        "Paused for this account"
    } else {
        ""
    };
    (store.get_available() && key.is_some(), level, paused)
}

/// Fills the AI access chips of the second chats: the pop-out's (it has globals of its own, so it
/// cannot read the main window's store) and the split pane's (`SplitStore`). Run when either
/// opens a chat and whenever the store changes.
pub(crate) fn sync_ai_access(app: &AppWindow) {
    POPOUT.with(|p| {
        let p = p.borrow();
        let Some(cw) = p.as_ref() else { return };
        let (available, level, paused) = ai_access_of(app, cw.get_conv_id().as_str());
        cw.set_ai_available(available);
        cw.set_ai_level(level.into());
        cw.set_ai_paused_text(paused.into());
    });
    let split = app.global::<SplitStore>();
    if split.get_open() {
        let (available, level, paused) = ai_access_of(app, split.get_conv_id().as_str());
        split.set_ai_available(available);
        split.set_ai_level(level.into());
        split.set_ai_paused_text(paused.into());
    }
}

impl UiHandle {
    /// Opens (or reuses) the chat window for `conv`.
    pub fn popout_open(&self, conv: String, title: String) {
        self.run(move |app| {
            POPOUT.with(|p| {
                let mut p = p.borrow_mut();
                if p.is_none() {
                    *p = new_window(&app);
                }
                let Some(cw) = p.as_ref() else { return };
                LOOK.with(|l| {
                    if let Some(lk) = l.borrow().as_ref() {
                        settings::apply_look(&cw.global::<Theme>(), lk);
                    }
                });
                cw.global::<SettingsStore>()
                    .set_wheel_speed(app.global::<SettingsStore>().get_wheel_speed());
                cw.global::<SettingsStore>()
                    .set_quick_reactions(app.global::<SettingsStore>().get_quick_reactions());
                if cw.get_conv_id().as_str() != conv {
                    cw.set_draft("".into());
                    cw.set_important(false);
                    cw.set_urgent(false);
                    cw.set_avatar(Default::default());
                    cw.set_has_avatar(false);
                    cw.set_tiles(Default::default());
                    cw.set_initials("".into());
                    cw.set_kind("".into());
                    cw.set_person("".into());
                    cw.set_presence("".into());
                    // The next messages are a new chat's: they start at the newest one.
                    cw.set_messages(model(Vec::new()));
                }
                cw.set_conv_id(conv.into());
                cw.set_chat_title(title.into());
                cw.global::<ComposeStore>()
                    .set_in_use(app.global::<ComposeStore>().get_in_use());
                mirror_into(&app, cw);
                let _ = cw.show();
                cw.set_scroll_tick(cw.get_scroll_tick() + 1);
                cw.set_focus_tick(cw.get_focus_tick() + 1);
            });
            sync_ai_access(&app);
        });
    }

    /// The popped-out chat's header: its photo or initials, and a 1:1 chat's person and presence.
    pub fn popout_header(&self, h: HeaderData) {
        self.run(move |_| {
            with_popout(|cw| {
                if cw.get_conv_id().as_str() != h.id {
                    return;
                }
                let (avatar, has) = img(&h.avatar);
                if !h.title.is_empty() {
                    cw.set_chat_title(h.title.as_str().into());
                }
                cw.set_avatar(avatar);
                cw.set_has_avatar(has);
                cw.set_tiles(tiles(&h.tiles));
                cw.set_initials(h.initials.as_str().into());
                cw.set_avatar_color(rgb(h.color));
                cw.set_kind(h.kind.as_str().into());
                cw.set_person(h.person.as_str().into());
                cw.set_presence(h.presence.as_str().into());
            });
        });
    }

    /// The messages of the popped-out chat.
    pub fn popout_messages(&self, msgs: Vec<MsgData>) {
        self.run(move |_| {
            POPOUT.with(|p| {
                if let Some(cw) = p.borrow().as_ref() {
                    let first = cw.get_messages().row_count() == 0;
                    ROWS.with(|cell| {
                        patch_rows(cell, &cw.get_messages(), |m| cw.set_messages(m), msgs)
                    });
                    if first {
                        // A chat just opened: at its newest message, like the main view.
                        cw.set_scroll_tick(cw.get_scroll_tick() + 1);
                    }
                }
            });
        });
    }
}

/// Shows `msgs` in the list whose model is `shown`, through the model kept in `rows` (`set` puts
/// it in place of a model set elsewhere, such as the empty one of a newly opened chat). Patched,
/// not replaced: a new model built every row again and the list jumped for every avatar or
/// reaction the engine drew.
pub(super) fn patch_rows(
    rows: &RefCell<Option<model_sync::Synced<Msg>>>,
    shown: &ModelRc<Msg>,
    set: impl FnOnce(ModelRc<Msg>),
    msgs: Vec<MsgData>,
) {
    let new = msgs
        .into_iter()
        .map(|m| ((m.id.clone(), row_fingerprint::of(&m)), m))
        .collect();
    let mut rows = rows.borrow_mut();
    let (m, prints) = rows.get_or_insert_with(|| (Rc::new(VecModel::default()), vec![]));
    if !model_sync::is_shown(shown, m) {
        m.set_vec(vec![]);
        prints.clear();
        set(ModelRc::from(m.clone()));
    }
    model_sync::patch(m, prints, new, msg);
}

/// Wires the message box in use (`ComposeStore`): a box used (in either window) becomes the box
/// in use in both windows, and the engine writes the composer paths to its chat
/// (`Cmd::ComposeTo`; "main" is the open chat's). Keeps the command channel for the pop-out.
pub(crate) fn install(app: &AppWindow, tx: UnboundedSender<Cmd>) {
    CMDS.with(|c| *c.borrow_mut() = Some(tx.clone()));
    let weak = app.as_weak();
    app.global::<ComposeStore>().on_choose(move |which, conv| {
        if let Some(app) = weak.upgrade() {
            set_in_use(&app, &which);
        }
        let to = (which != "main" && !conv.is_empty()).then(|| conv.to_string());
        let _ = tx.send(Cmd::ComposeTo(to));
    });
}

/// Puts `text` in the pop-out window's box when it shows `conv` (`UiHandle::second_draft`), with
/// the cursor at its end.
pub(crate) fn set_draft(conv: &str, text: &str) {
    with_popout(|cw| {
        if cw.get_conv_id().as_str() == conv {
            cw.set_draft(text.into());
            cw.set_cursor_tick(cw.get_cursor_tick() + 1);
        }
    });
}

/// Whether the pop-out window's box, when it shows `conv`, has text or the keyboard; `None` when
/// it does not show it.
pub(crate) fn box_in_use(conv: &str) -> Option<bool> {
    let mut found = None;
    with_popout(|cw| {
        if cw.get_conv_id().as_str() == conv {
            found = Some(!cw.get_draft().is_empty() || cw.get_typing());
        }
    });
    found
}

/// Puts the line of an image into the pop-out window's box at its cursor when it shows `conv`
/// (`UiHandle::insert_inline_image`), as the main window's box does; false when it does not.
pub(crate) fn insert_inline_image(conv: &str, slot: u32) -> bool {
    edit_at_caret(conv, |draft, caret| {
        inline_images::insert(draft, caret, slot)
    })
}

/// Edits the pop-out window's box at its cursor, as one edit, when the window shows `conv` (an
/// inline image's line, a dictated text); false when it does not show that chat.
pub(crate) fn edit_at_caret(conv: &str, edit: impl FnOnce(&str, usize) -> (String, usize)) -> bool {
    let mut done = false;
    with_popout(|cw| {
        if cw.get_conv_id().as_str() != conv {
            return;
        }
        let store = cw.global::<InlineImageStore>();
        let caret = usize::try_from(store.get_caret()).unwrap_or(0);
        let (text, caret) = edit(&cw.get_draft(), caret);
        let caret = i32::try_from(caret).unwrap_or(i32::MAX);
        cw.set_draft(text.into());
        store.set_caret(caret);
        store.set_place(caret);
        store.set_place_tick(store.get_place_tick() + 1);
        let weak = cw.as_weak();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let Some(cw) = weak.upgrade() {
                cw.invoke_draft_edited(cw.get_draft());
            }
        });
        done = true;
    });
    done
}

/// The send time chosen for the box in use: the pop-out's own `SendStore` while its box is in use
/// (`UiHandle::schedule_choice`); false when it is not.
pub(crate) fn schedule_choice(app: &AppWindow, at: &str, label: &str) -> bool {
    if app.global::<ComposeStore>().get_in_use() != "popout" {
        return false;
    }
    let mut done = false;
    with_popout(|cw| {
        let s = cw.global::<SendStore>();
        s.set_schedule_at(at.into());
        s.set_schedule_label(label.into());
        done = true;
    });
    done
}

#[cfg(test)]
pub(crate) fn popout_window() -> Option<ChatWindow> {
    POPOUT.with(|p| p.borrow().as_ref().map(|w| w.clone_strong()))
}
