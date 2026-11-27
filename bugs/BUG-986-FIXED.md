# BUG-986 — `Document::get()` паникует на `NodeId` из чужого документа: `index out of bounds`

**Статус:** FIXED 2026-09-04
**Заведён:** 2026-09-04 (наблюдение за живым прогоном корпуса «топ-100 зарубежных», сессия-наблюдатель)
**Область:** `crates/engine/dom/src/lib.rs` (`Document::get`/`get_mut`), `crates/js/src/v8_runtime/install/dom_core.rs` (нативы дерева)
**Владелец:** P3

## Симптом

Процесс падает с паникой главного потока:

```
thread 'main' (9796) panicked at crates\engine\dom\src\lib.rs:706:20:
index out of bounds: the len is 39 but the index is 238
```

Место — индексация арены документа без bounds-check. Стек до паники (stderr
прогонов 2026-09-04, файл `BUG-986-OPEN.md` → история до фикса):

```
… _lumen_append_child … _ctor.appendChild …    ← amazon AWS WAF challenge.js
… JS event error: target must be an Element …  ← owa (outlook)
… Cannot read properties of undefined (reading 'navigationStart') …  ← bing
```

Во всех пяти паниках за три прогона на стеке — нативы дерева
(`_lumen_append_child` и соседние), вызванные парс-тайм скриптами. Нативы
принимают `u32`-NodeId со страницы и слали его прямо в индекс арены.

## Что говорит измерение

Пять паник, индекс ВСЕГДА больше длины, с большим отрывом (len 39 → index 238,
len 159 → 238, len 143 → 190) — это не выход за границу растущего документа, а
`NodeId` из другого, более крупного документа (кандидат: идентификатор,
переживший навигацию, или пересёкший границу вкладки). Сам источник чужих id в
этой сессии не локализован (нужен живой прогон; см. «Что осталось»).

## Фикс (P3, 2026-09-04)

Три слоя.

### 1. DOM — checked-доступ + диагностика (`crates/engine/dom/src/lib.rs`)

- добавлены `Document::contains_id(id)`, `Document::try_get(id) ->
  Option<&Node>`, `Document::try_get_mut(id) -> Option<&mut Node>` —
  bounds-check против арены, `None` на чужом id;
- `get`/`get_mut` теперь делают bounds-check и паникуют через
  `#[track_caller]`-функцию `foreign_id_panic` с сообщением
  `BUG-986: NodeId N вне арены документа (len M) — …; вызывающий: <call site>`.
  `#[track_caller]` называет Rust-место вызова (натив) в логе живого прогона
  **без `RUST_BACKTRACE=1`** — первый шаг из заявки («бэктрейса нет, первый
  шаг бесплатный») теперь происходит автоматически при каждом нарушении.
  Исключение `clippy::panic` зарегистрировано в `docs/lint-policy.md` §10.

### 2. JS-граница — чужие id больше не роняют процесс (`crates/js/src/v8_runtime/install/dom_core.rs`)

Нативы, чьи `u32`-id приходят со страницы, валидируют их через
`contains_id`/`try_get` до обращения к арене:

- мутации (`_lumen_append_child`, `_lumen_remove_child`, `_lumen_insert_before`,
  `_lumen_set_text_content`, `_lumen_set_inner_html`): на чужом id — строка
  `[BUG-986] <натив>: NodeId N вне арены документа (len M) — операция
  пропущена` в stderr (его читает живой аудит, `live.stderr.*.log`) и return
  без изменения дерева — окно живёт, страница видит «неуспех» и продолжает;
- чтения (`_lumen_get_children`, `_lumen_get_parent`, геттеры
  textContent/innerHTML/outerHTML): деградируют через `try_get` — пустой
  список / `None` / `""`. Для `_lumen_get_parent` это значит, что bubble-обход
  события на устаревшем узле просто останавливается (None), а не валит
  процесс посреди диспатча.

Помощник `log_foreign_node_id` вынесен в начало файла.

### 3. Регресс-тесты (`crates/engine/dom/src/lib.rs::tests`)

5 тестов на форму паники из живых прогонов (чужой id = 238):

- `contains_id_false_for_foreign_node_id` — `contains_id(238)` = false при 3
  узлах, валидные id = true;
- `try_get_returns_none_for_foreign_node_id` / `try_get_mut_returns_none_…`;
- `get_panics_with_bug986_diagnostic_on_foreign_id` /
  `get_mut_panics_with_bug986_diagnostic_on_foreign_id` —
  `#[should_panic(expected = "BUG-986")]`.

## Проверка

