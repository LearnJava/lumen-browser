//! DEVX-14: `resource://x-display-list`/`x-computed-style` in MCP, plus
//! `resource://layout`/`resource://network` wired to the live window.
//!
//! Covers the DoD from `docs/tasks/p1-introspection-track.md` §DEVX-14:
//! `BrowserSession::display_list()` (whole-page, unlike the already-covered
//! `display_list_scoped` from DEVX-12) and `LiveWindowSession`'s new
//! `layout_snapshot()`/`network_log()` round-trips through the automation
//! channel instead of returning their old hardcoded-empty defaults.
#![cfg(all(feature = "v8", feature = "cpu-render"))]

use lumen_driver::{
    AutomationCommand, AutomationHandle, AutomationReply, BoxModel, BrowserSession,
    InProcessSession, InterceptRequestOverride, LiveWindowSession, NetworkEntry, WinitSession,
};

#[test]
fn display_list_contains_commands_from_the_whole_page_unlike_the_scoped_variant() {
    let mut session = InProcessSession::new();
    session
        .navigate_html(
            r#"<html><body style="margin:0">
                 <div id="a" style="width:10px;height:10px;background:blue"></div>
                 <div id="b" style="width:10px;height:10px;background:red"></div>
               </body></html>"#,
        )
        .expect("navigate_html failed");

    let dump = session.display_list().expect("display_list failed");
    assert!(dump.contains("#0000ffff"), "expected #a's color in the whole-page dump:\n{dump}");
    assert!(dump.contains("#ff0000ff"), "expected #b's color in the whole-page dump:\n{dump}");

    // The scoped variant (DEVX-12), by contrast, must exclude the sibling.
    let scoped = session.display_list_scoped("#b").expect("display_list_scoped failed");
    assert!(!scoped.contains("#0000ffff"), "scoped dump must not include #a's color:\n{scoped}");
}

