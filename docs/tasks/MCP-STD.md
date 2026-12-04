# MCP-STD — приведение MCP-сервера к стандарту

Директива владельца 2026-12-03: «привести MCP к стандарту и правильной форме работы на 100%». Основание — аудит `crates/mcp` в тот же день (`main 89c59229ba`, код сверен с действующей ревизией спецификации MCP 2026-07-28): база соответствует (stdio-рамка, унаследованное рукопожатие, `isError`, токен), семь отклонений заведены задачами BUG-1863…BUG-1869. Точки входа ниже сверены по `main 9e603f4cb4`.

## Что значит «100%»

Все требования уровней MUST и SHOULD ревизии 2026-07-28 к серверу — в рамках того, что выставляет Lumen: версионирование и жизненный цикл, инструменты, ресурсы, транспорты stdio и Streamable HTTP, — плюс унаследованное рукопожатие для клиентов ревизий 2025-11-25 и старше. Не выставляется и не входит: prompts, sampling, roots, logging (последние три в 2026-07-28 объявлены deprecated), расширение tasks, MRTR (`input_required`), elicitation.

Доказательство — MCP-STD-S8: официальный набор проверки соответствия без неожиданных падений, ответы проходят официальную схему, живая проба в ZCode.

## Состояние стандарта на 2026-12-03

Источники: modelcontextprotocol.io/specification/2026-07-28 (Versioning, Changelog, Transports, Tools, Resources), репозитории modelcontextprotocol/conformance и modelcontextprotocol/rust-sdk.

- Действующая ревизия — 2026-07-28 («modern»); ревизии 2025-11-25 и старше — «legacy» (рукопожатие `initialize`).
- Modern: рукопожатия нет; каждый запрос несёт версию и capabilities клиента в `_meta` (`io.modelcontextprotocol/protocolVersion`, `io.modelcontextprotocol/clientCapabilities`, `io.modelcontextprotocol/clientInfo`); `server/discover` обязателен; каждый результат несёт `resultType` (`complete`); у `server/discover`, `tools/list`, `resources/list`, `resources/read` обязательны `ttlMs` и `cacheScope`; неподдерживаемая версия — ошибка `-32022` с `data {supported, requested}`; `ping`, протокольные сессии и `resources/subscribe` удалены.
- Legacy (на ней сервер Lumen говорит сегодня): `initialize` → `notifications/initialized`; выбор версии по правилу ревизии 2025-06-18; `resources/read` отдаёт `{"uri","mimeType","text"}` или `{"uri","mimeType","blob"}`; ошибка выполнения — `isError: true` в результате, неизвестный инструмент — ошибка протокола.
- Транспорты: stdio (одно сообщение — одна строка UTF-8, в stdout только сообщения протокола) и Streamable HTTP (POST и GET на один эндпойнт; проверять `Origin`; слушать только localhost; аутентифицировать подключения). Нестандартные транспорты разрешены; поверх байтового потока рекомендуется рамка stdio — TCP Lumen ей следует.
- Официальный Rust SDK — крейт `rmcp`: реализует 2026-07-28, совместим с 2025-11-25 и старше; транспорты stdio, дочерний процесс, Streamable HTTP, in-process; инструменты — макросы `#[tool]`, `#[tool_router]`, `#[tool_handler]` со схемами из schemars; асинхронный, на tokio.
- Официальный набор проверки: `npx @modelcontextprotocol/conformance server --url http://127.0.0.1:<порт>/mcp` (сценарии по ревизии, `--expected-failures`, GitHub Action `modelcontextprotocol/conformance@v0.1.11`); подключается только по URL — заработает после MCP-STD-S6.

## Общее для всех срезов