- `cargo test -p lumen-dom --lib` — 292/292 (287 прежних + 5 новых).
- `cargo clippy -p lumen-dom -p lumen-js --features v8-backend --all-targets --
  -D warnings` — чисто.
- `cargo test -p lumen-js --lib` — 222/222 (дефолтные фичи).

## Что осталось

Сам источник чужих `NodeId` не локализован: пять паник воспроизводятся только
на живых сайтах (amazon WAF, owa, bing) и упираются в «нужен бэктрейс». Теперь
каждое будущее нарушение печатает `BUG-986: NodeId …; вызывающий: <натив>` в
stderr — повторный прогон корпуса (гейт регрессий, `docs/perf/reports/
top100-foreign-2026-09-04/HANDOFF.md` §8.4) назовёт конкретного вызывающего, и
источник (переживший навигацию / пересёкший границу вкладки id) закроется
отдельным багом.

## Дополнение (P2, срез 3 WPT-RUN-7, 2026-09-04) — детерминированная репродукция через вендоренный WPT-тест, второй call site

Найдено при генерации expectations baseline для категории `input-events`, **до**
пересборки на фиксе выше (бинарь ещё со старым `Document::get`, без checked-
доступа) — тот же класс паники, но без внешнего сайта, воспроизводится
детерминированно одним вендоренным тестом, что для отладки удобнее amazon/
outlook/bing: `input-events/input-events-get-target-ranges-deleting-in-list-items.tentative.html?Delete,ul`,
паника `crates/engine/dom/src/lib.rs:706` (тогда ещё без диагностики вызывающего).
Первоначальная гипотеза (StaticRange/`getTargetRanges()` кэширует удаляемые узлы) —
**не подтвердилась**: после пересборки на этом же фиксе (`#[track_caller]` называет
вызывающего) паника воспроизвелась на **другом** тесте того же файла
(`?Delete,ol` → `?Delete,ul`) с точным call site `crates/shell/src/lumen/
text_input.rs:98:24` — вызывающий не JS-натив из слоя 2 этого фикса, а shell-код,
читающий `self.focused_node` без сброса на навигацию. Заведено отдельным багом —
[BUG-995](bugs/BUG-995-FIXED.md), фикс выше его не накрывает.

## Сырые данные

`.tmp/perf-audit/20260904-*/live.stderr.*.log`, разбор —
`.tmp/observe/OBSERVATION-2026-09-04.md` §3.

## Срез 2026-11-27 — та же паника из рестайла: тройка hover/focus/active пережила подмену документа

**Статус:** FIXED 2026-11-27. **Найдено:** разведка портала Nextera — окно закрылось после
самоперезагрузки `/admin`.

### Симптом

```
thread 'lumen-browser' panicked at crates\engine\layout\src\style\restyle.rs:38:19:
BUG-986: NodeId 712 вне арены документа (len 223) …
    lumen_dom::Document::foreign_id_panic ← Document::get
    lumen_layout::style::restyle::restyle_root_set_for_state_change
```

Сразу за ним поток `lumen-v8` падает на отравленном мьютексе документа
(`crates/js/src/v8_runtime/install/dom_core.rs` — `unwrap()` на `PoisonError`), страница
получает поток `internal error (native binding panicked)`, процесс выходит с кодом 1.
Кадры `sync_permission_store` / `current_display_url` в стеке — артефакт инлайнинга символов
в release-сборке; реальный вызыватель — рестайл по смене интерактивного состояния.

### Причина (установлена на стенде с временной диагностикой)

1. При неблокирующей навигации (`U-1`) уходящая страница остаётся на экране и **хит-тестимой**
   всё время загрузки тела. Субъекты сбрасываются в начале навигации
   (`reset_interactive_subjects`, наследие BUG-995), но наведение, нажатие или `focus()` в окне
   загрузки снова присваивают им `NodeId` из арены уходящего документа — уже после сброса.
2. Точка подмены документа `apply_loaded_page` (`crates/shell/src/page_load.rs`) не сбрасывала
   ни субъекты, ни базу инкрементального рестайла (`page_prev_interactive`,
   `page_prev_cascade_styles`), ни поколение заданий. Коммит задания, вычисленного по уходящему
   документу, применялся уже после подмены и записывал чужую тройку заново.
3. `restyle_root_set_for_state_change` разыменовывает оба конца тройки через `doc.get`
   (`ancestor_chain_inclusive`); в оболочке фильтром `in_this_doc` защищались только
   thread-local. Пока `prev == new`, функция выходит до разыменования — поэтому чужой id сам по
   себе окно не убивает; паника наступает при первом изменении тройки на новой странице (клик,
   отпускание нажатия, перенос фокуса).

