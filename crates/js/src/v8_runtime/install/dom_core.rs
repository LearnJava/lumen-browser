//! Секции `install_dom`: ядро DOM — узлы, дерево, Shadow DOM, выделение, редактирование.
//!
//! Вырезано из `V8JsRuntime::install_dom` батчем SPLIT-JS6 без правки тел:
//! секции жили внутри замыкания `self.run(…)` на отступе 4, то есть ровно на
//! отступе тела функции, а единственной правкой стала приставка контекста у
//! площадок `reg!` — см. [`super::reg`].

use super::reg;
#[allow(unused_imports)]
use super::super::*;

/// PERF-QS-CACHE: `querySelector(All)`/`getElementById` results keyed by the
/// `DomTouched` epoch. A DOM-static selector (see [`SelectorClass`]) is a pure
/// function of the DOM tree — tag/class/id/attribute/structural combinators
/// only — and every DOM mutation bumps the epoch, so an entry can never outlive
/// the change that would have altered its answer. Selectors that read runtime
/// state (`:hover`, `:checked`, `:placeholder-shown`, …) bypass the cache. The
/// map is capped and cleared wholesale on overflow — distinct (epoch, query)
/// pairs per page are few.
#[derive(Default)]
struct QueryCache {
    inner: std::sync::Mutex<QueryCacheInner>,
}

/// PERF-QS-FLUSH: one answer for two questions about a selector string — may
/// its result be memoized by the DOM epoch, and may it be matched *without*
/// [`with_focus_state`], i.e. without the forced `maybe_flush` of style+layout?
/// Both hold exactly when matching reads nothing but the DOM tree
/// ([`lumen_css_parser::is_dom_static_selector_list`]). The flush is what made
/// `_lumen_query_selector` cost ~9 ms per call on e1.ru: the page's own
/// `document.querySelector('link[href=…]')` and the cookie-banner shim queried
/// during hydration, every call flushed the pending restyle. Classifications
/// are memoized — pages reuse a handful of selector strings.
#[derive(Default)]
struct SelectorClass {
    inner: std::sync::Mutex<std::collections::HashMap<String, bool>>,
}

impl SelectorClass {
    fn is_dom_static(&self, sel: &str) -> bool {
        // No `:` → no pseudo-class/element at all, the overwhelming majority
        // of calls; don't take the lock for it.
        if !sel.contains(':') {
            return true;
        }
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&known) = map.get(sel) {
            return known;
        }
        let static_sel = lumen_css_parser::is_dom_static_selector_list(sel);
        if map.len() >= 2048 {
            map.clear();
        }
        map.insert(sel.to_owned(), static_sel);
        static_sel
    }

    /// May this query skip the forced flush? Only when the selector is
    /// DOM-static *and* the A/B escape hatch is off.
    fn skips_flush(&self, sel: &str) -> bool {
        !flush_gate_off() && self.is_dom_static(sel)
    }
}

/// PERF-QS-FLUSH A/B: `LUMEN_NO_QS_STATIC=1` restores the unconditional
/// `maybe_flush` before a selector match (the pre-slice behaviour) while
/// leaving the query cache untouched — one binary then serves both arms of a
/// live comparison, which is the only way to separate this change from a
/// different route or a changed page on the same day.
fn flush_gate_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_QS_STATIC").is_some())
}

#[derive(Default)]
struct QueryCacheInner {
    // `QueryScope` keys the map instead of a `format!("d:{sel}")` string: the
    // lookup path then borrows `sel` and allocates nothing on a cache hit.
    by_epoch: std::collections::HashMap<u64, EpochCache>,
}

/// One epoch's cached answers, grouped by the lookup that produced them.
#[derive(Default)]
struct EpochCache {
    scopes: std::collections::HashMap<QueryScope, std::collections::HashMap<String, QueryHit>>,
    /// Total entries across every scope — the same 2048-per-epoch bound the
    /// pre-`QueryScope` flat map had (per-node scoping must not multiply it).
    entries: usize,
}

/// Which lookup produced a cached answer. `Id`/`Document`/`Node(nid)` must not
/// share a key space — `getElementById("div")` and `querySelector("div")` are
/// different questions with the same string.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum QueryScope {
    Id,
    Document,
    Node(u32),
}

#[derive(Clone)]
enum QueryHit {
    One(Option<u32>),
    All(Vec<u32>),
}

impl QueryCache {
    fn lookup(&self, epoch: u64, scope: QueryScope, key: &str) -> Option<QueryHit> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_epoch
            .get(&epoch)
            .and_then(|e| e.scopes.get(&scope))
            .and_then(|m| m.get(key))
            .cloned()
    }

    fn store(&self, epoch: u64, scope: QueryScope, key: &str, hit: QueryHit) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.by_epoch.len() > 8 {
            inner.by_epoch.clear();
        }
        let epoch_map = inner.by_epoch.entry(epoch).or_default();
        if epoch_map.entries >= 2048 {
            epoch_map.scopes.clear();
            epoch_map.entries = 0;
        }
        let scope_map = epoch_map.scopes.entry(scope).or_default();
        if !scope_map.contains_key(key) {
            epoch_map.entries += 1;
        }
        scope_map.insert(key.to_string(), hit);
    }
}

/// BUG-986: скрипт передал `NodeId`, которого нет в арене этого документа
/// (устаревший идентификатор, переживший навигацию, или из чужой вкладки).
/// Раньше такой вызов ронял процесс паникой `index out of bounds` в
/// `Document::get`; теперь — пишем в stderr (живой аудит читает
/// `live.stderr.*.log`) и пропускаем операцию. Строка помечена `[BUG-986]`,
/// чтобы следующий прогон корпуса назвал источник чужих идентификаторов
/// по логу, без `RUST_BACKTRACE=1`.
pub(super) fn log_foreign_node_id(doc: &lumen_dom::Document, what: &str, id: u32) {
    eprintln!(
        "[BUG-986] {what}: NodeId {id} вне арены документа (len {}) — операция пропущена",
        doc.len()
    );
}

/// HTML-неймспейс, по которому `getElementsByTagName` матчит имя без учёта
/// регистра (правило `_lumen_tag_name_predicate` в шиме, BUG-416).
const HTML_NS_URI: &str = "http://www.w3.org/1999/xhtml";

/// Предикат `_lumen_tag_name_predicate` на стороне Rust: HTML-элемент
/// матчит имя без учёта регистра обеих сторон, элемент другого
/// неймспейса — точным qualified name; `'*'` — любой элемент.
fn tag_name_matches(node: &lumen_dom::Node, want: &str) -> bool {
    let Some(name) = node.element_name() else {
        return false;
    };
    if want == "*" {
        return true;
    }
    if name.namespace.uri() == Some(HTML_NS_URI) {
        name.local.to_lowercase() == want.to_lowercase()
    } else {
        name.local == want
    }
}

/// Предикат `_lumen_tag_ns_predicate` на стороне Rust: `want_ns = None`
/// соответствует JS `null`/`''`/`undefined` (неймспейс «отсутствует»),
/// `Some("*")` матчит любой неймспейс; local name — точное совпадение или
/// `'*'`.
fn tag_ns_matches(node: &lumen_dom::Node, want_ns: Option<&str>, want_local: &str) -> bool {
    let Some(name) = node.element_name() else {
        return false;
    };
    if let Some(ns) = want_ns
        && ns != "*"
        && name.namespace.uri() != Some(ns)
    {
        return false;
    }
    want_local == "*" || name.local == want_local
}

/// BUG-1118 срез 2: `_lumen_set_attr`'s image-load hook only fires when the
/// `src` attribute is *assigned after* the `<img>` already exists in the
/// document — a subtree built by `innerHTML`/`insertAdjacentHTML` (parsed
/// straight from markup, `src` never goes through `_lumen_set_attr`) or by
/// `cloneNode(true)` of an element that already had `src` set carries the
/// attribute in from the start. Walks `root` and its descendants looking for
/// `<img src="…">` and queues each one through `hook`, same as a live
/// `_lumen_set_attr` call would — the shared dedup set in
/// `DynamicImgFetchHook::queue_image_load` skips anything the post-relayout
/// sweep or `_lumen_set_attr` already requested.
fn queue_pending_img_loads(
    doc: &lumen_dom::Document,
    root: lumen_dom::NodeId,
    hook: &dyn lumen_core::ext::ImageLoadHook,
) {
    let mut stack = vec![root];
    while let Some(nid) = stack.pop() {
        let Some(node) = doc.try_get(nid) else { continue };
        queue_img_element(doc, nid, hook);
        stack.extend(node.children.iter().copied());
    }
}

/// BUG-1148: queue the load of `nid` if it is an `<img>`, choosing the URL with
/// the same `<picture>`/`srcset`/`sizes`/`src` picker the relayout sweep uses
/// (`lumen_layout::collect_image_requests`), so both producers key the shared
/// dedup set identically.
fn queue_img_element(
    doc: &lumen_dom::Document,
    nid: lumen_dom::NodeId,
    hook: &dyn lumen_core::ext::ImageLoadHook,
) {
    let Some(node) = doc.try_get(nid) else { return };
    if !node.element_name().is_some_and(|n| n.local == "img") {
        return;
    }
    let (w, h) = hook.viewport();
    let url = lumen_layout::pick_image_request_url(doc, nid, lumen_core::Size { width: w, height: h });
    if !url.trim().is_empty() {
        hook.queue_image_load(nid.raw(), &url);
    }
}

/// BUG-1148: HTML LS §4.8.4.3 — an attribute change that re-runs "update the
/// image data": `src`/`srcset`/`sizes` on `<img>` itself, and
/// `srcset`/`sizes`/`media`/`type`/`src` on a `<source>` whose parent is a
/// `<picture>` (every `<img>` child of that `<picture>` re-picks).
fn queue_img_after_attr_change(
    doc: &lumen_dom::Document,
    nid: lumen_dom::NodeId,
    name: &str,
    hook: &dyn lumen_core::ext::ImageLoadHook,
) {
    let Some(node) = doc.try_get(nid) else { return };
    let Some(tag) = node.element_name() else { return };
    let is = |a: &str| name.eq_ignore_ascii_case(a);
    match tag.local.as_str() {
        "img" if is("src") || is("srcset") || is("sizes") => queue_img_element(doc, nid, hook),
        "source" if is("srcset") || is("sizes") || is("media") || is("type") || is("src") => {
            if let Some(parent) = node.parent
                && doc
                    .try_get(parent)
                    .and_then(|p| p.element_name())
                    .is_some_and(|n| n.local == "picture")
            {
                for &c in &doc.get(parent).children {
                    queue_img_element(doc, c, hook);
                }
            }
        }
        _ => {}
    }
}

