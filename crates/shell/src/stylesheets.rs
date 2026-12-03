//! The document's external CSS: which `<link rel=stylesheet>` applies at
//! all, fetching the ones that do, and flattening their `@import` chains.
//!
//! The media gate and the two [`lumen_css_parser::MediaContext`] builders live
//! here rather than next to the cascade because they answer a question about
//! the `<link>` element, not about a rule: `collect_link_hrefs` drops a sheet
//! whose `media` does not match before anything is fetched, and the print
//! pipeline swaps in `print_media_context` to make the same gate answer
//! differently (BUG-268 / BUG-270).
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3d); behaviour and
//! signatures are unchanged.

use crate::*;
use lumen_network::csp::CspPolicy;
use lumen_network::Origin;

/// BUG-268: media-гейт для `<link rel=stylesheet media=...>` (HTML LS §4.2.4).
///
/// Отсутствующий/пустой атрибут = «all» → лист применяется. Иначе строка
/// парсится штатным media-query-парсером lumen-css-parser и матчится против
/// переданного контекста — второй матчер не пишем. `ctx` передаётся
/// параметром (а не хардкодится «screen»), чтобы print-пайплайн мог
/// использовать тот же гейт с `media_type: "print"`, когда каскад научится
/// print-контексту (см. docs/state/BUGS.md BUG-270).
pub(crate) fn link_media_matches(media: &str, ctx: &lumen_css_parser::MediaContext) -> bool {
    let media = media.trim();
    if media.is_empty() {
        return true;
    }
    lumen_css_parser::parse_media_query(media).matches(ctx)
}

/// Экранный `MediaContext` для media-гейта `<link>`: те же media_type /
/// размеры / prefers-color-scheme, что каскад строит внутри layout
/// (`media_context_from_viewport`, layout/src/style.rs) — гейт на `<link>`
/// и фильтр `@media`-блоков должны решать одинаково.
pub(crate) fn screen_media_context(viewport: Size, dark_mode: bool) -> lumen_css_parser::MediaContext {
    lumen_css_parser::MediaContext {
        media_type: "screen".into(),
        width: viewport.width,
        height: viewport.height,
        // `device-width`/`device-height` меряют экран, не viewport; точного
        // размера экрана у stylesheet-гейта нет — viewport лучшая оценка,
        // а 0 обнулял бы и bare-форму (`(device-width)` → false).
        device_width: viewport.width,
        device_height: viewport.height,
        prefers_dark: dark_mode,
        ..Default::default()
    }
}

/// Print `MediaContext` для media-гейта `<link>` при генерации PDF (BUG-270):
/// `media_type: "print"`, чтобы `<link rel=stylesheet media=print>` попадали в
/// каскад, а `media=screen` — нет. Каскадный фильтр `@media` внутри layout
/// решает так же через `set_print_media` → `media_context_from_viewport`.
pub(crate) fn print_media_context(viewport: Size, dark_mode: bool) -> lumen_css_parser::MediaContext {
    lumen_css_parser::MediaContext {
        media_type: "print".into(),
        width: viewport.width,
        height: viewport.height,
        prefers_dark: dark_mode,
        ..Default::default()
    }
}

/// `doc.character_set()` as an [`lumen_encoding::Encoding`] — the bottom tier
/// of CSS Syntax L3 "determine the fallback encoding" (BUG-509): an external
/// stylesheet whose own encoding can't be determined via BOM/HTTP/`@charset`/
/// `<link charset>` falls back to the encoding of the document that linked
/// it. `Document::character_set` always holds a value (defaults to `"UTF-8"`
/// — see `Document::new`), so this only reaches the literal `Utf8` default
/// for a label this crate doesn't carry a table for, which cannot happen
/// today since the document's own encoding was itself set from
/// [`lumen_encoding::detect`]'s output.
pub(crate) fn document_encoding(doc: &Document) -> lumen_encoding::Encoding {
    lumen_encoding::Encoding::from_label(doc.character_set()).unwrap_or(lumen_encoding::Encoding::Utf8)
}

/// Позиции в document order для media-матчащих `<link>` и исполняемых
/// `<script>` — HTML LS §4.12.1.1: скрипт, исполняющийся при разборе или
/// после него (parser-blocking classic, `defer`, module — но НЕ `async`),
/// обязан видеть применёнными все stylesheet'и, встреченные парсером
/// РАНЬШЕ него. В живом окне `late`-подписка такой лист не ждёт, поэтому
/// для `<link>`, стоящего раньше последнего исполняемого скрипта, берём
/// синхронный путь (`fetch_stylesheet_for_cascade` ждёт байты через
/// `PREFETCH_CACHE::fetch_current`).
///
/// `blocking_scripts` — NodeId'ы `<script>`, которые исполнятся (classic +
/// deferred; async и data-блоки сюда не входят). Возвращает
/// `(preorder-позиции узлов, позиция последнего исполняемого скрипта)`;
/// `None`, когда ждать нечего — либо скриптов нет, либо `late` неактивен.
fn blocking_link_positions(
    doc: &Document,
    link_nodes: &std::collections::HashSet<NodeId>,
    blocking_scripts: &std::collections::HashSet<NodeId>,
) -> Option<(std::collections::HashMap<NodeId, usize>, usize)> {
    if blocking_scripts.is_empty() {
        return None;
    }
    let mut wanted = link_nodes.clone();
    wanted.extend(blocking_scripts.iter().copied());
    let mut pos = std::collections::HashMap::with_capacity(wanted.len());
    let mut idx = 0usize;
    let mut last_script = 0usize;
    // Итеративный preorder-обход: стек с детьми в обратном порядке.
    let mut stack = vec![doc.root()];
    while let Some(nid) = stack.pop() {
        idx += 1;
        if wanted.contains(&nid) {
            pos.insert(nid, idx);
            if blocking_scripts.contains(&nid) {
                last_script = last_script.max(idx);
            }
        }
        for &c in doc.get(nid).children.iter().rev() {
            stack.push(c);
        }
    }
    Some((pos, last_script))
}

