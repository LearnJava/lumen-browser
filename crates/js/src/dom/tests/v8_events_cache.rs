//! V8 port of the "classList / CSSStyleDeclaration", "Element event dispatch +
//! Event/CustomEvent ctors", "Service Worker + Cache Storage" and "Cache API —
//! SQLite backend" rows (S12b-24-events-cache) from the scoping table in
//! `docs/tasks/ph3-v8-migration.md`: `classList`, `style`/`CSSStyleDeclaration`,
//! `addEventListener`/`dispatchEvent`, `Event`/`CustomEvent` constructors,
//! `navigator.serviceWorker`, the `caches` API (mock `CacheBackend` dispatch,
//! both the in-memory-map "SQLite" dispatch tests and the plain `_lumen_cache_*`
//! primitive tests).
//!
//! 72 tests moved here from the QuickJS monolith above. Most bodies are
//! `rt.eval(...)` verbatim (only the runtime constructor changed) — the
//! classList/style/event-dispatch/sqlite-backend-dispatch families never
//! touch Promises. The `navigator.serviceWorker` and `caches.open()` families
//! do: their QuickJS bodies called `_lumen_drain_microtasks()` (a manual
//! `ctx.execute_pending_job()` pump, dom.rs:3024) between scheduling a
//! `.then()` callback and reading its result, all inside one `rt.eval()`
//! string. `V8JsRuntime` registers `_lumen_drain_microtasks` as a no-op
//! (`v8_runtime.rs:3611`) because V8 auto-runs its microtask queue after each
//! *script*, not mid-script (confirmed by `sw_worker.rs`'s S10 port notes) — so
//! a promise scheduled and awaited inside the same `eval()` string never
//! resolves before the trailing check runs. Ported by splitting each such body
//! into two separate `rt.eval()` calls (schedule in the first, read the
//! already-resolved value in the second) and dropping the drain call, per the
//! S12b-24 scoping brief's general instruction for this pattern.
//!
//! Gated on `v8-backend` like every other ported module.

use super::*;
use crate::v8_runtime::V8JsRuntime;

/// V8 twin of [`super::runtime_with_dom`].
fn v8_runtime_with_dom(doc: Arc<Mutex<Document>>) -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    rt.eval("__lumen_C._LUMEN_EXTENSION_ACTIVE = true").unwrap();
    rt.install_dom(doc, "", None, None, None, None, None, None, None, None, None, false, None)
        .unwrap();
    rt
}

/// V8 twin of [`super::runtime_with_url`].
fn v8_runtime_with_url(url: &str) -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    rt.install_dom(make_doc(), url, None, None, None, None, None, None, None, None, None, false, None)
        .unwrap();
    rt
}

// ── classList ────────────────────────────────────────────────────────────

#[test]
fn classlist_contains_true() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList.contains('highlight')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_contains_false() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList.contains('missing')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

#[test]
fn classlist_add_and_contains() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("document.getElementById('main').classList.add('active');").unwrap();
    let result = rt
        .eval("document.getElementById('main').classList.contains('active')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_remove() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "document.querySelector('.highlight').classList.remove('highlight');",
    )
    .unwrap();
    let result = rt
        .eval("document.querySelector('.highlight') === null")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_toggle_adds_when_absent() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.getElementById('main').classList.toggle('open')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
    let has = rt
        .eval("document.getElementById('main').classList.contains('open')")
        .unwrap();
    assert_eq!(has, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_toggle_removes_when_present() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("document.querySelector('.highlight').classList.toggle('highlight');").unwrap();
    let has = rt
        .eval("document.querySelector('.highlight') === null")
        .unwrap();
    assert_eq!(has, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_replace() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "document.querySelector('.highlight').classList.replace('highlight', 'selected');",
    )
    .unwrap();
    let old = rt
        .eval("document.querySelector('.highlight') === null")
        .unwrap();
    assert_eq!(old, lumen_core::JsValue::Bool(true));
    let new = rt
        .eval("document.querySelector('.selected') !== null")
        .unwrap();
    assert_eq!(new, lumen_core::JsValue::Bool(true));
}

#[test]
fn classlist_length() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList.length")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Number(1.0));
}

#[test]
fn classlist_to_string() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList.toString()")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("highlight".into()));
}

// BUG-715: `DOMTokenList` used to be a bare `{}`-literal factory with no
// global constructor at all.
#[test]
fn classlist_instanceof_dom_token_list() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList instanceof DOMTokenList")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// BUG-715: WebIDL §3.9 legacy platform object indexed property getter —
// `classList[i]` used to be `undefined` unconditionally (only `.item(i)`
// worked).
#[test]
fn classlist_indexed_access() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.querySelector('.highlight').classList[0]")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("highlight".into()));
    let oob = rt
        .eval("document.querySelector('.highlight').classList[1]")
        .unwrap();
    // `from_v8_bounded` collapses both `null` and `undefined` into
    // `JsValue::Null` (`v8_runtime/value.rs`), so `undefined` here reads back
    // as `Null`, not `Undefined`.
    assert_eq!(oob, lumen_core::JsValue::Null);
}

// BUG-715: the indexed property has a getter but no setter, so
// `[[DefineOwnProperty]]` must fail (`Object.defineProperty` throws
// `TypeError`) for any array-index key.
#[test]
fn classlist_define_own_property_on_index_throws() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "(function() { \
                 try { \
                     Object.defineProperty(document.querySelector('.highlight').classList, '0', {value: true}); \
                     return 'no-throw'; \
                 } catch (e) { \
                     return e instanceof TypeError ? 'TypeError' : 'other'; \
                 } \
             })()",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("TypeError".into()));
}

// BUG-715: `Object.keys`/`Object.values` must see the indices as real own
// enumerable properties (WebIDL `[[OwnPropertyKeys]]`/`[[GetOwnProperty]]`).
#[test]
fn classlist_object_keys_sees_indices() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("JSON.stringify(Object.keys(document.querySelector('.highlight').classList))")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("[\"0\"]".into()));
}

// BUG-1125: `DOMTokenList` is `iterable<DOMString>` (DOM §7.1) — WebIDL §3.7.9
// gives `values`/`keys`/`entries` and `@@iterator`, the same function object
// as `values`. Only `forEach` existed; `classList.values()` and spread threw.
#[test]
fn classlist_is_iterable() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "(function() { \
                 var cl = document.getElementById('main').classList; \
                 cl.value = 'a b c'; \
                 var P = DOMTokenList.prototype; \
                 return [ \
                     typeof cl[Symbol.iterator], \
                     P[Symbol.iterator] === P.values, \
                     [...cl].join(','), \
                     Array.from(cl.values()).join(','), \
                     Array.from(cl.keys()).join(','), \
                     JSON.stringify(Array.from(cl.entries())), \
                     typeof cl[Symbol.iterator]().next \
                 ].join('|'); \
             })()",
        )
        .unwrap();
    assert_eq!(
        result,
        lumen_core::JsValue::String(
            "function|true|a,b,c|a,b,c|0,1,2|[[0,\"a\"],[1,\"b\"],[2,\"c\"]]|function".into()
        )
    );
}

// BUG-1125: the iterator reads the live attribute, and `forEach` passes the
// list itself (not an array snapshot) as the third callback argument.
#[test]
fn classlist_iterator_is_live_and_foreach_passes_list() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "(function() { \
                 var cl = document.getElementById('main').classList; \
                 cl.value = 'a b'; \
                 var it = cl.values(); \
                 var first = it.next().value; \
                 cl.add('z'); \
                 var rest = Array.from(it).join(','); \
                 var third = null; \
                 cl.forEach(function(v, i, l) { third = l; }); \
                 var threw = 'no'; \
                 try { cl.forEach(null); } catch (e) { threw = e instanceof TypeError ? 'TypeError' : 'other'; } \
                 return first + '|' + rest + '|' + (third === cl) + '|' + threw; \
             })()",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("a|b,z|true|TypeError".into()));
}

// ── style / CSSStyleDeclaration ──────────────────────────────────────────

#[test]
fn style_set_and_get_property() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("document.getElementById('main').style.setProperty('color', 'red');")
        .unwrap();
    let result = rt
        .eval("document.getElementById('main').style.getPropertyValue('color')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("red".into()));
}

#[test]
fn style_assignment_via_property_name() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("document.getElementById('main').style.color = 'blue';")
        .unwrap();
    let result = rt
        .eval("document.getElementById('main').style.color")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("blue".into()));
}

#[test]
fn style_camel_case_to_kebab() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval("document.getElementById('main').style.backgroundColor = 'green';")
        .unwrap();
    let result = rt
        .eval("document.getElementById('main').style.getPropertyValue('background-color')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("green".into()));
}

#[test]
fn style_remove_property() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "var el = document.getElementById('main'); \
                 el.style.color = 'red'; \
                 el.style.removeProperty('color');",
    )
    .unwrap();
    let result = rt
        .eval("document.getElementById('main').style.getPropertyValue('color')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("".into()));
}

#[test]
fn style_css_text_roundtrip() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        "document.getElementById('main').style.cssText = 'color: red; font-size: 12px';",
    )
    .unwrap();
    let color = rt
        .eval("document.getElementById('main').style.getPropertyValue('color')")
        .unwrap();
    assert_eq!(color, lumen_core::JsValue::String("red".into()));
    let size = rt
        .eval("document.getElementById('main').style.getPropertyValue('font-size')")
        .unwrap();
    assert_eq!(size, lumen_core::JsValue::String("12px".into()));
}

