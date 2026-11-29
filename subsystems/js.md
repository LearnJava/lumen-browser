# lumen-js

Crate providing the `JsRuntime` implementation. **V8 (`rusty_v8` 150.1.0) is the ONLY
engine since S12b-F1 (2026-08-04) removed the `quickjs` shell feature.**
`QuickJsRuntime` itself was deleted in S12b-F2 (2026-08-04, same day); `dom.rs::install_primitives`
(2736 lines, the rquickjs native-registration entry point) was deleted in S12b-F3 (2026-08-04);
`rquickjs`/`rquickjs-core`/`rquickjs-sys` were removed from `Cargo.toml`/`Cargo.lock` outright in
the last slice, S12b-F4 (2026-08-04) — the crate now has zero QuickJS code or dependency. Historical
entries below predating F1/F2 still describe `QuickJsRuntime`/`--features quickjs` as they were at
the time — read dates.

> **Coverage note (2026-07-02):** the code wires **~90 Web-API modules**; this file curates
> only the highlights with implementation detail. For the full shipped-API list use
> `CAPABILITIES.md` (source of truth), not this file.

## Scope

- `V8JsRuntime` struct (`v8_runtime.rs`, `#[cfg(feature = "v8-backend")]`): owns a `rusty_v8`
  isolate on a dedicated thread.
- Implements `lumen_core::JsRuntime`: `eval`, `set_global`, `get_global`, `call_function`.
- Shell wires it in via `features = ["v8"]` (the crate's `v8-backend`); without the feature
  `NullJsRuntime` is used.

## Done

- **Preload-скрипты BiDi в каждом документе (`script.addPreloadScript`, [BUG-1811](../bugs/BUG-1811-FIXED.md), 2026-11-15).** `v8_runtime::overrides::GLOBAL_PRELOAD_SCRIPTS` (`set_global_preload_script` / `remove_global_preload_script`, процесс-глобально — рантайм новый на документ, как оверрайды BUG-295); `install_dom` исполняет их последним шагом перед `seal_internal_globals_v8`, то есть после всех шимов, но до первой строки скриптов страницы, и в каждом кадре (он идёт через тот же `install_dom`). Обёртка `(function(){ var f = (<functionDeclaration>); if (typeof f === 'function') f(); })()`; битый скрипт печатается в stderr и бутстрап не рвёт; `channel`-аргументы не поддержаны — вызов без аргументов. Тест `v8_runtime/tests/bug1811_preload.rs`.

- **Native WebAssembly, срез 1 (WASM-V8-NATIVE-S1, 2026-10-29).** Окно и все типы воркеров используют родной глобал V8 вместо `webassembly.rs`; `set_allow_wasm_code_generation_callback` отделяет wasm от запрета строковой кодогенерации Trusted Types. Синхронные `Module`/`Instance`/`validate` поддерживают anyref и SIMD. Стриминг возвращает срез S2, неиспользуемый интерпретатор удалит S3.
- **CSS Painting API, срез 1 (PAINT-WORKLET, 2026-10-23).** `shim/paint_worklet.js` (+ `paint_worklet.rs`): `Worklet`, `CSS.paintWorklet`, `registerPaint` (виден только модулю: `new Function('registerPaint', src)`), модуль берётся `fetch`-ем или из `blob:`-хранилища. Рендер — pull-модель: хост кладёт `lumen_core::PaintRequest` через `V8JsRuntime::set_paint_jobs`, `flush_paint_images` рисует каждый слой в `OffscreenCanvas` (`dpr`-масштаб, `alpha:false` → чёрная подложка) и забирает пиксели `_lumen_paint_publish`; перерисовка только при смене подписи (эпоха реестра, размер, DPR, аргументы, значения `inputProperties`). `paint_worklet_epoch()` — атомик для UI-потока (страница без `registerPaint` не платит ничем). Остаток — PAINT-WORKLET-2 / PAINT-WORKLET-LAYOUT в `ROADMAP.md`.
- **CSS Painting API, срез 2 (PAINT-WORKLET-2, 2026-10-28).** `shim/paint_worklet.js`: `InputStyleMap` отдаёт для `--*` типизированные значения (`customValues`: незарегистрированное или `*` → `CSSUnparsedValue`, иначе `reifyRegistered` перебирает альтернативы `syntax` и приводит каждый элемент списка `+`/`#` к `CSSUnitValue`/`CSSMathSum` (`calc(a + b)`)/`CSSImageValue` (создаётся при первом использовании — typed-OM шим грузится после этого файла)/`CSSKeywordValue`/`CSSStyleValue`); чтение идёт через `StylePropertyMapReadOnly.__lookup__`, который для `--*` теперь спрашивает `getComputedStyle()`, а тот накладывает бегущую CSS-анимацию (`_wa_custom_css_anim` → `_wa_gap_an_value`, интерполяция `_wa_interp_prop` → `_wa_custom_interp`). Модуль выполняется как `new Function`, при `SyntaxError` — как `AsyncFunction` (top-level `await`); `import(` в тексте заменяется на заглушку с `TypeError` (текстовая подмена: строка с `import(` внутри литерала тоже заменится). `async paint()`: публикация в `.then`, микрозадачи прокачивает `eval` в `flush_paint_images`. Альтернативы синтаксиса (`<length> | none`) интерполируются по первой альтернативе, подошедшей обоим концам (`_wa_custom_kind(name, samples)`); `<length-percentage>` между px и % даёт `calc(P% + Npx)`; `em`/`rem` в кадрах custom property приводятся к px по цели (`_wa_custom_font_lengths`); `<color>` смешивается предумножённо (`_wa_mix_rgba`). `OffscreenCanvas`-контекст: JS-тень CTM (`_ctm`) для `getTransform()`, не-конечные аргументы трансформаций — no-op, `fill/stroke/clip(Path2D)` через `_lumen_offscreen_canvas2d_*_path` (реестр путей — `canvas2d::path2d_snapshot`), `getContext('2d', {alpha:false})` → `Context2D::set_opaque` (так же у `<canvas>`). Как мерить: reftest-ы css-paint-api грузят `/common/*.js`, поэтому `file://` не годится — поднять `http.server` на корне `tests/wpt` и снимать `--screenshot http://127.0.0.1:PORT/css/css-paint-api/X.https.html` (`reftest_pixdiff.classify` с подменённым `shot`; `MANIFEST.json` reftest-ов этого каталога не знает, `run_report.py --root css/css-paint-api` видит 3 id). Остаток — PAINT-WORKLET-3.
- **`CSSPseudoElement` и `Element.pseudo()` (CSSOM-11, 2026-10-21, [BUG-1456](../bugs/BUG-1456-OPEN.md)).** `shim/pseudo_element_shim.js`, после `GEOMETRY_SHIM` (использует `DOMQuad`/`DOMPoint`/`DOMRectList`). Объект — ручка, не снимок: кэш `WeakMap` по обёртке владельца даёт идентичность, а геометрия читается при каждом вызове через нативную `_lumen_get_pseudo_geometry(nid, name)` (`platform.rs`) → `[x, y, w, h, border×4, padding×4, margin×4]` или `undefined`. Таблица `lumen_layout::collect_pseudo_rects` собирается полным обходом дерева боксов и только после первого обращения (`pseudo_rects_needed` в `FlushHandles`, по образцу `text_frags_needed`); `update_client_rects` сбрасывает `pseudo_rects_collected`. Ключ — `(владелец, имя без `::`)`, значение — первый бокс с `BoxRole::Pseudo`. Бокс есть только у блочно-уровневого псевдоэлемента: inline-`::before` склеивается в `InlineRun` владельца без вида псевдоэлемента во фрагментах, его `getBoxQuads()` пуст. Начало координат узла для `convert*FromNode`/`relativeTo` — левый верхний угол border box (у `document` — `-scrollX,-scrollY`). Нет бокса у источника/приёмника → `convert*FromNode` возвращает `null`.
  - Раскладка: `inject_pseudo` не строит бокс для `display: none` и блокифицирует плавающий/абсолютно позиционированный псевдоэлемент с `display: inline` (CSS Display L3 §2.7) — иначе он оставался текстом в строке владельца, а `display: none` рисовался.
- **`Origin` (GAP-ORIGIN, P1, 2026-09-27).** `shim/origin_shim.js`, spliced after `URL_SHIM`
  into the page shim and `worker_exposed_shim()`. Tuple vs opaque comes from the native
  `_lumen_url_origin` (`origin.rs` → `lumen_core::url::Url::tuple_origin`, URL Standard §6.1),
  registered next to `_lumen_url_parse` in both scopes; the `site` for `isSameSite()` uses the
  process-global PSL (`set_public_suffix_list`, installed by the shell's `window_mode.rs` —
  without it a domain is its own site). Objects whose origin the shim cannot see register an
  extractor via `_lumen_origin_register_source(obj, fn)`: the `contentWindow` facade
  (`frame_bridge.rs`, `null` when not `accessible`) and delivered `MessageEvent`s
  (`window.postMessage`, `_lumen_deliver_frame_message`). A constructed `MessageEvent` has none,
  hence `Origin.from()` throws for it. Opaque identity is a JS counter: `Origin.from(url)` mints a
  fresh one per call, the global's own origin is minted once per realm.
- **Interest Invokers live in the page shim (GAP-INTERESTINVOKER, P1, 2026-09-26).**
  `_lumen_install_interest_for` (`web_api_shim_tail_b.js`) installs `interestForElement` on the
  four mixin interfaces (`svg.rs` calls it for `SVGAElement`). One state record per invoker in
  `_lumen_interest_states`; every hover (`mouseover`, document capture) and focus change
  (`_lumen_focus_update` → `_lumen_interest_note_focus`) re-runs `_lumen_interest_reevaluate`,
  which re-derives the show/hide timers — hide decisions before show decisions, so equal delays
  give the old target's `loseinterest` before the new target's `interest`. Engagement is transitive
  (`_lumen_interest_engaged_set`): an interest stays while an engaged invoker sits inside its
  target. Delays are read from `getComputedStyle` (`interest-delay-*`, Rust `ComputedStyle`
  fields, not inherited). `:interest-source`/`:interest-target` use the hidden-attr bridge
  (`data-lumen-interest-source`/`-target`) like `:popover-open`. `_lumen_popover_hide` calls
  `_lumen_interest_popover_hidden`, and `_lumen_popover_show(nid, invokerNid)` keeps open auto
  popovers that contain the new one or its invoker (`_lumen_popover_ancestor_index`); hiding one
  closes those nested above it first.

- **LoAF culprit source location comes from the invoked function, not a stack walk (LONGTASK-1
  срезы 4-5, P1, 2026-09-25).** `_lumen_capture_call_site(fn)` (`v8_runtime/script_attribution.rs`)
  reads `ScriptOrigin`/name/line/column and `sourceCharPosition` from the `v8::Function` the dispatcher
  is about to call. `GetScriptStartPosition()` has no `v8`-crate wrapper: it is bound locally in
  `cpp/undetectable.cc` (stand-in declaration, like `MarkAsUndetectable`); V8 reports the offset of
  the parameter list's `(`, not of the `function` keyword. `-1` (unavailable) maps to the default `0`.

- **The document's named collections come from one cached factory ([BUG-892](../bugs/BUG-892-FIXED.md),
  P6, 2026-09-25).** `images`/`forms`/`scripts`/`links`/`embeds`/`plugins`/`anchors`/`applets` are
  getters on the `document` literal calling `_lumen_document_collection(key, selector)`, which
  builds a live `_lumen_make_nid_collection` Proxy once per key and caches it in
  `__lumen_document_collections` — that is what makes each `[SameObject]` and `plugins === embeds`
  (same key). A new collection is one getter line; do not bypass the cache, or identity breaks.
  `links` is `a[href], area[href]` — the selector engine returns tree order, not selector order.
- **`document.all` carries the real `[[IsHTMLDDA]]` slot ([BUG-1057](../bugs/BUG-1057-FIXED.md),
  GAP-DOCALLDDA, P1, 2026-09-19).** `typeof document.all === 'undefined'`, falsy, `== null`/`==
  undefined`, yet `!== null` and a live collection under the hood (`length`, indices, `item()`,
  `namedItem()`, named access), plus HTML's `[[Call]]` (`document.all('id')` ≡ `namedItem`). The two
  V8 primitives it needs — `ObjectTemplate::MarkAsUndetectable` and the mandatory
  `SetCallAsFunctionHandler` — have no `rusty_v8` binding, so `crates/js/cpp/undetectable.cc` (one
  header-free translation unit, compiled by the crate's new `build.rs` under `v8-backend`) binds the
  symbols that are already inside the prebuilt `rusty_v8.lib`. Wrapper and interceptors live in
  `v8_runtime/html_all.rs`; the collection itself stays the shim's existing
  `_lumen_make_nid_collection`. WPT `document-all.html` 2/2. Upstream PR
  [denoland/rusty_v8#2078](https://github.com/denoland/rusty_v8/pull/2078) would let all of this be
  deleted in favour of a crate-provided `mark_as_undetectable()`.

- Dedicated/shared-worker `importScripts` executes imported source as a classic
  `v8::Script` in the current worker context, rather than indirect eval.
  Strict-script function/var declarations and global lexical bindings survive
  subsequent imports; thrown values and syntax errors propagate synchronously.
  Regression coverage is in `worker_import_scripts_preserves_strict_global_declarations`
  and `shared_worker_import_scripts_preserves_globals_and_exceptions`.
  WPT `workers/WorkerGlobalScope_importScripts.htm` passes; IndexedDB's
  `writer-starvation` helpers now resolve but still encounter missing worker
  `self.indexedDB`. This does not close the WPT-RUN-7 stability debt.

- **`XMLHttpRequest.send()` gates its synchronous mode on `Document-Policy`/`Permissions-Policy`
  `sync-xhr` and reports the outcome ([BUG-953](../bugs/BUG-953-FIXED.md), GAP-POLICYREPORT, P1,
  2026-09-18).** `ReportingObserver` (`reporting_api.rs`) existed but nothing ever constructed a
  `document-policy-violation`/`permissions-policy-violation` report. `xhr.rs::send()` now calls the
  native `_lumen_xhr_check_sync_policy()` binding right before an `async === false` request reaches
  `_lumen_fetch_sync*` — it returns the two headers' disposition (`enforce`/`report`/absent),
  resolved shell-side from `lumen_network::document_policy`/`permissions_policy` against the
  response headers. An enforcing disposition on either header throws `DOMException('...',
  'NetworkError')` **before** the request is sent; a report-only disposition lets `send()` proceed
  and delivers a report via `_lumen_deliver_report` with `{featureId: 'sync-xhr', disposition,
  sourceFile, lineNumber, columnNumber}` — the two headers are checked and reported independently,
  matching the spec's separate violation-report types. Confirmed live: all four
  `document-policy`/`permissions-policy` `reporting/sync-xhr-*.html` WPT files pass under
  `run_report.py` (previously TIMEOUT/uncaught-throw). No other Document/Permissions Policy feature
  has a check point yet — the header parsers are feature-agnostic, so adding one is a
  `page_source.rs`-side lookup, not a new parser.

- **`history.pushState`/`replaceState` resolve their URL, and a traversal restores both halves
  of the entry ([BUG-829](../bugs/BUG-829-FIXED.md), P1, 2026-08-25).** One reported defect, three
  boundaries. **(1)** The `url` argument went into `_lumen_location_update` verbatim, so
  `pushState(s, '', '?x')` left `location.href === '?x'` with an empty `search`. It now goes
  through `_lumen_history_state_url`: `new URL(url, _lumen_document_base_url())` — the **document
  base URL** HTML LS §7.4.6 step 3 asks for, not `location.href`, and the two differ on a page with
  `<base href>` — plus `_lumen_history_can_rewrite_url` (the spec's «can have its URL rewritten»:
  a difference in scheme/username/password/host/port is refused; an HTTP(S) document is then free
  inside its origin, while under any other scheme only the fragment may differ). Both throw
  `SecurityError` **before** `_lumen_history_push`, since a refused call must leave the session
  history untouched. `""` as the third argument is now a real relative reference resolving to the
  base URL, where it used to collapse into the "argument omitted" branch. **(2)** In the shell, the
  `pushState` drain stored the back-stack entry with `display_url: self.display_url.take()`, which
  is `None` until the first `pushState` (the document URL lives in `source`), and
  `_lumen_deliver_popstate` reads an empty URL as «keep the current one» — so a traversal restored
  the state and left `location` on the pushed address. It falls back to the document's own URL now,
  the way `current_display_url` does. **(3)** The one worth carrying: `fire_popstate` built
  `_lumen_deliver_popstate({state_json}, '{url}')` with the JSON embedded **bare**, on the
  reasoning that valid JSON is a valid JS expression — but the shim takes JSON *text* and runs
  `JSON.parse` on it, so it got an object literal, the parse threw, and every traversal delivered
  `state: null`. It went unnoticed because `null` is the only value that round-trips through that
  confusion unchanged. The text is serialized into a JS string literal now
  (`serde_json::to_string`), and the call is built by `popstate_eval_source` so both argument
  encodings can be asserted without a live runtime. Accepting either shape on the shim side was
  rejected: a string state (`pushState("hi")`) is indistinguishable from JSON text that way.

- **The node wrapper's interface lives on a shared prototype, not on every node
  ([BUG-849](../bugs/BUG-849-FIXED.md), P1, 2026-08-23).** `_lumen_build_element` used
  to mint the whole DOM interface per node — **236 own properties** (the builder's object
  literal, the `Object.defineProperty(_obj, …)` block after it, and a `get`/`set` pair for
  each of the 84 `_LUMEN_EVENT_HANDLER_ATTRS` names), i.e. 251 accessor closures and ~83
  method closures, costing ~142 µs per `createElement` and killing the process at 40 000
  script-built nodes (1.4 GB, `Fatal JavaScript out of memory`). The members are now built
  once into `_LUMEN_WRAPPER_MEMBERS` / `_LUMEN_WRAPPER_CD_MEMBERS` (Text/Comment `data`,
  `nodeValue`) / `_LUMEN_WRAPPER_ON_MEMBERS` (`on<type>`, elements only) and installed by
  `_lumen_wrapper_proto_for(iface, isCharacterData)` on one memoised object per interface
  prototype; a node owns `__nid__` and nothing else, plus up to four lazy slots
  (`classList`/`style`/`dataset`/`attributes`, previously closure variables the builder
  created unconditionally). Measured: builder 129,6 → 3,1 µs, `createElement` 176,3 → 6,0 µs,
  `el.id` read 2,5 → 0,3 µs. Since [BUG-1122](../bugs/BUG-1122-FIXED.md) (P6, 2026-09-25)
  the bundle is installed on the interface prototypes themselves, as WebIDL §3.7 requires —
  `Node.prototype` (the `_LUMEN_NODE_MEMBER_NAMES` list), `Element.prototype` (everything
  else plus the `on<type>` accessors), `CharacterData.prototype` (ChildNode members, `data`,
  `nodeValue`), `ProcessingInstruction.prototype` (`target`) — by `_lumen_install_node_members`,
  not on a hidden per-interface object below `HTMLDivElement.prototype` (the BUG-849 layout,
  which libraries reading members off `Element.prototype` — ShadyDOM, DOMPurify — could not
  see). Consequences before editing the bundle: a member reads its node through
  `this.__nid__`, and every installed copy is wrapped so a receiver without one (the
  interface prototype itself, a JS-only detached node) gets `undefined` from a getter, a
  no-op setter and `TypeError` from a method — never a lazy slot frozen onto
  `Element.prototype`. A nested callback inside a member must not repeat the
  `var nid = this.__nid__;` prologue (`this` is the global object there). A member that also
  exists on an `HTML*Element.prototype` is now *shadowed by* the interface's own (BUG-383's
  `select.remove(index)` resolves through `HTMLSelectElement.prototype`), so a tag-specific
  override belongs there. Re-installing a bundle member later (`web_api_shim_mid_b4.js`'s
  `replaceChild`) goes through `_lumen_install_node_members` too — editing
  `_LUMEN_WRAPPER_MEMBERS` after the fact changes nothing. Interning
  ([BUG-291](../bugs/BUG-291-FIXED.md)) and `instanceof` ([BUG-322](../bugs/BUG-322-FIXED.md))
  are unchanged; `Object.keys(el)`/`for…in` still do not enumerate the interface.
- **`permissions.query()` recognises names instead of saying yes to all of them
  (BUG-386, P3, 2026-08-10).** The Permissions API used to be 25 lines of
  `WEB_API_SHIM`: one `_perm_denied` array of 11 names and `granted` for
  everything else, including names the engine had never heard of. That is not a
  default policy but a missing WebIDL conversion — and it destroys the one thing
  `query()` is for, since a page asks `query({name: 'X'})` precisely to learn
  whether `X` exists. Now a module of its own, `permissions.rs`, built on two
  rules: **(1)** a 34-name registry, everything else rejected with a `TypeError`
  (rejection, never a synchronous throw — `query` returns a promise); **(2)**
  every recognised name carries an explicit state, with no fallback branch, so a
  new name cannot be added without classifying it (the
  `every_recognised_name_has_a_state` gate). `granted` is reserved for
  operations that really have their specified effect today — the clipboard
  natives, unpartitioned cookies, `IdleDetector`'s OS idle polling — and
  everything else is `denied`, which is what keeps `queryLocalFonts()`'s gate
  shut until OS font enumeration has a way to ask the user. `notifications` is
  not a table entry at all: it is read off `Notification.permission` at query
  time, because copying the engine's own answer into a table only lets the two
  drift. `PermissionStatus` extends the shim's `EventTarget` via
  `Reflect.construct` (so the base's body runs without going through the
  throwing no-constructor stub), `name`/`state` are readonly prototype getters
  over a private `WeakMap` and `state` recomputes on every read, so it cannot go
  stale. To keep the `change` machinery from being ornamental, the internal
  `_lumen_permission_state_changed(name)` is called from
  `Notification.requestPermission()` — and only on a real move, since an event
  for an unchanged value would misreport the engine. `navigator.permissions` is
  installed as an own property and becomes a readonly accessor on
  `Navigator.prototype` in the finalize pass below.
- **`navigator` members are moved onto `Navigator.prototype` at the end of
  `install_dom` (BUG-624, P3, 2026-09-25).** `WEB_API_SHIM` creates `navigator`
  as `Object.create(Navigator.prototype)`, and the page shim plus ~40 modules
  keep hanging their members on the *instance*;
  `navigator_bindings::finalize_navigator_interface_v8` (run right before the
  BUG-378 seal) turns function values into prototype operations and everything
  else into brand-checked, setter-less prototype getters, leaving the singleton
  with no own properties. Trap: after `install_dom`, `navigator.x = v` is a
  silent no-op and `Object.defineProperty(navigator, …)` shadows the getter as
  an own property — code that must change a member on a live page redefines
  the getter on `Navigator.prototype` (see `user_agent_override_script`). A
  module adding a `navigator` member must keep it `configurable: true`, or the
  pass has to leave it on the instance.
- **Sensors are real `EventTarget`s, and the two abstract bases are not
  constructible (BUG-394, P3, 2026-08-11).** `generic_sensor.rs` used to define
  a private `_SensorEventTarget` mixin "to avoid depending on a global
  `EventTarget`" — a QuickJS-era motivation that outlived the engine it was
  written for. `Sensor.prototype` now descends from the shim's own
  `EventTarget`, so `once`/`capture` and the `on<type>` step come from the same
  implementation as every other event source; the module refuses to install at
  all without global `Event`/`EventTarget` (the `permissions.rs` precedent —
  install order guarantees them on a page, since `install_dom` evaluates
  `WEB_API_SHIM` before every `install_v8!` module). `new Sensor()` and
  `new OrientationSensor()` throw `TypeError: Illegal constructor` on a
  `new.target` check; subclasses enter the same body through
  `Sensor.call(this, options)`, where `new.target` is undefined. Inheriting the
  real base also meant deleting `start()`'s hand-written `onactivate` call —
  `dispatchEvent` performs that step itself, so keeping both would have
  delivered `activate` twice. `SensorErrorEvent` is still not an `Event`
  ([BUG-761](../bugs/BUG-761-FIXED.md)).
- **`queryLocalFonts()` exists, and the 2020-draft `navigator.fonts` is gone
  (BUG-385, P3, 2026-08-10).** `local_font_access.rs` implemented a WICG draft that
  was dropped before the API shipped: `navigator.fonts.query()` — a surface no
  browser exposes and no test calls, i.e. an own enumerable `navigator` property
  that is a fingerprint and nothing else — while `queryLocalFonts()`, the entry
  point every real page and all six upstream `font-access` tests start from, did
  not exist. `FontData` was an ES5 constructor assigning its four fields onto
  `this`, so `window.FontData({family: 'LEAK'})` (a plain call, no `new`) wrote
  `family`/`style`/`fullName`/`postscriptName` onto `window` instead of throwing.
  The shim now follows `FSAL_SHIM`'s WebIDL idiom: no constructor, readonly
  prototype getters over a private `WeakMap`, `Symbol.toStringTag`,
  non-enumerable globals, argument conversion reported as a rejection. The §2
  gates (transient activation → `SecurityError`, `local-fonts` permission →
  `NotAllowedError`) are written **now**, fail-closed, even though Phase 0 has
  nothing to withhold — Phase 1 must not be able to land without them, which at
  the time meant [BUG-386](../bugs/BUG-386-FIXED.md) answering `granted` by
  default (fixed 2026-08-10: `local-fonts` is `denied`, so the gate is what
  holds the branch shut). OS font
  enumeration stays unimplemented (`[]`); the natives are captured in closure
  scope at install time, so page script cannot shadow their names to feed the
  shim a font list of its own.
- **One `FileSystemDirectoryHandle`, and `navigator.storage.getDirectory()` returns
  it over a real sandbox (BUG-372, P3, 2026-08-10).** `storage_manager.rs` used to
  define a second class of that name inside its shim's IIFE and resolve
  `getDirectory()` to *that*, so the engine had two same-named classes with disjoint
  method sets and every method of the one a page actually got answered without a file
  system behind it (`getFileHandle()` → an object literal with no `getFile()`,
  `removeEntry()` → a successful promise that removed nothing). The stub is gone;
  `getDirectory()` builds the root through the private `__lumen_fsa_internal` factory
  `filesystem_access.rs` publishes (BUG-374 took the public constructor away) and
  rejects with `NotSupportedError` if that shim did not install, rather than
  substituting a look-alike. Behind it: `filesystem_access::opfs_root_entry_json`
  creates `<exe_dir>/data/opfs/<origin-slug>/` (portable-data convention, not
  `%APPDATA%`; slug = readable prefix + FNV-1a of the *full* origin, because an opaque
  origin is a whole URL) and hands out an ordinary `DIR_REG` grant for it. `DirGrant`
  gained `writable`: the OPFS subtree is writable and subdirectories inherit it, a
  picked directory stays read-only, which is what tells `{create:true}` apart from
  `NotAllowedError`. The directory natives now take `create`/`recursive` and answer
  with a **DOMException name** (`{"error":"…"}`) instead of `null` — "missing",
  "read-only grant" and "wrong kind" are three different answers, and collapsing them
  into one falsy value was half the bug. `_lumen_fs_resolve` compares two grant ids in
  Rust (no path crosses into JS); `_lumen_writable_from_token` lets an OPFS file
  handle write straight to its file, because routing it through the save dialog would
  have replaced one silent wrong answer with another. Entry names are validated in
  Rust (`valid_entry_name`) — without that, `{create:true}` is a write-anywhere
  primitive. Directory listings mint a grant per entry
  (BUG-750, closed with BUG-374 below).
- **File System Access is a WebIDL hierarchy, and none of it is constructible from
  page script (BUG-374, P3, 2026-08-10).** `FSAL_SHIM` used to define three unrelated
  ES5 constructor functions. Ten reported divergences followed from that one shape:
  no `FileSystemHandle` base on the global (so `if (window.FileSystemHandle)`
  feature-detects concluded the API was missing), public constructors that took the
  internal grant id as an argument, `kind`/`name` as enumerable **writable own data
  properties** (`fileHandle.kind = 'directory'` was accepted, after which the object
  lied about its own type), no `Symbol.toStringTag`, no
  `queryPermission`/`requestPermission`/`remove`/`getUniqueId`/`move`, no async
  iteration of a directory, a writable stream that was not a `WritableStream` and
  whose `seek`/`truncate` returned a resolved promise and did nothing, no
  `FileSystemSyncAccessHandle`, no `[Serializable]`, and pickers that took an options
  dictionary and ignored it whole. Three transferable points:
  * **`isSameEntry` cannot compare grant tokens.** Every `getFileHandle()` mints a
    fresh one, so two handles on the same file compared unequal. Comparison goes
    through `_lumen_fs_unique_id`, a per-path label drawn from the same CSPRNG as a
    grant id — *not* a hash of the path, which would let a page confirm a guessed
    absolute path by comparing digests.
  * **A writable stream is a queue.** Commands join it synchronously at call time, so
    `w.write(x); w.truncate(1); w.close();` without `await` cannot commit before the
    write lands. Deferring the enqueue by even one microtask lets a later command
    overtake an earlier one — which is exactly how the first version of the tests
    failed, with an empty file.
  * **A handle caches nothing the file system owns.** `getFile()` re-stats through
    `_lumen_fs_file_size`: the size captured when the handle was created goes stale
    the moment anything writes, and a `File` that reads new contents while reporting
    the old length is a silent wrong answer (the live probe caught `hello/0`).

  `structuredClone` gained an extension point for `[Serializable]` platform
  interfaces (`window.__lumen_platform_cloners` in `dom.rs`, a closed-over
  (test, clone) list) — a platform object cloned as a plain object loses its class and
  its internal slots. The picker gate reads `navigator.userActivation`, backed by a
  real transient-activation clock since GAP-USERACT ([BUG-751](../bugs/BUG-751-FIXED.md),
  fixed 2026-09-21) — a real mousedown/pointerdown/click/keydown-keyup gesture is
  required, not always granted.
- **`FileSystemObserver` is a snapshot differ, not an OS watcher (BUG-389, P3,
  2026-08-10).** There is no file-watching dependency in the workspace and none was
  added: `_lumen_fs_observe` snapshots the observed subtree, `_lumen_fs_poll_changes`
  re-snapshots and diffs, and one shared `setInterval` (100 ms) drives every live
  observation. Four points worth carrying:
  * **Two snapshots cannot show a rename.** A move looks exactly like a
    disappearance plus an appearance, so `moved` is only reported when a poll saw
    *exactly one* of each carrying identical metadata (kind, length, mtime — all
    preserved by `rename`, none by a fresh write). Ambiguous polls stay two honest
    records rather than one invented one; guessing here would report a `moved`
    between two unrelated files that happened to change in the same tick.
  * **What the snapshot omits is load-bearing.** It holds kind/length/mtime and
    deliberately not the full `Metadata`: comparing access time would report
    `modified` for a plain read.
  * **The observation state lives in Rust, not in the shim.** A page that dropped
    its observer must stop costing a directory walk per tick, and the origin check
    has to happen where the grant registries are. Installing for a new document
    revokes the previous one's observations exactly as it revokes its grants.
  * **A poll tick is a test step, not a wall-clock wait.** The unit-test harness
    stubs `setInterval` into a callback collector and exposes `__tick()`, so the
    JS-level tests assert on delivered records without sleeping — and without the
    flakiness a real 100 ms interval would bring.
- **File-API grants are unguessable, origin-bound and page-scoped; the natives are
  off the global object (BUG-371, P3, 2026-08-10).** The documented "JS only receives
  an opaque token" model did not hold: all ten `file_input`/`filesystem_access`
  natives were plain `window` properties and all three registries
  (`FILE_REGISTRY`/`DIR_REG`/`WRITE_REG`) were process-global with counters starting
  at 1, so any page could read every file the user had ever picked, walk a granted
  directory (`_lumen_dir_get_file` *mints* new read tokens), or overwrite another
  page's open save handle — by enumerating `1, 2, 3, …`. Three mechanisms now:
  (1) ids are 128 bits of `getrandom` entropy as a 32-char hex **string**
  (`file_input::new_grant_id`) — an `f64` cannot carry that, hence all ten natives
  moved from numeric to string parameters and the JSON carries `"token":"…"`;
  (2) every registry entry records its issuing origin (`file_input::origin_for_url`
  — tuple origin for URLs with a host, the full URL for `file:`/`data:`/`about:`, so
  two local pages never share one), and the reader's origin is captured **in Rust**
  at install time from `page_url`, never taken from a JS argument (unlike the
  SW/Cache natives, where origin is a forgeable argument); (3) installing a
  document's bindings revokes the previous document's grants on that same origin, so
  a token does not outlive its page. On top of that `install_dom` calls
  `file_input::seal_file_natives_v8` once both shims have copied the bindings into
  closure variables, deleting all eleven names (ten natives + the
  `__lumen_fs_internal` bridge) from the global object — `FSAL_SHIM` moved into an
  IIFE for this. `File`'s token and the handles' internals
  (`_token`/`_size`/`_pathId`/`_id`/`_closed`) live in `WeakMap`s and the public
  `File` constructor no longer accepts `_token` from its options dictionary. The
  shell reads the origin back via `file_input::active_document_origin()` rather than
  re-deriving it from `PageSource` — a second derivation would drift silently (every
  read would just return an empty string). WebIDL shape of the handles stays with
  [BUG-374](../bugs/BUG-374-FIXED.md).
- **`on<type>` event handler content/IDL attributes on live elements (BUG-360, P3,
  2026-08-09).** `<div onclick="…">`/`el.onclick = fn` now actually fire — previously the
  attribute was never compiled and all three live dispatch paths (`_lumen_dispatch`,
  `_lumen_dispatch_bubble`, `_lumen_dispatch_rich`) only consulted `_lumen_listeners`
  (`addEventListener`), ignoring `on<type>` entirely, so even a manually-assigned
  `el.onclick` never ran. New `_lumen_on_handlers` table (`nid:type` key, cleared by
  `_lumen_gc_collect` alongside `_lumen_listeners`) backs a curated
  `_LUMEN_EVENT_HANDLER_ATTRS` accessor list (GlobalEventHandlers) on every live element;
  `<body onload>` forwards to `window.onload` per HTML LS §8.1.7.3 (the one attribute in
  that forwarding set actually evidenced by a failure — `check-layout-th.js`'s
  `<body onload="checkLayout(...)">` idiom, blocking dozens of `css/css-overflow`/
  `css-sizing`/`css-scrollbars` WPT files). 11 tests in `dom.rs::tests::v8_inline_event_handlers`.
  **Non-obvious:** `WEB_API_SHIM` (`dom.rs:324`) is a plain `"..."` Rust string, not a raw
  string — a bare `"` anywhere inside it (even in a `//` comment) silently truncates the
  literal and turns everything after it into raw Rust source until the next stray `"`,
  producing a wall of "character literal"/"unknown prefix" errors anchored deep inside
  unrelated JS, nowhere near the actual mistake. Cost real time on this fix; see the
  warning comment now sitting right above the `const` declaration.
- **`dom.rs` test monolith, timing/observer families ([P1] P3-v8-s12b-24-perf-observers,
  2026-07-30).** Performance API + PerformanceObserver (incl. the single-type observe form),
  `queueMicrotask` + rAF/cAF with EE-5 vsync batching, and
  MutationObserver/ResizeObserver/IntersectionObserver — 71 tests — now in
  `dom.rs::tests::v8_perf_observers`; QuickJS copies deleted. Needed no new mechanics: one
  `v8_runtime_with_dom` twin, and the six non-`eval` runtime methods the bodies use
  (`update_layout_rects`, `update_viewport_size`, `take_raf_pending`, `take_dom_dirty`,
  `raf_pending_flag`, `dom_dirty_flag`) already exist on `V8JsRuntime` with identical signatures.
  **Non-obvious:** `_lumen_drain_microtasks` is a deliberate no-op stub on the V8 side
  (`v8_runtime.rs:3611` — the compat-layer closure cannot reach the isolate for
  `perform_microtask_checkpoint`), and V8 runs a checkpoint after every script. That makes
  microtask *ordering* observable from Rust for the first time — the three ported
  `queue_microtask_*` tests only pinned the function's existence, since a QuickJS `eval()`
  returned with the job queue unprocessed — so a 72nd test was added asserting the callback runs
  neither inline at the call site nor later than the end of the queuing script. A test needing a
  forced flush where V8 does not choose one must split into two `eval` calls; there is no drain
  primitive.
- **`dom.rs` test monolith, navigation/URL/storage families ([P1] P3-v8-s12b-24-nav-url-storage,
  2026-07-29).** Location/`NavigateRequest` + fragment navigation + History API
  (`pushState`/`replaceState`, `popstate`/`hashchange`), Web Storage, `URLSearchParams`/`URL` —
  67 tests — now in `dom.rs::tests::v8_nav_url_storage`; QuickJS copies deleted, and with them the
  last callers of `runtime_with_url`/`runtime_with_storage` (both helpers moved into the V8 module).
  **Non-obvious:** `V8JsRuntime::new()` tolerates repeated construction inside one test process —
  `local_storage_persists_across_runtimes` builds two runtimes over a shared
  `Arc<Mutex<WebStorage>>` and passes, so the isolate-lifecycle worry the scoping note raised for
  the IndexedDB reload cluster does not apply. Green 67/67 with untouched bodies; the 19 `URL`
  tests pin Lumen's own Phase-0 plumbing, *not* the spec — `URL.prototype` setters were still dead
  (BUG-375, fixed 2026-08-10) and `Url::resolve` still kept dot-segments (BUG-346), both
  engine-agnostic.
- **`URL` component setters go through re-serialization, not per-setter patching (BUG-375,
  2026-08-10).** A `URL` object keeps its components in non-enumerable slots; each of the nine
  writable setters writes only its own slot and then calls `_lumen_url_reserialize`, which rebuilds
  the href with `_lumen_url_serialize` (URL Standard §4.1) and re-parses it through the *same*
  `_lumen_parse_url` the constructor uses. Derived components (`host` after a `port` write,
  `origin` after a `hostname` write) therefore fall out of one parse instead of being maintained by
  hand nine times, and the shim still has exactly one URL parser. **Non-obvious:** the parse result
  carries `hasAuthority`, because an empty `host` does not distinguish an authority-bearing URL
  from an opaque-path one (`mailto:a@b`) — the serializer needs it to decide whether to emit `//`,
  and the host-ish setters need it to know they must be no-ops. A component whose spec attribute is
  readonly (`origin`, `searchParams`) is defined with **no** `set` at all; the previous
  `set: setter || function() {}` idiom made strict-mode writes silently disappear.
- **`dom.rs` test monolith, mock-provider families ([P1] P3-v8-s12b-24-ws-sse, 2026-07-29).**
  WebSocket (incl. mock session + binary mode), EventSource/SSE, fetch bindings and IME +
  bfcache — 73 tests — now in `dom.rs::tests::v8_ws_sse`; QuickJS copies deleted. **Non-obvious:**
  the mock provider structs (`JsWebSocketProvider`/`JsSseProvider` impls) port verbatim — they
  implement `lumen_core::ext` traits and never name an engine type — and `V8JsRuntime::install_dom`
  takes the providers at the same argument positions as the QuickJS one, so only the
  `runtime_with_*` constructors change. `_lumen_pump_websockets`/`_lumen_pump_sse` deliver queued
  events under V8 unchanged. Green 73/73 with untouched bodies; the three EventSource/Worker bugs
  found on this slice (BUG-362/363/364, all since fixed) were engine-agnostic shim gaps this suite
  didn't cover on *either* engine — "73/73 green" was not a spec-conformance claim.
- **`dom.rs` test monolith, first porting slice ([P1] P3-v8-s12b-24-core, 2026-07-29).** The
  "Core DOM basics" family (console/SVG/wrapper identity/`self`&`window`, Canvas 2D,
  `getElementById`/`querySelector`/attributes/`textContent`/`Image`, `alert`/`print`, timers +
  `scheduler.postTask`, History API) — 99 tests — now lives in `dom.rs::tests::v8_core`, a nested
  module gated `#[cfg(feature = "v8-backend")]`; the QuickJS copies are deleted. **Where to look:**
  everything still under `mod tests` directly is unported and runs against `QuickJsRuntime`;
  everything under a `v8_*` nested module is ported. Twin constructors `v8_runtime_with_dom` /
  `v8_runtime_with_url` mirror the outer helpers — `V8JsRuntime::install_dom`'s signature is
  identical to `QuickJsRuntime::install_dom`. **Non-obvious:** a helper whose only callers move
  into the V8 module must move with them, otherwise it is dead code in a build *without*
  `v8-backend` and `clippy -D warnings` goes red only in that configuration — check both.
  Slice log and the two behavioral divergences found (`register_img_bitmaps`,
  `getContext('webgl')`) — `docs/tasks/ph3-v8-migration.md`.
- **`V8JsRuntime::register_img_bitmaps` ([P1], 2026-07-29, [BUG-447](../bugs/BUG-447-FIXED.md)).**
  Mirrors the QuickJS method: clears `img_bitmap_store` (navigation-scoped) and writes the
  `(nid, Arc<Image>)` pairs **on the JS thread** via `run`, because the store is `thread_local!`.
  It had no V8 counterpart at all, and the shell's `PersistentJs` trait default silently absorbed
  the missing override — `drawImage(imgElement, …)` painted nothing on the default engine.
- **ES modules on V8 — `<script type=module>` ([P1] P3-v8-s12b-23, 2026-07-29, closes
  [BUG-350](../bugs/BUG-350-FIXED.md)).** New `v8_esm.rs`: `script_compiler::compile_module`
  → `instantiate_module` → `evaluate` → `perform_microtask_checkpoint`; `V8JsRuntime` now
  overrides `eval_module`/`register_module_source` (the `ext.rs` trait default ran module
  source through classic `eval`, which rejects top-level `export`/`import` at parse time) and
  gains `set_import_map`, which the shell calls on the V8 branch. **Non-obvious:** V8's
  `ResolveModuleCallback` is a captureless `extern "C" fn` — there is no `data` pointer — so
  the module registries (sources, compiled modules, `identity_hash → specifier`, page URL,
  import map) live in a `thread_local!` on the isolate's JS thread, not in the `Arc<Mutex<…>>`
  fields the rquickjs `Loader`/`Resolver` share with `QuickJsRuntime`. Specifier resolution is
  *not* duplicated: `esm::resolve_specifier_with` is the shared core both engines call, so
  import maps / relative URLs / the virtual `lumen://inline-N` base cannot drift. Import
  attributes (`with { type: 'json' }`) and dynamic `import()` use V8's native machinery (the
  callback's `FixedArray`; `set_host_import_module_dynamically_callback`), so the Phase 0
  `import_attributes.rs` preprocessor is rquickjs-only; `import.meta` is filled by a host callback
  (`v8_esm::install_import_meta_hook`, BUG-753 срез 3; the source-level `import_meta.rs` transformer is gone) —
  its `.url`/`.resolve()`/`.env` shape is Lumen policy.
  `.resolve()` delegates to `esm::resolve_module_specifier` (WHATWG URL
  parsing, import map, `TypeError` for an unmapped bare name — BUG-1135); the loader's
  `resolve_specifier_with` stays lenient (bare name echoed back). 21 tests in `v8_esm.rs`. **Gap:** the shell never calls `register_module_source`, so a
  page's `import './x.js'` still fails "module not found" —
  [BUG-446](../bugs/BUG-446-FIXED.md), engine-independent (rquickjs had it too).
- **`[Exposed=Worker]` members come from one place: `dom::install_worker_exposed_v8`
  (WORKER-1, 2026-09-23).** It evaluates `worker_exposed_shim()` — verbatim slices of the page
  program (`EVENT_SHIM`, `EVENT_TARGET_SHIM`, `PERFORMANCE_SHIM`, the URL pair, `TEXT_ENCODING_SHIM`,
  `ABORT_SHIM`, `STREAMS_SHIM`, `HEADERS_SHIM`, `FETCH_BODY_SHIM`, `FORM_DATA_SHIM`,
  `FILE_API_SHIM`, `WEBSOCKET_SHIM`) plus
  `WORKER_LOCATION_NAVIGATOR_SHIM` — **and registers the natives those slices call** plus
  `DOMException`. All three worker flavours reach it through
  `worker::install_worker_scope_globals_v8`. The trap it closes: a slice shipped without its
  natives defines the class and dies on the first method call (`TextDecoder.decode` →
  `_lumen_text_decode`, which only the page's `install_text_decoder` registered). Moving a
  further `[Exposed=*]` block to workers = cut it into its own `shim/*.js` (splice order is
  pinned by `web_api_shim_splices_its_parts_in_source_order`), add it to
  `worker_exposed_shim()`, register its natives here — never a second copy in `worker.rs`.
  A slice may only name what a worker scope has: page-only helpers go through a `typeof`
  guard or `_lumen_et_report` (the `WebSocket` slice, WORKER-1 срез 3; `ABORT_SHIM`'s listener
  errors, срез 4). A native that needs a
  per-page provider is registered provider-less here and rebound by the flavour's thread
  before the script runs (`dom::bind_worker_websocket_v8`, called by the dedicated and shared
  runners; a service worker keeps the provider-less `error`+`close(1006)` behaviour). Its
  natives come from one builder shared with the page (`install::net::websocket_natives`).
- **A dedicated/shared worker's `fetch()` returns the page's `Response` (WORKER-1 срез 5).**
  `crate::worker_net` registers natives of the page's shape over a per-scope body store —
  `_lumen_worker_net_fetch` leaves the body in a "last body" slot, `_lumen_stream_alloc`/
  `_lumen_fetch_body_*` read it — so `FETCH_BODY_SHIM`'s network factory
  `_lumen_response_from_fetch_cache` works unchanged, and `_lumen_document_base_url` is the
  worker's script URL. Read the body **before** the next `_lumen_worker_net_fetch`: the slot is
  single, exactly like the page's `FetchCache`. The worker `XMLHttpRequest`
  (`shim/worker_net_shim.js`) is still its own, smaller class than the page's `xhr.rs` (that
  one runs on the page-only `_lumen_fetch_async_*` natives); an async request does its
  synchronous network call in a `setTimeout(0)` task, so handlers assigned after `send()` fire.
  The service worker keeps its own `Request`/`Response` (`sw_worker.rs`), evaluated over the
  slice's — their shape is part of the `respondWith` round trip.
- **A worker's sockets are polled by its task loop (WORKER-1 срез 3, BUG-1071).** A
  `WebSocket` event lands on the provider's threads with nothing to wake the worker thread,
  so `worker::run_worker_tasks` pumps `_lumen_pump_websockets()` once per turn (its own
  `eval`, so a handler's promise reactions get their checkpoint) and caps the
  `recv_timeout` at `WORKER_SOCKET_POLL` (10 ms) while `_ws_instances` is non-empty. An
  idle worker without sockets still blocks indefinitely.
- **Nested dedicated workers (WORKER-2, 2026-09-25, [BUG-1076](../bugs/BUG-1076-FIXED.md)).**
  `run_worker_thread_v8` installs the page's own `WORKER_SHIM` into the worker isolate
  (`install_worker_constructor_v8`) over a `NestedWorkers` of its own — registry + message /
  error / port queues, the worker-side twin of the page's `V8JsRuntime` fields. With no shell tick
  behind it, the worker's task loop drains those queues itself (`deliver_worker_queues`, the same
  routine `V8JsRuntime::pump_workers` calls) and caps its sleep at `WORKER_SOCKET_POLL` while a
  child is alive or has something queued. The child reuses the parent's `JsFetchProvider`,
  `WebSocket` provider, determinism config, blob store and **`MessagePort` id counter** — the
  counter must stay the one shared with the page, which is why `install_worker_bindings_v8` is
  now a wrapper that only creates it. When the loop exits (`close()`, `terminate()`, channel
  closed) `NestedWorkers::terminate_all` sends `Terminate` to every child, which does the same for
  its own. A relative child URL resolves against the parent worker's script URL
  (`worker_net_shim.js`'s `_lumen_document_base_url`). Not covered: `Worker` in
  `SharedWorkerGlobalScope`, and CSP `worker-src` for a child is the page's policy (the provider's),
  not one delivered with the parent worker's own script.
- **Module workers + `WorkerOptions` ([P1], 2026-08-24,
  [BUG-777](../bugs/BUG-777-FIXED.md)).** Four things worth carrying. (1) *The options parser is
  its own shim.* `worker::WORKER_OPTIONS_SHIM` is evaluated by **both** `install_worker_bindings_v8`
  and `install_shared_worker_bindings_v8` and guards on its own global, because `SHARED_WORKER_SHIM`
  is a separate `rt.eval` a fix inside `WORKER_SHIM` never reaches (the BUG-780 lesson) and the
  shared-worker unit tests install their bindings without the dedicated-worker ones. (2) *A worker
  runtime never goes through `install_dom`*, so the two writes that arm the ESM loader
  (`v8_esm::set_page_url` + `set_fetch_provider`) have to be made explicitly — the new
  `V8JsRuntime::set_module_context` does them on the runtime's own JS thread, which is the only
  thread that can see that thread-local state (V8's resolve callback is capture-less). The script is
  then evaluated with `eval_module_at`, not `eval_module`, so a relative `import` resolves against
  the worker's URL rather than the page's — the same reason that method exists for an external
  `<script type=module src>`. (3) *The measurement was blocked by something else entirely.* Every
  WPT worker resource branches on `'DedicatedWorkerGlobalScope' in self && self instanceof
  DedicatedWorkerGlobalScope`, and a scope that answers `false` there executes none of its branches
  — so `dedicated-worker-options-type.html` failed even its **classic** subtests. The interface
  objects now come from a factory in the shared `WORKER_LOCATION_NAVIGATOR_SHIM`
  (`_lumen_define_worker_scope(name)`), called by each flavour with its own name, and carry
  `instanceof` through the global object's prototype chain rather than a `Symbol.hasInstance` trick
  — that way `EventTarget.prototype`'s methods reach the scope as HTML LS says, and own globals
  (`globalThis.x = …`) still shadow the chain. (4) *A shared worker's thread is spawned by its first
  connect*, so the top-level `eval` always finishes before any `Connect` arrives and
  `broadcast_shared_worker_error` reached an empty client map — a script that failed to load left
  its page waiting for the run timeout. A module worker makes that the common case (every failed
  `import` in the graph lands there), so the failure is now remembered in `pending_error` and
  replayed to each client as it connects.
- **`WorkerLocation`/`WorkerNavigator` in every worker scope ([P1], 2026-08-24,
  [BUG-776](../bugs/BUG-776-FIXED.md)).** `location` and `navigator` were plain `ReferenceError`s
  in a dedicated and a shared worker (`navigator` in the service worker too), so any script
  reading either died on its first line — and, the exception never leaving the worker, WPT saw a
  TIMEOUT rather than a FAIL. Four points worth carrying. (1) *Where the split falls.* The two
  interfaces are one shim (`dom.rs::WORKER_LOCATION_NAVIGATOR_SHIM`, evaluated by
  `worker::install_worker_scope_globals_v8` for all three flavours) — but it builds only the
  `navigator` singleton, because `location`'s URL is per-flavour: the dedicated and shared workers
  learn theirs from a Rust-set `_lumen_worker_location_url`, the service worker derives it from its
  scope, and each calls the shared `_lumen_make_worker_location(url)` itself. It is the one part of
  `worker_exposed_shim()` that is **not** a verbatim slice of the page program (the page has no
  `WorkerLocation`), which the splice test now asserts from both sides. (2) *No new plumbing
  argument.* `location` needs the worker's **unreduced** script URL while BUG-778's
  `_lumen_worker_base_url` needs it emptied for a `blob:`/`data:` worker; rather than thread two
  strings that a call site could swap, the JS constructors now pass the script URL alone and Rust
  derives the base with `worker::worker_base_url` — so `_lumen_create_worker`/`_lumen_sw_connect`
  kept their arity and the `''`-for-opaque behaviour is stated once. (3) *`[LegacyUnforgeable]` is
  what the members are, literally*: own, non-configurable accessors with no setter, so
  `location.href = 1` in a (non-strict) worker script is silently dropped —
  `interfaces/WorkerGlobalScope/location/setting-members.html` asserts exactly zero exceptions
  *and* unchanged values, which a `writable: false` data property would fail on the first half in
  strict mode and a throwing setter on the second. (4) *The `NavigatorID` values may not simply be
  invented.* The page's effective `navigator` is three layers deep — `dom.rs`'s literal, then
  `surface_api`'s antidetect patch (`appName`/`appVersion`/`product`, guarded on `undefined`), then
  `navigator_bindings`'s profile override (`platform`/`language`/`languages`) — and none of them
  runs in a worker isolate. Putting the shared values into the page shim would have *silently
  disabled* the antidetect patch by making its guards see a defined property; so the page is
  untouched and `navigator_bindings::worker_navigator_id_shim` builds the worker's copy instead,
  reading the same process-global `NavigatorProfile` for the profile-driven half. The duplicated
  constants are held in step by `worker_navigator_matches_the_page_navigator`, which installs a
  real page runtime and a worker scope and compares them member by member — that test is what
  found `appCodeName` missing from `surface_api` in the first place.
- **Service-worker scope: network `importScripts`, real `fetch`, `indexedDB`,
  `MessageChannel` ([P3], 2026-08-17, `sw_worker.rs`).** The scope had no `importScripts` at all,
  a `fetch` that answered only from CacheStorage, and neither `indexedDB` nor `MessageChannel` —
  so a worker that opens with a library import (push SDK, workbox) threw on its **first line** and
  registered no listener at all; the live `tbank.ru/invest/sw.js` did exactly that. **Four
  non-obvious points.** (1) *The worker's own network must bypass the interceptor* — new
  `JsFetchProvider::fetch_bypassing_sw` (default = `fetch_sync`, real split in
  `HttpClient::fetch_request_impl`): through the ordinary path the request would reach
  `ServiceWorkerInterceptor`, which picks the worker by scope prefix and posts it a message — but
  that worker is standing inside its own `fetch` and cannot read the message, so the thread would
  wait on itself. The test asserts the counter of *intercepted-path* calls stays 0, not just that
  a body came back. (2) *`indexedDB`/`MessageChannel` are slices, not copies* — both blocks were
  cut out of the page shim into `dom.rs::IDB_SHIM`/`MESSAGE_CHANNEL_SHIM` (the pattern
  `EVENT_TARGET_SHIM`/`URL_SHIM` established for BUG-401) and are evaluated by both scopes; their
  publication switched from `window.X` to `globalThis.X`, which is the same object on the page
  (BUG-280) and the only one in a worker. `web_api_shim_splices_its_parts_in_source_order` guards
  the reassembly. (3) *the SW shim does not use `atob` for response bodies* — `atob` is now spec (binary string, BUG-1193) but historically the SW native decoded
  through `String::from_utf8` and answers `undefined` for anything else, so the shim carries its
  own base64→byte-string decoder and marks network/cache-born bodies `_binary`, decoding UTF-8
  only for those (a body the worker built itself must not be decoded twice). (4) *`importScripts`
  runs through indirect `eval`* so declarations land in the global scope, and it **throws** on a
  non-2xx status — a worker with a half-loaded library is worse than one that visibly failed.
- **Module graph fetched level by level, each level in one parallel batch ([P3], 2026-08-17,
  `v8_esm.rs::prefetch_graph`).** `ResolveModuleCallback` must return a module *synchronously*,
  so every registry miss inside it is a blocking network round trip on the JS thread; a
  code-split bundle therefore paid the **sum** of its round trips (`tbank.ru/login/`: 31 chunks
  × ~63 ms = 1937 ms of frozen JS thread, measured with `LUMEN_ESM_TRACE=1`). Now a freshly
  compiled module's `Module::get_module_requests()` is read *before* `instantiate_module`, each
  request resolved through the same `resolve_specifier_with`, and the whole level fetched by 8
  scoped threads at once — the same shape as HTML LS §8.1.3.2 "fetch the descendants of a
  module script". Same page: 2 batches, 367 ms. **Three non-obvious points.** (1) *Compiling the
  level is not the goal, it is the only way to see the next one* — imports are readable only off
  a parsed module, so each round compiles what it just fetched. A module already in the map is
  reused, never recompiled: a second `Module` under the same key would run the body twice.
  (2) *Prefetch errors are swallowed on purpose* (`tc_scope` around the compile, `failed` map for
  the network): a 404, a parse error or a dead host must reach the page from the resolve callback
  exactly as without prefetch, one exception per import — the prefetch only warms the registry.
  (3) *Worker threads must not touch the registry* — `EsmState` is `thread_local!` to the isolate
  thread, so `fetch_over_network` takes the provider by argument and returns raw text; the JS
  thread alone writes `sources`/`failed`. Levers: `LUMEN_NO_ESM_PREFETCH=1` (rollback),
  `LUMEN_ESM_TRACE=1` (census). The A/B gate is the peak count of concurrent module requests
  (≥2 with prefetch, exactly 1 without), not wall-clock.
- **Live "prepare the script element" — dynamically inserted `<script>` ([P3],
  2026-08-09, closes [BUG-571](../bugs/BUG-571-FIXED.md)).** Script execution used to be
  the shell's one-shot walk of the parsed tree (`main.rs::collect_scripts_ordered`, once per
  navigation), so a `<script>` built with `document.createElement` and appended into the live
  document was inert forever. The live half of HTML LS §4.12.1 now lives in the shim
  (`dom.rs`, `_lumen_script_*` block); the shell is untouched. **Non-obvious, three points.**
  (1) *Membership, not a flag:* `createElement`/`createElementNS` put a `<script>`'s nid into
  `_lumen_script_pending`, and preparation deletes it — so the map is simultaneously the
  "which elements may run" filter and the spec's per-element `already started` flag. Parser
  and fragment-parser (`innerHTML`) scripts never enter it, which is exactly why they stay
  spec-inert with no extra check. (2) *One hook, not thirty:* the insertion hook wraps the
  `_lumen_append_child` / `_lumen_insert_before` **natives** rather than the ~30 shim methods
  that call them (`appendChild`, `insertBefore`, `replaceChild`, `append`/`prepend`/`before`/
  `after`/`replaceWith`, `select.add`, `insertAdjacentElement`, …) — the natives are globals
  set with a plain `ctx.global().set`, so reassigning them from the shim is legal and every
  present *and future* insertion path is covered. Cost when nothing is pending is one property
  read. (3) *Module bodies bypass the shell:* `_lumen_esm_register` /
  `_lumen_esm_register_inline` write straight into `v8_esm`'s thread-local source map (plain
  map writes — a compat-layer native cannot re-enter V8), after which the shim calls dynamic
  `import()`. That `import()` is compiled lazily through `new Function`, not written as a
  literal, because the shim is compiled as one classic script and a host refusing dynamic
  import in that position would take the entire shim down instead of just module scripts.
  **Gap:** `run_dump` never ticks timers, so under `--dump-layout` only the synchronous inline
  path is observable; external/module scripts need a live window (same as any `setTimeout`).
- **The same machinery now carries `<link rel=stylesheet>` ([P3], 2026-08-09, closes
  [BUG-722](../bugs/BUG-722-FIXED.md)).** The block above was written strictly for `<script>`,
  so a dynamically inserted stylesheet link fired neither `load` nor `error` — the shell picks
  such a sheet up for the cascade on its next tree walk, but nothing ever told the page. Since
  `'onload' in link` is `true`, feature detection in the wild takes the event branch over its
  timer fallback, and a loader shaped like `'onload' in o ? o.onload = a : setTimeout(a, 50)`
  waits forever. Everything is renamed `_lumen_script_*` → `_lumen_resource_*` and the pending
  map holds the element **kind** (`'script' | 'link'`) instead of `true`; `_lumen_link_prepare`
  is the `<link>` branch. **Non-obvious:** the `load` is driven by the shim's *own* `fetch` of
  the href, not by a report from the cascade loader — the shell re-collects link hrefs from the
  whole tree (`main.rs::collect_link_hrefs`) and has no per-node completion signal to forward.
  So `load` means "the bytes arrived" (a second, cache-warm request), not "the sheet is in the
  cascade" — the same approximation the `<script>` path already makes. ~~Deliberately narrow:
  `rel=stylesheet` only (giving `preload`/`prefetch` an event would mean fetching resources the
  page never asked for) and `createElement`-minted links only, exactly like scripts.~~ That
  narrowness turned out to be the whole of [BUG-826](../bugs/BUG-826-FIXED.md) — see the next
  entry.
- **Resource hints ride it too ([P1], 2026-08-25, closes
  [BUG-826](../bugs/BUG-826-FIXED.md)).** `rel=preload`/`modulepreload`/`prefetch` produced no
  HTTP request **at all** and no event either way: the preload scanner's
  `Event::SubresourceHintFound` had exactly one consumer in the workspace — the shell's stderr
  logger — so the log printed `⤷ preload js …` for a request nobody made. `_lumen_link_prepare`
  now calls `_lumen_link_hint_prepare` alongside its stylesheet branch (independently: a
  `rel='preload stylesheet'` element is two link types), and a *parser*-written hint, which
  never passes through the insertion hook at all, is picked up by `_lumen_link_hints_scan()`
  from `_lumen_apply_ready_state('interactive')`. **Non-obvious, in order of how likely each is
  to bite:** (1) HTML LS §4.6.7's refusals are silent, so an `as` in no state, a non-matching
  `media` and a `type` the destination cannot consume must fetch nothing *and* fire nothing —
  `preload/onload-event.html` asserts exactly that, and firing `error` there would fail it;
  (2) `modulepreload` inverts one of those — a valid non-script-like destination fires `error`,
  while an *unknown* `as` keyword is in no state and falls back to the default `script` and
  loads; (3) `_lumen_link_hint_done` is keyed per **node**, not per URL, because it doubles as
  the "already started" flag when the insertion hook and the document pass overlap on one
  element; (4) a `modulepreload` body enters the module map only when the response's
  content-type is a JS type — registering a CSS/JSON body under the URL would turn a later
  import's type rejection into a syntax error (BUG-896). `link.relList`/`a.relList` landed with
  it (`_lumen_make_class_list` generalized to `_lumen_make_attr_token_list(nid, attrName)`),
  declared per interface rather than in the shared wrapper table for the BUG-796 reason: the
  supported-token sets of `<link>` and `<a>` differ. Residual: the `Link:` response-header form
  ([BUG-906](../bugs/BUG-906-FIXED.md)) and (when this was written) both the preload cache and the early start
  (both since done, [BUG-907](../bugs/BUG-907-FIXED.md)).
- **`document.currentScript` ([P3], 2026-08-09, closes
  [BUG-486](../bugs/BUG-486-FIXED.md), last blocker of
  [BUG-703](../bugs/BUG-703-FIXED.md)).** Missing from the engine outright until now. It is a
  **stack** (`_lumen_current_script_stack`), not a single slot: a classic script may
  synchronously insert and run another one, and the outer script has to see itself again once
  the inner one returns. Push/pop brackets the body on both execution paths — the dynamic one
  in `_lumen_script_execute_classic(text, nid)` and the parser one in the shell, where
  `ScriptSource` now carries the `<script>`'s `NodeId` all the way through
  `resolve_script_sources` into `run_scripts_with_dom` (which brackets each classic `eval`,
  error branches included, or one throwing script would leave a stale value behind for every
  script after it). Modules, event handlers and any asynchronous callback read `null` for
  free — the stack is empty by the time a task or microtask runs, which is exactly the spec's
  rule. **Non-obvious:** the property must also exist on detached documents (always `null`)
  — feature detection that reads `undefined` there takes a different branch. **Why it
  matters beyond WPT:** self-locating bundles key themselves off it; tbank.ru's 44 micro-block
  bundles all registered under the key `undefined` (`currentScript.dataset.mmid`), overwriting
  each other, so the app found none of its 81 blocks and rendered a blank page.

- **Document Picture-in-Picture reaches a real OS window ([P1] P3-pip, 2026-07-17).**
  `documentPictureInPicture.requestWindow({width,height})` (`document_pip.rs`) called
  `_lumen_pip_request_window(width,height)` — but that native was never registered, so the
  call silently no-op'd and no window ever opened. `pip_bindings.rs` now registers it
  (`into_v8_fn2`), enqueuing a new `PipRequest::OpenDocument { width, height }` the shell drains
  into `open_pip_os_document` (real sized always-on-top winit window). `PictureInPictureWindow`
  is unified: `document_pip.rs` defines the class (it installs first, alphabetically) and
  `video_pip.rs` reuses `globalThis.PictureInPictureWindow` rather than defining a rival one
  (falling back to its own minimal definition only when evaluated in isolation, e.g. its own
  rquickjs unit tests). Both PiP paths publish the active window as
  `globalThis.__lumen_pip_active_window`, so `_lumen_pip_deliver_resize(w,h)` (shell → JS on
  OS-window resize) updates whichever session is open and fires its `resize` event. Follow-up
  at the time: forwarding the page's real DOM content into the document-PiP window
  (`PictureInPictureWindow.document` was still an in-memory stub) — done in later slices
  (`p1-docpip-content`/`p1-docpip-authorcss`, see `ROADMAP.md` P3-pip). 6 new tests across
  `pip_bindings.rs` + `document_pip.rs`.
- **`CustomStateSet` reflects into `data-lumen-state-<name>` ([P1] P3-customstate, 2026-07-17).**
  `element_internals.rs`'s `ELEMENT_INTERNALS_SHIM` (shared by both engines — QuickJS
  `install_element_internals_bindings` and V8 `install_element_internals_bindings_v8` eval the
  same string) — `add`/`delete`/`clear` now call `_lumen_set_attr`/`_lumen_remove_attr` on the
  host element, same sentinel-attribute bridge as `:fullscreen`/`:modal`. The CSS-side matcher
  (`PseudoClass::State`, `layout/src/style.rs`) landed earlier (2026-07-15) on the mistaken
  assumption this reflection already existed — it didn't; `CustomStateSet` only held an in-memory
  `Set`. 2 new tests (add/delete/clear round-trip, delete-of-absent-state no-op).
- **`structuredClone` — spec-conformant cycles/typed-arrays/DataCloneError
  (`P3-structclone` partial, [P1] 2026-07-18).** The shared `WEB_API_SHIM`
  implementation (`dom.rs`) now threads a `memory` Map (original → clone) through
  a nested `clone()` recursion, so self-referential and diamond-shared object
  graphs round-trip with preserved identity instead of overflowing the stack.
  Added: BigInt passthrough; `Boolean`/`Number`/`String` wrapper objects;
  `ArrayBuffer` (deep-copied via `slice(0)`) and every typed-array/`DataView`
  view (re-viewed over a single cloned backing buffer, so two views of one
  buffer stay one buffer after cloning); `SharedArrayBuffer` passed by reference.
  Non-serializable values (functions, symbols) now throw a `DataCloneError`
  `DOMException` per HTML LS §2.7, instead of the old silent passthrough/drop.
  Validated by 9 new `dom::tests::structured_clone_*` (rquickjs) plus a
  consolidated V8 mirror `v8_runtime::tests::structured_clone_cycles_typed_arrays_and_dataclone_error`
  (`--features v8-backend`, the default engine per ADR-018).
- **`structuredClone`'s `transfer` option (`P3-structclone`, done, [P1] 2026-09-19).**
  `web_api_shim_tail_b.js`: `structuredClone(value, {transfer: [...]})` now
  detaches instead of copying. ArrayBuffer uses the engine's own
  `ArrayBuffer.prototype.transfer()` — confirmed present in this V8 150.1.0 embed
  (contradicts the older claim a few sections below in this file, at the BYOB
  reader entry; that deviation could be revisited as separate follow-up work, not
  done here). OffscreenCanvas/ImageBitmap have no native detach: both are thin JS
  wrappers around an integer `__canvas_id__` handle (`offscreen_canvas.rs`), so
  `_lumen_transfer_one` moves the handle to a fresh wrapper object and clears the
  original's copy — no Rust change needed or made. Since BUG-933 (2026-09-24)
  `ImageBitmap` is a real class whose `__canvas_id__` is a prototype getter over
  a private `__bitmap__` slot, so the bitmap branch delegates to
  `_lumen_image_bitmap_transfer` (installed by `offscreen_canvas.rs` next to the
  class) instead of rebuilding a literal — an assignment to the getter would not
  detach the source. Transferables are resolved into
  `structuredClone`'s `memory` map *before* the value graph is walked, so the
  existing `memory.has(v)` identity check picks up the moved-to object wherever
  the original is referenced. MessagePort as a Transferable and the transfer list on
  `Window.postMessage`/`Worker.postMessage` are separate paths (BUG-1812, BUG-868):
  `postMessage` itself still accepts `transfer` only through its own bridge machinery
  (`_lumen_port_prepare_transfer`), not through `structuredClone`. 4 new tests in
  `dom/tests/v8_url_abort_clone_blob.rs`.
- **`_lumen_dispatch_pointer_move_coalesced` — real Pointer Events L3 §4.1
  `getCoalescedEvents()`/`getPredictedEvents()` (`P3-pointerfull`, 2026-07-17).**
  New engine-agnostic `WEB_API_SHIM` function (`dom.rs`, registered on
  `window`): takes a JSON array of `[x, y]` CSS-px samples batched by the
  shell (`Lumen::flush_pointer_moves`, `crates/shell/src/main.rs`) and builds
  one `PointerEvent` per point, dispatching the last as the "main" event via
  `_lumen_dispatch_rich`. `getCoalescedEvents()` returns the full list (main
  event last, by reference); `getPredictedEvents()` linearly extrapolates 2
  points from the last two samples' velocity, `[]` below 2 samples. The
  older `_lumen_dispatch_pointer_event`'s `[ev]`/`[]` stubs were kept
  unchanged for non-move types (down/up/enter/leave/over/out,
  `_lumen_dispatch_capture_event`) and one-off synthetic pointermove
  (pointer-lock, automation) — already spec-correct for a genuinely single,
  non-coalescing event. 3 new tests (`dom::tests::pointer_move_coalesced_*`),
  green under both QuickJS (default) and `--features v8-backend`. See
  `subsystems/shell.md` for the shell-side buffering; `docs/tasks/ph3-pointer-events-l3.md`.
- **Touch dispatch (TOUCH-1-S3, 2026-10-04).** `_lumen_dispatch_pointer_event` takes optional trailing `pointerId, pointerType, isPrimary, width, height, pressure` (defaults `1`/`'mouse'`/`true`/`1`/`1`/`0.5` while a button is down; `_lumen_pointer_identity`), carried into the coalesced and predicted events; for a non-mouse pointer `pointerup`, not `pointerdown`, is the activation trigger (HTML LS). `_lumen_dispatch_touch_event(nid, type, touches, changedTouches, targetTouches, mod)` builds `Touch`/`TouchList`/`TouchEvent` from `{identifier, target_nid, clientX, clientY, radiusX, radiusY, force}` descriptors (trusted, bubbling, cancelable except `touchcancel`) and returns the `dispatchEvent` result; `touchend` marks user activation. Nothing in the shell calls it yet (S4/S5); `ontouch*`/`maxTouchPoints` are untouched. Tests in `v8_bug688_touch_events.rs`, `v8_event_classes.rs`.
- **`window` is now the engine's real global object (BUG-280 fix, [P2] P2-wpt S4, 2026-07-16).**
  `WEB_API_SHIM` copies every own property of `window` onto `globalThis` (values via plain
  assignment — required because some quickjs-ng built-ins like `addEventListener` are
  non-configurable-but-writable, `defineProperty` would throw on them; accessors via
  `Object.defineProperty` to preserve the live getter/setter rather than freezing a one-time
  read), then `window = globalThis`. From then on `window === self === globalThis`, matching
  the real-browser invariant, so a property assigned via `window.x = ...`/`self.x = ...` —
  including dynamic, not-known-in-advance names (`testharness.js`'s `expose(fn, name)`) — is
  reachable as a bare identifier, same as any real browser. Shared `WEB_API_SHIM` source fixes
  both engines (V8 `v8_runtime.rs` evaluates the same string). Verified: mirrored unit-test
  pairs `dynamic_window_property_is_bare_reachable`/`dynamic_self_property_is_bare_reachable`
  in both `dom::tests` (rquickjs) and `v8_runtime::tests` (V8, `--features v8-backend`), plus
  live BiDi `script.evaluate` probes against the default V8 dev-release build.
  Follow-up fix alongside: `File.prototype` now extends `Blob.prototype` (`file_input.rs`, W3C
  File API §4) — this fix made `window.File` reach the real global `File`, surfacing the missing
  prototype link. Fixing BUG-280 got the WPT smoke test far enough to expose a second, unrelated
  blocker — [BUG-291](../bugs/BUG-291-FIXED.md), now fixed (see below).
- **`document.getElementsByTagName(tag)` (BUG-279 fix, [P2] P2-wpt S4, 2026-07-13).**
  Was missing entirely from `var document = {...}` in `dom.rs` — broke `testharness.js`'s own
  module-level setup (`test_timeout()`/`get_script_url()` call it unconditionally) with a
  `TypeError`. Delegates to the existing `_lumen_query_selector_all` bridge, same pattern as
  `querySelectorAll` (a bare tag name / `*` is already a valid CSS type/universal selector).
  Returns a static array, not a live `HTMLCollection` (same simplification `querySelectorAll`
  already makes). `Element.prototype.getElementsByTagName` is still missing (out of scope)
  — closed later by BUG-416 below, **which also replaced the delegation described here**.
- **`getElementsByTagName`/`getElementsByTagNameNS` on `Element` + `…NS` on `document`
  (BUG-416 fix, [P3] 2026-08-22).** The element had neither method and the document had no
  `…NS`; fixing that also had to undo the delegation the BUG-279 entry above describes,
  because a CSS type selector is the wrong matcher for a tag name: `matches_simple`
  (`style.rs:9602`) compares it to the local name by **exact string equality** and
  `parse_ident` does not fold case, so `document.getElementsByTagName('DIV')` answered `[]`
  instead of every `<div>`, and a non-identifier name (`'a b'`) parsed as some other selector.
  Name matching now lives in the shim as three shared helpers —
  `_lumen_tag_name_predicate` / `_lumen_tag_ns_predicate` / `_lumen_collect_matching` — and
  the selector engine is used only as the tree-order subtree walker (`'*'`). DOM LS §4.5
  verbatim: an HTML-namespace element folds ASCII case, anything else (SVG/MathML/no
  namespace) matches its qualified name exactly, `…NS` treats `null` and `''` alike as "no
  namespace" with `'*'` a wildcard in either position and a case-sensitive local name.
  A `null` local name is what the native side answers for every non-element node, so it
  doubles as the element check — that is what keeps a `'*'` ask off text nodes. All three
  consumers share the predicates: live document, live element wrapper (descendants only) and
  the detached document ([BUG-415](../bugs/BUG-415-FIXED.md)), whose own `'*'` branch used to
  return text nodes because `_detached_walk` visits every child. Two things the fix cannot
  reach: markup-parsed foreign content is still HTML-namespaced ([BUG-685](../bugs/BUG-685-OPEN.md)),
  so the case rule is only observable on `createElementNS`-built subtrees; and
  `'getElementsByTagName' in Element.prototype` stays `false` like every other member of this
  wrapper factory ([BUG-747](../bugs/BUG-747-FIXED.md)).
- **`getElementsByClassName(names)` on `document` + `Element` (BUG-302 fix, [P3] 2026-07-19).**
  Was missing from the main `WEB_API_SHIM` (only `dom_parser.rs`'s `VElement`/`VDocument` had it)
  — `news.ycombinator.com` scripts died wholesale on `el.getElementsByClassName is not a function`.
  Helper `_lumen_class_selector(names)` splits the whitespace-separated token list, drops empties
  and builds a compound class selector (`.a.b`); an empty token list returns `null` so callers
  short-circuit to `[]` (a `''` selector would throw). The `document` variant delegates to
  `_lumen_query_selector_all`, the `Element` variant to the scoped `_lumen_query_selector_all_scoped`
  (descendants only). Static array, not a live `HTMLCollection`, same as `getElementsByTagName`.
  Known limitation (as with `getElementsByTagName`): class tokens are spliced into the selector
  without CSS escaping — exotic class names with special chars are unsupported.
- **`document.getElementsByName(elementName)` + the `NodeList` interface (BUG-412 fix, [P3] 2026-08-20).**
  The third accessor of HTML LS §3.1.5 was missing outright (`'getElementsByName' in document` ===
  `false`), so every call threw `is not a function`. Unlike its two neighbours above it returns a
  **live** collection: `_lumen_make_nid_collection` — the `Proxy` `document.images` already uses —
  over `_lumen_elements_named_nids(name)`. Three details worth keeping in mind when touching it:
  (1) the member query is the fixed selector `[name]` plus a JS string comparison, **not** a
  `[name="…"]` selector, so an argument with quotes/backslashes/newlines needs no CSS escaping
  (the known limitation of `getElementsByClassName` above does not apply here);
  (2) members are filtered by `_lumen_is_html_namespace`, because the spec matches HTML elements
  only — with markup-parsed foreign content still landing in the XHTML namespace
  ([BUG-685](../bugs/BUG-685-OPEN.md)) that filter only bites for `createElementNS`-built nodes so far;
  (3) `NodeList` (DOM §4.2.10.1) is a separate marker interface from `HTMLCollection` — HTML LS
  requires this accessor to return one, and the WPT interface test asserts `instanceof NodeList` **and**
  `!(instanceof HTMLCollection)`. To keep one `Proxy` implementation for both, the shared factory took a
  third parameter `noNamed`, which drops the named half (`namedItem`, `list['someName']`, named
  own-keys): that is `HTMLCollection` behaviour (DOM §4.2.10.2) and a `NodeList` must not have it.
- **`Image` / `HTMLImageElement` constructors (BUG-305 fix, [P3] 2026-07-19).**
  Both were absent from `WEB_API_SHIM`, so `new Image()` (image preloading, tracking pixels, canvas
  sources) threw `Image is not defined` and took the whole script down (ria.ru). Added two global
  declarations before the `document` literal: `function HTMLImageElement() {}` (bare interface global;
  `instanceof` was not wired at the time — element wrappers were plain objects, since fixed by BUG-322)
  and `function Image(width?, height?)`
  which does `document.createElement('img')`, sets the width/height content attributes from its args,
  and **returns** the element (a returned object wins over `this`), so `new Image()` yields a native
  `<img>` wrapper that participates in layout/paint. Companion change: `_lumen_build_element` now
  reflects the `src` content attribute (`get/set src`, shared by `<img>/<script>/<iframe>/<source>`),
  so `img.src = …` reaches layout; the getter returns the raw attribute string (URL resolution
  deferred), empty string when unset. `onload`/`onerror` on JS-initiated fetch stays deferred.
- **Namespaced attribute accessors on `Element` (BUG-309 fix, [P3] 2026-07-19).**
  `setAttributeNS`/`getAttributeNS`/`removeAttributeNS`/`hasAttributeNS` were absent — WPT
  `dom/nodes/Element-hasAttribute.html` §1 threw `el.setAttributeNS is not a function`. Added the
  four methods to `Element.prototype` right after `hasAttribute`. Lumen's attribute model is
  name-only, so the `namespace` argument is accepted but ignored: each method stores/looks up the
  attribute under its qualified name, matching the name-based `getAttribute`/`hasAttribute` lookup;
  `setAttributeNS` fires the custom-element `attributeChangedCallback` hook exactly like
  `setAttribute`. The Attr-node variants (`getAttributeNodeNS`/`setAttributeNodeNS`) are omitted —
  the base `getAttributeNode`/`setAttributeNode` do not exist in the shim either (no Attr node
  objects), so adding only the `NS` forms would be inconsistent.
- **ElementTraversal + `ParentNode.children` + `Node.parentNode` (BUG-310 fix, [P3] 2026-07-19).**
  `childElementCount`/`firstElementChild`/`lastElementChild`/`nextElementSibling`/
  `previousElementSibling` were entirely absent, `.children` was a bare array (no `.item()`), and —
  surprisingly — element wrappers had only `parentElement`, never `parentNode` (so
  `node.parentNode.children` threw `Cannot read properties of undefined`). Fix, all in the shared
  `WEB_API_SHIM`: element-only helpers `_lumen_is_element_nid` (element = not a text node and
  tag-name not `#`-prefixed — `_lumen_get_children` returns text/comment children too) and
  `_lumen_element_child_nids` (element children in tree order); the five traversal accessors on the
  element wrapper (siblings locate the node among the parent's element children and step past text);
  a `parentNode` getter mirroring `parentElement`. `children` (element + `DocumentFragment`) is now
  a live `HTMLCollection` built by `_lumen_make_html_collection` over a `Proxy` — `length`, numeric
  indices, `item(i)` and `namedItem(name)` re-query the live tree on every access; the prototype is
  the marker `HTMLCollection` (exposed as `window.HTMLCollection`) so `x instanceof HTMLCollection`
  holds. Consumers that index `el.children[i]`/read `.length` are unaffected (no array methods were
  used on `.children`). `Element-children.html`'s two subtests were WPT-FAIL at the time (needed
  `ownKeys`/`getOwnPropertyDescriptor` traps for enumeration, and a `[[Prototype]]` on element
  wrappers for `instanceof`) — both closed since, see BUG-323 and BUG-322 below.
- **`Node.isConnected` (DOM §4.4, BUG-311 fix, [P3] 2026-07-19).** Was entirely absent (returned
  `undefined`). Added as a getter on the element wrapper in the shared `WEB_API_SHIM`: a node is
  connected iff `documentElement` (`<html>`, via `_lumen_get_html_element`) is on its ancestor chain
  (walked with `_lumen_get_parent`) or is the node itself — a detached subtree's topmost ancestor is
  an orphan node, so it reports `false`; after `remove()` a node reports `false` again. WPT
  `Node-isConnected.html` «Test with ordinary child nodes» now PASSes. Known limitation: «Test with
  iframes» stays WPT-FAIL — it needs separate iframe sub-documents via `contentDocument`, which the
  shim does not model as distinct connected trees.
- **`document.createProcessingInstruction(target, data)` (DOM §4.5, BUG-313 fix, [P3] 2026-07-19).**
  Was entirely absent. Added to the `document` literal in the shared `WEB_API_SHIM`, plus two
  top-level helpers before it: `_lumen_is_xml_name(s)` (an `^[NameStartChar][NameChar]*$` regexp built
  from the XML 1.0 Name production ranges — BMP only; the astral `#x10000-#xEFFFF` range is omitted
  since no subtest exercises it; the split ranges are what correctly exclude `U+00D7` (×) and `U+00B7`
  (·) from NameStartChar while still admitting `·` as a NameChar, e.g. `A·A`), and
  `_lumen_make_processing_instruction(target, data)` (a detached JS-only CharacterData node — PIs never
  participate in layout — exposing `target`/`data` (mutable)/`nodeValue`/`nodeType 7`/`nodeName`/
  `length`/`ownerDocument`). The method throws `DOMException(…, 'InvalidCharacterError')` (legacy code
  5, set by the `v8_runtime.rs` DOMException polyfill) when `target` is not a valid XML Name or `data`
  contains `?>`. Closes 8 of the 11 WPT `Document-createProcessingInstruction.html` sub-fails (the
  `INVALID_CHARACTER_ERR` group). The remaining 3 (`Should get a ProcessingInstruction …`) assert
  `pi instanceof ProcessingInstruction` / `pi instanceof Node` — now satisfied by BUG-314 (the PI
  object's `[[Prototype]]` is `ProcessingInstruction.prototype`). 3 unit tests
  (`dom::tests::create_processing_instruction_*`).
- **DOM node-family interface globals + `Comment`/`Text`/`DocumentFragment` constructors (DOM §4,
  BUG-314 fix, [P3] 2026-07-20).** Node-family interfaces were entirely absent as globals, so a bare
  `x instanceof Node` or `window['Comment']` threw `X is not defined` / `is not a constructor`, taking
  whole scripts (and testharness feature-detection) down. New "DOM interface constructors" block in the
  shared `WEB_API_SHIM`: (1) bare, non-constructible interface globals for reference/`instanceof`
  resolution — `Node`/`Element`/`CharacterData`/`Attr`/`Document`/`DocumentType`/`ProcessingInstruction`
  /`HTMLElement` (hoisted function declarations) plus ~36 `HTML*Element` generated via `globalThis[name]`
  with an `name in globalThis` guard (so the richer pre-existing `HTMLImageElement`/`Image` pair is not
  clobbered); prototypes chain `HTML*Element → HTMLElement → Element → Node`. (2) constructible
  `new Comment(data)`/`new Text(data)` build detached CharacterData objects via
  `_lumen_make_character_data(nodeType, nodeName, data, proto)` with the full prototype chain
  (`Comment.prototype → CharacterData.prototype → Node.prototype`) and working `instanceof`; `data` is
  stringified per DOM §4.5 (undefined → `''`, first argument only). `new DocumentFragment()` returns a
  native (arena-backed) empty fragment; `_lumen_make_document_fragment` gained `ownerDocument`/
  `firstChild`. Element wrappers stayed plain native-backed objects at the time, so
  `el instanceof HTMLDivElement` was still false — closed by BUG-322 below. 4 unit tests
  (`dom::tests::{comment_text_constructors_build_nodes, character_data_prototype_chain,
  document_fragment_constructor, dom_interface_globals_defined}`).
- **`document.doctype` + constructible `new Document()` (DOM §4.5/§4.9, [BUG-321](../bugs/BUG-321-FIXED.md)
  fix, [P3] 2026-07-20).** Follows up BUG-314's node-family work. New natives in **both** engines
  (`dom.rs` + `v8_runtime.rs`): `_lumen_is_doctype(nid)`, `_lumen_get_document_doctype()` (the document's
  doctype child), `_lumen_get_doctype_field(nid, 'name'|'public'|'system')`. Shim: `_lumen_make_doctype(nid)`
  builds a DocumentType wrapper (`nodeType 10`, prototype `DocumentType.prototype` → `instanceof` works),
  interned in the shared `_lumen_element_wrappers` cache so `document.doctype === document.childNodes[1]`
  (same object) and `_lumen_gc_collect` purges it. `document` gained kind-aware `childNodes` (maps children
  through `_lumen_make_node`, which routes doctype→`_lumen_make_doctype`, else `_lumen_make_element`) and a
  `doctype` getter. `Document` is now constructible — a detached document tracking its children in a JS
  array with `createElement`/`createTextNode`/`appendChild`, a `doctype` getter (scans for `nodeType 10`,
  `null` on a fresh document) and `documentElement`. Passes both WPT `dom/nodes/Document-doctype.html`
  subtests. Element-wrapper `instanceof HTMLXElement` (BUG-321 item 3) is NOT part of this — spun off
  as BUG-322 (fixed below). 3 unit tests
  (`dom::tests::{document_doctype_is_document_type, document_doctype_null_when_absent,
  new_document_constructor}`).
- **HTMLCollection `for-in`/`Object.getOwnPropertyNames` enumeration (DOM §4.2.6.2, BUG-323 fix,
  [P3] 2026-07-21).** The live `HTMLCollection` `Proxy` (`_lumen_make_html_collection`) had no
  `ownKeys`/`getOwnPropertyDescriptor` traps, so enumerating one (`for...in`, `Object.keys`,
  `Object.getOwnPropertyNames`) silently yielded nothing despite `length`/`item()`/`namedItem()`
  all working. Fix: both traps added, backed by a new `_lumen_html_collection_own_names` helper
  (same id-then-name pass as the existing `_lumen_html_collection_named`) — numeric indices
  `enumerable: true`, `id`/`name`-derived keys `enumerable: false` (visible via
  `getOwnPropertyNames`/`hasOwnProperty`, not `for-in`), matching real engines. Unit test
  `html_collection_supports_enumeration`.
- **HTMLCollection is iterable — `forEach`/`entries`/`keys`/`values`/`@@iterator` (BUG-1792 fix,
  [P3] 2026-11-14).** `HTMLCollection.prototype` had no `Symbol.iterator` while `NodeList.prototype`
  did (BUG-994), so `[...el.children]`/`for..of` over every collection (`children` on HTML/SVG/MathML/
  shadow-host elements, `ShadowRoot`, `template.content`, `Document`, `getElementsByTagName`, … — all
  build on `_lumen_make_html_collection` over this prototype) threw `TypeError: … is not iterable`
  (lenta.ru player code). The HTML spec doesn't declare the interface iterable, but all three engines
  do (Blink/WebKit `iterable<Element>`, Gecko since FF 51), so spread over a collection is de-facto
  platform behaviour. Trap for future shim work: every member added to a collection prototype must go
  through `Object.defineProperty` with `enumerable: false` (WebIDL interface-member semantics) — plain
  `prototype.m = fn` assignment makes it enumerable, leaks the name into `for-in` over the collection
  and breaks the BUG-323 contract (indices and named keys only); caught immediately by
  `html_collection_supports_enumeration`. Tests: `tests/cases/bug1792_html_collection_iterable.rs` (3).
- **Native element/text wrapper `[[Prototype]]` chain — `instanceof Element`/`Node`/`HTML*Element`/
  `Text`/`CharacterData` (DOM §4.9/§4.4, HTML §3.1.3, [BUG-322](../bugs/BUG-322-FIXED.md) fix,
  [P1] 2026-07-21).** `_lumen_build_element` (the single builder behind `_lumen_make_element`, used
  for both element and text nodes) always returned a plain object with no `[[Prototype]]`, so
  `document.body instanceof Element`/`Node`/`HTMLElement`, `document.createElement('div') instanceof
  HTMLDivElement`, etc. were always `false` — the gap BUG-314/BUG-321 explicitly deferred. Fix: a
  `_lumen_html_tag_prototypes` table (`TAGNAME → HTML*Element` constructor, ~40 common tags; tags
  without an entry fell back to plain `HTMLElement`, later split into `HTMLElement` vs
  `HTMLUnknownElement` by BUG-367 below) plus
  `_lumen_element_prototype_for(nid)` (non-HTML-namespace nodes — SVG/MathML — get the generic
  `Element.prototype`; the SVG shim's `createElementNS` decorator, which re-points results at typed
  `SVG*Element.prototype` afterward, chains through `Element.prototype` too via `class SVGElement
  extends Element`, so the two don't conflict). One `Object.setPrototypeOf` call at the end of
  `_lumen_build_element` — `Text.prototype` for text nodes (`_lumen_is_text_node`), else the
  tag-resolved prototype. Every accessor/method on the wrapper is still an own property, so it
  shadows the inherited chain. Fixed a latent hole found along the way: `HTMLImageElement` (BUG-305)
  had no `.prototype` chain at all (bare `Object.prototype`) — would have broken `instanceof
  Element`/`Node` specifically for `<img>` once tag-mapped; now matches the other `HTML*Element`
  interfaces (`Object.create(HTMLElement.prototype)`). Custom elements and parsed (non-
  `createElementNS`) SVG/MathML markup are untouched — separate, non-overlapping perimeters. Unit
  test `element_prototype_chain_instanceof`; full `lumen-js` suite green (2506+68, `--features
  v8-backend`).
- **DOM §4.10 `CharacterData` interface methods + real `Comment` node identity ([P1] 2026-07-21).**
  `CharacterData.prototype` gained `length`/`substringData`/`appendData`/`insertData`/`deleteData`/
  `replaceData` (all defined once on the shared prototype, so `Text`, `Comment` and
  `ProcessingInstruction` all inherit them; offset/count follow WebIDL `unsigned long` coercion —
  `>>> 0` — and out-of-range offsets throw `IndexSizeError`). Along the way, two pre-existing bugs
  surfaced: (1) `document.createComment(data)` ignored `data` and always built an empty *Text* node
  (`nodeType` 3, not 8, wrong `[[Prototype]]`) — new native `_lumen_create_comment` (mirrored in
  `dom.rs` + `v8_runtime.rs`) plus a `_lumen_is_comment_node` classifier fix `nodeType`/`nodeName`/
  `data`/`[[Prototype]]` (`Comment.prototype`) for both native (arena-backed) and `_nf_accepts`
  (`NodeIterator`/`TreeWalker` `SHOW_COMMENT`) paths; (2) `set_text_content`/`collect_text_content`
  in both engines applied Element/Document "replace all children" semantics even to a leaf
  Text/Comment receiver — detached its (empty) children and appended a *new child* text node instead
  of mutating the node's own string in place, so a second `.data` write read back a stale/duplicated
  value. Fixed by special-casing `NodeData::Text`/`NodeData::Comment` first in both setters/getters.
  3 unit tests (`dom::tests::{create_comment_is_a_real_comment_node,
  live_text_and_comment_data_mutates_in_place, character_data_methods_spec_examples}`); closes most
  of WPT `dom/nodes/CharacterData-{data,appendData,insertData,deleteData,replaceData,
  substringData,surrogates}.html`.
- **Window event handler IDL attributes and how they are dispatched (BUG-392, 2026-08-11).**
  `window.on<type>` attributes are plain nullable properties on the `window` object literal
  in `dom.rs` (`onpopstate`, `onhashchange`, `onunhandledrejection`, `ongamepadconnected`, …)
  — Window has no accessor machinery like the element-side `_lumen_on_handlers`, which is
  keyed by node id and therefore not usable here. Delivery: `window.dispatchEvent`'s generic
  branch calls `window['on' + evt.type]` *after* the explicit
  `_other_win_listeners[type]` listeners, so declaring a new handler attribute needs no
  dispatch-side change. `load`/`error` keep their own earlier branches; the engine's own
  delivery of `hashchange`/`popstate`/`message` calls the handler directly instead of going
  through `dispatchEvent` — hence no double-fire. Before BUG-392 the generic branch skipped
  the attribute entirely, so any `window.onX = fn` outside `load`/`error` (`onscroll`,
  `ongamepadconnected`) was stored where no dispatch path looked.
- **«Unload a document» — `beforeunload`/`pagehide`/`visibilitychange`/`unload` (BUG-834, 2026-08-25).**
  `_lumen_unload_document(persisted)` runs HTML LS §7.4.6 in spec order: `pagehide`
  (a real `PageTransitionEvent` now, not a plain `Event` with an expando) →
  `_lumen_apply_visibility(true)` → `unload`; `_lumen_fire_beforeunload()` runs §7.4.5
  and returns whether the page asked to stay. Both are plain global function
  declarations called from the shell (`PersistentJs::unload_document` /
  `fire_beforeunload`) at the three navigation sites, the same way
  `_lumen_bfcache_blocked` is. Three non-obvious points. (1) `_lumen_page_showing`
  mirrors the spec's «page showing» flag and makes the sequence idempotent —
  `_lumen_fire_page_lifecycle('pageshow', …)` raises it again **and** calls
  `_lumen_apply_visibility(false)`, without which a page restored into the *same*
  runtime (BUG-835 parking) would stay `hidden` for good and never pay a second
  `pagehide`. (2) `unload` goes through `window.dispatchEvent`'s generic branch —
  it has no return-value convention, so that branch's listeners-then-`on<type>`
  order with `_lumen_report_exception` is exactly right — while `beforeunload`
  needs its own loop, because only `window.onbeforeunload`'s *return value* sets
  `returnValue` (an `addEventListener` callback's does not). (3) `persisted` is the
  spec's salvageable state, not just an event flag: `unload` fires **only** when it
  is false, which agrees with `_lumen_bfcache_blocked()` below refusing the freeze
  to any page carrying an `unload`/`beforeunload` listener. `onunload`/`onbeforeunload`
  are declared on `window` so `'onunload' in window` answers true (BUG-822 precedent).
  Deliberately absent: cancelling the navigation — that needs a confirm dialog, and
  `confirm()` here is a stub returning `false`. 7 unit tests
  (`unload_document_*`, `pageshow_restores_page_showing_and_visibility`,
  `beforeunload_reports_prevent_default_and_return_value`,
  `window_declares_unload_handler_properties`).
- **`_lumen_bfcache_blocked()` — bfcache eligibility check (Ph3 `P3-bfcache` level 1, 2026-07-13).**
  Global JS function in `dom.rs` next to `_lumen_fire_page_lifecycle`. Returns
  `true` when any `_ws_instances`/`_sse_instances` entry has
  `readyState === 1` (OPEN — same numeric value for both `WebSocket` and
  `EventSource`), or a `unload`/`beforeunload` handler is registered: either
  via `addEventListener` (both fall through to the generic
  `_other_win_listeners[type]` bucket — `dom.rs`'s `addEventListener` has no
  dedicated case for them) or via the plain `window.onunload`/
  `onbeforeunload` property assignment. Called from the shell via
  `PersistentJs::has_bfcache_freeze_blocker` → `eval_js_value`. 7 unit tests
  (`dom::tests::bfcache_blocked_*`) cover each trigger plus the default-false
  and closed-WebSocket (`readyState === 3`) cases.
- **TextTrack API for `<video>` (P3-webvtt slice 4).** 2026-07-04. `video.textTracks` now exposes the shell-parsed `<track>` cues. New `text_track_store.rs` mirror (`TextTrackStore { tracks: Mutex<HashMap<u32, Vec<TextTrackData>>> }`, keyed by DOM node index, `set/get_text_track_store` process-global like `video_gif_store`); `TextTrackData { kind, label, language, mode, cues: Vec<CueData{id,start,end,text}> }`; `tracks_json(nid)` serializes one video's tracks via `serde_json`. The shell (`Lumen::sync_text_track_store`) fills it after every page-load/bfcache-restore. Native bridge `__lumen_texttracks_json(nid)` added to `video_bindings.rs`; the VIDEO_SHIM builds `TextTrackList` (`length`, indexed, `getTrackById`), `TextTrack` (`kind/label/language/mode`, `cues`→null when disabled, `activeCues` computed from `el.currentTime`, `addEventListener('cuechange')`/`oncuechange`), `TextTrackCue` (`id/startTime/endTime/text`). `cuechange` fires from the timeupdate loop, the `currentTime` seek setter, and a deferred t=0 check; the list is lazily (re)built while empty so late shell population is picked up. Tests: `text_tracks_exposed_from_store`, `text_tracks_empty_without_store_entry` (video_bindings), 3 in `text_track_store`. Deferred: `addTextTrack()`, `mode`-setter re-render. See `subsystems/shell.md` (WebVTT slice 4) for the overlay/clock side.
- **WebSocket sub-protocol + `wasClean` (Ph3 P3-ws Phase B step 2).** 2026-06-25. `new WebSocket(url, protocols)` now forwards the requested sub-protocol(s): the constructor normalises `protocols` (string or array) to a CSV and passes it through the `_lumen_ws_connect(url, csv)` bridge, which splits it into a `Vec<String>` for `JsWebSocketProvider::connect(url, protocols)`. The server-selected protocol travels back in the `Open` poll event JSON (`{"t":"open","protocol":"…"}`, sourced from `JsWebSocketSession::protocol()`) and is surfaced as `ws.protocol` in `_lumen_ws_pump_one`. `CloseEvent.wasClean` is now `true` whenever a Close frame was received (the closing handshake completed) rather than the old `code === 1000` heuristic. Tests: `websocket_subprotocol_surfaced_on_open`, `websocket_subprotocol_string_arg` (mock echoes the first requested protocol). See `subsystems/network.md` for the handshake/trait side.
- **WebSocket close/send ready-state machine (Ph3 P3-ws Phase B step 3).** 2026-06-25. `WebSocket` now enforces the WHATWG/RFC 6455 §7 send/close contract. `send()` in `CONNECTING` throws `InvalidStateError`; in `CLOSING`/`CLOSED` the data is silently discarded but still counted in `bufferedAmount` (UTF-8 byte length via the new `_lumen_ws_bytelen` `TextEncoder` helper for strings, `byteLength` for buffers). `close(code, reason)` validates the code (`1000` or `3000–4999`, else `InvalidAccessError`) and the reason (`>123` UTF-8 bytes → `SyntaxError`), and is idempotent once in `CLOSING`/`CLOSED`. The `CONNECTING`/`OPEN`/`CLOSING`/`CLOSED` constants are duplicated onto `WebSocket.prototype` so instances expose `ws.CLOSING` etc. Tests: `websocket_send_in_connecting_throws`, `websocket_close_code_validation`, `websocket_close_reason_too_long_throws`, `websocket_buffered_amount_in_closing`, `websocket_instance_constants`, `websocket_close_idempotent`.
- **Real WebGPU backend — U-4c Stage 3 sub-step 2 (canvas present).** 2026-06-21. Closes the WebGPU backend: a GPU-rendered texture now appears on the page `<canvas>`. `canvas.getContext('webgpu')` (new branch in `dom.rs` getContext, cached in `_canvas_webgpu_ctxs`) returns a `GPUCanvasContext` bound to the canvas's `__nid__`. The shim's `GPUCanvasContext.configure` allocates a real render-target `GPUTexture` (sized to the canvas) and registers the context in a shim-level `_gpuCanvasContexts` list; `getCurrentTexture` returns it; `unconfigure` destroys it and deregisters. `GPUQueue.submit` collects the texture ids written by render passes in the batch, and after a successful real `_lumen_webgpu_submit` presents every configured canvas whose current texture was a render target this submit (so unrelated compute/copy submits don't blit stale frames). Present native `_lumen_webgpu_canvas_present(nid, textureHandle)` calls `lumen_paint::webgpu_compute::texture_read_rgba` (copy-texture-to-buffer into a `MAP_READ` buffer, strip the 256-byte row padding, swap BGRA→RGBA) and `canvas2d::present_rgba(nid, w, h, rgba)` writes the dense RGBA8 into the `<canvas>` `nid`'s `Context2D` buffer + `mark_dirty`, so the shell's per-frame `flush_canvas_updates` uploads it as `canvas:{nid}`. Graceful fallback: no feature / no GPU / unknown handle → present is a no-op (canvas stays blank, as before). Tests: 3 in `webgpu_compute` (paint, GPU-gated — `texture_read_rgba_present_path_returns_cleared_frame` verifies BGRA→RGBA + row-unpad on real GPU; unknown-handle None), 2 in `canvas2d` (js — present writes pixels + marks dirty; resizes existing canvas), 2 in `webgpu` (js — unconfigure drops texture; present native rejects unknown handle). **U-4c WebGPU backend complete.**
- **Real WebGPU backend — U-4c Stage 2 sub-step 2 (compute pipelines + dispatch).** 2026-06-21. The JS compute path was a Phase 0 no-op (`createComputePipeline`/`getBindGroupLayout`/`createBindGroup`/`beginComputePass`/`dispatchWorkgroups` all returned stubs). Now WGSL actually runs on the GPU. `lumen_paint::webgpu_compute` gained four registries (shaders / compute pipelines / bind-group layouts / bind groups, monotonic handles) and functions: `shader_create` (real `wgpu::ShaderModule`), `compute_pipeline_create` (auto-layout `wgpu::ComputePipeline`, entry point), `pipeline_bind_group_layout` (`getBindGroupLayout(idx)`), `bind_group_create(layout, &[BufferBindEntry])` (buffers bound by `@binding` index), `compute_pipeline_destroy`. `GpuOp` gained `ComputePass { commands: Vec<ComputeCmd> }` (`SetPipeline`/`SetBindGroup`/`Dispatch`); `submit` records them into a real `wgpu::ComputePass` and dispatches. Pipeline/bind-group/layout creation runs under a shared `GPU_LOCK` validation error scope (`guarded_create`) so wgpu validation failures return `None` instead of poisoning later use. Five native bridges (`_lumen_webgpu_shader_create`/`_compute_pipeline_create`/`_pipeline_bind_group_layout`/`_bind_group_create`/`_compute_pipeline_destroy`); the bind-group native parses the entries JSON (lumen-js owns `serde_json`) into `BufferBindEntry` so `lumen-paint` takes no JSON dep. The shim's `GPUShaderModule`/`GPUComputePipeline`/`GPUBindGroupLayout`/`GPUBindGroup` carry opaque `_id`s; `GPUComputePassEncoder` records its command list onto the parent encoder, flushed on `queue.submit`. Graceful fallback: no feature / no GPU → compute is a no-op (WGSL can't run on the CPU), no regression. Tests: 12 in `webgpu_compute` (paint, GPU-gated — incl. `compute_pipeline_doubles_buffer` real round-trip, bad-shader reject, unknown-pipeline submit fail), 22 in `webgpu` (js — incl. `real_backend_runs_compute_shader` end-to-end doubling on GPU, pass-records-op, dispatch y/z defaults). **Stage 2 remaining (deferred):** render pipelines + canvas present.
- **Real WebGPU backend — U-4c Stage 2 sub-step 1 (GPUBuffer).** 2026-06-21. Backs the JS `GPUBuffer` with a real `wgpu::Buffer`. `lumen_paint::webgpu_compute` gained a buffer registry (`OnceLock<Mutex<HashMap<u64, BufferEntry>>>`, monotonic handles): `buffer_create`/`buffer_write` (`queue.write_buffer`)/`buffer_read` (map_async + `poll(Wait)` + get_mapped_range + unmap)/`buffer_destroy`, plus `submit(&[GpuOp])` that runs recorded command-encoder ops (currently only `CopyBufferToBuffer`) in one encoder + `queue.submit`, mirroring how a browser batches work on `GPUQueue.submit`. Five native bridges (`_lumen_webgpu_buffer_create/_write/_read/_destroy/_submit`, gated by feature `webgpu`); `_lumen_webgpu_buffer_read` is a free fn (single `'js`) returning a `Uint8Array` or null. The shim's `GPUBuffer` holds an opaque `_id`; `queue.writeBuffer`, `commandEncoder.copyBufferToBuffer` (both the 5-arg and 3-arg signatures) + `queue.submit`, and `mapAsync`/`getMappedRange`/`unmap` route through real GPU memory, each degrading to the Phase 0 in-memory path when no handle/adapter is present. `mappedAtCreation` is emulated in-memory (the native buffer stays unmapped and writable via queue). `validate_wgsl` now serializes on a `Mutex` (wgpu error scopes are a per-device stack — concurrent validations would catch each other's errors). **Stage 2 remaining (deferred):** compute pipelines + `dispatchWorkgroups`, render pipelines + canvas present. Tests: 9 in `webgpu_compute` (paint, GPU-gated skip — buffer round-trip + copy + bounds), 18 in `webgpu` (js — incl. write→copy→map round-trip, 3-arg copy, mappedAtCreation).
- **Real WebGPU backend — U-4c Stage 1 (adapter info + WGSL validation).** 2026-06-21. `navigator.gpu` was a pure in-memory JS shim (`crates/js/src/webgpu.rs`, Phase 0): fake stub adapter, no shader validation. Stage 1 adds a real wgpu device in `lumen_paint::webgpu_compute` (headless, no surface — same backend choice as the renderer: DX12 on Windows / PRIMARY else; lazily created once in a `OnceLock`, `None` when no GPU). Two native bridges, registered before the shim eval and gated by the new `lumen-js` feature `webgpu` (→ `lumen-paint/backend-wgpu`, enabled by shell's `quickjs`): `_lumen_webgpu_adapter_info()` → real `{vendor,architecture,device,description}` JSON from `wgpu::Adapter::get_info` (vendor PCI-id mapped to `nvidia`/`amd`/`intel`/…), and `_lumen_webgpu_validate_shader(code)` → real WGSL compilation error text via a device error scope (`push_error_scope(Validation)` + `create_shader_module` + `pop_error_scope`). The shim's `GPUAdapterInfo` now reflects the real GPU, and `GPUShaderModule.getCompilationInfo()` returns real diagnostics. Graceful fallback: no feature / no GPU → original stub behaviour, no regression. Tests: 4 in `webgpu_compute` (paint, GPU-gated skip), 15 in `webgpu` (js). `navigator.gpu` was a pure in-memory JS shim (`crates/js/src/webgpu.rs`, Phase 0): fake stub adapter, no shader validation. Stage 1 adds a real wgpu device in `lumen_paint::webgpu_compute` (headless, no surface — same backend choice as the renderer: DX12 on Windows / PRIMARY else; lazily created once in a `OnceLock`, `None` when no GPU). Two native bridges, registered before the shim eval and gated by the new `lumen-js` feature `webgpu` (→ `lumen-paint/backend-wgpu`, enabled by shell's `quickjs`): `_lumen_webgpu_adapter_info()` → real `{vendor,architecture,device,description}` JSON from `wgpu::Adapter::get_info` (vendor PCI-id mapped to `nvidia`/`amd`/`intel`/…), and `_lumen_webgpu_validate_shader(code)` → real WGSL compilation error text via a device error scope (`push_error_scope(Validation)` + `create_shader_module` + `pop_error_scope`). The shim's `GPUAdapterInfo` now reflects the real GPU, and `GPUShaderModule.getCompilationInfo()` returns real diagnostics. Graceful fallback: no feature / no GPU → original stub behaviour, no regression. **Stage 2 (deferred):** real `GPUBuffer` create/write/map, compute pipelines + `dispatchWorkgroups`, render pipelines + canvas present. Tests: 4 in `webgpu_compute` (paint, GPU-gated skip), 15 in `webgpu` (js).
- **QuickJS runtime on a dedicated thread (B-1, ADR-014).** 2026-06-19. `QuickJsRuntime` is now a *handle*: a `lumen-js` thread owns `Inner { Runtime, Context }` for its whole life (created and dropped there, since both are `!Send`); the handle holds a bounded `SyncSender<JsCommand>` (keeps it `Sync`) + the existing `Arc` output channels. Every QuickJS access goes through the private `run(f)` choke point — ships `f` as `JsCommand::Run(Box<dyn FnOnce(&Inner)+Send>)` and blocks on a reply, so `f` may borrow the caller's stack (one documented `unsafe` lifetime-erasure, sound because `run` blocks until the job finishes). The two unsound `unsafe impl Send/Sync` are deleted — the handle is genuinely `Send + Sync`. `Drop` sends `Shutdown` + joins. Behaviour unchanged (callers still block); this *relocates* the runtime so BUG-171 can drive it off the UI thread. `js_thread_main` teardown calls `wasm::clear_registry()` before `Inner` drops → closes BUG-222. `pointer_lock` + `file_input` token registry moved from `thread_local` → process-global `Mutex` (shell writes on UI thread, JS reads on JS thread); per-runtime JS-thread-only registries (canvas2d/webgl/offscreen/wasm/subtle_crypto/capture) kept.
- `QuickJsRuntime` — all four trait methods, 16 tests (eval, globals, function call, round-trip, Send+Sync). 2026-05-20.
- `call_function` dynamic-args workaround: temporary global `__lum_args__` + `fn.apply(null, __lum_args__)` eval. Reason: `rquickjs 0.11` `Function::call` requires fixed-size `IntoArgs` tuples; no `apply()` method.
- `lumen-shell` feature `quickjs` enables `QuickJsRuntime` via `run_scripts_with_dom()`.
- **JS↔DOM bindings Phase 0** (`install_dom_api`, `crates/js/src/dom.rs`). 2026-05-20.
  - 24 native `_lumen_*` Rust functions exposed to QuickJS.
  - JS Web API shim: `console`, `document`, `window`, `alert`, `setTimeout` (synchronous).
  - DOM read: `getElementById`, `querySelector`, `querySelectorAll`, `getAttribute`, `tagName`, `textContent`, `parentElement`, `children`.
  - DOM write: `setAttribute`, `removeAttribute`, `textContent =`, `innerHTML =`, `createElement`, `createTextNode`, `appendChild`, `removeChild`.
  - `document.title` get/set.
  - querySelector uses full CSS3 selector engine (lumen_layout::query_all): compound selectors, combinators ( > + ~), pseudo-classes, attribute selectors. element.matches() and element.closest() use per-node matches_selector. (P2 2026-06-03)
  - **BUG-291 fix (P2-wpt, 2026-07-17).** `Element`/`DocumentFragment`/`ShadowRoot.querySelector(All)` now use `lumen_layout::query_all_scoped(doc, scope, sel)` (new natives `_lumen_query_selector(_all)_scoped`) instead of the document-global `query_all` — scoped to the calling node's descendants (DOM Parentnode §4.2.5), which also makes them work on subtrees not yet attached to the document. `document.querySelector(All)` is unchanged (still whole-document). Also: node-wrapper identity is now stable under `===` — `_lumen_make_element` interns wrappers in `_lumen_element_wrappers[nid]` (purged per-nid by the existing idle `_lumen_gc_collect` tick) instead of minting a fresh object on every call. Added `insertAdjacentText`/`insertAdjacentElement` (were entirely missing).
  - **BUG-368/BUG-351 fix (P3, 2026-08-06).** `innerHTML =` above had been a Phase-0 text-only stub since 2026-05-20 (this bullet's own line falsely implied it worked) — the setter stored the assigned markup as a single text node, the getter returned plain `textContent`. Fixed with a real HTML fragment serializer/parser in `v8_runtime.rs`: `serialize_node`/`serialize_children` (HTML LS §13.3, escaping + void-element list) and `parse_html_fragment`/`import_node` (drives `lumen_html_parser::parse`, then recreates the parsed nodes in the live document — node arenas are per-`Document`, a `NodeId` cannot cross documents). New crate dependency: `lumen-html-parser` (workspace-internal, added to `crates/js/Cargo.toml`). Same serializer/parser now backs `outerHTML` get/set and `insertAdjacentHTML` (added to the live `Element`, both previously entirely missing — BUG-351), via two new natives `_lumen_get_outer_html`/`_lumen_parse_html_fragment` and delegation into the existing `replaceWith`/`before`/`prepend`/`append`/`after` JS helpers. Not implemented: HTML LS §13.4 fragment-context tree-construction adjustments (parses as a full document; no effect on non-table/non-foreign-content markup).
  - 19 DOM tests + 16 runtime tests = 35 total. All pass.
  - Shell integration: `run_scripts_with_dom` wraps `Document` in `Arc<Mutex<>>`, calls `install_dom`, drops runtime to release Arc clones, recovers `Document`.
- **Fetch API JS shim** (`install_dom_api`, `crates/js/src/dom.rs`). 2026-05-22.
  - 5 native `_lumen_fetch_*` bindings: `_lumen_fetch_sync`, `_lumen_fetch_get_status`, `_lumen_fetch_get_status_text`, `_lumen_fetch_get_headers`, `_lumen_fetch_get_body`. Shared result via `Arc<Mutex<Option<FetchCache>>>`.
  - `install_dom` now accepts `Option<Arc<dyn JsFetchProvider>>` — `None` makes `fetch()` reject immediately.
  - JS classes: `AbortSignal`, `AbortController`, `Headers`, `Response`, `Request`, `fetch()` global + `window.fetch`.
  - `Response.ok` (200–299), `Response.text()` / `Response.json()` returning Promises, `Headers` case-insensitive get/set/has/delete.
  - **BUG-370 (2026-08-10):** `Response`/`Request` became WebIDL interfaces — full Body mixin on both, argument validation in both constructors, `Response.json()`/`error()`/`redirect()` per spec, body-derived `Content-Type`, read-only prototype accessors over `WeakMap`-private slots, `Symbol.toStringTag`, and a `configurable` global `fetch` (declared `_lumen_fetch`, published via `defineProperty` — a top-level `function fetch()` is `configurable: false` and cannot be redefined at all).
  - ✅ **Request headers reach the network** ([BUG-749](../bugs/BUG-749-FIXED.md), fixed 2026-08-17): `init.headers` / `Request.headers` / `XMLHttpRequest.setRequestHeader` are serialised into a flat `[name, value, …]` array, passed as the trailing argument of every `_lumen_fetch_*` binding and reach `HttpClient` through `lumen_core::ext::JsFetchRequest` — one struct per request instead of a fifth parameter on each of the four `JsFetchProvider` methods (the four multiply body × cancellability, which is how the headers channel came to be missing at all). The shim re-fills any header source through a guard-`'request'` `Headers` before serialising, so a page-built `new Headers()` (guard `'none'`) cannot smuggle `Host`/`Cookie`/`Origin` through; the wire side filters forbidden names and CR/LF values again, because `setRequestHeader` writes past the `Headers` guard entirely.
  - `AbortController.abort()` sets `signal.aborted = true`.
  - 109 JS tests (was 35 before). All pass.
  - **AA-4 (2026-06-12):** `AbortSignal.abort(reason)` / `AbortSignal.timeout(ms)` (TimeoutError via setTimeout shim) / `AbortSignal.any(signals)` statics per DOM §3.2.2. `any()` adopts the first aborting source's reason and detaches listeners once the race is decided. `onabort` handler fires alongside `addEventListener` listeners (shared `_lumen_abort_signal_fire` helper). `fetch()` pre-flight check: already-aborted `init.signal`/`Request.signal` rejects with `signal.reason` before any network call (Fetch §4.1 step 13).
  - **Ph3 in-flight abort (2026-06-25):** `AbortSignal.timeout(ms)` now records `signal._timeoutMs`; `fetch()` routes a positive deadline to the native `_lumen_fetch_cancellable[_with_body]` bridges (returns `0` ok / `1` net-error / `2` aborted). The JS thread is parked in the synchronous call, so a Rust deadline thread flips an `AbortToken` and the network-layer `AbortWatchdog` tears the socket down; a timed-out request rejects with a `TimeoutError`. A generic `AbortController` signal still only cancels pre-flight (a JS-thread `abort()` can't fire while parked — true JS-observable abort for the controller case needs async fetch). Backed by `JsFetchProvider::fetch_cancellable`/`fetch_with_body_cancellable`.
  - **Ph3 async fetch (2026-06-25):** a live, non-timeout `AbortSignal` now routes `fetch()` through an async path so a generic `AbortController.abort()` fired *during* the request cancels it. The request runs on a worker thread via five bridges (`_lumen_fetch_async_start`/`_poll`/`_abort`/`_commit`/`_free`); `fetch()` returns a Promise immediately and a `setTimeout` poll loop (driven by the existing timer pump — no shell change) resolves on completion or rejects with `signal.reason`/`AbortError` when the `abort` listener flips the `AbortToken` (network `AbortWatchdog` tears the socket down). On success the worker result is committed to the shared `FetchCache` and the response built via `_lumen_response_from_fetch_cache` (was `Response._fromFetchCache` until BUG-370). No-signal and timeout-only fetches keep the synchronous fast path (unchanged semantics for existing callers). Test: `fetch_inflight_abort_rejects_with_abort_error` (blocking mock provider, abort → `AbortError`).
  - **BUG-347 (2026-08-06):** `fetch(input, init)` resolves its URL argument against the document base (`_url_resolve(url, _lumen_document_base_url())`) before reaching any native `_lumen_fetch_*` binding — previously a bare relative URL (`fetch('resources/x.js')`) failed outright as `invalid url: missing scheme`, since the native bindings require an absolute URL and no base was ever threaded in. `new Request(url).url` gets the same treatment (was the un-absolutized companion, tracked as BUG-370 item A2).
  - **AA-5 (2026-06-12):** Trusted Types per W3C TT L2 (`crates/js/src/trusted_types.rs`, rewrite of the A-9 stub). `createPolicy(name, rules)` invokes the policy's own rule callbacks (missing rule → `TypeError`); `"default"` registers `trustedTypes.defaultPolicy` exactly once (second registration throws — DefaultPolicy guard); duplicate non-default names allowed (no CSP in Phase 0). `TrustedHTML`/`TrustedScript`/`TrustedScriptURL`/`TrustedTypePolicy` are non-constructible from page script (construction token + WeakMap brand; `isHTML`/`isScript`/`isScriptURL` reject forged prototypes). Added `emptyHTML`/`emptyScript` and `getAttributeType`/`getPropertyType` sink tables. No sink enforcement (Phase 0). Non-spec `TrustedURL`/`getPolicy`/`getPolicyNames` removed. 8 new + 11 updated unit tests.
  - **TRUSTEDTYPES-1 срез 1 (2026-09-12):** first enforced sink — `setTimeout`/`setInterval` string handlers (TT L2 §4.1.1 "Get Trusted Type compliant string", script subset). `globalThis._lumen_tt_get_compliant_script(input, sink)` unwraps an already-`TrustedScript` value as-is; otherwise, when the shell has flipped `_lumen_tt_set_require_script(true)` (document CSP carries `require-trusted-types-for 'script'` — `crates/shell/src/scripts.rs`, pushed once per navigation, same spot as the `parse_time_layout`/stylesheet snapshots), routes the stringified value through `defaultPolicy.createScript(value, 'TrustedScript', sink)` or throws `TypeError` when there is no default policy. Without the CSP directive the value passes through unchanged (existing Phase-0 behaviour for pages that never opt in). Called from `_lumen_timer_string_handler` (`crates/js/src/shim/web_api_shim_mid_b.js`) synchronously at `setTimeout`/`setInterval` call time — matches HTML LS's synchronous timer-initialisation steps while keeping the lazy fire-time compile from BUG-831. Verified against WPT `trusted-types/Window-setTimeout-setInterval.html` and `block-string-assignment-to-Window-setTimeout-setInterval.html` (both declare `require-trusted-types-for 'script'` via `<meta>`) with a live-window probe. Every other TT L2 §4.4 sink (`innerHTML`/`outerHTML`, `Range.createContextualFragment`, `document.write`/`writeln`, `<script>.src`/`.textContent`, `eval`/`new Function`, event-handler attributes) is still unenforced — see `bugs/BUG-811-FIXED.md` срез 3. 4 new unit tests (`dom/tests/v8_trusted_types.rs`).
- **Web Storage API** (`install_dom_api`, `crates/js/src/dom.rs`). 2026-05-25.
  - 12 native `_lumen_ls_*` / `_lumen_ss_*` bindings (length, key, get, set, remove, clear for localStorage + sessionStorage).
  - `install_dom` now accepts `ls_store: Option<Arc<Mutex<WebStorage>>>` — `None` → fresh in-memory store.
  - `_lumen_make_storage` JS factory + `localStorage`/`sessionStorage` globals in shim.
  - **BUG-773 ([P1] 2026-08-24) — a real WebIDL legacy platform object.** The factory used to return a plain object literal with five own methods and a `length` accessor, so `storage.foo = 'x'` created an ordinary JS property on the wrapper: invisible to `getItem`/`length`/`key()` and lost on the next page load. There is now a global `Storage` interface (non-constructible; operations and the `length` accessor on a shared `Storage.prototype`, `Symbol.toStringTag`), and each area is a `Proxy` whose target's `[[Prototype]]` is that prototype. Three things worth knowing before touching it: (1) *visibility* — `Storage` has no `[LegacyOverrideBuiltIns]`, so a name the object or its prototype chain already answers **hides** the same-named storage key, which is exactly what keeps `storage.length`/`storage.clear` working after `setItem('length', …)`; (2) the named **setter** is not subject to that hiding — `storage[k] = v` reaches `setItem` for every string name, and `set.window.js` asserts a same-named setter on the prototype is never invoked, so `get` and `set` are deliberately asymmetric; (3) `Object.defineProperty` with a data descriptor is the same setter spelled a third way, while an accessor descriptor is rejected. The object→natives binding is a `WeakMap` (`_lumen_storage_impl`) rather than a field, because any own property would both be page-visible and shadow a storage key of that name; `ownKeys` appends `Reflect.ownKeys(target)` so a non-configurable symbol property a page defined does not trip the Proxy invariant. Only *string* names go through the hooks — a symbol stays an ordinary own property. Category `webstorage` went 63/1270 → 1229/1277 subtests; 14 unit tests, one per WPT file. Not fixed by it: a lone surrogate in a key or value still becomes `U+FFFD` crossing into Rust ([BUG-901](../bugs/BUG-901-OPEN.md)).
  - `sessionStorage` — the browsing context's store, attached before `install_dom` by `V8JsRuntime::with_session_storage` (BUG-836, 2026-08-23); `install_dom` builds a fresh `Arc::new(Mutex::new(WebStorage::default()))` only when nobody attached one (unit tests, headless dumps). A builder, not an `install_dom` argument, so the 11-arg signature and its ~40 test call sites stayed put — same shape as `with_sw_worker_store`.
  - `localStorage` — shared `Arc<Mutex<WebStorage>>` from shell (SOP-partitioned, persists across reloads within session).
  - 8 new tests (getItem/setItem/removeItem/clear/key/length/overwrite/session-isolation). 140 JS tests total. All pass.
- **URL / URLSearchParams / performance / queueMicrotask** (`crates/js/src/dom.rs`). 2026-05-25.
  - `_lumen_now_ms()` — native Rust function: `SystemTime::now()` as f64 milliseconds since Unix epoch.
  - `URLSearchParams` (WHATWG URL §5): parse from string/object/array, `get/getAll/set/append/delete/has/sort/size/toString/forEach/keys/values/entries`.
  - `URL` (WHATWG URL §6.1): parse absolute URLs, resolve relative URLs and protocol-relative against a base (dot-segment normalization per RFC 3986 §5.2.4). Properties: `href/protocol/hostname/host/port/pathname/search/hash/origin/username/password/searchParams` (lazy). `URL.createObjectURL` / `revokeObjectURL` stubs.
  - `performance` (W3C HR Time L2): `now()` (DOMHighResTimeStamp, time origin captured at `install_dom` call), `timeOrigin`, stub `mark/measure/getEntriesByName/getEntriesByType/clearMarks/clearMeasures`. Exposed on `window.performance`. **BUG-400 ([P3] 2026-08-11):** was a flat object literal; now a real `interface Performance : EventTarget` (HR Time L3 §4) — non-constructible interface object on `window.Performance`, operations on `Performance.prototype`, singleton built with `Object.create` + `EventTarget.call`, `timeOrigin` a getter-only accessor. Moving the operations off the instance is what makes the WebIDL default `toJSON()` correct: it must serialise attributes only, and an instance with no own enumerable properties can only report `{timeOrigin}`. The legacy Navigation Timing attributes `timing`/`navigation` (`PerformanceTiming`/`PerformanceNavigation`) are real since [BUG-767](../bugs/BUG-767-FIXED.md) (fixed 2026-09-07, unblocked by [BUG-640](../bugs/BUG-640-FIXED.md)): both are getters on `Performance.prototype` (`performance_shim.js`) derived from the same navigation-milestone snapshot the L2 `PerformanceNavigationTiming` entry carries (`_perf_last_navigation_entry`, one conversion function `_perf_l2_to_l1` rather than a second source), so they are real where that snapshot is real and honestly `0`/`TYPE_NAVIGATE` where it is honestly stubbed. `Performance.prototype.toJSON` now includes both.
  - `queueMicrotask(fn)` (HTML LS §8.1.4.4): schedules via `Promise.resolve().then(fn)`; throws `TypeError` for non-function. **BUG-702 ([P3] 2026-08-09):** the `resolve`/`then` pair is captured once, at shim-install time, and kept in a closure — never re-read from the global. A page may legitimately replace `globalThis.Promise` (core-js does it on any site whose feature detection it fails), and such polyfills schedule their reaction jobs through the host `queueMicrotask`; reading `Promise` from the global at call time closed that into unbounded recursion. Any other shim internal that hands a callback to page-replaceable machinery has the same trap.
  - `PromiseRejectionEvent` (HTML LS §8.1.7.5) + `window.onunhandledrejection`/`onrejectionhandled`. **BUG-702 ([P3] 2026-08-09):** the interface exists for construction and feature detection. Defining it is load-bearing on its own: core-js reads a missing `PromiseRejectionEvent` as proof that the native `Promise` is untrustworthy and swaps in its own polyfill, so before this every core-js site ran on a polyfilled `Promise` layered over our microtask machinery. **BUG-716 ([P1] 2026-08-22):** the two events are now actually dispatched. `v8_runtime.rs::install_promise_reject_hook` registers `v8::Isolate::set_promise_reject_callback` once per isolate (alongside `install_dynamic_import_hook`); the callback is a bare `extern "C" fn` with no closure, so it recovers its `HandleScope` from `v8::callback_scope!(unsafe scope, &msg)` rather than from `V8Inner`, which it cannot reach. Rejections are tracked per-isolate in three `thread_local!` lists keyed by the promise's identity hash (`PENDING_UNHANDLED`, `NOTIFIED_UNHANDLED`, `PENDING_HANDLED`) and the actual dispatch is deferred onto the isolate's own microtask queue via `Isolate::enqueue_microtask` — the same technique Node.js/Deno use for this hook — so a `.catch()` attached in the same synchronous turn correctly cancels the notification (HTML LS §8.1.7.5 step 3) instead of racing it. The flush step calls a new shim function, `_lumen_dispatch_unhandled_rejection(type, promise, reason)`, through `Function::call` with the live `Local<Value>`s (not `eval`/JSON — the only other Rust→JS calling convention in the codebase — because that would lose an `Error` reason's class/`.stack` and cannot carry a promise at all). Scope: page-level `window` only; worker global scopes don't define the shim function the flush looks up, so a worker's own rejections are silently unnotified for now — a gap, not a regression (nothing fired there before either), and the broader `window.onerror`/synchronous-`throw` half of the same class of defect is tracked separately as [BUG-591](../bugs/BUG-591-FIXED.md).
  - `window` `'error'`/`onerror` for a synchronous throw (HTML LS §8.1.3.6 "report the exception"). **BUG-591 ([P1] 2026-08-22, partial):** four callback boundaries that used to swallow the exception (`catch(e){}` or a bare `console.error`) now call the shim's `_lumen_report_exception(err)` — `_lumen_tick_timers`, `_lumen_run_raf_callbacks`, `queueMicrotask`'s wrapper (previously an uncaught throw there became an `unhandledrejection` on the untouched wrapper promise instead of `'error'` — the wrong event, not just a missing one), and `_lumen_script_execute_classic` (the DOM-insertion classic-script path, `createElement('script')` + `appendChild`, and the parser's own insertion). The initial page-load classic-script loop (`crates/shell/src/main.rs`) instead calls a new inherent method, `V8JsRuntime::eval_and_report` (`v8_runtime.rs`) — a near-duplicate of `eval()`'s body that additionally reads `v8::Message` (populated by V8 for both compile and runtime errors) for a structured filename/line/column and calls `_lumen_report_exception(exc, filename, lineno, colno)` with the live exception value, mirroring BUG-716's `Function::call`-with-live-`Local<Value>`s technique rather than `eval`/JSON; a lookup failure (shim not installed) is silently skipped, same as BUG-716's flush step. `_lumen_report_exception` itself best-effort-parses `Error.stack`'s first `at file:line:col` frame when no explicit location was passed (every JS-side caller). Independently of whether `'error'` ever fired, `window.dispatchEvent`'s `'error'` branch called `window.onerror` with the `Event` object as its sole argument, like every other `on<type>` handler — wrong, because `onerror`'s WebIDL type is `OnErrorEventHandler`, whose "internal raw handler" takes 5 positional arguments (`message, source, lineno, colno, error`) when the event is genuinely an `ErrorEvent`, and cancels the event on a truthy return; both are now implemented. **Same day, follow-up slice:** exceptions thrown by an `addEventListener`/`on<type>` DOM event listener are now reported too — `_lumen_dispatch`/`_lumen_dispatch_bubble`/`_lumen_dispatch_rich` (native element/document listener paths) and `document.dispatchEvent`'s own listener loop now call `_lumen_report_exception(e)` from their catch arms, and `EventTarget.prototype.dispatchEvent` (the pure-JS base class many Web API shims `extend`) goes through a new `typeof`-guarded wrapper, `_lumen_et_report(e)`, instead of calling `_lumen_report_exception` directly — that shim is also spliced into `WorkerGlobalScope` (`worker_exposed_shim`), which does not carry the page-only `_lumen_report_exception` native, so a direct reference would trade a swallowed exception for a `ReferenceError`. `window.dispatchEvent`'s own `'error'` branch is deliberately left unrouted: it's what `_lumen_report_exception` dispatches into, so wiring it up would let a self-rethrowing `window.onerror`/`'error'` listener recurse forever (regression-tested). **Not in scope:** the Worker parent-side mechanism above and module-script top-level runtime errors (`_lumen_script_run_module`'s `.catch` still only fires the element's own `load`/`error`). 15 new tests total (`dom.rs::tests::v8_core::bug591_*` ×11, `v8_runtime.rs::tests::eval_and_report_*` ×3, `worker.rs::tests_v8::v8_worker_event_target_listener_exception_does_not_reference_error`). **The dedicated Worker's own uncaught exceptions and a module script's top-level runtime error were wired the same track, 2026-08-22/23** (see `bugs/BUG-591-FIXED.md` for both). **`SharedWorker`'s equivalent mechanism, 2026-08-23:** unlike the dedicated case, a SharedWorker's uncaught exception must broadcast `error` to *every* connected client's `SharedWorker` object, since the global scope is shared — `shared_worker.rs` keeps a second map, `error_ports: HashMap<port_id, WorkerErrorQueue>` (parallel to its existing message-outbox map, same `Connect`/`Close` lifecycle), and a `broadcast_shared_worker_error` helper pushes into every entry from four call sites (top-level script eval, `onconnect`, a worker-side port's `onmessage`, the timer-flush loop), reusing `worker.rs`'s `WorkerErrorQueue`/`error_info_json` (now `pub(crate)`) rather than a duplicate type. This also fixed an unrelated pre-existing gap surfaced while touching the same code: the client-side `SharedWorker` JS class had no `addEventListener`/`removeEventListener` at all, and `onerror` was a bare property instead of an accessor — both now mirror `Worker.prototype`'s existing `_onerror`/`_errorListeners`/`_deliverError` shape. **Closed 2026-08-23 (P1) by sweeping the whole callback boundary, not one more path at a time.** The slice-27 re-measurement named `requestIdleCallback` as the last engine-driven callback still swallowing; a `grep` for the bare `catch(e) {}` shape found **33** such sites in `dom.rs` and **50** more in 21 per-feature shim files, each its own `rt.eval`. Two rules came out of it. First, the call is direct (`_lumen_report_exception`) only inside the page shim proper; `MESSAGE_CHANNEL_SHIM` uses a local `_lumen_mc_report` because `sw_worker.rs` evaluates that one block into the service-worker scope, and every shim outside `dom.rs` uses an inline `typeof` guard because several of them are installed into runtimes with no page DOM at all (`--dump-*`, SVG rasterization, their own unit tests) — an unguarded reference would turn a swallowed exception into a `ReferenceError` thrown from inside the `catch`, taking the rest of the delivery loop with it. Second, the boundary to route is *user callback invocation* and nothing else: engine-internal `try` blocks (snapshot `JSON.parse`, the form-validation `new RegExp`, autofocus, base/location resolution, the Streams paths whose spec routes the error into the returned promise) stay silent deliberately, as does `window.dispatchEvent`'s own `'error'` branch. This also closed half of [BUG-840](../bugs/BUG-840-OPEN.md) (`PerformanceObserver`) and the mechanism [BUG-828](../bugs/BUG-828-FIXED.md) names as the reason `webaudio/*` goes quiet (`OfflineAudioContext.oncomplete`). What is left of BUG-591 is two mechanisms the engine cannot reach: `<body onerror>` for a foreign document (needs `<iframe>`, [BUG-480](../bugs/BUG-480-OPEN.md)) and cross-origin "muted errors" redaction ([BUG-900](../bugs/BUG-900-OPEN.md)).
  - All four APIs exposed on `window.*` via post-literal assignment (avoids `var` hoisting issue with `performance`).
  - 42 new tests. 166 JS tests total. All pass.
- **DOM dirty flag / layout invalidation** (`QuickJsRuntime::dom_dirty: Arc<AtomicBool>`). 2026-05-25.
  - `dom_dirty` set to `true` by all DOM-mutating bindings: `_lumen_set_attr`, `_lumen_remove_attr`, `_lumen_set_text_content`, `_lumen_set_inner_html`, `_lumen_append_child`, `_lumen_remove_child`.
  - `QuickJsRuntime::take_dom_dirty() -> bool` — atomic swap(false); cleared after each rAF pass in the shell.
  - Shell: `PersistentJs::take_dom_dirty()` added to trait; `RedrawRequested` step 6 checks flag and calls `self.relayout()` when set.
  - Result: JS DOM mutations (textContent, setAttribute, appendChild, etc.) now cause an automatic relayout before the next paint, making interactive JS pages reflect DOM changes correctly.
- **Async setTimeout / setInterval / clearTimeout / clearInterval + scheduler.postTask** (`crates/js/src/dom.rs`). 2026-05-25.
  - `_lumen_request_wakeup(deadline_ms: f64)` — native Rust function: writes the earliest timer deadline (Unix epoch ms) to `QuickJsRuntime::timer_wakeup: Arc<Mutex<Option<f64>>>`. Stores only the minimum deadline (min-update semantics).
  - JS timer queue (`_lumen_timers`) — plain JS array `{id, fn, deadline, interval}`. `setTimeout`/`setInterval` append; `clearTimeout`/`clearInterval` splice; `_lumen_tick_timers()` drains expired entries, reschedules intervals, runs callbacks, and calls `_lumen_request_wakeup` for the next timer. **BUG-831 ([P1] 2026-08-25):** a handler that is not a `Function` is no longer thrown away (both entry points opened with `if (typeof fn !== 'function') return 0;`, which also handed back the id the spec reserves for «no timer created»). `_lumen_timer_string_handler` wraps it in a closure that runs `(0, eval)(src)` when the timer fires — **indirect** eval, because HTML LS §8.6 wants a *classic script*, i.e. global scope: `new Function(src)` would lose a `var` the string declares and a direct `eval(src)` would evaluate the code inside `setTimeout`'s own scope. Compilation happens per firing, so an interval recompiles each tick and a broken string queues normally and fails inside the timer loop (reported via `_lumen_report_exception`, BUG-591). The same hole existed in `worker.rs`'s `WORKER_TIMERS_SHIM::_schedule` and is closed the same way — §8.6 is `WindowOrWorkerGlobalScope` — with `args` emptied there, since §8.6 step 8 hands the trailing arguments to a Function handler only. **BUG-909 ([P3] 2026-09-19):** the page queue now carries `args` too (`Array.prototype.slice.call(arguments, 2)`, empty for a string handler), the interval-record rebuild in `_lumen_tick_timers` copies it forward, and the callback runs via `fn.apply(globalThis, args)` — mirroring `WORKER_TIMERS_SHIM`, which already did this. Still open around it: `requestAnimationFrame` keeps the silent `return 0` where WebIDL wants a `TypeError`; the service-worker stub (`sw_worker.rs`) calls `fn()` synchronously, so a string throws there.
  - **BUG-847 ([P1] 2026-08-25) — both arguments are WebIDL `long`, and neither was converted.** `var ms = (typeof delay === 'number' && delay > 0) ? delay : 0` implemented neither half of the conversion §8.6 declares (ToNumber, then ToInt32, *then* step 5 «negative → 0»), so it was wrong for four separate inputs, not one: `Math.pow(2, 32)` → 49 days, `Math.pow(2, 31)` → 24.8 days (the same modulo from the negative side), `Infinity` → an unreachable deadline, and any delay that was not already a number (`'100'`, an object with a `valueOf`) → 0, i.e. fired immediately instead of being converted. `_lumen_timer_delay` is the conversion, and it is `WORKER_TIMERS_SHIM::_toDelay` verbatim — §8.6 is `WindowOrWorkerGlobalScope`, and the shims drifting apart is what BUG-831 was. The *handle* of `clearTimeout`/`clearInterval` is a `long` too and was compared raw on **both** shims, so `clearTimeout(String(id))` cancelled nothing; `_lumen_timer_handle` (page) and an inline `Number(id) | 0` (worker, which also covers `SharedWorkerGlobalScope`) fix that. `cancelAnimationFrame` had done `id | 0` all along — the trick existed in the file, twenty lines below, and had simply never been carried up.
  - Shell integration: `PersistentJs::tick_timers()` + `take_timer_wakeup()` — called in `about_to_wait`; if a timer deadline is pending, sets `ControlFlow::WaitUntil` so winit wakes up precisely at the next expiry without polling.
  - `scheduler` (W3C Prioritized Task Scheduling API): superseded — the live implementation is `crates/js/src/scheduler.rs` (installed after `WEB_API_SHIM`, overwrites this stub). BUG-665 (2026-09-26): a single priority queue drained one task per `_lumen_timers` engine task, scheduling state carried in V8 continuation-preserved embedder data (`yield()` inherits across `await`/`queueMicrotask`), `TaskSignal.any()`; see the module docs.
  - Old synchronous stubs replaced. Timers are now correctly deferred: `setTimeout(fn, 0); x` evaluates `x` before `fn` runs.
  - 6 new tests (deferred, fires-after-tick, clearTimeout, setInterval repeat, clearInterval, scheduler.postTask). 172 JS tests total. All pass.

- **`requestAnimationFrame` / `cancelAnimationFrame`** (`crates/js/src/dom.rs`). 2026-05-25.
  - `_lumen_mark_raf_pending()` native Rust function: sets `QuickJsRuntime::raf_pending: Arc<AtomicBool>` to `true` when JS calls `requestAnimationFrame`.
  - `QuickJsRuntime::take_raf_pending() -> bool` — atomic swap(false); read by shell after each rendering step.
  - JS: `requestAnimationFrame(fn)` queues `{id, fn}` into `_lumen_raf_callbacks`, calls `_lumen_mark_raf_pending()`, returns numeric ID. Returns 0 for non-function argument.
  - JS: `cancelAnimationFrame(id)` splices callback from queue; unknown ID is a no-op.
  - JS: `_lumen_run_raf_callbacks(timestamp_ms)` — snapshot-pattern (splice all, run, new callbacks go to next frame). Returns `true` when any callback ran.
  - Shell: `PersistentJs::run_animation_frame(timestamp_ms)` calls `_lumen_run_raf_callbacks`; `take_raf_pending()` detects animation loops and requests next redraw.
  - Shell integration: in `RedrawRequested` step 5.1 — after Rust rAF, before CSS animation tick; new rAF registered during callbacks automatically triggers next frame.
  - `window.requestAnimationFrame` and `window.cancelAnimationFrame` both wired.
  - 11 new tests (id, sequential ids, non-function→0, mark-pending, snapshot-pattern, recursive-pending, cancel, cancel-unknown, window properties). 183 JS tests total.

- **MutationObserver / ResizeObserver / IntersectionObserver + getBoundingClientRect** (`crates/js/src/dom.rs`). 2026-05-26.
  - `_lumen_get_bounding_rect(nid: u32) -> Option<Vec<f64>>` — Rust binding backed by `Arc<Mutex<HashMap<u32,[f32;4]>>>` populated by shell after each `relayout_page`. Returns `[x, y, width, height]` in CSS px.
  - `_lumen_get_viewport_size() -> Vec<f64>` — Rust binding backed by `Arc<Mutex<[f32;2]>>` updated by shell on window resize.
  - `MutationObserver` (WHATWG DOM §4.3.2): `observe(target, options)` with full options normalization (`childList`, `attributes`, `attributeFilter`, `attributeOldValue`, `characterData`, `characterDataOldValue`, `subtree`); `disconnect()`; `takeRecords()`. `_mo_notify(nid, type, ...)` fires from primitive wrappers, delivers via `_lumen_flush_mutation_observers()` (sync) and `queueMicrotask` (async production path). **BUG-317 ([P3] 2026-07-20):** `MutationRecord` exposed as a non-constructible interface global (top-level `function` + `window.MutationRecord`, BUG-314 pattern); each record built in `_mo_notify` gets `MutationRecord.prototype` via `Object.setPrototypeOf` so `record instanceof MutationRecord` holds (DOM §4.3.3). **BUG-318 ([P3] 2026-07-20):** record accounting made spec-correct — `observe()` re-registers the observer in `_mo_observers` after a `disconnect()` (only the constructor did before); `subtree:true` is scoped via `_lumen_mo_in_subtree` (parent-chain walk) instead of matching every document mutation; `element.textContent` emits a `childList` record (removed old children + added text node) not `characterData`; live text nodes gained `.data`/`.nodeValue` setters routing through `_lumen_set_text_content` (→ `characterData` with `oldValue`); each record's `target` is the mutated node, `addedNodes`/`removedNodes` are node wrappers, `attributeNamespace` present. **BUG-827 ([P1] 2026-08-25):** nodes the *parser* wrote produce records too, and the mechanism is a replay rather than a hook — there is no streaming parser to hook into (the shell parses the whole document, then walks the finished tree, then runs the scripts), so `ParserInsertLog` in `crates/shell/src/main.rs` snapshots the `(parent, child)` pairs in tree order before the document moves into its `Arc`, cuts them at each executable classic `<script>`'s own subtree end, and hands each segment to `_lumen_mo_parser_inserted(pairs)` right before that script's `eval` — which feeds them through the same `_mo_notify` `appendChild` uses. The tail goes out in one segment after the last classic script (deferred modules run when parsing is over, HTML LS §8.1.3.1). `flush_parser_inserts` gates on a `_lumen_mo_observing()` round-trip, so a page with no observer pays one tree walk and never sees the argument built — a record queued before `observe()` is dropped by spec anyway. Known deviations from a real parser: delivery lands *before* the script closing the segment (the microtask checkpoint is the end of the segment's own `eval`), and a text node arrives as one whole `childList` record instead of a stream of `characterData` ones.
  - `ResizeObserver` (W3C): `observe(target, {box})`, `unobserve(target)`, `disconnect()`. `_lumen_deliver_resize_observers()` delivers only if the observed box changed by >0.5 px, or if the observation has never been reported. Shell calls it after `relayout_page`. **BUG-661 ([P1] 2026-08-23):** the relayout call is no longer the only trigger — an observation that has never been reported schedules its own delivery pass as an event-loop task (`_ro_initial_pass`, written straight into `_lumen_timers` with `nesting: 0`, the BUG-842 pattern), so an `observe()` on a page that then sits still still gets its spec-guaranteed first notification. The pass waits (bounded by `_RO_INITIAL_MAX_ATTEMPTS`) until `_lumen_layout_published()` sees a rect on `documentElement` (named `_ro_layout_published` until BUG-807 gave it a second caller), because a parse-time `observe()` runs before the shell's first snapshot, where every element reads back as «no box» and a 0×0 first entry would be *wrong* rather than merely missing. Same slice: `observe()` throws `TypeError` on a non-`Element` (`nodeType !== 1`, so `document` and text nodes are caught too) and the constructor on a non-function; `contentBoxSize`/`contentRect` are the real content box (border box − border widths − padding, read from the published computed styles by `_ro_content_geometry`, with `contentRect.x/y` the padding offset inside the border box per §5.1) while `borderBoxSize` keeps the border box and `devicePixelContentBoxSize` scales by `devicePixelRatio`; and detaching an observed element resets its last reported size, hooked by wrapping the single `_lumen_remove_child` native **by assignment** (a hoisted `function` declaration would overwrite the native before the alias is taken and recurse), which covers every removal in the shim including the implicit one inside a reparenting `appendChild`.
  - `IntersectionObserver` (WICG): `observe(target)`, `unobserve(target)`, `disconnect()`. `_lumen_deliver_intersection_observers()` intersects element rect with root expanded by `rootMargin` (`_parse_root_margin` supports `px` shorthand 1–4 values), delivers `IntersectionObserverEntry` instances with threshold crossing semantics — **BUG-1131:** the interface is global (`window.IntersectionObserverEntry`, WebIDL constructor); delivery builds entries with `Object.create(IntersectionObserverEntry.prototype)` + `_io_entry_slot`, fields in the non-enumerable `_ioe` slot behind readonly prototype getters, rects are `DOMRectReadOnly` (`_io_dom_rect`). Shell calls it after `relayout_page`. **BUG-807 ([P1] 2026-08-24):** and, as for `ResizeObserver` one entry above, that call is no longer the only trigger — `observe()` queues the initial notification Intersection Observer §3.2 requires (`_io_initial_pass` in `_lumen_timers`, `nesting: 0`), so an observe-and-wait page no longer depends on someone else dirtying the layout. The wait-for-the-first-snapshot condition is shared with `ResizeObserver`, hence `_ro_layout_published` → `_lumen_layout_published`. The delivery loop no longer skips a target with no box outright: §3.2.1 reports such a target as an empty box with `isIntersecting: false`, and §3.2 makes the *first* notification unconditional, so the skip now applies only once the target has been reported at least once (a box that existed and disappeared is delivery *content* — BUG-626/627/628 — not this bug). Argument validation stays deliberately absent: the internal lazy-image observer observes a `{__nid__}` proxy rather than an `Element`, so an §3.2 `TypeError` would break `loading=lazy` (BUG-626).
  - `Selection` (Selection API §3, `web_api_shim_mid.js`) — **BUG-671:** a global interface (`new Selection()` → `TypeError`, `Symbol.toStringTag` `"Selection"`); the document selection `_lumen_selection` is `Object.create(Selection.prototype)`, its attributes/operations sit on the prototype, brand-checked against that singleton, with IDL `length`s (`setBaseAndExtent` 4, `collapse`/`extend`/… 1) and the `setPosition` alias of `collapse`. Not done: `direction`, `containsNode`/`getComposedRanges`/`modify` stay stubs, `removeRange` does not throw `NotFoundError`.
  - `element.getBoundingClientRect()` wired via `_lumen_get_bounding_rect`.
  - 17 new tests (getBoundingClientRect, MutationObserver attribute/childList/subtree/disconnect/takeRecords, ResizeObserver fire/fire-on-resize/no-fire-same-size/unobserve/disconnect, IntersectionObserver fire/not-visible/threshold/multiple/unobserve/disconnect). **200 JS tests total.**

- **loading=lazy via IntersectionObserver** (`crates/js/src/dom.rs`). 2026-05-29.
  - `_lumen_init_lazy_images(pairs)` now creates an internal `IntersectionObserver` (`_lazy_io`) with `rootMargin: 0px 0px Mpx 0px` where `M = viewport height` (HTML LS lazy-loading distance threshold: 1 viewport ahead). Observes each image via a proxy object `{__nid__: nid}`.
  - The IO callback calls `_lumen_request_lazy_image_load` for intersecting images and calls `unobserve` after first load (each image loaded exactly once).
  - `_lumen_deliver_lazy_images()` is now a no-op; delivery happens inside `_lumen_deliver_intersection_observers()` called by `deliver_layout_observers()` in shell — images and site IO observers fire on the same pass.
  - `JsRuntime::resume()` stub added to `QuickJsRuntime` (returns error; full snapshot restore deferred — BUG-042).
  - `SuspendedHeap` re-exported from `lumen_core` (was missing from `pub use ext::{…}` in core's lib.rs).
  - 7 new tests (lazy via IO, within margin below fold, not-queued far below, removed after load, idempotent init, deliver-lazy-images is noop, rootMargin 1/2/4 values, rootMargin expands/doesn't expand viewport). **244 JS tests total.**

- **IndexedDB (W3C Indexed Database API 3.0)** (`WEB_API_SHIM`, `crates/js/src/dom.rs`). 2026-05-29.
  - Pure-JS in-memory implementation (no native bindings): `indexedDB` (`open`/`deleteDatabase`/`databases`/`cmp`), `IDBOpenDBRequest`/`IDBRequest`, `IDBDatabase` (`createObjectStore`/`deleteObjectStore`/`transaction`/`close`/`objectStoreNames`), `IDBTransaction` (`objectStore`/`abort`/`oncomplete`/`onabort`, auto-commit), `IDBObjectStore` (`add`/`put`/`get`/`getKey`/`getAll`/`getAllKeys`/`count`/`delete`/`clear`/`createIndex`/`deleteIndex`/`index`/`openCursor`/`openKeyCursor`), `IDBIndex` (`get`/`getKey`/`getAll`/`getAllKeys`/`count`/`openCursor`/`openKeyCursor`), `IDBCursor`/`IDBCursorWithValue` (`continue`/`advance`/`update`/`delete`), `IDBKeyRange` (`only`/`bound`/`lowerBound`/`upperBound`/`includes`).
  - Key support: number, string, Date, and array keys with spec ordering (`number < date < string < array`); dotted + array key paths; `autoIncrement` key generators (in-line and out-of-line); unique + `multiEntry` indexes (index entries materialised per query by scanning records).
  - Deferred execution model: each request's data read/write runs at **dispatch time in FIFO order** within its transaction; transactions flush in creation order. This gives correct intra- and inter-transaction ordering (e.g. a readonly transaction created after a readwrite one sees the latter's committed writes). `request.result` is only valid once the `success` event fires.
  - Event delivery: `success`/`error`/`upgradeneeded`/`complete`/`abort` fire via `_lumen_idb_flush()`, scheduled by `queueMicrotask` and callable directly by tests and by the service-worker scope (mirrors the raf / MutationObserver pattern). An unhandled request error (no `preventDefault`) aborts its transaction.
  - **Budgeted flush (2026-08-23, BUG-842):** one flush dispatches at most `_IDB_FLUSH_BUDGET` (1024) requests, counting the version change transaction inside `_idb_process_open`; a transaction that outruns the budget stays *unfinished* and resumes in the next event-loop turn, which is what keeps WPT's `keep_alive` (a request re-armed from its own `onsuccess`) from starving the page. Two non-obvious halves: the continuation is written straight into `_lumen_timers` with `nesting: 0` rather than scheduled via `setTimeout`, because the §8.6 4 ms clamp (BUG-271) would otherwise throttle a long cursor walk to 250 steps/s; and `_idb_schedule_flush` is a no-op while `_idb_flushing`, because a re-armed request would otherwise chain a microtask from inside a microtask and never return to the loop, budget or no budget. `_idb_has_task_queue()` false (service-worker scope, whose `setTimeout` stub runs synchronously) → the drain keeps its original unbounded form with the `1e6` backstop.
  - **Persistence (2026-05-29):** databases survive page reload via the `IdbBackend` trait (`lumen-core::ext`), supplied to `install_dom`. On shim init `_lumen_idb_load()` restores the per-origin snapshot into the JS heap; after every mutating flush (`txn.mode !== 'readonly'`, version upgrade, or `deleteDatabase`) `_lumen_idb_persist(snapshot)` writes it back. The snapshot is the whole `_idb_databases` set as tagged JSON — Date keys/values encoded as `{__idb_date__: ms}` (JSON has no Date type), everything else plain structured data. Read-only transactions never re-persist (`_idb_dirty` flag gates it). When no backend is installed (unit tests / sandboxed contexts) the `typeof _lumen_idb_persist === 'function'` guards keep it in-heap-only. Backend impl: `lumen_storage::IdbStore` over `StorageBackend` (in-memory or SQLite), origin-partitioned under key `__indexeddb__`.
  - **Transaction lifetime (2026-08-25, [BUG-841](../bugs/BUG-841-FIXED.md)):** a transaction is queued by `IDBDatabase.prototype.transaction` itself, not by its first request — §3.1.7 commits a transaction as soon as control returns to the event loop with nothing of its own left, so an *empty* one must commit too, and queueing at creation is also what makes `_idb_active_txns` order commits by creation rather than by first request. Two flags where there used to be one: `_finished` is the spec state, set **synchronously** by `abort()`/`commit()` (so `objectStore()`, a new request and a second `abort()` all refuse at once), while `_settled` records that the terminal event has been delivered — `_idb_flush_txn` keys its early-out on `_settled`, and `_idb_process_open`, which settles a versionchange transaction in its own code, sets it too, or an `abort()` inside `onupgradeneeded` would fire the terminal event twice. A request still queued when the abort lands is settled by `_idb_abort_txn_requests` (§3.4.5 step 3: `AbortError` + `error` event, `readyState` `done`) instead of being dropped — deliberately not through `_idb_dispatch_request`, whose job includes running the action and re-aborting on an unhandled error. `commit()` exists; `mode` goes through the IDBTransactionMode enum check before every algorithm step (WebIDL converts first) while `'versionchange'` is refused *after* the store-name `NotFoundError` (§3.3.4 step 5); `durability` is accepted and reflected. Not covered: `error`/`abort` do not bubble to `IDBTransaction`/`IDBDatabase` ([BUG-914](../bugs/BUG-914-FIXED.md)).
  - **Connection queues (2026-08-25, [BUG-843](../bugs/BUG-843-FIXED.md)):** `_idb_connections` (name → live `IDBDatabase`s) is the registry an upgrade or a delete broadcasts `versionchange` to; while any of them is still open the request fires `blocked` at itself and is **parked** (`_idb_park_open`/`_idb_unpark`) together with the whole rest of that name's queue, since §3.3.1 processes a queue in order. Parking rather than re-queueing is deliberate: putting the request back into `_idb_pending_opens` would cost an event-loop turn per spin, i.e. the unbounded drain BUG-842 fixed — only `close()` can wake it. Everything an open/delete decides (version comparison, `VersionError`, the `IDBDatabase`, the deletion itself) is now resolved when the queue reaches the request, not when it was called, or a request queued behind a delete would see a database that no longer exists. `close()` is «close pending» (§3.3.9): it refuses further transactions at once but keeps blocking until the connection's own transactions have settled, and the connection of an aborted version change transaction is closed too — it is never handed to the page. Cost measured on the WPT category: a page that leaks a connection (because of unrelated pre-existing defects) now blocks forever where it used to barge through, and every dirty flush re-serializes a database set that no longer shrinks ([BUG-917](../bugs/BUG-917-FIXED.md), fixed).
  - **Abort reverts (2026-08-25, [BUG-913](../bugs/BUG-913-FIXED.md)):** `_idb_txn_snapshot`/`_idb_revert_txn` — an undo snapshot taken once per transaction, restored before the requests are settled so a handler already reads the reverted database. Three shapes worth knowing: the snapshot is restored **into the same store object** (`_idb_restore_store` writes its fields in place) because every `IDBObjectStore`/`IDBIndex` the page holds keeps a direct reference to it, and a deleted store therefore comes back by its original reference; record wrappers are cloned while the stored values are shared, since `_write` assigns into an existing wrapper's `value`; and a versionchange transaction snapshots **eagerly** in `_idb_process_open`, before the version is bumped, while an ordinary one snapshots at its first request (schema mutations bypass the request queue and take it themselves). The same path serves the emergency abort on an unhandled request error, so a half-applied batch is rolled back too. Fixed with it: an aborted versionchange used to answer the open request with `success` — it now fails with `AbortError` (§3.3.1).
  - 33 tests (open+upgrade, keyPath/autoIncrement CRUD, put-overwrite, duplicate→abort, getAll ordering + key range, delete/clear, index get/getAll, unique-index violation, cursor forward/reverse/update/delete, IDBKeyRange.includes, cmp, version downgrade error, deleteDatabase, second-connection persistence; + persistence: reload round-trip, version restore, Date round-trip, delete-database restore, read-only no-persist; + BUG-842: a self-rearming request yields between turns; + BUG-841: empty transaction commits, creation-order commit of three transactions, synchronous finish after `abort()`, queued request settled with `AbortError`, `commit()` refusing further requests, invalid mode/durability; + BUG-913: abort reverts writes, key generator, upgrade schema+version).

- **Service Worker API stub** (`crates/js/src/dom.rs` + `lumen-storage/src/sw_store.rs`, §8E). 2026-06-01.
  - `navigator.serviceWorker` → `ServiceWorkerContainer`: `register(url, opts?)`, `unregister(scope)`, `getRegistration(url)`, `getRegistrations()`, `ready` Promise, `addEventListener('message'/'controllerchange')`.
  - `ServiceWorkerRegistration`: `scope`, `installing`/`waiting`/`active` worker slots, `update()`, `unregister()`, `addEventListener('updatefound')`.
  - `ServiceWorker`: `scriptURL`, `state` (`installing→installed→activating→activated`), `postMessage()`, `addEventListener('statechange')`, EventTarget mixin.
  - Lifecycle driven by `_sw_run_lifecycle(reg)`: `setTimeout`-based state machine fires `install` on the worker, then `activate`; `statechange` events emitted at each transition.
  - Persistence via `SwBackend` trait (`lumen-core::ext:1530`): `_lumen_sw_persist(origin, snapshot)` / `_lumen_sw_load(origin)` / `_lumen_sw_unregister(origin, scope)` Rust bindings. `SwStore` impl in `lumen-storage` (JSON snapshot under key `__sw_registrations__`, origin-partitioned, same pattern as `IdbStore`).
  - Shell: `sw_store_for_base(base, backend)` extracts origin → `SwStore::new()` → passed as 7th arg to `install_dom`.
  - `install_dom` / `run_scripts_with_dom` got `#[allow(clippy::too_many_arguments)]` (8 params).
  - 10 unit tests: register/resolve Promise, state progression, persist no-throw, duplicate scope, getRegistration, unregister, getRegistrations, ready, multiple-scope isolation. **623 JS tests total.**

- **`Intl` i18n shim** (`crates/js/src/intl_bindings.rs`, ECMA-402; §91). 2026-06-02.
  - Pure-JS shim (no native bindings) installed last in `install_dom`, written when QuickJS (default rquickjs features) shipped without ECMA-402. **Since the V8 cutover this is a fallback-only path** (BUG-295, discovered 2026-08-06): the default build's `v8` crate ships **native** `Intl` with full ICU tzdata (confirmed empirically — `Intl.DateTimeFormat().resolvedOptions().timeZone` returns the real host IANA zone, not a stub), so `INTL_SHIM`'s own `if (typeof global.Intl !== 'undefined' ...) return;` guard always defers to it in the default build; the shim only activates on a hypothetical V8 build without ICU i18n data. Re-exported as `window.Intl` when it does activate.
  - Two locales: `en-US` (default fallback for any non-Russian tag) and `ru-RU` (matched on `ru`/`ru-*`). `Intl.NumberFormat` (decimal/currency/percent; `en-US` `,`/`.`, `ru-RU` NBSP/`,`; currency symbols USD/EUR/RUB/GBP/JPY/KRW/CNY; min/max fraction digits, grouping). `Intl.DateTimeFormat` (year/month/day/weekday/hour/minute/second; locale month+weekday names; ru genitive month + "г." suffix when a day is present; default short date `M/D/YYYY` vs `DD.MM.YYYY`; `hour12` defaults true for en, false for ru; `resolvedOptions().timeZone` reads the BUG-295 timezone-override marker below when no explicit `timeZone` option). `Intl.Collator` (locale compare placing `ё` after `е`; `sensitivity:'base'` case-insensitive; `numeric:true`). `Intl.PluralRules` (CLDR cardinal+ordinal; ru resolves one/few/many/other). Plus `getCanonicalLocales` / per-constructor `supportedLocalesOf` / `resolvedOptions`.
  - `Number.prototype.toLocaleString` and `Date.prototype.toLocaleString`/`toLocaleDateString`/`toLocaleTimeString` are rerouted through the matching `Intl` constructor.
  - 19 unit tests (grouping, currency incl. negative sign placement, percent, fraction limits, default+long date, ru genitive, hour12 vs 24h, Cyrillic+numeric+base collation, ru/en plural categories, toLocaleString delegation, locale fallback, supportedLocalesOf). **812 JS lib tests total.**

- **`browser.setTimezoneOverride` live-window wiring** (`crates/js/src/v8_runtime.rs::timezone_override_script`, BUG-295, 2026-08-06).
  - Process-global `GLOBAL_TIMEZONE_OVERRIDE` (mirrors `GLOBAL_UA_OVERRIDE`'s rationale — one JS runtime per process, fresh `V8JsRuntime` per navigation). `install_dom` evals a script setting `globalThis.__lumen_timezone_override` and, the first time on a given context, wraps the **native** `Intl.DateTimeFormat` constructor (`LumenDateTimeFormat`, idempotent via a `__lumenPatched` marker) so a construction without an explicit `options.timeZone` injects the override IANA id before delegating to the original constructor — explicit `timeZone` from calling JS always wins. Because the wrapped constructor is the real ICU-backed one, formatting through it is genuinely DST-aware correct for the overridden zone, not a label-only stub.
  - The `intl_bindings.rs` shim's own `DateTimeFormat` also reads the same `globalThis.__lumen_timezone_override` marker (`this._tz`) for the no-ICU fallback case, though that path isn't exercised by the default build (see the `Intl` shim entry above).
  - Known gap: only `Intl.DateTimeFormat` is wrapped — bare `Date.prototype` methods (`getTimezoneOffset`/`toString`/etc.) still reflect the host timezone, unaffected by the override.

- **WebAuthn / `navigator.credentials`** (`crates/js/src/credentials.rs`, W3C WebAuthn L2). 2026-06-02.
  - `navigator.credentials.create(options)` / `.get(options)` (Promise-based), `preventSilentAccess`/`store` stubs; `PublicKeyCredential` (+ `.isUserVerifyingPlatformAuthenticatorAvailable()` → real provider answer, `.isConditionalMediationAvailable()` → false), `CredentialsContainer`, `Credential`, `AuthenticatorResponse`/`AuthenticatorAttestationResponse`/`AuthenticatorAssertionResponse` constructors (so RP `instanceof` checks work; response objects carry the right prototype). Credential has `id`/`rawId`/`type`/`authenticatorAttachment`/`response`/`getClientExtensionResults()`/`toJSON()`; attestation response exposes `attestationObject`/`clientDataJSON` + `getAuthenticatorData()`/`getPublicKey()`/`getPublicKeyAlgorithm()`/`getTransports()`; assertion response exposes `authenticatorData`/`signature`/`clientDataJSON`/`userHandle`.
  - Marshalling avoids `serde_json`: the request is packed into one `|`-separated string of base64url fields (rp/user/challenge/origin text encoded via `strToB64url`, buffers via `bufToB64url`; algs as decimal CSV, exclude/allow as base64url CSV) — base64url's alphabet contains neither `|` nor `,`. The response is a small hand-built JSON object (base64url / numbers / fixed strings only), so JS `JSON.parse` is safe.
  - Native bindings: `_lumen_webauthn_create(packed)→json`, `_lumen_webauthn_get(packed)→json`, `_lumen_webauthn_uvpa()→bool`. All forward to the process-global `CredentialProvider` installed via `lumen_js::set_credential_provider` (mirrors `clipboard`). No provider → `{ok:false,error:"NotAllowedError"}`, so the promise rejects with `NotAllowedError` (privacy-preserving "no authenticator" default). Shell wiring (P3): install a `lumen_network::VirtualAuthenticator` at startup.
  - 6 unit tests (base64url roundtrip incl. `-`/`_`, UTF-8 text decode, CSV parsing, no-provider rejection, full create+get through an installed double) + 4 e2e tests in `crates/js/tests/webauthn_credentials.rs` (full QuickJS runtime: `navigator.credentials` shape, create→`PublicKeyCredential` with correct ArrayBuffers/prototypes/accessors + unpacked request assertions, get→assertion, missing-publicKey → `NotSupportedError`). **769 JS lib tests + 10 webauthn tests.**

- **Broadcast Channel API** (`crates/js/src/broadcast_channel.rs`, WHATWG HTML §9.5). 2026-06-02.
  - `new BroadcastChannel(name)`, `postMessage(message)`, `close()`, `onmessage`/`onmessageerror`, `addEventListener`/`removeEventListener`/`dispatchEvent`.
  - Routing via a process-global `BroadcastHub` (`static OnceLock<Mutex<…>>`) keyed by channel name, holding one `mpsc::Sender<String>` per live instance. `post` clones the JSON payload to every same-name sender except the sender itself (spec: senders never receive their own messages), pruning dead receivers on send failure.
  - Each runtime owns a `BroadcastRegistry` (`Arc<Mutex<Vec<LocalChannel>>>`) of receiver halves; `QuickJsRuntime::pump_broadcast_channels()` drains them and calls `_lumen_deliver_broadcast_messages(msgs)` in JS (delivery payload reuses `build_worker_messages_json`, so `m.json` arrives already-parsed — no double `JSON.parse`). Cross-thread/cross-context delivery works because the hub is process-global.
  - Native bindings: `_lumen_bc_register(name)→u32`, `_lumen_bc_post(id, name, json)`, `_lumen_bc_close(id, name)`. Installed after the DOM shim (needs `MessageEvent`, `DOMException`).
  - Shell wiring: `PersistentJs::pump_broadcast_channels()` called in `about_to_wait` alongside `pump_workers()`.
  - 14 unit tests (constructor/name stringify, missing-arg throw, same-name delivery, no-self-delivery, name isolation, addEventListener/removeEventListener, closed-channel stops receiving, post-on-closed throws, MessageEvent type, 3-way fan-out, structured-data round-trip, window-exposed). **752 JS tests total.**

- **Configurable navigator profile** (`crates/js/src/navigator_bindings.rs`, ADR-007 Layer 4, 9D.6 / 9F.1). 2026-06-02.
  - `NavigatorProfile` struct (hardware_concurrency / device_memory / platform / languages / screen_width / screen_height / color_depth / timezone_offset). `Default` reproduces the previous hardcoded mid-tier values (2 cores, 8 GiB, Win32, en-US/en, 1920×1080, depth 24, UTC), so behaviour is unchanged without a config.
  - Process-global override: `set_navigator_profile(profile)` (shell calls it once at startup from `fingerprint.toml`); `current_navigator_profile()` reads it (default if unset). No-arg `install_navigator_bindings(ctx)` uses the global; `install_navigator_bindings_with(ctx, &profile)` ignores the global (used by tests + explicit callers).
  - The JS shim is now built dynamically from the profile (`build_navigator_shim`): locales JSON-escaped (`json_string`), empty `languages` falls back to `["en-US"]`, `timezone: `timezone_offset: Option<i32>` — `None` (default) leaves the host zone alone, `Some(0)` (Tor) moves every local `Date` API + `toLocale*String` + `Intl.DateTimeFormat` to UTC (BUG-1617), other values replace only `getTimezoneOffset()`.
  - Wiring: `lib.rs` re-exports `NavigatorProfile` + `set_navigator_profile`; the shell's `config::FingerprintProfile::install_navigator()` builds and installs the profile.
  - 11 unit tests (9 default-value assertions via `_with(default)` to stay isolated from the process-global + custom-profile-applies-all-fields, empty-languages-fallback, quote-escape-safety, default-matches-legacy, set/read global).

- **AudioContext fingerprint noise** (`crates/js/src/audio_bindings.rs`, ADR-007 Layer 4, 9D.3). 2026-05-30.
  - New module `audio_bindings`: `install_audio_bindings(ctx, seed)` + `new_session_seed()`.
  - JS shim (IIFE): defines `globalThis.AudioContext`, `webkitAudioContext`, `OfflineAudioContext`, `AudioBuffer`.
  - Per-session LCG noise (±1e-7) baked into `AudioBuffer.getChannelData()`, `copyFromChannel()`, and `AnalyserNode.getFloatFrequencyData()` — prevents audio fingerprinting while preserving API shape.
  - `SESSION_COUNTER: AtomicU32` ensures each `install_audio_bindings` call gets a unique seed; seed captured in JS closure at IIFE evaluation time.
  - `install_dom()` calls `new_session_seed()` + `install_audio_bindings()` after WebGL bindings.
  - 14 unit tests (`install_succeeds`, `audio_context_is_defined`, `webkit_audio_context_alias`, `offline_audio_context_is_defined`, `audio_buffer_is_defined`, `audio_buffer_get_channel_data_length`, `audio_buffer_noise_is_tiny`, `different_seeds_produce_different_noise`, `audio_context_state_transitions`, `analyser_frequency_data_length`, `offline_audio_context_start_rendering_returns_thenable`, `offline_audio_context_length_matches_constructor`, `session_seeds_are_unique`, `session_seeds_monotonically_increase`). **280 JS tests total** (14 new audio + 266 previously passing).

- **Functional WebGL context** (`crates/js/src/webgl_canvas.rs`, §7F, task #28). 2026-06-02.
  - `install_webgl_canvas(ctx, &GpuFingerprint)` — registers `_lumen_webgl_*` natives + a JS shim that intercepts `document.createElement('canvas')` so `canvas.getContext('webgl'/'webgl2'/'experimental-webgl')` returns a *functional* context backed by `lumen_paint::SoftwareWebGl` (replaces the fingerprint-only `webgl_bindings` shim in `install_dom`).
  - Forwards the full documented surface: `createBuffer`/`bindBuffer`/`bufferData`, `createShader`/`shaderSource`/`compileShader`, `createProgram`/`attachShader`/`linkProgram`/`useProgram`, `getAttribLocation`/`getUniformLocation`, `enableVertexAttribArray`/`vertexAttribPointer`, `uniform4f`/`uniform4fv`/`uniform3f`, `clearColor`/`clear`, `viewport`, `drawArrays`, `readPixels` (WebGL bottom-left origin, crops + Y-flips the backend's top-left framebuffer), `getParameter`/`getExtension`/`getSupportedExtensions`. Texture calls accepted as no-ops (flat-shaded path).
  - Per-thread `SoftwareWebGl` registry keyed by opaque context id (`thread_local`), giving correct per-runtime isolation across Web Worker threads. GL objects are opaque `{__wid}` / `{__loc}` wrappers; methods unwrap either a wrapper or a raw number.
  - Preserves ADR-007 Layer 4: `getParameter(UNMASKED_VENDOR/RENDERER_WEBGL)` + `getParameter(VENDOR/RENDERER)` return normalized `GpuFingerprint` strings; `toDataURL`/`toBlob` stay blank.
  - 13 unit tests (functional object, 2d-delegation + 2d-after-webgl→null + unknown-type→null, context caching, fingerprint normalization, blank toDataURL fallback + no-clobber, clear→readPixels roundtrip, full compile→buffer→draw→readback pipeline, attrib location, non-canvas gets no WebGL stub, lose-context extension). The 19 `no_automation_markers.rs` integration tests still pass.
  - **`WEBGL_SHIM`'s `createElement` wrapper must delegate, never overwrite (BUG-348, fixed 2026-07-29).** It is installed *after* the element factory of `dom.rs::WEB_API_SHIM`, so whatever it assigns to `el.getContext`/`toDataURL`/`toBlob` is the last write and permanently shadows the factory's version — there is nothing downstream to restore it. Between the V8 cutover (2026-07-14) and the fix, its blanket `return null` for non-WebGL context types therefore disabled Canvas 2D for every `document.createElement('canvas')` (canvases reached through `getElementById`/`querySelector` were unaffected — the wrapper never sees them, which is why the symptom looked selective). `_addCanvasStubs` now captures the factory's `getContext` and delegates to it for unhandled types (keeping HTML LS §4.12.4's one-context-per-canvas rule explicit), and installs its privacy stubs only where the factory left none.
  - **Present framebuffer into the page `<canvas>` (ph3-webgl2 срез 5, 2026-09-21).** `CONTEXTS` now stores a `WebGlEntry { gl, nid }` — `nid` is the backing `<canvas>` element's `__nid__` (`-1`/absent → `None`, e.g. contexts built without a DOM node in tests), captured once at `getContext('webgl'|'webgl2')` time and passed through the new 3-arg `_lumen_webgl_create(nid, w, h)`. `_lumen_webgl_clear`/`_lumen_webgl_draw_arrays` call `present(id)` after mutating the framebuffer: `present` flips the buffer from WebGL's bottom-left to top-left origin (`flip_rows_rgba`, same flip `readPixels` already did per-rect) and forwards it to `canvas2d::present_rgba(nid, w, h, rgba)` — the exact hook WebGPU's `_lumen_webgpu_canvas_present` already uses, so a WebGL canvas now composites as `canvas:{nid}` like every other canvas source. Residual: this exposes the same unnoised-pixel gap `readPixels` already had to `drawImage(webglCanvas, …)` too (`CanvasNoiseGenerator` still isn't wired into the software GL path — see CAPABILITIES.md). 2 new tests (`clear_presents_to_page_canvas`, `context_without_nid_does_not_present`) — the assertion must call `V8JsRuntime::flush_canvas_updates()`, not `canvas2d::flush_dirty()` directly: the natives run on the runtime's JS thread, which owns its own `thread_local!` `CANVASES`/`DIRTY` instance distinct from the test's calling thread.
  - **Parser-built `<canvas>` never got a functional WebGL context (found ph3-webgl2 срез 6, 2026-09-21, writing the first real graphic-test page).** Unlike Canvas 2D — whose `getContext('2d')` lives on `HTMLCanvasElement.prototype` (`web_api_shim_mid.js`) and therefore works for any canvas regardless of how it was created — the WebGL surface is added per-*instance* by `_addCanvasStubs`, wired only through a `document.createElement` interception (line above). A `<canvas>` straight out of the HTML source never goes through `document.createElement`, so its `getContext('webgl'|'webgl2')` fell through to the prototype method, which only knows `'2d'`/`'bitmaprenderer'`/`'webgpu'` and returned `null` — every prior WebGL unit test built its canvas with `document.createElement`, so this never surfaced. Fixed by having `install_webgl_canvas_v8` additionally walk `document.getElementsByTagName('canvas')` once, at install time — `install_dom` always builds the DOM-core `document` from the already-parsed tree before this install runs, so every canvas already in the page exists as a real element by then. Test: `preexisting_parser_canvas_gets_webgl_stub`.
  - **`gl.TEXTURE_2D`/`gl.TEXTURE0..7` were never defined on the context object (found same session).** `bindTexture`/`activeTexture`/`texImage2D` were already correctly forwarded to `SoftwareWebGl`, but nothing named the enums a real page must pass — `gl.bindTexture(gl.TEXTURE_2D, tex)` silently bound nothing (`gl.TEXTURE_2D === undefined`, coerced to `0`, compared against the real `0x0DE1` internally), so a GLSL ES 3.00 fragment shader's `texture(u_tex, …)` always sampled the no-texture fallback instead of the uploaded pixel. Added `TEXTURE_2D`/`TEXTURE0`..`TEXTURE7` (matches the already-declared `MAX_COMBINED_TEXTURE_IMAGE_UNITS: 8`). Test: `named_texture_constants_reach_texture_sampling`.

- **Functional Canvas 2D context** (`crates/js/src/canvas2d.rs` + `dom.rs`, HTML LS §4.12.4, task 5A.2). 2026-06-02.
  - `install_canvas2d_bindings(ctx)` registers `_lumen_canvas2d_*` natives backed by `lumen_canvas::Context2D` in a per-thread registry keyed by **DOM node index** (`__nid__`). Installed in `install_dom` right after WebGL.
  - The `getContext('2d')` shim lives in `dom.rs::_lumen_make_element` (not the WebGL-style `document.createElement` patch) because element wrappers are ephemeral — every wrapper for a node carries `getContext`/`toDataURL`/reflected `width`/`height`. The `CanvasRenderingContext2D` object is cached in the module-level `_canvas2d_ctxs[nid]` map (same persistence pattern as `_input_values`). The native key `nid` matches `LayoutBox::node.index()`, so the display list's `DrawImage src="canvas:{nid}"` resolves to the right bitmap.
  - Forwarded surface: `fillRect`/`clearRect`/`strokeRect`, `beginPath`/`moveTo`/`lineTo`/`closePath`/`arc`/`fill`/`stroke`, `rect`/`ellipse` (ellipse≈circle in Phase 0), `fillStyle`/`strokeStyle` (via `CanvasColor::from_css_str`), `lineWidth`/`globalAlpha` (spec-validated ranges), `getImageData` (applies per-session fingerprint noise via `Context2D::get_image_data`). (transforms/text/shadows/gradients/patterns/drawImage/clip were stubs in Phase 0 — wired in later phases; see the dated bullets below). ~~`toDataURL`/`toBlob` stay blank (ADR-007 anti-fingerprint)~~ — **fixed 2026-08-31** ([BUG-454](../bugs/BUG-454-FIXED.md)): they now encode the real (noised) bitmap at its real size, honestly reporting `image/png` for any requested type. The noise generator itself (`lumen_canvas::CanvasNoiseGenerator`) was also redesigned that day from a sequential XOR stream to a positional one (`channel_delta(seed, x, y, channel)`, pure — the same pixel noises identically whatever rectangle read it), and is now armed with a real per-session+origin seed on every 2D context (element canvas, `OffscreenCanvas`, `transferControlToOffscreen`'s snapshot) rather than never being set at all. The seed must be captured by value into the registering native's `move` closure, not read from a `thread_local!` at call time — the installer and the native's actual invocation run on different OS threads in this V8 compat layer; see CLAUDE.md's Known gotchas for the measured proof.
  - Draw ops mark the canvas dirty; `QuickJsRuntime::flush_canvas_updates()` (→ `canvas2d::flush_dirty()`) drains `(nid, w, h, rgba)` once per frame. The shell registers each via `Renderer::register_image("canvas:{nid}", ...)` and requests a redraw. Unregistered canvases (no JS drawing, e.g. the cpu_raster snapshot driver which runs no JS) render as the transparent `DrawImage` placeholder.
  - 16 unit tests in `canvas2d.rs` (create/clamp/idempotent, fill/clear/stroke/path dirty-tracking, flush-once, line-width/alpha validation, resize, get_image_data, unknown-canvas no-ops, isolation) + 6 e2e tests in `dom.rs` (getContext object/caching, default 300×150, draw→flush, webgl→null, non-canvas→null). Graphic test `57-canvas-2d.html` + demo in `1000000-final.html`.

- **Canvas 2D paint sources wired to JS shim** (`crates/js/src/dom.rs::_lumen_make_canvas2d_ctx`). 2026-06-20.
  - The Phase-3 native paint sources (`_lumen_canvas2d_create_{linear,radial,conic}_gradient`, `_gradient_add_color_stop`, `_set_{fill,stroke}_style_gradient/_pattern`, `_set_shadow_*`, `_draw_image`, `_put_image_data` in `canvas2d.rs`) existed but the `getContext('2d')` JS shim returned **fake stubs** (`createLinearGradient` → `{addColorStop:noop}`, `createPattern` → `null`, `drawImage`/`putImageData` → empty), so none of it reached a page. Now wired:
    - `createLinearGradient/createRadialGradient/createConicGradient` build a `CanvasGradient` via `_lumen_make_canvas_gradient(gid)` carrying `__gid__` + a real `addColorStop`. `fillStyle`/`strokeStyle` setters dispatch on the assigned value: object with `__gid__` → `_set_*_style_gradient`, object with `__patid__` → `_set_*_style_pattern`, else CSS string (old path). Getters return the stored object/string.
    - `createPattern(image, repetition)` → `_lumen_canvas2d_create_pattern(image.__nid__, rep)`, returns `{__patid__}` (or `null` for a source without a backing native bitmap).
    - `shadowColor`/`shadowBlur`/`shadowOffsetX`/`shadowOffsetY` moved off the no-op `_stubProps` list into wired `Object.defineProperty` accessors forwarding to `_set_shadow_*` (spec range checks).
    - `drawImage` forms `(img,dx,dy)`, `(img,dx,dy,dw,dh)`, `(img,sx,sy,sw,sh,dx,dy,dw,dh)`. Source may be a `<canvas>`/OffscreenCanvas (carrying `__nid__`) or an `<img>` element. Canvas sources blit via `_lumen_canvas2d_draw_image[_crop]`. `<img>` sources go through `img_bitmap_store` (thread-local on the JS thread, populated by the shell after `fetch_and_decode_images` via `QuickJsRuntime::register_img_bitmaps`) and dispatched to `_lumen_canvas2d_draw_image[_crop]_from_img`. The 9-arg crop form passes 8 coords as a CSV string to stay within rquickjs's 7-closure-param limit. **Limitation:** inline `drawImage(img,…)` called before image decode (e.g. before `window.load`) may see an empty bitmap.
    - `putImageData(imageData, dx, dy)` hex-encodes `imageData.data` and calls `_lumen_canvas2d_put_image_data`.
  - `__patid__` is used for patterns (distinct from Path2D's `__pid__`) so fillStyle dispatch never confuses a pattern with a path.
  - +8 e2e tests in `dom.rs` (gradient object shape, radial/conic distinct ids, gradient fillStyle paints pixels, shadow props wired, createPattern id + null-for-invalid-source, drawImage canvas→canvas blit, putImageData paints).
  - **drawImage 9-arg source-crop** (2026-06-20): `Context2D::draw_image_cropped` samples only the source crop rectangle (per-pixel source coords clamped to bitmap bounds, no tiling); `draw_image` is now a thin full-source wrapper. JS shim 9-arg form routes to `_lumen_canvas2d_draw_image_crop`. +4 lumen-canvas unit tests (full blit, crop sub-rect, top-left quadrant isolation, zero-extent no-op) + 1 dom.rs e2e (`canvas_draw_image_9arg_crops_source_subrect`: cropped blue column drawn, red column excluded).

- **Canvas 2D object model: five real interfaces instead of five object literals** ([BUG-449](../bugs/BUG-449-FIXED.md), `crates/js/src/shim/web_api_shim_mid.js`). 2026-08-30.
  - `CanvasRenderingContext2D`/`ImageData`/`TextMetrics`/`CanvasGradient`/`CanvasPattern` are global classes; every member sits on the prototype and every factory returns `Object.create(X.prototype)`. The whole per-instance state is one **non-enumerable** slot (`__canvas2d__`, `__image_data__`, `__text_metrics__`, `__gid__`, `__patid__`), which doubles as the WebIDL brand check — that check is not cosmetic: without it `CanvasRenderingContext2D.prototype.createImageData.call(null, …)` would paint through a nid borrowed from a foreign object, and `putImageData` accepted any `{width, height, data}` literal.
  - `new ImageData(…)` implements both WebIDL overloads. The **error type identifies the chosen overload**: argument 0 picks the buffer form only when it is a `Uint8ClampedArray`, so `new ImageData(new Uint8Array(100), 25)` is an `IndexSizeError` for width 0, not a `TypeError` for the wrong buffer; and the `ImageDataSettings` dictionary converts before any constructor step, which is why `new ImageData(self, 4, 4)` is a `TypeError`. `width`/`height`/`data` are readonly getters, `colorSpace`/`pixelFormat` exist, and a `rgba-float16` request is refused aloud rather than backed by an 8-bit buffer.
  - `TextMetrics` reports all twelve IDL attributes from the font, through the new `_lumen_canvas2d_text_metrics` native (`canvas2d.rs`): the ink extents come from glyph bounding boxes (a blank glyph contributes advance only), the vertical ones from `hhea`, the em square from the ascent's share of the em — all measured from the **alignment point** and the `textBaseline` line, using the very baseline table `render_text_to_canvas` draws with.
  - Also landed here: `reset()`, `isContextLost()`, `getContextAttributes()`, `roundRect()` (quarter-ellipse corners, one shared shrink factor, negative extents mirror the rect together with its corners) and the seven text-shaping state attributes, which ignore an out-of-enum value as §4.12.5.1.12 asks. `setTransform()` with no arguments now resets to the identity instead of sending six `NaN` into the native, and `addColorStop` rejects an offset outside `[0, 1]`.
  - 21 regression tests in `dom/tests/v8_core/canvas_object_model.rs` (its own file: `selectors_canvas_window.rs` is 1 874 lines against the 2 000 ceiling).

- **HTML Popover API** (`crates/js/src/dom.rs`, WHATWG HTML §6.12). 2026-06-03.
  - `showPopover/hidePopover/togglePopover` + `popover` getter/setter on every HTMLElement (in `_lumen_make_element`).
  - Top-layer emulation: `showPopover()` sets `data-lumen-popover-open` sentinel (read by `is_closed_popover` in `layout/box_tree.rs` to skip hidden popovers) + applies `position:fixed;z-index:2147483647` inline style. `hidePopover()` removes sentinel + restores saved style.
  - `popover="auto"` stack: opening a new auto-popover closes all previously open auto-popovers (newest-first). `popover="manual"` is independent.
  - `beforetoggle` / `toggle` events with `oldState`/`newState` fired synchronously on show and hide. Both are real `ToggleEvent` instances since 2026-08-25 ([BUG-578](../bugs/BUG-578-FIXED.md)) — the class lives next to `HashChangeEvent` and is shared with `<details>`; `beforetoggle` is cancelable and cancelling it aborts the show/hide (it used to be `cancelable: false`, so `preventDefault()` there did nothing).
  - Click-outside capture handler: clicks outside all open auto-popovers close them from newest to oldest.
  - Escape keydown: closes topmost auto-popover (dialog modal takes priority if present).
  - `popovertarget`/`popovertargetaction` attributes on buttons: click dispatches to `showPopover`/`hidePopover`/`togglePopover` on the element with matching `id`. Default action is `toggle`.
  - Layout side: `is_closed_popover(doc, id)` in `box_tree.rs` returns `true` when `popover` attribute is set but `data-lumen-popover-open` is absent → `BoxKind::Skip` (mirrors `<details>` child hiding pattern).
  - 14 unit tests: getter/setter, show/hide/toggle, events, auto-stack, manual isolation, fixed style on show, style restore on hide, popovertarget button click.
  - Note: `:popover-open` CSS pseudo-class (already parsed by css-parser) always returns `false` until P4 wires it to `data-lumen-popover-open` attribute.

- **Heap-snapshot deflate compression + 5 MB cap** (`crates/js/src/heap_snapshot.rs`, ADR-008 §10C.3). 2026-06-02.
  - `compress_heap(&[u8]) -> Result<SuspendedHeap, HeapSnapshotError>` — `LJH1` magic prefix + zlib (deflate) stream; rejects with `HeapSnapshotError::TooLarge` when the compressed result exceeds `MAX_HEAP_SNAPSHOT_BYTES` (5 MiB).
  - `decompress_heap(&SuspendedHeap) -> Result<Vec<u8>, HeapSnapshotError>` — strips magic + inflates; payload without the magic prefix is returned verbatim (raw/legacy), empty → empty.
  - Reuses the already-vendored `flate2` (PNG iCCP path; same precedent as `lumen-storage` DOM-blob compression §10J.1) — no new external dependency. The `compressed` field / trait doc say "zstd" aspirationally; the 4-byte magic lets the on-disk format evolve.
  - Wired into `QuickJsRuntime::suspend()` (pause → `capture_raw_heap` → compress; `TooLarge` → empty snapshot so hibernation never blocks) and `resume()` (validate-inflate → fresh runtime). `capture_raw_heap` returns empty until full heap serialisation (task 10C.2) lands — blocked by native-function bindings that `JS_ReadObject` cannot reconstruct; the shell re-runs inline scripts on restore instead.
  - 10 unit tests (roundtrip simple/empty/binary, magic prefix, repetitive shrink >4×, cap rejects incompressible, large-compressible fits, legacy passthrough, corrupt stream, error Display) + 3 runtime tests (`suspend_produces_compressed_snapshot`, `resume_rebuilds_runtime_from_valid_snapshot`, `resume_rejects_corrupt_snapshot`).

- **HTMLIFrameElement JS stubs** (`crates/js/src/iframe_element.rs`, HTML spec §4.8.5, P1 2026-06-03).
  - `src`/`name`/`srcdoc`/`width`/`height`/`sandbox`/`allow`/`referrerPolicy`/`loading` properties reflect HTML attributes via `reflectAttr` helper.
  - `contentDocument`/`contentWindow` getters read the frame bridge (`_lumen_frame_content_document/window(this.__nid__)`) — see the frame-bridge entry below; without a loaded binding both stay `null`.
  - `getSVGDocument()` → the nested document only when its `contentType` is `image/svg+xml` (OBJECT-1 slice 5, same rule as `<object>`/`<embed>` in `web_api_shim_tail_b.js`; the frame facade exposes `contentType` via `_lumen_f_content_type`), otherwise `null`.
  - Patches existing `<iframe>` elements at load time + intercepts `document.createElement('iframe')`.
  - 10 unit tests: install_succeeds, src getter/setter, name getter/setter, width/height attrs, sandbox reflects, getSVGDocument null, src default empty string.

- **Frame bridge: `<iframe>` browsing context from JS** (`crates/js/src/frame_bridge.rs`, BUG-480 slices 2–10, P3 2026-08-23…26).
  - Registry of «host element → sub-document» bindings per V8 isolate (`FrameDocSlots`); shell registers each loaded frame (`register_frame_document`, plus `register_parent/top_document` for ancestor slots) before dispatching the host's trusted `load`. Facades (Window/Document/Element) are built by a JS shim over `_lumen_f_*` natives reading the child's shared `Arc<Mutex<Document>>`; interned so `contentDocument === contentDocument`, `defaultView === contentWindow`.
  - Window hierarchy (slice 3): child's `parent`/`top`/`frameElement`/`name`; parent's live `window.length` + indexed/named accessors (`window[0]`, `window[name]`), installed lazily on first registration to keep top-level `var parent = …` working.
  - Cross-frame `postMessage` (slice 4): process-global outbox keyed by document `Arc` pointer; `targetOrigin` validation (`'*'`/`'/'`/explicit), async delivery on pump tick, JSON-roundtrip serialization subset of structured clone, ancestor↔child edges. Explicit `targetOrigin` is normalized as a URL the way HTML LS §9.2.9 step 3 compares origins (`https://host:443` matches `https://host`, BUG-1647 slice 2). The third argument (`transfer`) carries `MessagePort` since [BUG-1812](../bugs/BUG-1812-FIXED.md): `PendingFrameMessage.ports` + `ports` in the pump envelope, `_lumen_port_reify_list` fills `event.ports` (a port embedded in `data` resolves to the same object), and port messages between frame isolates are routed by `(isolate key, port id) → receiver key` through `_lumen_port_post_frame` / `_lumen_frame_take_port_messages` into `_lumen_deliver_port_messages`. A port re-transferred twice throws `DataCloneError`. Remaining gap: an initial `about:blank` frame (no isolate of its own) has no globals of its own — since [BUG-1813](../bugs/BUG-1813-FIXED.md) the facade answers builtin names (`JSON`, `Math`, `Object`, …) with the *reader's* objects (`contentWindow.JSON === window.JSON`), gated on a name snapshot taken at shim install (page variables never leak); a patched `JSON.parse` in the reader is visible through such a facade until the frame gets a real realm. Payloads keep their JS type on the Worker/message-channel side since [BUG-1814](../bugs/BUG-1814-FIXED.md) (the envelope's `json` is already a value, nothing re-parses it). A frame WITH its own isolate answers builtin intrinsics (`JSON`, `Math`, `Reflect`, `Atomics`, `Intl`) from the *reader's* realm since [BUG-1815](../bugs/BUG-1815-FIXED.md): `peer_global_get` identity-checks the peer's value against `_lumen_pristine_intrinsics` (snapshot taken at shim install, in the container) and answers tag `builtin`, so the methods stay alive while a page-defined value of the same name still crosses as data; constructors (`Object`, `Array`, …) stay on the bridge path (`Object.keys` through such a facade is still `undefined`).
  - Mutations from parent (slice 5): Document `createElement`/`createTextNode`/`title` setter; Element `setAttribute`/`removeAttribute`, `id`/`className` reflections, `appendChild`/`insertBefore`/`removeChild`/`remove`, `textContent` setter — via mutable `_lumen_f_*` natives; args must be facades of the same binding (`__bid__`), natives bound-check arena indices and reject ancestor-under-descendant cycles (silent no-op instead of HierarchyRequestError). Visible to the child context immediately (shared tree).
  - Events across isolates (slices 6–7): facade Element `click()`/`focus(options)`/`blur()`/`dispatchEvent(event)` put envelopes into a process-global event outbox (`FrameEventKind`: click/focus/blur/dom, queued via `_lumen_f_queue_event(bid, nid, spec_json)`); the receiver drains it on its pump tick and runs THE CHILD'S OWN semantics through WEB_API_SHIM hooks — `_lumen_deliver_frame_click` → shared `_lumen_perform_click`, `_lumen_deliver_frame_focus`/`_blur` → focusability gate + `_lumen_focus_update` (focus/focusin/blur/focusout), `_lumen_deliver_frame_dom_event` → rebuilt Event/CustomEvent through the same dispatch + untrusted-click activation as the element's own `dispatchEvent`. Deviations documented in BUG-480: delivery is async on the pump tick; frame runtimes never notify the shell about focus (its request queue is not drained for frames); spec's `!defaultPrevented` return is unreachable, so facade `dispatchEvent` returns nothing.
  - Inserted `<script>` execution (slice 8): facade `appendChild`/`insertBefore` of a `<script>` queue a `RunScript` envelope; the child runs it through its own `_lumen_script_prepare` (type gate, empty-src error, inline classic with `document.currentScript`; external src waits for frame subresource fetching). «Already started» is per element on the receiver; an envelope whose target detached before delivery is dropped without the flag. Two transport defects fixed alongside: the sleeping event loop now arms a +2 ms poll while any live context has undelivered envelopes (`frame_transport_pending`, pointer-keyed like the registry), and script-less frames get a runtime at all (`run_scripts_with_dom(..., always_runtime)`) — previously a static iframe had no JS context, so nothing could deliver to it.
  - URL reflections + late src (slice 9): facade `src`/`href` store verbatim and resolve against the sub-document's base (first `<base href>` vs document URL); `_lumen_f_set_attr` queues RunScript after a successful `src` on `<script>`, so «appendChild, then `s.src = …`» works like src-before-insert; «already started» is set only when preparation actually began (`_lumen_frame_script_will_start` mirrors `_lumen_script_prepare`'s early exits), so an element inserted empty still receives the late-src delivery.
  - Reverse resource-event delivery (slice 10): resource events (`load`/`error` from `_lumen_resource_fire`) in a frame context mirror to the PARENT's isolate as `FrameEventKind::Resource` envelopes (native `_lumen_f_queue_parent_resource` via the shim's `_lumen_frame_mirror_resource`, gated on a live parent slot, `FrameDocSlots::self_doc`, and nid being an own-document element). The recipient resolves the sender's binding bid from `PendingFrameEvent::source_doc` at drain time and drops envelopes without an accessible binding. Facade elements gained `addEventListener`/`removeEventListener` (WeakMap listener map inside the bridge shim closure — facades are not real EventTargets); delivery builds a fresh trusted Event with `target`/`currentTarget` on the interned facade and calls listeners first, then the `on<type>` property. This closes slice 9's tail: `s.onload` assigned by the parent on an inserted script's facade now fires. Deviations: child→immediate-parent edge only, async on the pump tick, fresh event object per recipient, only `_lumen_resource_fire` events mirror.
  - Access control (`shell::frame_access_allowed`): opaque sandbox denies everything; `about:` inherits parent origin; else origin compare with default-port normalization; file↔file allowed (documented deviation). Cross-origin/opaque get a window facade without `.document`; `contentDocument` is `null`.
  - `contentWindow.location` write (GAP-NAVCTX slice 8, BUG-884, 2026-09-13): `.href=`/`.assign()`/`.replace()`/whole-property assignment all forward to `navigateFrameHost(bid, hostNid, url)`, which writes the host's `src` attribute through the same native the element's own `src=` setter uses (`_lumen_f_set_attr` for an ancestor bid, `_lumen_make_element(hostNid).setAttribute` for an ordinary one) — `frame_dynamic.rs::poll_dynamic_frames` picks the change up as `delta.changed` next tick, same path slices 6–7 wired for `.src=`. Compromise: the URL resolves against the HOST'S OWNER document's base (like a plain `src=`), not the reading document's base, so it can diverge from spec when parent and child sit at different bases.
  - Attribute views of the `frameElem` Element facade: `.attributes` is a bridge-local live `NamedNodeMap`-like Proxy ([BUG-970](../bugs/BUG-970-FIXED.md)); `.style`/`.classList`/`.dataset` are the main shim's own `CSSStyleDeclaration`/`DOMTokenList`/`DOMStringMap`, bound to the sub-document by an `fbid` factory argument — an instance carrying `__fbid__` routes its attribute reads/writes through `_lumen_f_*` via the `_lumen_backing_*` helpers ([BUG-1147](../bugs/BUG-1147-FIXED.md)). Built on first read and kept for the facade's lifetime.
  - Lifetime ([BUG-1682](../bugs/BUG-1682-FIXED.md)): `FrameDocBinding::peer` is a `Weak` — a strong one made parent (`frames[i].peer`) and same-origin child (`parent.peer`) an `Arc` cycle, so `Drop for V8JsRuntime` never ran; the shell's `FrameHandle` owns the runtime. `upsert_binding` of a NEW host first turns bindings whose host is no longer connected to `self_doc` into tombstones (`DETACHED_HOST`) in place — indices are `bid`s held by existing facades, so entries are never removed or shifted; a tombstone matches no host (`contentWindow` → `null`), is not counted by `window.length` and drops the child document. Stale `window[i]` getters of a removed frame read `null` (not re-indexed).
  - Initial-frame isolate ([BUG-1790](../bugs/BUG-1790-FIXED.md) slice 6, 2026-11-17): an initial `about:blank` gets its OWN V8 runtime lazily — on the first `contentWindow.eval` read (`ensure_initial_frame_runtime`, native `_lumen_f_initial_frame_runtime`); the binding gains a live peer and behaves like any same-origin frame. The shell load ADOPTS the initial document and runtime instead of replacing them (`V8JsRuntime::take_initial_frame` from `spawn_frame`, only for iframes with neither `src` nor `srcdoc` — such a frame never navigates, HTML LS §7.3.1), so state written via `eval`/`contentDocument` mutations survives. Opaque-sandbox hosts get no runtime (Chrome's opaque window hides globals too). Two hang guards from the live peet.ws run: `register_frame_document` mutates the registry DIRECTLY (never queues to the page's JS thread — `render()` there can busy-wait on frame readiness, a queued registration would deadlock both sides; only the `window[i]`/named accessor install rides the JS thread and is skipped while it is busy), and a BUSY peer degrades to `nopeer` (`FramePeerBridge::peer_busy`): blocking peer reads while the frame executes its own bundle would starve its synchronous parent reads through the reentrancy guard and spin the bundle.
  - Not wired yet: subresource fetch/response-body reads for inserted nodes and frames, frame layout/paint/rAF, `document.open/write/close`, navigation/replacement/removal, sibling postMessage edges, bfcache of frames. Dynamic (script-inserted) iframes never load — BUG-885.

- **Gamepad API** (`crates/js/src/gamepad.rs`, W3C Gamepad Level 2 §4, P1 2026-06-03).
  - `navigator.getGamepads()` → snapshot array, **empty until a device connects** (BUG-392; W3C Gamepad L2 §5.1 forbids a pre-declared non-zero length). The internal list grows to `index + 1` in `_lumen_gamepad_connect` and never shrinks on disconnect. Phase 0 has no hardware polling, so in practice it stays `[]`.
  - `Gamepad` class: id/index/connected/timestamp/mapping/axes(4)/buttons(17)/vibrationActuator/hapticActuators.
  - `GamepadButton` class: pressed/touched/value.
  - `GamepadHapticActuator` stub: type, `playEffect(type, params) → Promise<'complete'>`, `reset() → Promise<'complete'>`.
  - `GamepadEvent` class: gamepad property.
  - Shell integration helpers: `_lumen_gamepad_connect(index, id, mapping)` fires `gamepadconnected`; `_lumen_gamepad_disconnect(index)` fires `gamepaddisconnected`. P3 shell calls these when polling OS gamepad APIs.
  - `window.Gamepad`, `window.GamepadButton`, `window.GamepadHapticActuator`, `window.GamepadEvent` exported as globals.
  - `window.ongamepadconnected` / `window.ongamepaddisconnected` event handler IDL attributes (BUG-392) — plain nullable properties, the same shape the main shim uses for `window.onpopstate`/`onhashchange`.
  - 17 unit tests. **1086 lumen-js lib tests total** (after combining with speech task's 1071 base).

- **MediaSession API** (`crates/js/src/media_session.rs`, W3C Media Session API L1/L2 §5, P1 2026-06-03).
  - `navigator.mediaSession` singleton.
  - `MediaMetadata` class: title/artist/album/artwork[].
  - `mediaSession.metadata` getter/setter (accepts MediaMetadata or null).
  - `mediaSession.playbackState` getter/setter: "none" | "paused" | "playing" (invalid values ignored).
  - `mediaSession.setActionHandler(action, cb)`: play/pause/stop/seekbackward/seekforward/seekto/previoustrack/nexttrack/skipad/togglemicrophone/togglecamera/hangup/togglecaptionstrack/enterpictureinpicture. Passing `null` removes handler.
  - `mediaSession.setPositionState(state)`: duration/playbackRate/position; `null` resets.
  - `mediaSession.setCameraActive(active)` / `setMicrophoneActive(active)` (L2 §5.4).
  - Shell integration: `_lumen_take_media_session_update()` → JSON snapshot (returns null if no change since last call, detected by sequence counter). P3 shell polls this to forward metadata to OS (SMTC/MPRIS/Now Playing).
  - OS → JS direction: `_lumen_fire_media_action(action, details)` invokes the registered handler (e.g. OS media keys trigger play/pause).
  - `window.MediaMetadata` exported as global.
  - 16 unit tests. **1101 lumen-js lib tests total.**

- **TC39 Decorators (Stage 3) Phase 0** (`crates/js/src/decorators.rs`). 2026-06-12 (P1, AA-1).
  - Pure-JS source-to-source transformer `__lumen_transform_decorators(src)`: minimal lexer (strings/comments/templates/regex opaque) + rewrite of `@dec` on named class declarations, instance/static methods and fields into ES2023 + runtime helper calls.
  - Runtime helpers: `__lumen_apply_class_decorators` (bottom-up, return value replaces class), `__lumen_apply_method_decorators` (`(fn, context) -> fn?`), `__lumen_apply_field_decorators` (composed init transformer, called with `this` = instance).
  - Well-known symbols `Symbol.ClassDecorator` / `Symbol.MethodDecorator` — `true` tags on decorator `context`.
  - Hooked into `JsRuntime::eval` and `eval_module` (fast path: no `@` in source → no transform; fail-open on transformer errors).
  - Phase 0 limits (documented in module): field decorator exprs evaluated per instantiation; class expressions / anonymous classes / accessors / `#private` / computed names unsupported.
  - 10 unit tests. All pass.

- **AsyncContext (TC39 Stage 2.7) Phase 0** (`crates/js/src/async_context.rs`). 2026-06-12 (P1, AA-2).
  - `AsyncContext.Variable` (`{name, defaultValue}` options; `get()` / `run(value, fn, ...args)`) and `AsyncContext.Snapshot` (`run(fn, ...args)`, static `wrap(fn)`). Pure-JS shim, installed after the DOM shim.
  - Context mapping = copy-on-write `Map` keyed by Variable identity; internals in WeakMaps (untamperable). `run` restores the previous mapping on exit, including on throw.
  - Microtask propagation: `Promise.prototype.then` patched to capture the mapping at registration and restore it around reactions. `catch`/`finally` delegate to the public `then`, `queueMicrotask` is `Promise.resolve().then(fn)` in the DOM shim — all covered by the single patch.
  - Phase 0 limits (documented in module): `await` continuations (engine-internal `PerformPromiseThen`) and tasks (`setTimeout`, event handlers) do not propagate — use `Snapshot.wrap` manually.
  - 8 unit tests. All pass.

- **Import Attributes (TC39 Stage 3) Phase 0** (`crates/js/src/import_attributes.rs`). 2026-06-12 (P1, AA-3).
  - QuickJS can't parse `with { … }` and `Loader::load` gets no attributes → Rust source preprocessor `strip_import_attributes`: strips `with { … }` / legacy `assert { … }` clauses from static `import` / `export … from` statements, records declared types in a shared `ModuleTypeRegistry` (specifier resolved exactly like the ESM resolver will).
  - `LumenLoader::with_types`: `type: 'json'` modules are validated as JSON (JSON-assert guard — invalid JSON fails the load) and compiled as synthetic `export default JSON.parse(...)`; any other declared type fails the load with `Error::new_loading_message`.
  - Hooked into `eval_module` (base = page URL) and `register_module_source` (base = the module's own specifier). Minimal lexer keeps strings / comments / templates / regex opaque, so `with` inside them is never a clause.
  - Phase 0 limits (documented in module): dynamic `import(spec, { with: { … } })` options left untouched; attribute keys other than `type` stripped and ignored.
  - 11 unit tests (7 transformer + 4 end-to-end). All pass.

- **HTML5 Drag and Drop API (HTML LS §9.10, PH3-9).** JS shim in `dom.rs`.
  - `DataTransfer` class: `setData`/`getData`/`clearData`; `types` DOMStringList; `.effectAllowed`/`.dropEffect`.
  - `DataTransferItem` class: `kind`, `type`, `getAsString(cb)`.
  - `DataTransferItemList` class: index-access, `add(data, type)`, `remove(idx)`, `clear()`, `length`.
  - `DragEvent` class: extends `MouseEvent`; `dataTransfer` property (auto-populated).
  - `window.DragEvent`, `window.DataTransfer`, `window.DataTransferItem`, `window.DataTransferItemList` — all exported.
  - `draggable` getter/setter on `Element` (backed by HTML attribute).
  - `ondragstart`, `ondrag`, `ondragend`, `ondragenter`, `ondragover`, `ondragleave`, `ondrop` null-init properties on all elements.
  - `_lumen_dispatch_drag_event(nid, type, x, y, data_json)` — called from shell; per gesture (MCP-TOTAL-S3c-1) one `DataTransfer` in the module global `_lumen_drag_store` with the HTML LS §9.10.2 store modes — `dragstart` (re)creates it readwrite (the `data_json` seed stays, applied while the fresh store is still writable), `drag`/`dragenter`/`dragleave`/`dragover`/`dragend` see it protected (`types` visible, `getData` answers `''`, `getAsString` skips the callback), `drop` readonly (reads work, writes no-op); after the `dragend` dispatch the store is destroyed, an event with no live store gets a temporary one (seeded unless protected); writes gate `setData`/`clearData`/`items.add/remove/clear`, script-constructed `new DataTransfer()` stays readwrite.
  - 8 dispatch tests (fires on element, coordinates, DataTransfer payload, bubbling, default-not-prevented, dragstart→drop carry-over, protected dragover, store destroyed after dragend). 15 total DnD tests (7 DataTransfer/DragEvent + 8 dispatch).
- **WebAssembly MVP interpreter** (`crates/js/src/wasm/`, U-4 stage 1). 2026-06-18.
  - Pure-Rust, no external runtime dep. `parser.rs` decodes the WASM 1.0 core binary (all sections; LEB128; function bodies into a flat `Instr` stream with pre-resolved `block`/`loop`/`if` → `End`/`Else` targets). `interp.rs` is a stack interpreter: full numeric/comparison/conversion/sign-extension ops, structured control flow (`block`/`loop`/`if`/`br`/`br_if`/`br_table`/`return`), `call`/`call_indirect` with signature checks, linear memory load/store + `memory.size`/`grow`/`copy`/`fill`, globals, tables, traps (div-by-zero, OOB, bad-cast), saturating truncation (`0xFC`), reference-null. `value.rs` = `Value`/`ValType`/`FuncType`.
  - Bridge (`mod.rs`): thread-local module/instance registry; `webassembly.rs` registers `__lumen_wasm_*` native bindings and drives them from the JS shim so `WebAssembly.Module`/`Instance`/`compile`/`validate`/`instantiate` execute real bytecode. `Instance.exports` are callable functions; exported memory/globals are live-backed via copy helpers.
  - Host imports: JS functions stored as `Persistent<Function>`, called from the interpreter via the `HostImports` trait (`JsHost`). Re-entrant calls into a *busy* instance return a trap (instance is removed from the registry during a call) instead of panicking.
  - **Typed numeric boundary (U-4 i64/BigInt, 2026-06-18):** values cross JS↔WASM by their WASM type — `i64` rides as a JS `BigInt` (full 64-bit precision, per the W3C WebAssembly JS Interface), the rest as `Number` — for exported function args/results, host-import args/results, and exported globals. Shared marshalling helpers `wasm_value_to_js` / `js_value_to_wasm` (`mod.rs`); `__lumen_wasm_call` and the global get/set bindings carry `rquickjs::Value` (not `f64`), coercing each arg to its declared type via `func_signature`. The export wrapper and global setter pass JS values through untouched (the old `+arg` numified a BigInt → throw/precision loss).
  - `clear_registry()` drops all modules/instances (releasing import `Persistent`s); must run before the owning `Runtime` is dropped or QuickJS aborts on `list_empty(&rt->gc_obj_list)`. Wiring into shell context teardown is BUG-222 (tests call it from the `with_wasm` harness).
  - **Fixed-width SIMD (`v128`, the `0xFD` prefix — U-4a, 2026-06-20).** `simd.rs` executes the complete fixed-width SIMD opcode set; `value.rs` carries the new `V128([u8;16])`/`ValType::V128`. `parser.rs` decodes `0xFD`-prefixed ops into dedicated `Instr` variants (`V128Const`/`V128Load`/`V128Store`/`V128LoadLane`/`V128StoreLane`/`Shuffle`/`SimdLane`/`Simd`). Covered: const, all memarg loads (`loadNxM_s/u`, `loadN_splat`, `loadN_zero`) + lane load/store, splat, swizzle/shuffle, extract/replace lane, all integer + float arithmetic/compare/min-max/abs/neg/sqrt/rounding, bitwise (`and`/`or`/`xor`/`not`/`andnot`/`bitselect`/`any_true`), shifts, `all_true`/`bitmask`, saturating add/sub, `avgr_u`, `q15mulr`, narrow/extend(low/high)/extmul/dot/extadd_pairwise, and the float↔int conversions (`trunc_sat`/`convert`/`demote`/`promote`). Lanes are little-endian; v128 has no JS-boundary representation (collapses to 0, never reached by a spec-valid call).
  - **Relaxed-SIMD (`0xFD` sub-opcodes `0x100..=0x113` — U-4a, 2026-06-20).** `simd.rs::exec_simd_relaxed` (routed from `exec_simd`) executes the full relaxed-SIMD set. The spec permits implementation-defined results in edge cases (NaN, out-of-range swizzle indices, fused vs split multiply-add); we always compute the strict/deterministic variant (a conforming choice). Strict-equivalent ops delegate to the existing fixed-width code: `relaxed_swizzle`→swizzle, `relaxed_trunc_f32x4_s/u` + `_f64x2_*_zero`→`trunc_sat`, `relaxed_laneselect` (i8/16/32/64)→`bitselect` (bytewise-identical for every width), `relaxed_min/max` (f32x4/f64x2)→`min`/`max`, `relaxed_q15mulr_s`→`q15mulr_sat_s`. Implemented directly: `relaxed_madd`/`relaxed_nmadd` (f32x4/f64x2 FMA `a*b+c` / `-(a*b)+c`), `relaxed_dot_i8x16_i7x16_s` (signed i8 lane-pair products → saturating i16x8), `relaxed_dot_i8x16_i7x16_add_s` (that dot widened + accumulated into the i32x4 operand). The parser was unchanged (relaxed ops are immediate-free, already decoded into `Instr::Simd`).
  - **Threads / atomics (`0xFE` prefix — U-4a, 2026-06-20), single-threaded semantics.** `parser.rs` decodes `0xFE`-prefixed ops into `Instr::Atomic { sub, offset }` (memarg-carrying notify/wait/load/store/rmw/cmpxchg) and `Instr::AtomicFence` (`0xFE 0x03`, reserved byte). `interp.rs::exec_atomic` executes all of them with a single agent, where every read-modify-write is trivially atomic: atomic loads (`0x10..=0x16`) and stores (`0x17..=0x1D`) delegate to the plain `load`/`store`; binary RMW add/sub/and/or/xor/xchg (`0x1E..=0x47`, 6 groups × 7 widths i32/i64/8u/16u/32u) return the previous value; cmpxchg (`0x48..=0x4E`) compares against the width-masked expected; `memory.atomic.notify` always wakes 0; `wait32`/`wait64` never block (`1` not-equal if the cell changed, else `2` timed-out); `atomic.fence` is a no-op. **Every access traps on a misaligned address** (`check_atomic_align`, natural alignment per spec); sub-width RMW reads unsigned zero-extended (`atomic_read_u64`) and writes the low bytes (`atomic_write_u64`). Shared-memory limits flag `0x03` already parsed, so threads modules `compile`/`validate`. Helpers `atomic_width`/`atomic_rmw_layout`/`atomic_old_value` map sub-opcodes to (width, is-i64).
  - **Live memory aliasing (U-4b, 2026-06-20).** Exported `Memory.buffer` is one **stable** JS `ArrayBuffer` (built once in `makeExportMemory`) kept coherent with Rust-owned linear memory at call boundaries: each exported-function wrapper (`makeExportFn`, given the memory via a shared `memRef`) runs `mem._syncIn()` (JS buffer → Rust, `__lumen_wasm_mem_write`) before `__lumen_wasm_call` and `mem._syncOut()` (Rust → JS *in place*, `new Uint8Array(_buf).set(...)`) after, so `HEAP32 = new Int32Array(memory.buffer)` reads/writes propagate in both directions and a captured view stays valid across calls. Growth (JS `Memory.grow` or a `memory.grow` instruction detected via a page-count change in `_syncOut`) allocates a fresh, larger buffer — matching the spec's detach-on-grow; callers re-acquire their HEAP views. New native `__lumen_wasm_mem_buffer(instId)` (→ `wasm::mem_read_all`) returns the whole linear memory as one bulk-copied `ArrayBuffer`. Cost: a full in/out memory copy per call when memory is exported (skipped otherwise) — a documented correctness/perf trade-off, exact for the single-agent model (ADR-014). `mem.read`/`mem.write` remain MVP escape hatches that bypass the sync.
  - Boundaries (documented): a host import can't observe writes made earlier in the same in-flight call; an *imported* `Memory` is not aliased to the instance's internal memory (only the exported path is); `Memory.buffer` is not backed by a JS `SharedArrayBuffer`; `memory.init` / unknown `0xFE` sub-opcodes rejected at decode (graceful `CompileError`). (JS-level `SharedArrayBuffer`/`Atomics` exist independently — see the `Atomics.waitAsync` bullet below — but a WASM linear memory does not alias one.)
  - Bytes cross JS→Rust as `TypedArray<u8>` (the engine's `Vec<u8>` `FromJs` requires a real `Array`, which the shim does not pass).
  - 56 tests: 14 engine (add/factorial-loop/if-else/memory/import/div-trap/f64/nested-branch + parse/validate) + bridge/JS-integration (instantiate-and-call, exports introspection, i64 export/global/import BigInt round-trips) + 15 SIMD (i32x4/i8x16/f32x4 arithmetic, extract/replace lane, splat, eq-mask, v128 store↔load, shuffle, bitselect, extend_low, dot, add_sat_s, trunc_sat, decode-not-rejected) + 18 atomics (store/load roundtrip, rmw add/xor/xchg + sum-write, byte-wide rmw8 wrap, cmpxchg success/mismatch, i64 rmw, notify=0, wait not-equal/timed-out, fence-nop, unaligned-trap, decode-validate) + 12 relaxed-SIMD (madd/nmadd f32x4+f64x2, laneselect, min/max, trunc, swizzle, q15mulr, both dots, decode-accept) + 5 live memory aliasing (WASM-write-visible-through-stable-view, JS-write-visible-to-WASM, buffer-identity-stable, JS-grow-resizes, round-trip-through-heap).
- **JS-level `Atomics.waitAsync`** (`tc39_proposals.rs`, U-4a JS wrapper). 2026-06-20. QuickJS ships JS-level `SharedArrayBuffer` + synchronous `Atomics` (load/store/add/sub/and/or/xor/exchange/compareExchange/notify/isLockFree, growable SAB) natively; the synchronous `Atomics.wait` throws `TypeError: cannot block in this thread` because Lumen runs all JS on a single non-blocking agent (one JS thread, ADR-014), exactly like a browser main thread. The only spec gap was `Atomics.waitAsync` (ES2024). A pure-JS shim (section 11) implements it for the single-agent model: validates the view (Int32Array/BigInt64Array over a `SharedArrayBuffer`, else `TypeError`/`RangeError`), returns `{async:false,value:'not-equal'}` on a value mismatch and `{async:false,value:'timed-out'}` on a non-positive timeout, otherwise parks a FIFO waiter (keyed on the SAB data block + byte offset) and returns `{async:true,value:<Promise>}`. `Atomics.notify` is wrapped to also resolve matching async waiters to `'ok'` (folding their count into its return value), and a finite timeout resolves `'timed-out'` via `setTimeout`. 8 tests (is-function, sync not-equal, zero-timeout, notify resolves ok + count, other-index no-wake, non-shared `TypeError`, non-integer-array `TypeError`, BigInt64 round-trip).
- **`location.hash` setter + `hashchange` event** (`dom.rs`, P3-navapi Phase 1b). 2026-06-25. The `location.hash` accessor became a real HTML LS setter: assigning it changes only the fragment of the current URL and performs a **same-document** navigation — no page reload. The setter updates `location` (via a private `_lumen_loc_hash` backing var so internal `_lumen_location_update` writes do not re-enter the setter), pushes a same-document history entry (JS mirror `_lumen_history_push` + shell `_lumen_history_push_url`, so the address bar and back-stack advance without a fetch), and fires a `hashchange` event on `window.onhashchange` and `addEventListener('hashchange')` listeners (`_lumen_fire_hashchange`, using the existing `HashChangeEvent` class). Setting the hash to its current value is a no-op (no event, no entry). 8 unit tests (`location_hash_setter_*`). Remaining P3-navapi work: fragment-only routing through `location.href=`/link clicks, multi-step `history.go` unification, and the Navigation API wiring.
- **WebCodecs graceful degradation — superseded 2026-10-14 (COMPAT-API-01-WEBCODECS):** the four codec classes are no longer declared (`typeof VideoDecoder === 'undefined'`), so the text below describes the removed state; only the data types (`VideoFrame`, `AudioData`, `Encoded*Chunk`, `VideoColorSpace`) remain, they are used by `media_devices.rs`/`screen_capture.rs`. Earlier: (`web_codecs.rs`, U-4 stage 2). 2026-06-18. `VideoEncoder`/`VideoDecoder`/`AudioEncoder`/`AudioDecoder` `configure()` no longer throw synchronously (which white-screened SPAs not wrapping it in try/catch) — they transition to `configured` and report unsupported codecs through the spec async error callback. Added the missing `InvalidStateError` class. `isConfigSupported()` still resolves `false` for feature detection.
- **Storage Buckets API** (`storage_buckets.rs`, P3-storagebuckets). 2026-06-26. Pure ES5 JS shim (`init_storage_buckets`), installed after the DOM so `Promise`/`navigator`/`DOMException` exist. `navigator.storageBuckets` is a `StorageBucketManager` with `open(name, options?)` (validates the name as `^[a-z0-9][a-z0-9_-]*$`, length 1..=64; rejects with `TypeError`; dedupes by name), `keys()` (sorted), `delete(name)`. Each `StorageBucket` carries a read-only `name` and the async surface `persisted()`/`persist()`/`estimate()` (`{usage:0, quota}`)/`durability()`/`setExpires(ms)`/`expires()`/`getDirectory()` (delegates to `navigator.storage.getDirectory` OPFS when present, else rejects `InvalidStateError`), plus `indexedDB`/`caches` accessors returning the global instances. Phase 0: buckets live in memory for the JS-context lifetime; quota/persistence advisory. 8 unit tests (`storage_buckets::tests::*`).

- **Web Crypto SubtleCrypto — slice 2: AES-CBC/CTR + PBKDF2 + HKDF** (`crates/js/src/subtle_crypto.rs`, P3-webcrypto, P1 2026-07-08).
  - **AES-CBC** (`cbc` crate, PKCS7 padding): `generateKey` (128/256-bit), `importKey` (raw + JWK), `exportKey` (raw + JWK), `encrypt`, `decrypt`. JWK `alg` = `A128CBC`/`A256CBC`.
  - **AES-CTR** (`ctr` crate, Ctr128BE): `generateKey` (128/256-bit), `importKey` (raw + JWK), `exportKey` (raw + JWK), `encrypt`/`decrypt` (symmetric — same operation). Supports `length` bits 1–128 for the counter portion; `length=128` = full block counter increment.
  - **PBKDF2** (RFC 2898 §5.2, manual HMAC over existing `hmac`+`sha2` — no new dep): `importKey` (raw password, always non-extractable), `deriveBits`, `deriveKey`. Supports SHA-256/384/512 PRF, arbitrary iteration count and output length.
  - **HKDF** (RFC 5869 extract+expand, manual): `importKey` (raw IKM, non-extractable), `deriveBits`, `deriveKey`. Supports SHA-256/384/512, optional salt (defaults to zero block), info binding.
  - JS shim updated: `subtle.encrypt`/`decrypt` dispatch by `algorithm.name` (AES-GCM/AES-CBC/AES-CTR); `deriveBits` and `deriveKey` replaced stubs with real calls to `_lumen_subtle_derive_bits`.
  - 4 new native bindings: `_lumen_subtle_aes_cbc_encrypt`, `_lumen_subtle_aes_cbc_decrypt`, `_lumen_subtle_aes_ctr_crypt`, `_lumen_subtle_derive_bits`.
  - 19 new Rust unit tests + 3 new JS-level tests (AES-CBC round-trip, PBKDF2 `deriveBits`, HKDF→AES-GCM round-trip). RFC known-vector tests: PBKDF2-HMAC-SHA256 (RFC 6070 §2), HKDF-SHA256 (RFC 5869 A.1).
  - New deps: `aes = "0.8"` (explicit pin, already transitive via `aes-gcm`), `cbc = "0.1"`, `ctr = "0.9"`. All RustCrypto family, permanent.
  - **Previously shipped (slice 1):** SHA-*/`digest`, HMAC-SHA256/384/512 (sign/verify), ECDSA-P256 (sign/verify), AES-GCM (encrypt/decrypt). **Remaining:** RSA-OAEP, RSA-PSS, RSASSA-PKCS1-v1_5, ECDH.

- **Web Crypto SubtleCrypto — slice 3: RSA-OAEP / RSA-PSS / RSASSA-PKCS1-v1_5 / ECDH P-256** (`crates/js/src/subtle_crypto.rs`, P3-webcrypto, P1 2026-07-13). Task complete.
  - **RSA-OAEP** (`rsa::Oaep`): `generateKey` (default 2048-bit, configurable `modulusLength`), `importKey` (spki/pkcs8/jwk), `exportKey` (spki/pkcs8/jwk), `encrypt`, `decrypt`. SHA-256/384/512. Optional `label`.
  - **RSA-PSS** (`rsa::pss`): `generateKey`, `importKey`/`exportKey` (spki/pkcs8/jwk), `sign`, `verify`. `saltLength` from alg params. SHA-256/384/512.
  - **RSASSA-PKCS1-v1_5** (`rsa::pkcs1v15`): `generateKey`, `importKey`/`exportKey` (spki/pkcs8/jwk), `sign` (deterministic), `verify`. SHA-256/384/512.
  - **ECDH P-256** (`p256::ecdh::diffie_hellman`): `generateKey`, `importKey` (raw/spki/pkcs8/jwk), `exportKey` (raw/spki/pkcs8/jwk), `deriveBits`/`deriveKey` — returns 32-byte X coordinate of shared point.
  - JS shim: `encrypt`/`decrypt` dispatch adds RSA-OAEP via `_lumen_subtle_rsa_oaep_encrypt/decrypt`; `deriveBits` dispatch adds ECDH via `publicKeyId` in JSON (peer public key by registry id).
  - 2 new native bindings: `_lumen_subtle_rsa_oaep_encrypt`, `_lumen_subtle_rsa_oaep_decrypt`.
  - 11 new Rust unit tests; 40/40 total subtle_crypto tests pass.
  - New deps: `rsa = { version = "0.9", features = ["sha2"] }` (permanent, same crate as lumen-network), `rand_core = { version = "0.6", features = ["getrandom"] }` (companion to rsa, OsRng), `p256` updated: +`ecdh` feature.

- **DOM node-wrapper interning fix** (BUG-291, [P2] P2-wpt, 2026-07-17). `_lumen_make_element(nid)`
  (`crates/js/src/dom.rs`) minted a brand-new JS wrapper object on every call, so repeated access to
  the same underlying node (`.lastChild`/`.firstChild`/`.parentElement`/`.children`/etc.) returned a
  *different* object each time — broke `===` node identity (`tbody.lastChild === tr` was `false`) and
  silently dropped expando properties set between accesses. This is what made `testharness.js`'s
  built-in results renderer (`Output.show_results`) throw `TypeError: Cannot read properties of null
  (reading 'appendChild')` on `tbody.lastChild.lastChild.appendChild(...)`, aborting
  `notify_complete()` before `testharnessreport.js`'s own completion callback ran. Fix: new per-nid
  cache `_lumen_node_wrappers` (same pattern as the existing `_validity_msg`/`_canvas2d_ctxs` maps) —
  `_lumen_make_element` now returns the interned wrapper for a previously-wrapped `nid` instead of
  building a fresh one. Safe for the life of one JS context: the DOM arena
  (`crates/engine/dom/src/lib.rs`) allocates node ids append-only with no free-list reuse, and the
  whole shim is re-evaluated fresh on every navigation/bfcache thaw. Shared `WEB_API_SHIM`, fixes both
  engines. Regression test: `dom::tests::repeated_node_access_returns_identical_wrapper`. `tests/wpt/run_smoke.py`
  still doesn't reach a real PASS — a separate, unrelated blocker (a `script.evaluate`-install race, not a
  DOM/JS gap — see [BUG-296](../bugs/BUG-296-FIXED.md)'s "Остаток"; the stale-session mechanism BUG-296
  itself diagnosed is fixed).

- **Compression Streams — error signalling** (`crates/js/src/dom.rs`, WHATWG Compression Streams). 2026-07-18.
  **Superseded 2026-08-25 by [BUG-846](../bugs/BUG-846-FIXED.md)** — the buffer-then-flush model
  described below, the `_lumen_compress_bytes`/`_lumen_decompress_bytes` natives and
  `dom.rs::_decompress_status_prefixed` are all gone; the status-prefix idea survives, widened to
  three states. Kept for the history of why the prefix exists at all.
  - `CompressionStream`/`DecompressionStream` were already functional for the three spec formats
    (`deflate-raw`/`deflate`/`gzip`, buffer-then-flush over `TransformStream`, native `flate2`
    bindings `_lumen_compress_bytes`/`_lumen_decompress_bytes`). Gap: `_lumen_decompress_bytes`
    swallowed decode errors (`.ok()`) and returned an empty `Vec`, so a corrupt/truncated stream
    closed silently with no output instead of erroring the readable side (spec violation).
  - Fix: the two per-engine `_lumen_decompress_bytes` natives now both delegate to one shared
    `crate::dom::_decompress_status_prefixed(data, format)` that returns a **status-prefixed** byte
    array — `out[0]==1` → success (`out[1..]` are the inflated bytes, possibly empty for a valid
    stream that decompresses to nothing), `out[0]==0` → decode error (corrupt/truncated/unknown
    format). The shared `WEB_API_SHIM` `DecompressionStream.flush` calls `controller.error(TypeError)`
    on status `0`, so `reader.read()` rejects. A status prefix (rather than throwing across the FFI
    boundary, which the `reg!` macros don't uniformly support) keeps the fix engine-agnostic and lets
    a genuine empty result stay distinct from an error.
  - `brotli` is intentionally **not** implemented — it is not part of the WHATWG Compression Streams
    spec (only `deflate-raw`/`deflate`/`gzip`; `zstd` is a newer, not-yet-universal addition).
  - Tests (`dom.rs` mod tests): the pre-existing round-trip tests still pass through the stripped
    prefix; new `decompression_stream_corrupt_input_errors_stream` (bad gzip bytes → `reader.read()`
    rejects, does not resolve) and `decompression_stream_multi_chunk_matches_single_chunk`
    (split-write body decodes identically to a single chunk).

- **BUG-341 S7 (part 1): `v8_runtime::DomTouched`** — page-side DOM-mutation tracker, V8-only,
  mirroring `lumen_chrome::bind_model_tracked` (BUG-341 S6). `V8JsRuntime::take_dom_touched()`
  drains `{ nodes: HashSet<NodeId>, unattributed: bool }` since the last call. Instruments the 9
  native mutation primitives whose selector-relevant effect is precisely attributable —
  `_lumen_set_attr`/`_lumen_remove_attr` (only when the value actually changed),
  `_lumen_append_child`/`_lumen_remove_child`/`_lumen_insert_before` (record the parent),
  `_lumen_set_text_content`/`_lumen_set_inner_html` (record the node itself — a text/childList
  change can flip `:empty`), and the CSS Typed OM `_lumen_set_style_property`/
  `_lumen_delete_style_property` (bypass `_lumen_set_attr`, needed their own change-detection).
  `classList`/`className`/inline `style.color = …` in the JS shim all route through
  `_lumen_set_attr` already, so no shim changes were needed for those. The other 13
  `dom_dirty`-setting natives — Shadow DOM attach, Selection/Range get-set-clear,
  contenteditable key-handler bindings, `execCommand`'s mutating branches — set
  `unattributed: true` (their effect isn't attributable to a simple node set; the caller must
  fall back to a full cascade for the cycle). 12 unit tests (`v8_runtime.rs`,
  `take_dom_touched_*`), all green.
  **BUG-341 S7 (part 2): wired into the page pipeline.** `Lumen::try_relayout_raf_incremental`
  (`crates/shell/src/main.rs`) drains `take_dom_touched()` and, when attributed and a matching
  cascade cache (`Lumen::page_prev_cascade_styles`) exists, takes the restyle-aware
  `layout_mutation_incremental_restyle` path — same shape as chrome's S6 wiring — falling back to
  the plain graft-only `layout_mutation_incremental` otherwise (still correct, just without the
  cascade-skip win). New differential test
  (`v8_runtime::tests::dom_touched_drives_incremental_restyle_matching_full_cascade`) drives a real
  V8 `classList.add` mutation end-to-end and asserts the result matches a fresh full-cascade
  recompute. The engine-thread relayout job is not wired (see BUG-341 "S7 (part 2)" for why —
  crossing the thread boundary with a `CounterMap`/dirty-roots is a separate design question).

- **Focus API (HTML LS §6.6, BUG-381, 2026-07-29).** `HTMLElement.prototype.focus(options)`/`blur()`,
  `document.activeElement`/`hasFocus()`, `window.focus()`/`blur()`, `tabIndex`/`autofocus` IDL
  reflection, focusability per §6.6.1, and the `[autofocus]` flush at `readyState = 'interactive'`.
  Both directions (page-initiated `focus()` and shell-reported focus change) funnel through the single
  `_lumen_focus_update` entry point, which is idempotent — that is what lets the shell echo a focus the
  page just requested without dispatching the event sequence twice. Page-side state moves
  **synchronously** (`document.activeElement` must be current on the next statement) while the shell is
  told through the pre-existing `_lumen_request_focus`/`_lumen_request_blur` queue and applies it on its
  next pump.
- **`document.designMode` (HTML LS §6.6.3, BUG-353, 2026-08-09).** `'on'`/`'off'`, backed by a
  `design_mode: bool` field on `lumen_dom::Document` (`#[serde(default)]`, survives tab
  hibernation) rather than any per-element attribute. `find_editing_host` (`crates/engine/dom/src/lib.rs`
  — the single ancestor-walk both `_lumen_is_contenteditable` and the shell's contenteditable-key
  routing go through) falls back to `doc.body()` when the walk finds no explicit `contenteditable`
  and design mode is on; an explicit `contenteditable` closer to the node still wins, since the
  fallback only runs after the walk exhausts. Setter is spec-correct: a value that is neither `'on'`
  nor `'off'` (case-insensitively) is a no-op, not a silent reset to `'off'`.
- **IDL attribute reflection, form-control collections and activation (HTML LS §2.6.1/§4.10, BUG-383,
  2026-07-29).** Reflection is one declarative table `{idl, content-attr, kind, default}` plus one
  generic accessor pair per kind (`string`/`bool`/`long`/`ulong`/`url`/`enum`), installed by
  `_lumen_install_reflection` onto the **interface prototypes** — adding an attribute is a table row,
  and the properties cost nothing per element. `url`-kind getters resolve through
  `_lumen_document_base_url()` (first `<base href>` resolved against the page URL, else the page URL)
  over the pre-existing `_url_resolve`. Non-reflection half: `HTMLFormControlsCollection` /
  `HTMLOptionsCollection` over `_lumen_make_nid_collection` (extracted from
  `_lumen_make_html_collection`), the `form`/`labels`/`label.control` association graph,
  `select`/`option` APIs, the text-selection API, and `HTMLElement.prototype.click()` with the full
  activation sequence. `form.reset()` runs entirely in the document; `form.submit()`/`requestSubmit()`
  queue `NavigateRequest::SubmitForm`, which the shell answers with `Lumen::run_form_submission` — the
  same code path a real submit-button press takes.
- **`dispatchEvent` runs activation behavior for script-synthesised clicks (BUG-439, 2026-07-30).**
  `HTMLElement.prototype.click()` already ran `_lumen_run_activation_behavior` after its internal
  dispatch (BUG-383), but `el.dispatchEvent(new MouseEvent('click', ...))` did not — that call lands on
  the per-element `dispatchEvent` closure inside `_lumen_make_element` (`_lumen_dispatch(nid, evt)`,
  *not* `_lumen_dispatch_rich`, which only serves shell-originated mouse/key dispatch), and it had no
  activation step at all. Fixed by calling `_lumen_run_activation_behavior(nid, this)` there too, gated
  on `!evt.defaultPrevented && evt.isTrusted === false && evt.type === 'click'` — covers submit/reset
  buttons, `<a href>`/`<area>`, checkbox/radio, `<summary>`, `<label>` in one place since they all share
  that same function.
- **Activation runs on the activation target, not on the clicked node ([BUG-837](../bugs/BUG-837-FIXED.md),
  2026-08-25).** Both call sites added by BUG-383/BUG-439 above handed `_lumen_run_activation_behavior`
  the node the click was aimed at, and that function keys on its tag — so `<span>` (no row in the table)
  meant a dispatched event and nothing else, which is the whole `<label><span></span></label>`,
  `<a><img></a>`, `<button><svg></svg></button>` family. `_lumen_activation_target(nid)` walks the
  ancestor chain (= the event path) to the first node with a behaviour; the pre-click flip and its undo
  moved onto it as well, because DOM §2.9 computes the target *before* dispatch and the halves of one
  sequence cannot sit on different nodes. `_LUMEN_ACTIVATION_BARRIER_TAGS`
  (`SELECT`/`TEXTAREA`/`IFRAME`/`EMBED`/`OBJECT`) stops the walk — HTML LS §4.10.20 requires a `<label>`
  to do nothing for events targeted at interactive-content descendants — and the `disabled` guard moved
  from `click()` into the behaviour, since the target may now be an ancestor of the checked node. The
  re-entrancy guard `_lumen_click_in_progress` stays keyed by the *clicked* nid, which keeps
  label → control → label finite. The native mouse-click path is a separate implementation of the same
  algorithm (`forms::classify_click`, see `subsystems/shell.md`).
- **Live node wrapper matches WebIDL on `localName`/`prefix`, namespace-aware `tagName`, a hidden
  `__nid__` handle and `HTMLUnknownElement` ([BUG-367](../bugs/BUG-367-FIXED.md) points 1/2/3/5,
  [P3] 2026-08-10).** Four independent WebIDL gaps in `_lumen_build_element`, the one factory behind
  every live wrapper. Points 1-2 shared a root in the **native** layer: `_lumen_get_tag_name` returned
  `name.local.to_ascii_uppercase()` and was the only route from the arena to JS, so the un-folded local
  name simply never crossed the boundary — `localName` could not be derived in the shim
  (`tagName.toLowerCase()` would mangle `<linearGradient>`) and `tagName` had nothing to un-upper-case.
  The upper-cased form is still needed *inside* the shim (it keys `_lumen_html_tag_prototypes` and ~50
  `=== 'IMG'`-style tag comparisons), so the two roles were split rather than swapped: a new
  `_lumen_get_local_name(nid) -> Option<String>` native returns `name.local` verbatim (`None` for
  non-elements), `_lumen_get_tag_name` is untouched, and a shim helper `_lumen_qualified_tag_name`
  upper-cases only when `namespaceURI === 'http://www.w3.org/1999/xhtml'` and now feeds both `tagName`
  and `nodeName`. `localName`/`prefix` are getters on the wrapper (`prefix` always `null` — present and
  null, which is what `'prefix' in el` detects — Lumen parses no prefixes). `__nid__` is re-declared
  after the literal as non-enumerable/non-writable/non-configurable, which both un-fingerprints every
  node (`Object.keys(el)[0]` used to be `__nid__`) and closes a real mutation-redirect: the shim
  resolves tree mutations through `child.__nid__`, so `a.__nid__ = b.__nid__` from page script made
  `dest.appendChild(a)` move `b`. `_LUMEN_KNOWN_HTML_TAGS` splits known tags (→ `HTMLElement`) from
  unrecognized ones (→ `HTMLUnknownElement`, HTML LS §3.1.3), with hyphenated names (valid custom
  element names) staying `HTMLElement` per spec. Point 4 of the report — moving the wrapper's ~220 own
  members onto the prototypes — is a rewrite of the factory and is tracked separately as
  [BUG-747](../bugs/BUG-747-FIXED.md). 4 unit tests; `create_document_builds_xml_document` was corrected
  on the merits (it asserted `documentElement.tagName === 'SVG'`, encoding the very defect removed).

- **Named access on Window (HTML LS §7.3.3, [BUG-384](../bugs/BUG-384-FIXED.md), 2026-08-10).** An
  element with an `id` — and `img`/`form`/`iframe`/`embed`/`object` with a `name` — is reachable as
  `window.x`, as the bare identifier `x`, and answers `true` to `'x' in window`. The property used to
  not exist at all, so the `<div id=app>` + bare `app` idiom threw `ReferenceError` on the first line
  and took the whole script with it. Implemented as a V8 named-property interceptor on the **global
  object template** (`v8_runtime.rs::window_named_properties_template`, wired through
  `v8::ContextOptions { global_template }` in `v8_thread_main`) — deliberately not a line in
  `WEB_API_SHIM`, because the shim cannot see a name that fails to resolve. `PropertyHandlerFlags::
  NON_MASKING` is what buys the spec's resolution order for free: V8 consults the interceptor **only**
  for names that resolve nowhere else, so own `Window` properties and page `var`/`function`
  declarations keep winning with no bookkeeping on our side. Non-obvious details for anyone touching
  this: the interceptor is installed at context creation, long before a document exists, and the
  document is published into a **thread-local** by every `install_dom` (so it follows navigation and
  is simply inert in worker isolates); the lookup takes the document through `lock_document_bounded`
  rather than `lock`, because the interceptor fires on *any* global-name miss including one made by
  JS that a native called while holding the document lock (a blocking take would deadlock the JS
  thread against itself) — a bare `try_lock` is **not** enough either, since the window `load` event
  is dispatched through the engine thread and therefore races the UI thread's own pass over the
  document, which is the whole of [BUG-794](../bugs/BUG-794-FIXED.md): every named element in a
  `load` handler was a `ReferenceError` while the same names worked in `DOMContentLoaded`, rAF and
  timers, so the take now waits out a bounded 20 ms before declining; and the returned value is
  built by calling the shim's own `_lumen_make_element`, so
  `window.probe === document.getElementById('probe')` holds by identity. Measured cost (A/B on one
  build): reads of an *existing* global are unchanged — the interceptor does not deoptimize global
  variable access — while an unresolved name costs ~0.75 µs vs ~0.02 µs on an 8-node document, an
  O(n) tree walk per miss. Spec simplifications: several matches yield the first in tree order rather
  than an `HTMLCollection`, a matching `iframe` yields the element rather than its `contentWindow`.
- **`window.isSecureContext` is computed once, from the URL the runtime was installed with
  (BUG-399, 2026-08-11).** `_lumen_url_is_potentially_trustworthy` implements Secure Contexts
  §3.1/§3.2 next to `_lumen_loc_parts`. Two non-obvious constraints shape it. **(1) Read the scheme
  off `href`, never off `parts.protocol`.** `_lumen_parse_url` splits on the first `://`, so it
  reports `blob:https://h/id` as protocol `blob:https:` and a `data:` URL whose payload contains
  `://` as something arbitrary — any scheme test written against `protocol` is wrong for exactly
  the two schemes (`blob:`, `data:`) the spec singles out. The URL Standard's scheme is everything
  before the first colon, and that is what the predicate uses. **(2) Snapshot the value, don't
  re-read it per access.** The flag belongs to the environment settings object and is fixed when
  the document is created (HTML LS §8.1.5.1) — which is exactly the granularity of `install_dom`.
  Until [BUG-829](../bugs/BUG-829-FIXED.md) a live read was also actively wrong: same-document
  `history.pushState(s, '', '/x')` stored that raw *relative* string in `_lumen_loc_parts` (see
  `_lumen_location_update`), which would have flipped an https page to insecure. That string is a
  resolved same-origin URL now, so the snapshot rests on the spec rule alone rather than on working
  around a defect. The snapshot lives in a closure rather than a `_lumen_…` global, since
  `seal_internal_globals_v8` leaves engine state writable. `WorkerGlobalScope` has no such property
  at all ([BUG-766](../bugs/BUG-766-FIXED.md)).
- **`[SecureContext]`-gated surfaces are absent, not throwing, on an insecure origin (BUG-765,
  2026-09-07).** `_lumen_secure_context` (`web_api_shim_mid_b.js`, computed once from the same
  `_lumen_url_is_potentially_trustworthy`, and reused by `isSecureContext`'s own getter rather than
  recomputed) gates `navigator.serviceWorker`/`clipboard`/`wakeLock`, `window.crypto.subtle`/
  `CryptoKey` (not the whole `Crypto` — `getRandomValues`/`randomUUID` aren't marked), and the whole
  Generic Sensor family (one early `return` before any class is declared). `undefined` reads as
  "secure" — a standalone module unit test that installs a shim without `WEB_API_SHIM` never sets
  the variable, so it must not silently hide the surface the test exists to check. `navigator.geolocation`
  is the exception: the interface itself isn't `[SecureContext]`, only the success path is — both entry
  points always reject `PERMISSION_DENIED` on an insecure origin regardless of the configured fake
  coordinates (`geolocation.rs`).

- **`HTMLElement.innerText`/`outerText` — setters (BUG-413 slice 1, [P3] 2026-08-21).**
  Neither property existed at all — not on the wrapper, not on a prototype — so `el.innerText = s`
  quietly minted an expando and the caller died on the *next* statement (WPT's own helper reads
  `offsetWidth`/`firstChild` off the result, which is why 169 subtests of
  `html/dom/elements/the-innertext-and-outertext-properties/` failed on a line that never mentions
  `innerText`). Both setters live in the live-wrapper factory (`_lumen_build_element`, JS shim)
  next to `textContent`, and share one helper, `_lumen_rendered_text_nids` — HTML LS §3.2.7's
  «rendered text fragment» literally: a run of non-break code points becomes a Text node, each
  line break becomes a `<br>`, a `\r\n` pair counts as **one** break while `\n\n`/`\r\r` count as
  two, and a leading or trailing break yields a lone `<br>`. Three details worth keeping in mind
  when the getter (slice 2) lands on top:
  - **The white-space caveat in the bug report is not in the spec.** The rendered-text-fragment
    algorithm is unconditional; there is no `white-space: pre*` branch that would emit Text nodes
    instead of `<br>`s. Only the *getter* depends on layout.
  - **`outerText`'s merge is deliberately narrower than `normalize()`.** The spec merges exactly
    the two Text nodes that used to touch the replaced element (steps 7–8), so
    `A|B|<span>|D|E` becomes `A|BReplacedD|E`, not one node — `_lumen_merge_with_next_text` folds
    a single next sibling and nothing else. Assigning `''` still inserts one empty Text node
    (step 5), which is what makes the two neighbours end up merged with the element gone.
  - **Absence outside the HTML namespace is emulated, not inherited.** Both are `HTMLElement`
    members, but the shim builds one wrapper shape for every element, so the accessor is present
    on an SVG/MathML wrapper too; `_lumen_assign_as_expando` redefines it as a plain data property
    on assignment, which is what a write to a missing property does. The namespace check reads
    `namespaceURI`, so it is correct for `createElementNS` and wrong for markup-parsed foreign
    content — the parser has no foreign-content mode ([BUG-685](../bugs/BUG-685-OPEN.md)).
- **`HTMLElement.innerText`/`outerText` — getters (BUG-413 slice 2, [P3] 2026-08-22).**
  Both properties now read `_lumen_rendered_text` — the spec gives `outerText` no getter of its
  own, only the same steps — implementing HTML LS §3.2.7's collection steps and the getter's own
  post-processing. The part worth remembering is **what the getter is allowed to believe about the
  layout bridge**, because the plan the bug filed for this slice was wrong and cost one attempt:
  - **An inline element appears in NEITHER snapshot.** It owns no `LayoutBox` — its content is
    flattened into the enclosing block's `InlineRun` segments — so `_lumen_get_bounding_rect` and
    `_lumen_get_computed_style` both answer nothing for `<b>`/`<span>`, exactly as they do for
    `display: none`. Taking «is it being rendered» from the rect the way `offsetWidth` does
    therefore drops every inline subtree: `<p>hello <b>world</b></p>` read back as `"hello"`.
    Measured on a real `InProcessSession` layout, guarded by
    `crates/driver/tests/cases/inner_text_getter.rs::inline_element_has_no_snapshot_entry_but_its_text_node_does`.
  - **The style that governs inline text lives on the text node.** `collect_computed_styles` was
    extended to publish an entry per `InlineSegment::source_node` carrying
    `lumen_layout::INLINE_SEGMENT_PROPERTIES` (`visibility`/`white-space`/`text-transform`), so a
    `text-transform` or `visibility` set on a `<span>` is visible even though the `<span>` is not.
    Every style lookup in the getter is made against the text node, never against its parent.
  - **Presence of an entry is the rendered test.** `display: none` yields neither box nor segment,
    so an absent entry means «not laid out» — and an entry-less *element* is treated as a
    transparent inline wrapper (recurse through, contribute nothing), which is also what makes a
    `display: none` block contribute no line break. `<br>` is the one exception handled by tag
    name before that rule, since it owns no box under any style.
  What it does not do: soft wraps contribute no line feed (the bridge carries no per-line text),
  `<select>`/`<optgroup>`/`<option>` get none of step 3's synthetic boxes, and a hidden `<br>`
  still emits its feed. A node with no entry at all answers `textContent`, per step 1 —
  detached elements, and anything read from a parser-time script
  ([BUG-443](../bugs/BUG-443-FIXED.md)).

- **`<track>` loading and `load`/`error` ([BUG-775](../bugs/BUG-775-FIXED.md), 2026-08-24).**
  HTML LS §4.8.11.1 «start the track processing model» now runs on the JS side
  (`video_bindings.rs`, `VIDEO_SHIM`). It had to: the shell's
  `tracks::load_video_tracks` walks the **parsed** document once per navigation, so a
  `<track>` minted with `createElement` — the shape every WebVTT test and every custom
  subtitle player uses — was never fetched at all, and even a parser-written one had no
  JS-visible «ready» signal. Element tracking reuses `dom.rs`'s
  `_lumen_resource_track`/`_lumen_resource_try_prepare` (the BUG-571/703 machinery for
  `<script>`/`<link>`) with a **different** start condition: §4.8.11.1 step 3 gates on the
  parent being a media element and says nothing about being in a document, so the
  `_lumen_resource_is_connected` check the other two use would have excluded half of WPT's
  own tests. The parser stays single-sourced: the new `__lumen_vtt_parse` native runs the
  same `lumen_dom::vtt::parse_vtt` the shell does and answers `{ok, cues}`, where a parse
  error is `ok: false` (→ `error`) and a valid file with no cues is `ok: true` (→ `load`).
  `blob:lumen/` and `data:` are read locally from the raw attribute, before base
  resolution — `fetch()` has no branch for either. Also added: `HTMLTrackElement.track`
  (created on first read and reused by the load, so a TextTrack handed out early is never
  silently replaced), `.readyState`, and the `NONE`/`LOADING`/`LOADED`/`ERROR` constants,
  all on the prototype. Two deliberate deviations, both towards firing the event: the load
  is not gated on the text-track mode (there is no mode-change re-trigger, so gating means
  a page without `default` hangs forever), and cues loaded here do not reach the shell's
  overlay store. 9 tests in `video_bindings::tests_v8::track_loading`. Live A/B of the
  `webvtt` category: subtests 2/178 → 31/178, wall clock 8:46 → 0:58.

- **The same model for a `<track>` the PARSER wrote ([BUG-804](../bugs/BUG-804-FIXED.md)
  slice 4, 2026-08-25).** `_lumen_track_elements_scan` walks
  `getElementsByTagName('track')` from `_lumen_apply_ready_state('interactive')`, beside
  the `<link>`-hint / empty-`src` / `<style>` passes, and calls the same
  `startTrackLoad`; a track the insertion hook already holds or has already started is
  skipped, and one with no media parent is handed to `_lumen_resource_track` so a later
  re-parenting still starts it. **The ownership question BUG-804 left open is answered
  here in favour of the JS list**, and not on taste: `PageTracks` is keyed by the
  `<video>` and `TrackInfo` carries no `NodeId`, so the shell's snapshot can never make
  `trackElement.track` the same object as `video.textTracks[i]` — which is exactly what
  the nine hung `track-webvtt-*` tests read inside the handler they were waiting for.
  Painting does not move: the shell keeps its own walk and its own cue store, at the cost
  of the file being fetched twice under a `<video>`. Three neighbours the report did not
  name and the fix had to carry: `<audio>` is a media element too (§4.8.11.1 step 3) and
  the shell's `collect_video_tracks` never looked at one, so such a track was not merely
  silent but never fetched; `textTracks` existed only as an own property
  `patchVideoElement` puts on each `<video>` wrapper, so an `<audio>` had none at all —
  it now also sits on `HTMLMediaElement.prototype`, where the `<video>` own property still
  shadows it; and the list stopped being in tree order once a second entry point existed,
  because the markup pass runs *after* the document's scripts, so `startTrackLoad` now
  computes the insertion index from the media element's children instead of appending.
  A fifth defect only the whole-category run could show, and the largest: `textTracks`
  was built lazily out of `_lumen_track_media_lists`, which a track joined when its
  **load started** — i.e. on the `interactive` pass, after the document's scripts. So
  `for (var i = 0; i < video.textTracks.length; i++) trackElements[i].onload = …`, how
  `track-webvtt-utf8`/`-timings-hour`/`-header-comment` arm themselves, armed **no**
  handler and those three hung no matter how correctly the loads later reported. §4.8.11.1
  lists a text track when the track *element* is inserted, which for markup has already
  happened before this shim runs — hence `listMarkupTracks`, called at install time from
  the same loop that patches the parsed document's `<video>`s. 13 tests in `track_loading`
  (4 new, driven through `_lumen_apply_ready_state` so the wiring is covered too — an
  unreachable scan would look exactly like the bug). Category A/B: `track-element`
  83/143 → 104/143 harness OK, subtests 15/168 → 29/168, zero regressions.

- **The `HTMLMediaElement` state machine on `<video>` ([BUG-825](../bugs/BUG-825-FIXED.md),
  2026-08-25, `video_bindings.rs` `VIDEO_SHIM` + the `<source>` branch of
  `dom.rs::_lumen_resource_track`/`_lumen_resource_try_prepare`).** `<video>` had no
  *loading state at all*: `readyState` was the expression `_gifBacked ? 4 : (_src ? 0 : 4)`
  — HAVE_ENOUGH_DATA on an untouched element — and a non-GIF `src` synchronously dispatched
  a fabricated `loadedmetadata` + `canplay` pair for a file nothing had requested. HTML
  §4.8.11.5's media load and resource selection algorithms are implemented now, both
  branches: the `src`-attribute branch ends in the «dedicated media source failure steps»
  (a real `MediaError`, `MEDIA_ERR_SRC_NOT_SUPPORTED`), the `<source>` branch walks
  candidates, filtering on `type`/`media`, and fires `error` **at the `<source>` and not at
  the media element** — that split is what `resource-selection-candidate-*` asserts.
  `load()` re-enters the algorithm through `abort`/`emptied`.
  `networkState`/`currentSrc`/`error`/`playbackRate`/`defaultPlaybackRate`/`seeking`/
  `buffered`/`seekable`/`played`/`fastSeek` all exist now.
  **The load-bearing part of the shape:** every media event is *queued* as a task, never
  dispatched inline — `e.volume = 0.5; e.onvolumechange = …` is the order
  `event_volumechange.html` and much of WPT's media suite use, and a synchronous dispatch
  reaches nobody (the BUG-808 lesson, arrived at from the other side).
  `volumechange`/`ratechange` key on the *value* changing, so the setters carry equality
  guards; an out-of-range `volume` throws `IndexSizeError` instead of clamping.
  `HTMLMediaElement` and `MediaError` are defined here too — neither existed, so the
  `NETWORK_*`/`HAVE_*` constants had no interface to live on; the two media prototypes are
  re-linked with `Object.setPrototypeOf`, which only moves the [[Prototype]] and leaves
  every `_lumen_install_reflection` row an own property of them. Incidentally: the shim's
  own `controls`/`loop` accessors are gone — they kept the value in a closure and never
  wrote the content attribute, so `video.controls = true` was invisible to layout and
  paint — and `duration` with no resource is `NaN` rather than `Infinity`. Contract shifts:
  `play()` on a non-GIF resource rejects with `NotSupportedError`; `play()` with no
  resource at all still resolves, because a promise that never settles takes the rest of a
  `testharness.js` file with it (the BUG-823 shape). `<audio>` keeps its own older model in
  `audio_element.rs` and still dispatches synchronously. 11 tests in
  `video_bindings::tests_v8::media_element`.

- **WAAPI `Animation` is an `EventTarget`** (BUG-808, 2026-08-24, `dom.rs`
  `WEB_API_SHIM_TAIL_B`). `Animation.prototype = Object.create(EventTarget.prototype)`
  plus `EventTarget.call(this)` in the constructor; `cancel()`/`_onFinish()` route through
  one `_fire(type)` helper, so `dispatchEvent` reaches the listeners *and* the `on<type>`
  property from a single call site. The events are `AnimationPlaybackEvent`s and `cancel`
  carries `currentTime === null` (§4.4.1). Three constraints of this object that are easy
  to break and produce no error when broken:
  - **The prototype assignment must precede every `Object.defineProperty(Animation.prototype, …)`
    below it.** The accessors (`currentTime`/`startTime`/`playbackRate`/`playState`/`pending`)
    and every method are declared after the constructor, so a swap placed lower silently
    discards them.
  - **The events are queued as event-loop tasks, never dispatched inline.** Written straight
    into `_lumen_timers` with `nesting: 0` (the `_ro_schedule_initial` pattern) so the §8.6
    4 ms clamp does not apply; the event object is built at queueing time, so it carries the
    times of that moment. This is not spec pedantry — WPT's `EventWatcher` is armed *after*
    the triggering call, so an inline dispatch fails the subtest as «Not expecting event»
    (measured: −2 subtests in `scroll-animations` inline vs +1 as a task). Any unit test
    reading a handler's side effect must call `_lumen_tick_timers()` first.
  - **Anything added to `Animation.prototype` must be non-enumerable.**
    `web-animations/interfaces/Animation/style-change-events.html` builds one subtest per
    `Object.keys(Animation.prototype)` entry, so a plain assignment invents a failing subtest
    named after an engine internal. `constructor`/`_fire`/`_onRemove` therefore go through
    `Object.defineProperty`; the older `_scheduleRaf`/`_cancelRaf`/`_tick`/`_applyAtP`/
    `_clearStyles`/`_onFinish` are still enumerable and still generate such subtests
    (`Object.keys` on this prototype is empty in a real browser).

  Live A/B: `web-animations` 971/4189 → 974/4189 subtests, `scroll-animations`
  409/1956 → 410/1956, `css/css-animations` neutral. `remove` has no trigger yet
  (no automatic replacement, BUG-704) and `event.timelineTime` is `null` until the
  first rAF tick, since `_wa_current_time` only advances there.

- **Streams: a state transition now settles the promises waiting on it**
  ([BUG-823](../bugs/BUG-823-FIXED.md), [P1] 2026-08-25, `crates/js/src/dom.rs`,
  `WEB_API_SHIM_MID_B`). The shim used to change `_ws_state`/`_rs_state` and tell nobody:
  `writer.closed` was created and never settled, `controller.error()` reached only the read
  requests already standing, a promise returned from `start()` was dropped and the sink's
  `abort()` had no call site anywhere in the workspace.
  - `WritableStream` is now the spec's own machine (`writable`/`erroring`/`errored`/`closed` —
    there is deliberately **no** `closing` state; a pending close lives in
    `_ws_closeRequest`/`_ws_inFlightClose`, which is what lets an error arriving mid-close
    reject the right promise and lets a close that made it through outrank a pending error).
    The part that actually fixes the bug is the **registry**: `_ws_writeRequests`,
    `_ws_inFlightWrite`, `_ws_closeRequest`, `_ws_inFlightClose`, `_ws_pendingAbort`, plus the
    writer's `_readyD`/`_closedD` deferreds — `_ws_finish_erroring` walks all of them in spec
    order, so one error settles everything instead of only the promise it arrived on.
  - `_stream_deferred()` carries an explicit `state`, because the spec asks «is
    `writer.[[readyPromise]]` pending?» in several places and decides between rejecting it and
    replacing it with an already-rejected one.
  - `_stream_mark_handled()` is the spec's «set `[[PromiseIsHandled]]` to true». Not decoration:
    with BUG-716 wired, a `writer.closed` the engine rejects on the page's behalf would
    otherwise surface as a page-level `unhandledrejection` for a stream the page never asked
    about.
  - **The readable side stays eager on purpose.** `start()` runs synchronously and the first
    `pull()` follows in the same turn, because fetch reads its body back out of
    `_rs_ctrl._queue` before the page sees the response (BUG-703). Only a *thenable* `start()`
    defers. `_rs_pull_if_needed` adds the spec's demand check and `pulling`/`pullAgain`
    re-entrancy guard, and routes a throwing/rejecting `pull()` into `_rs_do_error`.
  - `TransformStream` is wired in both directions (a throw in `transform`/`flush` errors both
    halves; `readable.cancel()` errors the writable one). `terminate()` inside `flush()` — what
    `CompressionStream` does — is safe: the close is already in flight, so `FinishInFlightClose`
    still resolves it and clears the stored error.
  - **Contract shift to know:** the sink is no longer called in the same turn as
    `write()`/`close()` — §4.8.3 makes the controller wait for the promise wrapping `start()`.
    Two pre-existing unit tests asserted the old synchronous behaviour in a single `eval()` and
    were split in two; anything else reading a sink's side effect must cross a microtask
    checkpoint first.
  - 10 new tests in `dom.rs::tests::v8_whatwg_streams`, one per gap plus `pipeTo`, `cancel` and
    both directions of `TransformStream`. Live: all seven variants of
    `tests/wpt/verify_stream_scroll_message_gaps.py` print their expected markers.
    Out of scope: `tee()`/BYOB/async iteration ([BUG-824](../bugs/BUG-824-FIXED.md), closed
    the next day) and `DecompressionStream`'s buffer-then-flush model
    ([BUG-846](../bugs/BUG-846-FIXED.md)).

- **Streams: real `tee()`, byte streams, async iteration, and a stream as a body**
  ([BUG-824](../bugs/BUG-824-FIXED.md), [P1] 2026-08-25, `crates/js/src/dom.rs`,
  `WEB_API_SHIM`). Four surfaces a test could only *hang* on, because each was absent or
  silently substituted by something with different semantics.
  - **`tee()` (§3.2.6).** It used to snapshot the controller's queue into two independent
    stubs and close the source: the source reported `locked === false`, and everything it
    enqueued after the call went nowhere. Now the source is taken under one shared reader and
    stays `readable` + locked; both branches pull through a single `pullAlgorithm` guarded by
    `reading`/`readAgain`, so there is never a competing read. Cancelling one branch does not
    touch the source — it is cancelled only once **both** are, with the reasons aggregated as
    `[reason1, reason2]` (the «canceling both branches should aggregate the cancel reasons»
    subtest `readable-streams/tee.any.js` used to stop at).
  - **`Symbol.asyncIterator` / `values()` (§3.2.6).** A thin wrapper over `getReader()`;
    `return()` — i.e. leaving a `for await` by `break` — cancels the stream and releases the
    lock, without which the stream would stay locked for good.
  - **Byte streams (§3.8/§3.10/§3.11).** `ReadableByteStreamController`,
    `ReadableStreamBYOBReader` and `ReadableStreamBYOBRequest` are new; the constructor reads
    `type`/`autoAllocateChunkSize` and throws on an unknown `type`, `getReader({mode:'byob'})`
    throws on a non-byte stream. The BYOB reader keeps `_byobViews` parallel to
    `_readRequests` — its presence is also what marks the reader as BYOB for the controller —
    and both reader flavours share `closed`/`cancel`/`releaseLock` via
    `_rs_install_reader_common`. **Deliberate deviation:** the spec transfers (detaches) the
    caller's buffer and answers with a view over the transferred copy; this BYOB path reuses
    the same buffer instead, so a page holding the pre-read view still sees the bytes.
    **Note (2026-09-19, landing `P3-structclone`'s `transfer` option):** `ArrayBuffer.prototype.transfer()`
    *is* available in this V8 150.1.0 embed after all (used by `structuredClone`'s new
    `transfer` option, `web_api_shim_tail_b.js`) — the claim above that it isn't wired
    predates that discovery. Revisiting this BYOB deviation to use a real detach is
    separate follow-up work, not done here.
  - **A stream as a `Response`/`Request` body.** `extractBody` no longer substitutes an empty
    body for a `ReadableStream`: the given stream *is* the body's stream (`resp.body === rs`),
    `consume()` drains it through the new `_rs_drain_to_bytes`, and `clone()` tees it — the
    canonical reason to want a working `tee()` at all. Before this, `new Response(rs)
    .arrayBuffer()` resolved with zero bytes.
  - The fifth surface the bug listed — `TextDecoderStream` never closing its readable side —
    turned out to have been fixed as a side effect of BUG-823's writable-side rewrite (the
    sink's `close` now reaches `_ts_flush`, which closes the readable end). Re-measured
    before touching anything, and kept under a regression test.
  - 10 new tests in `dom.rs::tests::v8_whatwg_streams`. Live:
    `verify_stream_scroll_message_gaps.py` prints the expected markers for all four target
    variants with the three stream controls unmoved; `dump_golden.py` 12/12, so the change is
    display-list neutral.

- **Resource Timing L2 — entries, buffer and the observer's third argument
  ([BUG-839](../bugs/BUG-839-FIXED.md), 2026-08-25).** The report named one defect
  ("the producer function has no caller"); there were four, and three of them mean the
  entry has nowhere to go even once it exists.
  - **The loads split in two, and the halves live in different crates.** What the page
    starts itself records in the shim, where the call's real `performance.now()` is:
    one point (`_perf_rt_record_fetch`, called from `_lumen_fetch`) covers four initiator
    kinds at once, because since BUG-703/BUG-826 an external `<script src>`, a stylesheet
    `<link>` and the whole `rel=preload` family all load through `fetch()`. That is why
    `initiatorType` is a *parameter* (`init._lumenInitiatorType`) and not derived from the
    URL — otherwise a stylesheet would report itself as `fetch`. `XMLHttpRequest` is fixed
    separately in `xhr.rs`: it is its own `rt.eval`, so a change inside `WEB_API_SHIM`
    never reaches it (the BUG-780 lesson). The engine's own subresources are the shell's
    half — see [`network.md`](network.md) and [`shell.md`](shell.md).
  - **The §4.4 buffer did not exist.** `setResourceTimingBufferSize` was
    `function(_maxSize) {}` and `clearResourceTimings` never reset the count. Implemented
    whole: the limit (250), the secondary buffer, the pending flag, the
    `resourcetimingbufferfull` event and the spec's loop that copies the entries back in
    when the page makes room from inside the handler. Resetting the count in
    `clearResourceTimings` is not bookkeeping but half the operation — it is the *only*
    way a page can make that room. The event is queued into `_lumen_timers` with
    `nesting: 0` (the BUG-832 technique), never dispatched inline: the handler is assigned
    after the overflowing load at least as often as before it.
  - **`onresourcetimingbufferfull` was a plain expando**, so
    `'onresourcetimingbufferfull' in performance` answered `false` and every feature
    detection read the API as absent although assignment "worked". Now an accessor on
    `Performance.prototype`.
  - **The callback took two arguments.** Performance Timeline L2 §6.2.1 wants three;
    `options.droppedEntriesCount` therefore threw a `TypeError` *inside* the callback,
    which the surrounding catch then ate (BUG-840). `droppedEntriesCount` is present only
    while the observer's «requires dropped entries» flag is up — raised by **every**
    `observe()`, lowered by the first delivery that reports it — and counts `resource`
    only: that is the engine's one bounded buffer, and a non-zero number for an unbounded
    type would be a claim the page cannot check.
  - **Buffer and observer stream are separate sinks.** An entry the buffer refuses is
    still delivered to every subscriber: with `setResourceTimingBufferSize(0)` the callback
    runs and `getEntriesByType('resource')` stays empty, which is what the first subtest of
    `performance-timeline/droppedentriescount.any.js` asserts.
  - 10 new tests in `dom.rs`. Live: the three `po-*` variants of
    `verify_perf_idb_sse_gaps.py` print their expected markers, slice-27's
    `resource-timing` variant goes `rt-entries 0 → 3` (`fetch`, `xmlhttprequest`, `img`)
    with `onresourcetimingbufferfull` `false → true`, slice-25's `perf-resource` goes
    `rt-late resource 0 → 2`.
  - **Residual:** `EventSource` produces no entry (its long-lived connection bypasses both
    paths), a failed load produces none, and every per-phase milestone is collapsed onto
    `fetchStart`. (Observer delivery through a queued task — BUG-648, fixed 2026-09-26, next
    entry.)

- **CSS Font Loading API: `FontFace`/`document.fonts` (FONTLOAD-1, 2026-09-05,
  `crates/js/src/shim/web_api_shim_mid.js`).** Replaced the old ad hoc
  `_lumen_get_fonts()` (rebuilt a fresh plain object from native JSON on
  every `document.fonts` access — no identity, no `add`/`delete`/`has`) with
  a real `FontFace` constructor and a `document.fonts` singleton that is a
  genuine `setlike<FontFace>`. Three things worth knowing before touching it.
  **(1)** Identity is cached the same way `el.style`/`el.dataset` are —
  `_lumen_wrapper_slot(document, '__fonts__', _lumen_make_font_face_set)` —
  so the CSS-connected members are read from native exactly once, at first
  `document.fonts` access; there is no reactivity to a later `<style>`/CSSOM
  change (that needs the live-cascade foundation BUG-471/CSSOM-4 would add).
  **(2)** `loading`/`loadingdone`/`loadingerror` are driven by a module-level
  `WeakMap<FontFace, FontFaceSet[]>` (`_lumen_font_face_owners`) populated by
  `FontFaceSet.add()`, not by the set polling its members — `FontFace.load()`
  calls `_lumen_font_face_load_start`/`_load_end`, which look the face up in
  the map and notify every owning set. A `FontFace` never added to a set
  loads silently, same as the spec. **(3)** `document.fonts.ready`/`.status`
  (the SET's aggregate) **since FONTLOAD-5** (2026-09-05) also count a
  CSS-declared `url()` face's native fetch — `crates/shell/src/page_pipeline.rs`
  marks such a face `Loading` (not the constructor's `Unloaded` default) at
  population time, so its very first JS snapshot
  (`_lumen_make_font_face_set`) sees `Loading` and seeds `_pending` for it
  via a dedicated `_cssFetchPending` flag; each such face is registered into
  `_lumen_font_face_owners` at construction too (previously only
  `FontFaceSet.add()` did that, so a CSS-connected face had no owner to
  notify at all). `_cssFetchPending` is deliberately **not** `_status` —
  `FontFace.load()` still gates its own independent fetch on `_status`
  alone, so calling `.load()` on a CSS-connected face mid-fetch still gets
  its own real fetch+promise instead of one tied to the native background
  fetch (fire-and-forget, drops silently on failure, `page_load.rs`) — tying
  `.load()` to that promise turned `fontfaceset-load-css-connected.html`
  from a WPT `FAIL` into a `TIMEOUT` during this slice's own measurement,
  which is how the two got split apart. `_lumen_notify_css_font_loaded`
  pairs off `_cssFetchPending` independently of whether a racing script
  `.load()` already resolved `_status` to `'loaded'` on its own — otherwise
  a race between the two would leave `_pending` permanently incremented.
  Before this slice, every `document.fonts.ready.then(...)` layout gate
  throughout css-fonts/css-sizing/css-ruby relied on staying
  script-driven-only instead — that constraint is gone; a rule with neither
  a resolvable `local()` nor any `url()` source at all still stays
  `Unloaded` (nothing will ever load it, so counting it would hang `ready`
  forever). FONTLOAD-2
  (2026-09-05, interactive shell only) DOES resolve the PER-INSTANCE
  `FontFace.status`/`.loaded` for a CSS-connected `url()` face once its
  background fetch completes — `crates/shell/src/app/user_event.rs`'s
  `FontLoaded` handler flips the matching face's native status
  (`FontFaceSet::mark_loaded`) and, if `document.fonts` was already built,
  calls `_lumen_notify_css_font_loaded(family)` via `route_eval_js` to
  resolve that one face's `_loadedPromise` directly — bypassing
  `_onFaceLoadStart`/`_onFaceLoadEnd` entirely, precisely to avoid the
  shared-counter risk above. `crates/driver` (the WPT/`run_report.py` path)
  has no `FontLoaded` equivalent, so per-instance CSS `url()` resolution only
  ever fires for the live window (`crates/shell`) — but `crates/driver` DOES
  populate the CSS-connected set itself (see next paragraph), just not this
  per-instance status flip. `FontFace.load()`
  validates bytes through a new native,
  `_lumen_font_validate_bytes` (`crates/js/src/v8_runtime/install/dom_core.rs`,
  wraps `lumen_font::{maybe_decode_font, Font::parse}`), fed by the shim's
  own `fetch()`/`arrayBuffer()` rather than a second native network path.
  **FONTLOAD-3/FONTLOAD-4 (2026-09-05)** closed the "never populated at all"
  gap on both paths that read this JS wrapper — `crates/driver/src/
  session.rs` (`crate::font_faces::populate_document_fonts`) and
  `crates/shell/src/page_pipeline.rs` (`rule_to_font_face`) both now fill
  `Document::fonts` from the page's static `@font-face` rules BEFORE the
  page's own scripts run, not after: this wrapper's `_lumen_wrapper_slot`
  cache means a population that ran after the scripts had already touched
  `document.fonts` once would freeze the JS-side set empty for the rest of
  the page's life — the exact `document.fonts.ready.then(...)`-before-any-
  `test()` WPT pattern this whole track exists for. **FONTLOAD-6** (2026-09-05)
  closed the last item on that list: wiring a script-constructed `FontFace`
  into `lumen_font::FontRegistry`/actual rendering. `_lumen_maybe_register_
  scripted_font_face(face)` fires from two call sites — the end of
  `FontFace.prototype.load`'s success branch and `FontFaceSet.prototype.add`
  — and only proceeds once BOTH have happened for a given face (validated
  bytes in `face._loadedBytes`, at least one owner in
  `_lumen_font_face_owners`), covering either call order. It calls a new
  native, `_lumen_register_scripted_font_face` (`dom_core.rs`), which
  decodes/validates via the same `lumen_font::{maybe_decode_font, Font::parse}`
  pair `_lumen_font_validate_bytes` uses and pushes `(family, weight, style,
  bytes, descriptors)` onto `V8JsRuntime::pending_scripted_font_faces` — this
  native cannot register into `FontRegistry` directly (UI-thread-owned,
  ADR-016; BUG-976), so the shell drains the queue once per frame
  (`crates/shell/src/app/about_to_wait.rs`) and calls
  `page_font_registry.register_from_bytes` itself, same as a background CSS
  `@font-face` fetch does via `LoadEvent::FontLoaded`. `_cssConnected` faces
  are explicitly excluded — they already have that path. **FONTLOAD-21**
  (2026-09-06) added the fifth field: the shim passes `ascentOverride`/
  `descentOverride`/`lineGapOverride`/`sizeAdjust`/`variationSettings` as one
  `JSON.stringify`-built string (a fifth native parameter would be fine —
  `reg!` allows up to 7 — but bundling avoids five near-identical percent-
  string params); `parse_scripted_font_face_descriptors` (`dom_core.rs`)
  decodes it with the same `lumen_font::parse_metric_override_percent`/
  `parse_variation_settings` the CSS-connected path already uses
  (`crates/shell/subresources.rs`). **FONTLOAD-7**
  (2026-09-05) closed descriptor grammar validation for the constructor/
  getter/setter surface (not rendering — see below): `unicodeRange`/
  `featureSettings`/`variationSettings` now parse and canonicalize eagerly at
  construction (`_lumen_font_face_parse_unicode_range`/`_parse_feature_
  settings`/`_parse_variation_settings`, `web_api_shim_mid.js`, plain JS —
  `lumen-layout`'s `parse_font_feature_settings`/`parse_font_variation_
  settings` are spec-shaped but built for cascade "reject the whole
  declaration" semantics and have no canonicalizing serializer, so
  reimplementing in JS was cheaper than a new native shim for a pure string
  transform). Four new properties, `ascentOverride`/`descentOverride`/
  `lineGapOverride`/`sizeAdjust`, follow a WPT-proven asymmetric contract
  (`fontface-override-descriptor-getter-setter.sub.html`): an invalid value
  supplied to the constructor is accepted silently and only surfaces as a
  `SyntaxError` rejection from a subsequent `.load()` call (checked by
  `_lumen_font_face_validate_descriptors` before any fetch starts — a fail
  here skips `_lumen_font_face_load_start` entirely, since no fetch begins),
  while the SAME invalid value through the property setter throws
  `SyntaxError` synchronously; both paths share one parse function per
  descriptor, which returns a failure marker instead of throwing so the
  lenient constructor and the strict setter/`.load()` can both call it. Not
  done, and tracked as the task's own remaining slices in
  [`bugs/BUG-467-OPEN.md`](../bugs/BUG-467-OPEN.md): none of these seven
  descriptors reaches any rendering consumer on either path yet (no
  `unicodeRange` glyph-range segmentation, no metrics synthesis from the
  override descriptors — the largest remaining FONTLOAD slice, gated on
  three WPT reftests); CSS-connected reactivity to a later `<style>`/CSSOM
  change (on either path — needs the live-cascade foundation BUG-471/CSSOM-4);
  and an unregister path for a face that leaves every `FontFaceSet` after
  registering (none exists on `FontRegistry` today, same gap CSS-connected
  faces already have). **FONTLOAD-8** (2026-09-05) closed the CSS
  `@font-face`-side grammar gap this list used to name: `FontFaceRule`
  (`crates/engine/css-parser/src/parser/at_rules.rs`) now has fields for all
  seven descriptors, threaded through `lumen_dom::FontFace::
  with_extended_descriptors` and both `rule_to_font_face` ports
  (`crates/shell/src/subresources.rs`, `crates/driver/src/font_faces.rs`)
  into the native JSON `_lumen_fonts_get`/`_lumen_fonts_get_by_family` now
  build via a shared `serialize_font_face_json`
  (`crates/js/src/v8_runtime/install/dom_core.rs`) — `_lumen_wrap_css_font_face`
  reads all seven off that JSON instead of hardcoding spec defaults.
  Deliberately no canonicalizing parse on this path (raw passthrough, same
  convention `stretch`/`unicodeRange` already used): no WPT test in this
  track's target set exercises a malformed CSS-side descriptor value, and a
  declarative `@font-face` rule has no throw-shaped failure mode to mirror
  the constructor/setter asymmetry above.

- **GAP-GEOM** (2026-09-05) added the Geometry Interfaces Module as a new
  shim piece, `crates/js/src/shim/geometry_shim.js`: `DOMPointReadOnly`/
  `DOMPoint`, `DOMRectReadOnly`/`DOMRect`, `DOMRectList`, `DOMMatrixReadOnly`/
  `DOMMatrix` (full 4×4 arithmetic stored row-major as `m11..m44`, a CSS
  `<transform-list>` string parser for the constructor/`setMatrixValue()`,
  `DOMMatrixInit` validate-and-fixup), `DOMQuad`, and `WebKitCSSMatrix` as a
  literal alias for `DOMMatrix` (not a subclass — that is what the spec now
  requires). Spliced into `web_api_shim()` right after
  `WEB_API_SHIM_MID_B`, not earlier: unlike `document`, this shim's `window`
  is a plain object literal built partway through that piece (`var window =
  {…}`, `web_api_shim_mid_b.js`), not the real V8 global — putting the new
  piece any earlier assigns onto the hoisted-but-still-`undefined` `window`
  binding and throws `TypeError: Cannot set properties of undefined` the
  moment `install_dom` runs (caught by the full `cargo test -p lumen-js`
  run, not by `geometry_shim.js`'s own Node.js syntax/unit checks, which
  have no such `window`). `Element.prototype.getBoundingClientRect()`
  (`web_api_shim_mid.js`) now returns a real `DOMRect`; `getClientRects()`/
  `getBoxQuads()` are new, one `DOMRect`/`DOMQuad` per CSS fragment
  (`BUG-478`/`BUG-1007`). Canvas
  2D's `setTransform()` gained the `DOMMatrix2DInit` overload (shared
  `_dommatrix2d_validate_and_fixup` helper, throws on a legacy/`mIJ`-alias
  conflict) and a NaN/Infinity no-op guard on every transform method;
  `getTransform()` reads a new JS-side shadow CTM (`_ctm`, a plain own
  property of the state record `_lumen_c2d()` returns) rather than asking
  the native for one — it rides `save`/`restore`/`reset` for free because
  those already copy every key of that record but `nid`/`canvas`. Not
  ported to `crates/js/src/offscreen_canvas.rs` (the worker-side
  `OffscreenCanvasRenderingContext2D` — separate Rust-native implementation,
  not this shim); its `setTransform` still only accepts six positional
  numbers.
- **`CDATASection` + `document.createCDATASection` (DOM §4.5/§4.12, BUG-863, [P6] 2026-09-25).**
  The arena keeps a CDATA section a plain `NodeData::Text` node; `Document::cdata_sections`
  (arena-index set, pruned in `reclaim_dead_nodes`, carried by `deep_clone`) marks it, and
  `_lumen_is_cdata_section` picks `nodeType 4`/`#cdata-section`/`CDATASection.prototype` in the
  wrapper. Every text path (layout, `textContent`, ranges, `normalize`) sees an ordinary Text node.
  The factory is on the live `document`, every detached document and `DOMParser`'s `VDocument`:
  `NotSupportedError` for `text/html`, `InvalidCharacterError` on `]]>`. `XMLSerializer` writes
  `<![CDATA[…]]>` verbatim. The parser still turns a parsed `<![CDATA[…]]>` into plain text.
- **Navigation API spec types (HTML LS §7.2.9, BUG-639, [P3] 2026-09-25).** `NAVIGATION_API_SHIM`
  (`navigation_api.rs`) caches one `NavigationHistoryEntry` (an `EventTarget`) per shell key and
  reconciles the cache on every `_lumen_navigation_set_state` (the shim wraps the native), so
  identity is stable and an entry the shell drops gets `index -1` + `dispose`. Before the first
  publish a stand-in entry for the document exists; the first publish re-keys it by URL.
  `getState()` state is per key in the realm (structured clone), separate from `history.state`.
  `_lumen_fire_currententrychange` builds a `NavigationCurrentEntryChangeEvent` from the change
  `_sync` recorded, so the shell must call `commit_nav_state` **before** `fire_current_entry_change`.
  `_lumen_dispatch_navigate` takes an optional 5th arg (target key) for traversal destinations.
- **`ShadowRoot` interface members (DOM §4.8, BUG-1130, [P6] 2026-09-25).** `Node` members reach a
  shadow root through `DocumentFragment.prototype → Node.prototype`; the ParentNode element
  traversal and `moveBefore` are installed on `DocumentFragment.prototype` from the element
  descriptors; `DocumentOrShadowRoot` (`activeElement`/`fullscreenElement`/`pointerLockElement`
  retargeted, `styleSheets` filtered from the sheet registry by owner tree, `getAnimations`,
  `elementFromPoint(s)`) and `delegatesFocus`/`slotAssignment`/`clonable`/`serializable`
  (`_lumen_shadow_root_init`, recorded by `attachShadow`) sit on `ShadowRoot.prototype`.
- **`document.write()` insertion point and written scripts (HTML LS §8.4.4, BUG-568, [P6]
  2026-09-26).** `_lumen_document_write` (`web_api_shim_mid.js`, next to «prepare the script
  element») puts the text right after the running parser script — a frame per script, pushed/
  popped with `document.currentScript`; from a `<head>` script head-only content stays in `<head>`
  and the rest goes to the start of `<body>`; with no script running, end of `<body>`. A split tag
  or a `<script>` without its end tag yet is held back until the rest arrives or the writer
  returns. Written inline classic scripts run inside `write()` after
  `_lumen_check_inline_script` (`JsFetchProvider::check_inline_script`, the shell's own inline rule
  via `CspPolicy::inline_allows`); external classic ones start their fetch at once and run when the
  writer returns (`_lumen_fetch_async_wait_text`, blocking, 20 s cap), later written scripts wait
  for them; `defer` runs from `_lumen_apply_ready_state('interactive')` before DOMContentLoaded;
  `async`/module go through `_lumen_script_prepare`. `check_element_src` gained `parser_inserted`
  so `'strict-dynamic'` does not admit a written `<script src>`. Not modelled: a written unclosed
  element does not swallow the markup already after the script.

- **`CSS.highlights.highlightsFromPoint()` (CSS Custom Highlight API §5, GAP-HLHITTEST, [P1]
  2026-09-26).** `_lumen_text_at_point(x, y)` (`install/platform.rs`) answers `[nid, utf16Offset, …]`
  from `FlushHandles::text_frag_rects` — `lumen_layout::collect_text_frag_rects` over the flush tree,
  collected on every real flush once the page has called the API (`text_frags_needed`;
  `update_client_rects` clears `text_frags_collected` only to force that first collect). Since BUG-935
  срез 100 an incremental flush collects it over the planned boxes (`ScopedCollection::collect_text_frag_rects`),
  not the whole document: entries are keyed by text node, so one is dropped only when the plan rebuilt its
  run and no run renders that text, and a text node under a subtree the plan left alone keeps its entry.
  The shim
  (`highlight_api.rs`) keeps a range whose boundary points (DOM §5.2, walked over arena ids)
  enclose that character, skipping collapsed ranges and invalid `StaticRange`s, and sorts by
  `priority`, then last-registered-first. Not modelled: occlusion, the `shadowRoots` filter.

- **`requestIdleCallback` / `IdleDeadline` (W3C Cooperative Scheduling, BUG-660, [P3] 2026-09-26).**
  Shim in `web_api_shim_tail.js`. An idle period is an «idle marker» entry in `_lumen_timers`
  (`idleMarker: true`) that `_lumen_tick_timers` runs *after* the tick's ordinary tasks; the period
  starts only if no ordinary timer is due and no task longer than a frame ended within the last frame
  (`_lumen_idle_busy_until`, set by the tick and by idle callbacks), else the marker is re-armed.
  `timeRemaining()` is live: min(start + 50 ms, earliest ordinary timer, start + 1000/60 while rAF
  callbacks are queued). `options.timeout` arms an `idleTimeout: true` timer that runs the callback
  with `didTimeout === true` and a zero budget. `IdleDeadline` is a real non-constructible interface
  (non-enumerable global, brand-checked members). The shell's Rust `runtime::run_idle_callbacks` is
  a separate internal queue, unrelated to the page API.

- **`PerformanceObserver` on the spec's queued-task model ([BUG-648](../bugs/BUG-648-FIXED.md),
  P6 2026-09-26, `crates/js/src/shim/web_api_shim_tail.js`).** An observer holds an *observer
  type*, an options list and an *observer buffer*. `_perf_observer_notify` is the §5.1
  «queue a PerformanceEntry» half: it only appends to interested buffers and queues one §5.3
  task per global (`_perf_po_task_queued` + `_perf_queue_task`, the engine queue with no §8.6
  clamp). The task hands each observer its buffer. Consequences a test or a new entry producer
  must respect:
  - **No callback runs synchronously.** A unit test that creates an entry and then reads what
    the callback saw must call `_lumen_tick_timers()` in between; a new `_lumen_deliver_*` only
    pushes to `_perf_entries` and calls `_perf_observer_notify` — never the callback itself.
  - `takeRecords()` and the task drain the same buffer, so an entry reaches the page once.
    `disconnect()` empties it, which is what cancels an already-queued delivery.
  - `observe()` WebIDL-converts its dictionary and throws `TypeError`/`InvalidModificationError`
    per §4.2. The observer type is fixed by the first call, even one aborted for an unknown type,
    and survives `disconnect()`. `buffered` next to `entryTypes` is ignored rather than thrown
    (WPT + every engine, against the spec's «any other member» wording).
  - The callback's list is a `PerformanceObserverEntryList` instance (non-constructible global),
    `getEntries*` sorted by `startTime` (§5.5); `this` is the observer.
  - `long_tasks.rs`/`long_animation_frames.rs` carry their own tiny synchronous
    `PerformanceObserver` in `PERF_STUB` for their own unit tests only; the live page never sees it.
- **Ключ шума канвы и аудио (COMPAT-PRIVACY-UNBREAK-NOISE, 2026-10-16).** `noise_key.rs`: сид = секрет профиля + eTLD+1 (`origin::site_and_host_of_origin`, PSL ставит оболочка), а не «время запуска ^ pid + полный origin». Секрет профиля ставит оболочка (`lumen_js::set_noise_secret`; `shell/noise_secret.rs` — мастер-секрет в `<data>/fp_noise_secret`, на профиль `derive(master, id профиля)`): хеш `toDataURL` одной сцены совпадает между перезапусками профиля и различается между сайтами и профилями. Анонимный и Tor — без стабильного секрета (случайный на запуск). Исключения (`BUILTIN_EXEMPT`: капчи, госсервисы, крупные банки, зоны `gov`/`gov.ru` + `noise_exceptions` из `fingerprint.toml`, `set_noise_exceptions`) — `document_noise_seed` даёт `None`, шума нет ни в 2D/Offscreen-канве, ни в Web Audio. Секрет и список — процесс-глобальные: тест, который их трогает, держит `noise_key::TEST_GUARD`. `LUMEN_DISABLE_CANVAS_NOISE`/`LUMEN_DISABLE_AUDIO_NOISE` по-прежнему выключают шум целиком.
- **Chrome-алиасы `webkit*` (COMPAT-CSS-JS, 2026-10-16).** Хвост `web_api_shim_tail_b.js`: `Element.webkitMatchesSelector`/`webkitRequestFullscreen`/`webkitRequestFullScreen`, `Document.webkitExitFullscreen`/`webkitCancelFullScreen`/`webkitFullscreenElement`/`webkitCurrentFullScreenElement`/`webkitFullscreenEnabled`/`webkitIsFullScreen`, `webkitURL`, `webkitRequestAnimationFrame`/`webkitCancelAnimationFrame`. Префиксные имена событий (`webkitTransitionEnd`, `webkitAnimationStart/End/Iteration`, `webkitfullscreenchange/error`) — обёртка над `_lumen_invoke_at` как `LegacyTypeName` в Blink: слушатели префиксного имени срабатывают только на цели без слушателей стандартного; `event.type` остаётся стандартным. Не покрыты: IDL-свойства `onwebkittransitionend` и т. п. Тесты — `dom/tests/v8_compat_webkit_aliases.rs`.
- **Done (View Transitions API — VT-API, 2026-10-21):** `shim/view_transitions_shim.js` (installed by `view_transitions.rs`) replaces the object literal `startViewTransition` used to return: `ViewTransition` / `ViewTransitionTypeSet` (setlike) interfaces, `Document.prototype.startViewTransition(callback | {update, types})` and `activeViewTransition`, `PageRevealEvent`/`PageSwapEvent` (+ `window.onpagereveal`/`onpageswap`; nothing fires them yet). The state machine follows css-view-transitions-1 §6.3 (`pending-capture → update-callback-called → animating → done`; `skip` from any phase): the update callback runs one task after the call and its promise is awaited (4 s → `TimeoutError`); `_lumen_vt_begin` goes to the shell right before the callback, `_lumen_vt_end` after its promise, `_lumen_vt_cancel` on a skip after `Begin`. Duplicate `view-transition-name`s are found through `_lumen_vt_named_elements` (`install/platform.rs`, a pass over the computed-style snapshot, boxless entries skipped). `finished` follows the callback outcome without a reaction on `updateCallbackDone` (a reaction there would swallow its `unhandledrejection`) and settles one task after `ready` — the shell cross-fade has no channel back to JS yet (VT-API-2). `CSSViewTransitionRule` is a `RuleKind::ViewTransition` in `css-parser/cssom_tree`, wrapped in `web_api_shim_mid.js`.
- **Done (View Transitions pseudo-tree style — BUG-1509 slice 1, 2026-10-23):** `getComputedStyle(html, '::view-transition…')` goes to `globalThis._lumen_vt_pseudo_style(kind)` (`view_transitions_shim.js`; a *property of the global object* — a bare `_lumen_…` name defined by a shim IIFE is not visible from other scripts), which knows the phase (tree exists from the update callback to the end) and the capture names (`captureNames()`: `_lumen_vt_named_elements` + `root`, with the group's copied properties and the border box) and asks the native `_lumen_vt_tree_style(kind, copiedJson)` (`install/platform.rs`) → `lumen_layout::compute_view_transition_tree_style` (UA sheet under author rules, parent chain root → group → image-pair → old/new). `_lumen_vt_pseudo_list()` and `_lumen_vt_ua_keyframes(name)` feed the CSS-animation model in `web_api_shim_tail_b.js` (`_wa_pseudo_targets`, `_css_prop`, `_wa_gap_keyframes_json`) so the tree's animations show in `getAnimations()`. *(Values since VT-API-2 — next bullet.)*
- **Done (View Transitions pseudo-tree values, `finished`, `pagereveal` — VT-API-2, 2026-10-26):** `_lumen_vt_pseudo_style(kind, nid, styleAbsent)`: `getComputedStyle` passes `styleAbsent = true`, so a pseudo that does not exist (no active transition, or a name outside the captures) still gets the UA sheet under the page's rules for the document element (Chromium/WebKit/Gecko do; WPT `computed-style-no-active-transition`), while `_css_prop` (animation model) keeps asking without it — an absent pseudo runs no animation. The UA sheet's logical longhands (`inset-block-start`, `inline-size`) are resolved to physical ones in `compute_pseudo_element_style_inner` for `view-transition*` requests. Animation values: `_wa_gap_an_value(nid, kebab, base, value, pseudo)` takes the pseudo, so CSS animations of the tree show in `getComputedStyle`; a script `animate({pseudoElement})` effect never writes the owner's inline style (`Animation._applyAtP`/`_clearStyles` skip effects with a `pseudoElement`) and is sampled at read time by `_wa_pseudo_applied` (also for `::before`/`::after`), over the CSS animations. `_wa_is_relevant`: a finished script animation past its end without a forwards fill is not listed by `getAnimations()`; `_css_an_update` drops the animations of a VT pseudo whose own or an ancestor's `display` is `none` (`_css_vt_hidden`) or whose owner is boxless. `finish()` of a **document** transition waits for the animations of its pseudo-tree like a scoped one (no shell → JS channel: the shell's cross-fade reads the same `animation-duration`). `_lumen_vt_pagereveal(withTransition)` (called by `PersistentJs::fire_page_reveal` from `apply_loaded_page`, before `load`) fires `PageRevealEvent` on `window` (`dispatchEvent` also runs `onpagereveal`); with a cross-document transition `event.viewTransition` is a `ViewTransition` already in `animating` (update callback done, `ready` fulfilled, `began = true` so `skipTransition()` cancels the shell's fade). Open: `pageswap` is not fired (needs `NavigationActivation`, NAV-API-2) → VT-API-3; `window.opener` is a `postMessage`-only stub and is lost after the popup navigates, so WPT tests that call `opener.did_reveal(e)` stay red.
- **Done (Scoped View Transitions — BUG-1511 slice 1, 2026-10-24):** `view_transitions_shim.js` keeps one state per scope: `active` for the document scope (`document` and `documentElement` share it) and `scoped[nid]` for any other `Element.prototype.startViewTransition` receiver; `isCurrent`/`setCurrent`/`clearCurrent` are the only places that know the split. Only the document scope drives the shell (`native(name, s)` returns early for a scoped state) — a scoped transition has no pixels. Name discovery (`discover`) takes the named elements of the scope subtree up to the first `view-transition-scope: all` (`_lumen_vt_scope_roots`) plus the scope elements of running scoped transitions; `claimedElsewhere` skips a transition whose element another running one already captured. `_lumen_vt_pseudo_style/_list(…, nid)` answer per owner, `_lumen_vt_pseudo_owners()` feeds `_css_an_update_all`; a scoped `finished` waits for the pseudo-tree animations (`finish`). `getComputedStyle(scope).viewTransitionScope` is `all` while the transition runs (`_lumen_vt_scope_active`, read in `readProp`). `rectOf` still reads `G._lumen_make_element`, which is not a property of the global object, so group geometry is zeros (VT-API-2).
- **Done (smooth scrolling — SMOOTH-SCROLL, 2026-10-22):** the engine's scroll requests are instant (`_lumen_request_scroll` / `_lumen_request_page_scroll[_x]`; the shell applies each in one step and the native side dispatches `scroll` + `scrollend` per applied request), so `behavior: "smooth"` is stepped from `web_api_shim_head.js`: `_lumen_scroll_to_pos(key, x, y, behavior)` → `_lumen_smooth_scroll` records an animation in `_lumen_smooth_anims` (key `'p'` = viewport, node id = element) and `_lumen_smooth_tick` (a `requestAnimationFrame` chain) issues one instant request per frame, ease-out-cubic, 200 ms. Traps: (1) the native `scrollend` of every step is suppressed in `_lumen_fire_scrollend_on_element` / `_lumen_fire_window_scrollend_event` while the key has an animation — the one real `scrollend` is `_lumen_fire_scrollend_now` after `_LUMEN_SMOOTH_SETTLE` (2) frames, which is also why a caller re-issuing the same target must find the finishing record (`landed`) and leave it alone; (2) the stepper decides whether a position is its own by comparing the scroller's current offset with the last requested ones **per axis it moves** — a clamped untouched axis (raw `1000` on a container that scrolls to `800`) must not read as interference; (3) sub-documents never animate (`_lumen_scroll_in_frame`: a frame's `rAF` does not run); (4) an element only scrolls when `_lumen_is_scroll_container` says so — `_lumen_get_scroll_state` also has entries for `overflow: visible` boxes that spill (BUG-960); (5) `document.scrollingElement` is the viewport (`_lumen_is_root_scroller`): its `scrollTop`/`scrollLeft`/`clientWidth`/`clientHeight`/`scrollTo` are the page's; (6) `window.scrollX` is real now (`PageScrollX` in `install/platform.rs`, `take_page_scroll_x_request`/`set_page_scroll_x` on the runtime), and `scrollIntoView` works in document coordinates because `_lumen_get_bounding_rect` ignores ancestor scroll (BUG-1166 — flip its formulas when that is fixed).
- **Done (which `<style>`/`<link>` sheets apply — BUG-1554 slice 1, 2026-10-28):** `Document::sheet_owner_enabled` (`crates/engine/dom/src/sheet_sets.rs`) is the one verdict shared by the shell cascade (`walk_style_blocks`, `collect_link_hrefs`, the node registry) and the JS registry (`SheetSync::sync` sets `StylesheetNodeEntry.disabled`): untitled non-alternate → applies; titled or `rel~=alternate` → only when the title is the preferred set (`Document::preferred_sheet_set`: `<meta http-equiv=default-style>`, else the title of the first-**created** titled non-alternate sheet, not the first in tree order); a script verdict (`Document::set_sheet_override`, native `_lumen_sheet_set_override`: `link.disabled = false` on a present attribute, `sheet.disabled`, `style.disabled`) beats both. `<link disabled>` has no sheet at all (`link_has_no_sheet`). `link.disabled` is the content attribute (`web_api_shim_tail_b.js`); setting it to `false` marks the sheet explicitly enabled and starts the load. `_lumen_link_prepare` now hands the fetched text to `_lumen_stylesheet_register_link` → `SheetSync::register_loaded_link`, so a `<link>` that arrives after the shell's cascade pass joins `document.styleSheets` and the cascade. `patched_cascade` takes `state_touched` (nodes a script toggled or a link registered late): located + disabled → its text is cut out, unlocated + enabled → merged at the end. Not done: failed/404 `<link>` still has no sheet (WPT `ttwf-cssom-doc-ext-*`, `link-element-stylesheet-title` expect one), `rel`/`href`/`title` changes by `setAttribute` do not reload or re-select, no `document.selectedStyleSheetSet`.
- **Done (`elementFromPoint`/`elementsFromPoint` — BUG-1557 slice 1, 2026-10-28):** the paint hit test reports `HitTestResult::inline_source` (the `InlineFrag` source node, *strict* — no "last fragment on the line" fallback that `source_node` keeps for clicks; vertical writing modes swap the line/inline axes). The natives return `[inline_source | 1<<31, box node]`; the shim helper `_lumen_hit_nids` (`web_api_shim_mid.js`) expands the flagged id into the inline-element chain up to the box node, adds the page scroll, returns `[]`/`null` outside the viewport, appends the root element for an empty viewport point, and throws `TypeError` for missing/non-finite coordinates. `ShadowRoot.elementFromPoint` shares the helper. Not done: `iframe.contentDocument.elementsFromPoint` (BUG-480), SVG text/shape hit targets, `rtl` in vertical modes (layout puts the run at the start), `negativeMargins` order.
- **Done (`Range.getClientRects`/`getBoundingClientRect`, `DOMRectList` tag, `offsetParent` — BUG-1558 slice 1, 2026-10-28):** `_lumen_range_client_rects` (`web_api_shim_mid.js`) walks the range in tree order: a contained element answers with its own `getClientRects()` (box-less `display: contents` → its children instead; elements inside an already answered one are skipped), every Text node in range with the selected slice of each laid-out line from the native `_lumen_text_frag_rects(nid)` (flat `[x,y,w,h,utf16Start,utf16End]`, the `collect_text_frag_rects` table incl. `content-visibility: hidden` subtrees; opts the page into collecting it like `_lumen_text_at_point`). The slice of a line is proportional to length — no per-glyph advances in that table — with soft hyphens weightless (`source_end_byte` keeps UTF-16 offsets aligned past the U+00AD the fragment text lacks) and surrogate-pair boundaries snapped outward. `Range.getBoundingClientRect` is the spec union (all-empty → first rect). The geometry interfaces carry `@@toStringTag` (`[object DOMRectList]`). `_lumen_offset_parent_nid`: every `<body>` and every box-less element (`display: none` subtree, `computed:-lumen-boxless`) → `null`; `position: fixed` → the nearest ancestor that contains fixed descendants (`transform`/`perspective`/`filter`/`backdrop-filter`/`transform-style: preserve-3d`/`contain: paint|layout`/`will-change`), else `null` — `perspective` and `transform-style` are now published in the computed-style map for that. Still open (BUG-1558): phantom-line empty inline (`[b.x, b.y, 0, 0]` needs a run), `<br>` rect, empty inline beside an inline-block baseline, rtl/vertical `<br>`.
- **Done (цикл задач и таймеры в изоляте сервис-воркера — SW-MSG-S1, 2026-11-02):** `run_sw_thread_v8` больше не голый `rx.recv()`: `run_worker_tasks` + `recv_timeout`, как в `worker.rs` (BUG-815), `Timeout` → `continue`, после каждого сообщения — `_lumen_flush_timers`. Синхронные заглушки `setTimeout`/`setInterval` из `sw_globals_shim` удалены, вместо них `WORKER_TIMERS_SHIM` (общий с выделенным воркером, `install_sw_globals_v8`) — задержка соблюдается, `setInterval` повторяется. `dispatch_fetch_v8` ждёт отложенный `respondWith` до `FETCH_TIMEOUT`: тело читается до и после `run_worker_tasks`, иначе промис, разрешённый своим `setTimeout`, не виден (V8 прогоняет микротаски в конце каждого `eval`, поэтому синхронный ответ уже лежит в `_sw_resp_body__`, а отложенный требует крутить цикл таймеров).
  Тесты — `sw_worker::tests_v8::sw_timers_fire_asynchronously`, `sw_fetch_waits_for_async_respond_with`, `sw_setinterval_fires_multiple_times`.
- **Done (очередь задач платформы V8 в цикле JS-потока — BUG-1752, 2026-11-03):** `v8_thread_main` ждёт команду через `recv_timeout` (шаг 1 мс … 32 мс: удваивается на пустых опросах, сбрасывается на команде или найденной работе) и на каждом пробуждении зовёт `run_platform_tasks` — `Platform::pump_message_loop` до опустошения очереди, `perform_microtask_checkpoint` после каждой задачи, `drain_promise_rejections`, если что-то исполнилось; после каждой `V8Command::Run` — то же самое, не дожидаясь шага. Прокачка обёрнута в `StallHandle`/`StallSampler`, как обычная задача, поэтому сторож видит скрипт, исполняемый из задачи платформы. Тем же циклом живут окно, выделенные и разделяемые воркеры и изолят сервис-воркера (`worker.rs`, `shared_worker.rs`, `sw_worker.rs` создают `V8JsRuntime`). Тесты — `v8_runtime/tests/bug1752_platform_queue.rs`: таймаут и `notify` `Atomics.waitAsync` разрешаются, пока поток ждёт команду (200 мс сна, ни одного `eval`).

## Deferred

- WebGL: GLSL execution (per-vertex colour / texture sampling — currently flat `uniform4f` fill), `drawElements` / indexed draws, real textures. Backend stub lives in `lumen_paint::webgl`.
- PerformanceObserver API.
- `rusty_v8` backend porting (S12 remains; S0/S1/S2/S3/S4/S5-S7/S8/S9/S10/S11 done
  2026-07-13/14 — v8 v150.1.0 optional dep под `v8-backend`;
  `V8JsRuntime`/`V8Inner`/`v8_thread_main` + `JsRuntime` trait impl + `v8_compat`:
  `into_v8_fnN` (arity 0..7) + `V8NativeFn` + `OwnedNativeFn` + trampoline +
  `register_v8_native` (+ `Vec<String>`/`Vec<u32>`/`Vec<f64>`/`Vec<u8>`/`u8` FromJsValue/IntoJsReturn
  added in S3); `V8JsRuntime::install_dom` ports `dom::install_primitives` — 183/184 natives
  byte-identical closure bodies, `WEB_API_SHIM` reused unchanged (`pub(crate)`), deterministic-seed
  eval kept verbatim; `_lumen_drain_microtasks` is a no-op stub (V8 auto-runs its microtask queue,
  unlike QuickJS's manual-drain model). Shell wiring (`V8PersistentJs`, `crates/shell` `v8`
  feature) done in S4 — see `subsystems/shell.md`. S5-S7 batch 1 (p1-v8-s57): 68 of 90
  simple `install_*` modules ported (each a `install_X_v8(rt: &V8JsRuntime)` sibling next
  to the rquickjs original, wired best-effort — logs and continues on error, mirroring
  `lib.rs`'s orchestration — via an `install_v8!` macro at the end of `install_dom`); added a
  `DOM_EXCEPTION_POLYFILL` (V8 has no web-platform globals at all — quickjs-ng bundles
  `DOMException` as a built-in, so this gap was silently latent since S3). S5-S7 batch 2
  (p1-v8-s57, 2026-07-13): 11 more modules with 1-5 `Function::new` natives ported
  (download_bindings, filesystem_access, idle_detection, network_log_bindings, speech,
  web_audio, file_input, pip_bindings, wake_lock, media_capture, screen_capture) via
  `into_v8_fnN` + new `V8JsRuntime::register_native` (registers an already-wrapped native
  as a global without duplicating `install_dom`'s inline scope/store setup) — 79/90 ported
  overall. S5-S7 batch 3 (p1-v8-s57-batch3, 2026-07-13, **closes S5-S7**, 90/90 ported):
  video_bindings + audio_element (13-16 `Function::new` natives each, process-global
  provider state — no new `V8JsRuntime` plumbing needed); geolocation (no natives at all,
  `fake_coords` only baked into an injected JS global); broadcast_channel +
  notifications_bindings (needed new `V8JsRuntime` plumbing — `broadcast_channels`/
  `pending_notifications` fields mirroring `QuickJsRuntime`'s fields of the same name,
  plus `broadcast_registry()`/`notification_queue()` accessors and
  `pump_broadcast_channels()`/`take_notification_requests()` public methods mirroring the
  QuickJS API). All tests green (v8_runtime + module tests). S8 (p1-v8-s8, 2026-07-14,
  hand-port, not part of the S5-S7 simple-module batch): `install_canvas2d_bindings_v8`
  (77 natives) + `install_webgl_canvas_v8` (34 natives), both pattern (b) — module-level
  `thread_local!` state (`CANVASES`/`DIRTY`/`GRADIENTS`/`PATTERNS`/`PATHS`/`TRANSFERRED` in
  `canvas2d.rs`, `CONTEXTS`/`NEXT_ID` in `webgl_canvas.rs`), no new `V8JsRuntime` fields.
  Max arity 6 (`_lumen_webgl_uniform4f`); every arg/return type already covered by
  `v8_compat.rs` — no `v8::Global<Function>` GC-root mechanism needed (that's S9's
  concern, per `wasm::clear_registry` teardown). `canvas2d`'s `getContext('2d')` shim is
  already in `WEB_API_SHIM` (shared, unchanged); `webgl_canvas`'s `WEBGL_SHIM` is private
  and is `rt.eval`'d explicitly (mirrors `geolocation_v8`'s global-seeding pattern).
  `V8JsRuntime::flush_canvas_updates()` added (dispatches `canvas2d::flush_dirty()` on the
  JS thread); `V8PersistentJs::flush_canvas_updates` (shell) now delegates to it instead of
  the S4 no-op stub. `offscreen_canvas.rs` intentionally NOT ported in S8 (not in the
  ROADMAP task's scope; `transferControlToOffscreen()` still returns a valid id but the
  resulting `OffscreenCanvas.getContext('2d')` won't work under v8 until a future slice
  ports it). Verified via `--dump-display-list` on `graphic_tests/57-canvas-2d.html`:
  byte-identical output between v8 and quickjs builds. S9 (p1-v8-s9, 2026-07-14): wasm +
  webgpu. `webgpu.rs` had zero `Persistent` usage (confirmed S8's prediction) — ports
  unchanged through `into_v8_fnN`; without the `webgpu` Cargo feature it's just
  `rt.eval(WEBGPU_SHIM)` (0 natives), mirroring `webgl_canvas`'s shim-eval pattern.
  `webassembly.rs` needed the GC-root mechanism the generic compat layer can't express —
  `JsValue` has no function variant, so a JS `Function` argument collapses to `Null`
  (`v8_to_jsvalue`). Added `v8_compat::V8NativeFnScoped`: a second, object-safe native
  trait giving raw `(scope, FunctionCallbackArguments, ReturnValue)` access instead of the
  `JsValue` abstraction, with its own trampoline (`native_fn_trampoline_scoped`) and store
  (`V8Inner::native_fn_store_scoped`, twin of `native_fn_store`); `V8JsRuntime::register_native_scoped`
  mirrors `register_native`. 5 wasm natives use it: `__lumen_wasm_compile` (throws
  `CompileError` — `IntoJsReturn` has no error variant), `__lumen_wasm_instantiate`
  (captures the JS import-function array as `Vec<v8::Global<v8::Function>>`),
  `__lumen_wasm_call` (may re-enter a host import mid-call, needs a live scope to invoke
  the stored `Global`), `__lumen_wasm_global_get`/`_set` (need exact `i64` `BigInt`, which
  `f64`-only `FromJsValue`/`IntoJsReturn` would truncate past 2^53). New submodule
  `wasm::v8_bridge` (`#[cfg(feature = "v8-backend")]`) is a **separate** thread-local
  instance registry from the QuickJS one (module ids shared via the existing
  `with_module`; instances not, so the two backends never collide even if both features
  are compiled in); its `JsHost` resurrects a `v8::Local<Function>` from the stored
  `Global` via `v8::Local::new(scope, &global)` and invokes it with `Function::call`.
  `wasm::v8_bridge::clear_registry()` wired into `v8_thread_main`'s teardown (mirrors
  `lib.rs:447`'s `wasm::clear_registry()` for QuickJS; V8's `Global::drop` actually
  no-ops safely on an already-disposed isolate, so this isn't needed to avoid an abort
  like QuickJS's `gc_obj_list` assertion, but is still the correct leak-free order).
  Verification: `cargo test -p lumen-js --features v8-backend[,webgpu]` — 2402 lib tests
  (2399 + 3 new `tests_v8`) + 68 integration, all green; the 2 new `webassembly::tests_v8`
  tests are load-bearing — one exported-call round-trip and one host-import `i64`/`BigInt`
  round-trip (reusing `tests::IMPORT64_WASM`'s bytes) proving the `Global<Function>`
  actually resurrects and invokes at runtime, not merely compiles (no display-list
  equivalent exists for wasm to verify against, unlike S8's canvas diff).
  `offscreen_canvas`/`worker`/`shared_worker`/`sw_worker` remain unported (S10). S10
  (p1-v8-s10, 2026-07-14): worker + shared_worker + sw_worker. Each thread constructs a
  full `V8JsRuntime::new()` instead of a bare isolate (reuses the S1-S9 machinery
  wholesale rather than hand-rolling a second bare-isolate construct) — one extra OS
  thread per worker vs QuickJS, accepted for the risk reduction. All natives are plain
  `String`/`u32`/`bool`/`Option<String>` except `worker.rs`'s `atob`/`btoa`, which throw
  on invalid input and go through `V8NativeFnScoped` (same mechanism as S9's
  `wasm_compile_native_v8`); `shared_worker`/`sw_worker`'s equivalents don't throw and use
  the plain `into_v8_fnN` path. `WorkerHandle`/`WorkerRegistry`/`SharedWorkerThread`/
  `SwWorkerHandle` etc. are engine-agnostic and reused unchanged by both backends;
  `WORKER_SHIM`/`SHARED_WORKER_SHIM`/worker-global-scope JS extracted into shared
  `worker_global_shim`/`sw_globals_shim` functions so both engines eval identical JS.
  `shared_worker.rs` gets a separate `HUB_V8` identity-keyed registry (mirrors S9's
  `wasm::v8_bridge` cross-backend-collision rationale). `sw_worker.rs` needs no
  `flush_jobs` equivalent — V8's microtask queue auto-runs, verified by
  `tests_v8::v8_sw_responds_from_cache` resolving a `respondWith(caches.match(...))`
  chain immediately after firing the fetch event with no manual pump.
  `_lumen_sw_activate_script` (wired since S3, previously always spawning a
  QuickJS-backed SW thread regardless of the calling page's engine) now calls
  `spawn_sw_worker_v8`. `V8PersistentJs::pump_workers`/`pump_shared_workers` (shell,
  previously no-op stubs explicitly waiting on this slice) now delegate to
  `V8JsRuntime::pump_workers`/`pump_shared_workers`. `offscreen_canvas.rs` still has no
  V8 port (same known gap as S8) — a V8-backed dedicated worker referencing
  `OffscreenCanvas` sees `undefined`, degrading gracefully via the existing
  `_deserializeTransfers` typeof-guard. Verification: `cargo test -p lumen-js --features
  v8-backend` — 2413 lib tests (2402 + 11 new `tests_v8`: 4 worker + 3 shared_worker + 3
  sw_worker), all green; default (QuickJS) suite unaffected (2372 tests) by the shim
  extraction refactors; clippy clean on both. S11 (p1-v8-s11, 2026-07-14):
  `V8JsRuntime::suspend`/`resume` — unlike `QuickJsRuntime` (`capture_raw_heap` still a
  stub, blocked on native-function bindings `JS_ReadObject` can't reconstruct),
  V8's port implements a real, if partial, round-trip via `v8::ValueSerializer`/
  `ValueDeserializer`. `V8Inner` gained `baseline_globals: HashSet<String>` — the
  global object's own-enumerable keys snapshotted once in `v8_thread_main` right
  after `Context::new`, before `install_dom`/any script runs. `suspend()` diffs the
  live global against that baseline (so DOM natives and ECMAScript built-ins are
  never candidates), structured-clone-probes each new key's value in isolation
  (a throwing probe — `DataCloneError`, F1 closures — is dropped without voiding
  sibling keys), then serializes the surviving keys as one wrapper object into
  `SuspendedHeap.compressed` via the existing `heap_snapshot` zlib framing.
  `resume()` deserializes the wrapper and copies its own-properties onto a fresh
  bare runtime's global object. Closures remain unrestorable (F1) — the
  re-run-scripts fallback (`main.rs:14599`) stays the closure-recovery path; this
  slice only closes the *data*-globals half of task 10C.2. Verification: `cargo
  test -p lumen-js --features v8-backend` — 2419 lib tests (2413 + 6 new
  `v8_runtime::tests::suspend_*`/`resume_*`, covering number/string/array/object
  round-trip and closure-drop-without-poisoning-siblings), all green; clippy clean
  on v8-backend and the default (QuickJS-only) build. Ported/pending checklist in
  `docs/tasks/ph3-v8-migration.md`. S12a (p1-v8-s12, 2026-07-14, ADR-018): `lumen-shell`'s
  `default` feature flipped from `quickjs` to `v8` — this crate itself is unchanged (the
  V8 port was already complete through S11); the flip lives entirely in
  `crates/shell/Cargo.toml` + ~80 broadened `#[cfg(any(feature = "quickjs", feature =
  "v8"))]` gates in shell code for generic (non engine-specific) JS-enabled plumbing.
  Full `rquickjs` removal from this crate (`QuickJsRuntime`, ~380 dual `install_*`
  bindings, `__lum_args__`) is S12b, not yet started — `rquickjs` is still a real
  dependency and `QuickJsRuntime` still the fallback engine behind `--features quickjs`.
  P1-imagebitmap (2026-07-17): `offscreen_canvas.rs` V8-ported (`install_offscreen_canvas_bindings_v8`,
  19 natives, same `into_v8_fnN`/`rt.register_native`/`rt.eval(OFFSCREEN_CANVAS_SHIM)` pattern as
  `webgl_canvas_v8`) — closes the S8/S10 gap noted above; `OffscreenCanvas`/`createImageBitmap`
  now exist under the default (V8) engine, not just QuickJS. Same commit implements
  `createImageBitmap` + `ImageBitmapRenderingContext` (`getContext('bitmaprenderer')`,
  HTML LS §4.12.5) end-to-end for both engines: bitmap shape unified to
  `{width, height, __canvas_id__, close()}` across all sources (ImageData, OffscreenCanvas,
  `<img>` via `img_bitmap_store`, `Blob` via new `lumen-js → lumen-image` dependency +
  `lumen_image::decode`), `sx/sy/sw/sh` crop as a JS-side post-process over the existing
  `get_image_data`/`from_image_data` natives, and `transferFromImageBitmap` presenting into a
  page `<canvas>` via `canvas2d::present_rgba` (the pre-existing WebGPU-present helper) through
  a new shared native `_lumen_bitmaprenderer_transfer_from_image_bitmap` in `canvas2d.rs`.
  `createImageBitmap(OffscreenCanvas)` no longer reuses the destructive `transferToImageBitmap`
  native (that neutered the source canvas as a side effect); it now snapshots via
  `get_image_data`/`from_image_data` instead, matching spec (only `OffscreenCanvas.transferToImageBitmap()`
  itself, called directly, still neuters).

## Invariants

- **Engine-internal names (`_lumen…`, `__…`, page-shim `_x`) live on a per-context container, not on the global**
  ([BUG-753](../bugs/BUG-753-FIXED.md) срез 2, 2026-09-30). Shim / Rust-snippet / test code reaches them by bare name
  because every internal `JsRuntime::eval` runs under `with (container)`; the page-script boundary (`eval_and_report*`,
  module entry points) does not, so page script sees none of them. Traps: **never write `window._lumen_x` /
  `globalThis._lumen_x` / `Object.defineProperty(globalThis, '_lumen_x', …)` in a shim** — it lands on the page's
  global and the census test `only_known_internal_names_remain_on_the_global` fails; write `__lumen_C._lumen_x = …`
  (a plain assignment, not `defineProperty`, when the page shim also reads the name — it holds a local behind an
  accessor that only a `[[Set]]` reaches). `class X {}` at the top of an internal `eval` is re-published on the global
  by an accessor; top-level `let`/`const` make the script run *unwrapped* (no bare internal names). Module code and
  worker/page scripts cannot use `__lumen_C`; no internal name is left on the global (`import.meta` is set up by a host callback).
- **Every `V8Command::Run` is bracketed by `StallHandle::job_started`/`job_finished`** (`thread.rs`, COMPAT-HANG, `lumen_core::script_stall`). The watchdog, the «Страница не отвечает» bar and `any_hung()` all read it; a new way to run JS on the isolate thread that bypasses `V8Command::Run` is invisible to them. `TerminateExecution` is requested from the UI thread through `IsolateHandle`; the JS thread calls `cancel_terminate_execution` before and after each job, so a stale request never kills the next task. Dropping a `V8JsRuntime` terminates a running script first (otherwise the `join` in `Drop` waits for it forever). UI-thread code that blocks on the engine thread must give up while `any_hung()` (see `route_query_js`): the engine thread is parked behind the script.
- **Background tabs and frames are pumped detached, never blocking** (COMPAT-HANG stage 2). The per-tick pumps of `bg_tabs`/`frames` go through `PersistentJs::pump_detached` (`persistent_js.rs`): queue-based pumps (workers/broadcast/shared) run synchronously first, then one `V8JsRuntime::eval_detached` (`eval.rs`) — a fire-and-forget `V8Command::Run` with no reply channel — carries the eval-based pumps (`_lumen_tick_timers` et al.). The caller skips the whole pump while `stall_handle().is_busy()`, so a hung runtime never accumulates a queue; the job ends with `script_stall::wake_shell()` so the shell reads the deferred results (timer wakeups, frame nav/scroll requests — one pass late) on its next `about_to_wait`. Rationale: their timer callbacks run in someone else's isolate, and a synchronous `eval` into a hung one used to freeze the UI thread in `rx.recv()` forever — the hang bar had no live event loop to appear on. `--dump-*` modes keep the blocking `tick_timers` (they need the tick completed before the snapshot).
- **V8's foreground platform queue is drained by the JS thread itself, on every wake-up** ([BUG-1752](../bugs/BUG-1752-FIXED.md), 2026-11-03). `v8_thread_main` waits with `recv_timeout` (1 ms while work keeps showing up, doubling to 32 ms on idle) and runs `Platform::pump_message_loop` plus a microtask checkpoint per task — both after each `V8Command::Run` and on a bare timeout. Three consequences. **(1)** Anything V8 delivers as a *task* rather than a microtask — the settlement of `Atomics.waitAsync` (notify and timeout), `FinalizationRegistry` cleanup, completion of an async `WebAssembly.compile`/`instantiate` — now progresses with no shell command at all; a test that used to "work" only because its own next `eval` pumped the queue proves nothing unless it asserts after a wait that sends no command. **(2)** A new isolate thread (another worker flavour, a renderer/offscreen loop) must call the same drain, otherwise those tasks strand in that isolate forever. **(3)** The drain is bracketed by `StallHandle`/`StallSampler` like a job: a callback run from a platform task is script execution for the watchdog.
- **The wait between two platform tasks is not free: never park while the platform is hot** ([BUG-1786](../bugs/BUG-1786-FIXED.md), 2026-11-03). A `recv_timeout` costs a whole system timer tick — 1 ms even after `named_access::raise_timer_resolution`'s `timeBeginPeriod(1)` — so an `await` that only needs to wait for a V8 worker costs 1 ms of pure latency. One generated wasm spec file awaits a `WebAssembly.compile` per module, and the biggest ones crossed wptrunner's ceiling on that alone. `run_platform_tasks` therefore spins on `yield_now()` for [`PLATFORM_SPIN`](../crates/js/src/v8_runtime/thread.rs) (500 µs after the last task), and the outer loop only parks once the platform has been silent that long; `poll_step` still backs off to 32 ms for a truly idle isolate and `PLATFORM_HOT_WINDOW` (500 ms) still keeps the 1 ms step. Two rules follow: **measure a wasm/async latency claim with a sequential-`await` probe, not with a wall-clock of a busy page** (parallel `compile()` calls hide the latency entirely — 2000 of them took 15 ms), and **keep the spin window short** — it is the only place the JS thread burns CPU on purpose, and every additional microsecond of it is paid by V8's own compile workers. Third rule, from the first spin draft: **the spin never starts before the first task, and the job bracket stays one-per-call** — `terminate()` must answer `false` for a runtime that never got work (`compat_hang.rs`), which is why `last_task_at` starts as `None`; bracketing every pump attempt instead put tens of thousands of watchdog unparks per second on a browser with several runtimes and starved page startup to the point of harness-wide TIMEOUTs.
- **There is exactly ONE event dispatch, `_lumen_propagate`, and every entry point is a wrapper over it**
  ([BUG-873](../bugs/BUG-873-FIXED.md), 2026-09-10). `_lumen_dispatch` (script), `_lumen_dispatch_bubble`
  and `_lumen_dispatch_rich` (native input) all call it, so a fix to phases, ordering or `window` delivery
  lands once. Three traps for anyone touching it. **The document's listeners live under the sentinel
  `_LUMEN_DOC_LISTENER_NID = -1`, not under its arena id `_lumen_root_nid`** — `_lumen_event_path` swaps
  the two when the walk reaches the root, and a path built by hand that forgets this finds an empty
  registry. **`window` keeps its own per-type buckets** (`_other_win_listeners` & friends in
  `web_api_shim_mid_b.js`), which is why the window hop delegates to `window.dispatchEvent` instead of
  reading `_lumen_listeners` — `load` and the 5-argument `onerror` convention live only there. Called
  with an event not in flight (`eventPhase === 0`), `window.dispatchEvent` is a dispatch of its own and
  sets `target`/`currentTarget`/`eventPhase` itself; as the window hop it leaves them to the walk
  ([BUG-1139](../bugs/BUG-1139-FIXED.md)) — engine delivery to `window` (`message`, …) goes through it. And
  **capture listeners are a second table** (`_lumen_capture_listeners`, `_win_capture_listeners`) with the
  same `nid:type` key shape: a new reader of `_lumen_listeners` sees only half the registrations, and
  `_lumen_gc_collect` has to purge both. The one deliberate hold-out is `_lumen_dispatch_focus_event`
  (`web_api_shim_tail_b.js`), which keeps its own walk because it reads `on<type>` off the wrapper property
  rather than out of `_lumen_on_handlers` — the difference is real for names outside
  `_LUMEN_EVENT_HANDLER_ATTRS` (`onfocusin`/`onfocusout`).

- **The `lumen-v8` thread carries `lumen_core::DEEP_TREE_STACK_BYTES`, and it is load-bearing** ([BUG-1027](../bugs/BUG-1027-FIXED.md), 2026-09-07). `dom_helpers::import_node` recurses once per node of the fragment an `innerHTML`/`insertAdjacentHTML` assignment brings in (per-`Document` arenas mean a `NodeId` from the throwaway parse cannot be reused, so every node is recreated), and `serialize_node` recurses the same way on the way out. On the default 2 MiB the thread — and with it the whole process — died at a few hundred levels of nesting, with no panic and no backtrace: from outside a WPT run it looked like `[bidi] frame error: io: failed to fill whole buffer`. Dropping the `stack_size` from `V8JsRuntime::new` brings that back. The recursion is fixed as [BUG-1028](../bugs/BUG-1028-FIXED.md) — both functions now walk an explicit heap stack.

- **DOM shim: the shim's text is in `crates/js/src/shim/*.js`, not in `dom.rs`** (SPLIT-JS3, 2026-08-28).
  The 14 `WEB_API_SHIM*`/`EVENT_TARGET_SHIM`/… consts kept their names and their place in `dom.rs`; only
  the right-hand side changed to `include_str!("shim/<lowercased const name>.js")`, so `worker.rs`,
  `sw_worker.rs` and every other reader are unaffected. Two consequences. **The files are read verbatim,
  so nothing in them is escaped** — before the split these were plain `"…"` Rust strings where every
  quote was `\"`, and an editor or a script that "helpfully" re-adds an escape now corrupts the JS
  instead of protecting it (a `\\d` turned into `\d` changes a regex and does not break the build).
  And **one file per const is the invariant, not an accident**: `web_api_shim()` concatenates the consts
  in source order — that order is the only thing making V8 compile one program with one hoisting scope —
  so subdividing a `.js` file further would break the eye-checkable correspondence between the two lists.
- **`video_bindings.rs`'s `VIDEO_SHIM` followed the same split** (GAP-MEDIADECODE срез 5, 2026-09-19): the file had grown past the 2000-line cap on a large embedded raw string, so the JS moved verbatim to `shim/video_element.js` and `VIDEO_SHIM` became `include_str!("shim/video_element.js")` — same verbatim-read caveat as above, edit the `.js`.
- **`<video>` container loads go through an installed `VideoDecoder` (GAP-MEDIADECODE срез 6, reworked by UX-VIDEO-NATIVE 2026-10-15).** `startFetch` in `shim/video_element.js` tries `startContainerLoad` (extension-sniffed `.mp4`/`.m4v`/`.webm`/`.ogg`/`.ogv`, mirrors `startGifLoad`'s polling of `__lumen_video_ready`/`__lumen_video_failed`) before falling back to the dedicated media source failure steps. It reuses `VideoGifStore` — `pending_container_loads: Mutex<Vec<(u32, String)>>`, drained by the shell's `tick_video_sessions` — and the same `playback` map/natives (`__lumen_video_play`/`pause`/`seek`/…) once an entry exists. The native `__lumen_video_container_load(nid, src)` is registered **only when a decoder is installed** (`lumen_js::set_video_decoder`, global like `set_video_gif_store`; the shell calls it before any JS context exists), and `canPlayType` is `VideoDecoder::can_play_type` (GIF stays `maybe`) — with no decoder it is `""` and the shim ends in the failure steps. The `ffmpeg-video` feature of `lumen-js` is gone. Trap for tests: the decoder is process-global, so tests that assume «no decoder» (`assigning_src_runs_resource_selection_and_reports_the_failure`, `load_reruns_the_algorithm_with_abort_and_emptied`, `source_children_report_failure_on_the_source_element`, `play_rejects_once_the_resource_is_known_unsupported`, `can_play_type_mp4_empty`) hold `NoDecoder::lock()`, which serializes on `DECODER_TEST_LOCK` and clears the registry; tests of the installed case are `can_play_type_follows_the_installed_decoder` and `native_video_container_load_registers_pending`.
- **`v8_runtime.rs` is a module directory now** (SPLIT-JS4/JS-5, 2026-08-28): the tests live in
  `v8_runtime/tests/`, and the file's tail in `v8_runtime/{history_state,dom_helpers,code_cache,eval,value}.rs`.
  What stayed in `v8_runtime.rs` is the platform init, `V8JsRuntime` with its inherent `impl`s, and
  `install_dom`. Two things a later split of this file has to know, both learnt by measurement rather than
  from the census (`scripts/split_census.py` does not know `macro_rules!` and silently attributes each macro
  to the *preceding* item's span, so its line ranges under-report where a theme begins). A `macro_rules!`
  macro is visible only **below its own definition in source order**, so a region carrying one moves as
  "macro, then its call sites" or not at all; handing it to a sibling module is `pub(super) use <macro>;`
  (a path, order-independent) rather than `#[macro_use]`, and because `macro_rules!` is not hygienic for
  paths, every name the body mentions must be in scope at the **expansion** site — `eval.rs` imports
  `CODE_CACHE` and its neighbours explicitly for exactly that reason. And `use super::*;` in a child
  **chains through the parent's own glob**, so a child sees what the parent glob-imported from a sibling
  without naming it; the converse fails, since a glob the parent needs only for its `#[cfg(test)]` child is
  reported `unused import` — such a name is imported by `tests/mod.rs` itself.
- `QuickJsRuntime: Send + Sync` (enforced by `unsafe impl` + `Mutex`).
- `call_function` pollutes the global namespace with `__lum_args__` only transiently — cleaned up with `delete` after each call.
- `from_rq` maps `Type::Undefined` to `JsValue::Null` (not `Undefined`) — matches the trait docs which say "simple JSON-compatible types".
- rquickjs 0.11 `Function::call` takes `IntoArgs` (fixed-size tuples). Dynamic calls must use the eval workaround until rquickjs adds `Function::apply` or `Rest<T>: IntoArgs`.
- DOM shim: `parentElement` and `children` are defined with `enumerable: false` via `Object.defineProperty`. Prevents `from_rq`'s `obj.props()` loop from serializing these cyclic getters → infinite recursion / stack overflow.
- DOM shim: `Option<T>` in rquickjs maps `None → undefined` (not `null`). All nullable-returning native functions are wrapped with `_lumen_u2n(v)` in the shim to convert `undefined → null` as Web API requires.
- **DOM shim: the same `Option<T>` maps to `null` on the V8 bindings, not `undefined` (BUG-442).** `_lumen_u2n`-wrapped reads are therefore engine-agnostic, but the shim's other idiom — testing attribute *presence* with a bare `_lumen_get_attr(...) !== undefined` — is true for every name on the default engine. Use `_lumen_has_attr(nid, name)` (`dom.rs`, added with BUG-381) for presence; never compare a native's result with `undefined` directly.
- **DOM shim: a shim-level `function` name shadows the same-named Rust native for the whole page.** Both
  live as ordinary properties of the global object, and the shim's own top-level `function` declarations
  are installed after the natives, so a helper called `_lumen_set_selection` silently replaced the native
  that drives `window.getSelection()` (caught by `selection_collapse_to_start` while adding BUG-383; the
  helper is now `_lumen_set_text_selection`). Grep the native registrations before naming a new
  `_lumen_*` helper.
- **DOM shim: reflected IDL attributes live on the interface prototypes, current `value`/`checked` do
  not.** `_lumen_build_element` still owns `value` and `checked` because they are *state* seeded by a
  content attribute (HTML LS §4.10.5.5 dirty-value flag), and an own property shadows the prototype —
  so adding a `value`/`checked` row to the reflection table would be dead code. Everything else belongs
  in the table (`_LUMEN_*` entries near `_lumen_install_reflection`), never as a new own property.
  Since [BUG-1122](../bugs/BUG-1122-FIXED.md) the shared bundle (`_LUMEN_WRAPPER_MEMBERS`) sits on
  `Element.prototype`/`Node.prototype`, i.e. ABOVE every `HTML*Element.prototype`, so a reflection row
  or a hand-written interface accessor now wins over it. Under the BUG-849 layout it sat below and
  swallowed tag-specific members — `HTMLMetaElement.content` for two months
  ([BUG-796](../bugs/BUG-796-FIXED.md)). A member that belongs to one interface still goes on that
  interface's prototype; the shared table is for what every element really has.
- **DOM shim: `Object.defineProperty` that *redefines* an existing property inherits every attribute
  the new descriptor omits — the `false` defaults only apply to brand-new properties (BUG-367).** The
  shim's usual lock-down idiom, copied from `_lumen_make_doctype` (`{ value: nid, enumerable: false }`),
  is written against a freshly `Object.create`d object where the omitted `writable`/`configurable`
  really do default to `false`. Applied to a property that already exists — e.g. `__nid__`, seeded by
  `_lumen_build_element`'s object literal as writable+configurable — the same call flips only
  `enumerable` and silently leaves the property writable. Spell out all four attributes whenever the
  target property may already exist.
- **DOM shim: `_lumen_get_tag_name` is the *internal* upper-cased tag key, `_lumen_get_local_name` is
  the web-visible name (BUG-367).** The former keys `_lumen_html_tag_prototypes` and every
  `=== 'IMG'`-style comparison in the shim, so it must stay unconditionally upper-cased; anything
  surfacing a name to page script goes through `_lumen_qualified_tag_name` (`tagName`/`nodeName`) or
  the `localName` getter, which upper-case only inside the HTML namespace. Never expose
  `_lumen_get_tag_name`'s result to the page directly.
- **DOM shim: `_lumen_dispatch_rich` runs the document-level listeners even for a non-bubbling event.** It stops the ancestor walk on `!event.bubbles` but not the document hop afterwards, so a non-bubbling event dispatched through it still reaches `document.addEventListener(type, …)`. The focus family (BUG-381) needed its own dispatcher for exactly this reason; anything else adding a non-bubbling shell-driven event must not reuse `_lumen_dispatch_rich` as-is.
- **DOM shim: the shell tracks focus by layout box, whose node may be a text node.** Anything exposing `focused_node` to the page must normalise through `_lumen_nearest_element_nid` first — the spec-level focus surface only ever names elements.
- **`internal_globals::seal_internal_globals_v8` must stay the LAST step of `install_dom` (BUG-378).** It hides every internal global (`/^__|^_+lumen/i`) from enumeration and freezes the function-valued ones, so anything registering a native or patching one *after* it either stays visible (a late `register_native` lands as a plain enumerable property again) or fails silently (a late `_lumen_x = wrapper` write hits a read-only slot in sloppy-mode shim code). Only *functions* are frozen: engine state (`_lumen_timers`, `_lumen_loc_parts`, `_lumen_timer_nesting`, `_lumen_last_focused_nid`, `_lumen_document_implementation`) is written by the shim long after the pass and is therefore left writable, hidden only.
- **`WEB_API_SHIM` is evaluated through *indirect eval*, not as a Script, and must not contain a top-level `let`/`const`/`class` (BUG-378).** A Script's `GlobalDeclarationInstantiation` passes `D = false` (ECMA-262 §16.1.7), so the shim's ~250 top-level `var`/`function _lumen_…` would be **non-configurable** global properties — and `enumerable: true → false` is exactly the transition `Object.defineProperty` forbids on a non-configurable property, which is why sealing them was impossible before the switch (247 names stayed visible to `for (k in window)`). Indirect eval's `EvalDeclarationInstantiation` passes `D = true` (§19.2.1.3). The catch: lexical declarations under eval go into a declarative environment that dies with the eval call instead of onto the global object, so a top-level `const` added to the shim would vanish silently — declare shim top-level bindings with `var`. Guarded by `internal_globals::tests::shim_has_no_top_level_lexical_declarations`. Module shims (`rt.eval(X_SHIM)`) still run as Scripts; they are IIFEs, so they declare almost nothing on the global, and what they do declare the pass can only make read-only, not hidden.
- **`eval()` transparently runs scripts ≥512 bytes through a process-wide V8 bytecode cache (PERF-9, `CODE_CACHE`/`compile_cached!` in `v8_runtime.rs`).** The ~94 `install_v8!` module shims (`crate::*::install_*_v8`, each `rt.eval(X_SHIM)`) are `&'static str` constants re-evaluated on every navigation, byte-identical every time — a hit skips reparsing them, execution is unchanged either way. `WEB_API_SHIM` is deliberately excluded: it runs as a string argument to indirect `eval()`, not a `v8::Script` (see the bullet below), so there is no `UnboundScript` to cache. Routing it through the same mechanism would mean compiling it as a plain `Script`, which reintroduces exactly the non-configurable-binding problem the indirect-eval switch (BUG-378) fixed — do not "optimize" `WEB_API_SHIM` this way without first landing BUG-753 (rewrite its top-level bindings as explicit `Object.defineProperty` calls instead of bare `var`/`function`).
- **`surface_api.rs` must never *define* an automation-marker name in order to make it read as `undefined` (BUG-379).** Reading as `undefined` and being absent are different observable states, and automation detectors query the difference (`Object.getOwnPropertyNames(window)`, `'x' in window`, `hasOwnProperty`) — so the old "belt-and-braces" loop that created all 15 markers (`__playwright`, `__webdriver_evaluate`, `__selenium_*`, `_phantom`, `domAutomationController`, …) as non-configurable `undefined`-returning getters made the anti-fingerprint layer a 15-marker fingerprint of its own, unremovable afterwards. Reserving a name also cannot block a foreign `eval` injection: the injected property shows up in `getOwnPropertyNames` either way. Intercepting *writes* needs a `globalThis` proxy, which is a different mechanism. Two consequences for tests: assert page-observable state (`in` / `hasOwnProperty` / `getOwnPropertyNames`), never `typeof x === 'undefined'` (the one form a marker-shaped getter satisfies) and never a source-text scan; and do not let a unit-test harness shadow `globalThis` with a plain `{}` — the pre-fix harness did, so every marker assertion in `surface_api.rs::tests` was measuring a throwaway object instead of the page's global. Related open model question: `navigator.webdriver` is absent here where Chrome and Firefox both expose it as `false` (BUG-754).
- **`navigator.globalPrivacyControl` is derived from the network layer, never set independently (BUG-397, ADR-026).** The property and the `Sec-GPC: 1` request header are two halves of one signal that a page can read separately, so a disagreement between them is itself a fingerprinting bit — exactly what the privacy signal is meant to avoid. Both are wired from `lumen_network::sends_global_privacy_control(HttpProfile)`: the shell pushes it here via `set_global_privacy_control` at startup, and `driver::session::sync_global_privacy_control` re-pushes it whenever `BrowserSession::set_fingerprint_profile` changes the profile at runtime (the HTTP client is rebuilt per request, so the header switches immediately and the JS side must follow). Never add a second way to turn the property on. When the signal is off the property must be **absent**, not `false` — same absent-vs-`undefined` reasoning as the BUG-379 bullet above: the profiles that do not send the header impersonate browsers with no native GPC, and `'globalPrivacyControl' in navigator` is what a fingerprinting script asks.
- `install_dom` must be called before `eval`. Drop the runtime before `Arc::try_unwrap(doc_arc)` — closures hold Arc clones until the runtime is dropped.
- Web Storage closures capture `Arc<Mutex<WebStorage>>` clones — dropped with the runtime. The outer `Arc` in the shell's `ls_storage` map remains the authoritative store; JS mutations are immediately visible in Rust after the closure releases the lock.
- IndexedDB requests defer their data operation to `_idb_dispatch_request` (run once via `req._action`), not to the calling site. Reading `request.result` before the `success` event is therefore always `undefined`; tests and the shell must call `_lumen_idb_flush()` to drain pending events. Synchronous validation (invalid key range → `DataError`, read-only transaction → `ReadOnlyError`) still throws at the call site, before the request is queued.
- **`Runtime::execute_pending_job()` must not be called inside a `ctx.with(...)` closure.** `ctx.with` holds a context borrow; calling a `Runtime` method re-enters it and panics in `rquickjs-core safe_ref.rs`. In `sw_worker.rs` the rule is: fire the JS event inside `ctx.with`, then drain microtasks via `flush_jobs(&rt)` *outside* it, then read results in a second `ctx.with`. Globals persist across separate `ctx.with` calls on the same context, so multi-step promise resolution (e.g. `respondWith(...).then(r => r.text()).then(t => global = t)`) works by draining between the fire and the read.
- Service Worker execution threads (`sw_worker::spawn_sw_worker`, PH3-20) have an isolated `ServiceWorkerGlobalScope`: their `caches`/`atob`/`btoa` are native-backed (real base64), and their `fetch` is cache-first only (no network in Phase 1). A SW serves only responses already present in the shared `CacheBackend` the page cached — `cache.addAll()` cannot pull from network inside the SW.
- **A native that signals "error"/"overflow" via a `u32::MAX` sentinel and relies on the shim's `nid < 0` (or similar signed) check is a V8 trap (BUG-457).** `IntoJsReturn for u32` (`v8_compat.rs`) widens via `self as f64`, so `u32::MAX` becomes the *positive* `4294967295.0` on V8 — the check silently never fires. This "worked" on rquickjs only by accident: its FFI truncates `u32` through a signed 32-bit intermediate, turning `u32::MAX` into `-1`. Any native meant to return a negative sentinel must be declared `-> i32` (or `i64`) and return the literal negative value, never `u32::MAX`/`as u32`.
- **`v8_runtime.rs::from_v8` is cycle/depth-guarded (BUG-633, 2026-08-05).** It walks `is_array()`/`is_object()` branches while tracking ancestor `get_identity_hash()`es on the current path — a repeated hash returns `JsValue::String("[Circular]")` instead of recursing, and an absolute cap (`FROM_V8_MAX_DEPTH = 64`) truncates non-cyclic-but-pathologically-deep values the same way. Any JS value converted through this boundary is attacker/page-controlled (`eval`/`get_global`/`call_function` completion values), so an unbounded recursive walk over it is a crash primitive — a self-referencing object (e.g. `testharness.js`'s `test.eventExpectations_.test_ === test`) drove the old unguarded walk deep enough that a GC triggered mid-recursion failed V8's `isolate_->IsOnCentralStack()` invariant and killed the whole process with `V8_Fatal`, uncatchable by `TryCatch`. Any new recursive V8-value walk added to this file needs the same guard, not just `from_v8`.
- **`el.value` on `<input>`/`<textarea>` is document-backed, not a JS shadow (BUG-441, 2026-08-04).** The shim's accessor pair goes through the `_lumen_get_dirty_value` / `_lumen_set_dirty_value` natives into `Document::dirty_values`, because layout and form submission read the value from the document and cannot see a JS-side map. The old `_input_values[nid]` map survives only for the control kinds that do not have a document-side value (`<select>` picks, `<option>`), so a fix for one of those must not be «copied» to the text-entry path. The setter deliberately leaves the `value` content attribute alone — it is the default value `defaultValue`/`form.reset()` restore — and `HTMLFormElement.reset()` clears the document-side entry via `_lumen_clear_dirty_value`.
- **`el.checked` is document-backed too (BUG-444, 2026-08-30) — and the `checked` content attribute is no longer where it lives.** The `checked` accessor pair in `_LUMEN_WRAPPER_MEMBERS` (`web_api_shim_mid.js`) goes through `_lumen_get_dirty_checked`/`_lumen_set_dirty_checked` into `Document::dirty_checkedness`, for the same reason `value` does: checkbox painting, `:checked`/`:indeterminate` matching, form submission and constraint validation all read it from Rust, and a native click writes it from Rust. Consequences inside the shim: `defaultChecked` became one plain reflection row (`['defaultChecked', 'checked', 'bool']`) and the BUG-383 `_lumen_default_checked` snapshot map with its `_lumen_capture_default_checked` helper is **gone** — do not reintroduce a JS-side default-checkedness shadow, it could never see the native-click path that made it necessary. `_lumen_radio_select` unticks siblings via `_lumen_set_dirty_checked(…, false)`, not `_lumen_remove_attr`: writing the attribute on a sibling that already has a dirty flag would be a silent no-op. `form.reset()` clears the entry (`_lumen_clear_dirty_checked`), and so does `_lumen_gc_collect` for a released nid.
- **Cross-boundary GC (`docs/tasks/ph3-gc-js-dom.md`, срезы 1-4, Path A leak sweep, not a tracing cycle collector).** `_lumen_element_wrappers` (`dom.rs`) stores `WeakRef`s, not the wrapper objects themselves — a strong cache would permanently root every wrapper it ever built, so `Document::js_refs` (`lumen-dom`) could never see a real decrement. `_lumen_dom_acquire_ref`/`_lumen_dom_release_ref` natives (`v8_runtime/install/dom_core.rs`) call `Document::acquire_js_ref`/`release_js_ref` from the wrapper-cache get/set path; a `FinalizationRegistry` (`_lumen_node_wrapper_finalizer`, `web_api_shim_mid.js`) calls `release_ref` once V8 actually collects a wrapper. **The `FinalizationRegistry` callback is a `Platform` task, not a microtask** — no `setTimeout`/promise loop runs on `lumen-js`'s dedicated V8 thread to pump that queue, so срез 1/2's refcount wiring alone would have leaked every detached-with-dropped-JS-ref node in a live tab forever (found while building срез 2's test harness; `tc39_proposals.rs`'s `atomics_wait_async_notify_resolves_ok` doc comment independently confirms the same queue sits unpumped elsewhere). `V8JsRuntime::run_gc_pass(level)` (`v8_runtime/runtime.rs`) closes that gap for real code paths: `Isolate::low_memory_notification()` then `Platform::pump_message_loop()`, called from the existing `hibernation.rs` `BackgroundRecent`/`BackgroundOld` tier-transition sites (no new call site added) — `level == 0` (foreground tab) stays a no-op, matching `GcLevel::Soft`'s "never stall a foreground tab" contract. `#[cfg(test)]` `force_gc_for_testing` loops several forced-GC + pump rounds (not the theoretical minimum of one each) to absorb V8's conservative stack scanner occasionally over-retaining an object for one extra pass; `--expose-gc` is gated on `cfg!(test)` (`named_access::apply_v8_test_gc_flag`) so a live page never sees a `gc()` global. See `subsystems/dom.md` for the DOM-side half (`dead_node_ids`/`reclaim_dead_nodes`).
- **A custom element's wrapper is held strongly, every other node wrapper weakly (BUG-1167, 2026-09-28).** A custom element *is* its wrapper — class prototype plus whatever the constructor put on `this` — so once the weak cache let one go, the next `_lumen_make_element(nid)` handed out a plain `HTMLElement` (youtube: `this._attributeToProperty is not a function`). `_lumen_ce_elements[nid]` (`web_api_shim_mid.js`) pins it from the moment the constructor ran and is also the "already constructed" test; `_lumen_ce_failed[nid]` marks a throwing constructor (no reactions, no retry). Reactions must call back on `_lumen_ce_custom_element(nid)`, never on `_lumen_make_element(nid)` or on a wrapper the caller got before the upgrade. The price is that custom element nodes are never weakly reclaimed. **Expandos on a plain node still vanish after GC** once no script variable holds its wrapper — the same weak cache, not yet addressed.
- **Window, document and every node inherit the one `EventTarget.prototype` set of listener methods (BUG-1167, BUG-1123).** DOM §4.4 `Node : EventTarget`: `Node.prototype` → `EventTarget.prototype` (`web_api_shim_mid.js`, after the node members are installed), `Node`'s interface object → `EventTarget`; XHR's base is a real `XMLHttpRequestEventTarget : EventTarget` (`xhr.rs`). ShadyDOM (youtube) copies `EventTarget.prototype`'s descriptors under `__shady_native_*` names, Meta's hyperion walks the chain — both need identity, not look-alike own methods. The engine implementations live in tables the three methods reach through the hook `_lumen_et_platform_impl` (declared in `event_target_shim.js`, shared with workers where it stays `null`): `_lumen_node_et`, `_lumen_shadow_et`, `_lumen_window_et`, `_lumen_document_et`. Window and document are object literals whose own methods the shim calls before their chains exist, so they keep them until the very end of `web_api_shim_tail_b.js`, which moves them into their tables and deletes the own properties. A module that needs to interpose on window listener registration wraps `_lumen_window_et.addEventListener` (see `device_sensors.rs`), never assigns `window.addEventListener` — an own property breaks `window.addEventListener === EventTarget.prototype.addEventListener`. The pure-JS fallback creates an own `_listeners` store on first use, so a detached JS-only node (`new Text()`) or a subclass that skipped `EventTarget.call(this)` still works.
- **`TextDecoder`'s streaming/BOM state lives entirely in the shim, not natively (BUG-357, 2026-08-09).** `_lumen_text_decode`/`_lumen_text_encoding_for_label` (`v8_runtime.rs`, bridging `lumen_encoding::Encoding::from_label`/`decode_to_string_opts`) are plain stateless functions — one call, one complete buffer in, one `String` out. The `TextDecoder` JS wrapper (`dom.rs` `WEB_API_SHIM`) is what reassembles `{stream:true}` chunks (`_pending`, `_lumenTextPendingTailLen`) and enforces that a BOM is only stripped on a stream's first chunk (`_sawInput`, forcing `ignoreBOM=true` on later native calls regardless of the constructor option). A native handle/registry pattern (as used by WebSocket, fetch streaming) was considered and rejected: `lumen_encoding` has no incremental decoder object to hold, so there is no native state to hand JS a handle to. Only 8 encodings recognized (`lumen_encoding::Encoding`'s UTF-8/16/32 + windows-1251/koi8-r/ibm866) — every other WHATWG label (Shift_JIS, GBK, windows-1252, …) is a deliberate `RangeError`, per `docs/plan/tech-stack.md`'s rejection of `encoding_rs`/full label-table porting, not a gap to close later.

- **Custom properties are a snapshot of their own, not part of the computed-style map (BUG-732, 2026-08-10).** `_lumen_get_computed_style` answers standard properties from `V8JsRuntime::computed_styles`; `--`-prefixed names go to `_lumen_get_custom_property` / `custom_properties`, fed by `lumen_layout::collect_custom_properties` → `update_custom_properties` from the same five places that publish computed styles (four in `crates/shell/src/main.rs`, one in `crates/driver/src/session.rs`). The split is deliberate and load-bearing: custom properties inherit, so a `:root` set is one copy-on-write allocation (`CustomProps`) shared by the whole document, and every node inheriting it is handed the *same* `Arc` — merging them into the per-node standard map would re-materialise every variable on every node and multiply the cost of a snapshot the shell rebuilds after every relayout by the number of declared variables. Values arrive already computed (`var()`/`env()` substituted; an unresolvable reference is `""`, i.e. guaranteed-invalid), because the substitution needs the cascade's map and cannot be done JS-side. A new publish site must push both maps or the page sees variables from the previous layout.
- **`Headers` lives inside a closure in `WEB_API_SHIM`, and its Fetch guard is reachable only through two internal globals (BUG-369, 2026-08-10).** The header list and the guard sit in a `WeakMap` private to the IIFE that defines `Headers`, so there is no `_map`/`_key` for a page to read or clobber — but that also means no code outside the IIFE can set the guard, which `Response`/`Request` must do. The IIFE therefore assigns two pre-declared globals on the way out: `_lumen_headers_new(init, guard)` applies the guard *before* filling (the `Response`/`Request` constructors, where `init.headers` has to be guard-checked) and `_lumen_headers_set_guard(h, guard)` applies it *after* (the network path `Response._fromFetchCache` and both `clone()`s, where the header list comes from the wire or from another `Headers` and must be copied verbatim). Getting that order wrong is not cosmetic: filling a `response`-guarded `Headers` drops every `Set-Cookie`, so a network response — or a clone of one — would silently lose its cookies. A second consequence of the closure: a `Headers` instance has **no enumerable own properties**, so any `for..in` over a value that might be a `Headers` (there was one in `fetch()`, reading `Content-Type` out of `init.headers`) now sees nothing and needs an explicit `instanceof Headers` branch. This class now lives in its own file, [`crates/js/src/shim/headers_shim.js`](../crates/js/src/shim/headers_shim.js) (`crate::dom::HEADERS_SHIM`), spliced into both the page shim and the service-worker global scope (BUG-748, 2026-09-18) — the two used to diverge on an independent, poorer mini-shim.

- **`Response`/`Request` share one closure, and everything the rest of the shim needs from their slots goes through two named globals (BUG-370, 2026-08-10).** They were rewritten together, not separately, because they share the Body mixin (`installBody(proto, stateOf)` installs the identical seven members on both prototypes — divergence between them is now structurally impossible) and the same private-slot shape (`RSTATE`/`QSTATE`, one `WeakMap` each). Two consequences to know before touching this block. **(1)** Nothing outside the closure can reach a slot, so the network path and `fetch()` go through `_lumen_response_from_fetch_cache(status, statusText, headers, url)` and `_lumen_body_source(obj)`. The first replaced `Response._fromFetchCache(...)` *plus* an external `resp.url = url` — with `url` now a getter, that assignment would fail silently in sloppy mode, which is exactly why the URL became a factory parameter. The second exists because `Request.body` is now a `ReadableStream` (the Body mixin), while `fetch()` needs the raw string/`FormData`/bytes the constructor was handed. **(2)** The public `Response` constructor rejects states the shim itself has to build — status 0, `type: 'error'`, immutable headers — so `error()`/`redirect()`/`clone()` and the network factory all go through `rawResponse(slots)` (`Object.create(Response.prototype)` + `RSTATE.set`) instead. Guard ordering carries over from BUG-369 unchanged: `_lumen_headers_new` guards *before* filling, `_lumen_headers_set_guard` locks *after*, and `Response.redirect()` needs the second form because an `immutable` guard would reject its own `Location` write. A test can no longer fabricate a Response by assigning private fields onto `Object.create(Response.prototype)` — drive the real path (a mock `JsFetchProvider`) instead; the BUG-703 regression test was rewritten that way.
- **`DOMException` reaches a page only through `install_dom`, and its constructor is `(message, name)` — never the other way round (BUG-373, 2026-08-10).** The class does not exist in V8; `v8_runtime.rs` evaluates `DOM_EXCEPTION_POLYFILL` as one step of `install_dom`, so a module shim installed on its own — which is how every `install_*` unit test stands one up — has no `DOMException` at all and every `throw new DOMException(...)` inside it degrades to a `ReferenceError`. That is why a test asserting *anything* about a rejection has to eval `crate::v8_runtime::DOM_EXCEPTION_POLYFILL` first (`filesystem_access::tests_v8::with_fsa_for` does), and why it must use that constant rather than a hand-written `function DOMException(msg, name)` twin: the argument order is exactly what such a test is checking, and a stub would only prove itself. The order is uniform across `dom.rs` (~20 sites) and every module shim; `filesystem_access.rs` was the one file that wrote the name first, in all nine of its sites, so a swap is a whole-file habit rather than a slip — grep a shim as a unit, not line by line.
- **`Node.contains`/`compareDocumentPosition` walk arena node ids, never wrapper identity (BUG-732, 2026-08-10).** `_lumen_tree_nid` maps a receiver to its `__nid__`, and the live `document` literal to `_lumen_root_nid`. Identity-based walking is wrong here twice over: `document` is an object literal with no `__nid__`, and `documentElement.parentNode` answers `_lumen_make_element(root)` — a wrapper for the document root node, not the `document` object — so a `parentNode` walk comparing with `===` reports `document.contains(el) === false` for every element on the page. The same literal is not wired to `Node.prototype` (see `hasChildNodes`, BUG-327), so both methods also exist as own properties on it; anything else added to `Node.prototype` needs the same duplicate or it will be missing on `document`.
- **`Node.prototype` reaches most nodes, but FOUR node shapes are prototype-less literals and need an own copy of anything added there (BUG-377, 2026-08-10).** The BUG-732 note above names `document`; there are three more. `_lumen_make_document_fragment` and `_lumen_make_shadow_root` end with a bare `return frag`/`return sr` — no `Object.setPrototypeOf`, unlike `_lumen_build_element` (BUG-322), `_lumen_make_character_data`, `_lumen_make_processing_instruction` and `_lumen_make_doctype` (BUG-314/321), which all wire a real chain. `_lumen_build_detached_document` *does* have a chain (`Object.create(Document.prototype)`) but must still override, for the opposite reason: a document with no browsing context would otherwise inherit the *live* page's answer. So the checklist for a new `Node` member is five sites, not one: `Node.prototype` + those four. `Node.baseURI` is the worked example — one accessor plus four own copies, three delegating to `_lumen_document_base_url()` and the detached document answering `'about:blank'` like its neighbouring `URL`/`documentURI`.
- **The five-site checklist above is not hypothetical — `getRootNode` was the third `Node` member found missing on the `document` literal ([BUG-599](../bugs/BUG-599-FIXED.md), 2026-09-09), after `hasChildNodes` (BUG-327) and `compareDocumentPosition` (BUG-732), and it cost more than WPT points: react-dom calls it on the app container, which under a Next.js App Router *is* `document`, so hydration died with `Minified React error #446`. Two things generalise. **(1)** The gap is invisible to `grep "getRootNode"` — the method existed twice (wrappers, `DocumentFragment` literal), so the only reliable check for "does the live `document` answer X" is `typeof document.X` in a running isolate, not a source search; a bug report saying "missing entirely" can be two-thirds wrong. **(2)** A member whose answer depends on the *tree walk* (not just on `this`) needs a third site nobody lists: the walk itself. `_LUMEN_WRAPPER_MEMBERS.getRootNode` climbs `_lumen_get_parent` and returns `_lumen_make_element` for whatever it stops on — but `Document::attach_shadow` allocates the `ShadowRoot` **with no parent** (host→root lives only in the `shadow_roots` map, and the one binding exposed for the reverse direction, `_lumen_get_shadow_root_host`, reads that same absent `parent`), so a node inside a shadow tree stops on the shadow root and gets a plain `Element` wrapper with `host === undefined` instead of a `ShadowRoot`. That half is [BUG-1045](../bugs/BUG-1045-FIXED.md) and is not a one-liner: it needs a nid → shadow-root/host binding first.
- **The live `document`'s children are arena edges — the *opposite* of the detached document — and the walk that reaches them dies one shape further out than the checklist names ([BUG-557](../bugs/BUG-557-FIXED.md), 2026-09-09).** Three things worth carrying forward. **(1)** `_lumen_root_nid` is `lumen_dom::Document::root()`, a real arena node, so `document.removeChild`/`insertBefore`/`replaceChild` are one native call each on that id — do **not** reach for `_lumen_build_detached_document`'s `_children` array (BUG-415 note below): that array exists because a *detached* document has no arena backing for the document→child edge, and mirroring it on the live document would give one tree two disagreeing views. The two shapes look alike and share almost no implementation; that is correct, not duplication to be refactored away. **(2)** The five-site checklist in the BUG-377 note undercounts by one for anything a *walk* touches. Completing the `document` literal was not enough for `for (n = document.firstChild; n; n = n.nextSibling)` — the walk stopped on step one, because in standards mode `document.firstChild` is the **doctype** and `_lumen_make_doctype` had no `nextSibling`. That wrapper is reachable only through the document, so every `typeof document.X` audit reports the document complete while the walk through it is still broken; audit the *first child*, not just the receiver. **(3)** The live `document` still deliberately has **no** `__nid__` — ~60 sites in the shim read `x.__nid__ !== undefined` as "this is an element-shaped node" and would start treating the document as one if it grew one. `TreeWalker`/`NodeIterator` rooted at `document` used to read `root.__nid__` directly and traverse nothing as a result ([BUG-1046](../bugs/BUG-1046-FIXED.md), fixed 2026-09-21 by routing `_root_nid`/`_cur_nid`/`_NodeIterator._ensure` through the existing `_lumen_tree_nid(...)` helper instead of adding the property).
- **The shim's `<base href>`-aware base URL has exactly one implementation, `_lumen_document_base_url()`, and every consumer delegates to it (BUG-377/BUG-383).** It computes HTML LS §4.2.3 (first `<base href>` resolved against the document URL, else the document URL) and backs `url`-kind IDL reflection, `fetch()`, `new Request()`, `Worker`/`SharedWorker` script URLs and now `Node.baseURI`. Adding a second `<base>` walk anywhere is how `el.href`, `fetch('rel')` and `node.baseURI` start disagreeing on one page. Note this holds only *within* the shim: the engine's own subresource resolution (`ResourceBase::resolve`, shell) ignores `<base href>` entirely and therefore already disagrees with all of the above — [BUG-752](../bugs/BUG-752-OPEN.md).
- **A navigating global accessor must NOT also be listed in the `var window = {…}` literal (BUG-376, 2026-08-10).** The end of `WEB_API_SHIM` copies every own property of the `window` literal onto `globalThis` and then repoints `window = globalThis` (BUG-280). The copy loop splits by descriptor kind: accessors go through `defineProperty`, plain values through assignment (`globalThis[k] = d.value`) — and that assignment is a `[[Set]]`, so it *runs* a setter already defined on `globalThis`. `location` is the first global whose setter has a side effect (it navigates), so leaving `location: location` in the literal fired a full navigation to the current URL on every page load. Neither branch is usable for such a property: the value branch invokes the setter, and the `defineProperty` branch throws `TypeError` against the `configurable:false` descriptor that `[LegacyUnforgeable]` requires. The property is therefore defined once, directly on `globalThis`, and omitted from the literal — `window.location` still resolves because `window` *becomes* `globalThis` a few lines later. Any future unforgeable/side-effecting global (`document`, `top`, `origin` — see BUG-587) needs the same treatment.
- **`Location` component setters delegate to a throwaway `URL`, and the engine's own URL commit bypasses them entirely (BUG-376, 2026-08-10).** `location.pathname = '/x'` builds `new URL(_lumen_loc_href)`, writes the component through `URL.prototype`'s setter, and navigates to the resulting `href`. This is deliberate reuse, not indirection: `URL.prototype` already owns every parsing/percent-encoding/re-serialization rule (BUG-375), and a second URL writer in the shim would drift from it. It also gets the ignore-cases right for free — a write the URL Standard drops (opaque path, invalid scheme, non-numeric port) leaves `href` unchanged, so nothing navigates and the object never half-applies. The mirror-image constraint: `_lumen_location_update`, which the engine calls to commit a navigation, writes **only** the backing vars (`_lumen_loc_parts`/`_lumen_loc_href`/`_lumen_loc_hash`). Before the fix it wrote `location.protocol = …` and friends — the same slots a page wrote — which is precisely why a page write updated a field and navigated nowhere; routing it through the new setters instead would turn every committed navigation into a fresh navigation request.
- **The two CSS Typed OM maps must never share a reader, and the class hierarchy is what enforces that (BUG-387, 2026-08-10).** `element.attributeStyleMap` reflects the inline `style=""` attribute; `element.computedStyleMap()` reflects the resolved cascade. Both live in `typed_om_api.rs::TYPED_OM_SHIM`, and the inheritance runs the spec's way (Typed OM L1 §6): `StylePropertyMapReadOnly` is the base — it *is* what `computedStyleMap()` returns — and the mutable `StylePropertyMap` extends it. Which source a map reads is fixed by the `__computed__` flag on the **subclass prototype**, not by the caller, so a member added to the base cannot silently inherit the wrong backing store. That is exactly what went wrong before: the computed map subclassed the inline one, inherited `_lumen_get_style_property`, and answered `undefined` for every property that came from a stylesheet. The computed side deliberately calls the *same* two natives `getComputedStyle` does (`_lumen_get_computed_style` for standard properties, `_lumen_get_custom_property` for `--`-names, per the BUG-732 split above), so the two APIs cannot drift; the corollary is that everything limiting `getComputedStyle` limits this map identically — the `computed_style_to_map` whitelist ([BUG-472](../bugs/BUG-472-OPEN.md)); on the `InProcessSession` path the snapshot is now refreshed synchronously on read when stale (CSSOM-4, [BUG-493](../bugs/BUG-493-FIXED.md), `FlushHandles::maybe_flush` in `v8_runtime/style_flush.rs` — `_lumen_get_computed_style_entries` is one of its three call sites), the live shell still only sees the last layout-pass snapshot. Iteration has its own pair of natives (`_lumen_get_style_entries` / `_lumen_get_computed_style_entries`), both returning a **name-sorted** JSON array of `[property, value]` — both sources are `HashMap`s, so without the sort the iteration order of one page would differ between runs. `_css_property_key` (`v8_runtime.rs`) is the one place that decides the lookup key: a `--`-prefixed name passes through verbatim because custom-property names are case-sensitive, everything else is folded to kebab-case — all four inline bindings use it, and they have to agree or `set('--Foo')` and `get('--Foo')` land on different keys.

- **The detached document's child edge is a JS array, not an arena link — every `Node` member added to it has to bridge that one hop by hand (BUG-415, 2026-08-22).** `_lumen_build_detached_document` builds real arena nodes (`_lumen_create_element`, so children carry `__nid__` and mutate through the ordinary element wrappers), but the document→child edge itself has no arena backing: it lives in the builder's `_children` array. Two consequences that bit in order. **(1)** An inherited `Node.prototype` member that walks `parentNode` answers wrong rather than throwing — `contains` reported `false` for the document's own subtree, because the topmost child's `parentNode` is `null`. Same shape as the live `document` gotcha in the BUG-732 note above, different missing link. **(2)** Wrapper identity is *not* a usable child key: `_lumen_make_element` mints a fresh wrapper on every access, so `_detached_child_index` compares by identity first and falls back to `_lumen_tree_nid`. The pre-insert step (`_detached_adopt`, DOM 4.2.3) has to detach from *both* worlds — an arena parent via `_lumen_remove_child`, this list via `splice` — and `insertBefore` must re-read the reference index afterwards, since removing the inserted node from this same list can shift it. Related: `head`/`body` are rooted at the **html element**, which HTML LS 3.1.4 defines as the document element only when it is `html` in the HTML namespace; the `body` setter deliberately appends to the document element regardless, so a non-`html` root legitimately takes the child while the getter keeps answering `null`. That namespace test is only as good as the arena's `Namespace` enum, which cannot hold an arbitrary URI — [BUG-830](../bugs/BUG-830-FIXED.md).
- **`WEB_API_SHIM` is five consts, and two of them are the worker's copy of the page scope (BUG-401, 2026-08-11).** `dom.rs` keeps `WEB_API_SHIM_HEAD` / `EVENT_TARGET_SHIM` / `WEB_API_SHIM_MID` / `PERFORMANCE_SHIM` / `WEB_API_SHIM_TAIL`; `web_api_shim()` concatenates them **in source order**, so V8 still compiles the same single program with one hoisting scope — the split is invisible to the shim's own code and a reordering would break it (`Object.create(EventTarget.prototype)` before `EventTarget` exists). The two extracted blocks are exactly the ones WHATWG exposes in a `WorkerGlobalScope` (`EventTarget` is `[Exposed=*]`, `Performance` is `[Exposed=(Window,Worker)]`), and `worker_exposed_shim()` hands them to `worker::install_worker_scope_globals_v8`, which **all three** worker flavours call — `install_worker_globals_v8` (dedicated), `install_shared_worker_globals_v8`, `install_sw_globals_v8`. Anything else the page and a worker must share belongs in a sixth const evaluated from that one function, not in a second hand-written copy: the page's `Performance` had just been rebuilt as a real `EventTarget` subclass (BUG-400) and a private worker twin would have drifted from it immediately. Two consequences. **(1)** A block moved into a shared const must not depend on anything the page shim defines *after* it at top level — `PERFORMANCE_SHIM` calls `_perf_observer_notify` (`PerformanceObserver`, page-only) through a `typeof` guard for this reason; the guard is a no-op for the page and the whole reason `performance.mark()` works in a worker. **(2)** The worker's `_lumen_now_ms` native is registered per worker runtime and, with `--deterministic` on, freezes/advances in lockstep with the page's `Math.random`/`Date.now` patch instead of staying wall-clock — freezing only `performance.now()` would fake a determinism the scope does not have, which is why the fix threads `worker::WorkerDeterminism` down to `install_worker_scope_globals_v8` and runs the exact same `crate::deterministic_patch_script` there ([BUG-768](../bugs/BUG-768-FIXED.md), fixed 2026-09-24).
- **A `WorkerGlobalScope` (dedicated and shared) now has `self.close()`, `fetch()`, `XMLHttpRequest`, and an `importScripts()` that resolves relative/path-absolute targets over the network too ([BUG-778](../bugs/BUG-778-FIXED.md), [P1] 2026-08-23).** `close()` is a new native, `_lumen_worker_self_close`, that flips a per-worker `WorkerCloseFlag` (`Arc<AtomicBool>`, `worker::WorkerCloseFlag`); `run_worker_thread_v8`/`run_shared_worker_thread_v8`'s message loop polls it before every `rx.recv()` and stops servicing tasks once set (HTML LS §10.2.3/§10.2.4 "close a worker"). `fetch()`/`XMLHttpRequest` are a new shared JS shim (superseded by WORKER-1 срез 5: now `worker_net::WORKER_NET_SHIM` over the page's `Response`/`Request`, bytes instead of base64 — see the `[Exposed=Worker]` entry above), `worker::WORKER_NET_SHIM` (evaluated as its own IIFE right after each flavour's own globals shim, so both `install_worker_globals_v8` and `install_shared_worker_globals_v8` reuse the identical `Headers`/`Response`/`fetch`/`XMLHttpRequest` source) over one new native, `_lumen_worker_net_fetch(url, method, headers_flat, body_b64)` — `worker::worker_net_fetch_json`, called through `JsFetchProvider::fetch_request` the same way the page does, no `fetch_bypassing_sw`-style self-interception concern the way `sw_worker.rs` has. Base64/UTF-8 codecs in `WORKER_NET_SHIM` are self-contained rather than calling `atob`/`btoa`, because the shared-worker scope has never had those (only the dedicated worker registers them, as scoped natives for the throwing WHATWG Infra behaviour). `importScripts()` gained the same network-fetch fallback `resolve_import_url` (now `pub(crate)`, no longer requiring `data:`/`blob:lumen/`) already gave the classic worker-script fetch, resolved against a new global, `_lumen_worker_base_url` — for a dedicated worker this is the URL its own `Worker()` constructor already computed for the classic-script fetch, now threaded one step further into `_lumen_create_worker(script, base_url)`; for a shared worker, `_lumen_sw_connect(key, script, base_url)`. This is what closes WPT-RUN-6's largest single TIMEOUT mechanism (BUG-778's own extension note): wptrunner's `.worker.html`/`.any.worker.html`/`.any.sharedworker.html` wrapper opens with a bare path-absolute `importScripts("/resources/testharness.js")`, which needs exactly this base-URL resolution to reach the network at all. `SharedWorkerGlobalScope.importScripts('blob:lumen/…')` is still unsupported — unlike the dedicated worker, a shared worker has no per-instance mirror of the connecting page's `_object_url_store` (`WorkerBlobStore`) — not a regression, since the previous unconditional `throw` covered that case too.

- **`XHR_SHIM` is its own `rt.eval` outside `WEB_API_SHIM`, so a page-level fix does not reach it, and it must survive a context that has no DOM at all (BUG-780, 2026-08-23).** `XMLHttpRequest.prototype.open` had kept its URL verbatim for the five months `fetch()` had been resolving relative URLs against the document base (BUG-347) purely because `xhr.rs` is evaluated separately — the mechanical consequence is that any future URL/base/headers fix in `dom.rs` has to be checked against every standalone shim (`xhr.rs`, `worker.rs`'s `WORKER_NET_SHIM`, `sw_worker.rs`'s own mini-`Headers`) rather than assumed global. The resolution call is guarded by `typeof _url_resolve === 'function' && typeof _lumen_document_base_url === 'function'` rather than made directly: `WEB_API_SHIM` does install before `XHR_SHIM` on the page path, but this shim is also evaluated where no DOM was installed (its own unit-test runtimes), and an unguarded call there would abort the whole shim's evaluation instead of degrading to the previous behaviour. The URL is resolved in `open()`, not in `send()` — XHR §4.5.1 step 6, because `responseURL`, `abort()` and the CORS checks all read the already-resolved URL, and because the base must be the one in force at `open()` time (a `<base href>` appended afterwards must not retro-actively move a request that is already open, which `xhr_open_uses_base_element_in_force_at_open_time` pins down).
- **"Report the exception" inside a worker is a JS-side model, and the top-level script reaches it only through a Rust parameter ([BUG-813](../bugs/BUG-813-FIXED.md), [P1] 2026-08-24).** HTML LS §8.1.3.6 → §10.2.6 puts the worker's own scope *first*: `onerror` (OnErrorEventHandler — the five legacy arguments, cancelled by returning `true`) and `addEventListener('error')` (a real `ErrorEvent`, cancelled by `preventDefault()`), and only an uncancelled error travels to the owning `Worker`. Three non-obvious pieces. **(1)** The scope's `ErrorEvent` is a *local* class, `worker::WORKER_ERROR_EVENT_SHIM`, evaluated by `install_worker_scope_globals_v8` for all three flavours — it is **not** a slice of the page shim the way `EVENT_TARGET_SHIM`/`PERFORMANCE_SHIM` are, because the page's `Event` hierarchy lives in `WEB_API_SHIM_MID`, which pulls in `document`/`window`. Consequence: inside a worker `errorEvent instanceof Event` is `false`. It also carries `Symbol.toStringTag`, without which `Object.prototype.toString` answers `[object Object]` and every `assert_class_string` fails. **(2)** The top-level script is evaluated by Rust, so it cannot reach a shim-local function: `V8JsRuntime::eval_and_report_via`/`eval_module_at_and_report_via` take the reporter's *name* as a parameter (`_lumen_report_exception` for a page, `_lumen_report_worker_exception` for a worker, `_lumen_worker_exception_reporter` for a shared one, that last being the cross-shim global `WORKER_NET_SHIM` already used). Routing through Rust rather than wrapping the script body in `try`/`catch` is what keeps the real thrown value and `v8::Message`'s structured location, and leaves top-level `let`/`const`/function declarations in the global scope. The same commit folded `eval_and_report`'s two copy-pasted `v8::Message` blocks into the macro that already served the module path, now `report_exception_via!`. **(3)** A classic worker script is compiled with no resource name, so `v8::Message` and `Error.stack` both say `<anonymous>`; the reporter substitutes the scope's own `location.href`, since every frame of such a stack belongs to that script. A re-entrancy guard sends an exception thrown *by* an error handler straight to the parent instead of firing `error` again — neither recursion nor the bare `catch(e) {}` swallow. `SharedWorker` diverges from a dedicated worker at exactly this last step ([BUG-905](../bugs/BUG-905-FIXED.md), [P3] 2026-09-19): it has no single owning client, so HTML LS §10.2.6 stops a *runtime* exception at the worker's own scope regardless of cancellation — only a top-level *parse/load* failure (`_lumen_worker_error_cancelled` never becomes a `bool`, since the reporter never ran) still reaches every connected client, and as a plain `Event` rather than an `ErrorEvent`.
- **A worker's event loop is its thread's `recv_timeout`, not a timer thread — and the §8.6 nesting clamp is what makes that safe ([BUG-815](../bugs/BUG-815-FIXED.md), [P1] 2026-08-24).** A worker has no task-queue infrastructure of its own: `run_worker_thread_v8`/`run_shared_worker_thread_v8` are the whole event loop, so the only place a deadline can be honoured is the wait on the incoming-message channel. Each turn calls `worker::run_worker_tasks(&rt)`, which evaluates `_lumen_worker_run_tasks()` — flush everything due, answer with the ms until the next deadline or `-1` — and the loop then blocks on `recv()` (`None`) or `recv_timeout(d)` (`Some(d)`), treating a timeout as "wake the timer, go round". Three consequences worth knowing before touching it. **(1)** The timers live in `worker::WORKER_TIMERS_SHIM` (source: `shim/worker_timers_shim.js`), a single shared const evaluated as its own IIFE by *both* flavours right after their globals shim — the previous stubs were the same code copy-pasted into `worker_global_shim` and `SHARED_WORKER_GLOBAL_SHIM`, which is how the shared half stayed broken through several dedicated-worker fixes. It reads its exception reporter lazily off `globalThis._lumen_worker_exception_reporter` precisely so one source can serve two scopes with different reporters (BUG-813). **(2)** `setInterval(fn, 0)` re-arms itself as *already due*, so without the HTML LS §8.6 nesting clamp (`nesting > 5 && delay < 4` → 4 ms, with the nesting level incremented on every repeat as the spec's step 12 requires) `_lumen_worker_run_tasks` would never return and the thread would never reach `recv_timeout` again. The clamp is a liveness property here, not a fidelity detail. **(3)** `queueMicrotask` has a queue of its own, drained before the first timer and after every callback; the old stub pushed a microtask onto the *front of the timer queue*, which ordered the common case right but made a microtask queued from inside a callback wait for the next flush. Not covered: `sw_worker.rs` keeps its own synchronous `setTimeout` stub — a service-worker scope has no loop to yield to. **(4) One timer per `eval`, and the wait asked in an `eval` of its own (WORKER-1 slice 2, 2026-09-23).** V8 runs promise reactions only when the *outermost* `eval` returns (microtask policy `kAuto`), so a single JS function that runs timers and then computes the next deadline sees the world *before* any `.then()` those timers resolved: a timer armed from a reaction was invisible, the loop answered `-1` and the worker slept until the next message — forever (`WritableStream` whose sink awaits `delay(0)` stalled after one write; ~300 WPT `streams` worker subtests). `run_worker_tasks` therefore calls `_lumen_worker_run_one_task(turnStart)` in a Rust loop (a checkpoint between tasks, HTML §8.1.7.3) and then `_lumen_worker_next_wait()`. The `turnStart` bound replaces the clamp as the liveness guard for self-rearming zero-delay timers. `_lumen_worker_run_tasks` still exists for the message-dispatch eval strings, which already run inside a larger eval and share its limitation.
- **The Web Audio graph renders for real, in the shim, and every callback but one is a task ([BUG-828](../bugs/BUG-828-FIXED.md), [P1] 2026-08-25).** `web_audio.rs`'s `OfflineAudioContext.startRendering()` used to hand back an all-zero `AudioBuffer` of the right length ("Phase 0: immediately resolve with a silent buffer"); it now runs a pull-based traversal from `destination` in 128-frame render quanta. Four pieces worth knowing before touching it. **(1)** The render lives in the JS shim, not in Rust: there is no native audio graph to move it into, the graph objects are all JS, and the only native this module registers (`_lumen_audio_tick_time`) is now a no-op kept for embedders. **(2)** A node caches its output under a monotonic quantum id (`_qid`), which is both the fan-out optimization and the cycle guard — `_pull` claims the slot with silence *before* recursing into the node's inputs, so a feedback loop reads zeros on the second visit inside one quantum instead of recursing forever. **(3)** `AudioParam` keeps its automation events verbatim and compiles them into segments on first read (`_build`/`_segValue`, §1.6.3), invalidated by every scheduling call; the `value` getter answers the timeline's value at `context.currentTime`, which during a render is the start of the quantum being processed — i.e. the spec's `[[current value]]` without a separate slot to keep in sync. A node connected *into* a param is summed onto the curve in `_fill`. **(4)** `_wa_task` queues every page-facing callback (`ended`, `complete`, the `suspend()` promise) as an event-loop task — BUG-808's rule — and falls back to an inline call when `setTimeout` does not exist, which is the case in every DOM-less runtime (`--dump-*`, SVG rasterization, this module's unit tests) and is how those tests read a rendered buffer at all, since V8 drains microtasks only at the end of a script and a `.then` therefore never runs mid-`eval`. **The one deliberate exception is `statechange`**, still dispatched synchronously although the spec queues it: this engine pumps timers only when it redraws, so on a static page a task waits up to a second and the handler for the `running` transition reads `closed` — measured with the probe's own control variant. Not implemented, and not silently: no FFT (`AnalyserNode.get*FrequencyData` return the floor; the time-domain half is a real ring buffer), no decoder (`decodeAudioData` still returns a second of silence), `DynamicsCompressorNode`/`PannerNode`/`ConvolverNode`/`AudioWorkletNode` pass their input through, and a realtime `AudioContext` renders nothing — its `currentTime` advances off a quantized wall clock purely so `start`/`stop` scheduling and the realtime `ended` timer have a clock to hang on. **Privacy note ([BUG-908](../bugs/BUG-908-FIXED.md), fixed 2026-09-19):** the rendered `AudioBuffer` now carries ADR-007 Layer 4's ±1e-7 per-session+origin noise, baked in once at render completion (`_waApplyNoiseToBuffer`, not on every `getChannelData()` call, so the spec's "same object every call" identity still holds) and reused per-call for `AnalyserNode.getFloatTimeDomainData`/`getFloatFrequencyData`. A script-authored buffer (`createBuffer()` + `copyToChannel()`) is never touched — only implementation-computed render output is a fingerprint surface. `LUMEN_DISABLE_AUDIO_NOISE` turns it off for WPT's exact-equality `webaudio/*` tests — `docs/automation.md` §Flags.

- **Compression Streams: a real streaming codec** ([BUG-846](../bugs/BUG-846-FIXED.md),
  [P1] 2026-08-25, new `crates/js/src/compression.rs` + `WEB_API_SHIM` in `crates/js/src/dom.rs`).
  The shim used to accumulate every chunk and call a one-shot native at `flush`, so a
  `reader.read()` before `writer.close()` never resolved — three WPT files timed out on exactly
  that shape. Four things worth carrying:
  - **Where the state had to live.** The spec's transform algorithm produces output *per chunk*,
    which a `bytes -> bytes` native cannot express — it has nowhere to keep the codec between
    calls. So the codec is host-side, in a `thread_local` registry keyed by an opaque `u32`
    handle (the `subtle_crypto` `CryptoKey` shape; a V8 isolate is single-threaded and each
    worker owns its thread). Natives: `_lumen_cs_new`/`_lumen_cs_push`/`_lumen_cs_finish`/
    `_lumen_cs_free`, each answering a status-prefixed byte array. The old one-shot pair and
    `dom.rs::_decompress_status_prefixed` were deleted with their last caller.
  - **Why decompression uses two different flate2 APIs.** `deflate`/`deflate-raw` run on the
    low-level `flate2::Decompress`, because only it reports `Status::StreamEnd` explicitly —
    `write::ZlibDecoder::finish()` cannot tell "the adler32 trailer never arrived" from "the
    stream ended", which is why a truncated body used to decode as a success. `gzip` stays on
    `write::GzDecoder`, whose `finish()` verifies CRC32 + ISIZE itself; re-deriving the gzip
    header parse (FEXTRA/FNAME/FCOMMENT/FHCRC) would only risk the very cases
    `decompression-corrupt-input` checks.
  - **`zio::Writer` dumps its staging buffer at the START of the next call.** Every `write::*`
    wrapper does, so the bytes a `write` produced are not in the sink `Vec` when it returns —
    a full gzip stream pushed in one chunk answered with zero bytes and only surrendered them at
    `finish`, i.e. the exact symptom being fixed, surviving on one format of three. An empty
    `write(&[])` performs the dump and nothing else (`compression::pump`).
  - **Order matters when a stream both produces and fails.** Junk past the end of a stream must
    enqueue what was decoded *before* erroring: `ReadableStreamDefaultControllerError` resets the
    queue, so "error, then enqueue" loses the chunk a standing `read()` was owed
    (`decompression-extra-input`). Hence the third status, `TRAILING_JUNK`, rather than folding
    it into the error.
  - **Contract shift to know:** the *compressor* streams too, so the first gzip chunk is its
    header. A reader must concatenate all chunks (WPT's `concatenate-stream.js` pattern) — four
    of this file's own unit tests read only the first chunk and had to be rewritten; they passed
    for two formats of three while doing so.
  - Measured A/B over the whole vendored `compression` category (Windows, dev-release):
    187/322 subtests and 16/19 harness OK → **242/322 and 18/19**. Residual is brotli (absent —
    a quarter of the category) plus `SharedArrayBuffer` chunks the engine cannot tell from an
    ordinary buffer. `compression-bad-chunks` gained 15 PASS and still went OK → ERROR, on a
    defect of its own: an unhandled-rejection report fired at the end of a *microtask* instead of
    the task ([BUG-918](../bugs/BUG-918-FIXED.md), fixed 2026-08-26 — the category is **19/19**
    harness OK now, at the same 242/322 subtests).
  - **Residual:** a stream abandoned without `close()` and without an error leaks its codec until
    the runtime dies — the shim's `TransformStream` has no `cancel` hook and neither the writer's
    `abort` nor the reader's `cancel` reaches the transformer. Bounded by one document.

- **Where "notify about rejected promises" happens** (`crates/js/src/v8_runtime.rs`, HTML LS §8.1.7.3 step 4). 2026-08-26, [BUG-918](../bugs/BUG-918-FIXED.md).
  - `lumen_promise_reject_callback` only *queues* into `PENDING_UNHANDLED`/`PENDING_HANDLED`; the dispatch is `drain_promise_rejections`, called from the V8 thread loop right after `V8Command::Run(job)` returns. That is this engine's microtask-checkpoint boundary: with the isolate's auto microtask policy V8 drains the queue before an API call that entered JS returns, so a job handing control back means the checkpoint is over.
  - **The boundary is the job, not the microtask.** Deferring via `Isolate::enqueue_microtask` (what this did until BUG-918) puts the flush *into* the queue it is supposed to run after: enqueued from the synchronous `Promise.reject`, it runs ahead of the `await` continuation queued later, so a handler attached one `await` on — the ordinary `promise_test` shape — arrived too late and the page got a report it does handle.
  - **`rusty_v8` 150.1.0 has no binding for `Isolate::AddMicrotasksCompletedCallback`** — the hook Node.js uses for exactly this. `grep MicrotasksCompleted` over the crate's `src/` is empty; only `perform_microtask_checkpoint` and `enqueue_microtask` are bound. Do not go looking for it before checking the version in `crates/js/Cargo.toml`.
  - Every JS entry point of a runtime funnels through `V8Command::Run`, including the ones with no event loop behind them (`--dump-*`, SVG rasterization, unit tests) — which is why the flush lives there and **not** in `_lumen_timers`: nothing pumps timers in those runtimes, and the `[unhandled-rejection]` stderr line's diagnostic value (BUG-703) was proven precisely there.
  - Consequence for a unit test: the report lands *after* the `eval` that queued it, so a flag set by an `unhandledrejection` listener must be read in a **second** `rt.eval` (see `bug918_*` in `dom.rs`).

- **`<details>` state and the `toggle` event** (`crates/js/src/dom.rs`, HTML LS §4.11.1). 2026-08-25, [BUG-851](../bugs/BUG-851-FIXED.md).
  - `open` **is** the element's state, so exactly one place changes it and exactly one place reports the change. Everything funnels through the §4.11.1 *attribute change steps* (`_lumen_details_open_changed`): the `open` property, `setAttribute`/`removeAttribute`/`toggleAttribute`, the `<summary>` activation behaviour, the parser's markup and the shell's native mouse click.
  - The hook is a pair of wrappers over `_lumen_set_attr`/`_lumen_remove_attr` (the same shape `_mo_notify` uses one thousand lines above), narrowed by `name === 'open' && tag === details`. Writing the attribute through any *new* helper therefore cannot silently bypass the event — which is what went wrong before: the only dispatch site was a `click` listener on `document` that also flipped the attribute, so a scripted `summary.click()` flipped it twice and a script write to `open` reported nothing.
  - `toggle` is a **queued task**, written straight into `_lumen_timers` with `nesting: 0` (the `_ro_schedule_initial`/`_lumen_fire_hashchange` pattern — the §8.6 4 ms clamp is about timer nesting, not about a task the engine queues on the page's behalf). Nothing is delivered by the statement after a write; a unit test must call `_lumen_tick_timers()`.
  - A second change before the task runs **replaces** it rather than queueing another (`_details_toggle_pending` keeps the pending record's `oldState` and takes the new `newState`), so `open = true; open = false` in one turn yields one `closed` → `closed` event.
  - Three paths need their own entry point, and each exists for a reason the others cannot serve: `_lumen_details_open_scan()` runs from `_lumen_apply_ready_state('interactive')` because markup never passes through the write hook (the [BUG-826](../bugs/BUG-826-FIXED.md)/[BUG-838](../bugs/BUG-838-FIXED.md) shape); `_lumen_details_native_toggled(nid, wasOpen)` is called by the shell *after* it has flipped the attribute itself, because the flip must be in the document before the `relayout_form()` that follows (ADR-016 M2.2c-3); `_details_known_open` records the state the machinery has accounted for, which is what keeps the scan from re-reporting an element a script already moved.
  - Related boundary, one function over: `_lumen_activation_target` treats `<a>`/`<area>` as activatable **only with an `href`** — HTML LS §4.6.1 makes an href-less anchor a placeholder, neither a hyperlink nor interactive content — so a click inside `<summary><a>…</a></summary>` reaches the summary. The old document listener walked ancestors itself and never consulted that table, so removing it exposed the gap.
  - Not covered: `<details>` dispatches no `beforetoggle` at all; a `preventDefault()` on a native click does not stop the shell's flip (the native path never reads the dispatch result).

- **`HTMLFrameElement` and its sub-document accessors sit on the prototype, not on the element ([BUG-854](../bugs/BUG-854-FIXED.md), 2026-08-25).** The interface is generated by the same block as `HTMLAreaElement`/`HTMLTrackElement`, `FRAME` is mapped in `_lumen_html_tag_prototypes`, and all eight IDL attributes of HTML LS §16.3.3 are ordinary `_lumen_install_reflection` rows. `contentDocument`/`contentWindow` read the same bridge registry `<iframe>` uses (`frame_bridge.rs`, BUG-480 slice 2) but are defined on `HTMLFrameElement.prototype` rather than patched onto each element the way `iframe_element.rs` does: a `<frame>` written by the parser never passes through a `createElement` hook, so a per-element patch would cover exactly the case that matters least. That structural difference used to have a visible consequence — `frame.src` returned the resolved absolute URL `[ReflectURL]` asks for while `iframe.src` returned the raw attribute, because `iframe_element.rs`'s per-element own property shadowed the (correct) prototype row; fixed by removing the duplicate own property ([BUG-920](../bugs/BUG-920-FIXED.md)).

- **Разбор числового значения содержимого атрибута живёт в ДВУХ зеркалах, и они обязаны отвечать одинаково** (`_lumen_parse_integer`, `crates/js/src/shim/web_api_shim_tail_b.js` ↔ `lumen_dom::attr_int`, `crates/engine/dom/src/attr_int.rs`). 2026-08-30, [BUG-452](../bugs/BUG-452-FIXED.md).
  - Через JS-зеркало читаются `<canvas>`-размеры (`_lumen_canvas_dims`), вся таблица отражения `long`/`ulong` (`_lumen_define_reflection`) и рукописный `tabIndex`; через Rust-зеркало — intrinsic-размер `<canvas>` в layout (`box_tree.rs`). Расхождение видно не как ошибка, а как несогласованная страница: `<canvas width="100.999">` укладывался боксом 300 CSS px и одновременно отвечал `canvas.width === 100`. Поэтому таблица ожиданий вендоренных WPT `2d.canvas.host.size.attributes.*` продублирована в тестах ОБОИХ зеркал — это не дублирование, а единственное, что ловит их дрейф.
  - **Хвост игнорируется, а не отвергается.** §2.4.4.1 шаг 8 собирает ASCII-цифры и возвращает, поэтому `'100em'`/`'100.999'`/`'100#!?'` → 100, а `'0x100'` → **0**. Прежний комментарий в шиме («deliberately stricter than `parseInt`, which would accept '12px'») записывал поведение самой функции как правило — строже `parseInt` здесь и есть дефект. Эталон, с которым стоит сверяться: `tests/wpt/html/dom/reflection.js::ReflectionTests.parseInt` — реализация тех же шагов в самом WPT.
  - **Пропуск пробелов — только ASCII** (TAB/LF/FF/CR/SPACE, Infra §4.6). `String.trim()` и `str::trim()` шире: они едят U+00A0, на котором спека обязана дать ошибку разбора.
  - **Границы диапазона — правило ОТРАЖЕНИЯ (§2.6.2), а не разбора.** Сам разбор верхнего предела не имеет; вне 0…2147483647 (`ulong`) отражается ДЕФОЛТ, а не насыщение. Два следствия: границу надо ставить в каждом месте отражения отдельно (в таблице её не было, и `tabIndex` — рукописный аксессор — мимо неё), и `<div tabindex="2147483648">` при этом остаётся ФОКУСИРУЕМЫМ (атрибут разобрался успешно, флаг фокуса ставит разбор, а не диапазон), поэтому его `tabIndex` — 0, а не −1.
  - **У сеттера и у атрибута правила РАЗНЫЕ.** Аргумент сеттера идёт через приведение WebIDL (`ToNumber` + усечение), значение атрибута — через §2.4.4.1: `el.tabIndex = '3px'` → 0, тогда как `tabindex="3px"` → 3. Разбор строки в сеттере делает их одинаковыми и этим ломает обе стороны.
  - Нативный бэкинг-стор canvas сохраняет свой `clamp(1, MAX_CANVAS_DIM)` (`canvas2d.rs`) — нулевой холст легален и просто не имеет пикселей, но растеризатор нулевого протяжения не видит. Это деталь аллокации, и она **не должна** быть наблюдаемой из JS; клампы `< 1` в `_lumen_canvas_dims` были попыткой выразить её на уровне IDL и стоили `width="-100"` ответа `1` вместо дефолта.

- **`document.styleSheets`/`<style>`/`<link>.sheet`/`CSSStyleSheet`/`CSSRule`-иерархия, только чтение** (CSSOM-1, `docs/tasks/p1-cssom-1-stylesheets.md`, 3 среза, 2026-09-03; closes the read half of [BUG-471](../bugs/BUG-471-FIXED.md)/[BUG-746](../bugs/BUG-746-FIXED.md)).
  - `V8JsRuntime::stylesheet_nodes: Arc<Mutex<Vec<lumen_css_parser::StylesheetNodeEntry>>>` mirrors the `computed_styles` pattern: `update_stylesheet_nodes()` fills it in `run_scripts_with_dom` right after `install_dom` (before the first script, BUG-443 order) and again when the cascade rebuilds post-script. Frames/bfcache/docking/hibernation get an empty registry, same fallback `LayoutSource::stylesheet_nodes` already uses.
  - The registry type is canonical in `lumen_css_parser` (not shell-local as the срез 2 plan assumed) — `crates/js` cannot depend on `crates/shell` (layering), and `lumen-css-parser` is the shared sibling of both.
  - Rust natives live in `crates/js/src/v8_runtime/install/stylesheets.rs` (6 natives: `_lumen_stylesheet_owner_nids`/`_disabled`/`_rule_count`/`_rule_json`/`_media_child_count`/`_media_child_json`), serializing each rule/media-rule to JSON via `serde_json::json!`.
  - JS side introduces `_lumen_make_indexed_list` (`web_api_shim_mid.js`, next to `_lumen_make_range`) — a shared Proxy helper for index-addressed object lists, used by both `CSSRuleList` and `StyleSheetList`; each JS object re-reads Rust state by index on every access, so object identity is **not** stable across reads (`sheet.cssRules[0] !== sheet.cssRules[0]`, a deliberate simplification, no wrapper cache).
  - `<style>`/`<link>.sheet` is a prototype getter in `web_api_shim_tail_b.js` next to `_lumen_install_reflection`, **not** on the shared `_LUMEN_WRAPPER_MEMBERS` table (that shadowing shape is the BUG-920 class of defect).
  - Tests: `crates/js/src/dom/tests/v8_cssom_stylesheets.rs` (7 tests, `V8JsRuntime` directly, no real `<link>` fetch).
  - **BUG-493 (P6, 2026-09-25): the registry is reconciled with the DOM on read, and CSSOM edits reach the painted cascade.** `v8_runtime/sheet_sync.rs::SheetSync::sync` walks the tree (shadow roots included — their owners are kept out of `document.styleSheets` via `shadow_owned`) whenever `DomTouched::epoch` (bumped by `record_dom_touch*`) moved; a `<style>` whose text is unchanged keeps its entry so `insertRule` edits survive, a changed one is re-parsed and its `CssomDeltaLog` entries dropped (`cssom_epoch` bumped). `.sheet` goes through `index_for_owner` (no walk when the node is already registered, connected and text-equal) and is cached per element wrapper — CSS-in-JS compares `tag.sheet` by identity. The `CSSStyleSheet` wrapper is keyed by owner `nid`, not registry index. `patched_cascade` lays the edit log onto the shell's text-built cascade (a `<style>` filled only by `insertRule` merges whole); the shell reads it through `persistent_js::CascadeFeed`, cached UI-side by `set_js_ctx` in both engine-thread modes — **under the engine thread (default) `Lumen::js_ctx` is `None` on the UI thread**, so anything `refresh_dynamic_css` pulls from the page must come through that handle, not `js_ctx` (adopted sheets were silently skipped for the same reason until this fix). Tests: `crates/js/src/dom/tests/v8_bug493_sheet_registry.rs`.
  - Out of scope, срез 1 of CSSOM-5 below covers part of this: `new CSSStyleSheet()`, `stylesheet.disabled` writes. Still out of scope: `insertRule`/`deleteRule`, a writable `CSSStyleDeclaration` on a `CSSStyleRule`, `@import`/`@font-face`/`@supports` as `CSSRule`.

- **`new CSSStyleSheet()`/`.replaceSync()`/`.replace()`/`document.adoptedStyleSheets`/`shadowRoot.adoptedStyleSheets`/`.insertRule()`/`.deleteRule()`** (CSSOM-5, done 2026-09-06, [BUG-897](../bugs/BUG-897-FIXED.md)) — the write half of CSSOM-1 above.
  - **Separate registry, not a `stylesheet_nodes` entry.** A constructed sheet has no owning DOM node, so it cannot share that registry's index space (rebuilt from document order). `V8JsRuntime::constructed_stylesheets: Arc<Mutex<Vec<ConstructedStylesheet>>>` (`install/constructed_stylesheets.rs`) is indexed by construction order instead; the JS wrapper carries that index as a hidden own property (`_lumenSheetIdx`, non-enumerable, set once by `_lumen_make_constructed_style_sheet`).
  - **`adoptedStyleSheets` is a THIRD registry** — `V8JsRuntime::adopted_stylesheets: Arc<Mutex<HashMap<u32, Vec<u32>>>>` keyed by an opaque scope id the JS side alone interprets (`_LUMEN_ADOPTED_DOCUMENT_SCOPE` sentinel `u32::MAX` for `document`, a shadow root's own `nid` for its own list). Rust never distinguishes the two; it just stores whatever key it is given.
  - **This is what makes `shadowRoot.adoptedStyleSheets` survive BUG-877** (`_lumen_make_shadow_root` rebuilds a fresh wrapper object literal on every `host.shadowRoot` read) — for this one property only, because the state lives in Rust keyed by `nid`, not on the wrapper itself. Every other shadow-root expando still resets on rebuild.
  - **Validation, not `instanceof` alone.** `document.styleSheets[i]`/`element.sheet` (CSSOM-1, read-only) objects pass `x instanceof CSSStyleSheet` — same global constructor, same `.prototype` — but were never constructed, so they carry no `_lumenSheetIdx`. `_lumen_adopted_sheet_ids` (`web_api_shim_mid.js`) checks both; a read-only sheet handed to `adoptedStyleSheets =` throws `TypeError` same as `null`/a plain object would.
  - **Cascade wiring (срез 2).** `V8JsRuntime::document_adopted_fingerprint`/`document_adopted_stylesheet` (`constructed_stylesheets.rs`) let the shell pull the document scope's enabled sheets in list order; `refresh_dynamic_css` (`crates/shell/src/relayout.rs`) and `page_pipeline.rs::parse_and_layout` compare the fingerprint each relayout and rebuild only on change, the same shape as `inline_style_fingerprint` (BUG-743). Plain `Mutex` reads, no cross-thread `Isolate` spawn — not the BUG-976 shape. Shadow-root scopes are **not** read here: Lumen has no shadow-scoped cascade at all (`extract_style_blocks` doesn't descend into shadow trees either), so a shadow root's own `<style>` is in the same boat as its `adoptedStyleSheets`.
  - **`insertRule`/`deleteRule` (срез 3).** The actual splice is [`lumen_css_parser::Stylesheet::insert_rule`]/`delete_rule` (`crates/engine/css-parser/src/parser.rs`) — every rule-list mutation is confined to that one file by a workspace-scanning gate (`every_stylesheet_mutation_in_the_workspace_announces_itself`), so the natives here only resolve the registry entry (`Arc::make_mut` — cheap, no other owner holds the `Arc` past a transient read) and translate `Result<_, CssomRuleMutationError>` into the sentinel-return convention this module already used for `_lumen_set_adopted_stylesheets` (no exception path through `reg!`'s natives). `insertRule`'s text must parse to exactly one style rule or `@media` block and nothing else, or it is `SyntaxError` — other rule kinds (`@font-face`, `@import`, …) are not yet `cssom_rules()`-representable, so `insertRule` cannot add them either. Reaches the cascade through the same fingerprint as replaceSync/disabled, no new wiring needed.
  - Tests: `crates/js/src/dom/tests/v8_cssom5_constructed_stylesheets.rs` (25 tests, `V8JsRuntime` directly); rule-splice edge cases (index shifting, media interleaving, syntax/index rejection) are unit-tested directly on `Stylesheet` in `crates/engine/css-parser/src/parser/tests/revision.rs`.
  - Out of scope: a writable `CSSStyleDeclaration` on a `CSSStyleRule`, `@import`/`@font-face`/`@supports` as `CSSRule`, `document.styleSheets`' own read-only sheets still lack `insertRule`/`deleteRule` (separate registry, CSSOM-1/2), shadow-scoped cascade.

- **CSSOM для at-правил и вложенных правил (CSSOM-10, 2026-10-21, [BUG-1455](../bugs/BUG-1455-FIXED.md))** — заменяет плоские `_lumen_stylesheet_*`/`_lumen_constructed_*` нативы правил единым деревом.
  - **Источник истины — `lumen_css_parser::cssom_tree::CssomTree`**, лежит в `Stylesheet.cssom` (лениво строится из `source()`, `PartialEq` его игнорирует). Узел: `id` (глобальный `AtomicU32`), `RuleKind`, прелюдия, декларации, дети, `raw` (точный исходный срез нетронутого узла). Вложенность не теряется: `#y{color:red; & b{}}` — один `CSSStyleRule` с `cssRules`. Неизвестные at-правила живут в дереве как `Opaque` (ради `to_source`), но не видны в `cssRules`.
  - **Правки идут только через дерево** (`Stylesheet::cssom_insert_rule/delete_rule/set_prelude/set_decls`, ошибки `IndexSize/Syntax/HierarchyRequest/NotFound`): после правки типизированные коллекции пересобираются `parse(tree.to_source())` с СОХРАНЕНИЕМ `source` — `entry_is_current` в `sheet_sync.rs` сравнивает его с текстом `<style>`. Быстрый путь: вставка в конец корня без `@mixin` — `merge_from(parse(node))` (CSS-in-JS вставляет тысячи правил). `@mixin` остаётся на старых `_lumen_stylesheet_mixin_*` по индексу в `cssom_rules()` (`mixin_cssom_index`/`sync_mixin_node`).
  - **Синхронизация каскада:** `CssomOp::TreeEdit` в журнале; `sheet_sync::patched_cascade` подменяет `[start,end)` текста листа в `source()` каскада на `cssom_source_text()` (с конца к началу, один `parse`). Пустой `<style>` с `@layer` в дереве вставляется в позицию в тексте (порядок слоёв), остальные пустые — `merge_from` в конец. `child_list_gen` у `<style>` (смена текста на тот же) пересоздаёт лист — правки CSSOM отбрасываются, как в браузерах.
  - **Нативы:** `install/cssom_tree_natives.rs` — `_lumen_cssom_{children,rule_json,insert,delete,set_style,set_prelude}(constructed, idx, …)`, общие для владельческих и конструируемых листов. JS (`web_api_shim_mid.js`): иерархия `CSSRule → CSSGroupingRule → CSSConditionRule → CSSMedia/Supports/ContainerRule`, `CSSStyleRule extends CSSGroupingRule`, `CSSLayerBlockRule`/`CSSLayerStatementRule`/`CSSScopeRule`/`CSSNestedDeclarations`/`CSSImportRule`/… ; кэш обёрток `Map<id, WeakRef>` на лист даёт идентичность (`cssRules[0].cssRules[1].parentRule === cssRules[0]`).
  - **Формат `cssText` — как у Chrome** (многострочный для групп и правил с детьми; пустое `sel { }`; вложенный селектор без `&` сериализуется с неявным `& `, внутри `@scope` — без него, относительно `:scope`). `replace()/replaceSync()` конструируемого листа отбрасывает `@import` (`Stylesheet::cssom_drop_imports`).
  - Ловушка: `cssom_rules()` знает только `Style/Media/Mixin` — `@layer`/`@scope`/… в нём нет. «Лист пуст?» для правленого листа проверять по дереву (`patched_cascade`: `tree_edited && !cssom_tree().rules.is_empty()`), иначе пустой `<style>` с единственным `insertRule('@layer …')` не попадёт в каскад.
  - Тесты: `crates/engine/css-parser/src/cssom_tree/tests.rs`, `parser/cssom_api.rs`, `crates/js/src/dom/tests/v8_cssom10_tree.rs`, `sheet_sync.rs::tree_edit_tests`.

### Engine/shim traps (moved out of `CLAUDE.md` 2026-09-03)

These were loaded on every session regardless of the task; they only matter when you touch the JS
runtime or the shim. Read them before a JS/Web-API change.

- **`document.all` is falsy and `== null` BY DESIGN — never test it, or anything derived from it,
  with `||`, `!x` or `!= null`.** The wrapper `_lumen_make_html_all_collection` returns carries V8's
  undetectable bit, so `wrapped || fallback` throws the *successful* result away and silently installs
  the fallback (exactly the bug that made the first version of `document.all` detectable again).
  `!== undefined && !== null` is the only check the `[[IsHTMLDDA]]` slot does not lie to
  ([BUG-1057](../bugs/BUG-1057-FIXED.md)).
- **An undetectable V8 object must also be callable.** `ObjectTemplate::MarkAsUndetectable()` without
  `SetCallAsFunctionHandler()` is not a degraded object — V8 CHECK-fails (`Check failed:
  !IsUndefined(obj->GetInstanceCallHandler())`, `api-natives.cc`) while instantiating the template and
  takes the process with it.
- **A patch to the `v8` crate's `binding.cc` does nothing in a normal build.** `build_binding()` runs
  only under `V8_FROM_SOURCE`; every ordinary build links the prebuilt `rusty_v8.lib` from denoland's
  CI, so a new C wrapper there is simply absent at link time. When a V8 API has no `rusty_v8` binding,
  check whether the *V8* symbol is already in that library (`grep -oa '<Name>[A-Za-z0-9_@?$]*'
  target/<profile>/gn_out/obj/rusty_v8.lib`) and bind it locally — that is what
  `crates/js/cpp/undetectable.cc` does — instead of forking the crate.

- **A per-feature shim outside `WEB_API_SHIM*` is its own `rt.eval` that a page-shim fix never reaches.**
  `xhr.rs`, `audio_element.rs`, `video_bindings.rs`, `web_audio.rs`, `worker.rs`,
  `broadcast_channel.rs`, … each install their own JS. The same defect has been fixed three times in
  different modules for exactly this reason (relative-URL resolution in `fetch`, then XHR, then
  `sendBeacon`). Before assuming a fix landed everywhere, grep the other shims for the same shape.
- **A JS shim function installed after the realm's `_lumen_native_sweep()` prints its source, not
  `[native code]`.** The single registry (`shim/native_registry_shim.js`, FINGERPRINT-JS-REGISTRY,
  replaced the `native_tostring_shim.js` + `native_mask_shim.js` pair) installs the
  `Function.prototype.toString` facade inside the shim concat but runs its one reachability sweep
  only when Rust evals `dom::NATIVE_REGISTRY_SWEEP` — page: tail of `install_dom` before the BUG-1811
  preload and the BUG-378 seal; workers: last step of each run path before the worker script
  (`worker.rs`/`shared_worker.rs`/`sw_worker.rs`), i.e. *after* nested `Worker`,
  `OffscreenCanvas` and WebSocket binds — moving an install past that point leaves its functions
  unmasked. Functions created later still (frame-bridge facades, per-call shim objects like
  `video_element.js`'s `TextTrackList`) must self-register through the
  `_lumen_native_register(fn, kind, key)` hook on the internal container `__lumen_C` — bare-name
  lookup works inside `with (container)` closures even after the seal. The authoritative coverage
  check is `scripts/probe_native_api.py` (page + dedicated + shared worker realms, zero non-native
  platform functions); a getter that caches onto `this` also runs on prototypes during the walk, so
  prototype-polluting getters (`textTracks` cached `__lumen_text_tracks` on
  `HTMLMediaElement.prototype`) both leak internals and dodge the sweep's enumeration.
- **`_LUMEN_WRAPPER_MEMBERS` (`crates/js/src/dom.rs`) sits on a prototype BELOW the interface
  prototypes**, so anything declared there outranks every `_lumen_install_reflection` row and every
  hand-written `HTML*Element.prototype` accessor. A tag-specific member in that shared table silently
  swallows the same-named IDL attribute of every other interface — that is how `meta.content` answered
  `undefined` while `getAttribute('content')` worked. Nothing tag-specific belongs in it. The same
  shadowing shape (a module's own `Object.defineProperty` outranking a correct `_lumen_install_reflection`
  row) previously hit `iframe.src`, fixed by deleting the duplicate own property ([BUG-920](../bugs/BUG-920-FIXED.md)).
- **A `thread_local!` set inside an `install_*_v8` function and read inside one of the natives it
  registers reads back its DEFAULT** — the installer and the native's invocation run on different OS
  threads (measured: `ThreadId(2)` vs `ThreadId(3)`). Compute the value once before
  `rt.register_native` and capture it **by value** in a `move` closure, the way `offscreen_canvas.rs`
  does; never round-trip install-time state through a thread-local.
- **A JSON payload crossing the engine↔shim boundary must be encoded the way the receiver reads it.**
  `fire_popstate` embedded a JSON object bare into a call whose shim side ran `JSON.parse` on it, so
  *every* traversal delivered `state: null` — and it went unnoticed for months because `null` is the one
  value that round-trips through that confusion unchanged. A working `null` proves nothing about any
  other value.
- **Queue a callback the shim makes on the page's behalf as a task, do not dispatch it inline.** WPT
  arms its `EventWatcher` *after* the triggering call, so a synchronous event is actively worse than
  none (measured −2 subtests synchronously against +1 as a task). The deliberate exception is
  `statechange` in `web_audio.rs`: this engine pumps timers only when it redraws, so on a static page a
  task waits up to a second.
- **Anything added to a JS prototype must be non-enumerable** — `web-animations`'
  `style-change-events.html` builds one subtest per `Object.keys(Animation.prototype)` entry, so an
  enumerable helper invents failing subtests named after engine internals.
- **`Lumen::js_ctx` is `None` in a live window.** Since ADR-023 the engine thread is on by default and
  `set_js_ctx` deposits the handle in *its* state, so code reading `self.js_ctx` directly silently does
  nothing. Go through `route_task_js`/`route_query_js`, or `Lumen::clone_js_ctx` when a router's single
  `FnOnce` will not do. A sub-document's runtime is reachable by neither — call `eval_js`/
  `eval_js_value` on the frame handle.
- **`lock_document_bounded` is the only bounded-wait lock in `crates/js`**, and it exists because a
  window `load` handler runs *concurrently* with the UI thread's own pass over the document (measured:
  3.9 ms of contention). Any new `try_lock` on a JS-visible path inherits that race — a name lookup
  that declines instead of waiting turns into a `ReferenceError` in `load` handlers and nowhere else.
- **Anything that changes the stylesheet set from Rust must move `inline_style_fingerprint` or
  `stylesheet_link_fingerprint`** (`doc_extract.rs`) — since [BUG-443](../bugs/BUG-443-FIXED.md) the
  cascade is built *before* the document's scripts and rebuilt only on a fingerprint mismatch, so a new
  path that adds a `<style>`/`<link>` without touching either is invisible to the rebuild.
- **`--screenshot`, `--dump-display-list` and the live window each write the page's display list by
  their own path**, and frame content is spliced in on *every* write. A fourth path added without the
  splice silently shows the grey `<iframe>` placeholder (that is how `--screenshot` shipped without it).
  The pixel goldens do not cover frames at all: `lumen-driver` builds its own display list and
  `run.py`'s pages contain no `<iframe>`.
- **`cloneNode` never re-arms a resource-loading element's "already started" tracking — except `<style>`,
  fixed by [BUG-967](../bugs/BUG-967-FIXED.md).**
  `_lumen_resource_track` (`web_api_shim_mid.js:8159`) — the map `appendChild`/`insertBefore` consult to
  know a freshly inserted `script`/`link`/`track`/`source`/`style` needs to fetch — is populated only
  from `document.createElement`/`createElementNS`. A clone (`cloneNode`, or `<template>.content.
  cloneNode(true)`) goes through the native `_lumen_clone_subtree` instead and was never added. BUG-967
  taught the three clone/import call sites to walk the cloned subtree and register any `<style>`
  descendant the same way (`_lumen_track_cloned_style_blocks`) — deliberately `<style>`-only, since it is
  the one kind here with no spec "already started" flag to preserve across a clone. `<script>`/`<track>`/
  `<source>` are still invisible to every per-element JS-side load trigger when they arrive via a clone.
  `<link>` survives this regardless, because the shell separately rewalks the whole document tree for
  hrefs on every cascade pass (`collect_link_hrefs`) — `<script>`/`<track>`/`<source>` have no such
  full-tree fallback.
- **Mutating a connected `<script>`'s `src`/`type` re-runs "prepare a script" — fixed by
  [BUG-968](../bugs/BUG-968-FIXED.md).** `_lumen_resource_pending` still models the spec's *original*
  one-shot "already started" gate (`_lumen_script_started`, set by `_lumen_script_prepare` step 12) and is
  untouched by this fix — it is a *different* flag, `_lumen_script_started`, that whatwg/html#10188 (2026)
  needs re-armed. `_lumen_set_attr`/`_lumen_remove_attr` (`web_api_shim_tail_b.js`) now chain into
  `_lumen_script_attr_changed` (`web_api_shim_mid.js`) for every `src`/`type` write, which — only on an
  already-connected `<script>` — deletes `_lumen_script_started[nid]` before calling `_lumen_script_prepare`
  again, so step 1's "already started" check does not bounce the legitimate re-entry back out as a no-op.
  Covers both shapes from WPT-RUN-6 срез 55/57: an already-valid `src` reassigned, and a `src` set for the
  first time on a script that had none at connection.

- **DOM shim: `fetch()` is asynchronous by default** (PERF-14, 2026-09-24; before it the default was
  synchronous and only a live `AbortSignal` or the shim-internal `_lumenAsync` opted out — BUG-1013).
  `_lumen_fetch` (`web_api_shim_mid_b3.js`) sends every request through the worker-thread bridge
  (`_lumen_fetch_async_*`) and registers its `poll` closure in `_lumen_fetch_inflight`;
  `_lumen_fetch_pump` settles the finished ones. Who pumps: the live loop via `_lumen_tick_timers`
  (every tick; `_lumen_request_wakeup(now+2)` keeps the loop awake while anything is in flight), and the
  headless one-shot modes (`--screenshot`/`--trace-nav`/`--dump-*`/`--print-to-pdf`/IPC) via
  `V8JsRuntime::settle_pending_fetches`, called by `page_pipeline::settle_headless_fetches` right after
  the page's (and each frame's) scripts, gated on `HEADLESS_ONE_SHOT`, bounded by 10 s — the bound a
  long-polling page needs. That settle loop runs no timers, on purpose: headless never ran them.
  The one synchronous leftover is an `AbortSignal.timeout(ms)` signal (its deadline is a native thread on
  the cancellable bridge). `_lumenAsync` is now a no-op. Script-inserted `<script src>` still *execute*
  in insertion order (`_lumen_script_exec_queue`, `web_api_shim_mid.js`) though their fetches overlap —
  the order they had while the transport was synchronous.
- **Push API (`push_api.rs`) srez 1 — persisted natives, 2026-09-21.** `install_push_api_v8` now
  takes `Option<Arc<dyn lumen_core::ext::PushBackend>>` and registers `_lumen_push_subscribe`/
  `_lumen_push_get`/`_lumen_push_unsubscribe` via `register_native`/`into_v8_fn2`/`into_v8_fn6`
  (the `storage_manager.rs`-style standalone pattern, not the `install_dom` mega-closure's `reg!` —
  this module needs no raw `v8::Scope`). `getSubscription()` reads the backend, not an in-memory
  field, so a subscription survives the JS context being torn down and rebuilt (see
  `subsystems/storage.md`'s `PushStore` entry for the storage side). Key material (`p256dh`/`auth`)
  round-trips through the native call as base64 (`_push_ab2b64`/`_push_b642ab` in the shim, over
  `btoa`/`atob`) — still mock zero-filled bytes, real ECDH P-256 is срез 2. `install_dom`'s
  `push_backend` parameter reaches every call site (mirroring `cache_backend`'s position exactly),
  but no live tab constructs a real backend yet — see `docs/tasks/ph3-push-api.md` срез 1's "not
  done" note before assuming subscriptions persist across a real page reload (tab wiring and
  real ECDH keys landed in later срезы, still same file). Срез 3 (2026-09-21) makes
  `PushManager.permissionState()`/`subscribe()` read `lumen_core::ext::PushBackend::
  push_permission_state`, backed by `lumen_storage::Permissions`/`PermissionKind::Push` — default
  `"prompt"`, never the former hardcoded `"granted"`; `subscribe()` rejects with
  `DOMException(..., 'NotAllowedError')` when `"denied"`, still proceeds on `"prompt"`. **Срез 5
  (2026-09-21) — SW dispatch.** `lumen_core::ext::SwWorkerHandle::tx` widened from a fetch-only
  channel to `SwWorkerMessage` (`Fetch`/`Push`/`PushSubscriptionChange`) — the SW's V8 isolate
  stays owned by its one thread, so delivery has to go through the same channel `dispatch_fetch_v8`
  already used, not a second entry point. `sw_worker.rs::_sw_fire_push(payloadB64)` builds a
  `PushEvent`/`PushMessageData` (`.text()`/`.json()`/`.arrayBuffer()`/`.blob()`, base64 over the
  same conveyor as the rest of the file) and runs the registered `push` handlers;
  `_sw_fire_push_subscription_change` mirrors this for `PushSubscriptionChangeEvent`
  (`oldSubscription`/`newSubscription`). `push_api.rs::_lumen_push_deliver_test(origin, scope,
  payloadB64)` is the test/mock entry point standing in for a real push service: decode → `PushBackend::
  push_deliver` (срез 4's RFC 8291 decrypt) → `push_take_pending` → `SwWorkerMessage::Push` via
  `SwWorkerStore`. `pushsubscriptionchange` has no real trigger (no push service to rotate a
  subscription), so the stand-in is a second `subscribe()` call for an `(origin, scope)` that
  `push_get` already finds subscribed — the *first* `subscribe()` for a pair never dispatches.
  `install_push_api_v8` gained a third parameter, `sw_worker_store: Option<SwWorkerStore>`; `None`
  (headless/no SW) makes both dispatch paths safe no-ops, same shape as the other push natives.
- **SVG DOM по WebIDL (BUG-1093, 2026-10-01).** `svg.rs`: значимые типы SVG — на WeakMap-слотах с аксессорами на прототипе; `shim/svg_idl_shape.js` + сгенерированная `shim/svg_idl_table.js` (`scripts/gen_svg_idl_table.py` из `tests/wpt/interfaces/SVG.idl`) доводят каждый интерфейс до формы WebIDL и добавляют отсутствующие члены как живое отражение атрибутов. Новый SVG-интерфейс/атрибут: правь IDL-вход и перегенерируй таблицу, не пиши аксессор руками. `svg/idlharness.window.html` — 1709/1709.
- **Inline-`style` `anchor()`/`anchor-size()` (GAP-ANCHORCSSOM-S2, 2026-10-03, BUG-563).** `_lumen_canonicalize_longhand` first asks `_lumen_anchor_fn_canon(_lumen_anchor_fn_mode(key), value)` (`web_api_shim_mid.js`): mode 2 = inset longhands (`anchor()` and `anchor-size()`), 1 = margin/sizing longhands (`anchor-size()` only), 0 = everything else; a value starting with `anchor(`/`anchor-size(` goes to the native `_lumen_css_canonical_anchor` (`v8_runtime/install/platform.rs` → `lumen_layout::style::canonical_specified_anchor`) instead of the length grammar. The `inset`/`margin` (+`-block`/`-inline`) shorthand canonicalizers do the same via `_lumen_length_or_anchor_canon`; the TRBL and 2-value shorthand expanders split on whitespace outside parentheses (`_lumen_split_top_level_ws`), so a function argument list stays one token. `min-*`/`max-*`/`block-size`/`inline-size` have no sizing grammar of their own and are not in `_LUMEN_SIZING_LENGTH_PROPERTIES` — only the anchor pre-check covers them.

- **BUG-1239 (P6, 2026-10-18): wrapper identity on custom-element upgrade, real `DocumentFragment` wrapper, `importNode(template.content)`.** `_lumen_ce_build_wrapper` re-prototypes the *existing* wrapper of the nid in place (HTML LS §4.13.5) instead of minting a second one — references taken before `define()` (Polymer `this.$[...]`) stay the upgraded object. `DocumentFragment` wrappers no longer carry own `childNodes/firstChild/appendChild…`: the members live on the shared `_lumen_document_fragment_members` object (chain → `DocumentFragment.prototype`) and read `this.__nid__`, so ShadyDOM can swap the prototype (`attachShadow({shadyUpgradeFragment})`) and `frag instanceof DocumentFragment/Node` is true (YouTube patches `appendChild` on that check). `document.importNode(template.content, true)` returns the cloned fragment, not an Element wrapper (ShadyDOM does `host.__shady_native_appendChild(fragment)`). Tests: `document_import_node_of_template_content_is_a_fragment`, `custom_element_upgrade_keeps_pre_upgrade_reference_identity`, `document_fragment_is_instance_of_document_fragment_and_node`.

- **CSS Transitions/Animations exist as soon as the style is read (BUG-1293, P3, 2026-10-19).** The Rust `TransitionScheduler`/`AnimationScheduler` start a transition on the next frame, so a same-task `getComputedStyle()`/`getAnimations()` after a style change saw the settled value and `[]` — and `interpolation-testcommon.js` (337 WPT files) reads exactly that way. `getComputedStyle()` is the one synchronous observer, so the overlay that `*-rule-*` already had (`_wa_gap_tr_value`/`_wa_gap_an_value`, `web_api_shim_tail_b.js`) now serves every property through `_wa_motion_read`: the first read records the settled (before-change) value, a later read that finds another one starts a transition when the element's `transition-*` lists cover the property (`_wa_motion_cover`: `all`, the longhand and its shorthands), a read that finds an `animation-name` evaluates the `@keyframes` on the same `performance.now()` clock. Traps: (1) change detection runs on the *computed* value — `_lumen_get_computed_value` for the geometry the layout replaces by used px, `_lumen_get_transform_list` for `transform` (the snapshot's `transform` is the resolved `matrix()`, which loses `rotate(720deg)` and `translateY(70%)`; `TRANSFORM_LIST_KEY` carries the function list under the `computed:` prefix) — so an `auto` that resolves to another size is not a style change; (2) `opacity`/`transform`/`color`/`background-color`/`height` are also driven by the frame loop, which writes the live value into the snapshot via `patch_animated_computed_styles` — that write carries `animated_marker_key(prop)`, and the overlay stands aside for such a read (`_lumen_computed_is_animated`), otherwise it takes the scheduler's value for a style change and restarts a transition on every read; (3) a property the snapshot does not carry (`rotate`/`scale`/`translate`/`transform-origin` — BUG-1435) reads `''` and is never animated; (4) a non-rendered element (`display: none`, no box) has no before-change style, so it never transitions; (5) `transform` is interpolated natively (`transform_interp.rs`, Transforms L2 §15: matching prefix of same-family functions, identity padding, 3D unmatrix + quaternion slerp for the rest), everything else in JS (`_wa_motion_try`: premultiplied sRGB colours, per-token lengths, integer and range clamping); (6) the `Animation` objects `getAnimations()` returns are `CSSAnimation`/`CSSTransition` (CSSANIM-MODEL, next bullet) — they never write a style, the overlay reads their clock. Not covered: events for a script seek (`animationstart` after `currentTime = …`), `transitioncancel` on adoption into another document.

- **`CSSAnimation`/`CSSTransition` are real objects (CSSANIM-MODEL, P1, 2026-10-22).** One `Animation` subclass instance per CSS animation (per `animation-name` occurrence, `_css_an_by_key[nid:pseudo]`, in list order) and per running transition (`_css_tr_by_key[nid:property]`), made by `_css_new` (`web_api_shim_tail_b.js`) wherever the style change is first seen: the BUG-1293 overlay (`_wa_gap_an_value` → `_css_an_update`, `_wa_gap_tr_value` → `_css_tr_start`), `getAnimations()`/`document.getAnimations()`, any getter of the object itself (`_css_refresh` — reading `playState`/`ready`/`currentTime` flushes style first, so `style.animationPlayState = 'running'; a.playState` already says `running`), and the schedulers' `animationstart`/`transitionrun` events. The object owns the clock record `_c` (`start`, `pausedAt`, `pending`, `pend0`) the overlay reads its progress from, so `currentTime`/`startTime` writes, `pause()`/`play()`/`finish()`/`cancel()` move `getComputedStyle()`; `_css_now()` is the one instant every clock reads (the last frame's time while frames are coming, else the task clock), so `startTime = timeline.currentTime - 150000` lands on exactly 150 s. Traps: (1) the frame loop paints off its own clock (CSSANIM-MODEL-2 S4): `cancel()`/`play()`/`finish()` and a `startTime`/`currentTime` write queue a `CssMotionCmd` (`_lumen_css_motion_cmd` → `take_css_motion_cmds`, drained by the shell right before `AnimationScheduler::tick` → `apply_cmd`), which suppresses the instance (`Cancel`), hands it back (`Restore`) or moves its `start_ms` (`Seek`); the two clocks have different origins (`epoch.elapsed()` vs `performance.now()`), so a seek carries the *distance from now*, and `cancel()` also settles the snapshot synchronously in the native (`settle_animated_style` — the frame's value is retracted, the settled one saved under `settled_animated_key` comes back), because WPT reads `getComputedStyle(el).transform` in the same task. A script `pause()` still does not reach the frame loop; (2) the effect carries the `@keyframes` (or the from/to pair) for `getKeyframes()`, but `_applyAtP`/`_tick` of the base class are never reached — a CSS animation never writes `style`; (3) a play-pending animation reports `currentTime` 0 and `startTime` null until the next rAF frame, but its overlay clock started at creation (pending never slides `start`), so a page whose frames do not run sees the right computed values and a forever-pending object; (4) `animation-play-state` drives pause/resume only on a *change* and not at all after a script's own paused↔running change (`_psOverride`, the WPT `CSSAnimation-pausing` rule); (5) `::before`/`::after` that generate no box (`content: ''`) have no snapshot entry, so `_lumen_get_computed_style_pseudo` cascades their style on demand (`generated_pseudo_style`, parent = initial style: fine for the non-inherited `animation-*`/`transition-*`); (6) a transition exists only for a property the page read before the change (`_wa_motion_by_nid`) — the before-change style of every other property is unknown (CSSANIM-MODEL-2). `document.timeline.currentTime` is a number from the start (the task clock before the first frame).

- **Text-property motion (BUG-1437, P3, 2026-10-21).** Keyframe values in the read-time overlay and in Web Animations go through `_wa_wide_resolve` (CSS-wide keywords → `_lumen_css_initial_value` / parent's `getComputedStyle` / `_lumen_css_is_inherited`; a new property needs no table, but a property the root style map does not carry keeps the word), `_wa_canon_prop` (`text-indent`/`tab-size` via `_lumen_css_canonical_text`, so `50px each-line hanging` compares equal to the computed `50px hanging each-line`) and `_wa_lp_interp` (`%` + length as a `calc()` sum, `text-indent` only; modifiers that differ flip). Traps: (1) `letter-spacing: normal` is `0px` between the ends but stays the word at progress 0 (`word-spacing` does not: its `normal` computes to `0px`); (2) `_wa_lerp_scalar` mixes a unitless number with a unit only for a bare `0` — `tab-size: 1` vs `10px` and `line-height: 1.5` vs `20px` flip; (3) the cascade side of `initial`/`inherit` for `tab-size`/`text-indent`/`hyphens` is `apply/css_wide.rs`, a transition *from* the keyword reads the snapshot, not the JS resolver.

- **`:hover` on the engine thread is a mirror, like focus (BUG-1458, P3, 2026-10-22).** The engine-thread flush (`style_flush::maybe_flush`) and the selector natives (`install_node_lookup` → `with_focus_state`) never saw the shell's `hovered_nid`, so `matches(":hover")` was `false` and `getComputedStyle()` ignored `:hover` rules while the painted frame showed them. `V8JsRuntime::hovered_nid` / `set_hovered_nid` (fed by the shell's `notify_hover_changed` on every hit-test change, ordered before the `mouseover` dispatch) is the twin of `focused_nid`; a hover change alone triggers a flush (`last_flushed_hover`) and an incremental `restyle_root_set_for_state_change`. `:active` has no mirror yet (`active-*.html` WPT still fail). BiDi `PointerMove {x, y}` is content-viewport CSS px and gets `page_offset()` added in the shell, exactly like a click.

- **`querySelector`-нативы — early-exit + parse-cache (PERF-QS-FIRST, 2026-11-22).** На habr JS делает ~110-185k вызовов `_lumen_query_selector` за загрузку (счётчики `LUMEN_NATIVE_CALL_STATS`), а каждый шёл через `query_all` — **полный обход DOM с сбором всех совпадений** — и брал `.next()`. Теперь одно-матчевые входы зовут `find_first_dom_node_by_selector` (уже существовал, тот же pre-order обход с ранним выходом) и новый `find_first_within` (`selector_query.rs`) — первый узел в document order, что в точности семантика `querySelector`; `_lumen_query_selector_scoped`/`query_all_within`-ветки и `_lumen_f_query` (iframe bridge) переведены тем же путём. `querySelectorAll`/`matches` не тронуты — там collect-all и есть контракт. Попутно `selector_query.rs` кэширует `parse_selector_list` по строке (`parsed_selector_list`, cap 2048, clear-on-overflow): `ComplexSelector` — чистые данные, инвалидация не нужна; кэш бьёт и по `query_all`, и по `matches_selector`, и по layout-вызовам. Тесты: 162 selector_query-теста layout зелёные; живой A/B на habr неразличим — счётчики нативных вызовов между прогонами плавают ~2× (скрипты сайта недетерминированы, вероятно fingerprint/timing), но алгоритмически новый путь строго не больше работы старого на каждый вызов.
