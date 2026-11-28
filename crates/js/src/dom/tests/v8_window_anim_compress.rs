//! Тесты `v8_window_anim_compress`, вынесенные из `dom.rs` (дорожка SPLIT, батч JS-1).

use super::*;
use crate::v8_runtime::V8JsRuntime;

// V8 twin of the (removed) QuickJS `runtime_with_dom` helper.
fn v8_runtime_with_dom(doc: Arc<Mutex<Document>>) -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    rt.eval("__lumen_C._LUMEN_EXTENSION_ACTIVE = true").unwrap();
    rt.install_dom(doc, "", None, None, None, None, None, None, None, None, None, false, None)
        .unwrap();
    rt
}

// V8 twin of the (removed) QuickJS `runtime_deterministic` helper.
fn v8_runtime_deterministic(doc: Arc<Mutex<Document>>, url: &str) -> V8JsRuntime {
    v8_runtime_deterministic_cfg(doc, url, None, false)
}

// DEVX-16: like `v8_runtime_deterministic`, but exposes the `--rng-seed`
// override / `--monotonic-clock` knobs instead of hardcoding them off.
fn v8_runtime_deterministic_cfg(
    doc: Arc<Mutex<Document>>,
    url: &str,
    rng_seed: Option<u64>,
    monotonic_clock: bool,
) -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    rt.set_deterministic_mode(true, rng_seed, monotonic_clock);
    rt.install_dom(doc, url, None, None, None, None, None, None, None, None, None, false, None).unwrap();
    rt
}

fn bool_eval(rt: &V8JsRuntime, script: &str) -> bool {
    rt.eval(script).unwrap() == lumen_core::JsValue::Bool(true)
}

// ── document.caretPositionFromPoint tests ──────────────────────────────────

#[test]
fn caret_position_from_point_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt, "typeof document.caretPositionFromPoint === 'function'"));
}

#[test]
fn caret_position_from_point_returns_object() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt,
        "(function() { \
                   var cp = document.caretPositionFromPoint(10, 20); \
                   return cp !== null && cp.offsetNode !== undefined && typeof cp.offset === 'number'; \
                 })()"));
}

#[test]
fn caret_position_from_point_has_get_client_rects() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt,
        "(function() { \
                   var cp = document.caretPositionFromPoint(0, 0); \
                   return cp !== null && typeof cp.getClientRects === 'function'; \
                 })()"));
}

// ── document.caretRangeFromPoint tests (BUG-474) ───────────────────────────

#[test]
fn caret_range_from_point_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt, "typeof document.caretRangeFromPoint === 'function'"));
}

#[test]
fn caret_range_from_point_returns_range_instance_with_zero_offsets() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt,
        "(function() { \
                   var r = document.caretRangeFromPoint(); \
                   return r instanceof Range && r.startOffset === 0 && r.endOffset === 0 \
                       && r.collapsed === true; \
                 })()"));
}

// ── _lumen_gc_collect tests ────────────────────────────────────────────────

#[test]
fn gc_collect_removes_listener_entries() {
    let rt = v8_runtime_with_dom(make_doc());
    // Register two listeners on nid=42 and one on nid=99.
    rt.eval("_lumen_add_listener(42,'click',function(){}); \
                     _lumen_add_listener(42,'mouseover',function(){}); \
                     _lumen_add_listener(99,'click',function(){});")
        .unwrap();
    // Verify target listeners are present before collect.
    let has42click = rt.eval("'42:click' in _lumen_listeners").unwrap();
    assert_eq!(has42click, lumen_core::JsValue::Bool(true));
    let has42over = rt.eval("'42:mouseover' in _lumen_listeners").unwrap();
    assert_eq!(has42over, lumen_core::JsValue::Bool(true));

    // Collect nid=42 → its entries should be deleted; nid=99 must survive.
    rt.eval("_lumen_gc_collect([42]);").unwrap();

    let gone42click = rt.eval("'42:click' in _lumen_listeners").unwrap();
    assert_eq!(gone42click, lumen_core::JsValue::Bool(false));
    let gone42over = rt.eval("'42:mouseover' in _lumen_listeners").unwrap();
    assert_eq!(gone42over, lumen_core::JsValue::Bool(false));
    // nid=99 must survive.
    let has99 = rt.eval("'99:click' in _lumen_listeners").unwrap();
    assert_eq!(has99, lumen_core::JsValue::Bool(true));
}

#[test]
fn gc_collect_removes_input_value_entry() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("_input_values[7] = 'hello'; _input_values[8] = 'world';")
        .unwrap();
    rt.eval("_lumen_gc_collect([7]);").unwrap();

    // Deleted property → undefined → JsValue::Null (from_rq maps both).
    let v7 = rt.eval("_input_values[7]").unwrap();
    assert_eq!(v7, lumen_core::JsValue::Null);

    let v8 = rt.eval("_input_values[8]").unwrap();
    assert_eq!(v8, lumen_core::JsValue::String("world".into()));
}

#[test]
fn gc_collect_empty_array_is_noop() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("_lumen_add_listener(5,'click',function(){});").unwrap();
    rt.eval("_lumen_gc_collect([]);").unwrap();
    // nid=5 listener must still be there.
    let has5 = rt.eval("'5:click' in _lumen_listeners").unwrap();
    assert_eq!(has5, lumen_core::JsValue::Bool(true));
}

#[test]
fn gc_collect_unknown_nid_is_noop() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("_lumen_add_listener(3,'focus',function(){});").unwrap();
    rt.eval("_lumen_gc_collect([9999]);").unwrap();
    // nid=3 listener must still be there.
    let has3 = rt.eval("'3:focus' in _lumen_listeners").unwrap();
    assert_eq!(has3, lumen_core::JsValue::Bool(true));
}

// ── deterministic render mode (8F) tests ─────────────────────────────────

#[test]
fn deterministic_date_now_returns_zero() {
    let rt = v8_runtime_deterministic(make_doc(), "http://x.com/#test");
    let v = rt.eval("Date.now()").unwrap();
    assert_eq!(v, lumen_core::JsValue::Number(0.0), "Date.now() must be 0 in deterministic mode");
}