/// `document.documentElement`/`body`/`head` and other document-level reads.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_document_meta(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
) -> JsResult<()> {
    // ── document meta ────────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_root", move || -> u32 {
            let doc = d.lock().unwrap();
            doc.root().raw()
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_body", move || -> Option<u32> {
            let doc = d.lock().unwrap();
            // HTML LS §3.1.1: `document.body` is the first `body` OR
            // `frameset` child of the root element — a frameset document
            // still answers `document.body` with its `<frameset>`.
            if let Some(html) = doc.document_element() {
                let html_id = html;
                let body = doc.get(html_id).children.iter().copied().find(|&c| {
                    matches!(&doc.get(c).data,
                        NodeData::Element { name, .. }
                            if name.local == "body" || name.local == "frameset")
                });
                if let Some(b) = body {
                    return Some(b.raw());
                }
            }
            find_element_by_tag(&doc, "body").map(|n| n.raw())
        });
        // BUG-703: `document.head` — the sibling of `_lumen_get_body` that the
        // live `document` never had. Same tree scan (first `<head>` in document
        // order, which in a parsed HTML document is the `<head>` child of
        // `<html>`).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_head", move || -> Option<u32> {
            let doc = d.lock().unwrap();
            find_element_by_tag(&doc, "head").map(|n| n.raw())
        });
        // BUG-281: `document.documentElement` — the `<html>` element, distinct from
        // `_lumen_get_document_root` (the `Document` node itself, `nodeType === 9`).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_html_element", move || -> Option<u32> {
            let doc = d.lock().unwrap();
            doc.document_element().map(|n| n.raw())
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_title", move || -> String {
            let doc = d.lock().unwrap();
            find_element_by_tag(&doc, "title")
                .map(|nid| collect_text_content(&doc, nid))
                .unwrap_or_default()
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_set_document_title", move |text: String| {
            let mut doc = d.lock().unwrap();
            if let Some(title_id) = find_element_by_tag(&doc, "title") {
                set_text_content(&mut doc, title_id, &text);
            }
        });
        // BUG-358: document-metadata IDL attributes the live `document` never
        // exposed — `characterSet`/`charset`/`inputEncoding` share one native
        // (all three are spec-defined aliases of the same encoding name),
        // `compatMode` reads the tree builder's quirks-mode flag directly off
        // `Document` (no new plumbing — `set_mode` is already called from
        // `lumen-html-parser`'s DOCTYPE handling), `contentType` reads the MIME
        // type the shell stamped on `Document` in `parse_and_layout`.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_character_set", move || -> String {
            d.lock().unwrap().character_set().to_string()
        });
        // BUG-1775: «encoding parse a URL» — резолв относительного URL с
        // кодированием query кодировкой ДОКУМЕНТА (а не всегда UTF-8). Питается
        // тем же `Document::character_set`, что и геттер выше; вызывается
        // JS-обёрткой `_url_resolve_doc` (url_shim.js) для отражения URL-атрибутов
        // и location-навигации. `new URL()` сознательно остаётся на чистом
        // `_lumen_url_parse` — у конструктора кодировка всегда UTF-8.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_url_resolve_doc", move |href: String, base: Option<String>| -> Option<String> {
            let charset = d.lock().unwrap().character_set().to_string();
            crate::js_url::url_resolve_doc_native(&charset, &href, base.as_deref())
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_content_type", move || -> String {
            d.lock().unwrap().content_type().to_string()
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_compat_mode", move || -> String {
            match d.lock().unwrap().mode() {
                DocumentMode::Quirks => "BackCompat",
                DocumentMode::NoQuirks | DocumentMode::LimitedQuirks => "CSS1Compat",
            }
            .to_string()
        });
        // GAP-CSPENF срез 60: `report-to <group>` (CSP3 §5.5) resolves the
        // group name against the `Report-To` header's endpoint map
        // (`Document::report_to_endpoints`, срез 59) — a document-scoped map,
        // not something carried in the policy text itself like `report-uri`'s
        // URLs. `_lumen_send_csp_reports` (`crates/js/src/csp.rs`) reads this
        // once per violation via JSON rather than widening every
        // `fire_*_violation` call site with a sixth argument.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_report_to_endpoints_json", move || -> String {
            serde_json::to_string(d.lock().unwrap().report_to_endpoints()).unwrap_or_default()
        });
    }
    Ok(())
}

/// Escapes a string for embedding inside a manually built JSON literal
/// (backslash and double-quote only — every caller's input is already plain
/// ASCII-ish descriptor text, not general text needing full JSON escaping).
fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Renders an `Option<String>` field as a JSON string literal or `null`.
fn json_opt_string(v: Option<&String>) -> String {
    v.map_or_else(|| "null".to_string(), |s| format!(r#""{}""#, json_escape(s)))
}

/// Serializes one `lumen_dom::FontFace` (a CSS-connected `@font-face` entry)
/// to the JSON the JS shim's `_lumen_wrap_css_font_face` expects. Shared by
/// `_lumen_fonts_get`/`_lumen_fonts_get_by_family` — both walked the same
/// fields by hand before FONTLOAD-8 added four more (`unicodeRange`'s
/// duplicate escaping logic was already the same in both).
fn serialize_font_face_json(face: &lumen_dom::FontFace) -> String {
    let status_str = match face.status {
        lumen_dom::FontFaceStatus::Unloaded => "unloaded",
        lumen_dom::FontFaceStatus::Loading => "loading",
        lumen_dom::FontFaceStatus::Loaded => "loaded",
        lumen_dom::FontFaceStatus::Error => "error",
    };
    format!(
        r#"{{"family":"{family}","style":"{style}","weight":"{weight}","stretch":{stretch},"unicodeRange":{unicode_range},"src":"{src}","status":"{status_str}","featureSettings":{feature_settings},"variationSettings":{variation_settings},"display":{display},"ascentOverride":{ascent_override},"descentOverride":{descent_override},"lineGapOverride":{line_gap_override},"sizeAdjust":{size_adjust}}}"#,
        family = json_escape(&face.family),
        style = json_escape(&face.style),
        weight = json_escape(&face.weight),
        stretch = json_opt_string(face.stretch.as_ref()),
        unicode_range = json_opt_string(face.unicode_range.as_ref()),
        src = json_escape(&face.src),
        feature_settings = json_opt_string(face.feature_settings.as_ref()),
        variation_settings = json_opt_string(face.variation_settings.as_ref()),
        display = json_opt_string(face.display.as_ref()),
        ascent_override = json_opt_string(face.ascent_override.as_ref()),
        descent_override = json_opt_string(face.descent_override.as_ref()),
        line_gap_override = json_opt_string(face.line_gap_override.as_ref()),
        size_adjust = json_opt_string(face.size_adjust.as_ref()),
    )
}

/// `document.fonts` (CSS Font Loading `FontFaceSet`).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_document_fonts(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    pending_scripted_font_faces: Arc<Mutex<Vec<crate::dom::ScriptedFontFaceEntry>>>,
) -> JsResult<()> {
    // ── document.fonts (FontFaceSet) ──────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_fonts_size", move || -> u32 {
            let doc = d.lock().unwrap();
            doc.fonts().size() as u32
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_fonts_get", move |idx: u32| -> Option<String> {
            let doc = d.lock().unwrap();
            doc.fonts().all().get(idx as usize).map(serialize_font_face_json)
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_fonts_get_by_family", move |family: String| -> Vec<String> {
            let doc = d.lock().unwrap();
            doc.fonts().get_by_family(&family).iter().map(|face| serialize_font_face_json(face)).collect()
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_fonts_has_family", move |family: String| -> bool {
            let doc = d.lock().unwrap();
            doc.fonts().has_family(&family)
        });
    }
    // ── FontFace.load() bytes validation (FONTLOAD-1) ─────────────────────────
    // The shim's `FontFace.load()` fetches a `url()` source itself (reusing
    // `fetch()`/`arrayBuffer()`) and hands the raw bytes here to decide
    // resolve-vs-reject — this is the CSS Font Loading "parse a font" gate,
    // not a render-registry registration (a script-constructed `FontFace`
    // does not yet affect actual text rendering, see the shim's own header
    // comment on `document.fonts`/FONTLOAD's remaining slices).
    reg!(scope, ctx, store, "_lumen_font_validate_bytes", |bytes: Vec<u8>| -> bool {
        let decoded = lumen_font::maybe_decode_font(&bytes).ok().flatten();
        let data: &[u8] = decoded.as_deref().unwrap_or(&bytes);
        lumen_font::Font::parse(data).is_ok()
    });
    // ── FONTLOAD-6: connect a script-constructed FontFace to rendering ───────
    // `_lumen_font_validate_bytes` above only ever gated `.load()`'s promise —
    // nothing told `lumen_font::FontRegistry` the font exists, so text styled
    // with its family kept using fallback fonts even after `.status` became
    // 'loaded' (BUG-467-OPEN.md, FONTLOAD-5's re-scoping note). The shim calls
    // this once a face is both validated and a member of a `FontFaceSet`
    // (`_lumen_maybe_register_scripted_font_face` in the JS shim); it queues
    // decoded bytes (plus the FONTLOAD-21 descriptor bundle below) for the
    // shell to register on the next frame (`about_to_wait.rs`), same as a
    // background CSS `@font-face` fetch does via `LoadEvent::FontLoaded` —
    // this native never touches the registry itself, which is UI-thread-owned
    // (ADR-016; BUG-976 is why not). CSS-connected faces are excluded by the
    // shim (own registration path already exists), so this only ever sees
    // genuinely script-constructed ones.
    //
    // FONTLOAD-21: `descriptors_json` carries the five CSS Fonts L4 §14/§6.2
    // descriptors (`ascentOverride`/`descentOverride`/`lineGapOverride`/
    // `sizeAdjust`/`variationSettings`) the shim already validated at
    // `.load()` time (`_lumen_font_face_validate_descriptors`). Bundled into
    // one JSON string rather than five extra parameters — `reg!` tops out at
    // arity 7, and family/weight/style/bytes already use four of those slots.
    let q = Arc::clone(&pending_scripted_font_faces);
    reg!(scope, ctx, store,
        "_lumen_register_scripted_font_face",
        move |family: String, weight: String, style: String, bytes: Vec<u8>, descriptors_json: String| -> bool {
            let decoded = lumen_font::maybe_decode_font(&bytes).ok().flatten();
            let data = decoded.unwrap_or(bytes);
            if lumen_font::Font::parse(&data).is_err() {
                return false;
            }
            let weight = parse_scripted_font_weight(&weight);
            let style = lumen_core::FontStyle::parse_keyword(&style).unwrap_or(lumen_core::FontStyle::Normal);
            let descriptors = parse_scripted_font_face_descriptors(&descriptors_json);
            q.lock().unwrap_or_else(|e| e.into_inner()).push((family, weight, style, data, descriptors));
            true
        }
    );
    Ok(())
}

/// Decodes `_lumen_register_scripted_font_face`'s `descriptors_json` (built
/// by the shim from `FontFace`'s already-canonicalized `_ascentOverride`/
/// `_descentOverride`/`_lineGapOverride`/`_sizeAdjust`/`_variationSettings`
/// string fields) into the parsed form `register_from_bytes` expects.
/// Missing/malformed JSON or fields degrade to each descriptor's absent
/// value (`normal`/`100%`) — same leniency `lumen_font::
/// parse_metric_override_percent`/`parse_variation_settings` already apply on
/// the CSS-connected path, since a script-side parse failure was already
/// surfaced as a `.load()` rejection before this native is ever called.
fn parse_scripted_font_face_descriptors(json: &str) -> crate::dom::ScriptedFontFaceDescriptors {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let field = |key: &str, default: &str| -> String {
        v.get(key).and_then(|x| x.as_str()).unwrap_or(default).to_owned()
    };
    crate::dom::ScriptedFontFaceDescriptors {
        ascent_override: lumen_font::parse_metric_override_percent(&field("ascentOverride", "normal")),
        descent_override: lumen_font::parse_metric_override_percent(&field("descentOverride", "normal")),
        line_gap_override: lumen_font::parse_metric_override_percent(&field("lineGapOverride", "normal")),
        size_adjust: lumen_font::parse_metric_override_percent(&field("sizeAdjust", "100%")),
        variation_settings: lumen_font::parse_variation_settings(&field("variationSettings", "normal")),
    }
}