- **Форма среза:** код — `crates/mcp` (`server.rs`, `protocol.rs`, `transport.rs`, `live.rs`, `bridge.rs`, `main.rs`); команда живого окна — вариант `AutomationCommand` (`crates/driver/src/types.rs`) + arm в `crates/shell/src/app/automation_cmds.rs` + реализация в `crates/driver/src/live_session.rs` + при необходимости проводка BiDi (`crates/bidi-server/src/protocol.rs`).
- **Тесты, фиксирующие поверхность MCP** (`server.rs`, `mod tests` с `:2233`): `tools_list_returns_fifty_eight_tools` (`:2547`), `tools_list_marks_only_x_prefixed_tools_as_experimental` (`:2620`), `resources_list_returns_eleven_resources` (`:2503`), `spec_handshake_initialize_ping_list_call` (`:3278`), `initialize_unknown_protocol_version_falls_back_to_latest` (`:3316`), `tools_call_result_has_content_and_is_error_false` (`:3324`). Срез, меняющий поверхность, обновляет их и добавляет свои.
- **Doc-sync тем же коммитом:** `docs/how-to-work/automation.md` §MCP (`:102`) и раздел токенов (`:61–82`), `docs/state/CAPABILITIES.md` строка «Automation surfaces» (`:330`); архитектурный выбор — ADR.
- **Гейт** — по матрице `docs/how-to-work/commands.md`: срез одного крейта без публичного API — clippy и тесты крейта; изменение поверхности или несколько крейтов — плюс `scripts/scoped-test.sh`; MCP-STD-S7 двигает пиксели — полный `graphic_tests/run.py` и золотые снимки в том же коммите.
- **Живая проверка.** Сборка — `dev-release`. Живое окно: `./target/dev-release/lumen.exe --maximized --mcp-live-port <N> <url> >> .tmp/<log> 2>&1` (stderr — только в файл); токен — целиком из строки `[mcp] token:` журнала. Мост: `lumen-mcp --launch`. Перед сборкой и перед тестами `lumen-shell` закрыть свой `lumen.exe`.
- **Клиент для живой пробы** — ZCode: запись в `.zcode/config.json` репозитория (`{"type":"stdio","command":"<путь>/lumen-mcp.exe","args":["--launch"]}`; после MCP-STD-S6 — `{"type":"http","url":"http://127.0.0.1:<порт>/mcp","headers":{"Authorization":"Bearer <токен>"}}`), затем перезапуск сессии; статус — Settings → MCP.
- **Взятие и закрытие.** `bash scripts/task-claim.sh 6 mcp-std-s1` (ветка `p6-mcp-std-s1`). Закрытие — по `lumen-task-finish`: удалить указатель из `docs/state/STATUS-P6.md`; строку в `docs/state/ROADMAP.md` перевести в `done` с «Сделано (дата): …» (`python scripts/gen_roadmap.py`); строку бага — в `docs/state/BUGS-FIXED.md`, задачу закрыть комментарием `FIXED <дата>`; раздел здесь пометить `**Status: MERGED**`.
- **Если срез не влезает в сессию или вскрывается архитектурный выбор** — не тащить силой: закончить готовым (WIP-коммит в ветку задачи), остаток нарезать (строки — в конец `docs/state/ROADMAP.md`, указатели — в конец `docs/state/STATUS-P6.md`) и сообщить пользователю.

## Решения владельца

Пункты 1–3 решены 2026-12-03. Сессия, дошедшая до среза с открытым вопросом, задаёт его простым языком и не начинает реализацию раньше ответа владельца.

1. **MCP-STD-S0** — официальный SDK `rmcp` или своя реализация. **Решено 2026-12-03: вариант A** — слой протокола и транспорта на `rmcp`, определения и тела инструментов остаются своими. Основание: протокол не пишется руками, новая ревизия — это обновление крейта.
2. **MCP-STD-S6** — как токен попадает к клиенту при подключении к открытому вручную окну. Вариант (а): случайный токен на каждый запуск, как сегодня, — клиенту каждый раз нужен мост или ручной ввод токена. Вариант (б): постоянный порт и токен профиля — создаются один раз, лежат в каталоге профиля с доступом только владельцу, отзываются в настройках. Рекомендация — (б) для HTTP, (а) остаётся для TCP и моста. Меняет модель доступа ADR-024 (сегодня — случайный токен на каждый запуск, DEVX-15); «no escape hatch» (Q1) сохраняется. **Решено 2026-12-03: вариант (б) для HTTP** — постоянный порт и токен профиля, создаются один раз, лежат в каталоге профиля с доступом только владельцу, отзываются в настройках; (а) остаётся для TCP и моста. Новую модель доступа срез S6 фиксирует правкой ADR-024.
3. **MCP-STD-S7** — согласие на управление: (а) спрашивать при каждом внешнем подключении или один раз за сеанс; (б) спрашивать ли у моста, запущенного агентом (`--launch`); (в) что показывать в вопросе. Рекомендация: спрашивать при каждом внешнем подключении, у `--launch` не спрашивать, в вопросе — имя клиента из `clientInfo` и кнопки «Разрешить» / «Отклонить». **Решено 2026-12-03 — как рекомендовано:** спрашивать при каждом внешнем подключении, у `--launch` не спрашивать, в вопросе — имя клиента из `clientInfo` и кнопки «Разрешить» / «Отклонить».