#[test]
fn deterministic_performance_now_returns_zero() {
    let rt = v8_runtime_deterministic(make_doc(), "http://x.com/");
    let v = rt.eval("performance.now()").unwrap();
    assert_eq!(v, lumen_core::JsValue::Number(0.0), "performance.now() must be 0 in deterministic mode");
}

#[test]
fn deterministic_math_random_reproducible() {
    // Two runtimes with same URL fragment must produce identical random sequences.
    let rt_a = v8_runtime_deterministic(make_doc(), "http://x.com/#seed42");
    let rt_b = v8_runtime_deterministic(make_doc(), "http://y.org/other#seed42");
    let seq_a: Vec<_> = (0..5).map(|_| rt_a.eval("Math.random()").unwrap()).collect();
    let seq_b: Vec<_> = (0..5).map(|_| rt_b.eval("Math.random()").unwrap()).collect();
    assert_eq!(seq_a, seq_b, "same fragment → same random sequence");
}

#[test]
fn deterministic_math_random_different_seeds() {
    // Different fragments must produce different sequences.
    let rt_a = v8_runtime_deterministic(make_doc(), "http://x.com/#foo");
    let rt_b = v8_runtime_deterministic(make_doc(), "http://x.com/#bar");
    let r_a = rt_a.eval("Math.random()").unwrap();
    let r_b = rt_b.eval("Math.random()").unwrap();
    assert_ne!(r_a, r_b, "different fragments → different random values");
}

#[test]
fn deterministic_math_random_in_range() {
    let rt = v8_runtime_deterministic(make_doc(), "http://x.com/#test");
    for _ in 0..20 {
        if let lumen_core::JsValue::Number(v) = rt.eval("Math.random()").unwrap() {
            assert!((0.0..1.0).contains(&v), "Math.random() must be in [0, 1): got {v}");
        } else {
            panic!("Math.random() must return a number");
        }
    }
}

#[test]
fn normal_mode_date_now_nonzero() {
    // In non-deterministic mode Date.now() must return a positive value (wall clock).
    let rt = v8_runtime_with_dom(make_doc());
    if let lumen_core::JsValue::Number(v) = rt.eval("Date.now()").unwrap() {
        assert!(v > 0.0, "Date.now() must be positive in normal mode");
    } else {
        panic!("Date.now() must return a number");
    }
}

// ── DEVX-16: --rng-seed / --monotonic-clock reach the JS runtime ─────────

#[test]
fn rng_seed_override_beats_url_hash() {
    // Different URLs, but the same explicit `--rng-seed` override, must
    // produce identical Math.random sequences (the override takes
    // precedence over URL-hash derivation).
    let rt_a = v8_runtime_deterministic_cfg(make_doc(), "http://x.com/#foo", Some(7), false);
    let rt_b = v8_runtime_deterministic_cfg(make_doc(), "http://y.org/other#bar", Some(7), false);
    let seq_a: Vec<_> = (0..5).map(|_| rt_a.eval("Math.random()").unwrap()).collect();
    let seq_b: Vec<_> = (0..5).map(|_| rt_b.eval("Math.random()").unwrap()).collect();
    assert_eq!(seq_a, seq_b, "same --rng-seed override → same random sequence regardless of URL");
}

#[test]
fn rng_seed_override_differs_from_default_url_derivation() {
    // Same URL fragment, but one runtime gets an explicit override —
    // the override must NOT collapse to the URL-hash-derived sequence.
    let rt_default = v8_runtime_deterministic(make_doc(), "http://x.com/#test");
    let rt_override = v8_runtime_deterministic_cfg(make_doc(), "http://x.com/#test", Some(999), false);
    let r_default = rt_default.eval("Math.random()").unwrap();
    let r_override = rt_override.eval("Math.random()").unwrap();
    assert_ne!(r_default, r_override, "--rng-seed override must change the sequence vs URL-hash default");
}

// Extracts the f64 payload of a `Number` JsValue, panicking otherwise —
// the monotonic-clock tests below compare deltas rather than absolute
// values, since `performance` shim install already consumes one tick of
// the shared counter (`_perf_origin_ms = _lumen_now_ms()`).
fn expect_number(v: lumen_core::JsValue) -> f64 {
    match v {
        lumen_core::JsValue::Number(n) => n,
        other => panic!("expected Number, got {other:?}"),
    }
}

#[test]
fn monotonic_clock_advances_date_now() {
    let rt = v8_runtime_deterministic_cfg(make_doc(), "http://x.com/#test", None, true);
    let a = expect_number(rt.eval("Date.now()").unwrap());
    let b = expect_number(rt.eval("Date.now()").unwrap());
    let c = expect_number(rt.eval("Date.now()").unwrap());
    assert_eq!(b - a, 1.0, "each Date.now() call must advance by exactly 1 ms");
    assert_eq!(c - b, 1.0, "each Date.now() call must advance by exactly 1 ms");
}

#[test]
fn monotonic_clock_advances_performance_now() {
    let rt = v8_runtime_deterministic_cfg(make_doc(), "http://x.com/#test", None, true);
    let a = expect_number(rt.eval("performance.now()").unwrap());
    let b = expect_number(rt.eval("performance.now()").unwrap());
    assert_eq!(b - a, 1.0, "each performance.now() call must advance by exactly 1 ms");
}

#[test]
fn monotonic_clock_shares_one_counter_across_date_and_performance() {
    // Date.now() and performance.now() both read `_lumen_now_ms()`, so an
    // interleaved performance.now() call must consume a tick of the SAME
    // counter Date.now() reads — two consecutive Date.now() calls with one
    // performance.now() call between them must be 2 ms apart, not 1.
    let rt = v8_runtime_deterministic_cfg(make_doc(), "http://x.com/#test", None, true);
    let a = expect_number(rt.eval("Date.now()").unwrap());
    let _ = rt.eval("performance.now()").unwrap();
    let c = expect_number(rt.eval("Date.now()").unwrap());
    assert_eq!(c - a, 2.0, "an interleaved performance.now() call must advance the shared counter too");
}

#[test]
fn without_monotonic_clock_date_now_stays_frozen() {
    // Default deterministic mode (monotonic_clock = false) keeps the
    // pre-DEVX-16 frozen-at-0 behaviour on repeated calls.
    let rt = v8_runtime_deterministic(make_doc(), "http://x.com/#test");
    let a = rt.eval("Date.now()").unwrap();
    let b = rt.eval("Date.now()").unwrap();
    assert_eq!(a, lumen_core::JsValue::Number(0.0));
    assert_eq!(b, lumen_core::JsValue::Number(0.0));
}

