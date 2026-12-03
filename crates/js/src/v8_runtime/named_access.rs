//! Инициализация платформы V8 и именованный доступ окна (HTML LS §7.3.3).
//!
//! Выделено из `v8_runtime.rs` батчем SPLIT-JS7 без изменений поведения.
//! Здесь живёт единственный ограниченный по времени захват документа в
//! `crates/js` ([`lock_document_bounded`], BUG-794) — перехватчик глобальных
//! имён обязан отказываться, а не блокироваться.

use super::*;

// ── Platform initialization ───────────────────────────────────────────────────

/// Process-global V8 platform, initialized exactly once.
static V8_INIT: Once = Once::new();

/// Initialize the V8 platform for this process.
///
/// Safe to call multiple times — subsequent calls are no-ops. All code that
/// creates a `v8::Isolate` (including the smoke test in `v8_smoke.rs`) must
/// call this first so there is exactly one `initialize_platform` call.
pub fn ensure_v8_platform() {
    V8_INIT.call_once(|| {
        raise_timer_resolution();
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        apply_v8_profile_flag();
        apply_v8_test_gc_flag();
        apply_v8_flags_env();
        v8::V8::initialize();
    });
}

/// Asks the OS for a 1 ms timer tick (Windows only), because the JS thread's
/// platform-queue wake-up is a timed wait and Windows rounds every sub-tick
/// timeout up to the system tick.
///
/// BUG-1752 gave the JS thread a `recv_timeout(1 ms)` to drain V8's foreground
/// task queue ([`super::thread::v8_thread_main`]). On Windows that wait is not
/// 1 ms: with the default 15.6 ms tick it parks the thread for ~15 ms, so every
/// `await WebAssembly.compile(...)` round trip cost 15 ms instead of 1 ms. A
/// generated wasm spec file makes a few hundred of them, which is what pushed
/// the ten biggest `wasm/core` tests past wptrunner's 10 s ceiling with 6500 of
/// their 6501 subtests already passing (WASM-V8-NATIVE-S1).
///
/// Browsers raise the tick for exactly this reason. Since Windows 10 2004 the
/// request is per-process, so it does not slow the rest of the system down, and
/// it is deliberately never released: the runtime lives as long as the browser
/// and the JS thread keeps waiting on this timer for the whole session. The
/// proper long-term replacement is a custom `v8::Platform` that hands tasks to
/// this thread and wakes it through a channel instead of a timed poll — then
/// the resolution request can go away.
#[cfg(target_os = "windows")]
fn raise_timer_resolution() {
    #[link(name = "winmm")]
    unsafe extern "system" {
        /// `MMRESULT timeBeginPeriod(UINT uPeriod)` — winmm, no pointer
        /// arguments and no failure mode this code has to act on.
        fn timeBeginPeriod(period: u32) -> u32;
    }
    // SAFETY: the call takes an integer, has no lifetime or aliasing
    // requirements, is process-wide and idempotent; `1` is a documented valid
    // period. Called once from the platform `Once`.
    unsafe {
        timeBeginPeriod(1);
    }
}

/// No-op outside Windows: the platform wait there is already sub-millisecond.
#[cfg(not(target_os = "windows"))]
fn raise_timer_resolution() {}

/// Turns on V8's own `--prof` sampler when `LUMEN_V8_PROFILE` is set (THREAD-3
/// срез 4, BUG-1034). `rusty_v8` binds no `CpuProfiler::Start/StopProfiling` —
/// only `CollectSample`/`UseDetailedSourcePositionsForProfiling` — so this flag
/// pass-through is the only way to get V8-level (JIT-code-aware) sampling
/// without forking the vendored `v8` crate; a native stack sampler (`cdb`,
/// `docs/how-to-work/perf-method.md`) cannot decode JIT-compiled JS at all, only its own
/// entry trampoline. Flags must be set before `v8::V8::initialize()` — setting
/// them after is a documented no-op. The log path is fixed to `v8.log` in the
/// process's current directory unless `LUMEN_V8_PROFILE` names a path itself;
/// there is no `%pid`/timestamp templating here, so two overlapping runs from
/// the same directory clobber each other's log — acceptable for a manual
/// single-hang investigation, not for automation.
fn apply_v8_profile_flag() {
    if let Ok(value) = std::env::var("LUMEN_V8_PROFILE") {
        let logfile = if value.is_empty() || value == "1" {
            "v8.log"
        } else {
            value.as_str()
        };
        v8::V8::set_flags_from_string(&format!("--prof --logfile={logfile}"));
    }
    apply_v8_trace_gc_flag();
}