// BUG-715: `CSSStyleDeclaration` used to be a bare Proxy-handler literal with
// no global constructor/prototype at all.
#[test]
fn style_instanceof_css_style_declaration() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("document.getElementById('main').style instanceof CSSStyleDeclaration")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// BUG-715: `cssText` must be a real accessor on `CSSStyleDeclaration.prototype`
// (not per-instance) so the `[PutForwards]` override pattern WPT's
// `ecmascript-binding/put-forwards.html` exercises can find it via
// `Object.getOwnPropertyDescriptor(CSSStyleDeclaration.prototype, "cssText")`
// and re-apply it through `.call(this, v)`.
#[test]
fn style_css_text_is_on_shared_prototype() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "(function() { \
                 var d = Object.getOwnPropertyDescriptor(CSSStyleDeclaration.prototype, 'cssText'); \
                 return typeof d.get === 'function' && typeof d.set === 'function'; \
             })()",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// ── addEventListener / dispatchEvent on elements ─────────────────────────

#[test]
fn element_add_event_listener_and_dispatch() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "var received = null; \
                     var el = document.getElementById('main'); \
                     el.addEventListener('click', function(e) { received = e.type; }); \
                     el.dispatchEvent(new Event('click')); \
                     received",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("click".into()));
}

#[test]
fn element_remove_event_listener_stops_dispatch() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "var count = 0; \
                     var el = document.getElementById('main'); \
                     function h() { count++; } \
                     el.addEventListener('click', h); \
                     el.dispatchEvent(new Event('click')); \
                     el.removeEventListener('click', h); \
                     el.dispatchEvent(new Event('click')); \
                     count",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Number(1.0));
}

#[test]
fn custom_event_detail_accessible_in_handler() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "var got = null; \
                     var el = document.getElementById('main'); \
                     el.addEventListener('myevent', function(e) { got = e.detail; }); \
                     el.dispatchEvent(new CustomEvent('myevent', { detail: 42 })); \
                     got",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Number(42.0));
}

#[test]
fn event_prevent_default() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "var el = document.getElementById('main'); \
                     el.addEventListener('submit', function(e) { e.preventDefault(); }); \
                     var ev = new Event('submit', { cancelable: true }); \
                     var ret = el.dispatchEvent(ev); \
                     ret",
        )
        .unwrap();
    // dispatchEvent returns false when defaultPrevented
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

#[test]
fn stop_immediate_propagation_stops_subsequent_listeners() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval(
            "var calls = 0; \
                     var el = document.getElementById('main'); \
                     el.addEventListener('x', function(e) { calls++; e.stopImmediatePropagation(); }); \
                     el.addEventListener('x', function(e) { calls++; }); \
                     el.dispatchEvent(new Event('x')); \
                     calls",
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Number(1.0));
}

// ── Event / CustomEvent constructors ─────────────────────────────────────

#[test]
fn event_constructor_sets_type() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("new Event('load').type").unwrap();
    assert_eq!(result, lumen_core::JsValue::String("load".into()));
}

#[test]
fn event_bubbles_cancelable_defaults_false() {
    let rt = v8_runtime_with_dom(make_doc());
    let bubbles = rt.eval("new Event('x').bubbles").unwrap();
    assert_eq!(bubbles, lumen_core::JsValue::Bool(false));
    let cancelable = rt.eval("new Event('x').cancelable").unwrap();
    assert_eq!(cancelable, lumen_core::JsValue::Bool(false));
}

#[test]
fn custom_event_detail_null_by_default() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("new CustomEvent('x').detail === null").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn event_is_trusted_false_by_default() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("new Event('click').isTrusted").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

#[test]
fn event_is_trusted_true_when_specified() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("new Event('click', { isTrusted: true }).isTrusted").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn custom_event_is_trusted_inherits_from_event() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("new CustomEvent('x', { isTrusted: true }).isTrusted").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn dispatchevent_creates_untrusted_event() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval(
        r#"
                var evt = new Event('test');
                var el = document.createElement('div');
                var receivedEvent = null;
                el.addEventListener('test', function(e) { receivedEvent = e; });
                el.dispatchEvent(evt);
                receivedEvent.isTrusted === false
                "#
    ).unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// ── navigator.serviceWorker ───────────────────────────────────────────────

// BUG-765: `navigator.serviceWorker` is `[SecureContext]`, so these install
// against a secure `https://` URL rather than the file's `v8_runtime_with_dom`
// default (empty page URL — insecure), which would otherwise leave the
// property absent entirely.

#[test]
fn navigator_has_service_worker() {
    let rt = v8_runtime_with_url("https://example.com/");
    let result = rt
        .eval("typeof navigator.serviceWorker === 'object'")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn navigator_service_worker_absent_on_insecure_origin() {
    let rt = v8_runtime_with_url("http://example.com/");
    let result = rt
        .eval("typeof navigator.serviceWorker === 'undefined'")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_register_returns_promise() {
    let rt = v8_runtime_with_url("https://example.com/");
    let result = rt
        .eval(
            r#"
                    var p = navigator.serviceWorker.register('/sw.js', { scope: '/app/' });
                    typeof p.then === 'function'
                    "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_register_calls_lumen_primitive() {
    // The registry is keyed by the document's own origin (BUG-674). Not a
    // `file:` page: its `/sw.js` resolves to a `file:` script URL, which
    // `register()` rejects (BUG-675). SW-MODULE s4: register() settles only
    // after the fetched script evaluated in a live isolate, so this rig
    // serves the script and spawns the isolate.
    let (rt, _store) = v8_sw_runtime_at("https://example.com/", "self.onmessage = function() {};");
    rt.eval("navigator.serviceWorker.register('/sw.js', { scope: '/' });")
        .unwrap();
    assert!(
        sw_wait_flag(&rt, "_lumen_sw_has_registration()"),
        "registration never recorded"
    );
}

/// BUG-1742: concurrent `register()` on one scope is a per-scope FIFO — the
/// second script's worker must not overwrite `installing` before the first
/// register() promise settles (WPT
/// `register-same-scope-different-script-url` «concurrently»).
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_register_concurrent_same_scope_serializes() {
    let (rt, _store) = v8_sw_runtime_at(
        "https://concurrent.test/app/",
        "self.onmessage = function() {};",
    );
    rt.eval(
        "var r1_script = null, r2_script = null;
         var p1 = navigator.serviceWorker.register('/sw.js?1', { scope: '/app/' });
         var p2 = navigator.serviceWorker.register('/sw.js?2', { scope: '/app/' });
         p1.then(function(r) { r1_script = r.installing ? r.installing.scriptURL : 'none'; });
         p2.then(function(r) { r2_script = r.installing ? r.installing.scriptURL : 'none'; });",
    )
    .unwrap();
    let settled = (|| {
        for _ in 0..400 {
            let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
            rt.pump_workers();
            std::thread::sleep(std::time::Duration::from_millis(10));
            if matches!(
                rt.eval("r1_script !== null && r2_script !== null").unwrap(),
                lumen_core::JsValue::Bool(true)
            ) {
                return true;
            }
        }
        false
    })();
    assert!(settled, "concurrent register() promises never settled");
    assert_eq!(
        rt.eval("r1_script").unwrap(),
        lumen_core::JsValue::String("https://concurrent.test/sw.js?1".into())
    );
    assert_eq!(
        rt.eval("r2_script").unwrap(),
        lumen_core::JsValue::String("https://concurrent.test/sw.js?2".into())
    );
}

/// BUG-1742: a rejected `install` `waitUntil` must transition the worker to
/// `redundant` and roll the (active-less) registration out — not advance it to
/// `activated` as the old simulated lifecycle did.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_install_waituntil_reject_makes_worker_redundant() {
    let (rt, _store) = v8_sw_runtime_at(
        "https://reject.test/",
        "self.addEventListener('install', function(e) { e.waitUntil(Promise.reject(new Error('boom'))); });",
    );
    rt.eval(
        "navigator.serviceWorker.register('/sw.js', { scope: '/app/' });
         var reg = _sw_registrations['https://reject.test/app/'];
         globalThis._w = reg ? reg.installing : null;",
    )
    .unwrap();
    assert!(
        sw_wait_flag(&rt, "globalThis._w && globalThis._w.state === 'redundant'"),
        "install waitUntil rejection did not make the worker redundant"
    );
    assert_eq!(
        rt.eval("_sw_registrations['https://reject.test/app/'] === undefined").unwrap(),
        lumen_core::JsValue::Bool(true)
    );
}

/// BUG-1742 guard: a fulfilled `install` `waitUntil` still reaches `activated`
/// (the lifecycle now waits for the isolate's install outcome before advancing).
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_install_waituntil_fulfill_reaches_activated() {
    let (rt, _store) = v8_sw_runtime_at(
        "https://fulfill.test/",
        "self.addEventListener('install', function(e) { e.waitUntil(Promise.resolve()); });",
    );
    rt.eval(
        "navigator.serviceWorker.register('/sw.js', { scope: '/app/' });
         var reg = _sw_registrations['https://fulfill.test/app/'];
         globalThis._w = reg ? reg.installing : null;",
    )
    .unwrap();
    assert!(
        sw_wait_flag(&rt, "globalThis._w && globalThis._w.state === 'activated'"),
        "install waitUntil fulfill did not activate the worker"
    );
}

/// BUG-675: evaluates `register(args)` and returns the rejection's `name`,
/// or `"resolved:<scriptURL>"`, plus whether a registration was recorded.
fn sw_register_outcome(page: &str, args: &str) -> (String, bool) {
    let rt = v8_runtime_with_url(page);
    rt.eval(&format!(
        "var out = null; navigator.serviceWorker.register({args})         .then(function(r) {{ out = 'resolved:' + r.scriptURL; }})         .catch(function(e) {{ out = e.name; }});"
    ))
    .unwrap();
    let lumen_core::JsValue::String(out) = rt.eval("out").unwrap() else {
        panic!("register() promise did not settle");
    };
    let lumen_core::JsValue::Bool(has) = rt.eval("_lumen_sw_has_registration()").unwrap() else {
        panic!("_lumen_sw_has_registration() is not a bool");
    };
    (out, has)
}

/// BUG-675: evaluates `register(args)` and returns the rejection's `name`,
/// or `"resolved:<scriptURL>"`, plus whether a registration was recorded.
/// Served variant: pump until the promise settles (register() now gates on
/// the isolate's evaluation result, SW-MODULE s4).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_register_outcome_served(page: &str, args: &str) -> (String, bool) {
    let (rt, _store) = v8_sw_runtime_at(page, "self.onmessage = function() {};");
    rt.eval(&format!(
        "var out = null; navigator.serviceWorker.register({args})         .then(function(r) {{ out = 'resolved:' + r.scriptURL; }})         .catch(function(e) {{ out = e.name; }});"
    ))
    .unwrap();
    assert!(
        sw_wait_flag(&rt, "out !== null"),
        "register() promise did not settle"
    );
    let lumen_core::JsValue::String(out) = rt.eval("out").unwrap() else {
        panic!("out is not a string");
    };
    let lumen_core::JsValue::Bool(has) = rt.eval("_lumen_sw_has_registration()").unwrap() else {
        panic!("_lumen_sw_has_registration() is not a bool");
    };
    (out, has)
}

#[test]
fn sw_register_resolves_script_url_against_document() {
    let (out, has) = sw_register_outcome_served("https://example.com/app/page.html", "'sw.js'");
    assert_eq!(out, "resolved:https://example.com/app/sw.js");
    assert!(has);
}

#[test]
fn sw_register_rejects_cross_origin_script_with_security_error() {
    let (out, has) = sw_register_outcome(
        "https://example.com/",
        "'https://evil.example/sw.js', { scope: '/' }",
    );
    assert_eq!(out, "SecurityError");
    assert!(!has);
}

#[test]
fn sw_register_rejects_javascript_scheme_with_type_error() {
    let (out, has) = sw_register_outcome("https://example.com/", "'javascript:alert(1)', { scope: '/' }");
    assert_eq!(out, "TypeError");
    assert!(!has);
}

#[test]
fn sw_register_rejects_file_page_script_with_type_error() {
    let (out, has) = sw_register_outcome("file:///test.html", "'/sw.js'");
    assert_eq!(out, "TypeError");
    assert!(!has);
}

// SW-MODULE: the WorkerType option — only 'classic' (default) and 'module'
// are valid; anything else rejects with TypeError before any state exists.
#[test]
fn sw_register_rejects_unknown_worker_type() {
    let (out, has) = sw_register_outcome("https://example.com/", "'/sw.js', { type: 'other' }");
    assert_eq!(out, "TypeError");
    assert!(!has);
}

// SW-MODULE: the registration remembers its WorkerType ('classic' by default).
// SW-MODULE s4: the registration persists only on a served rig — register()
// gates on the isolate's evaluation, so pump until the type is readable.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_register_records_worker_type() {
    let (rt, _store) = v8_sw_runtime_at("https://example.com/", "self.onmessage = function() {};");
    rt.eval("navigator.serviceWorker.register('/sw.js', { type: 'module' });")
        .unwrap();
    let (classic, _s2) = v8_sw_runtime_at("https://example.com/", "self.onmessage = function() {};");
    classic.eval("navigator.serviceWorker.register('/sw.js');").unwrap();
    rt.eval(
        "var t = null; navigator.serviceWorker.getRegistration('/').then(function(r){ t = r ? r.type : 'none'; });"
    ).unwrap();
    classic.eval(
        "var t = null; navigator.serviceWorker.getRegistration('/').then(function(r){ t = r ? r.type : 'none'; });"
    ).unwrap();
    assert!(sw_wait_flag(&rt, "t !== null"), "module registration type missing");
    assert!(sw_wait_flag(&classic, "t !== null"), "classic registration type missing");
    let lumen_core::JsValue::String(t1) = rt.eval("t").unwrap() else {
        panic!("module registration type missing");
    };
    let lumen_core::JsValue::String(t2) = classic.eval("t").unwrap() else {
        panic!("classic registration type missing");
    };
    assert_eq!(t1, "module");
    assert_eq!(t2, "classic");
}

