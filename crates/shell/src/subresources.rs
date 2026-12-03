//! Page subresources fetched by the load pipeline after the document is parsed:
//! `<track>` WebVTT text, `background-image: url(...)` bitmaps, `@font-face`
//! sources and the eager `<img src>` pass (fetch + decode, batch SH-3d).
//!
//! Kept apart from [`crate::tracks`], which is deliberately network-free (its
//! fetching is abstracted behind a closure so the cue logic stays unit-testable)
//! — everything here talks to the network through [`ResourceBase`].
//!
//! Moved out of `main.rs` by the SPLIT track (batches SH-3c, SH-3d); behaviour
//! and signatures are unchanged.

use crate::*;

/// `(decoded background images, `(resolved URL, violating policy's raw text)`
/// for every `img-src`-blocked one)` — [`fetch_and_decode_background_images`]'s
/// return shape, named to keep that signature under clippy's
/// `type_complexity` threshold (срез 56 added the policy text half of the
/// blocked pair). Срез 58: a URL blocked by several independent policies at
/// once (CSP3 §3.4) appears as several entries, one per violated policy's
/// text — the block itself still happens once, only the report count grows.
type BackgroundImagesOutcome = (Vec<(String, Arc<lumen_image::Image>)>, Vec<(String, String)>);

