# Handoff: ускорение загрузки сайтов в Lumen (временный документ)

> Временный файл для переноса задачи на другую машину/сессию. Можно удалить после закрытия эпика.
> Дата: 2026-11-23. Ветка: `main`, remote `github.com:LearnJava/lumen-browser.git`.

## Обновление: текущая сессия (после влития BUG-1837/okko.tv)

Ниже — старые числа; актуальное состояние:

**Запушено в этой сессии (habr, measured):**

- `8a52ce69d` — JS-профилирование (`js.job/run/compile/call/ptask/module_*` скоупы).
- `0be522a7d` — cq sweep change-detection (relayout только при реальных изменениях).
- `74cecf135` — pseudo-store не перезаписывает snapshot-hit.
- `a80a13fa7` — spine при quote/counter: walk ~5000→~700 узлов/flush.
- `0bedd01d9`,`61a64a965` — census pre_match hit/miss.
- `1016888a0` — pre_match full-table (subset промахивался по покрытию).
- `ed9f1e2cc` — drain `pseudo_records` вместо клона (522→81ms).
- `75201e632` — общий пустой `Arc` для ~90% pseudo-записей.
- `4c85f605b` — фиксация отказа от size-порога subset (замерено: хуже).
- `79eb6a516` — **QS-кэш**: querySelector/getElementById по эпохе DomTouched; `_lumen_query_selector` 2986→309ms native-time.
- `766bd62c0` — PseudoCache IdMap (u32-ключи, IdHasher).
- **`1b5c56734` — ключевой фикс**: `pre_match_needed` в `counters.rs` (~1647) — экспансия `needed` останавливалась на узлах spine, боковые поддеревья forced-рекомпутов не достигались → 99% `miss_norules`. Отдельный `expanded` set; теперь **100% pre_match hits на всех flush'ах**, subset-таблица. `pre_match` ~1.44→0.96s, `precompute_counters` ~5.5→~4.3s.
- Влит чужой BUG-1837 (okko.tv): общий CascadeIndex для media/supports, точный диф листа, псевдо-селекторы в инкрементальном пути — на habr нейтрально, на okko load 9.2→5.0s.
- **`d84bf2f9e`** — `_css_tr_prune` O(1): индекс `_css_tr_nids` (nid→число переходов)
  вместо `for…in`-скана всей `_css_tr_by_key` на каждый `getComputedStyle`.
- **`088a2123f`** — `_css_an_update_all` гейт по `_lumen_style_epoch`: раньше
  `document.getAnimations()` делал `querySelectorAll('*')` + ~1-9 computed-чтений
  на КАЖДЫЙ элемент (~700мс habr) на каждый вызов. Живой замер (motion_probe3):
  anUpdateAll=691мс, trSyncAll=89мс/epoch, getAnim 0.8-3.4с → теперь ~0 в стабильном epoch.
- **BUG-1573 FIXED** (`a527742c8`,`058082133`,`a0666c356`,`8d289d643`): scroll offsets
  терялись на всех relayout-путях (keep_scroll был загейтован на scroll-state()
  queries; incremental/engine-job/streaming пути не восстанавливали вообще) +
  scroll_states ключевались по `NodeId::index()` вместо `raw()` (slot reuse).
  Скролл больше не сбрасывается при style/DOM-мутациях и «во время загрузки».

**Актуальная карта bottleneck (habr, LUMEN_PROFILE_TREE=1, валидный прогон):**

```
js.run              ~25s   ≈ js.job — V8 + ВСЕ native-колбэки (DOM, таймеры)
maybe_flush         ~14s   ~93 реальных flush'а за загрузку, все по flush_stale
  precompute         ~4.3s = cascade_walk ~3.0 + pre_match ~0.96 + pseudo_store ~0.7-0.9
  post_layout        ~2.6s → cq.relayout ~2.2s (реальные промахи layout-cache)
  build_box          ~2.0s
  collectors         ~2.8s = computed_styles ~1.6 + pseudo_styles ~0.8 (уже scope-pruned)
wall-clock (без профайлера, scripts/perf/wall_site.py): interactive ~10-16s
```