#[test]
fn sw_register_rejects_encoded_separator_in_script_path() {
    let (out, _) = sw_register_outcome("https://example.com/", "'/a%2Fb/sw.js'");
    assert_eq!(out, "TypeError");
    let (out, _) = sw_register_outcome("https://example.com/", "'/a%5cb/sw.js'");
    assert_eq!(out, "TypeError");
}

#[test]
fn sw_register_rejects_invalid_script_url_with_type_error() {
    let (out, _) = sw_register_outcome("https://example.com/", "'https://exa mple.com/sw.js'");
    assert_eq!(out, "TypeError");
}

#[test]
fn sw_register_rejects_bad_scope() {
    let (out, has) = sw_register_outcome(
        "https://example.com/",
        "'/sw.js', { scope: 'https://evil.example/' }",
    );
    assert_eq!(out, "SecurityError");
    assert!(!has);
    let (out, _) = sw_register_outcome("https://example.com/", "'/sw.js', { scope: 'data:,x' }");
    assert_eq!(out, "TypeError");
}

// BUG-1742: the default scope is "./" against the script URL (not "/"), the
// registry key is the absolute scope URL, and unregister() reports false the
// second time.
#[test]
fn sw_register_default_scope_and_unregister_twice() {
    let (rt, _store) = v8_sw_runtime_at("https://example.com/app/page.html", "self.onmessage = function() {};");
    rt.eval(
        "var sc = null, u1 = null, u2 = null, reg = null;
         navigator.serviceWorker.register('sw.js').then(function(r) {
             reg = r; sc = r.scope;
             return r.unregister();
         }).then(function(b) { u1 = b; return reg.unregister(); })
           .then(function(b) { u2 = b; });",
    )
    .unwrap();
    assert!(sw_wait_flag(&rt, "u2 !== null"), "unregister chain never settled");
    assert_eq!(
        rt.eval("sc").unwrap(),
        lumen_core::JsValue::String("https://example.com/app/".into())
    );
    assert_eq!(rt.eval("u1").unwrap(), lumen_core::JsValue::Bool(true));
    assert_eq!(rt.eval("u2").unwrap(), lumen_core::JsValue::Bool(false));
}

/// BUG-1742: a client's `controller` is a stable reference captured when the
/// client became controlled — `unregister()` + re-register with a different
/// script must leave the old worker as the controller, not resurrect the new
/// one (`unregister-then-register` «does not resurrect»).
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_controller_survives_unregister_reregister() {
    let (rt, _store) = v8_sw_runtime_at("https://example.com/", "self.onmessage = function() {};");
    rt.eval(
        "window._a = null; window._b = null;
         navigator.serviceWorker.register('/a.js', { scope: '/' })
             .then(function(r) { window._a = r; });",
    )
    .unwrap();
    assert!(
        sw_wait_flag(&rt, "window._a != null && window._a.active != null"),
        "first worker never activated"
    );
    rt.eval("window._ctrlA = navigator.serviceWorker.controller.scriptURL;")
        .unwrap();
    rt.eval(
        "window._a.unregister().then(function() {
             return navigator.serviceWorker.register('/b.js', { scope: '/' });
         }).then(function(r) { window._b = r; });",
    )
    .unwrap();
    assert!(
        sw_wait_flag(&rt, "window._b != null && window._b.active != null"),
        "second worker never activated"
    );
    rt.eval("window._ctrlB = navigator.serviceWorker.controller.scriptURL;")
        .unwrap();
    assert_eq!(
        rt.eval("window._ctrlA").unwrap(),
        lumen_core::JsValue::String("https://example.com/a.js".into())
    );
    // The re-registered worker activated, but the controller is unchanged.
    assert_eq!(
        rt.eval("window._b.active.scriptURL").unwrap(),
        lumen_core::JsValue::String("https://example.com/b.js".into())
    );
    assert_eq!(
        rt.eval("window._ctrlB").unwrap(),
        lumen_core::JsValue::String("https://example.com/a.js".into())
    );
    assert!(
        matches!(
            rt.eval("navigator.serviceWorker.controller === window._b.active").unwrap(),
            lumen_core::JsValue::Bool(false)
        ),
        "re-registered worker must not become the controller"
    );
}

// BUG-1742: a classic script with a non-JS MIME type rejects with
// SecurityError (SW §Update fetch hook — classic scripts included) and leaves
// no registration behind.
#[test]
fn sw_register_classic_script_bad_mime_rejects_security_error() {
    struct MimeFetch(&'static str, &'static str);
    impl lumen_core::ext::JsFetchProvider for MimeFetch {
        fn fetch_sync(
            &self,
            url: &str,
            _method: &str,
        ) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
            Ok(lumen_core::ext::JsFetchResult {
                status: 200,
                status_text: "OK".into(),
                headers: vec![("content-type".to_string(), self.1.to_string())],
                body: self.0.as_bytes().to_vec(),
                url: url.to_string(),
            })
        }
    }
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> =
        Arc::new(MimeFetch("self.onmessage = function() {};", "text/plain"));
    rt.install_dom(
        make_doc(),
        "https://example.com/app/page.html",
        Some(provider),
        None,
        None,
        None,
        None,
        None,
        Some(Arc::new(MockCacheBackend::new())),
        None,
        None,
        false,
        None,
    )
    .unwrap();
    rt.eval(
        "var out = null; navigator.serviceWorker.register('sw.js')
             .then(function() { out = 'ok'; })
             .catch(function(e) { out = e.name; });",
    )
    .unwrap();
    assert!(sw_wait_flag(&rt, "out !== null"), "register never settled");
    assert_eq!(rt.eval("out").unwrap(), lumen_core::JsValue::String("SecurityError".into()));
    assert_eq!(
        rt.eval("_lumen_sw_has_registration()").unwrap(),
        lumen_core::JsValue::Bool(false)
    );
}

