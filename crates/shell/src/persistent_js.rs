//! The shell's persistent JS context: the [`PersistentJs`] abstraction and its
//! one implementation, [`V8PersistentJs`].
//!
//! The trait is what keeps a JS context alive *between* renders — its closures
//! hold the same `Arc<Mutex<Document>>` as `LayoutSource::document`, so an
//! event-driven DOM mutation is visible to the next relayout without a page
//! reload. Moved out of `main.rs` by the SPLIT track (batch SH-3a); behaviour
//! and signatures are unchanged.

use crate::*;

/// CSSOM-6 (BUG-490): computed CSS styles per `(node, pseudo-element name)` —
/// local alias (rather than depending on `lumen_js::PseudoComputedStyles`) to
/// keep this trait engine-agnostic, matching [`Self::update_custom_properties`]'s
/// own inline `HashMap` param.
type PseudoComputedStyles = lumen_layout::PseudoComputedStyles;

/// LONGTASK-1 (W3C Long Tasks API §3.1): a UI-thread task running at least
/// this long qualifies as a `longtask`/contributes to a `long-animation-frame`
/// `PerformanceEntry`. Matches every shipping implementation's threshold.
pub(crate) const LONGTASK_THRESHOLD_MS: f64 = 50.0;

/// Shell-local abstraction over a persistent JS context that survives between
/// renders. The JS DOM closures hold a reference to the same
/// `Arc<Mutex<Document>>` as `LayoutSource::document`, so event-driven DOM
/// mutations are visible to the next relayout without a full page reload.
// BUG-171 этап 2: `Send` нужен, чтобы готовый JS-хэндл (`QuickJsRuntime` —
// `Send + Sync` по ADR-014/B-1), созданный финальным pipeline на фоновом потоке,
// пересылался обратно на UI-поток внутри `LoadEvent::RenderDone`.
//
// ADR-016 M2.2c-2b: `Sync` добавлен, чтобы хэндл можно было держать за
// `Arc<dyn PersistentJs>` и **разделять** между UI-потоком и движковым потоком на
// время миграции `js_ctx` на движковый поток (см. `EngineJsState`). Все методы
// уже берут `&self`, а `QuickJsRuntime` — `Send + Sync` (все вызовы туннелируются
// на выделенный JS-поток через `SyncSender`, ADR-014), поэтому `Sync` держится
// без `unsafe`. UI-сторонний `Arc`-клон удаляется в M2.2c-2d.
/// BUG-493: the page's share of the shell's paint cascade, readable from any
/// thread. With the engine thread on (ADR-023, default) the JS handle lives
/// engine-side and `Lumen::js_ctx` is empty on the UI thread, so
/// `refresh_dynamic_css` could never see CSSOM edits or adopted sheets through
/// it; this handle is cached UI-side by `set_js_ctx` in both modes, like the
/// lock-free flags.
pub(crate) trait CascadeFeed: Send + Sync {
    /// Generation of the page's CSSOM edit log — changes on every
    /// `insertRule`/`deleteRule`/`.style` write to a `<style>`/`<link>` sheet
    /// and when edits are dropped.
    fn cssom_epoch(&self) -> u64;
    /// `sheet` plus the page's CSSOM edits and the rules of `<style>`
    /// elements filled only through `insertRule`; `None` when there is
    /// nothing to lay in.
    fn patch_cascade(&self, sheet: &lumen_css_parser::Stylesheet) -> Option<lumen_css_parser::Stylesheet>;
    /// See [`PersistentJs::document_adopted_fingerprint`].
    fn document_adopted_fingerprint(&self) -> u64;
    /// See [`PersistentJs::document_adopted_stylesheet`].
    fn document_adopted_stylesheet(&self) -> Option<lumen_css_parser::Stylesheet>;
}

#[cfg(feature = "v8")]
impl CascadeFeed for lumen_js::v8_runtime::CascadeSource {
    fn cssom_epoch(&self) -> u64 {
        lumen_js::v8_runtime::CascadeSource::cssom_epoch(self)
    }
    fn patch_cascade(&self, sheet: &lumen_css_parser::Stylesheet) -> Option<lumen_css_parser::Stylesheet> {
        lumen_js::v8_runtime::CascadeSource::patch_cascade(self, sheet)
    }
    fn document_adopted_fingerprint(&self) -> u64 {
        lumen_js::v8_runtime::CascadeSource::document_adopted_fingerprint(self)
    }
    fn document_adopted_stylesheet(&self) -> Option<lumen_css_parser::Stylesheet> {
        lumen_js::v8_runtime::CascadeSource::document_adopted_stylesheet(self)
    }
}

pub(crate) trait PersistentJs: Send + Sync {
    /// Evaluate a JS script (event handler dispatch, rAF tick, etc.).
    fn eval_js(&self, script: &str);
    /// Evaluate `script` and return its result as a JSON string (SDC-1b
    /// `AutomationCommand::Eval` — unlike `eval_js`, the value is not discarded).
    fn eval_js_value(&self, script: &str) -> Result<String, String>;
    /// Evaluate `script` and report the completion value only if it is a JS
    /// *string* primitive — `None` for anything else (`undefined`, an object,
    /// a number...). GAP-NAVCTX (BUG-884): HTML LS §7.4.5 `javascript:` URL
    /// navigation replaces the document with the completion value only when
    /// it is a string; `eval_js_value`'s JSON round-trip can't make that
    /// distinction (`to_json_string()` maps both a real string and, say,
    /// `undefined`/`null` through quoting/`"null"`, losing the type).
    fn eval_js_completion(&self, script: &str) -> Result<Option<String>, String>;
    /// The script-side animation model as a JSON array (`resource://x-animations`,
    /// MCP-TOTAL-S5d) — played non-CSS Animations with their target node,
    /// animated properties and play state. Read-only. `"[]"` when the runtime
    /// does not expose the model.
    fn animations_dump(&self) -> String {
        "[]".to_string()
    }
    /// Листы страницы как JSON-массив (`resource://x-stylesheets`,
    /// MCP-TOTAL-S5f) — по одной записи на лист `document.styleSheets`.
    /// Read-only. `"[]"` when the runtime does not expose the model.
    fn stylesheets_dump(&self) -> String {
        "[]".to_string()
    }
    /// Consume any navigation request placed by JS during the last `eval_js`.
    fn take_navigate_request(&self) -> Option<JsNavigateRequest>;
    /// Drain `NavigateEvent` intercept results queued since the last call.
    fn take_nav_intercept_result(&self) -> Vec<(bool, bool)>;
    /// Drain all navigation updates queued by JS since the last call.
    fn take_nav_updates(&self) -> Vec<(u8, String, String, String)>;
    /// Fire `navigatesuccess` event on `window.navigation`.
    fn fire_navigate_success(&self);
    /// Fire `navigateerror` event on `window.navigation`.
    fn fire_navigate_error(&self);
    /// Fire `currententrychange` event on `window.navigation`.
    fn fire_current_entry_change(&self);
    /// Drain all expired JS timers (setTimeout/setInterval).
    ///
    /// Called each `about_to_wait`. Timer callbacks run synchronously inside
    /// the JS context and may themselves schedule further timers or navigation.
    fn tick_timers(&self);
    /// WPT-RUN-15: сдвинуть детерминированные часы до `ms` (виртуальное время
    /// headless-снимка); `false`, если часы реальные. По умолчанию — нет часов.
    fn advance_deterministic_clock(&self, _ms: f64) -> bool {
        false
    }
    /// PERF-14: settle in-flight `fetch()` requests for a runtime with no
    /// event loop behind it (headless one-shot modes) — see
    /// `lumen_js::v8_runtime::V8JsRuntime::settle_pending_fetches`. Returns
    /// how many were still in flight when `budget` ran out. Default: nothing
    /// to settle.
    fn settle_pending_fetches(&self, _budget: std::time::Duration) -> usize {
        0
    }
    /// Take the next timer wakeup deadline as Unix epoch ms, clearing the stored
    /// value.  Returns `None` if no timers are pending after the last tick.
    fn take_timer_wakeup(&self) -> Option<f64>;
    /// BUG-480 срез 8: есть ли в ящиках моста неразобранные конверты,
    /// адресованные ЭТОМУ контексту (кросс-фреймовые postMessage/события/
    /// RunScript). Шелл держит короткий poll-дедлайн, пока хоть один живой
    /// контекст отвечает «да» — иначе доставка после затихания страницы ждёт
    /// случайного пробуждения цикла. Default для движков без моста.
    fn frame_transport_pending(&self) -> bool {
        false
    }
    /// BUG-480 срез 25: забрать (и сбросить) флаг «этот под-документ мутирован
    /// МОСТОМ» — родитель писал в него через `contentDocument`/фасады
    /// (setAttribute/appendChild/…) в СВОЁМ изоляте, поэтому обычный
    /// [`Self::take_dom_dirty`] ребёнка такую мутацию не видит: она прошла
    /// мимо его собственных нативов. Default `false` для движков без моста
    /// (`NullPersistentJs`, минимальные тестовые изоляты).
    fn take_frame_dom_dirty(&self) -> bool {
        false
    }
    /// Returns `true` if JS mutated the DOM since the last call, clearing the flag.
    ///
    /// Called after each rAF pass in `RedrawRequested`; when `true`, a relayout
    /// must happen before the next paint to reflect DOM changes.
    fn take_dom_dirty(&self) -> bool;
    /// BUG-341 S7: drain the page-side DOM-mutation tracker since the last
    /// call — feeds `lumen_layout::style::restyle_root_set_for_node_change`
    /// so `Lumen::try_relayout_raf_incremental` can take the incremental-
    /// cascade path (`layout_mutation_incremental_restyle`) instead of a full
    /// cascade for JS DOM mutations.
    ///
    /// Default (used by engines without a tracker — `NullPersistentJs`):
    /// no touched nodes but `unattributed: true`, forcing the caller to fall
    /// back to a full cascade — preserves those engines' existing behaviour
    /// exactly.
    fn take_dom_touched(&self) -> DomTouchedSummary {
        DomTouchedSummary { changes: Vec::new(), unattributed: true, ..Default::default() }
    }
    /// BUG-272/BUG-306 diagnostics: JS engine heap `(total_heap_size,
    /// used_heap_size)` in bytes; `(-1, -1)` when the runtime does not expose
    /// it. `V8PersistentJs` overrides this via `V8JsRuntime::debug_heap_stats`.
    fn debug_js_heap(&self) -> (i64, i64) {
        (-1, -1)
    }
    /// Run all pending `requestAnimationFrame` callbacks with `timestamp_ms`.
    ///
    /// Called in `RedrawRequested` before paint. Callbacks may register new rAF
    /// callbacks (animation loop); use `take_raf_pending` to detect this.
    fn run_animation_frame(&self, timestamp_ms: f64);
    /// Returns `true` if `requestAnimationFrame` was called since the last
    /// `take_raf_pending`, clearing the flag.
    ///
    /// Shell requests another redraw when this returns `true` so animation loops
    /// continue without busy-polling.
    fn take_raf_pending(&self) -> bool;
    /// Non-consuming peek: `true` if rAF callbacks are queued (does not clear).
    ///
    /// Used by the vsync gate: check without consuming so the signal is not lost
    /// when the gate defers firing to the next frame.
    fn has_raf_pending(&self) -> bool;
    /// ADR-016 M2.3: shared, lock-free handle to the rAF-pending flag.
    ///
    /// Returns `None` for runtimes that do not expose it (default). The
    /// `v8` runtime returns a clone of its `Arc<AtomicBool>`, letting the
    /// UI thread read the flag without a blocking engine-thread `query` — the
    /// scheduling read must never serialize behind an in-flight (long) JS turn.
    fn raf_pending_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// ADR-016 M2.3: shared, lock-free handle to the DOM-dirty flag (companion
    /// to [`Self::raf_pending_flag`]). `None` when unsupported (default).
    fn dom_dirty_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// THREAD-9 срез 5: флаг «страница слушает `navigate`». `None` — не
    /// поддерживается (по умолчанию): shell считает, что слушатель есть.
    fn navigate_listeners_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// COMPAT-HANG: учёт долгих задач рантайма (плашка «страница не отвечает»).
    /// `None` — не поддерживается (по умолчанию).
    fn stall_handle(&self) -> Option<lumen_core::script_stall::StallHandle> {
        None
    }
    /// BUG-935 S80: сброс набора затронутых узлов ([`Self::take_dom_touched`]),
    /// который UI-поток может звать сам, не ставя запрос в очередь движкового
    /// потока. `None` — не поддерживается (по умолчанию).
    ///
    /// BUG-935 срез 81: трекер не сбрасывается — читатель держит свою отметку эпохи
    /// (`V8JsRuntime::dom_changes_reader`), и флаш движкового потока видит всё.
    fn dom_touched_drain(&self) -> Option<DomTouchedDrain> {
        None
    }
    /// PERF-RELAYOUT-JOB: acked-вариант [`Self::dom_touched_drain`] для
    /// off-thread relayout-заданий — `None`, когда трекера нет (по умолчанию).
    fn dom_touched_ack_reader(&self) -> Option<DomTouchedAckReader> {
        None
    }
    /// BUG-935 срез 94: оболочка дописала в DOM презентационные атрибуты
    /// `width`/`height` узлам `nids` (`apply_intrinsic_size`) мимо JS — трекер
    /// мутаций сам этого не видит, и флаш движкового потока оставил бы узлам
    /// прежний стиль. Default no-op: движок без трекера и так идёт полным каскадом.
    fn note_shell_attr_writes(&self, _nids: &[u32]) {}

