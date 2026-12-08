# docs/tasks/ — Подробные инструкции к задачам

Каждый файл — одна задача. Формат предназначен для сессии **Haiku** (малый контекст):  
никаких архитектурных решений, точные файлы/строки, готовый код.

## Схема задач — не здесь

Схема учёта (`docs/state/ROADMAP.md` → `docs/state/STATUS-PN.md` → `docs/tasks/<id>.md`), правила указателей и
**переиндексация после сдвига строк** описаны в одном месте:
[`docs/how-to-work/dev-roles.md`](../how-to-work/dev-roles.md) §«Task tracking schema (invariant)».

Этот файл описывает только формат самого брифа — что положить в `docs/tasks/<id>.md` и когда его
удалить.

> Здесь до 2026-09-03 лежала вторая копия схемы. Она разошлась с оригиналом в самом дорогом месте:
> переиндексацию предписывала делать руками (`NN ≥ L → +K`), не упоминая
> `scripts/remap_status_pointers.py --apply`. Сейчас в STATUS-файлах 183 указателя, из них 145 в
> `docs/state/STATUS-P3.md`, и перенос одной строки в `docs/state/BUGS-FIXED.md` сдвигает всё, что ниже. Копия делала
> ручной работой то, для чего есть одна команда.

---

## Правила

| Правило | Детали |
|---------|--------|
| **Только для нереализованного** | Файл заводится, когда задача `≠ done` в `docs/state/ROADMAP.md`. По готовой задаче файла быть не должно |
| **Один файл = одна задача** | Не смешивать правки разных фич |
| **Размер** | XS < 20 строк кода · S 20–80 · M 80–200 · всё выше — делить |
| **Ссылка в STATUS** | Каждая открытая задача = голая строка-указатель `<источник>:NN` в `docs/state/STATUS-PN.md` (`<источник>` = docs/state/ROADMAP.md / docs/state/BUGS.md / docs/state/CSS-SPECS.md / код `file:line`) |
| **Строка в ROADMAP** | У каждого task-файла должна быть строка-задача в `docs/state/ROADMAP.md` (status ≠ done); нет — добавить |
| **Удалять после мержа** | После влития: удалить файл (или `## Status: MERGED`) + строку из STATUS + ROADMAP status → done |

---

## Шаблон

```markdown
# Задача: <название>

**Developer:** P<N>  
**Ветка:** `p<N>-<kebab-name>`  
**Размер:** XS / S / M  
**Крейты:** `lumen-XXX`

## Контекст
Почему задача существует. 2–3 предложения.

## Пред-запуск
- [ ] Прочитать: `<file>:<range>` (секция "…")
- [ ] Убедиться, что ветка `main` чиста: `git status`

## Шаги

### 1. Создать ветку и worktree
```bash
export PATH="/c/Users/konstantin/.cargo/bin:$PATH"
git worktree add .claude/worktrees/<kebab-name> -b p<N>-<kebab-name>
cd .claude/worktrees/<kebab-name>
```

### 2. Изменить код
Файл: `path/to/file.rs`

Найти (поиск по строке):
```
<exact search string>
```
Заменить на:
```rust
<new code>
```

### 3. Добавить тесты
В файл `path/to/file.rs` (или `tests/`) добавить:
```rust
#[test]
fn <test_name>() {
    // ...
}
```

### 4. Проверить
```bash
cargo clippy -p lumen-XXX --all-targets -- -D warnings
cargo test -p lumen-XXX
```

### 5. Закоммитить и влить
```bash
git add <files>
git commit -m "P<N>: <сообщение>

Co-Authored-By: Claude Haiku 4.5 <noreply@anthropic.com>"

# Влить в main
git checkout main
git merge --no-ff p<N>-<kebab-name> -m "Merge p<N>-<kebab-name>: <описание>"
git branch -d p<N>-<kebab-name>
git add docs/state/STATUS-P<N>.md && git commit -m "P<N>: отметить <task> завершённой"
git push origin main
git worktree remove .claude/worktrees/<kebab-name>
```

## Критерии готовности
- [ ] `cargo clippy` чист
- [ ] Тесты проходят
- [ ] Из docs/state/STATUS-PN.md удалён указатель завершённой задачи (история = git log)
```

---

## Индекс фазовых задач

Декомпозиция `docs/plan/phases.md` (Фазы 3 и 4) в отдельные task-файлы. Каждый
файл — Goal / Current state / Entry points (реальные `file:line`) / Steps / Tests
/ Definition of done. Многие пункты уже частично реализованы — DoD каждого файла
помечает фактический остаток (см. также расхождения плана с кодом ниже).

### Фаза 3 — RP: рендер-паритет реального веба