#[test]
fn sw_registration_has_installing_worker() {
    let rt = v8_runtime_with_url("https://example.com/");
    // SW-MODULE s4: capture the registration synchronously — the promise
    // settles only after the fetched script evaluated in a live isolate,
    // which this bare rig does not spawn.
    rt.eval(
        r#"
                navigator.serviceWorker.register('/sw.js', { scope: '/' });
                var reg = _sw_registrations['https://example.com/'];
                var ok = reg !== null && reg.installing !== null;
                "#,
    )
    .unwrap();
    let result = rt.eval("ok").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_worker_has_state_installing() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                navigator.serviceWorker.register('/sw.js');
                var reg = _sw_registrations['https://example.com/'];
                var st = reg.installing.state;
                "#,
    )
    .unwrap();
    let result = rt.eval("st").unwrap();
    assert_eq!(result, lumen_core::JsValue::String("installing".into()));
}

/// BUG-1638: `statechange` listeners read `event.target.state` (youtube
/// `kevlar_base`); the event must carry the worker as `target`/`currentTarget`
/// while listeners run, and `currentTarget` is reset afterwards.
#[test]
fn sw_statechange_event_has_target() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                var reg = null, seen = null, seenCur = null, last = null;
                navigator.serviceWorker.register('/sw.js');
                reg = _sw_registrations['https://example.com/'];
                var w = reg.installing;
                globalThis.w = w;
                "#,
    )
    .unwrap();
    let result = rt
        .eval(
            r#"
                var w = globalThis.w;
                w.addEventListener('statechange', function(e) {
                    last = e;
                    seen = e.target === w ? e.target.state : 'bad-target';
                    seenCur = e.currentTarget === w;
                });
                w._setState('installed');
                seen + '|' + seenCur + '|' + (last.currentTarget === null)
                "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("installed|true|true".into()));
}

/// BUG-1638: the same dispatch path serves `onstatechange` handlers and the
/// registration's `updatefound`.
#[test]
fn sw_onstatechange_and_updatefound_have_target() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                var reg = null, out = [];
                navigator.serviceWorker.register('/sw.js');
                reg = _sw_registrations['https://example.com/'];
                globalThis.w = reg.installing;
                "#,
    )
    .unwrap();
    let result = rt
        .eval(
            r#"
                var w = globalThis.w;
                w.onstatechange = function(e) { out.push(e.target === w); };
                w._setState('installed');
                reg.addEventListener('updatefound', function(e) { out.push(e.target === reg); });
                reg.dispatchEvent(new Event('updatefound'));
                out.join(',')
                "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("true,true".into()));
}

/// BUG-657: a real `register()` result inherits from the production
/// `ServiceWorkerRegistration` interface, so the members the per-API modules
/// hang on its prototype (`pushManager`, `sync`, `periodicSync`,
/// `backgroundFetch`, `cookies`, `index`, `showNotification`) reach it —
/// previously each module's `typeof` guard found no global and skipped.
#[test]
fn sw_registration_inherits_per_api_members() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                var reg = null;
                navigator.serviceWorker.register('/sw.js', { scope: '/' });
                reg = _sw_registrations['https://example.com/'];
                "#,
    )
    .unwrap();
    let result = rt
        .eval(
            r#"
                [
                    typeof ServiceWorkerRegistration === 'function',
                    reg instanceof ServiceWorkerRegistration,
                    reg instanceof EventTarget,
                    typeof reg.pushManager.subscribe === 'function',
                    typeof reg.sync.register === 'function',
                    typeof reg.periodicSync.register === 'function',
                    typeof reg.backgroundFetch.fetch === 'function',
                    typeof reg.cookies.subscribe === 'function',
                    typeof reg.index.add === 'function',
                    typeof reg.showNotification === 'function',
                    Object.keys(globalThis).indexOf('ServiceWorkerRegistration') === -1,
                ].join()
                "#,
        )
        .unwrap();
    assert_eq!(
        result,
        lumen_core::JsValue::String(
            "true,true,true,true,true,true,true,true,true,true,true".into()
        )
    );
}

#[test]
fn sw_registration_interface_is_not_constructible() {
    let rt = v8_runtime_with_url("https://example.com/");
    let result = rt
        .eval(
            r#"
                try { new ServiceWorkerRegistration(); 'constructed' }
                catch (e) { e instanceof TypeError ? 'TypeError' : String(e) }
                "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::String("TypeError".into()));
}

/// BUG-657 + BUG-765: the interface is `[SecureContext]`, like
/// `navigator.serviceWorker` itself.
#[test]
fn sw_registration_interface_absent_on_insecure_origin() {
    let rt = v8_runtime_with_url("http://example.com/");
    let result = rt
        .eval("'ServiceWorkerRegistration' in globalThis")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

#[test]
fn sw_container_has_event_target() {
    let rt = v8_runtime_with_url("https://example.com/");
    let result = rt
        .eval(
            r#"
                    typeof navigator.serviceWorker.addEventListener === 'function' &&
                    typeof navigator.serviceWorker.removeEventListener === 'function'
                    "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_get_registration_returns_promise() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval("navigator.serviceWorker.register('/sw.js', { scope: '/' });")
        .unwrap();
    let result = rt
        .eval("typeof navigator.serviceWorker.getRegistration('/').then === 'function'")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_get_registrations_returns_array() {
    let (rt, _store) = v8_sw_runtime_at("https://example.com/", "self.onmessage = function() {};");
    rt.eval("navigator.serviceWorker.register('/sw.js');").unwrap();
    rt.eval(
        r#"
                var arr = null;
                navigator.serviceWorker.getRegistrations()
                    .then(function(regs) { arr = regs; });
                "#,
    )
    .unwrap();
    assert!(sw_wait_flag(&rt, "Array.isArray(arr) && arr.length === 1"));
}

#[test]
fn sw_ready_property_is_promise() {
    let rt = v8_runtime_with_url("https://example.com/");
    let result = rt
        .eval("typeof navigator.serviceWorker.ready.then === 'function'")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_registration_has_event_target() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                navigator.serviceWorker.register('/sw.js');
                var reg = _sw_registrations['https://example.com/'];
                var ok = typeof reg.addEventListener === 'function' &&
                         typeof reg.dispatchEvent === 'function';
                "#,
    )
    .unwrap();
    let result = rt.eval("ok").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn sw_persist_and_load_no_throw() {
    let rt = v8_runtime_with_url("https://example.com/");
    // Without a backend, persist/load are no-ops — must not throw.
    rt.eval("_lumen_sw_persist('[{\"scope\":\"/\"}]');")
        .unwrap();
    let result = rt.eval("_lumen_sw_load()").unwrap();
    assert!(matches!(
        result,
        lumen_core::JsValue::Null | lumen_core::JsValue::Undefined
    ));
}

#[test]
fn sw_unregister_removes_registration() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval("navigator.serviceWorker.register('/sw.js', { scope: '/app/' });")
        .unwrap();
    rt.eval(
        r#"
                navigator.serviceWorker.getRegistration('/app/')
                    .then(function(reg) { if (reg) reg.unregister(); });
                "#,
    )
    .unwrap();
    rt.eval(
        r#"
                var arr = null;
                navigator.serviceWorker.getRegistrations()
                    .then(function(r) { arr = r; });
                "#,
    )
    .unwrap();
    let result = rt.eval("arr.length").unwrap();
    assert_eq!(result, lumen_core::JsValue::Number(0.0));
}

#[test]
fn sw_worker_post_message_does_not_throw() {
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                navigator.serviceWorker.register('/sw.js');
                var reg = _sw_registrations['https://example.com/'];
                globalThis.iw = reg.installing;
                "#,
    )
    .unwrap();
    let result = rt
        .eval(
            r#"
                    var threw = false;
                    try { iw.postMessage('hello'); } catch(e) { threw = true; }
                    !threw
                    "#,
        )
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// ── GAP-CSPENF срез 30: worker-src против serviceWorker.register() ────────

/// `serviceWorker.register()`'s script fetch used to go through the page's
/// plain `fetch()` only, gated by `connect-src` (срез 10) — `worker-src`
/// never saw it, unlike `new Worker()`/`new SharedWorker()`/`importScripts()`
/// (срезы 13/28). Same mock provider shape as `v8_webworker.rs`'s
/// `CspBlockedWorkerProvider`: `check_worker_src` refuses unconditionally so
/// a regression that skips the pre-check surfaces as `register()` resolving
/// instead of rejecting, not as a network call this rig cannot make anyway.
struct CspBlockedSwRegisterProvider;
impl lumen_core::ext::JsFetchProvider for CspBlockedSwRegisterProvider {
    fn fetch_sync(&self, _url: &str, _method: &str) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Err(lumen_core::error::Error::Network(
            "fetch_sync must not be reached — check_worker_src should short-circuit first".into(),
        ))
    }
    fn check_worker_src(&self, _url: &str) -> lumen_core::error::Result<()> {
        Err(lumen_core::error::Error::CspWorkerSrcBlocked {
            blocked_uri: "https://example.com/sw.js".into(),
            original_policy: "worker-src 'none'".into(),
        })
    }
}

fn v8_runtime_with_csp_blocked_sw_register(url: &str) -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    let p: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(CspBlockedSwRegisterProvider);
    rt.install_dom(make_doc(), url, Some(p), None, None, None, None, None, None, None, None, false, None)
        .unwrap();
    rt
}

#[test]
fn sw_register_worker_src_block_rejects_promise() {
    let rt = v8_runtime_with_csp_blocked_sw_register("https://example.com/");
    rt.eval(
        r#"
                var rejected = null;
                navigator.serviceWorker.register('/sw.js')
                    .then(function() { rejected = false; })
                    .catch(function(e) { rejected = e.name; });
                "#,
    )
    .unwrap();
    let result = rt.eval("rejected").unwrap();
    assert_eq!(result, lumen_core::JsValue::String("SecurityError".into()));
}

#[test]
fn sw_register_worker_src_block_never_registers() {
    let rt = v8_runtime_with_csp_blocked_sw_register("https://example.com/");
    rt.eval(
        "navigator.serviceWorker.register('/sw.js').catch(function() {});",
    )
    .unwrap();
    let result = rt.eval("_lumen_sw_has_registration()").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

#[test]
fn sw_register_worker_src_block_fires_security_policy_violation_event() {
    let rt = v8_runtime_with_csp_blocked_sw_register("https://example.com/");
    rt.eval(
        r#"
                var seen = null;
                document.addEventListener('securitypolicyviolation', function(e) {
                    seen = [e.violatedDirective, e.blockedURI, e.originalPolicy].join('|');
                });
                navigator.serviceWorker.register('/sw.js').catch(function() {});
                "#,
    )
    .unwrap();
    assert_eq!(
        rt.eval("seen").unwrap(),
        lumen_core::JsValue::String(
            "worker-src|https://example.com/sw.js|worker-src 'none'".into()
        )
    );
}

#[test]
fn sw_register_allowed_when_no_worker_src_policy() {
    // No fetch provider at all → `check_worker_src` is never called, same as
    // every other срез's "no policy means no block" invariant.
    let rt = v8_runtime_with_url("https://example.com/");
    rt.eval(
        r#"
                navigator.serviceWorker.register('/sw.js');
                var reg = _sw_registrations['https://example.com/'];
                var ok = reg !== null && reg.installing !== null;
                "#,
    )
    .unwrap();
    let result = rt.eval("ok").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// ── caches API ────────────────────────────────────────────────────────────

#[test]
fn caches_object_exists() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("typeof caches === 'object'").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn caches_open_returns_promise() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("typeof caches.open('v1').then === 'function'")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_has_returns_false_for_unknown() {
    let rt = v8_runtime_with_dom(make_doc());
    // has() returns promise; we check the primitive directly.
    let result = rt
        .eval("_lumen_cache_has('nonexistent')")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(false));
}

// helper: put a minimal GET 200 cache entry via the native binding
fn cache_put_test(rt: &V8JsRuntime, name: &str, url: &str) {
    rt.eval(&format!(
        r#"_lumen_cache_put('{name}', '{url}', '{{"method":"GET","status":200,"statusText":"OK","headers":{{}}}}', [72, 101, 108, 108, 111]);"#
    ))
    .unwrap();
}

#[test]
fn cache_put_and_match_roundtrip() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "v1", "https://x.com/a");
    assert_eq!(
        rt.eval("_lumen_cache_has('v1')").unwrap(),
        lumen_core::JsValue::Bool(true)
    );
    let keys = rt.eval("_lumen_cache_keys('v1')").unwrap();
    assert_eq!(
        keys,
        lumen_core::JsValue::Array(vec![lumen_core::JsValue::String("https://x.com/a".into())])
    );
}

