//! Process-global network-intercept registry (WebDriver BiDi `network.addIntercept` +
//! `continueRequest`/`failRequest`, BUG-295 remainder; `responseStarted` phase
//! + `continueResponse`, DEVX-20).
//!
//! Same process-global shape as the offline/UA-override toggles in `lib.rs`
//! (`GLOBAL_OFFLINE`/`GLOBAL_UA_OVERRIDE`): the BiDi session's intercept rules
//! are synced here so [`pause_for_intercept`] — called from the one
//! `fetch_with_redirect` chokepoint every fetch path already funnels through —
//! sees them regardless of which `HttpClient`/thread issues the request.
//!
//! Unlike the offline/UA toggles, an intercept match doesn't just flip a flag:
//! it genuinely pauses the calling thread until a BiDi client resolves it
//! (`resolve_intercept`) or [`INTERCEPT_DECISION_TIMEOUT`] elapses. The
//! calling thread is always fetch()'s own worker thread (see
//! `crates/js/src/dom.rs`'s async fetch bridge), never the JS engine or UI
//! thread, so this pause cannot freeze the page or the browser chrome.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::time::Duration;

/// One network intercept rule registered via `network.addIntercept` and
/// synced from the live BiDi session (`BidiState::intercepts`) to this
/// process-global registry.
#[derive(Clone, Debug)]
pub struct GlobalIntercept {
    /// Opaque intercept identifier (BiDi `intercept`), used only for removal.
    pub id: String,
    /// Phases at which this rule applies. `"beforeRequestSent"` pauses before
    /// the request is sent ([`pause_for_intercept`]); `"responseStarted"`
    /// pauses after the response status line + headers arrived, before the
    /// body reaches the consumer ([`pause_for_response_started`], DEVX-20).
    /// `"authRequired"` is not a phase of this registry: the BiDi layer
    /// rejects it as `unsupported operation` at `network.addIntercept`
    /// (HTTP-auth challenges are not a first-class event in `lumen_network`).
    pub phases: Vec<String>,
    /// URL patterns to match (BiDi urlPattern `type: "string"` — exact match
    /// against the request's serialized URL). Empty means match-all.
    pub url_patterns: Vec<String>,
}

/// Overrides delivered with [`InterceptDecision::Continue`]
/// (`network.continueRequest`/`continueResponse`, MCP `resolve_intercept`;
/// MCP-TOTAL-S7g-2/S7g-3). One struct serves both phases: the request half
/// (`url`/`method`/`body`) applies at `beforeRequestSent`, the response half
/// (`status`) at `responseStarted`; `headers` is shared — wire header pairs
/// in both phases, one format. Fields inapplicable to the paused request's
/// phase are rejected at the live-window boundary ([`intercept_phase`] is
/// what the driver checks), never silently dropped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestOverride {
    /// Redirect the request to this absolute URL. The new address re-runs
    /// the same hop prologue as the original (HSTS, scheme validation,
    /// mixed-content, block-lists) — an override does not cancel them.
    pub url: Option<String>,
    /// Replace the HTTP method on the wire.
    pub method: Option<String>,
    /// Append `Name: Value` pairs to the wire header block (request phase: a
    /// `Content-Type` pair rides the request body instead of the extra-header
    /// block; response phase: appended to the response's header block).
    pub headers: Vec<(String, String)>,
    /// Replace the request body bytes.
    pub body: Option<Vec<u8>>,
    /// Replace the response status code (`responseStarted` only, S7g-3):
    /// applied to the hop's response right after the pause, so an overridden
    /// 3xx with a `Location` header really redirects and a 200 runs body
    /// decoding. There is no reason-phrase field — the engine carries no
    /// wire phrase (h1 drops it at parse, h2/h3 have none; every consumer
    /// derives the text from the code), so BiDi `reasonPhrase` is rejected
    /// as `unsupported operation` at the boundary.
    pub status: Option<u16>,
}

/// Decision delivered for a paused request via `network.continueRequest`
/// (`Continue`) or `network.failRequest` (`Fail`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InterceptDecision {
    /// Let the request proceed — with the given overrides applied, if any.
    Continue(RequestOverride),
    /// Fail the request as if blocked by the client.
    Fail,
}