// ─── window.open() / window.opener tests ─────────────────────────────────

#[test]
fn window_open_function_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt, "typeof window.open === 'function'"));
}

#[test]
fn window_opener_is_null() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt, "window.opener === null"));
}

#[test]
fn window_open_queues_popup_request() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://example.com', '_blank', 'width=800,height=600')")
        .unwrap();
    let reqs = rt.take_window_open_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url, "https://example.com/");
    assert_eq!(reqs[0].target, "_blank");
    assert_eq!(reqs[0].width, 800);
    assert_eq!(reqs[0].height, 600);
}

#[test]
fn window_open_empty_url_defaults_to_empty_string() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open()").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url, "");
}

#[test]
fn window_open_returns_stub_object() {
    let rt = v8_runtime_with_dom(make_doc());
    // Should return an object (not null/undefined) with a close() method.
    assert!(bool_eval(
        &rt,
        "var w = window.open('about:blank'); typeof w === 'object' && w !== null && typeof w.close === 'function'"
    ));
}

#[test]
fn window_open_stub_location_href() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(
        &rt,
        "var w = window.open('https://lumen.example/'); w.location.href === 'https://lumen.example/'"
    ));
}

#[test]
fn window_open_multiple_calls_queue_all() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://a.com'); window.open('https://b.com', '_self')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].url, "https://a.com/");
    assert_eq!(reqs[1].url, "https://b.com/");
}

#[test]
fn window_open_feature_parsing_partial() {
    // Only width specified — height should default to 600.
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://x.com', '', 'width=1024')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_eq!(reqs[0].width, 1024);
    assert_eq!(reqs[0].height, 600);
}

// GAP-NAVCTX срез 11 (BUG-797): `noopener`/`noreferrer` in `features` parse
// to `PopupRequest::no_opener` — the shell reads this to skip
// `window_messaging::arm_pending_opener`/`_lumen_install_opener`, the same
// carve-out `click.rs`/`frame_links.rs` already apply to `rel=noopener`.
#[test]
fn window_open_feature_noopener_sets_no_opener_flag() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://x.com', '', 'width=1024,noopener')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert!(reqs[0].no_opener);
}

#[test]
fn window_open_feature_noreferrer_also_sets_no_opener_flag() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://x.com', '', 'noreferrer')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert!(reqs[0].no_opener);
}

#[test]
fn window_open_without_noopener_feature_leaves_flag_unset() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://x.com', '', 'width=1024,height=768')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert!(!reqs[0].no_opener);
}

#[test]
fn window_open_take_clears_queue() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://a.com')").unwrap();
    let first = rt.take_window_open_requests();
    assert_eq!(first.len(), 1);
    // Second drain must be empty.
    let second = rt.take_window_open_requests();
    assert_eq!(second.len(), 0);
}

// ─── GAP-NAVCTX срез 4 (BUG-797): window.open()/window.opener postMessage ──

#[test]
fn window_open_mints_a_nonzero_token() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://a.com')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_ne!(reqs[0].token, 0);
}

#[test]
fn window_open_two_calls_mint_distinct_tokens() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("window.open('https://a.com'); window.open('https://b.com')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_ne!(reqs[0].token, reqs[1].token);
}

#[test]
fn opener_postmessage_before_resolution_reaches_the_hub_by_token() {
    // The opener can call `.postMessage()` on the stub before the shell has
    // even drained `window_open_requests` — the message must queue under the
    // token, not silently vanish (this is what `window_messaging::post_to_token`
    // /`resolve_token` are for).
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("var w = window.open('https://a.com'); w.postMessage('hi');").unwrap();
    let reqs = rt.take_window_open_requests();
    let token = reqs[0].token;
    crate::window_messaging::resolve_token(token, 424_242);
    let drained = crate::window_messaging::drain(424_242);
    assert_eq!(drained.len(), 1);
    assert!(drained[0].0, "message from opener must be flagged fromOpener");
    assert_eq!(drained[0].2, "\"hi\"");
}

#[test]
fn window_open_postmessage_rejects_uncloneable_value() {
    // Matches `BroadcastChannel.postMessage`'s existing JSON-round-trip
    // contract: `JSON.stringify` throwing (a circular reference, unlike a
    // bare function/`undefined`, which it silently drops) is what becomes
    // `DataCloneError` here.
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var w = window.open('https://a.com'); \
             var circular = {}; circular.self = circular; \
             var threw = false; \
             try { w.postMessage(circular); } catch (e) { threw = e instanceof DOMException && e.name === 'DataCloneError'; } \
             threw",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

// ── setTimeout/setInterval trailing arguments (BUG-909) ────────────────────

#[test]
fn set_timeout_passes_trailing_arguments_to_the_handler() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var got = null; \
         setTimeout(function(a, b) { got = a + b; }, 0, 'x', 'y'); \
         _lumen_tick_timers(); \
         got === 'xy'"
    ));
}

#[test]
fn set_interval_passes_trailing_arguments_on_every_firing() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var seen = []; \
         var id = setInterval(function(a, b) { seen.push(a + b); }, 0, 'x', 'y'); \
         _lumen_tick_timers(); \
         _lumen_tick_timers(); \
         clearInterval(id); \
         seen.length === 2 && seen[0] === 'xy' && seen[1] === 'xy'"
    ));
}

#[test]
fn set_timeout_string_handler_does_not_receive_trailing_arguments() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var got = 'untouched'; \
         globalThis.got = got; \
         setTimeout('globalThis.got = typeof a', 0, 1, 2); \
         _lumen_tick_timers(); \
         globalThis.got === 'undefined'"
    ));
}

// ── window.postMessage (self, BUG-717) ─────────────────────────────────────

#[test]
fn self_postmessage_clones_the_message_instead_of_passing_by_reference() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var x = []; var y = [x, x]; \
         var received = null; \
         window.addEventListener('message', function(e) { received = e.data; }); \
         window.postMessage(y, '*'); \
         _lumen_tick_timers(); \
         received[0] === received[1] && received[0] !== x"
    ));
}

