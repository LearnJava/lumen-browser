//! Relayout pipeline of the shell: page reflow, the rAF turn, the off-thread
//! layout job (ADR-016) and ownership of the page's JS context handle.
//!
//! SPLIT-SH1 (2026-08-26): moved verbatim out of `main.rs`. Behaviour, order of
//! operations and method bodies are unchanged; only module path and visibility
//! (`fn` -> `pub(crate) fn`, required for a caller in the parent module) differ.
//!
//! File-size gate (docs/how-to-work/lint-policy.md §5.1): building/routing/reading back the
//! off-thread job and `apply_relayout_result` live in `relayout_job.rs`, the
//! JS-geometry precollection in `js_precollect.rs`, CLS scoring in
//! `layout_shift.rs`.

use crate::*;

/// BUG-1003: longest a due rAF batch waits for an in-flight relayout commit
/// (see `pump_raf_engine_thread`).
const RAF_RELAYOUT_HOLD_MS: f64 = 100.0;

/// BUG-935 S31: measurement-only override for `defer_js_push` at the two call
/// sites S27 converted (`relayout`/`poll_engine_commit`, `:188`/`:1267`
/// below). S28/S29/S30 each tried an interleaved A/B of `true` vs `false` by
/// editing the literal and doing a full rebuild between runs — every attempt
/// lost the comparison to machine noise that grew *during* the rebuild+link
/// gap (minutes), not during the measurement itself. Reading an env var once
/// (no rebuild, just a process restart) narrows that gap to seconds, so the
/// next census attempt does not have to fight the same clock. `None` (the
/// default, unset) leaves both sites at their shipped `true` — this must
/// never change measured behavior for anyone who has not set the var.
pub(crate) fn defer_js_push_override() -> Option<bool> {
    static OVERRIDE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *OVERRIDE.get_or_init(|| match std::env::var("LUMEN_BUG935_DEFER_JS_PUSH").ok().as_deref() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    })
}

/// BUG-935 S46: override for the M4-routing order in
/// [`Lumen::relayout_raf_dirty`] — S12/S14/S18/S27 each tried the same swap
/// (incremental-first) via a literal edit + full rebuild between runs, and
/// each lost the comparison to noise introduced by the rebuild+link gap
/// itself (see [`defer_js_push_override`]'s doc for the same lesson). This
/// mirrors that fix: an env var read once per process, no rebuild needed to
/// flip it. S85: unset is now the budgeted order ([`M4Swap::Guarded`]);
/// `LUMEN_BUG935_M4_SWAP=0` restores the pre-S85 order.
pub(crate) fn m4_swap_override() -> bool {
    m4_swap_mode() != M4Swap::Off
}

/// BUG-935 S85: бюджет on-thread тика (режим `Guarded`, по умолчанию). Тик
/// дороже — инкрементальный путь на этой странице не дешевле полного каскада
/// (ria.ru: 0,5–2,1 с на UI-потоке, срез 84), и UI-поток платит их зря. На
/// lenta.ru своп-тик укладывается в 38–106 мс (срезы 81–84).
const M4_TICK_BUDGET_MS: f32 = 100.0;

/// Сколько следующих тиков после первого превышения бюджета идёт off-thread.
/// Кэш каскада в это время держат живым коммиты движкового потока.
const M4_BACKOFF_TICKS: u8 = 8;

/// Потолок экспоненциального отката: страница, где on-thread тик дорог
/// всегда (ria.ru), пробует его раз в 128 тиков, а не раз в 8.
const M4_BACKOFF_MAX_TICKS: u8 = 128;

/// BUG-935 S85: решение после on-thread тика — `(тиков off-thread, штраф
/// следующего превышения)`. В бюджете — штраф сбрасывается; сверх бюджета —
/// откат растёт вдвое при каждом повторном превышении подряд.
fn m4_tick_verdict(elapsed_ms: f32, penalty: u8) -> (u8, u8) {
    if elapsed_ms <= M4_TICK_BUDGET_MS {
        return (0, 0);
    }
    let ticks = penalty.clamp(M4_BACKOFF_TICKS, M4_BACKOFF_MAX_TICKS);
    (ticks, ticks.saturating_mul(2).min(M4_BACKOFF_MAX_TICKS))
}

/// BUG-935 S86: уходит ли предсказанный полный тик (нет базиса стилей или
/// неатрибутированная правка) off-thread. Стоимость полного прохода на этой
/// странице неизвестна или не укладывается в бюджет — UI-поток её не платит.
fn m4_full_tick_off_thread(last_full_cost_ms: Option<f32>) -> bool {
    last_full_cost_ms.is_none_or(|ms| ms > M4_TICK_BUDGET_MS)
}

/// BUG-935 S86: уходит ли off-thread рестайл, чьи глубокие корни покрывают
/// `deep_elements` из `styled` элементов. Цена on-thread тика растёт с долей
/// пересчитываемых узлов; ширина — по последнему полному проходу этой
/// страницы (ria.ru: корень на 2151 узел при 1860 стилизованных — тик 666 мс
/// на UI-потоке, срез 85). Цены полного прохода нет — не угадываем.
fn m4_wide_restyle_off_thread(last_full_cost_ms: Option<f32>, deep_elements: usize, styled: usize) -> bool {
    last_full_cost_ms.is_some_and(|full_ms| {
        let share = (deep_elements as f32 / styled.max(1) as f32).min(1.0);
        full_ms * share > M4_TICK_BUDGET_MS
    })
}

/// BUG-935 S86: занятость движкового потока короче этого порога — не повод
/// уводить тик off-thread. `redraw_requested` на каждом кадре ставит ему
/// fire-and-forget задание доставки scroll-progress (~0,2–0,5 мс), и тик
/// `about_to_wait` почти всегда заставал его на ходу: на lenta.ru 11–24
/// off-thread тиков по ~210 мс вместо on-thread по ~60 мс (срез 86, замер на
/// коде среза 85). Задание, которое держит `document.lock()` секунды (JS-ход
/// rAF), к моменту следующего тика давно старше порога.
const M4_BUSY_MIN: std::time::Duration = std::time::Duration::from_millis(1);

/// BUG-935 срез 87: сколько UI-поток ждёт хэндл JS у свободного на вид
/// движкового потока (задание могло стартовать после проверки `busy`).
const M4_JS_HANDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// BUG-935 S86: держит ли движковый поток, занятый уже `since`, on-thread тик.
fn m4_busy_blocks_tick(since: std::time::Duration) -> bool {
    since >= M4_BUSY_MIN
}

/// BUG-935 S80/S85: режимы `LUMEN_BUG935_M4_SWAP` — порядок маршрутизации
/// rAF-рестайла в [`Lumen::relayout_raf_dirty`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum M4Swap {
    /// `=0`: полный off-thread первым (порядок до среза 85) — рычаг отката.
    Off,
    /// `=1`: инкрементальный путь на UI-потоке первым безусловно (срезы 46–52,
    /// измерительный режим).
    Plain,
    /// Не задан или `=2` (дефолт со среза 85): on-thread, пока тик укладывается
    /// в [`M4_TICK_BUDGET_MS`]; тик, рядом с которым движковый поток занят, и
    /// тики после превышения бюджета уходят off-thread — UI-поток не должен
    /// ждать `document.lock()`, который держит JS страницы (срез 79: тики по
    /// ~2 с на ria.ru), и не должен считать секундный каскад сам (срез 84).
    Guarded,
}

fn m4_swap_mode() -> M4Swap {
    static MODE: std::sync::OnceLock<M4Swap> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("LUMEN_BUG935_M4_SWAP").ok().as_deref() {
        Some("0") => M4Swap::Off,
        Some("1") => M4Swap::Plain,
        _ => M4Swap::Guarded,
    })
}

impl Lumen {
    /// Заменяет display list страницы, бампая его версию (BUG-405 срез 39).
    ///
    /// Единственный способ присвоить [`Self::display_list`]: рендерер решает по
    /// версии, можно ли переиспользовать свёртку кадровых хэшей, поэтому запись
    /// мимо этого метода показала бы устаревшие пиксели.
    pub(crate) fn set_display_list(&mut self, mut dl: DisplayList) {
        // BUG-480 срез 14: содержимое под-документов фреймов вклеивается на
        // КАЖДОЙ записи списка, а не один раз на загрузку — список страницы
        // пересобирается из layout при любом relayout и о фреймах не знает.
        // Метрики (`content_height_of`/`content_width_of`) считаются
        // вызывающей стороной ДО этого места и остаются метриками СТРАНИЦЫ:
        // они складываются по плоскому списку прямоугольников, без клипов, а
        // содержимое фрейма выше его бокса прокручивать страницу не должно.
        crate::frames::splice_frame_content(&mut dl, &self.frames);
        self.display_list = dl;
        self.bump_display_list_epoch();
    }

    /// Бампает версию [`Self::display_list`] (BUG-405 срез 39).
    ///
    /// Отдельно от [`Self::set_display_list`] для трёх мест, где заимствования
    /// не дают взять `&mut self` целиком: правка списка на месте и два места,
    /// где `self.layout_source`/`self.layout_box` уже заняты — там поле пишется
    /// напрямую, а версия бампается этим вызовом рядом.
    pub(crate) fn bump_display_list_epoch(&mut self) {
        self.display_list_epoch = next_dl_epoch(self.display_list_epoch);
    }

    /// BUG-743: пересобрать каскад, если набор инлайновых `<style>` изменился
    /// с последней сборки, или CSSOM-5 срез 2 (BUG-897) — если изменился
    /// `document.adoptedStyleSheets`, или BUG-493 — если страница правила лист
    /// через CSSOM (`insertRule`/`deleteRule`/`.style`). Возвращает `true`,
    /// если лист заменён.
    ///
    /// Таблица стилей страницы собирается один раз за навигацию — на этапе
    /// разбора, сразу после выполнения синхронных скриптов. Всё, что вставляет
    /// `<style>` позже (обработчик `load`, `setTimeout`, rAF, промис — то есть
    /// любой CSS-in-JS), до этого оставалось вне каскада навсегда. Здесь
    /// дешёвый отпечаток ([`inline_style_fingerprint`]) сверяется на каждом
    /// релейауте, а полная пересборка (склейка из [`DynamicCssBase`] + парс)
    /// происходит только когда блоки действительно изменились. Тот же принцип
    /// у `document.adoptedStyleSheets`: `PersistentJs::document_adopted_fingerprint`
    /// — дешёвая проверка на каждом релейауте, сам мёрдж — только при различии.
    ///
    /// Сеть не трогается: `@import` внутри *нового* листа останется
    /// неразрешённым, `@font-face` из него не подгрузится — релейаут не место
    /// для загрузок. Обычный CSS-in-JS ни того, ни другого не использует.
    pub(crate) fn refresh_dynamic_css(&mut self) -> bool {
        // Читается ДО заимствования `self.layout_source` — разные поля
        // `self`, но так проще: ручка нужна дважды (тут и ниже, для самого
        // мёрджа), а `layout_source` — только внутри этого вызова.
        // BUG-493: через `cascade_feed`, не `js_ctx` — под движковым потоком
        // (по умолчанию) `js_ctx` на UI-потоке пуст, и правки CSSOM с
        // `adoptedStyleSheets` до каскада отрисовки не доходили вовсе.
        let feed = self.cascade_feed.clone();
        // BUG-1495: контекст для условных `@font-face` пересобираемого листа.
        let font_media_ctx = self
            .relayout_viewport()
            .map(|vp| crate::stylesheets::screen_media_context(vp, self.dark_mode));
        let (adopted_fp, cssom_epoch) = feed
            .as_ref()
            .map(|f| (f.document_adopted_fingerprint(), f.cssom_epoch()))
            .unwrap_or((0, 0));
        let Some(src) = self.layout_source.as_mut() else {
            return false;
        };
        // Раздельные заимствования полей: `document` читается, пока `stylesheet`
        // и `dynamic_css` держатся на запись.
        let LayoutSource { document, stylesheet, dynamic_css, .. } = src;
        let Some(base) = dynamic_css.as_mut() else {
            return false;
        };
        // PERF-INPUT-1c: an off-thread layout job holds this mutex for the
        // whole layout; a blocking `lock()` here parked the UI thread inside
        // `make_relayout_job` (measured ~1.4 s `js`-bucket stalls). A skipped
        // refresh only delays late-`<style>` pickup to the next submit.
        let Ok(doc) = document.try_lock() else {
            return false;
        };
        let fp = inline_style_fingerprint(&doc);
        // `shadowRoot.adoptedStyleSheets` материализован в
        // `Document::shadow_adopted_css` JS-нативами — теневые листы меняются
        // без правок документного каскада, поэтому у них свой датчик.
        let shadow_adopted_gen = doc.shadow_adopted_gen();
        // LOAD-4: `linked_dirty` — лист `<link>` доехал уже после первой сборки;
        // пересборка идёт тем же путём, что у позднего `<style>`, и порядок
        // листов восстанавливает `merge_sheet_chunks` по дереву документа.
        let linked_dirty = std::mem::take(&mut base.linked_dirty);
        // PRISM-18: ночную таблицу включили/сняли из линзы — тот же «широкий»
        // путь пересборки, что у позднего `<style>`.
        let night_dirty = std::mem::take(&mut base.night_dirty);
        let text_changed = fp != base.inline_fp || adopted_fp != base.adopted_fp || linked_dirty || night_dirty;
        let shadow_changed = shadow_adopted_gen != base.shadow_adopted_gen;
        if !text_changed && !shadow_changed && cssom_epoch == base.cssom_epoch {
            return false;
        }
        let pristine = if text_changed {
            // GAP-CSPENF срез 21: та же политика, что `build_page_cascade` уже
            // считает для первичной сборки — поздно вставленный `<style>` (тот,
            // ради которого существует этот путь, BUG-743) обязан пройти тот же
            // гейт, иначе CSS-in-JS обходил бы style-src, вставляя стиль после
            // навигации вместо разметки.
            let root = doc.root();
            let csp_policy = crate::csp_enforce::document_csp_policy(&doc, root);
            let (inline, blocked) =
                extract_style_chunks(&doc, csp_policy.as_ref().map(|(p, _)| p.as_slice()), font_media_ctx.as_ref());
            // BUG-1413: листы идут в порядке документа, а не «`<style>` потом
            // `<link>`»; порядок считается по дереву, пока документ ещё под замком.
            // Импорты уже разрешены при загрузке — у нового `<style>` их нет.
            let inline: Vec<(NodeId, String)> = inline
                .into_iter()
                .map(|(id, text)| match base.import_prefixes.get(&id) {
                    Some(prefix) => (id, format!("{prefix}{text}")),
                    None => (id, text),
                })
                .collect();
            let css = merge_sheet_chunks(&doc, &inline, &base.linked);
            drop(doc);
            if let Some(js) = self.js_ctx.as_ref() {
                // GAP-CSPENF срез 57: each dispatch now carries the text of the
                // policy actually violated by that block, not the document's
                // combined text — same switch as `page_pipeline.rs`'s inline
                // `<style>` dispatch.
                for text in &blocked {
                    js.fire_csp_violation("style-src-elem", "inline", text);
                }
            }
            let mut sheet = lumen_css_parser::parse(&css);
            if let Some(ctx) = font_media_ctx.as_ref() {
                sheet.retain_active_conditional_rules(ctx);
            }
            // CSS Color L5 §5.3: no network on relayout — keep the ICC bytes
            // the first sheet already fetched.
            sheet.carry_color_profile_data(stylesheet);
            // COMPAT-PACK-CSS/PRISM-18: изолированные таблицы — последними, в
            // том же порядке, что у первой сборки; странице они не видны.
            if !base.compat_css.is_empty() {
                sheet.merge_from(lumen_css_parser::parse(&base.compat_css));
            }
            if !base.night_css.is_empty() {
                sheet.merge_from(lumen_css_parser::parse(&base.night_css));
            }
            if let Some(adopted) = feed.as_ref().and_then(|f| f.document_adopted_stylesheet()) {
                sheet.merge_from(adopted);
            }
            eprintln!(
                "CSS пересобран после правки <style>: {} правил",
                sheet.rules.len()
            );
            Arc::new(sheet)
        } else {
            // Документ нужен только для отпечатка; `patch_cascade` ниже сам
            // берёт его на сверку реестра — отпускаем до вызова.
            drop(doc);
            base.pristine.clone().unwrap_or_else(|| Arc::clone(stylesheet))
        };
        // BUG-493: CSSOM-правки страницы (`insertRule` в `<style>` от
        // CSS-in-JS в speedy-режиме, `deleteRule`, запись `.style`)
        // накладываются на каскад, по которому шелл рисует, а не только на
        // лист синхронного флаша — иначе правило, вставленное через CSSOM,
        // влияло бы на `getComputedStyle`, но не на экран.
        let patched = feed.as_ref().and_then(|f| f.patch_cascade(&pristine));
        match patched {
            Some(sheet) => {
                *stylesheet = Arc::new(sheet);
                base.pristine = Some(pristine);
            }
            None => {
                *stylesheet = pristine;
                base.pristine = None;
            }
        }
        base.inline_fp = fp;
        base.adopted_fp = adopted_fp;
        base.cssom_epoch = cssom_epoch;
        base.shadow_adopted_gen = shadow_adopted_gen;
        // Инкрементальный рестайл (BUG-341 S7) переиспользует стили прошлого
        // прохода — против нового листа они недействительны.
        self.page_prev_cascade_styles = None;
        // BUG-1154: `@font-face url()` из поздно вставленного `<style>` (или
        // CSSOM-правки) — загрузку порождала только первичная сборка страницы.
        if text_changed || cssom_epoch != 0 {
            self.spawn_dynamic_web_fonts();
        }
        true
    }