#[test]
fn winit_session_display_list_contains_page_commands() {
    let mut session = WinitSession::new();
    session
        .navigate_html(r#"<div style="width:10px;height:10px;background:lime"></div>"#)
        .expect("navigate_html failed");

    let dump = session.display_list().expect("display_list failed");
    assert!(dump.contains("FillRect"), "expected a fill command in the dump:\n{dump}");
}

/// MCP-TOTAL-S7g-2: the override payload the fake live window echoes —
/// `matched` in the reply is true iff the command carried exactly these
/// fields, so the round-trip test doubles as a field-by-field comparison.
fn s7g2_expected() -> InterceptRequestOverride {
    InterceptRequestOverride {
        url: Some("http://example.test/moved".into()),
        method: Some("POST".into()),
        headers: vec![("X-Probe".to_owned(), "1".to_owned())],
        body: Some("cGF5bG9hZA==".to_owned()), // "payload"
        status: None,
    }
}

/// MCP-TOTAL-S7g-3: the response-half payload the fake also echoes —
/// `status` plus a header pair, the fields a `continueResponse` decision
/// carries.
fn s7g3_expected() -> InterceptRequestOverride {
    InterceptRequestOverride {
        status: Some(404),
        headers: vec![("X-Probe".to_owned(), "s7g3".to_owned())],
        ..InterceptRequestOverride::default()
    }
}

/// HTTP-AUTH-LIVE-2: the auth decision the fake echoes — `matched` in the
/// reply is true iff the command carried exactly this action.
fn auth_expected() -> lumen_driver::AuthAction {
    lumen_driver::AuthAction::Provide { username: "alice".into(), password: "s3cret".into() }
}

/// A fake "live window" answering `LayoutSnapshot`/`NetworkLog`/`DisplayList`/
/// `DisplayListScoped` from a background thread, the same pattern
/// `lumen-bidi-server`'s `fake_live_session` uses for BiDi-relevant commands —
/// here for the DEVX-14/S2b wired MCP-relevant ones.
fn fake_live_session(boxes: Vec<BoxModel>, entries: Vec<NetworkEntry>) -> LiveWindowSession {
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::LayoutSnapshot => AutomationReply::LayoutSnapshot(boxes.clone()),
                AutomationCommand::NetworkLog => AutomationReply::NetworkLog(entries.clone()),
                AutomationCommand::DisplayList => AutomationReply::DisplayList("whole-page dump".into()),
                AutomationCommand::MemReport => AutomationReply::MemReport("MEM_REPORT dl_cmds=0".into()),
                AutomationCommand::FrameStats => AutomationReply::FrameStats("FRAME_STATS shown=1 capacity=120 recorded=1".into()),
                AutomationCommand::FontStats => AutomationReply::FontStats(
                    "glyph_atlas: glyphs 4 / 0.4 KiB glyphs of 256 KiB texture | inserts 4 hits 1 rejected 0 out_of_space 0 evicted 0 resets 0\nfaces: 1".into(),
                ),
                AutomationCommand::AnimationList => {
                    AutomationReply::AnimationList(
                        r#"[{"kind":"script","node":4,"pseudo":null,"property":"opacity","state":"running"}]"#.into(),
                    )
                }
                AutomationCommand::StyleSheets => {
                    AutomationReply::StyleSheets(
                        r#"[{"node":3,"href":null,"disabled":false,"media":"","rules":2},{"node":5,"href":"http://localhost/example.css","disabled":false,"media":"print","rules":0}]"#.into(),
                    )
                }
                // MCP-TOTAL-S7g-1: echo the id through — the round-trip test
                // sees the request id survive the channel.
                AutomationCommand::ResponseBody { request_id } => {
                    AutomationReply::ResponseBody(format!("body-of-{request_id}"))
                }
                // MCP-TOTAL-S7h: echo the path through — pages equal the path
                // length, so the round-trip test sees the path survive the
                // channel.
                AutomationCommand::PrintToPdf { path } => {
                    AutomationReply::PrintToPdf(path.len() as u32)
                }
                AutomationCommand::DisplayListScoped { selector } => {
                    AutomationReply::DisplayList(format!("scoped [{selector}] dump"))
                }
                // MCP-TOTAL-S2c: echo the selectors back so the round-trip test
                // can see they reached the arm.
                AutomationCommand::LayoutSnapshotScoped { selector } => {
                    AutomationReply::LayoutSnapshot(vec![BoxModel {
                        node_id: 7,
                        tag_name: format!("scoped [{selector}]"),
                        border_box: lumen_core::geom::Rect::ZERO,
                        margin_box: lumen_core::geom::Rect::ZERO,
                    }])
                }
                AutomationCommand::QueryScoped { root_selector, selector } => {
                    AutomationReply::Query(vec![lumen_driver::NodeRef {
                        node_id: 9,
                        tag_name: format!("a within [{root_selector}]"),
                        text_content: format!("matched [{selector}]"),
                        bounding_rect: lumen_core::geom::Rect::ZERO,
                    }])
                }
                // MCP-TOTAL-S2d: canned answers echoing the selector through,
                // so the round-trip test sees both the selector and the
                // payload survive the channel.
                AutomationCommand::ComputedStyle { selector } => {
                    AutomationReply::ComputedStyle(Some(lumen_driver::ComputedProperties {
                        properties: [("color".to_string(), format!("scoped [{selector}]"))].into(),
                    }))
                }
                AutomationCommand::ExplainElement { selector } => {
                    AutomationReply::ExplainElement(lumen_driver::ExplainElement {
                        in_dom: true,
                        heuristic: Some(format!("scoped [{selector}]")),
                        ..Default::default()
                    })
                }
                AutomationCommand::ExplainPage => AutomationReply::ExplainPage(lumen_driver::ExplainPage {
                    box_count: 5,
                    ..Default::default()
                }),
                // MCP-TOTAL-S2e: canned answers echoing the selector/code
                // through, so the round-trip test sees them survive the channel.
                AutomationCommand::ScreenshotScoped { selector } => {
                    AutomationReply::Screenshot(format!("png [{selector}]").into_bytes())
                }
                AutomationCommand::RelayoutScoped { selector: _ } => AutomationReply::Ack,
                AutomationCommand::EvalScoped { selector, code } => {
                    AutomationReply::Eval(format!("eval [{selector}] [{code}]"))
                }
                // MCP-TOTAL-S7g-2/S7g-3: `matched` echoes whether the
                // overrides survived the channel equal to one of the expected
                // payloads — the round-trip test reads it as a field-by-field
                // comparison.
                AutomationCommand::ResolveIntercept { overrides, .. } => {
                    AutomationReply::InterceptResolved(overrides == s7g2_expected() || overrides == s7g3_expected())
                }
                // HTTP-AUTH-LIVE-2: the auth decision rides to the fake too —
                // `matched` echoes the provide action field-by-field.
                AutomationCommand::ResolveAuthIntercept { action, .. } => {
                    AutomationReply::InterceptResolved(action == auth_expected())
                }
                _ => AutomationReply::Error("unsupported in fake_live_session".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

#[test]
fn live_window_layout_snapshot_round_trips_through_automation_channel() {
    let boxes = vec![BoxModel {
        node_id: 1,
        tag_name: "div".to_string(),
        border_box: lumen_core::geom::Rect::new(0.0, 0.0, 10.0, 10.0),
        margin_box: lumen_core::geom::Rect::new(0.0, 0.0, 10.0, 10.0),
    }];
    let session = fake_live_session(boxes, Vec::new());
    let got = session.layout_snapshot().expect("layout_snapshot failed");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag_name, "div");
}

#[test]
fn live_window_network_log_round_trips_through_automation_channel() {
    let entries = vec![NetworkEntry {
        url: "https://example.com/".to_string(),
        method: "GET".to_string(),
        status: 200,
        size_bytes: 0,
        // MCP-TOTAL-S5a: blocked/failed/reason/duration_ms ride the same wire.
        blocked: false,
        failed: false,
        reason: None,
        duration_ms: Some(42),
        // MCP-TOTAL-S7g-1: the chokepoint request id rides along too.
        request_id: Some("req-1".to_string()),
    }];
    let session = fake_live_session(Vec::new(), entries);
    let got = session.network_log().expect("network_log failed");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].url, "https://example.com/");
    assert_eq!(got[0].status, 200);
    assert_eq!(got[0].duration_ms, Some(42));
    assert_eq!(got[0].request_id.as_deref(), Some("req-1"));
}