/// Turns on V8's `--trace-gc` when `LUMEN_V8_TRACE_GC` is set (THREAD-3
/// slice 8, BUG-1034) — same env-flag-before-`initialize()` mechanism as
/// [`apply_v8_profile_flag`], used to rule the GC in or out as the cause of a
/// script-execution hang: a continuous GC cycle prints repeatedly here where
/// a one-off collection prints once and stops.
fn apply_v8_trace_gc_flag() {
    if std::env::var("LUMEN_V8_TRACE_GC").is_ok() {
        v8::V8::set_flags_from_string("--trace-gc");
    }
}

/// Turns on V8's `--expose-gc` for `cargo test` builds only (GAP-P3GCJSDOM
/// срез 2, docs/tasks/ph3-gc-js-dom.md). `Isolate::request_garbage_collection_
/// for_testing` (used by [`super::V8JsRuntime::force_gc_for_testing`]) is only
/// valid once this flag is set; a live page must never get a `gc()` global,
/// so the flag is gated on `cfg!(test)` rather than an env var a real run
/// could set by accident.
fn apply_v8_test_gc_flag() {
    if cfg!(test) {
        v8::V8::set_flags_from_string("--expose-gc");
    }
}

/// Pass-through for arbitrary V8 flags via `LUMEN_V8_FLAGS` (BUG-1826
/// diagnostics: `--trace-opt`/`--trace-deopt`/`--trace-gc` on a live hang).
/// Flags must be set before `v8::V8::initialize()` — same constraint as the
/// profile/GC flags above.
fn apply_v8_flags_env() {
    if let Ok(flags) = std::env::var("LUMEN_V8_FLAGS")
        && !flags.trim().is_empty()
    {
        v8::V8::set_flags_from_string(&flags);
    }
}

// ── Window named properties (HTML LS §7.3.3) ──────────────────────────────────

/// Per-document state the Window named-property interceptor resolves names
/// against (BUG-384, BUG-1694).
struct NamedAccessState {
    /// Document the interceptor resolves names against — the document of the
    /// page currently installed in this isolate. Written by every
    /// [`V8JsRuntime::install_dom`] from inside its JS-thread job, so it always
    /// points at the right document. Worker isolates never call `install_dom`
    /// and the whole mechanism stays inert there.
    doc: Arc<Mutex<lumen_dom::Document>>,
    /// DOM-mutation tracker sharing the runtime's [`DomTouched`] — its
    /// `epoch` is the invalidation key for `index` (BUG-1694).
    touched: Arc<Mutex<DomTouched>>,
    /// `touched.epoch` the `index` was built at; differs from the live epoch
    /// means the index is stale and gets rebuilt on the next lookup.
    index_epoch: u64,
    /// BUG-1694: `id`/`name` → `NodeId` of the first match in tree order.
    /// The lookup this replaces was a full tree walk *per name*, and V8's
    /// global-object [[Set]]/query path fires the interceptor on every
    /// absent-name access — the shim's own window→globalThis copy loop alone
    /// issues ~255 stores during `install_dom`, each of which used to walk
    /// all ~17k nodes (~1.2 s on the BUG-1694 document). One index build per
    /// DOM-mutation epoch answers every name in O(1); every mutation
    /// primitive (`setAttribute`, child-list edits, unattributed touches)
    /// bumps `epoch`, so a stale index can never outlive the mutation that
    /// would have changed the answer.
    index: std::collections::HashMap<String, u32>,
}