#[test]
fn cache_match_returns_body_bytes() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "v1", "https://x.com/a");
    // _lumen_cache_match returns a Uint8Array-like value (body bytes)
    let len = rt
        .eval("_lumen_cache_match('v1', 'https://x.com/a').length")
        .unwrap();
    assert_eq!(len, lumen_core::JsValue::Number(5.0)); // "Hello" = 5 bytes
}

#[test]
fn cache_match_info_returns_json_metadata() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(r#"_lumen_cache_put('v1', 'https://x.com/css', '{"method":"GET","status":304,"statusText":"Not Modified","headers":{"content-type":"text/css"}}', []);"#)
        .unwrap();
    let info_str = rt
        .eval("_lumen_cache_match_info('v1', 'https://x.com/css')")
        .unwrap();
    if let lumen_core::JsValue::String(s) = info_str {
        assert!(s.contains("304"));
        assert!(s.contains("Not Modified"));
        assert!(s.contains("content-type"));
    } else {
        panic!("expected String from _lumen_cache_match_info");
    }
}

#[test]
fn cache_match_info_returns_none_on_miss() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval("_lumen_cache_match_info('v1', 'https://x.com/missing') === undefined")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_match_any_returns_none_on_miss() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt
        .eval("_lumen_cache_match_any('https://x.com/missing') === undefined")
        .unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_match_any_info_finds_across_caches() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(r#"_lumen_cache_put('static', 'https://x.com/style.css', '{"method":"GET","status":200,"statusText":"OK","headers":{}}', []);"#)
        .unwrap();
    let r = rt
        .eval("_lumen_cache_match_any_info('https://x.com/style.css') !== undefined")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_delete_returns_true_when_found() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "v1", "https://x.com/b");
    let r = rt
        .eval("_lumen_cache_delete('v1', 'https://x.com/b')")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
    let keys = rt.eval("_lumen_cache_keys('v1')").unwrap();
    assert_eq!(keys, lumen_core::JsValue::Array(vec![]));
}

#[test]
fn cache_delete_returns_false_on_miss() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval("_lumen_cache_delete('v1', 'https://x.com/nonexistent')")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(false));
}

#[test]
fn cache_keys_full_returns_method() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(r#"_lumen_cache_put('v1', 'https://x.com/api', '{"method":"POST","status":201,"statusText":"Created","headers":{}}', []);"#)
        .unwrap();
    let r = rt
        .eval("_lumen_cache_keys_full('v1').indexOf('POST') >= 0")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_delete_cache_returns_true_when_found() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "v1", "https://x.com/r");
    let r = rt
        .eval("_lumen_cache_delete_cache('v1')")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
    assert_eq!(
        rt.eval("_lumen_cache_has('v1')").unwrap(),
        lumen_core::JsValue::Bool(false)
    );
}

#[test]
fn cache_delete_cache_returns_false_when_missing() {
    let rt = v8_runtime_with_dom(make_doc());
    let r = rt
        .eval("_lumen_cache_delete_cache('nonexistent')")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(false));
}

#[test]
fn cache_names_lists_opened_caches() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "alpha", "https://x.com/r");
    cache_put_test(&rt, "beta", "https://x.com/s");
    let mut names = match rt.eval("_lumen_cache_names()").unwrap() {
        lumen_core::JsValue::Array(a) => a
            .into_iter()
            .filter_map(|v| {
                if let lumen_core::JsValue::String(s) = v { Some(s) } else { None }
            })
            .collect::<Vec<_>>(),
        _ => vec![],
    };
    names.sort();
    assert_eq!(names, vec!["alpha".to_string(), "beta".to_string()]);
}

#[test]
fn caches_open_returns_cache_with_match() {
    let rt = v8_runtime_with_dom(make_doc());
    // Open cache first to obtain handle, then put into the same cache, then match.
    rt.eval(
        r#"
                var _cache_oc = null;
                caches.open('my-cache').then(function(c) { _cache_oc = c; });
                "#,
    )
    .unwrap();
    rt.eval(r#"
                _lumen_cache_put('my-cache', 'https://x.com/data',
                    '{"method":"GET","status":200,"statusText":"OK","headers":{}}', [1,2,3]);
                var _result_oc;
                _cache_oc.match('https://x.com/data').then(function(r) { _result_oc = r !== undefined; });
            "#).unwrap();
    let r = rt.eval("_result_oc").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn caches_has_returns_true_after_put() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "my-cache", "https://x.com/x");
    let r = rt
        .eval("_lumen_cache_has('my-cache')")
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn caches_delete_returns_true_when_found() {
    let rt = v8_runtime_with_dom(make_doc());
    cache_put_test(&rt, "old-cache", "https://x.com/z");
    // caches.delete returns a Promise<bool>; verify via native binding
    let had = rt.eval("_lumen_cache_delete_cache('old-cache')").unwrap();
    assert_eq!(had, lumen_core::JsValue::Bool(true));
}

#[test]
fn cache_matchall_returns_all_entries() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        r#"
                var _cache_ma = null;
                caches.open('v1-ma').then(function(c) { _cache_ma = c; });
                "#,
    )
    .unwrap();
    rt.eval(r#"
                _lumen_cache_put('v1-ma', 'https://x.com/a', '{"method":"GET","status":200,"statusText":"OK","headers":{}}', [1]);
                _lumen_cache_put('v1-ma', 'https://x.com/b', '{"method":"GET","status":200,"statusText":"OK","headers":{}}', [2]);
                var _all;
                _cache_ma.matchAll().then(function(arr) { _all = arr.length; });
            "#).unwrap();
    let r = rt.eval("_all").unwrap();
    assert_eq!(r, lumen_core::JsValue::Number(2.0));
}