/// MCP-TOTAL-S5a: wire payloads recorded before the new fields existed (and
/// headless sessions that never fill them) deserialize with serde defaults.
#[test]
fn network_entry_deserializes_without_the_new_fields() {
    let entry: NetworkEntry = serde_json::from_str(
        r#"{"url":"https://example.com/","method":"GET","status":200,"size_bytes":10}"#,
    )
    .expect("old wire payload must deserialize");
    assert!(!entry.blocked);
    assert!(!entry.failed);
    assert_eq!(entry.reason, None);
    assert_eq!(entry.duration_ms, None);
    assert_eq!(entry.request_id, None, "MCP-TOTAL-S7g-1: old payloads read the serde default");
}

/// MCP-TOTAL-S2b: both display-list reads round-trip through the automation
/// channel — the whole-page dump verbatim, the scoped one carrying the
/// selector through to the arm.
#[test]
fn live_window_display_list_round_trips_through_automation_channel() {
    let session = fake_live_session(Vec::new(), Vec::new());
    assert_eq!(session.display_list().expect("display_list failed"), "whole-page dump");
    assert_eq!(
        session.display_list_scoped("#b").expect("display_list_scoped failed"),
        "scoped [#b] dump"
    );
}

/// MCP-TOTAL-S5b: the memory report round-trips through the automation
/// channel; a headless session answers the honest "live window only" error
/// (the trait default — headless sessions collect no mem report).
#[test]
fn live_window_mem_report_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    assert_eq!(
        session.mem_report().expect("mem_report failed"),
        "MEM_REPORT dl_cmds=0"
    );

    let headless = InProcessSession::new();
    let err = headless.mem_report().expect_err("headless mem_report must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S7g-1: the response body round-trips through the automation
/// channel carrying the chokepoint request id; a headless session answers
/// the honest "live window only" error (the trait default — headless
/// sessions buffer no response bodies).
#[test]
fn live_window_response_body_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    assert_eq!(
        session.response_body("req-5").expect("response_body failed"),
        "body-of-req-5"
    );

    let headless = InProcessSession::new();
    let err = headless.response_body("req-5").expect_err("headless response_body must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S5c: the frame-stats resource round-trips through the
/// automation channel; a headless session answers the honest "live window
/// only" error (the trait default — headless sessions count no frames).
#[test]
fn live_window_frame_stats_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    assert_eq!(
        session.frame_stats().expect("frame_stats failed"),
        "FRAME_STATS shown=1 capacity=120 recorded=1"
    );

    let headless = InProcessSession::new();
    let err = headless.frame_stats().expect_err("headless frame_stats must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S5e: the font-stats resource round-trips through the
/// automation channel; a headless session answers the honest "live window
/// only" error (the trait default — headless sessions hold no glyph atlas).
#[test]
fn live_window_font_stats_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let stats = session.font_stats().expect("font_stats failed");
    assert!(
        stats.contains("glyph_atlas:") && stats.contains("faces: 1"),
        "expected atlas counters + faces in: {stats}"
    );

    let headless = InProcessSession::new();
    let err = headless.font_stats().expect_err("headless font_stats must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S5d: the tracked-animations resource round-trips through the
/// automation channel; a headless session answers the honest "live window
/// only" error (the trait default — headless sessions track no animations).
#[test]
fn live_window_animation_list_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let list = session.animation_list().expect("animation_list failed");
    let entries = serde_json::from_str::<serde_json::Value>(&list).expect("not JSON");
    assert_eq!(entries[0]["kind"], "script");
    assert_eq!(entries[0]["state"], "running");

    let headless = InProcessSession::new();
    let err = headless.animation_list().expect_err("headless animation_list must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S5f: the stylesheets resource round-trips through the
/// automation channel; a headless session answers the honest "live window
/// only" error (the trait default — headless sessions serve no JS registry).
#[test]
fn live_window_stylesheets_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let list = session.stylesheets().expect("stylesheets failed");
    let entries = serde_json::from_str::<serde_json::Value>(&list).expect("not JSON");
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["href"], serde_json::Value::Null);
    assert_eq!(entries[1]["media"], "print");

    let headless = InProcessSession::new();
    let err = headless.stylesheets().expect_err("headless stylesheets must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S7h: the PDF export round-trips through the automation channel
/// carrying the output path; a headless session answers the honest "live
/// window only" error (the trait default — headless sessions render nothing).
#[test]
fn live_window_print_to_pdf_round_trips_and_headless_errors() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let pages = session.print_to_pdf("output.pdf").expect("print_to_pdf failed");
    assert_eq!(pages, "output.pdf".len() as u32);

    let headless = InProcessSession::new();
    let err = headless.print_to_pdf("output.pdf").expect_err("headless print_to_pdf must be an error");
    assert!(err.to_string().contains("только для живого окна"), "wrong error: {err}");
}

/// MCP-TOTAL-S2c: the scoped layout snapshot and the subtree-scoped query
/// round-trip through the automation channel, carrying the selectors through
/// to the arm.
#[test]
fn live_window_scoped_layout_and_query_round_trip_through_automation_channel() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let boxes = session.layout_snapshot_scoped("#box").expect("layout_snapshot_scoped failed");
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0].tag_name, "scoped [#box]");
    let nodes = session.query_scoped("#box", "a").expect("query_scoped failed");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].tag_name, "a within [#box]");
    assert_eq!(nodes[0].text_content, "matched [a]");
}