**Native-time (LUMEN_NATIVE_CALL_STATS=1):** style/rect-энтри — это стоимость flush'ов,
приписанная вызывающим нэйтивам (не отдельный резерв). Аномалии `_lumen_get_html_element`
(~600-900мкс/вызов) и `_lumen_get_attr` — lock-wait на `Mutex<Document>` против
engine-thread, не работа самого нэйтива.

**Фронт JS↔DOM boundary (вторая сессия, запушено):**

- `bd6dbb5f8` PERF-NAV-O1 — O(1)-нэйтивы дерева: `_lumen_get_siblings_of`,
  `_lumen_get_first/last_child`, `_lumen_get_element_children`,
  `_lumen_get_element_siblings_of`, `_lumen_get_parent_element`.
  Было: `nextSibling` = get_parent + get_children(весь массив) + indexOf;
  `children.length` = 1+3k переходов на k детей (is_element на каждого).
- `e07ebd99e` PERF-NAV-O2 — `_lumen_get_node_type` (nodeType за 1 переход вместо
  цепочки is_text/is_cdata/is_comment/is_pi), `_lumen_is_connected` (весь подъём
  + shadow-мост в Rust), `_lumen_event_ancestor_path` (путь события целиком),
  `_lumen_contains_nid`, `_lumen_closest`, `_lumen_ancestor_chain`
  (compareDocumentPosition), `_lumen_root_node_nid` (getRootNode),
  TreeWalker/NodeIterator на новых нэйтивах.
- `ba112f321` — MutationObserver subtree-проверка: `_lumen_ancestor_chain`
  один раз на запись вместо get_parent-обхода на каждое наблюдение.
- `eb19d45e9` PERF-NAV-O3 — итерация DOMTokenList (forEach/values/entries/keys):
  1 чтение class-атрибута на шаг вместо 2; живость сохранена.

**Карта native-time после boundary-работы (habr):**
`_lumen_get_parent` ×~187k (остаток — одиночные parentNode-чтения, пол),
`_lumen_get_computed_style` ×~101k, `_lumen_query_selector` ×25k (кэш уже есть),
`_lumen_get_node_type` ×15k, `_lumen_get_scroll_state` ×21k — все «тяжёлые»
времена это maybe_flush/lock-wait, не crossings. Остаток резать:
typed-trampoline — **замерено `.tmp/trampoline_bench.py`, резерв
переоценён**: scalar-native (`u32→u32`, `u32→Option<u32>`,
`u32→bool`) = **~0.40мкс/вызов**, string-native
(`u32,String→String`, `_lumen_computed_property`) = **~1.20мкс**.
500k crossings ≈ 0.2s, не 0.5-1s — основная стоимость на стороне V8
(FunctionCallback→extern "C"→PinScope), Rust-сторона ~0.1мкс.
Сделано: args-buffer trampoline'а переведён на stack array ≤8
(v8_compat.rs, аллокация Vec на вызов убрана). Дальнейший выигрыш —
только меньшее ЧИСЛО crossings (батчинг/кэширование на JS-стороне),
не быстрее trampoline. Самый дорогой нэйтив — string→string
(`_lumen_get_computed_style` ~101k вызовов на habr): кандидаты —
мемоизация (nid,prop) по style_epoch с invalidation-проблемой
same-tick flush, либо prop→id интернирование.
`_wa_motion_tr_sync` sweep — ~28мс/epoch на habr (44 nid × ~284 prop =
~12k crossings; замерено `.tmp/motion_probe5.py`),
`_css_an_update_all` — **закрыто** (см. ниже): первый вызов после
style-change ~17.8мс на habr (было ~0.6-1с), повторный 0.1мс;
аудит `_lumen_get_parent`-циклов в shim (79 сайтов, горячие не идентифицированы).

**Методика JS-стороны:** shim-глобалы (`_wa_motion_by_nid`, `_css_an_by_key`,
`_wa_animations`, `_wa_gap_tr`) видны из MCP `eval` как bare identifiers
(`window.*` — НЕТ). Пробники `.tmp/motion_probe*.py` (LiveBrowser +
eval-замеры performance.now). `document.getAnimations()` на habr был
≈0.3-3.4с/вызов до гейта — если сайт поллит его в rAF/interval, это был
главный скрытый налог js.run.