    /// LOAD-4: применить `<link>`-лист, пришедший после того, как финальный
    /// проход живого окна собрал каскад (`LoadEvent::LateStylesheet`).
    ///
    /// Текст встаёт в `DynamicCssBase::linked` — на «своё место» его ставит
    /// `merge_sheet_chunks` при пересборке (порядок по дереву документа, CSS
    /// Cascade L4 §6.4.3). Пересборка — тот же `refresh_dynamic_css`, что у
    /// поздно вставленного `<style>` (BUG-743): без сети и без повторного
    /// разбора HTML/скриптов, то есть не полная пересборка страницы; экран
    /// обновляет обычный relayout (смена ревизии листа — документированный
    /// «широкий» путь инкрементального рестайла, ADR-036 §3). `load`/`error`
    /// элемента уходит после раскладки, чтобы обработчик видел новые стили.
    ///
    /// Если страница этой навигации ещё не применена (`RenderDone` в пути) —
    /// лист ждёт в [`Self::pending_late_stylesheets`]: у `layout_source` сейчас
    /// каскад ПРЕДЫДУЩЕЙ страницы.
    pub(crate) fn apply_late_stylesheet(&mut self, generation: u64, sheet: LateStylesheet) {
        if self.applied_page_generation != Some(generation) {
            self.pending_late_stylesheets.push((generation, sheet));
            return;
        }
        self.apply_late_stylesheet_now(sheet);
    }

    /// LOAD-4: разобрать очередь [`Self::apply_late_stylesheet`], когда
    /// `RenderDone` применил страницу навигации `generation`; записи чужих
    /// навигаций отбрасываются.
    pub(crate) fn drain_pending_late_stylesheets(&mut self, generation: u64) {
        let queued = std::mem::take(&mut self.pending_late_stylesheets);
        for (queued_gen, sheet) in queued {
            if queued_gen == generation {
                self.apply_late_stylesheet_now(sheet);
            }
        }
    }