/// MCP-TOTAL-S2d: computed style and both explain reads round-trip through
/// the automation channel, carrying the selector through to the arm.
#[test]
fn live_window_computed_style_and_explain_round_trip_through_automation_channel() {
    let session = fake_live_session(Vec::new(), Vec::new());
    let props = session.computed_style("#box").expect("computed_style failed").expect("Some");
    assert_eq!(props.properties["color"], "scoped [#box]");
    let chain = session.explain_element("#box").expect("explain_element failed");
    assert!(chain.in_dom);
    assert_eq!(chain.heuristic.as_deref(), Some("scoped [#box]"));
    let page = session.explain_page().expect("explain_page failed");
    assert_eq!(page.box_count, 5);
}

/// MCP-TOTAL-S2e: the scoped screenshot, relayout and eval round-trip through
/// the automation channel — the PNG bytes and the eval JSON verbatim, the
/// selector carried through to the arm.
#[test]
fn live_window_scoped_screenshot_relayout_eval_round_trip_through_automation_channel() {
    let mut session = fake_live_session(Vec::new(), Vec::new());
    let png = session.screenshot_scoped("#box").expect("screenshot_scoped failed");
    assert_eq!(png, b"png [#box]");
    session.relayout_scoped("#box").expect("relayout_scoped failed");
    let json = session
        .eval_scoped("#box", "1 + 1")
        .expect("eval_scoped failed");
    assert_eq!(json, "eval [#box] [1 + 1]");
}

