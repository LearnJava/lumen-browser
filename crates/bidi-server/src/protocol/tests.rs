use super::*;
use std::sync::{Arc, Mutex};

mod commands;

fn parse(s: &str) -> JsonValue {
    parse_json(s).unwrap()
}

/// Создать сессию, вернуть id дефолтного контекста.
fn new_session_ctx(state: &mut BidiState) -> String {
    dispatch(r#"{"id":1,"method":"session.new","params":{}}"#, state);
    // getTree, чтобы достать id дефолтного контекста.
    let r = dispatch(r#"{"id":2,"method":"browsingContext.getTree","params":{}}"#, state);
    let v = parse(&r.frames[0]);
    v.get("result")
        .unwrap()
        .get("contexts")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .get("context")
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

/// A fake "live window" for SDC-2 tests: answers `AutomationCommand`s from
/// a background thread without any real winit/GPU state, so
/// `LiveWindowSession` round-trips exercise the exact same channel path a
/// real shell window uses.
///
/// `Wait` replies `Ack` immediately (simulates a page that is already
/// ready) — the real `document.readyState` polling loop lives in
/// `crates/shell`'s `check_wait_condition`, out of reach of this
/// bidi-server-only fake; the timing behavior it implements is exercised
/// by the P2-wpt S1 manual verification, not this unit test.
fn fake_live_session() -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::Navigate(_) => AutomationReply::Ack,
                AutomationCommand::Eval(js, _) => AutomationReply::Eval(format!("\"{js}\"")),
                AutomationCommand::Screenshot => AutomationReply::Screenshot(vec![0x89, b'P', b'N', b'G']),
                AutomationCommand::Click(_)
                | AutomationCommand::Type(_, _)
                | AutomationCommand::Scroll { .. }
                | AutomationCommand::PointerMove { .. }
                | AutomationCommand::Key { .. }
                | AutomationCommand::TypeFocused(_) => {
                    AutomationReply::Ack
                }
                AutomationCommand::Wait(_, _) => AutomationReply::Ack,
                // MCP-TOTAL-S7a: the per-dispatch dialog poll — no dialog open.
                AutomationCommand::UserPrompt => AutomationReply::UserPrompt(None),
                _ => AutomationReply::Error("unsupported in fake_live_session".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// Same as [`fake_live_session`] but `Wait` always times out (never sends
/// `Ack`/`Error` for the wait itself — the real shell only replies once
/// `check_wait_condition` returns `true` or its deadline passes; here we
/// simulate "never becomes ready" by answering with the same timeout
/// error the real shell sends past its deadline).
fn fake_live_session_load_never_completes() -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::Navigate(_) => AutomationReply::Ack,
                AutomationCommand::Wait(cond, _) => {
                    AutomationReply::Error(format!("wait timeout: {cond:?}"))
                }
                _ => AutomationReply::Error("unsupported in fake_live_session".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// Same as [`fake_live_session`] but `Wait` answers the way the real
/// shell does since BUG-438: the navigation settled in a network/HTTP
/// error (a `LoadEvent::LoadError`/final-render `Err` — unreachable
/// host, missing file, malformed URL), so `check_wait_condition`
/// resolved the `DocumentReady` wait immediately (BUG-308) but as a
/// failure, not a loaded document.
fn fake_live_session_load_settled_error() -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::Navigate(_) => AutomationReply::Ack,
                AutomationCommand::Wait(_, _) => {
                    AutomationReply::Error("navigation failed: connection refused".into())
                }
                _ => AutomationReply::Error("unsupported in fake_live_session".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// A fake "live window" that emulates V8's `awaitPromise` two-round-trip
/// dance for BUG-319: the round-1 setup eval (`Promise.resolve(...).then`)
/// is answered `"pending"`, and the round-2 read of
/// `globalThis.__lumen_await` (the shared driver global, MCP-TOTAL-S7f)
/// returns `settled` — the canned JSON a
/// real page's settle handler would have left after the microtask
/// checkpoint (`{state:"fulfilled",value:..}` / `{state:"rejected",..}` /
/// `{state:"pending"}`).
fn fake_live_session_await(settled: &'static str) -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    let settled = settled.to_owned();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::Eval(js, _) if js.contains("Promise.resolve") => {
                    AutomationReply::Eval("\"pending\"".into())
                }
                AutomationCommand::Eval(..) => AutomationReply::Eval(settled.clone()),
                _ => AutomationReply::Ack,
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// A fake "live window" that captures the last `ResolveIntercept` override —
/// the S7g-3 counterpart of [`fake_live_session_with_intercept`]: the test
/// asserts the parsed override fields reached the live-window boundary.
/// No real pause exists in the test process's registry, so
/// `intercept_phase` answers `None` and the boundary's phase checks pass.
fn fake_live_session_capturing_overrides(seen: Arc<Mutex<Option<InterceptRequestOverride>>>) -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::ResolveIntercept { request_id, overrides, .. } => {
                    // The captures ride the same thread — no race on `seen`.
                    *seen.lock().unwrap() = Some(overrides);
                    AutomationReply::InterceptResolved(request_id == "r1")
                }
                _ => AutomationReply::Error("unsupported in fake_live_session_capturing_overrides".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// A fake "live window" for BUG-295 remainder tests: `PollIntercepts`
/// reports exactly one paused request (`"r1"`) on its first call and
/// nothing thereafter (mirrors `lumen_network::drain_new_intercept_
/// announcements`'s at-most-once-per-request semantics);
/// `ResolveIntercept` matches only that same id.
fn fake_live_session_with_intercept(phase: &'static str) -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply, InterceptedRequest};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        let mut polled_once = false;
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::AddIntercept { .. } | AutomationCommand::RemoveIntercept(_) => {
                    AutomationReply::Ack
                }
                AutomationCommand::PollIntercepts => {
                    if polled_once {
                        AutomationReply::Intercepts(Vec::new())
                    } else {
                        polled_once = true;
                        AutomationReply::Intercepts(vec![InterceptedRequest {
                            request_id: "r1".into(),
                            url: "http://example.test/paused".into(),
                            phase: phase.into(),
                            status: match phase {
                                "responseStarted" => Some(200),
                                "authRequired" => Some(401),
                                _ => None,
                            },
                            auth: (phase == "authRequired").then(|| lumen_driver::InterceptAuthChallenge {
                                origin: "http://example.test".into(),
                                realm: "probe".into(),
                                scheme: "basic".into(),
                            }),
                        }])
                    }
                }
                AutomationCommand::ResolveIntercept { request_id, .. }
                | AutomationCommand::ResolveAuthIntercept { request_id, .. } => {
                    AutomationReply::InterceptResolved(request_id == "r1")
                }
                _ => AutomationReply::Ack,
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

/// A live window whose cookie jar is a vector behind the channel, with one
/// `HttpOnly` cookie the BiDi session never set itself (as a `Set-Cookie`
/// response would leave it) — DEVX-20.
fn fake_live_session_with_jar() -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationCookie, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        let mut jar = vec![AutomationCookie {
            name: "server".into(),
            value: "from-server".into(),
            domain: "127.0.0.1".into(),
            path: "/".into(),
            secure: false,
            http_only: true,
            same_site: "default".into(),
            expiry: 0,
        }];
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::GetCookies => AutomationReply::Cookies(jar.clone()),
                AutomationCommand::SetCookie(c) => {
                    jar.retain(|j| !(j.name == c.name && j.domain == c.domain && j.path == c.path));
                    jar.push(c);
                    AutomationReply::Ack
                }
                AutomationCommand::DeleteCookie { domain, path, name } => {
                    jar.retain(|j| !(j.name == name && j.domain == domain && j.path == path));
                    AutomationReply::Ack
                }
                _ => AutomationReply::Ack,
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

#[test]
fn storage_with_live_window_reads_and_writes_the_real_jar() {
    let mut state = BidiState::with_live_session(fake_live_session_with_jar(), None);
    let got = dispatch(r#"{"id":1,"method":"storage.getCookies","params":{"filter":{"name":"server"}}}"#, &mut state);
    assert!(got.frames[0].contains("from-server"), "jar cookie not visible: {}", got.frames[0]);
    assert!(got.frames[0].contains(r#""httpOnly":true"#), "got: {}", got.frames[0]);

    // BytesValue form of `value`; lands in the jar, not just in session memory.
    let set = dispatch(
        r#"{"id":2,"method":"storage.setCookie","params":{"cookie":{"name":"sid","value":{"type":"string","value":"abc"},"domain":"127.0.0.1"}}}"#,
        &mut state,
    );
    assert!(set.frames[0].contains("success"), "got: {}", set.frames[0]);
    assert_eq!(state.cookie_count(), 0, "live mode keeps no shadow copy");
    let got = dispatch(r#"{"id":3,"method":"storage.getCookies","params":{}}"#, &mut state);
    assert!(got.frames[0].contains("abc") && got.frames[0].contains("from-server"), "got: {}", got.frames[0]);

    let del = dispatch(r#"{"id":4,"method":"storage.deleteCookies","params":{"filter":{"name":"sid"}}}"#, &mut state);
    assert!(del.frames[0].contains("success"), "got: {}", del.frames[0]);
    let got = dispatch(r#"{"id":5,"method":"storage.getCookies","params":{}}"#, &mut state);
    assert!(!got.frames[0].contains("abc"), "deleted cookie still listed: {}", got.frames[0]);
    assert!(got.frames[0].contains("from-server"), "unfiltered cookie lost: {}", got.frames[0]);
}

#[test]
fn storage_live_set_over_existing_cookie_emits_changed() {
    let mut state = BidiState::with_live_session(fake_live_session_with_jar(), None);
    dispatch(r#"{"id":1,"method":"session.subscribe","params":{"events":["storage.cookieChanged","storage.cookieAdded"]}}"#, &mut state);
    let set = dispatch(
        r#"{"id":2,"method":"storage.setCookie","params":{"cookie":{"name":"server","value":"x","domain":"127.0.0.1"}}}"#,
        &mut state,
    );
    assert!(set.frames.iter().any(|f| f.contains("storage.cookieChanged")), "got: {:?}", set.frames);
}

#[test]
fn storage_set_cookie_rejects_base64_value() {
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":1,"method":"storage.setCookie","params":{"cookie":{"name":"a","value":{"type":"base64","value":"YQ=="},"domain":"x.test"}}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("invalid argument"), "got: {}", r.frames[0]);
}

#[test]
fn before_request_sent_event_delivered_when_subscribed() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("beforeRequestSent"), None);
    // Subscribing itself is a dispatch call, so it can already opportunistically
    // drain the pause (this transport has no async push — see `dispatch`'s doc
    // comment: the event rides along on whatever call happens to run next).
    let r = dispatch(
        r#"{"id":1,"method":"session.subscribe","params":{"events":["network.beforeRequestSent"]}}"#,
        &mut state,
    );
    assert_eq!(r.frames.len(), 2, "expected event frame + response frame: {:?}", r.frames);
    assert!(r.frames[0].contains("network.beforeRequestSent"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("http://example.test/paused"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("\"r1\""), "got: {}", r.frames[0]);
    assert!(r.frames[1].contains("success"), "got: {}", r.frames[1]);

    // Already-announced pause must not repeat on a later dispatch.
    let r2 = dispatch(r#"{"id":2,"method":"session.status","params":{}}"#, &mut state);
    assert_eq!(r2.frames.len(), 1, "must not re-announce: {:?}", r2.frames);
}

#[test]
fn before_request_sent_event_not_delivered_without_subscription() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("beforeRequestSent"), None);
    let r = dispatch(r#"{"id":1,"method":"session.status","params":{}}"#, &mut state);
    assert_eq!(r.frames.len(), 1, "no subscription — no event: {:?}", r.frames);
    assert!(!r.frames[0].contains("beforeRequestSent"));
}

#[test]
fn continue_request_with_live_window_resolves_matching_id() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("beforeRequestSent"), None);
    let r = dispatch(
        r#"{"id":1,"method":"network.continueRequest","params":{"request":"r1"}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
}

#[test]
fn continue_request_overrides_reach_the_live_window() {
    // MCP-TOTAL-S7g-2: url/method/headers/body parse from params and ride
    // the ResolveIntercept command to the live window; the fake echoes the
    // command back through the resolved flag.
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    use std::sync::{Arc, Mutex};
    let captured: Arc<Mutex<Option<AutomationCommand>>> = Arc::new(Mutex::new(None));
    let cap = captured.clone();
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            if let AutomationCommand::ResolveIntercept { .. } = &cmd {
                *cap.lock().unwrap() = Some(cmd.clone());
            }
            let _ = reply_tx.send(AutomationReply::InterceptResolved(true));
        }
    });
    let mut state = BidiState::with_live_session(LiveWindowSession::new(AutomationHandle::new(tx)), None);
    let r = dispatch(
        r#"{"id":1,"method":"network.continueRequest","params":{"request":"r1","url":"http://example.test/moved","method":"POST","headers":[{"name":"X-Probe","value":"1"}],"body":"cGF5bG9hZA=="}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    let got = captured.lock().unwrap().clone().expect("ResolveIntercept never sent");
    match got {
        AutomationCommand::ResolveIntercept { request_id, continue_request, overrides } => {
            assert_eq!(request_id, "r1");
            assert!(continue_request);
            assert_eq!(overrides.url.as_deref(), Some("http://example.test/moved"));
            assert_eq!(overrides.method.as_deref(), Some("POST"));
            assert_eq!(overrides.headers, vec![("X-Probe".to_owned(), "1".to_owned())]);
            assert_eq!(overrides.body.as_deref(), Some("cGF5bG9hZA=="));
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn continue_request_rejects_response_only_override_keys() {
    // MCP-TOTAL-S7g-2: statusCode/reasonPhrase/cookies/credentials belong to
    // network.continueResponse (S7g-3) — honest invalid-argument, not
    // silence.
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("beforeRequestSent"), None);
    let r = dispatch(
        r#"{"id":1,"method":"network.continueRequest","params":{"request":"r1","statusCode":201}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("invalid argument"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("continueResponse"), "got: {}", r.frames[0]);
}

#[test]
fn continue_request_rejects_wrong_typed_override_values() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("beforeRequestSent"), None);
    let url = dispatch(
        r#"{"id":1,"method":"network.continueRequest","params":{"request":"r1","url":42}}"#,
        &mut state,
    );
    assert!(url.frames[0].contains("invalid argument"), "got: {}", url.frames[0]);
    let headers = dispatch(
        r#"{"id":2,"method":"network.continueRequest","params":{"request":"r1","headers":[{"name":"X-Probe"}]}}"#,
        &mut state,
    );
    assert!(headers.frames[0].contains("invalid argument"), "got: {}", headers.frames[0]);
}

#[test]
fn response_started_event_delivered_with_status_when_subscribed() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    let r = dispatch(
        r#"{"id":1,"method":"session.subscribe","params":{"events":["network.responseStarted"]}}"#,
        &mut state,
    );
    assert_eq!(r.frames.len(), 2, "expected event frame + response frame: {:?}", r.frames);
    assert!(r.frames[0].contains("network.responseStarted"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("\"isBlocked\":true"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("\"status\":200"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("\"r1\""), "got: {}", r.frames[0]);
}

#[test]
fn response_started_pause_not_reported_as_before_request_sent() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    let r = dispatch(
        r#"{"id":1,"method":"session.subscribe","params":{"events":["network.beforeRequestSent"]}}"#,
        &mut state,
    );
    assert_eq!(r.frames.len(), 1, "responseStarted pause must not surface as beforeRequestSent: {:?}", r.frames);
}

#[test]
fn continue_response_with_live_window_resolves_matching_id() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    let ok = dispatch(
        r#"{"id":1,"method":"network.continueResponse","params":{"request":"r1"}}"#,
        &mut state,
    );
    assert!(ok.frames[0].contains("success"), "got: {}", ok.frames[0]);
    let unknown = dispatch(
        r#"{"id":2,"method":"network.continueResponse","params":{"request":"nope"}}"#,
        &mut state,
    );
    assert!(unknown.frames[0].contains("no such request"), "got: {}", unknown.frames[0]);
}

#[test]
fn continue_response_without_live_window_is_no_such_request() {
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":1,"method":"network.continueResponse","params":{"request":"r1"}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("no such request"), "got: {}", r.frames[0]);
}

#[test]
fn continue_response_parses_status_and_headers_to_the_live_window() {
    // MCP-TOTAL-S7g-3: statusCode/headers доезжают от continueResponse до
    // live-window-границы (в тестовом процессе пауз в реестре нет —
    // `intercept_phase` отвечает None, границы фазовый reject не срабатывает).
    let seen: Arc<Mutex<Option<InterceptRequestOverride>>> = Arc::new(Mutex::new(None));
    let mut state = BidiState::with_live_session(fake_live_session_capturing_overrides(Arc::clone(&seen)), None);
    let ok = dispatch(
        r#"{"id":1,"method":"network.continueResponse","params":{"request":"r1","statusCode":507,"headers":[{"name":"X-Probe","value":"s7g3"}]}}"#,
        &mut state,
    );
    assert!(ok.frames[0].contains("success"), "got: {}", ok.frames[0]);
    let captured = seen.lock().unwrap().take().expect("override never reached the live window");
    assert_eq!(captured.status, Some(507));
    assert_eq!(captured.headers, vec![("X-Probe".to_owned(), "s7g3".to_owned())]);
    assert_eq!(captured.url, None, "request fields must stay unset");
}

#[test]
fn continue_response_rejects_request_only_keys() {
    // MCP-TOTAL-S7g-3: url/method/body принадлежат continueRequest — запрос
    // уже на проводе, честный invalid argument вместо молчаливой потери.
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    let r = dispatch(
        r#"{"id":1,"method":"network.continueResponse","params":{"request":"r1","url":"http://example.test/moved"}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("invalid argument"), "got: {}", r.frames[0]);
    assert!(r.frames[0].contains("continueRequest"), "got: {}", r.frames[0]);
}

#[test]
fn continue_response_rejects_unsupported_keys() {
    // reasonPhrase не доезжает: у движка нет wire-фразы (h1 бросает её при
    // парсинге, h2/h3 не несут, все потребители выводят текст из кода);
    // cookies/credentials — прежний reject.
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    for key in ["reasonPhrase", "cookies", "credentials"] {
        let params = format!(r#"{{"id":1,"method":"network.continueResponse","params":{{"request":"r1","{key}":{{}}}}}}"#);
        let r = dispatch(&params, &mut state);
        assert!(r.frames[0].contains("unsupported operation"), "key {key}: {}", r.frames[0]);
    }
}

#[test]
fn continue_response_rejects_wrong_typed_status_and_headers() {
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("responseStarted"), None);
    let status = dispatch(
        r#"{"id":1,"method":"network.continueResponse","params":{"request":"r1","statusCode":600}}"#,
        &mut state,
    );
    assert!(status.frames[0].contains("invalid argument"), "got: {}", status.frames[0]);
    let headers = dispatch(
        r#"{"id":2,"method":"network.continueResponse","params":{"request":"r1","headers":[{"name":"X-Probe"}]}}"#,
        &mut state,
    );
    assert!(headers.frames[0].contains("invalid argument"), "got: {}", headers.frames[0]);
}

#[test]
fn add_intercept_accepts_auth_required_rejects_unknown_phase() {
    // HTTP-AUTH-LIVE-2: `authRequired` — легальная фаза (пауза на 401 с
    // распознанным challenge, ответ — `network.continueWithAuth`).
    let mut state = BidiState::new();
    let auth = dispatch(
        r#"{"id":1,"method":"network.addIntercept","params":{"phases":["authRequired"]}}"#,
        &mut state,
    );
    assert!(auth.frames[0].contains("success"), "got: {}", auth.frames[0]);
    assert_eq!(state.intercept_count(), 1);
    let bogus = dispatch(
        r#"{"id":2,"method":"network.addIntercept","params":{"phases":["nonsense"]}}"#,
        &mut state,
    );
    assert!(bogus.frames[0].contains("invalid argument"), "got: {}", bogus.frames[0]);
    assert_eq!(state.intercept_count(), 1, "a rejected rule must not be stored");
}

#[test]
fn continue_with_auth_delivers_action_to_live_window() {
    // HTTP-AUTH-LIVE-2: provideCredentials доезжает до live-окна как
    // AuthAction::Provide; default/cancel — как Default/Cancel.
    let seen: Arc<Mutex<Vec<lumen_driver::AuthAction>>> = Arc::new(Mutex::new(Vec::new()));
    let mut state = BidiState::with_live_session(fake_live_session_capturing_auth(Arc::clone(&seen)), None);
    for (i, params) in [
        r#"{"request":"r1","action":"provideCredentials","credentials":{"type":"password","username":"u","password":"p"}}"#,
        r#"{"request":"r1","action":"default"}"#,
        r#"{"request":"r1","action":"cancel"}"#,
    ]
    .iter()
    .enumerate()
    {
        let cmd = format!(r#"{{"id":{},"method":"network.continueWithAuth","params":{}}}"#, i + 1, params);
        let r = dispatch(&cmd, &mut state);
        assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    }
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            lumen_driver::AuthAction::Provide { username: "u".into(), password: "p".into() },
            lumen_driver::AuthAction::Default,
            lumen_driver::AuthAction::Cancel,
        ]
    );
}

#[test]
fn continue_with_auth_validates_params() {
    // credentials только с provideCredentials; provideCredentials требует
    // credentials; override-ключи на этой фазе бессмысленны.
    let seen: Arc<Mutex<Vec<lumen_driver::AuthAction>>> = Arc::new(Mutex::new(Vec::new()));
    let mut state = BidiState::with_live_session(fake_live_session_capturing_auth(Arc::clone(&seen)), None);
    let cases = [
        (r#"{"request":"r1","action":"default","credentials":{"type":"password","username":"u","password":"p"}}"#, "only valid with"),
        (r#"{"request":"r1","action":"provideCredentials"}"#, "requires `credentials`"),
        (r#"{"request":"r1","action":"provideCredentials","credentials":{"type":"password","username":"u"}}"#, "username"),
        (r#"{"request":"r1","action":"cancel","statusCode":200}"#, "does not accept"),
        (r#"{"request":"r1","action":"bogus"}"#, "unknown auth action"),
    ];
    for (i, (params, needle)) in cases.iter().enumerate() {
        let cmd = format!(r#"{{"id":{},"method":"network.continueWithAuth","params":{}}}"#, i + 1, params);
        let r = dispatch(&cmd, &mut state);
        assert!(r.frames[0].contains("invalid argument"), "case {i}: {}", r.frames[0]);
        assert!(r.frames[0].contains(needle), "case {i}: {}", r.frames[0]);
    }
    assert!(seen.lock().unwrap().is_empty(), "rejected calls must not reach the live window");
}

#[test]
fn auth_required_pause_emits_event_with_challenge() {
    // HTTP-AUTH-LIVE-2: подписчик network.authRequired получает событие с
    // challenge {origin, realm, scheme} на следующем round-trip.
    let mut state = BidiState::with_live_session(fake_live_session_with_intercept("authRequired"), None);
    // The intercept drain rides on the subscribe response itself — the
    // paused request is reported as an event frame ahead of the ACK.
    let r = dispatch(r#"{"id":1,"method":"session.subscribe","params":{"events":["network.authRequired"]}}"#, &mut state);
    let ev = r
        .frames
        .iter()
        .map(|f| parse(f))
        .find(|v| v.get("method").and_then(|x| x.as_str()) == Some("network.authRequired"))
        .expect("network.authRequired event missing");
    let params = ev.get("params").unwrap();
    let challenge = params.get("authChallenge").unwrap();
    assert_eq!(challenge.get("origin").and_then(|x| x.as_str()), Some("http://example.test"));
    assert_eq!(challenge.get("realm").and_then(|x| x.as_str()), Some("probe"));
    assert_eq!(challenge.get("scheme").and_then(|x| x.as_str()), Some("basic"));
    assert_eq!(params.get("response").unwrap().get("status").and_then(|x| x.as_number()), Some(401.0));
}

/// A fake live window capturing `ResolveAuthIntercept` actions — the
/// HTTP-AUTH-LIVE-2 counterpart of [`fake_live_session_capturing_overrides`].
fn fake_live_session_capturing_auth(seen: Arc<Mutex<Vec<lumen_driver::AuthAction>>>) -> LiveWindowSession {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::ResolveAuthIntercept { request_id, action } => {
                    seen.lock().unwrap().push(action);
                    AutomationReply::InterceptResolved(request_id == "r1")
                }
                _ => AutomationReply::Error("unsupported in fake_live_session_capturing_auth".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    LiveWindowSession::new(AutomationHandle::new(tx))
}

#[test]
fn continue_with_auth_is_no_such_request() {
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":1,"method":"network.continueWithAuth","params":{"request":"r1","action":"default"}}"#,
        &mut state,
    );
    assert!(r.frames[0].contains("no such request"), "got: {}", r.frames[0]);
}

#[test]
fn navigate_with_live_window_executes_real_navigate() {
    let mut state = BidiState::with_live_session(fake_live_session(), None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"https://example.com/"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert_eq!(parse(&r.frames[0]).get("type").and_then(|x| x.as_str()), Some("success"));
}

/// P2-wpt S1: `browsingContext.load`'s `timestamp` must be a real
/// (non-zero) Unix-ms clock reading, not the old hardcoded `0.0` emitted
/// unconditionally before the load signal existed.
#[test]
fn navigate_with_live_window_emits_load_with_real_timestamp() {
    let mut state = BidiState::with_live_session(fake_live_session(), None);
    let cid = new_session_ctx(&mut state);
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext.load"]}}"#,
        &mut state,
    );
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"https://example.com/"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    let ev = parse(&r.frames[1]);
    assert_eq!(ev.get("method").and_then(|x| x.as_str()), Some("browsingContext.load"));
    let ts = ev.get("params").unwrap().get("timestamp").and_then(|x| x.as_number()).unwrap();
    assert!(ts > 1_700_000_000_000.0, "timestamp should be a real Unix-ms clock reading, got {ts}");
}

/// P2-wpt S1: when the live window never reaches
/// `document.readyState == "complete"` within the wait's deadline, the
/// navigate command must fail loudly (`unknown error`), not silently
/// report success with a fabricated load event.
#[test]
fn navigate_with_live_window_errors_when_load_never_completes() {
    let mut state = BidiState::with_live_session(fake_live_session_load_never_completes(), None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"https://example.com/"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("unknown error"));
}

/// BUG-438: a navigation that settles in a network/HTTP error (closed
/// port, missing file, malformed URL) must not be reported as a
/// successful `browsingContext.navigate` — the previous document is
/// still showing, so `{navigation, url}` would be a lie about what the
/// context is displaying. Before the fix, `check_wait_condition`'s
/// BUG-308 early-out made `wait{document_ready}` resolve with `Ack` for
/// exactly this case; it must now resolve with an error instead, the
/// same way a wait timeout already does.
#[test]
fn navigate_with_live_window_errors_when_load_settles_in_error() {
    let mut state = BidiState::with_live_session(fake_live_session_load_settled_error(), None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"http://127.0.0.1:1/nope.html"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("unknown error"));
    assert!(
        v.get("message").and_then(|x| x.as_str()).is_some_and(|m| m.contains("navigation failed")),
        "got: {}",
        r.frames[0]
    );
}

#[test]
fn script_evaluate_with_live_window_returns_real_result() {
    let mut state = BidiState::with_live_session(fake_live_session(), None);
    let cmd = r#"{"id":1,"method":"script.evaluate","params":{"expression":"1+1","awaitPromise":false}}"#;
    let r = dispatch(cmd, &mut state);
    let v = parse(&r.frames[0]);
    let result = v.get("result").unwrap().get("result").unwrap();
    assert_eq!(result.get("type").and_then(|x| x.as_str()), Some("string"));
    assert_eq!(result.get("value").and_then(|x| x.as_str()), Some("1+1"));
}

/// BUG-319: `awaitPromise:true` on a promise-valued expression must return
/// the promise's resolved `RemoteValue`, not the promise object.
#[test]
fn script_evaluate_await_promise_returns_resolved_value() {
    let mut state =
        BidiState::with_live_session(fake_live_session_await(r#"{"state":"fulfilled","value":42}"#), None);
    let cmd = r#"{"id":1,"method":"script.evaluate","params":{"expression":"Promise.resolve(42)","awaitPromise":true}}"#;
    let r = dispatch(cmd, &mut state);
    let v = parse(&r.frames[0]);
    let result = v.get("result").unwrap().get("result").unwrap();
    assert_eq!(result.get("type").and_then(|x| x.as_str()), Some("number"));
    assert_eq!(result.get("value").and_then(|x| x.as_number()), Some(42.0));
}

/// BUG-319: a promise fulfilled with `undefined` (JSON drops the `value`
/// key) maps to the `{type:"undefined"}` RemoteValue.
#[test]
fn script_evaluate_await_promise_undefined_fulfillment() {
    let mut state =
        BidiState::with_live_session(fake_live_session_await(r#"{"state":"fulfilled"}"#), None);
    let cmd = r#"{"id":1,"method":"script.evaluate","params":{"expression":"Promise.resolve()","awaitPromise":true}}"#;
    let r = dispatch(cmd, &mut state);
    let v = parse(&r.frames[0]);
    let result = v.get("result").unwrap().get("result").unwrap();
    assert_eq!(result.get("type").and_then(|x| x.as_str()), Some("undefined"));
}

/// BUG-319: a rejected promise under `awaitPromise:true` surfaces as a
/// `javascript error`, not a success frame carrying the promise object.
#[test]
fn script_evaluate_await_promise_rejection_is_error() {
    let mut state = BidiState::with_live_session(fake_live_session_await(
        r#"{"state":"rejected","error":"boom"}"#,
    ), None);
    let cmd = r#"{"id":1,"method":"script.evaluate","params":{"expression":"Promise.reject(new Error('boom'))","awaitPromise":true}}"#;
    let r = dispatch(cmd, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("javascript error"));
    assert!(v.get("message").and_then(|x| x.as_str()).unwrap_or("").contains("boom"));
}

/// BUG-319: a promise still pending after the microtask checkpoint (needs a
/// macrotask/IO) falls back to the promise object, same as the non-awaited
/// path — no regression, no fabricated value.
#[test]
fn script_evaluate_await_promise_pending_falls_back_to_promise_object() {
    let mut state =
        BidiState::with_live_session(fake_live_session_await(r#"{"state":"pending"}"#), None);
    let cmd = r#"{"id":1,"method":"script.evaluate","params":{"expression":"new Promise(function(){})","awaitPromise":true}}"#;
    let r = dispatch(cmd, &mut state);
    let v = parse(&r.frames[0]);
    let result = v.get("result").unwrap().get("result").unwrap();
    assert_eq!(result.get("type").and_then(|x| x.as_str()), Some("string"));
    assert_eq!(result.get("value").and_then(|x| x.as_str()), Some("{}"));
}

#[test]
fn capture_screenshot_with_live_window_returns_base64_data() {
    let mut state = BidiState::with_live_session(fake_live_session(), None);
    let r = dispatch(r#"{"id":1,"method":"browsingContext.captureScreenshot","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert!(!v.get("result").unwrap().get("data").unwrap().as_str().unwrap().is_empty());
}

#[test]
fn capture_screenshot_without_live_window_errors() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":1,"method":"browsingContext.captureScreenshot","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("unknown error"));
}

// ── ADR-024 §Access model (DEVX-15): token auth ──

#[test]
fn session_new_rejects_missing_token_when_required() {
    let mut state = BidiState::with_live_session(fake_live_session(), Some("secret".into()));
    let r = dispatch(
        r#"{"id":1,"method":"session.new","params":{"capabilities":{}}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert!(state.session_id.is_none(), "no session must be created on auth failure");
}

#[test]
fn session_new_rejects_wrong_token_when_required() {
    let mut state = BidiState::with_live_session(fake_live_session(), Some("secret".into()));
    let r = dispatch(
        r#"{"id":1,"method":"session.new","params":{"capabilities":{"alwaysMatch":{"token":"wrong"}}}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert!(state.session_id.is_none());
}

#[test]
fn session_new_accepts_correct_token_when_required() {
    let mut state = BidiState::with_live_session(fake_live_session(), Some("secret".into()));
    let r = dispatch(
        r#"{"id":1,"method":"session.new","params":{"capabilities":{"alwaysMatch":{"token":"secret"}}}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert!(state.session_id.is_some());
}

#[test]
fn session_new_without_required_token_ignores_capabilities() {
    // BidiState::new() (test ctor) never sets a required token.
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":1,"method":"session.new","params":{"capabilities":{}}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
}

#[test]
fn input_perform_actions_with_live_window_clicks() {
    let mut state = BidiState::with_live_session(fake_live_session(), None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":1,"method":"input.performActions","params":{{"context":"{cid}","actions":[
                {{"type":"pointer","id":"m","actions":[
                    {{"type":"pointerMove","x":10,"y":20}},
                    {{"type":"pointerDown","button":0}}
                ]}}
            ]}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
}

/// Fake live window that records every `AutomationCommand` it receives.
fn recording_live_session() -> (LiveWindowSession, std::sync::mpsc::Receiver<String>) {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    let (log_tx, log_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            // MCP-TOTAL-S7a/S7c: the per-dispatch dialog/download polls are
            // not client actions — answer silently and keep them out of the
            // action log the assertions read.
            let reply = match cmd {
                AutomationCommand::UserPrompt => AutomationReply::UserPrompt(None),
                AutomationCommand::GetDownloads => AutomationReply::Downloads(Vec::new()),
                cmd => {
                    let _ = log_tx.send(format!("{cmd:?}"));
                    AutomationReply::Ack
                }
            };
            let _ = reply_tx.send(reply);
        }
    });
    (LiveWindowSession::new(AutomationHandle::new(tx)), log_rx)
}

/// MCP-TOTAL-S7a: a fake live window whose `confirm("go?")` dialog opens only
/// on the fourth poll — after `new_session_ctx`'s two dispatches and the
/// subscribe — so the dialog is genuinely open *during* the tested command,
/// not before it. `HandleUserPrompt` answers Ack and is logged.
fn fake_live_session_with_dialog() -> (LiveWindowSession, std::sync::mpsc::Receiver<String>) {
    use lumen_driver::{AutomationCommand, AutomationDialog, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    let (log_tx, log_rx) = std::sync::mpsc::channel::<String>();
    let polls = std::sync::atomic::AtomicUsize::new(0);
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::UserPrompt => {
                    let n = polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    AutomationReply::UserPrompt((n >= 3).then(|| AutomationDialog {
                        kind: "confirm".to_owned(),
                        message: "go?".to_owned(),
                        default_value: String::new(),
                    }))
                }
                AutomationCommand::HandleUserPrompt { .. } => {
                    let _ = log_tx.send(format!("{cmd:?}"));
                    AutomationReply::Ack
                }
                _ => AutomationReply::Ack,
            };
            let _ = reply_tx.send(reply);
        }
    });
    (LiveWindowSession::new(AutomationHandle::new(tx)), log_rx)
}

/// BUG-1194: `pointerMove` without a click moves the cursor, `` is an
/// Escape key press (not typed text), and a bare key chain never clicks.
#[test]
fn input_perform_actions_hover_and_special_keys() {
    let (live, log) = recording_live_session();
    let mut state = BidiState::with_live_session(live, None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":1,"method":"input.performActions","params":{{"context":"{cid}","actions":[
                {{"type":"pointer","id":"m","actions":[{{"type":"pointerMove","x":10,"y":20}}]}},
                {{"type":"key","id":"k","actions":[
                    {{"type":"keyDown","value":""}},{{"type":"keyUp","value":""}}
                ]}}
            ]}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    let seen: Vec<String> = log.try_iter().collect();
    assert!(seen.iter().any(|c| c.contains("PointerMove") && c.contains("10.0")), "{seen:?}");
    assert!(seen.iter().any(|c| c.contains("Key") && c.contains("Escape") && c.contains("down: true")), "{seen:?}");
    assert!(seen.iter().any(|c| c.contains("Key") && c.contains("down: false")), "{seen:?}");
    assert!(!seen.iter().any(|c| c.starts_with("Click") || c.starts_with("Type(")), "{seen:?}");
}

/// BUG-1194: ordinary characters without a preceding pointer action go to
/// the focused element; after a pointer action they are click-then-type.
#[test]
fn input_perform_actions_text_without_pointer_does_not_click() {
    let (live, log) = recording_live_session();
    let mut state = BidiState::with_live_session(live, None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":1,"method":"input.performActions","params":{{"context":"{cid}","actions":[
                {{"type":"key","id":"k","actions":[{{"type":"keyDown","value":"a"}},{{"type":"keyDown","value":"b"}}]}}
            ]}}}}"#
    );
    dispatch(&cmd, &mut state);
    let seen: Vec<String> = log.try_iter().collect();
    assert_eq!(seen, vec![r#"TypeFocused("ab")"#.to_owned()]);
}

/// MCP-TOTAL-S7d: a wheel source's `scroll` action is a wheel notch (the
/// command carries the deltas), and `input.releaseActions` releases what a
/// previous `pointerDown` holds.
#[test]
fn input_wheel_scroll_and_release_actions_replay_to_live_window() {
    let (live, log) = recording_live_session();
    let mut state = BidiState::with_live_session(live, None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":1,"method":"input.performActions","params":{{"context":"{cid}","actions":[
                {{"type":"wheel","id":"w","actions":[{{"type":"scroll","x":10,"y":20,"deltaX":0,"deltaY":120}}]}},
                {{"type":"pointer","id":"m","actions":[
                    {{"type":"pointerMove","x":10,"y":20}},
                    {{"type":"pointerDown","button":0}}
                ]}}
            ]}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    let r = dispatch(
        &format!(r#"{{"id":2,"method":"input.releaseActions","params":{{"context":"{cid}"}}}}"#),
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    let seen: Vec<String> = log.try_iter().collect();
    assert!(
        seen.iter().any(|c| c.contains("Wheel") && c.contains("delta_y: 120.0")),
        "{seen:?}"
    );
    assert!(seen.iter().any(|c| c.contains("PointerDown")), "{seen:?}");
    assert!(seen.iter().any(|c| c.contains("ReleaseActions")), "{seen:?}");
}

/// MCP-TOTAL-S3b: a `pointerDown` → `pointerMove`(s) → `pointerUp` chain
/// replays as the same pointer primitives the MCP `pointer_*` tools send —
/// and the shell arms those with the real drag state machine
/// (MCP-TOTAL-S3a), so BiDi drag needs no replay code of its own. A `pause`
/// action between the moves is executed as a real sleep on this thread.
#[test]
fn input_perform_actions_drag_chain_replays_pointer_primitives() {
    let (live, log) = recording_live_session();
    let mut state = BidiState::with_live_session(live, None);
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":1,"method":"input.performActions","params":{{"context":"{cid}","actions":[
                {{"type":"pointer","id":"m","actions":[
                    {{"type":"pointerMove","x":10,"y":20}},
                    {{"type":"pointerDown","button":0}},
                    {{"type":"pause","duration":5}},
                    {{"type":"pointerMove","x":120,"y":80}},
                    {{"type":"pointerUp","button":0}}
                ]}}
            ]}}}}"#
    );
    let started = std::time::Instant::now();
    let r = dispatch(&cmd, &mut state);
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(5),
        "pause action was not executed"
    );
    let seen: Vec<String> = log.try_iter().collect();
    // Hover, press (arms the drag), move past the OS threshold, release
    // (drop + dragend) — exactly the primitive order, nothing compound.
    let order: Vec<String> = seen
        .iter()
        .filter_map(|c| c.split([' ', '{']).next().map(str::to_owned))
        .filter(|name| name.starts_with("Pointer"))
        .collect();
    assert_eq!(
        order,
        vec!["PointerMove", "PointerDown", "PointerMove", "PointerUp"],
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|c| c.contains("Click") || c.contains("Type(")),
        "drag chain leaked a compound click/type: {seen:?}"
    );
}

/// MCP-TOTAL-S7e: `browsingContext.reload` answers in the NavigateResult
/// shape with the live-reported address, `browsingContext.traverseHistory`
/// answers EmptyResult — and a delta outside the session history is
/// `no such history entry`, not a silent success.
#[test]
fn browsing_context_reload_and_traverse_history_replay_to_live_window() {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply, NavigationSnapshot};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::TraverseHistory { delta } if delta.abs() > 1 => {
                    AutomationReply::Error("traverse_history: нет записи истории".to_owned())
                }
                AutomationCommand::Reload { .. } | AutomationCommand::TraverseHistory { .. } => {
                    AutomationReply::Navigation(NavigationSnapshot {
                        url: "http://back.test/".to_owned(),
                        can_go_back: true,
                        can_go_forward: false,
                    })
                }
                _ => AutomationReply::Ack,
            };
            let _ = reply_tx.send(reply);
        }
    });
    let mut state = BidiState::with_live_session(LiveWindowSession::new(AutomationHandle::new(tx)), None);
    let cid = new_session_ctx(&mut state);

    let r = dispatch(
        &format!(r#"{{"id":1,"method":"browsingContext.reload","params":{{"context":"{cid}","ignoreCache":true}}}}"#),
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    let result = v.get("result").expect("reload must answer a result");
    assert_eq!(result.get("url").and_then(|u| u.as_str()), Some("http://back.test/"));
    assert!(result.get("navigation").is_some(), "reload must answer the NavigateResult shape");

    let r = dispatch(
        &format!(r#"{{"id":2,"method":"browsingContext.traverseHistory","params":{{"context":"{cid}","delta":-1}}}}"#),
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert!(
        v.get("result").and_then(|r| r.as_object()).is_some_and(|o| o.is_empty()),
        "traverseHistory must answer EmptyResult"
    );

    let r = dispatch(
        &format!(r#"{{"id":3,"method":"browsingContext.traverseHistory","params":{{"context":"{cid}","delta":5}}}}"#),
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("no such history entry"));
}

/// MCP-TOTAL-S4a: `browsingContext.setViewport` replays the emulation into
/// the live window (each dimension separately, reset on omitted `viewport`),
/// the state records full pairs, and a non-number dimension is an
/// `invalid argument`.
#[test]
fn browsing_context_set_viewport_replays_to_live_window() {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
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
    let mut state = BidiState::with_live_session(LiveWindowSession::new(AutomationHandle::new(tx)), None);
    let cid = new_session_ctx(&mut state);

    let r = dispatch(
        &format!(
            r#"{{"id":1,"method":"browsingContext.setViewport","params":{{"context":"{cid}","viewport":{{"width":375,"height":667}}}}}}"#
        ),
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    assert_eq!(*got.lock().unwrap(), Some((Some(375.0), Some(667.0))));
    assert_eq!(state.viewport_for(&cid), Some((375, 667)));

    // Partial emulation reaches the window dimension-by-dimension.
    let r = dispatch(
        &format!(
            r#"{{"id":2,"method":"browsingContext.setViewport","params":{{"context":"{cid}","viewport":{{"width":800}}}}}}"#
        ),
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    assert_eq!(*got.lock().unwrap(), Some((Some(800.0), None)));

    // Omitted `viewport` — the reset form.
    let r = dispatch(
        &format!(r#"{{"id":3,"method":"browsingContext.setViewport","params":{{"context":"{cid}"}}}}"#),
        &mut state,
    );
    assert!(r.frames[0].contains("success"), "got: {}", r.frames[0]);
    assert_eq!(*got.lock().unwrap(), Some((None, None)));
    assert_eq!(state.viewport_for(&cid), None);

    // A non-number dimension is rejected before reaching the window.
    let r = dispatch(
        &format!(
            r#"{{"id":4,"method":"browsingContext.setViewport","params":{{"context":"{cid}","viewport":{{"width":"wide","height":600}}}}}}"#
        ),
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("invalid argument"));
}

/// MCP-TOTAL-S4b: `browsingContext.activate` replays a real `focus_window`
/// into the live window, an arm error surfaces as `unknown error`, a missing
/// context stays `no such frame`, and without a live window the old
/// validate-then-ACK remains.
#[test]
fn browsing_context_activate_replays_to_live_window() {
    use lumen_driver::{AutomationCommand, AutomationHandle, AutomationReply};
    let (tx, rx) = std::sync::mpsc::channel::<lumen_driver::AutomationRequest>();
    std::thread::spawn(move || {
        for (cmd, reply_tx) in rx {
            let reply = match cmd {
                AutomationCommand::FocusWindow => AutomationReply::Ack,
                _ => AutomationReply::Error("unsupported".into()),
            };
            let _ = reply_tx.send(reply);
        }
    });
    let mut state = BidiState::with_live_session(LiveWindowSession::new(AutomationHandle::new(tx)), None);
    let cid = new_session_ctx(&mut state);

    let r = dispatch(
        &format!(r#"{{"id":1,"method":"browsingContext.activate","params":{{"context":"{cid}"}}}}"#),
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert!(
        v.get("result").and_then(|r| r.as_object()).is_some_and(|o| o.is_empty()),
        "activate must answer EmptyResult"
    );

    // Unknown context — no such frame, both with and without a live window.
    let r = dispatch(
        r#"{"id":2,"method":"browsingContext.activate","params":{"context":"nope"}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("no such frame"));

    // Without a live window: Phase 1 validate-then-ACK.
    let mut headless = BidiState::new();
    let cid = new_session_ctx(&mut headless);
    let r = dispatch(
        &format!(r#"{{"id":3,"method":"browsingContext.activate","params":{{"context":"{cid}"}}}}"#),
        &mut headless,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
}

#[test]
fn session_status_ready_before_session() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":1,"method":"session.status","params":{}}"#, &mut state);
    assert_eq!(r.frames.len(), 1);
    assert!(!r.close);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert_eq!(v.get("id").and_then(|x| x.as_number()), Some(1.0));
    let result = v.get("result").unwrap();
    assert_eq!(result.get("ready").and_then(|x| x.as_bool()), Some(true));
}

#[test]
fn session_new_returns_session_without_event() {
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":2,"method":"session.new","params":{"capabilities":{}}}"#,
        &mut state,
    );
    // Только success — created-событие не эмитится (нет подписки).
    assert_eq!(r.frames.len(), 1);
    assert!(!r.close);

    let success = parse(&r.frames[0]);
    assert_eq!(success.get("type").and_then(|x| x.as_str()), Some("success"));
    assert_eq!(success.get("id").and_then(|x| x.as_number()), Some(2.0));
    let result = success.get("result").unwrap();
    assert!(result.get("sessionId").and_then(|x| x.as_str()).is_some());
    let caps = result.get("capabilities").unwrap();
    assert_eq!(caps.get("browserName").and_then(|x| x.as_str()), Some("Lumen"));
}

#[test]
fn session_status_not_ready_after_session_new() {
    let mut state = BidiState::new();
    dispatch(r#"{"id":1,"method":"session.new","params":{}}"#, &mut state);
    let r = dispatch(r#"{"id":2,"method":"session.status","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    let result = v.get("result").unwrap();
    assert_eq!(result.get("ready").and_then(|x| x.as_bool()), Some(false));
}

#[test]
fn second_session_new_errors() {
    let mut state = BidiState::new();
    dispatch(r#"{"id":1,"method":"session.new","params":{}}"#, &mut state);
    let r = dispatch(r#"{"id":2,"method":"session.new","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("session not created"));
}

#[test]
fn get_tree_empty_before_session() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":1,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    let contexts = v.get("result").unwrap().get("contexts").unwrap();
    assert_eq!(contexts.as_array().unwrap().len(), 0);
}

#[test]
fn get_tree_returns_default_context_after_session() {
    let mut state = BidiState::new();
    dispatch(r#"{"id":1,"method":"session.new","params":{}}"#, &mut state);
    let r = dispatch(r#"{"id":2,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    let contexts = v.get("result").unwrap().get("contexts").unwrap();
    let arr = contexts.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0].get("url").and_then(|x| x.as_str()), Some("about:blank"));
    // getTree даёт children как массив (не null).
    assert!(matches!(arr[0].get("children"), Some(JsonValue::Array(_))));
}

#[test]
fn subscribe_acks_empty_result() {
    let mut state = BidiState::new();
    let r = dispatch(
        r#"{"id":3,"method":"session.subscribe","params":{"events":["browsingContext.load"]}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert!(v.get("result").unwrap().as_object().unwrap().is_empty());
}

#[test]
fn session_end_acks_and_closes() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":9,"method":"session.end","params":{}}"#, &mut state);
    assert!(r.close);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
}

#[test]
fn unknown_method_returns_unknown_command() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":4,"method":"foo.bar","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("unknown command"));
    assert_eq!(v.get("id").and_then(|x| x.as_number()), Some(4.0));
}

#[test]
fn invalid_json_returns_error_with_null_id() {
    let mut state = BidiState::new();
    let r = dispatch("not json", &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("error"));
    assert!(matches!(v.get("id"), Some(JsonValue::Null)));
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("invalid argument"));
}

#[test]
fn missing_id_returns_invalid_argument() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"method":"session.status","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("invalid argument"));
}

// --- multi-context + subscriptions ---

#[test]
fn create_context_without_subscription_emits_no_event() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    let r = dispatch(r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    assert_eq!(r.frames.len(), 1); // только success
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    assert!(v.get("result").unwrap().get("context").and_then(|x| x.as_str()).is_some());
}

#[test]
fn create_context_with_subscription_emits_created() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext.created"]}}"#,
        &mut state,
    );
    let r = dispatch(r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    assert_eq!(r.frames.len(), 2); // success + event
    let ev = parse(&r.frames[1]);
    assert_eq!(ev.get("type").and_then(|x| x.as_str()), Some("event"));
    assert_eq!(ev.get("method").and_then(|x| x.as_str()), Some("browsingContext.created"));
    // created-событие даёт children:null.
    assert!(matches!(ev.get("params").unwrap().get("children"), Some(JsonValue::Null)));
}

#[test]
fn module_subscription_matches_event() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    // Подписка на весь модуль browsingContext.
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext"]}}"#,
        &mut state,
    );
    let r = dispatch(r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    assert_eq!(r.frames.len(), 2);
}

#[test]
fn unsubscribe_stops_events() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext.created"]}}"#,
        &mut state,
    );
    dispatch(
        r#"{"id":11,"method":"session.unsubscribe","params":{"events":["browsingContext.created"]}}"#,
        &mut state,
    );
    let r = dispatch(r#"{"id":12,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    assert_eq!(r.frames.len(), 1); // событие больше не приходит
}

#[test]
fn create_with_bad_reference_context_errors() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    let r = dispatch(
        r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab","referenceContext":"nope"}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("no such frame"));
}

#[test]
fn create_without_session_errors() {
    let mut state = BidiState::new();
    let r = dispatch(r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("session not created"));
}

#[test]
fn child_context_nested_in_get_tree() {
    let mut state = BidiState::new();
    let root = new_session_ctx(&mut state);
    let create_cmd = format!(
        r#"{{"id":10,"method":"browsingContext.create","params":{{"type":"tab","referenceContext":"{root}"}}}}"#
    );
    dispatch(&create_cmd, &mut state);
    let r = dispatch(r#"{"id":11,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let v = parse(&r.frames[0]);
    let arr = v.get("result").unwrap().get("contexts").unwrap().as_array().unwrap();
    // top-level — только root.
    assert_eq!(arr.len(), 1);
    let children = arr[0].get("children").unwrap().as_array().unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].get("parent").and_then(|x| x.as_str()), Some(root.as_str()));
}

#[test]
fn navigate_updates_url_and_returns_navigation() {
    let mut state = BidiState::new();
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"https://example.com/"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("type").and_then(|x| x.as_str()), Some("success"));
    let result = v.get("result").unwrap();
    assert_eq!(result.get("url").and_then(|x| x.as_str()), Some("https://example.com/"));
    assert!(result.get("navigation").and_then(|x| x.as_str()).is_some());

    // getTree отражает новый URL.
    let tr = dispatch(r#"{"id":11,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let tv = parse(&tr.frames[0]);
    let url = tv.get("result").unwrap().get("contexts").unwrap().as_array().unwrap()[0]
        .get("url")
        .and_then(|x| x.as_str());
    assert_eq!(url, Some("https://example.com/"));
}

#[test]
fn navigate_emits_load_when_subscribed() {
    let mut state = BidiState::new();
    let cid = new_session_ctx(&mut state);
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext.load"]}}"#,
        &mut state,
    );
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}","url":"https://x.test/"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert_eq!(r.frames.len(), 2);
    let ev = parse(&r.frames[1]);
    assert_eq!(ev.get("method").and_then(|x| x.as_str()), Some("browsingContext.load"));
    assert_eq!(ev.get("params").unwrap().get("url").and_then(|x| x.as_str()), Some("https://x.test/"));
}

#[test]
fn navigate_missing_url_errors() {
    let mut state = BidiState::new();
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.navigate","params":{{"context":"{cid}"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("invalid argument"));
}

#[test]
fn navigate_unknown_context_errors() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    let r = dispatch(
        r#"{"id":10,"method":"browsingContext.navigate","params":{"context":"nope","url":"https://a/"}}"#,
        &mut state,
    );
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("no such frame"));
}

#[test]
fn close_removes_context() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    let cr = dispatch(r#"{"id":10,"method":"browsingContext.create","params":{"type":"tab"}}"#, &mut state);
    let new_cid = parse(&cr.frames[0]).get("result").unwrap().get("context").unwrap().as_str().unwrap().to_owned();

    let cmd = format!(
        r#"{{"id":11,"method":"browsingContext.close","params":{{"context":"{new_cid}"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert_eq!(r.frames.len(), 1);
    assert_eq!(parse(&r.frames[0]).get("type").and_then(|x| x.as_str()), Some("success"));

    // getTree больше не содержит закрытый контекст (остаётся только default).
    let tr = dispatch(r#"{"id":12,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let tv = parse(&tr.frames[0]);
    let arr = tv.get("result").unwrap().get("contexts").unwrap().as_array().unwrap();
    assert_eq!(arr.len(), 1);
}

#[test]
fn close_emits_destroyed_when_subscribed() {
    let mut state = BidiState::new();
    let cid = new_session_ctx(&mut state);
    dispatch(
        r#"{"id":9,"method":"session.subscribe","params":{"events":["browsingContext.contextDestroyed"]}}"#,
        &mut state,
    );
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.close","params":{{"context":"{cid}"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert_eq!(r.frames.len(), 2);
    let ev = parse(&r.frames[1]);
    assert_eq!(ev.get("method").and_then(|x| x.as_str()), Some("browsingContext.contextDestroyed"));
    assert_eq!(ev.get("params").unwrap().get("context").and_then(|x| x.as_str()), Some(cid.as_str()));
}

#[test]
fn close_cascades_to_children() {
    let mut state = BidiState::new();
    let root = new_session_ctx(&mut state);
    let create_cmd = format!(
        r#"{{"id":10,"method":"browsingContext.create","params":{{"type":"tab","referenceContext":"{root}"}}}}"#
    );
    dispatch(&create_cmd, &mut state);
    // Закрываем root → потомок тоже исчезает.
    let close_cmd = format!(
        r#"{{"id":11,"method":"browsingContext.close","params":{{"context":"{root}"}}}}"#
    );
    dispatch(&close_cmd, &mut state);
    let tr = dispatch(r#"{"id":12,"method":"browsingContext.getTree","params":{}}"#, &mut state);
    let tv = parse(&tr.frames[0]);
    let arr = tv.get("result").unwrap().get("contexts").unwrap().as_array().unwrap();
    assert_eq!(arr.len(), 0);
}

#[test]
fn close_missing_context_errors() {
    let mut state = BidiState::new();
    new_session_ctx(&mut state);
    let r = dispatch(r#"{"id":10,"method":"browsingContext.close","params":{"context":"nope"}}"#, &mut state);
    let v = parse(&r.frames[0]);
    assert_eq!(v.get("error").and_then(|x| x.as_str()), Some("no such frame"));
}

#[test]
fn activate_validates_context() {
    let mut state = BidiState::new();
    let cid = new_session_ctx(&mut state);
    let cmd = format!(
        r#"{{"id":10,"method":"browsingContext.activate","params":{{"context":"{cid}"}}}}"#
    );
    let r = dispatch(&cmd, &mut state);
    assert_eq!(parse(&r.frames[0]).get("type").and_then(|x| x.as_str()), Some("success"));

    let bad = dispatch(r#"{"id":11,"method":"browsingContext.activate","params":{"context":"nope"}}"#, &mut state);
    assert_eq!(parse(&bad.frames[0]).get("error").and_then(|x| x.as_str()), Some("no such frame"));
}

#[test]
fn script_evaluate_unknown_context_returns_error() {
    let mut state = BidiState::new();
    let result = dispatch(
        r#"{"id":1,"method":"script.evaluate","params":{"expression":"1+1","target":{"context":"bad-ctx"},"awaitPromise":false}}"#,
        &mut state,
    );
    assert!(!result.close);
    assert!(result.frames[0].contains("no such frame"), "got: {}", result.frames[0]);
}

#[test]
fn script_evaluate_no_context_returns_stub() {
    let mut state = BidiState::new();
    // No context given — should return stub without error.
    let result = dispatch(
        r#"{"id":2,"method":"script.evaluate","params":{"expression":"1+1","awaitPromise":false}}"#,
        &mut state,
    );
    assert!(result.frames[0].contains("undefined"), "got: {}", result.frames[0]);
}

#[test]
fn script_add_preload_returns_script_id() {
    let mut state = BidiState::new();
    let result = dispatch(
        r#"{"id":3,"method":"script.addPreloadScript","params":{"functionDeclaration":"()=>{}"}}"#,
        &mut state,
    );
    assert!(result.frames[0].contains("script"), "got: {}", result.frames[0]);
}

#[test]
fn script_remove_preload_acks() {
    let mut state = BidiState::new();
    // Add a preload script first to get a valid ID.
    let add_result = dispatch(
        r#"{"id":3,"method":"script.addPreloadScript","params":{"functionDeclaration":"()=>{}"}}"#,
        &mut state,
    );
    let script_id = parse(&add_result.frames[0])
        .get("result")
        .unwrap()
        .get("script")
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let cmd = format!(
        r#"{{"id":4,"method":"script.removePreloadScript","params":{{"script":"{script_id}"}}}}"#
    );
    let result = dispatch(&cmd, &mut state);
    assert!(result.frames[0].contains("success"), "got: {}", result.frames[0]);
    assert_eq!(state.preload_script_count(), 0);
}