    fn apply_late_stylesheet_now(&mut self, sheet: LateStylesheet) {
        let node = NodeId::from_raw(sheet.node);
        let needs_relayout = {
            let Some(src) = self.layout_source.as_mut() else {
                self.deliver_parser_link_event(node, sheet.ok);
                return;
            };
            let Some(dyn_css) = src.dynamic_css.as_mut() else {
                // Восстановленная страница (`bfcache`-thaw/разморозка) частей
                // каскада не хранит — применить лист некуда; событие элемента
                // всё равно уходит (байты пришли).
                self.deliver_parser_link_event(node, sheet.ok);
                self.fire_late_import_violations(&sheet.blocked_imports);
                return;
            };
            // Лист уже в каскаде — его принёс повторный `build_page_cascade`
            // (скрипты успели сменить листы) или повторная подписка; `load`/
            // `error` элемент уже получил оттуда.
            if dyn_css.linked.iter().any(|(n, _)| *n == node) {
                return;
            }
            if !sheet.ok {
                self.deliver_parser_link_event(node, false);
                return;
            }
            // Элемент убрали/отключили, пока лист шёл, — каскад его уже не
            // собирает (`collect_link_hrefs` идёт по дереву), и события элемент
            // не получает (HTML LS §4.6.7: фетч отменяется вместе с элементом).
            let insert_at = {
                let Ok(doc) = src.document.lock() else { return };
                if !doc.contains_id(node) || !doc.is_connected(node) || doc.link_has_no_sheet(node) {
                    return;
                }
                crate::stylesheets::stylesheet_owner_index(&doc, node)
            };
            // CSSOM-реестр получает текст ДО разворота `@import`
            // (`registry_text`): `cssRules` показывает `CSSImportRule`, а
            // импортированные листы — через `import_sheets`. `sheet.text`
            // остаётся развёрнутым — его ест каскад (`dyn_css.linked`).
            let mut registry_sheet = lumen_css_parser::parse(&sheet.registry_text);
            registry_sheet.import_sheets = sheet.import_sheets.clone();
            let entry = StylesheetNodeEntry {
                node: sheet.node,
                sheet: std::sync::Arc::new(registry_sheet),
                disabled: false,
            };
            // Условный лист (`<link media>` не матчил окружение при сборке):
            // регистрируется в `document.styleSheets`, но в каскад и на
            // relayout не влияет — HTML LS §4.2.4.
            if !sheet.apply {
                let mut entries = (*src.stylesheet_nodes).clone();
                entries.insert(insert_at.min(entries.len()), entry);
                src.stylesheet_nodes = std::sync::Arc::new(entries.clone());
                #[cfg(feature = "v8")]
                crate::engine_bridge::route_task_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    move |js| js.update_stylesheet_nodes(entries),
                );
                false
            } else {
            dyn_css.linked.push((node, format!("{}\n", sheet.text)));
            dyn_css.linked_dirty = true;
            // CSSOM-1: `element.sheet`/`document.styleSheets` — запись на её
            // место в порядке дерева; сам реестр в JS заменяется целиком.
            let mut entries = (*src.stylesheet_nodes).clone();
            entries.insert(insert_at.min(entries.len()), entry);
            src.stylesheet_nodes = std::sync::Arc::new(entries.clone());
            #[cfg(feature = "v8")]
            crate::engine_bridge::route_task_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                move |js| js.update_stylesheet_nodes(entries),
            );
            true
            }
        };
        if needs_relayout {
            // Поздний лист идёт путём «parse+layout без сети» — против полного
            // прохода (`fetch-css`/`parse-css`/`fetch-images`) это и есть
            // «инкрементально» из брифа LOAD-4. Живого трейсера нет — та же
            // одна строка, что у позднего `<style>` (`CSS пересобран…`).
            // PERF-LATE-CSS: синхронный `relayout()` держал UI-поток весь
            // полный проход (~0.5-1с на habr за каждый опоздавший `<link>`);
            // геометрия здесь никем не читается — тот же async-safe контракт,
            // что у `relayout_chrome`: задание уходит на engine-thread,
            // `make_relayout_job` сам вызовет `refresh_dynamic_css` и увидит
            // `linked_dirty`.
            let _s = lumen_core::trace::span("late-css", "parse");
            let t0 = std::time::Instant::now();
            if !self.submit_relayout_job() {
                self.relayout();
            }
            eprintln!(
                "CSS: поздний лист применён (LOAD-4, узел {}, пересборка {:.0} мс)",
                sheet.node,
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.deliver_parser_link_event(node, true);
        self.fire_late_import_violations(&sheet.blocked_imports);
    }

    /// LOAD-4: `securitypolicyviolation` для `@import`, заблокированных в
    /// поздно пришедшем листе (политики посчитаны на потоке разбора, как в
    /// `page_pipeline`'s `blocked_by_style_src`).
    fn fire_late_import_violations(&self, blocked: &[(String, Vec<String>)]) {
        if blocked.is_empty() {
            return;
        }
        #[cfg(feature = "v8")]
        {
            let blocked = blocked.to_vec();
            crate::engine_bridge::route_task_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                move |js| {
                    for (url, texts) in &blocked {
                        for text in texts {
                            js.fire_csp_violation("style-src-elem", url, text);
                        }
                    }
                },
            );
        }
        #[cfg(not(feature = "v8"))]
        let _ = blocked;
    }

    /// LOAD-4: `load`/`error` позднего `<link>` — тем же JS-путём, что отчёт
    /// `parse_and_layout` (BUG-804, `_lumen_deliver_parser_link_events`);
    /// повтор отсекает пер-узловой флаг на JS-стороне.
    fn deliver_parser_link_event(&self, node: NodeId, ok: bool) {
        #[cfg(feature = "v8")]
        crate::engine_bridge::route_eval_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            format!("_lumen_deliver_parser_link_events([{},{}]);", node.index(), u8::from(ok)),
        );
        #[cfg(not(feature = "v8"))]
        let _ = (node, ok);
    }

    /// BUG-1154: запускает загрузку `@font-face url()`-источников текущего листа,
    /// которых первичная сборка не видела; уже запрошенные отсекает
    /// `spawn_web_font_fetches`.
    fn spawn_dynamic_web_fonts(&mut self) {
        let Some(src) = self.layout_source.as_ref() else { return };
        if src.stylesheet.font_faces.is_empty() {
            return;
        }
        let Some(base) = self.document_resource_base() else { return };
        let (_, pending) = load_font_faces(
            &src.stylesheet.font_faces,
            &base,
            &self.event_sink,
            Some(DocCookieJar::for_base(self.active_cookie_jar(), &base)),
        );
        self.spawn_web_font_fetches(pending);
    }

    /// GAP-CSSANIM срез 9: this frame's `height` transition/`@keyframes`
    /// overrides (if any), keyed by node — installed before a layout pass so
    /// `layout_measured_hyp_with_counters` sizes the animated box off the
    /// live interpolated value, the one way `getBoundingClientRect()`/
    /// `getClientRects()` can see it mid-animation (height cannot be
    /// compositor-offloaded the way `opacity`/`transform` are).
    pub(crate) fn animated_heights_snapshot(
        &self,
    ) -> HashMap<lumen_dom::NodeId, lumen_layout::style::Length> {
        self.anim_frame
            .as_ref()
            .map(|f| {
                f.overrides
                    .iter()
                    .filter_map(|(node, o)| o.height.clone().map(|h| (*node, h)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Повторный layout+paint при изменении размера viewport.
    /// Использует сохранённый `LayoutSource`; парсинг не повторяется.
    pub(crate) fn relayout(&mut self) {
        self.refresh_dynamic_css();
        let Some(viewport) = self.relayout_viewport() else { return };
        // ADR-016 M2.2: a synchronous relayout is authoritative — advance the
        // applied generation to `job_generation` so any off-thread commit still
        // in flight (older generation) is dropped by `poll_engine_commit`'s
        // guard, and no poll-wakeup is armed for a job that no longer matters.
        self.engine_job_generation = self.engine_job_generation.wrapping_add(1);
        self.engine_applied_generation = self.engine_job_generation;
        // ADR-016 M2.0: time the whole UI-thread relayout (style + layout +
        // display-list build + JS-observer delivery) — the work M2 moves to an
        // engine thread. Only under `LUMEN_FRAME_LOG`, so a normal run pays
        // nothing. Recorded after `apply_relayout_result` so the state it reports
        // (display list / styled nodes) is the freshly-applied one.
        let engine_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
        // LONGTASK-1: always-on frame timer for the Long Animation Frames API
        // — unlike `engine_t0` above, not gated by `LUMEN_FRAME_LOG` (that
        // flag only controls the debug stats/eprintln below), since a page's
        // `PerformanceObserver` must see slow frames in ordinary live
        // browsing, not only when profiling is turned on.
        let frame_start = std::time::Instant::now();
        // JS `.focus()`/`.blur()` queue `_lumen_request_focus` for the next
        // `about_to_wait` drain — a relayout triggered between the script turn
        // and that drain would capture a stale `focused_node` and publish
        // `:focus`/`:focus-visible` styles computed without the new focus
        // (WPT `focus-visible-009`: shell's `update_computed_styles` overwrote
        // the same-tick flush's correct entry with `auto`). Drain first so the
        // interactive snapshot below is the freshest the JS side has.
        #[cfg(feature = "v8")]
        self.drain_js_focus_requests();
        let Some(src) = self.layout_source.as_ref() else { return };
        // Set interactive hover/focus/active state for this layout pass so that
        // :hover / :focus / :active / :focus-within CSS rules evaluate correctly.
        lumen_layout::set_interactive_state(self.hovered_nid, self.focused_node, self.active_nid);
        // `:focus-visible` (UX-FOCUS-RING): кольцо только после клавиатурного фокуса.
        lumen_layout::set_keyboard_focus(self.focus_from_keyboard);
        // `:active` ancestor propagation belongs to the pointing-device clause
        // (Selectors L4 §9.2) — a held Space/Enter marks only its element.
        lumen_layout::set_active_keyboard(self.active_from_keyboard);
        // CSS Overflow L5 §3.3: `::scroll-marker:focus`/`::scroll-button():focus`
        // and the element-level `:focus*` guards read this.
        lumen_layout::set_pseudo_focus(self.pseudo_focus_env());
        // Forced Colors Mode (CSS Color Adjust L1 §3) — a11y preference drives
        // the forced system palette and the `(forced-colors: active)` media
        // feature for this layout pass.
        lumen_layout::set_forced_colors(self.a11y_store.forced_colors());
        lumen_layout::set_device_pixel_ratio(self.zoom_factor);
        // content-visibility: auto (BB-4) — relevance-проверка против текущего
        // scroll-положения + ratchet-набора. Сброс к дефолтам после прохода,
        // чтобы layout других документов (sidebar, фоновый парс) не унаследовал
        // чужой scroll/relevant.
        lumen_layout::set_cv_scroll(self.scroll_x, self.scroll_y);
        lumen_layout::set_cv_relevant(self.cv_relevant.clone());
        // GAP-CSSANIM срез 9: see `animated_heights_snapshot` doc comment.
        let animated_empty = {
            let snap = self.animated_heights_snapshot();
            let empty = snap.is_empty();
            lumen_layout::set_animated_heights(snap);
            empty
        };
        // PERF-RELAYOUT-JOB: сигнатура входов этого прохода — ляжет в
        // `layout_basis_sig` после apply, чтобы следующее off-thread задание
        // могло доказать совместимость `prev`-базиса.
        let (doc_key, sheet_key) = self
            .layout_source
            .as_ref()
            .map(|s| {
                (
                    std::sync::Arc::as_ptr(&s.document) as usize,
                    std::sync::Arc::as_ptr(&s.stylesheet) as usize,
                )
            })
            .unwrap_or((0, 0));
        let basis_sig = relayout_basis_sig(
            viewport,
            self.zoom_factor,
            &self.web_fonts,
            self.dark_mode,
            self.a11y_store.forced_colors(),
            self.scroll_x,
            self.scroll_y,
            &self.cv_relevant,
            animated_empty,
            doc_key,
            sheet_key,
        );
        // BUG-1573: EVERY relayout rebuilds the tree from scratch, so every
        // scroll container starts at offset 0 — the offsets must be restored
        // before the display list is built and before `scroll_states` is
        // collected for JS, or a style mutation silently resets `scrollTop`
        // (and un-scrolls the painted content) ~one relayout later. This used
        // to run only for sheets with `scroll-state()` queries; the scroll
        // hints that path also installs are inert without such queries.
        let keep_scroll = self.layout_box.as_ref().map(|lb| {
            let offsets = lumen_layout::scroll_offsets(lb);
            // Стороны, к которым контейнеры ещё можно прокрутить, — для
            // `::scroll-button():enabled`/`:disabled` на новой раскладке.
            let edges = lumen_layout::scroll_state_edges(lb, viewport);
            // CSS Overflow L5 §3.1.7 — отношения `::scroll-marker` к
            // активному маркеру группы для `:target-current`/`:target-before`/
            // `:target-after`; активная цель — явная (последняя активация)
            // или позиционная по смещению и геометрии прежнего дерева.
            // §3.1.8: во время smooth-анимации «eventual scroll position» —
            // финальная точка анимации, а не промежуточный кадр.
            let mut marker_offsets = offsets.clone();
            for (&raw, &(x, y)) in &self.eventual_scroll_offsets {
                let e = marker_offsets.entry(raw).or_insert([0.0, 0.0, 0.0, 0.0]);
                e[0] = x;
                e[1] = y;
            }
            // Метрики вьюпорта для групп viewport-скроллера (корневой
            // элемент): scrollport — вьюпорт, смещение — прокрутка страницы.
            let marker_vp = lumen_layout::MarkerViewport {
                size: (viewport.width, viewport.height),
                offset: (self.scroll_x, self.scroll_y),
            };
            // CSS Overflow L5 §3.1.2 — anchor markers (`scroll-target-group:
            // auto` + `<a>`): ключ — сам anchor; считается по тому же
            // прежнему дереву и тем же eventual-смещениям. `doc` нужен и
            // позициям inline-целей `::scroll-marker` (своего `LayoutBox`
            // у plain inline-элемента нет).
            let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            let anchor_markers =
                lumen_layout::scroll_anchor_marker_relations(lb, &doc, &self.scroll_marker_targets, &marker_offsets, Some(marker_vp));
            let marker_relations =
                lumen_layout::scroll_marker_relations(lb, &doc, &self.scroll_marker_targets, &marker_offsets, Some(marker_vp));
            (offsets, edges, marker_relations, anchor_markers)
        });
        let (new_dl, lb) = match keep_scroll {
            Some((offsets, edges, markers, anchor_markers)) => {
                relayout_page_keeping_scroll(
                    src,
                    viewport,
                    &*self.hyp_provider,
                    self.dark_mode,
                    &self.web_fonts,
                    offsets,
                    (self.scroll_x, self.scroll_y),
                    edges,
                    markers,
                    anchor_markers,
                )
            }
            None => relayout_page(src, viewport, &*self.hyp_provider, self.dark_mode, &self.web_fonts),
        };
        lumen_layout::clear_interactive_state();
        lumen_layout::clear_animated_heights();
        lumen_layout::set_cv_scroll(0.0, 0.0);
        lumen_layout::set_cv_relevant(std::collections::HashSet::new());
        self.apply_relayout_result(
            new_dl,
            lb,
            viewport,
            defer_js_push_override().unwrap_or(true),
            #[cfg(feature = "v8")]
            None,
            #[cfg(feature = "v8")]
            None,
        );
        self.layout_basis_sig = Some(basis_sig);
        // CSS Overflow L5 §2.1: explicit current-target карта `::scroll-marker`
        // — в JS-миррор, чтобы same-tick `getComputedStyle` флаш пересчитал
        // `:target-*` по своему свежему дереву (см. `poll_engine_commit` —
        // тот же пуш на job-пути).
        let marker_targets = self.scroll_marker_targets.clone();
        crate::engine_bridge::route_task_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            move |j| j.notify_scroll_marker_targets(marker_targets),
        );
        if let Some(t0) = engine_t0 {
            let engine_ms = t0.elapsed().as_secs_f32() * 1000.0;
            self.engine_stats.record(engine_ms);
            eprintln!(
                "[engine] relayout {engine_ms:.2}ms dl={} styled={}",
                self.display_list.len(),
                self.prev_styles.len(),
            );
        }
        let frame_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        if frame_ms >= crate::persistent_js::LONGTASK_THRESHOLD_MS
            && let Some(js) = self.js_ctx.as_ref()
        {
            js.deliver_long_animation_frame(frame_ms);
        }
    }

    /// ADR-016 M2.2b: route an **async-safe chrome-inset relayout** off the UI
    /// thread when the engine thread is enabled, falling back to the synchronous
    /// [`Self::relayout`] otherwise (the default, so behavior is byte-identical
    /// unless `LUMEN_ENGINE_THREAD=1`).
    ///
    /// "Async-safe" means the caller changed only *chrome* geometry — a docked
    /// panel's side/width, the workspace bar, vertical/tree tabs, sidebar
    /// visibility, the AI / accessibility side panels (M2.2b-3), or a mouse-click
    /// *close* of the AI / sidebar / accessibility panels (M2.2b-6) — or triggered a
    /// whole-page *restyle* with no geometry read of its own (an OS/settings theme
    /// flip, M2.2b-4; an interactive `:hover`/`:active` pseudo-class flip, M2.2b-5,
    /// including the `:hover` clear on cursor-leave, M2.2b-8; a `:focus`/`:focus-within`
    /// change from a JS focus request or a click, M2.2b-7; a web-font FOUT→FOIT swap,
    /// M2.2b-8) — or opened the web sidebar's error-placeholder panel (M2.2b-8) —
    /// and is in either case **not** followed by a synchronous read
    /// of page layout geometry. The reflowed content may
    /// therefore land a few frames later via [`Self::poll_engine_commit`], the
    /// same contract as the debounced zoom (M2.2a). The chrome itself is drawn
    /// from its own state, so it updates on the immediately-requested redraw; only
    /// the page reflow underneath it is deferred.
    /// CSS Overflow L5 §3.3 — `focused_pseudo` as `(origin, kind, container)`
    /// node indices for `page_prev_pseudo_focus` comparisons and the JS-side
    /// interactive snapshot. `None` = no scroll-control pseudo-element focus.
    pub(crate) fn pseudo_focus_key(&self) -> Option<(u32, u8, u32)> {
        self.focused_pseudo
            .map(|(o, k, c)| (o.index() as u32, k, c.index() as u32))
    }

    /// [`Self::pseudo_focus_key`] in `lumen_layout::PseudoFocus` form for the
    /// thread-local `set_pseudo_focus` installs on the layout pass.
    fn pseudo_focus_env(&self) -> lumen_layout::PseudoFocus {
        match self.pseudo_focus_key() {
            Some((origin, kind, container)) => lumen_layout::PseudoFocus {
                origin,
                kind,
                container,
            },
            None => lumen_layout::PseudoFocus::NONE,
        }
    }

    pub(crate) fn relayout_chrome(&mut self) {
        if !self.submit_relayout_job() {
            self.relayout();
        }
    }

    /// ADR-016 M2.2c-3: route an **async-safe form-control DOM-mutation relayout**
    /// off the UI thread when the engine thread is enabled, falling back to the
    /// synchronous [`Self::relayout`] otherwise (the default, so behavior is
    /// byte-identical unless `LUMEN_ENGINE_THREAD=1`).
    ///
    /// "Async-safe" here means the caller already mutated the shared layout
    /// `Document` (a checkbox/radio `checked` flip, a `<details>` open toggle, a
    /// range-slider value change, …) directly on the UI thread and is **not**
    /// followed by a synchronous read of page layout geometry. The mutation is
    /// therefore visible in the immutable `Arc<Mutex<Document>>` snapshot the
    /// off-thread job captures, and the reflowed content lands a few frames later
    /// via [`Self::poll_engine_commit`] — the same contract as the debounced zoom
    /// (M2.2a) and the chrome-inset toggles ([`Self::relayout_chrome`], M2.2b).
    ///
    /// Sites that read geometry synchronously right after the mutation (caret
    /// placement, `scrollIntoView`, hit-test) cannot use this — they belong to the
    /// blocking-readback path (`EngineThread::readback`, M2.2c-1) instead.
    pub(crate) fn relayout_form(&mut self) {
        if !self.submit_relayout_job() {
            self.relayout();
        }
    }

    /// ADR-016 M4: incremental re-layout for rAF JS DOM mutations.
    ///
    /// Runs [`layout_mutation_incremental`] (full cascade + `graft_geometry` +
    /// incremental geometry pass + post-layout passes) reusing the retained
    /// `self.layout_box` as `prev`. Returns `true` on success and calls
    /// [`Self::apply_relayout_result`] (updates `self.display_list` /
    /// `self.layout_box` / scroll clamps). Returns `false` when no previous
    /// layout is available (first load) or when `layout_source` / viewport are
    /// not ready — the caller falls back to [`Self::relayout`].
    ///
    /// BUG-341 S7: when [`Self::page_prev_cascade_styles`] is `Some` (the last
    /// cycle to touch `self.layout_box` was this same restyle path) *and* the
    /// page-side JS DOM-mutation tracker ([`PersistentJs::take_dom_touched`])
    /// reports an attributed summary, this takes the incremental-cascade path
    /// ([`lumen_layout::box_tree::layout_mutation_incremental_restyle`])
    /// instead of the plain graft-only one — mirroring
    /// `Lumen::relayout_chrome_host`'s BUG-341 S6 wiring. `dirty_roots` unions
    /// the interactive-state delta (hover/focus/active, vs.
    /// `self.page_prev_interactive`) with the DOM-mutation delta
    /// (`touched.changes`); `content_dirty` is `Nothing` only when `touched.changes`
    /// is empty (a pure interactive-state cycle) and `Untracked` otherwise, the
    /// same precondition `RestyleDelta::content_dirty` documents. An `unattributed` summary
    /// (untracked mutation primitive — Shadow DOM attach, `execCommand`, …) or a
    /// missing/invalidated cache falls back to today's `layout_mutation_incremental`
    /// (full cascade, still correct, just without the cascade-skip win).
    ///
    /// `self.layout_box` is **moved out** (not cloned) to avoid copying the
    /// potentially large tree; `apply_relayout_result` moves the fresh tree
    /// back in, so field is always `Some` after a successful call.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn try_relayout_raf_incremental(&mut self) -> bool {
        let Some(viewport) = self.relayout_viewport() else {
            return false;
        };
        // BUG-743: смена таблицы стилей может задеть любой узел дерева —
        // геометрию прошлого прохода переиспользовать нельзя, пусть вызывающий
        // сделает полный [`Self::relayout`].
        if self.refresh_dynamic_css() {
            return false;
        }
        // Активные анимированные высоты — только полный проход: graft не видит
        // thread-local overrides и переиспользовал бы боксы со старыми высотами
        // (та же причина, что гейт `animated_heights.is_empty()` в
        // `make_relayout_job`). Снимок пуст ⇒ `animated_empty` для сигнатуры
        // базиса ниже всегда `true` на этом пути.
        // Same stale-focus hazard as `relayout()`: a `.focus()` queued since
        // the last `about_to_wait` drain must land in `focused_node` before
        // the interactive snapshot below (and the job's captured triple).
        #[cfg(feature = "v8")]
        self.drain_js_focus_requests();
        let animated_empty = self.animated_heights_snapshot().is_empty();
        if !animated_empty {
            return false;
        }
        let Some(prev_lb) = self.layout_box.take() else {
            return false;
        };
        let Some(src) = self.layout_source.as_ref() else {
            self.layout_box = Some(prev_lb);
            return false;
        };
        // BUG-935 S80: под движковым потоком `js_ctx` на UI-стороне пуст, и прежний
        // `unwrap_or_default()` давал «ничего не тронуто, всё атрибутировано» —
        // рестайл брал стили прошлого прохода целиком и показывал устаревшую
        // страницу (живая проба: rAF переключает класс, итоговая геометрия
        // 300×50 вместо 100×120). Набор сбрасываем через `dom_touched_drain` —
        // общий мьютекс, без запроса в очередь движкового потока (тот может
        // секундами исполнять JS страницы); нет сброса — «неатрибутировано»,
        // то есть полный каскад. Срез 81: «сброс» — читатель с отметкой эпохи
        // (`V8JsRuntime::dom_changes_reader`), трекер для флаша остаётся целым.
        // Читается до блокировки документа — базис раскладки позже отметки, поэтому
        // запись `class`/`id` приходит со всеми значениями после отметки.
        // Срез 86: читается до побочных эффектов функции — отказ ниже должен их
        // не оставлять.
        let touched = if self.engine_thread.is_some() {
            self.dom_touched_drain.as_ref().map(|drain| drain()).unwrap_or_else(|| {
                crate::persistent_js::DomTouchedSummary { changes: Vec::new(), unattributed: true, ..Default::default() }
            })
        } else {
            self.js_ctx.as_ref().map(|js| js.take_dom_touched()).unwrap_or_default()
        };
        // BUG-935 S86: тик без базиса стилей или с неатрибутированной правкой — это
        // полный каскад, и on-thread он не дешевле off-thread (ria.ru: первый тик
        // 970 мс на UI-потоке), зато off-thread не блокирует окно и возвращает
        // стили, с которыми следующие тики идут по дешёвой ветке. Потерянный
        // `touched` не нужен: полный проход видит документ целиком.
        // PERF-WIDE-TICK: сотни мутаций за тик (гидрация React/Vue пишет по
        // всему документу) делают инкрементальный restyle дороже полного
        // прохода — node_index + invalidated_rules + graft — а на UI-потоке
        // это ещё и блокировка окна. Порог по числу изменений: ~5% от типичного
        // styled-набора (~2-3k узлов); off-thread задание к тому же коалесцирует
        // серию таких тиков в один проход по последнему состоянию.
        let wide_tick = touched.changes.len() > 256;
        let predicted_full = touched.unattributed || self.page_prev_cascade_styles.is_none() || wide_tick;
        if predicted_full
            && self.engine_thread.is_some()
            && m4_swap_mode() == M4Swap::Guarded
            && m4_full_tick_off_thread(self.m4_full_cost_ms)
        {
            if lumen_paint::frame_log_enabled() {
                eprintln!(
                    "[engine] relayout_raf_dirty full tick -> off-thread (unattributed={}, basis={}, wide={}, changes={}, last_full_ms={:?})",
                    touched.unattributed,
                    self.page_prev_cascade_styles.is_some(),
                    wide_tick,
                    touched.changes.len(),
                    self.m4_full_cost_ms,
                );
            }
            self.layout_box = Some(prev_lb);
            return false;
        }
        // BUG-935 S12: time this UI-thread path the same way `relayout()` times
        // the full sync path (`engine_t0` above) — before this section it ran
        // silently, and a census comparing it against `submit_relayout_job`'s
        // off-thread cost (S11) had nothing on this side to read.
        let full_t0 = std::time::Instant::now();
        let incr_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
        self.engine_job_generation = self.engine_job_generation.wrapping_add(1);
        self.engine_applied_generation = self.engine_job_generation;
        lumen_layout::set_interactive_state(self.hovered_nid, self.focused_node, self.active_nid);
        lumen_layout::set_keyboard_focus(self.focus_from_keyboard);
        lumen_layout::set_active_keyboard(self.active_from_keyboard);
        lumen_layout::set_pseudo_focus(self.pseudo_focus_env());
        lumen_layout::set_forced_colors(self.a11y_store.forced_colors());
        lumen_layout::set_device_pixel_ratio(self.zoom_factor);
        lumen_layout::set_cv_scroll(self.scroll_x, self.scroll_y);
        lumen_layout::set_cv_relevant(self.cv_relevant.clone());
        let new_interactive = (self.hovered_nid, self.focused_node, self.active_nid);
        // BUG-341 S19: the two paths are one `if`/`else` rather than an
        // `Option` plus a `match` because the restyle path now *consumes*
        // `prev_lb` (it moves the reusable subtrees straight into the fresh
        // tree instead of copying them), and only this shape lets the compiler
        // see that the fallback below runs exactly when the move did not.
        // BUG-935 S13: both branches now hand back a `CascadeStyles` — the
        // non-restyle one used to return `None` here, which meant
        // `self.page_prev_cascade_styles` below stayed `None` after every cycle
        // that took it, so the restyle branch's precondition
        // (`page_prev_cascade_styles` being `Some`) was never met by a
        // continuous rAF+DOM-mutation loop and the cheap branch was
        // structurally unreachable (BUG-935 bug file, S12). `used_restyle`
        // keeps the two apart for the frame-log line below — it is no longer
        // derivable from "is there a cache to seed", since there always is now.
        // BUG-935 S15: S14 found the restyle branch's cost concentrated in the
        // <1ms-profiled prefix of `relayout_page_incremental_restyle` — a
        // 7047/6752ms outlier with the internal layout stages summing to
        // <1ms each. `document.lock()` right below is the one blocking call
        // in that prefix (the other candidate, `refresh_dynamic_css`, has
        // already run and returned above `incr_t0`), so time the wait on it
        // specifically instead of guessing from the aggregate.
        let mut lock_wait_ms: Option<f32> = None;
        let mut dirty_roots_ms: Option<f32> = None;
        // BUG-935 срез 81: why a tick took the full cascade, and what widened a narrowed one —
        // a live census otherwise sees only `restyle=0` or a large `cascade_recomputed`.
        let mut roots_log = match (touched.unattributed, self.page_prev_cascade_styles.is_some()) {
            (true, _) => "full=unattributed".to_string(),
            (false, false) => "full=no-basis".to_string(),
            (false, true) => String::new(),
        };
        // CSS Overflow L5 §3.3: pseudo-element `:focus*` rules sit outside the
        // element restyle's dirty-root reach — any pseudo-focus transition
        // (set, move between markers, or clear) takes the full cascade.
        let pseudo_steady = self.pseudo_focus_key() == self.page_prev_pseudo_focus;
        let (new_dl, new_lb, fresh_cascade_styles, used_restyle) = if !touched.unattributed
            && pseudo_steady
            && let Some(prev_styles) = self.page_prev_cascade_styles.take()
        {
            let lock_wait_t0 = incr_t0.is_some().then(std::time::Instant::now);
            let doc = src.document.lock().unwrap();
            lock_wait_ms = lock_wait_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0);
            // BUG-1882: базис и живая тройка могли пережить коммит нового
            // документа — чужие NodeId отсеиваются здесь, под локом, до того
            // как root-set пойдёт по `doc.get` (защита BUG-986 паникует).
            let (prev_hover, prev_focus, prev_active) =
                interactive_in_doc(&doc, self.page_prev_interactive);
            let new_interactive = interactive_in_doc(&doc, new_interactive);
            let dirty_roots_t0 = incr_t0.is_some().then(std::time::Instant::now);
            // BUG-341 S7: computed once per pass, reused across all three axes.
            let state_index = lumen_layout::style::restyle_state_index(&doc, &src.stylesheet);
            let mut dirty_roots = std::collections::HashSet::new();
            dirty_roots.extend(lumen_layout::style::restyle_root_set_for_state_change(
                &doc, prev_hover, new_interactive.0, &state_index,
            ));
            dirty_roots.extend(lumen_layout::style::restyle_root_set_for_state_change(
                &doc, prev_focus, new_interactive.1, &state_index,
            ));
            dirty_roots.extend(lumen_layout::style::restyle_root_set_for_state_change(
                &doc, prev_active, new_interactive.2, &state_index,
            ));
            // The UA `:focus-visible` ring (`apply_ua_focus_ring`) matches any
            // focused element off the interactive-state mirrors — no author
            // rule names it, so `state_index` cannot see which nodes need
            // recomputing. Restyle both endpoints unconditionally on a focus
            // move or the painted ring stays stale (same defect class as the
            // engine-thread flush's `focus-visible-017-2` fix).
            if prev_focus != new_interactive.1 {
                dirty_roots.extend(prev_focus);
                dirty_roots.extend(new_interactive.1);
            }
            // BUG-935 срез 81: the tracker names what changed (attribute with its old
            // value, child list) — the same classification the engine thread's flush
            // uses (`DomTouched::changes_since`). Every node used to go in as
            // `Unattributed`, so a `class` write on `<html>` restyled the whole document
            // here while the flush restyled a handful of nodes.
            let mut node_index = lumen_layout::style::restyle_node_index(&doc, &src.stylesheet);
            node_index.set_attr_narrowing(crate::persistent_js::attr_narrowing_enabled());
            let roots = lumen_layout::style::restyle_roots_for_node_changes_with_basis(
                &doc,
                touched.changes.iter().map(|(n, c)| (*n, c.as_node_change())),
                &node_index,
                &|n| !crate::persistent_js::fresh_node_roots_enabled() || prev_styles.contains_key(&n),
                // UI-путь без трекера мутационных эпох: диф `:has()` не сужает.
                None,
            );
            if self.engine_thread.is_some() && m4_swap_mode() == M4Swap::Guarded {
                // Элементы под глубокими корнями — остановка, как только их больше,
                // чем стилизованных: дальше доля всё равно 1.
                let styled = prev_styles.len();
                let (mut deep_elements, mut stack) = (0usize, roots.deep.iter().copied().collect::<Vec<_>>());
                while let Some(id) = stack.pop() {
                    if deep_elements > styled {
                        break;
                    }
                    let node = doc.get(id);
                    deep_elements += usize::from(node.element_name().is_some());
                    stack.extend(node.children.iter().copied());
                }
                if m4_wide_restyle_off_thread(self.m4_full_cost_ms, deep_elements, styled) {
                    if incr_t0.is_some() {
                        eprintln!(
                            "[engine] relayout_raf_dirty wide restyle -> off-thread (deep_elements={deep_elements}, styled={styled}, last_full_ms={:?})",
                            self.m4_full_cost_ms,
                        );
                    }
                    drop(doc);
                    lumen_layout::clear_interactive_state();
                    lumen_layout::set_cv_scroll(0.0, 0.0);
                    lumen_layout::set_cv_relevant(std::collections::HashSet::new());
                    self.layout_box = Some(prev_lb);
                    return false;
                }
            }
            if incr_t0.is_some() {
                let changes: Vec<String> = touched
                    .changes
                    .iter()
                    .take(6)
                    .map(|(n, c)| {
                        let tag = doc.try_get(*n).and_then(|d| d.element_name()).map_or("#node", |q| &*q.local);
                        format!("{tag}:{c:?}")
                    })
                    .collect();
                // The biggest deep roots by subtree size: what a wide tick is made of.
                let subtree_size = |root: lumen_dom::NodeId| {
                    let (mut n, mut stack) = (0usize, vec![root]);
                    while let Some(id) = stack.pop() {
                        n += 1;
                        stack.extend(doc.get(id).children.iter().copied());
                    }
                    n
                };
                let mut deep: Vec<(usize, String)> = roots
                    .deep
                    .iter()
                    .map(|&r| {
                        let name = doc.get(r).element_name().map_or("#node", |q| &*q.local);
                        let size = subtree_size(r);
                        (size, format!("{name}({size})"))
                    })
                    .collect();
                deep.sort_unstable_by_key(|b| std::cmp::Reverse(b.0));
                let widest: Vec<&str> = deep.iter().take(4).map(|(_, d)| d.as_str()).collect();
                roots_log = format!(
                    "roots deep={} shallow={} point={} changes={} widest={widest:?} {changes:?}",
                    roots.deep.len(),
                    roots.shallow.len(),
                    roots.point.len(),
                    touched.changes.len(),
                );
            }
            dirty_roots.extend(roots.deep);
            // PERF-INVALIDATION-S1 — the rules these changes can flip (the engine-thread
            // flush's twin). Rule refs are only meaningful for the sheet the carried cascade
            // was recorded against.
            let invalidation = (prev_styles.sheet_revision() == Some(src.stylesheet.revision()))
                .then(|| {
                    let changes: Vec<_> =
                        touched.changes.iter().map(|(n, c)| (*n, c.as_node_change())).collect();
                    node_index.invalidated_rules(
                        &doc,
                        &changes,
                        prev_hover != new_interactive.0 || prev_active != new_interactive.2,
                        prev_focus != new_interactive.1,
                    )
                })
                .flatten();
            let (shallow_roots, point_roots) = (roots.shallow, roots.point);
            drop(doc);
            dirty_roots_ms = dirty_roots_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0);
            // BUG-341 S16: the page-side tracker reports *selector-relevant*
            // nodes only (`DomTouched` deliberately says nothing about text
            // writes) and has an `unattributed` escape hatch, so it cannot
            // claim a complete per-node content record the way
            // `bind_model_tracked` can. Anything but "nothing touched at all"
            // must therefore stay `Untracked` — this is exactly S4's
            // `dom_content_stable` semantics, unchanged. Giving the page path a
            // real content set means completing `DomTouched` for content first.
            let content_dirty = if touched.changes.is_empty() {
                lumen_layout::counters::ContentDirty::Nothing
            } else {
                lumen_layout::counters::ContentDirty::Untracked
            };
            let delta = lumen_layout::counters::RestyleDelta { attr_changed: None, invalidation, prev_styles, dirty_roots, content_dirty, shallow_roots, point_roots };
            lumen_layout::counters::set_incremental_restyle(true);
            // BUG-341 S15 — see the twin call in `relayout_chrome_host`: the
            // box-build reuse rides on the same content precondition computed
            // just above.
            lumen_layout::box_tree::set_incremental_box_build(true);
            let (dl, lb, counters) = relayout_page_incremental_restyle(
                src, viewport, &*self.hyp_provider, self.dark_mode, &self.web_fonts, prev_lb, delta,
            );
            lumen_layout::box_tree::set_incremental_box_build(false);
            lumen_layout::counters::set_incremental_restyle(false);
            (dl, lb, counters.into_styles(), true)
        } else {
            let (dl, lb, counters) = relayout_page_incremental(
                src, viewport, &*self.hyp_provider, self.dark_mode, &self.web_fonts, &prev_lb,
            );
            (dl, lb, counters.into_styles(), false)
        };
        // BUG-935 S39: cheap read of the BUG-341 cascade-reuse tally
        // (`walk`'s `note_cascade`, already compiled in unconditionally) right
        // after whichever branch above ran — S38's premise ("the cascade skip
        // path hands back the same `Arc<ComputedStyle>` for untouched nodes")
        // was never directly measured, only inferred from a serialize-cache
        // hit rate. `LUMEN_FRAME_LOG`-gated, same zero-cost-when-off pattern as
        // every other `incr_t0`-conditioned line here.
        let cascade_stats = incr_t0.is_some().then(lumen_layout::counters::take_cascade_stats);
        lumen_layout::clear_interactive_state();
        lumen_layout::set_cv_scroll(0.0, 0.0);
        lumen_layout::set_cv_relevant(std::collections::HashSet::new());
        // BUG-935 S15: restyle-wrapper's own `document.lock()` (relayout.rs
        // ~1414) only accounted for 225-244ms of outlier ticks whose total
        // `incr_ms` ran 5.3-5.9s — most of the outlier is still unlocated;
        // `apply_relayout_result` is the next unprofiled candidate (it takes
        // a third, conditional `document.lock()` of its own for
        // @starting-style, plus tile-grid diff/hash over the whole DL).
        let apply_t0 = incr_t0.is_some().then(std::time::Instant::now);
        self.apply_relayout_result(
            new_dl,
            new_lb,
            viewport,
            true,
            #[cfg(feature = "v8")]
            None,
            #[cfg(feature = "v8")]
            None,
        );
        let apply_ms = apply_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0);
        // `apply_relayout_result` unconditionally clears the cache — restore it
        // here, after `lb` has already landed in `self.layout_box`. BUG-935 S13:
        // both branches now produce a matching `CascadeStyles`, so this is no
        // longer conditional on which branch ran.
        self.page_prev_cascade_styles = Some(fresh_cascade_styles);
        self.page_prev_interactive = new_interactive;
        self.page_prev_pseudo_focus = self.pseudo_focus_key();
        let (doc_key, sheet_key) = self
            .layout_source
            .as_ref()
            .map(|s| {
                (
                    std::sync::Arc::as_ptr(&s.document) as usize,
                    std::sync::Arc::as_ptr(&s.stylesheet) as usize,
                )
            })
            .unwrap_or((0, 0));
        self.layout_basis_sig = Some(relayout_basis_sig(
            viewport,
            self.zoom_factor,
            &self.web_fonts,
            self.dark_mode,
            self.a11y_store.forced_colors(),
            self.scroll_x,
            self.scroll_y,
            &self.cv_relevant,
            animated_empty,
            doc_key,
            sheet_key,
        ));
        if !used_restyle {
            self.m4_full_cost_ms = Some(full_t0.elapsed().as_secs_f32() * 1000.0);
        }
        if let Some(t0) = incr_t0 {
            let incr_ms = t0.elapsed().as_secs_f32() * 1000.0;
            let fmt_ms = |ms: Option<f32>| ms.map(|v| format!("{v:.2}")).unwrap_or_else(|| "n/a".to_string());
            let (cascade_reused, cascade_recomputed, cascade_visited, cascade_walk_ms, cascade_skipped) = cascade_stats
                .map(|s| (s.reused, s.recomputed, s.visited, s.walk_ns as f64 / 1e6, s.skipped_subtrees))
                .unwrap_or_default();
            eprintln!(
                "[engine] relayout {incr_ms:.2}ms (incremental, on-thread) dl={} styled={} restyle={} lock_wait_ms={} dirty_roots_ms={} apply_ms={} cascade_reused={cascade_reused} cascade_recomputed={cascade_recomputed} visited={cascade_visited} walk_ms={cascade_walk_ms:.1} skipped={cascade_skipped} {roots_log}",
                self.display_list.len(),
                self.prev_styles.len(),
                used_restyle as u8,
                fmt_ms(lock_wait_ms),
                fmt_ms(dirty_roots_ms),
                fmt_ms(apply_ms),
            );
        }
        true
    }

    /// ADR-016 M2.2c-3: route the **async-safe rAF DOM-dirty flush** off the UI
    /// thread when the engine thread is enabled, falling back to the synchronous
    /// [`Self::relayout`] otherwise (the default, so behavior is byte-identical
    /// unless `LUMEN_ENGINE_THREAD=1`).
    ///
    /// This is the `about_to_wait` rAF pump: a `requestAnimationFrame` callback ran
    /// (engine-side under the flag) and mutated the DOM, so the shared
    /// `Arc<Mutex<Document>>` already carries the mutation the off-thread job's
    /// snapshot will observe (invariant 1). The caller only requests a redraw
    /// afterwards — it does **not** read page geometry synchronously — so the
    /// reflow may land a few frames later via [`Self::poll_engine_commit`], the same
    /// async contract as the debounced zoom (M2.2a) and the form-input toggles
    /// ([`Self::relayout_form`]). The `RedrawRequested` counterpart *does* read a
    /// layout product synchronously (Step 5 PerformancePaintTiming) and therefore
    /// uses the blocking [`Self::readback_relayout_job`] path instead.
    ///
    /// ADR-016 M4: when the engine thread is present (default since ADR-023),
    /// [`Self::submit_relayout_job`] (full, off-thread) wins and the incremental
    /// path below is never reached (BUG-935). In the single-thread fallback path,
    /// tries the incremental layout ([`Self::try_relayout_raf_incremental`])
    /// before the full [`Self::relayout`].
    ///
    /// BUG-935 S12 tried swapping this order (incremental first, unconditionally)
    /// and measured a confirmed regression on `lenta.ru`, root-caused to the
    /// cascade-skip fast path (`page_prev_cascade_styles`) being structurally
    /// unreachable. BUG-935 S13 fixed that gap. BUG-935 S14 re-tried the swap
    /// under the S13 fix — `restyle=1` was reached this time (the fix works),
    /// but the census still failed to complete: two ticks stalled 6.7s/7.0s on
    /// the UI thread even though the restyle branch's own profiled substages
    /// summed to <1ms, and S14 guessed `src.document.lock()` contention with the
    /// engine thread's concurrent `run_animation_frame` turn as the cause.
    /// **BUG-935 S15 instrumented and refuted that guess** (`lock_wait_ms=0.00`
    /// on every measured tick, including the outlier): the real cost is
    /// [`Self::apply_relayout_result`]'s `route_query_js` JS-observer push
    /// (rects/styles/`deliver_layout_observers`/lazy-images) — a blocking
    /// round-trip into the engine thread's ordered FIFO, called from *every*
    /// producer, including the default off-thread one via
    /// [`Self::poll_engine_commit`]. The difference is *when* it is issued:
    /// [`Self::poll_engine_commit`] only calls it once [`EngineThread::take_committed`]
    /// reports a finished job, by which point the FIFO's earlier long item
    /// (the rAF JS turn / a synchronous `fetch`) has already drained, so the
    /// query lands on an idle queue. This on-thread path calls it synchronously
    /// right after the rAF JS turn that dirtied the DOM, landing *behind* that
    /// same turn if it is still running (e.g. mid-`fetch`) — hence the
    /// multi-second stalls. Reverted again — do not re-attempt this swap
    /// without first decoupling that JS-push from the synchronous layout apply
    /// (see the bug file's S15 section, "Не сделано / следующий срез").
    ///
    /// BUG-935 S18 re-tried the swap under the S17 fix: `apply_ms` stayed low
    /// (150-850ms) as expected, yet the census still stalled — the last
    /// logged tick showed a `[frame]` `js`-step of ~7.0s while
    /// `try_relayout_raf_incremental`'s own internal timers (`apply_ms` +
    /// profiled layout stages) summed to only ~1.07s, an almost-order-of-
    /// magnitude gap with no timer covering it. S18 could not tell whether
    /// that gap sits *inside* the function (an uninstrumented section its own
    /// `incr_ms` should already include, which would mean the two log lines
    /// were matched to the wrong tick) or *outside* it (something in this
    /// caller). The timer below wraps the exact call site and logs right next
    /// to it, so a future swap experiment can compare this number against the
    /// function's own `incr_ms` from a single well-defined tick instead of
    /// pattern-matching two independently-timed `eprintln!` lines after the
    /// fact.
    pub(crate) fn relayout_raf_dirty(&mut self) {
        if m4_swap_override() {
            if m4_swap_mode() == M4Swap::Guarded {
                let busy = self
                    .layout_thread
                    .as_ref()
                    .and_then(|e| e.busy())
                    .or_else(|| {
                        self.engine_thread
                            .as_ref()
                            .and_then(|e| e.busy())
                    })
                    .filter(|(_, since)| m4_busy_blocks_tick(*since));
                let backoff = self.m4_swap_backoff > 0;
                if (busy.is_some() || backoff) && self.submit_relayout_job() {
                    self.m4_swap_backoff = self.m4_swap_backoff.saturating_sub(1);
                    if lumen_paint::frame_log_enabled() {
                        match busy {
                            Some((work, since)) => eprintln!(
                                "[engine] relayout_raf_dirty deferred off-thread: engine busy with {work} for {:.1}ms",
                                since.as_secs_f32() * 1000.0,
                            ),
                            None => eprintln!(
                                "[engine] relayout_raf_dirty deferred off-thread: backoff, {} ticks left",
                                self.m4_swap_backoff,
                            ),
                        }
                    }
                    return;
                }
            }
            let guarded = m4_swap_mode() == M4Swap::Guarded;
            let outer_t0 = (guarded || lumen_paint::frame_log_enabled()).then(std::time::Instant::now);
            let handled = self.try_relayout_raf_incremental();
            if let Some(t0) = outer_t0 {
                let ms = t0.elapsed().as_secs_f32() * 1000.0;
                if guarded && handled {
                    (self.m4_swap_backoff, self.m4_swap_penalty) = m4_tick_verdict(ms, self.m4_swap_penalty);
                }
                if lumen_paint::frame_log_enabled() {
                    eprintln!(
                        "[engine] relayout_raf_dirty outer_ms={ms:.2} (try_relayout_raf_incremental call, handled={handled})",
                    );
                }
            }
            if !handled && !self.submit_relayout_job() {
                self.relayout();
            }
            return;
        }
        if self.submit_relayout_job() {
            return;
        }
        let outer_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
        let handled = self.try_relayout_raf_incremental();
        if let Some(t0) = outer_t0 {
            eprintln!(
                "[engine] relayout_raf_dirty outer_ms={:.2} (try_relayout_raf_incremental call, handled={handled})",
                t0.elapsed().as_secs_f32() * 1000.0,
            );
        }
        if !handled {
            self.relayout();
        }
    }

    /// ADR-016 M2.3: `true` while a `run_animation_frame` batch dispatched to the
    /// engine thread has not yet completed (engine thread present + inflight flag
    /// set). While inflight the UI thread must not enqueue new blocking JS work —
    /// it would serialize the winit thread behind the (possibly 200 ms) turn,
    /// freezing scroll. Always `false` off the flag (no engine thread).
    pub(crate) fn raf_turn_inflight(&self) -> bool {
        self.engine_thread.is_some()
            && self
                .raf_task_inflight
                .load(std::sync::atomic::Ordering::Acquire)
    }

    /// ADR-016 M2.3: consume (clear + return) the rAF-pending flag lock-free via
    /// the cached UI-side atomic. `false` when no flag is cached (JS-less tab /
    /// off the flag). No engine `query`, so it never blocks behind an in-flight
    /// turn — unlike [`route_query_js`]`(… take_raf_pending)`.
    pub(crate) fn take_raf_pending_lockfree(&self) -> bool {
        self.raf_pending_flag
            .as_ref()
            .is_some_and(|f| f.swap(false, std::sync::atomic::Ordering::Relaxed))
    }

    /// ADR-016 THREAD-2: pure decision behind [`Self::drain_query_js`]'s defer
    /// guard, split out so it is unit-testable without an engine thread. `true`
    /// means "do not call `query` this pass" — either a rAF turn is still
    /// running (`raf_turn_inflight`) or a submitted relayout `Run` job has not
    /// been applied yet (`job_generation != applied_generation`, the same
    /// mismatch [`Lumen`]'s `about_to_wait` already polls every 4 ms until it
    /// clears). Both are `Task`/`Run` messages queued on the same
    /// `EngineThread` channel as `query`'s own request (`engine_thread.rs`'s
    /// `run_batch` drains and executes a batch in FIFO order), so either one
    /// executing when `query` would be sent means `query` blocks for its full
    /// remaining duration, not just the short rAF-turn case `raf_turn_inflight`
    /// alone used to catch.
    fn should_defer_query(
        raf_turn_inflight: bool,
        job_generation: u64,
        applied_generation: u64,
    ) -> bool {
        raf_turn_inflight || job_generation != applied_generation
    }

    /// THREAD-9: неблокирующее чтение `take_navigate_request` после диспатча
    /// события. Читает сама движковая задача (она встаёт в FIFO после уже
    /// отправленных `eval_js`, порядок read-after-eval сохранён) и кладёт
    /// результат в [`Self::js_nav_inbox`]; UI-поток не ждёт движок. Без
    /// движкового потока задача выполняется синхронно, поэтому ящик
    /// переносится в `pending_js_navigate` сразу — байт-идентично прежнему.
    pub(crate) fn queue_js_navigate_read(&mut self) {
        let inbox = Arc::clone(&self.js_nav_inbox);
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            crate::engine_bridge::deposit_js_navigate(&inbox, j.take_navigate_request());
        });
        if self.engine_thread.is_none() {
            self.collect_js_nav_inbox();
        }
    }

    /// THREAD-9: переносит запрос из [`Self::js_nav_inbox`] в `pending_js_navigate`.
    pub(crate) fn collect_js_nav_inbox(&mut self) {
        if let Some(nav) = self.js_nav_inbox.lock().ok().and_then(|mut g| g.take()) {
            self.pending_js_navigate = Some(nav);
        }
    }

    /// ADR-016 M2.3 + THREAD-2: value-returning JS drain that is **deferred**
    /// (returns `None`) while a rAF turn or a submitted relayout job is in
    /// flight on the engine thread (see [`Self::should_defer_query`]). The
    /// parked `about_to_wait` loop issues several blocking `route_query_js`
    /// drains each pass (canvas bitmaps, history/pushState, traversals,
    /// navigation updates); under the flag every one of them would otherwise
    /// FIFO-serialize behind whichever `Run`/`Task` the engine thread is
    /// currently executing — a rAF turn (up to ~200 ms) or a full off-thread
    /// relayout — and freeze the loop, exactly the stall M2.3/THREAD-2 remove.
    /// Skipping a drain merely defers it to the next pass once the in-flight
    /// job finishes: the rAF-turn case keeps the loop warm via its own short
    /// wakeup, the relayout case via the existing 4 ms
    /// `engine_job_generation != engine_applied_generation` poll in
    /// `about_to_wait`. Off the flag both conditions are always `false`, so
    /// this is byte-identical to calling [`route_query_js`] directly.
    pub(crate) fn drain_query_js<R: Send + 'static>(
        &self,
        read: impl FnOnce(&Arc<dyn PersistentJs>) -> R + Send + 'static,
    ) -> Option<R> {
        if Self::should_defer_query(
            self.raf_turn_inflight(),
            self.engine_job_generation,
            self.engine_applied_generation,
        ) || self
            .engine_thread
            .as_ref()
            .is_some_and(|e| e.busy().is_some())
        {
            return None;
        }
        route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), read)
    }

    /// ADR-016 M2.3: non-consuming peek at the rAF-pending flag lock-free (the
    /// [`Self::take_raf_pending_lockfree`] counterpart of `has_raf_pending`).
    /// Used to decide the next parked-loop wakeup without clearing the signal.
    pub(crate) fn raf_pending_lockfree(&self) -> bool {
        self.raf_pending_flag
            .as_ref()
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// THREAD-9 срез 5: может ли страница слушать `navigate`. Без движкового
    /// потока или без флага — да (прежний синхронный путь); иначе по флагу.
    pub(crate) fn navigate_listeners_present(&self) -> bool {
        self.navigate_listeners_flag
            .as_ref()
            .is_none_or(|f| f.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// ADR-016 M2.3: consume (clear + return) the DOM-dirty flag lock-free via the
    /// cached UI-side atomic (companion to [`Self::take_raf_pending_lockfree`]).
    pub(crate) fn take_dom_dirty_lockfree(&self) -> bool {
        self.dom_dirty_flag
            .as_ref()
            .is_some_and(|f| f.swap(false, std::sync::atomic::Ordering::Relaxed))
    }

    /// ADR-016 M2.3: dispatch one `run_animation_frame(raf_ts)` batch to the
    /// engine thread as a **non-blocking** `task`, marking `raf_task_inflight`
    /// for its whole duration so the scroll/redraw path presents the retained
    /// display list (and skips the JS pump) until it finishes. The caller must
    /// have already consumed the pending flag and updated `last_raf_batch_ms`.
    /// Only reached under `LUMEN_ENGINE_THREAD=1` (engine thread present).
    pub(crate) fn fire_raf_turn_async(&self, raf_ts: f64) {
        let Some(engine) = self.engine_thread.as_ref() else {
            return;
        };
        let inflight = Arc::clone(&self.raf_task_inflight);
        inflight.store(true, std::sync::atomic::Ordering::Release);
        engine.task(move |state| {
            if let Some(js) = &state.js {
                js.run_animation_frame(raf_ts);
            }
            inflight.store(false, std::sync::atomic::Ordering::Release);
        });
    }

    /// ADR-016 M2.3: engine-thread rAF pump step shared by `RedrawRequested`
    /// Step 3.1/4 and the `about_to_wait` parked pump. Runs **only** under the
    /// flag (`self.engine_thread.is_some()`); the single-thread path keeps its
    /// original synchronous sequence for byte-identical behavior.
    ///
    /// Non-blocking by construction: (1) when a rAF batch is due and none is
    /// already running, consume the pending flag lock-free and fire the turn
    /// async ([`Self::fire_raf_turn_async`]); (2) when no turn is running,
    /// consume the DOM-dirty flag lock-free and, if a completed turn mutated the
    /// DOM, submit an **async** relayout ([`Self::relayout_raf_dirty`]) whose
    /// result lands via [`Self::poll_engine_commit`]. Neither step issues a
    /// blocking engine `query`, so the winit thread never stalls behind the JS
    /// turn and scroll stays smooth. Returns `true` if a relayout was submitted
    /// (caller requests a redraw).
    pub(crate) fn pump_raf_engine_thread(&mut self, raf_due: bool, timestamp_ms: f64) -> bool {
        // A turn still running hasn't finished its DOM mutations and holds the
        // engine FIFO — leave both the dirty check and the next fire to a later
        // pass (the flag is not cleared, so the pending signal survives).
        if self.raf_turn_inflight() {
            return false;
        }
        // Consume a completed turn's DOM mutations first (before any re-fire) so a
        // continuous rAF-DOM loop still relayouts each cycle.
        let mut submitted = false;
        let mut scanned = false;
        if self.take_dom_dirty_lockfree() {
            // FRAME-8: под движковым потоком (default, ADR-023) это —
            // единственное место, где страничный `dom_dirty` потребляется:
            // синхронные ветки `about_to_wait`/`RedrawRequested` для того же
            // сигнала — байт-идентичный fallback, живой только при
            // `LUMEN_NO_ENGINE_THREAD=1`. Довесок к уже добытому флагу, не
            // отдельный опрос — см. doc-comment `frame_dynamic.rs`.
            self.poll_dynamic_frames();
            scanned = true;
            self.relayout_raf_dirty();
            submitted = true;
        } else if self.engine_job_generation == self.engine_applied_generation
            && self
                .anim_frame
                .as_ref()
                .is_some_and(|f| f.overrides.values().any(|o| o.height.is_some()))
        {
            // GAP-CSSANIM срез 9: a `height` transition/`@keyframes` animation
            // is running with no DOM mutation this pass — the branch above
            // never fires for it, so `getBoundingClientRect()`/
            // `getClientRects()` would otherwise keep reading the box tree
            // from before the animation started (this is the default,
            // ADR-023 engine-thread path — see `animated_heights_snapshot`
            // and its installation in `make_relayout_job`). Same
            // "animating height forces a real reflow" tradeoff real browsers
            // make every such pass, mirroring the synchronous-fallback
            // branch in `RedrawRequested` Step 4.
            //
            // Single-flight guard (`engine_job_generation ==
            // engine_applied_generation`, i.e. no relayout already in
            // flight): `pump_raf_engine_thread` runs far more often than
            // once per rendered frame (every `about_to_wait` wakeup), and
            // this condition stays true for the whole animation duration —
            // without the guard each pass submits a fresh job that bumps
            // `engine_job_generation` and immediately supersedes the
            // previous one (`poll_engine_commit`'s generation check drops
            // it), so the animated height was computed correctly off-thread
            // but its commit never survived to land.
            self.relayout_raf_dirty();
            submitted = true;
        }
        // BUG-935 срез 87: скан фреймов, отложенный из-за занятого документа
        // (`poll_dynamic_frames` не ждёт движковый поток на UI-потоке). Мутации
        // DOM без нового `dom_dirty` его не повторят — повторяем здесь.
        if self.frame_scan_retry && !scanned {
            self.poll_dynamic_frames();
        }
        // Drain gate: the first non-inflight pass after a turn completes is
        // reserved for the deferred `drain_query_js` queues (which run this pass,
        // engine now free) — hold off firing the next turn until the following
        // pass so a continuous rAF loop can't starve notifications/popups/console.
        if self.raf_drain_gate {
            self.raf_drain_gate = false;
            return submitted;
        }
        // BUG-1003: the relayout a finished turn just submitted delivers
        // ResizeObserver/IntersectionObserver entries through the deferred JS
        // push queued when its commit lands. Firing the next rAF batch before
        // that (the batch is queued on the same engine FIFO, so it would run
        // ahead of the push) lets a callback observe a frame in which the
        // notification for the previous frame's DOM change is still missing —
        // the update-the-rendering order is rAF → layout → observers → next
        // frame. Bounded so a job that never commits cannot stall rAF.
        let relayout_in_flight = self.engine_job_generation != self.engine_applied_generation
            && timestamp_ms - self.last_raf_batch_ms < RAF_RELAYOUT_HOLD_MS;
        if raf_due && !relayout_in_flight && self.take_raf_pending_lockfree() {
            self.last_raf_batch_ms = timestamp_ms;
            let raf_ts = if self.deterministic.enabled { 0.0 } else { -1.0 };
            self.fire_raf_turn_async(raf_ts);
            self.raf_drain_gate = true;
        }
        submitted
    }

    /// ADR-016 M2.2c-3: route the **rAF DOM-dirty flush that is followed by a
    /// synchronous read of a layout product** off the UI thread via the blocking
    /// request/reply [`engine_thread::EngineThread::readback`], falling back to the
    /// synchronous [`Self::relayout`] otherwise (the default, so behavior is
    /// byte-identical unless `LUMEN_ENGINE_THREAD=1`).
    ///
    /// This is the `RedrawRequested` Step 4 site: a `requestAnimationFrame` callback
    /// mutated the DOM and the very next Step 5 reads `self.display_list.is_empty()`
    /// to latch PerformancePaintTiming (W3C Paint Timing §2). That read must see the
    /// freshly-reflowed display list, so — unlike the async [`Self::relayout_form`] /
    /// [`Self::relayout_raf_dirty`] — the relayout cannot be deferred to a later
    /// commit. [`Self::readback_relayout_job`] computes the layout **on the engine
    /// thread** (which owns the mutable `Document` + `js_ctx` under the flag) and
    /// blocks for exactly that one commit, applying it synchronously so Step 5 sees
    /// the current display list.
    ///
    /// ADR-016 M4: in the single-thread fallback path, tries the incremental layout
    /// ([`Self::try_relayout_raf_incremental`]) before the full [`Self::relayout`].
    /// BUG-935 S12/S14 measured swapping this order (S14 under the S13 cache-seed
    /// fix) and reverted it both times — see [`Self::relayout_raf_dirty`]'s doc
    /// comment for the confirmed-regression finding, which applies identically
    /// here.
    ///
    /// BUG-935 S19: same outer timer as [`Self::relayout_raf_dirty`], wrapping
    /// the same call site here — see that function's doc comment for why.
    pub(crate) fn relayout_raf_dirty_readback(&mut self) {
        // COMPAT-HANG: движковый поток стоит за зависшим скриптом, а `readback`
        // ждёт его без срока — UI-поток замёрз бы вместе со страницей. DOM, пока
        // скрипт не вернулся, всё равно не меняется; флаг останется до конца задачи.
        if lumen_core::script_stall::any_hung() {
            return;
        }
        if self.readback_relayout_job() {
            return;
        }
        let outer_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
        let handled = self.try_relayout_raf_incremental();
        if let Some(t0) = outer_t0 {
            eprintln!(
                "[engine] relayout_raf_dirty_readback outer_ms={:.2} (try_relayout_raf_incremental call, handled={handled})",
                t0.elapsed().as_secs_f32() * 1000.0,
            );
        }
        if !handled {
            self.relayout();
        }
    }

    /// Derive the CSS layout viewport for a relayout (shared by the synchronous
    /// [`Self::relayout`] and the off-thread [`Self::submit_relayout_job`]).
    ///
    /// Returns `None` — skip relayout — when there is no `LayoutSource`/renderer
    /// yet or the content region is degenerate (minimized window). Applies the
    /// live chrome inset (RP-2) and the user zoom, matching scroll clamping and
    /// the content `PushTransform`. GAP-VVPORT срез 3: `<meta viewport
    /// initial-scale>` no longer scales this — per CSSOM View, `initial-scale`
    /// sets the ratio between the layout viewport and the *visual* viewport
    /// (`window.visualViewport`, see `meta_viewport_scale` pushed alongside
    /// `zoom_factor` in `apply_relayout_result` below), not the layout viewport
    /// itself. Only real page zoom (Ctrl+=/Ctrl+-/Ctrl+0) reflows the box tree.
    pub(crate) fn relayout_viewport(&self) -> Option<Size> {
        let r = self.renderer.as_ref()?;
        let vp_size = r.viewport_size();
        // RP-2: lay out against the live page content region, not the full
        // window. In an interactive window the page sits below the tab strip
        // (+ workspace switcher), so the layout viewport must exclude that
        // chrome to match scroll clamping (`viewport_height_css`) and the
        // PushTransform that shifts content down. Headless surfaces have no
        // chrome and use the full surface. Tracks live `inner_size` because
        // `viewport_size()` reflects the last `r.resize()` on `Resized`.
        let (mut vp_w, mut vp_h) =
            content_layout_viewport(vp_size, self.window.is_some(), self.workspace_panel.visible);
        // The fixed CHROME_H+switcher formula only fits the default skin —
        // the deck skin wraps the page host in its own top bar/film strip/
        // dock (~130px shorter). `chrome_page_host_rect` is the rect the page
        // is actually painted into and hit-tested against, so it is the
        // source of truth for the layout viewport: anything taller lays out
        // a strip of page that is neither visible nor clickable
        // (WPT `focus-visible-018-2` timed out on exactly that dead zone).
        // One frame of staleness after a resize/self-corrects on the next
        // pass; `None` (no chrome layout yet / headless) keeps the formula.
        if self.window.is_some()
            && let Some(host) = self.chrome_page_host_rect
        {
            vp_w = host.width;
            vp_h = host.height;
        }
        // MCP-TOTAL-S4a: `set_viewport` emulation wins over the real window —
        // layout runs at the emulated size (`innerWidth`, media queries, this
        // pass), the OS window keeps its own. Zoom still applies below.
        if let Some((w, h)) = self.emulated_content_viewport() {
            vp_w = w;
            vp_h = h;
        }
        // Guard against degenerate viewport (renderer not yet configured or minimized).
        if vp_w <= 0.0 || vp_h <= 0.0 {
            return None;
        }
        let (css_w, css_h) = zoom::effective_viewport(vp_w, vp_h, self.zoom_factor);
        Some(Size::new(css_w, css_h))
    }

    /// BUG-935 S26: independent drain for [`Self::pending_lazy_image_reqs`],
    /// called once per `about_to_wait` pass regardless of whether a relayout
    /// runs this tick. S25 found the queue's only consumer was the `if let`
    /// inside [`Self::apply_relayout_result`] (`:1054`) — safe as long as
    /// *some* later relayout is guaranteed to happen, which is true for
    /// [`Self::try_relayout_raf_incremental`] (the only `defer_js_push=true`
    /// producer, called from a continuous rAF+DOM-mutation loop) but not for
    /// a page's *last* relayout ever, after which the queue would sit
    /// forever unfetched. Parking this here — the per-tick pump every
    /// producer already routes through — closes that gap independently of
    /// which relayout path fires next or whether one fires again at all.
    #[cfg(feature = "v8")]
    pub(crate) fn drain_pending_lazy_image_reqs(&mut self) {
        let reqs = take_pending_lazy_image_reqs(&self.pending_lazy_image_reqs);
        if !reqs.is_empty() {
            self.fetch_and_register_lazy_images(reqs);
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }
    }

    /// ADR-016 M2.2c-2d (21): назначить JS-хэндл активной вкладки, держа
    /// [`Self::js_present`] в связке с фактическим владельцем `Arc`.
    ///
    /// **Это единственная точка владения хэндлом.** Куда садится `Arc` зависит от
    /// того, поднят ли движковый поток:
    /// - поток есть (`LUMEN_ENGINE_THREAD=1`) → `Arc` **переезжает на движковый
    ///   поток** в [`EngineJsState::js`] через [`engine_thread::EngineThread::task`],
    ///   а UI-сторонний [`Self::js_ctx`] остаётся `None`. Маршрутизаторы
    ///   ([`route_task_js`]/[`route_query_js`]/[`route_eval_js`]) под флагом и так
    ///   игнорируют переданный UI-клон и читают `state.js`, поэтому все call-site'ы
    ///   остаются корректны, а сам рантайм всё равно живёт на своём `lumen-js`-потоке
    ///   (ADR-014) — это перенос владения хэндлом, а не разделение мутабельного
    ///   состояния (инвариант 1);
    /// - потока нет (флаг выключен, по умолчанию, либо spawn не удался) → `Arc`
    ///   хранится в UI-стороннем [`Self::js_ctx`] как прежде — **байт-идентично**.
    ///
    /// [`Self::js_present`] отделяет решение «есть ли JS?» от того, какая сторона
    /// держит `Arc`: все гейты (`if self.js_present`) читают его, поэтому остаются
    /// верны в обоих режимах флага.
    pub(crate) fn set_js_ctx(&mut self, handle: Option<Arc<dyn PersistentJs>>) {
        // BUG-839: the document is committed at this point, so per-step
        // Resource Timing delivery may resume — whatever is still queued, and
        // everything that arrives from here on, belongs to this runtime. The
        // *clear* is deliberately not here (it runs where the load starts): by
        // the time this is reached, `source.load` has already fetched the
        // page's stylesheets, scripts and images.
        resource_timing::resume();
        self.js_present = handle.is_some();
        // BUG-935 S43: lock-free clones of the "has JS ever read
        // pseudo-styles/custom-properties" flags, cached in both engine-thread
        // modes (unlike `raf_pending_flag`/`dom_dirty_flag` below, which the
        // no-engine-thread branch skips because it can read `self.js_ctx`
        // directly) — `make_relayout_job` builds its engine-thread closure on
        // this (UI) thread regardless of mode, so it always needs a
        // ready-to-move snapshot rather than a live handle to query from. `None`
        // clears them (blank/JS-less tab).
        self.pseudo_styles_needed_flag = handle.as_ref().and_then(|h| h.pseudo_styles_needed_flag());
        self.custom_props_needed_flag = handle.as_ref().and_then(|h| h.custom_props_needed_flag());
        self.computed_styles_needed_flag = handle.as_ref().and_then(|h| h.computed_styles_needed_flag());
        self.cascade_feed = handle.as_ref().and_then(|h| h.cascade_feed());
        // COMPAT-HANG: рантайм теперь принадлежит вкладке, а не «ничей» загрузке.
        self.js_stall = handle.as_ref().and_then(|h| h.stall_handle());
        if let Some(stall) = &self.js_stall {
            stall.claim();
        }
        match self.engine_thread.as_ref() {
            // Flag on: the handle lives engine-side; deposit it into
            // `EngineJsState.js` and leave the UI field empty.
            Some(engine) => {
                // ADR-016 M2.3: before the handle moves engine-side, cache
                // lock-free clones of its rAF-pending / DOM-dirty flags so the
                // UI thread can schedule + consume rAF turns without a blocking
                // engine `query`. `None` clears them (blank/JS-less tab).
                self.raf_pending_flag = handle.as_ref().and_then(|h| h.raf_pending_flag());
                self.dom_dirty_flag = handle.as_ref().and_then(|h| h.dom_dirty_flag());
                self.navigate_listeners_flag = handle.as_ref().and_then(|h| h.navigate_listeners_flag());
                self.dom_touched_drain = handle.as_ref().and_then(|h| h.dom_touched_drain());
                self.dom_touched_ack_reader = handle.as_ref().and_then(|h| h.dom_touched_ack_reader());
                self.js_ctx = None;
                engine.task(move |state| state.js = handle);
            }
            // Flag off (default): the UI thread owns the handle, exactly as before.
            None => {
                self.navigate_listeners_flag = None;
                self.js_ctx = handle;
            }
        }
    }

    /// ADR-016 M2.2c-2b: зеркалит разделяемый `Document` активной вкладки в
    /// персистентное состояние [`EngineJsState`] движкового потока.
    ///
    /// No-op, когда движкового потока нет (`LUMEN_ENGINE_THREAD` выключен, по
    /// умолчанию) — тогда поведение shell байт-идентично. Вызывается при каждой
    /// смене страницы (после [`Self::set_js_ctx`] + установки `layout_source`),
    /// чтобы `task`/`query`-вызовы видели актуальный DOM. `Arc`-клон дёшев.
    ///
    /// Владение JS-хэндлом сюда больше не входит — с M2.2c-2d (21) его переносит
    /// сам [`Self::set_js_ctx`]; здесь остаётся только зеркало `document`
    /// («сиденье» будущего владения DOM движковым потоком, M2.2c-3).
    pub(crate) fn sync_engine_js_state(&self) {
        let Some(engine) = self.engine_thread.as_ref() else { return };
        let document = self.layout_source.as_ref().map(|ls| Arc::clone(&ls.document));
        engine.task(move |state| state.document = document);
    }

    /// ADR-016 M2.2c-2d (21): извлечь JS-хэндл активной вкладки для снапшота
    /// (`save_page_snapshot`).
    ///
    /// Под флагом (`LUMEN_ENGINE_THREAD=1`) `Arc` живёт в [`EngineJsState::js`] на
    /// движковом потоке, поэтому его вынимает блокирующий `query`, `take`-ающий его
    /// из состояния (встаёт в очередь после уже отправленных `task`, так что видит
    /// последний зеркалированный хэндл); без флага (по умолчанию) — `take` прямо из
    /// UI-стороннего [`Self::js_ctx`], **байт-идентично** прежнему `self.js_ctx.take()`.
    /// Возвращённый `Arc` кладётся в [`PageSnapshot::js_ctx`] и остаётся реальным
    /// хэндлом даже под флагом (bg-tab GC и restore читают его напрямую).
    pub(crate) fn take_js_ctx(&mut self) -> Option<Arc<dyn PersistentJs>> {
        match self.engine_thread.as_ref() {
            Some(engine) => engine.query(|state| state.js.take()).flatten(),
            None => self.js_ctx.take(),
        }
    }

    /// BUG-480 срез 19: КЛОН JS-хэндла страницы, где бы он ни лежал.
    ///
    /// [`Self::js_ctx`] в живом окне почти всегда `None`: с ADR-023 движковый
    /// поток включён ПО УМОЛЧАНИЮ, и [`Self::set_js_ctx`] кладёт хэндл в его
    /// состояние, оставляя UI-поле пустым. Код, который берёт `self.js_ctx`
    /// напрямую вместо `route_*`, поэтому молча ничего не делает — навигация
    /// фрейма так не зарегистрировала под-документ у родителя и не отправила
    /// `load` на хосте, пока проба не измерила это на живом окне.
    ///
    /// Нужен именно хэндл, а не `route_task_js`: под-документ грузится
    /// синхронно и зовёт у родителя четыре разных метода, а маршрутизатор
    /// умеет только «выполнить одно замыкание и забыть». Вызов самого хэндла с
    /// UI-потока безопасен — каждый `V8JsRuntime` владеет своим потоком и
    /// изолятом и сам переправляет работу туда (это и есть путь без
    /// движкового потока).
    pub(crate) fn clone_js_ctx(&self) -> Option<Arc<dyn PersistentJs>> {
        match self.engine_thread.as_ref() {
            Some(engine) => engine.query(|state| state.js.clone()).flatten(),
            None => self.js_ctx.clone(),
        }
    }

    /// BUG-935 срез 87: [`Self::clone_js_ctx`] для UI-потока, который не должен
    /// стоять за заданием движкового потока. Внешний `None` — движковый поток
    /// занят (или не ответил за [`M4_JS_HANDLE_WAIT`]), хэндл не получен и
    /// вызывающему стоит повторить позже; `Some(None)` — на странице нет JS.
    pub(crate) fn try_clone_js_ctx(&self) -> Option<Option<Arc<dyn PersistentJs>>> {
        let Some(engine) = self.engine_thread.as_ref() else {
            return Some(self.js_ctx.clone());
        };
        if engine.busy().is_some_and(|(_, since)| m4_busy_blocks_tick(since)) {
            return None;
        }
        engine.query_within(M4_JS_HANDLE_WAIT, |state| state.js.clone())
    }
}

/// Повторный layout+paint по сохранённому `LayoutSource` с новым viewport.
/// Возвращает `(DisplayList, LayoutBox)` — LayoutBox нужен для animation scheduler.
/// `dark_mode` is forwarded to `layout_measured_hyp` so `@media (prefers-color-scheme: dark)`
/// rules take effect on relayout (e.g. after OS theme change or window resize).
pub(crate) fn relayout_page(
    src: &LayoutSource,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
) -> (DisplayList, lumen_layout::LayoutBox) {
    compute_layout(&src.document, &src.stylesheet, viewport, hp, dark_mode, web_fonts)
}

/// [`relayout_page`] для таблицы с `scroll-state()`: запросы читают смещения `offsets`, а
/// готовое дерево получает их обратно до сборки списка отображения.
#[allow(clippy::too_many_arguments)]  // keep-scroll hints grew the signature past 7
pub(crate) fn relayout_page_keeping_scroll(
    src: &LayoutSource,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
    offsets: std::collections::HashMap<u32, [f32; 4]>,
    page_scroll: (f32, f32),
    edges: std::collections::HashMap<u32, lumen_layout::EdgeFlags>,
    marker_states: std::collections::HashMap<u32, u8>,
    anchor_marker_states: std::collections::HashMap<u32, u8>,
) -> (DisplayList, lumen_layout::LayoutBox) {
    let _hints = lumen_layout::install_scroll_hints(lumen_layout::ScrollHints {
        offsets: offsets.clone(),
        page: page_scroll,
        edges,
        markers: marker_states,
        anchor_markers: anchor_marker_states,
    });
    #[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = page_measurer(&font, web_fonts);
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    let doc = src.document.lock().unwrap();
    let (mut layout, _) =
        lumen_layout::layout_measured_hyp_with_counters(&doc, &src.stylesheet, viewport, &measurer, hp, dark_mode);
    drop(doc);
    lumen_layout::restore_scroll_positions(&mut layout, &offsets);
    let dl = crate::display_list_metrics::paint_ordered_in(&layout, viewport);
    (dl, layout)
}

/// Процесс-глобальные метрики системных шрифтов для измерителя: CSS
/// generic-семейства + конкретные системные семейства по имени (BUG-128).
///
/// Строится один раз поверх общего системного индекса
/// ([`lumen_font::shared_system_index`]) и переиспользуется всеми
/// пересборками измерителя: сам скан директорий шрифтов страница делает в
/// любом случае (рендер резолвит face-ы через тот же индекс), а чтение и
/// парсинг выбранных файлов не должно повторяться на каждый relayout.
/// Ленивый кэш конкретных семейств живёт здесь же, поэтому `font-family:
/// Arial` читается с диска один раз на процесс, а не на каждый релэйаут.
pub(crate) fn system_font_faces() -> Arc<lumen_paint::SystemFaceSet> {
    static SHARED: std::sync::OnceLock<Arc<lumen_paint::SystemFaceSet>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            Arc::new(lumen_paint::SystemFaceSet::from_provider(
                lumen_font::shared_system_index().clone(),
            ))
        })
        .clone()
}