#[test]
fn self_postmessage_wildcard_and_slash_and_exact_origin_deliver() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var n = 0; \
         window.addEventListener('message', function(e) { n++; }); \
         window.postMessage('a', '*'); \
         window.postMessage('b', '/'); \
         window.postMessage('c', 'https://example.com'); \
         _lumen_tick_timers(); \
         n === 3"
    ));
}

#[test]
fn self_postmessage_cross_origin_target_is_silently_dropped() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var received = 'untouched'; \
         window.addEventListener('message', function(e) { received = e.data; }); \
         window.postMessage('x', 'https://other.example'); \
         _lumen_tick_timers(); \
         received === 'untouched'"
    ));
}

#[test]
fn self_postmessage_unparseable_target_origin_throws_syntax_error() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var threw = false; \
         try { window.postMessage('', 'http://foo bar'); } \
         catch (e) { threw = e instanceof DOMException && e.name === 'SyntaxError'; } \
         threw"
    ));
}

#[test]
fn self_postmessage_options_form_reads_target_origin_and_defaults_to_slash() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var n = 0; \
         window.addEventListener('message', function(e) { n++; }); \
         window.postMessage('', {}); \
         window.postMessage('', {someBogusParameterOnThisDictionary: 'food'}); \
         window.postMessage('', {targetOrigin: '/'}); \
         _lumen_tick_timers(); \
         n === 3"
    ));
}

#[test]
fn self_postmessage_one_argument_defaults_to_same_origin_delivery() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var received = null; \
         window.addEventListener('message', function(e) { received = e.data; }); \
         window.postMessage('d:one-arg'); \
         _lumen_tick_timers(); \
         received === 'd:one-arg'"
    ));
}

#[test]
fn self_postmessage_host_specific_trailing_slashes_still_resolve_same_origin() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var n = 0; \
         window.addEventListener('message', function(e) { n++; }); \
         window.postMessage('', 'https://example.com/'); \
         window.postMessage('', 'https://example.com//'); \
         _lumen_tick_timers(); \
         n === 2"
    ));
}

#[test]
fn self_postmessage_uncloneable_value_throws_data_clone_error() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/");
    assert!(bool_eval(
        &rt,
        "var threw = false; \
         try { window.postMessage(function(){}, '*'); } \
         catch (e) { threw = e instanceof DOMException && e.name === 'DataCloneError'; } \
         threw"
    ));
}

#[test]
fn install_opener_replaces_null_default_with_a_working_handle() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(&rt, "window.opener === null"));
    rt.eval("_lumen_install_opener(555, 111);").unwrap();
    assert!(bool_eval(
        &rt,
        "window.opener !== null && typeof window.opener.postMessage === 'function'"
    ));
}

#[test]
fn opener_postmessage_reaches_the_hub_addressed_to_the_opener_tab() {
    let rt = v8_runtime_with_dom(make_doc());
    // The opener's own registry answers "which of my popups is this" by
    // token, not by tab id — `resolve_token` is what the shell would have
    // already done for tab 555 by the time this popup's script runs.
    let token = crate::window_messaging::alloc_token();
    crate::window_messaging::resolve_token(token, 555);
    rt.eval("_lumen_install_opener(555, 111); window.opener.postMessage('pong');").unwrap();
    let drained = crate::window_messaging::drain(111);
    assert_eq!(drained.len(), 1);
    assert!(!drained[0].0, "message from a popup must not be flagged fromOpener");
    assert_eq!(drained[0].2, "\"pong\"");
}

#[test]
fn opener_postmessage_without_a_resolved_token_is_silently_dropped() {
    // `_lumen_install_opener(555, 111)` names tab 555 as its own id, but
    // nothing ever called `resolve_token` to give 555 a token — the opener's
    // registry has no way to answer "which of my popups is this", so the
    // message must not crash, just go nowhere.
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("_lumen_install_opener(999_777, 111); window.opener.postMessage('lost');").unwrap();
    assert!(crate::window_messaging::drain(111).is_empty());
}

#[test]
fn window_pump_messages_dispatches_a_message_event_from_the_opener() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "_lumen_install_opener(646464, 131313); \
         var received = null; \
         window.addEventListener('message', function(e) { received = e.data; });",
    )
    .unwrap();
    let token = crate::window_messaging::alloc_token();
    crate::window_messaging::resolve_token(token, 646464);
    crate::window_messaging::post_to_token(token, "\"hello popup\"".to_string(), "https://opener.example".to_string());
    rt.eval("_lumen_window_pump_messages(646464);").unwrap();
    let r = rt.eval("received").unwrap();
    assert_eq!(r, lumen_core::JsValue::String("hello popup".into()));
}

// BUG-359: `window.open("relative.html")` must resolve against the
// opener's document URL before being queued — previously the raw
// string reached the shell/network layer and failed with
// `missing scheme`.
#[test]
fn window_open_resolves_relative_url() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/dir/page.html");
    rt.eval("window.open('support/x.html')").unwrap();
    let reqs = rt.take_window_open_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url, "https://example.com/dir/support/x.html");
}

#[test]
fn window_open_stub_location_href_resolves_relative_url() {
    let rt = v8_runtime_deterministic(make_doc(), "https://example.com/dir/page.html");
    assert!(bool_eval(
        &rt,
        "var w = window.open('support/x.html'); w.location.href === 'https://example.com/dir/support/x.html'"
    ));
}

// ── Web Animations API ─────────────────────────────────────────────────

#[test]
fn web_animations_classes_on_window() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval("typeof window.Animation === 'function' && typeof window.KeyframeEffect === 'function'").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn keyframe_effect_stores_keyframes() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var kf = new KeyframeEffect(null, [{opacity:0},{opacity:1}], 300); \
                 kf.getKeyframes().length"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(2.0));
}

#[test]
fn keyframe_effect_timing_duration() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var kf = new KeyframeEffect(null, [], {duration:500, delay:100}); \
                 kf.getTiming().duration"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(500.0));
}

#[test]
fn animation_initial_state_is_idle() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.playState"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("idle".into()));
}

#[test]
fn animation_play_changes_state() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.play(); \
                 a.playState"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("running".into()));
}