Группа `RP` (RP-1…RP-4) **завершена** — все четыре задачи `done` в `docs/state/ROADMAP.md`,
брифы удалены после мержа (см. `git log --grep="RP-"`). Остаточные баги рендер-паритета
ведутся через `docs/state/BUGS.md` (зонтик U-6).

### Фаза 3 — v1.0 (Tier 2 Web APIs, движок-замена, безопасность)

| Файл | Задача |
|---|---|
| [ph3-tier2-web-apis.md](ph3-tier2-web-apis.md) | Tier 2 Web APIs — зонтичный индекс |
| [ph3-bfcache.md](ph3-bfcache.md) | Back/forward cache (bfcache) |
| [ph3-extensions.md](ph3-extensions.md) | Extensions (minimal native format) |
| [ph3-permission-download-ui.md](ph3-permission-download-ui.md) | Permission prompt UI + Download UI |
| [ph3-tls-security-hardening.md](ph3-tls-security-hardening.md) | TLS/security hardening (OCSP+CT+cert UI, Negotiate/NTLM+mTLS) |
| [ph3-gpu-process-sandbox.md](ph3-gpu-process-sandbox.md) | GPU process / sandbox |
| [ph3-gc-js-dom.md](ph3-gc-js-dom.md) | GC integration JS ↔ DOM (cross-boundary cycles) |
| [ph3-v8-migration.md](ph3-v8-migration.md) | Migrate JS engine to V8 (rusty_v8) |
| [p1-monolith-split-queue.md](p1-monolith-split-queue.md) | Очередь SPLIT — разрезание монолитных файлов >2000 строк (батчи по сессии, P1) |
| [ph3-cdp-shim.md](ph3-cdp-shim.md) | lumen-cdp-shim (Chrome DevTools Protocol subset) |

Брифы по остальным пунктам удалены (задачи закрыты либо сняты при пересмотре плана; история — в
git): Service Workers, WebSockets/SSE/Fetch, Web Animations, Navigation/History API, contenteditable
+ Selection, print, color management, WOFF2, ElementInternals `:state()`.

### Фаза 3 — декомпозированный backlog (заведён 2026-07-05, все на P1)

Оставшиеся конкретные задачи фазы 3 (кроме зонтичной RP и gated CDP). Каждый бриф
сверен с кодом 2026-07-05 — пометки PARTIAL в ROADMAP местами протухли, актуальный
остаток — в разделе `Current state` каждого файла.

| Файл | Задача | Остаток (оценка) |
|---|---|---|
| [ph3-subgrid.md](ph3-subgrid.md) | CSS Subgrid | ~0% (верификация + графтест) |
| [ph3-text-wrap.md](ph3-text-wrap.md) | text-wrap: balance/pretty | ~0% (верификация + графтест) |
| [ph3-scope.md](ph3-scope.md) | CSS @scope | ~15% (scope proximity в каскаде) |
| [ph3-content-visibility.md](ph3-content-visibility.md) | content-visibility + contain-intrinsic-size | ~15% (above-viewport skip) |
| [ph3-fragmentation.md](ph3-fragmentation.md) | break-inside / widows / orphans | ~45% (весь break-inside) |
| [ph3-initial-letter.md](ph3-initial-letter.md) | initial-letter (буквица) | ~40% (cap-height/raised/RTL) |
| [ph3-structured-clone.md](ph3-structured-clone.md) | structuredClone + Transferable | ~70% (циклы, typed arrays, transfer) |
| [ph3-webtransport.md](ph3-webtransport.md) | WebTransport | ~95% (заблокирован живым QUIC IO / P3-h3) |
| [ph3-early-hints.md](ph3-early-hints.md) | Priority Hints + 103 Early Hints | ~80% (1xx в read_head + fetchpriority) |
| [ph3-push-api.md](ph3-push-api.md) | Push API | ~75% (persist + реальная доставка WebPush) |
| [ph3-webgl2.md](ph3-webgl2.md) | WebGL2 подмножество | ~65% (webgl2-контекст + present framebuffer) |
| [ph3-avif.md](ph3-avif.md) | AVIF / JPEG XL | ~60% (дефолт-декод AVIF + jxl-oxide) |
| [ph3-view-transitions-mpa.md](ph3-view-transitions-mpa.md) | View Transitions для MPA | ~60% (@view-transition + snapshot между документами) |
| [rp9-print-stylesheet-filter.md](rp9-print-stylesheet-filter.md) | RP-9: фильтр print-таблиц | ~15% (@import media=print аудит) |

### Фаза 4 — пост-v1.0 (платформы, экосистема, знание)