/// Maximum time a request pauses waiting for a BiDi client's decision before
/// it's treated as failed. Not mandated by WebDriver BiDi (a real client is
/// expected to decide promptly) — bounds a client that registers an intercept
/// and never resolves it, so one forgotten intercept can't hang a fetch
/// forever (same spirit as `NAVIGATE_LOAD_TIMEOUT_MS`/`DEFAULT_TIMEOUT`
/// elsewhere in the automation stack).
const INTERCEPT_DECISION_TIMEOUT: Duration = Duration::from_secs(30);

static GLOBAL_INTERCEPTS: RwLock<Vec<GlobalIntercept>> = RwLock::new(Vec::new());

/// Register (or replace, if `id` already exists) a global intercept rule.
pub fn add_global_intercept(rule: GlobalIntercept) {
    if let Ok(mut rules) = GLOBAL_INTERCEPTS.write() {
        rules.retain(|r| r.id != rule.id);
        rules.push(rule);
    }
}

/// Remove a previously registered global intercept rule by id. No-op if unknown.
pub fn remove_global_intercept(id: &str) {
    if let Ok(mut rules) = GLOBAL_INTERCEPTS.write() {
        rules.retain(|r| r.id != id);
    }
}

/// Whether any registered rule matches `url` for `phase`.
fn matches_active_intercept(url: &str, phase: &str) -> bool {
    GLOBAL_INTERCEPTS.read().is_ok_and(|rules| {
        rules.iter().any(|r| {
            r.phases.iter().any(|p| p == phase)
                && (r.url_patterns.is_empty() || r.url_patterns.iter().any(|p| p == url))
        })
    })
}

/// One request newly paused since the last drain — data for the
/// `network.beforeRequestSent` / `network.responseStarted` event a BiDi
/// connection should deliver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterceptAnnouncement {
    /// The paused request's chokepoint id (`req-N`, minted per
    /// `fetch_with_redirect` — MCP-TOTAL-S7g-1); what
    /// `continueRequest`/`continueResponse`/`failRequest` reference.
    pub request_id: String,
    /// URL of the paused request.
    pub url: String,
    /// Phase the request is paused at: `"beforeRequestSent"` or `"responseStarted"`.
    pub phase: String,
    /// HTTP status of the response (`responseStarted` only).
    pub status: Option<u16>,
}

/// One request currently paused awaiting a BiDi decision.
struct PendingIntercept {
    /// URL of the paused request (`network.beforeRequestSent` event data).
    url: String,
    /// Phase the request is paused at.
    phase: String,
    /// HTTP status of the response (`responseStarted` only).
    status: Option<u16>,
    /// `None` while paused; set once `resolve_intercept` delivers a decision.
    decision: Option<InterceptDecision>,
    /// Whether [`drain_new_intercept_announcements`] has already reported this pause.
    announced: bool,
}

/// Registry of in-flight paused requests, keyed by the chokepoint-minted
/// request id, plus the condvar the waiting fetch thread(s) block on.
struct InterceptRegistry {
    pending: HashMap<String, PendingIntercept>,
}

/// `(registry, decision_condvar, registered_condvar)`: `decision_condvar` is
/// notified by [`resolve_intercept`] when a pause's decision is set (what
/// [`pause_for_intercept`]'s own wait blocks on); `registered_condvar` is
/// notified by [`pause_for_intercept`] when a new pause is inserted (what
/// [`wait_for_new_intercept_announcement`] blocks on) — two separate condvars
/// on the same mutex so a decision-resolve can't spuriously wake a caller
/// that is only waiting for a new registration, and vice versa.
fn registry() -> &'static (Mutex<InterceptRegistry>, Condvar, Condvar) {
    static REGISTRY: OnceLock<(Mutex<InterceptRegistry>, Condvar, Condvar)> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        (
            Mutex::new(InterceptRegistry { pending: HashMap::new() }),
            Condvar::new(),
            Condvar::new(),
        )
    })
}