#[test]
fn animation_pause_changes_state() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.play(); a.pause(); \
                 a.playState"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("paused".into()));
}

#[test]
fn animation_cancel_removes_from_registry() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.play(); a.cancel();"
    ).unwrap();
    let r = rt.eval("document.getAnimations().length").unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(0.0));
}

#[test]
fn animation_playback_events_precede_raf_callbacks_bug1041() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var log = [];          var a = new Animation(new KeyframeEffect(null, [], 300));          a.oncancel = function() { log.push('cancel'); };          a.play(); a.cancel();          requestAnimationFrame(function() { log.push('raf'); });          _lumen_run_raf_callbacks(16);          log.join(',')"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("cancel,raf".into()));
}

#[test]
fn document_timeline_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval("document.timeline instanceof DocumentTimeline").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn document_timeline_current_time_is_a_number_before_raf() {
    // An active document timeline answers the clock before the first frame (CSSANIM-MODEL):
    // `animation.startTime = document.timeline.currentTime` must not write `null`.
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval("typeof document.timeline.currentTime === 'number'").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn document_timeline_current_time_after_raf() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("_lumen_run_raf_callbacks(100.0)").unwrap();
    let r = rt.eval("document.timeline.currentTime >= 0").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn element_animate_returns_animation() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 var a = el.animate([{opacity:0},{opacity:1}], 300); \
                 a instanceof Animation"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn element_animate_play_state_running() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 var a = el.animate([{opacity:0},{opacity:1}], 300); \
                 a.playState"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("running".into()));
}

#[test]
fn element_get_animations() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 el.animate([{opacity:0},{opacity:1}], 500); \
                 el.getAnimations().length"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(1.0));
}

/// BUG-463: `interpolation-testcommon.js` feature-detects WAAPI via
/// `'animate' in Element.prototype`, which requires the methods to live on
/// the real `Element.prototype`, not on the shared wrapper proto every node
/// (including Text/Comment) inherits from below it.
#[test]
fn element_animate_visible_on_element_prototype() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "('animate' in Element.prototype) && ('getAnimations' in Element.prototype)"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// Companion to the above: the methods must stay non-enumerable (CLAUDE.md
/// "Anything added to a JS prototype must be non-enumerable"), and must not
/// leak onto Text nodes — Animatable is Element-only (Web Animations §3).
#[test]
fn element_animate_non_enumerable_and_element_only() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "Object.keys(Element.prototype).indexOf('animate') === -1 && \
                 !('animate' in document.createTextNode('x'))"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn document_get_animations() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 el.animate([{opacity:0},{opacity:1}], 500); \
                 document.getAnimations().length"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(1.0));
}

/// PERF-ANIM-CANDIDATES: `document.getAnimations()` finds CSS animations from
/// the candidate list the flush publishes (`_lumen_animation_candidates`) —
/// the element itself and the pseudo-elements whose computed style names an
/// animation — not from a `querySelectorAll('*')` sweep. `#main::after` has no
/// `animation-name`, so it must stay unlisted.
#[test]
fn document_get_animations_lists_css_animations_and_pseudo_ones() {
    let rt = v8_runtime_with_dom(make_doc());
    // `_lumen_has_keyframes` reads the per-node sheet registry, so the sheet
    // must hang off a real `<style>` element — a bare `update_stylesheet`
    // push never reaches it and `getAnimations()` exits before the scan.
    let style_nid = match rt
        .eval("var st = document.createElement('style'); document.head.appendChild(st); st.__nid__")
        .unwrap()
    {
        lumen_core::JsValue::Number(n) => n as u32,
        other => panic!("{other:?}"),
    };
    // `maybe_flush` lays out only against the pushed sheet — the node entries
    // are merged onto it by `patched_cascade`, so both halves are needed; and
    // it refuses a zero viewport, so the test must size one.
    rt.update_viewport_size(800.0, 600.0);
    rt.update_stylesheet(Arc::new(lumen_css_parser::parse("")));
    rt.update_stylesheet_nodes(vec![lumen_css_parser::StylesheetNodeEntry {
        node: style_nid,
        sheet: Arc::new(lumen_css_parser::parse(
            "@keyframes kf { from { opacity: 0; } to { opacity: 1; } }
             #main { animation-name: kf; animation-duration: 10s; }
             #main::before { content: 'x'; animation-name: kf; animation-duration: 10s; }
             #main::after { content: 'y'; }",
        )),
        disabled: false,
    }]);
    let r = rt.eval(
        "document.getAnimations().map(function(a) { \
             return a.animationName + '@' + ((a.effect && a.effect.pseudoElement) || 'el'); \
         }).sort().join(' ')"
    ).unwrap();
    match r {
        lumen_core::JsValue::String(s) => {
            assert!(s.contains("kf@el"), "missing element animation in {s:?}");
            assert!(s.contains("kf@::before"), "missing ::before animation in {s:?}");
            assert!(!s.contains("::after"), "unexpected ::after animation in {s:?}");
        }
        other => panic!("expected string, got {other:?}"),
    }
}

/// The `_lumen_tick_timers()` is required since BUG-808: the playback
/// events are queued as event-loop tasks (§4.4.3), not dispatched
/// inside `finish()`.
#[test]
fn animation_finish_fires_onfinish() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var fired = false; \
                 var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.onfinish = function() { fired = true; }; \
                 a.finish(); _lumen_tick_timers(); \
                 fired"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn animation_finish_state() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.finish(); \
                 a.playState"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("finished".into()));
}

/// BUG-861: a bare `currentTime` seek back out of `finished` revives the
/// animation — new `finished` promise, second `finish` event on the way out.
#[test]
fn animation_seek_back_from_finished_refires_finish() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div');                  var a = el.animate([{opacity:0},{opacity:1}], 100);                  var n = 0; a.onfinish = function() { n++; };                  a.finish(); _lumen_tick_timers();                  var p1 = a.finished;                  a.currentTime = 0;                  [n, a.playState, a.finished !== p1].join(',')"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("1,running,true".into()));
}

#[test]
fn keyframe_effect_property_indexed_form() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var kf = new KeyframeEffect(null, {opacity: [0, 0.5, 1]}, 400); \
                 kf.getKeyframes().length"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(3.0));
}