**`_css_an_update_all` — РЕАЛИЗОВАНО (candidate-list вместо DOM-скана):**

Было: `querySelectorAll('*')` (~2-10k) × `_css_an_update(nid,null)` +
`_wa_pseudo_targets` (всегда `['::marker','::before','::after']`) × 3
pseudo-апдейта; для pseudo без бокса `_lumen_get_computed_style_pseudo` →
`generated_pseudo_style` = полный `compute_pseudo_element_style` каскад —
доминант (~0.6-1с на первом вызове после style-change на habr).

Сделано (4 точки, как в дизайне ниже, с двумя отличиями):

1. `counters.rs`: `PseudoCache.by_node`/снапшот ключи переведены
   `node.index()` → `node.raw() as usize` — ключи теперь в JS-пространстве
   `__nid__` (и заодно закрыта stale-запись при переиспользовании слота
   арены: index-ключ мог отдать pseudo-стиль мёртвого узла его
   наследнику слота до `drop_node`). `PseudoCache::animation_pseudo_
   candidates()` — `(raw nid, "::name")` по `styles` Some(arc) с
   `animation_names` non-empty, whitelist {before,after,marker,
   first-line,first-letter}; boxless `content:''` покрыт, т.к. box build
   считает pseudo-стиль ДО решения «бокса нет» (build.rs:1627,
   inline_build.rs:1288). `CascadeStyles::animation_candidates()` →
   `AnimationCandidates = Vec<(u32, Option<String>)>`: main — `iter()`
   фильтр `animation_names` non-empty → `(id.raw(), None)`.
   **Отличие от дизайна**: match-записи НЕ эмитятся — только вычисленные
   стили; псевдо, чей стиль ни разу не считался (display:none/cv-пропуск
   поддерева), не кандидат → `document.getAnimations()` его не увидит до
   первого `el.getAnimations()` (спека: без бокса анимации и не должны
   бегать — расхождение только в edge-case, задокументировано).
2. `style_flush.rs`: `animation_candidates: Arc<Mutex<AnimationCandidates>>`
   в FlushHandles, публикуется безусловно в maybe_flush после
   anchor_scrollers (~L976) — сбор = одно поле-проверка на styled-узел,
   флаг `_needed` не нужен (дешевле DOM-скана на порядки).
3. `platform.rs`: `reg! "_lumen_animation_candidates"` → maybe_flush +
   `serde_json` `[[nid,pseudo|null],…]`.
4. Shim `_css_an_update_all`: `JSON.parse(_lumen_animation_candidates())`
   → `_css_an_update(nid, pseudo)`; native отсутствует/битый JSON → старый
   `querySelectorAll('*')` скан (fallback для worker/тест-харнессов).
   Циклы `_css_an_by_key` (drops) и vtOwners — без изменений.

Keyspace-ловушка решена: кандидаты эмитятся в `raw()`-пространстве =
пространство `__nid__` — в точности то, что скармливал старый скан
(`els[n].__nid__`); для gen>0 слотов поведение идентично прежнему
(`cs.get(&raw)` промахивается по index-ключам и сегодня — латентно,
паритет сохранён, не регрессия). Тест:
`document_get_animations_lists_css_animations_and_pseudo_ones`
(v8_window_anim_compress.rs) — реальные node-листы + @keyframes,
проверяет и element, и `::before`, и отсутствие `::after`.

Остаток: typed-trampoline (~0.5-1s js.run). `_wa_motion_tr_sync`
свип — **bulk-вариант ОТКАЧЁН после живого замера**: `_lumen_computed_
properties` (`b1ddd316b5`) дал 70.8мс против 28.4мс поштучных чтений
на том же 11928-prop sweep — JSON round-trip ~284 пар/nid (~55мс
parse+serialize) дороже 12k crossings × ~2.4мкс (~13мс fetch). Вывод:
per-property crossing уже дёшев, JSON — нет; резать можно только
ЧИСЛО чтений (фильтр по transition-property coverage — рискованно,
shorthand/logical/color-follower семантика) или diff в Rust
(prev-snapshot хранится только для transition_stale-узлов).