thread_local! {
    static NAMED_ACCESS: std::cell::RefCell<Option<NamedAccessState>> =
        const { std::cell::RefCell::new(None) };
    /// Re-entrancy guard for the interceptor. Building the returned element
    /// wrapper calls back into JS (`_lumen_make_element`), and any global miss
    /// inside that call — including the lookup of `_lumen_make_element` itself
    /// before the shim has been evaluated — would re-enter the interceptor.
    static NAMED_ACCESS_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Publish `doc`/`touched` as the state the Window named-property interceptor
/// resolves against (BUG-384). Must be called on the JS thread — the slot is
/// thread-local, matching the isolate's single-thread ownership. A fresh
/// state also drops the name index, so a new document never inherits the
/// previous page's answers.
pub(super) fn set_named_access_document(
    doc: &Arc<Mutex<lumen_dom::Document>>,
    touched: &Arc<Mutex<DomTouched>>,
) {
    NAMED_ACCESS.with(|slot| {
        *slot.borrow_mut() = Some(NamedAccessState {
            doc: Arc::clone(doc),
            touched: Arc::clone(touched),
            index_epoch: u64::MAX,
            index: std::collections::HashMap::new(),
        })
    });
}

/// One pre-order pass over the document collecting every supported
/// named-property key (`id` on any element, `name` on
/// `img`/`form`/`iframe`/`embed`/`object`) → first matching `NodeId`, the
/// same answer [`find_first_matching`] gave per name: tree order, first
/// claim wins, children only (no shadow-root descent — same walk as before).
fn build_named_access_index(doc: &lumen_dom::Document) -> std::collections::HashMap<String, u32> {
    let mut index = std::collections::HashMap::new();
    let mut stack = vec![doc.root()];
    while let Some(nid) = stack.pop() {
        let node = doc.get(nid);
        if let Some(tag) = node.element_name() {
            let raw = nid.index() as u32;
            if let Some(id) = node.get_attr("id") {
                index.entry(id.to_string()).or_insert(raw);
            }
            if matches!(
                tag.local.as_str(),
                "img" | "form" | "iframe" | "embed" | "object"
            ) && let Some(name) = node.get_attr("name")
            {
                index.entry(name.to_string()).or_insert(raw);
            }
        }
        // Pre-order with children in document order: push them reversed.
        for &child in node.children.iter().rev() {
            stack.push(child);
        }
    }
    index
}

/// How long a named-property lookup waits for the document lock before giving
/// up (BUG-794). Sized against the contention it exists for: the window `load`
/// event is dispatched through the engine thread (ADR-023), so it runs
/// *concurrently* with the UI thread's own post-load pass over the document,
/// which was measured holding the lock for 3.9 ms — a plain `try_lock` loses
/// that race outright and every name in a `load` handler becomes a
/// `ReferenceError`. The budget is generous against that and still bounded, so
/// the case the `try_lock` was there for — this very thread already holding the
/// lock — costs latency instead of deadlocking.
pub(super) const NAMED_ACCESS_LOCK_BUDGET: std::time::Duration = std::time::Duration::from_millis(20);

/// Poll interval inside [`NAMED_ACCESS_LOCK_BUDGET`]. Sleeping rather than
/// spinning: the holder is another OS thread doing layout-sized work, so
/// burning this thread's quantum only makes it slower to release.
const NAMED_ACCESS_LOCK_POLL: std::time::Duration = std::time::Duration::from_micros(100);

/// Take the document lock for a named-property lookup, waiting at most
/// [`NAMED_ACCESS_LOCK_BUDGET`] and declining rather than blocking forever.
///
/// `None` means "this name is not a named property of the document" — the only
/// answer an interceptor that cannot look the name up is allowed to give, and
/// the pre-BUG-384 behaviour. A poisoned lock declines for the same reason.
pub(super) fn lock_document_bounded(
    doc: &Arc<Mutex<lumen_dom::Document>>,
) -> Option<std::sync::MutexGuard<'_, lumen_dom::Document>> {
    let deadline = std::time::Instant::now() + NAMED_ACCESS_LOCK_BUDGET;
    loop {
        match doc.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(_)) => return None,
            Err(std::sync::TryLockError::WouldBlock) => {
                if std::time::Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(NAMED_ACCESS_LOCK_POLL);
            }
        }
    }
}