    /// Record a single shell-side attribute write (`data-lumen-*-open`
    /// sentinels for `:open`) into the page's DOM-touch tracker, so the next
    /// cascade/restyle sees the node as dirty — same channel
    /// [`Self::note_shell_attr_writes`] uses for intrinsic `width`/`height`.
    #[allow(dead_code)]
    fn note_shell_attr_write(&self, _nid: u32, _attr: &str) {}
    /// BUG-935 S43: shared, lock-free handle to a flag set `true` once the
    /// page has read `getComputedStyle(el, pseudoElt)`/`computedStyleMap()`'s
    /// pseudo-element path — lets the embedder skip
    /// `lumen_layout::collect_pseudo_computed_styles` (S37's measured cost)
    /// on every relayout of a page that never reads it. `None` for runtimes
    /// that do not expose it (default) — the embedder then always collects,
    /// same as before this slice.
    fn pseudo_styles_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// BUG-935 S43: sibling of [`Self::pseudo_styles_needed_flag`] for
    /// `lumen_layout::collect_custom_properties`, set by
    /// `_lumen_get_custom_property`/`_lumen_get_computed_style_entries`.
    fn custom_props_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// BUG-935 S44: sibling of [`Self::pseudo_styles_needed_flag`] for
    /// `lumen_layout::collect_computed_styles` itself, set by
    /// `_lumen_get_computed_style`/`_lumen_get_computed_style_entries`/
    /// `_lumen_request_scroll` (the one non-`getComputedStyle`-family reader,
    /// S42's consumer audit).
    fn computed_styles_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// Push a fresh snapshot of layout bounding rects into the JS runtime.
    ///
    /// Called after every `relayout_page`. The JS side uses this for
    /// `getBoundingClientRect`, `ResizeObserver`, and `IntersectionObserver`.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_layout_rects(&self, rects: HashMap<u32, [f32; 4]>);
    /// Push a fresh snapshot of per-fragment client rects (BUG-1007).
    ///
    /// Called alongside [`Self::update_layout_rects`], same tree the shell
    /// just built. The JS side uses this for `getClientRects()`/`getBoxQuads()` —
    /// one rect per CSS fragment (visual line, for a multi-line plain inline
    /// element) instead of [`Self::update_layout_rects`]'s single union rect.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_client_rects(&self, rects: HashMap<u32, Vec<[f32; 4]>>);
    /// Push a fresh snapshot of static sticky geometry (BUG-1468) — the stuck
    /// shift of `getBoundingClientRect` for a `position: sticky` box inside a
    /// scroll container. Called alongside [`Self::update_layout_rects`]; the
    /// scroll offsets are read live from the scroll-state cache, so this map is
    /// scroll-independent.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_sticky_geoms(&self, geoms: HashMap<u32, lumen_layout::StickyGeom>);
    /// Push a fresh `LayoutBox` tree snapshot for `document.elementFromPoint`/
    /// `elementsFromPoint` (BUG-464/BUG-477).
    ///
    /// Called alongside [`Self::update_layout_rects`], same tree the shell
    /// just built — so a hit test agrees with the geometry `getBoundingClientRect`
    /// already reports.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_hit_test_tree(&self, tree: Arc<lumen_layout::LayoutBox>);
    /// Update the current viewport dimensions in the JS runtime.
    ///
    /// Called after every resize and on initial load.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_viewport_size(&self, width: f32, height: f32);
    /// Update the current page zoom factor (Ctrl+=/Ctrl+-/Ctrl+0). Call
    /// alongside [`Self::update_viewport_size`] — same cadence, same cheap
    /// write. No longer backs `window.visualViewport.scale` as of GAP-VVPORT
    /// срез 3 — see [`Self::update_meta_viewport_scale`].
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_zoom_factor(&self, zoom: f32);
    /// Update `<meta name=viewport initial-scale>` of the current document
    /// (GAP-VVPORT срез 3), backing `window.visualViewport.scale`/`width`/
    /// `height`. Call alongside [`Self::update_zoom_factor`] — both are pushed
    /// from the same relayout snapshot. `1.0` when the page has no viewport
    /// meta or omits `initial-scale`.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_meta_viewport_scale(&self, scale: f32);
    /// CSSOM-7 (BUG-977): push the page's current cascade for the
    /// synchronous same-tick flush (CSSOM-4/BUG-493's `maybe_flush`), which
    /// the interactive shell never fed before this — `FlushHandles::stylesheet`
    /// stayed `None` there, silencing the `overflow: clip` scroll zeroing and
    /// `getComputedStyle`/`sheet` reads a script performs in the same turn
    /// it just mutated style. Call alongside [`Self::update_computed_styles`]
    /// whenever the cascade is (re)built — the `Arc` clone is as cheap as
    /// [`Self::update_viewport_size`]'s write, no relayout triggered here.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn update_stylesheet(&self, sheet: Arc<lumen_css_parser::Stylesheet>);
    /// BUG-1306: push the page's loaded `@font-face` web fonts so the
    /// synchronous same-tick flush measures with them (not bundled Inter).
    /// Called when a font finishes loading. Default no-op covers the
    /// non-QuickJS builds and `NullPersistentJs`.
    #[allow(dead_code)]
    fn update_web_fonts(&self, _fonts: Vec<lumen_paint::WebFontFace>) {}
    /// Call `_lumen_deliver_resize_observers()` and
    /// `_lumen_deliver_intersection_observers()` in JS.
    ///
    /// Must be called after `update_layout_rects` so that observers read fresh
    /// geometry. Called by the shell after every `relayout_page`.
    #[allow(dead_code)] // called only from #[cfg(feature = "v8")] blocks
    fn deliver_layout_observers(&self);
    /// Register lazy images for deferred IntersectionObserver-style proximity loading.
    ///
    /// Called once after the initial page load with `(node_id, url)` pairs for every
    /// `<img loading="lazy">` element.  Subsequent proximity checks happen via
    /// `deliver_lazy_images()` after each relayout.
    #[allow(dead_code)]
    fn register_lazy_images(&self, pairs: &[(u32, &str)]);
    /// Push decoded `<img>` bitmaps `(nid, Arc<Image>, cross_origin)` into the JS
    /// canvas drawImage store.
    ///
    /// Call after `fetch_and_decode_images` so `drawImage(imgElement, …)` works.
    /// The `Arc` is shared with the decoded-image cache — no pixel copy (BUG-272
    /// срез 20). `cross_origin` — GAP-CANVASORIGIN: taints a canvas that draws
    /// this bitmap. Default no-op covers non-QuickJS builds and `NullPersistentJs`.
    #[allow(dead_code)]
    fn register_img_bitmaps(&self, _bitmaps: Vec<(u32, Arc<lumen_image::Image>, bool)>) {}
    /// Register a single decoded `<img>` bitmap without clearing the store —
    /// BUG-938: the one-shot [`Self::register_img_bitmaps`] only covers images
    /// the initial parse pass saw. A script-inserted `<img>` or a script `src`
    /// re-point decodes later, through the streaming/dynamic pipeline
    /// (`page_load.rs`'s `apply_stream_intrinsic_sizes`), which calls this
    /// per-image instead. `tainted` — GAP-CANVASORIGIN, same meaning as
    /// [`Self::register_img_bitmaps`]'s bool.
    #[allow(dead_code)]
    fn set_img_bitmap(&self, _nid: u32, _image: Arc<lumen_image::Image>, _tainted: bool) {}
    /// Check registered lazy images against the current viewport and enqueue load
    /// requests for those within the lazy-load margin (1 viewport ahead of the fold).
    ///
    /// Must be called after `deliver_layout_observers` (fresh rects in JS).
    #[allow(dead_code)]
    fn deliver_lazy_images(&self);
    /// LONGTASK-1: report a slow relayout frame (>= 50ms) through the Long
    /// Animation Frames API's `_lumen_deliver_long_animation_frame` binding
    /// (`crates/js/src/long_animation_frames.rs`, installed but previously
    /// never called — Phase 1 of that module's doc comment).
    ///
    /// `duration_ms` is the whole UI-thread `relayout` span (style + layout +
    /// display-list build + JS-observer delivery, `relayout.rs`'s
    /// `frame_start`). The engine has no render/style/layout sub-phase
    /// breakdown outside `--trace-nav` (`lumen_core::trace::span`, off in a
    /// normal run), so `renderStart`/`styleAndLayoutStart` collapse to the
    /// frame's own start rather than carrying a real breakdown — an accepted
    /// approximation, same spirit as this module's other synchronous
    /// `deliver_*` calls. Default no-op: only `V8PersistentJs` has a runtime
    /// to deliver into.
    #[allow(dead_code)]
    fn deliver_long_animation_frame(&self, _duration_ms: f64) {}
    /// Drain lazy image load requests queued by JS since the last call.
    ///
    /// Returns `(node_id, url)` pairs for images that entered the lazy-load margin.
    #[allow(dead_code)]
    fn take_lazy_image_requests(&self) -> Vec<(u32, String)>;
    /// BUG-480 срез 2: зарегистрировать загруженный под-документ `<iframe>` в
    /// JS-контексте родителя — после этого `iframe.contentWindow`/
    /// `contentDocument` из скриптов родителя видят фасады под-документа
    /// (`crates/js/src/frame_bridge.rs`).
    ///
    /// Вызывается из [`load_frame_sub_documents`] дважды: до скриптов
    /// ребёнка без `peer` (BUG-1198, `frame_ancestry.rs`) и после них — с
    /// `peer`, **до** диспатча trusted `load` на хосте. `name` — значение
    /// атрибута `name` хоста (ключ именованного доступа `window[name]`,
    /// срез 3). `accessible=false`
    /// (cross-origin / opaque sandbox) регистрирует биндинг без доступа к
    /// содержимому: `contentWindow` есть, `contentDocument` — `null`.
    /// `peer` — BUG-979: хэндл РЕБЁНКА для синхронного кросс-изолятного
    /// чтения/вызова его реальных глобалов из фасада `winFacade` (не только
    /// фиксированный IDL-набор); `None`, если у ребёнка нет своего рантайма
    /// (загрузка провалилась) — фасад в этом случае остаётся на прежнем
    /// поведении (только IDL-набор). `opaque` — BUG-1198: у ребёнка
    /// непрозрачное происхождение (`sandbox` без `allow-same-origin`), его
    /// сообщения приходят с `origin === "null"`. Связи ребёнка с предками
    /// ставит не этот трейт, а `frame_ancestry.rs` — прямо на рантайме
    /// ребёнка, до его первого скрипта. Default no-op покрывает сборки без v8.
    #[allow(clippy::too_many_arguments)]
    fn register_iframe_document(
        &self,
        _host_nid: u32,
        _doc: Arc<Mutex<Document>>,
        _url: &str,
        _name: Option<&str>,
        _accessible: bool,
        _opaque: bool,
        _peer: Option<Arc<dyn lumen_js::frame_peer_bridge::FramePeerBridge>>,
    ) {
    }
    /// BUG-979: this context's OWN handle, for a PEER's registry to store as
    /// the `peer` argument above — `frames.rs` calls this on `parent_js`/
    /// `child_js` at each `register_*_document` call site rather than reaching
    /// into a concrete `V8PersistentJs` itself (which it never sees, only the
    /// trait object). `None` for a context with no `FramePeerBridge` (default
    /// covers non-v8 builds).
    fn frame_peer_bridge(&self) -> Option<Arc<dyn lumen_js::frame_peer_bridge::FramePeerBridge>> {
        None
    }
    /// FRAME-остаток (contentWindow.eval): забрать начальный about:blank-кадр
    /// хоста — документ и рантайм, заведённый первым чтением
    /// `contentWindow.eval`. `spawn_frame` зовёт для iframe без `src`/`srcdoc`:
    /// такой кадр не навигируется никогда, и загрузка обязана ПОДХВАТИТЬ
    /// документ начального кадра (состояние из `eval` и мутаций через
    /// `contentDocument` переживает «загрузку»), а не заменять свежим пустым.
    /// `None` — рантайма у кадра ещё нет (обычная загрузка идёт старым путём).
    /// Default `None` — у движка без моста начальных кадров нет.
    fn take_initial_frame_document(
        &self,
        _host_nid: u32,
    ) -> Option<(
        std::sync::Arc<std::sync::Mutex<Document>>,
        std::sync::Arc<lumen_js::v8_runtime::V8JsRuntime>,
    )> {
        None
    }
    /// Deliver a PerformancePaintTiming entry to JS PerformanceObservers.
    ///
    /// `name` is `"first-paint"` or `"first-contentful-paint"`;
    /// `start_ms` is the DOMHighResTimeStamp relative to performance.timeOrigin.
    /// Calls `_lumen_deliver_paint_entry(name, start_ms)` in QuickJS.
    #[allow(dead_code)]
    fn deliver_paint_timing(&self, name: &str, start_ms: f64);
    /// Deliver a PerformanceNavigationTiming entry to JS PerformanceObservers.
    ///
    /// Called after a page load completes. `url` is the navigation URL;
    /// `duration_ms` is total load time (Navigation Timing L2 §4.2 `duration`).
    /// `detail_json` is [`crate::nav_timing::detail_json`]'s output — real
    /// redirect/response/DOM-lifecycle fields, honestly stubbed where
    /// `lumen-network` has no per-phase breakdown (BUG-640; see that
    /// module's doc comment for exactly which). Calls
    /// `_lumen_deliver_perf_entry('navigation', url, 0.0, duration_ms, detail_json)`.
    fn deliver_nav_timing(&self, url: &str, duration_ms: f64, detail_json: &str);
    /// Hand a batch of engine-issued subresource loads to the page's Resource
    /// Timing buffer (BUG-839).
    ///
    /// `rows_json` is the array [`crate::resource_timing::rows_to_json`] builds.
    /// A batch rather than one call per load because the loads arrive on
    /// worker threads while this runs once per event-loop step: a page pulling
    /// forty images would otherwise cost forty JS hops in one tick.
    fn deliver_resource_timings(&self, rows_json: &str);
    /// Deliver a LargestContentfulPaint entry to JS PerformanceObservers.
    ///
    /// Called when a large content element (>500px²) is rendered.
    /// `element_id` = NID; `size` = area in pixels; `render_time_ms` = render completion timestamp.
    #[allow(dead_code)]
    fn deliver_lcp_entry(&self, element_id: u32, size: u32, start_ms: f64, render_time_ms: f64);
    /// Deliver a LayoutShift entry to JS PerformanceObservers (CLS metric).
    ///
    /// Called when layout shift is detected during reflow (shift >5px).
    /// `value` = fractional shift distance; `sources` = the shifted elements
    /// behind the score plus their pre-/post-shift geometry, largest impact
    /// first (§4.2 attribution, capped at five); `had_input` = whether user
    /// input occurred recently.
    fn deliver_layout_shift(&self, value: f64, sources: &[crate::layout_shift::LayoutShiftSource], had_input: bool);
    /// Push a fresh snapshot of computed CSS styles into the JS runtime.
    ///
    /// Called after every `relayout_page`. The JS side uses this for
    /// `window.getComputedStyle()` and CSS property reads.
    #[allow(dead_code)]
    fn update_computed_styles(&self, styles: HashMap<u32, lumen_layout::StyleMap>);
    /// Merge per-frame animated `opacity`/`transform` overrides into the
    /// computed-style snapshot in place (GAP-CSSANIM срез 3), so
    /// `getComputedStyle()` reflects the live interpolated value during an
    /// active CSS transition/animation.
    ///
    /// Called once per frame, right after the schedulers tick — same
    /// single-delivery-point shape as `deliver_transition_events`/
    /// `deliver_animation_events`, but this patches the snapshot directly
    /// rather than dispatching an event: `getComputedStyle()` reads the
    /// snapshot synchronously and has no listener to notify. `patches` maps
    /// node index -> property name -> computed CSS text, e.g.
    /// `{5: {"opacity": "0.5"}}`.
    #[allow(dead_code)]
    fn patch_animated_computed_styles(&self, patches: &HashMap<u32, HashMap<String, String>>);
    /// Push a fresh snapshot of computed CSS *pseudo-element* styles into the
    /// JS runtime (CSSOM-6/BUG-490), keyed by `(node, pseudo name)` —
    /// `"before"`/`"after"`/`"first-line"`/`"first-letter"`.
    ///
    /// Published from every place that publishes [`Self::update_computed_styles`]
    /// — a page whose pseudo-element styles are never pushed sees
    /// `getComputedStyle(el, pseudoElt)` fall back to answering "" for every
    /// property, same as before this snapshot existed.
    #[allow(dead_code)]
    fn update_pseudo_computed_styles(&self, styles: PseudoComputedStyles);
    /// Push a fresh snapshot of resolved CSS custom properties into the JS
    /// runtime (BUG-732).
    ///
    /// Published from every place that publishes computed styles — the two
    /// snapshots are the two halves of what `window.getComputedStyle()` can
    /// answer, and a page that gets only the first reports `""` for every
    /// `var()`-declared value.
    #[allow(dead_code)]
    fn update_custom_properties(&self, props: HashMap<u32, Arc<HashMap<String, String>>>);
    /// Push a fresh per-`<style>`/`<link rel=stylesheet>` node registry into
    /// the JS runtime (CSSOM-1 срез 3). Backs `document.styleSheets`/
    /// `element.sheet`/`CSSStyleSheet.cssRules` — published from the same
    /// places as [`Self::update_computed_styles`], whenever the cascade
    /// (and so this registry) is (re)built.
    #[allow(dead_code)]
    fn update_stylesheet_nodes(&self, entries: Vec<lumen_css_parser::StylesheetNodeEntry>);
    /// CSSOM-5 срез 2 (BUG-897): cheap change detector for
    /// `document.adoptedStyleSheets` — changes whenever the list or any
    /// member sheet's content/`disabled` flag changes. Read by
    /// `refresh_dynamic_css`/`parse_and_layout` to decide whether the page
    /// cascade needs the adopted content re-merged.
    #[allow(dead_code)]
    fn document_adopted_fingerprint(&self) -> u64;
    /// CSSOM-5 срез 2: merged content of `document.adoptedStyleSheets`'s
    /// enabled sheets, in list order. `None` when nothing is adopted (or
    /// everything adopted is disabled).
    #[allow(dead_code)]
    fn document_adopted_stylesheet(&self) -> Option<lumen_css_parser::Stylesheet>;
    /// BUG-493: thread-free handle to what the page contributes to the
    /// shell's paint cascade — see [`CascadeFeed`]. `None` when unsupported
    /// (default).
    fn cascade_feed(&self) -> Option<Arc<dyn CascadeFeed>> {
        None
    }
    /// Advance `document.readyState` to `"interactive"` and fire
    /// `readystatechange` + `DOMContentLoaded` on `document`.
    ///
    /// Call after HTML is fully parsed and inline scripts have run.
    #[allow(dead_code)]
    fn notify_dom_content_loaded(&self);
    /// Advance `document.readyState` to `"complete"` and fire
    /// `readystatechange` on `document` + `load` on `window`.
    ///
    /// Call after all subresources (images, fonts) are decoded and registered.
    #[allow(dead_code)]
    fn notify_window_loaded(&self);
    /// LOAD-3A: исполнить скачавшийся внешний классический `async`-скрипт страницы
    /// (`document.currentScript`, `window.onerror`, `load`/`error` на его элементе).
    /// Зовётся уже после разбора и `DOMContentLoaded`.
    fn run_async_script(&self, script: &crate::scripts::ResolvedScript);
    /// Notify all registered `MediaQueryList` instances that the viewport or
    /// user preferences changed (CSS Media Queries L4 §4.2). Each MQL whose
    /// `matches` flipped fires a `change` event on its listeners.
    ///
    /// Must be called after `update_viewport_size` so JS reads consistent
    /// dimensions. Shell calls it after every `relayout_page` and any
    /// `prefers-color-scheme`, `prefers-reduced-motion` or `forced-colors` toggle.
    #[allow(dead_code)]
    fn deliver_media_query_changes(
        &self,
        width: f32,
        height: f32,
        prefers_dark: bool,
        reduced_motion: bool,
        forced_colors: bool,
    );
    /// Poll all live `WebSocket` instances and deliver queued events to JS.
    ///
    /// Must be called on every event-loop step so that `onopen`/`onmessage`/
    /// `onclose`/`onerror` handlers fire promptly. Calls `_lumen_pump_websockets()`
    /// which drains `_lumen_ws_poll()` for every open handle.
    #[allow(dead_code)]
    fn pump_websockets(&self);
    /// Poll all live `EventSource` instances and deliver queued SSE events to JS.
    ///
    /// Must be called on every event-loop step so that `onopen`/`onmessage`/
    /// `onerror` handlers fire promptly. Calls `_lumen_pump_sse()` which drains
    /// `_lumen_sse_poll()` for every open handle (HTML Living Standard §9.2).
    #[allow(dead_code)]
    fn pump_sse(&self);
    /// Deliver messages posted by Web Worker threads to their `Worker` JS instances.
    ///
    /// Must be called on every event-loop tick alongside `tick_timers()` so that
    /// `onmessage` / `addEventListener('message', fn)` handlers fire promptly.
    #[allow(dead_code)]
    fn pump_workers(&self);
    /// Deliver messages posted to same-origin `BroadcastChannel` instances.
    ///
    /// Must be called on every event-loop tick alongside `pump_workers()` so
    /// that `onmessage` / `addEventListener('message', fn)` handlers fire when
    /// another context (tab/worker) broadcasts on a shared channel name.
    #[allow(dead_code)]
    fn pump_broadcast_channels(&self);
    /// Deliver messages posted by `SharedWorker` threads to this page's ports.
    ///
    /// Must be called on every event-loop tick alongside `pump_workers()` so that
    /// each client `port`'s `onmessage` / `addEventListener('message', fn)` fires
    /// when a shared worker replies (WHATWG HTML §10.2).
    #[allow(dead_code)]
    fn pump_shared_workers(&self);
    /// Drive queued `<audio>`/`<video>` load/error polling forward by one step.
    ///
    /// BUG-1033: must be called on every event-loop tick alongside
    /// `pump_websockets`/`pump_sse` so that every media element on the page
    /// resolves its load/error state in one fixed, deterministic order —
    /// instead of each element's own independent `setInterval` racing the
    /// real wall-clock response time of the background decoder thread.
    /// Calls `_lumen_pump_media()` (`crates/js/src/audio_element.rs`,
    /// `crates/js/src/shim/video_element.js`).
    #[allow(dead_code)]
    fn pump_media(&self);
    /// BUG-480 срез 4: разобрать ящик кросс-фреймовых postMessage
    /// (`crates/js/src/frame_bridge.rs`) и доставить адресованные этому
    /// контексту сообщения как MessageEvent в window.onmessage /
    /// addEventListener('message'). Вызывается на каждом тике рядом с
    /// pump_broadcast_channels — и у страницы, и у хэндлов фреймов.
    #[allow(dead_code)]
    fn pump_frame_messages(&self) {}
    /// COMPAT-HANG этап 2: тот же набор помп, что `tick_timers` + `pump_*`
    /// выше, но без блокировки вызывающего потока на чужом рантайме. Для
    /// фоновых вкладок и фреймов: их таймерные колбэки живут в собственном
    /// изоляте на собственном потоке, и синхронный `eval` с зависшим скриптом
    /// навсегда замораживал бы UI-поток — плашке «страница не отвечает»
    /// некому показаться. `frame_messages` включает `pump_frame_messages`
    /// (фреймам нужен, фоновым вкладкам — нет, как и раньше).
    ///
    /// Отложенные результаты помп (таймерные пробуждения, nav-запросы фреймов)
    /// читаются на СЛЕДУЮЩЕМ пассе цикла событий — задача о своём окончании
    /// будит оболочку. Default — прежний блокирующий порядок вызовов.
    #[allow(dead_code)]
    fn pump_detached(&self, frame_messages: bool) {
        self.tick_timers();
        self.pump_websockets();
        self.pump_sse();
        self.pump_media();
        self.pump_workers();
        self.pump_broadcast_channels();
        self.pump_shared_workers();
        if frame_messages {
            self.pump_frame_messages();
        }
    }
    /// Drain OS notification requests queued by `new Notification(...)` in JS.
    ///
    /// Shell calls this in `about_to_wait` and forwards each entry to
    /// `notification::show_os_notification`. Returns an empty vec when no
    /// notifications were created since the last drain.
    #[allow(dead_code)]
    fn take_notification_requests(&self) -> Vec<(String, String)>;
    /// Drain permission prompts raised by the page (`"notifications"`,
    /// UX-PERMISSIONS-2); the shell asks the user and settles the promises.
    fn take_permission_requests(&self) -> Vec<String>;
    /// Purge JS-side per-node caches for nodes that have been detached from
    /// the DOM and have zero live JS references.
    ///
    /// Calls `_lumen_gc_collect(nids)` in QuickJS, which removes event-listener
    /// and input-value entries from `_lumen_listeners` / `_input_values` for
    /// the supplied node IDs.  Called by the shell's idle GC tick.
    #[allow(dead_code)]
    fn gc_collect(&self, dead_nids: &[u32]);
    /// Drain popup window requests queued by JS `window.open(...)`.
    ///
    /// Returns `(url, target, width_px, height_px, token)` tuples. Shell opens
    /// a new tab navigated to `url` for each entry. `token` (GAP-NAVCTX срез
    /// 4, BUG-797) is the `window_messaging` handle the opener's returned
    /// `WindowProxy` stub was minted with — the shell resolves it to the new
    /// tab's real id (`lumen_js::window_messaging::resolve_token`) so a
    /// `postMessage` the opener already queued still finds it. The trailing
    /// `bool` (GAP-NAVCTX срез 11, BUG-797) is `true` when `features` carried
    /// `noopener`/`noreferrer` — the shell must then skip
    /// `window_messaging::arm_pending_opener` for this popup. Returns an
    /// empty vec between `window.open()` calls. The last `bool`
    /// (UX-USER-ACTIVATION) is `true` for a call the user-activation gate
    /// already blocked: `window.open()` returned `null`, nothing may be opened,
    /// the shell only records `url` for the blocked-popup indicator.
    #[allow(dead_code)]
    fn take_window_open_requests(&self) -> Vec<(String, String, u32, u32, u32, bool, bool)>;
    /// PRISM-21: Drain `location.origin` of every `autoplay` start the site
    /// permission gate blocked since the last call; non-empty opens
    /// `#autoplayBar`.
    #[allow(dead_code)]
    fn take_autoplay_blocks(&self) -> Vec<String>;
    /// Drain `console.log/warn/error` messages buffered in the JS runtime.
    ///
    /// Each entry is `(level, text)` where level is 0=log, 1=warn, 2=error.
    /// Called by the shell in `about_to_wait` to feed the DevTools console panel.
    /// Returns an empty vec when no console calls have been made since last drain.
    #[allow(dead_code)]
    fn take_console_messages(&self) -> Vec<(u8, String)>;
    /// PRISM-8: banners the cookie-banner shim closed since the last drain.
    ///
    /// Called by the shell in `about_to_wait`; the total feeds the settings
    /// row's «Закрыто» counter.
    #[allow(dead_code)]
    fn take_cookie_banner_closed(&self) -> u64;
    /// Push a fresh snapshot of per-node scroll state into the JS runtime.
    ///
    /// Maps NodeId index → `[scroll_x, scroll_y, scroll_width, scroll_height]`.
    /// Called after every `relayout_page` so JS reads `scrollTop`/`scrollLeft`/
    /// `scrollWidth`/`scrollHeight` consistently.
    #[allow(dead_code)]
    fn update_scroll_states(&self, states: HashMap<u32, [f32; 4]>);
    /// Drain programmatic scroll requests queued by JS (`scrollTo`/`scrollBy`/
    /// `scrollIntoView`/`scrollTop=`).
    ///
    /// Returns `(node_id, target_scroll_x, target_scroll_y)` tuples. Shell
    /// applies each via `set_scroll_position()`. Empty when none are pending.
    #[allow(dead_code)]
    fn take_scroll_requests(&self) -> Vec<(u32, f32, f32)>;
    /// CSS Overflow L5 §3.1.8 «eventual scroll position»: финальные позиции
    /// активных smooth-анимаций шима (`container NodeId::raw()` → `(tx, ty)`).
    /// Зеркало состояния, не очередь — пусто, когда анимаций нет. Шелл
    /// подмешивает её в `scroll_offsets` при подсчёте `scroll_marker_relations`.
    fn smooth_scroll_targets(&self) -> Vec<(u32, f32, f32)> {
        Vec::new()
    }
    /// Drain `history.pushState` / `history.replaceState` URL-update notifications.
    ///
    /// Each entry is `(is_push, url, new_state_json)` where `is_push = true`
    /// means `pushState` (adds a same-document entry to nav_back) and `false`
    /// means `replaceState` (updates the displayed URL only).
    #[allow(dead_code)]
    fn take_history_url_updates(&self) -> Vec<(bool, String, String)>;
    /// Drain `history.go(n)` / `back` / `forward` traversal deltas queued by JS.
    ///
    /// Each `delta` (negative = back, positive = forward) is applied by the shell
    /// to its real `nav_back`/`nav_fwd` stacks via `Lumen::navigate_by`, which
    /// delivers the destination popstate or reload. The shell is the single
    /// authority for traversal; the JS `HistoryState` is only a read-cache.
    #[allow(dead_code)]
    fn take_history_traversals(&self) -> Vec<i32>;
    /// Fire a `popstate` event in JS for a same-document back/forward navigation.
    ///
    /// `state_json` is the already-serialised state for the destination entry.
    /// `url` is the virtual address-bar URL to restore (may be empty).
    /// Calls `_lumen_deliver_popstate(state_json, url)` via `eval_js`.
    #[allow(dead_code)]
    fn fire_popstate(&self, state_json: &str, url: &str);
    /// Fire `pagereveal` on `window` (HTML LS §7.11.9): the new document is about to be
    /// shown for the first time. `with_transition` — a cross-document view transition is
    /// running, so `event.viewTransition` is its `ViewTransition`, else `null`.
    #[allow(dead_code)]
    fn fire_page_reveal(&self, with_transition: bool) {
        self.eval_js(&format!(
            "if(typeof _lumen_vt_pagereveal==='function')_lumen_vt_pagereveal({with_transition})"
        ));
    }
    /// Fire a page-lifecycle event (`pageshow` / `pagehide`) on `window`
    /// (HTML Living Standard §8.6 — back/forward cache).
    ///
    /// `event` is `"pageshow"` or `"pagehide"` (always a fixed literal supplied
    /// by the shell — never user data). `persisted` is the `PageTransitionEvent`
    /// `.persisted` flag: `true` when the page was/will be retained in bfcache
    /// (restorable without a reload), `false` for a fresh load or a discarded
    /// page. Delivered via `_lumen_fire_page_lifecycle` in the JS shim.
    #[allow(dead_code)]
    fn fire_page_lifecycle(&self, event: &str, persisted: bool) {
        self.eval_js(&format!(
            "_lumen_fire_page_lifecycle('{event}', {persisted})"
        ));
    }
    /// Run the spec's «unload a document» steps on the outgoing page
    /// (HTML LS §7.4.6): `pagehide` → `visibilityState = 'hidden'` → `unload`.
    ///
    /// `persisted` is the `PageTransitionEvent` flag AND the salvageable state:
    /// `true` means the shell retained the document (parked/frozen), so `unload`
    /// must NOT fire; `false` means the document is discarded and `unload` does.
    /// Delivered via `_lumen_unload_document` in the JS shim. BUG-834.
    #[allow(dead_code)]
    fn unload_document(&self, persisted: bool) {
        self.eval_js(&format!("_lumen_unload_document({persisted})"));
    }
    /// Run the spec's «prompt to unload a document» steps (HTML LS §7.4.5) —
    /// dispatch `beforeunload` on the outgoing page.
    ///
    /// The page's answer is not read here: the user-initiated navigations ask
    /// through [`Self::beforeunload_wants_prompt`] first (UX-DIALOGS) and only
    /// fall back to this when that query had no answer in time. See BUG-834 and
    /// `_lumen_fire_beforeunload` in the JS shim.
    #[allow(dead_code)]
    fn fire_beforeunload(&self) {
        self.eval_js("_lumen_fire_beforeunload()");
    }
    /// UX-DIALOGS: dispatch `beforeunload` and report whether the page asks the
    /// user to confirm leaving (it set `returnValue`/`preventDefault()` and has
    /// had a user gesture). The handlers have run once by the time this returns.
    fn beforeunload_wants_prompt(&self) -> bool {
        matches!(self.eval_js_value("_lumen_beforeunload_wants_prompt()").as_deref(), Ok("true"))
    }
    /// Drain dirty `<canvas>` 2D pixel buffers for upload to the renderer.
    ///
    /// Returns `(node_index, width, height, rgba)` for every canvas drawn to
    /// since the last drain. Shell registers each as
    /// `Renderer::register_image("canvas:{nid}", ...)` and requests a repaint.
    /// Returns an empty vec when no canvas was drawn (HTML LS §4.12.4).
    #[allow(dead_code)]
    fn flush_canvas_updates(&self) -> Vec<(u32, u32, u32, Vec<u8>)>;
    /// Hand the Houdini paint worklet the `background-image: paint()` layers of the
    /// laid-out page (replaces the previous set). Default: no paint worklet.
    fn set_paint_jobs(&self, _jobs: Vec<lumen_core::PaintRequest>) {}
    /// Run the paint worklet over the jobs of [`Self::set_paint_jobs`] and drain the
    /// bitmaps it (re)drew as `(image key, width, height, rgba)`; empty when nothing
    /// changed since the last call. Default: no paint worklet.
    fn flush_paint_images(&self) -> Vec<lumen_core::PaintImage> {
        Vec::new()
    }
    /// Drain script-constructed `FontFace`s that became render-eligible since
    /// the last call (FONTLOAD-6, BUG-467): `.load()` validated their bytes
    /// while already a member of some `FontFaceSet`. Each entry is
    /// `(family, weight, style, decoded_sfnt_bytes)`; shell registers it into
    /// `page_font_registry` and triggers the FOUT→FOIT relayout swap, the
    /// same one a background CSS `@font-face` fetch triggers via
    /// `LoadEvent::FontLoaded`.
    #[allow(dead_code)]
    fn take_pending_scripted_font_faces(&self) -> Vec<lumen_js::ScriptedFontFaceEntry>;
    /// Drain fullscreen requests queued by `element.requestFullscreen()` and
    /// `document.exitFullscreen()` (WHATWG Fullscreen §4).
    ///
    /// Each entry is `(enter, nid)`: `enter = true` means enter OS fullscreen
    /// for the element with the given node index; `false` means exit fullscreen
    /// (`nid` is ignored). Shell calls `window.set_fullscreen(Borderless)` /
    /// `window.set_fullscreen(None)` accordingly.
    #[allow(dead_code)]
    fn take_fullscreen_requests(&self) -> Vec<(bool, u32)>;
    /// Drain `CSSAnimation` clock commands queued by a script's `cancel()` /
    /// `play()` / `startTime`/`currentTime`/`finish()` (CSSANIM-MODEL-2 срез S4).
    ///
    /// Shell drains these right before its per-frame `AnimationScheduler::tick`
    /// and applies each with `AnimationScheduler::apply_cmd`: the painted frame
    /// follows the animation's own clock instead of the scheduler's.
    #[allow(dead_code)]
    fn take_css_motion_cmds(&self) -> Vec<lumen_js::CssMotionCmd> {
        Vec::new()
    }
    /// Drain CSS View Transition events from `document.startViewTransition`.
    ///
    /// Shell drains these in `about_to_wait`: `Begin` captures old display list,
    /// `End` triggers relayout and starts 300 ms cross-fade.
    #[allow(dead_code)]
    fn take_view_transition_events(&self) -> Vec<ViewTransitionEvent>;
    /// Drain print requests emitted by `window.print()` (W-2).
    ///
    /// Shell drains these in `about_to_wait`: each entry triggers print-preview
    /// dialog or direct PDF export.
    #[allow(dead_code)]
    fn take_print_requests(&self) -> Vec<lumen_js::PrintRequest>;
    /// Drain page-level scroll requests from JS `window.scrollTo` / `window.scrollBy`.
    ///
    /// Returns `(target_y, smooth)` pairs where `smooth` indicates whether the scroll
    /// should be animated (CSS Scroll Behavior L1).
    #[allow(dead_code)]
    fn take_page_scroll_requests(&self) -> Vec<(f32, bool)>;
    /// Synchronize the current page scroll position (`window.scrollY`) into the JS runtime.
    ///
    /// Called after scroll updates to keep JS reads of `window.scrollY` accurate.
    ///
    /// Returns `true` when the value actually differs from the one the runtime
    /// held — i.e. when CSSOM-View §14 «run the scroll steps» must fire a
    /// `scroll` event for the viewport this frame (BUG-821). The comparison
    /// lives in the runtime rather than in the shell on purpose: the previous
    /// position must be per-*document*, so a navigation that resets `scroll_y`
    /// hands the fresh runtime its own zero instead of firing a phantom
    /// `scroll` on the new document.
    #[allow(dead_code)]
    fn set_page_scroll_y(&self, y: f32) -> bool;
    /// Drain the horizontal page scroll request of `window.scrollTo` /
    /// `scrollIntoView` (SMOOTH-SCROLL): the last instant `x` since the
    /// previous drain. Smooth sequences arrive as one such request per frame.
    #[allow(dead_code)]
    fn take_page_scroll_x_request(&self) -> Option<f32>;
    /// `x` twin of [`Self::set_page_scroll_y`] (`window.scrollX`); `true` when
    /// the applied horizontal position moved since the previous push.
    #[allow(dead_code)]
    fn set_page_scroll_x(&self, x: f32) -> bool;
    /// Adjust the QuickJS GC based on the tab's lifecycle tier (10L).
    ///
    /// `level` encodes aggressiveness: 0 = Soft (active tab, reset threshold),
    /// 1 = Moderate (T1 background, one GC cycle), 2 = Aggressive (T2+ background,
    /// full GC + lowered threshold to keep heap small during long idle).
    #[allow(dead_code)]
    fn run_gc_pass(&self, level: u8);
    /// Push viewport scroll progress into all active root-viewport `ScrollTimeline` instances.
    ///
    /// `progress_y` = block-axis fraction `[0.0, 1.0]` (scroll_y / max_scroll_y).
    /// `progress_x` = inline-axis fraction `[0.0, 1.0]` (scroll_x / max_scroll_x).
    ///
    /// Called after each scroll update in `RedrawRequested` step 1. Drives
    /// CSS Scroll-Driven Animations L1 §3 (CSS Scroll-Driven Animations Level 1).
    #[allow(dead_code)]
    fn deliver_scroll_progress(&self, progress_y: f32, progress_x: f32);

