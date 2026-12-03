//! Navigating the tab: forward to a new page, back and forward through the
//! session history, and the multi-step traversal `history.go(n)` asks for.
//!
//! Each of these paths runs the same three parts in order: the outgoing page's
//! unload sequence and its bid for the back/forward cache ([`super::bfcache`]),
//! the shuffle of the `nav_back`/`nav_fwd` stacks, and the incoming page's
//! load — finishing at the Navigation API notifications in
//! [`super::nav_state`].

use crate::*;
use super::dialogs::PendingLeave;

impl Lumen {
    /// Сохранить текущую страницу в bfcache и стек навигации,
    /// затем загрузить `source` как новую страницу.
    /// Очищает `nav_fwd` (аналог браузера при навигации вперёд из середины истории).
    ///
    /// In-page-initiated navigation (link click, `location.href`, `history.pushState`,
    /// `navigation.navigate()`, ...) — the outgoing page's `navigate` listeners may
    /// call `intercept()`/`preventDefault()`. Automation/WebDriver-initiated
    /// navigation must go through [`Self::navigate_to_forced`] instead.
    pub(crate) fn navigate_to(&mut self, source: PageSource) {
        self.navigate_to_inner(source, true);
    }

    /// Same as [`Self::navigate_to`], but for a navigation the *browser* initiated
    /// on the page's behalf — WebDriver BiDi's `browsingContext.navigate`,
    /// `AutomationCommand::NewTab`, ... — which per HTML LS §7.8.1 is not
    /// interceptable/cancelable by page script.
    ///
    /// BUG-1031: without this, a page whose `navigate` listener unconditionally
    /// calls `intercept()`/`preventDefault()` (exactly what the Navigation API's
    /// own WPT suite does, e.g. `navigation-api-prevent-default.window.html`)
    /// permanently wedges the browsing context — `navigate_to`'s real document
    /// swap never runs for *any* later navigation dispatched against that stale
    /// document, including one aimed at a completely different test page, yet
    /// the automation caller (BiDi) observes no error and reports success.
    pub(crate) fn navigate_to_forced(&mut self, source: PageSource) {
        self.navigate_to_inner(source, false);
    }

    /// `Some((fragment, replaces))` when `source` is a same-document fragment
    /// target of the current document ([`links::same_document_fragment_target`]).
    fn same_document_fragment_of(&self, source: &PageSource) -> Option<(String, bool)> {
        links::same_document_fragment_target(self.current_display_url(), source.url_str()?)
    }

    /// A same-document push (`pushState`, a fragment navigation, an intercepted
    /// `navigation.navigate()`): the current entry goes to `nav_back`, the new
    /// one — `url` with `state_json` — becomes current under a fresh key.
    ///
    /// BUG-829: before the first push `display_url` is `None` — the document URL
    /// lives in `source` — so the entry used to be stored with no URL at all and
    /// `fire_popstate` handed JS an empty string, which `_lumen_deliver_popstate`
    /// reads as "keep the current URL". Traversing back therefore restored the
    /// state and left `location` on the pushed URL. Fall back to the document's
    /// own URL, the same way `current_display_url` does.
    pub(crate) fn push_same_document_entry(&mut self, url: String, state_json: String) {
        let old_display = self.display_url.take().or_else(|| self.source.url_str().map(str::to_owned));
        let old_state = std::mem::replace(&mut self.current_history_state_json, state_json);
        self.nav_back.push(NavEntry {
            source: self.source.clone(),
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            display_url: old_display,
            same_doc_state_json: Some(old_state),
            nav_key: self.current_nav_key.clone(),
            frame_target: None,
        });
        self.nav_key_counter += 1;
        self.current_nav_key = format!("nav-{}", self.nav_key_counter);
        self.display_url = Some(url);
    }