/// `<font-weight>` descriptor → a single `u16` for `FontRegistry`'s identity
/// key. Mirrors `crates/shell/src/subresources.rs::parse_font_weight` (the
/// CSS `@font-face` path's twin) — duplicated rather than shared because
/// `crates/js` sits below `crates/shell` in the crate layering and cannot
/// depend on it. Range syntax (variable-font `"1 999"`) collapses to its
/// first value, same simplification FONTLOAD-1 already accepted for
/// descriptor grammar in general.
fn parse_scripted_font_weight(s: &str) -> u16 {
    match s.trim() {
        "normal" => 400,
        "bold" => 700,
        other => other.split_ascii_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(400),
    }
}

/// The engine thread's same-tick views of the two interactive states a selector
/// match needs: the focused node (BUG-560) and the node under the pointer
/// (BUG-1458), each mirrored from the shell by the runtime.
#[derive(Clone)]
pub(crate) struct InteractiveMirror {
    focused: Arc<Mutex<Option<u32>>>,
    hovered: Arc<Mutex<Option<u32>>>,
    /// CSS `:active`'s mirror — `(nid, from_keyboard)`, written by the shell's
    /// `notify_active_changed`. The flag gates ancestor propagation (Selectors
    /// L4 §9.2: pointing-device clause only).
    active: Arc<Mutex<Option<(u32, bool)>>>,
    /// CSS UI L4 §3.3: `:focus-visible`'s second input — without it
    /// `el.matches(':focus-visible')` always saw "mouse focus".
    keyboard: Arc<std::sync::atomic::AtomicBool>,
    /// CSS Overflow L5 §3.3: focused scroll-control pseudo-element —
    /// `(origin index, PseudoKind as u8, container index)`; `None` = none.
    pseudo: Arc<Mutex<Option<(u32, u8, u32)>>>,
    /// CSS Overflow L5 §3.1.2: last-flush anchor scroll-marker relations
    /// (`scroll-target-group: auto` `<a>` → `:target-*`) — installed as
    /// `ScrollHints::anchor_markers` around selector matches so
    /// `el.matches(':target-current')` sees the same state the cascade did.
    anchor_markers: Arc<Mutex<HashMap<u32, u8>>>,
    /// Same-tick style+layout flush — selector matches (`:target-*` marker
    /// relations, `:hover` after a hit-test change, …) must observe the
    /// mirrors of a *fresh* flush, not whatever the last one left behind.
    flush: FlushHandles,
}

impl InteractiveMirror {
    pub(crate) fn new(
        focused_nid: Arc<Mutex<Option<u32>>>,
        hovered_nid: Arc<Mutex<Option<u32>>>,
        active_nid: Arc<Mutex<Option<(u32, bool)>>>,
        keyboard_focus: Arc<std::sync::atomic::AtomicBool>,
        pseudo_focus: Arc<Mutex<Option<(u32, u8, u32)>>>,
        anchor_markers: Arc<Mutex<HashMap<u32, u8>>>,
        flush: FlushHandles,
    ) -> Self {
        Self { focused: focused_nid, hovered: hovered_nid, active: active_nid, keyboard: keyboard_focus, pseudo: pseudo_focus, anchor_markers, flush }
    }
}

/// BUG-560: `query_all`/`matches_selector` (and their scoped siblings) match
/// selectors directly against the `Document`, with no layout pass of their
/// own — so unlike a real relayout they never call
/// `lumen_layout::set_interactive_state` first, and `:focus`/`:focus-within`/
/// `:focus-visible` always read the engine thread's `FOCUS_NID` thread-local
/// at its default "nothing focused" value. Installs the engine thread's
/// same-tick focus mirror ([`crate::v8_runtime::runtime::V8JsRuntime::focused_nid`])
/// around `f` so a selector match inside `f` sees the current focus, then
/// restores the thread-local to "nothing focused" afterwards so an unrelated
/// selector match elsewhere on this thread (e.g. inside the same-tick style
/// flush's own bracketing, `style_flush::FlushHandles::maybe_flush`) is not
/// left with a stale focus target. `:hover` (BUG-1458) and `:active` come from
/// the pointer/pressed mirrors installed alongside.
fn with_focus_state<R>(mirror: &InteractiveMirror, f: impl FnOnce() -> R) -> R {
    // CSS Overflow L5 §3.1.7 + CSSOM-4: selector matches used to read whatever
    // the last flush left in the mirrors — `el.matches(':target-current')`
    // after `scroller.scrollTop = …` (or the very first `matches()` on a page
    // whose initial layout went through the shell, not this flush) saw stale
    // or empty relations. `maybe_flush` early-outs cheaply when nothing is
    // dirty, so paying it per selector-match call is the same trade
    // `getComputedStyle`/`getBoundingClientRect` already make.
    mirror.flush.maybe_flush();
    let nid = mirror
        .focused
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(NodeId::from_raw);
    let hover = mirror
        .hovered
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(NodeId::from_raw);
    let (active, active_keyboard) = mirror
        .active
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(|(i, k)| (Some(NodeId::from_raw(i)), k))
        .unwrap_or((None, false));
    lumen_layout::set_interactive_state(hover, nid, active);
    lumen_layout::set_active_keyboard(active_keyboard);
    lumen_layout::set_keyboard_focus(
        mirror.keyboard.load(std::sync::atomic::Ordering::Relaxed),
    );
    // CSS Overflow L5 §3.3: `::scroll-marker:focus` & friends resolve through
    // the same env the painted relayout gets.
    let pf = mirror.pseudo.lock().unwrap_or_else(|e| e.into_inner());
    lumen_layout::set_pseudo_focus(match *pf {
        Some((o, k, c)) => lumen_layout::PseudoFocus { origin: o, kind: k, container: c },
        None => lumen_layout::PseudoFocus::NONE,
    });
    drop(pf);
    // CSS Overflow L5 §3.1.7: `:target-*` на anchor scroll markers читают
    // `ScrollHints::anchor_markers` — selector match идёт без layout-прохода,
    // поэтому подставляем relations последнего флаша (как focus/hover выше).
    let anchor_markers = mirror
        .anchor_markers
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let hints_guard = (!anchor_markers.is_empty()).then(|| {
        lumen_layout::install_scroll_hints(lumen_layout::ScrollHints {
            anchor_markers,
            ..Default::default()
        })
    });
    let result = f();
    drop(hints_guard);
    lumen_layout::clear_interactive_state();
    result
}