## MCP-STD-S0: ADR — слой протокола на официальном SDK или своя реализация

**Status: MERGED** (2026-12-03, [ADR-038](../decisions/ADR-038-mcp-protocol-layer-on-rmcp.md): вариант A подтверждён замером — 84 пакета (83 новых), холодная сборка 231 с, hyper/reqwest/chrono вне дерева, MSRV 1.88; дельта HTTP для S6 +14 пакетов и +194 с; tokio ограничен слоем MCP — поправка к запретному списку ADR-027; правило обновления: пин минора, бамп под ревизию/RUSTSEC/фичу с прогоном conformance и `cargo hakari generate`. Паттерн `Arc<Mutex<S: BrowserSession>>` + `spawn_blocking` проверен живой пробой; референс — `crates/mcp/spike-rmcp`, свой workspace вне сборки CI, поглощается S2.)

- **Точка входа:** `crates/mcp/Cargo.toml:12–17` (зависимости — только `serde`, `serde_json`), `crates/mcp/src/protocol.rs`, `transport.rs`, `server.rs:55–145` (`run`, `handle_request`, `on_initialize`). Образцы решений — `docs/decisions/ADR-027-own-vs-vendored-boundary.md`, `docs/decisions/ADR-028-vendoring-is-per-decision.md`; шаблон `docs/decisions/TEMPLATE.md`, индекс `docs/decisions/README.md`.
- **Сделать:** (1) spike в ветке задачи — минимальный сервер на `rmcp` (crate `rmcp`): stdio, один инструмент, обращение к `BrowserSession` из асинхронного кода через `spawn_blocking`; замерить время холодной сборки и список новых зависимостей. (2) ADR с двумя вариантами. Вариант A — слой протокола и транспорта на `rmcp`, определения и тела инструментов (`on_tools_list`, `dispatch_tool`) остаются своими. Вариант B — своя реализация, соответствие держат валидация по официальной схеме и MCP-STD-S8. В ADR — время сборки, зависимости (tokio, tower, reqwest: не дублирует ли сетевой стек Lumen), цена переноса 4 444 строк крейта, правило обновления SDK.
- **Не трогать:** production-код. Остальные срезы, кроме S1, идут после S0.
- **Готово, когда:** ADR-NNN написан по шаблону и стоит в индексе; в нём зафиксированы вариант A (решение владельца 2026-12-03), цена из spike (холодная сборка, зависимости) и правило обновления `rmcp`. Если цена неприемлема — срез возвращает вопрос владельцу с цифрами, не меняя решения сам.
- **Гейт:** для ADR гейта нет; spike при варианте B не вливается (`cargo check -p lumen-mcp` на чистой ветке).
- **Зависит от:** —

## MCP-STD-S1: `resources/read` по схеме спецификации

**Status: MERGED** (2026-12-03: BUG-1863 — ложное срабатывание аудита, правки кода не потребовалось. Спецификационная форма стоит с BUG-1246 (2026-10-02): обёртка `on_resources_read` (`server.rs:1189`) снимает `type`, переименовывает `data`→`blob` и вставляет `uri` поверх внутренней `read_resource` — аудит читал только внутреннюю функцию (`:1191`, ветви `:1198–1279`). Потребители уже на `blob`/`text`. Приёмка: `cargo test -p lumen-mcp` — 71 passed, все `resources_read_*`; `cargo test -p lumen-driver` — всё, кроме известного BUG-1236; `contents[0]["data"]` в `scripts/`/`graphic_tests/` — 0; полный `graphic_tests/run.py --continue-on-fail` — 173 теста: 119 passed / 9 failed / 45 должников против 111/31/31 прошлого прогона (411dcecef2), 0 регрессов.)

