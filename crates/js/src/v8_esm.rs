//! ES module loader for the V8 backend — `<script type=module>` (HTML LS §8.1.3).
//!
//! V8 port of the rquickjs ESM stack in [`crate::esm`] (Ph3 V8 migration S12b-23,
//! closes BUG-350). The two loaders differ in *plumbing*, not in policy:
//!
//! * rquickjs takes a `Resolver`/`Loader` pair by value (`Runtime::set_loader`),
//!   so `QuickJsRuntime` shares its registries with them through `Arc<Mutex<…>>`.
//! * V8's `ResolveModuleCallback` is a captureless `extern "C" fn` — it can only
//!   reach embedder state through a `thread_local!`. Since the isolate lives on
//!   one dedicated thread ([`crate::v8_runtime`]), a thread-local registry is
//!   exactly as scoped as the QuickJS one: per runtime, per thread.
//!
//! Specifier resolution is *shared* code — both loaders call
//! [`crate::esm::resolve_specifier_with`], so import maps, relative-URL joining
//! and the virtual `lumen://inline-N` base behave identically on both engines.
//!
//! What V8 does natively that the QuickJS path emulates:
//!
//! * **Import attributes** (`import … with { type: 'json' }`, TC39 Stage 3) are
//!   parsed by V8 and handed to the resolve callback as a `FixedArray`, so the
//!   Phase 0 source-stripping preprocessor ([`crate::import_attributes`]) is not
//!   used here — the attribute is read straight off the import request.
//! * **Dynamic `import()`** is wired through the isolate's
//!   `HostImportModuleDynamicallyCallback` instead of being driven by the
//!   loader trait.
//!
//! `import.meta` keeps using the shared source-level preprocessor
//! ([`crate::import_meta`]): its `.url` / `.resolve()` / `.env` shape is Lumen
//! policy rather than an engine capability, and reusing the transformer keeps
//! the two engines byte-identical on that surface.

use crate::esm::{resolve_module_specifier, resolve_specifier_with, ImportMap};
use lumen_core::ext::JsFetchProvider;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// ── Thread-local registry ─────────────────────────────────────────────────────

/// Module state owned by the JS thread that runs the isolate.
///
/// Mirrors the `module_registry` / `module_page_url` / `module_import_map`
/// fields of [`crate::QuickJsRuntime`], minus the `Arc<Mutex<…>>` wrappers: the
/// V8 resolve callback is captureless and can only read a `thread_local!`.
#[derive(Default)]
struct EsmState {
    /// Resolved specifier → module source, populated by [`register_source`].
    sources: HashMap<String, String>,
    /// Resolved specifier → compiled module, so a diamond import graph
    /// instantiates each module exactly once (ESM module-map semantics).
    modules: HashMap<String, v8::Global<v8::Module>>,
    /// `Module::get_identity_hash()` → resolved specifier, so the resolve
    /// callback can use the *referrer's* specifier as the base URL for
    /// relative imports.
    specifier_by_hash: HashMap<i32, String>,
    /// `Module::get_identity_hash()` → `import.meta.url` (differs from the
    /// specifier for inline modules, whose URL is the page's).
    meta_url_by_hash: HashMap<i32, String>,
    /// Page URL — fallback base for relative imports from inline modules.
    page_url: String,
    /// Import map (HTML LS §8.1.6.2) for bare specifiers.
    import_map: ImportMap,
    /// Counter behind the virtual `lumen://inline-N` specifiers.
    inline_seq: usize,
    /// Сетевой мост загрузчика: по нему добирается исходник модуля, которого
    /// нет в `sources` (HTML LS §8.1.3.1 «fetch a single module script»).
    /// Без него загрузчик обслуживал только заранее зарегистрированные
    /// исходники, и `import('./chunk.js')` у любого code-split приложения
    /// падал «module not found».
    fetcher: Option<Arc<dyn JsFetchProvider>>,
    /// Спецификаторы, за которыми уже ходили в сеть и получили отказ.
    /// Повторная попытка на каждый импорт означала бы новый синхронный
    /// сетевой поход на том же JS-потоке при каждом обращении.
    failed: HashMap<String, String>,
    /// SW-MODULE: dynamic `import()` запрещён — изолят сервис-воркера
    /// обязателен отклонять его (SW §Run Service Worker). Ставится только
    /// в SW-потоке перед исполнением модульного скрипта.
    deny_dynamic_import: bool,
    /// SW-MODULE s5: fetch модуля в SW-изолятe идёт в обход SW-перехватчика,
    /// иначе статический `import` из самого изолята уходит в его собственный
    /// fetch-обработчик и изолят блокируется сам на себе (тред занят
    /// `eval_module_at`, сообщения не читает).
    bypass_intercept: bool,
}

thread_local! {
    /// Per-JS-thread module registry. Dropping `v8::Global` handles after the
    /// isolate is disposed is a no-op (`Global::drop` checks isolate liveness),
    /// so thread-local teardown order is safe.
    static ESM: RefCell<EsmState> = RefCell::new(EsmState::default());
}

/// Run `f` against the thread-local module state.
///
/// The borrow must never span a call back into V8 (a resolve callback re-enters
/// these helpers), so every caller keeps it to a single map operation.
fn with_state<R>(f: impl FnOnce(&mut EsmState) -> R) -> R {
    ESM.with(|s| f(&mut s.borrow_mut()))
}

/// Set the page URL used as the base for relative imports from inline modules.
///
/// Called from `install_dom` on the JS thread, mirroring the write to
/// `QuickJsRuntime::module_page_url`.
pub(crate) fn set_page_url(url: &str) {
    with_state(|s| s.page_url = url.to_owned());
}

/// Install the import map (HTML LS §8.1.6.2) used for bare specifiers.
pub(crate) fn set_import_map(map: ImportMap) {
    with_state(|s| s.import_map = map);
}

/// Подключить сетевой мост, которым загрузчик добирает модули по URL.
///
/// Ставится там же, где [`set_page_url`] — на JS-потоке при установке DOM,
/// потому что реестр модулей thread-local (резолв-колбэк V8 бескаптурный).
pub(crate) fn set_fetch_provider(provider: Option<Arc<dyn JsFetchProvider>>) {
    with_state(|s| s.fetcher = provider);
}

/// SW-MODULE: включить/выключить отказ динамического `import()` (SW-изолят).
pub(crate) fn set_dynamic_import_denied(denied: bool) {
    with_state(|s| s.deny_dynamic_import = denied);
}

/// SW-MODULE s5: fetch модулей этого рантайма идёт в обход SW-перехватчика.
pub(crate) fn set_fetch_bypasses_sw(bypass: bool) {
    with_state(|s| s.bypass_intercept = bypass);
}

/// Прочитать модуль с диска по `file://`-спецификатору.
///
/// Windows-нюанс тот же, что у остальных путей движка: у `file:///D:/x.js`
/// после схемы стоит лишний `/` перед буквой диска.
fn read_file_module(specifier: &str) -> Result<String, String> {
    let rest = specifier.trim_start_matches("file://");
    let path = rest.strip_prefix('/').filter(|p| {
        // `/D:/x` — путь с буквой диска; `/home/x` — обычный абсолютный путь.
        p.as_bytes().get(1) == Some(&b':')
    }).unwrap_or(rest);
    std::fs::read_to_string(path)
        .map_err(|e| format!("module '{specifier}': {e}"))
}

/// Забрать исходник модуля из сети синхронно.
///
/// Синхронно — потому что резолв-колбэк V8 обязан вернуть модуль немедленно;
/// это тот же компромисс, что у всего остального моста `JsFetchProvider`
/// (XHR/`fetch` из шима тоже блокируют JS-поток).
///
/// Пускаем только абсолютные `http(s)`-спецификаторы: `lumen://inline-N` и
/// голые имена, не покрытые import-map, сетью не разрешаются — для них
/// «не найден» остаётся честным ответом, а не превращается в поход на
/// несуществующий хост.
fn fetch_module_source(specifier: &str) -> Result<String, String> {
    let is_http = is_http_specifier(specifier);
    if !is_http {
        // `file://` — только со страницы, которая сама открыта по `file://`:
        // страница из сети не имеет права дотянуться до диска через импорт.
        if specifier.starts_with("file://") && with_state(|s| s.page_url.starts_with("file://")) {
            return read_file_module(specifier);
        }
        return Err(format!("module '{specifier}' not found"));
    }
    if let Some(err) = with_state(|s| s.failed.get(specifier).cloned()) {
        return Err(err);
    }
    let provider = with_state(|s| s.fetcher.clone());
    let Some(provider) = provider else {
        return Err(format!("module '{specifier}' not found (no fetch provider)"));
    };
    // PERF-JS-PROF: синхронный сетевой промах резолв-колбэка — идёт мимо
    // js.module_eval (инстанцирование вне его скоупа).
    let _fetch_prof = lumen_core::profile::scope("js.module_fetch");
    match fetch_over_network(&provider, specifier) {
        Ok(text) => Ok(text),
        Err(msg) => {
            with_state(|s| s.failed.insert(specifier.to_owned(), msg.clone()));
            Err(msg)
        }
    }
}