/// PERF-RELAYOUT-JOB: сигнатура layout-входов, не видимых `ComputedStyle`,
/// — гейт инкрементальных ступеней off-thread задания. Строится из тех же
/// значений, что уходят в поток (`viewport`, dpr, web_fonts, dark/forced,
/// cv-scroll/relevant, animated-empty); совпадение с
/// `Lumen::layout_basis_sig` доказывает, что `prev`-дерево посчитано на
/// совместимых входах.
#[allow(clippy::too_many_arguments)]
pub(crate) fn relayout_basis_sig(
    viewport: Size,
    device_pixel_ratio: f32,
    web_fonts: &[LoadedWebFont],
    dark_mode: bool,
    forced_colors: bool,
    cv_x: f32,
    cv_y: f32,
    cv_relevant: &std::collections::HashSet<lumen_dom::NodeId>,
    animated_empty: bool,
    doc: usize,
    sheet: usize,
) -> crate::engine_bridge::RelayoutBasisSig {
    use std::hash::{Hash, Hasher};
    let mut fonts = std::collections::hash_map::DefaultHasher::new();
    web_fonts.len().hash(&mut fonts);
    for f in web_fonts {
        f.family.hash(&mut fonts);
        f.weight.hash(&mut fonts);
        std::mem::discriminant(&f.style).hash(&mut fonts);
        f.bytes.len().hash(&mut fonts);
        f.unicode_range.len().hash(&mut fonts);
        f.ascent_override.map(f32::to_bits).hash(&mut fonts);
        f.descent_override.map(f32::to_bits).hash(&mut fonts);
        f.size_adjust.map(f32::to_bits).hash(&mut fonts);
        f.line_gap_override.map(f32::to_bits).hash(&mut fonts);
    }
    let mut cv_sorted: Vec<lumen_dom::NodeId> = cv_relevant.iter().copied().collect();
    cv_sorted.sort_by_key(|n| n.raw());
    crate::engine_bridge::RelayoutBasisSig {
        viewport,
        dpr: device_pixel_ratio,
        fonts: fonts.finish(),
        dark_mode,
        forced_colors,
        cv_x,
        cv_y,
        cv_relevant: cv_sorted,
        animated_empty,
        doc,
        sheet,
    }
}