- **Точка входа:** `crates/mcp/src/server.rs:1191` `read_resource` (ветви `:1198–1279`), `crates/mcp/src/protocol.rs:9` `McpResource`; тесты `resources_read_*` (`server.rs:3075–3195`). Потребители старой формы — найти по `resource://screenshot`, `resource://console`, `resource://network`: `graphic_tests/run.py`, `crates/driver/tests/cases/test_devx14_wire_dumps.rs`, `scripts/bug935_h*.py`.
- **Сделать:** каждый элемент `contents` получает `uri` (равен запрошенному); текст — `{"uri", "mimeType", "text"}`; скриншот — `{"uri": "resource://screenshot", "mimeType": "image/png", "blob": "<base64>"}` (сегодня — `{"type":"image","data":…}`, `:1202`). Неизвестный `uri` — `-32602` (уже так, `:1279`). Потребителей переключить тем же коммитом.
- **Не трогать:** результаты `tools/call` (`on_tools_call`, `:1290`) — это S3; список ресурсов.
- **Готово, когда:** тесты `resources_read_*` проверяют `uri` и `blob`; `cargo test -p lumen-driver` зелёный; в `scripts/` и `graphic_tests/` не осталось чтения `contents[0]["data"]`; `python graphic_tests/run.py --continue-on-fail` проходит не хуже прошлого `results/*.json`.
- **Гейт:** clippy и тесты `lumen-mcp`, `lumen-driver`; `graphic_tests/run.py` один раз — как проверка потребителя (пиксели срез не двигает).
- **Зависит от:** — (начинается сразу, не ждёт S0).

## MCP-STD-S2: современная эра протокола 2026-07-28 и унаследованная

**Status: MERGED** (2026-12-03: сервер dual-era. Modern-клиент обслуживается без рукопожатия — версия в `_meta` каждого запроса, `server/discover` (поддерживаемые ревизии, capabilities, `instructions`), `resultType: "complete"` и `_meta` с `io.modelcontextprotocol/serverInfo` в каждом результате, `ttlMs`/`cacheScope` у кэшируемых операций (`resources/read` — `0`/`private`), неподдерживаемая версия — `-32022` с `data {supported, requested}`, `ping` в modern-эре удалён (`-32601`). Унаследованные клиенты идут через прежний `initialize`, в список добавлена `2025-11-25`. Токен и TCP-мост не тронуты — modern-транспорт с Bearer приходит в S6, миграция на rmcp по ADR-038 уходит в S6. Приёмка: clippy и 74 теста `lumen-mcp`; живая stdio-проба собранного бинарника. Побочно: `scoped-test.sh` обходит пакеты мимо собственного `[workspace]` spike-rmcp.)

- **Точка входа:** `server.rs:12` `SUPPORTED_PROTOCOL_VERSIONS`, `:81–107` `handle_request`, `:112–145` `on_initialize`, `:34` `SERVER_INSTRUCTIONS`; тесты `:3278`, `:3316`; `bridge.rs:92` `inject_token`.
- **Сделать:** (1) `server/discover` — поддерживаемые версии, capabilities, `serverInfo`, `ttlMs`, `cacheScope`. (2) Запрос с `_meta` версии 2026-07-28 обслуживается без состояния; каждый результат несёт `resultType: "complete"` и `_meta` с `io.modelcontextprotocol/serverInfo`. (3) Неподдерживаемая версия в `_meta` — ошибка `-32022` с `data {supported, requested}`. (4) `tools/list`, `resources/list`, `resources/read`, `server/discover` — с `ttlMs` и `cacheScope`. (5) Запрос без `_meta` — унаследованный клиент: рукопожатие `initialize` остаётся без изменений; в список унаследованных версий добавить `2025-11-25` (перед этим прочитать её Changelog и выполнить обязательные изменения); `ping` — только в унаследованной эре. (6) Инструкция для клиента — в modern-эре туда, куда указывает схема.
- **Не трогать:** TCP-транспорт и мост — токен по-прежнему в `params.token` унаследованного `initialize` (для modern-эры — S6); состав инструментов.
- **Готово, когда:** тесты: modern-запрос получает `resultType`; `server/discover` перечисляет `2026-07-28`, `2025-11-25`, `2025-06-18`; legacy-рукопожатие проходит как сегодня (`:3278`); версия `1999-01-01` в `_meta` даёт `-32022`. Живая проба: ZCode подключается к `lumen-mcp` и вызывает инструмент.
- **Гейт:** clippy и тесты затронутых крейтов; `scripts/scoped-test.sh`.
- **Зависит от:** MCP-STD-S0.