/// Resolve `name` against the current document's supported property names
/// (HTML LS §7.3.3): any element whose `id` is `name`, plus `img`/`form`/
/// `iframe`/`embed`/`object` whose `name` attribute is `name`. Returns the
/// first match in tree order as its `NodeId` index, or `None` when the name is
/// not a named property of this document.
///
/// Three deliberate simplifications against the spec, all in the direction of
/// "resolve to something useful instead of throwing `ReferenceError`":
/// several matches yield the first one rather than an `HTMLCollection`; a
/// matching `iframe` yields the element rather than its `contentWindow`; and
/// the lookup is a tree walk per miss rather than a maintained name index.
///
/// Takes the lock through [`lock_document_bounded`] rather than `lock()`: the
/// interceptor fires on *any* global-name miss, including one made by JS that a
/// native called while holding the document lock, and a blocking lock there
/// would deadlock the JS thread against itself.
fn named_access_lookup(name: &str) -> Option<u32> {
    if name.is_empty() {
        return None;
    }
    NAMED_ACCESS.with(|slot| {
        let mut state = slot.borrow_mut();
        let state = state.as_mut()?;
        // BUG-1694: rebuild the name index when the DOM mutation epoch moved.
        // A poisoned tracker declines the lookup entirely — same answer the
        // document lock gives below.
        let epoch = state.touched.lock().ok()?.epoch;
        if epoch != state.index_epoch {
            let doc = Arc::clone(&state.doc);
            let doc = lock_document_bounded(&doc)?;
            state.index = build_named_access_index(&doc);
            state.index_epoch = epoch;
        }
        state.index.get(name).copied()
    })
}

/// Build the JS wrapper for node `nid` by calling the shim's own
/// `_lumen_make_element`, so a named-access hit yields the very same object
/// identity `document.getElementById` would (the shim caches wrappers per node).
///
/// Returns `None` — leaving the name unresolved — when the shim has not been
/// evaluated yet or the call throws; an exception is swallowed rather than left
/// pending, because "this name is not a named property" is the only answer an
/// interceptor that declines to intercept is allowed to give.
fn named_access_wrapper<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    nid: u32,
) -> Option<v8::Local<'s, v8::Value>> {
    let ctx = scope.get_current_context();
    let global = crate::internal_globals::holder_for(scope, ctx, "_lumen_make_element");
    let key = v8::String::new(scope, "_lumen_make_element")?;
    let factory = v8::Local::<v8::Function>::try_from(global.get(scope, key.into())?).ok()?;
    let arg = v8::Integer::new_from_unsigned(scope, nid).into();
    v8::tc_scope!(tc, scope);
    let wrapper = factory.call(tc, global.into(), &[arg]);
    if tc.has_caught() { None } else { wrapper }
}