    /// Fire a non-bubbling `scroll` Event on the element identified by `nid`.
    ///
    /// Called after every overflow-container scroll-position change (both
    /// wheel-driven and JS-programmatic). Per WHATWG HTML §8.1.6.2.
    #[allow(dead_code)]
    fn fire_element_scroll(&self, nid: u32);

    /// Fire a non-bubbling `scroll` Event on the `window` object.
    ///
    /// Called whenever the page-level scroll position changes.
    /// Per WHATWG HTML §8.1.6.2.
    #[allow(dead_code)]
    fn fire_window_scroll(&self);

    /// Fire a non-bubbling `scrollend` Event on the element identified by `nid`
    /// (CSSOM-View §14). Called once an overflow container has *finished*
    /// scrolling; both its scroll paths are instant, so that is the same frame
    /// as [`Self::fire_element_scroll`].
    #[allow(dead_code)]
    fn fire_element_scrollend(&self, nid: u32);

    /// Fire a non-bubbling `load` Event on the `<img>` identified by `nid` and
    /// record its decoded pixel size (HTML LS §4.8.3 `naturalWidth`/
    /// `naturalHeight`, §4.8.4.3 timing). Called once the shell's decode
    /// pipeline (eager or lazy) has a usable `Image` for that node.
    #[allow(dead_code)]
    fn fire_image_load(&self, nid: u32, natural_width: u32, natural_height: u32);