/// MCP-TOTAL-S2a: the remaining silent x-surface stubs (`Ok(пусто)`/
/// `Ok(None)`) answer an honest `Err` instead. The receiver half is dropped,
/// so a stub that still tried an automation round-trip would fail on `send` —
/// the only `Err` these methods can return is their own. (S2c un-stubbed
/// `layout_snapshot_scoped`/`query_scoped`, S2b `display_list*`, S2d
/// `computed_style`/`explain_element`/`explain_page`, S2e
/// `screenshot_scoped`/`relayout_scoped`/`eval_scoped`.)
#[test]
fn live_window_x_surface_stubs_are_honest_errors() {
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    drop(rx);
    let session = LiveWindowSession::new(AutomationHandle::new(tx));

    let check = |r: lumen_core::error::Result<()>| {
        let msg = r.expect_err("stub must answer Err").to_string();
        assert!(msg.contains("не реализовано для LiveWindowSession"), "wrong stub error: {msg}");
    };
    check(session.computed_style_snapshot("#a").map(drop));
    check(session.layout_box_by_selector("#a").map(drop));
    check(session.all_layout_boxes_by_selector("#a").map(drop));
}

/// MCP-TOTAL-S4a: `set_viewport` round-trips through the automation channel —
/// the fake arm records exactly what arrived, the session gets its `Ack`,
/// and the reset form (`None`/`None`) carries through too.
#[test]
fn live_window_set_viewport_round_trips_through_automation_channel() {
    let got = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    let rec = std::sync::Arc::clone(&got);
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = if let AutomationCommand::SetViewport { width, height } = cmd {
                *rec.lock().unwrap() = Some((width, height));
                AutomationReply::Ack
            } else {
                AutomationReply::Error("unsupported".into())
            };
            let _ = reply_tx.send(reply);
        }
    });
    let mut session = LiveWindowSession::new(AutomationHandle::new(tx));

    session.set_viewport(Some(375.0), Some(667.0)).expect("set_viewport failed");
    assert_eq!(*got.lock().unwrap(), Some((Some(375.0), Some(667.0))));
    session.set_viewport(None, None).expect("viewport reset failed");
    assert_eq!(*got.lock().unwrap(), Some((None, None)));
}

