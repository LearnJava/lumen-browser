# PERF-JS-ATTRIBUTION — куда уходит время внутри длинного тика (P3, M)

**Роль.** P3, разбор производительности JS/движка. Это замер, а не фикс.
**Зачем.** Корпус C 2026-12-07: busy 35 %, из них 144 из 175 — один тик `about_to_wait.rs:352`
(`tick_timers` + пампы); ≥ 20 с у 101 сайта, максимум 587 с. Chrome на тех же страницах тратит
1,2–1,4 с главного потока (ebay, 2026-11-12) — разрыв ~70×. BUG-1800/935 закрыты без доминанты
≥ 40 %, поэтому правки упирались в широкий класс, а не в точку. Без атрибуции следующая правка
снова будет вслепую.

## Что должно получиться

Для топ-5 сайтов корпуса по возрасту тика (`cloudpayments-ru` 587 с, `e1-ru` 515, `happ-su` 465,
`magnific-com` 465, `nexon-com` 424) — разложение одного длинного тика по статьям, в секундах и долях:
исполнение JS (шем и биндинги), матчинг селекторов, каскад/computed style, layout, paint, шум.
Итог — запись в [`docs/perf/journal.md`](../perf/journal.md) и один из двух выводов:

- одна статья ≥ 40 % — срез для [BUG-1778](https://github.com/LearnJava/lumen-browser/issues/293)
  с файлом и строкой горячего места;
- доминанты нет — класс случаев, и решение владельца: выходить за кандидаты [ADR-036](../decisions/ADR-036-incremental-restyle-invalidation.md)
  или оставить в Phase 3+.

## Метод

Сборка `dev-release` от `main`; маршрут — системный прокси ([`site-routes.md`](../how-to-work/site-routes.md)),
один прогон за раз; проба `eval` — те же 5 с, `PAGE_JS` не менять.

- `LUMEN_JS_STALL_SAMPLE_MS=<N>` — стеки JS; повтор одного стека = вес статьи.
- `LUMEN_PROFILE_TREE=1` — дерево фаз; `LUMEN_PROFILE_DETAIL=1` только для долей внутри стадии
  (абсолютные числа с ним не сравнимы).
- `LUMEN_FRAME_LOG=1` — `[engine] maybe_flush`, `incr stages`, `incr declined`.
- `--trace-nav out.json <url>` на headless-копии того же URL — fetch / parse / layout / paint.
- Внешний сэмплер RAM/CPU (`.tmp/recrawl_resources.py`), чтобы отделить своп и память окна.

## Границы

Код движка не менять, кроме инструментальных однострочников. ADR-037: закрытие — числом из корпуса.
Не добавлять обёртки, меняющие `PAGE_JS`, и пробу прокрутки. Память окна — [BUG-1874](https://github.com/LearnJava/lumen-browser/issues/336),
не смешивать с атрибуцией тика.

## Ссылки

[`journal.md` §2026-12-07](../perf/journal.md) · [`BUGS.md:348`](../state/BUGS.md) (BUG-1778) ·
[`BUGS-FIXED.md`](../state/BUGS-FIXED.md) (BUG-1877 — прибор) · [ADR-036](../decisions/ADR-036-incremental-restyle-invalidation.md).

## Результат (2026-12-08)

Замер снят, доминанты ≥ 40 % нет. Тик топ-5 на своём маршруте — 99,8/32,7/13,1/2,6/0,9 с,
99–100 % тика — одно JS-задание страницы; внутри него принудительный reflow 20–30 % (`maybe_flush`),
матчинг `pre_match` 9–11 %, `cascade_walk` 2–4 %, layout ≤ 0,4 %, paint 0. Класс — длинный
синхронный скрипт загрузки, а не отдельная статья движка; решение владельца — срез «шов: стоимость
DOM-API» или Phase 3+. Таблица, метод и границы — [`journal.md` §2026-12-08](../perf/journal.md);
харнесс — [`scripts/perf/js_tick_attribution.py`](../../scripts/perf/js_tick_attribution.py).