    /// Fire a non-bubbling `error` Event on the `<img>` identified by `nid`
    /// (HTML LS §4.8.4.3). Called once the shell's decode pipeline gives up on
    /// that node's `src` (fetch or decode failure). Per spec, `complete`
    /// becomes `true` here too — the load attempt is over, not still pending.
    #[allow(dead_code)]
    fn fire_image_error(&self, nid: u32);

    /// Dispatch a `securitypolicyviolation` Event for a blocked fetch
    /// directive (CSP3 §5.5) — `directive` is the violated directive name
    /// (`"img-src"`, …), `blocked_uri` the request URL that was denied,
    /// `original_policy` the raw policy text (`SecurityPolicyViolationEvent.
    /// originalPolicy`). GAP-CSPENF срез 4: first caller outside the
    /// script-src path (see `crates/shell/src/csp_enforce.rs`).
    #[allow(dead_code)]
    fn fire_csp_violation(&self, directive: &str, blocked_uri: &str, original_policy: &str);

    /// Whether the viewport owes a `scrollend` on this rendering update
    /// (BUG-822). Delegates to the runtime, which holds the debt per document —
    /// see `V8JsRuntime::page_scrollend_due` for the `moved`/`settled` contract.
    #[allow(dead_code)]
    fn page_scrollend_due(&self, moved: bool, settled: bool) -> bool;