/// Загрузить все `<link rel=stylesheet>` документа и склеить их текст.
///
/// `late` — LOAD-4: живое окно не ждёт медленный лист в финальном каскаде.
/// `Some` строит каскад только из пришедших листов, а на остальные
/// подписывается ([`subscribe_late_stylesheet`]); `None` — прежний
/// блокирующий путь (headless, `--deterministic`, dump-режимы).
///
/// `blocking_scripts` — NodeId'ы `<script>`, которые исполнятся при разборе
/// или после него (classic + deferred): `<link>`, стоящий раньше последнего
/// из них, не имеет права уходить в `late` — parser-blocking скрипт обязан
/// увидеть его применённым (execution-timing/106-*, /150-*). Пустое
/// множество — поведение как раньше.
///
/// Второй элемент результата — исход по каждому элементу (`узел`, `получен
/// ли лист`) в порядке объявления, для BUG-804: `load`/`error` принадлежат
/// элементу `<link>`, а знает исход только этот проход. Раньше провал просто
/// логировался, и страница не могла отличить загруженный лист от 404.
/// Лист, оставшийся в пути (`FetchedSheet::Pending`), в этот список не входит:
/// его `load`/`error` доставит `LoadEvent::LateStylesheet` (LOAD-4).
///
/// Третий элемент — GAP-CSPENF срез 7: resolved URL каждого `<link>`, чей
/// фетч `style-src`/`default-src` документа запретил. Фетч для них не
/// выполнялся вовсе (сеть их не видела), поэтому такой лист даёт тот же
/// `false`-исход, что и сетевая неудача — вызывающая сторона уже диспатчит
/// `error` по этому исходу (BUG-804); `securitypolicyviolation` — отдельно,
/// той же схемой, что `blocked_by_img_src` в `subresources.rs` (здесь для
/// него нет JS-рантайма).
///
/// Срез 38: тот же вектор теперь несёт и resolved URL каждого `@import`
/// внутри ДОПУЩЕННОГО листа, которое `style-src`/`default-src` отдельно
/// запретило (CSP3 §6.4.1 — `@import` — такой же фетч, как сам `<link>`, и
/// проверяется по своему целевому URL, а не наследует статус владельца).
/// [`inline_css_imports`] делает саму проверку; этот проход лишь передаёт ей
/// уже посчитанные `csp_gate`/`self_origin` и подмешивает возвращённый
/// список в общий `blocked_by_style_src`.
///
/// BUG-1413: тексты листов возвращаются кусками по узлам `<link>` (с переводом строки
/// в конце каждого), а не одной строкой — порядок относительно инлайновых
/// `<style>` выбирает `doc_extract::merge_sheet_chunks`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn load_linked_stylesheets(
    doc: &Document,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    media_ctx: &lumen_css_parser::MediaContext,
    late: Option<&LateCssFeed>,
    blocking_scripts: &std::collections::HashSet<NodeId>,
) -> (SheetChunks, Vec<(NodeId, bool)>, Vec<String>) {
    let mut hrefs = Vec::new();
    collect_link_hrefs(doc, doc.root(), &mut hrefs, media_ctx);
    // HTML LS §4.12.1.1: `<link>`, встреченный парсером раньше исполняемого
    // скрипта, обязан быть применён к моменту его исполнения — `late`-пути
    // для него нет, только синхронное ожидание байт.
    let link_positions = if late.is_some() {
        let link_nodes: std::collections::HashSet<NodeId> = hrefs.iter().map(|h| h.0).collect();
        blocking_link_positions(doc, &link_nodes, blocking_scripts)
    } else {
        None
    };
    let doc_encoding = document_encoding(doc);
    // GAP-REFERRER срез 4: `<link rel=stylesheet>`/`@import` now carry the
    // document's own resolved policy (`<meta name=referrer>`/`Referrer-Policy`
    // header), the same way `<script src>`/top-level `fetch()` already do
    // (срез 3) — one of the six call sites `http_client_for_subresource`'s
    // doc comment still listed as default-only.
    let doc_referrer_policy = crate::resource_base::document_referrer_policy(doc);

    // GAP-CSPENF срез 7: посчитать политику один раз здесь же, до параллельной
    // фазы — та же одноразовая точка, что срез 4 использует в
    // `fetch_and_decode_images` для `img-src`.
    let csp_gate = {
        let root = doc.root();
        crate::csp_enforce::document_csp_policy(doc, root)
    };
    let self_origin = base.origin();

    // Загружаем все таблицы параллельно (сеть — главный тормоз), затем
    // конкатенируем строго в порядке объявления, чтобы каскад не нарушился.
    // Каждый лист резолвит собственные `@import` относительно СВОЕГО URL
    // (`sheet_base`), чтобы вложенные импорты (`<link href="/css/a.css">` →
    // `@import "b.css"` = `/css/b.css`) разрешались корректно.
    let gate_ref = csp_gate.as_ref().map(|(p, _)| (p.as_slice(), self_origin.as_ref()));
    // BUG-1490: the element's `nonce` is part of the `style-src-elem`
    // pre-request check; read it here, before the parallel phase.
    let nonces: Vec<Option<String>> =
        hrefs.iter().map(|(id, ..)| doc.get(*id).get_attr("nonce").map(str::to_owned)).collect();
    let parts = parallel_map(&hrefs, |i, (node, href, charset_attr, referrer_policy_attr)| {
        // GAP-REFERRER срез 6: `referrerpolicy` на этом конкретном `<link>`
        // переопределяет политику документа только для его собственного
        // запроса (и для `@import`-ов внутри его листа — тот же источник,
        // что спек-примеры используют для унаследованной политики импорта).
        let referrer_policy = referrer_policy_attr
            .as_deref()
            .and_then(lumen_network::ReferrerPolicy::parse)
            .unwrap_or(doc_referrer_policy);
        // GAP-CSPENF срез 47: гейт `style-src` обязан видеть тот же
        // апгрейженный адрес, что и фактический фетч ниже
        // (`fetch_stylesheet_text`) — тем же порядком Fetch §4.1, что срезы
        // 43-45 уже дали картинкам и `<script src>`. Он же — ключ слотов
        // `PREFETCH_CACHE` (`stylesheet_gate_url`).
        let gate_url = stylesheet_gate_url(href, base, gate_ref);
        if let Some((policy, _original)) = &csp_gate
            && crate::csp_enforce::style_link_blocked(policy, &gate_url, self_origin.as_ref(), nonces[i].as_deref())
        {
            return FetchedSheet::Blocked(gate_url);
        }
        // LOAD-4: живое окно строит каскад из пришедших листов — незавершённую
        // загрузку не ждём, а подписываемся на неё. Файловая база читается с
        // диска мгновенно, поэтому решается только URL-ветка.
        // HTML LS §4.12.1.1: лист раньше исполняемого скрипта — не `late`,
        // а блокирующее ожидание (execution-timing/106-*, /150-*).
        let must_block = link_positions.as_ref().is_some_and(|(pos, last_script)| {
            pos.get(node).is_some_and(|&p| p < *last_script)
        });
        if let Some(feed) = late
            && !must_block
            && matches!(base.resolve(href), ResolvedResource::Url(_))
            && crate::prefetch::PREFETCH_CACHE.try_fetch_current(&gate_url).is_none()
        {
            subscribe_late_stylesheet(
                feed, *node, href, &gate_url, base, sink, cookie_jar.clone(), charset_attr.as_deref(),
                doc_encoding, csp_gate.clone(), self_origin.clone(), referrer_policy, media_ctx, true,
            );
            return FetchedSheet::Pending;
        }
        match fetch_stylesheet_for_cascade(
            href,
            base,
            sink,
            cookie_jar.clone(),
            charset_attr.as_deref(),
            doc_encoding,
            gate_ref,
            referrer_policy,
        ) {
            Some((text, sheet_base, encoding)) => {
                let (text, blocked) = inline_css_imports(
                    &text,
                    &sheet_base,
                    sink,
                    cookie_jar.clone(),
                    media_ctx,
                    &mut std::collections::HashSet::new(),
                    0,
                    encoding,
                    gate_ref,
                    referrer_policy,
                );
                FetchedSheet::Ready(text, blocked)
            }
            None => FetchedSheet::Failed,
        }
    });

    let mut css = Vec::with_capacity(parts.len());
    let mut outcomes = Vec::with_capacity(parts.len());
    let mut blocked_by_style_src = Vec::new();
    for ((node, _, _, _), part) in hrefs.iter().zip(parts) {
        match part {
            FetchedSheet::Ready(text, blocked) => {
                outcomes.push((*node, true));
                // BUG-1413: кусок по узлу — склейка с инлайновыми `<style>` идёт
                // в порядке документа (`doc_extract::merge_sheet_chunks`).
                let mut text = text;
                text.push('\n');
                css.push((*node, text));
                blocked_by_style_src.extend(blocked);
            }
            FetchedSheet::Blocked(blocked_url) => {
                outcomes.push((*node, false));
                blocked_by_style_src.push(blocked_url);
            }
            FetchedSheet::Failed => outcomes.push((*node, false)),
            // LOAD-4: `load`/`error` придут вместе с байтами — от `Lumen`.
            FetchedSheet::Pending => {}
        }
    }

    // HTML LS §4.2.4: `<link media>` с не матчащим окружением в каскад не
    // входит (`collect_link_hrefs` его отфильтровал), но лист всё равно
    // загружается и появляется в `document.styleSheets` — в живом окне это
    // делает поздняя подписка с `apply = false`: байты доезжают тем же
    // `PREFETCH_CACHE`-путём, а `apply_late_stylesheet` регистрирует запись
    // реестра без входа в каскад. Скрипты её не ждут — в отличие от
    // матчащих листов выше.
    if let Some(feed) = late {
        let mut mismatched = Vec::new();
        let preferred = doc.preferred_sheet_set();
        collect_mismatched_link_hrefs(doc, doc.root(), media_ctx, preferred.as_deref(), &mut mismatched);
        for (node, href, charset_attr, referrer_policy_attr) in mismatched {
            let referrer_policy = referrer_policy_attr
                .as_deref()
                .and_then(lumen_network::ReferrerPolicy::parse)
                .unwrap_or(doc_referrer_policy);
            let gate_url = stylesheet_gate_url(&href, base, gate_ref);
            if let Some((policy, _)) = &csp_gate {
                let nonce = doc.get(node).get_attr("nonce");
                if crate::csp_enforce::style_link_blocked(policy, &gate_url, self_origin.as_ref(), nonce) {
                    continue;
                }
            }
            if matches!(base.resolve(&href), ResolvedResource::Url(_))
                && crate::prefetch::PREFETCH_CACHE.try_fetch_current(&gate_url).is_none()
            {
                subscribe_late_stylesheet(
                    feed, node, &href, &gate_url, base, sink, cookie_jar.clone(),
                    charset_attr.as_deref(), doc_encoding, csp_gate.clone(), self_origin.clone(),
                    referrer_policy, media_ctx, false,
                );
            }
        }
    }
    (css, outcomes, blocked_by_style_src)
}