/// P3-webvtt срез 3: фетчит текст `.vtt` по `src` из `<track>` (файл или URL).
/// `None` — ресурс не скачался; страница продолжает жить без субтитров.
///
/// GAP-REFERRER срез 5: `referrer_policy` — документа-владельца `<track>`
/// (`document_referrer_policy`), вместо дефолта проекта — тот же приём, что
/// срезы 3/4 уже дали остальным parser-driven подресурсам.
pub(crate) fn fetch_vtt_text(
    src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Option<String> {
    match base.resolve(src) {
        ResolvedResource::File(path) => std::fs::read_to_string(&path).ok(),
        ResolvedResource::Url(url) => {
            use lumen_core::url::Url;
            use lumen_network::RequestDestination;
            let sub_url = Url::parse(&url).ok()?;
            let client =
                base.http_client_for_subresource_with_policy(sink.clone(), cookie_jar, referrer_policy);
            let bytes = client
                .fetch_subresource(&sub_url, RequestDestination::Media)
                .ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

/// Скачивает и декодирует все `background-image: url(...)` из готового
/// layout-дерева. Дубликаты URL фильтруются на стороне layout
/// (`collect_background_image_requests`). Ошибки скачивания / декодирования
/// логируются в stderr — battle-tested fail-soft: битая bg-картинка не валит
/// страницу, renderer всё равно отобразит background-color поверх.
///
/// GAP-CSPENF срез 18: `csp_gate` — политика top-level документа (то же
/// `document_csp_policy`, что срезы 4/7/17 уже передают своим вызовам), если
/// она есть. URL, запрещённый `img-src`/`default-src`, не доходит до
/// `fetch_image_bytes` вовсе (тот же принцип «ни одного исходящего байта») и
/// вместо этого попадает во второй элемент возврата — резолвленный URL плюс
/// текст ИМЕННО нарушенной политики (срез 56) для отложенного
/// `securitypolicyviolation` (эта функция запускается до layout, поэтому у
/// вызывающей стороны есть URL и до, и после фетча — здесь удобнее вернуть уже
/// резолвленный, раз gate его всё равно резолвит; политика захватывается тут
/// же, а не пересчитывается заново в точке диспатча).
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_and_decode_background_images(
    layout: &LayoutBox,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    target: lumen_core::ColorSpace,
    csp_gate: Option<(&[lumen_network::csp::CspPolicy], Option<&lumen_network::Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
    // LOAD-1: в живом окне фоны не ждут сети — их докачивает
    // `Lumen::spawn_dynamic_background_image_loads` после `RenderDone`. Здесь остаются
    // только `shape-outside: url()` (раскладка не может ждать пикселей) и CSP-проверка
    // всех URL, чтобы `securitypolicyviolation` ушёл как раньше.
    defer_plain: bool,
) -> BackgroundImagesOutcome {
    // DPR 1.0 — тот же, что у `build_display_list_ordered` (обёртка без dpr),
    // иначе выбранный здесь кандидат `image-set()` не совпал бы с ключом,
    // который эмиттер кладёт в `DrawBackgroundImage.src`.
    let mut urls = lumen_layout::collect_background_image_requests(layout, 1.0);
    // CSS Shapes L1 §6.2: `shape-outside: url()` images ride the same fetch (CSP,
    // cache, referrer policy); the caller turns them into alpha planes instead of
    // painting them ([`report_shape_images`](crate::page_shape_images)).
    let shape_urls = lumen_layout::collect_shape_image_requests(layout);
    for url in &shape_urls {
        if !urls.contains(url) {
            urls.push(url.clone());
        }
    }
    // Параллельная загрузка+декодирование, порядок сохраняем (ключи уникальны).
    let outcomes = parallel_map(&urls, |_, url| {
        // BUG-692: `upgrade-insecure-requests` переписывает схему ДО гейта
        // `img-src` (Fetch §4.1 шаг 5 < шаг 6); ключ кэша остаётся сырым
        // `url`, меняется только адрес запроса.
        let mut upgraded: Option<String> = None;
        if let Some((policy, self_origin)) = csp_gate {
            let resolved = base.resolve(url);
            let abs = match &resolved {
                ResolvedResource::Url(u) => u.clone(),
                ResolvedResource::File(p) => p.display().to_string(),
            };
            upgraded = crate::csp_enforce::upgrade_insecure_url(policy, &abs);
            let abs = upgraded.clone().unwrap_or(abs);
            // Срез 58: report one text per independently violated policy
            // (CSP3 §7.8/§3.4) — the fetch stays blocked once regardless.
            let violated = crate::csp_enforce::violating_fetch_policy(
                policy, &lumen_network::csp::CspDirective::ImgSrc, &abs, self_origin,
            );
            if !violated.is_empty() {
                return Err((abs, violated.into_iter().map(str::to_owned).collect::<Vec<_>>()));
            }
        }
        if defer_plain && !shape_urls.contains(url) {
            return Ok(None);
        }
        let Some(image) = decode_background_image(
            image_cache::IMAGE_CACHE.current_generation(),
            url,
            upgraded.as_deref().unwrap_or(url),
            base,
            sink,
            cookie_jar.clone(),
            target,
            referrer_policy,
        ) else {
            return Ok(None);
        };
        Ok(Some((url.clone(), image)))
    });
    let mut decoded = Vec::new();
    let mut blocked = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(Some(pair)) => decoded.push(pair),
            Ok(None) => {}
            // Срез 58: flatten "one URL, several violated policies" into
            // one `(url, text)` entry per policy — the existing dispatch
            // loop at the call site already fires one event per entry.
            Err((url, texts)) => {
                for text in texts {
                    blocked.push((url.clone(), text));
                }
            }
        }
    }
    (decoded, blocked)
}

/// Одна картинка фона через общий кэш декодов (`IMAGE_CACHE`, BUG-172).
///
/// BUG-1117: через кэш, а не мимо него, чтобы ранний старт
/// ([`spawn_background_image_prefetch`]), финальный проход
/// ([`fetch_and_decode_background_images`]) и пост-релейаутный
/// (`spawn_dynamic_background_image_loads`) делили один запрос и один декод.
/// Слот заполняется тем же `decode_image`, что у `<img>`: картинка с тем же URL
/// может быть и фоном, и `<img>`, и если слот займёт фон (он теперь стартует
/// раньше), анимированный GIF у `<img>` не должен превратиться в статичный.
/// Фону достаётся первый кадр — как и раньше.
#[allow(clippy::too_many_arguments)] // docs/how-to-work/lint-policy.md §10
pub(crate) fn decode_background_image(
    generation: u64,
    url: &str,
    fetch_url: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    target: lumen_core::ColorSpace,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Option<Arc<lumen_image::Image>> {
    let decoded = image_cache::IMAGE_CACHE.get_or_decode(generation, url, || {
        decode_image(fetch_url, base, sink, cookie_jar, target, referrer_policy)
    })?;
    Some(match decoded {
        image_cache::DecodedImage::Static(image) => image,
        image_cache::DecodedImage::Animated { first, .. } => first,
    })
}

/// Вход раннего старта фоновых картинок ([`spawn_background_image_prefetch`]).
pub(crate) struct BackgroundPrefetch {
    /// URL-ы в том виде, в каком их знает эмиттер (ключ кэша декодов).
    pub(crate) urls: Vec<String>,
    /// Эффективная база документа — та же, что получит финальный проход.
    pub(crate) base: ResourceBase,
    pub(crate) sink: Arc<dyn EventSink>,
    pub(crate) cookie_jar: Option<DocCookieJar>,
    pub(crate) target: lumen_core::ColorSpace,
    /// Политика CSP документа и его origin — заблокированный `img-src` URL не
    /// уходит в сеть и здесь; событие о нарушении шлёт финальный проход.
    pub(crate) csp: Option<(Vec<lumen_network::csp::CspPolicy>, Option<lumen_network::Origin>)>,
    pub(crate) referrer_policy: lumen_network::ReferrerPolicy,
}

/// BUG-1117: запустить загрузку фоновых картинок, не дожидаясь layout.
///
/// Раньше URL-ы `background-image` собирались только из финального дерева
/// боксов, а оно строится после загрузки всех `<img>` (их intrinsic-размеры
/// нужны layout-у), поэтому фон всегда шёл последней волной. Фон размеры
/// боксов не меняет, так что хватает каскада: вызывающая сторона берёт URL-ы из
/// уже посчитанного до этого момента layout-а (или из каскада) и запускает их
/// здесь, в отдельном потоке — параллельно с `<img>`. Результат ложится в
/// `IMAGE_CACHE`; финальный проход находит его там (или ждёт незавершённый
/// слот) и в сеть второй раз не идёт.
pub(crate) fn spawn_background_image_prefetch(job: BackgroundPrefetch) {
    if job.urls.is_empty() {
        return;
    }
    let generation = image_cache::IMAGE_CACHE.current_generation();
    let spawned = std::thread::Builder::new().name("lumen-bg-prefetch".to_owned()).spawn(move || {
        parallel_map(&job.urls, |_, url| {
            let mut upgraded: Option<String> = None;
            if let Some((policy, self_origin)) = &job.csp {
                let abs = match job.base.resolve(url) {
                    ResolvedResource::Url(u) => u,
                    ResolvedResource::File(p) => p.display().to_string(),
                };
                upgraded = crate::csp_enforce::upgrade_insecure_url(policy, &abs);
                let abs = upgraded.clone().unwrap_or(abs);
                if !crate::csp_enforce::violating_fetch_policy(
                    policy, &lumen_network::csp::CspDirective::ImgSrc, &abs, self_origin.as_ref(),
                )
                .is_empty()
                {
                    return;
                }
            }
            let _ = decode_background_image(
                generation,
                url,
                upgraded.as_deref().unwrap_or(url),
                &job.base,
                &job.sink,
                job.cookie_jar.clone(),
                job.target,
                job.referrer_policy,
            );
        });
    });
    if let Err(err) = spawned {
        // Не страшно: финальный проход загрузит фон сам, как до BUG-1117.
        eprintln!("не удалось запустить ранний старт фоновых картинок: {err}");
    }
}

/// Загружает шрифты из @font-face правил таблицы стилей в `FontRegistry`.
///
/// Для каждого `FontFaceRule` перебирает `src:` источники в порядке (CSS §4.1:
/// первый успешный wins). `local()` пропускается — `SystemFontIndex` уже
/// покрывает системные шрифты. `url()` загружается так же, как изображения.
/// WOFF/WOFF2 прозрачно декодируются в sfnt перед регистрацией.
///
/// Ошибки загрузки/декодирования отдельных источников не фатальны: пишутся в
/// stderr и переходим к следующему источнику.
/// Convert a FontFaceRule from the CSS parser to a DOM FontFace object.
pub(crate) fn rule_to_font_face(rule: &lumen_css_parser::FontFaceRule) -> lumen_dom::FontFace {
    use lumen_css_parser::FontFaceSourceKind;

    let src_parts: Vec<String> = rule
        .sources
        .iter()
        .map(|src| {
            let kind_str = match src.kind {
                FontFaceSourceKind::Url => "url",
                FontFaceSourceKind::Local => "local",
            };
            format!("{}(\"{}\")", kind_str, src.value)
        })
        .collect();
    let src_str = src_parts.join(", ");

    lumen_dom::FontFace::new(
        rule.family.clone(),
        rule.style.as_deref().unwrap_or("normal").to_string(),
        rule.weight.as_deref().unwrap_or("400").to_string(),
        rule.stretch.clone(),
        rule.unicode_range.clone(),
        src_str,
    )
    .with_extended_descriptors(lumen_dom::FontFaceExtendedDescriptors {
        feature_settings: rule.feature_settings.clone(),
        variation_settings: rule.variation_settings.clone(),
        display: rule.display.clone(),
        ascent_override: rule.ascent_override.clone(),
        descent_override: rule.descent_override.clone(),
        line_gap_override: rule.line_gap_override.clone(),
        size_adjust: rule.size_adjust.clone(),
    })
}

/// PH3-19: загружает @font-face правила, разделяя источники на два прохода:
/// 1. `local()` — синхронно (системные шрифты уже в памяти), результат в `registry`.
/// 2. `url()` — возвращается как `Vec<PendingWebFont>` для фоновой загрузки;
///    первый layout строится на fallback (bundled Inter), web-шрифты приходят позже
///    через `LoadEvent::FontLoaded` и вызывают relayout (FOUT-swap).
///
/// CSS Fonts L4 §4.1: источники в каждом `@font-face` пробуются по порядку;
/// первый успешный `local()` выигрывает и url()-источники этого правила пропускаются.
pub(crate) fn load_font_faces(
    font_faces: &[lumen_css_parser::FontFaceRule],
    _base: &ResourceBase,
    _sink: &Arc<dyn EventSink>,
    _cookie_jar: Option<DocCookieJar>,
) -> (lumen_font::FontRegistry, Vec<PendingWebFont>) {
    use lumen_css_parser::FontFaceSourceKind;
    use lumen_core::FontStyle;

    let registry = lumen_font::FontRegistry::new();
    let mut pending: Vec<PendingWebFont> = Vec::new();

    for rule in font_faces {
        if rule.family.is_empty() || rule.sources.is_empty() {
            continue;
        }

        let weight = parse_font_weight(rule.weight.as_deref());
        let style = rule
            .style
            .as_deref()
            .and_then(FontStyle::parse_keyword)
            .unwrap_or(FontStyle::Normal);
        // CSS Fonts L4 §4.5: дескриптор `font-stretch` правила участвует в
        // подборе `local()`-источника — `@font-face { src: local("Arial");
        // font-stretch: condensed }` обязан взять узкий face семейства, а не
        // обычный. Диапазон из двух значений сводится к первому (`parse`).
        let stretch = rule
            .stretch
            .as_deref()
            .and_then(lumen_layout::FontStretch::parse)
            .unwrap_or(lumen_layout::FontStretch::NORMAL)
            .as_percent();

        let mut local_resolved = false;
        for src in &rule.sources {
            if src.kind == FontFaceSourceKind::Local {
                // CSS Fonts L4 §4.1 + §4.3: try local() first; case-insensitive
                // match against system fonts. First hit wins the whole rule.
                if let Some(bytes) = registry.resolve_local_bytes(&src.value, weight, style, stretch) {
                    eprintln!(
                        "@font-face загружен: «{}» weight={} src={} (local)",
                        rule.family, weight, src.value,
                    );
                    let ranges = rule
                        .unicode_range
                        .as_deref()
                        .map(lumen_font::parse_unicode_ranges)
                        .unwrap_or_default();
                    // CSS Fonts L4 §14 (FONTLOAD-17, BUG-467): overrides применяются
                    // к face-у независимо от того, откуда взяты байты (local()/url()) —
                    // те же дескрипторы, что `load_font_faces` кладёт в `PendingWebFont`
                    // ниже для url()-ветки.
                    let ascent_override = rule.ascent_override.as_deref()
                        .and_then(lumen_font::parse_metric_override_percent);
                    let descent_override = rule.descent_override.as_deref()
                        .and_then(lumen_font::parse_metric_override_percent);
                    let size_adjust = rule.size_adjust.as_deref()
                        .and_then(lumen_font::parse_metric_override_percent);
                    let line_gap_override = rule.line_gap_override.as_deref()
                        .and_then(lumen_font::parse_metric_override_percent);
                    // FONTLOAD-20 (BUG-467): font-variation-settings дескриптор —
                    // те же местa разбора/проводки, что четыре override-дескриптора
                    // выше, но список осей вместо одного `Option<f32>`.
                    let variation_settings = rule.variation_settings.as_deref()
                        .map(lumen_font::parse_variation_settings)
                        .unwrap_or_default();
                    registry.register_from_bytes(
                        &rule.family, weight, style, &ranges, bytes,
                        ascent_override, descent_override, size_adjust, line_gap_override,
                        variation_settings,
                    );
                    local_resolved = true;
                    break;
                }
            }
        }
        if local_resolved {
            continue;
        }

        // No local() succeeded — queue the first url() source for async fetch.
        if let Some(url_src) = rule.sources.iter().find(|s| s.kind == FontFaceSourceKind::Url) {
            pending.push(PendingWebFont {
                family: rule.family.clone(),
                weight,
                style,
                unicode_range_str: rule.unicode_range.clone(),
                ascent_override_str: rule.ascent_override.clone(),
                descent_override_str: rule.descent_override.clone(),
                size_adjust_str: rule.size_adjust.clone(),
                line_gap_override_str: rule.line_gap_override.clone(),
                variation_settings_str: rule.variation_settings.clone(),
                url: url_src.value.clone(),
            });
        }
    }

    (registry, pending)
}

/// Парсит `font-weight` дескриптор @font-face: ключевые слова + числа.
/// Диапазоны (`400 700`) — берём первое значение. Default: 400.
pub(crate) fn parse_font_weight(s: Option<&str>) -> u16 {
    let Some(s) = s else { return 400 };
    match s.trim() {
        "normal" => 400,
        "bold" => 700,
        other => other
            .split_ascii_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(400),
    }
}

/// LOAD-1: чужой ли origin у `raw_url` (разрешённого против `base`) относительно документа.
/// Тот же критерий, что `is_cross_origin` в [`fetch_and_decode_images`]: непрозрачный origin
/// документа и схемы без origin (`data:`, `blob:`) не заражают.
pub(crate) fn is_cross_origin_url(base: &ResourceBase, raw_url: &str) -> bool {
    let Some(self_origin) = base.origin() else { return false };
    let Ok(parsed) = lumen_core::url::Url::parse(&base.resolve_str(raw_url)) else { return false };
    match lumen_network::Origin::from_url(&parsed) {
        Ok(origin) => !self_origin.same_origin(&origin),
        Err(_) => false,
    }
}

/// Обходит DOM через `lumen_layout::collect_image_requests` — picker учитывает
/// `<picture>`/`srcset`/`sizes`, поэтому ключ совпадает с тем, что layout
/// эмитит в `DisplayCommand::DrawImage.src`. Для каждого запроса скачивает
/// байты и декодирует через `lumen_image::decode` (PNG/JPEG dispatch).
///
/// Побочный эффект: для `<img>` без явных `width`/`height` проставляет
/// intrinsic dimensions из декодированного изображения (HTML5 §10 mapped
/// attributes). Author CSS затем перекроет при необходимости.
///
/// Возвращает `(images, animated_gifs, lazy_pairs, blocked_by_img_src, cross_origin_urls)`:
/// - `images` — декодированные картинки для немедленной регистрации в renderer-е
///   (включает frame 0 каждого анимированного GIF);
/// - `animated_gifs` — многокадровые GIF-анимации для тиканья в `RedrawRequested`;
/// - `lazy_pairs` — `(node_id_u32, url)` для `<img loading="lazy">`, которые
///   не загружаются сейчас и будут зарегистрированы через `_lumen_init_lazy_images`;
/// - `blocked_by_img_src` — GAP-CSPENF срез 4: URL, которые `img-src`/
///   `default-src` документа запретил; фетч для них не выполнялся вовсе
///   (сеть их не видела). Вызывающая сторона диспатчит
///   `securitypolicyviolation` по этому списку — здесь для этого нет JS-рантайма
///   (fetch идёт параллельно, до его создания);
/// - `cross_origin_urls` — GAP-CANVASORIGIN (BUG-941): raw `req.url` (тот же
///   ключ, что несёт `images`) картинок, чей резолвленный origin отличается от
///   `base.origin()` AND либо не несут `crossorigin`, либо несут его и не
///   прошли CORS-проверку ответа. Срез 2: `<img crossorigin>` на такой URL
///   теперь идёт через `decode_image_cors` — реальный `Origin`-header плюс
///   `Access-Control-Allow-Origin`/`-Allow-Credentials` (`lumen_network::
///   HttpClient::fetch_cors`), а не только сравнение origin строк; прошедшая
///   проверку картинка НЕ попадает в этот список (canvas не заражается).
///   Credentials-режим (`crossorigin="anonymous"` → `SameOrigin`,
///   `"use-credentials"` → `Include`) гейтит `Cookie` на actual-запросе
///   (срез 4, BUG-941: `CredentialsMode::cross_origin_credentials()` в
///   `fetch_cors`) — раньше это не было так, теперь Fetch §4.7 шаг 3 не
///   нарушается. Без атрибута — прежнее консервативное поведение (всегда taint).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn fetch_and_decode_images(
    doc: &mut Document,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    viewport: lumen_core::geom::Size,
    cookie_jar: Option<DocCookieJar>,
    target: lumen_core::ColorSpace,
    // BUG-935 срез 94: узлы, которым `apply_intrinsic_size` дописал `width`/`height` —
    // вызывающий сообщает их трекеру мутаций страницы (см. `Lumen::note_shell_attr_writes`).
    written: &mut Vec<u32>,
    // LOAD-1: живое окно не ждёт сеть ради картинок — берёт только то, что
    // прогрессивные загрузчики уже декодировали (`IMAGE_CACHE::peek_current`), остальное
    // докачивает `Lumen::spawn_dynamic_image_loads` после `RenderDone`. Без флага (headless,
    // `--deterministic`) поведение прежнее: страница отдаётся полностью загруженной.
    // `<img crossorigin>` на чужой origin остаётся на синхронном пути — CORS-проверка и
    // taint canvas-а живут только в нём.
    defer_undecoded: bool,
) -> (
    Vec<(String, Arc<lumen_image::Image>)>,
    Vec<(String, lumen_image::AnimatedImage)>,
    Vec<(u32, String)>,
    Vec<String>,
    Vec<String>,
) {
    let requests = lumen_layout::collect_image_requests(doc, viewport);

    // GAP-CSPENF срез 4: посчитать политику один раз здесь же, до параллельной
    // фазы — та же одноразовая точка, что `crate::csp_enforce::document_csp_policy`
    // уже использует в `scripts.rs` для script-src.
    let csp_gate = {
        let root = doc.root();
        crate::csp_enforce::document_csp_policy(doc, root)
    };
    let self_origin = base.origin();
    // GAP-REFERRER срез 5: this producer already holds `&mut Document`
    // (unlike `<img>`'s three still-default siblings this срез otherwise
    // leaves alone), so the resolved policy is read directly instead of
    // plumbing a caller-supplied parameter through — the one call site
    // (`page_pipeline.rs`) has no cheaper way to get it either.
    let referrer_policy = crate::resource_base::document_referrer_policy(doc);

    /// Результат параллельной фазы fetch+decode одной картинки. Применение к
    /// документу (intrinsic size) и сборка выходных векторов — отдельной
    /// последовательной фазой, чтобы порядок и `&mut doc` остались под контролем.
    enum ImgOutcome {
        /// `loading="lazy"` — отложить до приближения к вьюпорту.
        Lazy,
        /// Пропуск (ошибка сети/декодирования) — уже залогировано.
        Skip,
        /// LOAD-1: картинка ещё не декодирована, живой режим её не ждёт.
        Deferred,
        /// `img-src`/`default-src` запретил этот URL — фетч не выполнялся.
        Blocked,
        /// Статическая картинка (включая 1-кадровый GIF). `Arc<Image>` (BUG-272
        /// срез 17): разделяет аллокацию пикселей с `IMAGE_CACHE`, а не копирует.
        Static {
            image: Arc<lumen_image::Image>,
            /// Intrinsic-размеры для HTML-атрибутов, если их не задал автор.
            intrinsic: Option<(u32, u32)>,
            /// GAP-CANVASORIGIN: резолвленный origin картинки отличается от
            /// `self_origin`.
            cross_origin: bool,
        },
        /// Многокадровый GIF/WebP (BUG-1853): первый кадр + полная анимация.
        Animated {
            first: Arc<lumen_image::Image>,
            anim: Box<lumen_image::AnimatedImage>,
            intrinsic: Option<(u32, u32)>,
            /// GAP-CANVASORIGIN — see [`ImgOutcome::Static::cross_origin`].
            cross_origin: bool,
        },
    }

    // GAP-CANVASORIGIN: plain same-origin URL comparison. `self_origin`
    // absent (opaque document origin, e.g. `file:`) never taints — matches
    // the `img-src` gate's "don't invent a restriction" stance above. A
    // cross-origin result from this closure is not final by itself any
    // more (срез 2): `<img crossorigin>` on such a URL runs the real CORS
    // check below (`decode_image_cors`) and only taints if that check fails.
    let is_cross_origin = |resolved_url: &str| -> bool {
        let Some(self_o) = self_origin.as_ref() else { return false; };
        let Ok(parsed) = lumen_core::url::Url::parse(resolved_url) else { return false; };
        match lumen_network::Origin::from_url(&parsed) {
            Ok(img_o) => !self_o.same_origin(&img_o),
            // Opaque scheme (data:/blob:) — HTML LS §4.12.5.1.2 explicitly
            // exempts `data:` from tainting; blob: has no cross-document
            // network fetch here either, so treat the same way.
            Err(_) => false,
        }
    };

    // Фаза 1 (параллельно): сеть + декодирование. Не трогаем `doc`.
    // BUG-172: декод идёт через `IMAGE_CACHE` — картинки, уже загруженные
    // прогрессивным streaming-проходом (`spawn_stream_image_loads`), берутся из
    // кэша без повторного fetch+decode; их `wants_intrinsic`/`is_lazy` решаются
    // здесь, а пиксели только клонируются.
    let outcomes = parallel_map(&requests, |_, req| {
        if req.is_lazy {
            return ImgOutcome::Lazy;
        }
        // GAP-CSPENF срез 43: `upgrade-insecure-requests` переписывает схему
        // ДО гейта `img-src` (Fetch §4.1: upgrade — шаг 5, CSP-проверка —
        // шаг 6), поэтому и гейт, и cross-origin-классификация, и сам фетч
        // видят уже `https://`. `upgraded` — `None`, когда переписывать
        // нечего; тогда всё идёт ровно как раньше, по сырому `req.url`.
        let resolved_url = base.resolve_str(&req.url);
        let upgraded = csp_gate
            .as_ref()
            .and_then(|(policy, _)| crate::csp_enforce::upgrade_insecure_url(policy, &resolved_url));
        let resolved_url = upgraded.clone().unwrap_or(resolved_url);
        // Ключ кэша/реестра картинок остаётся сырым `req.url` (его знает
        // layout и рендерер); апгрейд меняет только адрес запроса.
        let fetch_url: &str = upgraded.as_deref().unwrap_or(&req.url);
        if let Some((policy, _original)) = &csp_gate {
            // OBJECT-1: `<object>`/`<embed>` — `object-src`; нарушение
            // сообщает JS-шим, поэтому здесь просто `Skip`.
            if req.embedded_content {
                if crate::csp_enforce::object_src_blocked(policy, &resolved_url, self_origin.as_ref()) {
                    return ImgOutcome::Skip;
                }
            } else if crate::csp_enforce::img_src_blocked(policy, &resolved_url, self_origin.as_ref()) {
                return ImgOutcome::Blocked;
            }
        }
        let url_cross_origin = is_cross_origin(&resolved_url);
        // GAP-REFERRER срез 7: `referrerpolicy` on this `<img>` element
        // overrides the document policy for its own fetch only — same
        // element-wins-over-document rule срез 6 already gives
        // `<script src>`/`<link>`/`<iframe src>`. The other three producers of
        // `ImageRequest` (`<video poster>`, `<input type=image>`, SVG
        // `<image>`) never carry the attribute (HTML LS §6.6), so their
        // `referrer_policy_attr` is always `None` and this falls through to
        // the document policy unchanged.
        let referrer_policy = req
            .referrer_policy_attr
            .as_deref()
            .and_then(lumen_network::ReferrerPolicy::parse)
            .unwrap_or(referrer_policy);
        // BUG-269: apply intrinsic size whenever the author left AT LEAST ONE
        // dimension unset (not only when BOTH are unset). A replaced element
        // with a fixed width and `height: auto` must derive its height from the
        // intrinsic aspect ratio (CSS 2.1 §10.6.2); `apply_intrinsic_size` fills
        // the missing slot from that ratio.
        let wants_intrinsic = !(req.has_explicit_width && req.has_explicit_height);
        // GAP-CANVASORIGIN срез 2 (BUG-941): `<img crossorigin>` on a
        // cross-origin URL takes the real CORS-checked fetch instead of the
        // plain cached one — see `decode_image_cors` doc comment for why it
        // has its own `IMAGE_CACHE` slot. A passing check untaints the canvas draw
        // (`cross_origin = false` below); a failing one is a fetch error,
        // same bucket as a network failure (`ImgOutcome::Skip`), not a
        // tainted-but-visible image.
        let (decoded, cross_origin) = match (url_cross_origin, req.crossorigin, self_origin.as_ref()) {
            (true, Some(mode), Some(origin)) => (
                // BUG-1150: отдельный слот кэша с ключом (URL, mode); origin
                // документа неизменен в пределах навигации (кэш поколенческий).
                // NUL-префикс не пересекается с ключом no-cors записи (сырой
                // `req.url`).
                image_cache::IMAGE_CACHE.get_or_decode_current(&cors_cache_key(&resolved_url, mode), || {
                    decode_image_cors(CorsImageFetch {
                        resolved_url: &resolved_url,
                        raw_src: &req.url,
                        self_origin: origin,
                        mode,
                        base,
                        sink,
                        cookie_jar: cookie_jar.clone(),
                        target,
                        referrer_policy,
                    })
                }),
                false,
            ),
            _ if defer_undecoded => match image_cache::IMAGE_CACHE.peek_current(&req.url) {
                Some(decoded) => (decoded, url_cross_origin),
                None => return ImgOutcome::Deferred,
            },
            _ => (
                image_cache::IMAGE_CACHE.get_or_decode_current(&req.url, || {
                    decode_image(fetch_url, base, sink, cookie_jar.clone(), target, referrer_policy)
                }),
                url_cross_origin,
            ),
        };
        match decoded {
            None => ImgOutcome::Skip,
            Some(image_cache::DecodedImage::Static(img)) => {
                // BUG-272 срез 17: share the cache's Arc, not a pixel copy.
                let intrinsic = wants_intrinsic.then_some((img.width, img.height));
                ImgOutcome::Static { image: img, intrinsic, cross_origin }
            }
            Some(image_cache::DecodedImage::Animated { first, anim }) => {
                let intrinsic = wants_intrinsic.then_some((first.width, first.height));
                ImgOutcome::Animated { first, anim: Box::new((*anim).clone()), intrinsic, cross_origin }
            }
        }
    });

    // Фаза 2 (последовательно): мутация `doc` + сборка результата в порядке DOM.
    let mut out: Vec<(String, Arc<lumen_image::Image>)> = Vec::new();
    let mut anim_gifs: Vec<(String, lumen_image::AnimatedImage)> = Vec::new();
    let mut lazy_pairs: Vec<(u32, String)> = Vec::new();
    let mut blocked_by_img_src: Vec<String> = Vec::new();
    let mut cross_origin_urls: Vec<String> = Vec::new();
    for (req, outcome) in requests.into_iter().zip(outcomes) {
        match outcome {
            ImgOutcome::Lazy => lazy_pairs.push((req.node_id.index() as u32, req.url)),
            ImgOutcome::Skip | ImgOutcome::Deferred => {}
            ImgOutcome::Blocked => blocked_by_img_src.push(base.resolve_str(&req.url)),
            ImgOutcome::Static { image, intrinsic, cross_origin } => {
                if let Some((w, h)) = intrinsic
                    && apply_intrinsic_size(doc, req.node_id, w, h, viewport)
                {
                    written.push(req.node_id.raw());
                }
                if cross_origin {
                    cross_origin_urls.push(req.url.clone());
                }
                out.push((req.url, image));
            }
            ImgOutcome::Animated { first, anim, intrinsic, cross_origin } => {
                if let Some((w, h)) = intrinsic
                    && apply_intrinsic_size(doc, req.node_id, w, h, viewport)
                {
                    written.push(req.node_id.raw());
                }
                if cross_origin {
                    cross_origin_urls.push(req.url.clone());
                }
                out.push((req.url.clone(), first));
                anim_gifs.push((req.url, *anim));
            }
        }
    }
    (out, anim_gifs, lazy_pairs, blocked_by_img_src, cross_origin_urls)
}

pub(crate) fn fetch_image_bytes(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<Vec<u8>, Box<dyn Error>> {
    fetch_subresource_bytes(
        raw_src,
        base,
        sink,
        cookie_jar,
        lumen_network::RequestDestination::Image,
        "img",
        referrer_policy,
    )
}

/// Same fetch as [`fetch_image_bytes`], tagged as an `@font-face url()` body
/// (BUG-520) instead of an image: both `page_load.rs` and `frames.rs` used
/// to route font bytes through `fetch_image_bytes`, which fed the request
/// through `RequestDestination::Image`. That destination is wrong on three
/// independent axes — Mixed Content classifies `Image` as `OptionallyBlockable`
/// while `Font` is `Blockable` (W3C Mixed Content §5.3), Resource Timing's
/// `initiatorType` came out `"img"` instead of the spec's `"css"`, and
/// ad-block filter matching saw `ResourceType::Image` instead of `::Font`
/// (`$image`/`$font` EasyList options no longer line up with what actually
/// loaded) — despite the bytes themselves decoding fine either way.
pub(crate) fn fetch_font_bytes(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<Vec<u8>, Box<dyn Error>> {
    fetch_subresource_bytes(
        raw_src,
        base,
        sink,
        cookie_jar,
        lumen_network::RequestDestination::Font,
        "font",
        referrer_policy,
    )
}

/// CSS Color L5 §5.3 — fetches the ICC profile bytes of one `@color-profile`
/// `src`. Tagged `RequestDestination::Other` (the spec's `color-profile`
/// destination has no dedicated variant; like fonts it is neither an image nor
/// a script, and `Other` keeps Mixed Content's blockable classification).
pub(crate) fn fetch_color_profile_bytes(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<Vec<u8>, Box<dyn Error>> {
    fetch_subresource_bytes(
        raw_src,
        base,
        sink,
        cookie_jar,
        lumen_network::RequestDestination::Other,
        "color-profile",
        referrer_policy,
    )
}

/// CSS Color L5 §5.3 — loads the ICC bytes of every `@color-profile` rule of
/// `sheet` (the last rule of each name only; see
/// [`lumen_css_parser::Stylesheet::load_color_profiles`]). Synchronous, like a
/// frame's `@font-face`: a colour that depends on a profile has no meaningful
/// first paint without it (an unloaded profile makes the colour invalid), and
/// sheets without `@color-profile` pay nothing — the loop body never runs.
pub(crate) fn load_sheet_color_profiles(
    sheet: &mut lumen_css_parser::Stylesheet,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) {
    if sheet.color_profiles.is_empty() {
        return;
    }
    sheet.load_color_profiles(|src| {
        match fetch_color_profile_bytes(src, base, sink, cookie_jar.clone(), referrer_policy) {
            Ok(bytes) => Some(Arc::new(bytes)),
            Err(e) => {
                eprintln!("@color-profile: не удалось загрузить {src}: {e}");
                None
            }
        }
    });
}

/// GAP-MEDIADECODE срез 7: fetch a media-container `<video src>` body.
/// `RequestDestination::Media` (not `Image`, unlike the GIF path — GIF-backed
/// `<video>` reuses the image pipeline, a media container is not an image).
/// Only called from [`Lumen::tick_video_sessions`].
pub(crate) fn fetch_video_bytes(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<Vec<u8>, Box<dyn Error>> {
    fetch_subresource_bytes(
        raw_src,
        base,
        sink,
        cookie_jar,
        lumen_network::RequestDestination::Media,
        "video",
        referrer_policy,
    )
}

fn fetch_subresource_bytes(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    destination: lumen_network::RequestDestination,
    span_label: &str,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<Vec<u8>, Box<dyn Error>> {
    match base.resolve(raw_src) {
        ResolvedResource::File(path) => std::fs::read(&path).map_err(|e| {
            format!("file://{} {e}", path.display()).into()
        }),
        ResolvedResource::Url(url) => {
            use lumen_core::url::Url;

            // BUG-1116: a `<link rel=preload as=image|font>` hint already
            // warmed this URL into `PREFETCH_CACHE`
            // (`page_pipeline::warm_preload_cache`) — take those bytes (or
            // wait for that in-flight fetch) instead of a second request. Only
            // a read: image/font bodies are held decoded elsewhere, so they
            // are not put into the byte cache when no hint asked for them. A
            // failed warm-up is not trusted — this consumer retries itself.
            if let Some(Ok(resource)) = crate::prefetch::PREFETCH_CACHE.lookup_current(&url) {
                return Ok(resource.body.clone());
            }

            // Images/fonts are loaded in no-cors mode: cross-origin allowed, but
            // mixed-content enforcement still applies for HTTPS pages.
            let lumen_url = Url::parse(&url)?;
            let client =
                base.http_client_for_subresource_with_policy(sink.clone(), cookie_jar, referrer_policy);
            // PERF-1: one span per fetch — back-to-back spans on a lane
            // reveal sequential UI-thread subresource loading.
            let mut fetch_span = lumen_core::trace::span(format!("{span_label} {url}"), "net");
            let bytes = client.fetch_subresource(&lumen_url, destination)?;
            fetch_span.set_bytes(bytes.len());
            Ok(bytes)
        }
    }
}

/// Fetch + decode one `<img src>` into a [`DecodedImage`], or `None` on a
/// fetch/decode failure (already logged).
///
/// BUG-172: single source of truth for the decode logic shared by the streaming
/// progressive loader ([`Lumen::spawn_stream_image_loads`]) and the final pipeline
/// ([`fetch_and_decode_images`]). Both call this through
/// [`image_cache::IMAGE_CACHE`], so each `src` is fetched and decoded exactly once
/// per navigation; the second path clones the cached pixels instead of repeating
/// the network round-trip and the decoder.
pub(crate) fn decode_image(
    raw_src: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    target: lumen_core::ColorSpace,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Option<image_cache::DecodedImage> {
    let bytes = match fetch_image_bytes(raw_src, base, sink, cookie_jar, referrer_policy) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Пропуск картинки {raw_src}: {e}");
            return None;
        }
    };
    decode_image_bytes(raw_src, bytes, target)
}

/// GAP-CANVASORIGIN срез 2 (BUG-941): fetch+decode a cross-origin `<img
/// crossorigin>` request through the real CORS protocol (Fetch §3-§4) —
/// `Origin` header sent, response's `Access-Control-Allow-Origin`/
/// `-Allow-Credentials` validated, not just the same-origin URL comparison
/// `fetch_and_decode_images`'s `is_cross_origin` closure does for every other
/// image. `None` on a network error OR a failed CORS check — HTML LS's media
/// resource fetch algorithm treats both the same way (the request errors,
/// no image loads), it does not fall back to a tainted-but-visible image.
///
/// Does not read the plain no-cors `IMAGE_CACHE` slot (keyed by URL alone):
/// reusing it would skip the very check this function exists to run. The
/// caller wraps it in its own slot keyed by [`cors_cache_key`] (BUG-1150), so
/// identical `<img crossorigin>` elements share one request and one decode.
/// Bundles [`decode_image_cors`]'s inputs — plain positional params would
/// trip `clippy::too_many_arguments` at eight.
pub(crate) struct CorsImageFetch<'a> {
    pub(crate) resolved_url: &'a str,
    pub(crate) raw_src: &'a str,
    pub(crate) self_origin: &'a lumen_network::Origin,
    pub(crate) mode: lumen_layout::CrossOriginMode,
    pub(crate) base: &'a ResourceBase,
    pub(crate) sink: &'a Arc<dyn EventSink>,
    pub(crate) cookie_jar: Option<DocCookieJar>,
    pub(crate) target: lumen_core::ColorSpace,
    pub(crate) referrer_policy: lumen_network::ReferrerPolicy,
}

/// Ключ CORS-слота в `IMAGE_CACHE` (BUG-1150): `(resolved URL, crossorigin mode)`.
pub(crate) fn cors_cache_key(resolved_url: &str, mode: lumen_layout::CrossOriginMode) -> String {
    let m = match mode {
        lumen_layout::CrossOriginMode::Anonymous => 'a',
        lumen_layout::CrossOriginMode::UseCredentials => 'c',
    };
    format!("\0cors\0{m}\0{resolved_url}")
}

#[cfg(test)]
mod cors_key_tests {
    use super::cors_cache_key;
    use lumen_layout::CrossOriginMode::{Anonymous, UseCredentials};

    #[test]
    fn key_separates_mode_and_never_equals_plain_url() {
        let u = "https://cdn.example/a.svg";
        assert_eq!(cors_cache_key(u, Anonymous), cors_cache_key(u, Anonymous));
        assert_ne!(cors_cache_key(u, Anonymous), cors_cache_key(u, UseCredentials));
        assert_ne!(cors_cache_key(u, Anonymous), u);
    }
}

pub(crate) fn decode_image_cors(req: CorsImageFetch<'_>) -> Option<image_cache::DecodedImage> {
    let CorsImageFetch {
        resolved_url, raw_src, self_origin, mode, base, sink, cookie_jar, target, referrer_policy,
    } = req;
    use lumen_core::url::Url;
    let target_url = Url::parse(resolved_url).ok()?;
    let client = base.http_client_for_subresource_with_policy(sink.clone(), cookie_jar, referrer_policy);
    let credentials_mode = match mode {
        lumen_layout::CrossOriginMode::Anonymous => lumen_network::CredentialsMode::SameOrigin,
        lumen_layout::CrossOriginMode::UseCredentials => lumen_network::CredentialsMode::Include,
    };
    let request = lumen_network::CorsRequest {
        origin: self_origin.clone(),
        target: target_url,
        method: "GET".to_owned(),
        headers: Vec::new(),
        credentials_mode,
    };
    let bytes = match client.fetch_cors(request, Some(lumen_network::RequestDestination::Image)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("CORS-проверка картинки {raw_src} не прошла: {e}");
            return None;
        }
    };
    decode_image_bytes(raw_src, bytes, target)
}

/// Shared decode step for [`decode_image`] and [`decode_image_cors`] — the
/// two differ only in how `bytes` reached them (plain fetch vs CORS-checked).
fn decode_image_bytes(
    raw_src: &str,
    bytes: Vec<u8>,
    target: lumen_core::ColorSpace,
) -> Option<image_cache::DecodedImage> {
    use image_cache::DecodedImage;

    // Animated GIF detection: decode metadata lazily; keep the animation if >1 frame.
    if lumen_image::is_gif(&bytes) {
        return match lumen_image::decode_gif_animated(&bytes) {
            Ok(gif) if gif.frame_count() > 1 => {
                // BUG-272 срез 19: only the first frame is materialised eagerly.
                match gif.frame_image(0) {
                    Ok(first) => {
                        eprintln!(
                            "Загружена GIF-анимация: {} ({}×{}, {} кадров)",
                            raw_src, gif.width, gif.height, gif.frame_count()
                        );
                        Some(DecodedImage::Animated {
                            first: Arc::new(first),
                            anim: Arc::new(lumen_image::AnimatedImage::Gif(gif)),
                        })
                    }
                    Err(e) => {
                        eprintln!("Не декодируется GIF {raw_src}: {e}");
                        None
                    }
                }
            }
            Ok(gif) => {
                // Single-frame GIF: treat as static image.
                gif.frame_image(0).ok().map(|image| {
                    eprintln!(
                        "Загружена картинка (GIF, 1 кадр): {} ({}×{})",
                        raw_src, image.width, image.height
                    );
                    DecodedImage::Static(Arc::new(image))
                })
            }
            Err(e) => {
                eprintln!("Не декодируется GIF {raw_src}: {e}");
                None
            }
        };
    }

    // Animated WebP (BUG-1853): многокадровый файл несёт анимацию дальше под
    // тем же контрактом, что GIF. Ошибки заголовка и однокадровые файлы
    // проваливаются в общий статический хвост ниже (первый кадр) — как и было.
    if lumen_image::is_webp(&bytes)
        && let Ok(anim) = lumen_image::decode_webp_animated(&bytes)
        && anim.frame_count() > 1
    {
        return match anim.first_frame() {
            Ok(first) => {
                eprintln!(
                    "Загружена WebP-анимация: {} ({}×{}, {} кадров)",
                    raw_src,
                    anim.width,
                    anim.height,
                    anim.frame_count()
                );
                Some(DecodedImage::Animated {
                    first: Arc::new(first),
                    anim: Arc::new(lumen_image::AnimatedImage::Webp(anim)),
                })
            }
            Err(e) => {
                eprintln!("Не декодируется WebP {raw_src}: {e}");
                None
            }
        };
    }

    // LIB-4: SVG больше не особый случай — `decode_to` рисует его через resvg.
    match lumen_image::decode_to(&bytes, target) {
        Ok(image) => {
            eprintln!(
                "Загружена картинка: {} ({}×{}, {:?})",
                raw_src, image.width, image.height, image.format
            );
            Some(DecodedImage::Static(Arc::new(image)))
        }
        Err(e) => {
            eprintln!("Не декодируется {raw_src}: {e}");
            None
        }
    }
}

// BUG-430: `apply_intrinsic_size` переехала в `lumen-layout` (`box_tree.rs`),
// к picker-у `collect_image_requests`, чей `ImageRequest` она и обслуживает —
// headless-драйверу нужна та же логика заполнения слотов `width`/`height`, а
// дублировать её (спец-правило BUG-269 про aspect ratio) означало бы два
// расходящихся набора размеров у оконного и офлайн-путей.

/// PH3-19: дескриптор @font-face url()-источника, ещё не загруженного в память.
/// Хранится в `ParsedPage` / `LoadedPage`; `apply_loaded_page` спавнит
/// фоновый поток fetch+decode для каждого, результат — `LoadEvent::FontLoaded`.
pub(crate) struct PendingWebFont {
    /// CSS `font-family` дескриптор.
    pub(crate) family: String,
    /// Разрешённый font-weight (400 = normal, 700 = bold).
    pub(crate) weight: u16,
    /// Разрешённый font-style.
    pub(crate) style: lumen_core::FontStyle,
    /// Сырая строка `unicode-range` дескриптора (None → покрывает все кодпоинты).
    pub(crate) unicode_range_str: Option<String>,
    /// Сырая строка `ascent-override` дескриптора (CSS Fonts L4 §14,
    /// FONTLOAD-11) — распаршивается в фоновом потоке fetch-а, тем же
    /// приёмом, что уже применяется к `unicode_range_str`.
    pub(crate) ascent_override_str: Option<String>,
    /// Сырая строка `descent-override` дескриптора, та же семантика.
    pub(crate) descent_override_str: Option<String>,
    /// Сырая строка `size-adjust` дескриптора (CSS Fonts L4 §14.4,
    /// FONTLOAD-12), та же семантика/точка разбора, что у override-строк.
    pub(crate) size_adjust_str: Option<String>,
    /// Сырая строка `line-gap-override` дескриптора (CSS Fonts L4 §14.3,
    /// FONTLOAD-13), та же семантика, что у `ascent_override_str`.
    pub(crate) line_gap_override_str: Option<String>,
    /// Сырая строка `font-variation-settings` дескриптора (CSS Fonts L4
    /// §6.2, FONTLOAD-20) — распаршивается в фоновом потоке fetch-а через
    /// `lumen_font::parse_variation_settings`, той же точкой, что и
    /// `unicode_range_str`.
    pub(crate) variation_settings_str: Option<String>,
    /// URL для fetch (@font-face `src: url(...)`).
    pub(crate) url: String,
}

/// PH3-19: web-шрифт, уже загруженный и декодированный после `FontLoaded`.
/// Список хранится в `Lumen::web_fonts` и используется для пересборки
/// `MultiFontMeasurer` при каждом relayout — иначе resize/scroll-reflow
/// теряет web-метрики и откатывается к Inter.
// weight/style хранятся для будущего CSS font-matching (по weight/style дескрипторам @font-face).
// Clone: ADR-016 M2.2 — off-thread relayout захватывает владеющий снимок web-шрифтов.
#[derive(Clone)]
#[allow(dead_code)]
pub(crate) struct LoadedWebFont {
    /// CSS `font-family` дескриптор.
    pub(crate) family: String,
    /// Разрешённый font-weight.
    pub(crate) weight: u16,
    /// Разрешённый font-style.
    pub(crate) style: lumen_core::FontStyle,
    /// Диапазоны Unicode из @font-face `unicode-range` дескриптора.
    pub(crate) unicode_range: Vec<lumen_font::UnicodeRange>,
    /// `ascent-override` дескриптор (CSS Fonts L4 §14, FONTLOAD-11) — доля
    /// `font-size`, `None` — `normal`/отсутствует.
    pub(crate) ascent_override: Option<f32>,
    /// `descent-override` дескриптор, та же семантика.
    pub(crate) descent_override: Option<f32>,
    /// `size-adjust` дескриптор (CSS Fonts L4 §14.4, FONTLOAD-12) — доля,
    /// на которую масштабируется `font-size` этого face-а, `None` = `100%`.
    pub(crate) size_adjust: Option<f32>,
    /// `line-gap-override` дескриптор (CSS Fonts L4 §14.3, FONTLOAD-13) — та
    /// же семантика, что `ascent_override`.
    pub(crate) line_gap_override: Option<f32>,
    /// Декодированные sfnt-байты (TrueType / OTF после WOFF/WOFF2-распаковки).
    pub(crate) bytes: Vec<u8>,
}