/// Global-object template carrying the Window named-properties interceptor
/// (HTML LS §7.3.3, BUG-384) — the object `v8::Context::new` builds the
/// context's global from.
///
/// `NON_MASKING` is what makes the resolution order right without any bookkeeping
/// on our side: V8 consults the interceptor **only** for names that resolve
/// nowhere else, so real `Window` properties and the page's own `var`/`function`
/// declarations keep winning, and a named element is reached only where the
/// alternative was a `ReferenceError`. `ONLY_INTERCEPT_STRINGS` keeps symbol
/// lookups (`Symbol.toStringTag`, `Symbol.unscopables`, …) off the path entirely.
///
/// The interceptor is installed at context-creation time, long before any
/// document exists; [`named_access_lookup`] answers `None` until an
/// `install_dom` publishes one, so the mechanism is inert rather than absent in
/// that window.
pub(super) fn window_named_properties_template<'s>(
    scope: &v8::PinScope<'s, '_, ()>,
) -> v8::Local<'s, v8::ObjectTemplate> {
    // Getter — resolves the name to an element wrapper, or declines.
    let getter = |scope: &mut v8::PinScope,
                  key: v8::Local<v8::Name>,
                  _args: v8::PropertyCallbackArguments,
                  mut rv: v8::ReturnValue<v8::Value>| {
        if NAMED_ACCESS_BUSY.with(std::cell::Cell::get) {
            return v8::Intercepted::kNo;
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(key) else {
            return v8::Intercepted::kNo;
        };
        let Some(nid) = named_access_lookup(&key_str.to_rust_string_lossy(scope)) else {
            return v8::Intercepted::kNo;
        };
        NAMED_ACCESS_BUSY.with(|busy| busy.set(true));
        let wrapper = named_access_wrapper(scope, nid);
        NAMED_ACCESS_BUSY.with(|busy| busy.set(false));
        match wrapper {
            Some(value) => {
                rv.set(value);
                v8::Intercepted::kYes
            }
            None => v8::Intercepted::kNo,
        }
    };
    // Query — the `'x' in window` / `hasOwnProperty` half. Without it V8 would
    // fall back to calling the getter (building a wrapper object just to throw
    // it away) for every existence check.
    let query = |scope: &mut v8::PinScope,
                 key: v8::Local<v8::Name>,
                 _args: v8::PropertyCallbackArguments,
                 mut rv: v8::ReturnValue<v8::Integer>| {
        if NAMED_ACCESS_BUSY.with(std::cell::Cell::get) {
            return v8::Intercepted::kNo;
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(key) else {
            return v8::Intercepted::kNo;
        };
        if named_access_lookup(&key_str.to_rust_string_lossy(scope)).is_none() {
            return v8::Intercepted::kNo;
        }
        // WebIDL §3.9 named properties on a global: writable, enumerable and
        // configurable (`[LegacyUnenumerableNamedProperties]` applies to
        // `Document`, not to `Window`) — `PropertyAttribute::NONE`.
        rv.set_int32(v8::PropertyAttribute::NONE.as_u32() as i32);
        v8::Intercepted::kYes
    };
    let template = v8::ObjectTemplate::new(scope);
    template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(getter)
            .query(query)
            .flags(
                v8::PropertyHandlerFlags::NON_MASKING
                    | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
            ),
    );
    template.set_indexed_property_handler(window_indexed_properties_handler());
    template
}

/// `window`'s indexed `[[DefineOwnProperty]]` has no indexed property setter
/// per WebIDL — per spec that means EVERY array-index define/assign fails,
/// even one landing on a currently-supported index (`window[0] = "foo"` must
/// throw just as hard as `window[999999] = "foo"` when index 0 really is a
/// live nested browsing context — the getter is read-only). So this handler
/// intercepts unconditionally, with one carve-out: [`indexed_define_trusted`]
/// lets the *engine's own* setup code — `_lumen_frame_install_index`
/// (`frame_bridge.rs`) installing the `window[i]`/`window[name]` getters that
/// implement this same interface's indexed *property getter* — through, via
/// a plain JS flag it raises only around its own `Object.defineProperty`
/// calls. Anything page script does through the same trap still gets the
/// spec's "no indexed setter → always false" answer.
fn indexed_define_trusted(scope: &mut v8::PinScope) -> bool {
    let ctx = scope.get_current_context();
    let global = crate::internal_globals::holder_for(scope, ctx, "_lumen_indexed_define_trusted");
    let Some(key) = v8::String::new(scope, "_lumen_indexed_define_trusted") else {
        return false;
    };
    global
        .get(scope, key.into())
        .is_some_and(|v| v.boolean_value(scope))
}