| Файл | Задача |
|---|---|
| [ph4-webgl.md](ph4-webgl.md) | WebGL subset (GLSL execution) |
| [ph4-knowledge-graph.md](ph4-knowledge-graph.md) | Knowledge graph visualization |
| [ph4-e2e-sync.md](ph4-e2e-sync.md) | E2E-encrypted sync |
| [ph4-ui-localization.md](ph4-ui-localization.md) | UI localization |
| [ph4-mobile.md](ph4-mobile.md) | Mobile (Android NDK) |

### Брифы дорожек, очередей и точечных задач

Не входят в разложение фаз: брифы дорожек (`docs/state/ROADMAP.md`), очередей и отдельных задач ролей.

| Файл | Что |
|---|---|
| [`CSSOM-10.md`](CSSOM-10.md) | CSSOM-10 — CSSOM для at-правил и вложенных правил (заметка передачи, P1) |
| [`p1-bug341-incremental-restyle.md`](p1-bug341-incremental-restyle.md) | p1-bug341-incremental-restyle — incremental restyle + layout to close CC-12's 2 ms gate |
| [`p1-design-v3.md`](p1-design-v3.md) | P1-DS: Внедрение дизайн-системы v3.3 в хром Lumen |
| [`p2-test-track.md`](p2-test-track.md) | Дорожка TEST — полнота тестирования движка |
| [`PERF-FLUSH-CUT.md`](PERF-FLUSH-CUT.md) | PERF-FLUSH-CUT — остаток принудительного пересчёта на стилевом инвалидейте (бриф, строка ROADMAP появляется при взятии) |
| [`p3-css-zoom.md`](p3-css-zoom.md) | p3-css-zoom — CSS `zoom` + остаток по рендеру tbank.ru |
| [`p4-font-variant-longhands.md`](p4-font-variant-longhands.md) | Задача: лонгхенды `font-variant-numeric` / `-ligatures` / `-position` |
| [`p4-gap-decorations-spec-names.md`](p4-gap-decorations-spec-names.md) | Задача: Gap Decorations — спековые `column-rule-*`/`row-rule-*` для flex/grid |
| [`p4-grid-auto-track-list.md`](p4-grid-auto-track-list.md) | Задача: `grid-auto-columns`/`grid-auto-rows` со списком треков |
| [`p4-grid-named-lines.md`](p4-grid-named-lines.md) | Задача: именованные линии грида в `grid-column`/`grid-row` |
| [`p4-grid-template-shorthand.md`](p4-grid-template-shorthand.md) | Задача: шортхенды `grid-template` / `grid` целиком |
| [`p4-hwb-relative-color.md`](p4-hwb-relative-color.md) | Задача: относительный цвет `hwb(from …)` |
| [`p4-table-layout-fixed.md`](p4-table-layout-fixed.md) | Задача: `table-layout: fixed` |
| [`p4-zoom-remaining-lengths.md`](p4-zoom-remaining-lengths.md) | Задача: `zoom` — немасштабируемые длины |
| [`SPLIT-JS8.md`](SPLIT-JS8.md) | SPLIT-JS8 — lumen-js: файлы сверх потолка 2000 строк |
| [`SPLIT-PT1.md`](SPLIT-PT1.md) | SPLIT-PT1 — paint: три файла сверх потолка 2000 строк |
| [`TEST-11.md`](TEST-11.md) | TEST-11 — differential-срез geometry/computed styles против Chrome |

### Расхождения плана с кодом (найдены при декомпозиции)

Многие «будущие» пункты уже частично реализованы — DoD соответствующих файлов
помечает устаревшие записи. Ключевые:

- **WebGL** — GLSL ES интерпретатор уже написан (`crates/engine/paint/src/glsl.rs`),
  шейдеры исполняются; реальный gap — фреймбуфер `SoftwareWebGl::pixels()` не
  выводится на экран (только через `readPixels`).
- **IndexedDB / Service Workers / WebSockets / SSE / Fetch** — работают end-to-end
  против реального `HttpClient`, не заглушки. Остаток = hardening.
- **Variable fonts** — реально ~90%: femtovg-бэкенд (окно) рендерит default
  instance, варьируются только CPU/wgpu пути.
- **bfcache / extensions / permissions / downloads / cert UI / Navigation API /
  AiBackend** — у всех рабочие слои/трейты; файлы описывают точечный остаток.
- **Хранение в OS-каталогах** (`%APPDATA%`) вместо портативного `<exe>/data/`:
  `lumen_idb_dir` (`main.rs:4304`), `extensions_dir` (`extensions/mod.rs:80`) —
  заведено как [BUG-235](../state/BUGS.md), помечено в task-файлах как Step 1.