/// `true` для спецификатора, который разрешается сетью.
fn is_http_specifier(specifier: &str) -> bool {
    specifier.starts_with("http://") || specifier.starts_with("https://")
}

/// Один сетевой поход за исходником модуля.
///
/// Не трогает thread-local реестр — поэтому вызывается и с JS-потока, и с
/// воркеров [`fetch_batch`]: `ESM` живёт только на потоке изолята, и попытка
/// прочитать его с воркера дала бы ЧУЖОЕ (пустое) состояние, а не общее.
fn fetch_over_network(
    provider: &Arc<dyn JsFetchProvider>,
    specifier: &str,
) -> Result<String, String> {
    let mut fetch_span = lumen_core::trace::span(format!("module {specifier}"), "net");
    let started = std::time::Instant::now();
    // BUG-1116: a `<link rel=modulepreload>` hint has usually fetched this
    // very module already (the shell warms it as soon as the preload scanner
    // sees the tag) — take those bytes instead of a second GET.
    let fetched = match provider.fetch_preloaded(specifier) {
        Some(res) => Ok(res),
        // SW-изолят: в обход перехватчика — импорт не должен доставаться
        // собственному fetch-обработчику воркера (взаимная блокировка).
        None if with_state(|s| s.bypass_intercept) => {
            provider.fetch_bypassing_sw(specifier, "GET")
        }
        None => provider.fetch_sync(specifier, "GET"),
    };
    let outcome = match fetched {
        Ok(res) if (200..300).contains(&res.status) => {
            fetch_span.set_bytes(res.body.len());
            Ok(String::from_utf8_lossy(&res.body).into_owned())
        }
        Ok(res) => Err(format!(
            "module '{specifier}': HTTP {} {}",
            res.status, res.status_text
        )),
        Err(e) => Err(format!("module '{specifier}': {e}")),
    };
    if esm_trace_enabled() {
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let verdict = match &outcome {
            Ok(text) => format!("{} байт", text.len()),
            Err(msg) => msg.clone(),
        };
        eprintln!("[esm] {ms:.0} мс {specifier} — {verdict}");
    }
    outcome
}

/// `true`, если включена трассировка загрузчика модулей (`LUMEN_ESM_TRACE=1`):
/// строка на stderr на каждый сетевой поход за модулем — сколько их и по
/// сколько миллисекунд. Перепись графа модулей живой страницы делается только
/// так: headless-режимы дампа остаются без `JsFetchProvider`, и модуль по
/// сети там не грузится вовсе.
fn esm_trace_enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LUMEN_ESM_TRACE").is_ok_and(|v| v == "1"))
}

/// `true`, если параллельный предзабор графа модулей отключён
/// (`LUMEN_NO_ESM_PREFETCH=1`) — рычаг отката к прежнему поведению, когда
/// каждый `import` ходил в сеть по очереди из резолв-колбэка. Плечо A/B:
/// одно и то же плечо и по числу походов, и по времени сборки страницы.
fn esm_prefetch_disabled() -> bool {
    use std::sync::OnceLock;
    static DISABLED: OnceLock<bool> = OnceLock::new();
    *DISABLED.get_or_init(|| std::env::var("LUMEN_NO_ESM_PREFETCH").is_ok_and(|v| v == "1"))
}

/// Максимум одновременных сетевых походов за модулями одного графа.
///
/// Столько же, сколько `MAX_PARALLEL_FETCHES` у загрузчика подресурсов оболочки
/// (`shell::parallel_map`): работа I/O-bound, потоки спят на сокете, а верхняя
/// граница держится около браузерного лимита соединений на хост.
const PREFETCH_PARALLELISM: usize = 8;

/// Забрать исходники нескольких модулей одним параллельным заходом.
///
/// Результат `i` соответствует `specifiers[i]`. Реестр не трогается: вызывающий
/// (JS-поток) сам разложит успехи в `sources`, а отказы в `failed`.
fn fetch_batch(specifiers: &[String]) -> Vec<Result<String, String>> {
    let provider = with_state(|s| s.fetcher.clone());
    let Some(provider) = provider else {
        return specifiers
            .iter()
            .map(|sp| Err(format!("module '{sp}' not found (no fetch provider)")))
            .collect();
    };
    if specifiers.len() == 1 {
        return vec![fetch_over_network(&provider, &specifiers[0])];
    }

    let mut results: Vec<Option<Result<String, String>>> =
        (0..specifiers.len()).map(|_| None).collect();
    let workers = PREFETCH_PARALLELISM.min(specifiers.len());
    let next = AtomicUsize::new(0);
    let (next_ref, provider_ref) = (&next, &provider);

    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(move || {
                    let mut part = Vec::new();
                    loop {
                        let i = next_ref.fetch_add(1, Ordering::Relaxed);
                        let Some(specifier) = specifiers.get(i) else {
                            break;
                        };
                        part.push((i, fetch_over_network(provider_ref, specifier)));
                    }
                    part
                })
            })
            .collect();
        for handle in handles {
            // Паника воркера не должна ронять загрузку всей страницы: его доля
            // спецификаторов просто останется незабранной, и резолв-колбэк
            // сходит за ней по одному, как до предзабора.
            if let Ok(part) = handle.join() {
                for (i, outcome) in part {
                    if let Some(slot) = results.get_mut(i) {
                        *slot = Some(outcome);
                    }
                }
            }
        }
    });

    results
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            r.unwrap_or_else(|| {
                let sp = specifiers.get(i).map_or("?", |s| s.as_str());
                Err(format!("module '{sp}': загрузка не завершилась"))
            })
        })
        .collect()
}

/// Pre-register a module `source` under its resolved `specifier`.
///
/// Call before [`evaluate_entry_module`] so intra-page imports resolve.
pub(crate) fn register_source(specifier: &str, source: &str) {
    with_state(|s| {
        s.sources.insert(specifier.to_owned(), source.to_owned());
    });
}

/// Drop every registered module, compiled module and specifier mapping.
///
/// Used by the tests to isolate runs that share one JS thread; also the right
/// hook for a future document teardown (a new page must not inherit the
/// previous page's module map).
pub(crate) fn reset() {
    with_state(|s| *s = EsmState::default());
}

/// Allocate the next virtual `lumen://inline-N` specifier and register `source`
/// under it. Inline `<script type=module>` bodies have no URL of their own; the
/// virtual specifier gives the module map a stable key while
/// [`crate::esm::resolve_specifier_with`] redirects relative imports from it to
/// the page URL.
///
/// `pub(crate)` since BUG-571: a `<script type=module>` inserted by page script
/// is prepared in the JS shim, which registers its body through the
/// `_lumen_esm_register_inline` native and then `import()`s the returned
/// specifier.
pub(crate) fn register_inline(source: &str) -> String {
    with_state(|s| {
        let key = format!("lumen://inline-{}", s.inline_seq);
        s.inline_seq += 1;
        s.sources.insert(key.clone(), source.to_owned());
        key
    })
}