/// If `url` matches an active intercept rule for `phase`, register a pending
/// pause under `request_id` — the chokepoint-minted fetch id (`req-N`,
/// MCP-TOTAL-S7g-1; one id per `fetch_with_redirect`, shared by redirect
/// hops, so `resolve_intercept` addresses the same id the events and the
/// body ring use) — and block the calling thread until [`resolve_intercept`]
/// decides it or [`INTERCEPT_DECISION_TIMEOUT`] elapses. Returns
/// `Ok(overrides)` to continue the request (apply the overrides, if any),
/// `Err(reason)` to fail it — same contract the offline/mixed-content/filter
/// blocks in `fetch_with_redirect` already follow (caller propagates as a
/// network error, no `RequestStarted`/`RequestCompleted`).
///
/// A no-op (empty overrides) when nothing matches — the common case, so
/// every fetch pays only one `RwLock::read` + a linear scan of (usually
/// zero) rules.
pub fn pause_for_intercept(url: &str, phase: &str, request_id: &str) -> Result<RequestOverride, String> {
    pause(url, phase, None, request_id)
}

/// `responseStarted` counterpart of [`pause_for_intercept`] (DEVX-20): called
/// from `fetch_with_redirect` right after a hop's status line + headers
/// arrived (before the body is read or any redirect/auth-retry branching),
/// with the response `status` reported in `network.responseStarted`.
/// `Ok(overrides)` → `network.continueResponse` — the caller applies the
/// response half (`status`/`headers`, S7g-3) to the hop's response; the
/// request half is already spent (the request is on the wire) and is
/// rejected for this phase at the live-window boundary. `Err(reason)` →
/// `failRequest` or a timeout, propagated as a network error like the other
/// blocks.
pub fn pause_for_response_started(url: &str, status: u16, request_id: &str) -> Result<RequestOverride, String> {
    pause(url, "responseStarted", Some(status), request_id)
}

fn pause(url: &str, phase: &str, status: Option<u16>, request_id: &str) -> Result<RequestOverride, String> {
    if !matches_active_intercept(url, phase) {
        return Ok(RequestOverride::default());
    }
    let (mutex, decision_condvar, registered_condvar) = registry();

    {
        let Ok(mut reg) = mutex.lock() else {
            return Err("intercept registry poisoned".to_owned());
        };
        reg.pending
            .insert(
            request_id.to_owned(),
            PendingIntercept { url: url.to_owned(), phase: phase.to_owned(), status, decision: None, announced: false },
        );
    }
    registered_condvar.notify_all();

    let Ok(guard) = mutex.lock() else {
        return Err("intercept registry poisoned".to_owned());
    };
    let wait_result = decision_condvar.wait_timeout_while(guard, INTERCEPT_DECISION_TIMEOUT, |reg| {
        reg.pending.get(request_id).is_some_and(|p| p.decision.is_none())
    });
    let Ok((mut guard, timeout)) = wait_result else {
        return Err("intercept registry poisoned".to_owned());
    };
    let decision = guard.pending.remove(request_id).and_then(|p| p.decision);
    drop(guard);

    match decision {
        Some(InterceptDecision::Continue(ov)) => Ok(ov),
        Some(InterceptDecision::Fail) => {
            Err(format!("net::ERR_BLOCKED_BY_CLIENT (intercept {request_id})"))
        }
        None => {
            debug_assert!(timeout.timed_out(), "removed without a decision but not timed out");
            Err(format!(
                "net::ERR_BLOCKED_BY_CLIENT (intercept {request_id} timed out awaiting a decision)"
            ))
        }
    }
}

/// Deliver a decision for a paused request (`network.continueRequest`/
/// `network.failRequest`). Returns `true` if `request_id` matched an
/// outstanding pause, `false` for an unknown id — an unknown id is not an
/// error at this layer (the BiDi handler ACKs either way, mirroring the
/// bare-ACK tolerance it already had before real bookkeeping existed).
pub fn resolve_intercept(request_id: &str, decision: InterceptDecision) -> bool {
    let (mutex, decision_condvar, _registered_condvar) = registry();
    let Ok(mut reg) = mutex.lock() else { return false };
    let Some(pending) = reg.pending.get_mut(request_id) else { return false };
    pending.decision = Some(decision);
    drop(reg);
    decision_condvar.notify_all();
    true
}