/// BUG-1882: отбросить интерактивные субъекты, не принадлежащие арене `doc`.
/// Тройка, снятая против уходящего документа (снимок задания, переживший
/// навигацию, или базис, не сброшенный на коммите), иначе доезжает до
/// root-set'а рестайла, где `doc.get` по чужому индексу — паника BUG-986.
/// Общая для UI-ветки (`try_relayout_raf_incremental`) и off-thread задания.
pub(crate) fn interactive_in_doc(
    doc: &lumen_dom::Document,
    (hover, focus, active): (Option<lumen_dom::NodeId>, Option<lumen_dom::NodeId>, Option<lumen_dom::NodeId>),
) -> (Option<lumen_dom::NodeId>, Option<lumen_dom::NodeId>, Option<lumen_dom::NodeId>) {
    let keep = |id: Option<lumen_dom::NodeId>| id.filter(|id| doc.contains_id(*id));
    (keep(hover), keep(focus), keep(active))
}

/// Измеритель для страницы: bundled Inter + @font-face-семьи + системные
/// face-ы (generic-семейства и конкретные семейства по имени).
///
/// Единая точка сборки для всех layout-путей (полный / инкрементальный /
/// restyle) — иначе системные семейства меряются по-разному в зависимости от
/// того, есть ли на странице web-шрифты.
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn page_measurer(
    font: &lumen_font::Font<'static>,
    web_fonts: &[LoadedWebFont],
) -> lumen_paint::MultiFontMeasurer {
    let mut measurer = lumen_paint::MultiFontMeasurer::new(font)
        .expect("MultiFontMeasurer из bundled Inter");
    for wf in web_fonts {
        measurer.register_family_with_overrides(
            &wf.family,
            wf.bytes.clone(),
            wf.unicode_range.clone(),
            wf.ascent_override,
            wf.descent_override,
            wf.size_adjust,
            wf.line_gap_override,
        );
    }
    measurer.set_system_faces(system_font_faces());
    measurer
}

