//! Конвейер страницы: пригодность к bfcache, разрешение JS-навигации,
//! вьюпорт контента, размеры картинок, маршрутизация в движковый поток,
//! полноэкранный опрос и состояние `content-visibility`.

use super::*;
use crate::layout_shift::compute_layout_shift_score;

// ── Ph3 P3-bfcache: Cache-Control: no-store eligibility filter ──────────

#[test]
fn cache_control_no_store_detects_directive() {
    let headers = vec![("Cache-Control".to_owned(), "no-store".to_owned())];
    assert!(cache_control_no_store(&headers));
}

#[test]
fn cache_control_no_store_case_insensitive_header_name() {
    let headers = vec![("cache-control".to_owned(), "no-store, max-age=0".to_owned())];
    assert!(cache_control_no_store(&headers));
}

#[test]
fn cache_control_no_store_false_when_absent() {
    let headers = vec![("Cache-Control".to_owned(), "max-age=3600, public".to_owned())];
    assert!(!cache_control_no_store(&headers));
}

#[test]
fn cache_control_no_store_false_when_header_missing() {
    let headers = vec![("Content-Type".to_owned(), "text/html".to_owned())];
    assert!(!cache_control_no_store(&headers));
}

// ── BUG-293: JS-navigation URL resolution (window.open / location.href) ──

#[test]
fn resolve_js_nav_file_from_local_page_loads_from_disk() {
    // file→file: a local page opening a local file resolves to PageSource::File.
    let opener = PageSource::File(PathBuf::from("/home/x/index.html"));
    let src = resolve_js_navigation("file:///home/x/page.html", &opener)
        .expect("file→file must be allowed");
    match src {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("/home/x/page.html")),
        other => panic!("expected PageSource::File, got {other:?}"),
    }
}

#[test]
fn resolve_js_nav_file_strips_windows_drive_slash() {
    // file:///D:/… → D:/… (leading slash before the drive letter dropped).
    let opener = PageSource::File(PathBuf::from("D:/proj/index.html"));
    let src = resolve_js_navigation("file:///D:/proj/page.html", &opener)
        .expect("file→file must be allowed");
    match src {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("D:/proj/page.html")),
        other => panic!("expected PageSource::File, got {other:?}"),
    }
}

#[test]
fn resolve_js_nav_web_to_file_is_blocked() {
    // web→file: an http(s) page must not open a local file:// resource.
    let opener = PageSource::url("https://example.com/");
    let err = resolve_js_navigation("file:///etc/passwd", &opener)
        .expect_err("web→file must be blocked");
    assert!(err.contains("политикой безопасности"), "reason: {err}");
}

#[test]
fn resolve_js_nav_http_url_untouched() {
    // Non-file URLs keep the existing PageSource::Url path regardless of opener.
    let opener = PageSource::url("https://example.com/");
    let src = resolve_js_navigation("https://example.org/next", &opener)
        .expect("http navigation stays on the network path");
    match src {
        PageSource::Url { url, .. } => assert_eq!(url, "https://example.org/next"),
        other => panic!("expected PageSource::Url, got {other:?}"),
    }
}

#[test]
fn resolve_js_nav_file_from_about_blank_allowed() {
    // A non-web opener (about:blank / Empty) may open a file:// resource.
    let src = resolve_js_navigation("file:///home/x/page.html", &PageSource::AboutBlank)
        .expect("non-web opener → file is allowed");
    assert!(matches!(src, PageSource::File(_)));
}

// ── RP-2: live layout viewport tracks window size, minus chrome ─────────

#[test]
fn content_layout_viewport_subtracts_tab_strip() {
    // Interactive window at 1280×800 → page content area excludes the tab
    // strip + toolbar (toolbar::CHROME_H) but keeps the full width.
    let (w, h) = content_layout_viewport(Size::new(1280.0, 800.0), true, false);
    assert!((w - 1280.0).abs() < 1e-3);
    assert!((h - (800.0 - toolbar::CHROME_H)).abs() < 1e-3);
}

#[test]
fn content_layout_viewport_tracks_resized_window() {
    // After a resize the surface (= r.viewport_size()) follows inner_size;
    // the content height follows it too (no hardcoded 720).
    let (w, h) = content_layout_viewport(Size::new(640.0, 480.0), true, false);
    assert!((w - 640.0).abs() < 1e-3);
    assert!((h - (480.0 - toolbar::CHROME_H)).abs() < 1e-3);
}

#[test]
fn content_layout_viewport_default_window_yields_720() {
    // The interactive window opens at 1024 × (720 + toolbar::CHROME_H) so the
    // page gets exactly 720 CSS px, as graphic tests expect.
    let surface = Size::new(1024.0, 720.0 + toolbar::CHROME_H);
    let (w, h) = content_layout_viewport(surface, true, false);
    assert!((w - 1024.0).abs() < 1e-3);
    assert!((h - 720.0).abs() < 1e-3);
}

#[test]
fn content_layout_viewport_subtracts_workspace_switcher() {
    // With the workspace switcher visible the page loses both bars.
    let surface = Size::new(1024.0, 800.0);
    let (_w, h) = content_layout_viewport(surface, true, true);
    let expected =
        800.0 - toolbar::CHROME_H - panels::workspace_panel::SWITCHER_HEIGHT;
    assert!((h - expected).abs() < 1e-3);
}

#[test]
fn content_layout_viewport_headless_uses_full_surface() {
    // Headless (--screenshot/--dump/--ipc): no chrome → full surface,
    // keeping those paths deterministic at 1024×720.
    let (w, h) = content_layout_viewport(Size::new(1024.0, 720.0), false, false);
    assert!((w - 1024.0).abs() < 1e-3);
    assert!((h - 720.0).abs() < 1e-3);
}

#[test]
fn content_layout_viewport_clamps_tiny_window_to_zero() {
    // A window shorter than the chrome must not yield a negative height.
    let (_w, h) = content_layout_viewport(Size::new(800.0, 10.0), true, false);
    assert!(h >= 0.0);
}

// ── BUG-269: replaced-element intrinsic aspect-ratio sizing ─────────────

/// Depth-first search for the first `<img>` node in a parsed document.
fn find_img(doc: &Document, id: NodeId) -> Option<NodeId> {
    if let NodeData::Element { name, .. } = &doc.get(id).data
        && name.local == "img"
    {
        return Some(id);
    }
    for &child in &doc.get(id).children {
        if let Some(found) = find_img(doc, child) {
            return Some(found);
        }
    }
    None
}

/// Parse `html`, run `apply_intrinsic_size` on its `<img>` with the given
/// intrinsic size, and return the resulting `(width, height)` attributes.
/// An `<img>` with neither attribute (BUG-1280) keeps the decoded size in the
/// document side table instead; a missing attribute then reads from there
/// (every fixture's `src` is `p.png`).
fn img_dims(html: &str, iw: u32, ih: u32) -> (Option<String>, Option<String>) {
    let mut doc = lumen_html_parser::parse(html);
    let img = find_img(&doc, doc.root()).expect("img present");
    apply_intrinsic_size(&mut doc, img, iw, ih, lumen_core::geom::Size::new(1024.0, 768.0));
    let NodeData::Element { attrs, .. } = &doc.get(img).data else {
        unreachable!()
    };
    let pick = |name: &str| {
        attrs
            .iter()
            .find(|a| a.name.local.eq_ignore_ascii_case(name))
            .map(|a| a.value.to_string())
    };
    let embedded = doc.embedded_image(img, "p.png");
    (
        pick("width").or_else(|| embedded.map(|(_, w, _)| w.to_string())),
        pick("height").or_else(|| embedded.map(|(_, _, h)| h.to_string())),
    )
}