**Найдено, не сделано (аудит «лишней работы»):**

- **`CQ_UNITS_SEEN` — process-global monotone флаг** (`style/env.rs:55`):
  `note_cq_unit()` ставится при парсинге любого `cq*`-юнита (включая inline
  `style="…cqw"`) и НИКОГДА не сбрасывается. `apply_container_styles`
  (`box_tree/container_anchor.rs:94`) имеет fast-path
  `container_rules.is_empty() && !cq_units_seen()` — после первого же
  cq-юнита на ЛЮБОЙ странице процесса он мёртв для всех последующих
  страниц и всех flush'ей. На habr `cq.inner` 1.9s + `cq.relayout` 1.7s —
  возможно, платим за проход без единого cq-юнита в документе.
  **Правильный фикс**: per-document флаг — `Arc<AtomicBool>` в
  `StyleEnvSnapshot` (env.rs:352, capture/install уже фан-аутится на
  воркеров pre_match/build), `note_cq_unit` пишет и в thread_local
  «текущий снапшот», после каскада флаг складывается в `CounterMap`;
  `apply_container_styles` читает `counters.cq_units()` вместо глобала.
  Глобал оставить для мест без документа (тесты). Риск: compute_style
  может быть параллельным — проверить, что все парсеры длины покрыты
  снапшотом, иначе fast-path даст неверный layout.
- **`apply_anchor_positions`** (`container_anchor.rs:343`): на каждый
  flush `InlineAnchors::from_cascade(doc, counters.styles())` +
  `collect_anchors_inline(root)` — два whole-tree/cascade обхода ДО
  early-return по `registry.is_empty()`. На страницах без anchor
  positioning — чистый налог ×~90 flush'ей. Дешёвый фикс: флаг
  «в каскаде встречался anchor-positioned» по аналогии с cq.
- `apply_first_line_pseudo_styles`/`split_first_line_boxes` — проверить
  early-exit при отсутствии `::first-line` в sheet (в профиле не видно,
  вероятно уже дёшево).

**Остаток до Chrome (~2-3s):**

1. **Forced-рекомпуты ~2400/flush** — habr мутирует `html`/`head` (инжект скриптов, атрибуты)
   → deep roots → `child_force` пересчитывает всё поддерево, `forced_same ≈ 96%`.
   Ранний выход уже доказанно небезопасен (14 тестов). Путь — расширение
   invalidation-индекса (`style/invalidation.rs`, MatchRestriction) на deep-roots,
   уровень BUG-935-срезов.
2. `compute_style` остаток ~1.8s: cs_apply/cs_init на forced-идентичных узлах
   (~10-25мкс/узел — честная стоимость ComputedStyle).
3. `cq.relayout` ~2.2s — per-child lay_out в size-контейнерах; partial-skip чистых
   детей требует translate + pixel-гейта (graphic_tests).
4. `collect_computed_styles` ~1.6s — уже scope-pruned, StyleMap ленивый
   (сериализация только при чтении JS) — остаток это `apply_used_geometry` + HashMap.
5. Число flush'ей (~93/загрузку) — coalescing между layout-чтениями JS ограничен
   семантикой синхронного layout.

**Инструменты сессии:** `scripts/perf/wall_site.py` (wall-clock), `prof_site.py`,
`agg_prof.py`, `site_ab.py`. Флаги: `LUMEN_PROFILE_TREE`, `LUMEN_PROFILE_DETAIL`,
`LUMEN_NATIVE_CALL_STATS=1`, `LUMEN_V8_FLAGS` (BUG-1826), `LUMEN_V8_PROFILE` (V8 --prof → v8.log),
`LUMEN_DUMP_RECOMPUTE=1`, `LUMEN_DUMP_BARE_RECOMPUTE`, `EXTRA_ENV` в perf_audit.py.


## Цель пользователя (дословно)

