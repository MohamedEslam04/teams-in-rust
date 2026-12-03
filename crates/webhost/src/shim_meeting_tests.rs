//! The shim in a meeting (side panel, stage), the sign-in window and `getUser`.

use super::*;

const ORIGIN: &str = "https://app.example.com";
const THREAD: &str = "19:meeting_abc@thread.v2";

fn cfg(frame: FrameContext, can_share: bool) -> ShimConfig {
    ShimConfig {
        context: HostContext {
            app_id: "app-1".into(),
            user_object_id: "user-oid".into(),
            user_principal_name: "me@contoso.com".into(),
            user_display_name: "Me".into(),
            tenant_id: "tenant-1".into(),
            meeting: Some(MeetingContext {
                chat_id: THREAD.into(),
                message_id: String::new(),
                can_share_to_stage: can_share,
            }),
            ..HostContext::default()
        },
        allowed_origins: vec![ORIGIN.into()],
        frame_context: frame,
        ..ShimConfig::default()
    }
}

fn request(id: i64, func: &str, args: Value) -> String {
    json!({"id": id, "uuidAsString": format!("uuid-{id}"), "func": func, "args": args}).to_string()
}

fn to(id: i64) -> ReplyTo {
    ReplyTo {
        id,
        uuid: Some(format!("uuid-{id}")),
    }
}

#[test]
fn the_meeting_id_is_teams_base64_of_the_thread() {
    let m = MeetingContext {
        chat_id: THREAD.into(),
        ..MeetingContext::default()
    };
    // btoa("0#19:meeting_abc@thread.v2#0")
    assert_eq!(m.meeting_id(), "MCMxOTptZWV0aW5nX2FiY0B0aHJlYWQudjIjMA==");
    let channel = MeetingContext {
        chat_id: format!("{THREAD};messageid=1700"),
        message_id: "1700".into(),
        ..MeetingContext::default()
    };
    assert_eq!(
        channel.meeting_id(),
        "MCMxOTptZWV0aW5nX2FiY0B0aHJlYWQudjIjMTcwMA==",
        "the thread without its ;messageid part, then the message id"
    );
}

#[test]
fn a_side_panel_app_is_told_its_frame_and_meeting() {
    let c = cfg(FrameContext::SidePanel, true);
    let init = handle(&c, &request(0, "initialize", json!(["2.59.0"])), ORIGIN)
        .reply
        .unwrap();
    assert_eq!(init["args"][0], "sidePanel");
    let runtime: Value = serde_json::from_str(init["args"][2].as_str().unwrap()).unwrap();
    assert!(runtime["supports"]["meeting"].is_object());
    assert!(runtime["supports"]["authentication"].is_object());
    let ctx = handle(&c, &request(1, "getContext", json!([])), ORIGIN)
        .reply
        .unwrap();
    let ctx = &ctx["args"][0];
    assert_eq!(ctx["frameContext"], "sidePanel");
    assert_eq!(ctx["chatId"], THREAD);
    assert_eq!(ctx["meetingId"], "MCMxOTptZWV0aW5nX2FiY0B0aHJlYWQudjIjMA==");
    // The stage too.
    let c = cfg(FrameContext::MeetingStage, false);
    let init = handle(&c, &request(2, "initialize", json!([])), ORIGIN)
        .reply
        .unwrap();
    assert_eq!(init["args"][0], "meetingStage");
}

#[test]
fn a_content_tab_has_no_meeting() {
    let mut c = cfg(FrameContext::Content, false);
    c.context.meeting = None;
    let init = handle(&c, &request(0, "initialize", json!([])), ORIGIN)
        .reply
        .unwrap();
    assert_eq!(init["args"][0], "content");
    let runtime: Value = serde_json::from_str(init["args"][2].as_str().unwrap()).unwrap();
    assert!(runtime["supports"].get("meeting").is_none());
    let ctx = handle(&c, &request(1, "getContext", json!([])), ORIGIN)
        .reply
        .unwrap();
    assert!(ctx["args"][0].get("meetingId").is_none());
    assert!(ctx["args"][0].get("chatId").is_none());
    // Meeting calls outside a meeting frame are "not supported".
    for func in [
        "meeting.shareAppContentToStage",
        "meeting.getAppContentStageSharingCapabilities",
        "meeting.getAppContentStageSharingState",
        "meeting.stopSharingAppContentToStage",
    ] {
        let h = handle(&c, &request(3, func, json!([ORIGIN])), ORIGIN);
        assert_eq!(h.reply.unwrap()["args"][0]["errorCode"], 100, "{func}");
        assert_eq!(h.host, None, "{func}");
    }
}