/// Indexed-property handler for `window` (HTML LS §7.3.3, BUG-589). No
/// indexed property getter here claims an index is "supported" either
/// (`window[i]`'s real getter is a plain per-index accessor property
/// `_lumen_frame_install_index` installs, not this native interceptor) — so
/// leaving `getter`/`query` unset here is correct: V8 falls through to the
/// ordinary own-property lookup, which finds that accessor when one was
/// installed and answers `undefined`/`false` otherwise, exactly the pre-
/// existing behaviour for indices nothing ever wrote.
/// Indexed-property getter for `window` (HTML LS §7.3.3): `window[i]`/
/// `frames[i]` — i-й дочерний navigable. Свой пер-индексный акцессор ставит
/// `_lumen_frame_install_index` только после загрузки под-документа, а spec
/// отвечает WindowProxy уже в тике вставки iframe (execution-timing/083-084) —
/// поэтому чтение уходит в `_lumen_frame_window_at`, который резолвит idx по
/// DOM-порядку и лениво собирает about:blank-фасад. `undefined`/нет функции —
/// `kNo`, дальше обычный поиск по own-свойствам (установленный акцессор).
fn frame_window_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
) -> Option<v8::Local<'s, v8::Value>> {
    let ctx = scope.get_current_context();
    let global = crate::internal_globals::holder_for(scope, ctx, "_lumen_frame_window_at");
    let key = v8::String::new(scope, "_lumen_frame_window_at")?;
    let factory = v8::Local::<v8::Function>::try_from(global.get(scope, key.into())?).ok()?;
    let arg = v8::Integer::new_from_unsigned(scope, index).into();
    v8::tc_scope!(tc, scope);
    let value = factory.call(tc, global.into(), &[arg]);
    if tc.has_caught() {
        return None;
    }
    let value = value?;
    if value.is_undefined() || value.is_null() {
        None
    } else {
        Some(value)
    }
}

fn window_indexed_properties_handler<'s>() -> v8::IndexedPropertyHandlerConfiguration<'s> {
    let indexed_getter = |scope: &mut v8::PinScope,
                          index: u32,
                          _args: v8::PropertyCallbackArguments,
                          mut rv: v8::ReturnValue<v8::Value>| {
        // Реэнтранси: сборка фасада может читать window — вложенный заход в
        // тот же интерцептор отклоняем, как named-ветка выше.
        if NAMED_ACCESS_BUSY.with(std::cell::Cell::get) {
            return v8::Intercepted::kNo;
        }
        NAMED_ACCESS_BUSY.with(|busy| busy.set(true));
        let value = frame_window_at(scope, index);
        NAMED_ACCESS_BUSY.with(|busy| busy.set(false));
        match value {
            Some(v) => {
                rv.set(v);
                v8::Intercepted::kYes
            }
            None => v8::Intercepted::kNo,
        }
    };
    let definer = |scope: &mut v8::PinScope,
                   _index: u32,
                   _desc: &v8::PropertyDescriptor,
                   _args: v8::PropertyCallbackArguments,
                   mut rv: v8::ReturnValue<()>| {
        if indexed_define_trusted(scope) {
            return v8::Intercepted::kNo;
        }
        rv.set_bool(false);
        v8::Intercepted::kYes
    };
    let setter = |scope: &mut v8::PinScope,
                  _index: u32,
                  _value: v8::Local<v8::Value>,
                  _args: v8::PropertyCallbackArguments,
                  mut rv: v8::ReturnValue<()>| {
        if indexed_define_trusted(scope) {
            return v8::Intercepted::kNo;
        }
        rv.set_bool(false);
        v8::Intercepted::kYes
    };
    v8::IndexedPropertyHandlerConfiguration::new()
        .getter(indexed_getter)
        .definer(definer)
        .setter(setter)
}