/// `getElementById`/`querySelector` and the other node-lookup entry points.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_node_lookup(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    mirror: InteractiveMirror,
    dom_touched: Arc<Mutex<DomTouched>>,
) -> JsResult<()> {
    let query_cache = Arc::new(QueryCache::default());
    let selector_class = Arc::new(SelectorClass::default());
    // The engine-side DOM epoch, visible to the shim so a live collection can
    // memoize its id array: `coll[i]` / `for…of` re-query the tree on every
    // access, and the `Vec<u32>` → JS array conversion costs ~160 ns per member
    // (a 1000-child `for…of` was 87 ms). Every tracked mutation bumps the epoch,
    // so a cached array can never outlive a change that would alter it.
    {
        let tch = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_dom_epoch", move || -> f64 {
            tch.lock().unwrap_or_else(|e| e.into_inner()).epoch() as f64
        });
    }
    // CSS `:active` mirror write from the engine thread itself: the key
    // dispatch shim (`_lumen_dispatch_key_event`) sets/clears it
    // synchronously so `querySelector(':active')`/`matches()` in the same
    // task sees the pressed state — the shell's `notify_active_changed`
    // arrives as a queued task and loses that race (WPT checkable-active-*).
    {
        let act = Arc::clone(&mirror.active);
        reg!(scope, ctx, store, "_lumen_set_active_mirror", move |nid: f64, keyboard: bool| {
            let mut g = act.lock().unwrap_or_else(|e| e.into_inner());
            *g = if nid < 0.0 { None } else { Some((nid as u32, keyboard)) };
        });
    }
    // ── node lookup ──────────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        let qc = Arc::clone(&query_cache);
        let tch = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_get_element_by_id", move |id: String| -> Option<u32> {
            let epoch = tch.lock().unwrap_or_else(|e| e.into_inner()).epoch();
            if let Some(QueryHit::One(hit)) = qc.lookup(epoch, QueryScope::Id, &id) {
                return hit;
            }
            let doc = d.lock().unwrap();
            let hit = find_first_matching(&doc, doc.root(), &|node| {
                matches!(&node.data, NodeData::Element { .. })
                    && node.get_attr("id") == Some(id.as_str())
            })
            .map(|n| n.raw());
            qc.store(epoch, QueryScope::Id, &id, QueryHit::One(hit));
            hit
        });
        // BUG-391: DOM LS требует `SyntaxError` DOMException на невалидный или
        // неподдерживаемый селектор в `querySelector(All)`/`matches`/`closest`.
        // Селекторные нативы ниже намеренно остаются «прощающими» (их же
        // использует каскад и внутренние помощники шима вроде
        // `getElementsByTagName`, которым бросать нельзя), поэтому проверка
        // вынесена отдельным предикатом — шим зовёт его на публичных входах.
        reg!(scope, ctx, store, "_lumen_selector_is_valid", move |sel: String| -> bool {
            lumen_css_parser::is_valid_selector_list(&sel)
        });
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let qc = Arc::clone(&query_cache);
        let tch = Arc::clone(&dom_touched);
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store, "_lumen_query_selector", move |sel: String| -> Option<u32> {
            // PERF-QS-FLUSH: a DOM-static selector reads no interactive state,
            // so it neither needs the focus mirror installed nor the forced
            // `maybe_flush` that comes with it.
            let run = || {
                if sc.is_dom_static(&sel) {
                    let epoch = tch.lock().unwrap_or_else(|e| e.into_inner()).epoch();
                    if let Some(QueryHit::One(hit)) = qc.lookup(epoch, QueryScope::Document, &sel) {
                        return hit;
                    }
                    let doc = d.lock().unwrap();
                    let hit = find_first_dom_node_by_selector(&doc, &sel).map(|n| n.raw());
                    qc.store(epoch, QueryScope::Document, &sel, QueryHit::One(hit));
                    return hit;
                }
                let doc = d.lock().unwrap();
                find_first_dom_node_by_selector(&doc, &sel).map(|n| n.raw())
            };
            if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
        });
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let qc = Arc::clone(&query_cache);
        let tch = Arc::clone(&dom_touched);
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store,
            "_lumen_query_selector_all",
            move |sel: String| -> Vec<u32> {
                let run = || {
                    if sc.is_dom_static(&sel) {
                        let epoch = tch.lock().unwrap_or_else(|e| e.into_inner()).epoch();
                        if let Some(QueryHit::All(hit)) = qc.lookup(epoch, QueryScope::Document, &sel) {
                            return hit;
                        }
                        let doc = d.lock().unwrap();
                        let hit: Vec<u32> = query_all(&doc, &sel)
                            .into_iter()
                            .map(|n| n.raw())
                            .collect();
                        qc.store(epoch, QueryScope::Document, &sel, QueryHit::All(hit.clone()));
                        return hit;
                    }
                    let doc = d.lock().unwrap();
                    query_all(&doc, &sel)
                        .into_iter()
                        .map(|n| n.raw())
                        .collect()
                };
                if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
            }
        );
        // BUG-291: Element/DocumentFragment/ShadowRoot.querySelector(All) must be
        // scoped to descendants of the calling node, not the whole document —
        // the unscoped `_lumen_query_selector(_all)` above silently found nothing
        // for subtrees not yet attached to the document (`testharness.js` builds
        // its results table off-document before appending it).
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        reg!(scope, ctx, store,
            "_lumen_query_selector_scoped",
            move |node_id: u32, sel: String| -> Option<u32> {
                with_focus_state(&fnid, || {
                    let doc = d.lock().unwrap();
                    let scope = NodeId::from_raw(node_id);
                    find_first_within(&doc, scope, &sel).map(|n| n.raw())
                })
            }
        );
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        reg!(scope, ctx, store,
            "_lumen_query_selector_all_scoped",
            move |node_id: u32, sel: String| -> Vec<u32> {
                with_focus_state(&fnid, || {
                    let doc = d.lock().unwrap();
                    let scope = NodeId::from_raw(node_id);
                    query_all_scoped(&doc, scope, &sel)
                        .into_iter()
                        .map(|n| n.raw())
                        .collect()
                })
            }
        );
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store,
            "_lumen_node_matches_selector",
            move |node_id: u32, sel: String| -> bool {
                let run = || {
                    let doc = d.lock().unwrap();
                    let nid = NodeId::from_raw(node_id);
                    matches_selector(&doc, nid, &sel)
                };
                if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
            }
        );
        // PERF-NAV-O2: `el.closest(sel)` is the event-delegation primitive —
        // the JS loop paid `_lumen_node_matches_selector` + `_lumen_get_parent`
        // per ancestor (selector parse is already cached, the crossings were
        // not). Same walk, same `matches_selector` per level, one crossing.
        // DOM-parent chain only — closest() does not cross shadow boundaries,
        // exactly like the JS `get_parent` loop it replaces.
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store,
            "_lumen_closest",
            move |node_id: u32, sel: String| -> Option<u32> {
                let run = || {
                    let doc = d.lock().unwrap();
                    let mut cur = NodeId::from_raw(node_id);
                    for _ in 0..8192 {
                        doc.try_get(cur)?;
                        if matches_selector(&doc, cur, &sel) {
                            return Some(cur.raw());
                        }
                        match doc.try_get(cur).and_then(|n| n.parent) {
                            Some(p) => cur = p,
                            None => return None,
                        }
                    }
                    None
                };
                if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
            }
        );
        // :dir() pseudo-class for shim's element.matches()
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        reg!(scope, ctx, store,
            "_lumen_element_dir",
            move |node_id: u32, dir: String| -> bool {
                with_focus_state(&fnid, || {
                    let doc = d.lock().unwrap();
                    let nid = NodeId::from_raw(node_id);
                    lumen_layout::element_matches_dir(&doc, nid, &dir)
                })
            }
        );
        // DOM LS §4.2.6: `Element`/`DocumentFragment`/`ShadowRoot` querySelector(All)
        // must search only the calling node's descendants, not the whole document
        // (found while diagnosing P2-wpt S4 — `document.querySelectorAll` above was
        // wrongly reused for these scoped call sites, so a query against a detached
        // subtree — e.g. `testharness.js`'s `render()` template builder — always
        // returned nothing).
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let qc = Arc::clone(&query_cache);
        let tch = Arc::clone(&dom_touched);
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store,
            "_lumen_query_selector_scoped",
            move |node_id: u32, sel: String| -> Option<u32> {
                let run = || {
                    if sc.is_dom_static(&sel) {
                        let epoch = tch.lock().unwrap_or_else(|e| e.into_inner()).epoch();
                        if let Some(QueryHit::One(hit)) = qc.lookup(epoch, QueryScope::Node(node_id), &sel) {
                            return hit;
                        }
                        let doc = d.lock().unwrap();
                        let nid = NodeId::from_raw(node_id);
                        // BUG-919: `_lumen_subtree_has_details`'s insertion-hook
                        // pre-filter (`web_api_shim_tail_b.js`) can reach this
                        // with a stale/foreign id — same class of input as
                        // BUG-986's `_lumen_append_child` guard.
                        let hit = if doc.contains_id(nid) {
                            find_first_within(&doc, nid, &sel).map(|n| n.raw())
                        } else {
                            None
                        };
                        qc.store(epoch, QueryScope::Node(node_id), &sel, QueryHit::One(hit));
                        return hit;
                    }
                    let doc = d.lock().unwrap();
                    let nid = NodeId::from_raw(node_id);
                    // BUG-919: `_lumen_subtree_has_details`'s insertion-hook
                    // pre-filter (`web_api_shim_tail_b.js`) can reach this
                    // with a stale/foreign id — same class of input as
                    // BUG-986's `_lumen_append_child` guard.
                    if !doc.contains_id(nid) {
                        return None;
                    }
                    find_first_within(&doc, nid, &sel).map(|n| n.raw())
                };
                if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
            }
        );
        let d = Arc::clone(&doc);
        let fnid = mirror.clone();
        let qc = Arc::clone(&query_cache);
        let tch = Arc::clone(&dom_touched);
        let sc = Arc::clone(&selector_class);
        reg!(scope, ctx, store,
            "_lumen_query_selector_all_scoped",
            move |node_id: u32, sel: String| -> Vec<u32> {
                let run = || {
                    if sc.is_dom_static(&sel) {
                        let epoch = tch.lock().unwrap_or_else(|e| e.into_inner()).epoch();
                        if let Some(QueryHit::All(hit)) = qc.lookup(epoch, QueryScope::Node(node_id), &sel) {
                            return hit;
                        }
                        let doc = d.lock().unwrap();
                        let nid = NodeId::from_raw(node_id);
                        // BUG-919: same stale-id guard as `_lumen_query_selector_scoped` above.
                        let hit: Vec<u32> = if doc.contains_id(nid) {
                            query_all_within(&doc, nid, &sel)
                                .into_iter()
                                .map(|n| n.raw())
                                .collect()
                        } else {
                            Vec::new()
                        };
                        qc.store(epoch, QueryScope::Node(node_id), &sel, QueryHit::All(hit.clone()));
                        return hit;
                    }
                    let doc = d.lock().unwrap();
                    let nid = NodeId::from_raw(node_id);
                    // BUG-919: same stale-id guard as `_lumen_query_selector_scoped` above.
                    if !doc.contains_id(nid) {
                        return Vec::new();
                    }
                    query_all_within(&doc, nid, &sel)
                        .into_iter()
                        .map(|n| n.raw())
                        .collect()
                };
                if sc.skips_flush(&sel) { run() } else { with_focus_state(&fnid, run) }
            }
        );
        // BUG-1694: `getElementsByTagName(NS)` used to enumerate `'*'` and
        // then call `_lumen_get_local_name`/`_lumen_get_namespace_uri` per
        // element — two JS↔Rust crossings per node per call. On a ~17k-node
        // document every parser-end scan (`_lumen_link_hints_scan`,
        // `_lumen_script_empty_src_scan`, `_lumen_details_open_scan`, …)
        // cost seconds. The whole match now happens inside one native pass
        // with the same rules the JS predicates encode (BUG-416).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_elements_by_tag",
            move |qualified_name: String| -> Vec<u32> {
                let doc = d.lock().unwrap();
                query_all(&doc, "*")
                    .into_iter()
                    .filter(|&n| tag_name_matches(doc.get(n), &qualified_name))
                    .map(|n| n.raw())
                    .collect()
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_elements_by_tag_scoped",
            move |node_id: u32, qualified_name: String| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-919: same stale-id guard as `_lumen_query_selector_all_scoped` above.
                if !doc.contains_id(nid) {
                    return Vec::new();
                }
                query_all_within(&doc, nid, "*")
                    .into_iter()
                    .filter(|&n| tag_name_matches(doc.get(n), &qualified_name))
                    .map(|n| n.raw())
                    .collect()
            }
        );
        // PERF-SHIM-DOM: does any descendant of `node_id` carry this tag? The
        // `details` insertion hooks ask exactly this, once per insertion, and the
        // scoped `querySelector('details')` they used re-ran the selector matcher
        // over the inserted subtree on every DOM epoch (measured 3.6 ms per call
        // at 300 children under one parent; on `vkvideo.ru` the whole load tick
        // was in it). A direct arena walk with a tag compare answers the same
        // question in O(subtree) pointer hops and no selector parse/match.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_subtree_has_tag",
            move |node_id: u32, qualified_name: String| -> bool {
                let doc = d.lock().unwrap();
                let start = NodeId::from_raw(node_id);
                if !doc.contains_id(start) {
                    return false;
                }
                let mut stack: Vec<NodeId> = doc.get(start).children.iter().rev().copied().collect();
                while let Some(id) = stack.pop() {
                    let node = doc.get(id);
                    if tag_name_matches(node, &qualified_name) {
                        return true;
                    }
                    stack.extend(node.children.iter().rev().copied());
                }
                false
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_elements_by_tag_ns",
            move |namespace: Option<String>, local_name: String| -> Vec<u32> {
                let doc = d.lock().unwrap();
                query_all(&doc, "*")
                    .into_iter()
                    .filter(|&n| {
                        tag_ns_matches(doc.get(n), namespace.as_deref(), &local_name)
                    })
                    .map(|n| n.raw())
                    .collect()
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_elements_by_tag_ns_scoped",
            move |node_id: u32, namespace: Option<String>, local_name: String| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    return Vec::new();
                }
                query_all_within(&doc, nid, "*")
                    .into_iter()
                    .filter(|&n| {
                        tag_ns_matches(doc.get(n), namespace.as_deref(), &local_name)
                    })
                    .map(|n| n.raw())
                    .collect()
            }
        );
    }
    Ok(())
}