## MCP-STD-S3: метаданные инструментов и структурированный результат

**Status: MERGED** (2026-12-03: BUG-1865. Все 59 инструментов с `title` и `annotations` по фактическому эффекту; 12 инструментов без аргументов — `{"type":"object","additionalProperties":false}`; результат `tools/call` — `structuredContent` + JSON строкой в `content`, нестандартные поля верхнего уровня сняты; `x-scope-screenshot` — изображение в `content` и `{width,height}` из заголовка IHDR в `structuredContent`; маркер `experimental` — в `_meta["dev.lumen/experimental"]`, носитель записан в ADR-024 §L1; порядок `tools/list` закреплён тестом. `outputSchema` не добавлен — поле необязательно в 2026-07-28, клиентов-валидаторов нет. Потребители (perf_audit, compat_crawl, compat_scenarios, captcha_stand, print_to_pdf_probe, s3c1_drag_store_probe, s6_os_input_probe, s7g1_response_body_probe, site_ab, probe_collect) — на `structuredContent`. Приёмка: clippy `-D warnings`, 77 тестов `lumen-mcp` (+4), `scripts/scoped-test.sh`.)

- **Точка входа:** `protocol.rs:29–44` `McpTool`, `server.rs:260` `on_tools_list`, `:1283–1317` `on_tools_call` (комментарий о сохранённых полях), `:1320` `dispatch_tool`; тесты `:2547`, `:2620`, `:3324`, `:3338`. ADR-024 §L1 и §Decided questions (Q2, Q3).
- **Сделать:** (1) каждому инструменту — `title` (человекочитаемое) и `annotations` по фактическому эффекту: `readOnlyHint` (истина у `list_tabs`, `query`, `get_window_rect`, `computed_a11y`, чтений `x-*`), `destructiveHint` (по умолчанию истина; ложь у чтения и навигации), `idempotentHint`, `openWorldHint`. (2) У инструментов без аргументов — `{"type":"object","additionalProperties":false}`. (3) Результат: данные — в `structuredContent` (`success`, `url`, `nodes`, `result`…), в `content` — тот же JSON строкой; нестандартные поля верхнего уровня убрать; `outputSchema` — у инструментов с объектным результатом; `x-scope-screenshot` — `content` с изображением и `structuredContent {"width","height"}`. (4) Маркер `experimental` перенести из поля верхнего уровня (`protocol.rs:23`, `:43`) в `_meta` — ключ по правилу имён `_meta` из спецификации (обязательный префикс владельца); нового носителя записать в ADR-024 §L1. (5) Порядок `tools/list` детерминированный (уже так — литерал), закрепить тестом.
- **Не трогать:** имена инструментов (на них завязаны скрипты и `SERVER_INSTRUCTIONS`); поверхности BiDi.
- **Готово, когда:** тесты: у каждого инструмента есть `title` и `annotations`; поля `experimental` верхнего уровня нет ни у одного инструмента и ресурса; результат `list_tabs` содержит `structuredContent` и не содержит `success` верхнего уровня; in-repo потребители (`scripts/`, `graphic_tests/run.py`) читают новый результат.
- **Гейт:** clippy и тесты затронутых крейтов; `scripts/scoped-test.sh` (меняется публичная поверхность).
- **Зависит от:** MCP-STD-S2.