#[test]
fn animation_reverse_negates_playback_rate() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var a = new Animation(new KeyframeEffect(null, [], 300)); \
                 a.play(); \
                 var rate_before = a.playbackRate; \
                 a.reverse(); \
                 a.playbackRate === -rate_before"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn element_animate_applies_opacity_style() {
    let rt = v8_runtime_with_dom(make_doc());
    // Advance time then tick to let the animation apply its first frame.
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 document.body.appendChild(el); \
                 _wa_current_time = 0; \
                 var a = el.animate([{opacity:0},{opacity:1}], {duration:1000}); \
                 // At t=0 the animation should set opacity to 0
                 a._applyAtP(0); \
                 el.style.opacity"
    ).unwrap();
    // opacity at progress=0 should be '0'
    assert_eq!(r, lumen_core::JsValue::String("0".into()));
}

/// BUG-530: `pause()` followed by a `currentTime =` seek must repaint the
/// interpolated style immediately — the RAF loop that normally drives
/// `_applyAtP` is dead once `paused`, so nothing else will ever apply it.
#[test]
fn animation_pause_then_seek_reapplies_style() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 document.body.appendChild(el); \
                 _wa_current_time = 0; \
                 var a = el.animate([{marginLeft:'0px'},{marginLeft:'100px'}], {duration:1000}); \
                 a.pause(); \
                 a.currentTime = 250; \
                 el.style.marginLeft"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("25px".into()));
}

/// `pause()` alone (no subsequent seek) must also paint the frame at the
/// moment of pausing — the RAF that would otherwise have painted it is
/// cancelled by `pause()` itself.
#[test]
fn animation_pause_reapplies_style_at_current_time() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt.eval(
        "var el = document.createElement('div'); \
                 document.body.appendChild(el); \
                 _wa_current_time = 0; \
                 var a = el.animate([{marginLeft:'0px'},{marginLeft:'100px'}], {duration:1000}); \
                 _wa_current_time = 500; \
                 a.pause(); \
                 el.style.marginLeft"
    ).unwrap();
    assert_eq!(r, lumen_core::JsValue::String("50px".into()));
}

// ── AnimationEffect.getComputedTiming() (BUG-670) ──────────────────────────

/// The method exists on both a free `KeyframeEffect` and `animation.effect`,
/// and stays non-enumerable like every other IDL member on a prototype.
#[test]
fn get_computed_timing_is_a_non_enumerable_method() {
    let rt = v8_runtime_with_dom(make_doc());
    assert!(bool_eval(
        &rt,
        "var el = document.createElement('div'); \
         var a = el.animate([{opacity:0},{opacity:1}], 300); \
         typeof new KeyframeEffect(null, [], 100).getComputedTiming === 'function' && \
         typeof a.effect.getComputedTiming === 'function' && \
         Object.keys(KeyframeEffect.prototype).indexOf('getComputedTiming') === -1"
    ));
}

/// Without an owning animation there is no local time: the derived
/// durations resolve, the time-dependent fields are null, `fill: 'auto'`
/// resolves to `'none'`.
#[test]
fn get_computed_timing_unowned_effect_resolves_durations_only() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var c = new KeyframeEffect(null, [], \
                 {duration: 1000, iterations: 2, delay: 100, endDelay: 50}).getComputedTiming(); \
             [c.activeDuration, c.endTime, c.fill, c.localTime, c.progress, \
              c.currentIteration].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("2000,2150,none,,,".into()));
}

/// `duration: 'auto'` resolves to 0 on the document timeline instead of
/// leaking the NaN the specified timing holds.
#[test]
fn get_computed_timing_auto_duration_is_zero() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval("new KeyframeEffect(null, [], {duration: 'auto'}).getComputedTiming().duration")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(0.0));
}

/// Mid-iteration: local time is the animation's current time, progress is
/// the eased iteration progress.
#[test]
fn get_computed_timing_reports_progress_of_owning_animation() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div'); \
             _wa_current_time = 0; \
             var a = el.animate([{opacity:0},{opacity:1}], {duration:1000}); \
             a.pause(); a.currentTime = 250; \
             var c = a.effect.getComputedTiming(); \
             [c.localTime, c.progress, c.currentIteration].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("250,0.25,0".into()));
}

/// MCP-TOTAL-S5d: `_lumen_animations_dump()` lists a played script animation
/// with its target node, animated properties and play state — and the page is
/// empty again once the animation finished naturally without a fill
/// (the array itself drops it, `resource://x-animations` reads it as-is).
#[test]
fn animations_dump_lists_running_and_clears_after_natural_finish() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div'); \
             _wa_current_time = 0; \
             var a = el.animate([{opacity:0},{opacity:1}], {duration:100}); \
             var run = JSON.parse(_lumen_animations_dump()); \
             var ok_running = run.length === 1 && run[0].kind === 'script' \
                 && run[0].node === el.__nid__ && run[0].pseudo === null \
                 && run[0].property === 'opacity' && run[0].state === 'running'; \
             _wa_current_time = 250; a._tick(250); \
             var ok_empty = _lumen_animations_dump() === '[]'; \
             [ok_running, ok_empty].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("true,true".into()));
}

/// `alternate` runs the second iteration backwards (§4.10.1).
#[test]
fn get_computed_timing_alternate_second_iteration_runs_backwards() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div'); \
             _wa_current_time = 0; \
             var a = el.animate([{opacity:0},{opacity:1}], \
                 {duration:1000, iterations:2, direction:'alternate'}); \
             a.pause(); a.currentTime = 1250; \
             var c = a.effect.getComputedTiming(); \
             [c.progress, c.currentIteration].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("0.75,1".into()));
}

/// Past the end, progress is null unless the fill mode covers the after
/// phase; with `forwards` the last iteration holds at progress 1.
#[test]
fn get_computed_timing_after_phase_depends_on_fill() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div'); \
             _wa_current_time = 0; \
             var a = el.animate([{opacity:0},{opacity:1}], {duration:1000}); \
             var b = el.animate([{opacity:0},{opacity:1}], {duration:1000, fill:'forwards'}); \
             a.pause(); a.currentTime = 1500; b.pause(); b.currentTime = 1500; \
             var ca = a.effect.getComputedTiming(), cb = b.effect.getComputedTiming(); \
             [ca.progress === null, cb.progress, cb.currentIteration].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("true,1,0".into()));
}