/// Read the live document base URL (HTML LS §4.2.3) through the page shim's
/// `_lumen_document_base_url()` — the `<base href>` element resolved against
/// the document URL, or the document URL itself if there is none.
///
/// Falls back to the stored `page_url` (captured once at navigation, never
/// updated) when the shim isn't reachable — a bare runtime with no DOM/shim
/// installed (unit tests), or a `<base>`-free page, where the two agree
/// anyway. [BUG-910](https://github.com/LearnJava/lumen-browser/issues/59): before this, every
/// relative specifier resolved against `page_url` ignored `<base href>`
/// outright.
fn document_base_url(scope: &mut v8::PinScope<'_, '_>) -> String {
    let stored = with_state(|s| s.page_url.clone());
    const PROBE: &str = "(function(){try{return (typeof _lumen_document_base_url==='function')?_lumen_document_base_url():'';}catch(e){return '';}})()";
    let ctx = scope.get_current_context();
    let probe = crate::internal_globals::wrap_for_container(scope, ctx, PROBE);
    let Some(code) = v8::String::new(scope, probe.as_deref().unwrap_or(PROBE)) else {
        return stored;
    };
    v8::tc_scope!(let tc, scope);
    let Some(script) = v8::Script::compile(tc, code, None) else {
        return stored;
    };
    let Some(result) = script.run(tc) else {
        return stored;
    };
    let value = result.to_rust_string_lossy(tc);
    if value.is_empty() { stored } else { value }
}

/// Resolve `name` as imported from `base`, applying the import map and the
/// live document base URL (see [`document_base_url`]) as the fallback base
/// for relative specifiers that have no path of their own — dynamic
/// `import()` from `eval`/`Function`/`setTimeout`/an inline event handler,
/// and inline `lumen://inline-N` module scripts.
fn resolve(scope: &mut v8::PinScope<'_, '_>, base: &str, name: &str) -> String {
    let page_url = document_base_url(scope);
    with_state(|s| resolve_specifier_with(&page_url, &s.import_map, base, name))
}

// ── Module compilation ────────────────────────────────────────────────────────

/// Declared module type of an import request, read from V8's import attributes.
enum DeclaredType {
    /// No `type` attribute — a plain JavaScript module.
    Js,
    /// `with { type: 'json' }` — source must be valid JSON, default-exported.
    Json,
    /// `with { type: 'css' }` — source is parsed as a stylesheet and
    /// default-exported as a constructed `CSSStyleSheet` (HTML LS "create a
    /// CSS module script").
    Css,
    /// Any other declared type; per spec, importing it is an error.
    Unsupported(String),
}

/// Extract the `type` import attribute from V8's flat attribute array.
///
/// V8 packs the attributes as `[key, value, …]` repeated; the array handed to
/// `ResolveModuleCallback` carries a third per-attribute slot (the source
/// offset), the one handed to the dynamic-import callback does not — hence
/// `stride`.
fn declared_type(
    scope: &v8::PinScope<'_, '_>,
    attributes: v8::Local<'_, v8::FixedArray>,
    stride: usize,
) -> DeclaredType {
    let len = attributes.length();
    let mut i = 0;
    while i + 1 < len {
        let key = attributes
            .get(scope, i)
            .and_then(|d| v8::Local::<v8::Value>::try_from(d).ok())
            .map(|v| v.to_rust_string_lossy(scope));
        if key.as_deref() == Some("type") {
            let value = attributes
                .get(scope, i + 1)
                .and_then(|d| v8::Local::<v8::Value>::try_from(d).ok())
                .map(|v| v.to_rust_string_lossy(scope))
                .unwrap_or_default();
            return match value.as_str() {
                "json" => DeclaredType::Json,
                "css" => DeclaredType::Css,
                _ => DeclaredType::Unsupported(value),
            };
        }
        i += stride;
    }
    DeclaredType::Js
}

/// Turn a registered source into the text V8 actually compiles for `specifier`.
///
/// * `Json` wraps the (validated) JSON payload in a synthetic
///   `export default JSON.parse(<literal>)` module — the same shape the
///   rquickjs `LumenLoader` synthesises.
/// * `Css` wraps the source in a synthetic module that builds a constructed
///   `CSSStyleSheet` via the same `new CSSStyleSheet()`/`.replaceSync()` path
///   page script uses (CSSOM-5, BUG-897) and default-exports it — HTML LS
///   "create a CSS module script" §8.1.3.1. CSS has no syntax errors that
///   reject the whole sheet (invalid rules are just dropped per CSS2 §4.2),
///   so unlike `Json` this never fails here.
/// * `Js` runs the shared `import.meta` transformer.
/// * `Unsupported` is an error, reported to the caller as a message to throw.
fn module_text(specifier: &str, source: &str, ty: &DeclaredType) -> Result<String, String> {
    match ty {
        DeclaredType::Json => {
            if serde_json::from_str::<serde_json::Value>(source).is_err() {
                return Err(format!(
                    "module '{specifier}' is not valid JSON (imported with {{ type: 'json' }})"
                ));
            }
            // serde's string escaping produces a valid JS string literal.
            let literal = serde_json::to_string(source)
                .map_err(|e| format!("module '{specifier}': cannot embed JSON ({e})"))?;
            Ok(format!("export default JSON.parse({literal});"))
        }
        DeclaredType::Css => {
            // serde's string escaping produces a valid JS string literal.
            let literal = serde_json::to_string(source)
                .map_err(|e| format!("module '{specifier}': cannot embed CSS ({e})"))?;
            Ok(format!(
                "const __lumen_css_module_sheet = new CSSStyleSheet();\n\
                 __lumen_css_module_sheet.replaceSync({literal});\n\
                 export default __lumen_css_module_sheet;"
            ))
        }
        DeclaredType::Unsupported(t) => Err(format!(
            "module '{specifier}': unsupported import attribute type '{t}'"
        )),
        DeclaredType::Js => {
            Ok(source.to_owned())
        }
    }
}

/// Module-map key for `specifier` imported as `ty`.
///
/// The ECMAScript module map is keyed by *(specifier, type)*, not by specifier
/// alone: the same URL imported plainly and `with { type: 'json' }` yields two
/// different modules (a JS module and a synthetic JSON one). Keeping them apart
/// costs one suffix; sharing one entry would hand the second importer whichever
/// form happened to compile first.
fn cache_key(specifier: &str, ty: &DeclaredType) -> String {
    match ty {
        // NUL can't appear in a URL or a bare specifier, so the suffix cannot
        // collide with a real specifier.
        DeclaredType::Json => format!("{specifier}\u{0}json"),
        DeclaredType::Css => format!("{specifier}\u{0}css"),
        _ => specifier.to_owned(),
    }
}

/// Compile `text` as an ES module named `specifier` and remember it in the
/// module map under `key`, so a second import of the same specifier+type
/// reuses the instance.
///
/// `specifier` (not `key`) is what gets recorded for the module's identity
/// hash: it is the base URL relative imports from this module resolve against.
///
/// Returns `None` with a pending exception on the scope when compilation fails.
fn compile<'s>(
    scope: &v8::PinScope<'s, '_>,
    key: &str,
    specifier: &str,
    text: &str,
) -> Option<v8::Local<'s, v8::Module>> {
    let name = v8::String::new(scope, specifier)?;
    let src = v8::String::new(scope, text)?;
    let origin = v8::ScriptOrigin::new(
        scope,
        name.into(),
        0,     // line offset
        0,     // column offset
        false, // is_shared_cross_origin
        -1,    // script id: let V8 assign
        None,  // source map url
        false, // is_opaque
        false, // is_wasm
        true,  // is_module
        None,  // host defined options
    );
    let mut source = v8::script_compiler::Source::new(src, Some(&origin));
    // PERF-JS-PROF: компиляция модуля — и ленивая, и из prefetch_graph —
    // идёт мимо js.module_eval, поэтому меряется отдельно.
    let _compile_prof = lumen_core::profile::scope("js.module_compile");
    let module = v8::script_compiler::compile_module(scope, &mut source)?;
    let hash = module.get_identity_hash().get();
    let global = v8::Global::new(scope, module);
    with_state(|s| {
        s.modules.insert(key.to_owned(), global);
        s.specifier_by_hash.insert(hash, specifier.to_owned());
        s.meta_url_by_hash.insert(hash, specifier.to_owned());
    });
    Some(module)
}

/// Fetch `specifier` from the module map, compiling it from the registered
/// source on first use. `None` means an exception was thrown on `scope`.
fn module_for<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    specifier: &str,
    ty: &DeclaredType,
) -> Option<v8::Local<'s, v8::Module>> {
    let key = cache_key(specifier, ty);
    if let Some(existing) = with_state(|s| s.modules.get(&key).cloned()) {
        return Some(v8::Local::new(scope, existing));
    }
    // Промах реестра — не приговор: модуль по http(s)-URL забирается из сети
    // и попадает в реестр, как после `register_source`.
    let source = match with_state(|s| s.sources.get(specifier).cloned()) {
        Some(text) => text,
        None => match fetch_module_source(specifier) {
            Ok(text) => {
                register_source(specifier, &text);
                text
            }
            Err(msg) => {
                throw(scope, &msg);
                return None;
            }
        },
    };
    match module_text(specifier, &source, ty) {
        Ok(text) => compile(scope, &key, specifier, &text),
        Err(msg) => {
            throw(scope, &msg);
            None
        }
    }
}