    /// Fire a non-bubbling `scrollend` Event on the `window` object
    /// (CSSOM-View §14), once page scrolling has come to a stop.
    #[allow(dead_code)]
    fn fire_window_scrollend(&self);

    /// Fire a non-bubbling, non-cancelable `resize` Event on the `window`
    /// object (HTML LS §7.4.4 «Firing events using the resize algorithm»).
    ///
    /// FRAME-1: called whenever a sub-document's viewport (its `<iframe>`
    /// host box, per HTML LS §4.8.5) actually changes size — the frame
    /// counterpart of `WindowEvent::Resized` on the top-level page.
    #[allow(dead_code)]
    fn fire_window_resize(&self);

    /// Deliver a batch of `content-visibility: auto` state changes to JS as
    /// `contentvisibilityautostatechange` events (CSS Contain L2 §4.1, BUG-852).
    ///
    /// `payload` is a JSON array of `[node_index, skipped]` pairs in tree order.
    #[allow(dead_code)]
    fn deliver_cv_state_changes(&self, payload: &str);

    /// Deliver a batch of CSS Transitions L1 §3 lifecycle events to JS as
    /// `TransitionEvent`s (`transitionrun`/`transitionstart`/`transitionend`/
    /// `transitioncancel`, GAP-CSSANIM срез 1).
    ///
    /// `payload` is a JSON array of `[node_index, kind, property_name,
    /// elapsed_time]` tuples, `kind` one of `"run"`/`"start"`/`"end"`/`"cancel"`.
    #[allow(dead_code)]
    fn deliver_transition_events(&self, payload: &str);

    /// Deliver a batch of CSS Animations L1 §4.5.1 lifecycle events to JS as
    /// `AnimationEvent`s (`animationstart`/`animationiteration`/`animationend`/
    /// `animationcancel`, GAP-CSSANIM срез 2).
    ///
    /// `payload` is a JSON array of `[node_index, kind, animation_name,
    /// elapsed_time]` tuples, `kind` one of `"start"`/`"iteration"`/`"end"`/
    /// `"cancel"`.
    #[allow(dead_code)]
    fn deliver_animation_events(&self, payload: &str);

    /// Advance the SMIL timing model one frame (GAP-SMIL, SVG Animation §3).
    ///
    /// Unlike CSS transitions/animations, SMIL's active-interval bookkeeping
    /// and `beginEvent`/`repeatEvent`/`endEvent` dispatch live entirely in
    /// the JS shim (`_lumen_tick_smil`, `crates/js/src/svg.rs`) — the timing
    /// model is DOM-structural (target = parent element, no ComputedStyle
    /// involvement), so there is nothing for a Rust-side scheduler to own.
    /// `now_s` is the same rAF timestamp (seconds) CSS transitions tick with.
    /// The JS side no-ops in a single boolean check when no `<animate>`/
    /// `<set>`/`<animateTransform>`/`<animateMotion>` element has ever been
    /// constructed, so this call is free on pages without SMIL.
    #[allow(dead_code)]
    fn tick_smil(&self, now_s: f32);

    /// Pause the JS event loop (T0 → T1 lifecycle transition).
    ///
    /// Sets `document.visibilityState = "hidden"`, fires `visibilitychange`.
    /// Called when a tab is sent to background in `switch_tab`.
    /// No-op default for runtimes that don't support it.
    #[allow(dead_code)]
    fn pause_event_loop(&self) {}

    /// Resume the JS event loop (T1 → T0 lifecycle transition).
    ///
    /// Sets `document.visibilityState = "visible"`, fires `visibilitychange`.
    /// Called when a background tab is brought to foreground in `switch_tab`.
    /// No-op default for runtimes that don't support it.
    #[allow(dead_code)]
    fn unpause_event_loop(&self) {}

    /// Drain JS focus requests queued by `_lumen_request_focus` / `_lumen_request_blur`.
    ///
    /// `None` = clear focus (blur); `Some(nid)` = focus that node. Populated by
    /// `showModal()` (focus autofocus descendant or dialog) and `close()` (restore
    /// previous focus). Shell applies each to `self.focused_node` and requests a
    /// relayout so `:focus` / `:focus-within` CSS rules update.
    #[allow(dead_code)]
    fn take_focus_requests(&self) -> Vec<Option<u32>> { Vec::new() }

    /// Drain UA-picker requests queued by `_lumen_request_picker`
    /// (`showPicker()` on `<select>`/picker-capable `<input>`). Each entry is
    /// a node index; the shell opens the matching native picker.
    #[allow(dead_code)]
    fn take_picker_requests(&self) -> Vec<u32> { Vec::new() }

    /// Close a `<dialog>` as a result of a `<form method="dialog">` submission.
    ///
    /// Calls `dialog.close(return_value)` in the JS runtime so the `close` event
    /// fires and `returnValue` is updated. `dialog_nid` is the dialog's node index;
    /// `return_value` is the submit button's `value` attribute (empty string if none).
    #[allow(dead_code)]
    fn fire_dialog_close(&self, _dialog_nid: u32, _return_value: &str) {}

    /// Notify the JS runtime that the shell moved keyboard focus to a new node.
    ///
    /// Runs the shim's focus-update steps (BUG-381): sets `document.activeElement`,
    /// fires `blur`/`focusout`/`focus`/`focusin` and updates `_lumen_last_focused_nid`
    /// so `showModal()` can record it for restoration when the dialog closes.
    /// `nid = None` means focus was cleared. Idempotent — echoing a focus the page
    /// itself just requested via `element.focus()` dispatches nothing.
    #[allow(dead_code)]
    fn notify_focus_changed(&self, _nid: Option<u32>) {}

    /// BUG-1458: the shell's hit test moved the pointer onto another node
    /// (`None` = off the page). Keeps the engine thread's `:hover` mirror in
    /// step, so `matches(':hover')` and `getComputedStyle()` see the state the
    /// painted frame already shows.
    #[allow(dead_code)]
    fn notify_hover_changed(&self, _nid: Option<u32>) {}

    /// CSS `:active`: the shell's pressed-element target changed (mouse
    /// press/release or a held Space/Enter). `keyboard` mirrors
    /// `active_from_keyboard` — Selectors L4 §9.2 propagates `:active` to
    /// ancestors only for the pointing-device clause. Keeps the engine
    /// thread's `:active` mirror in step so `matches(':active')`/
    /// `querySelector` resolve it without a layout pass.
    #[allow(dead_code)]
    fn notify_active_changed(&self, _nid: Option<u32>, _keyboard: bool) {}

    /// CSS UI L4 §3.3: the shell's input modality flipped between keyboard
    /// and pointer. Keeps the engine thread's `:focus-visible` mirror in step,
    /// so `matches(':focus-visible')` and `getComputedStyle()` agree with the
    /// painted relayout's `set_keyboard_focus`.
    #[allow(dead_code)]
    fn notify_keyboard_focus(&self, _keyboard: bool) {}

    /// CSS Overflow L5 §3.3: the shell's scroll-control pseudo-element focus
    /// changed — `(origin node index, PseudoKind as u8, container node index)`.
    /// `None` = no marker/button focused. Mirrors `set_pseudo_focus` on the
    /// painted relayout so `::scroll-marker:focus`/`:focus-visible` and the
    /// element-level `:focus*` guards resolve same-tick.
    #[allow(dead_code)]
    fn notify_pseudo_focus(&self, _pf: Option<(u32, u8, u32)>) {}

    /// CSS Overflow L5 §2.1: the shell's explicit `::scroll-marker`
    /// current-target map (`container.raw()` → `target.raw()`) — pushed on
    /// every mutation and relayout commit so the engine thread resolves
    /// `:target-*` relations over its own fresh tree each flush.
    #[allow(dead_code)]
    fn notify_scroll_marker_targets(&self, _targets: HashMap<u32, u32>) {}

    /// Whether a style snapshot pushed by a relayout job was computed under a
    /// different interactive state (hover/focus/active/modality) than this
    /// runtime's live mirrors — see
    /// `V8JsRuntime::interactive_snapshot_stale`. Default `false`: runtimes
    /// without interactive mirrors never go stale.
    #[allow(dead_code)]
    fn interactive_snapshot_stale(
        &self,
        _snapshot: lumen_js::v8_runtime::InteractiveStyleSnapshot,
    ) -> bool {
        false
    }

    /// Re-arm the JS-side style caches after a stale interactive snapshot was
    /// dropped — the next same-tick flush recomputes against the live state.
    /// Default no-op.
    #[allow(dead_code)]
    fn note_stale_interactive_snapshot(&self) {}

    /// Return the node ID of the current pointer capture target, if any.
    ///
    /// Non-consuming: the capture stays active until `take_pointer_capture()`.
    /// Returns `None` when no capture is active.
    /// Default: no capture support (always `None`).
    #[allow(dead_code)]
    fn pointer_capture_nid(&self) -> Option<u32> { None }