/// A zero-duration animation is over once its delay is: it must reach
/// `finished` instead of ticking at progress 1 forever — WPT
/// `current-iteration.html` awaits its `finished` promise.
#[test]
fn zero_duration_animation_finishes_after_delay() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div'); \
             _wa_current_time = 0; \
             var a = el.animate({opacity:[0, 1]}, {delay: 1}); \
             _wa_current_time = 5; a._tick(5); \
             a.playState",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("finished".into()));
}

/// BUG-1192: `fill: forwards|both` must not keep the animation `running`
/// after the active interval; it finishes, stays in `getAnimations()` and
/// leaves the directed last frame (not a bare progress 1).
#[test]
fn fill_forwards_animation_finishes_and_stays_relevant() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var el = document.createElement('div');              _wa_current_time = 0;              var a = el.animate({opacity:[0, 1]}, {duration: 100, fill: 'forwards', direction: 'reverse'});              var b = el.animate({width:['0px', '10px']}, {duration: 100});              _wa_current_time = 500; a._tick(500); b._tick(500);              [a.playState, b.playState, el.getAnimations().indexOf(a) >= 0,               el.getAnimations().indexOf(b) >= 0, el.style.opacity].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("finished,finished,true,false,0".into()));
}

// ── CompressionStream / DecompressionStream (WHATWG Compression Streams) ──
//
// V8 twin note: the originals interleaved write/close/read().then()/assert
// inside ONE eval() with `_lumen_drain_microtasks()` calls to force
// resolution ordering — a QuickJS-only mechanism (no-op on V8, S12b-2
// lesson). On V8 the microtask checkpoint runs after each top-level
// `eval()` returns, so every promise resolution boundary is split into
// its own `rt.eval()` call instead.

#[test]
fn compression_stream_constructor_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "typeof CompressionStream === 'function' && \
                     typeof DecompressionStream === 'function'",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_invalid_format_throws() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var threw = false; \
                     try { new CompressionStream('lz4'); } catch(e) { threw = e instanceof TypeError; } \
                     threw",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn decompression_stream_invalid_format_throws() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var threw = false; \
                     try { new DecompressionStream('lz4'); } catch(e) { threw = e instanceof TypeError; } \
                     threw",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_has_readable_writable() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "var cs = new CompressionStream('gzip'); \
                     cs.readable instanceof ReadableStream && cs.writable instanceof WritableStream",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_is_transform_stream() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval("new CompressionStream('deflate') instanceof TransformStream")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// Drains a `ReadableStream` reader into `sink.parts` and concatenates.
///
/// Since BUG-846 a compression stream emits output as it goes rather
/// than one chunk at `close()`, so a test that reads once no longer
/// holds the whole payload — the gzip header alone can arrive as its
/// own chunk. Every test below therefore collects, exactly as WPT's
/// `concatenate-stream.js` does.
const COLLECT_JS: &str = "function _collect(rd, sink) { \
                 rd.read().then(function(r) { \
                     if (r.done) { sink.done = true; return; } \
                     sink.parts.push(r.value); _collect(rd, sink); \
                 }, function() { sink.error = true; }); } \
             function _joined(sink) { var n = 0, i; \
                 for (i = 0; i < sink.parts.length; i++) n += sink.parts[i].length; \
                 var o = new Uint8Array(n), k = 0; \
                 for (i = 0; i < sink.parts.length; i++) { o.set(sink.parts[i], k); k += sink.parts[i].length; } \
                 return o; } \
             function _sink() { return { parts: [], done: false, error: false }; } ";