#[test]
fn bug269_fixed_width_derives_height_from_ratio() {
    // `<img width="240">` with intrinsic 120×80 → height = 240·80/120 = 160,
    // not the raw intrinsic 80 (and never a collapsed `height: auto` = 0).
    let (w, h) = img_dims(r#"<img src="p.png" width="240">"#, 120, 80);
    assert_eq!(w.as_deref(), Some("240"));
    assert_eq!(h.as_deref(), Some("160"));
}

#[test]
fn bug269_fixed_height_derives_width_from_ratio() {
    // Symmetric case: author height only → width from the intrinsic ratio.
    let (w, h) = img_dims(r#"<img src="p.png" height="160">"#, 120, 80);
    assert_eq!(w.as_deref(), Some("240"));
    assert_eq!(h.as_deref(), Some("160"));
}

#[test]
fn bug269_no_attrs_uses_raw_intrinsic() {
    // Neither dimension set → both filled with the raw intrinsic values.
    let (w, h) = img_dims(r#"<img src="p.png">"#, 120, 80);
    assert_eq!(w.as_deref(), Some("120"));
    assert_eq!(h.as_deref(), Some("80"));
}

#[test]
fn bug269_both_attrs_unchanged() {
    // Both author dimensions set → intrinsic size never overrides them.
    let (w, h) = img_dims(r#"<img src="p.png" width="10" height="20">"#, 120, 80);
    assert_eq!(w.as_deref(), Some("10"));
    assert_eq!(h.as_deref(), Some("20"));
}

#[test]
fn bug269_percentage_width_falls_back_to_intrinsic_height() {
    // A non-integer (percentage) width has no shell-resolvable px value to
    // drive the ratio, but the image must still be visible → fill the height
    // with the raw intrinsic value and leave the percentage width intact.
    let (w, h) = img_dims(r#"<img src="p.png" width="50%">"#, 120, 80);
    assert_eq!(w.as_deref(), Some("50%"));
    assert_eq!(h.as_deref(), Some("80"));
}

// ── BUG-735: сходимость повторного прохода intrinsic-размеров ───────────
//
// Streaming/динамический путь раздаёт размеры проходом
// `Lumen::apply_stream_intrinsic_sizes`, который просит релейаут ровно
// тогда, когда `apply_intrinsic_size` сообщил об изменении DOM. Проход сам
// заказывается после каждого релейаута (новый `<img>` с уже декодированным
// `src` своего `ImageDecoded` не получит — запрос дедуплицирован по URL),
// поэтому «ничего не дописал → false» — это то, на чём держится отсутствие
// петли «релейаут → проход → релейаут».

/// Parse `html`, run `apply_intrinsic_size` twice with the same intrinsic
/// size, and return both calls' change flags.
fn img_apply_twice(html: &str, iw: u32, ih: u32) -> (bool, bool) {
    let mut doc = lumen_html_parser::parse(html);
    let img = find_img(&doc, doc.root()).expect("img present");
    let vp = lumen_core::geom::Size::new(1024.0, 768.0);
    let first = apply_intrinsic_size(&mut doc, img, iw, ih, vp);
    let second = apply_intrinsic_size(&mut doc, img, iw, ih, vp);
    (first, second)
}

#[test]
fn bug735_first_apply_changes_dom_second_does_not() {
    let (first, second) = img_apply_twice(r#"<img src="p.png">"#, 120, 80);
    assert!(first, "первый вызов дописывает width/height");
    assert!(!second, "повторный вызов не меняет DOM — релейаут не нужен");
}

#[test]
fn bug735_author_dimensions_report_no_change() {
    // Автор задал оба размера — дописывать нечего с самого начала.
    let (first, second) =
        img_apply_twice(r#"<img src="p.png" width="10" height="20">"#, 120, 80);
    assert!(!first);
    assert!(!second);
}

#[test]
fn bug735_half_filled_reports_change_once() {
    // Задана только ширина → дописывается высота из соотношения (изменение),
    // второй проход уже видит обе и молчит.
    let (first, second) = img_apply_twice(r#"<img src="p.png" width="240">"#, 120, 80);
    assert!(first);
    assert!(!second);
}

// ── BUG-969: `srcset` `Nw`-density correction ────────────────────────────
//
// HTML LS §4.8.4.3.7: the used size of a `Nw`-picked candidate is the
// decoded bitmap size divided by its effective density
// (`width_descriptor / sizes-resolved source size`), not the raw decode.

#[test]
fn bug969_nw_descriptor_density_corrects_raw_decode() {
    // sizes="400px" + srcset "100w" → effective density = 100/400 = 0.25.
    // A real 100×100 decode must land as 400×400, not 100×100.
    let (w, h) = img_dims(r#"<img srcset="p.png 100w" sizes="400px">"#, 100, 100);
    assert_eq!(w.as_deref(), Some("400"));
    assert_eq!(h.as_deref(), Some("400"));
}

#[test]
fn bug969_density_descriptor_unaffected() {
    // `Nx` (pixel-density) form has no `sizes`-driven correction in scope —
    // raw decode goes in unchanged, same as before this fix.
    let (w, h) = img_dims(r#"<img srcset="p.png 1x, hi.png 2x">"#, 100, 100);
    assert_eq!(w.as_deref(), Some("100"));
    assert_eq!(h.as_deref(), Some("100"));
}

#[test]
fn bug969_explicit_width_attr_wins_verbatim() {
    // Author-declared `width` is never itself density-corrected — only the
    // decoder-filled slot is. The other axis derives from the (ratio-
    // invariant) corrected aspect ratio, same as BUG-269.
    let (w, h) =
        img_dims(r#"<img srcset="p.png 100w" sizes="400px" width="50">"#, 100, 100);
    assert_eq!(w.as_deref(), Some("50"));
    assert_eq!(h.as_deref(), Some("50"));
}

// ── BUG-171 этап 2: off-UI-thread финальный pipeline ────────────────────
//
// Финальный render (`render_bytes`) уезжает на фоновый поток, а готовый
// результат пересылается назад через `LoadEvent::RenderDone`. Это работает
// только если весь груз — `Send`: `RenderOutcome` (включая JS-хэндл за
// `Arc<dyn PersistentJs>`), сам `LoadEvent` и proxy. Регрессионная защита:
// если кто-то добавит `!Send`-поле в `LoadedPage`/`LayoutSource` или снимет
// `Send`/`Sync` с `PersistentJs`, эти ассерты перестанут компилироваться.

fn _assert_send<T: Send>() {}
fn _assert_sync<T: Sync>() {}

#[test]
fn render_pipeline_payload_is_send() {
    // Груз, пересекающий границу рендер-поток → UI-поток.
    _assert_send::<RenderOutcome>();
    _assert_send::<LoadEvent>();
    _assert_send::<Arc<dyn PersistentJs>>();
    _assert_send::<EventLoopProxy<LoadEvent>>();
    // Аргументы, уезжающие в рендер-поток.
    _assert_send::<Arc<KnuthLiangHyphenation>>();
    _assert_send::<RawPage>();
    // ADR-016 M2.2c-2b: хэндл разделяется между UI- и движковым потоком за
    // `Arc<dyn PersistentJs>`, поэтому обязан быть `Send + Sync`. Если кто-то
    // снимет `Sync` с `PersistentJs`, эта строка перестанет компилироваться.
    _assert_sync::<Arc<dyn PersistentJs>>();
}

// ── ADR-016 M2.2c-2b: engine-thread owns EngineJsState ──────────────────

#[test]
fn engine_js_state_default_is_empty() {
    // Свежее состояние движкового потока — без хэндла и без DOM (заполняется
    // `sync_engine_js_state` при первой загрузке страницы).
    let state = EngineJsState::default();
    assert!(state.js.is_none());
    assert!(state.document.is_none());
}

#[test]
fn engine_thread_carries_and_mutates_js_state() {
    // Реальный тип состояния shell (`EngineJsState`) живёт на движковом потоке:
    // `task` кладёт разделяемый `Document` (как это делает `sync_engine_js_state`),
    // `query` читает его обратно — end-to-end проверка, что зеркалирование
    // хэндла/DOM в состояние работает через настоящий `EngineThread<_, S>`.
    let engine = engine_thread::EngineThread::<u64, EngineJsState>::spawn()
        .expect("spawn engine thread");
    // Пусто до первого task (аналог движкового потока сразу после старта).
    assert_eq!(engine.query(|s| s.document.is_some()), Some(false));
    let doc = Arc::new(Mutex::new(lumen_html_parser::parse("<p>hi</p>")));
    engine.task(move |s| s.document = Some(doc));
    // query исполняется после task (упорядоченный канал) → DOM на месте.
    assert_eq!(engine.query(|s| s.document.is_some()), Some(true));
}

#[test]
fn engine_thread_query_take_extracts_and_clears_state() {
    // ADR-016 M2.2c-2d (21): механизм, на котором стоит `Lumen::take_js_ctx` —
    // `save_page_snapshot` вынимает хэндл из движкового состояния блокирующим
    // `query`, `take`-ающим поле (state → snapshot). Проверяем на `document`
    // (тот же generic-путь, что и `state.js.take()`, но без mock-хэндла): после
    // депозита `task`-ом `query`-take возвращает значение и оставляет состояние
    // пустым, а повторный take — `None` (как `js_ctx` уехал в снапшот).
    let engine = engine_thread::EngineThread::<u64, EngineJsState>::spawn()
        .expect("spawn engine thread");
    let doc = Arc::new(Mutex::new(lumen_html_parser::parse("<p>hi</p>")));
    engine.task(move |s| s.document = Some(doc));
    // Первый take извлекает депонированный Arc, состояние очищается.
    assert_eq!(
        engine.query(|s| s.document.take().map(|d| Arc::strong_count(&d))),
        Some(Some(1))
    );
    // Состояние теперь пусто — повторный take даёт `None` (`flatten` в
    // `take_js_ctx` схлопнет `Some(None)` → `None`).
    assert_eq!(engine.query(|s| s.document.take().is_some()), Some(false));
}

#[test]
fn route_eval_js_without_handle_is_noop() {
    // Флаг выключен и хэндла нет: маршрутизатор не должен паниковать и просто
    // ничего не делает (байт-идентично прежнему `if let Some(js) = … {}`).
    route_eval_js(None, None, "_lumen_run_navigate_handler()".to_owned());
}

#[test]
fn route_query_js_without_handle_is_none() {
    // Флаг выключен (`engine = None`) и хэндла нет (`js = None`): value-returning
    // маршрутизатор возвращает `None` → вызывающая сторона подставит ветку
    // «без JS» (напр. `unwrap_or(false)`), байт-идентично `js_ctx == None`.
    let r: Option<bool> = route_query_js(None, None, |j| j.take_dom_dirty());
    assert_eq!(r, None);
}

#[test]
fn route_query_js_flag_on_without_synced_handle_is_none() {
    // Флаг включён (движковый поток есть), но `EngineJsState.js` ещё не
    // зеркалирован (`sync_engine_js_state` не вызывался) → внутренний
    // `state.js.map(read)` даёт `None`, `flatten` схлопывает до `None`.
    // Замыкание `read` при этом НЕ исполняется — хэндла нет.
    let engine = engine_thread::EngineThread::<EngineCommit, EngineJsState>::spawn()
        .expect("spawn engine thread");
    let r: Option<bool> =
        route_query_js(Some(&engine), None, |j| j.take_dom_dirty());
    assert_eq!(r, None);
}

#[test]
fn route_query_js_nav_reads_without_handle_default_to_no_op() {
    // ADR-016 M2.2c-2c (остаток): nav/timer/nav-update чтения используют тот же
    // `route_query_js`, но с более богатыми типами возврата (`Option<_>` и `Vec<_>`).
    // Без хэндла (`engine = None`, `js = None`) внешний `Option` = `None`, поэтому
    // `flatten`/`unwrap_or_default` в вызывающих сайтах дают ту же ветку «без JS»,
    // что и прежние прямые вызовы: нет навигации, нет wakeup, пустой дренаж.
    let nav: Option<Option<JsNavigateRequest>> =
        route_query_js(None, None, |j| j.take_navigate_request());
    assert!(nav.flatten().is_none());
    let wakeup: Option<Option<f64>> =
        route_query_js(None, None, |j| j.take_timer_wakeup());
    assert!(wakeup.flatten().is_none());
    let navs: Option<Vec<(u8, String, String, String)>> =
        route_query_js(None, None, |j| j.take_nav_updates());
    assert!(navs.unwrap_or_default().is_empty());
}

#[test]
fn route_query_js_canvas_history_drains_without_handle_default_to_empty() {
    // ADR-016 M2.2c-2d: canvas/history per-tick дренажи в `about_to_wait`
    // маршрутизируются тем же `route_query_js`. Без хэндла (`engine = None`,
    // `js = None`) внешний `Option` = `None`, поэтому `unwrap_or_default` в
    // вызывающих сайтах даёт пустой `Vec` — та же ветка «без JS», что и прежние
    // прямые `js_ctx.map(<drain>).unwrap_or_default()`.
    // Тип `R` выводится из возвращаемого значения замыкания — явную аннотацию
    // не пишем (сложный кортеж `flush_canvas_updates` иначе триггерит
    // clippy::type_complexity); цепляем `unwrap_or_default` сразу.
    let canvas = route_query_js(None, None, |j| j.flush_canvas_updates()).unwrap_or_default();
    assert!(canvas.is_empty());
    let hist_url = route_query_js(None, None, |j| j.take_history_url_updates()).unwrap_or_default();
    assert!(hist_url.is_empty());
    let hist_go = route_query_js(None, None, |j| j.take_history_traversals()).unwrap_or_default();
    assert!(hist_go.is_empty());
}

#[test]
fn bug428_canvas_updates_keyed_as_display_list_expects() {
    // BUG-428: headless CPU-рендер получил тот же дренаж канваса, что живой цикл.
    // Оба сайта строят ключ через `canvas_updates_as_images`, и он обязан совпасть
    // с тем, что кладёт в `DrawImage.src` эмиттер (`display_list.rs`:
    // `format!("canvas:{}", b.node.index())`) — иначе картинка не найдётся и
    // канвас снова нарисуется прозрачным.
    let updates = vec![
        (7_u32, 2_u32, 1_u32, vec![1, 2, 3, 4, 5, 6, 7, 8]),
        (12_u32, 1_u32, 1_u32, vec![9, 9, 9, 9]),
    ];
    let images = canvas_updates_as_images(updates);
    let keys: Vec<&str> = images.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["canvas:7", "canvas:12"]);
    let (_, first) = &images[0];
    assert_eq!((first.width, first.height), (2, 1));
    assert_eq!(first.format, lumen_image::PixelFormat::Rgba8);
    assert_eq!(first.data, vec![1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn bug428_empty_canvas_drain_adds_no_images() {
    // Страница без канваса (или без JS-контекста) не должна подмешивать записи
    // в набор картинок CPU-растеризатора — дренаж пуст, набор не меняется.
    assert!(canvas_updates_as_images(Vec::new()).is_empty());
}

#[test]
fn route_query_js_nav_intercept_without_handle_defaults_to_no_op() {
    // ADR-016 M2.2c-2d: последнее синхронное read-after-eval чтение —
    // `take_nav_intercept_result` в nav-методах (`navigate_to`/`_replace`/
    // `_back`/`_forward`) — маршрутизируется тем же `route_query_js`. Без хэндла
    // (`engine = None`, `js = None`) внешний `Option` = `None`, поэтому вызывающий
    // `if let Some(intercept) = …` пропускает весь intercept-блок — та же ветка
    // «без JS», что и прежний `if let Some(js) = &self.js_ctx { … }`.
    let intercept: Option<Vec<(bool, bool)>> =
        route_query_js(None, None, |j| j.take_nav_intercept_result());
    assert!(intercept.is_none());
}

#[test]
fn route_query_js_pointer_capture_and_raf_reads_without_handle_default_to_no_op() {
    // ADR-016 M2.2c-2d: последние синхронные value-returning UI→JS чтения —
    // pre-dispatch pointer-capture (`pointer_capture_nid`/`take_pointer_capture`
    // в mouseup/pointermove) и wait-poll `has_raf_pending` (`WaitCondition::JsIdle`)
    // — маршрутизируются тем же `route_query_js`. Без хэндла (`engine = None`,
    // `js = None`) внешний `Option` = `None`, поэтому `flatten` в capture-сайтах
    // даёт `hit_nid`/пропуск lostpointercapture, а `unwrap_or(false)` + отрицание
    // в JsIdle даёт `idle = true` — та же ветка «без JS», что и прежние прямые
    // `self.js_ctx.as_ref().and_then(...)` / `is_none_or(...)`.
    let cap_nid: Option<Option<u32>> =
        route_query_js(None, None, |j| j.pointer_capture_nid());
    assert!(cap_nid.flatten().is_none());
    let taken: Option<Option<u32>> =
        route_query_js(None, None, |j| j.take_pointer_capture());
    assert!(taken.flatten().is_none());
    let raf: Option<bool> = route_query_js(None, None, |j| j.has_raf_pending());
    assert!(!raf.unwrap_or(false));
}

#[test]
fn route_query_js_layout_geometry_push_without_handle_defaults_to_empty() {
    // ADR-016 M2.2c-2d: layout-geometry push (`update_layout_rects` и Co.). The
    // relayout observer-delivery site wraps its whole ordered void+read sequence
    // in one `route_query_js` returning the drained lazy-image requests. Без хэндла
    // (`engine = None`, `js = None`) внешний `Option` = `None`, поэтому
    // `unwrap_or_default` даёт пустой `Vec` — та же ветка «без JS», что и прежний
    // `if let Some(js) = &self.js_ctx { … }` (оставлявший `lazy_reqs` пустым, а
    // seed-сайты — не диспатчившими push).
    let lazy: Vec<(u32, String)> =
        route_query_js(None, None, |j| j.take_lazy_image_requests()).unwrap_or_default();
    assert!(lazy.is_empty());
}

#[test]
fn route_lazy_pageshow_resize_without_handle_default_to_no_op() {
    // ADR-016 M2.2c-2d (17): lazy-image setup + pageshow lifecycle + resize-eval.
    // The lazy setup wraps register→push→deliver→drain in one `route_query_js`
    // returning the requests; pageshow (`notify_window_loaded` +
    // `fire_page_lifecycle`) and resize-eval (`_lumen_apply_resize`) are routed
    // fire-and-forget. Без хэндла (`engine = None`, `js = None`) все три — no-op:
    // `unwrap_or_default` даёт пустой `Vec`, void-действия не исполняются — та же
    // ветка «без JS», что и прежние прямые `if let Some(js) = &self.js_ctx { … }`.
    let lazy: Vec<(u32, String)> = route_query_js(None, None, |j| {
        j.register_lazy_images(&[]);
        j.take_lazy_image_requests()
    })
    .unwrap_or_default();
    assert!(lazy.is_empty());
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran2 = Arc::clone(&ran);
    route_task_js(None, None, move |j| {
        j.notify_window_loaded();
        ran2.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    route_eval_js(None, None, "_lumen_apply_resize(0, 0, 0);".to_string());
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn route_tab_park_unpark_without_handle_default_to_no_op() {
    // ADR-016 M2.2d (18): tab park/unpark в `switch_tab`. Park
    // (`pause_event_loop` перед `save_page_snapshot`) и unpark
    // (`unpause_event_loop` + `run_gc_pass(0)` после `restore_page_snapshot`) —
    // последние прямые `self.js_ctx`-обращения, переведённые на `route_task_js`.
    // Без хэндла (`engine = None`, `js = None`) оба — no-op: void-действия не
    // исполняются, паники нет — та же ветка «без JS», что и прежние прямые
    // `if let Some(js) = &self.js_ctx { … }`.
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let park = Arc::clone(&ran);
    route_task_js(None, None, move |j| {
        j.pause_event_loop();
        park.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let unpark = Arc::clone(&ran);
    route_task_js(None, None, move |j| {
        j.unpause_event_loop();
        j.run_gc_pass(0);
        unpark.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn route_nav_timing_and_js_heap_without_handle_default_to_no_op() {
    // ADR-016 M2.2c-2d (20): the last direct `self.js_ctx` reads on the UI thread
    // were decoupled from `Arc` ownership: nav-timing delivery (`deliver_nav_timing`,
    // fire-and-forget void) now routes through `route_task_js`, and the MEM_REPORT
    // heap probe (`debug_js_heap`, value read) through `route_query_js`. Без хэндла
    // (`engine = None`, `js = None`) delivery — no-op, а heap-чтение возвращает
    // `None` → `unwrap_or((-1, -1))` = прежний `map_or((-1, -1), …)`; та же ветка
    // «без JS», что и прежние прямые обращения к полю.
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran2 = Arc::clone(&ran);
    route_task_js(None, None, move |j| {
        j.deliver_nav_timing("https://example.test/", 1.0, "{}");
        ran2.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
    let js_heap = route_query_js(None, None, |j| j.debug_js_heap()).unwrap_or((-1, -1));
    assert_eq!(js_heap, (-1, -1));
}

// ── ADR-016 M2.2c-2d: generic void-action router (pump/tick batch) ──────

#[test]
fn route_task_js_without_handle_is_noop() {
    // Флаг выключен и хэндла нет: обобщённый void-маршрутизатор не паникует и
    // действие не исполняется (байт-идентично прежнему `if let Some(js) = … {}`).
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran2 = Arc::clone(&ran);
    route_task_js(None, None, move |_j| {
        ran2.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn route_task_js_flag_on_without_synced_handle_skips_action() {
    // Флаг включён (движковый поток есть), но `EngineJsState.js` ещё не
    // зеркалирован → задача исполняется на потоке, но `state.js == None`, поэтому
    // само действие (pump-батч) пропускается. Барьер-`query` упорядочен после
    // `task`, так что к моменту проверки задача гарантированно отработала.
    let engine = engine_thread::EngineThread::<EngineCommit, EngineJsState>::spawn()
        .expect("spawn engine thread");
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran2 = Arc::clone(&ran);
    route_task_js(Some(&engine), None, move |_j| {
        ran2.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    let _ = engine.query(|_s| ());
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
}

// ── Fullscreen viewport reconciliation (BUG-167) ────────────────────────

#[test]
fn fullscreen_poll_applies_when_size_changed() {
    // OS resized the window to the fullscreen area → apply resize + relayout.
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (1920, 1080), 240),
        FullscreenPoll::Apply(1920, 1080)
    );
}

#[test]
fn fullscreen_poll_waits_while_size_unchanged() {
    // OS has not applied the new size yet → keep polling, one attempt spent.
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (1024, 756), 240),
        FullscreenPoll::Wait(1024, 756, 239)
    );
}

#[test]
fn fullscreen_poll_waits_on_zero_size() {
    // Minimized / not-yet-mapped window reports 0×0 → treat as not applied.
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (0, 0), 5),
        FullscreenPoll::Wait(1024, 756, 4)
    );
}

#[test]
fn fullscreen_poll_gives_up_when_budget_exhausted() {
    // Last attempt with no size change → stop polling, do not spin the loop.
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (1024, 756), 1),
        FullscreenPoll::Done
    );
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (1024, 756), 0),
        FullscreenPoll::Done
    );
}

#[test]
fn fullscreen_poll_applies_even_on_last_attempt() {
    // A real size change is honoured regardless of the remaining budget.
    assert_eq!(
        decide_fullscreen_poll((1024, 756), (1920, 1080), 1),
        FullscreenPoll::Apply(1920, 1080)
    );
}

#[test]
fn fullscreen_poll_applies_on_exit_shrink() {
    // Exiting fullscreen shrinks back to a windowed size — also a change.
    assert_eq!(
        decide_fullscreen_poll((1920, 1080), (1024, 756), 240),
        FullscreenPoll::Apply(1024, 756)
    );
}

// ── content-visibility: auto — shell state (BB-4) ───────────────────────

fn cv_nid(n: usize) -> NodeId {
    NodeId::from_index(n)
}

fn cv_state(pairs: &[(usize, bool)]) -> std::collections::HashMap<NodeId, bool> {
    pairs.iter().map(|&(n, s)| (cv_nid(n), s)).collect()
}

#[test]
fn diff_cv_state_emits_on_first_observation_both_ways() {
    // CSS Contain L2 §4.1: the first observation of an element fires in
    // BOTH directions — this is what
    // `content-visibility-auto-state-changed-first-observation.html`
    // asserts, and what the old "new node ⇒ skipped: true" diff could not
    // express at all.
    let events = diff_cv_state(
        &cv_state(&[]),
        &[(cv_nid(1), false), (cv_nid(2), true)],
    );
    assert_eq!(events, vec![
        ContentVisibilityChange { node: cv_nid(1), skipped: false },
        ContentVisibilityChange { node: cv_nid(2), skipped: true },
    ]);
}

#[test]
fn diff_cv_state_emits_on_transition_only() {
    let prev = cv_state(&[(1, false), (2, true)]);
    let events = diff_cv_state(&prev, &[(cv_nid(1), true), (cv_nid(2), true)]);
    assert_eq!(events, vec![ContentVisibilityChange { node: cv_nid(1), skipped: true }]);
}

#[test]
fn diff_cv_state_is_silent_for_a_removed_node() {
    // `content-visibility-auto-state-changed-removed.html`: a disconnected
    // element must not be told anything, so a node that left the tree is
    // not a state change.
    let prev = cv_state(&[(1, true), (2, false)]);
    assert!(diff_cv_state(&prev, &[(cv_nid(2), false)]).is_empty());
    assert!(diff_cv_state(&cv_state(&[]), &[]).is_empty());
}

// ── GAP-LAYOUTSHIFT (BUG-809): CLS score from a prev/next rect diff ─────

fn shift_rects(pairs: &[(u32, [f32; 4])]) -> std::collections::HashMap<u32, [f32; 4]> {
    pairs.iter().copied().collect()
}

#[test]
fn compute_layout_shift_score_is_zero_with_no_prior_snapshot() {
    // First relayout of a page has nothing to diff against.
    let next = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    assert_eq!(
        compute_layout_shift_score(&shift_rects(&[]), &next, 800.0, 600.0).score,
        0.0
    );
}

#[test]
fn compute_layout_shift_score_is_zero_for_an_unmoved_element() {
    let prev = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    let next = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    assert_eq!(
        compute_layout_shift_score(&prev, &next, 800.0, 600.0).score,
        0.0
    );
}

#[test]
fn compute_layout_shift_score_ignores_subpixel_jitter() {
    // <0.5px movement is layout rounding noise, not a visible shift.
    let prev = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    let next = shift_rects(&[(1, [0.2, 0.0, 300.0, 200.0])]);
    assert_eq!(
        compute_layout_shift_score(&prev, &next, 800.0, 600.0).score,
        0.0
    );
}

#[test]
fn compute_layout_shift_score_is_positive_for_simple_block_movement() {
    // `layout-instability/simple-block-movement.html`: a 300x200 block moves
    // down by 160px inside an 800x600 viewport.
    let prev = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    let next = shift_rects(&[(1, [0.0, 160.0, 300.0, 200.0])]);
    let result = compute_layout_shift_score(&prev, &next, 800.0, 600.0);
    let score = result.score;
    assert!(score > 0.0, "expected a positive score, got {score}");
    assert_eq!(result.sources.len(), 1);
    assert_eq!(result.sources[0].node, 1);
    assert_eq!(result.sources[0].previous_rect, [0.0, 0.0, 300.0, 200.0]);
    assert_eq!(result.sources[0].current_rect, [0.0, 160.0, 300.0, 200.0]);
    // impact_fraction = max(old, new) clipped area / viewport area (this
    // function's approximation of the spec's exact union, see its doc
    // comment) = (300*200) / (800*600) ≈ 0.125
    // distance_fraction = 160 / max(800,600) = 0.2
    let expected = 0.125 * 0.2;
    assert!(
        (score - expected).abs() < 1e-6,
        "score={score}, expected≈{expected}"
    );
}

#[test]
fn compute_layout_shift_score_ignores_a_node_leaving_or_entering_the_tree() {
    // An element that is not in both snapshots did not "shift" — it appeared
    // or disappeared, which is a different (currently unscored) thing.
    let prev = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    let next = shift_rects(&[(2, [0.0, 160.0, 300.0, 200.0])]);
    assert_eq!(
        compute_layout_shift_score(&prev, &next, 800.0, 600.0).score,
        0.0
    );
}

#[test]
fn compute_layout_shift_score_is_zero_for_a_degenerate_viewport() {
    let prev = shift_rects(&[(1, [0.0, 0.0, 300.0, 200.0])]);
    let next = shift_rects(&[(1, [0.0, 160.0, 300.0, 200.0])]);
    assert_eq!(
        compute_layout_shift_score(&prev, &next, 0.0, 600.0).score,
        0.0
    );
}

#[test]
fn collect_cv_auto_reports_every_auto_box_with_its_state() {
    lumen_layout::set_cv_scroll(0.0, 0.0);
    lumen_layout::set_cv_relevant(std::collections::HashSet::new());
    let html = r#"<div class="cv"><span>on</span></div>
                      <div class="spacer"></div><div class="cv"><span>off</span></div>"#;
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(
        ".spacer { height: 2000px; } .cv { content-visibility: auto; }",
    );
    let lb = lumen_layout::layout(&doc, &sheet, Size::new(300.0, 300.0));
    let _ = lumen_layout::take_cv_skipped();
    let mut found = Vec::new();
    collect_cv_auto(&lb, Size::new(300.0, 300.0), &mut found);
    assert_eq!(found.len(), 2, "оба auto-бокса, а не только пропущенный");
    let states: Vec<bool> = found
        .iter()
        .map(|&(_, top, bottom)| lumen_layout::cv_is_skipped(false, top, bottom, 0.0, 300.0))
        .collect();
    assert_eq!(states, vec![false, true], "первый во вьюпорте, второй под ним");
}

#[test]
fn collect_cv_auto_reports_an_empty_auto_box_by_position() {
    // BUG-852: an empty `content-visibility: auto` element used to be
    // indistinguishable from a skipped one ("no children ⇒ skipped"), so
    // one in the viewport reported the wrong state and layout never even
    // consulted the rule for it. Position decides now, emptiness does not.
    lumen_layout::set_cv_scroll(0.0, 0.0);
    lumen_layout::set_cv_relevant(std::collections::HashSet::new());
    let doc = lumen_html_parser::parse(r#"<div class="cv"></div>"#);
    let sheet = lumen_css_parser::parse(".cv { content-visibility: auto; }");
    let lb = lumen_layout::layout(&doc, &sheet, Size::new(300.0, 300.0));
    let _ = lumen_layout::take_cv_skipped();
    let mut found = Vec::new();
    collect_cv_auto(&lb, Size::new(300.0, 300.0), &mut found);
    assert_eq!(found.len(), 1, "пустой auto-бокс тоже наблюдается");
    assert!(
        !lumen_layout::cv_is_skipped(false, found[0].1, found[0].2, 0.0, 300.0),
        "он в начале страницы — значит relevant, а не пропущен"
    );
}

#[test]
fn collect_cv_auto_reports_an_element_with_inline_content_once() {
    // BUG-852: an anonymous box carries the parent's style, so an auto
    // element with inline content produces TWO boxes reading
    // `content-visibility: auto` — the element and its `InlineRun`. Without
    // dedup by node `diff_cv_state` compares the second against a `prev`
    // it has not updated yet and hands the page a second event for one
    // change, which is the "already observed" rejection of
    // `content-visibility-auto-state-changed-first-observation.html`.
    lumen_layout::set_cv_scroll(0.0, 0.0);
    lumen_layout::set_cv_relevant(std::collections::HashSet::new());
    let doc = lumen_html_parser::parse(r#"<div class="cv"><span>on</span></div>"#);
    let sheet = lumen_css_parser::parse(".cv { content-visibility: auto; }");
    let lb = lumen_layout::layout(&doc, &sheet, Size::new(300.0, 300.0));
    let _ = lumen_layout::take_cv_skipped();
    let mut found = Vec::new();
    collect_cv_auto(&lb, Size::new(300.0, 300.0), &mut found);
    assert_eq!(found.len(), 1, "один элемент — одна запись, анонимный бокс не в счёт");
}

#[test]
fn cv_auto_box_above_the_viewport_is_skipped_and_returns_on_scroll_up() {
    // CSS Contain L2 §4.1: relevance is symmetric — a box that scrolled out
    // over the TOP of the viewport (plus slack) is no longer relevant either.
    // Needs its height before layout, which `contain-intrinsic-height` gives.
    let viewport = Size::new(300.0, 300.0);
    let html = r#"<div class="spacer"></div><div class="cv"><span>x</span></div>
                  <div class="spacer"></div>"#;
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(
        ".spacer { height: 3000px; } \
         .cv { content-visibility: auto; contain-intrinsic-height: 100px; }",
    );
    // Scrolled far below the .cv box (it spans 3000..3100).
    lumen_layout::set_cv_scroll(0.0, 5000.0);
    lumen_layout::set_cv_relevant(std::collections::HashSet::new());
    let lb = lumen_layout::layout(&doc, &sheet, viewport);
    let skipped = lumen_layout::take_cv_skipped();
    assert_eq!(skipped.len(), 1, "бокс выше вьюпорта пропущен");
    let mut found = Vec::new();
    collect_cv_auto(&lb, viewport, &mut found);
    assert_eq!(found.len(), 1);
    let (_, top, bottom) = found[0];
    assert_eq!(bottom - top, 100.0, "плейсхолдер = contain-intrinsic-height");
    assert!(lumen_layout::cv_is_skipped(false, top, bottom, 5000.0, 300.0));
    // Scrolling back up brings it into the expanded band again.
    assert!(!lumen_layout::cv_is_skipped(false, top, bottom, 2900.0, 300.0));
    lumen_layout::set_cv_scroll(0.0, 0.0);
}

// ── GAP-CSPENF срез 32: `base-uri` blocks `<base href>` ──────────────────

#[test]
fn effective_base_ignores_base_href_blocked_by_base_uri() {
    let doc = lumen_html_parser::parse(concat!(
        "<html><head>",
        "<meta http-equiv=\"Content-Security-Policy\" content=\"base-uri example.com\">",
        "<base href=\"https://other.example/\">",
        "</head><body></body></html>",
    ));
    let page = ResourceBase::url_base("https://example.com/a/page.html".to_owned());
    let eff = effective_base(&doc, &page);
    assert_eq!(
        eff.resolve_str("pic.png"), "https://example.com/a/pic.png",
        "base-uri example.com must reject the cross-origin <base href>, leaving the page's own base in effect"
    );
}

#[test]
fn effective_base_allows_base_href_matching_base_uri() {
    let doc = lumen_html_parser::parse(concat!(
        "<html><head>",
        "<meta http-equiv=\"Content-Security-Policy\" content=\"base-uri example.com\">",
        "<base href=\"/other/\">",
        "</head><body></body></html>",
    ));
    let page = ResourceBase::url_base("https://example.com/a/page.html".to_owned());
    let eff = effective_base(&doc, &page);
    assert_eq!(eff.resolve_str("pic.png"), "https://example.com/other/pic.png");
}

#[test]
fn effective_base_ignores_base_href_when_base_uri_is_none() {
    let doc = lumen_html_parser::parse(concat!(
        "<html><head>",
        "<meta http-equiv=\"Content-Security-Policy\" content=\"base-uri 'none'\">",
        "<base href=\"/other/\">",
        "</head><body></body></html>",
    ));
    let page = ResourceBase::url_base("https://example.com/a/page.html".to_owned());
    let eff = effective_base(&doc, &page);
    assert_eq!(eff.resolve_str("pic.png"), "https://example.com/a/pic.png");
}

/// An automation `file://` URL goes through the same rule as a `file:` href
/// (BUG-440 folded the two onto `file_url_to_path`), so a percent-escaped
/// name navigates as well from BiDi/MCP as it resolves inside a page.
#[test]
fn automation_file_url_decodes_percent_escapes() {
    match page_source_for_automation_url("file:///D:/tmp/my%20page.html") {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("D:/tmp/my page.html")),
        other => panic!("expected File, got {other:?}"),
    }
}

/// A bare CLI path is not a URL: its `%` is a literal character of the
/// filename, so the automation fallback must not decode it.
#[test]
fn automation_bare_path_is_not_percent_decoded() {
    match page_source_for_automation_url("D:/tmp/100%done.html") {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("D:/tmp/100%done.html")),
        other => panic!("expected File, got {other:?}"),
    }
}

// -- BUG-443: parse-time getComputedStyle / getBoundingClientRect ------------

/// Run one page through the whole [`parse_and_layout`] pipeline with defaults.
#[cfg(feature = "v8")]
fn parse_and_layout_for_test(html: &str) -> crate::page_pipeline::ParsedPage {
    parse_and_layout_with_referrer(html, None)
}

/// [`parse_and_layout_for_test`] for a document fetched with `Referer: referrer`.
#[cfg(feature = "v8")]
fn parse_and_layout_with_referrer(html: &str, referrer: Option<&str>) -> crate::page_pipeline::ParsedPage {
    parse_and_layout_with_compat(html, referrer, crate::compat_inject::CompatInject::none())
}

/// [`parse_and_layout_with_referrer`] plus an explicit compat-pack inject
/// (COMPAT-PACK-CSS): the only test door into the injection path.
#[cfg(feature = "v8")]
fn parse_and_layout_with_compat(
    html: &str,
    referrer: Option<&str>,
    compat_inject: crate::compat_inject::CompatInject,
) -> crate::page_pipeline::ParsedPage {
    parse_and_layout(
        html.as_bytes(),
        Some("text/html"),
        &ResourceBase::file_base(std::env::temp_dir().join("bug443.html")),
        &(Arc::new(StdoutEventSink) as Arc<dyn EventSink>),
        Size::new(1024.0, 720.0),
        &mut std::collections::HashSet::new(),
        None, None, None, None,
        &NullHyphenationProvider,
        lumen_core::CookieBannerMode::Off,
        deterministic::DetConfig::default(),
        false,
        None,
        false,
        None, None,
        None,
        lumen_core::ColorSpace::Srgb,
        false,
        &[],
        &std::collections::HashMap::new(),
        None,
        None,
        None,
        referrer,
        None,
        compat_inject,
    )
    .expect("pipeline must not fail on a well-formed page")
}

/// Read back an attribute a probe script wrote onto `<html>`.
#[cfg(feature = "v8")]
fn probe_attr(page: &crate::page_pipeline::ParsedPage, name: &str) -> String {
    let doc = page.document.lock().expect("document lock");
    let mut found = None;
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        let node = doc.get(id);
        if let NodeData::Element { attrs, .. } = &node.data
            && let Some(a) = attrs.iter().find(|a| a.name.local == name)
        {
            found = Some(a.value.clone());
            break;
        }
        stack.extend(node.children.iter().copied());
    }
    found.unwrap_or_default()
}

/// An inline `<script>` running during parsing reads the real computed style
/// and the real border box, not `""` and a zero rect. Before BUG-443 the
/// cascade and the first layout both ran *after* the page's scripts, so every
/// such read answered empty.
#[cfg(feature = "v8")]
#[test]
fn parse_time_script_reads_computed_style_and_rect() {
    let page = parse_and_layout_for_test(
        "<html><head><style>#t{width:300px;height:120px;color:rgb(1,2,3)}</style></head>\
         <body><div id=t>t</div>\
         <script>var e=document.getElementById('t');var r=e.getBoundingClientRect();\
         document.documentElement.setAttribute('data-w',getComputedStyle(e).getPropertyValue('width'));\
         document.documentElement.setAttribute('data-c',getComputedStyle(e).getPropertyValue('color'));\
         document.documentElement.setAttribute('data-r',r.width+'x'+r.height);</script>\
         </body></html>",
    );
    assert_eq!(probe_attr(&page, "data-w"), "300px");
    assert_eq!(probe_attr(&page, "data-c"), "rgb(1, 2, 3)");
    assert_eq!(probe_attr(&page, "data-r"), "300x120");
}

/// LONGTASK-1: an inline classic `<script>` that runs during parsing (before
/// `run_scripts_with_dom` builds its `PersistentJs` handle) still produces a
/// `longtask` `PerformanceEntry` when it blocks past the 50ms threshold.
/// Regression guard for the gap `docs/state/ROADMAP.md`'s LONGTASK-1 entry documented as
/// known-missing: detection lived only in `V8PersistentJs::eval_js`, which
/// this parser-time path never goes through.
#[cfg(feature = "v8")]
#[test]
fn parse_time_classic_script_reports_longtask() {
    let page = parse_and_layout_for_test(
        "<html><body>\
         <script>\
         var start = Date.now(); while (Date.now() - start < 60) {}\
         </script>\
         <script>\
         var n = performance.getEntriesByType('longtask').length;\
         document.documentElement.setAttribute('data-longtasks', String(n));\
         </script>\
         </body></html>",
    );
    let n: i64 = probe_attr(&page, "data-longtasks")
        .parse()
        .expect("data-longtasks must be a number");
    assert!(n >= 1, "expected at least one longtask entry, got {n}");
}

/// LONGTASK-1 срез 3: a real DOM event dispatch (button click through
/// `addEventListener`) records into the shared `_lumen_frame_scripts`
/// buffer with a recognisable `invoker` string — end-to-end through the
/// actual shim wiring (`_lumen_invoke_at` in `web_api_shim_mid.js`), not
/// just the delivery-binding unit tests in `long_animation_frames.rs`.
#[cfg(feature = "v8")]
#[test]
fn dom_event_dispatch_records_script_timing_for_loaf() {
    let page = parse_and_layout_for_test(
        "<html><body><button id=\"btn\">go</button>\
         <script>\
         document.getElementById('btn').addEventListener('click', function(){});\
         document.getElementById('btn').dispatchEvent(new Event('click', {bubbles:true}));\
         </script>\
         </body></html>",
    );
    // `_lumen_frame_scripts` is an engine internal (BUG-753 срез 2): page script cannot
    // read it, so the assertion goes through the runtime's own (internal) eval.
    let js = page.js_ctx.as_ref().expect("persistent JS context");
    let n: i64 = js
        .eval_js_value("_lumen_frame_scripts.filter(function(s){return s.invoker === 'BUTTON.click';}).length")
        .expect("eval")
        .parse()
        .expect("script-timing count must be a number");
    assert!(n >= 1, "expected a BUTTON.click script timing entry, got {n} matches");
}

/// BUG-658: `offsetWidth`/`offsetHeight` share the same
/// `_lumen_get_bounding_rect` native as `getBoundingClientRect`, which
/// BUG-443 already fixed for parse-time reads — this pins the offset*
/// surface to the identical publish-before-scripts timing.
#[cfg(feature = "v8")]
#[test]
fn parse_time_script_reads_offset_width_and_height() {
    let page = parse_and_layout_for_test(
        "<html><head><style>#t{width:300px;height:120px}</style></head>\
         <body><div id=t>t</div>\
         <script>var e=document.getElementById('t');\
         document.documentElement.setAttribute('data-o',e.offsetWidth+'x'+e.offsetHeight);</script>\
         </body></html>",
    );
    assert_eq!(probe_attr(&page, "data-o"), "300x120");
}

/// BUG-1875 срез 7: контент, инъектированный в flex:0 1 auto итем после
/// форс-раскладки, обязан пересчитать flex-линию на same-tick чтении
/// геометрии. Живой khl.ru: footer-subscribe пуст на первой раскладке,
/// блок подписки приезжает позже → footer__info-section оставляет себе
/// весь контейнер минус gap (1598 вместо 1270) → root scrollWidth +313 px.
/// Локальное зеркало: `.tmp/scroll-ab/s7_footer_mirror.py`, кейс `inject`.
#[cfg(feature = "v8")]
#[test]
fn parse_time_flex_item_injection_recomputes_flex_line() {
    let style = "#bottom{display:flex;gap:8px;width:400px}#sub{flex:0 1 auto}\
                 #info{flex:2;display:flex;flex-direction:column;align-items:start;gap:32px;padding:0 30px}\
                 #info p{font-size:12px;margin:0}\
                 .form{display:flex;flex-direction:column;gap:16px}.form input{width:100%}";
    let text = "aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp qqq rrr sss ttt \
                uuu vvv www xxx yyy zzz aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn \
                ooo ppp qqq rrr sss ttt uuu vvv www xxx yyy zzz";
    let form = "<div><section><div class='form'><h4 style='font-size:16px;margin:0'>T</h4>\
                <form><input><button type='button'>OK</button></form></div></section></div>";
    let probe = "var s=document.getElementById('sub').getBoundingClientRect();\
                 var i=document.getElementById('info').getBoundingClientRect();\
                 document.documentElement.setAttribute('data-w',s.width+'x'+i.width);";
    let widths = |page: &crate::page_pipeline::ParsedPage| -> (f64, f64) {
        let w = probe_attr(page, "data-w");
        let (a, b) = w.split_once('x').expect("data-w must be `sub x info`");
        (a.parse().expect("sub width"), b.parse().expect("info width"))
    };

    // Контроль: контент с самого начала — info = 400 - sub - gap.
    let static_html = format!(
        "<html><head><style>{style}</style></head><body>\
         <div id='bottom'><div id='sub'>{form}</div>\
         <section id='info'><p>{text}</p></section></div>\
         <script>{probe}</script></body></html>"
    );
    let page = parse_and_layout_for_test(&static_html);
    let (sub_s, info_s) = widths(&page);
    assert!(sub_s > 0.0, "static sub must have content width, got {sub_s}");
    assert!(
        (info_s - (400.0 - sub_s - 8.0)).abs() < 1.0,
        "static: info {info_s} != 400 - sub {sub_s} - 8"
    );

    // Инъекция после форс-раскладки пустого sub — same-tick flush обязан
    // пересчитать flex-линию с новой базой sub.
    let inject_html = format!(
        "<html><head><style>{style}</style></head><body>\
         <div id='bottom'><div id='sub'></div>\
         <section id='info'><p>{text}</p></section></div>\
         <script>document.getElementById('bottom').offsetHeight;\
         document.getElementById('sub').innerHTML=\"{form}\";\
         {probe}</script></body></html>"
    );
    let page = parse_and_layout_for_test(&inject_html);
    let (sub_i, info_i) = widths(&page);
    assert!(sub_i > 0.0, "inject sub must have content width, got {sub_i}");
    assert!(
        (info_i - (400.0 - sub_i - 8.0)).abs() < 1.0,
        "inject: info {info_i} must shrink by injected sub {sub_i} + gap 8 \
         (BUG-1875 срез 7: stale flex base gave info the whole container)"
    );
}

/// CSSOM-7 (BUG-977): a fully synchronous parse-time `<script>` — no relayout
/// has run yet — that flips `overflow` to `clip` and immediately requests a
/// scroll on the same node must see it zeroed, same as
/// `verify_bug504_vertical_rl_clip.py`'s live-window repro. Before this fix
/// `FlushHandles::stylesheet` had nothing pushed into it this early in the
/// shell (only headless's `InProcessSession` called `update_stylesheet`), so
/// `_lumen_request_scroll`'s `is_clip` check read a stale/absent
/// `computed_styles` cache and let every one of these four requests through
/// unclamped.
#[cfg(feature = "v8")]
#[test]
fn parse_time_script_overflow_clip_zeroes_scroll_request() {
    let page = parse_and_layout_for_test(
        "<html><body><div id=s style='width:100px;height:100px;overflow:hidden'>\
         <div id=c style='width:300px;height:300px'></div></div>\
         <script>var s=document.getElementById('s');\
         s.scrollTo(40,50);\
         s.style.overflow='clip';\
         s.scrollTo(60,70);\
         document.documentElement.setAttribute('data-scrollto',s.scrollLeft+','+s.scrollTop);\
         s.scrollBy(10,10);\
         document.documentElement.setAttribute('data-scrollby',s.scrollLeft+','+s.scrollTop);\
         s.scrollLeft=25;s.scrollTop=35;\
         document.documentElement.setAttribute('data-direct',s.scrollLeft+','+s.scrollTop);\
         </script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-scrollto"), "0,0");
    assert_eq!(probe_attr(&page, "data-scrollby"), "0,0");
    assert_eq!(probe_attr(&page, "data-direct"), "0,0");
}

/// BUG-553 срез 61: снимок `--screenshot` перед растеризацией шлёт `load` и гонит
/// двойной `requestAnimationFrame`, поэтому страница, меняющая DOM из
/// `<body onload>`, `window.onload` или rAF, снимается уже после правки (reftest-ы
/// `css-gaps/*repaint-on-*`). Страница без скриптов layout не пересчитывает.
#[cfg(feature = "v8")]
#[test]
fn screenshot_settle_runs_load_and_raf_then_relayouts() {
    let height = |html: &str| {
        let mut page = parse_and_layout_for_test(html);
        let before = page.layout.rect.height;
        crate::dump_mode::settle_after_load(&mut page, Size::new(1024.0, 20.0));
        (before, page.layout.rect.height)
    };
    let grow = "document.getElementById('a').style.height='1000px';";
    let (before, after) = height(&format!(
        "<!DOCTYPE html><body style='margin:0' onload=\"{grow}\"><div id=a style='height:10px'></div></body>"
    ));
    assert!(after >= 1000.0, "<body onload>: {before} -> {after}");
    let (before, after) = height(&format!(
        "<!DOCTYPE html><body style='margin:0'><div id=a style='height:10px'></div>         <script>window.addEventListener('load',()=>{{{grow}}})</script></body>"
    ));
    assert!(after >= 1000.0, "window load: {before} -> {after}");
    let (before, after) = height(&format!(
        "<!DOCTYPE html><body style='margin:0'><div id=a style='height:10px'></div>         <script>requestAnimationFrame(()=>requestAnimationFrame(()=>{{{grow}}}))</script></body>"
    ));
    assert!(after >= 1000.0, "double rAF: {before} -> {after}");
    let (before, after) = height("<!DOCTYPE html><body style='margin:0'><div id=a style='height:10px'></div></body>");
    assert_eq!(before, after);
}

/// BUG-1451: `el.focus()` из скрипта страницы доходит до снимка `--screenshot` —
/// `:focus`/`:focus-within` применяются (раньше запрос фокуса не дренировался, и
/// стиль не появлялся ни у самого элемента, ни у предка).
#[cfg(feature = "v8")]
#[test]
fn screenshot_settle_applies_focus_requested_by_script() {
    let height = |css: &str| {
        let mut page = parse_and_layout_for_test(&format!(
            "<!DOCTYPE html><style>#f{{height:10px}}{css}</style><body style='margin:0'>             <div id=t><div id=f tabindex=0></div></div>            <script>document.getElementById('f').focus()</script></body>"
        ));
        crate::dump_mode::settle_after_load(&mut page, Size::new(1024.0, 20.0));
        page.layout.rect.height
    };
    assert!(height("#f:focus{height:300px}") >= 300.0, ":focus");
    assert!(height("#t:focus-within #f{height:300px}") >= 300.0, ":focus-within");
    assert!(height("#f:hover{height:300px}") < 300.0);
}

/// WPT-RUN-15: `<html class="reftest-wait">` держит снимок, пока страница сама не снимет
/// класс — из `setTimeout`, цепочки rAF, обработчика `TestRendered` или вложенной
/// комбинации. Без класса таймер не ждётся (снимок «как есть», как и раньше).
#[cfg(feature = "v8")]
#[test]
fn screenshot_settle_waits_for_reftest_wait_class() {
    let height = |attrs: &str, script: &str| {
        let mut page = parse_and_layout_for_test(&format!(
            "<!DOCTYPE html><html {attrs}><body style='margin:0'>\
             <div id=a style='height:10px'></div><script>{script}</script></body></html>"
        ));
        crate::dump_mode::settle_after_load(&mut page, Size::new(1024.0, 20.0));
        page.layout.rect.height
    };
    let grow_done = "document.getElementById('a').style.height='500px';\
                     document.documentElement.classList.remove('reftest-wait');";
    let wait = "class=reftest-wait";
    assert!(height(wait, &format!("setTimeout(()=>{{{grow_done}}},60)")) >= 500.0, "setTimeout");
    assert!(
        height(
            wait,
            &format!("requestAnimationFrame(()=>setTimeout(()=>requestAnimationFrame(()=>{{{grow_done}}}),30))")
        ) >= 500.0,
        "rAF + setTimeout + rAF"
    );
    assert!(
        height(
            wait,
            &format!("document.documentElement.addEventListener('TestRendered',()=>{{{grow_done}}})")
        ) >= 500.0,
        "TestRendered"
    );
    // Без класса таймер не ждётся.
    assert!(height("", &format!("setTimeout(()=>{{{grow_done}}},60)")) < 500.0);
}

/// BUG-1120: внешний `<script defer src>` исполняется после конца разбора —
/// после инлайнового скрипта из конца `<body>` и до `DOMContentLoaded`, в
/// порядке документа вместе с модулями (HTML LS §4.12.1.1 шаг 31, §13.2.7
/// шаг 5). Оба репро заявки: khanacademy/coursera читают в defer-бандле
/// данные, которые задаёт хвостовой инлайн.
#[cfg(feature = "v8")]
#[test]
fn external_defer_script_runs_after_parsing_before_dom_content_loaded() {
    let dir = std::env::temp_dir();
    std::fs::write(
        dir.join("bug1120_defer_a.js"),
        "LOG.push('defer:' + (typeof window.DATA));",
    )
    .expect("defer_a.js");
    std::fs::write(dir.join("bug1120_defer_d.js"), "LOG.push('defer-d');").expect("defer_d.js");
    std::fs::write(dir.join("bug1120_sync.js"), "LOG.push('sync-ext');").expect("sync.js");

    let page = parse_and_layout_for_test(
        "<html><head><script>window.LOG = [];</script>\
         <script defer src='bug1120_defer_a.js'></script>\
         </head><body><div>content</div>\
         <script>LOG.push('inline-end-of-body'); window.DATA = {ok: true};</script>\
         <script>document.addEventListener('DOMContentLoaded', function () {\
         LOG.push('DCL'); document.documentElement.setAttribute('data-log', LOG.join(','));\
         });</script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-log"), "inline-end-of-body,defer:object,DCL");

    let page = parse_and_layout_for_test(
        "<html><head><script>window.LOG = ['inline-head'];</script>\
         <script defer src='bug1120_defer_d.js'></script>\
         <script type='module'>LOG.push('module');</script>\
         <script defer async src='bug1120_sync.js'></script>\
         </head><body>\
         <script>LOG.push('inline-tail');\
         document.addEventListener('DOMContentLoaded', function () {\
         document.documentElement.setAttribute('data-log', LOG.join(','));\
         });</script></body></html>",
    );
    assert_eq!(
        probe_attr(&page, "data-log"),
        "inline-head,sync-ext,inline-tail,defer-d,module",
        "defer и модуль — в порядке документа после разбора; async-скрипт \
         пока исполняется в порядке документа"
    );
}

/// A `DOMContentLoaded` handler sees geometry that includes what the scripts
/// themselves changed — the snapshot is re-derived after they run, not reused
/// from before them.
#[cfg(feature = "v8")]
#[test]
fn dom_content_loaded_handler_sees_post_script_geometry() {
    let page = parse_and_layout_for_test(
        "<html><head><style>#t{width:100px;height:50px}</style></head>\
         <body><div id=t>t</div>\
         <script>var s=document.createElement('style');\
         s.textContent='#t{width:250px;height:70px}';document.head.appendChild(s);\
         document.addEventListener('DOMContentLoaded',function(){\
         var e=document.getElementById('t');var r=e.getBoundingClientRect();\
         document.documentElement.setAttribute('data-r',r.width+'x'+r.height);});</script>\
         </body></html>",
    );
    assert_eq!(probe_attr(&page, "data-r"), "250x70");
}

/// GAP-CSPENF срез 37: a script that creates a new element with a
/// `style=""` attribute — without touching any `<style>`/`<link>` — must
/// still have that attribute checked against `style-src-attr`. Before this
/// slice `style_attr_csp_blocked` was only re-derived when
/// `scripts_changed_css` fired (срез 23's own trigger); a script-created
/// node with an inline `style=""` and no stylesheet mutation left the
/// pre-script (empty, since the node didn't exist yet) snapshot in place, so
/// its forbidden inline style reached layout unblocked.
#[cfg(feature = "v8")]
#[test]
fn script_created_style_attr_is_csp_checked_without_stylesheet_touch() {
    let page = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"style-src-attr 'none'\">\
         </head><body>\
         <script>var e=document.createElement('div');e.id='t';\
         e.setAttribute('style','color:rgb(255,0,0)');e.textContent='t';\
         document.body.appendChild(e);\
         document.addEventListener('DOMContentLoaded',function(){\
         document.documentElement.setAttribute('data-color',\
         getComputedStyle(e).getPropertyValue('color'));});</script>\
         </body></html>",
    );
    assert_ne!(
        probe_attr(&page, "data-color"), "rgb(255, 0, 0)",
        "style-src-attr 'none' must block a script-created node's style=\"\" \
         even though no <style>/<link> was touched"
    );
}

/// BUG-1181: a stylesheet request and an inline `<style>` report the
/// effective directive `style-src-elem` (CSP3 §6.8.2/§6.8.3), even when the
/// policy only has `style-src` — Chrome 153 does the same. Before the fix
/// both dispatches passed the literal `style-src`.
#[cfg(feature = "v8")]
#[test]
fn style_src_violations_report_style_src_elem() {
    let page = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"style-src 'none'\">\
         <script>document.addEventListener('securitypolicyviolation',function(e){\
         var h=document.documentElement;\
         h.setAttribute('data-spv',(h.getAttribute('data-spv')||'')+\
         e.violatedDirective+'/'+e.effectiveDirective+'/'+\
         (e.blockedURI==='inline'?'inline':'url')+';');});</script>\
         <link rel=stylesheet href=bug1181.css>\
         <style>p{color:red}</style>\
         </head><body><p>t</p></body></html>",
    );
    let spv = probe_attr(&page, "data-spv");
    assert!(spv.contains("style-src-elem/style-src-elem/url;"), "link: {spv}");
    assert!(spv.contains("style-src-elem/style-src-elem/inline;"), "style: {spv}");
    assert!(!spv.contains("style-src/"), "no bare style-src: {spv}");
}

/// BUG-1183: `style-src-elem` decides for `<style>`/`<link>` ahead of
/// `style-src` (CSP3 §6.8.4 fallback list), as in Chrome: `style-src-elem
/// 'none'` blocks both and reports `style-src-elem`; `style-src 'none';
/// style-src-elem 'unsafe-inline'` lets the `<style>` in. Before the fix the
/// gates asked `style-src` only. The page's final author sheet is the
/// witness — the parse-time `getComputedStyle` snapshot does not drop a
/// CSP-blocked `<style>` even under plain `style-src 'none'` (BUG-1184).
#[cfg(feature = "v8")]
#[test]
fn style_src_elem_decides_for_style_elements() {
    let blocked = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"style-src-elem 'none'\">\
         <script>document.addEventListener('securitypolicyviolation',function(e){\
         var h=document.documentElement;\
         h.setAttribute('data-spv',(h.getAttribute('data-spv')||'')+\
         e.violatedDirective+'/'+(e.blockedURI==='inline'?'inline':'url')+';');});</script>\
         <link rel=stylesheet href=bug1183.css>\
         <style>#t{color:rgb(0,0,255)}</style>\
         </head><body><p id=t>t</p></body></html>",
    );
    let spv = probe_attr(&blocked, "data-spv");
    assert!(spv.contains("style-src-elem/url;"), "link: {spv}");
    assert!(spv.contains("style-src-elem/inline;"), "style: {spv}");
    assert_eq!(blocked.rule_count, 0, "<style> must stay out of the author sheet");

    let allowed = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" \
         content=\"style-src 'none'; style-src-elem 'unsafe-inline'\">\
         <style>#t{color:rgb(0,0,255)}</style>\
         </head><body><p id=t>t</p></body></html>",
    );
    assert_eq!(allowed.rule_count, 1, "style-src-elem must win over style-src");
}

/// BUG-1183: a parser-inserted inline `<script>` is gated by `script-src-elem`
/// and reports it as the violated directive, like Chrome, even when the
/// policy only has `script-src`; `script-src-elem` set alongside
/// `script-src 'none'` lets the script run. Before the fix the gate asked
/// `script-src` and the event said `script-src`.
#[cfg(feature = "v8")]
#[test]
fn inline_script_is_gated_and_reported_as_script_src_elem() {
    let blocked = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'nonce-x'\">\
         <script nonce=x>document.addEventListener('securitypolicyviolation',function(e){\
         var h=document.documentElement;\
         h.setAttribute('data-spv',(h.getAttribute('data-spv')||'')+\
         e.violatedDirective+'/'+e.effectiveDirective+'/'+e.blockedURI+';');});</script>\
         <script>document.documentElement.setAttribute('data-ran','1');</script>\
         </head><body></body></html>",
    );
    assert_eq!(probe_attr(&blocked, "data-spv"), "script-src-elem/script-src-elem/inline;");
    assert_eq!(probe_attr(&blocked, "data-ran"), "");

    let elem_only = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"script-src-elem 'none'\">\
         <script>document.documentElement.setAttribute('data-ran','1');</script>\
         </head><body></body></html>",
    );
    assert_eq!(probe_attr(&elem_only, "data-ran"), "", "script-src-elem 'none' must block");

    let elem_wins = parse_and_layout_for_test(
        "<html><head>\
         <meta http-equiv=\"Content-Security-Policy\" \
         content=\"script-src 'none'; script-src-elem 'unsafe-inline'\">\
         <script>document.documentElement.setAttribute('data-ran','1');</script>\
         </head><body></body></html>",
    );
    assert_eq!(probe_attr(&elem_wins, "data-ran"), "1", "script-src-elem must win over script-src");
}

/// BUG-470: `prop in getComputedStyle(el)` used to be `false` for every
/// property, not just `float`/`clear` — the returned `Proxy({}, handler)`
/// had no `has` trap, so `in` fell through to `Reflect.has` on the empty
/// target object regardless of what `get` would have answered. `float`/
/// `clear` themselves were already in `computed_style_to_map` (since before
/// this bug was even filed); the gap was entirely in the `in` check WPT's
/// `assert_not_inherited()` starts with.
#[cfg(feature = "v8")]
#[test]
fn computed_style_in_operator_reports_known_properties() {
    let page = parse_and_layout_for_test(
        "<html><body><div id=t style='float:left'>t</div>\
         <script>var e=document.getElementById('t');var cs=getComputedStyle(e);\
         document.documentElement.setAttribute('data-float','float' in cs);\
         document.documentElement.setAttribute('data-clear','clear' in cs);\
         document.documentElement.setAttribute('data-bogus','__lumenBogusProp__' in cs);\
         document.documentElement.setAttribute('data-float-val',cs.getPropertyValue('float'));\
         </script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-float"), "true");
    assert_eq!(probe_attr(&page, "data-clear"), "true");
    assert_eq!(probe_attr(&page, "data-bogus"), "false");
    assert_eq!(probe_attr(&page, "data-float-val"), "left");
}

/// BUG-483 ч.2: `getComputedStyle()`'s `length`/`item(i)` were hardcoded
/// (`length` always `0`, `item()` always `''`) and there was no
/// `Symbol.iterator` at all, so the standard `for (let p of
/// getComputedStyle(el))` idiom threw `TypeError: ... is not iterable`
/// synchronously instead of enumerating the resolved property set the
/// `get`/`has` traps already answer individual lookups against.
#[cfg(feature = "v8")]
#[test]
fn computed_style_is_iterable_with_real_length_and_item() {
    let page = parse_and_layout_for_test(
        "<html><body><div id=t style='float:left'>t</div>\
         <script>var e=document.getElementById('t');var cs=getComputedStyle(e);\
         document.documentElement.setAttribute('data-len-positive',cs.length>0);\
         document.documentElement.setAttribute('data-item0-is-string',typeof cs.item(0)==='string');\
         var names=[];for(var p of cs){names.push(p);}\
         document.documentElement.setAttribute('data-iter-count-matches',names.length===cs.length);\
         document.documentElement.setAttribute('data-iter-has-float',names.indexOf('float')>=0);\
         </script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-len-positive"), "true");
    assert_eq!(probe_attr(&page, "data-item0-is-string"), "true");
    assert_eq!(probe_attr(&page, "data-iter-count-matches"), "true");
    assert_eq!(probe_attr(&page, "data-iter-has-float"), "true");
}

/// BUG-473: `CSSStyleDeclaration.cssText`/`getPropertyValue` used to
/// serialize declarations by naive `k+': '+v` concatenation — no trailing
/// `;`, no TRBL-longhand-to-shorthand collapsing, and (via the old raw-text
/// `cssText` getter) no normalization of a `var()` value's surrounding
/// whitespace. All three are exercised through one inline `style` attribute.
#[cfg(feature = "v8")]
#[test]
fn inline_style_serialization_collapses_shorthand_and_normalizes_text() {
    let page = parse_and_layout_for_test(
        "<html><body><div id=t style='margin-top:10px;margin-right:10px;\
         margin-bottom:10px;margin-left:10px;left:10px;font-size:var( --a )'>t</div>\
         <script>var e=document.getElementById('t');\
         document.documentElement.setAttribute('data-css-text',e.style.cssText);\
         document.documentElement.setAttribute('data-margin',e.style.getPropertyValue('margin'));\
         </script></body></html>",
    );
    let css_text = probe_attr(&page, "data-css-text");
    assert!(
        css_text.contains("margin: 10px;"),
        "shorthand not collapsed: {css_text}"
    );
    assert!(
        css_text.ends_with("font-size: var( --a );"),
        "trailing `;` missing or var() whitespace not preserved: {css_text}"
    );
    assert_eq!(probe_attr(&page, "data-margin"), "10px");
}

/// A `<style>` a script inserts still reaches the FIRST cascade: the CSS is
/// collected before the scripts now, so the pipeline has to notice the change
/// and rebuild. Asserted on the final layout, not on JS.
#[cfg(feature = "v8")]
#[test]
fn script_inserted_style_still_reaches_the_first_layout() {
    let page = parse_and_layout_for_test(
        "<html><head><style>#t{width:100px;height:50px}</style></head>\
         <body><div id=t>t</div>\
         <script>var s=document.createElement('style');\
         s.textContent='#t{width:250px;height:70px}';document.head.appendChild(s);</script>\
         </body></html>",
    );
    let mut found = None;
    let mut stack = vec![&page.layout];
    while let Some(b) = stack.pop() {
        if b.rect.width == 250.0 && b.rect.height == 70.0 {
            found = Some(b.rect);
            break;
        }
        stack.extend(b.children.iter());
    }
    assert!(found.is_some(), "script-inserted <style> did not reach the layout");
}

/// FONTLOAD-4: a synchronous top-level script's `document.fonts.size` sees
/// the page's `@font-face` rules immediately, not `0`. Before this fix,
/// population ran *after* `run_scripts_with_dom`, but the JS wrapper caches
/// its `FontFaceSet` snapshot on first touch — a script this early froze the
/// set empty for the page's whole life (same class of defect FONTLOAD-3
/// fixed for `InProcessSession`).
#[cfg(feature = "v8")]
#[test]
fn fontload4_document_fonts_sync_read_sees_font_face_rules() {
    let page = parse_and_layout_for_test(
        "<html><head><style>@font-face{font-family:'Probe';src:local('Arial')}</style></head>\
         <body><script>document.documentElement.setAttribute('data-sync',String(document.fonts.size));</script>\
         </body></html>",
    );
    assert_eq!(probe_attr(&page, "data-sync"), "1");
}

/// FONTLOAD-5: a `url()`-sourced `@font-face` rule (nothing resolves it
/// locally) is populated into `document.fonts` as `Loading`, not the
/// constructor's `Unloaded` default — a synchronous top-level
/// `document.fonts.ready.then(...)` (this whole track's target pattern) must
/// see it as pending from its very first touch, not as "nothing to wait
/// for" (`BUG-467`).
#[cfg(feature = "v8")]
#[test]
fn fontload5_url_sourced_face_is_populated_as_loading() {
    let page = parse_and_layout_for_test(
        "<html><head><style>@font-face{font-family:'Probe';src:url('missing.woff')}</style></head>\
         <body><script>document.documentElement.setAttribute('data-status', document.fonts.status);\
         </script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-status"), "loading");
}

/// FONTLOAD-5 guard: a rule with an unresolvable `local()` and no `url()`
/// fallback at all is never queued for any background fetch — marking it
/// `Loading` like the case above would leave `document.fonts.ready` pending
/// forever instead of fixing anything, so it must stay `Unloaded`.
#[cfg(feature = "v8")]
#[test]
fn fontload5_unresolvable_local_only_face_stays_unloaded() {
    let page = parse_and_layout_for_test(
        "<html><head><style>@font-face{font-family:'Probe';src:local('Nobody Has This Font')}\
         </style></head><body><script>var f; document.fonts.forEach(function(x){ f = x; });\
         document.documentElement.setAttribute('data-face-status', f.status);\
         </script></body></html>",
    );
    assert_eq!(probe_attr(&page, "data-face-status"), "unloaded");
}

// ── GAP-XMLDOC / BUG-786: XML-flavoured document detection ──────────────

#[test]
fn xml_flavoured_detects_xhtml_mime() {
    let base = ResourceBase::url_base("https://example.com/page".to_owned());
    assert!(is_xml_flavoured_document(Some("application/xhtml+xml"), &base));
    assert!(is_xml_flavoured_document(
        Some("application/xhtml+xml; charset=utf-8"),
        &base
    ));
}

#[test]
fn xml_flavoured_detects_svg_mime() {
    let base = ResourceBase::url_base("https://example.com/page".to_owned());
    assert!(is_xml_flavoured_document(Some("image/svg+xml"), &base));
}

#[test]
fn xml_flavoured_falls_back_to_extension_when_content_type_absent() {
    assert!(is_xml_flavoured_document(
        None,
        &ResourceBase::file_base(PathBuf::from("/tmp/reference/foo.xht"))
    ));
    assert!(is_xml_flavoured_document(
        None,
        &ResourceBase::url_base("https://example.com/test.xhtml".to_owned())
    ));
    assert!(is_xml_flavoured_document(
        None,
        &ResourceBase::url_base("https://example.com/icon.svg".to_owned())
    ));
}

#[test]
fn xml_flavoured_false_for_plain_html() {
    assert!(!is_xml_flavoured_document(
        Some("text/html; charset=utf-8"),
        &ResourceBase::url_base("https://example.com/page.html".to_owned())
    ));
    assert!(!is_xml_flavoured_document(
        None,
        &ResourceBase::url_base("https://example.com/page".to_owned())
    ));
}

// ── P3-viewtransnav срез 2: cross-document view transition opt-in ────────

fn origin_of(url: &str) -> lumen_network::Origin {
    let parsed = lumen_core::url::Url::parse(url).expect("valid test URL");
    lumen_network::Origin::from_url(&parsed).expect("non-opaque test origin")
}

#[test]
fn view_transition_opt_in_true_when_navigation_auto() {
    let sheet = lumen_css_parser::parse("@view-transition { navigation: auto; }");
    assert!(view_transition_navigation_opted_in(&sheet));
}

#[test]
fn view_transition_opt_in_false_when_navigation_none() {
    let sheet = lumen_css_parser::parse("@view-transition { navigation: none; }");
    assert!(!view_transition_navigation_opted_in(&sheet));
}

#[test]
fn view_transition_opt_in_false_when_rule_absent() {
    let sheet = lumen_css_parser::parse("h1 { color: red; }");
    assert!(!view_transition_navigation_opted_in(&sheet));
}

#[test]
fn view_transition_opt_in_last_rule_wins() {
    let sheet = lumen_css_parser::parse(
        "@view-transition { navigation: auto; } @view-transition { navigation: none; }",
    );
    assert!(!view_transition_navigation_opted_in(&sheet));
}

#[test]
fn mpa_view_transition_requires_both_documents_opted_in() {
    let same = origin_of("https://example.com/a");
    let other_same = origin_of("https://example.com/b");
    let opted_in = lumen_css_parser::parse("@view-transition { navigation: auto; }");
    let not_opted_in = lumen_css_parser::parse("h1 { color: red; }");

    assert!(mpa_view_transition_allowed(&same, &opted_in, &other_same, &opted_in));
    assert!(!mpa_view_transition_allowed(&same, &opted_in, &other_same, &not_opted_in));
    assert!(!mpa_view_transition_allowed(&same, &not_opted_in, &other_same, &opted_in));
}

#[test]
fn mpa_view_transition_rejects_cross_origin() {
    let a = origin_of("https://example.com/a");
    let b = origin_of("https://other.example/b");
    let opted_in = lumen_css_parser::parse("@view-transition { navigation: auto; }");

    assert!(!mpa_view_transition_allowed(&a, &opted_in, &b, &opted_in));
}

// ── P3-viewtransnav срез 3: navigation-boundary departure candidate ──────

#[test]
fn departure_candidate_true_when_outgoing_opted_in_same_origin() {
    let from = origin_of("https://example.com/a");
    let to = origin_of("https://example.com/b");
    let opted_in = lumen_css_parser::parse("@view-transition { navigation: auto; }");

    assert!(mpa_view_transition_departure_candidate(&from, &opted_in, &to));
}

#[test]
fn departure_candidate_false_when_outgoing_not_opted_in() {
    let from = origin_of("https://example.com/a");
    let to = origin_of("https://example.com/b");
    let not_opted_in = lumen_css_parser::parse("h1 { color: red; }");

    assert!(!mpa_view_transition_departure_candidate(&from, &not_opted_in, &to));
}

#[test]
fn departure_candidate_false_when_cross_origin() {
    let from = origin_of("https://example.com/a");
    let to = origin_of("https://other.example/b");
    let opted_in = lumen_css_parser::parse("@view-transition { navigation: auto; }");

    assert!(!mpa_view_transition_departure_candidate(&from, &opted_in, &to));
}

/// BUG-1156: `document.referrer` of a document fetched with a `Referer`
/// carries that value; without one it stays `''`.
#[cfg(feature = "v8")]
#[test]
fn bug1156_document_referrer_is_seeded_from_navigation_referer() {
    let html = "<html><body><script>document.documentElement.setAttribute('data-r', document.referrer);</script></body></html>";
    let with = parse_and_layout_with_referrer(html, Some("http://127.0.0.1:8767/a"));
    assert_eq!(probe_attr(&with, "data-r"), "http://127.0.0.1:8767/a");
    let without = parse_and_layout_for_test(html);
    assert_eq!(probe_attr(&without, "data-r"), "");
}

// ── LOAD-1: живое окно отдаёт страницу, не дожидаясь картинок ───────────

/// 1×1 PNG: достаточно, чтобы `decode_image` дал реальную картинку без сети.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const LOAD1_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// `IMAGE_CACHE` — процессный синглтон, а тесты идут параллельно: живой тест берёт адрес,
/// которого не касается ни один другой, иначе чужой декод оказался бы «уже в кэше».
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const LOAD1_LIVE_ONLY: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn load1_page(src: &str) -> String {
    format!("<html><body><img src=\"{src}\"><div style=\"background-image:url({src}?bg)\">x</div></body></html>")
}

/// `parse_and_layout` с настоящим `EventLoopProxy` (контекст хука живого окна) или без него.
#[cfg(windows)]
fn load1_parse(live: bool, det: deterministic::DetConfig, src: &str) -> crate::page_pipeline::ParsedPage {
    load1_parse_html(live, det, &load1_page(src))
}

#[cfg(windows)]
fn load1_parse_html(live: bool, det: deterministic::DetConfig, html: &str) -> crate::page_pipeline::ParsedPage {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    // Один цикл событий на процесс тестов: winit не даёт создать второй.
    static PROXY: std::sync::OnceLock<Mutex<EventLoopProxy<LoadEvent>>> = std::sync::OnceLock::new();
    let ctx = live.then(|| {
        let proxy = PROXY
            .get_or_init(|| {
                let event_loop = EventLoop::<LoadEvent>::with_user_event()
                    .with_any_thread(true)
                    .build()
                    .expect("event loop for the LOAD-1 test");
                let proxy = event_loop.create_proxy();
                // Цикл не запускаем, но и не роняем: прокси жив, пока жив он.
                std::mem::forget(event_loop);
                Mutex::new(proxy)
            })
            .lock()
            .unwrap()
            .clone();
        crate::dynamic_image_hook::DynamicImageHookCtx {
            generation: 0,
            dedup: Arc::default(),
            proxy,
            stream_builder: None,
            late_css: None,
        }
    });
    parse_and_layout(
        html.as_bytes(),
        Some("text/html"),
        &ResourceBase::file_base(std::env::temp_dir().join("load1.html")),
        &(Arc::new(StdoutEventSink) as Arc<dyn EventSink>),
        Size::new(1024.0, 720.0),
        &mut std::collections::HashSet::new(),
        None, None, None, None,
        &NullHyphenationProvider,
        lumen_core::CookieBannerMode::Off,
        det,
        false,
        None,
        false,
        None, None,
        None,
        lumen_core::ColorSpace::Srgb,
        false,
        &[],
        &std::collections::HashMap::new(),
        None,
        None,
        None,
        None,
        ctx,
        crate::compat_inject::CompatInject::none(),
    )
    .expect("pipeline must not fail on a well-formed page")
}

/// Headless (без `Lumen`) по-прежнему отдаёт страницу полностью загруженной.
#[cfg(windows)]
#[test]
fn load1_headless_page_waits_for_images() {
    let parsed = load1_parse(false, deterministic::DetConfig::default(), LOAD1_PNG);
    assert!(!parsed.images_deferred);
    assert!(
        parsed.images.iter().any(|(src, _)| src == LOAD1_PNG),
        "headless: <img> must be decoded before the page is returned"
    );
}

/// Живое окно: страница уходит без картинок, остальное доедет `ImageDecoded`.
#[cfg(windows)]
#[test]
fn load1_live_page_is_returned_before_images_arrive() {
    let parsed = load1_parse(true, deterministic::DetConfig::default(), LOAD1_LIVE_ONLY);
    assert!(parsed.images_deferred);
    // Тот же адрес, который headless-проход декодирует сразу: тут его никто не ждал.
    assert!(
        parsed.images.is_empty(),
        "live: nothing was decoded yet, the pipeline must not wait for the network: {:?}",
        parsed.images.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>()
    );
}

/// `--deterministic` (graphic_tests, gdigrab-снимки) остаётся полностью загруженным.
#[cfg(windows)]
#[test]
fn load1_deterministic_live_page_still_waits_for_images() {
    let det = deterministic::DetConfig { enabled: true, ..Default::default() };
    let parsed = load1_parse(true, det, LOAD1_PNG);
    assert!(!parsed.images_deferred);
    assert!(parsed.images.iter().any(|(src, _)| src == LOAD1_PNG));
}

#[test]
fn load1_window_load_waits_for_last_image_and_the_events_pass() {
    use crate::page_load::{unsettled_images, window_load_due};
    let requested: std::collections::HashSet<String> =
        ["a.png", "b.png", "c.png"].iter().map(|s| (*s).to_owned()).collect();
    let mut sizes: HashMap<String, (u32, u32)> = HashMap::new();
    let mut errors: std::collections::HashSet<String> = std::collections::HashSet::new();
    // RenderDone уже был, картинки ещё в пути: `load` не приходит.
    assert_eq!(unsettled_images(&requested, &sizes, &errors), 3);
    assert!(!window_load_due(true, false, 3, false, false, false));
    sizes.insert("a.png".into(), (1, 1));
    errors.insert("b.png".into());
    assert_eq!(unsettled_images(&requested, &sizes, &errors), 1);
    assert!(!window_load_due(true, true, 1, false, false, false));
    // Последняя осела, но проход, раздающий `load`/`error` картинкам, ещё не прошёл.
    sizes.insert("c.png".into(), (2, 2));
    assert_eq!(unsettled_images(&requested, &sizes, &errors), 0);
    assert!(!window_load_due(true, true, 0, false, false, false));
    // Проход прошёл: теперь окно получает `load`, и только раз.
    assert!(window_load_due(true, false, 0, false, false, false));
    assert!(!window_load_due(false, false, 0, false, false, false));
    // LOAD-1B: все картинки осели, но `<iframe>` ещё грузится — `load` ждёт и его.
    assert!(!window_load_due(true, false, 0, true, false, false));
    // LOAD-4: `<link>`-лист ещё в пути — `load` ждёт его (HTML LS §4.6.7).
    assert!(!window_load_due(true, false, 0, false, false, true));
}

/// LOAD-1B: живое окно отдаёт страницу без `<iframe>` (их грузит `Lumen::drive_deferred_frames`
/// после `RenderDone`), headless и `--deterministic` — по-прежнему с готовыми под-документами.
#[cfg(windows)]
#[test]
fn load1b_live_page_is_returned_before_iframes_load() {
    let html = "<html><body><p>host</p><iframe srcdoc=\"<p>child</p>\"></iframe></body></html>";
    let live = load1_parse_html(true, deterministic::DetConfig::default(), html);
    assert!(live.images_deferred);
    assert!(live.frames.is_empty(), "live: the pipeline must not wait for <iframe> documents");
    let headless = load1_parse_html(false, deterministic::DetConfig::default(), html);
    assert_eq!(headless.frames.len(), 1, "headless: sub-documents are loaded before the page is returned");
    let det = deterministic::DetConfig { enabled: true, ..Default::default() };
    let deterministic = load1_parse_html(true, det, html);
    assert_eq!(deterministic.frames.len(), 1, "--deterministic keeps the fully loaded page");
}

/// Cross-origin пиксели без CORS заражают canvas и на пути, который конвейер не ждал.
#[test]
fn load1_cross_origin_url_is_tainted_same_origin_is_not() {
    let base = ResourceBase::url_base("https://site.example/dir/page.html".to_owned());
    assert!(crate::subresources::is_cross_origin_url(&base, "https://cdn.example/a.png"));
    assert!(!crate::subresources::is_cross_origin_url(&base, "https://site.example/a.png"));
    assert!(!crate::subresources::is_cross_origin_url(&base, "a.png"));
    assert!(!crate::subresources::is_cross_origin_url(&base, "data:image/png;base64,AAAA"));
}

/// Парный к живому тесту выше: адрес декодируется (минуя `IMAGE_CACHE`, чтобы не подсадить живому
/// тесту готовый слот), так что пустой `images` у живого — результат отложенной загрузки.
#[cfg(windows)]
#[test]
fn load1_live_only_image_is_decodable() {
    let sink = Arc::new(StdoutEventSink) as Arc<dyn EventSink>;
    let decoded = crate::subresources::decode_image(
        LOAD1_LIVE_ONLY,
        &ResourceBase::file_base(std::env::temp_dir().join("load1.html")),
        &sink,
        None,
        lumen_core::ColorSpace::Srgb,
        lumen_network::ReferrerPolicy::default_policy(),
    );
    assert!(decoded.is_some());
}

/// LOAD-3A: стенд — отвечает скриптом `body` через `delay_ms`, считает запросы.
#[cfg(windows)]
fn load3a_server(delay_ms: u64, body: &'static str) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let hits = Arc::clone(&hits_srv);
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim() != "" {
                    line.clear();
                }
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (port, hits)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn load3a_page(port: u16) -> String {
    format!(
        "<html><head><title>t</title></head><body><p>x</p>\
         <script async src=\"http://127.0.0.1:{port}/a.js\"></script></body></html>"
    )
}

/// Живое окно: `async`-скрипт, который стенд отдаёт через 3 с, не задерживает возврат страницы;
/// потом он скачивается фоном, исполняется на JS-хэндле страницы, и `pending()` падает до нуля.
#[cfg(windows)]
#[test]
fn load3a_live_async_script_does_not_delay_the_page() {
    let (port, hits) = load3a_server(3000, "document.title = 'async-ran:' + document.currentScript.src.length;");
    let started = std::time::Instant::now();
    let parsed = load1_parse_html(true, deterministic::DetConfig::default(), &load3a_page(port));
    let returned_in = started.elapsed();
    assert!(
        returned_in < std::time::Duration::from_millis(2900),
        "async script must not hold the page: returned after {returned_in:?}"
    );
    let feed = parsed.async_scripts.clone().expect("live page has an async feed");
    assert_eq!(feed.pending(), 1);
    assert!(feed.take_ready().is_empty(), "the stand answers only after 3 s");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let ready = loop {
        let ready = feed.take_ready();
        if !ready.is_empty() || std::time::Instant::now() > deadline {
            break ready;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].external_ok, Some(true));
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "script is fetched once");
    #[cfg(feature = "v8")]
    {
        let js = parsed.js_ctx.as_ref().expect("page runtime");
        assert_eq!(js.eval_js_value("document.title").unwrap(), "\"t\"", "async body has not run yet");
        js.run_async_script(&ready[0]);
        let title = js.eval_js_value("document.title").unwrap();
        assert!(title.starts_with("\"async-ran:"), "currentScript names the async element: {title}");
    }
    feed.mark_executed(1);
    assert_eq!(feed.pending(), 0);
}

/// Headless и `--deterministic` не меняются: `async` идёт в порядке документа и ждётся до возврата.
#[cfg(windows)]
#[test]
fn load3a_headless_async_script_keeps_document_order() {
    let (port, _hits) = load3a_server(1000, "document.title = 'ran';");
    let started = std::time::Instant::now();
    let parsed = load1_parse_html(false, deterministic::DetConfig::default(), &load3a_page(port));
    assert!(started.elapsed() >= std::time::Duration::from_millis(1000));
    assert!(parsed.async_scripts.is_none());
    #[cfg(feature = "v8")]
    assert_eq!(parsed.js_ctx.as_ref().unwrap().eval_js_value("document.title").unwrap(), "\"ran\"");
}

/// `load` ждёт `async`-скрипт, `DOMContentLoaded` — нет (его уже доставил конвейер).
#[test]
fn load3a_window_load_waits_for_async_scripts() {
    use crate::page_load::window_load_due;
    assert!(!window_load_due(true, false, 0, false, true, false));
    assert!(window_load_due(true, false, 0, false, false, false));
}

// -- LOAD-3B: финальный проход не разбирает HTML второй раз -------------------

fn load3b_stream_builder(bytes: &[u8], chunk: usize) -> lumen_html_parser::IncrementalTreeBuilder {
    let mut b = lumen_html_parser::IncrementalTreeBuilder::new();
    for part in bytes.chunks(chunk) {
        b.feed_bytes(part);
    }
    b
}

fn load3b_build(
    bytes: &[u8],
    builder: Option<lumen_html_parser::IncrementalTreeBuilder>,
    xml: bool,
    allow: bool,
) -> (lumen_dom::Document, bool, String) {
    let encoding = lumen_encoding::detect(bytes, Some("text/html"));
    let source = lumen_encoding::decode(encoding, bytes);
    let (doc, handed_off) = crate::page_pipeline::build_document(bytes, encoding, &source, xml, allow, builder);
    let reference = format!("{:?}", lumen_html_parser::parse(&source));
    (doc, handed_off, reference)
}

#[test]
fn load3b_utf8_page_reuses_stream_builder_dom() {
    let html = "<!doctype html><title>Привет</title><body><p>Мир 🌍 <b>жирный</b><table><tr><td>x</td></table><script>var a = 1 < 2;</script>";
    // Чанк в 7 байт режет многобайтные символы посередине — как сетевые пакеты.
    let builder = load3b_stream_builder(html.as_bytes(), 7);
    let (doc, handed_off, reference) = load3b_build(html.as_bytes(), Some(builder), false, true);
    assert!(handed_off, "UTF-8 страница должна забрать дерево стриминга");
    assert_eq!(format!("{doc:?}"), reference, "DOM из builder-а отличается от повторного разбора");
}

#[test]
fn load3b_cp1251_page_falls_back_to_reparse() {
    let mut bytes = b"<meta charset=windows-1251><p>".to_vec();
    bytes.extend_from_slice(&[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]); // «Привет»
    let builder = load3b_stream_builder(&bytes, 5);
    let (doc, handed_off, reference) = load3b_build(&bytes, Some(builder), false, true);
    assert!(!handed_off, "не-UTF-8 документ стриминг декодирует неверно — нужен повторный разбор");
    assert_eq!(format!("{doc:?}"), reference);
    assert!(format!("{doc:?}").contains("Привет"));
}

#[test]
fn load3b_fallbacks_keep_previous_dom() {
    let html = "<p>текст</p>".as_bytes();
    // Builder разобрал не те байты.
    let other = load3b_stream_builder("<p>другое</p>".as_bytes(), 4);
    let (doc, handed_off, reference) = load3b_build(html, Some(other), false, true);
    assert!(!handed_off);
    assert_eq!(format!("{doc:?}"), reference);
    // Недокормленный builder (последний кусок не дошёл).
    let partial = load3b_stream_builder(&html[..html.len() - 3], 4);
    assert!(!load3b_build(html, Some(partial), false, true).1);
    // --deterministic / XML-вид / BOM / нет builder-а.
    let full = || load3b_stream_builder(html, 4);
    assert!(!load3b_build(html, Some(full()), false, false).1);
    assert!(!load3b_build(html, Some(full()), true, true).1);
    assert!(!load3b_build(html, None, false, true).1);
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(html);
    let (doc, handed_off, reference) = load3b_build(&bom, Some(load3b_stream_builder(&bom, 4)), false, true);
    assert!(!handed_off, "стриминг не срезает BOM, финальный декодер срезает");
    assert_eq!(format!("{doc:?}"), reference);
    // Невалидный UTF-8 (lossy-декодеры могут разойтись).
    let mut bad = b"<p>a".to_vec();
    bad.extend_from_slice(&[0xFF, 0xFE, 0x41]);
    bad.extend_from_slice(b"</p>");
    assert!(!load3b_build(&bad, Some(load3b_stream_builder(&bad, 3)), false, true).1);
}

#[test]
fn load3b_fingerprint_is_chunking_independent() {
    let data = "<div>Привет, мир</div>".as_bytes();
    for chunk in [1, 3, data.len()] {
        assert_eq!(
            load3b_stream_builder(data, chunk).fed_fingerprint(),
            lumen_html_parser::bytes_fingerprint(data),
            "chunk={chunk}"
        );
    }
}

// -- COMPAT-PACK-CSS: внедрение записей пакета в документ ------------------

/// Страница для проверок внедрения: авторский стиль бьёт пакет по специфичности,
/// баннеры различаются текстом.
const COMPAT_INJECT_HTML: &str =
    "<style>#t{font-size:12px}</style>\
     <div id=\"t\">x</div>\
     <div class=\"banner\">Мы используем печенье</div>\
     <div class=\"banner\">Обычный блок</div>";

#[cfg(feature = "v8")]
fn compat_inject_page(inject: crate::compat_inject::CompatInject) -> crate::page_pipeline::ParsedPage {
    parse_and_layout_with_compat(COMPAT_INJECT_HTML, None, inject)
}

/// Приёмка COMPAT-PACK-CSS: запись css меняет вычисленный стиль целевого
/// элемента — изолированная таблица пакета идёт после авторских листов.
#[cfg(feature = "v8")]
#[test]
fn compat_css_overrides_authored_style_of_target_element() {
    let inject = crate::compat_inject::CompatInject {
        css: "#t{font-size:40px}".into(),
        night_css: String::new(),
        hide_banners: Vec::new(),
        identity: None,
    };
    let page = compat_inject_page(inject);
    let doc = page.document.lock().expect("document lock");
    let snap = lumen_layout::selector_query::computed_style_by_selector(&page.layout, &doc, "#t")
        .expect("box for #t");
    assert_eq!(snap.font_size, 40.0);
}

/// Тот же документ без записи: авторский стиль остаётся, баннеры не тронуты.
#[cfg(feature = "v8")]
#[test]
fn without_compat_entry_authored_style_stands() {
    let page = compat_inject_page(crate::compat_inject::CompatInject::none());
    let doc = page.document.lock().expect("document lock");
    let snap = lumen_layout::selector_query::computed_style_by_selector(&page.layout, &doc, "#t")
        .expect("box for #t");
    assert_eq!(snap.font_size, 12.0);
    let ids = lumen_layout::selector_query::query_all(&doc, "div.banner");
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|&id| doc.get(id).get_attr("style").is_none()));
}

/// Приёмка COMPAT-PACK-CSS: hide_banner скрывает элемент только при совпадении
/// текста записи.
#[cfg(feature = "v8")]
#[test]
fn compat_hide_banner_hides_only_matching_text() {
    let inject = crate::compat_inject::CompatInject {
        css: String::new(),
        night_css: String::new(),
        hide_banners: vec![(".banner".into(), "печенье".into())],
        identity: None,
    };
    let page = compat_inject_page(inject);
    let doc = page.document.lock().expect("document lock");
    let ids = lumen_layout::selector_query::query_all(&doc, "div.banner");
    assert_eq!(ids.len(), 2);
    let styles: Vec<Option<String>> =
        ids.iter().map(|&id| doc.get(id).get_attr("style").map(str::to_owned)).collect();
    assert!(styles[0].as_deref().unwrap_or("").contains("display:none"), "с текстом — скрыт");
    assert!(styles[1].is_none(), "без текста записи — не тронут");
}

// -- LOAD-9: одна экранная раскладка на неизменный DOM -----------------------

/// Скрипт отработал, но ничего не поменял — экранная фаза берёт дерево
/// скриптового прохода, второго полного layout-а нет.
#[cfg(feature = "v8")]
#[test]
fn load9_unchanged_dom_costs_one_layout() {
    let page = parse_and_layout_for_test(
        "<!doctype html><html><body><p>hi</p><script>window.__ran = 1;</script></body></html>",
    );
    assert_eq!(page.layout_passes, 1, "same DOM after the script pass — one layout");
}

/// Скрипт мутировал DOM — проход после скриптов строится и становится
/// экранным (без изменений после него второго прохода нет).
#[cfg(feature = "v8")]
#[test]
fn load9_script_mutation_reuses_post_script_layout() {
    let page = parse_and_layout_for_test(
        "<!doctype html><html><body><p>hi</p>\
         <script>document.body.appendChild(document.createElement('div'));</script></body></html>",
    );
    assert_eq!(page.layout_passes, 2, "script pass + post-script pass, no third");
}

/// `DOMContentLoaded`-обработчик дописал узел — дерево скриптового прохода
/// устарело, экранный проход обязателен.
#[cfg(feature = "v8")]
#[test]
fn load9_dom_content_loaded_mutation_forces_screen_layout() {
    let page = parse_and_layout_for_test(
        "<!doctype html><html><body><p>hi</p><script>\
         document.addEventListener('DOMContentLoaded', () => {\
           document.body.appendChild(document.createElement('div'));\
         });</script></body></html>",
    );
    assert_eq!(page.layout_passes, 2, "pre-script pass + screen pass after the handler");
}