/// Node and element property reads and writes (attributes, text, classes).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // BUG-1118 added the 8th; mirrors the rest of this file's install_* fns
pub(crate) fn install_node_properties(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    dom_dirty: Arc<AtomicBool>,
    flush_stale: Arc<AtomicBool>,
    dom_touched: Arc<Mutex<DomTouched>>,
    image_load_hook: Option<Arc<dyn lumen_core::ext::ImageLoadHook>>,
) -> JsResult<()> {
    // ── node properties ──────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_tag_name", move |node_id: u32| -> String {
            let doc = d.lock().unwrap();
            let nid = NodeId::from_raw(node_id);
            // BUG-986: stale/foreign NodeId — degrade instead of panicking.
            let Some(node) = doc.try_get(nid) else {
                return String::new();
            };
            match &node.data {
                NodeData::Element { name, .. } => name.local.to_ascii_uppercase(),
                // BUG-863: a CDATASection is a Text node with its own nodeName.
                NodeData::Text(_) if doc.is_cdata_section(nid) => "#cdata-section".into(),
                NodeData::Text(_) => "#text".into(),
                NodeData::Document => "#document".into(),
                NodeData::Comment(_) => "#comment".into(),
                // DOM LS §4.9 nodeName: for a ProcessingInstruction, the target.
                NodeData::ProcessingInstruction { target, .. } => target.clone(),
                NodeData::Doctype { .. } => "html".into(),
                NodeData::ShadowRoot { .. } => "#shadow-root".into(),
                NodeData::DocumentFragment => "#document-fragment".into(),
            }
        });
        let d = Arc::clone(&doc);
        // BUG-367: DOM LS §4.9 `localName` — the name exactly as stored, i.e.
        // lower-case for HTML (both the parser and `createElement` normalize) and
        // original case for foreign content (`createElementNS('…/svg',
        // 'linearGradient')`). Only `_lumen_get_tag_name` above upper-cases, and
        // only because the shim's tag→interface table is keyed on that form; the
        // shim derives the web-visible `tagName` from this local name plus the
        // namespace. `None` for non-elements, which have no local name at all.
        reg!(scope, ctx, store, 
            "_lumen_get_local_name",
            move |node_id: u32| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                match doc.try_get(nid).map(|n| &n.data) {
                    Some(NodeData::Element { name, .. }) => Some(name.local.clone()),
                    _ => None,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_is_text_node",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                matches!(doc.try_get(nid).map(|n| &n.data), Some(NodeData::Text(_)))
            }
        );
        let d = Arc::clone(&doc);
        // BUG-863: a Text node that is a DOM §4.12 CDATASection — still
        // `_lumen_is_text_node`, this only picks nodeType 4 / the prototype.
        reg!(scope, ctx, store,
            "_lumen_is_cdata_section",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                doc.is_cdata_section(NodeId::from_raw(node_id))
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_is_comment_node",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                matches!(doc.try_get(nid).map(|n| &n.data), Some(NodeData::Comment(_)))
            }
        );
        let d = Arc::clone(&doc);
        // GAP-XMLDOC срез 23 (BUG-786): a live, parser-created `<?target data?>`
        // node — distinguishes it from a Comment for the wrapper's `nodeType`/
        // prototype selection below, same role `_lumen_is_comment_node` plays.
        reg!(scope, ctx, store,
            "_lumen_is_processing_instruction_node",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                matches!(doc.try_get(nid).map(|n| &n.data), Some(NodeData::ProcessingInstruction { .. }))
            }
        );
        // PERF-NAV-O2: `node.nodeType` used to cost up to four crossings
        // (`_lumen_is_text_node` → `_lumen_is_cdata_section` /
        // `_lumen_is_comment_node` → `_lumen_is_processing_instruction_node`)
        // on EVERY read — tree walks and reconciler diffs read it per node.
        // One native returns the DOM §4.2 nodeType directly; a stale id
        // answers 1, exactly what the old chain produced for it.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_node_type",
            move |node_id: u32| -> u32 {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let Some(node) = doc.try_get(nid) else { return 1; };
                match &node.data {
                    NodeData::Document => 9,
                    NodeData::Doctype { .. } => 10,
                    NodeData::ShadowRoot { .. } | NodeData::DocumentFragment => 11,
                    NodeData::Element { .. } => 1,
                    NodeData::Text(_) => {
                        if doc.is_cdata_section(nid) { 4 } else { 3 }
                    }
                    NodeData::Comment(_) => 8,
                    NodeData::ProcessingInstruction { .. } => 7,
                }
            }
        );
        // BUG-321: DocumentType support (mirrors the rquickjs registration in
        // dom.rs). See there for the rationale.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_is_doctype",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                matches!(doc.try_get(nid).map(|n| &n.data), Some(NodeData::Doctype { .. }))
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_document_doctype", move || -> Option<u32> {
            let doc = d.lock().unwrap();
            let root = doc.root();
            doc.try_get(root)?
                .children
                .iter()
                .copied()
                .find(|&c| matches!(doc.try_get(c).map(|n| &n.data), Some(NodeData::Doctype { .. })))
                .map(|n| n.raw())
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_doctype_field",
            move |node_id: u32, which: String| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                match doc.try_get(nid).map(|n| &n.data) {
                    Some(NodeData::Doctype {
                        name,
                        public_id,
                        system_id,
                    }) => Some(match which.as_str() {
                        "public" => public_id.clone(),
                        "system" => system_id.clone(),
                        _ => name.clone(),
                    }),
                    _ => None,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_namespace_uri",
            move |node_id: u32| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                match doc.try_get(nid).map(|n| &n.data) {
                    Some(NodeData::Element { name, .. }) => namespace_uri(&name.namespace),
                    _ => None,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_attr",
            move |node_id: u32, name: String| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                doc.try_get(nid)?.get_attr(&name).map(|s| s.to_string())
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_attr_namespace_uri",
            // DOM §4.9.2 `Attr.namespaceURI` (GAP-XMLDOC срез 10, BUG-685):
            // parser-built foreign attributes (`xlink:href` and friends,
            // §13.2.6.5 "adjust foreign attributes") carry a real
            // `Namespace` on `Attribute.name` — this surfaces it, matching
            // by the attribute's full qualified name the same way
            // `_lumen_get_attr`/`_lumen_get_attr_names` already do (BUG-309:
            // `namespaceURI` was hardcoded `null` because this native did
            // not exist yet).
            move |node_id: u32, name: String| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                match doc.try_get(nid).map(|n| &n.data) {
                    Some(NodeData::Element { attrs, .. }) => attrs
                        .iter()
                        .find(|a| a.name.local.eq_ignore_ascii_case(&name))
                        .and_then(|a| namespace_uri(&a.name.namespace)),
                    _ => None,
                }
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        let img_hook = image_load_hook.clone();
        reg!(scope, ctx, store,
            "_lumen_set_attr",
            move |node_id: u32, name: String, value: String| -> Option<String> {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                if !doc.contains_id(nid) {
                    return None;
                }
                let old = doc.get(nid).get_attr(&name).map(|s| s.to_string());
                set_attribute(&mut doc, nid, &name, &value);
                // BUG-341 S7: only record when the value actually changed —
                // mirrors `lumen_chrome::model::set_attr`'s change-detection
                // (bind_model writes idempotently every cycle regardless of
                // whether the value changed).
                let changed = old.as_deref() != Some(value.as_str());
                if changed {
                    record_dom_touch_attr(&touched, nid, &name, old.as_deref());
                }
                // BUG-1118: HTML LS §4.8.4.3 "update the image data" — a
                // script assigning `<img>.src`/`setAttribute('src', …)` must
                // queue the fetch right now, in parallel, not wait for the
                // next relayout (which may not run until the current script,
                // possibly itself blocked in a synchronous network call,
                // returns). See `ImageLoadHook`'s doc comment for the exact
                // scope of what this covers.
                if changed && let Some(hook) = &img_hook {
                    queue_img_after_attr_change(&doc, nid, &name, hook.as_ref());
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
                // Return the pre-write value so the shim's `setAttribute` does
                // not cross into Rust a second time to fetch it.
                old
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_remove_attr", move |node_id: u32, name: String| {
            let mut doc = d.lock().unwrap();
            let nid = NodeId::from_raw(node_id);
            // BUG-986: stale/foreign NodeId — degrade instead of panicking.
            if !doc.contains_id(nid) {
                return;
            }
            let before = doc.get(nid).get_attr(&name).map(|s| s.to_string());
            remove_attribute(&mut doc, nid, &name);
            if before.is_some() {
                record_dom_touch_attr(&touched, nid, &name, before.as_deref());
            }
            dirty.store(true, Ordering::Relaxed);
            stale.store(true, Ordering::Relaxed);
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_find_attr_by_ns",
            // DOM §4.9.2 `getAttributeNS`/`hasAttributeNS`/`removeAttributeNS`
            // (GAP-XMLDOC срез 10, BUG-685, BUG-309): resolves (namespace URI,
            // local name) to the attribute's stored qualified name (e.g.
            // `xlink:href`), so the JS wrapper can hand that straight to the
            // existing plain-name `_lumen_get_attr`/`_lumen_remove_attr`.
            // `None` for "not found" — distinct from an empty qualified name.
            move |node_id: u32, ns: Option<String>, local_name: String| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                if !doc.contains_id(nid) {
                    return None;
                }
                find_attr_by_namespace(&doc, nid, ns.as_deref(), &local_name)
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store,
            "_lumen_set_attr_ns",
            // `setAttributeNS(namespace, qualifiedName, value)` (GAP-XMLDOC
            // срез 10, BUG-685, BUG-309): unlike `_lumen_set_attr`, tags the
            // attribute with the namespace the caller declared instead of
            // always `Html`.
            move |node_id: u32, ns: Option<String>, qualified_name: String, value: String| {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                if !doc.contains_id(nid) {
                    return;
                }
                let old = doc.get(nid).get_attr(&qualified_name).map(|s| s.to_string());
                set_attribute_ns(&mut doc, nid, ns.as_deref(), &qualified_name, &value);
                if old.as_deref() != Some(value.as_str()) {
                    record_dom_touch(&touched, nid);
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
        // ── Form-control runtime value (BUG-441) ────────────────────────────
        // `el.value` is NOT the `value` content attribute: the attribute only
        // seeds the control's value and then stays put as its *default*
        // (HTML LS §4.10.5.5). The current value lives in the document, where
        // layout and form submission read it, so a script assignment reaches
        // the screen and the submitted data instead of dying in a JS shadow.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_dirty_value",
            move |node_id: u32| -> Option<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                doc.dirty_value(nid).map(|s| s.to_string())
            }
        );
        // ── Text selection of <input>/<textarea> (UX-SELECTION-API) ─────────
        // Held in the document so the shell's caret and `selectionStart` /
        // `setSelectionRange()` read and write the same slot. Reply is
        // `"start,end,dir"` (UTF-16 offsets; dir 0 none / 1 forward / 2 backward).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_text_selection", move |node_id: u32| -> Option<String> {
            let doc = d.lock().unwrap();
            doc.text_selection(NodeId::from_raw(node_id))
                .map(|s| format!("{},{},{}", s.start, s.end, s.dir))
        });
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_set_text_selection_native",
            move |node_id: u32, start: u32, end: u32, dir: u32| {
                let mut doc = d.lock().unwrap();
                doc.set_text_selection(NodeId::from_raw(node_id), start, end, dir as u8, true);
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_clear_text_selection", move |node_id: u32| {
            d.lock().unwrap().clear_text_selection(NodeId::from_raw(node_id));
        });
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, 
            "_lumen_set_dirty_value",
            move |node_id: u32, value: String| {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let changed = doc.dirty_value(nid) != Some(value.as_str());
                doc.set_control_value(nid, value);
                if changed {
                    // The value drives `:placeholder-shown` / `:in-range` and
                    // the painted text — same restyle trigger as an attribute.
                    record_dom_touch(&touched, nid);
                    dirty.store(true, Ordering::Relaxed);
                    stale.store(true, Ordering::Relaxed);
                }
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_clear_dirty_value", move |node_id: u32| {
            let mut doc = d.lock().unwrap();
            let nid = NodeId::from_raw(node_id);
            if doc.dirty_value(nid).is_some() {
                doc.clear_control_value(nid);
                record_dom_touch(&touched, nid);
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        });
        // ── Checkbox/radio runtime checkedness (BUG-444) ────────────────────
        // Same shape as the dirty-value trio above: `el.checked` is NOT the
        // `checked` content attribute — the attribute only seeds the default
        // that `defaultChecked`/`form.reset()` restore (HTML LS §4.10.5.5).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_dirty_checked",
            move |node_id: u32| -> Option<bool> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                doc.dirty_checked(nid)
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store,
            "_lumen_set_dirty_checked",
            move |node_id: u32, checked: bool| {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let changed = doc.dirty_checked(nid) != Some(checked);
                doc.set_control_checked(nid, checked);
                if changed {
                    // Drives `:checked`/`:indeterminate` and the painted mark
                    // — same restyle trigger as an attribute change.
                    record_dom_touch(&touched, nid);
                    dirty.store(true, Ordering::Relaxed);
                    stale.store(true, Ordering::Relaxed);
                }
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_clear_dirty_checked", move |node_id: u32| {
            let mut doc = d.lock().unwrap();
            let nid = NodeId::from_raw(node_id);
            if doc.dirty_checked(nid).is_some() {
                doc.clear_control_checked(nid);
                record_dom_touch(&touched, nid);
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        });
        // ── input.indeterminate (HTML LS §4.10.5.3.16) ──────────────────────
        // Document-side like the dirty maps: cloning steps copy it and it
        // survives wrapper GC. No content attribute, no reset path.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_indeterminate",
            move |node_id: u32| -> bool {
                let doc = d.lock().unwrap();
                doc.is_indeterminate(NodeId::from_raw(node_id))
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store,
            "_lumen_set_indeterminate",
            move |node_id: u32, on: bool| {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let changed = doc.is_indeterminate(nid) != on;
                doc.set_indeterminate(nid, on);
                if changed {
                    // Drives `:indeterminate` matching and the painted mark.
                    record_dom_touch(&touched, nid);
                    dirty.store(true, Ordering::Relaxed);
                    stale.store(true, Ordering::Relaxed);
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_attr_names",
            move |node_id: u32| -> Vec<String> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: stale/foreign NodeId — degrade instead of panicking.
                match doc.try_get(nid).map(|n| &n.data) {
                    Some(NodeData::Element { attrs, .. }) => {
                        attrs.iter().map(|a| a.name.local.to_string()).collect()
                    }
                    _ => Vec::new(),
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_text_content",
            move |node_id: u32| -> String {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    return String::new();
                }
                collect_text_content(&doc, nid)
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, 
            "_lumen_set_text_content",
            move |node_id: u32, text: String| {
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    log_foreign_node_id(&doc, "_lumen_set_text_content", node_id);
                    return;
                }
                set_text_content(&mut doc, nid, &text);
                // BUG-341 S7: record `nid` itself (not just its parent) —
                // a text/childList change here can flip `:empty` for `nid`.
                record_dom_touch_child_list(&touched, nid);
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_inner_html",
            move |node_id: u32| -> String {
                // BUG-368: real HTML fragment serialization of `nid`'s children
                // (was a Phase-0 stub that returned plain `textContent`).
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    return String::new();
                }
                let mut out = String::new();
                serialize_children(&doc, nid, &mut out);
                out
            }
        );
        // BUG-1064: `getHTML()` — innerHTML plus shadow roots as
        // `<template shadowrootmode>`. `explicit`: comma-separated nids of
        // `shadowRoots`; `flags`: `nid:bits` pairs (1 delegatesFocus,
        // 2 clonable, 4 serializable) from the JS-side init map.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_html",
            move |node_id: u32, serializable_all: bool, explicit: String, flags: String| -> String {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    return String::new();
                }
                let opts = ShadowOpts {
                    serializable_all,
                    explicit: explicit.split(',').filter_map(|t| t.parse().ok()).collect(),
                    flags,
                };
                let mut out = String::new();
                serialize_children_shadow(&doc, nid, &mut out, Some(&opts));
                out
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        let img_hook = image_load_hook.clone();
        reg!(scope, ctx, store,
            "_lumen_set_inner_html",
            move |node_id: u32, html: String| {
                // BUG-368: parse `html` as a fragment and replace `nid`'s children
                // with the result (was a Phase-0 stub that stored `html` verbatim
                // as a single text node — no element/comment structure at all).
                let mut doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    log_foreign_node_id(&doc, "_lumen_set_inner_html", node_id);
                    return;
                }
                // HTML LS §4.12.3 / DOM Parsing: у `<template>` разметка уходит
                // в его content-фрагмент, а не в сам элемент. На этом стоит
                // весь класс библиотек, собирающих DOM из шаблонов (Solid, lit,
                // Vue): `t.innerHTML = …; t.content.firstChild.cloneNode(true)`.
                // Пока разметка ложилась в сам элемент, `content` оставался
                // пустым и `firstChild` был null — форма входа id.tbank.ru
                // падала на `Cannot read properties of null (reading
                // 'cloneNode')` (2026-08-17).
                let target = if is_template_element(&doc, nid) {
                    match doc.template_content(nid) {
                        Some(frag) => frag,
                        None => {
                            let frag = doc.create_fragment();
                            doc.set_template_content(nid, frag);
                            frag
                        }
                    }
                } else {
                    nid
                };
                let old_children: Vec<NodeId> = doc.get(target).children.clone();
                for c in old_children {
                    doc.detach(c);
                }
                // GAP-XMLDOC срез 14 (BUG-685): `nid` — the actual element
                // `Element.innerHTML=` was called on ("context" per HTML LS
                // §13.4/DOM Parsing) — not `target`, which is redirected to
                // the template content fragment above and would report a
                // `DocumentFragment` with no namespace of its own.
                let new_children = parse_html_fragment_with_context(&mut doc, &html, Some(nid));
                for c in new_children {
                    doc.append_child(target, c);
                    // BUG-1118 срез 2: markup parsed straight from `innerHTML`
                    // carries `src` in from the start — `_lumen_set_attr` never
                    // fires for it, so this is the only hook point.
                    if let Some(hook) = &img_hook {
                        queue_pending_img_loads(&doc, c, hook.as_ref());
                    }
                }
                record_dom_touch_child_list(&touched, nid);
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_outer_html",
            move |node_id: u32| -> String {
                // BUG-351: serialize `nid` itself (open tag + attrs + children +
                // close tag for elements; escaped data for text/comment).
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                if !doc.contains_id(nid) {
                    return String::new();
                }
                let mut out = String::new();
                serialize_node(&doc, nid, &mut out);
                out
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_parse_html_fragment",
            move |html: String| -> Vec<u32> {
                // BUG-351: parses `html` and imports the result into the live
                // document as new, still-**detached** top-level nodes — callers
                // (outerHTML setter, insertAdjacentHTML) attach them via the
                // existing before/prepend/append/after/replaceWith JS helpers,
                // which already handle dirty/touched bookkeeping.
                let mut doc = d.lock().unwrap();
                parse_html_fragment(&mut doc, &html)
                    .into_iter()
                    .map(|n| n.raw())
                    .collect()
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_parse_html_fragment_ctx",
            move |html: String, ctx: u32| -> Vec<u32> {
                // document.write в foreign-контексте (SVG/MathML-родитель):
                // контекстный элемент решает namespace записанных узлов —
                // `<script xlink:href>` внутри <svg> становится SVG-скриптом
                // (execution-timing/142-143).
                let mut doc = d.lock().unwrap();
                parse_html_fragment_with_context(&mut doc, &html, Some(NodeId::from_raw(ctx)))
                    .into_iter()
                    .map(|n| n.raw())
                    .collect()
            }
        );
    }
    Ok(())
}

/// Parent/child/sibling traversal.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_tree_navigation(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
) -> JsResult<()> {
    // ── tree navigation ──────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_children",
            move |node_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: bubble/dispatch walks call this per ancestor — on a
                // stale id degrade to an empty list instead of killing the
                // window mid-dispatch (owa crash, 2026-09-04).
                let Some(node) = doc.try_get(nid) else {
                    return Vec::new();
                };
                node.children.iter().map(|c| c.raw()).collect()
            }
        );
        // `childNodes.length` / `hasChildNodes()` need the count, not the ids:
        // the `Vec<u32>` → JS array conversion costs ~160 ns per child, so a
        // 100-child list paid 16 µs just to answer `.length` (measured
        // 2026-12-08, example.com). Same stale-id degrade as above.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_child_count",
            move |node_id: u32| -> u32 {
                let doc = d.lock().unwrap();
                doc.try_get(NodeId::from_raw(node_id)).map_or(0, |n| n.children.len() as u32)
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_get_parent",
            move |node_id: u32| -> Option<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                // BUG-986: returning None ends the bubble walk at the stale
                // node — graceful, no process death.
                doc.try_get(nid).and_then(|n| n.parent).map(|p| p.raw())
            }
        );
        // BUG-1452: neighbours of `child` in `parent`'s list without copying the
        // whole list into a JS array — the MutationObserver wrappers asked
        // `_lumen_get_children` per insertion, which is O(n) in the sibling
        // count and made N appends quadratic. `[prev, next]`, `u32::MAX` = none
        // (also for a stale id or a child that is not in `parent`).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_siblings",
            move |parent_id: u32, child_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let none = vec![u32::MAX, u32::MAX];
                let Some(parent) = doc.try_get(NodeId::from_raw(parent_id)) else {
                    return none;
                };
                // Appends are the common case: look from the tail first.
                let Some(idx) = parent.children.iter().rposition(|c| c.raw() == child_id) else {
                    return none;
                };
                let prev = idx.checked_sub(1).map_or(u32::MAX, |i| parent.children[i].raw());
                let next = parent.children.get(idx + 1).map_or(u32::MAX, |c| c.raw());
                vec![prev, next]
            }
        );
        // PERF-NAV-O1: the shim's `nextSibling`/`previousSibling`/`firstChild`/
        // `lastChild`/`parentElement`/`nextElementSibling` getters each used to
        // fetch the parent's WHOLE child list (`_lumen_get_children`, a
        // u32-per-child JS array) plus `_lumen_get_parent`, then `indexOf`-scan
        // it in JS — and the element variants ran `_lumen_is_element_nid`
        // (three more crossings) PER CHILD. A `firstChild → nextSibling` walk
        // over k siblings cost 2k crossings and O(k²) JS. These natives answer
        // the same questions in ONE crossing with a Rust-side walk; the
        // `[prev, next]`/`Option` shapes and the `u32::MAX` sentinel match
        // `_lumen_get_siblings` above.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_siblings_of",
            move |node_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let none = vec![u32::MAX, u32::MAX];
                let nid = NodeId::from_raw(node_id);
                let Some(node) = doc.try_get(nid) else { return none; };
                let Some(pid) = node.parent else { return none; };
                let Some(parent) = doc.try_get(pid) else { return none; };
                let Some(idx) = parent.children.iter().position(|c| *c == nid) else {
                    return none;
                };
                let prev = idx.checked_sub(1).map_or(u32::MAX, |i| parent.children[i].raw());
                let next = parent.children.get(idx + 1).map_or(u32::MAX, |c| c.raw());
                vec![prev, next]
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_first_child",
            move |node_id: u32| -> Option<u32> {
                let doc = d.lock().unwrap();
                doc.try_get(NodeId::from_raw(node_id))
                    .and_then(|n| n.children.first())
                    .map(|c| c.raw())
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_last_child",
            move |node_id: u32| -> Option<u32> {
                let doc = d.lock().unwrap();
                doc.try_get(NodeId::from_raw(node_id))
                    .and_then(|n| n.children.last())
                    .map(|c| c.raw())
            }
        );
        // Element-only variants. `NodeData::Element` is the authoritative
        // element check — the JS-side `_lumen_is_element_nid` heuristic
        // (tag name not `#`-prefixed) exists only because no such native did.
        let is_el = |doc: &lumen_dom::Document, id: NodeId| -> bool {
            matches!(doc.try_get(id).map(|n| &n.data), Some(lumen_dom::NodeData::Element { .. }))
        };
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_element_children",
            move |node_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let Some(node) = doc.try_get(NodeId::from_raw(node_id)) else {
                    return Vec::new();
                };
                node.children
                    .iter()
                    .filter(|c| is_el(&doc, **c))
                    .map(|c| c.raw())
                    .collect()
            }
        );
        // Count-only twin: `children.length` / `childElementCount` must not pay
        // the per-child array conversion (~160 ns each).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_element_child_count",
            move |node_id: u32| -> u32 {
                let doc = d.lock().unwrap();
                let Some(node) = doc.try_get(NodeId::from_raw(node_id)) else {
                    return 0;
                };
                node.children.iter().filter(|c| is_el(&doc, **c)).count() as u32
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_element_siblings_of",
            move |node_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let none = vec![u32::MAX, u32::MAX];
                let nid = NodeId::from_raw(node_id);
                let Some(node) = doc.try_get(nid) else { return none; };
                let Some(pid) = node.parent else { return none; };
                let Some(parent) = doc.try_get(pid) else { return none; };
                let Some(idx) = parent.children.iter().position(|c| *c == nid) else {
                    return none;
                };
                let prev = parent.children[..idx]
                    .iter()
                    .rev()
                    .find(|c| is_el(&doc, **c))
                    .map_or(u32::MAX, |c| c.raw());
                let next = parent.children[idx + 1..]
                    .iter()
                    .find(|c| is_el(&doc, **c))
                    .map_or(u32::MAX, |c| c.raw());
                vec![prev, next]
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_get_parent_element",
            move |node_id: u32| -> Option<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let pid = doc.try_get(nid).and_then(|n| n.parent)?;
                is_el(&doc, pid).then(|| pid.raw())
            }
        );
        // PERF-NAV-O2: `getRootNode()` climbed the ancestor chain in JS —
        // `_lumen_get_parent` per level, `_lumen_is_shadow_root` +
        // `_lumen_get_shadow_root_host` + `_lumen_get_shadow_root_mode` at the
        // top — O(depth) crossings per call. The climb runs Rust-side; the
        // answer is `[top nid, is_shadow_root]` so the JS side pays the
        // shadow-root wrap extras only when the answer actually is one.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_root_node_nid",
            move |nid_raw: u32, composed: bool| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let mut cur = NodeId::from_raw(nid_raw);
                for _ in 0..8192 {
                    if doc.try_get(cur).is_none() {
                        return vec![nid_raw, 0];
                    }
                    let node = doc.get(cur);
                    match node.parent {
                        Some(p) => cur = p,
                        None => {
                            if matches!(node.data, NodeData::ShadowRoot { .. }) {
                                if composed
                                    && let Some(host) = doc.shadow_host_of(cur)
                                {
                                    cur = host;
                                    continue;
                                }
                                return vec![cur.raw(), 1];
                            }
                            return vec![cur.raw(), 0];
                        }
                    }
                }
                vec![cur.raw(), 0]
            }
        );
        // PERF-NAV-O2: `_lumen_ancestor_nids` (compareDocumentPosition) built
        // the [self..root] chain with one `_lumen_get_parent` crossing per
        // level, twice per call. Same chain, one crossing.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_ancestor_chain",
            move |node_id: u32| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let nid = NodeId::from_raw(node_id);
                let mut out = vec![nid.raw()];
                let mut cur = nid;
                for _ in 0..8192 {
                    let Some(node) = doc.try_get(cur) else { break };
                    match node.parent {
                        Some(p) => {
                            out.push(p.raw());
                            cur = p;
                        }
                        None => break,
                    }
                }
                out
            }
        );
        // PERF-NAV-O2: `node.contains(other)` / the insertion-validity check
        // (`_lumen_node_contains`) walked `other`'s ancestor chain in JS — one
        // `_lumen_get_parent` crossing per level, per call, and DOM builders
        // pay it on every append. Same DOM-parent walk (NOT shadow-inclusive,
        // matching `Node.contains`), one crossing.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_contains_nid",
            move |anc: u32, node: u32| -> bool {
                let doc = d.lock().unwrap();
                let a = NodeId::from_raw(anc);
                let mut cur = NodeId::from_raw(node);
                // DOM trees are shallow; the bound only guards a corrupt arena.
                for _ in 0..8192 {
                    if cur == a {
                        return true;
                    }
                    match doc.try_get(cur).and_then(|n| n.parent) {
                        Some(p) => cur = p,
                        None => return false,
                    }
                }
                false
            }
        );
        // PERF-NAV-O2: `_lumen_event_path` built the propagation path in JS —
        // `_lumen_get_parent` per ancestor, `_lumen_is_shadow_root` +
        // `_lumen_get_shadow_root_host` (itself an ancestor walk) at every
        // shadow boundary — ~2-3 crossings PER LEVEL PER EVENT, and input
        // events fire constantly. The identical walk runs Rust-side in one
        // crossing: `[target, parent, …]` up to but excluding the document
        // root, with `u32::MAX` appended as the "reached root" marker the JS
        // side turns into the document/window sentinels. A stale mid-walk id
        // simply ends the path, like the old `try_get`-degraded getters did.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_event_ancestor_path",
            move |node_id: u32, cross_shadow: bool| -> Vec<u32> {
                let doc = d.lock().unwrap();
                let root = doc.root();
                let mut out = Vec::new();
                let mut cur = NodeId::from_raw(node_id);
                // Same 1024 bound the JS loop carried against arena cycles.
                for _ in 0..1024 {
                    if cur == root {
                        out.push(u32::MAX);
                        return out;
                    }
                    out.push(cur.raw());
                    let Some(node) = doc.try_get(cur) else { return out; };
                    match node.parent {
                        Some(p) => cur = p,
                        None => {
                            if cross_shadow
                                && matches!(node.data, NodeData::ShadowRoot { .. })
                                && let Some(host) = doc.shadow_host_of(cur)
                            {
                                cur = host;
                            } else {
                                return out;
                            }
                        }
                    }
                }
                out
            }
        );
    }
    Ok(())
}

