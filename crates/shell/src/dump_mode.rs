//! Headless render entry points: `--dump-*`, `--screenshot`, `--print-to-pdf`
//! and `--trace-nav`.
//!
//! Every mode here shares one shape — load the [`PageSource`], lay it out, and
//! render on the CPU without ever creating a window, wgpu surface or winit
//! event loop — which is what makes their output reproducible in CI. Moved out
//! of `main.rs` by the SPLIT track (batch SH-3a); behaviour and signatures are
//! unchanged.

use crate::*;

pub(crate) fn run_dump_mode(
    source: &PageSource,
    kind: DumpKind,
    event_sink: Arc<dyn EventSink>,
    viewport_override: Option<(f32, f32)>,
) -> ExitCode {
    match run_dump(source, kind, event_sink, viewport_override) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Ошибка dump {}: {err}", source.describe());
            ExitCode::FAILURE
        }
    }
}

/// Запустить `--print-to-pdf`: layout → paginate → render → PDF → файл.
pub(crate) fn run_print_to_pdf(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
) -> ExitCode {
    match do_print_to_pdf(source, output, event_sink) {
        Ok(page_count) => {
            eprintln!("PDF сохранён: {} ({page_count} стр.)", output.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Ошибка --print-to-pdf {}: {err}", source.describe());
            ExitCode::FAILURE
        }
    }
}

/// A4 @ 96 DPI: 210 mm × 297 mm → 794 × 1123 px.
pub(crate) const PDF_PAGE_W: u32 = 794;
pub(crate) const PDF_PAGE_H: u32 = 1123;

/// Ширина viewport для headless `--screenshot` (как в dump-режимах).
pub(crate) const SCREENSHOT_VP_W: f32 = 1024.0;
/// Минимальная высота снимка (один экран) для коротких страниц.
pub(crate) const SCREENSHOT_MIN_H: f32 = 720.0;
/// Верхний предел высоты снимка — защита от гигантских аллокаций на очень
/// длинных страницах (1024 × 32768 × 4 ≈ 134 МБ — потолок).
pub(crate) const SCREENSHOT_MAX_H: f32 = 32768.0;

/// Запустить `--screenshot`: load → layout → CPU-растеризация → PNG → файл.
pub(crate) fn run_screenshot(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
    viewport_override: Option<(f32, f32)>,
) -> ExitCode {
    match do_screenshot(source, output, event_sink, viewport_override) {
        Ok((w, h)) => {
            eprintln!("Снимок сохранён: {} ({w}×{h})", output.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Ошибка --screenshot {}: {err}", source.describe());
            ExitCode::FAILURE
        }
    }
}

/// Запустить `--trace-nav <out.json> <url>` (PERF-1): прогнать одну навигацию
/// через тот же headless CPU-путь, что `--screenshot`, но с включённым
/// трейсером [`lumen_core::trace`], и сохранить собранный таймлайн как
/// Chrome-trace JSON (открывается в Perfetto / `chrome://tracing` /
/// `edge://tracing`). PNG растеризуется как побочный эффект пути и
/// отбрасывается — важен только таймлайн фаз (fetch-document → parse-html →
/// run-scripts → fetch-*/layout → paint → first-paint) и по-ресурсные fetch-спаны.
pub(crate) fn run_trace_nav(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
) -> ExitCode {
    // PERF-12: the tracer is already recording — `startup_trace::Startup::begin`
    // switched it on at the top of `run_cli`, anchored at process creation, so
    // that fixed startup lands on the same timeline. Re-enabling here would
    // reset the origin and drop every span taken before dispatch.
    let render = {
        // Корневой спан всей навигации; закрывается до `finish`, поэтому попадает
        // в таймлайн как охватывающая полоса.
        let _nav = lumen_core::trace::span("navigation", "nav");
        render_source_to_png(source, event_sink, None)
    };
    let json = match lumen_core::trace::finish() {
        Some(j) => j,
        None => {
            eprintln!("Ошибка --trace-nav: трейсер не собрал данных");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = render {
        // Рендер мог упасть (битый URL, сеть) — но частичный таймлайн всё равно
        // полезен, поэтому пишем его и сообщаем об ошибке.
        eprintln!("Предупреждение --trace-nav: рендер завершился с ошибкой: {err}");
    }
    match std::fs::write(output, json) {
        Ok(()) => {
            eprintln!("Трейс навигации сохранён: {}", output.display());
            eprintln!("  Открыть в Perfetto (ui.perfetto.dev) или chrome://tracing");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Ошибка записи трейса {}: {err}", output.display());
            ExitCode::FAILURE
        }
    }
}

/// Headless CPU-снимок страницы целиком (включая контент ниже первого экрана).
///
/// Использует тот же полный pipeline, что `--dump-layout`/`--print-to-pdf`
/// (`parse_and_layout` → внешний CSS, картинки, `paint_ordered`), затем
/// растеризует display-list детерминированным CPU-бэкендом
/// (`Renderer::render_to_image_cpu`, feature `cpu-render`) и кодирует PNG.
/// В отличие от GPU-пути окна — не нужен wgpu/winit, результат пиксельно
/// воспроизводим и работает на любой ОС/в CI.
///
/// Высота снимка = высота layout-корня, зажатая в
/// `[SCREENSHOT_MIN_H, SCREENSHOT_MAX_H]`, ширина — `SCREENSHOT_VP_W`
/// либо ширина из `--viewport`, если он задан.
///
/// Возвращает `(width, height)` сохранённого PNG.
pub(crate) fn do_screenshot(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
    viewport_override: Option<(f32, f32)>,
) -> Result<(u32, u32), Box<dyn Error>> {
    let (png, width, height) = render_source_to_png(source, event_sink, viewport_override)?;
    std::fs::write(output, &png)?;
    Ok((width, height))
}

/// Headless CPU render of `source` to in-memory PNG bytes.
///
/// Core of both `--screenshot` (writes the bytes to a file) and the
/// `--ipc-server` `Screenshot` command (TAB-5, returns the bytes over IPC).
/// Runs the same full pipeline as `do_screenshot` — `load_bytes` →
/// `parse_and_layout` (external CSS + images, no interactive JS, deterministic)
/// → `paint_ordered` → `Renderer::render_to_image_cpu`.
///
/// Returns `(png_bytes, width, height)`. Width is [`SCREENSHOT_VP_W`]; height is
/// the layout-root height clamped to `[SCREENSHOT_MIN_H, SCREENSHOT_MAX_H]`.
pub(crate) fn render_source_to_png(
    source: &PageSource,
    event_sink: Arc<dyn EventSink>,
    viewport_override: Option<(f32, f32)>,
) -> Result<(Vec<u8>, u32, u32), Box<dyn Error>> {
    use lumen_paint::Renderer;

    // BUG-172: each headless render is its own "navigation" — clear the previous
    // render's decoded images (bounds memory in the long-lived `--ipc-server`) and
    // guarantee no stale cross-page reuse. No streaming path here, so this pass
    // just decodes each image once.
    crate::image_cache::IMAGE_CACHE.reset_new();
    // `canPlayType`/MediaCapabilities должны отвечать как в живом окне:
    // контейнерный декодер ставится до создания JS-контекстов этой страницы
    // (set_video_decoder идемпотентен — слот процесс-глобальный).
    #[cfg(all(feature = "v8", not(feature = "ffmpeg-video")))]
    lumen_js::set_video_decoder(std::sync::Arc::new(
        lumen_media_native::NativeVideoDecoder::default(),
    ));
    #[cfg(all(feature = "v8", feature = "ffmpeg-video"))]
    lumen_js::set_video_decoder(std::sync::Arc::new(
        lumen_media_ffmpeg::FfmpegVideoDecoder,
    ));
    // PERF-1: `--trace-nav` records this headless load as a timeline. Each
    // `trace::span` is a no-op unless the tracer is enabled, so instrumenting
    // this shared path costs nothing for `--screenshot`/`--ipc-server`.
    let raw = {
        let _s = lumen_core::trace::span("fetch-document", "net");
        source.load_bytes(event_sink.clone(), None, lumen_core::event::TabId(0), Default::default())?
    };
    let vp = match viewport_override {
        Some((w, h)) => Size::new(w, h),
        None => Size::new(SCREENSHOT_VP_W, SCREENSHOT_MIN_H),
    };
    let mut parsed = parse_and_layout(
        &raw.bytes,
        raw.content_type.as_deref(),
        &raw.base,
        &event_sink,
        vp,
        &mut std::collections::HashSet::new(),
        None, // ls_store
        None, // ss_store: a headless one-shot render is its own browsing context
        None, // idb_backend
        None, // sw_backend
        &NullHyphenationProvider,
        // BUG-428: this slot is the cookie-banner policy, not a JS gate — page
        // scripts DO run here (`parse_and_layout` → `run_scripts_with_dom`); only
        // the live event loop's per-frame pumps (timers/rAF) are absent.
        // PRISM-8: headless renders leave banners as authored.
        lumen_core::CookieBannerMode::Off,
        deterministic::DetConfig { enabled: true, ..Default::default() }, // reproducible pixels across runs/OS
        false, // dark_mode: light
        None,  // cookie_jar
        raw.cross_origin_isolated,
        None,  // sw_worker_store
        None,  // cache_backend
        None,  // push_backend
        lumen_core::ColorSpace::Srgb,
        false, // media_print: screenshot uses screen media
        &raw.csp_header,
        &raw.report_to_endpoints,
        raw.sync_xhr_document_policy,
        raw.sync_xhr_permissions_policy,
        raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(),
        None,
        crate::compat_inject::CompatInject::none(),
    )?;

    // VTT-RENDER-S5 (BUG-1748): cue pages need the store mirror + one timer
    // drain before settle (its relayout is the one this path relies on).
    mirror_tracks_and_settle_cues(&mut parsed, vp);
    load_web_fonts_before_snapshot(&mut parsed, &raw.base, &event_sink, vp);
    settle_after_load(&mut parsed, vp);

    // Программные скроллы контейнеров, запрошенные скриптами страницы
    // (`el.scrollBy()`/`scrollTo()`/`scrollTop = …`): живой цикл применяет их
    // в `about_to_wait` через `set_scroll_position`, headless-путь их никогда
    // не дренировал, и снимок показывал контейнер непрокрученным.
    let mut scrolled = false;
    // Прокрутка страницы (`window.scrollTo`, `documentElement.scrollTop`,
    // `scrollIntoView`): отдельная очередь от контейнерной — последний
    // instant-запрос выигрывает, smooth берёт финальную точку. В полном
    // снимке страницы смещение на пиксели не влияет, но оно решает, какой
    // `::scroll-marker`/anchor `:target-current` (CSS Overflow L5 §3.1.8).
    let mut page_scroll = (0.0f32, 0.0f32);
    if let Some(js) = parsed.js_ctx.as_ref() {
        for (nid, x, y) in js.take_scroll_requests() {
            if lumen_layout::set_scroll_position(
                &mut parsed.layout,
                lumen_dom::NodeId::from_index(nid as usize),
                x,
                y,
            ) {
                scrolled = true;
            }
        }
        for (y, _smooth) in js.take_page_scroll_requests() {
            page_scroll.1 = y;
        }
        if let Some(x) = js.take_page_scroll_x_request() {
            page_scroll.0 = x;
        }
        let _ = js.set_page_scroll_y(page_scroll.1);
        let _ = js.set_page_scroll_x(page_scroll.0);
    }
    // Скролл может перевернуть `::scroll-button():enabled`/`:disabled` и ответы
    // `scroll-state(…)` — живой цикл пересчитывает стили через
    // `restyle_scroll_state_queries` → `relayout()`. Здесь тот же приём: одна
    // раскладка с подсказками смещений и краёв прокрутки, как
    // `relayout_page_keeping_scroll` в живом окне. `:focus` этой раскладкой не
    // сохраняется — `settle_after_load` уже забрал свои focus-запросы; страница
    // с одновременно скролл-зависимыми и focus-стилями редка (WPT reftest).
    // CSS Overflow L5 §3.1.7: `:target-*` на scroll markers зависит от
    // смещений и геометрии — первый layout снимка считался без
    // `ScrollHints`, поэтому при ненулевых relations нужен ещё один проход
    // с подсказками (как `relayout_page_keeping_scroll` в живом окне).
    // Для `scroll-target-group`/`::scroll-marker` это важно и без скролла:
    // начальный `:target-current` тоже должен совпасть с эталоном.
    let marker_sheet =
        lumen_layout::sheet_has_scroll_marker_target_state(&parsed.stylesheet);
    if (scrolled
        && (lumen_layout::sheet_has_scroll_state_queries(&parsed.stylesheet)
            || lumen_layout::sheet_has_scroll_button_state(&parsed.stylesheet)
            || marker_sheet))
        || marker_sheet
    {
        let offsets = lumen_layout::scroll_offsets(&parsed.layout);
        let edges = lumen_layout::scroll_state_edges(&parsed.layout, vp);
        let marker_vp = lumen_layout::MarkerViewport {
            size: (vp.width, vp.height),
            offset: page_scroll,
        };
        if let Ok(doc) = parsed.document.lock() {
            let markers = lumen_layout::scroll_marker_relations(&parsed.layout, &doc, &Default::default(), &Default::default(), Some(marker_vp));
            let anchor_markers = lumen_layout::scroll_anchor_marker_relations(
                &parsed.layout,
                &doc,
                &Default::default(),
                &Default::default(),
                Some(marker_vp),
            );
            // При `scrolled` проход нужен всегда (как раньше); без скролла —
            // только когда relations реально есть: пустые повторную
            // раскладку не оправдывают.
            if scrolled || !markers.is_empty() || !anchor_markers.is_empty() {
            let new_layout = {
                let _hints = lumen_layout::install_scroll_hints(lumen_layout::ScrollHints {
                    offsets: offsets.clone(),
                    page: page_scroll,
                    edges,
                    markers,
                    anchor_markers,
                });
                let mut l = lumen_layout::layout_measured_hyp(
                    &doc,
                    &parsed.stylesheet,
                    vp,
                    &parsed.measurer,
                    &NullHyphenationProvider,
                    false,
                );
                lumen_layout::restore_scroll_positions(&mut l, &offsets);
                l
            };
            drop(doc);
            parsed.layout = new_layout;
            }
        }
    }

    // Полная высота страницы (контент может быть длиннее экрана), с потолком.
    let content_h = parsed
        .layout
        .rect
        .height
        .clamp(vp.height, SCREENSHOT_MAX_H);
    let width = vp.width as u32;
    let height = content_h.ceil() as u32;

    // BUG-428: Canvas 2D pixels live in per-node CPU buffers inside the JS runtime
    // and only reach paint through a drain (`flush_canvas_updates` → an image
    // registered under `canvas:{nid}`). The live event loop does that drain every
    // frame; this headless path never did, so `DrawImage { src: "canvas:{nid}" }`
    // always resolved to an unregistered key and painted transparent. Drain once —
    // the page scripts have already run inside `parse_and_layout` — and append the
    // bitmaps to the image set handed to the CPU rasterizer.
    let mut images = parsed.images;
    images.extend(canvas_updates_as_images(
        parsed
            .js_ctx
            .as_ref()
            .map(|js| js.flush_canvas_updates())
            .unwrap_or_default(),
    ));
    // Houdini Paint API: `background-image: paint()` bitmaps are drawn by the paint
    // worklet on request, so the one-shot path asks once, after the scripts (and the
    // `reftest-wait` settle) have registered their classes.
    #[cfg(feature = "v8")]
    if let Some(js) = parsed.js_ctx.as_deref() {
        images.extend(crate::paint_worklet_host::paint_worklet_images(js, &parsed.layout, 1.0));
    }

    let (png, width, height) = {
        let _s = lumen_core::trace::span("paint", "paint");
        // `::selection` of a selection a page script made (`getSelection().addRange`).
        let custom = crate::display_list_metrics::custom_highlights(parsed.js_ctx.as_deref());
        let highlights = {
            let doc = parsed.document.lock().unwrap_or_else(|e| e.into_inner());
            crate::display_list_metrics::page_highlights(&parsed.layout, &doc, &parsed.stylesheet, vp, false, &parsed.measurer, &custom)
        };
        let mut dl = crate::display_list_metrics::paint_ordered_in_highlighted(&parsed.layout, vp, highlights);
        // BUG-480 срез 15: содержимое под-документов фреймов — и здесь. Живой
        // путь вклеивает его в `Lumen::set_display_list` (срез 14), а `--dump-
        // display-list` — у себя; снимок собирает список сам и до этого среза
        // рисовал на месте фрейма серую заглушку.
        crate::frames::splice_frame_content(&mut dl, &parsed.frames);
        // FONTLOAD-18 (BUG-467): this is the actual path `run_smoke.py`/
        // `--screenshot`/the IPC `Screenshot` command measure (all three route
        // through `render_source_to_png` — see `automation_server.rs`), so
        // it's the one CPU-rasterizer entry point where a page's parsed
        // `@font-face` faces (`parsed.font_registry`, built by
        // `load_font_faces` a few lines above) need to actually reach glyph
        // resolution instead of being silently dropped at this boundary.
        let image = Renderer::render_to_image_cpu_with_fonts(
            width, height, &dl, &images, 0.0, 0.0,
            Some(parsed.font_registry.as_ref() as &dyn lumen_core::FontProvider),
            // BUG-1106: the canvas clear the live window gets via `set_canvas_background`.
            lumen_layout::canvas_background_color(&parsed.layout),
        )?;
        let png = lumen_image::encode_png_rgba8(&image)?;
        (png, width, height)
    };
    // Pixels are ready — mark the moment the page is first fully rendered.
    lumen_core::trace::instant("first-paint", "paint");
    Ok((png, width, height))
}

/// BUG-1273: снимок делается «после `document.fonts.ready`» (так его берёт
/// reftest-исполнитель WPT), а у однократного headless-пути нет цикла событий,
/// куда приходит `LoadEvent::FontLoaded`. Поэтому `url()`-источники `@font-face`,
/// которые `parse_and_layout` оставил в `pending_web_fonts`, грузятся здесь
/// блокирующим fetch, регистрируются в реестре рендера и измерителе, и layout
/// пересчитывается до снимка. Без веб-шрифтов функция ничего не делает.
fn load_web_fonts_before_snapshot(
    parsed: &mut crate::page_pipeline::ParsedPage,
    base: &crate::ResourceBase,
    sink: &Arc<dyn EventSink>,
    vp: Size,
) {
    if parsed.pending_web_fonts.is_empty() {
        return;
    }
    let pending = std::mem::take(&mut parsed.pending_web_fonts);
    let (csp_gate, referrer_policy) = {
        let Ok(doc) = parsed.document.lock() else { return };
        let root = doc.root();
        (
            crate::csp_enforce::document_csp_policy(&doc, root),
            crate::resource_base::document_referrer_policy(&doc),
        )
    };
    let self_origin = base.origin();
    let _s = lumen_core::trace::span("web-fonts", "font");
    let (loaded, _blocked) = crate::frames::fetch_web_fonts_blocking(
        pending, base, sink, None, csp_gate.as_ref(), self_origin.as_ref(), referrer_policy,
        // Без отбора по `unicode-range`: снимок идёт до `load`/rAF (`settle_after_load`),
        // скрипт может добавить текст из отложенного поднабора, а догрузки здесь нет.
        None,
    );
    if loaded.is_empty() {
        return;
    }
    for (wf, variation_settings) in loaded {
        parsed.font_registry.register_from_bytes(
            &wf.family, wf.weight, wf.style, &wf.unicode_range, wf.bytes.clone(),
            wf.ascent_override, wf.descent_override, wf.size_adjust, wf.line_gap_override,
            variation_settings,
        );
        parsed.measurer.register_family_with_overrides(
            &wf.family, wf.bytes, wf.unicode_range, wf.ascent_override, wf.descent_override,
            wf.size_adjust, wf.line_gap_override,
        );
    }
    let layout = {
        let Ok(doc) = parsed.document.lock() else { return };
        lumen_layout::layout_measured_hyp(
            &doc, &parsed.stylesheet, vp, &parsed.measurer, &NullHyphenationProvider, false,
        )
    };
    parsed.layout = layout;
}

/// Максимум кадров `requestAnimationFrame`, которые снимок прокручивает после `load`.
/// Двойной rAF (`rAF(() => rAF(() => …))`) — обычный приём «дождаться отрисовки» в
/// reftest-ах; цепочка длиннее пары кадров снимку не нужна.
const SCREENSHOT_RAF_TURNS: usize = 4;

/// Довести страницу до состояния «после `load` и первых кадров» перед снимком.
///
/// `parse_and_layout` отдаёт документ сразу после inline-скриптов и
/// `DOMContentLoaded`: обработчики `window.onload`/`<body onload>` и колбэки
/// `requestAnimationFrame` (живой цикл крутит их сам) в headless-пути не
/// исполнялись, поэтому страницы, меняющие DOM в `load`/двойном rAF
/// (`css-gaps/*repaint-on-*`, `gap-decorations-003/004`), снимались «до» правки.
/// Здесь один раз шлётся `load`, затем до [`SCREENSHOT_RAF_TURNS`] кадров rAF, пока
/// очередь не опустеет; если скрипты тронули DOM — layout пересчитывается тем же
/// измерителем (страницы без изменений остаются побайтово прежними).
#[cfg(feature = "v8")]
pub(crate) fn settle_after_load(parsed: &mut crate::page_pipeline::ParsedPage, vp: Size) {
    let Some(js) = parsed.js_ctx.clone() else { return };
    js.notify_window_loaded();
    let mut ts = 0.0_f64;
    for _ in 0..SCREENSHOT_RAF_TURNS {
        if !js.has_raf_pending() {
            break;
        }
        ts += 16.0;
        js.run_animation_frame(ts);
    }
    settle_reftest_wait(js.as_ref(), ts);
    // BUG-1451: `el.focus()` из скрипта страницы ставит запрос в очередь, который живой цикл
    // дренирует в `about_to_wait` и кладёт в `focused_node` (он питает `:focus`/`:focus-within`
    // при каждом layout). Однократный headless-путь этого не делал, и стиль `:focus` в снимке
    // не применялся. Последний запрос — фокус на момент снимка.
    let focused = js
        .take_focus_requests()
        .into_iter()
        .last()
        .flatten()
        .map(|n| lumen_dom::NodeId::from_index(n as usize));
    let dom_dirty = js.take_dom_dirty();
    if !dom_dirty && focused.is_none() {
        return;
    }
    // BUG-1554: a sheet the page enabled, disabled or finished loading after `load`
    // (`link.disabled = false` in `window.onload`) reaches the cascade only through the CSSOM
    // patch; the live window applies it in `refresh_dynamic_css`, this one-shot path never did.
    if let Some(patched) = js.cascade_feed().and_then(|feed| feed.patch_cascade(&parsed.stylesheet)) {
        parsed.stylesheet = patched;
    }
    let layout = {
        let Ok(doc) = parsed.document.lock() else { return };
        lumen_layout::set_interactive_state(None, focused, None);
        let layout = lumen_layout::layout_measured_hyp(
            &doc, &parsed.stylesheet, vp, &parsed.measurer, &NullHyphenationProvider, false,
        );
        lumen_layout::clear_interactive_state();
        layout
    };
    parsed.layout = layout;
}

/// Потолок ожидания снятия `class=reftest-wait` с `<html>`, секунды. Меньше, чем таймаут
/// reftest-теста WPT (10 с), чтобы медленный тест давал снимок, а не `TIMEOUT` исполнителя.
#[cfg(feature = "v8")]
const REFTEST_WAIT_BUDGET_S: u64 = 5;

/// Потолок виртуального времени ожидания `reftest-wait`, мс (десять секунд — таймаут
/// reftest-теста WPT): бесконечный `setInterval` при неснятом классе не должен
/// молотить все [`REFTEST_WAIT_BUDGET_S`] секунд реального времени.
#[cfg(feature = "v8")]
const REFTEST_WAIT_VIRTUAL_MS: f64 = 10_000.0;

/// Шаг ожидания между проходами очереди таймеров / rAF, пока `reftest-wait` на месте.
#[cfg(feature = "v8")]
const REFTEST_WAIT_STEP_MS: u64 = 2;

/// WPT-RUN-15: `<html class="reftest-wait">` — страница сама скажет, когда готова
/// (снимет класс из `rAF`/`setTimeout`/`load`/`TestRendered`), и снимок до этого
/// момента бессмысленен. Однократный headless-путь не крутит цикл событий, поэтому
/// ожидание повторяет `test-wait.js` из wptrunner: сразу шлётся `TestRendered`
/// (`bubbles`, один раз — как после первой пары rAF у `screenshot_if_ready`), затем
/// по очереди прогоняются просроченные таймеры и кадры rAF, пока класс не снят или не
/// вышел [`REFTEST_WAIT_BUDGET_S`] (тогда снимок берётся как есть, как и раньше).
#[cfg(feature = "v8")]
fn settle_reftest_wait(js: &dyn crate::persistent_js::PersistentJs, mut ts: f64) {
    const HAS_WAIT: &str = "(function(){var r=document.documentElement;        return !!r&&r.classList.contains('reftest-wait');})()";
    let has_wait = || matches!(js.eval_js_value(HAS_WAIT).as_deref(), Ok("true"));
    if !has_wait() {
        return;
    }
    js.eval_js(
        "document.documentElement.dispatchEvent(new Event('TestRendered',{bubbles:true}));",
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(REFTEST_WAIT_BUDGET_S);
    // Часы детерминированного режима стоят на 0 — ждать таймер в реальности нельзя
    // (он не наступит никогда), поэтому прыгаем по виртуальному времени к ближайшему
    // событию: следующему кадру rAF (каждые 16 мс) или дедлайну таймера. Часы реальные —
    // крутим цикл с короткими паузами.
    let virtual_time = js.advance_deterministic_clock(0.0);
    let (mut now, mut next_frame) = (0.0_f64, 16.0_f64);
    while has_wait() && std::time::Instant::now() < deadline && now <= REFTEST_WAIT_VIRTUAL_MS {
        js.tick_timers();
        let raf = js.has_raf_pending();
        let wake = js.take_timer_wakeup();
        if virtual_time {
            let target = match (raf, wake) {
                (true, Some(w)) => Some(next_frame.min(w)),
                (true, None) => Some(next_frame),
                (false, w) => w,
            };
            let Some(t) = target else {
                // Ни кадров, ни таймеров: ждать можно только ответа сети — тик опроса.
                std::thread::sleep(std::time::Duration::from_millis(REFTEST_WAIT_STEP_MS));
                continue;
            };
            now = now.max(t);
            js.advance_deterministic_clock(now);
            if raf && now >= next_frame {
                ts += 16.0;
                js.run_animation_frame(ts);
                next_frame = now + 16.0;
            }
        } else {
            if raf {
                ts += 16.0;
                js.run_animation_frame(ts);
            }
            std::thread::sleep(std::time::Duration::from_millis(REFTEST_WAIT_STEP_MS));
        }
    }
}

#[cfg(not(feature = "v8"))]
pub(crate) fn settle_after_load(_parsed: &mut crate::page_pipeline::ParsedPage, _vp: Size) {}

/// VTT-RENDER-S5 (BUG-1748): the one-shot snapshot path never ran the live
/// loop's per-frame pumps, so the cue render bridge — the shim's initial
/// `checkCueChanges` timer and its coalesced `setTimeout(…, 0)` render — never
/// fired here and cue pages painted empty in `--screenshot`/`--dump-*`. For a
/// page that carries `<track>`s: install the process-global text-track store
/// if the live window hasn't, mirror this page's `page_tracks` into it, drain
/// due timers once (`_lumen_tick_timers`) and re-layout when the bridge marked
/// the document dirty. Pages without tracks return before any of that — their
/// dumps stay byte for byte what they were.
fn mirror_tracks_and_settle_cues(parsed: &mut crate::page_pipeline::ParsedPage, vp: Size) {
    if parsed.page_tracks.tracks_by_video.is_empty() {
        return;
    }
    let store = match lumen_js::get_text_track_store() {
        Some(s) => s,
        None => {
            let s = std::sync::Arc::new(lumen_js::TextTrackStore::default());
            lumen_js::set_text_track_store(std::sync::Arc::clone(&s));
            s
        }
    };
    crate::video_tick::mirror_tracks_into(&store, &parsed.page_tracks.tracks_by_video);
    let Some(js) = parsed.js_ctx.clone() else { return };
    // Дренаж таймеров в несколько оборотов: цепочка рендера cue асинхронная —
    // `startTrackLoad` фетчит файл через setTimeout(…, 0), его промис доезжает
    // на следующем тике (`_lumen_fetch_pump` качается тем же
    // `_lumen_tick_timers`), `finishTrackLoad` ставит коалесцированный
    // `renderCues` ещё одним setTimeout. Небольшой потолок; на странице без
    // ответов цепочка просто иссякает.
    for _ in 0..8 {
        js.eval_js("if (typeof _lumen_tick_timers === 'function') _lumen_tick_timers();");
    }
    if js.take_dom_dirty() {
        let layout = {
            let Ok(doc) = parsed.document.lock() else { return };
            lumen_layout::layout_measured_hyp(
                &doc,
                &parsed.stylesheet,
                vp,
                &parsed.measurer,
                &NullHyphenationProvider,
                false,
            )
        };
        parsed.layout = layout;
    }
}

/// Convert a `PersistentJs::flush_canvas_updates` drain into renderer image
/// entries keyed exactly the way the display list refers to them.
///
/// Each drained tuple is `(node_index, width, height, rgba)`; the key is
/// `canvas:{node_index}` — the same string `display_list.rs` puts into
/// `DisplayCommand::DrawImage.src` for a `<canvas>` box. Both consumers of the
/// drain go through here (the live event loop registers the entries with the
/// renderer, the headless CPU path appends them to its image set), so the key
/// format has a single definition on the shell side (BUG-428).
pub(crate) fn canvas_updates_as_images(
    updates: Vec<(u32, u32, u32, Vec<u8>)>,
) -> Vec<(String, Arc<lumen_image::Image>)> {
    updates
        .into_iter()
        .map(|(nid, width, height, rgba)| {
            let image = lumen_image::Image {
                width,
                height,
                format: lumen_image::PixelFormat::Rgba8,
                data: rgba,
                icc_profile: None,
                vector_source: None,
            };
            (format!("canvas:{nid}"), Arc::new(image))
        })
        .collect()
}

pub(crate) fn do_print_to_pdf(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
) -> Result<usize, Box<dyn Error>> {
    use lumen_layout::{paginate, PaginationContext};
    use lumen_paint::{build_print_display_list, split_at_page_breaks, Renderer};

    let raw = source.load_bytes(event_sink.clone(), None, lumen_core::event::TabId(0), Default::default())?;
    let vp = Size::new(PDF_PAGE_W as f32, PDF_PAGE_H as f32);
    let mut parsed = parse_and_layout(
        &raw.bytes,
        raw.content_type.as_deref(),
        &raw.base,
        &event_sink,
        vp,
        &mut std::collections::HashSet::new(),
        None, // ls_store
        None, // ss_store: a headless one-shot render is its own browsing context
        None, // idb_backend
        None, // sw_backend
        &NullHyphenationProvider,
        lumen_core::CookieBannerMode::Off, // PRISM-8: headless PDF — banners as authored
        deterministic::DetConfig::default(), // deterministic: not needed for PDF rendering
        false, // dark_mode: light mode for PDF output
        None,  // cookie_jar: not available in standalone PDF mode
        raw.cross_origin_isolated,
        None,  // sw_worker_store: not needed in headless PDF mode
        None,  // cache_backend: not needed in headless PDF mode
        None,  // push_backend: not needed in headless PDF mode
        lumen_core::ColorSpace::Srgb,
        true,  // media_print: apply @media print for PDF output (BUG-270)
        &raw.csp_header,
        &raw.report_to_endpoints,
        raw.sync_xhr_document_policy,
        raw.sync_xhr_permissions_policy,
        raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(),
        None,
        crate::compat_inject::CompatInject::none(),
    )?;
    // VTT-RENDER-S5 (BUG-1748): mirror tracks + timer drain for cue pages.
    mirror_tracks_and_settle_cues(&mut parsed, vp);

    let ctx = PaginationContext {
        page_width: PDF_PAGE_W as f32,
        page_height: PDF_PAGE_H as f32,
        margin_top: 48.0,
        margin_bottom: 48.0,
        margin_left: 48.0,
        margin_right: 48.0,
    };
    let mut pages = paginate(&parsed.layout, &ctx);
    let page_count_total = pages.len() as u32;
    // Attach @page margin-box data: page N of M at bottom-center.
    attach_page_boxes(&mut pages, page_count_total, &ctx);
    let cmds = build_print_display_list(&pages);
    let split_pages = split_at_page_breaks(cmds);

    let images = Renderer::render_print_pages(
        INTER_FONT.to_vec(),
        &split_pages,
        PDF_PAGE_W,
        PDF_PAGE_H,
        ColorSpace::Srgb,
    )?;

    let page_count = images.len();
    let pdf_bytes = encode_images_as_pdf(&images, PDF_PAGE_W, PDF_PAGE_H);
    std::fs::write(output, &pdf_bytes)?;
    Ok(page_count)
}

/// Per-job settings for [`do_print_to_pdf_with_opts`] (E-1, `landscape`
/// added BUG-420) — grouped into a struct
/// to keep the function under clippy's `too_many_arguments` threshold.
pub(crate) struct PrintOptions {
    /// Top + bottom margin, in CSS px.
    pub(crate) margin_tb: f32,
    /// Left + right margin, in CSS px.
    pub(crate) margin_lr: f32,
    /// Content zoom, in percent (50–200).
    pub(crate) scale: i32,
    /// `false` strips CSS background fills/images/gradients before rasterising.
    pub(crate) print_backgrounds: bool,
    /// `true` swaps the output page's raster width/height. Independent of
    /// `scale`, which still zooms content within the (possibly swapped) page.
    pub(crate) landscape: bool,
}

/// Print with custom margin values (in CSS px) from the print dialog (E-1).
pub(crate) fn do_print_to_pdf_with_opts(
    source: &PageSource,
    output: &std::path::Path,
    event_sink: Arc<dyn EventSink>,
    opts: PrintOptions,
) -> Result<usize, Box<dyn Error>> {
    use lumen_layout::{paginate, PaginationContext};
    use lumen_paint::{
        apply_print_color_adjust, build_print_display_list, split_at_page_breaks, Renderer,
    };
    let PrintOptions { margin_tb, margin_lr, scale, print_backgrounds, landscape } = opts;

    let raw = source.load_bytes(event_sink.clone(), None, lumen_core::event::TabId(0), Default::default())?;
    let (page_w, page_h) = if landscape { (PDF_PAGE_H, PDF_PAGE_W) } else { (PDF_PAGE_W, PDF_PAGE_H) };
    // Apply scale to viewport (W-2b): 50–200% zoom
    let scale_factor = scale as f32 / 100.0;
    let scaled_w = (page_w as f32 * scale_factor).ceil();
    let scaled_h = (page_h as f32 * scale_factor).ceil();
    let vp = Size::new(scaled_w, scaled_h);
    let mut parsed = parse_and_layout(
        &raw.bytes,
        raw.content_type.as_deref(),
        &raw.base,
        &event_sink,
        vp,
        &mut std::collections::HashSet::new(),
        None, // ls_store
        None, // ss_store: a headless one-shot render is its own browsing context
        None, // idb_backend
        None, // sw_backend
        &NullHyphenationProvider,
        lumen_core::CookieBannerMode::Off, // PRISM-8: leave banners as authored
        deterministic::DetConfig::default(), // deterministic: not needed for PDF rendering
        false, // dark_mode
        None,
        raw.cross_origin_isolated,
        None, // sw_worker_store: not needed in headless print mode
        None, // cache_backend: not needed in headless print mode
        None, // push_backend: not needed in headless print mode
        lumen_core::ColorSpace::Srgb,
        true, // media_print: apply @media print for PDF output (BUG-270)
        &raw.csp_header,
        &raw.report_to_endpoints,
        raw.sync_xhr_document_policy,
        raw.sync_xhr_permissions_policy,
        raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(),
        None,
        crate::compat_inject::CompatInject::none(),
    )?;
    // VTT-RENDER-S5 (BUG-1748): mirror tracks + timer drain for cue pages.
    mirror_tracks_and_settle_cues(&mut parsed, vp);

    let ctx = PaginationContext {
        page_width: scaled_w,
        page_height: scaled_h,
        margin_top: margin_tb,
        margin_bottom: margin_tb,
        margin_left: margin_lr,
        margin_right: margin_lr,
    };
    let mut pages = paginate(&parsed.layout, &ctx);
    let page_count_total = pages.len() as u32;
    attach_page_boxes(&mut pages, page_count_total, &ctx);
    // CC-8: drop CSS background graphics when the dialog toggle is off —
    // except for boxes that opt in with `print-color-adjust: exact`.
    apply_print_color_adjust(&mut pages, print_backgrounds);
    let cmds = build_print_display_list(&pages);
    let split_pages = split_at_page_breaks(cmds);

    let images = Renderer::render_print_pages(
        INTER_FONT.to_vec(),
        &split_pages,
        page_w,
        page_h,
        ColorSpace::Srgb,
    )?;

    let page_count = images.len();
    let pdf_bytes = encode_images_as_pdf(&images, page_w, page_h);
    std::fs::write(output, &pdf_bytes)?;
    Ok(page_count)
}

/// Default PDF output path when the caller has no explicit path (JS
/// `window.print()` with no `outputPath`, or the engine chrome's "Печать"
/// button, BUG-420): `document.pdf` in the
/// current directory, or `document_<unix-seconds>.pdf` if that already
/// exists — avoids silently clobbering a previous export.
pub(crate) fn default_pdf_output_path() -> std::path::PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut path = std::env::current_dir().unwrap_or_default();
    path.push("document.pdf");
    if path.exists() {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        path.set_file_name(format!("document_{}.pdf", ts));
    }
    path
}

/// Attaches `PageBox` data to each page with default @page content: page N of M at bottom-center.
///
/// Uses a fixed-width measurer (8 px/char at any font size) for margin-box text layout,
/// matching the Phase 0 text-measurement approach used in layout tests. Shell has no
/// access to a real `TextMeasurer` outside the full layout pipeline, and margin-box
/// text is short (page numbers) so the approximation is acceptable.
pub(crate) fn attach_page_boxes(
    pages: &mut [lumen_layout::pagination::Page],
    total: u32,
    ctx: &lumen_layout::PaginationContext,
) {
    use lumen_layout::{MarginBoxPosition, PageBox, PageProperties, TextMeasurer};

    /// Fixed 8 px per character at any size — matches the Phase 0 layout test measurer.
    struct Fixed8;
    impl TextMeasurer for Fixed8 {
        fn char_width(&self, _: char, _: f32) -> f32 { 8.0 }
    
    /// FONTLOAD-14 (BUG-467, lumen-layout): `line-height: normal` now
    /// resolves from real font metrics (ascent + descent + lineGap) instead
    /// of a flat `1.2`. This measurer only fixes glyph width — restore the
    /// pre-FONTLOAD-14 total (`1.2×size`) explicitly, since ascent(0.8)+
    /// descent(0.2) defaults alone sum to `1.0×size` and would silently
    /// change every hand-computed expectation below.
    fn line_gap_px(&self, font_size_px: f32) -> f32 {
        font_size_px * 0.2
    }
}

    let props = PageProperties {
        width: ctx.page_width,
        height: ctx.page_height,
        orientation: if ctx.page_width > ctx.page_height { "landscape".to_string() } else { "portrait".to_string() },
        margin_top: ctx.margin_top,
        margin_bottom: ctx.margin_bottom,
        margin_left: ctx.margin_left,
        margin_right: ctx.margin_right,
    };

    for page in pages.iter_mut() {
        let mut page_box = PageBox::new(page.number, props.clone());
        page_box.layout_margin_boxes();

        let label = format!("{} / {}", page.number + 1, total);
        let font_size = 10.0_f32;
        let line_height = font_size * 1.5;
        if let Some(mb) = page_box.margin_boxes.get_mut(&MarginBoxPosition::BottomCenter) {
            mb.content = Some(label.clone());
            mb.layout_text(&label, font_size, line_height, &Fixed8);
        }

        page.page_box = Some(page_box);
    }
}

/// Кодирует набор растровых изображений в PDF-файл (по одному на страницу).
///
/// Размер страницы задаётся `page_w × page_h` в PDF-единицах (1 unit = 1 px @ 96 DPI).
/// Изображения встраиваются как DeviceRGB XObject без сжатия.
pub(crate) fn encode_images_as_pdf(images: &[lumen_image::Image], page_w: u32, page_h: u32) -> Vec<u8> {
    use pdf_writer::{Content, Name, Pdf, Rect, Ref};

    if images.is_empty() {
        return Pdf::new().finish();
    }

    let n = images.len() as i32;
    let mut pdf = Pdf::new();

    // Распределяем PDF-объект IDs:
    //   1            = catalog
    //   2            = page tree
    //   3 .. 3+n-1   = страницы
    //   3+n .. 3+2n-1 = потоки содержимого
    //   3+2n .. 3+3n-1 = image XObjects
    let catalog_id = Ref::new(1);
    let page_tree_id = Ref::new(2);
    let page_ids: Vec<Ref> = (0..n).map(|i| Ref::new(3 + i)).collect();
    let content_ids: Vec<Ref> = (0..n).map(|i| Ref::new(3 + n + i)).collect();
    let image_ids: Vec<Ref> = (0..n).map(|i| Ref::new(3 + 2 * n + i)).collect();

    pdf.catalog(catalog_id).pages(page_tree_id);
    pdf.pages(page_tree_id)
        .kids(page_ids.iter().copied())
        .count(n);

    let media = Rect::new(0.0, 0.0, page_w as f32, page_h as f32);

    for (i, image) in images.iter().enumerate() {
        let idx = i as i32;
        let img_name = format!("Im{idx}");
        let img_w = image.width;
        let img_h = image.height;

        // Страница
        {
            let mut page = pdf.page(page_ids[i]);
            page.media_box(media);
            page.parent(page_tree_id);
            page.contents(content_ids[i]);
            page.resources()
                .x_objects()
                .pair(Name(img_name.as_bytes()), image_ids[i]);
        }

        // Поток содержимого: cm-матрица + Do оператор.
        // Матрица [w 0 0 -h 0 h] размещает изображение на всю страницу
        // и переворачивает по Y (PDF: начало координат внизу слева).
        let content_bytes = {
            let mut c = Content::new();
            c.save_state();
            c.transform([img_w as f32, 0.0, 0.0, -(img_h as f32), 0.0, img_h as f32]);
            c.x_object(Name(img_name.as_bytes()));
            c.restore_state();
            c.finish()
        };
        pdf.stream(content_ids[i], &content_bytes);

        // Image XObject: DeviceRGB без альфа-канала
        let rgba = image.to_rgba8();
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut xobj = pdf.image_xobject(image_ids[i], &rgb);
        xobj.width(img_w as i32);
        xobj.height(img_h as i32);
        xobj.color_space().device_rgb();
        xobj.bits_per_component(8);
    }

    pdf.finish()
}

/// Viewport для `--dump-layout`/`--dump-display-list`.
///
/// По умолчанию 1024×720 — тот же размер, что у `--screenshot` и графических
/// тестов, поэтому дампы сопоставимы со снимками. `--viewport WxH` его
/// переопределяет: без этого дефекты раскладки, зависящие от ширины окна
/// (BUG-424 — правый кластер тулбара на 1920), нельзя ни воспроизвести
/// headless, ни закрыть тестом.
pub(crate) fn dump_viewport(viewport_override: Option<(f32, f32)>) -> Size {
    match viewport_override {
        Some((w, h)) => Size::new(w, h),
        None => Size::new(1024.0, 720.0),
    }
}

pub(crate) fn run_dump(
    source: &PageSource,
    kind: DumpKind,
    event_sink: Arc<dyn EventSink>,
    viewport_override: Option<(f32, f32)>,
) -> Result<(), Box<dyn Error>> {
    let cookie_jar = Arc::new(lumen_storage::CookieJar::open_in_memory()?);
    let raw = source.load_bytes(event_sink.clone(), Some(cookie_jar), lumen_core::event::TabId(0), Default::default())?;
    let dump_vp = dump_viewport(viewport_override);
    match kind {
        DumpKind::Source => {
            let encoding = lumen_encoding::detect(&raw.bytes, raw.content_type.as_deref());
            let decoded = lumen_encoding::decode(encoding, &raw.bytes);
            eprintln!("Кодировка: {}", encoding.name());
            print!("{decoded}");
            Ok(())
        }
        DumpKind::Layout => {
            let vp = dump_vp;
            let mut parsed = parse_and_layout(&raw.bytes, raw.content_type.as_deref(), &raw.base, &event_sink, vp, &mut std::collections::HashSet::new(), None, None, None, None, &NullHyphenationProvider, lumen_core::CookieBannerMode::Off, deterministic::DetConfig::default(), false, None, false, None, None, None, lumen_core::ColorSpace::Srgb, false, &raw.csp_header, &raw.report_to_endpoints, raw.sync_xhr_document_policy, raw.sync_xhr_permissions_policy, raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(), None, crate::compat_inject::CompatInject::none())?;
            // VTT-RENDER-S5 (BUG-1748): mirror tracks + timer drain for cue pages.
            mirror_tracks_and_settle_cues(&mut parsed, vp);
            print!("{}", lumen_layout::serialize_layout_tree(&parsed.layout));
            Ok(())
        }
        DumpKind::DisplayList => {
            let vp = dump_vp;
            let mut parsed = parse_and_layout(&raw.bytes, raw.content_type.as_deref(), &raw.base, &event_sink, vp, &mut std::collections::HashSet::new(), None, None, None, None, &NullHyphenationProvider, lumen_core::CookieBannerMode::Off, deterministic::DetConfig::default(), false, None, false, None, None, None, lumen_core::ColorSpace::Srgb, false, &raw.csp_header, &raw.report_to_endpoints, raw.sync_xhr_document_policy, raw.sync_xhr_permissions_policy, raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(), None, crate::compat_inject::CompatInject::none())?;
            // VTT-RENDER-S5 (BUG-1748): mirror tracks + timer drain for cue pages.
            mirror_tracks_and_settle_cues(&mut parsed, vp);
            let custom = crate::display_list_metrics::custom_highlights(parsed.js_ctx.as_deref());
            let highlights = {
                let doc = parsed.document.lock().unwrap_or_else(|e| e.into_inner());
                crate::display_list_metrics::page_highlights(&parsed.layout, &doc, &parsed.stylesheet, vp, false, &parsed.measurer, &custom)
            };
            let mut dl = crate::display_list_metrics::paint_ordered_in_highlighted(&parsed.layout, vp, highlights);
            // BUG-480 срез 14: дамп обязан показывать то же, что попадёт на
            // экран, — окно вклеивает содержимое под-документов в список
            // страницы (`Lumen::set_display_list`), и без этой строки дамп
            // остался бы единственным местом, где `<iframe>` — серая заглушка.
            // Это же и единственный headless-способ проверить сам срез.
            crate::frames::splice_frame_content(&mut dl, &parsed.frames);
            print!("{}", lumen_paint::serialize_display_list(&dl));
            Ok(())
        }
    }
}