/// Забрать по сети весь граф статических импортов скомпилированного модуля,
/// уровень за уровнем, каждый уровень — одним параллельным заходом.
///
/// Зачем: `ResolveModuleCallback` обязан вернуть модуль немедленно, поэтому
/// промах реестра внутри него — это синхронный сетевой поход прямо на
/// JS-потоке. У code-split бандла таких промахов десятки, и они выстраиваются
/// в очередь: страница платит СУММУ круговых задержек вместо самой долгой из
/// них. HTML LS §8.1.3.2 («fetch the descendants of a module script») ровно
/// поэтому забирает потомков параллельно.
///
/// Компиляция уровня здесь нужна не сама по себе, а чтобы увидеть импорты
/// СЛЕДУЮЩЕГО уровня: они видны только у разобранного модуля
/// (`Module::get_module_requests`). Собранный модуль ложится в тот же реестр
/// под тем же ключом, что использует резолв-колбэк, поэтому позже колбэк
/// получает готовый экземпляр, а не собирает второй (семантика module map).
///
/// Ошибки здесь молчаливые: разбор с ошибкой, 404 и оборванная сеть должны
/// быть отданы странице тем же путём, что и без предзабора — из колбэка,
/// одним исключением на импорт. Предзабор только греет реестр.
fn prefetch_graph(scope: &mut v8::PinScope<'_, '_>, root_specifier: &str, root_key: &str) {
    if esm_prefetch_disabled() {
        return;
    }
    // Без сетевого моста забирать нечего: остаются `file://` и заранее
    // зарегистрированные исходники, а они и так резолвятся без походов.
    let Some(root) = with_state(|s| {
        s.fetcher.as_ref()?;
        s.modules.get(root_key).cloned()
    }) else {
        return;
    };

    // PERF-JS-PROF: предзабор графа (сеть + компиляция уровней) идёт до
    // js.module_eval — отдельный скоуп, js.module_compile внутри него виден
    // как дочерний.
    let _prefetch_prof = lumen_core::profile::scope("js.module_prefetch");
    let mut seen: HashSet<String> = HashSet::from([root_key.to_owned()]);
    let mut frontier = vec![(root_specifier.to_owned(), root)];
    let mut level = 0usize;

    while !frontier.is_empty() {
        level += 1;
        // 1. Импорты всего уровня — с базой у каждого своей (относительный
        //    путь считается от адреса ИМПОРТИРУЮЩЕГО модуля).
        let mut wanted: Vec<(String, DeclaredType)> = Vec::new();
        for (base, module) in &frontier {
            let module = v8::Local::new(scope, module.clone());
            let requests = module.get_module_requests();
            for i in 0..requests.length() {
                let Some(data) = requests.get(scope, i) else {
                    continue;
                };
                let Ok(request) = v8::Local::<v8::ModuleRequest>::try_from(data) else {
                    continue;
                };
                let raw = request.get_specifier().to_rust_string_lossy(scope);
                // У `ModuleRequest` шаг атрибутов такой же, как у резолв-колбэка:
                // [ключ, значение, смещение в исходнике].
                let ty = declared_type(scope, request.get_import_attributes(), 3);
                let resolved = resolve(scope, base, &raw);
                if seen.insert(cache_key(&resolved, &ty)) {
                    wanted.push((resolved, ty));
                }
            }
        }
        if wanted.is_empty() {
            return;
        }

        // 2. Сеть — одним заходом на весь уровень. Один и тот же URL,
        //    импортированный и как JS, и как JSON, забирается один раз.
        let mut missing: Vec<String> = Vec::new();
        for (specifier, _) in &wanted {
            let unknown = with_state(|s| {
                !s.sources.contains_key(specifier) && !s.failed.contains_key(specifier)
            });
            if unknown && is_http_specifier(specifier) && !missing.contains(specifier) {
                missing.push(specifier.clone());
            }
        }
        if !missing.is_empty() {
            let started = std::time::Instant::now();
            let outcomes = fetch_batch(&missing);
            if esm_trace_enabled() {
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                eprintln!(
                    "[esm] уровень {level}: {} модул(ей) одним заходом за {ms:.0} мс",
                    missing.len()
                );
            }
            for (specifier, outcome) in missing.iter().zip(outcomes) {
                match outcome {
                    Ok(text) => register_source(specifier, &text),
                    Err(msg) => with_state(|s| {
                        s.failed.insert(specifier.clone(), msg);
                    }),
                }
            }
        }

        // 3. Разбор уровня — ради импортов следующего.
        let mut next = Vec::new();
        for (specifier, ty) in wanted {
            let key = cache_key(&specifier, &ty);
            // Уже собранный модуль пересобирать нельзя: второй экземпляр под
            // тем же ключом означал бы второй прогон тела.
            if let Some(existing) = with_state(|s| s.modules.get(&key).cloned()) {
                next.push((specifier, existing));
                continue;
            }
            let Some(source) = with_state(|s| s.sources.get(&specifier).cloned()) else {
                continue;
            };
            let Ok(text) = module_text(&specifier, &source, &ty) else {
                continue;
            };
            let compiled = {
                // Исключение разбора гасится вместе с областью: настоящую
                // ошибку страница получит из колбэка, когда до импорта дойдёт
                // очередь.
                v8::tc_scope!(let tc, scope);
                compile(tc, &key, &specifier, &text).is_some()
            };
            if compiled
                && let Some(module) = with_state(|s| s.modules.get(&key).cloned())
            {
                next.push((specifier, module));
            }
        }
        frontier = next;
    }
}

/// Throw a JS `Error` carrying `message` on `scope`.
fn throw(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    if let Some(msg) = v8::String::new(scope, message) {
        let exc = v8::Exception::error(scope, msg);
        scope.throw_exception(exc);
    }
}

// ── Callbacks ─────────────────────────────────────────────────────────────────

/// V8 `ResolveModuleCallback`: map one static `import` request to a module.
///
/// Captureless by ABI, so all state comes from the thread-local registry.
fn resolve_module_callback<'s>(
    context: v8::Local<'s, v8::Context>,
    specifier: v8::Local<'s, v8::String>,
    import_attributes: v8::Local<'s, v8::FixedArray>,
    referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe scope, context);

    let raw = specifier.to_rust_string_lossy(scope);
    let base = with_state(|s| {
        s.specifier_by_hash
            .get(&referrer.get_identity_hash().get())
            .cloned()
            .unwrap_or_default()
    });
    let resolved = resolve(scope, &base, &raw);
    // `ResolveModuleCallback` receives [key, value, source-offset] per attribute.
    let ty = declared_type(scope, import_attributes, 3);
    module_for(scope, &resolved, &ty)
}

/// V8 `HostImportModuleDynamicallyCallback`: implement `import(specifier)`.
///
/// The embedder owns the whole load here — compile, instantiate, evaluate, then
/// settle the returned promise with the module namespace (or the error).
fn dynamic_import_callback<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _host_defined_options: v8::Local<'s, v8::Data>,
    resource_name: v8::Local<'s, v8::Value>,
    specifier: v8::Local<'s, v8::String>,
    import_attributes: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    let resolver = v8::PromiseResolver::new(scope)?;
    let promise = resolver.get_promise(scope);

    // SW-MODULE: a service worker isolate rejects dynamic `import()` outright.
    if with_state(|s| s.deny_dynamic_import) {
        v8::tc_scope!(let tc, scope);
        let exc = v8::String::new(tc, "dynamic import() is not allowed in service workers")
            .map(|m| v8::Exception::type_error(tc, m))
            .unwrap_or_else(|| v8::undefined(tc).into());
        resolver.reject(tc, exc);
        return Some(promise);
    }

    let raw = specifier.to_rust_string_lossy(scope);
    // The importer's own specifier is V8's "resource name" — the script origin
    // we set in `compile()`, i.e. the resolved specifier of the referrer.
    let base = if resource_name.is_null_or_undefined() {
        String::new()
    } else {
        resource_name.to_rust_string_lossy(scope)
    };
    let resolved = resolve(scope, &base, &raw);
    // The dynamic-import array is [key, value] per attribute (no source offset).
    let ty = declared_type(scope, import_attributes, 2);

    // Errors are reported by rejecting the promise, never by leaving an
    // exception pending: V8 requires a settled/settle-able promise back.
    v8::tc_scope!(let tc, scope);
    let outcome = load_and_evaluate(tc, &resolved, &ty);
    match outcome {
        Ok(namespace) => {
            resolver.resolve(tc, namespace);
        }
        Err(_failure) => {
            let exc = tc
                .exception()
                .unwrap_or_else(|| v8::undefined(tc).into());
            resolver.reject(tc, exc);
        }
    }
    Some(promise)
}