#[test]
fn get_user_answers_the_signed_in_users_claims() {
    let c = cfg(FrameContext::Content, false);
    let h = handle(&c, &request(4, "authentication.getUser", json!([])), ORIGIN);
    let args = h.reply.unwrap()["args"].clone();
    assert_eq!(args[0], true);
    let p = &args[1];
    assert_eq!(p["oid"], "user-oid");
    assert_eq!(p["tid"], "tenant-1");
    assert_eq!(p["upn"], "me@contoso.com");
    assert_eq!(p["unique_name"], "me@contoso.com");
    assert_eq!(p["name"], "Me");
    // Without a known user the app gets a failure, not empty claims.
    let mut c = c;
    c.context.user_object_id.clear();
    let h = handle(&c, &request(5, "authentication.getUser", json!([])), ORIGIN);
    assert_eq!(h.reply.unwrap()["args"][0], false);
    // Only the app's own origins.
    let h = handle(
        &cfg(FrameContext::Content, false),
        &request(6, "authentication.getUser", json!([])),
        "https://evil.example.invalid",
    );
    assert_eq!(h, Handled::default());
}

#[test]
fn authenticate_asks_for_a_sign_in_window() {
    let c = cfg(FrameContext::SidePanel, false);
    let h = handle(
        &c,
        &request(
            7,
            "authentication.authenticate",
            json!([
                "https://app.example.com/auth-start?m={oauthRedirectMethod}&id={authId}",
                600,
                535,
                false
            ]),
        ),
        ORIGIN,
    );
    assert_eq!(h.reply, None, "answered when the window reports");
    let (req, reply_to) = h.auth.expect("a sign-in window");
    assert_eq!(reply_to, to(7));
    assert!(
        req.url
            .starts_with("https://app.example.com/auth-start?m=web&id="),
        "{}",
        req.url
    );
    assert!(!req.url.contains("{authId}"));
    assert_eq!((req.width, req.height), (Some(600), Some(535)));
    // No size is fine; silly sizes are dropped.
    let h = handle(
        &c,
        &request(
            8,
            "authentication.authenticate",
            json!(["https://login.example.com/x", 5, null]),
        ),
        ORIGIN,
    );
    let (req, _) = h.auth.unwrap();
    assert_eq!((req.width, req.height), (None, None));
}

#[test]
fn authenticate_refuses_external_and_plain_http_pages() {
    let c = cfg(FrameContext::Content, false);
    for args in [
        json!(["https://app.example.com/auth", 600, 400, true]),
        json!(["http://app.example.com/auth", 600, 400, false]),
        json!(["javascript:alert(1)"]),
        json!([]),
    ] {
        let h = handle(
            &c,
            &request(9, "authentication.authenticate", args.clone()),
            ORIGIN,
        );
        assert_eq!(h.auth, None, "{args}");
        let reply = h.reply.expect("refused at once");
        assert_eq!(reply["args"][0], false, "{args}");
        assert!(reply["args"][1].as_str().unwrap().len() > 5);
    }
}

#[test]
fn the_sign_in_window_reports_success_or_failure() {
    let popup = cfg(FrameContext::Authentication, false);
    let init = handle(&popup, &request(0, "initialize", json!([])), ORIGIN)
        .reply
        .unwrap();
    assert_eq!(init["args"][0], "authentication");
    let h = handle(
        &popup,
        &request(
            1,
            "authentication.authenticate.success",
            json!(["the-code"]),
        ),
        ORIGIN,
    );
    assert_eq!(h.reply, None);
    assert_eq!(h.auth_result, Some(Ok("the-code".into())));
    let h = handle(
        &popup,
        &request(
            2,
            "authentication.authenticate.failure",
            json!(["AccessDenied"]),
        ),
        ORIGIN,
    );
    assert_eq!(h.auth_result, Some(Err("AccessDenied".into())));
    let h = handle(
        &popup,
        &request(3, "authentication.authenticate.failure", json!([])),
        ORIGIN,
    );
    assert_eq!(h.auth_result, Some(Err("Failed".into())));
    // A sign-in window cannot open another one, and an app window cannot fake a result.
    let h = handle(
        &popup,
        &request(
            4,
            "authentication.authenticate",
            json!(["https://a.example/x"]),
        ),
        ORIGIN,
    );
    assert_eq!(h.auth, None);
    let app = cfg(FrameContext::SidePanel, false);
    let h = handle(
        &app,
        &request(5, "authentication.authenticate.success", json!(["x"])),
        ORIGIN,
    );
    assert_eq!(h.auth_result, None);
    assert_eq!(
        h.event,
        Some(AppEvent::Unsupported(
            "authentication.authenticate.success".into()
        ))
    );
}