## MCP-STD-S4: скриншот и логи — инструментами; логи «с прошлого вызова»

**Status: MERGED** (2026-12-04, BUG-1866): `take_screenshot` (PNG вьюпорта в `content`, размеры в `structuredContent`), `list_console_messages {since_cursor?, level?}` и `list_network_requests {since_cursor?, url_contains?}` — 62 инструмента, все readOnly; сквозной `seq` в `ConsolePanel`/`NetworkLog` переживает навигацию и cap, per-connection курсор «с прошлого вызова»; проводка `ConsoleLogSince`/`NetworkLogSince` через `BrowserSession`; headless отвечает пустыми списками (буферы не наполняются). Гейт: clippy mcp/driver/shell чист, тесты mcp 81 зелёные; scoped-test — красное вне диффа — известный набор BUG-1848/1849/1854/1855/1856/1870/1871 и debug-таймаут layout deep_chain.

- **Точка входа:** `server.rs:1198` (скриншот), `:1225–1242` (`resource://console`, `resource://network`), `on_tools_list` (`:260`), `dispatch_tool` (`:1320`); данные — `BrowserSession::{screenshot, console_log, network_log}` (`crates/driver/src/lib.rs`); буферы живого окна — `crates/shell` (`NetworkLogSink` в `devtools/network_panel.rs`, `devtools_console`); образец команды с курсорным доступом — MCP-TOTAL-S7g-1 (`get_response_body`).
- **Сделать:** три инструмента, имена «глагол_существительное» (решение MCP-TOTAL): `take_screenshot {}` — весь вьюпорт, `content` с изображением (живое окно и headless); `list_console_messages {since_cursor?, level?}` и `list_network_requests {since_cursor?, url_contains?}` — `structuredContent {"messages"|"requests", "next_cursor"}`; курсор — сквозной номер записи, по умолчанию «с прошлого вызова». Ресурсы `resource://console` и `resource://network` остаются и отдают всё накопленное (форма S1). Для живого окна буферы хранятся в `crates/shell` — добавить недостающие варианты `AutomationCommand`/`AutomationReply` с курсором.
- **Не трогать:** очистку лога при навигации (BUG-1861 — отдельная задача); DevTools-панели.
- **Готово, когда:** из ZCode агент без чтения ресурсов получает скриншот всей страницы, а повторный вызов `list_console_messages` возвращает только новые записи; headless-режим (`lumen --mcp`) отвечает теми же инструментами; тесты поверхности обновлены; у всех трёх — `readOnlyHint: true`, `destructiveHint: false` (S3).
- **Гейт:** clippy и тесты затронутых крейтов; `scripts/scoped-test.sh`; пиксели срез не двигает.
- **Зависит от:** MCP-STD-S3.

## MCP-STD-S5: неблокирующий цикл, отмена и прогресс

- **Точка входа:** `server.rs:55–78` `run` (уведомления без `id` выбрасываются — `:63`), `:81` `handle_request`; `transport.rs:10` `Transport`; `bridge.rs:107` `pump`; таймаут ответа окна — `crates/driver/src/live_session.rs` `DEFAULT_TIMEOUT`.
- **Сделать:** (1) чтение транспорта идёт параллельно исполнению инструмента (вызов `BrowserSession` — в отдельном потоке); пока инструмент выполняется, сервер отвечает на другие запросы. (2) `notifications/cancelled` с `requestId` прерывает ожидание ответа окна и возвращает ошибку отмены по спецификации. (3) `notifications/progress` с `progressToken` из `_meta` запроса — для `navigate`, `wait`, `eval` с таймаутом, `print_to_pdf`; не чаще раза в 100 мс. (4) Ответ на запрос отправляется по завершении инструмента, уведомления — сразу. (5) Мост `pump` двунаправленный — проверить, что уведомления сервера доходят клиенту.
- **Не трогать:** одно соединение на живое окно (`live.rs:19`) — параллельные агенты не входят; `AutomationCommand`.
- **Готово, когда:** тест на `VecTransport`: во время `wait` (600 мс) запрос `ping` получает ответ раньше завершения `wait`; `notifications/cancelled` во время `wait` возвращает ошибку отмены и не виснет; долгая навигация в живом окне шлёт `progress`.
- **Гейт:** clippy и тесты затронутых крейтов; `scripts/scoped-test.sh`.
- **Зависит от:** MCP-STD-S2.