    fn navigate_to_inner(&mut self, source: PageSource, can_intercept: bool) {
        // UX-SECURITY-UI: уход с экрана ошибки сертификата закрывает его.
        self.cert_interstitial.close();
        // ADR-016 M2.2c-2d: nav dispatch (fire-and-forget) через `route_task_js` +
        // read-after-eval intercept-чтение через `route_query_js`. Под флагом
        // (`LUMEN_ENGINE_THREAD=1`) dispatch уходит off-UI-thread одним `task`, а
        // блокирующий `query` встаёт в очередь **после** него — read-after-eval
        // порядок сохранён; без флага — прежние синхронные вызовы, байт-идентично.
        let listen = self.navigate_listeners_present() && !self.leave_confirmed;
        // BUG-1700: a URL that differs from the current document's only in the
        // fragment is a same-document navigation (HTML LS §7.4.2) — `hashChange`
        // for the event, no reload below.
        let same_doc_fragment = self.same_document_fragment_of(&source);
        if listen {
            let url = source.url_str().unwrap_or("").to_string();
            let hash_change = same_doc_fragment.is_some();
            let nav_type = if matches!(same_doc_fragment, Some((_, true))) { "replace" } else { "push" };
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                j.eval_js(&format!("_lumen_dispatch_navigate('{nav_type}', '{url}', {can_intercept}, {hash_change})"));
            });
        }
        if can_intercept
            && listen
            && let Some(intercept) = route_query_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                |j| j.take_nav_intercept_result(),
            )
        {
            if let Some(&(true, false)) = intercept.last() {
                self.pending_intercepted = Some(PendingIntercepted::Push {
                    url: source.url_str().unwrap_or("").to_string(),
                    handler_started: false,
                });
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.eval_js("_lumen_run_navigate_handler()");
                });
                if let Some(PendingIntercepted::Push { handler_started, .. }) =
                    self.pending_intercepted.as_mut()
                {
                    *handler_started = true;
                }
                return;
            }
            if let Some(&(false, true)) = intercept.last() {
                self.fire_navigate_error();
                return;
            }
        }
        // BUG-1700: fragment-only target — scroll, `:target`, `hashchange` and a
        // same-document history entry, in the same realm. A full load here sent
        // a page that calls `navigation.navigate("#x")` on every run into an
        // endless reload loop. The `navigate` event already fired above.
        if can_intercept && let Some((fragment, replaces)) = same_doc_fragment {
            self.navigate_fragment_inner(fragment, false, replaces);
            return;
        }
        // UX-DIALOGS: «prompt to unload» — the page may ask the user to confirm
        // leaving. Browser-initiated (forced) navigations skip the question.
        let mut unload_fired = false;
        if can_intercept {
            match self.beforeunload_gate(PendingLeave::Navigate(source.clone())) {
                None => return,
                Some(fired) => unload_fired = fired,
            }
        }
        click_log::log_nav(&source.describe());
        // PERF-6: remember the page under navigation so a panic on any thread can
        // be attributed to it in the health journal.
        health_log::set_current_url(&source.describe());
        self.hint.close();
        // BUG-835: a page that has a JS runtime is parked *whole* — the runtime
        // goes into `parked_pages` alive, so back/forward restores a document
        // whose timers, listeners and closures still exist. The frozen-DOM path
        // below stays for pages without JS, where reinstalling a fresh runtime
        // over the restored DOM loses nothing.
        let bfcache_eligible = self.bfcache_eligible();
        let mut persisted = bfcache_eligible && self.park_current_page();
        // Phase-3 freeze: serialize live DOM arena + shell-side stylesheet.
        // JS heap suspend is gated on 10C.2, so event handlers are NOT retained.
        // The thaw path reinstalls a fresh runtime over the restored DOM.
        if !persisted
            && bfcache_eligible
            && let Some(ref ls) = self.layout_source
            && let Some(url) = self.source.url_str()
            && let Ok(guard) = ls.document.lock()
            && let Ok(dom_bytes) = guard.to_bytes()
        {
            drop(guard);
            // `frozen_styles` keeps an owned `Stylesheet` (cold freeze path), so
            // deep-clone out of the `Arc` snapshot here.
            self.frozen_styles.insert(url.to_owned(), (*ls.stylesheet).clone());
            // Lazy prune: if we have too many stylesheets, drop those whose
            // corresponding bfcache entries are no longer frozen.
            if self.frozen_styles.len() > 32 {
                let bf = &self.bfcache;
                self.frozen_styles.retain(|k, _| bf.has_frozen(k));
            }
            self.bfcache.store(BfCacheEntry {
                url: url.to_owned(),
                payload: BfCachePayload::Frozen(FrozenPage {
                    dom_bytes,
                    js_heap: Vec::new(),
                    css_source: String::new(),
                }),
                scroll_x: self.scroll_x,
                scroll_y: self.scroll_y,
                title: self.title.clone(),
            });
            persisted = true;
        }
        // Fallback: store an HTML snapshot if freeze was not possible.
        //
        // BUG-834: this does NOT make the document salvageable. Coming back
        // re-parses the page from its source, so the document object, its
        // listeners, timers and closures are all gone — HTML LS §7.4.6 calls
        // that a discarded document, which must hear `unload` and must report
        // `pagehide.persisted === false`. Only the parked and frozen paths above
        // retain anything, so `persisted` is deliberately left untouched here
        // (it used to be raised, which is why an ordinary link navigation
        // reported `persisted=true` and swallowed `unload`).
        if !persisted
            && let Some(ref ls) = self.layout_source
            && let Some(ref html) = ls.html_source
            && let Some(url) = self.source.url_str()
        {
            self.bfcache.store(BfCacheEntry {
                url: url.to_owned(),
                payload: BfCachePayload::HtmlSnapshot(html.clone()),
                scroll_x: self.scroll_x,
                scroll_y: self.scroll_y,
                title: self.title.clone(),
            });
        }
        // HTML LS §7.4.5–§7.4.6: run the full unload sequence on the outgoing
        // page — `beforeunload`, then `pagehide` → `visibilityState = 'hidden'`
        // → `unload`. `persisted = true` signals the document was retained
        // (parked/frozen above), which is also its salvageable state: such a
        // page gets `pagehide` but no `unload`, and its listeners can skip
        // teardown they would redo on `pageshow`. BUG-834.
        // ADR-016 M2.2d: fire-and-forget void via route_task_js (off-UI-thread
        // under LUMEN_ENGINE_THREAD=1; byte-identical sync call when off).
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            if !unload_fired {
                j.fire_beforeunload();
            }
            j.unload_document(persisted);
        });
        // Push current page to back stack (full-doc entry: no same_doc_state_json).
        self.nav_back.push(NavEntry {
            source: self.source.clone(),
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            display_url: None,
            same_doc_state_json: None,
            nav_key: self.current_nav_key.clone(),
            frame_target: None,
        });
        // New navigation invalidates forward history and resets same-doc state.
        self.nav_fwd.clear();
        self.display_url = None;
        self.current_history_state_json = String::from("null");
        // The outgoing document is being unloaded: neither its focus (BUG-995)
        // nor the pointer's hover/active subject survives the navigation.
        self.reset_interactive_subjects();
        // Assign a fresh key to the incoming page before it becomes current.
        self.nav_key_counter += 1;
        self.current_nav_key = format!("nav-{}", self.nav_key_counter);
        // P3-viewtransnav срез 3: snapshot the outgoing document for a possible
        // cross-document view transition, before `self.source` below points at
        // the incoming page.
        self.maybe_capture_mpa_view_transition_snapshot(&source);
        // Load new page.
        self.source = source;
        self.commit_nav_state();
        self.reload();
    }

    /// Перейти на `source`, заменяя текущую запись истории (без push в back-stack).
    /// Аналог `history.replaceState` / `location.replace()` в браузере.
    pub(crate) fn navigate_replace(&mut self, source: PageSource) {
        // ADR-016 M2.2c-2d: см. `navigate_to` — dispatch через `route_task_js`,
        // intercept-чтение через `route_query_js` (read-after-eval порядок под флагом).
        let listen = self.navigate_listeners_present();
        let same_doc_fragment = self.same_document_fragment_of(&source);
        if listen {
            let url = source.url_str().unwrap_or("").to_string();
            let hash_change = same_doc_fragment.is_some();
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                j.eval_js(&format!("_lumen_dispatch_navigate('replace', '{url}', true, {hash_change})"));
            });
        }
        if listen && let Some(intercept) = route_query_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            |j| j.take_nav_intercept_result(),
        ) {
            if let Some(&(true, false)) = intercept.last() {
                self.pending_intercepted = Some(PendingIntercepted::Replace {
                    url: source.url_str().unwrap_or("").to_string(),
                    handler_started: false,
                });
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.eval_js("_lumen_run_navigate_handler()");
                });
                if let Some(PendingIntercepted::Replace { handler_started, .. }) =
                    self.pending_intercepted.as_mut()
                {
                    *handler_started = true;
                }
                return;
            }
            if let Some(&(false, true)) = intercept.last() {
                self.fire_navigate_error();
                return;
            }
        }
        // BUG-1700: see `navigate_to_inner` — fragment-only target stays in the document.
        if let Some((fragment, _)) = same_doc_fragment {
            self.navigate_fragment_inner(fragment, false, true);
            return;
        }
        // New navigation invalidates forward history but does NOT push to back stack.
        self.nav_fwd.clear();
        self.display_url = None;
        self.current_history_state_json = String::from("null");
        // See `navigate_to` — the outgoing document's focus and the pointer's
        // hover/active subject do not survive the navigation.
        self.reset_interactive_subjects();
        // P3-viewtransnav срез 3: see `navigate_to_inner` — same snapshot, this
        // is `location.replace()`'s equivalent navigation boundary.
        self.maybe_capture_mpa_view_transition_snapshot(&source);
        self.source = source;
        // BUG-352: `navigate_replace` doesn't route through `commit_nav_state`
        // (that call updates JS's `window.navigation`, not needed for a plain
        // `location.replace()`-style navigation), so it needs its own chrome
        // refresh — see `commit_nav_state`'s doc comment for why this matters.
        self.relayout_chrome_host();
        self.reload();
    }

    /// The outgoing document is being unloaded, so its interactive subjects
    /// are gone with it. Called from every cross-document commit path — and
    /// again when the incoming document actually lands
    /// ([`Self::on_document_swapped`]): this page stays hit-testable until
    /// then, so the subjects can be re-set against it in between.
    ///
    /// BUG-995: focus — HTML LS §7.4.5 unloading removes focus, and leaving
    /// `focused_node`/`focused_frame` pointing at a NodeId from that
    /// document's arena panics the next keystroke once the arena is freed.
    ///
    /// The pointer's hover/active subject is the same hazard, and nothing else
    /// clears it: the cursor has not moved, so no `CursorMoved` recomputes it.
    /// Left in place it rode into the first layout of the incoming document,
    /// where `:hover` matching dereferenced the foreign index (`BUG-986`) on
    /// the rayon workers — the panic unwound under the document lock and
    /// poisoned it, and the `lumen-browser` thread died on the next
    /// `lock().unwrap()`.
    pub(crate) fn reset_interactive_subjects(&mut self) {
        self.focused_node = None;
        self.focused_frame = None;
        self.clear_pseudo_focus();
        if self.hovered_nid.is_some() {
            self.hovered_nid = None;
            // Same echo as the in-window hover flip (BUG-1458): the engine
            // thread's `:hover` mirror must not keep the outgoing index.
            #[cfg(feature = "v8")]
            {
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |js| {
                    js.notify_hover_changed(None);
                });
            }
        }
        if self.active_nid.is_some() {
            self.active_nid = None;
            self.active_from_keyboard = false;
            self.sync_active_mirror();
        }
    }

    /// A different document has just become `layout_source` — the streaming
    /// `LoadDone` swap (`apply_loaded_page`), the windowless `reload()`
    /// fallback, a bfcache thaw, a parked-page restore. Everything keyed by
    /// the outgoing document's `NodeId`s is void from here on:
    ///
    /// - the interactive subjects: the outgoing page stays on screen, and
    ///   hit-testable, for the whole non-blocking fetch, so the subjects
    ///   [`Self::reset_interactive_subjects`] cleared when the navigation began
    ///   may have been set again against ITS tree since;
    /// - `page_prev_interactive` / `page_prev_cascade_styles`, the basis the
    ///   next incremental tick diffs against. Left over from the outgoing page,
    ///   the first restyle of the new one walked an ancestor chain from a
    ///   foreign id and hit `Document::get`'s `BUG-986` panic under the
    ///   document lock (portal.nextera.ru `/admin` reload, 2026-11-27) — and
    ///   the poisoned lock then took the JS thread down with it;
    /// - `engine_job_generation`: a relayout job still in flight was computed
    ///   on the outgoing document. Bumped here, `poll_engine_commit` drops its
    ///   commit instead of laying the old page's tree and triple over the new
    ///   one — the same authoritative bump a synchronous `relayout()` makes.
    pub(crate) fn on_document_swapped(&mut self) {
        self.engine_job_generation = self.engine_job_generation.wrapping_add(1);
        self.engine_applied_generation = self.engine_job_generation;
        self.reset_interactive_subjects();
        self.page_prev_interactive = (None, None, None);
        self.page_prev_cascade_styles = None;
        self.layout_basis_sig = None;
    }

    /// Run a `javascript:` URL's code (HTML LS §7.4.5) against the current
    /// top-level document's JS context — GAP-NAVCTX срез 1 (BUG-884).
    ///
    /// Returns the completion value only if it is a JS string primitive;
    /// `None` (non-string completion, no JS context, or an eval error) means
    /// the caller must not navigate at all — a `javascript:` URL whose code
    /// does not evaluate to a string is a no-op navigation per spec, not a
    /// blank page.
    pub(crate) fn eval_javascript_url(&mut self, code: &str) -> Option<String> {
        let code = code.to_owned();
        route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.eval_js_completion(&code)
        })
        .and_then(Result::ok)
        .flatten()
    }

    /// THREAD-9 срез 6: неблокирующий вариант [`Self::eval_javascript_url`] —
    /// код считает движковая задача, строковый результат ложится в
    /// `js_url_inbox`, навигацию делает [`Self::collect_js_url_inbox`]. Без
    /// движкового потока задача идёт синхронно и ящик забирается сразу.
    pub(crate) fn queue_javascript_url(&mut self, code: &str) {
        let code = code.to_owned();
        let inbox = Arc::clone(&self.js_url_inbox);
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            if let Ok(Some(html)) = j.eval_js_completion(&code)
                && let Ok(mut q) = inbox.lock()
            {
                q.push(html);
            }
        });
        if self.engine_thread.is_none() {
            self.collect_js_url_inbox();
        }
    }

    /// THREAD-9 срез 6: заменяет текущий документ результатами `javascript:` URL.
    pub(crate) fn collect_js_url_inbox(&mut self) {
        let ready = self.js_url_inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        for html in ready {
            let current = self.current_display_url().to_owned();
            self.navigate_replace(PageSource::Static { html, url: current });
        }
    }

    /// FRAME-4: consume one frame-only history step off the top of
    /// `nav_back` (`back = true`) or `nav_fwd` (`back = false`) — called only
    /// once the caller has confirmed the top entry carries `frame_target`.
    /// Re-navigates that top-level frame via [`Self::traverse_frame`] and
    /// pushes the undo/redo counterpart onto the opposite stack; never
    /// touches `self.source`, bfcache or the unload sequence — the PAGE did
    /// not navigate, only one of its `<iframe>`s did.
    fn traverse_frame_history(&mut self, back: bool) {
        let entry = if back { self.nav_back.pop() } else { self.nav_fwd.pop() };
        let Some(entry) = entry else { return };
        let Some((host, target_url)) = entry.frame_target else { return };
        if let Some(prev_url) = self.traverse_frame(host, &target_url) {
            let redo = NavEntry {
                source: self.source.clone(),
                scroll_x: self.scroll_x,
                scroll_y: self.scroll_y,
                display_url: self.display_url.clone(),
                same_doc_state_json: None,
                nav_key: self.current_nav_key.clone(),
                frame_target: Some((host, prev_url)),
            };
            if back {
                self.nav_fwd.push(redo);
            } else {
                self.nav_back.push(redo);
            }
        }
        // Ни история фрейма, ни её отсутствие не входят в window.navigation
        // страницы (см. `commit_nav_state`) — commit нужен только ради кнопок
        // Back/Forward в chrome, которые читают `!nav_back.is_empty()`.
        self.commit_nav_state();
        self.request_redraw();
    }

    /// Перейти на предыдущую страницу в истории (Alt+Left).
    pub(crate) fn navigate_back(&mut self) {
        // FRAME-4: a frame-only step never reaches window.navigation —
        // subframe navigations aren't part of the top Document's Navigation
        // API per spec — so it is handled and returned BEFORE the JS
        // traverse dispatch/intercept below, which is page-level.
        if self.nav_back.last().is_some_and(|e| e.frame_target.is_some()) {
            self.traverse_frame_history(true);
            return;
        }
        // ADR-016 M2.2c-2d: см. `navigate_to` — dispatch через `route_task_js`,
        // intercept-чтение через `route_query_js` (read-after-eval порядок под флагом).
        // BUG-639: the target entry's key, so `NavigateEvent.destination`
        // describes that entry (`key`/`id`/`index`/`getState()`).
        let dest_key = self.nav_back.last().map(|e| e.nav_key.replace('\\', "\\\\").replace('\'', "\\'")).unwrap_or_default();
        let listen = self.navigate_listeners_present() && !self.leave_confirmed;
        if listen {
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.eval_js(&format!("_lumen_dispatch_navigate('traverse', '', true, false, '{dest_key}')"));
        });
        }
        if listen && let Some(intercept) = route_query_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            |j| j.take_nav_intercept_result(),
        ) {
            if let Some(&(true, false)) = intercept.last() {
                self.pending_intercepted = Some(PendingIntercepted::Back {
                    handler_started: false,
                });
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.eval_js("_lumen_run_navigate_handler()");
                });
                if let Some(PendingIntercepted::Back { handler_started }) =
                    self.pending_intercepted.as_mut()
                {
                    *handler_started = true;
                }
                return;
            }
            if let Some(&(false, true)) = intercept.last() {
                self.fire_navigate_error();
                return;
            }
        }
        // UX-DIALOGS: a cross-document step runs «prompt to unload»; a
        // same-document (`pushState`) one never does.
        let cross_document = self
            .nav_back
            .last()
            .is_some_and(|e| e.same_doc_state_json.is_none() || self.traversal_crossed_document);
        let mut unload_fired = false;
        if cross_document {
            match self.beforeunload_gate(PendingLeave::Back) {
                None => return,
                Some(fired) => unload_fired = fired,
            }
        }
        let Some(prev) = self.nav_back.pop() else { return };
        let crossed_document = std::mem::take(&mut self.traversal_crossed_document);

        let mut post_reload_traversal = None;
        if let Some(state_json) = prev.same_doc_state_json {
            if !crossed_document {
                // Same-document navigation: fire popstate, update address bar, don't reload.
                // Push current same-doc state to forward stack so Alt+Right restores it.
                let cur_display = self.display_url.take();
                let cur_state = std::mem::replace(
                    &mut self.current_history_state_json,
                    state_json.clone(),
                );
                self.nav_fwd.push(NavEntry {
                    source: self.source.clone(),
                    scroll_x: self.scroll_x,
                    scroll_y: self.scroll_y,
                    display_url: cur_display,
                    same_doc_state_json: Some(cur_state),
                    nav_key: self.current_nav_key.clone(),
                    frame_target: None,
                });
                let url = prev.display_url.unwrap_or_default();
                self.display_url = if url.is_empty() { None } else { Some(url.clone()) };
                // ADR-016 M2.2d: fire-and-forget void via route_task_js (off-UI-thread
                // under LUMEN_ENGINE_THREAD=1; byte-identical sync call when off).
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    j.fire_popstate(&state_json, &url);
                });
                self.request_redraw();
                self.current_nav_key = prev.nav_key;
                self.source = prev.source;
                self.commit_nav_state();
                // BUG-639: after `commit_nav_state` — both are queued JS tasks,
                // and the event's `from`/`navigationType` are derived from the
                // stacks JS already holds when it fires.
                self.fire_current_entry_change();
                return;
            }
            // Cross-document unification: the multi-step shuffle passed through
            // a full-document entry before landing here, so the loaded document
            // is not the one this same-document entry belongs to. Defer the
            // popstate/URL update until the correct document (reloaded below,
            // or thawed from bfcache) actually finishes loading.
            post_reload_traversal = Some((state_json, prev.display_url.clone()));
        }

        // Full-document navigation: restore page and reload.
        // HTML LS §7.4.5–§7.4.6: run the full unload sequence on the current
        // page — `beforeunload`, then `pagehide` → `visibilityState = 'hidden'`
        // → `unload`. BUG-834: the outgoing document is retained only on the
        // parked-page branch below, so that same condition IS its salvageable
        // state and decides both the `persisted` flag and whether `unload`
        // fires at all. Computed here (before the sequence) rather than read
        // back from `park_current_page`, because the events must reach the
        // page while it is still current.
        let outgoing_parkable = prev
            .source
            .url_str()
            .is_some_and(|u| self.has_parked_page(u))
            && self.bfcache_eligible();
        // ADR-016 M2.2d: fire-and-forget void via route_task_js (off-UI-thread
        // under LUMEN_ENGINE_THREAD=1; byte-identical sync call when off).
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            if !unload_fired {
                j.fire_beforeunload();
            }
            j.unload_document(outgoing_parkable);
        });
        // Push current page to forward stack.
        let cur_display = self.display_url.take();
        let cur_state = std::mem::replace(
            &mut self.current_history_state_json,
            String::from("null"),
        );
        self.nav_fwd.push(NavEntry {
            source: self.source.clone(),
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            display_url: cur_display,

            same_doc_state_json: if cur_state != "null" { Some(cur_state) } else { None },
            nav_key: self.current_nav_key.clone(),
            frame_target: None,
        });
        // BUG-835: a live parked page wins over every frozen/snapshot payload —
        // it is the only restore path that brings the document's JS state back.
        if let Some(url) = prev.source.url_str().map(str::to_owned)
            && self.has_parked_page(&url)
        {
            // Park the document being left as well, so Forward restores it alive
            // too instead of reloading it from scratch. Eligibility was already
            // resolved above as `outgoing_parkable` — re-querying it here would
            // let it disagree with the `persisted` flag just reported to the page.
            if outgoing_parkable {
                self.park_current_page();
            }
            self.source = prev.source.clone();
            self.current_nav_key = prev.nav_key.clone();
            if self.restore_parked_page(&url) {
                if let Some((state_json, display_url)) = post_reload_traversal.clone() {
                    self.apply_post_reload_traversal(state_json, display_url);
                }
                return;
            }
        }
        // Try bfcache first: a Frozen payload thaws in place (no reload); an
        // HtmlSnapshot falls back to the existing re-parse path.
        let restored_scroll = if let Some(url) = prev.source.url_str() {
            if let Some(entry) = self.bfcache.retrieve(url).cloned() {
                match entry.payload {
                    BfCachePayload::Frozen(ref frozen) => {
                        self.source = prev.source.clone();
                        self.current_nav_key = prev.nav_key.clone();
                        if self.bfcache_thaw(&entry, frozen) {
                            if let Some((state_json, display_url)) = post_reload_traversal.clone() {
                                self.apply_post_reload_traversal(state_json, display_url);
                            }
                            return;
                        }
                        // Thaw failed (stylesheet evicted / DOM decode error):
                        // fall through to a normal reload of the previous source.
                        None
                    }
                    BfCachePayload::HtmlSnapshot(ref html) => {
                        let base_url = url.to_owned();
                        self.source = PageSource::Snapshot { html: html.clone(), base_url };
                        // Restored from bfcache → the next `pageshow` is `persisted=true`.
                        self.pending_pageshow_persisted = true;
                        Some((entry.scroll_x, entry.scroll_y))
                    }
                }
            } else {
                self.source = prev.source;
                None
            }
        } else {
            self.source = prev.source;
            None
        };
        // Previous entry becomes the new current: preserve its nav key.
        self.current_nav_key = prev.nav_key;
        // Restore scroll position from bfcache (or from nav entry if no bfcache hit).
        // U-1: reload() is now asynchronous (the page resets scroll at LoadDone),
        // so stash the offset for `apply_loaded_page` to apply instead of setting
        // it here — a direct assignment would be clobbered when LoadDone arrives.
        let (sx, sy) = restored_scroll.unwrap_or((prev.scroll_x, prev.scroll_y));
        self.pending_restore_scroll = Some((sx, sy));
        if let Some(traversal) = post_reload_traversal {
            self.pending_post_reload_traversal = Some(traversal);
        }
        self.reload();
        if let Some(w) = self.window.as_ref() { w.request_redraw(); }
        self.commit_nav_state();
    }

    /// Перейти на следующую страницу в истории (Alt+Right).
    pub(crate) fn navigate_forward(&mut self) {
        // FRAME-4: see `navigate_back` — a frame-only step is handled and
        // returned before the JS traverse dispatch/intercept below.
        if self.nav_fwd.last().is_some_and(|e| e.frame_target.is_some()) {
            self.traverse_frame_history(false);
            return;
        }
        // ADR-016 M2.2c-2d: см. `navigate_to` — dispatch через `route_task_js`,
        // intercept-чтение через `route_query_js` (read-after-eval порядок под флагом).
        // BUG-639: the target entry's key, so `NavigateEvent.destination`
        // describes that entry (`key`/`id`/`index`/`getState()`).
        let dest_key = self.nav_fwd.last().map(|e| e.nav_key.replace('\\', "\\\\").replace('\'', "\\'")).unwrap_or_default();
        let listen = self.navigate_listeners_present() && !self.leave_confirmed;
        if listen {
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.eval_js(&format!("_lumen_dispatch_navigate('traverse', '', true, false, '{dest_key}')"));
        });
        }
        if listen && let Some(intercept) = route_query_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            |j| j.take_nav_intercept_result(),
        ) {
            if let Some(&(true, false)) = intercept.last() {
                self.pending_intercepted = Some(PendingIntercepted::Forward {
                    handler_started: false,
                });
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.eval_js("_lumen_run_navigate_handler()");
                });
                if let Some(PendingIntercepted::Forward { handler_started }) =
                    self.pending_intercepted.as_mut()
                {
                    *handler_started = true;
                }
                return;
            }
            if let Some(&(false, true)) = intercept.last() {
                self.fire_navigate_error();
                return;
            }
        }
        // UX-DIALOGS: a cross-document step runs «prompt to unload»; a
        // same-document (`pushState`) one never does.
        let cross_document = self
            .nav_fwd
            .last()
            .is_some_and(|e| e.same_doc_state_json.is_none() || self.traversal_crossed_document);
        let mut unload_fired = false;
        if cross_document {
            match self.beforeunload_gate(PendingLeave::Forward) {
                None => return,
                Some(fired) => unload_fired = fired,
            }
        }
        let Some(next) = self.nav_fwd.pop() else { return };
        let crossed_document = std::mem::take(&mut self.traversal_crossed_document);

        let mut post_reload_traversal = None;
        if let Some(state_json) = next.same_doc_state_json {
            if !crossed_document {
                // Same-document forward navigation: fire popstate, update address bar.
                let cur_display = self.display_url.take();
                let cur_state = std::mem::replace(
                    &mut self.current_history_state_json,
                    state_json.clone(),
                );
                self.nav_back.push(NavEntry {
                    source: self.source.clone(),
                    scroll_x: self.scroll_x,
                    scroll_y: self.scroll_y,
                    display_url: cur_display,
                    same_doc_state_json: Some(cur_state),
                    nav_key: self.current_nav_key.clone(),
                    frame_target: None,
                });
                let url = next.display_url.unwrap_or_default();
                self.display_url = if url.is_empty() { None } else { Some(url.clone()) };
                // ADR-016 M2.2d: fire-and-forget void via route_task_js (off-UI-thread
                // under LUMEN_ENGINE_THREAD=1; byte-identical sync call when off).
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    j.fire_popstate(&state_json, &url);
                });
                self.request_redraw();
                self.current_nav_key = next.nav_key;
                self.source = next.source;
                self.commit_nav_state();
                // BUG-639: after `commit_nav_state` — both are queued JS tasks,
                // and the event's `from`/`navigationType` are derived from the
                // stacks JS already holds when it fires.
                self.fire_current_entry_change();
                return;
            }
            // Cross-document unification: see `navigate_back`.
            post_reload_traversal = Some((state_json, next.display_url.clone()));
        }

        // Full-document forward navigation.
        // HTML LS §7.4.5–§7.4.6: mirror of `navigate_back` — the full unload
        // sequence, with the parked-page branch below as the salvageable state
        // (BUG-834).
        let outgoing_parkable = next
            .source
            .url_str()
            .is_some_and(|u| self.has_parked_page(u))
            && self.bfcache_eligible();
        // ADR-016 M2.2d: fire-and-forget void via route_task_js (off-UI-thread
        // under LUMEN_ENGINE_THREAD=1; byte-identical sync call when off).
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            if !unload_fired {
                j.fire_beforeunload();
            }
            j.unload_document(outgoing_parkable);
        });
        let cur_display = self.display_url.take();
        let cur_state = std::mem::replace(
            &mut self.current_history_state_json,
            String::from("null"),
        );
        self.nav_back.push(NavEntry {
            source: self.source.clone(),
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            display_url: cur_display,
            same_doc_state_json: if cur_state != "null" { Some(cur_state) } else { None },
            nav_key: self.current_nav_key.clone(),
            frame_target: None,
        });
        // BUG-835: mirror of `navigate_back` — a live parked page wins.
        if let Some(url) = next.source.url_str().map(str::to_owned)
            && self.has_parked_page(&url)
        {
            // See `navigate_back`: eligibility is `outgoing_parkable`, resolved
            // before the unload sequence so it cannot disagree with `persisted`.
            if outgoing_parkable {
                self.park_current_page();
            }
            self.source = next.source.clone();
            self.current_nav_key = next.nav_key.clone();
            if self.restore_parked_page(&url) {
                if let Some((state_json, display_url)) = post_reload_traversal.clone() {
                    self.apply_post_reload_traversal(state_json, display_url);
                }
                return;
            }
        }
        // Try bfcache first: a Frozen payload thaws in place (no reload); an
        // HtmlSnapshot falls back to the existing re-parse path.
        let restored_scroll = if let Some(url) = next.source.url_str() {
            if let Some(entry) = self.bfcache.retrieve(url).cloned() {
                match entry.payload {
                    BfCachePayload::Frozen(ref frozen) => {
                        self.source = next.source.clone();
                        self.current_nav_key = next.nav_key.clone();
                        if self.bfcache_thaw(&entry, frozen) {
                            if let Some((state_json, display_url)) = post_reload_traversal.clone() {
                                self.apply_post_reload_traversal(state_json, display_url);
                            }
                            return;
                        }
                        // Thaw failed (stylesheet evicted / DOM decode error):
                        // fall through to a normal reload of the next source.
                        None
                    }
                    BfCachePayload::HtmlSnapshot(ref html) => {
                        let base_url = url.to_owned();
                        self.source = PageSource::Snapshot { html: html.clone(), base_url };
                        // Restored from bfcache → the next `pageshow` is `persisted=true`.
                        self.pending_pageshow_persisted = true;
                        Some((entry.scroll_x, entry.scroll_y))
                    }
                }
            } else {
                self.source = next.source;
                None
            }
        } else {
            self.source = next.source;
            None
        };
        // Forward entry becomes the new current: preserve its nav key.
        self.current_nav_key = next.nav_key;
        // U-1: stash scroll offset for `apply_loaded_page` (async reload — see
        // navigate_back for rationale).
        let (sx, sy) = restored_scroll.unwrap_or((next.scroll_x, next.scroll_y));
        self.pending_restore_scroll = Some((sx, sy));
        if let Some(traversal) = post_reload_traversal {
            self.pending_post_reload_traversal = Some(traversal);
        }
        self.reload();
        self.commit_nav_state();
        if let Some(w) = self.window.as_ref() { w.request_redraw(); }
    }

    /// Traverse the session history by `delta` (negative = back, positive =
    /// forward) as a SINGLE logical step (HTML LS history traversal): the
    /// intermediate entries of a multi-step `history.go(n)` are skipped without
    /// rendering, and only the destination entry fires `popstate` (same-document)
    /// or reloads (full-document) — exactly one observable event, delivered by the
    /// final `navigate_back` / `navigate_forward`. An out-of-range `delta` is a
    /// no-op (per spec, a step outside the history range does nothing).
    ///
    /// This is the single authority for JS-initiated traversal: `history.go` /
    /// `back` / `forward` queue a delta that the shell drains into this method, so
    /// the real `nav_back` / `nav_fwd` stacks (not the JS read-cache mirror) decide
    /// what actually happens — eliminating the multi-step `go` drift where the JS
    /// mirror moved its cursor but the shell stacks did not.
    ///
    /// Cross-document unification: if the shuffle passes through a
    /// full-document entry en route to a same-document destination, the
    /// currently loaded document is stale relative to that destination —
    /// `self.traversal_crossed_document` flags this for `navigate_back`/
    /// `navigate_forward`, which reload the correct document first and defer
    /// the `popstate`/URL update via `pending_post_reload_traversal`.
    #[cfg_attr(not(feature = "v8"), allow(dead_code))]
    pub(crate) fn navigate_by(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let back = delta < 0;
        let steps = delta.unsigned_abs() as usize;

        // Out-of-range traversal is a no-op (the shell stacks are authoritative).
        if back && self.nav_back.len() < steps {
            return;
        }
        if !back && self.nav_fwd.len() < steps {
            return;
        }

        // Skip the intermediate entries without rendering: shuttle the current
        // entry and each crossed entry onto the opposite stack, leaving `self`
        // positioned at the entry just before the destination. The final
        // navigate_back/forward then performs the one real (popstate/reload) hop.
        let mut crossed_document = false;
        if steps > 1 {
            let cur = NavEntry {
                source: self.source.clone(),
                scroll_x: self.scroll_x,
                scroll_y: self.scroll_y,
                display_url: self.display_url.clone(),
                same_doc_state_json: if self.current_history_state_json != "null" {
                    Some(self.current_history_state_json.clone())
                } else {
                    None
                },
                nav_key: self.current_nav_key.clone(),
                frame_target: None,
            };
            let (cur, crossed) = NavEntry::shift_multi_step(
                &mut self.nav_back,
                &mut self.nav_fwd,
                cur,
                steps,
                back,
            );
            crossed_document = crossed;
            self.source = cur.source;
            self.scroll_x = cur.scroll_x;
            self.scroll_y = cur.scroll_y;
            self.issue_scroll_command();
            self.display_url = cur.display_url;
            self.current_history_state_json =
                cur.same_doc_state_json.unwrap_or_else(|| "null".to_string());
        }

        self.traversal_crossed_document = crossed_document;
        if back {
            self.navigate_back();
        } else {
            self.navigate_forward();
        }
    }

    /// Compute the delta in history steps needed to reach `key`.
    ///
    /// `nav_back` and `nav_fwd` are stacks where the *last* element is the
    /// nearest entry relative to the current one.  Returns a negative delta
    /// when the key is found in `nav_back` (steps back) and a positive delta
    /// when it is found in `nav_fwd` (steps forward).  `len - pos` counts how
    /// many entries lie between the chosen entry and the top of its stack.
    pub(crate) fn key_traversal_delta(nav_back: &[NavEntry], nav_fwd: &[NavEntry], key: &str) -> Option<i32> {
        if let Some(pos) = nav_back.iter().rposition(|e| e.nav_key == key) {
            Some(-((nav_back.len() - pos) as i32))
        } else {
            nav_fwd
                .iter()
                .rposition(|e| e.nav_key == key)
                .map(|pos| (nav_fwd.len() - pos) as i32)
        }
    }

    /// Perform a history traversal to the entry identified by `key`.
    ///
    /// Backs the JS `navigation.traverseTo(key)` call.  If `key` matches the
    /// current entry no traversal occurs.  Unknown keys are silently ignored
    /// per the Navigation API specification.
    #[cfg_attr(not(feature = "v8"), allow(dead_code))]
    pub(crate) fn navigate_to_key(&mut self, key: &str) {
        if key == self.current_nav_key {
            return;
        }
        if let Some(delta) = Self::key_traversal_delta(&self.nav_back, &self.nav_fwd, key) {
            self.navigate_by(delta);
        }
    }

    /// CSS View Transitions Module Level 2 §3 — cross-document (MPA) srez 3:
    /// snapshot the outgoing document's current frame into
    /// [`Self::pending_mpa_view_transition_snapshot`] if it is a candidate for
    /// a cross-document view transition into `new_source`.
    ///
    /// Only the outgoing side of the opt-in check is possible here — `new_source`
    /// hasn't loaded yet, so its `@view-transition` rule (if any) is unknown.
    /// Same-origin is checked now since both URLs are already known; the
    /// incoming document's own opt-in is checked later, once its stylesheet
    /// exists (srez 4), by [`crate::page_pipeline::view_transition_navigation_opted_in`].
    ///
    /// Must run **before** `self.source` is overwritten with `new_source` —
    /// both `navigate_to_inner` and `navigate_replace` call this right before
    /// that assignment.
    fn maybe_capture_mpa_view_transition_snapshot(&mut self, new_source: &PageSource) {
        self.pending_mpa_view_transition_snapshot = None;
        self.pending_pagereveal_transition = false;
        let Some(ls) = self.layout_source.as_ref() else { return };
        let Some(from_origin) = self.source.resource_base().and_then(|b| b.origin()) else {
            return;
        };
        let Some(to_origin) = new_source.resource_base().and_then(|b| b.origin()) else {
            return;
        };
        if !crate::page_pipeline::mpa_view_transition_departure_candidate(
            &from_origin,
            &ls.stylesheet,
            &to_origin,
        ) {
            return;
        }
        self.pending_mpa_view_transition_snapshot = Some(self.display_list.clone());
    }

    /// CSS View Transitions Module Level 2 §3 — cross-document (MPA) срез 4:
    /// once the incoming document's layout is ready (`apply_loaded_page`,
    /// after `self.layout_source`/`self.display_list` already point at the
    /// new page), consume [`Self::pending_mpa_view_transition_snapshot`] and,
    /// if the incoming document also opts in via
    /// `@view-transition { navigation: auto; }`, start the same cross-fade
    /// driver `document.startViewTransition` uses ([`Self::view_transition`])
    /// with the departed frame as the "before" snapshot.
    ///
    /// No opt-in / no pending snapshot → the snapshot is simply dropped and
    /// the navigation already rendered without animation (срез 5's fallback
    /// is this function doing nothing).
    /// Cross-fade duration/easing for a view transition starting now: the page's
    /// `::view-transition-{old,group}(root)` `animation-*` declarations
    /// ([`crate::view_transition::author_params`]), else the shell defaults.
    /// Read from the live (post-navigation / post-callback) document, which is
    /// the one whose pseudo-tree the spec animates.
    pub(crate) fn view_transition_author_params(&self) -> (f64, lumen_layout::TimingFunction) {
        let authored = self.layout_source.as_ref().zip(self.relayout_viewport()).and_then(|(ls, vp)| {
            let doc = ls.document.lock().ok()?;
            Some(crate::view_transition::author_params(&doc, &ls.stylesheet, vp, self.dark_mode))
        });
        let (duration, easing) = authored.unwrap_or((None, None));
        (
            duration.unwrap_or(crate::view_transition::DEFAULT_DURATION_MS),
            easing.unwrap_or(lumen_layout::TimingFunction::Linear),
        )
    }

    pub(crate) fn maybe_reveal_mpa_view_transition(&mut self) {
        let Some(old_dl) = self.pending_mpa_view_transition_snapshot.take() else { return };
        let Some(ls) = self.layout_source.as_ref() else { return };
        if !crate::page_pipeline::view_transition_navigation_opted_in(&ls.stylesheet) {
            return;
        }
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let (duration_ms, easing) = self.view_transition_author_params();
        self.view_transition = Some(ViewTransitionState { old_dl, start_ms: now_ms, duration_ms, easing });
        self.pending_pagereveal_transition = true;
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }
}