/// Phase the request `request_id` is currently paused at
/// (`"beforeRequestSent"` / `"responseStarted"`), or `None` when no pause is
/// outstanding under this id (unknown or already resolved). The live-window
/// boundary uses it to honestly reject request-override fields aimed at the
/// wrong phase instead of silently dropping them (MCP-TOTAL-S7g-2).
pub fn intercept_phase(request_id: &str) -> Option<String> {
    let (mutex, _decision_condvar, _registered_condvar) = registry();
    let Ok(reg) = mutex.lock() else { return None };
    reg.pending.get(request_id).map(|p| p.phase.clone())
}

/// Drain requests newly paused since the last call — data for the
/// `network.beforeRequestSent` / `network.responseStarted` events a BiDi
/// connection should deliver. Each pending request is reported at most once.
pub fn drain_new_intercept_announcements() -> Vec<InterceptAnnouncement> {
    let (mutex, _decision_condvar, _registered_condvar) = registry();
    let Ok(mut reg) = mutex.lock() else { return Vec::new() };
    take_unannounced(&mut reg)
}

fn take_unannounced(reg: &mut InterceptRegistry) -> Vec<InterceptAnnouncement> {
    reg.pending
        .iter_mut()
        .filter(|(_, p)| !p.announced)
        .map(|(id, p)| {
            p.announced = true;
            InterceptAnnouncement {
                request_id: id.clone(),
                url: p.url.clone(),
                phase: p.phase.clone(),
                status: p.status,
            }
        })
        .collect()
}

/// Block until a request newly paused (since the last announcement) appears,
/// or `timeout` elapses — the event-driven counterpart to
/// [`drain_new_intercept_announcements`]'s poll. `pause_for_intercept` notifies
/// `registered_condvar` right after inserting a pending pause, so this wakes
/// as soon as one exists instead of on a fixed poll schedule; that schedule
/// (`for _ in 0..N { drain(); sleep(5ms) }`) is what made
/// `global_intercept_pauses_real_fetch_until_resolved` and this module's own
/// blocking tests flake under `scoped-test.sh`'s parallel load (BUG-783): the
/// fetch thread could simply not get scheduled within the fixed wall-clock
/// budget. Returns an empty `Vec` on timeout, same as an empty poll loop.
pub fn wait_for_new_intercept_announcement(timeout: Duration) -> Vec<InterceptAnnouncement> {
    let (mutex, _decision_condvar, registered_condvar) = registry();
    let Ok(guard) = mutex.lock() else { return Vec::new() };
    let wait_result =
        registered_condvar.wait_timeout_while(guard, timeout, |reg| !reg.pending.values().any(|p| !p.announced));
    let Ok((mut guard, _timeout)) = wait_result else { return Vec::new() };
    take_unannounced(&mut guard)
}