## MCP-STD-S6: транспорт Streamable HTTP и стандартная авторизация

- **Точка входа:** `crates/shell/src/cli_args.rs:968` (порт только из `--mcp-live-port`), `crates/mcp/src/live.rs:27` `spawn`, `transport.rs:69` `TcpTransport`, `bridge.rs`, `crates/core/src/auth.rs`; `docs/decisions/ADR-024-introspection-api-levels.md` §Access model (`:99`) и Q1 (`:114`); `docs/how-to-work/automation.md:61–82`.
- **Сделать:** (1) флаг `--mcp-http-port N` (по образцу `--mcp-live-port`) поднимает эндпойнт `http://127.0.0.1:<порт>/mcp`: POST и GET (GET может отвечать `405`), ответы JSON; проверять заголовки `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`; `Origin` — проверять, чужой даёт `403`; привязка только `127.0.0.1`. (2) Токен — в `Authorization: Bearer <токен>`, без него `401`. (3) HTTP-сервер: при варианте A (S0) — сервер `rmcp`; при варианте B — минимальный HTTP/1.1-сервер на `std::net` в `crates/mcp/src/http.rs` (чтение `Content-Length`, ответы JSON). (4) TCP-транспорт и мост `lumen-mcp` остаются как документированный нестандартный транспорт для скриптов репозитория. (5) ADR-024 — новая запись в §Decided questions по решению владельца о токене. (6) `docs/how-to-work/automation.md` — конфигурация клиента.
- **Не трогать:** порты BiDi и IPC; stdio-режим.
- **Готово, когда:** ZCode подключается к уже открытому окну записью типа `http` без моста и вызывает инструмент; запрос без `Authorization` даёт `401`; чужой `Origin` даёт `403`; с другого адреса, кроме `127.0.0.1`, порт недоступен (тест); официальный набор проверки (S8) проходит по этому URL.
- **Гейт:** clippy и тесты затронутых крейтов; `scripts/scoped-test.sh`; живая проба.
- **Зависит от:** MCP-STD-S2; решение владельца № 2 получено 2026-12-03.

## MCP-STD-S7: согласие пользователя на управление

- **Точка входа:** `docs/how-it-works/chrome-contract.md` (как добавить элемент хрома), `crates/chrome/src/model.rs` (регистрация), `crates/shell/src/panels/`; образец диалога — auth-диалог HTTP-AUTH-LIVE-1 (`crates/shell/src/auth_provider.rs`); подключение — `live.rs:27`.
- **Сделать:** при внешнем подключении агента к открытому вручную окну хром показывает вопрос «<клиент> запрашивает управление Lumen» с кнопками «Разрешить» и «Отклонить»; соединение ждёт до 60 с, затем отказ `403`; «Разрешить» — соединение обслуживается. Мосту `--launch` не спрашивать: вместе с токеном окно печатает в stderr одноразовый код доверия, мост предъявляет его заголовком. Элемент хрома — по контракту: правки `docs/how-it-works/chrome-contract.md` и его приложения (`python scripts/gen_chrome_contract.py`), `docs/state/CAPABILITIES.md`.
- **Не трогать:** stdio-режим (клиент сам запускает процесс); TCP-транспорт.
- **Готово, когда:** при подключении к открытому вручную окну появляется вопрос хрома; «Разрешить» пускает соединение, «Отклонить» даёт `403`; у моста `--launch` вопроса нет; запись в `docs/how-it-works/chrome-contract.md`, `docs/state/CAPABILITIES.md`, `docs/how-to-work/automation.md`; золотые снимки обновлены.
- **Гейт:** полный — `graphic_tests/run.py --continue-on-fail`, `python graphic_tests/dump_golden.py`, обновлённые golden в том же коммите.
- **Зависит от:** MCP-STD-S6; решение владельца № 3 получено 2026-12-03.