- «Составь себе план и реализуй укорение сайтов, минимум скорость как у chrome, а лучше быстрее».
- «делай все варианты, пока не получится. Ничего не спрашивай, только когда будет положительный результат — сообщи».
- «Должно же всё идти параллельно и не блокировать друг друга» — UI не должен виснуть.
- «Не запускай много копий браузера — по одной, с логированием».
- `.ru`-домены могут не работать через прокси Hiddify (`127.0.0.1:12334`) — тогда иностранные домены или ru без прокси.
- «Делай всё одним раундом, без промежуточных отчётов» — работать до измеренного результата.

## Что уже сделано и запушено (main, ~20 перф-коммитов)

Ключевые вехи (все в `origin/main`):

- **Pseudo match-record pipeline** (7 коммитов, `655bde5f`…`7f3d87f8`): параллельный pre-match псевдо-элементов, `Arc<[PseudoMatch]>`, reuse между проходами, rayon-safe кэш, пустые записи для exempt, fallback для functional UA-деклараций. Итог на habr: sequential `ps_match` ~105000 → **0**, `pseudo_style` ~1.6с → ~0.15с.
- **MatchedScan** (`e26b52c4`,`57f04bca`): битовая карта `matched` гейтит ~9 pre-pass'ов каскада.
- **PERF-SHADOW-HOST, PERF-SHARE-PROBE, PERF-INLINE-CACHE, PERF-DECL-FLAGS** — аллокации/сканы в каскаде.
- **PERF-APPLY-ALLOC серия**: align/box-sizing/text-decoration/border-radius/margin/padding/inset парсеры без per-call аллокаций; `parse_length_q` thread-local кэш `(value,quirks)`; `Quotes::Pairs` и `Content::Items` → `Arc` (наследуемый clone = refcount).
- Ранее: PERF-WIDE-TICK (широкие мутации off-thread), PERF-LATE-CSS, PERF-CQ-SKIP, PERF-QS-FIRST.

Подробная карта — `docs/how-it-works/subsystems/layout.md` §«осты» (там же дизайн-ограничения каскада, инвариант pre_match/parallel pass на строке ~240 и план declaration-cache ~317).

## Измеренная база (habr.com/ru/, живое окно, `--maximized`, `LUMEN_NO_ADBLOCK=1`)

- TTFB ~0.5–1.2с — сеть не проблема. ~250 ресурсов, ~127 JS-бандлов + ~58 css/font с assets.habr.com + картинки habrastorage + рекламный хвост.
- `readyState=interactive` ~37–73с; engine thread busy-окно ~85–240+с; `complete` ~160с (лучший прогон). Под `LUMEN_PROFILE_TREE=1` — ещё медленнее (1M строк лога).
- Eval через MCP (`eval` tool) возвращает `JS context not available: page is still loading`, затем `engine thread busy` — само по себе симптом: engine thread (V8+DOM+style flush) — узкое место.

### Профиль-скоупы (агрегат за частичный прогон с инструментированием)

| scope | ms |
|---|---|
| compute_style | 8214 (внутри: pre_match 4708, cs_match 2525, cs_init 1744, cs_apply 1324, cs_ua_hints 975, cs_post 742, cascade_walk 722) |
| precompute_counters | 1620 |
| pseudo_style | 1523 |
| layout_measured_hyp | 1462 |
| mtws/lo_wrap/lw_word (text) | ~1100 |
| layout_mutation_incremental_restyle | 608 |

### Apply-census (`LUMEN_APPLY_CENSUS=1`, топ ns/call)

`transition` 2.83 (166мс суммарно — №1), `border-radius` 3.08, `text-decoration` 2.9, `color` 1.73, `content` 1.66, `quotes` 1.23, `width` 1.44 (после length-кэша; было ~3.7).

## Таблица приоритетов (по измеренной отдаче)

