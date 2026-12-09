//! T3 hibernation serialise/restore primitives (ADR-008 §10J, roadmap task #17).
//!
//! When a background tab ages into `TabState::Hibernated` the shell drops its
//! live `PersistentJs` runtime (freeing the QuickJS heap) and serialises the
//! DOM via `Document::to_bytes()` to SQLite.  On the next switch back to the
//! tab the DOM is reconstructed via `Document::from_bytes()` and a **fresh**
//! `PersistentJs` runtime is built so event handlers and `window.fetch` work
//! again — the JS heap itself cannot be serialised, so the page's inline
//! `<script>` blocks are simply re-run against the restored DOM.
//!
//! This module owns the two cross-cutting pieces that the `Lumen` methods in
//! `main.rs` plug into:
//!  - [`resource_base_from_url`] — rebuild a [`crate::ResourceBase`] from the
//!    persisted page URL (no live navigation context survives hibernation).
//!  - [`restore_js_context`] — rebuild the per-origin storage + network
//!    providers and run the inline scripts, returning the shared
//!    `Arc<Mutex<Document>>` plus the new `PersistentJs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lumen_core::ext::EventSink;
use lumen_dom::Document;

use crate::{DocCookieJar, PersistentJs, ResourceBase, ResourceBaseKind};

/// Rebuild a [`crate::ResourceBase`] from a persisted page URL string.
///
/// Hibernated tabs only retain the page URL (not the live `PageSource`), so the
/// resolution base for `window.location`, sub-resource fetches and origin-keyed
/// storage must be reconstructed from that string.
///
/// `file://` URLs map to [`ResourceBaseKind::File`] with the decoded filesystem
/// path; everything else (http/https and the empty string) maps to
/// [`ResourceBaseKind::Url`].  The empty string yields `ResourceBase::url_base("")`,
/// for which all origin-keyed helpers return `None` (no storage, no network),
/// matching the behaviour of a script-less `about:blank`-style page.
pub(crate) fn resource_base_from_url(url: &str) -> ResourceBase {
    if let Some(rest) = url.strip_prefix("file://") {
        ResourceBase::file_base(PathBuf::from(rest))
    } else {
        ResourceBase::url_base(url.to_owned())
    }
}

/// BUG-1148: what `restore_js_context` needs from the live `Lumen` to build an
/// image-load hook for the restored runtime.
pub(crate) struct RestoreImageHookCtx {
    pub(crate) generation: u64,
    pub(crate) proxy: winit::event_loop::EventLoopProxy<crate::page_load::LoadEvent>,
    pub(crate) dedup: Arc<Mutex<crate::dynamic_image_hook::ImageRequestLedger>>,
    pub(crate) target: lumen_core::ColorSpace,
    pub(crate) viewport: (f32, f32),
}