/// Serializes every test (in this module AND `lib.rs`'s own
/// `global_intercept_pauses_real_fetch_until_resolved`) that touches
/// `GLOBAL_INTERCEPTS`/the pending-request registry — both are process-wide,
/// so two such tests running concurrently under cargo's default parallel
/// test execution would double-count each other's `drain_new_intercept_
/// announcements()` results or have one test's `cleanup()` clear state a
/// concurrently-running test still needs (same rationale as
/// `lib.rs::tests::BUG_295_GLOBAL_TEST_LOCK`, a separate lock for the
/// offline/UA-override globals).
#[cfg(test)]
pub(crate) static GLOBAL_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration as StdDuration;

    fn cleanup() {
        if let Ok(mut rules) = GLOBAL_INTERCEPTS.write() {
            rules.clear();
        }
        let (mutex, _, _) = registry();
        if let Ok(mut reg) = mutex.lock() {
            reg.pending.clear();
        }
    }

    #[test]
    fn non_matching_url_is_noop() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        add_global_intercept(GlobalIntercept {
            id: "i1".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec!["http://example.test/only-this".into()],
        });
        assert_eq!(
            pause_for_intercept("http://example.test/other", "beforeRequestSent", "req-1"),
            Ok(RequestOverride::default())
        );
        cleanup();
    }

    #[test]
    fn continue_decision_unblocks_with_ok() {
        // Guard held for the whole test (not just around each call) — a
        // background thread keeps the pause open across the polling loop
        // below, a window another lock-holding test must not run inside.
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        // A specific (non-match-all) URL — the pause stays open for up to
        // ~1s below; an empty `url_patterns` would match ANY concurrently
        // running *unrelated* test's real fetch too (those don't take this
        // lock, since they don't know about intercepts at all).
        let url = "http://example.test/continue-decision-unblocks-with-ok";
        add_global_intercept(GlobalIntercept {
            id: "i2".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_intercept(url, "beforeRequestSent", "req-2"));
        // Wait until the request is registered, then resolve it as Continue.
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        assert_eq!(announced.len(), 1, "expected exactly one paused request to be announced");
        assert_eq!(announced[0].url, url);
        assert_eq!(announced[0].phase, "beforeRequestSent");
        assert!(resolve_intercept(&announced[0].request_id, InterceptDecision::Continue(RequestOverride::default())));
        assert_eq!(handle.join().expect("thread panicked"), Ok(RequestOverride::default()));
        cleanup();
    }

    #[test]
    fn fail_decision_unblocks_with_err() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        let url = "http://example.test/fail-decision-unblocks-with-err";
        add_global_intercept(GlobalIntercept {
            id: "i3".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_intercept(url, "beforeRequestSent", "req-2"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        let request_id = announced.into_iter().next().map(|a| a.request_id).expect("request never registered");
        assert!(resolve_intercept(&request_id, InterceptDecision::Fail));
        let result = handle.join().expect("thread panicked");
        assert!(result.is_err());
        cleanup();
    }

    #[test]
    fn unknown_request_id_resolve_returns_false() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        assert!(!resolve_intercept("nonexistent-request-id", InterceptDecision::Fail));
    }

    #[test]
    fn continue_override_reaches_the_paused_fetch() {
        // MCP-TOTAL-S7g-2: решение с полями запроса доезжает от
        // `resolve_intercept` до возврата `pause` без потерь — таймаут без
        // решения проверять не нужно (ветка Fail/None уже покрыта выше).
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        let url = "http://example.test/continue-override";
        add_global_intercept(GlobalIntercept {
            id: "io1".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_intercept(url, "beforeRequestSent", "req-o"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        let request_id = announced.into_iter().next().map(|a| a.request_id).expect("never paused");
        let ov = RequestOverride {
            url: Some("http://example.test/redirected".into()),
            method: Some("POST".into()),
            headers: vec![("X-Probe".into(), "1".into())],
            body: Some(b"payload".to_vec()),
            status: None,
        };
        assert!(resolve_intercept(&request_id, InterceptDecision::Continue(ov)));
        let delivered = handle.join().expect("thread panicked").expect("continue must unblock");
        assert_eq!(delivered.url.as_deref(), Some("http://example.test/redirected"));
        assert_eq!(delivered.method.as_deref(), Some("POST"));
        assert_eq!(delivered.headers, vec![("X-Probe".to_owned(), "1".to_owned())]);
        assert_eq!(delivered.body.as_deref(), Some(b"payload".as_slice()));
        cleanup();
    }

    #[test]
    fn intercept_phase_reports_pending_pause_and_none_otherwise() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        assert_eq!(intercept_phase("req-p"), None, "no pause outstanding — no phase");
        let url = "http://example.test/intercept-phase";
        add_global_intercept(GlobalIntercept {
            id: "ip1".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_intercept(url, "beforeRequestSent", "req-p"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        assert_eq!(announced.len(), 1);
        assert_eq!(intercept_phase("req-p"), Some("beforeRequestSent".to_owned()));
        assert!(resolve_intercept("req-p", InterceptDecision::Continue(RequestOverride::default())));
        assert_eq!(handle.join().expect("thread panicked").expect("continue"), RequestOverride::default());
        assert_eq!(intercept_phase("req-p"), None, "resolved pause no longer reports a phase");
        cleanup();
    }

    #[test]
    fn response_started_pauses_and_reports_status() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        let url = "http://example.test/response-started-pauses";
        add_global_intercept(GlobalIntercept {
            id: "i6".into(),
            phases: vec!["responseStarted".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_response_started(url, 404, "req-3"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        assert_eq!(announced.len(), 1, "expected exactly one paused response");
        assert_eq!(announced[0].phase, "responseStarted");
        assert_eq!(announced[0].status, Some(404));
        assert_eq!(announced[0].url, url);
        assert!(!handle.is_finished(), "response must stay paused until resolved");
        assert!(resolve_intercept(&announced[0].request_id, InterceptDecision::Continue(RequestOverride::default())));
        assert_eq!(handle.join().expect("thread panicked"), Ok(RequestOverride::default()));
        cleanup();
    }

    #[test]
    fn response_started_override_carries_status_and_headers() {
        // MCP-TOTAL-S7g-3: решение `continueResponse` с полями ответа доезжает
        // от `resolve_intercept` до возврата `pause` без потерь.
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        let url = "http://example.test/response-started-override";
        add_global_intercept(GlobalIntercept {
            id: "i9".into(),
            phases: vec!["responseStarted".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_response_started(url, 200, "req-rso"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        let request_id = announced.into_iter().next().map(|a| a.request_id).expect("never paused");
        let ov = RequestOverride {
            status: Some(404),
            headers: vec![("X-Probe".into(), "s7g3".into())],
            ..RequestOverride::default()
        };
        assert!(resolve_intercept(&request_id, InterceptDecision::Continue(ov)));
        let delivered = handle.join().expect("thread panicked").expect("continue must unblock");
        assert_eq!(delivered.status, Some(404));
        assert_eq!(delivered.headers, vec![("X-Probe".to_owned(), "s7g3".to_owned())]);
        assert_eq!(delivered.url, None);
        cleanup();
    }

    #[test]
    fn response_started_fail_decision_errors() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        let url = "http://example.test/response-started-fails";
        add_global_intercept(GlobalIntercept {
            id: "i7".into(),
            phases: vec!["responseStarted".into()],
            url_patterns: vec![url.to_owned()],
        });
        let handle = thread::spawn(move || pause_for_response_started(url, 200, "req-4"));
        let announced = wait_for_new_intercept_announcement(StdDuration::from_secs(5));
        let request_id = announced.into_iter().next().map(|a| a.request_id).expect("never paused");
        assert!(resolve_intercept(&request_id, InterceptDecision::Fail));
        assert!(handle.join().expect("thread panicked").is_err());
        cleanup();
    }

    #[test]
    fn response_started_ignores_before_request_rule() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        add_global_intercept(GlobalIntercept {
            id: "i8".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![],
        });
        assert_eq!(
            pause_for_response_started("http://example.test/page", 200, "req-5"),
            Ok(RequestOverride::default())
        );
        cleanup();
    }

    #[test]
    fn phase_mismatch_does_not_pause() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        add_global_intercept(GlobalIntercept {
            id: "i4".into(),
            phases: vec!["responseStarted".into()],
            url_patterns: vec![],
        });
        assert_eq!(
            pause_for_intercept("http://example.test/page", "beforeRequestSent", "req-6"),
            Ok(RequestOverride::default())
        );
        cleanup();
    }

    #[test]
    fn remove_global_intercept_stops_matching() {
        let _guard = GLOBAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cleanup();
        add_global_intercept(GlobalIntercept {
            id: "i5".into(),
            phases: vec!["beforeRequestSent".into()],
            url_patterns: vec![],
        });
        remove_global_intercept("i5");
        assert_eq!(
            pause_for_intercept("http://example.test/page", "beforeRequestSent", "req-6"),
            Ok(RequestOverride::default())
        );
        cleanup();
    }
}