    /// Suspend the JS runtime to a heap snapshot for bfcache freeze.
    ///
    /// Called when navigating away from a page to preserve JS state without
    /// serializing the DOM (DOM is serialized separately via Document::to_bytes).
    /// Returns a compressed heap blob or empty vec if suspension fails/too large.
    #[allow(dead_code)] // called only for bfcache freeze
    fn suspend(&mut self) -> SuspendedHeap { SuspendedHeap::default() }
    /// Whether the page has open realtime connections (`WebSocket`/`EventSource`
    /// in `readyState === OPEN`) or registered `unload`/`beforeunload` handlers.
    ///
    /// Both disqualify a page from the full bfcache freeze per HTML Living
    /// Standard §8.6 — [`Lumen::bfcache_eligible`] falls back to the
    /// HTML-snapshot path when this returns `true`. Default `false` (no
    /// blockers) covers runtimes without this introspection.
    #[allow(dead_code)] // called only for bfcache eligibility check
    fn has_bfcache_freeze_blocker(&self) -> bool { false }
    /// Atomically clear and return the current pointer capture target node ID.
    ///
    /// Called by the shell after `pointerup` (implicit release per W3C Pointer Events
    /// L3 §4.1).  Returns `None` if no capture was active.
    #[allow(dead_code)]
    fn take_pointer_capture(&self) -> Option<u32> { None }
}

/// V8-backed [`PersistentJs`] adapter (Ph3 V8 migration S4).
///
/// Methods backed by state wired in `install_dom` (S3 core DOM) delegate to `V8JsRuntime` accessors;
/// methods for subsystems not yet ported to V8 (view transitions, bfcache
/// heap suspend — see `docs/tasks/ph3-v8-migration.md` slices S11) use the
/// trait's own default no-op/empty implementation or a local stub, and start
/// returning real data once their slice lands. Workers (dedicated + shared +
/// service) were wired in S10; pointer capture in S12b-20.
#[cfg(feature = "v8")]
pub(crate) struct V8PersistentJs {
    /// BUG-979: `Arc`-wrapped (not owned by value) so a peer frame's registry
    /// can hold its own clone for [`lumen_js::frame_peer_bridge::FramePeerBridge`]
    /// alongside the `Arc<Mutex<Document>>` it already keeps for the same
    /// lifetime — see `register_iframe_document` below and
    /// `frame_ancestry.rs`, which registers the parent/top slots straight on
    /// the child's runtime.
    pub(crate) rt: Arc<lumen_js::v8_runtime::V8JsRuntime>,
}

/// Build the `_lumen_deliver_popstate(...)` call a same-document traversal
/// evaluates (see `PersistentJs::fire_popstate`).
///
/// Split out of `fire_popstate` so the two argument encodings can be asserted
/// without a live runtime — they are not the same and BUG-829 was exactly that
/// confusion. `state_json` is JSON **text** that the shim parses, so it goes in
/// as a JS string literal; `url` is an ordinary string in single quotes.
#[cfg(feature = "v8")]
pub(crate) fn popstate_eval_source(state_json: &str, url: &str) -> String {
    let escaped = url.replace('\\', "\\\\").replace('\'', "\\'");
    let state_lit =
        serde_json::to_string(state_json).unwrap_or_else(|_| String::from("\"null\""));
    format!("_lumen_deliver_popstate({state_lit}, '{escaped}')")
}

/// LONGTASK-1: shared long-task delivery, factored out so both
/// [`V8PersistentJs::eval_js`] (post-load event/timer/rAF dispatch) and
/// `scripts.rs`'s parser-script executors can report a `longtask` entry the
/// same way. The parser path runs *before* any [`PersistentJs`] handle
/// exists — `run_scripts_with_dom` builds one only after all parser-blocking
/// scripts have already executed — so it never went through `eval_js` above;
/// this was the "начальное исполнение классических `<script>` во время
/// парсинга идёт мимо этой обёртки" gap noted in `docs/state/ROADMAP.md`'s LONGTASK-1
/// entry, now closed by calling this helper directly from `scripts.rs`.
#[cfg(feature = "v8")]
pub(crate) fn deliver_longtask_entry(rt: &lumen_js::v8_runtime::V8JsRuntime, elapsed_ms: f64) {
    use lumen_core::ext::JsRuntime as _;
    if elapsed_ms < LONGTASK_THRESHOLD_MS {
        return;
    }
    let deliver = format!(
        "_lumen_deliver_longtask_entry(performance.now() - {elapsed_ms}, {elapsed_ms})"
    );
    let _ = rt.eval(&deliver);
}