/// DOM node count for diagnostics.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_node_count(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
) -> JsResult<()> {
    // ── DOM node count ───────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_dom_node_count",
            move || -> u32 {
                d.lock().unwrap().node_count() as u32
            }
        );
    }
    Ok(())
}

/// BUG-1160: synchronous reclaim of detached, unreferenced nodes, called by the
/// shim when `_lumen_create_*` reports `MAX_DOM_NODES` reached.
///
/// The shell's 30 s idle GC tick (`gc_tick.rs`) cannot help a page that builds
/// and drops nodes in one synchronous script — `WeakRef` targets stay pinned
/// until the job ends and the `FinalizationRegistry` cleanup runs as a later
/// platform task, so `Document::js_refs` never drops inside the loop. Here the
/// native forces the sequence itself: lift the kept-objects pin, run a V8 GC,
/// pump the platform queue (runs the finalizer callbacks, which call
/// `_lumen_dom_release_ref` — hence the document lock is NOT held across it),
/// then `dead_node_ids` + `reclaim_dead_nodes`.
///
/// Returns the freed node indices (for `_lumen_gc_collect`'s JS-side purge), or
/// an empty array. A pass that freed nothing suppresses the next one for
/// `RECLAIM_BACKOFF`, so a page that really holds 50 000 live nodes does not
/// pay a full GC per failed `createElement`.
#[allow(clippy::unwrap_used)]  // как у соседних секций: poisoned doc-мьютекс = паника потока JS
pub(crate) fn install_dom_reclaim(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<crate::v8_compat::OwnedNativeFnScoped>,
    doc: Arc<Mutex<lumen_dom::Document>>,
) -> JsResult<()> {
    const RECLAIM_BACKOFF: std::time::Duration = std::time::Duration::from_millis(500);
    let last_empty: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let native = Box::new(
        move |scope: &mut v8::PinScope, _args: &v8::FunctionCallbackArguments, rv: &mut v8::ReturnValue| {
            if let Ok(g) = last_empty.lock()
                && g.is_some_and(|t| t.elapsed() < RECLAIM_BACKOFF)
            {
                rv.set(v8::Array::new(scope, 0).into());
                return;
            }
            let platform = v8::V8::get_current_platform();
            scope.clear_kept_objects();
            scope.low_memory_notification();
            scope.low_memory_notification();
            while v8::Platform::pump_message_loop(&platform, scope, false) {}
            let freed: Vec<u32> = {
                let mut d = doc.lock().unwrap();
                let dead = d.dead_node_ids();
                d.reclaim_dead_nodes(&dead);
                dead.iter().map(|n| n.index() as u32).collect()
            };
            if let Ok(mut g) = last_empty.lock() {
                *g = freed.is_empty().then(std::time::Instant::now);
            }
            let elems: Vec<v8::Local<v8::Value>> =
                freed.iter().map(|&i| v8::Number::new(scope, f64::from(i)).into()).collect();
            rv.set(v8::Array::new_with_elements(scope, &elems).into());
        },
    );
    crate::v8_compat::register_v8_native_scoped(scope, ctx, store, "_lumen_dom_reclaim_now", native)
}