1. **JS-исполнение на engine thread** — доминанта busy-окна, до сих пор не измерена напрямую. Только что добавлена инструментация: скоупы `js.run` (classic scripts, `eval.rs`) и `js.module_eval` (`v8_esm.rs`) — **незакоммичено, в рабочем дереве**. После билда прогнать habr-профиль и посмотреть долю js.* против layout-скоупов.
2. **`pre_match` 4.7с** — параллельный pre-match стал сам по себе дорогим; проверить, не дублирует ли он работу cs_match, и стоимость StyleEnvSnapshot::install на воркерах.
3. **`transition` apply** — 5 Vec-клонов в ComputedStyle; план: поля `transition_*` → `Arc<Vec<T>>` (~145 сайтов, read через deref, писать через `Arc::make_mut`; ~15 тестовых assert_eq поправить `.as_ref()`).
4. **`precompute_counters` 1.6с / `pseudo_style` 1.5с / `layout_measured` 1.5с** — counter/quote walk, first-computation misses.
5. `border-radius` 3.08мкс — 8×parse_radius_length на декларацию (length уже кэширован — remaining = 8 вызовов + slash-split).
6. Maybe_flush JS-side ~1.3–2.3с — `style_flush.rs` коллекторы (уже частично scoped; first-collect fallback обязателен).

## Как продолжить (команды)

```bash
cd C:\kostja\Rust_Projects\Lumen_browser   # или аналог на новой машине
git pull -q origin main
# сборка с профилем (нужен LIBCLANG_PATH для boring-sys):
# LIBCLANG_PATH — каталог с libclang.dll; на этой машине
# "C:\Program Files\LLVM\bin" (v8/third_party/rust-toolchain в крейте
# может отсутствовать — тогда LLVM).
  cargo build --profile dev-release -p lumen-shell
# живой профиль одного сайта (одно окно, логи в .tmp/prof-run — gitignored):
python scripts/perf/prof_site.py "https://habr.com/ru/" 90     # python = pythoncore-3.14-64
# агрегация scope-ов:
python scripts/perf/agg_prof.py .tmp/prof-run/live.stderr.prof.0.log
# apply-census: LUMEN_APPLY_CENSUS=1 в env перед prof_site.py
```

- Eval-коллектор resource-timing: `scripts/perf/probe_collect.py` + `scripts/perf/habr_collect.js` (JS собирает navigation/resource/paint/longtask entries; парсит `r["result"]` → двойной json.loads).
- Важно: у eval-ошибок `engine thread busy` — не баг скрипта, а symptom busy-окна; просто ретраить.
- После КАЖДОГО изменения: `cargo test -p lumen-layout --lib -- <фильтр>` + `cargo clippy -p lumen-layout --all-targets -- -D warnings`, коммит explicit paths, push в main. Пиксельные изменения → `python graphic_tests/run.py --continue-on-fail` + golden в том же коммите.
- Числа проверять по логам/тестам, не по памяти; measured vs inferred разделять.

## Что сказать новой сессии (промпт для продолжения)

> Продолжи эпик ускорения Lumen Browser. Прочитай `docs/state/HANDOFF-PERF.md` (этот файл) и `docs/how-it-works/subsystems/layout.md`. Задача: довести загрузку реальных сайтов до скорости Chrome или быстрее, работая по таблице приоритетов из handoff — начни с пункта 1 (JS-исполнение: только что добавлены скоупы `js.run`/`js.module_eval`, их надо проверить в живом профиле habr и затем оптимизировать найденный bottleneck). Не останавливайся на промежуточных отчётах — работай до измеренного положительного результата, регулярно перемеряя habr. Один браузер за раз, `--maximized`, `LUMEN_NO_ADBLOCK=1`. Коммить и пушь в main после каждого проверенного шага.

## Известные ловушки

- `cargo build` требует `LIBCLANG_PATH` (boring-sys) — путь выше.
- Пакет shell называется `lumen-shell`, бинарь `target/dev-release/lumen.exe`.
- `.tmp/prof-run` логи большие (сотни МБ) — чистить периодически.
- Осиротевшие `lumen.exe` копятся при падении скриптов — `tasklist | grep lumen`, убивать старые PID.
- `LUMEN_PROFILE_TREE=1` сам по себе сильно замедляет страницу — для wall-clock замеров не использовать, только для CPU-разложения.
- Каскадные инварианты (var/attr/env, shorthand, revert, css-wide) — нельзя дедуплицировать apply без typed values; детали в `docs/how-it-works/subsystems/layout.md`.