/// Rebuild the JS runtime for a tab being restored from T3 hibernation.
///
/// Reconstructs the per-origin localStorage / IndexedDB / Service Worker
/// persistence handles and the network (`fetch` / `WebSocket`) providers for
/// `url`, then runs the document's inline `<script>` blocks through a fresh
/// V8 runtime via [`crate::run_scripts_with_dom`].
///
/// `doc` is taken by value because `run_scripts_with_dom` wraps it in the
/// `Arc<Mutex<Document>>` shared between JS closures and the layout tree; that
/// same `Arc` is returned here so the caller can build the `LayoutSource` from
/// it (the runtime must observe the *same* document the layout sees).
///
/// Returns `(doc_arc, js_ctx)`.  `js_ctx` is `None` when the page has no inline
/// scripts, scripts are sandboxed away, or the `v8` feature is disabled.
/// `DOMContentLoaded` is fired on the new runtime so listeners registered
/// during re-execution still observe the standard lifecycle event.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn restore_js_context(
    url: &str,
    doc: Document,
    event_sink: Arc<dyn EventSink>,
    ls_storage: &mut HashMap<String, Arc<Mutex<lumen_core::WebStorage>>>,
    ss_storage: &mut HashMap<String, Arc<Mutex<lumen_core::WebStorage>>>,
    idb_dir: Option<&std::path::Path>,
    sw_backend: &Arc<Mutex<dyn lumen_core::ext::StorageBackend>>,
    cookie_banner_mode: lumen_core::CookieBannerMode,
    deterministic: crate::deterministic::DetConfig,
    cookie_jar: Option<Arc<lumen_storage::CookieJar>>,
    // PRISM-1: the partition of the tab being restored — its storage keys,
    // Service Worker interceptor and IndexedDB directory follow it.
    partition: crate::tabs::containers::TabPartition,
    // BUG-1148: `(generation, proxy, dedup, target, viewport)` of the live
    // `Lumen` — lets the re-run scripts start `<img>` loads immediately.
    image_hook_ctx: Option<RestoreImageHookCtx>,
) -> (Arc<Mutex<Document>>, Option<Arc<dyn PersistentJs>>) {
    let base = resource_base_from_url(url).with_partition(partition);
    // BUG-1628: восстановленная страница — верхний уровень сама для себя,
    // партиция = сайт её URL.
    let cookie_jar = cookie_jar.map(|jar| DocCookieJar::for_base(jar, &base));

    // BUG-164: re-collect classic + module scripts in document order and
    // re-fetch external `<script src>` bodies, so a restored tab re-runs the
    // same scripts a fresh load would (mirrors `parse_and_layout`).
    let (classic_scripts, deferred_scripts) = {
        let mut classic_items = Vec::new();
        let mut deferred_items = Vec::new();
        crate::collect_scripts_ordered(&doc, doc.root(), &mut classic_items, &mut deferred_items);
        (
            crate::resolve_script_sources(&classic_items, &base, &event_sink, cookie_jar.clone(), &doc),
            crate::resolve_script_sources(&deferred_items, &base, &event_sink, cookie_jar.clone(), &doc),
        )
    };

    // Per-origin persistence + network providers, identical to a fresh load.
    let ls_store = crate::ls_store_for_base(&base, ls_storage);
    // BUG-836: session storage of the restoring tab, so the re-run scripts and
    // every document loaded afterwards share one store. T3 hibernation persists
    // only the page bytes, so the map itself does not cross a hibernation — the
    // same limitation `ls_storage` already has.
    let ss_store = crate::ss_store_for_base(&base, ss_storage);
    let idb = crate::idb_store_for_base(&base, idb_dir);
    let sw = crate::sw_store_for_base(&base, sw_backend, None);
    let js_cookie_jar = cookie_jar.clone();
    let image_hook = image_hook_ctx.map(|c| {
        crate::dynamic_image_hook::DynamicImgFetchHook::for_document(
            &doc,
            base.clone(),
            Arc::clone(&event_sink),
            cookie_jar.clone(),
            c.target,
            c.viewport,
            crate::dynamic_image_hook::DynamicImageHookCtx {
                generation: c.generation,
                dedup: c.dedup,
                proxy: c.proxy,
                stream_builder: None,
                late_css: None,
            },
        )
    });
    let (fetch_provider, ws_provider, sse_provider) = match &base.kind {
        ResourceBaseKind::Url(_) => {
            // GAP-REFERRER срез 3: same reasoning as `page_pipeline.rs`'s
            // top-level client — this document's resolved policy, not always
            // the project default.
            let client = base.http_client_for_subresource_with_policy(
                event_sink,
                cookie_jar,
                crate::resource_base::document_referrer_policy(&doc),
            );
            let arc_client = Arc::new(client);
            let fp: Option<Arc<dyn lumen_core::ext::JsFetchProvider>> =
                Some(Arc::clone(&arc_client) as Arc<dyn lumen_core::ext::JsFetchProvider>);
            let wp: Option<Arc<dyn lumen_core::ext::JsWebSocketProvider>> =
                Some(Arc::clone(&arc_client) as Arc<dyn lumen_core::ext::JsWebSocketProvider>);
            let sp: Option<Arc<dyn lumen_core::ext::JsSseProvider>> =
                Some(arc_client as Arc<dyn lumen_core::ext::JsSseProvider>);
            (fp, wp, sp)
        }
        ResourceBaseKind::File(_) => (None, None, None),
    };

    let ext_registry = crate::extensions::ExtensionRegistry::load();
    let ext_scripts = ext_registry.content_scripts_for_url(url);
    let (doc_arc, _nav, js_ctx) = crate::run_scripts_with_dom(
        doc,
        lumen_core::SandboxFlags::empty(),
        url,
        fetch_provider,
        ws_provider,
        sse_provider,
        ls_store,
        ss_store,
        idb,
        sw,
        None, // sw_worker_store: SW re-registers on script re-run after restore
        None, // cache_backend: in-memory Cache API after restore
        None, // push_backend: not preserved across hibernation
        cookie_banner_mode,
        deterministic,
        false, // cross_origin_isolated: not preserved across hibernation
        &ext_scripts,
        classic_scripts,
        deferred_scripts,
        false, // always_runtime: страница после гибернации — не фрейм-получатель
        // BUG-443: the restore path lays the page out afterwards, so it has no
        // parse-time snapshot to publish either.
        None,
        // CSSOM-1 срез 3: the restore path doesn't rebuild the per-node
        // stylesheet registry either (same reason as `parse_time_layout`
        // above) — empty, same fallback as bfcache/docking.
        Vec::new(),
        // CSSOM-7 (BUG-977): mirrors the `None` `parse_time_layout` above.
        None,
        // BUG-1148: restored runtime gets the immediate-`<img>` hook.
        image_hook,
        // BUG-1119: the restored page's `document.cookie` sees the tab's jar.
        js_cookie_jar,
        // COMPAT-PACK-IDENTITY: восстановленная страница — тот же документ,
        // её профиль берётся по хосту `url`, как при первой загрузке.
        crate::lumen::compat::compat_identity_for_url(url),
        // BUG-1198: a restored top-level page has no ancestors.
        None,
        // Восстановленная страница не несёт AsyncScriptFeed.
        None,
    );

    // HTML LS §8.2.3: signal DOMContentLoaded so handlers attached during
    // re-execution observe the standard lifecycle on the restored page.
    #[cfg(feature = "v8")]
    if let Some(js) = &js_ctx {
        js.notify_dom_content_loaded();
    }

    (doc_arc, js_ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_url_maps_to_url_base() {
        let base = resource_base_from_url("https://example.com/page");
        match &base.kind {
            ResourceBaseKind::Url(u) => assert_eq!(u, "https://example.com/page"),
            ResourceBaseKind::File(_) => panic!("expected Url base"),
        }
    }

    #[test]
    fn file_url_maps_to_file_base() {
        let base = resource_base_from_url("file:///C:/tmp/page.html");
        match &base.kind {
            ResourceBaseKind::File(p) => assert_eq!(p, &PathBuf::from("/C:/tmp/page.html")),
            ResourceBaseKind::Url(_) => panic!("expected File base"),
        }
    }

    #[test]
    fn empty_url_maps_to_empty_url_base() {
        // about:blank-style hibernated tab: no origin, no providers.
        let base = resource_base_from_url("");
        match &base.kind {
            ResourceBaseKind::Url(u) => assert!(u.is_empty()),
            ResourceBaseKind::File(_) => panic!("expected Url base"),
        }
    }
}