/// Измеритель для документа хрома (BUG-625): тот же резолв семейств, что у
/// рендера хрома — зарезервированные bundled-имена (`Golos Text`,
/// `Golos Text Medium`, `JetBrains Mono`, DS-4) плюс системный набор для
/// остального стека (`--font-ui` без установленного Inter уходит в Segoe UI).
///
/// До BUG-625 хром мерился голым [`lumen_paint::FontMeasurer`], который
/// выбрасывает `font-family` и всё меряет bundled Inter-ом, тогда как рисуется
/// хром по объявленному стеку. Веб-шрифтов у хрома нет, поэтому измеритель
/// процесс-глобальный: хром перекладывается на каждый hover, а парсить три
/// bundled-файла на каждый проход незачем. `None` — bundled Inter не
/// разобрался (недостижимо для `include_bytes!`-ассета); вызывающий пропускает
/// проход, как при любом другом отсутствии входа.
pub(crate) fn chrome_measurer() -> Option<&'static lumen_paint::MultiFontMeasurer> {
    static SHARED: std::sync::OnceLock<Option<lumen_paint::MultiFontMeasurer>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let font = lumen_font::Font::parse(INTER_FONT).ok()?;
            let mut measurer = lumen_paint::MultiFontMeasurer::new(&font).ok()?;
            measurer.register_chrome_bundled_families();
            measurer.set_system_faces(system_font_faces());
            Some(measurer)
        })
        .as_ref()
}