**Не установлено:** какой конец тройки был чужим в поле — устаревший `prev` из кэша или заново
присвоенный субъект. Журнал этого не пишет; закрыты оба.

### Воспроизведение (локальный стенд, без сайта)

`a.html` — ≈6000 узлов, интерактивные элементы создаются последними (`NodeId` ≥ 6021);
`b.html` — 24 узла, сервер отвечает с задержкой 2 с. A → `location.href='/b.html'` → в окне
загрузки `pointer_move` / `pointer_down` / `focus()` по A → после подмены взаимодействие с B.
Сборка `main` `e723aac92f`, профиль `dev-release`, без фикса:

| вариант | результат |
|---|---|
| `press` — нажатие на A в окне, отпускание на B | падение: `NodeId 6021 вне арены (len 24)`, `restyle.rs:38`; затем `lumen-v8` и `lumen-browser` на отравленном мьютексе |
| `focus` — фокус на A в окне, фокус на B | падение: `NodeId 6022 вне арены (len 24)` |
| `hover` — наведение на A в окне, наведение на B | падение в 1 прогоне из 2 |

Это гонка: в 2 прогонах из 5 окно выживало — коммит задания по B успевал перезаписать
`page_prev_interactive` раньше рестайла. При малых id (наведённый элемент в начале арены A)
падения нет вовсе: рестайл молча берёт не тот узел нового документа.

### Фикс

- `crates/shell/src/lumen/navigation.rs` — `Lumen::on_document_swapped()`: обновляет поколение
  заданий (коммит по уходящему документу отбрасывается в `poll_engine_commit`), сбрасывает
  субъекты, `page_prev_interactive`, `page_prev_cascade_styles`, `layout_basis_sig`. Вызывается
  из `apply_loaded_page`, резервного пути `reload()` без окна, `bfcache_thaw`,
  `restore_parked_page`.
- `crates/shell/src/relayout.rs`, `crates/shell/src/relayout_job.rs` — оба конца тройки
  фильтруются через `in_this_doc` под локом документа; отфильтрованная тройка идёт и в набор
  корней, и в `dirty_roots`, и в коммит.
- `crates/engine/layout/src/style/restyle.rs` — `restyle_root_set_for_state_change` и
  `restyle_root_set_for_modality_change` считают конец вне арены равным `None`: состояние,
  которое он нёс, в этом документе не принадлежит ни одному узлу. Проверка `Document::get`
  остаётся стоп-краном для всех остальных мест.
- Отравленный мьютекс больше не убивает поток JS: 106 `lock().unwrap()` в `dom_core.rs` и два
  места на потоке браузера (`relayout.rs`, тик GC в `about_to_wait.rs`) заменены на
  `lock().unwrap_or_else(|e| e.into_inner())` — так же, как задание раскладки брало этот лок
  раньше.

### Проверка

- Стенд, 4 прогона на каждый вариант после фикса: 12 из 12 живы, в журналах ни одной строки
  `BUG-986` / `panicked at`.
- Юнит-тест `lumen-layout`:
  `incremental::tests::state_change_roots_treat_a_foreign_endpoint_as_none` — чужой `prev`
  даёт тот же набор корней, что `None`; чужой `new` — тот же, что `None`; оба чужие — пустое
  множество; модальность с чужим фокусом — пустое.
- Гейт (`e723aac92f` + срез, worktree с разреженным чекаутом без `tests/wpt`):
  `cargo clippy -p lumen-layout -p lumen-js -p lumen-shell --features v8-backend --all-targets
  -- -D warnings` — чисто; `scripts/scoped-test.sh origin/main` — `lumen-layout` 6145/0,
  `lumen-shell` 2582/0, `lumen-driver`, `lumen-network`, `lumen-storage` зелёные; упали 23
  теста, и каждый есть в списке известных красных чистого `main` (в `lumen-js` — 14, в
  `lumen-js tests/all.rs` — 3, в `lumen-paint` — 6).
- `python graphic_tests/dump_golden.py`: журнал фикса байт-в-байт совпадает с журналом
  сборки без фикса (10 из 12 PASS; 2 несовпадения — унаследованные ширины текста в
  `samples/page.html` и `samples/test-06-layout.html`, на `main` те же).

### Что осталось

- В оболочке ещё 46 мест с `document.lock().unwrap()` на потоке браузера (в основном
  `page_load.rs`, `relayout.rs`): паника рабочего потока под локом документа по-прежнему
  уронит окно, если она случится в одном из них. Замена механическая, здесь сделаны только те
  два, которые падали на стенде.
- Смена вкладки (`page_snapshot.rs`) переносит пару кэша вместе со снимком, но не субъекты —
  этот путь закрыт только фильтром на границе, точкой сброса не делался.
