//! `ApplicationHandler::user_event` — приём [`LoadEvent`] из потока
//! загрузки страницы (SPLIT-SH2).
//!
//! Тело вынесено из `impl ApplicationHandler<LoadEvent> for Lumen`
//! (`super`) как есть; параметр `_event_loop` в теле не использовался
//! и в переходнике не передаётся.

use crate::page_load::{stream_css_outstanding, stream_css_pending, stream_css_pending_done};
use crate::page_pipeline::is_xml_flavoured_document;
use crate::*;

/// Deadline for coalescing `FontLoaded` relayouts into a single pass
/// (FONT-COALESCE).
///
/// Fonts arrive in parallel batches; a relayout per event is a full-page
/// layout each time. 120 ms is an imperceptible FOUT-swap delay, yet wide
/// enough to cover a typical arrival batch.
const FONT_RELAYOUT_DEBOUNCE_MS: u64 = 120;

impl Lumen {
    pub(crate) fn on_user_event(&mut self, event: LoadEvent) {
        match event {
            // Nothing to do — its only purpose is to interrupt `ControlFlow::Wait`
            // (see the variant doc comment); the automation dispatch that runs
            // right after in `about_to_wait` handles the actual command.
            LoadEvent::AutomationWake => {}
            // Обслуживаются главным потоком (`MainForwarder`) и сюда не попадают.
            LoadEvent::MainExit | LoadEvent::MainCreateWindow(_) => {}
            LoadEvent::EarlyPreloadHints(hints, base, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                // Ранние хинты из первого chunk — отправить в sink немедленно.
                // `preload_dispatched` запоминает URL, чтобы финальный scan
                // в LoadDone их не дублировал.
                dispatch_preload_hints(&hints, &base, &self.event_sink, &mut self.preload_dispatched);
            }
            LoadEvent::DocumentBase(base, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                self.document_base = Some((base, generation));
            }
            LoadEvent::HtmlChunk(chunk, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                // GAP-XMLDOC срез 29 (BUG-786/BUG-685): an XML-flavoured document
                // (`.xhtml`/`.xht`/`.svg`) needs `xml_mode` armed on the streaming
                // builder too — without it, none of the xml_mode-gated GAP-XMLDOC
                // fixes (self-closing non-void tags, CDATA, DOCTYPE internal
                // subset, `<?target data?>` processing instructions) apply to the
                // DOM shown while the page is still loading, only to the final
                // document `parse_and_layout` rebuilds from scratch at load
                // completion. Content-Type isn't known this early in the stream —
                // decided purely by URL/path extension, the same fallback
                // `is_xml_flavoured_document` itself uses when the header is
                // absent or generic.
                let xml_flavoured = self.stream_builder.is_none()
                    && self
                        .document_resource_base()
                        .is_some_and(|base| is_xml_flavoured_document(None, &base));
                let builder = self.stream_builder.get_or_insert_with(|| {
                    if xml_flavoured {
                        lumen_html_parser::IncrementalTreeBuilder::new_xml_flavoured()
                    } else {
                        lumen_html_parser::IncrementalTreeBuilder::new()
                    }
                });
                builder.feed_bytes(&chunk);
                // BUG-1225: пока не пришли таблицы стилей из `<head>`, кадр не
                // публикуется — остаётся прежняя страница, а не сырой HTML.
                if self.stream_last_paint.elapsed().as_millis() >= STREAM_PAINT_INTERVAL_MS
                    && !stream_css_pending(generation)
                {
                    self.paint_stream_draft(generation);
                }
            }
            LoadEvent::CssLoaded(boxed, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                // PH1-2: CSS загружен параллельным потоком — мёрджим в stream_sheet.
                // Применится в следующем paint_partial_dom (16 мс throttle).
                // `merge_from` also mints a new `StylesheetRevision`, which is
                // what tells the cascade's rule-index cache that this sheet is
                // no longer the one it indexed (BUG-341 S21). It replaced a
                // hand-rolled field-by-field merge here that had fallen two
                // fields behind the struct.
                self.stream_sheet.merge_from(*boxed);
                stream_css_pending_done(generation);
                // LOAD-2: HTML мог прийти раньше CSS — без этого кадра черновика
                // не было бы до следующего куска HTML (или до `LoadDone`).
                // Последняя таблица снимает ожидание — рисуем сразу, без
                // 16-мс троттлинга: следующего куска может не быть.
                self.paint_stream_draft(generation);
            }
            // LOAD-4: `<link>`-лист пришёл после финального каскада — применяем
            // его в порядке документа (см. `Lumen::apply_late_stylesheet`);
            // до `RenderDone` своей навигации событие ждёт в очереди.
            LoadEvent::LateStylesheet(boxed, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                // LOAD-4: лист применён (или провалился) — `load` окна больше
                // не ждёт его; счётчик навигации, `+1` дала подписка.
                if let Some(outstanding) = self.pending_late_css.as_ref() {
                    outstanding.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                }
                self.apply_late_stylesheet(generation, *boxed);
            }
            LoadEvent::ImageDecoded { src, image, animated } => {
                // PH1-2c: картинка декодирована параллельным потоком во время
                // streaming. Регистрируем в renderer-е по ключу `src` (тот же,
                // что эмитит layout в `DrawImage`), кладём в декод-кэш и просим
                // redraw — следующий кадр заменит placeholder реальной картинкой.
                let image = *image;
                // BUG-735: пиксели у рендерера — это ещё не размер для layout.
                // Intrinsic-пара доезжает до DOM только через
                // `apply_intrinsic_size`, а этот путь её никогда не звал, поэтому
                // на клиентски отрисованной странице (все картинки приходят
                // именно сюда, BUG-730) `height: auto` честно считался нулём.
                // Запоминаем размер и помечаем проход — разнесём по узлам одним
                // коалесцированным проходом на ближайшем кадре.
                self.stream_image_sizes
                    .insert(src.clone(), (image.width, image.height));
                self.stream_image_sizes_dirty = true;
                if let Some(r) = self.renderer.as_mut() {
                    // BUG-272 срез 17: cache-insert returns the Arc handle; register
                    // with it so raw_images shares the CPU cache's allocation.
                    let handle = self.image_cache.insert(lumen_image::ImageKey::new(&src), image);
                    // BUG-938: keep the same Arc for `img_bitmap_store` (canvas
                    // `drawImage`) — `apply_stream_intrinsic_sizes` reads this map.
                    self.stream_image_pixels.insert(src.clone(), Arc::clone(&handle));
                    if let Err(e) = r.register_image(src.clone(), handle) {
                        eprintln!("Streaming-картинка: не зарегистрирована {src}: {e}");
                    }
                } else {
                    // Renderer ещё не создан (окно не открыто) — отложим заливку
                    // в GPU до `resumed`.
                    let image = Arc::new(image);
                    self.stream_image_pixels.insert(src.clone(), Arc::clone(&image));
                    self.pending_images.push((src.clone(), image));
                }
                if let Some(gif) = animated {
                    // Многокадровый GIF: тикается в `RedrawRequested`.
                    self.gif_last_frame.remove(&src);
                    self.animated_gifs.insert(src, *gif);
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            LoadEvent::AsyncScriptReady => self.drive_async_scripts(),
            // BUG-1838: контейнер `<video>` открыт фоновым потоком — здесь
            // только регистрация кадра, intrinsic-размеры и запись сессии.
            LoadEvent::VideoOpened(ev) => self.on_video_opened(*ev),
            LoadEvent::ImageDecodeFailed { src } => {
                // BUG-1048: streaming/dynamic decode gave up on `src` — record
                // it the same way a successful decode records its size
                // (`stream_image_errors` mirrors `stream_image_sizes`), so the
                // next coalesced pass (`apply_stream_intrinsic_sizes`) can find
                // the `<img>` node(s) still waiting on this URL and fire `error`.
                self.stream_image_errors.insert(src);
                self.stream_image_sizes_dirty = true;
                // Without a redraw request nothing schedules the next
                // `RedrawRequested`, which is the only caller of
                // `apply_stream_intrinsic_sizes` — the flag above would sit
                // unread until some unrelated event happened to repaint.
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            LoadEvent::FontLoaded {
                family, weight, style, unicode_range, ascent_override, descent_override,
                size_adjust, line_gap_override, variation_settings, bytes,
            } => {
                // PH3-19 FOUT swap: web-шрифт прибыл из фонового потока.
                // Регистрируем в page_font_registry (FontProvider для renderer-а),
                // добавляем в web_fonts (для relayout MultiFontMeasurer),
                // запускаем relayout — следующий кадр использует уже загруженный шрифт.
                eprintln!("FontLoaded: «{family}» weight={weight}");
                // FONTLOAD-17 (BUG-467): overrides уже приезжают в этом событии
                // (FONTLOAD-11/12/13 подключили их к `PendingWebFont`/
                // `LoadedWebFont` для layout-измерения) — до этого среза дальше
                // `register_from_bytes` они не доезжали, поэтому актуальная
                // растеризация глифа их не видела (`BUG-467`,
                // срез FONTLOAD-16).
                self.page_font_registry.register_from_bytes(
                    &family,
                    weight,
                    style,
                    &unicode_range,
                    bytes.clone(),
                    ascent_override,
                    descent_override,
                    size_adjust,
                    line_gap_override,
                    variation_settings,
                );
                // Update renderer's font provider so GPU glyph atlas picks up the new face.
                if let Some(r) = self.renderer.as_mut() {
                    r.set_font_provider(Some(
                        Arc::clone(&self.page_font_registry) as Arc<dyn lumen_core::FontProvider>,
                    ));
                }
                // FONTLOAD-2 (BUG-467-OPEN gap 2): flip the matching
                // CSS-connected `FontFace`'s native status now that its
                // background fetch is done, and — if `document.fonts` was
                // already touched by a script — push the same update into
                // its live JS object. Per-instance `FontFace.status`/`.loaded`
                // only; deliberately does not touch the set's shared
                // `ready`/pending bookkeeping (`_lumen_notify_css_font_loaded`
                // in the shim), which stays script-load-driven only — see
                // that function's own comment for why.
                if let Some(src) = self.layout_source.as_ref() {
                    let mut doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
                    doc.fonts_mut().mark_loaded(|face| {
                        face.family == family
                            && crate::subresources::parse_font_weight(Some(&face.weight)) == weight
                            && lumen_core::FontStyle::parse_keyword(&face.style) == Some(style)
                    });
                }
                self.web_fonts.push(LoadedWebFont {
                    family: family.clone(), weight, style, unicode_range, ascent_override, descent_override,
                    size_adjust, line_gap_override, bytes,
                });
                // BUG-1306: push the now-loaded face into the JS runtime so a
                // same-tick geometry read after `document.fonts.ready` flushes
                // with the real metrics (not bundled Inter). Route it BEFORE
                // `_lumen_notify_css_font_loaded` so the notify's `ready`
                // resolution and the synchronous read it triggers see the face
                // (both are engine-thread tasks in FIFO order).
                let js_web_fonts: Vec<lumen_paint::WebFontFace> = self
                    .web_fonts
                    .iter()
                    .map(|wf| lumen_paint::WebFontFace {
                        family: wf.family.clone(),
                        unicode_range: wf.unicode_range.clone(),
                        ascent_override: wf.ascent_override,
                        descent_override: wf.descent_override,
                        size_adjust: wf.size_adjust,
                        line_gap_override: wf.line_gap_override,
                        bytes: wf.bytes.clone(),
                    })
                    .collect();
                route_task_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    move |js| js.update_web_fonts(js_web_fonts),
                );
                route_eval_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    format!(
                        "_lumen_notify_css_font_loaded('{}');",
                        escape_js_string(&family)
                    ),
                );
                // Relayout with the now-registered web font (FOUT → FOIT swap).
                // ADR-016 M2.2b-8: the swap is a whole-page restyle (font metrics
                // change) with no synchronous geometry read of its own — the same
                // async-safe shape as the theme flip (M2.2b-4). The just-pushed
                // font is captured by `submit_relayout_job`'s `web_fonts` snapshot,
                // so the off-thread reflow sees it. Route it off-thread when the
                // engine thread is enabled.
                //
                // FONT-COALESCE: fonts arrive by the dozen — a relayout per
                // `FontLoaded` is a full layout pass of the page each time.
                // The FIRST font of a batch arms the deadline and later ones
                // do not extend it: one pass picks up every font registered
                // in `web_fonts` by the time it fires; stragglers arm the next
                // deadline in `about_to_wait`.
                if self.pending_font_relayout.is_none() {
                    self.pending_font_relayout = Some(
                        std::time::Instant::now()
                            + std::time::Duration::from_millis(FONT_RELAYOUT_DEBOUNCE_MS),
                    );
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            LoadEvent::LoadDone(mut raw, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    // BUG-1214: don't pay for the heavy final pipeline on a
                    // tab that's no longer `self` — `raw`'s bytes are
                    // dropped here and the tab reloads from scratch once the
                    // user switches back (see `mark_bg_tab_needs_reload`).
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                // U-1: drop a superseded navigation's final pipeline — otherwise a
                // slow earlier load would render its page over the newer one.
                if generation != self.load_generation { return; }
                // PRISM-3: a redirect chain ended elsewhere than it started —
                // the tab's source follows it, so a reload (F5, an account
                // change), the address bar and the saved session name the
                // document on screen and not the link that led to it.
                self.adopt_document_url(&raw);
                // PRISM-1: from here on the document belongs to its tab's
                // partition — the cookie jar, storage keys and Service Worker
                // interceptor of every store and client built from `raw.base`
                // follow the tab's account.
                raw.base.partition = self.partition_for_tab(tab_id);
                // COMPAT-PANEL: конец загрузки после шага панели — старт отсчёта 3 с.
                self.fix_panel_load_done(&raw);
                // COMPAT-GATE-DETECT: третья антибот-стена за минуту — вместо
                // ещё одного прохода пайплайна панель «защита не пропускает».
                if self.intercept_gate(&raw) { return; }
                eprintln!("Streaming завершён, финальный pipeline (off-thread)");
                // PRISM-11: СЕТЬ закончилась — конвейер уходит на свой поток.
                self.load_marks.mark_pipeline_start(std::time::Instant::now());
                if lumen_paint::frame_log_enabled()
                    && let Some(ms) = bench_frames::since_process_start_ms()
                {
                    eprintln!("[frame:cold-start] LoadDone (spawning render_bytes) at {ms:.0}ms");
                }
                // LOAD-2: builder и stream_sheet живут до RenderDone — пока финальный
                // pipeline ждёт медленный CSS, по дедлайну (или по приходу CSS)
                // из них ещё рисуется черновик (`paint_stream_draft`).
                // BUG-935 срез 99: тот же content-viewport, что и у relayout
                // (`relayout_viewport`), — сырая высота окна без вычета хрома
                // строила первое дерево на 72 px выше видимой области, и первый
                // relayout-флаш пере́лаживал его целиком (разовые 370–580 мс на
                // rbc.ru, S97/S98 (б)).
                let viewport = self
                    .relayout_viewport()
                    .unwrap_or_else(|| Size::new(1024.0, 720.0));
                // Storage-хэндлы требуют `&mut self` (ls_storage) — берём их на
                // UI-потоке, дальше это `Arc`-и (Send), уезжающие в рендер-поток.
                let ls_store = ls_store_for_base(&raw.base, &mut self.ls_storage);
                // BUG-836: this is the main navigation path — the entry lives in
                // the tab's map, so the store outlives the document being built.
                let ss_store = ss_store_for_base(&raw.base, &mut self.ss_storage);
                let idb_backend = idb_store_for_base(&raw.base, self.idb_dir.as_deref());
                let sw_backend = sw_store_for_base(&raw.base, &self.sw_backend, Some(&self.sw_registry));
                // BUG-171 этап 2: тяжёлый финальный pipeline (fetch скриптов →
                // QuickJS → fetch+декод картинок/CSS/шрифтов → layout) уезжает с
                // UI-потока на фоновый. Пока он крутится, event loop остаётся
                // живым (перерисовка последнего streaming-кадра, ввод). QuickJS-
                // рантайм теперь хэндл (ADR-014/B-1): создаётся на рендер-потоке и
                // безопасно (`Send`) пересылается на UI внутри `RenderDone`.
                // `preload_dispatched` забираем (рендер его дедуплицирует) и
                // возвращаем в `RenderDone`; на это время self-копия пуста, что
                // безопасно — следующая навигация пересоздаёт набор в streaming.
                let sink = self.event_sink.clone();
                let hp = Arc::clone(&self.hyp_provider);
                let cookie_jar = Some(DocCookieJar::for_base(self.active_cookie_jar(), &raw.base));
                // PRISM-1: the page registers its Service Workers in its own
                // partition's store; `None` in headless modes, as before.
                let sw_worker_store = crate::resource_base::sw_fetch_interceptors()
                    .map(|sw| sw.workers_for(raw.base.partition));
                let cache_backend =
                    Some(Arc::clone(&self.cache_store) as Arc<dyn lumen_core::ext::CacheBackend>);
                let push_backend =
                    Some(Arc::clone(&self.push_store) as Arc<dyn lumen_core::ext::PushBackend>);
                let cookie_banner_mode = self.cookie_banner_mode;
                let deterministic = self.deterministic;
                let dark_mode = self.dark_mode;
                // COMPAT-PACK-CSS: записи пакета для хоста документа — на UI-потоке,
                // где живы настройки; дальше уезжает в рендер-поток как данные.
                // PRISM-18: туда же — ночная таблица, если origin включён.
                let mut compat_inject = self.compat_inject_for_base(&raw.base);
                compat_inject.night_css = self.night_mode_css_for_base(&raw.base);
                // PRISM-19: двухцветное подчёркивание ссылок — цвета пространства
                // и аккаунта этой вкладки, тем же слотом каскада.
                compat_inject.css.push_str(&self.prism_link_css(tab_id));
                compat_inject.css.push('\n');
                let proxy = self.load_proxy.clone();
                let mut preload_dispatched = std::mem::take(&mut self.preload_dispatched);
                let target = self.target_color_space();
                // BUG-1118: see `DynamicImageHookCtx`'s doc comment — this is
                // the one call site with a live `Lumen` to build it from.
                // LOAD-4: счётчик листов «в пути» — свой у навигации; `load` окна
                // ждёт его (`Lumen::maybe_fire_window_load`), поэтому он уезжает
                // и в фид, и в `Lumen`.
                let pending_late_css = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                self.pending_late_css = Some(Arc::clone(&pending_late_css));
                let dynamic_image_hook_ctx = Some(crate::dynamic_image_hook::DynamicImageHookCtx {
                    generation,
                    dedup: Arc::clone(&self.stream_images_requested),
                    proxy: proxy.clone(),
                    // LOAD-3B: builder уезжает в финальный проход, если ему больше
                    // не рисовать черновик; пока ждут таблицы стилей — остаётся тут.
                    stream_builder: if stream_css_outstanding(generation) {
                        None
                    } else {
                        self.stream_builder.take()
                    },
                    // LOAD-4: медленный `<link>` не держит финальный проход.
                    late_css: Some(crate::stylesheets::LateCssFeed {
                        proxy: proxy.clone(),
                        tab_id,
                        generation,
                        outstanding: pending_late_css,
                    }),
                });
                // BUG-1027: поток гоняет весь финальный pipeline, включая
                // сборку дерева боксов — рекурсию по глубине DOM ценой ~10.4 КБ
                // стека на уровень. На штатных 2 МиБ `std::thread::spawn` он
                // умирал (abort без паники и бэктрейса) на 200 вложенных
                // `<div>`, т.е. на обычной странице. Имя обязательно: сообщение
                // рантайма о переполнении печатает только его, и безымянный
                // поток давал бесполезное `thread '<unknown>'`.
                let spawned = std::thread::Builder::new()
                    .name("lumen-pipeline".to_owned())
                    .stack_size(lumen_core::DEEP_TREE_STACK_BYTES)
                    .spawn(move || {
                    let result = render_bytes(
                        &raw.bytes,
                        raw.content_type.as_deref(),
                        &raw.base,
                        sink,
                        viewport,
                        &mut preload_dispatched,
                        ls_store,
                        ss_store,
                        idb_backend,
                        sw_backend,
                        &*hp,
                        cookie_banner_mode,
                        deterministic,
                        dark_mode,
                        cookie_jar,
                        raw.cross_origin_isolated,
                        sw_worker_store,
                        cache_backend,
                        push_backend,
                        target,
                        raw.cache_control_no_store,
                        raw.status,
                        raw.redirected,
                        &raw.csp_header,
                        &raw.report_to_endpoints,
                        raw.sync_xhr_document_policy,
                        raw.sync_xhr_permissions_policy,
                        raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(),
                        dynamic_image_hook_ctx,
                        compat_inject,
                    )
                    .map_err(|e| e.to_string())
                    // ph3-tls-hardening, live-wiring slice: `render_bytes` doesn't
                    // need cert info to render, so it's stamped onto the result
                    // here instead of threading it through that already-huge
                    // parameter list.
                    .map(|(mut page, layout_source, js_ctx)| {
                        page.cert_info = raw.cert_info.clone();
                        page.response_policies = crate::page_pipeline::ResponsePolicies {
                            csp: raw.csp_header.clone(),
                            referrer: raw.referrer_policy_header.clone(),
                            permissions_policy: raw.permissions_policy_header.clone(),
                        };
                        (page, layout_source, js_ctx)
                    });
                    // Если event loop уже закрыт — Box (вместе с JS-хэндлом)
                    // дропнется здесь, корректно завершив JS-поток.
                    let _ = proxy.send_event(LoadEvent::RenderDone(
                        Box::new(RenderOutcome { result, preload_dispatched }),
                        tab_id,
                        generation,
                    ));
                });
                if let Err(err) = spawned {
                    // ОС отказала в потоке: `RenderDone` не придёт никогда, и
                    // страница останется на последнем streaming-кадре — молчать
                    // об этом нельзя.
                    eprintln!("не удалось запустить поток финального pipeline: {err}");
                }
            }
            LoadEvent::RenderDone(outcome, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    // BUG-1214: this tab was switched away from while
                    // `render_bytes` was running — drop the finished JS
                    // handle/page here (matches the `LoadDone` gate above)
                    // rather than paint it into whichever tab happens to be
                    // active now.
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                // BUG-171 этап 2: устаревшую навигацию отбрасываем — её страница и
                // JS-хэндл дропаются вместе с `outcome` (JS-поток завершается).
                if generation != self.load_generation { return; }
                if lumen_paint::frame_log_enabled()
                    && let Some(ms) = bench_frames::since_process_start_ms()
                {
                    eprintln!("[frame:cold-start] RenderDone received on UI thread at {ms:.0}ms");
                }
                let RenderOutcome { result, preload_dispatched } = *outcome;
                self.preload_dispatched = preload_dispatched;
                match result {
                    Ok((page, new_layout_source, new_js_ctx)) => {
                        self.stream_builder = None;
                        self.stream_sheet = lumen_css_parser::Stylesheet::default();
                        click_log::log_load_ok(&self.source.describe(), page.title.as_deref().unwrap_or(""));
                        // BUG-640: captured before `page` moves into `apply_loaded_page` below —
                        // `nav` is the only field this handler still needs afterward.
                        let nav_meta = page.nav;
                        // PRISM-11: времена этапов приходят из конвейера.
                        let stage_times = page.stage_times;
                        self.apply_loaded_page(page, Some(new_layout_source), new_js_ctx);
                        self.load_marks.mark_final_applied(std::time::Instant::now());
                        self.load_marks.set_stage_times(stage_times);
                        // LOAD-4: страница этой навигации теперь в `layout_source` —
                        // поздние `<link>`-листы применяем к ней, а те, что пришли
                        // пока шёл pipeline, разбираем здесь.
                        self.applied_page_generation = Some(generation);
                        self.drain_pending_late_stylesheets(generation);
                        // Deliver W3C Navigation Timing L2 entry after streaming load completes.
                        // ADR-016 M2.2c-2d (20): same conversion as the reload path above —
                        // `self.js_present` gate + `route_task_js`, `nav_start` still taken
                        // unconditionally. Flag-off byte-identical; flag-on off-UI-thread.
                        // `apply_loaded_page`'s own `route_task_js` (DOM-lifecycle marks) is
                        // queued first, on the same FIFO engine-thread queue as this one, so
                        // the marks it records are always visible by the time this closure runs.
                        #[cfg(feature = "v8")]
                        {
                            let nav_start = self.nav_start.take();
                            if let (true, Some(start), Some(url)) =
                                (self.js_present, nav_start, self.source.url_str().map(str::to_owned))
                            {
                                let delivery = crate::page_load::NavTimingDelivery { meta: nav_meta, start, url };
                                // LOAD-1: страница без ожидания картинок ещё не получила
                                // `load` — метки `loadEvent*` появятся позже, запись уйдёт
                                // вместе с ним (`Lumen::maybe_fire_window_load`).
                                match self.pending_window_load.as_mut() {
                                    Some(pending) => pending.nav_timing = Some(delivery),
                                    None => delivery.deliver(self),
                                }
                            }
                        }
                        click_log::log_page_ready(&self.source.describe(), self.scroll_y);
                        self.record_render_health();
                        self.frustration_page_installed();
                    }
                    Err(e) => {
                        self.nav_start = None;
                        // Settled navigation error — mark done so a
                        // `wait{document_ready}` resolves at once (BUG-308).
                        self.load_failed = true;
                        self.load_error_message = Some(e.clone());
                        click_log::log_load_err(&self.source.describe(), &e);
                        health_log::log_load_error(&self.source.describe(), &e);
                        eprintln!("Ошибка финального render {}: {e}", self.source.describe());
                        // P3-viewtransnav срез 5: the outgoing snapshot was
                        // captured for a navigation that never reached
                        // `apply_loaded_page`/`maybe_reveal_mpa_view_transition` —
                        // drop it rather than let a later unrelated reload
                        // reveal a stale cross-fade.
                        self.pending_mpa_view_transition_snapshot = None;
                        // COMPAT-ERRORS срез 3: сбой финального pipeline раньше
                        // оставлял на экране последний streaming-кадр без единого
                        // слова о причине — теперь тот же экран ошибки, что и у
                        // `LoadError` (код `ERR_FAILED`, «Повторить» и F5 заново
                        // грузят исходный адрес).
                        self.stream_builder = None;
                        self.stream_sheet = lumen_css_parser::Stylesheet::default();
                        self.show_render_error(&e);
                    }
                }
            }
            LoadEvent::LoadError(msg, code, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                self.nav_start = None;
                // Settled navigation error — mark done so a
                // `wait{document_ready}` resolves at once (BUG-308).
                self.load_failed = true;
                self.load_error_message = Some(msg.clone());
                click_log::log_load_err(&self.source.describe(), &msg);
                health_log::log_load_error(&self.source.describe(), &msg);
                eprintln!("Ошибка загрузки {}: {msg}", self.source.describe());
                self.stream_builder = None;
                self.stream_sheet = lumen_css_parser::Stylesheet::default();
                // P3-viewtransnav срез 5: same fallback as the `RenderDone`
                // error arm above — this navigation never reveals a
                // transition, so its captured snapshot must not survive it.
                self.pending_mpa_view_transition_snapshot = None;
                // COMPAT-ERRORS: вместо прежней страницы, оставшейся на экране,
                // вкладка показывает страницу ошибки с кодом Chromium.
                self.show_net_error(&msg, code);
            }
            LoadEvent::CertError(url, host, cert_err, cause, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                self.nav_start = None;
                // A6: same settled-error bookkeeping as `LoadError` above
                // (BUG-308's `wait{document_ready}`), but routed to the cert
                // interstitial instead of the generic message — the reason
                // the user sees is "your connection is not private", not a
                // raw network-error string.
                self.load_failed = true;
                // BUG-1615: a Known HSTS Host gets no "Proceed anyway".
                let hsts_host = crate::config::global()
                    .apply_http(lumen_network::HttpClient::new())
                    .is_known_hsts_host(&host);
                self.cert_interstitial.open_with_cause(url, host, cert_err, hsts_host, cause);
                let msg = self.cert_interstitial.reason_text().unwrap_or_default();
                self.load_error_message = Some(msg.clone());
                click_log::log_load_err(&self.source.describe(), &msg);
                health_log::log_load_error(&self.source.describe(), &msg);
                eprintln!("TLS-сертификат отклонён {}: {msg}", self.source.describe());
                self.stream_builder = None;
                self.stream_sheet = lumen_css_parser::Stylesheet::default();
                self.pending_mpa_view_transition_snapshot = None;
            }
            LoadEvent::ThreatBlocked(url, host, list, threat, tab_id, generation) => {
                if !self.is_active_tab(tab_id) {
                    self.mark_bg_tab_needs_reload(tab_id);
                    return;
                }
                if generation != self.load_generation { return; }
                self.nav_start = None;
                self.load_failed = true;
                let msg = format!("{} ({list})", threat.as_code());
                self.cert_interstitial.open_threat(url, host, list, threat);
                self.load_error_message = Some(msg.clone());
                click_log::log_load_err(&self.source.describe(), &msg);
                health_log::log_load_error(&self.source.describe(), &msg);
                eprintln!("Сайт в базе Safe Browsing {}: {msg}", self.source.describe());
                self.stream_builder = None;
                self.stream_sheet = lumen_css_parser::Stylesheet::default();
                self.pending_mpa_view_transition_snapshot = None;
            }
            LoadEvent::FrameNavDone { host_doc, host, old_doc, generation, handles } => {
                self.on_frame_nav_done(&host_doc, host, &old_doc, generation, handles);
            }
            LoadEvent::FrameNewLoadDone { host_doc, host, is_top, handles } => {
                self.on_frame_new_load_done(&host_doc, host, is_top, handles);
            }
        }
    }
}