/// Ядро style+layout+display-list по immutable-снапшоту документа и стилей.
///
/// Вынесено из [`relayout_page`], чтобы одну и ту же работу можно было вызвать и
/// на UI-потоке (синхронный `relayout()`), и на движковом потоке (ADR-016 M2.2,
/// [`Lumen::submit_relayout_job`]) — второму `LayoutSource` недоступен, у него на
/// руках только `Arc`-снимки `document`/`stylesheet`. Интерактивное состояние
/// (`:hover`/`:focus`/`forced-colors`/`content-visibility` scroll) — thread-local
/// (`lumen_layout::set_*`), поэтому вызывающая сторона обязана выставить его на
/// **том же** потоке до вызова и сбросить после.
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn compute_layout(
    document: &Mutex<Document>,
    stylesheet: &lumen_css_parser::Stylesheet,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
) -> (DisplayList, lumen_layout::LayoutBox) {
    let (dl, layout, _) = compute_layout_with_counters(document, stylesheet, viewport, hp, dark_mode, web_fonts);
    (dl, layout)
}

/// [`compute_layout`], но с `CounterMap` полного каскада, который проход всё
/// равно строит (BUG-935 S80): off-thread коммит отдаёт из него стили
/// каскада, чтобы следующий тик инкрементального рестайла не начинался с
/// холодного кэша.
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn compute_layout_with_counters(
    document: &Mutex<Document>,
    stylesheet: &lumen_css_parser::Stylesheet,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
) -> (DisplayList, lumen_layout::LayoutBox, lumen_layout::CounterMap) {
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    // PH3-19: измеритель включает накопленные web-шрифты (FOUT relayout);
    // BUG-128: и системные face-ы.
    let measurer = page_measurer(&font, web_fonts);
    let doc = document.lock().unwrap();
    let (layout, counters) =
        lumen_layout::layout_measured_hyp_with_counters(&doc, stylesheet, viewport, &measurer, hp, dark_mode);
    drop(doc);
    let dl = crate::display_list_metrics::paint_ordered_in(&layout, viewport);
    (dl, layout, counters)
}

/// ADR-016 M4: incremental variant of [`relayout_page`] — uses
/// [`lumen_layout::layout_mutation_incremental_with_counters`] to skip geometry
/// re-computation for subtrees whose [`lumen_layout::ComputedStyle`] is
/// unchanged, while preserving full cascade and post-layout passes. `prev` is
/// the previously laid-out tree stored in `Lumen::layout_box`.
///
/// BUG-935 S13: also returns the [`lumen_layout::CounterMap`] the full cascade
/// this path always runs produced — previously discarded, which is why
/// [`Lumen::try_relayout_raf_incremental`]'s non-restyle branch had nothing to
/// seed [`Lumen::page_prev_cascade_styles`] with for the next cycle. The
/// caller persists `counters.into_styles()` there.
pub(crate) fn relayout_page_incremental(
    src: &LayoutSource,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
    prev: &lumen_layout::LayoutBox,
) -> (DisplayList, lumen_layout::LayoutBox, lumen_layout::CounterMap) {
    compute_layout_incremental(&src.document, &src.stylesheet, viewport, hp, dark_mode, web_fonts, prev)
}

/// ADR-016 M4: incremental variant of [`compute_layout`] — runs the full
/// cascade but reuses geometry from `prev` for unchanged subtrees.
///
/// Same caller contract as [`compute_layout`]: thread-local interactive state
/// must be set before the call and cleared afterwards. See
/// [`relayout_page_incremental`] for why the returned [`lumen_layout::CounterMap`]
/// matters (BUG-935 S13).
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn compute_layout_incremental(
    document: &Mutex<Document>,
    stylesheet: &lumen_css_parser::Stylesheet,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
    prev: &lumen_layout::LayoutBox,
) -> (DisplayList, lumen_layout::LayoutBox, lumen_layout::CounterMap) {
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = page_measurer(&font, web_fonts);
    let doc = document.lock().unwrap();
    // BUG-1573: a rebuilt scroll container starts at offset 0 — the graft only
    // carries offsets through fully-reused subtrees. Restore every offset the
    // previous tree held before painting and before `scroll_states` is
    // collected for JS (same rule as the full path's `relayout_page_keeping_scroll`).
    let scroll_offsets = lumen_layout::scroll_offsets(prev);
    let (mut layout, counters) = lumen_layout::layout_mutation_incremental_with_counters(
        &doc, stylesheet, viewport, &measurer, hp, dark_mode, prev,
    );
    drop(doc);
    lumen_layout::restore_scroll_positions(&mut layout, &scroll_offsets);
    let dl = crate::display_list_metrics::paint_ordered_in(&layout, viewport);
    (dl, layout, counters)
}

