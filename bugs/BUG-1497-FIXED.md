# BUG-1497 — Условия `@container`: диапазонный синтаксис, `not`, запятая, `orientation`/`aspect-ratio`, логические оси, `calc()`/`var()`/`vw`/`rem`, `(width)` и регистр имён — все ложны

**Статус:** FIXED 2026-12-02 (P6)
**Заведён:** 2026-10-08 (P2, WPT-RUN-14 срез 22, `css/css-view-transitions` + `css-conditional` + `css-variables` + `css-properties-values-api` + `css-mixins`)
**Область:** layout/css-parser (`crates/engine/layout/src/style/container.rs:185` `evaluate_container_condition` — разбор условия размера)

## Симптом

`evaluate_container_condition` понимает `(min-width|max-width|width|min-height|max-height|height: <px|em>)` и `and`/`or`; остальное «неизвестная фича → false». Не работают: `not (min-width:300px)`; список через запятую; диапазонный синтаксис `(width >= 100px)`, `(100px < width < 300px)`, `(200px >= width)`; `orientation`, `aspect-ratio`, `min-aspect-ratio`; логические `inline-size`/`block-size`/`min-inline-size`/`min-block-size`; значения с `calc()`, `var()`, `vw`, `rem`; булева форма `(width)`/`(height)`; имя признака в верхнем регистре `(MIN-WIDTH:100px)`; вложенное `not ((a) or (b))`.

## Проба

Проба (`--mcp`, `.c{container-type:size;width:200px;height:100px}`, «применяется» = `green`):

| запрос | у нас | ожидается |
|---|---|---|
| `(min-width:100px)`, `(min-width:100px) and (min-height:50px)`, `(min-width:300px) or (min-height:50px)`, `(min-width:10em)`, `( min-width : 100px )` | применяется | применяется |
| `not (min-width:300px)` | **нет** | применяется |
| `(min-width:300px), (min-height:50px)` | **нет** | применяется |
| `(width >= 100px)`, `(width > 100px)`, `(width <= 200px)`, `(width = 200px)`, `(200px >= width)`, `(100px < width < 300px)` | **нет** | применяется |
| `(orientation:landscape)`, `(aspect-ratio:2/1)`, `(min-aspect-ratio:1/1)`, `(aspect-ratio >= 1)` | **нет** | применяется |
| `(inline-size >= 100px)`, `(block-size >= 50px)`, `(min-inline-size:100px)`, `(min-block-size:50px)` | **нет** | применяется |
| `(min-width:calc(100px + 50px))`, `(min-width:50vw)`, `(min-width:10rem)`, `(min-width:var(--w))` | **нет** | применяется |
| `(width)`, `(height)`, `(MIN-WIDTH:100px)` | **нет** | применяется |
| `not ((min-width:300px) or (min-height:500px))` | **нет** | применяется |
| `(orientation:portrait)`, `foo(bar)` | нет | нет |

## Как найдено

WPT-RUN-14 срез 22: `container-queries/{size-feature-evaluation,query-evaluation,aspect-ratio-feature-evaluation,calc-evaluation,viewport-units,var-evaluation,font-relative-*,comma-separated-*,multiple-conditions-001,size-query-with-var,query-content-box,percentage-padding-orthogonal}` — 51 id (36 OK с падениями, 15 reftest `thick`); сабтесты `size-feature-evaluation` 28 из 56, `query-evaluation` 13 из 38.

## Что делать

Разбор условия по Conditional 5 §size-container-features: `<mf-range>`, `not`/`and`/`or`, список через запятую (OR), логические оси по `writing-mode` контейнера, `calc()`/`var()`/относительные единицы, регистронезависимые имена.

## Как проверить

Таблица выше; `css/css-conditional/container-queries/size-feature-evaluation.html`, `query-evaluation.html`.

2026-10-21 (CQ-SCROLL-STATE): range-синтаксис `(100px < width <= 300px)`, булев `(inline-size)`, `inline-size`/`block-size`-варианты, блоковая ось `inline-size`-контейнера — unknown; `aspect-ratio`/`orientation` по-прежнему не считаются.

## Исправление

- `style/container.rs`: `container_leaf` разбирает все формы size-признаков Conditional 5 — `min-`/`max-`/точная форма `width`/`height`/`inline-size`/`block-size`, `aspect-ratio` (`<ratio>` `a/b` или одно число, width/height контейнера) и `orientation` (`portrait` при height ≥ width); range-синтаксис `(width >= 100px)`, `(200px >= width)`, `(100px < width < 300px)` и `aspect-ratio`-аналоги; булевы `(width)`/`(aspect-ratio)`/`(orientation)`; имена регистронезависимы. Невалидное значение или неизвестный признак — «unknown» (трёхзначная логика, `not unknown` тоже unknown).
- Логические оси: `inline-size`/`block-size` резолвятся через `writing-mode` контейнера — новые поля `ContainerContext::writing_mode` и `root_font_size` (заполняются в `box_context`/`boxless_context`).
- Значения: `calc()`/`min()`/`max()`/`clamp()` через `parse_length`, `var()` — подстановка по custom properties самого query-контейнера (csswg#8088), `em`/font-relative — по `font-size` контейнера, viewport-единицы — по его `viewport`, `rem` — по `root_font_size` документа (`rewrite_rem_units` сворачивает `<number>rem` в px, т.к. `Length::Rem` прибит к дефолтным 16px); `%` базы не имеет и невалиден.
- Тесты: `bug_1497_size_condition_forms` (вся таблица пробы), `bug_1497_var_value_comes_from_query_container`, `bug_1497_logical_axes_follow_writing_mode` в `tests/scroll_state_queries.rs`.
- Остаток: `container-type: inline-size` в вертикальном `writing-mode` по-прежнему отдаёт только физическую ширину — `inline-size` там unknown (то же приближение, что у `resolved_geometry`); `ic`/`lh`-семейство идёт через общие fallback'и `Length`.
