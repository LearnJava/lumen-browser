# PERF-FLUSH-CUT — что осталось от принудительного пересчёта на чтениях (P3 + движок, L)

**Роль.** P3 (шов и замеры) вместе с владельцем движка стилей; продолжение
[ADR-036](../decisions/ADR-036-incremental-restyle-invalidation.md).

**Зачем.** После срезов PERF-QS-FLUSH и PERF-VT-SEED (2026-12-08) длинные тики
упали, но пересчёт «стиль+вёрстка» на чтениях остался самым крупным
непосредственным расходом задачи:

| сайт | тик | пересчётов | суммарно (вложенно) | на пересчёт |
|---|---|---|---|---|
| magnific-com | 5,6 с | 71 | 12,6 с | ~177 мс |
| e1-ru | 6,0 с | 24 | 2,6 с | ~108 мс |
| repubblica-it | 124–148 с | 501 | 30–33 с | ~60 мс |

Триггеры в стеках: `getBoundingClientRect` и чтение свойств `getComputedStyle`
(плюс `offsetWidth`/`offsetHeight`). Это ровно read-after-mutation из ADR-036:
страница меняет DOM и в том же задании читает размеры или стили.

**Что делать.** Сначала разложить **один** пересчёт на фазы по дереву
`LUMEN_PROFILE_TREE` (`flush.try_incremental`, `layout_mutation_incremental_restyle`,
`incr.layout_mutation`, `pre_match`, `cascade_walk`) и назвать доминанту. Резать
по фактической доминанте, в порядке «цена/риск»:

1. **`pre_match`/`cascade_walk` доминирует** — сузить инвалидатор: чтение
   геометрии не должно перестраивать каскад, если изменились только атрибуты,
   которых нет ни в одном селекторе; и наоборот, смена `style` у листа не должна
   тянуть лейаут, если чтение просит только стиль.
2. **`incr.layout_mutation` доминирует** — не пересчитывать лейаут для чтений,
   которым нужны только вычисленные стили (`getComputedStyle(el).color`), и не
   пересобирать стили для `getBoundingClientRect`, если стиль с прошлого флаша
   не менялся.
3. **1–2 не дали** — инкрементальный restyle по ADR-036 целиком; это отдельная
   дорожка на несколько сессий, не срез.

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси),
`scripts/perf/js_tick_attribution.py` на `magnific-com`, `e1-ru`,
`repubblica-it`; A/B **одним бинарём** через env-флаг (образец —
`LUMEN_NO_QS_STATIC` из PERF-QS-FLUSH): старый путь должен быть доступен без
пересборки, иначе дрейф сети и правки страниц съедят разницу. Микробенч —
`performance.now()` вокруг N чтений в одном `eval` на живом окне, до/после.

**Ловушка BUG-1883.** Во время долгой задачи `native-time` раздут ожиданием:
на repubblica те же вызовы стоят 1–2 мкс в покое и 3–9 мс внутри задачи
([#346](https://github.com/LearnJava/lumen-browser/issues/346)). Поэтому время
пересчёта брать из дерева фаз, а не из разницы `native-time`, и не записывать
в выигрыш то, что объясняется контеншном.

**Приёмка.** Тик `magnific-com` падает, доля `maybe_flush` в `js.job` падает;
`e1-ru` и `repubblica-it` не растут; `getComputedStyle`/`getBoundingClientRect`
отвечают свежими значениями — наборы `computed_style`, `animation`,
`transition`, WPT `css/cssom` и `css/css-view-transitions` без новых
расхождений; `python graphic_tests/dump_golden.py` без новых несовпадений;
`cargo test -p lumen-js --features v8-backend --lib` — только известный
нестабильный набор под параллелизмом.

**Границы.** BUG-1883 (замок документа на время кадра в shell/renderer) — не
этот срез; полный корпус не перегонять, приёмка — тремя названными сайтами,
корпус отдельным недельным прогоном. Шов трогать только там, где чтение можно
не считать «грязным»; сам матчер и API не переписывать.

**Где смотреть.** `crates/js/src/v8_runtime/style_flush.rs` (`maybe_flush`,
`FlushHandles`), `crates/engine/layout/src/incremental.rs`,
`crates/js/src/shim/geometry_shim.js` и `getComputedStyle` в
`web_api_shim_tail*.js`; сырьё замеров — `.tmp/js-attribution/2026-12-08-magnific-flush/`,
`…-repubblica2/`, `…-flush/` (e1).