#[test]
fn cache_keys_returns_request_objects() {
    let rt = v8_runtime_with_dom(make_doc());
    rt.eval(
        r#"
                var _cache_kr = null;
                caches.open('v1-kr').then(function(c) { _cache_kr = c; });
                "#,
    )
    .unwrap();
    rt.eval(r#"
                _lumen_cache_put('v1-kr', 'https://x.com/page', '{"method":"GET","status":200,"statusText":"OK","headers":{}}', []);
                var _url_kr;
                _cache_kr.keys().then(function(reqs) { _url_kr = reqs[0] && reqs[0].url; });
            "#).unwrap();
    let r = rt.eval("_url_kr").unwrap();
    assert_eq!(r, lumen_core::JsValue::String("https://x.com/page".into()));
}

#[test]
fn window_has_caches() {
    let rt = v8_runtime_with_dom(make_doc());
    let result = rt.eval("typeof window.caches === 'object'").unwrap();
    assert_eq!(result, lumen_core::JsValue::Bool(true));
}

// ── Cache API — CacheBackend trait dispatch tests ─────────────────────────
//
// MockCacheBackend exercises the CacheBackend dispatch path (mirrored by
// `cache_meta_method` above and the V8 install path's own natives)
// without pulling in lumen-storage as a test dependency. The SQLite
// implementation is separately tested in lumen-storage::cache_storage.

type MockCacheEntry = (String, Vec<u8>);
type MockCacheMap = std::collections::HashMap<
    String, // origin
    std::collections::HashMap<
        String, // cache_name
        std::collections::HashMap<String, MockCacheEntry>, // url → (meta, body)
    >,
>;

struct MockCacheBackend {
    data: Mutex<MockCacheMap>,
}

impl MockCacheBackend {
    fn new() -> Self {
        Self { data: Mutex::new(std::collections::HashMap::new()) }
    }
}

impl lumen_core::ext::CacheBackend for MockCacheBackend {
    fn cache_put(&self, origin: &str, name: &str, url: &str, meta_json: &str, body: &[u8]) {
        self.data.lock().unwrap()
            .entry(origin.to_owned()).or_default()
            .entry(name.to_owned()).or_default()
            .insert(url.to_owned(), (meta_json.to_owned(), body.to_vec()));
    }
    fn cache_match(&self, origin: &str, name: &str, url: &str) -> Option<(String, Vec<u8>)> {
        self.data.lock().unwrap()
            .get(origin)?.get(name)?.get(url)
            .map(|(m, b)| (m.clone(), b.clone()))
    }
    fn cache_match_any(&self, origin: &str, url: &str) -> Option<(String, Vec<u8>)> {
        let g = self.data.lock().unwrap();
        let caches = g.get(origin)?;
        for c in caches.values() {
            if let Some((m, b)) = c.get(url) { return Some((m.clone(), b.clone())); }
        }
        None
    }
    fn cache_delete(&self, origin: &str, name: &str, url: &str) -> bool {
        self.data.lock().unwrap()
            .get_mut(origin).and_then(|c| c.get_mut(name))
            .and_then(|c| c.remove(url)).is_some()
    }
    fn cache_keys(&self, origin: &str, name: &str) -> Vec<(String, String)> {
        self.data.lock().unwrap()
            .get(origin).and_then(|c| c.get(name))
            .map(|c| c.iter().map(|(u, (meta, _))| {
                let method = cache_meta_method(meta);
                (u.clone(), method)
            }).collect())
            .unwrap_or_default()
    }
    fn cache_has(&self, origin: &str, name: &str) -> bool {
        self.data.lock().unwrap()
            .get(origin).and_then(|c| c.get(name))
            .map(|c| !c.is_empty()).unwrap_or(false)
    }
    fn cache_delete_cache(&self, origin: &str, name: &str) -> bool {
        self.data.lock().unwrap()
            .get_mut(origin).and_then(|c| c.remove(name)).is_some()
    }
    fn cache_names(&self, origin: &str) -> Vec<String> {
        self.data.lock().unwrap()
            .get(origin).map(|c| c.keys().cloned().collect()).unwrap_or_default()
    }
}

fn v8_runtime_with_cache_backend() -> V8JsRuntime {
    let be: Arc<dyn lumen_core::ext::CacheBackend> = Arc::new(MockCacheBackend::new());
    let rt = V8JsRuntime::new().unwrap();
    rt.install_dom(make_doc(), "https://example.com/", None, None, None, None, None, None, Some(be), None, None, false, None)
        .unwrap();
    rt
}

fn sqlite_cache_put(rt: &V8JsRuntime, cache: &str, url: &str) {
    rt.eval(&format!(
        r#"_lumen_cache_put('{cache}', '{url}', '{{"method":"GET","status":200,"statusText":"OK","headers":{{}}}}', [72,101,108,108,111]);"#
    ))
    .unwrap();
}

#[test]
fn sqlite_backend_put_and_has() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "v1", "https://example.com/main.js");
    let r = rt.eval("_lumen_cache_has('v1')").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn sqlite_backend_match_returns_body() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "v1", "https://example.com/style.css");
    let len = rt.eval("_lumen_cache_match('v1', 'https://example.com/style.css').length").unwrap();
    assert_eq!(len, lumen_core::JsValue::Number(5.0)); // "Hello" = 5 bytes
}

#[test]
fn sqlite_backend_match_info_roundtrip() {
    let rt = v8_runtime_with_cache_backend();
    rt.eval(r#"_lumen_cache_put('v1', 'https://example.com/api',
                '{"method":"GET","status":304,"statusText":"Not Modified","headers":{"etag":"abc123"}}', []);"#)
        .unwrap();
    let meta = rt.eval("_lumen_cache_match_info('v1', 'https://example.com/api')").unwrap();
    if let lumen_core::JsValue::String(s) = meta {
        assert!(s.contains("304"));
        assert!(s.contains("etag"));
    } else {
        panic!("expected String from _lumen_cache_match_info (sqlite backend)");
    }
}

#[test]
fn sqlite_backend_match_any_searches_all_caches() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "static", "https://example.com/logo.png");
    let body = rt.eval("_lumen_cache_match_any('https://example.com/logo.png') !== null && _lumen_cache_match_any('https://example.com/logo.png') !== undefined").unwrap();
    assert_eq!(body, lumen_core::JsValue::Bool(true));
}

#[test]
fn sqlite_backend_delete_entry() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "v1", "https://example.com/old");
    let deleted = rt.eval("_lumen_cache_delete('v1', 'https://example.com/old')").unwrap();
    assert_eq!(deleted, lumen_core::JsValue::Bool(true));
    let after = rt.eval("_lumen_cache_match('v1', 'https://example.com/old') === undefined").unwrap();
    assert_eq!(after, lumen_core::JsValue::Bool(true));
}

#[test]
fn sqlite_backend_keys_lists_urls() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "v1", "https://example.com/a");
    sqlite_cache_put(&rt, "v1", "https://example.com/b");
    let keys = rt.eval("_lumen_cache_keys('v1')").unwrap();
    if let lumen_core::JsValue::Array(arr) = keys {
        assert_eq!(arr.len(), 2);
    } else {
        panic!("expected Array");
    }
}

#[test]
fn sqlite_backend_delete_cache() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "tmp", "https://example.com/x");
    let del = rt.eval("_lumen_cache_delete_cache('tmp')").unwrap();
    assert_eq!(del, lumen_core::JsValue::Bool(true));
    let has = rt.eval("_lumen_cache_has('tmp')").unwrap();
    assert_eq!(has, lumen_core::JsValue::Bool(false));
}

#[test]
fn sqlite_backend_cache_names() {
    let rt = v8_runtime_with_cache_backend();
    sqlite_cache_put(&rt, "alpha", "https://example.com/1");
    sqlite_cache_put(&rt, "beta", "https://example.com/2");
    let names = rt.eval("_lumen_cache_names()").unwrap();
    if let lumen_core::JsValue::Array(arr) = names {
        let strs: Vec<String> = arr
            .into_iter()
            .filter_map(|v| if let lumen_core::JsValue::String(s) = v { Some(s) } else { None })
            .collect();
        assert!(strs.contains(&"alpha".to_string()));
        assert!(strs.contains(&"beta".to_string()));
    } else {
        panic!("expected Array");
    }
}

#[test]
fn sqlite_backend_match_miss_returns_none() {
    let rt = v8_runtime_with_cache_backend();
    let r = rt.eval("_lumen_cache_match('v1', 'https://example.com/missing') === undefined").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn sqlite_backend_keys_full_includes_method() {
    let rt = v8_runtime_with_cache_backend();
    rt.eval(r#"_lumen_cache_put('v1', 'https://example.com/post',
                '{"method":"POST","status":201,"statusText":"Created","headers":{}}', []);"#)
        .unwrap();
    let r = rt.eval("_lumen_cache_keys_full('v1').indexOf('POST') >= 0").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

#[test]
fn sqlite_backend_has_false_when_empty() {
    let rt = v8_runtime_with_cache_backend();
    let r = rt.eval("_lumen_cache_has('nonexistent')").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(false));
}

#[test]
fn sqlite_backend_delete_returns_false_on_miss() {
    let rt = v8_runtime_with_cache_backend();
    let r = rt.eval("_lumen_cache_delete('v1', 'https://example.com/nosuchurl')").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(false));
}

// ── BUG-674: storage keyed by the document's origin, not by a JS argument ──

fn runtime_on_shared_cache(
    url: &str,
    be: &Arc<MockCacheBackend>,
    workers: Option<lumen_core::ext::SwWorkerStore>,
) -> V8JsRuntime {
    let be: Arc<dyn lumen_core::ext::CacheBackend> = Arc::clone(be) as _;
    let rt = V8JsRuntime::new().unwrap();
    rt.install_dom(make_doc(), url, None, None, None, None, None, None, Some(be), None, workers, false, None)
        .unwrap();
    rt
}

#[test]
fn cache_storage_is_keyed_by_document_origin_not_js_string() {
    let be = Arc::new(MockCacheBackend::new());
    let victim = runtime_on_shared_cache("https://victim.example/app/", &be, None);
    victim
        .eval(r#"_lumen_cache_put('v1', 'https://victim.example/secret',
                '{"method":"GET","status":200,"statusText":"OK","headers":{}}', [1]);"#)
        .unwrap();
    // The entry lands under the serialised origin the network interceptor looks
    // up (`scheme://host`, no path, no trailing slash).
    let origins: Vec<String> = be.data.lock().unwrap().keys().cloned().collect();
    assert_eq!(origins, vec!["https://victim.example".to_string()]);

    let attacker = runtime_on_shared_cache("https://attacker.example/", &be, None);
    // Neither the old calling convention (origin as the first argument) nor a
    // reassigned `_sw_origin` reaches the victim's partition.
    let r = attacker
        .eval(
            "_sw_origin = 'https://victim.example';
             [_lumen_cache_names().length,
              _lumen_cache_has('https://victim.example', 'v1'),
              _lumen_cache_has('v1'),
              _lumen_cache_match_any('https://victim.example/secret') === undefined].join()",
        )
        .unwrap();
    assert_eq!(r, lumen_core::JsValue::String("0,false,false,true".into()));
}