/// LOAD-4: куда финальный проход живого окна сообщает о `<link>`-листе,
/// пришедшем позже собранного каскада. `None` у вызывающего — прежний
/// блокирующий путь (headless, `--deterministic`, dump-режимы).
pub(crate) struct LateCssFeed {
    /// `Lumen::load_proxy` — доставка `LoadEvent::LateStylesheet` в шелл.
    pub(crate) proxy: winit::event_loop::EventLoopProxy<crate::page_load::LoadEvent>,
    /// BUG-1214: события маршрутизируются к вкладке, начавшей загрузку.
    pub(crate) tab_id: usize,
    /// Навигация, чей каскад этот фид обслуживает.
    pub(crate) generation: u64,
    /// LOAD-4: сколько листов ещё в пути. HTML LS §4.6.7 держит `load` окна
    /// до готовности листа — `Lumen::maybe_fire_window_load` читает этот счётчик
    /// (`Lumen::pending_late_css`): `+1` при подписке, `−1` в шелле, когда
    /// `LateStylesheet` уже применён. Счётчик у навигации свой: он создаётся
    /// в `LoadDone`.
    pub(crate) outstanding: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// Исход одного `<link rel=stylesheet>` в параллельной фазе
/// [`load_linked_stylesheets`].
enum FetchedSheet {
    /// Текст листа + URL `@import`-ов, заблокированных `style-src`.
    Ready(String, Vec<String>),
    /// `style-src` запретил фетч; значение — адрес цели.
    Blocked(String),
    /// Сеть/разбор: элемент получает `error` (BUG-804).
    Failed,
    /// LOAD-4: лист ещё в пути; исход доставит `LoadEvent::LateStylesheet`.
    Pending,
}

/// Ключ слотов `PREFETCH_CACHE` и цель `style-src` для `<link href>` —
/// `upgrade-insecure-requests` переписывает схему ДО запроса (GAP-CSPENF
/// срез 47, Fetch §4.1), и гейт, прогрев кэша и фактический фетч обязаны
/// видеть один и тот же адрес. Один на все три места: иначе промах слота
/// даёт второй запрос.
fn stylesheet_gate_url(
    href: &str,
    base: &ResourceBase,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
) -> String {
    let resolved = base.resolve_str(href);
    csp_gate
        .and_then(|(policy, _)| crate::csp_enforce::upgrade_insecure_url(policy, &resolved))
        .unwrap_or(resolved)
}

/// LOAD-4: подписаться на `<link>`-лист, не пришедший к финальному каскаду.
///
/// `warm_with` либо ждёт уже идущую загрузку (прогрев стримингового сканера),
/// либо заводит свою — слот [`crate::prefetch::PREFETCH_CACHE`] в обоих
/// случаях заполняется [`fetch_stylesheet_bytes`], тем же фетчем, что у
/// синхронного пути. Байты проходят ровно тот же разбор, что дала бы
/// синхронная ветка (`fetch_stylesheet_for_cascade` → `inline_css_imports`,
/// BUG-509/1127 и `@import` включены), и уходят в шелл
/// `LoadEvent::LateStylesheet`: вставить лист на его место в порядке документа
/// может только он — там `DynamicCssBase` и порядок `merge_sheet_chunks`.
#[allow(clippy::too_many_arguments)]
fn subscribe_late_stylesheet(
    feed: &LateCssFeed,
    node: NodeId,
    href: &str,
    gate_url: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    charset_attr: Option<&str>,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(Vec<CspPolicy>, String)>,
    self_origin: Option<Origin>,
    referrer_policy: lumen_network::ReferrerPolicy,
    media_ctx: &lumen_css_parser::MediaContext,
    apply: bool,
) {
    let proxy = feed.proxy.clone();
    let (tab_id, generation) = (feed.tab_id, feed.generation);
    let node_raw = node.index() as u32;
    // LOAD-4: `load` окна ждёт этот лист (HTML LS §4.6.7) — `−1` уходит
    // в шелле, когда событие обработано и лист применён
    // (`Lumen::pending_late_css`), чтобы `load` не обогнал стили.
    let outstanding = std::sync::Arc::clone(&feed.outstanding);
    outstanding.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let Ok(sub_url) = lumen_core::url::Url::parse(gate_url) else {
        // Битая цель не даст ответа никогда — как и синхронная ветка, она
        // означает провал загрузки.
        let _ = proxy.send_event(crate::page_load::LoadEvent::LateStylesheet(
            Box::new(crate::page_load::LateStylesheet {
                node: node_raw,
                ok: false,
                text: String::new(),
                registry_text: String::new(),
                import_sheets: Vec::new(),
                blocked_imports: Vec::new(),
                apply,
            }),
            tab_id,
            generation,
        ));
        return;
    };
    let fetch_base = base.clone();
    let fetch_sink = Arc::clone(sink);
    let fetch_jar = cookie_jar.clone();
    // Разбор идёт на потоке пула прогрева — тот же код, что у синхронной ветки.
    let href = href.to_owned();
    let charset_attr = charset_attr.map(str::to_owned);
    let base = base.clone();
    let sink = Arc::clone(sink);
    let media_ctx = media_ctx.clone();
    crate::prefetch::PREFETCH_CACHE.warm_with(
        generation,
        gate_url,
        move || fetch_stylesheet_bytes(&sub_url, &fetch_base, &fetch_sink, fetch_jar, referrer_policy),
        move |_result| {
            let gate_ref = csp_gate.as_ref().map(|(p, _)| (p.as_slice(), self_origin.as_ref()));
            let import_jar = cookie_jar.clone();
            let payload = match fetch_stylesheet_for_cascade(
                &href,
                &base,
                &sink,
                cookie_jar,
                charset_attr.as_deref(),
                referring_encoding,
                gate_ref,
                referrer_policy,
            ) {
                Some((text, sheet_base, encoding)) => {
                    // CSSOM-реестр получает текст до разворота `@import` и
                    // сами импортированные листы — `cssRules` показывает
                    // `CSSImportRule`, а не плоский список правил.
                    let registry_text = text.clone();
                    let import_sheets = resolve_import_sheets(
                        &text,
                        &sheet_base,
                        &sink,
                        import_jar.clone(),
                        &media_ctx,
                        &mut std::collections::HashSet::new(),
                        0,
                        encoding,
                        gate_ref,
                        referrer_policy,
                    );
                    let (text, blocked) = inline_css_imports(
                        &text,
                        &sheet_base,
                        &sink,
                        import_jar,
                        &media_ctx,
                        &mut std::collections::HashSet::new(),
                        0,
                        encoding,
                        gate_ref,
                        referrer_policy,
                    );
                    // LOAD-4: нарушение `style-src` на `@import` позднего листа —
                    // тем же `securitypolicyviolation`-путём, что синхронный
                    // проход диспатчит из `blocked_by_style_src`; пустой список
                    // текстов заменяется объединённым текстом политики, как и там.
                    let blocked = match csp_gate.as_ref() {
                        Some((policy, original)) => blocked
                            .into_iter()
                            .map(|url| {
                                let texts = crate::csp_enforce::violating_fetch_policy(
                                    policy,
                                    &lumen_network::csp::CspDirective::StyleSrcElem,
                                    &url,
                                    self_origin.as_ref(),
                                );
                                let texts: Vec<String> = if texts.is_empty() {
                                    vec![original.clone()]
                                } else {
                                    texts.iter().map(|t| (*t).to_owned()).collect()
                                };
                                (url, texts)
                            })
                            .collect(),
                        None => Vec::new(),
                    };
                    crate::page_load::LateStylesheet {
                        node: node_raw,
                        ok: true,
                        text,
                        registry_text,
                        import_sheets,
                        blocked_imports: blocked,
                        apply,
                    }
                }
                None => crate::page_load::LateStylesheet {
                    node: node_raw,
                    ok: false,
                    text: String::new(),
                    registry_text: String::new(),
                    import_sheets: Vec::new(),
                    blocked_imports: Vec::new(),
                    apply,
                },
            };
            let _ = proxy.send_event(crate::page_load::LoadEvent::LateStylesheet(
                Box::new(payload),
                tab_id,
                generation,
            ));
        },
    );
}

/// Тексты листов по узлам-владельцам в порядке документа (BUG-1413).
pub(crate) type SheetChunks = Vec<(NodeId, String)>;

/// BUG-1413: разворачивает `@import` каждого инлайнового `<style>` отдельно.
///
/// `@import` действует только в начале СВОЕГО листа, поэтому импорты кладутся
/// перед текстом именно этого `<style>`, а не одним префиксом на весь документ
/// (иначе импортированный лист обгонял бы `<link>`, стоящий выше `<style>`).
/// Возвращает листы с уже подставленными импортами, префикс каждого (его
/// хранит `DynamicCssBase`, чтобы пересборка после поздней вставки `<style>`
/// шла без сети) и общий список URL, заблокированных `style-src`.
#[allow(clippy::too_many_arguments)] // fetch context threaded through, same shape as `inline_css_imports`
pub(crate) fn resolve_inline_style_imports(
    chunks: &[(NodeId, String)],
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    media_ctx: &lumen_css_parser::MediaContext,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> (SheetChunks, std::collections::HashMap<NodeId, String>, Vec<String>) {
    let mut resolved = Vec::with_capacity(chunks.len());
    let mut prefixes = std::collections::HashMap::new();
    let mut blocked = Vec::new();
    for (id, text) in chunks {
        let (full, blocked_imports) = inline_css_imports(
            text,
            base,
            sink,
            cookie_jar.clone(),
            media_ctx,
            &mut std::collections::HashSet::new(),
            0,
            referring_encoding,
            csp_gate,
            referrer_policy,
        );
        blocked.extend(blocked_imports);
        // `inline_css_imports` возвращает `<импорты> + <исходный текст>`.
        if full.len() > text.len() {
            prefixes.insert(*id, full[..full.len() - text.len()].to_owned());
        }
        resolved.push((*id, full));
    }
    (resolved, prefixes, blocked)
}

/// Загружает текст одной таблицы стилей, разрешённой относительно `base`.
///
/// Обрабатывает локальные пути (`file://`/относительные — читаются с диска)
/// и `http(s)` (через prefetch-кэш, как `<link rel=stylesheet>`). Возвращает
/// текст листа, его разрешённый [`ResourceBase`] (чтобы вложенные `@import`
/// резолвились относительно собственного URL листа, а не документа) и
/// кодировку, в которой лист был декодирован — она же становится
/// `referring_encoding` для его собственных `@import` (BUG-509). При любой
/// ошибке resolve/чтения/сети — `None` (залогировано), поэтому один битый
/// `@import`/`<link>` не валит весь рендер.
///
/// `link_charset_attr`/`referring_encoding` — два нижних яруса CSS Syntax L3
/// «determine the fallback encoding»
/// (<https://drafts.csswg.org/css-syntax-3/#determine-the-fallback-encoding>):
/// значение атрибута `<link charset=…>` (`None` для `@import`, у него такого
/// атрибута нет) и кодировка ссылающегося документа/листа. Полный порядок
/// приоритетов реализует [`lumen_encoding::detect_stylesheet_encoding`].
///
/// `csp_gate` — GAP-CSPENF срез 47: `upgrade-insecure-requests` переписывает
/// схему `http:` → `https:` ДО фактического запроса (та же точка, что срезы
/// 43-45 уже дали картинкам и `<script src>`); `None` = политики без
/// `upgrade-insecure-requests` вовсе, тогда ветка `ResolvedResource::Url`
/// фетчит `url` как раньше, без изменений.
#[allow(clippy::too_many_arguments)] // fetch context threaded through, same shape as `inline_css_imports`
fn fetch_stylesheet_text(
    href: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    link_charset_attr: Option<&str>,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Option<(String, ResourceBase, lumen_encoding::Encoding)> {
    match base.resolve(href) {
        ResolvedResource::File(path) => match std::fs::read(&path) {
            Ok(bytes) => {
                eprintln!("Загружен CSS: {}", path.display());
                let encoding = lumen_encoding::detect_stylesheet_encoding(
                    &bytes,
                    None,
                    link_charset_attr,
                    Some(referring_encoding),
                );
                Some((
                    lumen_encoding::decode(encoding, &bytes),
                    ResourceBase::file_base(path),
                    encoding,
                ))
            }
            Err(e) => {
                eprintln!("Пропуск CSS {}: {e}", path.display());
                None
            }
        },
        ResolvedResource::Url(_) => {
            use lumen_core::url::Url;

            // GAP-CSPENF срез 47: апгрейженный адрес идёт в фактический
            // запрос, тем же принципом, что `scripts.rs::resolve_script_sources`
            // уже даёт `<script src>` (срез 45) — гейт (вызывающая сторона) и
            // фетч обязаны видеть один и тот же `https://`-адрес. LOAD-4: он же
            // ключ слотов `PREFETCH_CACHE` у поздней подписки.
            let url = stylesheet_gate_url(href, base, csp_gate);

            let sub_url = match Url::parse(&url) {
                Ok(u) => u,
                Err(e) => { eprintln!("Пропуск CSS {url}: {e}"); return None; }
            };

            // Cross-origin stylesheets are allowed by the web platform:
            // `<link rel=stylesheet>` is fetched in no-cors mode and the
            // resulting styles apply normally (Fetch §request, HTML §link).
            // CORS only gates script-level CSSOM reads (cssRules), not the
            // visual application — so we fetch cross-origin CSS like any
            // browser. Real sites host CSS on CDN subdomains (icdn.*,
            // static.*); blocking them left pages unstyled.

            // BUG-171: read through the prefetch cache — the streaming thread
            // warms linked stylesheets with this same client, so the cascade
            // concatenation here reuses identical bytes without a second fetch.
            // PERF-1: one span per stylesheet fetch.
            let mut fetch_span = lumen_core::trace::span(format!("css {url}"), "net");
            let resource = crate::prefetch::PREFETCH_CACHE.fetch_current(&url, || {
                fetch_stylesheet_bytes(&sub_url, base, sink, cookie_jar.clone(), referrer_policy)
            });
            match resource {
                Ok(resource) => {
                    fetch_span.set_bytes(resource.body.len());
                    let encoding = lumen_encoding::detect_stylesheet_encoding(
                        &resource.body,
                        resource.content_type.as_deref(),
                        link_charset_attr,
                        Some(referring_encoding),
                    );
                    Some((
                        lumen_encoding::decode(encoding, &resource.body),
                        ResourceBase::url_base(url),
                        encoding,
                    ))
                }
                Err(e) => { eprintln!("Пропуск CSS {url}: {e}"); None }
            }
        }
    }
}

/// Сырые байты внешнего листа через клиент подресурсов.
///
/// LOAD-4: один фетч на два пути — синхронный ([`fetch_stylesheet_text`] через
/// [`crate::prefetch::PrefetchCache::fetch_current`]) и позднюю подписку
/// ([`subscribe_late_stylesheet`] через
/// [`crate::prefetch::PrefetchCache::warm_with`]). Оба кладут в слот
/// `PREFETCH_CACHE` одни и те же байты, поэтому каскад и поздний лист не
/// расходятся (BUG-1116: дубля запроса тоже нет).
fn fetch_stylesheet_bytes(
    sub_url: &lumen_core::url::Url,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Result<crate::prefetch::CachedResource, String> {
    let client = base.http_client_for_subresource_with_policy(
        Arc::clone(sink),
        cookie_jar.clone(),
        referrer_policy,
    );
    client
        .fetch_subresource_with_links(sub_url, lumen_network::RequestDestination::Style)
        .map(|(body, content_type, links)| {
            // BUG-906: `Link:` header of the stylesheet response.
            crate::page_source::emit_link_hints(&links, sub_url, sink, cookie_jar, &[]);
            crate::prefetch::CachedResource { body, content_type }
        })
        .map_err(|e| e.to_string())
}

/// [`fetch_stylesheet_text`] для каскада: относительные `url()` листа
/// переписаны в абсолютные от URL самого листа (BUG-1127, CSS Values §4.3) —
/// после склейки листов в один текст база каждого теряется, и шрифты/фоны
/// резолвились бы от документа. Реестр CSSOM ([`build_stylesheet_node_registry`])
/// берёт сырой текст, чтобы `cssText` сохранял запись автора.
#[allow(clippy::too_many_arguments)] // same fetch context as `fetch_stylesheet_text`
fn fetch_stylesheet_for_cascade(
    href: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    link_charset_attr: Option<&str>,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Option<(String, ResourceBase, lumen_encoding::Encoding)> {
    let (text, sheet_base, encoding) = fetch_stylesheet_text(
        href,
        base,
        sink,
        cookie_jar,
        link_charset_attr,
        referring_encoding,
        csp_gate,
        referrer_policy,
    )?;
    let text = crate::css_url_rebase::rebase_css_urls(&text, &sheet_base);
    Some((text, sheet_base, encoding))
}

/// Максимальная глубина вложенности `@import` (защита от рекурсии/циклов).
const MAX_CSS_IMPORT_DEPTH: u32 = 16;

/// Рекурсивно резолвит `@import`-правила в `css_text`, возвращая текст с
/// **предпосланным** содержимым каждой импортированной таблицы.
///
/// Per CSS Cascade L4 §6.5: правила импортированного листа предшествуют
/// собственным правилам импортирующего листа (импорт «раньше» в порядке
/// каскада). URL резолвятся относительно `base` (расположения самого листа —
/// см. [`fetch_stylesheet_text`]), поэтому вложенные импорты корректны.
/// Импорты, чей media-query не матчит `media_ctx` (Media Queries L4), не
/// загружаются вовсе — их правила всё равно неприменимы. `seen` хранит уже
/// разрешённые URL и защищает от циклов (`a → b → a`) и повторной загрузки;
/// `depth` ограничивает глубину вложенности.
///
/// Директивы `@import …;` остаются в исходном тексте — парсер каскада
/// собирает их в `Stylesheet::imports` и игнорирует (повторной загрузки нет),
/// так что двойного применения не происходит.
///
/// `csp_gate` — GAP-CSPENF срез 38: политика (и origin документа, для
/// `'self'`) владельца этого листа, та же пара, что все fetch-гейты этого
/// файла (`style_src_blocked` в [`load_linked_stylesheets`]) уже принимают.
/// До этого среза `@import` не проверялся вообще ни на одном из трёх сайтов
/// вызова (внешний `<link>` внутри самого себя, инлайновый `<style>`
/// страницы, инлайновый `<style>` `<iframe>`) — CSP3 §6.4.1 требует того же
/// `style-src`-гейта для цели `@import`, что и для самого `<link>`, но
/// разбор листа никогда не сверялся с политикой. Проверяется КАЖДЫЙ уровень
/// вложенности: `csp_gate` передаётся дальше без изменений в рекурсивный
/// вызов — политика одна на весь документ, а не своя у каждого
/// импортированного листа (импортированный лист не приносит своей CSP).
/// Возвращает вторым элементом resolved URL каждой заблокированной цели, в
/// том же общем формате, что [`load_linked_stylesheets`] уже даёт для
/// заблокированного `<link>` — вызывающая сторона подмешивает его в
/// `blocked_by_style_src` для одного и того же `securitypolicyviolation`-пути
/// (`violatedDirective="style-src-elem"`, `blockedURI` = URL импорта).
#[allow(clippy::too_many_arguments)] // recursive helper threading fetch context — see BUG-509
pub(crate) fn inline_css_imports(
    css_text: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    media_ctx: &lumen_css_parser::MediaContext,
    seen: &mut std::collections::HashSet<String>,
    depth: u32,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> (String, Vec<String>) {
    let mut blocked = Vec::new();
    // Быстрый путь: нет токена `@import` вовсе → лишний парс не нужен
    // (подавляющее большинство листов). Ложные срабатывания (например
    // `@import` внутри комментария) безопасны — последующий парс правильно
    // не найдёт импорта и вернёт текст как есть.
    if !contains_ignore_ascii_case(css_text.as_bytes(), b"@import") {
        return (css_text.to_owned(), blocked);
    }
    let parsed = lumen_css_parser::parse(css_text);
    if parsed.imports.is_empty() {
        return (css_text.to_owned(), blocked);
    }
    if depth >= MAX_CSS_IMPORT_DEPTH {
        eprintln!("Пропуск @import: превышена глубина вложенности ({MAX_CSS_IMPORT_DEPTH})");
        return (css_text.to_owned(), blocked);
    }

    let mut prefix = String::new();
    for imp in &parsed.imports {
        // Media Queries L4: не матчащий контекст импорт не применяется.
        if !imp.media.matches(media_ctx) {
            continue;
        }
        // CSS Cascade L5 §6.5: `supports(<condition>)` — ложное условие
        // отключает импорт целиком, лист даже не запрашивается.
        if let Some(cond) = &imp.supports
            && !cond.evaluate(lumen_css_parser::SUPPORTED_PROPERTIES)
        {
            continue;
        }
        // Цикл/дубликат: ключ = абсолютный резолв URL относительно текущего листа.
        let key = base.resolve_str(&imp.url);
        if !seen.insert(key.clone()) {
            continue;
        }
        // GAP-CSPENF срез 38: `style-src`/`default-src` против цели `@import`,
        // до сети — тот же принцип «заблокированный фетч не идёт в сеть
        // вовсе», что `load_linked_stylesheets` уже даёт `<link>`.
        //
        // Срез 47: `upgrade-insecure-requests` переписывает `key` ДО этого
        // гейта (та же схема, что `load_linked_stylesheets` уже даёт
        // `<link>`) — гейт и фактический фетч (`fetch_stylesheet_text`,
        // принимающая тот же `csp_gate`) обязаны видеть один адрес. `seen`
        // остаётся на сыром `key` — дедуп циклов не вопрос безопасности.
        if let Some((policy, self_origin)) = csp_gate {
            let upgraded = crate::csp_enforce::upgrade_insecure_url(policy, &key);
            let gate_url = upgraded.as_deref().unwrap_or(&key);
            if crate::csp_enforce::style_src_blocked(policy, gate_url, self_origin) {
                blocked.push(gate_url.to_owned());
                continue;
            }
        }
        let Some((text, imp_base, imp_encoding)) = fetch_stylesheet_for_cascade(
            &imp.url,
            base,
            sink,
            cookie_jar.clone(),
            None, // `@import` has no `<link charset>`-equivalent attribute
            referring_encoding,
            csp_gate,
            referrer_policy,
        ) else {
            continue;
        };
        let (resolved, nested_blocked) = inline_css_imports(
            &text,
            &imp_base,
            sink,
            cookie_jar.clone(),
            media_ctx,
            seen,
            depth + 1,
            imp_encoding,
            csp_gate,
            referrer_policy,
        );
        blocked.extend(nested_blocked);
        // CSS Cascade L5 §6.5: `layer`/`layer(<name>)` помещает правила
        // импортированного листа в cascade layer — оборачиваем текст в
        // `@layer <name> { … }`. Имя уже проверено парсером (`is_layer_name`),
        // так что в текст попадает только ident с точками.
        match &imp.layer {
            Some(lumen_css_parser::ImportLayer::Named(name)) => {
                prefix.push_str(&format!("@layer {name} {{\n{resolved}\n}}"));
            }
            Some(lumen_css_parser::ImportLayer::Anonymous) => {
                prefix.push_str(&format!("@layer {{\n{resolved}\n}}"));
            }
            None => prefix.push_str(&resolved),
        }
        if !prefix.ends_with('\n') {
            prefix.push('\n');
        }
    }

    if prefix.is_empty() {
        return (css_text.to_owned(), blocked);
    }
    prefix.push_str(css_text);
    (prefix, blocked)
}

/// Разрешает `@import` листа в записи [`lumen_css_parser::ImportSheet`] для
/// CSSOM (`CSSImportRule.styleSheet`) — тот же набор гейтов и фетчей, что у
/// [`inline_css_imports`], но результат не склеивается в текст, а остаётся
/// деревом листов: `cssRules` импортирующего листа обязан показывать сам
/// `@import`, а не развёрнутые правила (CSSOM §6.4.3, `insertRule` ordering).
///
/// Возвращает по одной записи на КАЖДЫЙ ведущий `@import` исходного текста —
/// включая отсеянные (`sheet: None`), потому что `CssomTree` показывает все
/// `@import` правила, а `import_sheets` адресуется их порядковым номером.
/// Рекурсия повторяет структуру самих импортов: у каждого разрешённого листа
/// своё `import_sheets`.
#[allow(clippy::too_many_arguments)] // fetch context threaded through, same shape as `inline_css_imports`
pub(crate) fn resolve_import_sheets(
    css_text: &str,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    media_ctx: &lumen_css_parser::MediaContext,
    seen: &mut std::collections::HashSet<String>,
    depth: u32,
    referring_encoding: lumen_encoding::Encoding,
    csp_gate: Option<(&[CspPolicy], Option<&Origin>)>,
    referrer_policy: lumen_network::ReferrerPolicy,
) -> Vec<lumen_css_parser::ImportSheet> {
    let parsed = lumen_css_parser::parse(css_text);
    let imports = parsed.imports;
    if imports.is_empty() {
        return Vec::new();
    }
    let failed = |imp: &lumen_css_parser::ImportRule| lumen_css_parser::ImportSheet {
        href: imp.url.clone(),
        sheet: None,
    };
    if depth >= MAX_CSS_IMPORT_DEPTH
        || !contains_ignore_ascii_case(css_text.as_bytes(), b"@import")
    {
        return imports.iter().map(failed).collect();
    }
    let mut out = Vec::with_capacity(imports.len());
    for imp in &imports {
        // Те же гейты, что `inline_css_imports`: не матчащий media/supports
        // и CSP-отказ дают `styleSheet === null`.
        let gated = !imp.media.matches(media_ctx)
            || imp
                .supports
                .as_ref()
                .is_some_and(|cond| !cond.evaluate(lumen_css_parser::SUPPORTED_PROPERTIES));
        if gated {
            out.push(failed(imp));
            continue;
        }
        let key = base.resolve_str(&imp.url);
        if !seen.insert(key.clone()) {
            out.push(failed(imp));
            continue;
        }
        if let Some((policy, self_origin)) = csp_gate {
            let upgraded = crate::csp_enforce::upgrade_insecure_url(policy, &key);
            let gate_url = upgraded.as_deref().unwrap_or(&key);
            if crate::csp_enforce::style_src_blocked(policy, gate_url, self_origin) {
                out.push(failed(imp));
                continue;
            }
        }
        // Сырой текст, как у реестра `<link>` (`fetch_stylesheet_text`, без
        // `url()`-ребейза `fetch_stylesheet_for_cascade`): `cssText`
        // импортированного листа сохраняет запись автора.
        let Some((text, imp_base, imp_encoding)) = fetch_stylesheet_text(
            &imp.url,
            base,
            sink,
            cookie_jar.clone(),
            None,
            referring_encoding,
            csp_gate,
            referrer_policy,
        ) else {
            out.push(failed(imp));
            continue;
        };
        let mut child = lumen_css_parser::parse(&text);
        child.import_sheets = resolve_import_sheets(
            &text,
            &imp_base,
            sink,
            cookie_jar.clone(),
            media_ctx,
            seen,
            depth + 1,
            imp_encoding,
            csp_gate,
            referrer_policy,
        );
        out.push(lumen_css_parser::ImportSheet {
            href: imp.url.clone(),
            sheet: Some(Arc::new(child)),
        });
    }
    out
}

/// ASCII-case-insensitive поиск подстроки `needle` в `haystack` без аллокаций.
pub(crate) fn contains_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return needle.is_empty();
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Один `<style>`/`<link rel=stylesheet>`, отдельно распарсенный — единица,
/// которую `document.styleSheets`/`element.sheet` (CSSOM-1 срез 3) читают по
/// одной на элемент, в отличие от единого смерженного [`PageCascade::sheet`].
/// См. «Архитектурный пробел» в `docs/tasks/p1-cssom-1-stylesheets.md`.
///
/// Канонический тип — [`lumen_css_parser::StylesheetNodeEntry`]: `crates/js`
/// читает тот же реестр (`V8JsRuntime::update_stylesheet_nodes`), а
/// `lumen-js` не может зависеть от `lumen-shell` (наслоение), поэтому тип
/// живёт в общем для обоих сиблинге — `lumen-css-parser`. Реэкспорт здесь
/// оставляет имя `StylesheetNodeEntry` рабочим для существующих импортов
/// (`main.rs`, `page_pipeline.rs`) без правки их `use`.
pub(crate) use lumen_css_parser::StylesheetNodeEntry;

/// Один `<style>`/`<link rel=stylesheet>` в порядке документа, ещё без
/// разобранного текста — промежуточное значение
/// [`build_stylesheet_node_registry`].
enum StylesheetOwner {
    Style(NodeId),
    Link(NodeId, String, Option<String>),
}

/// Строит [`StylesheetNodeEntry`] по одному на `<style>`/`<link
/// rel=stylesheet>`, в порядке документа — реестр, который срез 3 отдаёт как
/// `document.styleSheets`.
///
/// Парсит текст каждого элемента отдельно от смерженного листа
/// [`build_page_cascade`]: тело `<link>` берётся из того же
/// `PREFETCH_CACHE`, что уже прогрет каскадом (`fetch_stylesheet_text`), так
/// что цена — лишний разбор CSS на элемент, не лишняя сеть. `media` здесь
/// осознанно не проверяется — принадлежность листа `document.styleSheets` не
/// зависит от того, матчит ли сейчас его `media` (CSSOM); этот гейт остаётся
/// только в [`collect_link_hrefs`] для каскада. Лист, чей `<link>` не
/// загрузился, в реестр не попадает — `element.sheet` для него останется
/// `null` на стороне JS (срез 3), как и для реального провала загрузки.
///
/// LOAD-4: `late` — живое окно; `<link>`, чья загрузка ещё идёт, в реестр
/// сейчас не входит (ждать её здесь — та же блокировка финала, что снята в
/// [`load_linked_stylesheets`]). Такой лист допишет
/// `Lumen::apply_late_stylesheet`, когда байты придут.
pub(crate) fn build_stylesheet_node_registry(
    doc: &Document,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    late: bool,
    media_ctx: Option<&lumen_css_parser::MediaContext>,
) -> Vec<StylesheetNodeEntry> {
    let mut owners = Vec::new();
    collect_stylesheet_owners(doc, doc.root(), &mut owners);
    let doc_encoding = document_encoding(doc);

    // GAP-CSPENF срез 47: тот же `csp_gate`, что `load_linked_stylesheets`
    // уже считает для того же документа — без него этот проход резолвил бы
    // и лукапил `PREFETCH_CACHE` по сырому (не апгрейженному) URL, промахнулся
    // мимо записи, сделанной апгрейженным фетчем, и тихо сходил бы в сеть по
    // `http://` второй раз только ради заполнения `document.styleSheets`.
    let csp_gate = {
        let root = doc.root();
        crate::csp_enforce::document_csp_policy(doc, root)
    };
    let self_origin = base.origin();
    let gate_ref = csp_gate.as_ref().map(|(p, _)| (p.as_slice(), self_origin.as_ref()));
    // GAP-REFERRER срез 4: same document-resolved policy as
    // `load_linked_stylesheets` — this registry hits the same
    // `PREFETCH_CACHE` entry, so the two must agree on the request that
    // filled it.
    let referrer_policy = crate::resource_base::document_referrer_policy(doc);

    let preferred = doc.preferred_sheet_set();
    let mut out = Vec::with_capacity(owners.len());
    for owner in owners {
        match owner {
            StylesheetOwner::Style(id) => {
                let text = style_element_text(doc, id);
                // CSSOM-1: `cssRules` листа `<style>` отражает исходный текст
                // — `@import` остаётся одним `CSSImportRule`, а импортированные
                // правила доступны через `CSSImportRule.styleSheet` (shell
                // разрешает их в `Stylesheet::import_sheets` тем же
                // `inline_css_imports`-набором гейтов, что и каскад; байты
                // `@import` уже прогреты `PREFETCH_CACHE` каскадным проходом).
                // Разворачивать текст здесь нельзя: `CssomTree` строится из
                // `source`, и плоский список импорта ломал бы `cssRules` и
                // `insertRule` (порядок `@import` — CSSOM §6.4.3).
                let mut sheet = lumen_css_parser::parse(&text);
                if let Some(ctx) = media_ctx {
                    sheet.import_sheets = resolve_import_sheets(
                        &text,
                        base,
                        sink,
                        cookie_jar.clone(),
                        ctx,
                        &mut std::collections::HashSet::new(),
                        0,
                        doc_encoding,
                        gate_ref,
                        referrer_policy,
                    );
                }
                out.push(StylesheetNodeEntry {
                    node: id.index() as u32,
                    sheet: Arc::new(sheet),
                    disabled: !doc.sheet_owner_enabled(id, preferred.as_deref()),
                });
            }
            // BUG-1554: `<link disabled>` — не лист вовсе (HTML LS §4.6.7).
            // `link_load_claimed`: динамический `<link>`, чью загрузку ведёт
            // JS-загрузчик шима, — шелл его не фетчит (см. `link_load_claims`),
            // иначе один лист получал бы два фетча и две записи resource timing.
            StylesheetOwner::Link(id, ..) if doc.link_has_no_sheet(id) || doc.link_load_claimed(id) => {}
            StylesheetOwner::Link(id, href, charset_attr) => {
                // BUG-1180: тот же гейт `style-src`, что `load_linked_stylesheets`
                // ставит каскаду, — иначе вставленный скриптом `<link>` под
                // `style-src 'none'` уходил бы в сеть отсюда и его лист попадал
                // в `document.styleSheets`, а через него в `getComputedStyle`.
                // Нарушение здесь не сообщается: его уже отправил путь каскада.
                if let Some((policy, _original)) = &csp_gate {
                    let gate_url = stylesheet_gate_url(&href, base, gate_ref);
                    let nonce = doc.get(id).get_attr("nonce");
                    if crate::csp_enforce::style_link_blocked(policy, &gate_url, self_origin.as_ref(), nonce) {
                        continue;
                    }
                }
                // LOAD-4: незавершённая загрузка не блокирует финальный проход —
                // запись реестра появится вместе с поздним листом.
                if late
                    && matches!(base.resolve(&href), ResolvedResource::Url(_))
                    && crate::prefetch::PREFETCH_CACHE
                        .try_fetch_current(&stylesheet_gate_url(&href, base, gate_ref))
                        .is_none()
                {
                    continue;
                }
                if let Some((text, sheet_base, sheet_encoding)) = fetch_stylesheet_text(
                    &href,
                    base,
                    sink,
                    cookie_jar.clone(),
                    charset_attr.as_deref(),
                    doc_encoding,
                    gate_ref,
                    referrer_policy,
                ) {
                    // `CSSImportRule.styleSheet` — тот же набор разрешённых
                    // импортов, что `inline_css_imports` даёт каскаду, но
                    // раздельными листами (см. `Stylesheet::import_sheets`).
                    let import_sheets = media_ctx
                        .map(|ctx| {
                            resolve_import_sheets(
                                &text,
                                &sheet_base,
                                sink,
                                cookie_jar.clone(),
                                ctx,
                                &mut std::collections::HashSet::new(),
                                0,
                                sheet_encoding,
                                gate_ref,
                                referrer_policy,
                            )
                        })
                        .unwrap_or_default();
                    let mut sheet = lumen_css_parser::parse(&text);
                    sheet.import_sheets = import_sheets;
                    out.push(StylesheetNodeEntry {
                        node: id.index() as u32,
                        sheet: Arc::new(sheet),
                        disabled: !doc.sheet_owner_enabled(id, preferred.as_deref()),
                    });
                }
            }
        }
    }
    out
}

/// LOAD-4: позиция узла-владельца листа в `document.styleSheets` — сколько
/// владельцев (`<style>`/`<link rel=stylesheet>`) стоит раньше него в порядке
/// дерева. Поздний лист вставляет свою запись по ней
/// (`Lumen::apply_late_stylesheet`); сам каскад порядок берёт из
/// `doc_extract::merge_sheet_chunks`, а реестру CSSOM нужен свой. Владелец,
/// чей лист в реестр не попал (не загрузился/`disabled`), сдвигает позицию на
/// единицу вниз — `document.styleSheets` от этого не ломается, а каскад
/// считается по дереву и от позиции не зависит.
pub(crate) fn stylesheet_owner_index(doc: &Document, node: NodeId) -> usize {
    let mut owners = Vec::new();
    collect_stylesheet_owners(doc, doc.root(), &mut owners);
    owners
        .iter()
        .position(|o| match o {
            StylesheetOwner::Style(id) => *id == node,
            StylesheetOwner::Link(id, ..) => *id == node,
        })
        .unwrap_or(owners.len())
}

/// Рекурсивная половина [`build_stylesheet_node_registry`] — один обход,
/// а не два (как у `walk_style_blocks`/`collect_link_hrefs`), чтобы `<style>`
/// и `<link>` вышли в истинном порядке документа, а не сгруппированными по
/// тегу.
fn collect_stylesheet_owners(doc: &Document, id: NodeId, out: &mut Vec<StylesheetOwner>) {
    let node = doc.get(id);
    if let NodeData::Element { name, attrs } = &node.data {
        if name.local == "style" {
            out.push(StylesheetOwner::Style(id));
            return;
        }
        if name.local == "link" {
            let rel = attrs
                .iter()
                .find(|a| a.name.local == "rel")
                .map(|a| a.value.as_str())
                .unwrap_or("");
            let href = attrs
                .iter()
                .find(|a| a.name.local == "href")
                .map(|a| a.value.as_str())
                .unwrap_or("");
            if rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet"))
                && !href.is_empty()
            {
                // BUG-509: legacy `<link charset=…>` — one tier of CSS
                // Syntax L3 "determine the fallback encoding".
                let charset = attrs
                    .iter()
                    .find(|a| a.name.local == "charset")
                    .map(|a| a.value.clone());
                out.push(StylesheetOwner::Link(id, href.to_owned(), charset));
            }
            return;
        }
    }
    for &child in &node.children {
        collect_stylesheet_owners(doc, child, out);
    }
}

/// Текст прямых текстовых детей одного `<style>`-узла (без обхода вглубь —
/// как [`walk_style_blocks`], но для одного узла, а не всех сразу).
fn style_element_text(doc: &Document, id: NodeId) -> String {
    let mut out = String::new();
    for &child in &doc.get(id).children {
        if let NodeData::Text(s) = &doc.get(child).data {
            out.push_str(s);
        }
    }
    out
}

/// Разобрать псевдо-атрибуты `<?xml-stylesheet ...?>` (`name="value"` /
/// `name='value'`, XML §2.3 `Attribute`-грамматика без декларации DTD) — та
/// же синтаксическая форма, что и у обычных XML-атрибутов, но живёт в теле
/// processing instruction, а не в теге, поэтому обычный аттрибут-парсер
/// токенизатора сюда не дотягивается.
fn parse_pi_pseudo_attrs(data: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = data.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if name_start == i {
            break;
        }
        let name = data[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(&quote) = bytes.get(i).filter(|b| **b == b'"' || **b == b'\'') else {
            break;
        };
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let value = data[value_start..i].to_owned();
        i += 1;
        out.push((name, value));
    }
    out
}

/// Собрать `(узел, href, charset-атрибут)` каждого `<link rel=stylesheet>`,
/// который попадёт в каскад.
///
/// Узел нужен BUG-804: по нему [`load_linked_stylesheets`] потом сообщает
/// JS-стороне исход загрузки, чтобы элемент выстрелил `load`/`error`. Раньше
/// собирались одни адреса, и связи «этот лист — этот элемент» не существовало.
/// `charset` — легаси-атрибут `<link>` (HTML LS), один из ярусов CSS Syntax L3
/// «determine the fallback encoding» (BUG-509).
pub(crate) fn collect_link_hrefs(doc: &Document, id: NodeId, out: &mut Vec<(NodeId, String, Option<String>, Option<String>)>, media_ctx: &lumen_css_parser::MediaContext) {
    let preferred = doc.preferred_sheet_set();
    collect_link_hrefs_in(doc, id, out, media_ctx, preferred.as_deref());
}

/// Обход [`collect_link_hrefs`]: `preferred` — выбранный набор листов документа (BUG-1554),
/// посчитанный один раз на весь обход.
fn collect_link_hrefs_in(doc: &Document, id: NodeId, out: &mut Vec<(NodeId, String, Option<String>, Option<String>)>, media_ctx: &lumen_css_parser::MediaContext, preferred: Option<&str>) {
    let node = doc.get(id);
    if let NodeData::ProcessingInstruction { target, data } = &node.data {
        if target == "xml-stylesheet" {
            let pseudo = parse_pi_pseudo_attrs(data);
            let get = |k: &str| pseudo.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
            let sheet_type = get("type").unwrap_or("text/css");
            let href = get("href").unwrap_or("");
            let media = get("media").unwrap_or("");
            let alternate = get("alternate").unwrap_or("no");
            // `alternate="yes"` без `<link rel="alternate stylesheet">`-эквивалента
            // выбора пользователем — тот же принцип, что и обычный alternate
            // `<link>`: не входит в каскад по умолчанию.
            if (sheet_type.is_empty() || sheet_type.eq_ignore_ascii_case("text/css"))
                && !href.is_empty()
                && !alternate.eq_ignore_ascii_case("yes")
                && link_media_matches(media, media_ctx)
            {
                // `<?xml-stylesheet?>` не несёт `referrerpolicy`-псевдоатрибута
                // ни по одной спеке — всегда на политику документа.
                out.push((id, href.to_owned(), None, None));
            }
        }
        return;
    }
    if let NodeData::Element { name, attrs } = &node.data
        && name.local == "link"
    {
        let rel = attrs
            .iter()
            .find(|a| a.name.local == "rel")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        let href = attrs
            .iter()
            .find(|a| a.name.local == "href")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        // BUG-268: print-only (и вообще не матчащие контекст) листы не
        // вливаются в каскад — их правила не обёрнуты в `@media`, каскад
        // сам их не отфильтрует.
        let media = attrs
            .iter()
            .find(|a| a.name.local == "media")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        if rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet"))
            && !href.is_empty()
            && link_media_matches(media, media_ctx)
            // BUG-1554: `<link disabled>`, alternate и лист не из выбранного набора каскаду не нужны.
            && !doc.link_has_no_sheet(id)
            && !doc.link_load_claimed(id)
            && doc.sheet_owner_enabled(id, preferred)
        {
            let charset = attrs
                .iter()
                .find(|a| a.name.local == "charset")
                .map(|a| a.value.clone());
            // GAP-REFERRER срез 6: `referrerpolicy` на `<link>` переопределяет
            // политику документа только для запроса этого листа.
            let referrer_policy = attrs
                .iter()
                .find(|a| a.name.local == "referrerpolicy")
                .map(|a| a.value.clone())
                .filter(|s| !s.is_empty());
            out.push((id, href.to_owned(), charset, referrer_policy));
        }
        return;
    }
    for &child in &node.children {
        collect_link_hrefs_in(doc, child, out, media_ctx, preferred);
    }
}

/// `<link rel=stylesheet>`, чей `media` НЕ матчит `media_ctx` — зеркало
/// [`collect_link_hrefs_in`] без media-гейта: те же элементы, но только
/// когда `link_media_matches` отвечает `false`. Для них каскадный список
/// пуст, а байты нужны реестру `document.styleSheets` (условная загрузка,
/// HTML LS §4.2.4).
fn collect_mismatched_link_hrefs(
    doc: &Document,
    id: NodeId,
    media_ctx: &lumen_css_parser::MediaContext,
    preferred: Option<&str>,
    out: &mut Vec<(NodeId, String, Option<String>, Option<String>)>,
) {
    let node = doc.get(id);
    if let NodeData::Element { name, attrs } = &node.data
        && name.local == "link"
    {
        let rel = attrs
            .iter()
            .find(|a| a.name.local == "rel")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        let href = attrs
            .iter()
            .find(|a| a.name.local == "href")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        let media = attrs
            .iter()
            .find(|a| a.name.local == "media")
            .map(|a| a.value.as_str())
            .unwrap_or("");
        if rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet"))
            && !href.is_empty()
            && !link_media_matches(media, media_ctx)
            && !doc.link_has_no_sheet(id)
            && !doc.link_load_claimed(id)
            && doc.sheet_owner_enabled(id, preferred)
        {
            let charset = attrs
                .iter()
                .find(|a| a.name.local == "charset")
                .map(|a| a.value.clone());
            let referrer_policy = attrs
                .iter()
                .find(|a| a.name.local == "referrerpolicy")
                .map(|a| a.value.clone())
                .filter(|s| !s.is_empty());
            out.push((id, href.to_owned(), charset, referrer_policy));
        }
        return;
    }
    for &child in &node.children {
        collect_mismatched_link_hrefs(doc, child, media_ctx, preferred, out);
    }
}