## MCP-STD-S8: автоматическая проверка соответствия и паспорт

- **Точка входа:** `.github/workflows/` (образцы — проверки `docs_site.py check` и `chrome-contract.yml`; перечень — `docs/how-to-work/ci-offload.md`), `server.rs:2233` `mod tests`, `docs/how-to-work/automation.md:102` §MCP.
- **Сделать:** (1) в unit-тестах — валидация ответов сервера (`initialize`, `server/discover`, `tools/list`, `tools/call`, `resources/list`, `resources/read`) по официальной `schema.json` ревизии 2026-07-28: файл схемы — в `crates/mcp/schema/`, вендоринг и валидатор — новые зависимости по ADR-027/ADR-028 с записью «Why this dependency» в теле коммита. (2) Скрипт `scripts/mcp_conformance.py`: поднимает `lumen` с `--mcp-http-port`, печатает токен, гоняет `npx @modelcontextprotocol/conformance server --url …` и печатает итог; в `--expected-failures` разрешены только сценарии функций, которые Lumen не выставляет (prompts, MRTR, tasks, OAuth); сценарии инструментов, ресурсов и жизненного цикла падать не должны. (3) Ночная джоба CI по образцу GitHub Action набора — не гейт: сценарии набора ещё меняются. (4) «Паспорт соответствия» — раздел `docs/how-to-work/automation.md` §MCP: поддерживаемые ревизии, что выставлено, что не входит, ожидаемые падения, дата и результат последнего прогона. (5) Детектор новой ревизии: ежесуточная джоба сравнивает действующую ревизию (страница Versioning спецификации или тег репозитория спецификации) с записанной в паспорте и при расхождении открывает задачу «вышла новая ревизия». (6) Раздел «Как держать протокол актуальным» из этого брифа перенести в `docs/how-to-work/automation.md` §MCP и удалить отсюда.
- **Не трогать:** поведение сервера — срез только проверяет.
- **Готово, когда:** локальный прогон скрипта зелёный на ожидаемом уровне; джобы существуют в `.github/workflows/`; раздел «паспорт» в `docs/how-to-work/automation.md`; в брифе нет раздела об обновлении.
- **Гейт:** clippy и `cargo test -p lumen-mcp`; `scripts/scoped-test.sh`.
- **Зависит от:** MCP-STD-S6.

## Как держать протокол актуальным

Правило на будущее; после MCP-STD-S8 переносится в `docs/how-to-work/automation.md` §MCP и отсюда удаляется.

1. **Протокол не пишется руками.** Слой протокола и транспорта ведёт официальный SDK (решение MCP-STD-S0); новая ревизия спецификации — обновление крейта, а не переписывание рукопожатия.
2. **Соответствие проверяет машина.** Ответы валидируются официальной схемой в unit-тестах; официальный набор `@modelcontextprotocol/conformance` гоняется скриптом и ночной джобой CI (MCP-STD-S8). Красный прогон после обновления набора — сигнал, что спецификация ушла вперёд.
3. **Выход новой ревизии замечается автоматически.** Детектор из MCP-STD-S8 открывает задачу; она заводится строкой в `docs/state/ROADMAP.md` (id `MCP-STD-V<ревизия>`) и берётся в работу в течение двух недель.
4. **На устаревающее не строим.** Реестр deprecated-функций ведётся в спецификации; функция живёт после объявления устаревшей не меньше 12 месяцев. Новое не делается на функциях из реестра (`resources/subscribe`, `ping`, logging).
5. **Две эры одновременно.** Современная эра добавляется при выходе ревизии, унаследованная остаётся, пока её поддерживают клиенты.
6. **Живые клиенты на каждом выпуске.** Перед выпуском — подключение в ZCode, Claude Code, MCP Inspector; результат — строкой в паспорте соответствия.
7. **Гигиена поверхности.** Постоянный порядок инструментов (кэш промпта), компактные описания, свои данные — в `_meta` с префиксом, нестандартные возможности — через `extensions` в capabilities.