/// BUG-341 S7: restyle-aware variant of [`relayout_page_incremental`] — uses
/// [`lumen_layout::box_tree::layout_mutation_incremental_restyle`] instead of
/// [`lumen_layout::layout_mutation_incremental`], skipping cascade work (not
/// just geometry) for subtrees `delta.dirty_roots` proves untouched. Only
/// safe when `delta.prev_styles` is the exact `CounterMap::styles()` the
/// previous cycle over this same document produced — see
/// `layout_mutation_incremental_restyle`'s own doc comment for the full
/// precondition; [`Lumen::page_prev_cascade_styles`] being `Some` is the
/// caller-side half of that contract. Returns the fresh `CounterMap` so the
/// caller can persist its `styles()` as the next cycle's `delta.prev_styles`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn relayout_page_incremental_restyle(
    src: &LayoutSource,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
    // BUG-341 S19: consumed — the reusable subtrees are moved out of it into
    // the tree returned. See `layout_mutation_incremental_restyle`.
    prev: lumen_layout::LayoutBox,
    delta: lumen_layout::counters::RestyleDelta<'_>,
) -> (DisplayList, lumen_layout::LayoutBox, lumen_layout::CounterMap) {
    compute_layout_incremental_restyle(
        &src.document, &src.stylesheet, viewport, hp, dark_mode, web_fonts, prev, delta,
    )
}

/// BUG-341 S7: restyle-aware variant of [`compute_layout_incremental`] — see
/// [`relayout_page_incremental_restyle`].
#[allow(clippy::too_many_arguments)]
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn compute_layout_incremental_restyle(
    document: &Mutex<Document>,
    stylesheet: &lumen_css_parser::Stylesheet,
    viewport: Size,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    web_fonts: &[LoadedWebFont],
    // BUG-341 S19: consumed — the reusable subtrees are moved out of it into
    // the tree returned. See `layout_mutation_incremental_restyle`.
    prev: lumen_layout::LayoutBox,
    delta: lumen_layout::counters::RestyleDelta<'_>,
) -> (DisplayList, lumen_layout::LayoutBox, lumen_layout::CounterMap) {
    // BUG-935 S15: S14's <1ms-profiled `layout_mutation_incremental_restyle`
    // stages sit far below the multi-hundred-ms/multi-second `[engine]
    // relayout` total the caller reports — the gap must be in this wrapper,
    // which the profile tree does not cover. Two unprofiled candidates live
    // here: `Font::parse` re-parses the bundled font on *every* incremental
    // call (fixed per-call tax, not contention), and `document.lock()` below
    // is a *second*, independent lock acquisition from the one the caller
    // (`try_relayout_raf_incremental`) already dropped before calling in —
    // it can block on the same engine-thread contention S14 suspected, just
    // one level deeper than S14 measured.
    let log_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let font_parse_ms = log_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0);
    let measurer = page_measurer(&font, web_fonts);
    let lock2_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
    let doc = document.lock().unwrap();
    let lock2_wait_ms = lock2_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0);
    let scroll_offsets = lumen_layout::scroll_offsets(&prev);
    let (mut layout, counters) = lumen_layout::box_tree::layout_mutation_incremental_restyle(
        &doc, stylesheet, viewport, &measurer, hp, dark_mode, prev, delta,
    );
    drop(doc);
    // BUG-1573: same restore as `compute_layout_incremental` — a rebuilt
    // scroller must not publish offset 0 to the display list or JS.
    lumen_layout::restore_scroll_positions(&mut layout, &scroll_offsets);
    let paint_t0 = lumen_paint::frame_log_enabled().then(std::time::Instant::now);
    let dl = crate::display_list_metrics::paint_ordered_in(&layout, viewport);
    if let Some(t0) = log_t0 {
        let paint_ms = paint_t0.map(|t| t.elapsed().as_secs_f32() * 1000.0).unwrap_or(0.0);
        eprintln!(
            "[engine] restyle-wrapper {:.2}ms total: font_parse={:.2}ms lock2_wait={:.2}ms paint_ordered={paint_ms:.2}ms",
            t0.elapsed().as_secs_f32() * 1000.0,
            font_parse_ms.unwrap_or(0.0),
            lock2_wait_ms.unwrap_or(0.0),
        );
    }
    (dl, layout, counters)
}

/// CSS Containment L3 §4.4 (BB-4) — shell-событие: элемент с
/// `content-visibility: auto` сменил skipped-состояние между layout-проходами.
/// `skipped == true` — поддерево выпало из расширенного viewport и пропущено;
/// `false` — узел стал relevant и его содержимое снова выложено.
/// Phase 2: P3 доставляет как `contentvisibilityautostatechange` в JS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ContentVisibilityChange {
    /// DOM-узел элемента с `content-visibility: auto`.
    pub(crate) node: NodeId,
    /// Новое состояние: `true` — содержимое пропущено, `false` — выложено.
    pub(crate) skipped: bool,
}

/// Собрать `(node, top_y, bottom_y)` **всех** `content-visibility: auto` боксов в порядке
/// дерева. top_y — страница-координаты бокса. Скан по дереву (а не thread-local)
/// — работает и для layout-а, выполненного в фоновом потоке загрузки страницы.
///
/// BUG-852: раньше эта функция собирала только боксы с пустым списком детей и
/// звала их «пропущенными». Совпадение неточное в обе стороны: пустой
/// `<div style="content-visibility:auto">` — а именно такой строит
/// `content-visibility-auto-state-changed-first-observation.html` — выглядел
/// пропущенным, где бы он ни стоял, а layout про него вообще не спрашивал
/// (`cv_should_skip` вызывается только при `!children.is_empty()`). Состояние
/// теперь считает [`Lumen::refresh_cv_state`] по самому правилу релевантности.
///
/// **Дедупликация по узлу обязательна, и её отсутствие — не мелочь.** Анонимный
/// бокс (`InlineRun` для inline-содержимого, `InlineBlockRow`, обёртки таблиц)
/// не имеет своего элемента и несёт стиль родителя, включая
/// `content-visibility: auto`, — то есть `<div style="content-visibility:auto">
/// <span>x</span></div>` даёт ДВА бокса с этим значением. Без дедупликации
/// `diff_cv_state` сравнил бы второй из них с ещё не обновлённым `prev` и
/// выдал бы страницу **два** события на одно изменение, ровно то, что
/// `content-visibility-auto-state-changed-first-observation.html` запрещает
/// («already observed»). Первый бокс в порядке дерева — сам элемент, анонимный
/// всегда его потомок. Layout решает ту же задачу тем же способом:
/// `CV_SKIPPED` дедуплицируется по узлу.
pub(crate) fn collect_cv_auto(
    b: &lumen_layout::LayoutBox,
    viewport: Size,
    out: &mut Vec<(NodeId, f32, f32)>,
) {
    fn walk(
        b: &lumen_layout::LayoutBox,
        viewport: Size,
        seen: &mut std::collections::HashSet<NodeId>,
        out: &mut Vec<(NodeId, f32, f32)>,
    ) {
        if b.style.content_visibility == lumen_layout::style::ContentVisibility::Auto
            && seen.insert(b.node)
        {
            // `bottom` — та же оценка до layout, что и у самого layout-а
            // (`cv_bottom_estimate`), иначе состояние в shell и решение о
            // пропуске разойдутся для боксов с неизвестной высотой.
            let bottom = lumen_layout::cv_bottom_estimate(&b.style, b.rect.y, viewport);
            out.push((b.node, b.rect.y, bottom));
        }
        for c in &b.children {
            walk(c, viewport, seen, out);
        }
    }
    walk(b, viewport, &mut std::collections::HashSet::new(), out);
}

/// Дифф skipped-состояния между двумя проходами → события
/// [`ContentVisibilityChange`].
///
/// CSS Contain L2 §4.1: событие должно приходить и на **первое** наблюдение
/// элемента, в обе стороны — `skipped: false` для элемента во вьюпорте не менее
/// обязателен, чем `skipped: true` для элемента под ним. Поэтому узел, которого
/// в `prev` нет вовсе, всегда порождает событие со своим текущим состоянием, а
/// узел, который из дерева исчез, — никакого: отсоединённый элемент молчит
/// (`content-visibility-auto-state-changed-removed.html`).
///
/// `next` — в порядке дерева, чтобы порядок событий не зависел от обхода хеша.
pub(crate) fn diff_cv_state(
    prev: &std::collections::HashMap<NodeId, bool>,
    next: &[(NodeId, bool)],
) -> Vec<ContentVisibilityChange> {
    let mut out = Vec::new();
    for &(node, skipped) in next {
        if prev.get(&node) != Some(&skipped) {
            out.push(ContentVisibilityChange { node, skipped });
        }
    }
    out
}

/// BUG-935 S26: the pure half of [`Lumen::drain_pending_lazy_image_reqs`] —
/// swaps the queued `<img loading=lazy>` requests out of the shared slot,
/// leaving it empty, regardless of whether the lock is currently held by a
/// poisoned prior panic (`Err` case: the slot's contents are unrecoverable
/// either way, so this returns empty rather than propagating the poison).
/// Split out so the drain decision is testable without a live `Lumen`/network
/// stack — same rationale as [`Lumen::should_defer_query`] below.
pub(crate) fn take_pending_lazy_image_reqs(
    slot: &std::sync::Arc<std::sync::Mutex<Vec<(u32, String)>>>,
) -> Vec<(u32, String)> {
    match slot.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(_) => Vec::new(),
    }
}

/// Extract `initial-scale` from the `<meta name=viewport>` of a page's document.
///
/// Returns `1.0` when the page has no viewport meta or omits `initial-scale`.
pub(crate) fn meta_initial_scale(src: &LayoutSource) -> f32 {
    src.document
        .lock()
        .ok()
        .and_then(|doc| doc.viewport_meta().map(|m| m.initial_scale))
        .unwrap_or(1.0)
}

#[cfg(test)]
mod thread2_defer_query_tests {
    use super::Lumen;

    // ADR-016 THREAD-2: `should_defer_query` is the pure decision behind
    // `Lumen::drain_query_js`'s defer guard — exercised directly here because
    // `drain_query_js` itself needs a live `Lumen`/engine thread to call.

    #[test]
    fn does_not_defer_when_idle() {
        assert!(!Lumen::should_defer_query(false, 3, 3));
    }

    #[test]
    fn defers_while_raf_turn_inflight() {
        assert!(Lumen::should_defer_query(true, 3, 3));
    }

    #[test]
    fn defers_while_relayout_job_unapplied() {
        // job_generation (4) ahead of applied_generation (3): a submitted
        // `Run` has not landed yet — the case `raf_turn_inflight` alone missed.
        assert!(Lumen::should_defer_query(false, 4, 3));
    }

    #[test]
    fn resumes_once_relayout_job_applied() {
        // `poll_engine_commit` advanced `applied_generation` to match — the
        // engine thread is free again, `query` is safe to call.
        assert!(!Lumen::should_defer_query(false, 4, 4));
    }

    #[test]
    fn defers_when_both_conditions_hold() {
        assert!(Lumen::should_defer_query(true, 4, 3));
    }
}

#[cfg(test)]
mod bug935_s26_pending_lazy_image_drain_tests {
    use super::take_pending_lazy_image_reqs;
    use std::sync::{Arc, Mutex};

    #[test]
    fn empty_slot_drains_to_empty() {
        let slot = Arc::new(Mutex::new(Vec::new()));
        assert!(take_pending_lazy_image_reqs(&slot).is_empty());
    }

    #[test]
    fn drain_takes_everything_and_leaves_slot_empty() {
        let slot = Arc::new(Mutex::new(vec![
            (1u32, "a.png".to_string()),
            (2u32, "b.png".to_string()),
        ]));
        let reqs = take_pending_lazy_image_reqs(&slot);
        assert_eq!(reqs, vec![(1, "a.png".to_string()), (2, "b.png".to_string())]);
        assert!(
            slot.lock().expect("лок").is_empty(),
            "S25's independent-drain gap: a stale entry left behind here would \
             sit forever if no later relayout happens to pick it up"
        );
    }

    #[test]
    fn second_drain_after_first_is_empty() {
        let slot = Arc::new(Mutex::new(vec![(1u32, "a.png".to_string())]));
        let _first = take_pending_lazy_image_reqs(&slot);
        assert!(take_pending_lazy_image_reqs(&slot).is_empty());
    }
}

#[cfg(test)]
mod bug935_s85_adaptive_m4_routing_tests {
    use super::{m4_busy_blocks_tick, m4_full_tick_off_thread, m4_tick_verdict, m4_wide_restyle_off_thread, M4_BACKOFF_MAX_TICKS, M4_BACKOFF_TICKS, M4_TICK_BUDGET_MS};

    #[test]
    fn tick_within_budget_clears_backoff_and_penalty() {
        assert_eq!(m4_tick_verdict(M4_TICK_BUDGET_MS, 64), (0, 0));
        assert_eq!(m4_tick_verdict(38.0, 0), (0, 0));
    }

    #[test]
    fn first_overrun_backs_off_the_base_ticks_and_arms_a_longer_next_one() {
        assert_eq!(m4_tick_verdict(M4_TICK_BUDGET_MS + 0.1, 0), (M4_BACKOFF_TICKS, M4_BACKOFF_TICKS * 2));
    }

    #[test]
    fn repeated_overruns_double_the_backoff_up_to_the_cap() {
        let mut penalty = 0;
        let mut seen = Vec::new();
        for _ in 0..8 {
            let (ticks, next) = m4_tick_verdict(1500.0, penalty);
            seen.push(ticks);
            penalty = next;
        }
        assert_eq!(seen, [8, 16, 32, 64, 128, 128, 128, 128]);
        assert!(seen.iter().all(|&t| t <= M4_BACKOFF_MAX_TICKS));
    }

    #[test]
    fn a_cheap_tick_after_overruns_resets_the_ladder() {
        let (_, penalty) = m4_tick_verdict(900.0, 0);
        let (_, penalty) = m4_tick_verdict(900.0, penalty);
        let (ticks, penalty) = m4_tick_verdict(40.0, penalty);
        assert_eq!((ticks, penalty), (0, 0));
        assert_eq!(m4_tick_verdict(900.0, penalty).0, M4_BACKOFF_TICKS);
    }

    #[test]
    fn predicted_full_tick_goes_off_thread_until_a_cheap_full_pass_is_measured() {
        assert!(m4_full_tick_off_thread(None), "неизвестная цена — не блокируем UI");
        assert!(m4_full_tick_off_thread(Some(970.0)), "ria.ru: полный проход дороже бюджета");
        assert!(m4_full_tick_off_thread(Some(M4_TICK_BUDGET_MS + 0.1)));
        assert!(!m4_full_tick_off_thread(Some(M4_TICK_BUDGET_MS)), "в бюджете — on-thread");
        assert!(!m4_full_tick_off_thread(Some(12.0)));
    }

    #[test]
    fn a_task_that_just_started_does_not_defer_the_tick() {
        use std::time::Duration;
        assert!(!m4_busy_blocks_tick(Duration::from_micros(200)), "scroll-progress из redraw");
        assert!(m4_busy_blocks_tick(Duration::from_millis(1)));
        assert!(m4_busy_blocks_tick(Duration::from_millis(3677)), "JS-ход rAF");
    }

    #[test]
    fn wide_restyle_goes_off_thread_by_share_of_the_last_full_cost() {
        assert!(m4_wide_restyle_off_thread(Some(600.0), 2151, 1860), "корень шире страницы — как полный проход");
        assert!(m4_wide_restyle_off_thread(Some(600.0), 400, 1860), "600 мс × 21% = 129 мс > бюджета");
        assert!(!m4_wide_restyle_off_thread(Some(600.0), 200, 1860), "600 мс × 11% = 65 мс");
        assert!(m4_wide_restyle_off_thread(Some(180.0), 1860, 1860), "полный проход 180 мс не влезает");
        assert!(!m4_wide_restyle_off_thread(Some(60.0), 1860, 1860), "страница целиком дешевле бюджета");
        assert!(!m4_wide_restyle_off_thread(None, 5000, 10), "цены нет — on-thread, как раньше");
        assert!(!m4_wide_restyle_off_thread(Some(600.0), 0, 0));
    }
}