/// Which phase of module loading an error came from — BUG-591: a page-load
/// caller must fire the script element's `error` event for a [`Self::Load`]
/// failure (the module or one of its dependencies never ran at all) but
/// "report the exception" (window `error`/`onerror`) for a [`Self::Runtime`]
/// one (the module's own top-level body threw). Conflating the two would
/// misfire a page `'error'` on an ordinary 404/import-not-found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModuleFailure {
    /// Compile, link or instantiate failed — the module body never started
    /// evaluating.
    Load,
    /// Instantiation succeeded and evaluation began; the module (or a
    /// dependency reached during evaluation) left `ModuleStatus::Errored`.
    Runtime,
}

/// Compile → instantiate → evaluate `specifier`, returning its namespace object.
///
/// `Err` means an exception is pending on `scope`; the variant says which
/// phase it came from (see [`ModuleFailure`]).
fn load_and_evaluate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    specifier: &str,
    ty: &DeclaredType,
) -> Result<v8::Local<'s, v8::Value>, ModuleFailure> {
    let module = module_for(scope, specifier, ty).ok_or(ModuleFailure::Load)?;
    // Весь граф — до инстанцирования: иначе резолв-колбэк пойдёт за каждым
    // импортом в сеть по очереди (см. [`prefetch_graph`]).
    prefetch_graph(scope, specifier, &cache_key(specifier, ty));
    if module.get_status() == v8::ModuleStatus::Uninstantiated
        && module.instantiate_module(scope, resolve_module_callback).is_none()
    {
        return Err(ModuleFailure::Load);
    }
    if module.get_status() == v8::ModuleStatus::Instantiated {
        let _eval_prof = lumen_core::profile::scope("js.module_eval");
        if module.evaluate(scope).is_none() {
            return Err(ModuleFailure::Runtime);
        }
        drop(_eval_prof);
    }
    if module.get_status() == v8::ModuleStatus::Errored {
        let exc = module.get_exception();
        scope.throw_exception(exc);
        return Err(ModuleFailure::Runtime);
    }
    Ok(module.get_module_namespace())
}

// ── Entry points used by `V8JsRuntime` ────────────────────────────────────────

/// Install the isolate-wide dynamic-`import()` hook.
///
/// Called once per isolate from the V8 thread bootstrap; static imports need no
/// isolate-level hook (the callback is passed to `instantiate_module`).
pub(crate) fn install_dynamic_import_hook(isolate: &mut v8::Isolate) {
    isolate.set_host_import_module_dynamically_callback(dynamic_import_callback);
}

/// Install the isolate-wide `import.meta` initializer (BUG-753 срез 3).
///
/// V8 calls it the first time a module touches `import.meta`; it fills `url`,
/// `resolve()` and the Vite-style `env` stub. Being a host callback, it needs no
/// engine-internal name on the page's global (the previous source-level preamble
/// read `_lumen_import_meta_resolve` from there).
pub(crate) fn install_import_meta_hook(isolate: &mut v8::Isolate) {
    isolate.set_host_initialize_import_meta_object_callback(initialize_import_meta);
}

unsafe extern "C" fn initialize_import_meta(
    context: v8::Local<v8::Context>,
    module: v8::Local<v8::Module>,
    meta: v8::Local<v8::Object>,
) {
    v8::callback_scope!(unsafe scope, context);
    let url = with_state(|s| {
        s.meta_url_by_hash
            .get(&module.get_identity_hash().get())
            .cloned()
            .unwrap_or_default()
    });
    let (Some(url_key), Some(url_val), Some(resolve_key), Some(env_key)) = (
        v8::String::new(scope, "url"),
        v8::String::new(scope, &url),
        v8::String::new(scope, "resolve"),
        v8::String::new(scope, "env"),
    ) else {
        return;
    };
    meta.create_data_property(scope, url_key.into(), url_val.into());
    // `import.meta.resolve()` must answer exactly what `import()` would load: the
    // same document-base fallback and import map, but WHATWG URL parsing and a
    // `TypeError` for an unmapped bare specifier (HTML LS §8.1.5.5, BUG-1135).
    // The module URL rides along as the function's data, so a page can't
    // redirect it.
    if let Some(func) = v8::Function::builder(import_meta_resolve)
        .data(url_val.into())
        .build(scope)
    {
        if let Some(name) = v8::String::new(scope, "resolve") {
            func.set_name(name);
        }
        meta.create_data_property(scope, resolve_key.into(), func.into());
    }
    // Vite-style env stub so `import.meta.env.MODE` doesn't throw.
    let env = v8::Object::new(scope);
    for (k, v) in [("MODE", "production"), ("BASE_URL", "/")] {
        if let (Some(k), Some(v)) = (v8::String::new(scope, k), v8::String::new(scope, v)) {
            env.create_data_property(scope, k.into(), v.into());
        }
    }
    for (k, v) in [("DEV", false), ("PROD", true), ("SSR", false)] {
        if let Some(k) = v8::String::new(scope, k) {
            let v = v8::Boolean::new(scope, v);
            env.create_data_property(scope, k.into(), v.into());
        }
    }
    meta.create_data_property(scope, env_key.into(), env.into());
}

/// `import.meta.resolve(specifier)` — see [`initialize_import_meta`].
fn import_meta_resolve(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue<v8::Value>,
) {
    let base = args.data().to_rust_string_lossy(scope);
    let name = args.get(0).to_rust_string_lossy(scope);
    let page_url = document_base_url(scope);
    let resolved =
        with_state(|s| resolve_module_specifier(&page_url, &s.import_map, &base, &name));
    match resolved.and_then(|r| v8::String::new(scope, &r)) {
        Some(r) => rv.set(r.into()),
        None => {
            let msg = format!("Failed to resolve module specifier '{name}'");
            if let Some(m) = v8::String::new(scope, &msg) {
                let exc = v8::Exception::type_error(scope, m);
                scope.throw_exception(exc);
            }
        }
    }
}

/// Evaluate `source` as the entry ES module of an inline `<script type=module>`.
///
/// The page URL (stored by [`set_page_url`]) becomes `import.meta.url` when
/// known, matching `QuickJsRuntime::eval_module`.
///
/// `Err` means an exception is pending — the caller owns the `TryCatch` and
/// turns it into a [`JsError`], so the message matches every other V8 entry
/// point instead of being re-derived here. The variant says which phase it
/// came from (see [`ModuleFailure`]).
pub(crate) fn evaluate_entry_module(
    scope: &mut v8::PinScope<'_, '_>,
    source: &str,
) -> Result<(), ModuleFailure> {
    let specifier = register_inline(source);
    // `import.meta.url` is the page URL for inline modules, which have no URL
    // of their own; fall back to the virtual specifier on a blank page.
    let meta_url = with_state(|s| {
        if s.page_url.is_empty() {
            specifier.clone()
        } else {
            s.page_url.clone()
        }
    });
    let module = compile(scope, &specifier, &specifier, source).ok_or(ModuleFailure::Load)?;
    let hash = module.get_identity_hash().get();
    with_state(|s| s.meta_url_by_hash.insert(hash, meta_url));
    // Граф inline-модуля забирается так же, как у внешнего: его импорты — это
    // и есть чанки приложения (см. [`prefetch_graph`]).
    prefetch_graph(scope, &specifier, &specifier);
    if module.instantiate_module(scope, resolve_module_callback).is_none() {
        return Err(ModuleFailure::Load);
    }
    let _eval_prof = lumen_core::profile::scope("js.module_eval");
    if module.evaluate(scope).is_none() {
        return Err(ModuleFailure::Runtime);
    }
    drop(_eval_prof);
    if module.get_status() == v8::ModuleStatus::Errored {
        let exc = module.get_exception();
        scope.throw_exception(exc);
        return Err(ModuleFailure::Runtime);
    }
    // Drain Promise continuations from dynamic import() / top-level await,
    // mirroring the `execute_pending_job` loop on the QuickJS path.
    scope.perform_microtask_checkpoint();
    Ok(())
}