#[test]
fn sw_worker_store_is_keyed_by_document_origin_not_js_string() {
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = runtime_on_shared_cache("https://attacker.example/", &be, Some(Arc::clone(&store)));
    rt.eval("_lumen_sw_activate_script('/', '', '', 'classic', 0); _lumen_sw_register('https://victim.example', '/', '/evil.js');")
        .unwrap();
    let keys: Vec<(String, String)> = store.lock().unwrap().keys().cloned().collect();
    assert_eq!(keys, vec![("https://attacker.example".to_string(), "/".to_string())]);
    // `_lumen_sw_register` took `'https://victim.example'` as the scope of the
    // document's own origin — the registry has no way to name another origin.
    let r = rt.eval("_lumen_sw_has_registration()").unwrap();
    assert_eq!(r, lumen_core::JsValue::Bool(true));
}

// ── SW-MSG-S3: страница → воркер ──────────────────────────────────────────────

/// Fetch provider serving the registration script to the page's `register()`
/// lifecycle fetch — the only network call this rig makes.
struct SwScriptFetch(&'static str);
impl lumen_core::ext::JsFetchProvider for SwScriptFetch {
    fn fetch_sync(
        &self,
        url: &str,
        _method: &str,
    ) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Ok(lumen_core::ext::JsFetchResult {
            status: 200,
            status_text: "OK".into(),
            // BUG-1742: register() enforces the JavaScript MIME type for
            // classic scripts too (SW §Update fetch hook), so the rig's
            // script response must carry one.
            headers: vec![("content-type".to_string(), "text/javascript".to_string())],
            body: self.0.as_bytes().to_vec(),
            url: url.to_string(),
        })
    }
}

/// SW-MODULE s4: a rig whose page fetch serves `script` for any URL and whose
/// SW isolates spawn into the returned store — `register()` now settles only
/// after the fetched script has been evaluated in the isolate.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_runtime_at(url: &str, script: &'static str) -> (V8JsRuntime, lumen_core::ext::SwWorkerStore) {
    let rt = V8JsRuntime::new().unwrap();
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), url, Some(provider), None, None, None, None, None,
        Some(Arc::new(MockCacheBackend::new())), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    (rt, store)
}

/// BUG-1742: records which requests went through the SW-script fetch path
/// (`fetch_bypassing_sw_with_headers`) versus the plain page fetch, so a test
/// can assert the `Service-Worker: script` header rides only on the main script.
type BypassCall = (String, Vec<(String, String)>);

struct HeaderRecordingFetch {
    bypass_calls: std::sync::Mutex<Vec<BypassCall>>,
    plain_calls: std::sync::Mutex<Vec<String>>,
}

impl HeaderRecordingFetch {
    fn new() -> Self {
        HeaderRecordingFetch {
            bypass_calls: std::sync::Mutex::new(Vec::new()),
            plain_calls: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl lumen_core::ext::JsFetchProvider for HeaderRecordingFetch {
    fn fetch_sync(
        &self,
        url: &str,
        _method: &str,
    ) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        self.plain_calls.lock().unwrap().push(url.to_string());
        Ok(lumen_core::ext::JsFetchResult {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("content-type".to_string(), "text/javascript".to_string())],
            body: b"self.onmessage = function() {};".to_vec(),
            url: url.to_string(),
        })
    }

    fn fetch_bypassing_sw_with_headers(
        &self,
        url: &str,
        _method: &str,
        headers: &[(&str, &str)],
    ) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        self.bypass_calls.lock().unwrap().push((
            url.to_string(),
            headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ));
        Ok(lumen_core::ext::JsFetchResult {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("content-type".to_string(), "text/javascript".to_string())],
            body: b"importScripts('/import.js'); self.onmessage = function() {};".to_vec(),
            url: url.to_string(),
        })
    }
}

/// BUG-1742: the registration script fetch sends the UA `Service-Worker: script`
/// header (bypassing the interceptor), while the imported script fetch does not —
/// WPT `service-worker-header.https.html`.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_register_sends_service_worker_script_header() {
    let recording = Arc::new(HeaderRecordingFetch::new());
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = recording.clone();
    let rt = V8JsRuntime::new().unwrap();
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(Arc::new(MockCacheBackend::new())), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "var _settled = false;
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function() { _settled = true; });",
    )
    .unwrap();
    assert!(sw_wait_flag(&rt, "_settled"), "register() never settled");

    let bypass = recording.bypass_calls.lock().unwrap();
    assert_eq!(bypass.len(), 1, "the main script must be fetched once with the header");
    assert_eq!(bypass[0].0, "https://example.com/sw.js");
    assert_eq!(
        bypass[0].1,
        vec![("service-worker".to_string(), "script".to_string())]
    );

    let plain = recording.plain_calls.lock().unwrap();
    assert!(
        plain.iter().any(|u| u == "https://example.com/import.js"),
        "the imported script must be fetched without the header, got {:?}",
        *plain
    );
}

/// Pump fetches, timers and the worker-message pump until `flag` turns true.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn sw_wait_flag(rt: &V8JsRuntime, flag: &str) -> bool {
    for _ in 0..150 {
        let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
        rt.pump_workers();
        std::thread::sleep(std::time::Duration::from_millis(20));
        if rt.eval(flag).unwrap() == lumen_core::JsValue::Bool(true) {
            return true;
        }
    }
    false
}

/// SW-MSG-S3: `ServiceWorker.postMessage` crosses threads and lands in the SW
/// isolate as an `ExtendableMessageEvent` carrying `data`, the SW `origin`,
/// and a `WindowClient` `source` — read back through a SW `fetch` response,
/// the channel the fetch-interception plumbing already provides.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_page_post_message_reaches_message_event() {
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let script = r#"
var _log = [];
self.addEventListener('message', function(e) {
  _log.push([e.data.n, e.origin, e.source.url, e.source.frameType,
             e instanceof ExtendableMessageEvent].join('|'));
});
self.addEventListener('fetch', function(e) {
  e.respondWith(new Response(_log.join(';')));
});
"#;
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "var reg = null;
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { reg = r; });",
    )
    .unwrap();
    // Drive the register lifecycle: two `setTimeout(0)` hops plus the script
    // fetch, whose promise settles only from the fetch pump, plus the
    // isolate's evaluation result delivered through `pump_workers`
    // (SW-MODULE s4).
    let mut activated = false;
    for _ in 0..100 {
        let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
        rt.pump_workers();
        std::thread::sleep(std::time::Duration::from_millis(20));
        if matches!(
            rt.eval("reg !== null && reg.active !== null && reg.active._scope === 'https://example.com/'").unwrap(),
            lumen_core::JsValue::Bool(true)
        ) {
            activated = true;
            break;
        }
    }
    assert!(
        activated,
        "registration never reached active"
    );
    // The SW execution thread spawns from a settled fetch callback — wait for
    // its handle to appear in the store.
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut tx = None;
    for _ in 0..100 {
        let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
        rt.pump_workers();
        if let Some(h) = store.lock().unwrap().get(&key) {
            tx = Some(h.tx.clone());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let tx = tx.expect("SW thread never activated");
    rt.eval(
        "reg.active.postMessage({n:1});
         reg.active.postMessage({n:2});
         reg.active.postMessage({n:3});",
    )
    .unwrap();
    // Messages cross threads — read the accumulated log back through a SW
    // fetch response, retrying until all three arrived.
    let line = "https://example.com|https://example.com/|top-level|true";
    let expected = format!("1|{line};2|{line};3|{line}");
    let mut body = String::new();
    for _ in 0..100 {
        let (rtx, rrx) = std::sync::mpsc::sync_channel(1);
        tx.send(lumen_core::ext::SwWorkerMessage::Fetch(lumen_core::ext::SwFetchRequest {
            url: "https://example.com/log".into(),
            method: "GET".into(),
            response_tx: rtx,
        }))
        .unwrap();
        if let Ok(Some(b)) = rrx.recv_timeout(std::time::Duration::from_secs(2)) {
            body = String::from_utf8(b).unwrap();
            if body == expected {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(body, expected);
}

/// A `postMessage` with no live worker behind the scope is a quiet no-op —
/// the page-side envelope is built, the native drops it, nothing throws.
#[test]
fn v8_sw_page_post_message_without_worker_is_silent_noop() {
    let be = Arc::new(MockCacheBackend::new());
    let rt = runtime_on_shared_cache("https://example.com/", &be, Some(Arc::default()));
    // SW-MODULE s4: capture the registration synchronously; the promise
    // settles only after an isolate evaluation this bare rig never runs.
    rt.eval(
        r#"
         navigator.serviceWorker.register('/sw.js', { scope: '/' });
         var reg = _sw_registrations['https://example.com/'];
         globalThis.iw = reg.installing;
         "#,
    )
    .unwrap();
    rt.eval(
        r#"
         globalThis.__threw = false;
          try { iw.postMessage({hello: 'world'}); }
          catch (e) { globalThis.__threw = true; }"#,
    )
    .unwrap();
    assert_eq!(rt.eval("__threw").unwrap(), lumen_core::JsValue::Bool(false));
}

/// Drive the page rig the way the S3 test does, plus the worker-message pump
/// that delivers SW→page traffic (`V8JsRuntime::pump_workers` — the shell
/// calls it on every tick; the test calls it explicitly).
fn sw_pump_round(rt: &V8JsRuntime) {
    let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
    rt.pump_workers();
}

/// SW-MSG-S4: the return channel — the SW answers a page message via
/// `e.source.postMessage`, the page gets a `message` event on
/// `navigator.serviceWorker` with the payload, the SW `origin`, and
/// `e.source === reg.active`.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_client_post_message_roundtrip() {
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.source) e.source.postMessage('pong:' + e.data);
});
"#;
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = null; window._reg = null;
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });
         navigator.serviceWorker.onmessage = function(e) {
           window._got = [e.data, e.origin,
                          String(navigator.serviceWorker.controller === window._reg.active)]
                          .join('|');
         };",
    )
    .unwrap();
    // The SW isolate spawns asynchronously after the lifecycle sets `active`
    // (script fetch + thread handle insertion), so `postMessage` must wait
    // for the store handle — earlier it is a quiet no-op (S3 semantics).
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    // SW-MODULE s4: the register() promise settles only after the isolate's
    // evaluation result is pumped back — wait for it before `_reg.active`.
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval("window._reg.active.postMessage('ping');").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s != "null" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "pong:ping|https://example.com|true");
}