#[cfg(feature = "v8")]
impl PersistentJs for V8PersistentJs {
    fn eval_js(&self, script: &str) {
        use lumen_core::ext::JsRuntime as _;
        // LONGTASK-1: every `eval_js` dispatch is exactly one HTML-spec task
        // (timer/rAF/event-listener/classic-script callback — this is the
        // shell's single chokepoint for all of them, see `PersistentJs`'s doc
        // comment), so timing it here gives Long Tasks API coverage across
        // every task source with one measurement site instead of one per
        // callback. `Instant::now()`/`.elapsed()` mirrors the always-on
        // pattern already used for frame timing (`relayout.rs`'s `frame_start`)
        // rather than the `--trace-nav`-only `lumen_core::trace::span`, since
        // longtask must fire during ordinary live browsing, not just profiling.
        let started = std::time::Instant::now();
        let result = self.rt.eval(script);
        if let Err(e) = &result
            && !matches!(e, lumen_core::JsError::NotImplemented)
        {
            eprintln!("JS event error: {e}");
        }
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        // Delivered through `self.rt.eval` directly (inside the helper), not
        // `self.eval_js`, so this call is never itself measured — it is
        // always cheap (one small literal script), and re-entering the
        // wrapper above would double the (identical) elapsed-time check for
        // no reason.
        deliver_longtask_entry(&self.rt, elapsed_ms);
    }
    fn eval_js_value(&self, script: &str) -> Result<String, String> {
        use lumen_core::ext::JsRuntime as _;
        self.rt
            .eval(script)
            .map(|v| v.to_json_string())
            .map_err(|e| e.to_string())
    }
    fn eval_js_completion(&self, script: &str) -> Result<Option<String>, String> {
        use lumen_core::ext::JsRuntime as _;
        self.rt
            .eval(script)
            .map(|v| match v {
                lumen_core::ext::JsValue::String(s) => Some(s),
                _ => None,
            })
            .map_err(|e| e.to_string())
    }
    fn animations_dump(&self) -> String {
        // `_lumen_animations_dump()` возвращает строковую примитиву — JSON
        // массива; `eval_js_completion` отдаёт её как есть. `eval_js_value`
        // здесь не годится: его `to_json_string` завернул бы строку ещё раз
        // (`"\"[...]\""`), и разбор массива на стороне шелла молча не прошёл бы.
        self.eval_js_completion("_lumen_animations_dump()")
            .ok()
            .flatten()
            .unwrap_or_else(|| "[]".to_string())
    }
    fn stylesheets_dump(&self) -> String {
        // Тот же контракт строковой примитивы, что у `animations_dump` выше.
        self.eval_js_completion("_lumen_stylesheets_dump()")
            .ok()
            .flatten()
            .unwrap_or_else(|| "[]".to_string())
    }
    fn take_navigate_request(&self) -> Option<JsNavigateRequest> {
        self.rt.take_navigate_request().map(|r| match r {
            lumen_js::NavigateRequest::Push(u)    => JsNavigateRequest::Push(u),
            lumen_js::NavigateRequest::Replace(u) => JsNavigateRequest::Replace(u),
            lumen_js::NavigateRequest::Reload     => JsNavigateRequest::Reload,
            lumen_js::NavigateRequest::SubmitForm { form, submitter } =>
                JsNavigateRequest::SubmitForm { form, submitter },
            lumen_js::NavigateRequest::Link { url, target } =>
                JsNavigateRequest::Link { url, target },
        })
    }
    fn take_nav_intercept_result(&self) -> Vec<(bool, bool)> {
        self.rt.take_nav_intercept_result()
    }
    fn take_nav_updates(&self) -> Vec<(u8, String, String, String)> {
        self.rt
            .take_nav_updates()
            .into_iter()
            .map(|(a, url, key, data)| (a as u8, url, key, data))
            .collect()
    }
    fn fire_navigate_success(&self) {
        self.eval_js("if(typeof _lumen_fire_navigate_success==='function')_lumen_fire_navigate_success();");
    }
    fn fire_navigate_error(&self) {
        self.eval_js("if(typeof _lumen_fire_navigate_error==='function')_lumen_fire_navigate_error();");
    }
    fn fire_current_entry_change(&self) {
        self.eval_js("if(typeof _lumen_fire_currententrychange==='function')_lumen_fire_currententrychange();");
    }
    fn tick_timers(&self) {
        self.eval_js("_lumen_tick_timers()");
    }
    fn advance_deterministic_clock(&self, ms: f64) -> bool {
        self.rt.advance_deterministic_clock(ms)
    }
    fn settle_pending_fetches(&self, budget: std::time::Duration) -> usize {
        self.rt.settle_pending_fetches(budget)
    }
    fn deliver_long_animation_frame(&self, duration_ms: f64) {
        // `renderStart`/`styleAndLayoutStart` collapse to the frame's own
        // start — see the trait doc comment on the missing sub-phase
        // breakdown. `_s` names the shared expression so it's computed once
        // in JS rather than reading `performance.now()` twice (rendering and
        // style/layout are approximated as starting at the same instant, but
        // a second read a few microseconds apart would make that look like a
        // real, if tiny, measured gap).
        self.eval_js(&format!(
            "(function(){{var _s=performance.now()-{duration_ms};\
             _lumen_deliver_long_animation_frame(_s,{duration_ms},_s,_s,0,-1,null);}})()"
        ));
    }
    fn take_timer_wakeup(&self) -> Option<f64> {
        self.rt.take_timer_wakeup()
    }
    fn frame_transport_pending(&self) -> bool {
        self.rt.frame_transport_pending()
    }
    fn take_dom_dirty(&self) -> bool {
        self.rt.take_dom_dirty()
    }
    fn take_frame_dom_dirty(&self) -> bool {
        self.rt.take_frame_dom_dirty()
    }
    fn take_dom_touched(&self) -> DomTouchedSummary {
        let t = self.rt.take_dom_touched();
        // BUG-935 срез 81: `log_floor` у сброшенного трекера — эпоха прошлого сброса, то есть
        // базис «всего, что накопилось с тех пор». Не точный: раскладка берёт документ после
        // сброса, и запись между ними видна ей, но не этому набору.
        DomTouchedSummary {
            changes: t.changes_since(t.log_floor(), lumen_js::child_list_narrowing_enabled(), false),
            unattributed: t.unattributed,
            epoch: t.epoch(),
        }
    }
    fn debug_js_heap(&self) -> (i64, i64) {
        self.rt.debug_heap_stats()
    }
    fn run_animation_frame(&self, timestamp_ms: f64) {
        self.eval_js(&format!("_lumen_run_raf_callbacks({timestamp_ms})"));
    }
    fn take_raf_pending(&self) -> bool {
        self.rt.take_raf_pending()
    }
    fn has_raf_pending(&self) -> bool {
        self.rt.has_raf_pending()
    }
    fn raf_pending_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.raf_pending_flag())
    }
    fn dom_dirty_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.dom_dirty_flag())
    }
    fn navigate_listeners_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.navigate_listeners_flag())
    }
    fn note_shell_attr_writes(&self, nids: &[u32]) {
        let nodes: Vec<lumen_dom::NodeId> = nids.iter().map(|&n| lumen_dom::NodeId::from_raw(n)).collect();
        self.rt.note_shell_attr_writes(&nodes, &["width", "height"]);
    }
    fn note_shell_attr_write(&self, nid: u32, attr: &str) {
        self.rt
            .note_shell_attr_writes(&[lumen_dom::NodeId::from_raw(nid)], &[attr]);
    }
    fn stall_handle(&self) -> Option<lumen_core::script_stall::StallHandle> {
        Some(self.rt.stall_handle())
    }
    fn dom_touched_drain(&self) -> Option<DomTouchedDrain> {
        let read = self.rt.dom_changes_reader();
        Some(Arc::new(move || {
            let t = read();
            DomTouchedSummary { changes: t.changes, unattributed: t.unattributed, epoch: t.epoch }
        }))
    }
    fn dom_touched_ack_reader(&self) -> Option<DomTouchedAckReader> {
        let (read, ack) = self.rt.dom_changes_reader_acked();
        let note = self.rt.shell_touch_notifier();
        Some(DomTouchedAckReader {
            read: Arc::new(move || {
                let t = read();
                DomTouchedSummary { changes: t.changes, unattributed: t.unattributed, epoch: t.epoch }
            }),
            ack: Arc::new(ack),
            touch: Some(Arc::new(note)),
        })
    }
    fn pseudo_styles_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.pseudo_styles_needed_flag())
    }
    fn custom_props_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.custom_props_needed_flag())
    }
    fn computed_styles_needed_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(self.rt.computed_styles_needed_flag())
    }
    fn update_layout_rects(&self, rects: HashMap<u32, [f32; 4]>) {
        self.rt.update_layout_rects(rects);
    }
    fn update_client_rects(&self, rects: HashMap<u32, Vec<[f32; 4]>>) {
        self.rt.update_client_rects(rects);
    }
    fn update_sticky_geoms(&self, geoms: HashMap<u32, lumen_layout::StickyGeom>) {
        self.rt.update_sticky_geoms(geoms);
    }
    fn update_hit_test_tree(&self, tree: Arc<lumen_layout::LayoutBox>) {
        self.rt.update_hit_test_tree(tree);
    }
    fn update_viewport_size(&self, width: f32, height: f32) {
        self.rt.update_viewport_size(width, height);
    }
    fn update_zoom_factor(&self, zoom: f32) {
        self.rt.update_zoom_factor(zoom);
    }
    fn update_meta_viewport_scale(&self, scale: f32) {
        self.rt.update_meta_viewport_scale(scale);
    }
    fn update_stylesheet(&self, sheet: Arc<lumen_css_parser::Stylesheet>) {
        self.rt.update_stylesheet(sheet);
    }
    fn update_web_fonts(&self, fonts: Vec<lumen_paint::WebFontFace>) {
        self.rt.update_web_fonts(fonts);
    }
    fn deliver_layout_observers(&self) {
        self.eval_js("_lumen_deliver_resize_observers_layout();_lumen_deliver_intersection_observers();_lumen_deliver_canvas_css_resize();");
    }
    fn register_lazy_images(&self, pairs: &[(u32, &str)]) {
        if pairs.is_empty() {
            return;
        }
        let args = pairs
            .iter()
            .map(|(nid, url)| format!("[{nid},{}]", js_string_literal(url)))
            .collect::<Vec<_>>()
            .join(",");
        self.eval_js(&format!("_lumen_init_lazy_images([{args}]);"));
    }
    fn deliver_lazy_images(&self) {
        self.eval_js("_lumen_deliver_lazy_images();");
    }
    // BUG-447: this override was missing, so on the default V8 build the call fell
    // through to the trait's no-op default and the `img_bitmap_store` stayed empty
    // for the whole session — `drawImage(imgElement, …)` silently painted nothing.
    fn register_img_bitmaps(&self, bitmaps: Vec<(u32, Arc<lumen_image::Image>, bool)>) {
        self.rt.register_img_bitmaps(bitmaps);
    }
    fn set_img_bitmap(&self, nid: u32, image: Arc<lumen_image::Image>, tainted: bool) {
        self.rt.set_img_bitmap(nid, image, tainted);
    }
    fn take_lazy_image_requests(&self) -> Vec<(u32, String)> {
        self.rt.take_lazy_image_requests()
    }
    fn register_iframe_document(
        &self,
        host_nid: u32,
        doc: Arc<Mutex<Document>>,
        url: &str,
        name: Option<&str>,
        accessible: bool,
        opaque: bool,
        peer: Option<Arc<dyn lumen_js::frame_peer_bridge::FramePeerBridge>>,
    ) {
        self.rt.register_frame_document(
            host_nid,
            doc,
            url.to_owned(),
            name.map(str::to_owned),
            accessible,
            opaque,
            peer,
        );
    }
    fn frame_peer_bridge(&self) -> Option<Arc<dyn lumen_js::frame_peer_bridge::FramePeerBridge>> {
        Some(Arc::clone(&self.rt) as Arc<dyn lumen_js::frame_peer_bridge::FramePeerBridge>)
    }
    fn take_initial_frame_document(
        &self,
        host_nid: u32,
    ) -> Option<(
        std::sync::Arc<std::sync::Mutex<Document>>,
        std::sync::Arc<lumen_js::v8_runtime::V8JsRuntime>,
    )> {
        self.rt.take_initial_frame(host_nid)
    }
    fn deliver_paint_timing(&self, name: &str, start_ms: f64) {
        self.eval_js(&format!(
            "_lumen_deliver_paint_entry({}, {start_ms})",
            js_string_literal(name),
        ));
    }
    fn deliver_nav_timing(&self, url: &str, duration_ms: f64, detail_json: &str) {
        // Same "JSON text as a JS string literal, not a bare expression"
        // reasoning as `deliver_resource_timings` below — the shim runs
        // `JSON.parse` on this argument.
        self.eval_js(&format!(
            "_lumen_deliver_perf_entry('navigation', {}, 0.0, {duration_ms}, {})",
            js_string_literal(url),
            js_string_literal(detail_json),
        ));
    }
    fn deliver_resource_timings(&self, rows_json: &str) {
        // The payload crosses the boundary as a JS *string literal* holding
        // JSON text, because the shim runs `JSON.parse` on it. Embedding the
        // JSON bare on the "valid JSON is a valid JS expression" reasoning is
        // what made every `popstate` deliver `state: null` for months
        // (BUG-829) — the receiver's own reading of the payload decides the
        // encoding, not the payload's syntax.
        self.eval_js(&format!(
            "_lumen_deliver_resource_timings({})",
            js_string_literal(rows_json),
        ));
    }
    fn deliver_lcp_entry(&self, element_id: u32, size: u32, start_ms: f64, render_time_ms: f64) {
        self.eval_js(&format!(
            "_lumen_deliver_lcp_entry({element_id}, {size}, {start_ms}, {render_time_ms})"
        ));
    }
    fn deliver_layout_shift(&self, value: f64, sources: &[crate::layout_shift::LayoutShiftSource], had_input: bool) {
        let had_input_js = if had_input { "true" } else { "false" };
        // GAP-LAYOUTSHIFT срез 3 (BUG-809): each source carries its
        // pre-/post-shift border box so the shim can build a real
        // `LayoutShiftAttribution.previousRect`/`currentRect` instead of the
        // `null` placeholder srez 2 left behind.
        let sources_js = sources
            .iter()
            .map(|s| {
                format!(
                    "{{nid:{},prev:[{},{},{},{}],curr:[{},{},{},{}]}}",
                    s.node,
                    s.previous_rect[0],
                    s.previous_rect[1],
                    s.previous_rect[2],
                    s.previous_rect[3],
                    s.current_rect[0],
                    s.current_rect[1],
                    s.current_rect[2],
                    s.current_rect[3],
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        self.eval_js(&format!(
            "_lumen_deliver_layout_shift({value}, [{sources_js}], {had_input_js})"
        ));
    }
    fn update_computed_styles(&self, styles: HashMap<u32, lumen_layout::StyleMap>) {
        self.rt.update_style_maps(styles);
    }
    fn patch_animated_computed_styles(&self, patches: &HashMap<u32, HashMap<String, String>>) {
        self.rt.patch_animated_computed_styles(patches);
    }
    fn update_pseudo_computed_styles(&self, styles: PseudoComputedStyles) {
        self.rt.update_pseudo_computed_styles(styles);
    }
    fn update_custom_properties(&self, props: HashMap<u32, Arc<HashMap<String, String>>>) {
        self.rt.update_custom_properties(props);
    }
    fn update_stylesheet_nodes(&self, entries: Vec<lumen_css_parser::StylesheetNodeEntry>) {
        self.rt.update_stylesheet_nodes(entries);
    }
    fn document_adopted_fingerprint(&self) -> u64 {
        self.rt.document_adopted_fingerprint()
    }
    fn document_adopted_stylesheet(&self) -> Option<lumen_css_parser::Stylesheet> {
        self.rt.document_adopted_stylesheet()
    }
    fn cascade_feed(&self) -> Option<Arc<dyn CascadeFeed>> {
        Some(Arc::new(self.rt.cascade_source()))
    }
    fn notify_dom_content_loaded(&self) {
        self.eval_js("_lumen_apply_ready_state('interactive')");
    }
    fn notify_window_loaded(&self) {
        self.eval_js("_lumen_apply_ready_state('complete')");
    }
    fn run_async_script(&self, script: &crate::scripts::ResolvedScript) {
        crate::scripts::run_async_classic_script(&self.rt, script);
    }
    fn deliver_media_query_changes(
        &self,
        width: f32,
        height: f32,
        prefers_dark: bool,
        reduced_motion: bool,
        forced_colors: bool,
    ) {
        let dark = if prefers_dark { "true" } else { "false" };
        let rm = if reduced_motion { "true" } else { "false" };
        let fc = if forced_colors { "true" } else { "false" };
        self.eval_js(&format!(
            "if(typeof _lumen_deliver_media_changes==='function')_lumen_deliver_media_changes({width},{height},{dark},{rm},{fc});"
        ));
    }
    fn pump_websockets(&self) {
        self.eval_js("if(typeof _lumen_pump_websockets==='function')_lumen_pump_websockets();");
    }
    fn pump_sse(&self) {
        self.eval_js("if(typeof _lumen_pump_sse==='function')_lumen_pump_sse();");
    }
    fn pump_media(&self) {
        self.eval_js("if(typeof _lumen_pump_media==='function')_lumen_pump_media();");
    }
    fn pump_workers(&self) {
        self.rt.pump_workers();
    }
    fn pump_shared_workers(&self) {
        self.rt.pump_shared_workers();
    }
    fn pump_broadcast_channels(&self) {
        self.rt.pump_broadcast_channels();
    }
    fn pump_frame_messages(&self) {
        self.eval_js("if(typeof _lumen_frame_pump_messages==='function')_lumen_frame_pump_messages();");
    }
    fn pump_detached(&self, frame_messages: bool) {
        // Зависший (или просто занятой) рантайм не наращиваем: задачи и так
        // стоят за его работой, а очередь команды ограничена.
        if self.stall_handle().is_some_and(|h| h.is_busy()) {
            return;
        }
        // Помпы на очередях ящиков (воркеры, broad­cast, shared) дренируются
        // синхронно и без скрипта страницы не зависают; дренаж ДО detached-задачи,
        // чтобы их eval не встал в очередь за возможным долгим тиком таймеров.
        self.pump_workers();
        self.pump_broadcast_channels();
        self.pump_shared_workers();
        let mut script =
            String::from("if(typeof _lumen_tick_timers==='function')_lumen_tick_timers();\
                          if(typeof _lumen_pump_websockets==='function')_lumen_pump_websockets();\
                          if(typeof _lumen_pump_sse==='function')_lumen_pump_sse();\
                          if(typeof _lumen_pump_media==='function')_lumen_pump_media();");
        if frame_messages {
            script.push_str(
                "if(typeof _lumen_frame_pump_messages==='function')_lumen_frame_pump_messages();",
            );
        }
        self.rt.eval_detached(script);
    }
    fn take_notification_requests(&self) -> Vec<(String, String)> {
        self.rt
            .take_notification_requests()
            .into_iter()
            .map(|r| (r.title, r.body))
            .collect()
    }
    fn take_permission_requests(&self) -> Vec<String> {
        self.rt.take_permission_requests()
    }
    fn gc_collect(&self, dead_nids: &[u32]) {
        if dead_nids.is_empty() {
            return;
        }
        let arr = dead_nids
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        self.eval_js(&format!(
            "if(typeof _lumen_gc_collect==='function')_lumen_gc_collect([{arr}]);"
        ));
    }
    fn take_window_open_requests(&self) -> Vec<(String, String, u32, u32, u32, bool, bool)> {
        self.rt
            .take_window_open_requests()
            .into_iter()
            .map(|r| (r.url, r.target, r.width, r.height, r.token, r.no_opener, r.blocked))
            .collect()
    }
    fn take_autoplay_blocks(&self) -> Vec<String> {
        self.rt.take_autoplay_blocks()
    }
    fn take_console_messages(&self) -> Vec<(u8, String)> {
        self.rt.take_console_messages()
    }
    fn take_cookie_banner_closed(&self) -> u64 {
        self.rt.take_cookie_banner_closed()
    }
    fn update_scroll_states(&self, states: HashMap<u32, [f32; 4]>) {
        self.rt.update_scroll_states(states);
    }
    fn take_scroll_requests(&self) -> Vec<(u32, f32, f32)> {
        self.rt.take_scroll_requests()
    }
    fn smooth_scroll_targets(&self) -> Vec<(u32, f32, f32)> {
        self.rt.smooth_scroll_targets()
    }
    fn take_history_url_updates(&self) -> Vec<(bool, String, String)> {
        self.rt
            .take_history_url_updates()
            .into_iter()
            .map(|u| match u {
                lumen_js::HistoryUrlUpdate::Push { url, new_state_json } => {
                    (true, url, new_state_json)
                }
                lumen_js::HistoryUrlUpdate::Replace { url, new_state_json } => {
                    (false, url, new_state_json)
                }
            })
            .collect()
    }
    fn take_history_traversals(&self) -> Vec<i32> {
        self.rt.take_history_traversals()
    }
    fn fire_popstate(&self, state_json: &str, url: &str) {
        // BUG-829: `state_json` is JSON *text* and `_lumen_deliver_popstate`
        // parses it as such, so it has to reach the shim as a JS string. This
        // used to embed it bare — on the reasoning that valid JSON is also a
        // valid JS expression — which handed the shim an object literal
        // instead, whose `JSON.parse` then threw, so every traversal restored
        // `state: null`. Nobody noticed because the one value that survives
        // that round trip unchanged is `null` itself.
        self.eval_js(&popstate_eval_source(state_json, url));
    }
    fn flush_canvas_updates(&self) -> Vec<(u32, u32, u32, Vec<u8>)> {
        self.rt.flush_canvas_updates()
    }
    fn set_paint_jobs(&self, jobs: Vec<lumen_core::PaintRequest>) {
        self.rt.set_paint_jobs(&jobs);
    }
    fn flush_paint_images(&self) -> Vec<lumen_core::PaintImage> {
        self.rt.flush_paint_images()
    }
    fn take_pending_scripted_font_faces(&self) -> Vec<lumen_js::ScriptedFontFaceEntry> {
        self.rt.take_pending_scripted_font_faces()
    }
    fn take_fullscreen_requests(&self) -> Vec<(bool, u32)> {
        self.rt
            .take_fullscreen_requests()
            .into_iter()
            .map(|r| match r {
                lumen_js::FullscreenRequest::Enter { nid } => (true, nid),
                lumen_js::FullscreenRequest::Exit => (false, 0),
            })
            .collect()
    }
    fn take_css_motion_cmds(&self) -> Vec<lumen_js::CssMotionCmd> {
        self.rt.take_css_motion_cmds()
    }
    fn take_view_transition_events(&self) -> Vec<ViewTransitionEvent> {
        self.rt
            .take_view_transition_events()
            .into_iter()
            .map(|ev| match ev {
                lumen_js::ViewTransitionEvent::Begin => ViewTransitionEvent::Begin,
                lumen_js::ViewTransitionEvent::End => ViewTransitionEvent::End,
                lumen_js::ViewTransitionEvent::Cancel => ViewTransitionEvent::Cancel,
            })
            .collect()
    }
    fn take_print_requests(&self) -> Vec<lumen_js::PrintRequest> {
        self.rt.take_print_requests()
    }
    fn take_page_scroll_requests(&self) -> Vec<(f32, bool)> {
        self.rt.take_page_scroll_requests()
    }
    fn take_page_scroll_x_request(&self) -> Option<f32> {
        self.rt.take_page_scroll_x_request()
    }
    fn set_page_scroll_x(&self, x: f32) -> bool {
        self.rt.set_page_scroll_x(x)
    }
    fn set_page_scroll_y(&self, y: f32) -> bool {
        self.rt.set_page_scroll_y(y)
    }
    fn run_gc_pass(&self, level: u8) {
        // GAP-P3GCJSDOM срез 3: was a no-op — see `V8JsRuntime::run_gc_pass`
        // for what actually runs now (low_memory_notification + platform
        // task-queue drain, the latter needed so FinalizationRegistry
        // callbacks from срез 1/2's wrapper refcounting actually fire).
        self.rt.run_gc_pass(level);
    }
    fn deliver_scroll_progress(&self, progress_y: f32, progress_x: f32) {
        self.eval_js(&format!(
            "if(typeof _lumen_deliver_scroll_progress==='function')_lumen_deliver_scroll_progress({progress_y},{progress_x});"
        ));
    }
    fn fire_element_scroll(&self, nid: u32) {
        self.eval_js(&format!(
            "if(typeof _lumen_fire_scroll_on_element==='function')_lumen_fire_scroll_on_element({nid});"
        ));
    }
    fn fire_window_scroll(&self) {
        self.eval_js(
            "if(typeof _lumen_fire_window_scroll_event==='function')_lumen_fire_window_scroll_event();"
        );
    }
    fn fire_element_scrollend(&self, nid: u32) {
        self.eval_js(&format!(
            "if(typeof _lumen_fire_scrollend_on_element==='function')_lumen_fire_scrollend_on_element({nid});"
        ));
    }
    fn fire_image_load(&self, nid: u32, natural_width: u32, natural_height: u32) {
        self.eval_js(&format!(
            "if(typeof _lumen_fire_image_load==='function')_lumen_fire_image_load({nid},{natural_width},{natural_height});"
        ));
    }
    fn fire_image_error(&self, nid: u32) {
        self.eval_js(&format!(
            "if(typeof _lumen_fire_image_error==='function')_lumen_fire_image_error({nid});"
        ));
    }
    fn fire_csp_violation(&self, directive: &str, blocked_uri: &str, original_policy: &str) {
        self.eval_js(&format!(
            "_lumen_dispatch_csp_violation({}, {}, {}, 'enforce');",
            crate::js_escape::js_string_literal(directive),
            crate::js_escape::js_string_literal(blocked_uri),
            crate::js_escape::js_string_literal(original_policy),
        ));
    }
    fn page_scrollend_due(&self, moved: bool, settled: bool) -> bool {
        self.rt.page_scrollend_due(moved, settled)
    }
    fn fire_window_scrollend(&self) {
        self.eval_js(
            "if(typeof _lumen_fire_window_scrollend_event==='function')_lumen_fire_window_scrollend_event();"
        );
    }
    fn fire_window_resize(&self) {
        self.eval_js(
            "if(typeof _lumen_fire_window_resize_event==='function')_lumen_fire_window_resize_event();"
        );
    }
    fn deliver_cv_state_changes(&self, payload: &str) {
        self.eval_js(&format!(
            "if(typeof _lumen_deliver_cv_state_changes==='function')\
             _lumen_deliver_cv_state_changes({payload});"
        ));
    }
    fn deliver_transition_events(&self, payload: &str) {
        self.eval_js(&format!(
            "if(typeof _lumen_deliver_transition_events==='function')\
             _lumen_deliver_transition_events({payload});"
        ));
    }
    fn deliver_animation_events(&self, payload: &str) {
        self.eval_js(&format!(
            "if(typeof _lumen_deliver_animation_events==='function')\
             _lumen_deliver_animation_events({payload});"
        ));
    }
    fn tick_smil(&self, now_s: f32) {
        self.eval_js(&format!(
            "if(typeof _lumen_tick_smil==='function')_lumen_tick_smil({now_s});"
        ));
    }
    fn pause_event_loop(&self) {
        self.eval_js("_lumen_apply_visibility(true)");
    }
    fn unpause_event_loop(&self) {
        self.eval_js("_lumen_apply_visibility(false)");
    }
    fn take_focus_requests(&self) -> Vec<Option<u32>> {
        self.rt.take_focus_requests()
    }
    fn take_picker_requests(&self) -> Vec<u32> {
        self.rt.take_picker_requests()
    }
    fn fire_dialog_close(&self, dialog_nid: u32, return_value: &str) {
        let rv = return_value.replace('\\', r"\\").replace('"', r#"\""#);
        self.eval_js(&format!(
            "(function(){{var d=_lumen_make_element({dialog_nid});\
             if(d&&typeof d.close==='function')d.close(\"{rv}\");}})();"
        ));
    }
    fn notify_focus_changed(&self, nid: Option<u32>) {
        // BUG-560: keep the engine thread's same-tick focus mirror in sync with
        // every shell-initiated focus change (mouse click, Tab) too — not just
        // the `.focus()`/`.blur()` ones `_lumen_request_focus`/`_lumen_request_blur`
        // already cover — so a script reading `:focus`/`:focus-within` right
        // after one of those observes it without waiting for another pump.
        self.rt.set_focused_nid(nid);
        let n = nid.map(|n| n as i64).unwrap_or(-1_i64);
        self.eval_js(&format!(
            "if(typeof _lumen_focus_update==='function')_lumen_focus_update({n});\
             else if(typeof _lumen_last_focused_nid!=='undefined')_lumen_last_focused_nid={n};"
        ));
    }
    fn notify_hover_changed(&self, nid: Option<u32>) {
        self.rt.set_hovered_nid(nid);
    }
    fn notify_active_changed(&self, nid: Option<u32>, keyboard: bool) {
        self.rt.set_active_nid(nid, keyboard);
    }
    fn notify_keyboard_focus(&self, keyboard: bool) {
        self.rt.set_keyboard_focus(keyboard);
    }
    fn notify_pseudo_focus(&self, pf: Option<(u32, u8, u32)>) {
        self.rt.set_pseudo_focus(pf);
        // CSS Overflow L5 §3.3: the shim's per-frame focus fixup must not
        // drop the (often non-focusable) scroll container the shell reports
        // as `focused_node` while a scroll-control pseudo-element holds
        // focus — see `_lumen_pseudo_focus_set` in the page shim.
        let on = i32::from(pf.is_some());
        self.eval_js(&format!(
            "if(typeof _lumen_pseudo_focus_set==='function')_lumen_pseudo_focus_set({on});"
        ));
    }
    fn notify_scroll_marker_targets(&self, targets: HashMap<u32, u32>) {
        self.rt.set_shell_marker_targets(targets);
    }
    fn interactive_snapshot_stale(
        &self,
        snapshot: lumen_js::v8_runtime::InteractiveStyleSnapshot,
    ) -> bool {
        self.rt.interactive_snapshot_stale(snapshot)
    }
    fn note_stale_interactive_snapshot(&self) {
        self.rt.note_stale_interactive_snapshot();
    }
    fn pointer_capture_nid(&self) -> Option<u32> {
        self.rt.pointer_capture_nid()
    }
    fn has_bfcache_freeze_blocker(&self) -> bool {
        matches!(self.eval_js_value("_lumen_bfcache_blocked()"), Ok(ref v) if v == "true")
    }
    fn take_pointer_capture(&self) -> Option<u32> {
        self.rt.take_pointer_capture()
    }
}

/// BUG-935 срез 81: рычаги сужения корней рестайла (`LUMEN_NO_SHALLOW_ROOTS`,
/// `LUMEN_NO_ATTR_LOCAL_ROOTS`) — те же, что у флаша движкового потока. Без JS-движка
/// трекера нет, и спрашивать нечего: сужение по умолчанию включено.
pub(crate) fn attr_narrowing_enabled() -> bool {
    #[cfg(feature = "v8")]
    {
        lumen_js::attr_narrowing_enabled()
    }
    #[cfg(not(feature = "v8"))]
    {
        true
    }
}

/// BUG-935 срез 82: рычаг `LUMEN_NO_FRESH_NODE_ROOTS` — тот же, что у флаша движкового потока.
pub(crate) fn fresh_node_roots_enabled() -> bool {
    #[cfg(feature = "v8")]
    {
        lumen_js::fresh_node_roots_enabled()
    }
    #[cfg(not(feature = "v8"))]
    {
        true
    }
}

/// BUG-341 S7: engine-agnostic mirror of `lumen_js::DomTouched`, kept
/// independent of the `v8` feature so [`PersistentJs::take_dom_touched`]'s
/// default (used by no-engine builds, which have no tracker) compiles
/// unconditionally.
///
/// Consumed by [`Lumen::try_relayout_raf_incremental`] (BUG-341 S7 part 2) to
/// derive the DOM-mutation half of `RestyleDelta::dirty_roots` for the
/// incremental-cascade path (`layout_mutation_incremental_restyle`).
/// BUG-935 S80: UI-сторонний сброс набора затронутых узлов — см.
/// [`PersistentJs::dom_touched_drain`].
pub(crate) type DomTouchedDrain = Arc<dyn Fn() -> DomTouchedSummary + Send + Sync>;

#[derive(Debug, Default, Clone)]
pub(crate) struct DomTouchedSummary {
    /// Nodes whose selector-relevant state actually changed via a tracked
    /// mutation primitive, each with what the restyle root-set may assume
    /// about the change (BUG-935 срез 81 — was a bare node set, every entry
    /// read as `NodeChange::Unattributed`). See `lumen_js::DomTouched::changes_since`.
    pub(crate) changes: Vec<(lumen_dom::NodeId, lumen_layout::style::OwnedNodeChange)>,
    /// `true` when `nodes` alone is not a safe restyle root-set this cycle —
    /// the caller must fall back to a full cascade. See
    /// `lumen_js::DomTouched::unattributed`.
    pub(crate) unattributed: bool,
    /// Эпоха трекера, которой соответствует это чтение (PERF-RELAYOUT-JOB) —
    /// её подтверждает [`DomTouchedAckReader::ack`], когда layout коммита
    /// реально применён. У небранчевых источников — 0.
    pub(crate) epoch: u64,
}

/// PERF-RELAYOUT-JOB: пара «прочитать → подтвердить» для off-thread
/// restyle-заданий. `read` отдаёт [`DomTouchedSummary`] с эпохой и НЕ двигает
/// водяной знак читателя; `ack(epoch)` вызывается только при применении
/// коммита — вытесненное задание не сжигает свои изменения для следующего.
#[derive(Clone)]
pub(crate) struct DomTouchedAckReader {
    pub(crate) read: DomTouchedDrain,
    pub(crate) ack: Arc<dyn Fn(u64) + Send + Sync>,
    /// Reports a form-control write the shell made in the document itself. The JS echo
    /// of such a write finds the new value already in place and records nothing, so
    /// without this note `read` never names the control and a job on the incremental
    /// restyle road keeps its old box. Called on the browser thread, before the
    /// relayout job is queued — hence a handle, not an engine-thread task.
    pub(crate) touch: Option<ShellControlTouch>,
}

/// See [`DomTouchedAckReader::touch`].
pub(crate) type ShellControlTouch = Arc<dyn Fn(lumen_dom::NodeId) + Send + Sync>;