#[test]
fn whiteboards_loading_and_critical_error_messages_are_events_without_a_reply() {
    let c = cfg(FrameContext::SidePanel, false);
    let h = handle(&c, &request(1, "loadingCallback", json!([true])), ORIGIN);
    assert_eq!(h.reply, None);
    assert_eq!(h.event, Some(AppEvent::Success));
    let h = handle(
        &c,
        &request(2, "loadingCallback", json!([false, "no board"])),
        ORIGIN,
    );
    assert_eq!(
        h.event,
        Some(AppEvent::Failure {
            reason: "loadingCallback".into(),
            message: "no board".into()
        })
    );
    let h = handle(
        &c,
        &request(3, "criticalError", json!([{"code": "E1"}])),
        ORIGIN,
    );
    assert_eq!(h.reply, None);
    assert_eq!(
        h.event,
        Some(AppEvent::Failure {
            reason: "criticalError".into(),
            message: r#"[{"code":"E1"}]"#.into()
        })
    );
}

#[test]
fn stage_sharing_capability_follows_the_meeting() {
    for can in [true, false] {
        let h = handle(
            &cfg(FrameContext::SidePanel, can),
            &request(
                1,
                "meeting.getAppContentStageSharingCapabilities",
                json!([]),
            ),
            ORIGIN,
        );
        assert_eq!(
            h.reply.unwrap()["args"],
            json!([null, {"doesAppHaveSharePermission": can}])
        );
    }
}

#[test]
fn sharing_an_own_page_to_the_stage_goes_to_the_host() {
    let c = cfg(FrameContext::SidePanel, true);
    let url = "https://app.example.com/stage?board=1";
    let h = handle(
        &c,
        &request(
            2,
            "meeting.shareAppContentToStage",
            json!([url, {"sharingProtocol": "Collaborative"}]),
        ),
        ORIGIN,
    );
    assert_eq!(h.reply, None, "the host answers");
    let (req, reply_to) = h.host.unwrap();
    assert_eq!(
        req,
        HostRequest::ShareToStage {
            url: url.into(),
            options: json!({"sharingProtocol": "Collaborative"}),
        }
    );
    assert_eq!(reply_to, to(2));
    for (func, want) in [
        (
            "meeting.stopSharingAppContentToStage",
            HostRequest::StopSharingToStage,
        ),
        (
            "meeting.getAppContentStageSharingState",
            HostRequest::StageSharingState,
        ),
    ] {
        let h = handle(&c, &request(3, func, json!([])), ORIGIN);
        assert_eq!(h.host.unwrap().0, want, "{func}");
    }
}

#[test]
fn the_stage_only_shows_the_apps_own_https_pages_when_sharing_is_allowed() {
    let c = cfg(FrameContext::SidePanel, true);
    for url in [
        "https://evil.example.com/x",
        "http://app.example.com/x",
        "https://app.example.com.evil.com/x",
        "javascript:alert(1)",
        "",
    ] {
        let h = handle(
            &c,
            &request(4, "meeting.shareAppContentToStage", json!([url])),
            ORIGIN,
        );
        assert_eq!(h.host, None, "{url}");
        let args = h.reply.unwrap()["args"].clone();
        assert_eq!(args[0]["errorCode"], 4000, "{url}");
        assert_eq!(args[1], Value::Null);
    }
    let h = handle(
        &cfg(FrameContext::SidePanel, false),
        &request(
            5,
            "meeting.shareAppContentToStage",
            json!(["https://app.example.com/x"]),
        ),
        ORIGIN,
    );
    assert_eq!(h.host, None);
    assert_eq!(h.reply.unwrap()["args"][0]["errorCode"], 1000);
}

#[test]
fn host_responses_are_error_then_result() {
    assert_eq!(
        host_response(&to(6), Ok(json!(true))),
        json!({"id": 6, "uuidAsString": "uuid-6", "args": [null, true]})
    );
    assert_eq!(
        host_response(
            &to(7),
            Err(SdkError {
                code: INTERNAL_ERROR,
                message: "no call".into()
            })
        )["args"],
        json!([{"errorCode": 500, "message": "no call"}, null])
    );
}

#[test]
fn meeting_tab_urls_get_the_meeting_and_chat_ids() {
    let c = cfg(FrameContext::SidePanel, true);
    let url = expand_url(
        "https://app.example.com/tab?m={meetingId}&c={chatId}&t={tid}&x={unknown}",
        &c.context,
    );
    assert_eq!(
        url,
        "https://app.example.com/tab?m=MCMxOTptZWV0aW5nX2FiY0B0aHJlYWQudjIjMA%3D%3D\
         &c=19%3Ameeting_abc%40thread.v2&t=tenant-1&x={unknown}"
    );
    // Outside a meeting they stay as they are.
    let mut plain = c.context.clone();
    plain.meeting = None;
    assert_eq!(
        expand_url("https://a.example/?m={meetingId}", &plain),
        "https://a.example/?m={meetingId}"
    );
}