/// SW-MSG-S4: messages the SW sends before a handler is attached stay in the
/// client message queue; `addEventListener('message')` alone does not open it
/// (the spec enables the queue only via `startMessages` / `onmessage`).
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_client_message_queue_waits_for_onmessage() {
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.source) {
    e.source.postMessage('m1');
    e.source.postMessage('m2');
  }
});
"#;
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._arr = [];
         navigator.serviceWorker.addEventListener('message', function(e) {
           window._arr.push(e.data);
         });
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    // Wait for the isolate, then send 'go'; the SW answers with m1/m2. The
    // listener was attached without `startMessages()`, so nothing may be
    // delivered even after the replies have landed in the queue.
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval("window._reg.active.postMessage('go');").unwrap();
    // Give the SW time to answer; the queue must still hold everything.
    let mut held = false;
    for _ in 0..50 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::Number(n)) = rt.eval("window._arr.length")
            && n == 0.0 {
            held = true;
            break;
        }
    }
    assert!(held, "queue delivered without an attached handler");
    // `addEventListener` did not open the queue — `startMessages()` does.
    rt.eval("navigator.serviceWorker.startMessages();").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("window._arr.join(',')")
            && s == "m1,m2" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "m1,m2");
}

/// SW-MSG-S5: a `MessageChannel` port transferred into the SW through
/// `ServiceWorker.postMessage(data, [port])` carries the conversation — the
/// WPT `resources/postmessage-worker.js` script verbatim: `{port}` sets it,
/// `{value}`/`done` messages come back acked on `port1`.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_message_port_ping_pong() {
    // https://github.com/web-platform-tests/wpt/blob/master/service-workers/
    // service-worker/resources/postmessage-worker.js — unchanged.
    let script = r"
var port;

// Exercise the 'onmessage' handler:
self.onmessage = function(e) {
  var message = e.data;
  if ('port' in message) {
    port = message.port;
  }
};

// And an event listener:
self.addEventListener('message', function(e) {
    var message = e.data;
    if ('value' in message) {
      port.postMessage('Acking value: ' + message.value);
    } else if ('done' in message) {
      port.postMessage('quit');
    }
  });
";
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = [];
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval(
        "var mc = new MessageChannel();
         mc.port1.onmessage = function(e) { window._got.push(e.data); };
         window._reg.active.postMessage({port: mc.port2}, [mc.port2]);
         window._reg.active.postMessage({value: 1});
         window._reg.active.postMessage({value: 2});
         window._reg.active.postMessage({done: true});",
    )
    .unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("window._got.join('|')")
            && s == "Acking value: 1|Acking value: 2|quit" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "Acking value: 1|Acking value: 2|quit");
}


/// SW-MSG-S5: the transferred port arrives on the event as a working
/// `MessagePort` — `e.ports` reified in transfer order, the object a
/// `MessagePort` instance, and a reply through it reaches the page endpoint.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_extendable_message_event_has_ports() {
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.ports && e.ports.length) {
    e.ports[0].postMessage([e.ports.length,
                            e.ports[0] instanceof MessagePort].join('|'));
  }
});
"#;
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = null;
         navigator.serviceWorker.addEventListener('message', function(e) {
           window._got = e.data;
         });
         navigator.serviceWorker.startMessages();
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval(
        "var mc = new MessageChannel();
         mc.port1.onmessage = function(e) { window._got = e.data; };
         window._reg.active.postMessage({hello: 1}, [mc.port2]);",
    )
    .unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s == "1|true" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "1|true");
}

/// SW-MSG-S6: `clients.matchAll({includeUncontrolled: true})` lists this
/// page as a `WindowClient` — url of this origin, `type: 'window'`,
/// `frameType: 'top-level'`. Parallel tests share the process-global hub,
/// so the count may include other pages; this page's record must be there.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_clients_match_all_lists_page() {
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.data === 'list') {
    self.clients.matchAll({ includeUncontrolled: true }).then(function(cls) {
      var mine = cls.filter(function(c) {
        return c.url.indexOf('https://example.com') === 0;
      });
      var c = mine[0];
      e.source.postMessage([cls.length,
                            mine.length > 0,
                            c && c.type, c && c.frameType].join('|'));
    });
  }
});
"#;
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = null;
         navigator.serviceWorker.addEventListener('message', function(e) {
           window._got = e.data;
         });
         navigator.serviceWorker.startMessages();
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval("window._reg.active.postMessage('list');").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s != "null" {
            got = s;
            break;
        }
    }
    let n: i64 = got.split('|').next().and_then(|p| p.parse().ok()).unwrap_or(0);
    assert!(n >= 1, "matchAll did not list this page: {got}");
    assert!(got.ends_with("|true|window|top-level"), "bad client shape: {got}");
}

/// SW-MSG-S6: `clients.get(id)` resolves the page behind `source.id` to a
/// `WindowClient` (a `Client` too); an unknown id resolves `undefined`.
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_clients_get_by_id() {
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.data === 'get') {
    self.clients.get(e.source.id).then(function(c) {
      var ok = c && c instanceof Client && c instanceof WindowClient
        && String(c.id) === String(e.source.id)
        && c.url.indexOf('https://example.com') === 0;
      self.clients.get(424242).then(function(unknown) {
        e.source.postMessage([String(ok), String(unknown === undefined)].join('|'));
      });
    });
  }
});
"#;
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = null;
         navigator.serviceWorker.addEventListener('message', function(e) {
           window._got = e.data;
         });
         navigator.serviceWorker.startMessages();
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    rt.eval("window._reg.active.postMessage('get');").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s != "null" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "true|true");
}

/// SW-MSG-S6: `clients.claim()` takes the page over — `matchAll()` without
/// `includeUncontrolled` goes from empty to listing the client, and the page
/// sees one more `controllerchange` (the activation one already fired).
#[test]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn v8_sw_clients_claim_sets_controller() {
    let script = r#"
self.addEventListener('message', function(e) {
  if (e.data === 'pre' || e.data === 'claim') {
    var act = e.data === 'claim';
    var p = act ? self.clients.claim() : Promise.resolve();
    p.then(function() {
      self.clients.matchAll().then(function(cls) {
        e.source.postMessage(e.data + ':' + cls.length);
      });
    });
  }
});
"#;
    let be = Arc::new(MockCacheBackend::new());
    let store: lumen_core::ext::SwWorkerStore = Arc::default();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(SwScriptFetch(script));
    rt.install_dom(
        make_doc(), "https://example.com/", Some(provider), None, None, None, None, None,
        Some(be), None, Some(Arc::clone(&store)), false, None,
    )
    .unwrap();
    rt.eval(
        "window._got = null; window._cc = 0;
         navigator.serviceWorker.addEventListener('message', function(e) {
           window._got = e.data;
         });
         navigator.serviceWorker.addEventListener('controllerchange', function() {
           window._cc++;
         });
         navigator.serviceWorker.startMessages();
         navigator.serviceWorker.register('/sw.js', { scope: '/' })
             .then(function(r) { window._reg = r; });",
    )
    .unwrap();
    let key = ("https://example.com".to_string(), "https://example.com/".to_string());
    let mut activated = false;
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if store.lock().unwrap().contains_key(&key) {
            activated = true;
            break;
        }
    }
    assert!(activated, "SW thread never activated");
    assert!(
        sw_wait_flag(&rt, "window._reg != null && window._reg.active != null"),
        "register() promise never settled"
    );
    // Before the claim the client is uncontrolled: `matchAll()` is empty.
    rt.eval("window._reg.active.postMessage('pre');").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s != "null" {
            got = s;
            break;
        }
    }
    assert_eq!(got, "pre:0");
    rt.eval("window._got = null; window._cc_before = window._cc;
             window._reg.active.postMessage('claim');").unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        sw_pump_round(&rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if let Ok(lumen_core::JsValue::String(s)) = rt.eval("String(window._got)")
            && s != "null" {
            got = s;
            break;
        }
    }
    // Parallel tests share the process-global hub: this page must be among
    // the claimed clients, extra same-origin pages are tolerated.
    let n: i64 = got.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0);
    assert!(got.starts_with("claim:") && n >= 1, "claim did not list this page: {got}");
    // The claim's control message fired one more `controllerchange` on the page.
    let fired = matches!(
        rt.eval("window._cc > window._cc_before"),
        Ok(lumen_core::JsValue::Bool(true))
    );
    assert!(fired, "claim() did not fire controllerchange");
    assert!(
        matches!(
            rt.eval("navigator.serviceWorker.controller === window._reg.active"),
            Ok(lumen_core::JsValue::Bool(true))
        ),
        "controller is not the active worker"
    );
}