/// MCP-TOTAL-S4b: the window tools round-trip through the automation
/// channel — `enabled` carries into `SetFullscreen`, `FocusWindow` and
/// `GetWindowRect` arrive as their own commands, and the rect comes back
/// as the typed [`lumen_driver::WindowRect`].
#[test]
fn live_window_window_tools_round_trip_through_automation_channel() {
    use lumen_driver::WindowRect;

    let got_fullscreen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    let rec = std::sync::Arc::clone(&got_fullscreen);
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::SetFullscreen { enabled } => {
                    *rec.lock().unwrap() = Some(enabled);
                    AutomationReply::Ack
                }
                AutomationCommand::FocusWindow => AutomationReply::Ack,
                AutomationCommand::GetWindowRect => AutomationReply::WindowRect(WindowRect {
                    x: 12.0,
                    y: 34.0,
                    width: 1280.0,
                    height: 720.0,
                    maximized: false,
                    minimized: true,
                }),
                _ => AutomationReply::Error("unsupported".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    let session = LiveWindowSession::new(AutomationHandle::new(tx));

    session.set_fullscreen(true).expect("set_fullscreen failed");
    assert_eq!(*got_fullscreen.lock().unwrap(), Some(true));
    session.focus_window().expect("focus_window failed");
    let rect = session.get_window_rect().expect("get_window_rect failed");
    assert_eq!(
        rect,
        WindowRect {
            x: 12.0,
            y: 34.0,
            width: 1280.0,
            height: 720.0,
            maximized: false,
            minimized: true,
        }
    );
}

/// MCP-TOTAL-S7g-2: request overrides ride the `ResolveIntercept` command
/// through the automation channel (the fake echoes a field-by-field
/// comparison in `matched`); an old wire payload without the `overrides`
/// field reads the serde default; a non-empty override aimed at a
/// `responseStarted` pause is an honest error at the live-window boundary,
/// not a silent drop at the network layer.
/// MCP-TOTAL-S7g-3: the response half (`status`) rides the same command,
/// is legal exactly on a `responseStarted` pause (the mirror phase — an
/// honest error), and its wire shape is covered here too. One test owns the
/// process-global pause registry within this binary — parallel tests would
/// steal each other's announcements.
#[test]
fn live_window_resolve_intercept_override_round_trips_wire_default_and_wrong_phase() {
    let mut session = fake_live_session(Vec::new(), Vec::new());
    assert!(
        session
            .resolve_intercepted_request("r1", true, s7g2_expected())
            .expect("round-trip failed"),
        "overrides must survive the channel field-by-field"
    );
    assert!(
        !session
            .resolve_intercepted_request("r1", true, InterceptRequestOverride::default())
            .expect("round-trip failed"),
        "default overrides must not match the echo"
    );

    // Wire format: an old payload (bare continue) reads the serde default —
    // the pre-S7g-2 command shape stays readable.
    let old: AutomationCommand = serde_json::from_str(
        r#"{"ResolveIntercept":{"request_id":"r1","continue_request":true}}"#,
    )
    .expect("old wire payload must deserialize");
    match old {
        AutomationCommand::ResolveIntercept { overrides, .. } => {
            assert_eq!(overrides, InterceptRequestOverride::default());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // Wrong phase: a real `responseStarted` pause in the process-global
    // registry — request-override fields must reject, then the pause resolves
    // clean.
    lumen_network::add_global_intercept(lumen_network::GlobalIntercept {
        id: "s7g2-phase".into(),
        phases: vec!["responseStarted".into()],
        url_patterns: vec!["http://example.test/rs-override".into()],
    });
    let paused = std::thread::spawn(|| {
        lumen_network::pause_for_response_started("http://example.test/rs-override", 200, "req-rs")
    });
    let announced = lumen_network::wait_for_new_intercept_announcement(std::time::Duration::from_secs(5));
    assert_eq!(announced.len(), 1, "responseStarted pause never registered");
    let err = session
        .resolve_intercepted_request("req-rs", true, s7g2_expected())
        .expect_err("override fields on a responseStarted pause must reject");
    assert!(err.to_string().contains("beforeRequestSent"), "wrong error: {err}");

    // MCP-TOTAL-S7g-3: the response half (`status` + header pair) is legal on
    // a `responseStarted` pause and survives the channel field-by-field.
    assert!(
        session
            .resolve_intercepted_request("req-rs", true, s7g3_expected())
            .expect("response override round-trip failed"),
        "response overrides must survive the channel field-by-field",
    );

    assert!(lumen_network::resolve_intercept(
        "req-rs",
        lumen_network::InterceptDecision::Continue(lumen_network::RequestOverride::default()),
    ));
    assert_eq!(
        paused.join().unwrap(),
        Ok(lumen_network::RequestOverride::default()),
    );
    lumen_network::remove_global_intercept("s7g2-phase");

    // MCP-TOTAL-S7g-3: the mirror phase — `status` on a real
    // `beforeRequestSent` pause is an honest error (there is no response yet).
    lumen_network::add_global_intercept(lumen_network::GlobalIntercept {
        id: "s7g3-phase".into(),
        phases: vec!["beforeRequestSent".into()],
        url_patterns: vec!["http://example.test/br-override".into()],
    });
    let paused_br = std::thread::spawn(|| {
        lumen_network::pause_for_intercept("http://example.test/br-override", "beforeRequestSent", "req-br")
    });
    let announced_br = lumen_network::wait_for_new_intercept_announcement(std::time::Duration::from_secs(5));
    assert_eq!(announced_br.len(), 1, "beforeRequestSent pause never registered");
    let err_br = session
        .resolve_intercepted_request("req-br", true, s7g3_expected())
        .expect_err("status on a beforeRequestSent pause must reject");
    assert!(err_br.to_string().contains("responseStarted"), "wrong error: {err_br}");

    // Wire format: the new field rides as `status`, header pairs as
    // `[name, value]` arrays; an old payload without it keeps reading the
    // serde default (`status: None` — covered by the bare-continue payload
    // above).
    let shaped: AutomationCommand = serde_json::from_str(
        r#"{"ResolveIntercept":{"request_id":"r1","continue_request":true,"overrides":{"status":404,"headers":[["X-Probe","s7g3"]]}}}"#,
    )
    .expect("s7g3 wire payload must deserialize");
    match shaped {
        AutomationCommand::ResolveIntercept { overrides, .. } => assert_eq!(overrides, s7g3_expected()),
        other => panic!("unexpected command: {other:?}"),
    }

    assert!(lumen_network::resolve_intercept(
        "req-br",
        lumen_network::InterceptDecision::Continue(lumen_network::RequestOverride::default()),
    ));
    assert_eq!(
        paused_br.join().unwrap(),
        Ok(lumen_network::RequestOverride::default()),
    );
    lumen_network::remove_global_intercept("s7g3-phase");

    // HTTP-AUTH-LIVE-2: the auth decision rides the `ResolveAuthIntercept`
    // command; the fake echoes the provide action field-by-field (`Default`
    // ≠ expected → matched:false), and an old wire shape is not a thing here —
    // the command is new, its serde shape is pinned instead.
    assert!(session.resolve_auth_intercept("r1", auth_expected()).expect("auth round-trip failed"));
    assert!(
        !session
            .resolve_auth_intercept("r1", lumen_driver::AuthAction::Default)
            .expect("auth round-trip failed"),
        "default must not match the provide echo",
    );
    let shaped: AutomationCommand = serde_json::from_str(
        r#"{"ResolveAuthIntercept":{"request_id":"r1","action":{"Provide":{"username":"alice","password":"s3cret"}}}}"#,
    )
    .expect("auth wire payload must deserialize");
    match shaped {
        AutomationCommand::ResolveAuthIntercept { action, .. } => assert_eq!(action, auth_expected()),
        other => panic!("unexpected command: {other:?}"),
    }

    // A real `authRequired` pause: the announcement carries the challenge,
    // the provide decision unblocks the fetch as `AuthOutcome::Provide`, and
    // a wrong-phase call is an honest error.
    let challenge = lumen_core::ext::HttpAuthChallenge {
        origin: "http://example.test".into(),
        realm: "walled".into(),
        scheme: lumen_core::ext::HttpAuthScheme::Basic,
    };
    lumen_network::add_global_intercept(lumen_network::GlobalIntercept {
        id: "s7g2-auth".into(),
        phases: vec!["authRequired".into()],
        url_patterns: vec!["http://example.test/auth-pause".into()],
    });
    let paused_auth = {
        let challenge = challenge.clone();
        std::thread::spawn(move || {
            lumen_network::pause_for_auth_required(
                "http://example.test/auth-pause",
                "req-auth",
                &challenge,
            )
        })
    };
    let announced_auth =
        lumen_network::wait_for_new_intercept_announcement(std::time::Duration::from_secs(5));
    assert_eq!(announced_auth.len(), 1, "authRequired pause never registered");
    assert_eq!(announced_auth[0].phase, "authRequired");
    assert_eq!(announced_auth[0].auth.as_ref(), Some(&challenge));

    // A `beforeRequestSent` pause next door: `resolve_auth_intercept` against
    // it is an honest error naming the phase (unknown ids stay Ok(false)).
    lumen_network::add_global_intercept(lumen_network::GlobalIntercept {
        id: "s7g2-auth-br".into(),
        phases: vec!["beforeRequestSent".into()],
        url_patterns: vec!["http://example.test/auth-br".into()],
    });
    let paused_br2 = std::thread::spawn(|| {
        lumen_network::pause_for_intercept("http://example.test/auth-br", "beforeRequestSent", "req-auth-br")
    });
    let _ = lumen_network::wait_for_new_intercept_announcement(std::time::Duration::from_secs(5));
    let err = session
        .resolve_auth_intercept("req-auth-br", lumen_driver::AuthAction::Default)
        .expect_err("auth decision against a beforeRequestSent pause must reject");
    assert!(err.to_string().contains("beforeRequestSent"), "wrong error: {err}");
    assert!(
        !session.resolve_auth_intercept("req-nope", lumen_driver::AuthAction::Default).unwrap(),
        "unknown id must answer resolved:false",
    );

    // Override fields on the authRequired pause: honest error, the pause
    // stays open for the real auth decision.
    let err_ov = session
        .resolve_intercepted_request("req-auth", true, s7g2_expected())
        .expect_err("override fields on an authRequired pause must reject");
    assert!(err_ov.to_string().contains("authRequired"), "wrong error: {err_ov}");

    assert!(session.resolve_auth_intercept("req-auth", auth_expected()).expect("auth resolve failed"));
    // The fake window only echoes the wire command — the real registry
    // pause is unblocked the way the shell arm would: a direct
    // `lumen_network::resolve_auth_intercept` with the same action.
    assert!(lumen_network::resolve_auth_intercept(
        "req-auth",
        lumen_network::AuthAction::Provide { username: "alice".into(), password: "s3cret".into() },
    ));
    assert_eq!(
        paused_auth.join().unwrap(),
        Ok(lumen_network::AuthOutcome::Provide {
            username: "alice".into(),
            password: "s3cret".into(),
        }),
    );
    assert!(lumen_network::resolve_intercept(
        "req-auth-br",
        lumen_network::InterceptDecision::Continue(lumen_network::RequestOverride::default()),
    ));
    assert_eq!(
        paused_br2.join().unwrap(),
        Ok(lumen_network::RequestOverride::default()),
    );
    lumen_network::remove_global_intercept("s7g2-auth");
    lumen_network::remove_global_intercept("s7g2-auth-br");
}