#[test]
fn compression_stream_gzip_produces_nonempty_output() {
    let rt = v8_runtime_with_dom(make_doc());
    // Write [72,101,108,108,111] = "Hello", close, collect the output.
    rt.eval(&format!(
        "{COLLECT_JS} \
                 var cs = new CompressionStream('gzip'); \
                 var writer = cs.writable.getWriter(); \
                 var reader = cs.readable.getReader(); \
                 writer.write(new Uint8Array([72,101,108,108,111])); \
                 writer.close(); \
                 var sink = _sink(); _collect(reader, sink);"
    ))
    .unwrap();
    let r = rt
        .eval("sink.done && !sink.error && _joined(sink).length > 0")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// BUG-846: the decoded bytes must reach the reader from the *write*,
/// with the writable side still open. The buffer-then-flush model this
/// replaced left this read pending forever, which is what made three
/// `compression/decompression-*` WPT files time out.
#[test]
fn decompression_stream_emits_without_closing_the_writer() {
    let rt = v8_runtime_with_dom(make_doc());
    // WPT's own vector: zlib for the string 'expected output'.
    rt.eval(
        "var ds = new DecompressionStream('deflate'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(new Uint8Array([120,156,75,173,40,72,77,46,73,77,81,200,47,45,41,40,45,1,0,48,173,6,36])); \
                 var got = null, rejected = false; \
                 dr.read().then(function(r) { got = r.value; }, function() { rejected = true; });",
    )
    .unwrap();
    let r = rt
        .eval(
            "!rejected && got instanceof Uint8Array && \
                     String.fromCharCode.apply(null, Array.from(got)) === 'expected output'",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// A chunk that is not a BufferSource is a WebIDL conversion failure,
/// which errors both sides (`decompression-bad-chunks`) — it used to be
/// silently read as an empty chunk.
#[test]
fn decompression_stream_rejects_non_buffer_source_chunk() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "var ds = new DecompressionStream('gzip'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 var writeRejected = false, readRejected = false; \
                 dw.write('not a buffer').then(function() {}, function() { writeRejected = true; }); \
                 dr.read().then(function() {}, function() { readRejected = true; });",
    )
    .unwrap();
    let r = rt.eval("writeRejected && readRejected").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// Junk behind the end of a stream must not swallow the bytes decoded
/// before it: the value arrives, and only the *next* read rejects
/// (`decompression-extra-input`).
#[test]
fn decompression_stream_extra_input_delivers_then_errors() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "var ds = new DecompressionStream('deflate'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(new Uint8Array([120,156,75,173,40,72,77,46,73,77,81,200,47,45,41,40,45,1,0,48,173,6,36,0])).then(function(){}, function(){}); \
                 var first = null, secondRejected = false; \
                 dr.read().then(function(r) { first = r.value; \
                     dr.read().then(function() {}, function() { secondRejected = true; }); });",
    )
    .unwrap();
    let r = rt
        .eval("first instanceof Uint8Array && first.length === 15 && secondRejected")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

/// A body cut one byte short of its own trailer is an error, not a
/// successful decode (`decompression-corrupt-input`).
#[test]
fn decompression_stream_truncated_input_errors_at_close() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "var ds = new DecompressionStream('deflate'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(new Uint8Array([120,156,75,173,40,72,77,46,73,77,81,200,47,45,41,40,45,1,0,48,173,6])).then(function(){}, function(){}); \
                 dw.close().then(function(){}, function(){}); \
                 var closedRejected = false; \
                 dr.closed.then(function() {}, function() { closedRejected = true; });",
    )
    .unwrap();
    let r = rt.eval("closedRejected").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_gzip_round_trip() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(&format!(
        "{COLLECT_JS} \
                 var input = new Uint8Array([72,101,108,108,111]); \
                 var cs = new CompressionStream('gzip'); \
                 var cw = cs.writable.getWriter(); var cr = cs.readable.getReader(); \
                 cw.write(input); cw.close(); \
                 var csink = _sink(); _collect(cr, csink);"
    ))
    .unwrap();
    rt.eval(
        "var ds = new DecompressionStream('gzip'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(_joined(csink)); dw.close(); \
                 var dsink = _sink(); _collect(dr, dsink);",
    )
    .unwrap();
    let r = rt
        .eval(
            "var result = _joined(dsink); \
                     result.length === 5 && result[0] === 72 && result[4] === 111",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_deflate_round_trip() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(&format!(
        "{COLLECT_JS} \
                 var input = new Uint8Array([65,66,67]); \
                 var cs = new CompressionStream('deflate'); \
                 var cw = cs.writable.getWriter(); var cr = cs.readable.getReader(); \
                 cw.write(input); cw.close(); \
                 var csink = _sink(); _collect(cr, csink);"
    ))
    .unwrap();
    rt.eval(
        "var ds = new DecompressionStream('deflate'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(_joined(csink)); dw.close(); \
                 var dsink = _sink(); _collect(dr, dsink);",
    )
    .unwrap();
    let r = rt
        .eval(
            "var result = _joined(dsink); \
                     result.length === 3 && result[0] === 65 && result[2] === 67",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn compression_stream_deflate_raw_round_trip() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(&format!(
        "{COLLECT_JS} \
                 var input = new Uint8Array([1,2,3,4,5]); \
                 var cs = new CompressionStream('deflate-raw'); \
                 var cw = cs.writable.getWriter(); var cr = cs.readable.getReader(); \
                 cw.write(input); cw.close(); \
                 var csink = _sink(); _collect(cr, csink);"
    ))
    .unwrap();
    rt.eval(
        "var ds = new DecompressionStream('deflate-raw'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(_joined(csink)); dw.close(); \
                 var dsink = _sink(); _collect(dr, dsink);",
    )
    .unwrap();
    let r = rt
        .eval(
            "var result = _joined(dsink); \
                     result.length === 5 && result[0] === 1 && result[4] === 5",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn decompression_stream_corrupt_input_errors_stream() {
    let rt = v8_runtime_with_dom(make_doc());
    // Feeding non-gzip bytes to a gzip DecompressionStream must error the
    // readable side (https://compression.spec.whatwg.org/), so reader.read()
    // rejects rather than resolving with an empty/undefined chunk.
    rt.eval(
        "var ds = new DecompressionStream('gzip'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 dw.write(new Uint8Array([1,2,3,4,5,6,7,8])); dw.close(); \
                 var errored = false, resolved = false; \
                 dr.read().then(function() { resolved = true; }, function() { errored = true; });",
    )
    .unwrap();
    let r = rt.eval("errored && !resolved").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn decompression_stream_multi_chunk_matches_single_chunk() {
    let rt = v8_runtime_with_dom(make_doc());
    // Splitting the compressed body across several writes must decode to
    // the same bytes as feeding it in one chunk — the codec has to keep
    // its state between chunks (`decompression-split-chunk`).
    rt.eval(&format!(
        "{COLLECT_JS} \
                 var input = new Uint8Array([9,8,7,6,5,4,3,2,1,0]); \
                 var cs = new CompressionStream('deflate'); \
                 var cw = cs.writable.getWriter(); var cr = cs.readable.getReader(); \
                 cw.write(input); cw.close(); \
                 var csink = _sink(); _collect(cr, csink);"
    ))
    .unwrap();
    rt.eval(
        "var compressed = _joined(csink); \
                 var ds = new DecompressionStream('deflate'); \
                 var dw = ds.writable.getWriter(); var dr = ds.readable.getReader(); \
                 var mid = compressed.length >> 1; \
                 dw.write(compressed.slice(0, mid)); \
                 dw.write(compressed.slice(mid)); \
                 dw.close(); \
                 var dsink = _sink(); _collect(dr, dsink);",
    )
    .unwrap();
    let r = rt
        .eval(
            "var result = _joined(dsink); \
                     result.length === 10 && result[0] === 9 && result[9] === 0",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

// ── BUG-1195: смешивание единиц в _wa_lerp_scalar ───────────────────────────

/// Разные единицы одного измерения приводятся к каноническим (s/px/deg),
/// несовместимые — дискретно; одинаковые остаются как есть; прогресс вне
/// [0,1] экстраполирует.
#[test]
fn wa_lerp_scalar_converts_units_and_extrapolates() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval(
            "[_wa_lerp_scalar('1s','2000ms',0.5), _wa_lerp_scalar('1s','2000ms',-0.3), \
              _wa_lerp_scalar('1in','96px',0.5), _wa_lerp_scalar('1turn','90deg',0.5), \
              _wa_lerp_scalar('10px','20px',0.5), _wa_lerp_scalar('10px','50%',0.2), \
              _wa_lerp_scalar('1s','2px',0.7)].join()",
        )
        .unwrap();
    assert_eq!(
        r,
        lumen_core::JsValue::String("1.5s,0.7s,96px,225deg,15px,10px,2px".into())
    );
}