/// `appendChild`/`removeChild`/`insertBefore` and friends.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // BUG-1118 срез 2 added the 8th; mirrors install_node_properties
pub(crate) fn install_tree_mutation(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    dom_dirty: Arc<AtomicBool>,
    flush_stale: Arc<AtomicBool>,
    dom_touched: Arc<Mutex<DomTouched>>,
    image_load_hook: Option<Arc<dyn lumen_core::ext::ImageLoadHook>>,
) -> JsResult<()> {
    // ── tree mutation ────────────────────────────────────────────────────────
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_create_element",
            move |tag: String| -> i32 {
                let mut doc = d.lock().unwrap();
                // Returns -1 when MAX_DOM_NODES is reached; JS shim checks `nid < 0`.
                // Must be i32, not u32: `IntoJsReturn for u32` widens via `as f64`,
                // which turns a u32::MAX sentinel into the *positive* 4294967295
                // (unlike the rquickjs FFI, which happened to truncate u32 to a
                // signed 32-bit value) — the shim's `< 0` check would then miss the
                // sentinel and index the arena out of bounds.
                match doc.try_create_element(QualName::html(tag.to_ascii_lowercase())) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_create_element_ns",
            move |ns: String, local: String| -> i32 {
                let mut doc = d.lock().unwrap();
                // Foreign-content namespace selection. SVG/MathML keep the local
                // name's original case (case-sensitive tags like `linearGradient`,
                // and the sole case-sensitive MathML attribute `definitionURL` is
                // handled elsewhere); the empty string means "no namespace" per DOM
                // §4.5 "validate and extract" (BUG-328, e.g. `createElementNS(null/"",
                // name)` — the JS shim normalizes `null`/`undefined` to `""` before
                // this call), distinct from HTML. Any other namespace URI is now kept
                // verbatim via `Namespace::Other` instead of silently collapsing to
                // HTML (GAP-XMLDOC срез 36, BUG-830's element-creation half — the
                // attribute half, `resolve_attribute_namespace`, is unrelated and
                // unchanged). Returns -1 on overflow (see `_lumen_create_element`
                // above for why this must be i32, not u32).
                let namespace = Namespace::from_uri(if ns.is_empty() { None } else { Some(ns.as_str()) });
                match doc.try_create_element(QualName { namespace, local }) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_create_text_node",
            move |text: String| -> i32 {
                let mut doc = d.lock().unwrap();
                // Returns -1 when MAX_DOM_NODES is reached; JS shim checks `nid < 0`
                // (BUG-418: was ungated, letting the arena grow past the limit).
                match doc.try_create_text(text) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, 
            "_lumen_create_comment",
            move |text: String| -> i32 {
                let mut doc = d.lock().unwrap();
                // Returns -1 when MAX_DOM_NODES is reached; JS shim checks `nid < 0`
                // (BUG-418: was ungated, letting the arena grow past the limit).
                match doc.try_create_comment(text) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        // BUG-1055: promotes a detached JS-only ProcessingInstruction to an
        // arena node on insertion; same -1-on-overflow contract as above.
        reg!(scope, ctx, store,
            "_lumen_create_processing_instruction",
            move |target: String, data: String| -> i32 {
                let mut doc = d.lock().unwrap();
                match doc.try_create_processing_instruction(target, data) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_create_cdata_section",
            move |text: String| -> i32 {
                let mut doc = d.lock().unwrap();
                // BUG-863: same -1-on-overflow contract as `_lumen_create_text_node`.
                match doc.try_create_cdata_section(text) {
                    Ok(nid) => nid.index() as i32,
                    Err(_) => -1,
                }
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        let img_hook = image_load_hook.clone();
        reg!(scope, ctx, store,
            "_lumen_append_child",
            move |parent_id: u32, child_id: u32| {
                let mut doc = d.lock().unwrap();
                let parent = NodeId::from_raw(parent_id);
                let child = NodeId::from_raw(child_id);
                // BUG-986: appendChild was the native on the panic stack in all
                // three live runs of 2026-09-04 (amazon WAF challenge, owa,
                // bing) — a stale/foreign id must not kill the window.
                if !doc.contains_id(parent) || !doc.contains_id(child) {
                    log_foreign_node_id(&doc, "_lumen_append_child parent", parent_id);
                    log_foreign_node_id(&doc, "_lumen_append_child child", child_id);
                    return;
                }
                // BUG-935 срез 60: moving a node out of another parent changes *that*
                // parent's child list too (`:first-child`, `+` of its remaining children).
                // BUG-935 срез 89: each list gets the edit with the ends it touched.
                let probe = probe_child_edit(&doc, child);
                doc.append_child(parent, child);
                // BUG-341 S7: record the container — covers `parent`'s own
                // `:empty`/nth-child-of-its-parent state plus the reconciled
                // children (all within `restyle_root_set_for_node_change`'s
                // parent-subtree invalidation).
                record_child_edit(&touched, &doc, &probe, child, Some(parent));
                // BUG-1118 срез 2: `child` may already be a fully-built
                // `<img src>` subtree (cloneNode(true), or a fragment from
                // `_lumen_parse_html_fragment`) — see `queue_pending_img_loads`.
                if let Some(hook) = &img_hook {
                    queue_pending_img_loads(&doc, child, hook.as_ref());
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, 
            "_lumen_remove_child",
            move |_parent_id: u32, child_id: u32| {
                let mut doc = d.lock().unwrap();
                let child = NodeId::from_raw(child_id);
                // BUG-986: same stale-id guard as `_lumen_append_child`.
                if !doc.contains_id(child) {
                    log_foreign_node_id(&doc, "_lumen_remove_child", child_id);
                    return;
                }
                // Read the authoritative parent from the DOM (not the
                // JS-supplied `_parent_id`) before detaching.
                let probe = probe_child_edit(&doc, child);
                doc.detach(child);
                record_child_edit(&touched, &doc, &probe, child, None);
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
        // GAP-P3GCJSDOM: real refcount edge from a live JS wrapper to the
        // `NodeId` it wraps. `_lumen_make_element` calls `acquire_ref` the
        // first time it mints a wrapper for a nid, then registers the
        // wrapper with a `FinalizationRegistry` that calls `release_ref`
        // once V8 actually collects it — see `_lumen_make_element` in
        // `web_api_shim_mid.js`. Before this, `js_refs` was never touched
        // outside tests, so `Document::dead_node_ids` treated every detached
        // node as collectable regardless of whether a live JS variable still
        // referenced it (Path A "no false collection" gap in
        // docs/tasks/ph3-gc-js-dom.md).
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_dom_acquire_ref",
            move |nid: u32| -> u32 {
                let mut doc = d.lock().unwrap();
                let node = NodeId::from_raw(nid);
                if !doc.contains_id(node) {
                    return 0;
                }
                doc.acquire_js_ref(node)
            }
        );
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store,
            "_lumen_dom_release_ref",
            move |nid: u32| -> u32 {
                let mut doc = d.lock().unwrap();
                let node = NodeId::from_raw(nid);
                if !doc.contains_id(node) {
                    return 0;
                }
                doc.release_js_ref(node)
            }
        );
    }
    Ok(())
}

/// Shadow DOM attachment and shadow-tree queries.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // BUG-1118 срез 2 added the 8th; mirrors install_node_properties
pub(crate) fn install_shadow_dom(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    dom_dirty: Arc<AtomicBool>,
    flush_stale: Arc<AtomicBool>,
    dom_touched: Arc<Mutex<DomTouched>>,
    image_load_hook: Option<Arc<dyn lumen_core::ext::ImageLoadHook>>,
) -> JsResult<()> {
    // ── Shadow DOM ───────────────────────────────────────────────────────────────
    // Attaches a new shadow root to `nid` and returns the shadow root NodeId.
    // `mode`: "open" | "closed".  Triggers layout dirty so the composed tree rebuilds.
    {
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_attach_shadow", move |nid: u32, mode: String| -> u32 {
            let mut doc = d.lock().unwrap();
            let host = NodeId::from_raw(nid);
            let m = if mode == "closed" {
                ShadowRootMode::Closed
            } else {
                ShadowRootMode::Open
            };
            let shadow = doc.attach_shadow(host, m);
            // BUG-341 S7: Shadow DOM attachment changes shadow-tree style
            // scoping in ways not attributable to a simple node set —
            // conservative fallback.
            record_dom_touch_unattributed(&touched);
            dirty.store(true, Ordering::Relaxed);
            stale.store(true, Ordering::Relaxed);
            shadow.raw()
        });
    }
    // Returns the shadow root NodeId for `nid` if the root is Open, else None.
    // Closed roots are intentionally hidden from JS (encapsulation contract).
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_shadow_root", move |nid: u32| -> Option<u32> {
            let doc = d.lock().unwrap();
            let host = NodeId::from_raw(nid);
            doc.shadow_root_of(host).and_then(|sr| {
                if matches!(
                    doc.get(sr).data,
                    NodeData::ShadowRoot { mode: ShadowRootMode::Open }
                ) {
                    Some(sr.raw())
                } else {
                    None
                }
            })
        });
    }
    // Returns true when `nid` is a shadow-root node (useful for JS wrapper dispatch).
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_is_shadow_root", move |nid: u32| -> bool {
            let doc = d.lock().unwrap();
            let id = NodeId::from_raw(nid);
            // BUG-1031-class: stale/foreign NodeId — degrade instead of panicking.
            matches!(doc.try_get(id).map(|n| &n.data), Some(NodeData::ShadowRoot { .. }))
        });
    }
    // Returns "open"/"closed" for a shadow-root node, None otherwise. Unlike
    // `_lumen_get_shadow_root` (host -> root, hides closed roots for the
    // `Element.shadowRoot` encapsulation contract), this takes the root's own
    // nid directly — a caller that already holds that nid got it by being
    // inside the tree, so there is nothing left to encapsulate (BUG-1045:
    // `getRootNode()` called from within a closed shadow tree must still
    // report the real mode on the `ShadowRoot` it returns).
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_shadow_root_mode", move |nid: u32| -> Option<String> {
            let doc = d.lock().unwrap();
            let id = NodeId::from_raw(nid);
            match doc.try_get(id).map(|n| &n.data) {
                Some(NodeData::ShadowRoot { mode: ShadowRootMode::Open }) => Some("open".to_string()),
                Some(NodeData::ShadowRoot { mode: ShadowRootMode::Closed }) => Some("closed".to_string()),
                _ => None,
            }
        });
    }
    // Returns true when `nid` is a DocumentFragment node.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_is_document_fragment", move |nid: u32| -> bool {
            let doc = d.lock().unwrap();
            let id = NodeId::from_raw(nid);
            // BUG-1031-class: stale/foreign NodeId — degrade instead of panicking.
            matches!(doc.try_get(id).map(|n| &n.data), Some(NodeData::DocumentFragment))
        });
    }
    // Allocate a new empty DocumentFragment and return its NodeId.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_create_fragment", move || -> u32 {
            let mut doc = d.lock().unwrap();
            doc.create_fragment().raw()
        });
    }
    // Return the content DocumentFragment NodeId for a <template> element, or None.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_template_content", move |nid: u32| -> Option<u32> {
            let mut doc = d.lock().unwrap();
            let id = NodeId::from_raw(nid);
            if let Some(frag) = doc.template_content(id) {
                return Some(frag.raw());
            }
            // `<template>`, созданный из JS (`document.createElement`), не
            // проходил через tree-builder и потому не имел content-фрагмента:
            // фрагмент заводится здесь, при первом обращении, и запоминается.
            // Иначе каждый доступ к `.content` отдавал бы новый пустой
            // фрагмент — `t.content !== t.content`, а запись в него терялась.
            if !is_template_element(&doc, id) {
                return None;
            }
            let frag = doc.create_fragment();
            doc.set_template_content(id, frag);
            Some(frag.raw())
        });
    }
    // Deep-clone a subtree rooted at `nid`. Returns the new root NodeId.
    // `deep`: 1 = deep clone (including children), 0 = shallow (node only).
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_clone_subtree", move |nid: u32, deep: u32| -> u32 {
            let mut doc = d.lock().unwrap();
            let id = NodeId::from_raw(nid);
            doc.deep_clone(id, deep != 0).raw()
        });
    }
    // Insert `child` immediately before `reference` in `reference`'s parent.
    // Mirrors DOM `insertBefore(child, reference)`.
    {
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        let img_hook = image_load_hook.clone();
        reg!(scope, ctx, store,
            "_lumen_insert_before",
            move |_parent_id: u32, child_id: u32, reference_id: u32| {
                let mut doc = d.lock().unwrap();
                let child = NodeId::from_raw(child_id);
                let reference = NodeId::from_raw(reference_id);
                // BUG-986: same stale-id guard as `_lumen_append_child`.
                if !doc.contains_id(child) || !doc.contains_id(reference) {
                    log_foreign_node_id(&doc, "_lumen_insert_before child", child_id);
                    log_foreign_node_id(&doc, "_lumen_insert_before reference", reference_id);
                    return;
                }
                let parent = doc.get(reference).parent;
                // BUG-935 срез 60: see `_lumen_append_child` — the old parent's list changed too.
                let probe = probe_child_edit(&doc, child);
                doc.insert_before(child, reference);
                record_child_edit(&touched, &doc, &probe, child, parent);
                // BUG-1118 срез 2: same rationale as `_lumen_append_child`.
                if let Some(hook) = &img_hook {
                    queue_pending_img_loads(&doc, child, hook.as_ref());
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        );
    }
    // Return the shadow host NodeId for a node inside a shadow tree, or None.
    // Walks ancestors until a ShadowRoot is found, then returns its host.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_shadow_root_host", move |nid: u32| -> Option<u32> {
            let doc = d.lock().unwrap();
            let mut cur = NodeId::from_raw(nid);
            // BUG-1031-class: stale/foreign NodeId — degrade instead of panicking.
            // Only the entry id can be foreign; every later `cur` comes from
            // `node.parent`, already inside this document's arena.
            doc.try_get(cur)?;
            loop {
                let node = doc.get(cur);
                // BUG-878: a `ShadowRoot`'s own `Node::parent` is never set
                // (`attach_shadow` doc comment), so the host must come from the
                // `host -> root` map (`Document::shadow_host_of`), not from
                // walking `parent` one step further like every other ancestor.
                if matches!(node.data, NodeData::ShadowRoot { .. }) {
                    return doc.shadow_host_of(cur).map(|h| h.raw());
                }
                {
                    let p = node.parent?;
                    cur = p
                }
            }
        });
    }
    // PERF-NAV-O2: `node.isConnected` used to walk the ancestor chain in JS —
    // `_lumen_get_parent` per level plus `_lumen_get_shadow_root_host` (which
    // itself walks to the shadow root) at every boundary — O(depth) crossings
    // per call, and frameworks poll it inside render loops. The whole walk is
    // one Rust-side loop now: same shadow-inclusive semantics — a node is
    // connected when its ancestor chain (crossing ShadowRoot→host via
    // `shadow_host_of`, exactly like the JS bridge) reaches the document
    // element. Detached roots and foreign ids answer false, matching the old
    // chain's fall-through.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_is_connected", move |nid_raw: u32| -> bool {
            let doc = d.lock().unwrap();
            let mut cur = NodeId::from_raw(nid_raw);
            if doc.try_get(cur).is_none() {
                return false;
            }
            let Some(html) = doc.document_element() else {
                return false;
            };
            loop {
                if cur == html {
                    return true;
                }
                let node = doc.get(cur);
                match node.parent {
                    Some(p) => cur = p,
                    None => {
                        if matches!(node.data, NodeData::ShadowRoot { .. })
                            && let Some(host) = doc.shadow_host_of(cur)
                        {
                            cur = host;
                        } else {
                            return false;
                        }
                    }
                }
            }
        });
    }
    Ok(())
}