/// Evaluate an **external** `<script type=module src=URL>` under its own URL.
///
/// Отличие от [`evaluate_entry_module`] — база относительных импортов. Внешний
/// модуль обязан резолвить `./chunk.js` относительно СВОЕГО адреса, а не адреса
/// страницы: бандл с CDN (`https://cdn.example/app/index.js`) иначе уводит все
/// свои чанки на хост документа и получает 404 вместо кода.
///
/// `Err` — исключение висит на `scope`, как и у соседа; вариант называет фазу
/// (см. [`ModuleFailure`]).
pub(crate) fn evaluate_module_url(
    scope: &mut v8::PinScope<'_, '_>,
    url: &str,
    source: &str,
) -> Result<(), ModuleFailure> {
    register_source(url, source);
    load_and_evaluate(scope, url, &DeclaredType::Js)?;
    // Промисы динамических import() внутри модуля — как в `evaluate_entry_module`.
    scope.perform_microtask_checkpoint();
    Ok(())
}

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use crate::esm::ImportMap;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Fresh runtime per test: every `V8JsRuntime` owns its JS thread, so the
    /// thread-local module registry starts empty and cannot leak between tests.
    fn rt() -> V8JsRuntime {
        V8JsRuntime::new().unwrap()
    }

    // ── Core module semantics (BUG-350: none of this worked before S12b-23) ──

    #[test]
    fn v8_eval_module_simple_export() {
        // `export` at top level is a parse error for a classic script — this is
        // the exact shape that used to fail through the trait default.
        assert!(rt().eval_module("export const x = 42;").is_ok());
    }

    #[test]
    fn v8_eval_module_side_effects_visible() {
        let rt = rt();
        rt.eval_module("globalThis.__esm_side_effect__ = 'hello';").unwrap();
        let val = rt.eval("globalThis.__esm_side_effect__").unwrap();
        assert_eq!(val, JsValue::String("hello".into()));
    }

    #[test]
    fn v8_eval_module_imports_registered_module() {
        let rt = rt();
        rt.register_module_source("mylib", "export const answer = 42;");
        rt.eval_module("import { answer } from 'mylib'; globalThis.__answer__ = answer;")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__answer__").unwrap(), JsValue::Number(42.0));
    }

    #[test]
    fn v8_eval_module_syntax_error_returns_error() {
        assert!(rt().eval_module("this is not valid JS @@@@").is_err());
    }

    #[test]
    fn v8_eval_module_missing_import_returns_error() {
        // Unregistered specifier: the resolve callback throws, instantiation
        // fails, and the error must reach the caller instead of being swallowed.
        let rt = rt();
        assert!(rt.eval_module("import x from 'nope'; globalThis.__x = x;").is_err());
    }

    #[test]
    fn v8_eval_module_runtime_error_returns_error() {
        // Module body throws: `evaluate` leaves the module Errored, and that
        // must not be reported as success.
        assert!(rt().eval_module("throw new Error('boom');").is_err());
    }

    #[test]
    fn v8_module_evaluated_once_for_diamond_graph() {
        // ESM module-map semantics: two importers share one instance, so the
        // side effect in `counted` runs exactly once.
        let rt = rt();
        rt.register_module_source(
            "counted",
            "globalThis.__count = (globalThis.__count || 0) + 1; export const n = 1;",
        );
        rt.register_module_source("a", "import { n } from 'counted'; export const a = n;");
        rt.register_module_source("b", "import { n } from 'counted'; export const b = n;");
        rt.eval_module("import { a } from 'a'; import { b } from 'b'; globalThis.__ab = a + b;")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__count").unwrap(), JsValue::Number(1.0));
        assert_eq!(rt.eval("globalThis.__ab").unwrap(), JsValue::Number(2.0));
    }

    #[test]
    fn v8_top_level_await_drains_before_return() {
        // `eval_module` performs a microtask checkpoint, mirroring the
        // `execute_pending_job` loop on the QuickJS path.
        let rt = rt();
        rt.eval_module("const v = await Promise.resolve(7); globalThis.__tla = v;")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__tla").unwrap(), JsValue::Number(7.0));
    }

    #[test]
    fn v8_dynamic_import_resolves() {
        let rt = rt();
        rt.register_module_source("dynmod", "export const v = 'dynamic';");
        rt.eval_module("import('dynmod').then(m => { globalThis.__dyn = m.v; });")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__dyn").unwrap(), JsValue::String("dynamic".into()));
    }

    #[test]
    fn v8_dynamic_import_of_relative_specifier_follows_document_base_url() {
        // BUG-910: a dynamic `import()` compiled with no resource name of its
        // own (mirrors `eval`/`Function`/`setTimeout`/an inline handler) must
        // resolve a relative specifier against the *live* document base URL
        // (`<base href>`), not the page URL captured once at navigation.
        let rt = rt();
        rt.eval(
            "__lumen_C._lumen_document_base_url = function() { \
             return 'https://example.com/base/'; };",
        )
        .unwrap();
        rt.register_module_source("https://example.com/base/mod.js", "export const v = 'via-base';");
        rt.eval_module("import('./mod.js').then(m => { globalThis.__dyn = m.v; });")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__dyn").unwrap(), JsValue::String("via-base".into()));
    }

    #[test]
    fn v8_dynamic_import_of_missing_module_rejects() {
        // The host callback must reject the promise, never leave an exception
        // pending — V8 requires a settle-able promise back from the hook.
        let rt = rt();
        rt.eval_module(
            "import('gone').then(() => { globalThis.__d = 'resolved'; },
                                 () => { globalThis.__d = 'rejected'; });",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__d").unwrap(), JsValue::String("rejected".into()));
    }

    // ── Specifier resolution ─────────────────────────────────────────────────

    #[test]
    fn v8_relative_import_resolves_against_importer() {
        let rt = rt();
        rt.register_module_source("https://example.com/app/util.js", "export const u = 'util';");
        rt.register_module_source(
            "https://example.com/app/main.js",
            "import { u } from './util.js'; export const m = u;",
        );
        rt.eval_module(
            "import { m } from 'https://example.com/app/main.js'; globalThis.__rel = m;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__rel").unwrap(), JsValue::String("util".into()));
    }

    #[test]
    fn v8_import_map_maps_bare_specifier() {
        let rt = rt();
        let map = ImportMap::parse(r#"{ "imports": { "react": "/vendor/react.js" } }"#).unwrap();
        rt.set_import_map(map);
        rt.register_module_source("/vendor/react.js", "export const name = 'react';");
        rt.eval_module("import { name } from 'react'; globalThis.__lib = name;").unwrap();
        assert_eq!(rt.eval("globalThis.__lib").unwrap(), JsValue::String("react".into()));
    }

    // ── Import attributes (TC39 Stage 3) ─────────────────────────────────────

    #[test]
    fn v8_json_module_import() {
        let rt = rt();
        rt.register_module_source("cfgmod", r#"{ "answer": 42, "name": "lumen" }"#);
        rt.eval_module(
            "import cfg from 'cfgmod' with { type: 'json' };\n\
             globalThis.__aa_answer = cfg.answer;\n\
             globalThis.__aa_name = cfg.name;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__aa_answer").unwrap(), JsValue::Number(42.0));
        assert_eq!(rt.eval("globalThis.__aa_name").unwrap(), JsValue::String("lumen".into()));
    }

    #[test]
    fn v8_invalid_json_module_fails_to_load() {
        let rt = rt();
        rt.register_module_source("badjson", "export const not_json = 1;");
        let result =
            rt.eval_module("import x from 'badjson' with { type: 'json' }; globalThis.__x = x;");
        assert!(result.is_err(), "invalid JSON must fail the import");
    }

    #[test]
    fn v8_unsupported_attribute_type_fails_to_load() {
        let rt = rt();
        rt.register_module_source("styles", "body { color: red; }");
        let result = rt.eval_module("import s from 'styles' with { type: 'wasm' };");
        assert!(result.is_err(), "unsupported attribute type must fail the import");
    }

    /// GAP-CSSMOD (BUG-896): `import sheet from './x.css' with { type: 'css' }`
    /// (HTML LS "create a CSS module script") builds a constructed
    /// `CSSStyleSheet` (CSSOM-5, BUG-897) from the source and default-exports
    /// it. `CSSStyleSheet` only exists once the page shim is installed, unlike
    /// the bare `rt()` the other module tests use above.
    #[test]
    fn v8_css_module_import_returns_constructed_stylesheet() {
        use lumen_dom::Document;
        use std::sync::Mutex;
        let rt = V8JsRuntime::new().unwrap();
        let doc = Arc::new(Mutex::new(Document::new()));
        rt.install_dom(
            doc,
            "https://example.com/",
            None, None, None, None, None, None, None, None, None,
            false, None,
        )
        .unwrap();
        rt.register_module_source("styles", "body { color: red; } p { color: blue; }");
        rt.eval_module(
            "import sheet from 'styles' with { type: 'css' };\n\
             globalThis.__is_sheet = sheet instanceof CSSStyleSheet;\n\
             globalThis.__rule_count = sheet.cssRules.length;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__is_sheet").unwrap(), JsValue::Bool(true));
        assert_eq!(rt.eval("globalThis.__rule_count").unwrap(), JsValue::Number(2.0));
    }

    #[test]
    fn v8_same_specifier_as_json_and_js_are_distinct_modules() {
        // The module map is keyed by (specifier, type): the same source
        // imported plainly and `with { type: 'json' }` must not collapse into
        // whichever form compiled first.
        let rt = rt();
        rt.register_module_source("both", r#"{ "v": 3 }"#);
        // As JSON: a synthetic default export.
        rt.eval_module("import d from 'both' with { type: 'json' }; globalThis.__j = d.v;")
            .unwrap();
        assert_eq!(rt.eval("globalThis.__j").unwrap(), JsValue::Number(3.0));
        // As JS the very same text is a bare object literal — a valid module
        // body with no exports, so importing a binding from it must fail
        // rather than silently reuse the cached JSON module.
        assert!(
            rt.eval_module("import { v } from 'both'; globalThis.__k = v;").is_err(),
            "plain import must not reuse the JSON module's exports"
        );
    }

    #[test]
    fn v8_nested_json_attribute_in_registered_module() {
        // The attribute lives inside a *registered* module, not the inline
        // entry: V8 parses it there too, so no source preprocessing is needed.
        let rt = rt();
        rt.register_module_source("data", r#"{ "v": 7 }"#);
        rt.register_module_source(
            "wrapper",
            "import d from 'data' with { type: 'json' };\nexport const v = d.v;",
        );
        rt.eval_module("import { v } from 'wrapper'; globalThis.__aa_v = v;").unwrap();
        assert_eq!(rt.eval("globalThis.__aa_v").unwrap(), JsValue::Number(7.0));
    }

    // ── Предзабор графа по сети ──────────────────────────────────────────────

    /// Сетевой двойник, отдающий заранее заданные исходники модулей и
    /// запоминающий, СКОЛЬКО запросов было в полёте одновременно.
    ///
    /// Одновременность — это и есть предмет проверки: до предзабора граф
    /// забирался по одному запросу за раз из резолв-колбэка, и пик
    /// одновременности не мог превысить единицу ни на каком графе.
    struct GraphFetch {
        /// URL → тело модуля; отсутствующий URL отдаётся как 404.
        sources: HashMap<String, String>,
        /// Запросы по URL в порядке поступления.
        calls: std::sync::Mutex<Vec<String>>,
        /// Сколько запросов в полёте прямо сейчас и максимум за прогон.
        inflight: std::sync::Mutex<(usize, usize)>,
        /// URL → тело, уже забранное `<link rel=modulepreload>` (BUG-1116):
        /// отдаётся через `fetch_preloaded`, в `calls` не попадает.
        preloaded: HashMap<String, String>,
    }

    impl GraphFetch {
        fn new(sources: &[(&str, &str)]) -> Arc<Self> {
            Arc::new(Self {
                sources: sources
                    .iter()
                    .map(|(u, s)| ((*u).to_owned(), (*s).to_owned()))
                    .collect(),
                calls: std::sync::Mutex::new(Vec::new()),
                inflight: std::sync::Mutex::new((0, 0)),
                preloaded: HashMap::new(),
            })
        }

        /// Двойник, у которого `preloaded` уже лежат в кэше подсказок.
        fn with_preloaded(sources: &[(&str, &str)], preloaded: &[(&str, &str)]) -> Arc<Self> {
            let mut net = Arc::into_inner(Self::new(sources)).unwrap();
            net.preloaded =
                preloaded.iter().map(|(u, s)| ((*u).to_owned(), (*s).to_owned())).collect();
            Arc::new(net)
        }

        /// Пик одновременности за прогон.
        fn peak_inflight(&self) -> usize {
            self.inflight.lock().map(|g| g.1).unwrap_or(0)
        }

        /// Сколько раз спрашивали именно этот URL.
        fn calls_for(&self, url: &str) -> usize {
            self.calls
                .lock()
                .map(|c| c.iter().filter(|u| u.as_str() == url).count())
                .unwrap_or(0)
        }

        /// Всего запросов.
        fn total_calls(&self) -> usize {
            self.calls.lock().map(|c| c.len()).unwrap_or(0)
        }
    }

    impl lumen_core::ext::JsFetchProvider for GraphFetch {
        fn fetch_preloaded(&self, url: &str) -> Option<lumen_core::ext::JsFetchResult> {
            self.preloaded.get(url).map(|text| lumen_core::ext::JsFetchResult {
                status: 200,
                status_text: "OK".into(),
                headers: vec![],
                body: text.clone().into_bytes(),
                url: url.to_string(),
            })
        }

        fn fetch_sync(
            &self,
            url: &str,
            _method: &str,
        ) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
            if let Ok(mut c) = self.calls.lock() {
                c.push(url.to_owned());
            }
            if let Ok(mut g) = self.inflight.lock() {
                g.0 += 1;
                g.1 = g.1.max(g.0);
            }
            // Окно, внутри которого параллельные запросы успевают пересечься.
            // Без задержки быстрый ответ может завершиться раньше, чем воркер
            // рядом успеет войти в свой запрос, и пик остался бы единицей даже
            // при работающем предзаборе.
            std::thread::sleep(std::time::Duration::from_millis(40));
            let body = self.sources.get(url).cloned();
            if let Ok(mut g) = self.inflight.lock() {
                g.0 -= 1;
            }
            match body {
                Some(text) => Ok(lumen_core::ext::JsFetchResult {
                    status: 200,
                    status_text: "OK".into(),
                    headers: vec![],
                    body: text.into_bytes(),
                    url: url.to_string(),
                }),
                None => Ok(lumen_core::ext::JsFetchResult {
                    status: 404,
                    status_text: "Not Found".into(),
                    headers: vec![],
                    body: Vec::new(),
                    url: url.to_string(),
                }),
            }
        }
    }

    /// Рантайм с установленным DOM и сетевым двойником — так же, как это
    /// делает оболочка: `install_dom` кладёт провайдер и в шим, и в загрузчик
    /// модулей.
    fn rt_with_fetch(provider: Arc<GraphFetch>) -> V8JsRuntime {
        use lumen_dom::Document;
        use std::sync::Mutex;
        let rt = V8JsRuntime::new().unwrap();
        let doc = Arc::new(Mutex::new(Document::new()));
        let p: Arc<dyn lumen_core::ext::JsFetchProvider> = provider;
        rt.install_dom(
            doc,
            "https://example.com/app/",
            Some(p),
            None,
            None,
            None,
            None,
            None, None,
            None,
            None,
            false, None)
        .unwrap();
        rt
    }

    #[test]
    fn v8_module_graph_loads_from_network() {
        // Базовый случай code-split бандла: ни один чанк заранее не
        // зарегистрирован, всё приезжает по сети.
        let net = GraphFetch::new(&[
            (
                "https://example.com/app/main.js",
                "import { a } from './a.js'; export const m = a;",
            ),
            ("https://example.com/app/a.js", "export const a = 'chunk';"),
        ]);
        let rt = rt_with_fetch(Arc::clone(&net));
        rt.eval_module(
            "import { m } from 'https://example.com/app/main.js'; globalThis.__net = m;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__net").unwrap(), JsValue::String("chunk".into()));
    }

    #[test]
    fn v8_module_graph_takes_modulepreloaded_bytes() {
        // BUG-1116: модуль, который `<link rel=modulepreload>` уже забрал,
        // загрузчик берёт из кэша подсказок, а не вторым GET.
        let net = GraphFetch::with_preloaded(
            &[(
                "https://example.com/app/main.js",
                "import { a } from './a.js'; export const m = a;",
            )],
            &[("https://example.com/app/a.js", "export const a = 'preloaded';")],
        );
        let rt = rt_with_fetch(Arc::clone(&net));
        rt.eval_module(
            "import { m } from 'https://example.com/app/main.js'; globalThis.__pre = m;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__pre").unwrap(), JsValue::String("preloaded".into()));
        assert_eq!(net.calls_for("https://example.com/app/a.js"), 0);
        assert_eq!(net.calls_for("https://example.com/app/main.js"), 1);
    }

    #[test]
    fn v8_module_graph_siblings_fetched_in_parallel() {
        // Гейт предзабора — не время, а ОДНОВРЕМЕННОСТЬ: три соседних импорта
        // одного уровня обязаны уехать в сеть одним заходом. Последовательный
        // загрузчик (резолв-колбэк ходит за каждым импортом сам) не может дать
        // пик больше единицы ни при каком стечении обстоятельств.
        let net = GraphFetch::new(&[
            (
                "https://example.com/app/main.js",
                "import { a } from './a.js'; import { b } from './b.js'; \
                 import { c } from './c.js'; export const m = a + b + c;",
            ),
            ("https://example.com/app/a.js", "export const a = 1;"),
            ("https://example.com/app/b.js", "export const b = 2;"),
            ("https://example.com/app/c.js", "export const c = 4;"),
        ]);
        let rt = rt_with_fetch(Arc::clone(&net));
        rt.eval_module(
            "import { m } from 'https://example.com/app/main.js'; globalThis.__par = m;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__par").unwrap(), JsValue::Number(7.0));
        assert!(
            net.peak_inflight() >= 2,
            "уровень графа должен забираться одним заходом, пик одновременности = {}",
            net.peak_inflight()
        );
    }

    #[test]
    fn v8_module_graph_fetches_each_url_once() {
        // Ромб: `shared.js` импортируют оба соседа. Предзабор не имеет права
        // ни сходить за ним дважды, ни собрать второй экземпляр модуля —
        // иначе его тело выполнилось бы два раза.
        let net = GraphFetch::new(&[
            (
                "https://example.com/app/main.js",
                "import { l } from './left.js'; import { r } from './right.js'; \
                 export const m = l + r;",
            ),
            (
                "https://example.com/app/left.js",
                "import { s } from './shared.js'; export const l = s;",
            ),
            (
                "https://example.com/app/right.js",
                "import { s } from './shared.js'; export const r = s;",
            ),
            (
                "https://example.com/app/shared.js",
                "globalThis.__runs = (globalThis.__runs || 0) + 1; export const s = 5;",
            ),
        ]);
        let rt = rt_with_fetch(Arc::clone(&net));
        rt.eval_module(
            "import { m } from 'https://example.com/app/main.js'; globalThis.__diamond = m;",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__diamond").unwrap(), JsValue::Number(10.0));
        assert_eq!(rt.eval("globalThis.__runs").unwrap(), JsValue::Number(1.0));
        assert_eq!(net.calls_for("https://example.com/app/shared.js"), 1);
        assert_eq!(net.total_calls(), 4);
    }

    #[test]
    fn v8_module_graph_missing_child_reports_error() {
        // Отказ сети предзабор гасит молча — ошибку обязан выдать резолв-колбэк,
        // ровно как без предзабора.
        let net = GraphFetch::new(&[(
            "https://example.com/app/main.js",
            "import { gone } from './gone.js'; export const m = gone;",
        )]);
        let rt = rt_with_fetch(Arc::clone(&net));
        let err = rt
            .eval_module("import { m } from 'https://example.com/app/main.js';")
            .unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("gone.js"), "ошибка должна называть модуль: {msg}");
        // Второй заход за уже отказавшим модулем не делается.
        assert_eq!(net.calls_for("https://example.com/app/gone.js"), 1);
    }

    #[test]
    fn v8_dynamic_import_graph_loads_from_network() {
        // Тот же путь, но вход — динамический `import()`: у code-split
        // приложения именно он тянет чанки.
        let net = GraphFetch::new(&[
            (
                "https://example.com/app/lazy.js",
                "import { dep } from './dep.js'; export const v = dep;",
            ),
            ("https://example.com/app/dep.js", "export const dep = 'lazy';"),
        ]);
        let rt = rt_with_fetch(Arc::clone(&net));
        rt.eval_module(
            "import('https://example.com/app/lazy.js').then(m => { globalThis.__lazy = m.v; });",
        )
        .unwrap();
        assert_eq!(rt.eval("globalThis.__lazy").unwrap(), JsValue::String("lazy".into()));
    }

    // ── import.meta ──────────────────────────────────────────────────────────

    #[test]
    fn v8_import_meta_url_is_module_specifier() {
        let rt = rt();
        let specifier = "https://example.com/mymod.js";
        rt.register_module_source(specifier, "export const u = import.meta.url;");
        rt.eval_module(&format!("import {{ u }} from '{specifier}'; globalThis.__url = u;"))
            .unwrap();
        assert_eq!(rt.eval("globalThis.__url").unwrap(), JsValue::String(specifier.into()));
    }

    #[test]
    fn v8_import_meta_resolve_relative() {
        let rt = rt();
        let specifier = "https://example.com/app/main.js";
        rt.register_module_source(specifier, "export const r = import.meta.resolve('./utils.js');");
        rt.eval_module(&format!("import {{ r }} from '{specifier}'; globalThis.__res = r;"))
            .unwrap();
        assert_eq!(
            rt.eval("globalThis.__res").unwrap(),
            JsValue::String("https://example.com/app/utils.js".into())
        );
    }

    /// BUG-1135: `import.meta.resolve()` parses like `new URL(s, import.meta.url)`
    /// — root-relative, `../`, absolute — and applies the import map.
    #[test]
    fn v8_import_meta_resolve_follows_url_parser_and_import_map() {
        let rt = rt();
        let map = ImportMap::parse(r#"{ "imports": { "react": "/vendor/react.js" } }"#).unwrap();
        rt.set_import_map(map);
        let specifier = "https://example.com/sub/dir/m.js";
        rt.register_module_source(
            specifier,
            "const m = import.meta; export const r = [\
             m.resolve('/abs/x.js'), m.resolve('../up.js'), m.resolve('./a/../b.js'),\
             m.resolve('https://cdn.test/y.js'), m.resolve('react')].join(' ');",
        );
        rt.eval_module(&format!("import {{ r }} from '{specifier}'; globalThis.__res = r;"))
            .unwrap();
        assert_eq!(
            rt.eval("globalThis.__res").unwrap(),
            JsValue::String(
                "https://example.com/abs/x.js https://example.com/sub/up.js \
                 https://example.com/sub/dir/b.js https://cdn.test/y.js \
                 https://example.com/vendor/react.js"
                    .into()
            )
        );
    }

    /// BUG-1135: an unmapped bare specifier is a `TypeError`, not the name echoed back.
    #[test]
    fn v8_import_meta_resolve_bare_specifier_throws_type_error() {
        let rt = rt();
        let specifier = "https://example.com/bare.js";
        rt.register_module_source(
            specifier,
            "let r; try { r = import.meta.resolve('lodash'); } \
             catch (e) { r = e instanceof TypeError ? 'TypeError' : String(e); } \
             export { r };",
        );
        rt.eval_module(&format!("import {{ r }} from '{specifier}'; globalThis.__res = r;"))
            .unwrap();
        assert_eq!(rt.eval("globalThis.__res").unwrap(), JsValue::String("TypeError".into()));
    }

    #[test]
    fn v8_import_meta_env_mode_is_production() {
        let rt = rt();
        let specifier = "https://example.com/env.js";
        rt.register_module_source(specifier, "export const mode = import.meta.env.MODE;");
        rt.eval_module(&format!("import {{ mode }} from '{specifier}'; globalThis.__mode = mode;"))
            .unwrap();
        assert_eq!(
            rt.eval("globalThis.__mode").unwrap(),
            JsValue::String("production".into())
        );
    }
}
