# PRISM — срезы

Решения владельца от 2026-12-01 по интерфейсу Lumen: взять концепт «Призма» (макет `docs/design/proposals-2026-12/prism-v2.html`, описание и требования — `README.md` рядом) и довести его схему до настоящего хрома. Схема: пространства отвечают «где я» (набор вкладок и папок), группы — папки внутри пространства, аккаунты (контейнеры) отвечают «кто я» (мешок куков); цвет пространства и цвет аккаунта видны на вкладке и на ссылке. Указатели ниже сверены по `main 411dcecef2`; перед правкой строку перепроверить поиском.

Решения владельца (2026-12-01; в срезах не пересматривать). (1) Внедрять новым скином `prism` с собственным корнем, по образцу `deck`; скин по умолчанию не менять. **Отменено 2026-12-08:** решением владельца `prism` стал дефолтным скином (`DEFAULT_SKIN`) — срез `PRISM-DEFAULT`. (2) Первая итерация — только ядро схемы и скин, без новых подсистем движка. (3) Аккаунты делать именованными. (4) Cookie-баннеры — три режима: отклонять, принимать, ничего не делать. (5) Дорожка отдельная, по образцу `MCP-TOTAL`. (6) Пространства и аккаунты делят один ключ партиции куков. Открыты два уточнения, их называет владелец при старте соответствующей задачи: режим cookie-баннеров по умолчанию (рекомендация — «отклонять») и роль-владелец дорожки (рекомендация — `P1`, она ведёт дорожку `CC`).

## Общее для всех срезов

- **Взятие и закрытие.** `bash scripts/task-claim.sh 1 prism-<N>` (ветка `p1-prism-<N>`), сессия уже работает в своём слоте пула. Закрытие — по `lumen-task-finish`: удалить указатель из `docs/state/STATUS-P1.md`, строку в `docs/state/ROADMAP.md` перевести в `done` (`python scripts/gen_roadmap.py`), раздел здесь пометить `## Status: MERGED` или удалить.
- **Гейт** — по матрице `docs/how-to-work/commands.md` §Gate discipline. Срезы, которые двигают пиксели (`PRISM-3`, `PRISM-6`, `PRISM-7`), проходят полный `python graphic_tests/run.py --continue-on-fail` с обновлёнными золотыми снимками в том же коммите. Гейт парсера для любой правки `assets/chrome/chrome.html` — `cargo build -p lumen-chrome`: сборка ломается на неизвестном свойстве или селекторе (`CC-3`, `docs/state/ROADMAP.md:643`).
- **Doc-sync тем же коммитом** (`docs/how-to-work/doc-sync.md`): `docs/state/CAPABILITIES.md`, `docs/how-it-works/subsystems/<crate>.md`, `docs/state/ROADMAP.md`.
- **Живая проверка** — на настоящем окне (`--maximized`, `docs/how-to-work/automation.md` §Flags), stderr — только в файл. Чужие `lumen.exe` не трогать; перед `scripts/scoped-test.sh` закрыть свои.
- **Если срез не влезает в сессию или вскрывается архитектурный выбор** — не тащить силой: закончить тем, что готово (WIP-коммит в ветку задачи), остаток нарезать (строки — в конец `docs/state/ROADMAP.md`, указатели — в конец `docs/state/STATUS-P1.md`) и сообщить пользователю.

## Устройство хрома — общие точки входа

- **Разметка** — `assets/chrome/chrome.html` (около 194 КБ) собирается из частей `assets/chrome/base/` и `assets/chrome/skins/<name>/` в порядке `assets/chrome/parts.txt` (`python scripts/gen_chrome_assets.py`), рендерится собственным движком (ADR-021). Править часть, а не `chrome.html`: `cargo build -p lumen-chrome` падает при расхождении. Искать `grep -n`, читать с `offset` и `limit`. Устройство и карта файла — `docs/how-it-works/chrome-contract.md`, разделы 1 и 4.5.
- **Крейт `crates/chrome`** — модель и привязки, не контроллер: `parse_document` (`src/lib.rs:89`), `bind_model` (`src/model.rs:1268`); `build.rs` генерирует идентификаторы и действия по `data-action`. Хит-тест и диспетчер действий — `crates/shell/src/chrome_action.rs`.
- **Скины.** `SKINS` и `skin_or_default` — `crates/chrome/src/model.rs:37` и `:41`; применение — `crates/shell/src/chrome_action.rs:138`; CSS `body[data-skin]` — `chrome.html:951`, файл скина — `assets/chrome/skins/<name>/skin.css`; тест перебирает `SKINS` — `crates/chrome/src/model/tests.rs:242`. Образец — скин `deck` из `docs/design/proposals-2026-11/deck.html`: корень `#chromeDeck` (`chrome.html:2350`, его CSS — `:1015`), при `data-skin="deck"` классический корень скрыт; файлы образца — `assets/chrome/skins/deck/{skin.css,root.html}`.
- **Что уже есть под рейку «Призмы».** Переключатель пространств `.sb-workspaces` с `data-action="select-workspace"` (`chrome.html:1435`), цвет пространства активной вкладки через `--ws-color` (`chrome.html:235`), полоска аккаунта `.container-stripe` (`chrome.html:240`) — привязки задач `CC-6` и `CC-8` (`docs/state/ROADMAP.md:646`). У вкладки есть флаг загрузки (`UX-LOADING`, `docs/state/ROADMAP.md:1099`).
- **Панели и токены.** `trait Panel` — `crates/shell/src/surface/mod.rs:48`; `SurfaceManager` — `crates/shell/src/surface/manager.rs`; токены — `crates/shell/src/theme_tokens.rs`.
- **Подсказки** — `update_chrome_tooltip`, `crates/shell/src/chrome_ui.rs:1119`. **Палитра** — `crates/shell/src/panels/command_palette.rs`, действия `PaletteAction` в `crates/shell/src/lumen/palette.rs` (образец `ToggleVimMode`, `:163`).
- **Настройки.** Ключ в `crates/storage/src/browser_settings.rs` → снапшот в `crates/shell/src/chrome_ui.rs` → модель `crates/chrome/src/model.rs` → привязка в DOM → действие в `chrome_action.rs`; образец — `translate_language`. Страница настроек: `crates/shell/src/panels/settings_panel.rs` и вид `data-view="settings"` (`chrome.html:1038`).

## PRISM-1: изоляция куков по аккаунту

**Status: MERGED** (2026-12-01, ветка `p1-prism-1`): ключ партиции `TabPartition`
(`tabs/containers.rs`, устойчивый строковый ключ), `CookieJars` на область профиля
(`lumen/cookie_jars.rs`: общий jar в памяти, jar аккаунта — `<data>/cookies/<ключ>.db`,
анонимный профиль — отдельный набор в памяти), ключи localStorage/sessionStorage/регистраций
SW, каталог IndexedDB, реестр воркеров и перехватчик SW и HTTP-кэш — всё по аккаунту; партиция
едет в `ResourceBase.partition`; `ContainerStore` удалён; смена аккаунта перезагружает вкладку,
прошлая партиция не трогается. Живая проверка: 6/6 на локальном сервере входа (alice / bob /
ничего в трёх вкладках, смена аккаунта у загруженной) и чтение jar аккаунта с диска вторым
запуском. Гейт: clippy lumen-shell чистый; `scoped-test.sh` — lumen-shell 2593/0, красное вне
диффа — известный набор main (24 теста lumen-js/lumen-paint) и CPU-снапшоты driver (красные в CI
main d5073f08a1); храповик размеров файлов — те же 13 нарушений, что на main, новых нет. Не
входило: UI назначения аккаунта (PRISM-3), аккаунт в сессии (PRISM-2), Cache Storage и
`sw_registry`, персистентность общего jar — подробнее в `docs/how-it-works/subsystems/shell.md` §PRISM-1.

- **Точка входа:** `crates/shell/src/tabs/containers.rs:101` (`ContainerStore` выдаёт id хранилища по `(origin, ContainerKind)`), `:108` (комментарий: конвейер изоляции подключается отдельной задачей), `:164` (`origin_of_url`); `crates/shell/src/lumen/state.rs:1580` (id хранилищ по `(origin, ContainerKind)`); `crates/shell/src/tabs/strip.rs:65` (поле `container` у вкладки), `:263` (`set_tab_container`). Cookie jar выбирается через `Lumen::active_cookie_jar()` — найти поиском `fn active_cookie_jar` в `crates/shell/src`.
- **Сделать:** (1) функция ключа партиции для вкладки: `(origin, контейнер)` или «общий» при `ContainerKind::None`; (2) cookie jar — отдельный на контейнер в рамках профиля; (3) localStorage, IndexedDB и регистрации Service Worker — ключ хранилища включает ключ партиции; (4) jars контейнеров сохраняются на диске вместе с профилем; (5) тот же ключ партиции затем использует `PRISM-4`.
- **Не трогать:** профильную изоляцию (ADR-020, `no_persistent_state`), эфемерный jar профиля Anonymous.
- **Готово, когда:** юнит-тест: две вкладки одного origin в разных аккаунтах видят разные куки; живая проверка — два входа на один сайт рядом (сплит-вью); вкладка без аккаунта видит общие куки.
- **Гейт:** по матрице — затронуты `lumen-shell`, возможно `lumen-network` и `lumen-storage` (public API → `scripts/scoped-test.sh`).
- **Зависит от:** —.

## PRISM-2: именованные аккаунты

**Status: MERGED** (2026-12-03, ветка `p1-prism-2`): таблица `containers` в
`lumen-storage/src/containers.rs` (id AUTOINCREMENT, имя, цвет, позиция; CRUD по
образцу workspaces); четыре встроенных сеедятся при первом запуске
(`lumen::accounts::Accounts::open` при пустой таблице) с зарезервированными id 1–4
и цветами из `border_color()`; `ContainerKind::Custom(id)` несёт id записи, ключ
партиции кастома `custom-<id>` устойчив, `TabPartition` остался `Copy`; аккаунт
едет в `TabEntry::container`, `KeyCommand::SetTabContainer` и сессию
(`session_tabs.container`, миграция v2, NULL = старые сессии; висячий id
восстанавливается как `Custom(id)`); имя и цвет кастома — из снимка `Accounts` в
памяти, без записи — запасные «Account <id>». Живая проверка: сессия аккаунта
переживает перезапуск — 4 записи в containers.db, container=1 в last_session.db,
jar аккаунта на диске, восстановление сессии с теми куки (стенд с локальным
сервером входа, два прогона, 2026-12-02). Гейт (после догона main с
CHROME-PARTS/chrome-contract): clippy lumen-storage/lumen-shell --all-targets
чисто; cargo test 764/0 и 2610/0; scoped-test до догонa — 20785 passed / 24
failed = известный красный main; check_file_sizes — 14 унаследованных, новых нет
(state.rs, chrome_ui.rs — net 0 к main). Не входило: UI выбора аккаунта
(PRISM-3), изоляция пространства (PRISM-4).

- **Точка входа:** `crates/shell/src/tabs/containers.rs:47` (перечисление: четыре встроенных и `Custom(r, g, b)`), `:85` (`name()` даёт «Custom» всем пользовательским), `:142` (`TabPartition` и его строковый ключ — с PRISM-1 ключи jar и хранилищ аккаунта; при замене `Custom` идентификатором записи ключ должен остаться устойчивым); образец SQLite-хранилища с именем, цветом и позицией — `crates/storage/src/workspaces.rs`.
- **Сделать:** (1) в `lumen-storage` — таблица `containers (id, name, color, position, created_at)` и CRUD по образцу workspaces; (2) при первом запуске четыре встроенных создаются записями с их цветами; (3) `ContainerKind::Custom` заменяется идентификатором записи; `TabEntry::container`, `KeyCommand::SetTabContainer` и сессия хранят идентификатор; (4) `border_color()` и имя берутся из снимка хранилища в памяти.
- **Не трогать:** вкладки без аккаунта (`None`) и старые сессии.
- **Готово, когда:** тесты CRUD; после перезапуска список на месте; `cargo clippy -p lumen-shell -p lumen-storage --all-targets -- -D warnings`, `cargo test -p lumen-storage -p lumen-shell`.
- **Зависит от:** — (но раньше `PRISM-3`).

## PRISM-3: выбор аккаунта из интерфейса

**Status: MERGED** (2026-12-04, ветка `p1-prism-3`; влился после PRISM-4, закрывавшего следующий
срез раньше): чип аккаунта `.tab-acct` на строке
вкладки сайдбара (виден на наведении, у вкладки с аккаунтом — всегда) открывает поповер
`#acctPopover`: «Обычная», список аккаунтов из снимка `Accounts`, «＋ новый аккаунт»,
«Управление» (✎/× по строкам). `SelectAccount` назначает аккаунт через `set_tab_container`
(перезагрузка активной вкладки, фоновой — флаг); CRUD: `AddAccount` с автокименем «Аккаунт N»,
`RenameAccount`/`CommitAcctRename` через буфер в shell, `DeleteAccount` снимает аккаунт со
вкладок; команда палитры «Select Account for This Tab»; `#![allow(dead_code)]` сняты. Код
привязки — `crates/chrome/src/model/accounts.rs` (дочерний модуль `model`: сам `model.rs` в
очереди на разрез, поэтому в нём осталась только проводка — +15 строк, записаны в базовой
линии), снимок для хрома — `crates/shell/src/lumen/chrome_accounts.rs`.
При приёмке найдены и починены в том же срезе: (1) источник страницы не следовал за серверским
редиректом — смена аккаунта перезагружала вкладку на ссылку входа (`/login?who=…`), и сервер
вводил девственный jar нового аккаунта под прежним логином; теперь `LoadDone` переводит
`PageSource` на конечный адрес (`follow_redirect`), и адресная строка, история, сессия и
перезагрузка называют документ на экране; (2) пикер назначал встроенный аккаунт как
`Custom(id записи)` — вторую личность с другим ключом партиции и своим jar; теперь через
`from_record_id`, как восстановление сессии; (3) у встроенных аккаунтов был нарисован мёртвый
«×» — скрыт классом `.locked` строки; (4) при повторе 2026-12-04 (дерево с PRISM-4) чип аккаунта
прыгал влево при наведении: кнопка закрытия включалась в раскладку только при наведении и
оказывалась под курсором, и клик по чипу закрывал вкладку — теперь в строке сайдбара «×» всегда
занимает своё место и лишь проявляется при наведении; (5) там же выяснилось, что сам «×» боковой
вкладки не рисовался (пустая кнопка с первой версии построителя строк) — добавлен спрайт. Живая
проверка (классический скин, вертикальный сайдбар,
локальный сервер входа): «Обычная» = alice → «Shopping» (девственный jar) = пусто → вход bob →
«Обычная» = alice → «Shopping» = bob, один cache-busted адрес несёт разные куки; навигация из
адресной строки под аккаунтом; мягкое закрытие → `container=4` в `last_session.db` → перезапуск
восстанавливает вкладку под «Shopping» с куками bob; создание, переименование (✓ и Enter) и
удаление своего аккаунта, удаление аккаунта, который несёт вкладка, возвращает её в «Обычную» с
перезагрузкой. Повтор 2026-12-04 на дереве с PRISM-4 — тот же круг («Shopping» → `GET /
cookie=[]` → bob → alice). Гейт на этом дереве: clippy `lumen-chrome` и `lumen-shell`
`--all-targets -D warnings` чист; `cargo test -p lumen-chrome` и unit-тесты `lumen-shell` по
затронутым модулям зелёные; `scoped-test.sh origin/main` (19 крейтов, дважды — до и после
последних двух правок) — `lumen-chrome` 133/0,
`lumen-shell` 2631/0, 20 849 зелёных, все 24 провала в нетронутых веткой
`lumen-js`/`lumen-paint`/`lumen-driver`/`lumen-layout` — известные красные main (включая
`snapshot_cpu` с той же сигнатурой расхождений 3672/14393/1806) и два нестабильных под
нагрузкой временных теста (`bug660_idle_callback_receives_idle_deadline_instance`,
`deep_chain_with_margins_collapses_through_the_trampoline` — каждый упал в одном прогоне из
двух, отдельно проходят 3/3);
`dump_golden` — 2 унаследованных несовпадения из 12, эталоны не менялись; графический
прогон (`graphic_tests/results/20261204-154829.json`) — 173 теста, 111 прошло, 31 провалён,
ошибок 0, по каждому тесту те же статусы и проценты, что в прогоне этой ветки до правок
(`20261203-172101.json`) и в эталоне машины `20261202-120622.json`. Не входило: скин prism
(PRISM-6/7), изоляция пространства (PRISM-4), режимы
cookie-баннеров (PRISM-8), вставка из буфера в строку переименования.
Догон `main 5c5afcb570` (74 коммита) перед вливанием 2026-12-08: конфликты только в
генерируемых `chrome-contract.md` (перегенерирован из частей) и
`graphic_tests/results/latest.json` (взят из `main`); гейт на слитом дереве —
clippy `lumen-chrome`/`lumen-shell` `--all-targets -D warnings` чист,
`scoped-test.sh origin/main` 20 873 зелёных / 25 провалов (все в
`lumen-js`/`lumen-paint`/`lumen-driver` — вне диффа), `dump_golden` — те же 2
несовпадения из 12; графический прогон (`20261208-183917.json`, `dev-release`
пересобран) — 173 теста: 119 прошло, 11 провалено, 43 должника, «изменений нет»
к прогону `main 01a40cb68f`.
- **Точка входа:** `crates/shell/src/input/keybindings.rs:141` (`KeyCommand::SetTabContainer`), `crates/shell/src/lumen/keyboard.rs:1006` (обработчик), `crates/shell/src/lumen/tabs_cmd.rs:614` (`set_tab_container`); `assets/chrome/chrome.html:240` (`.container-stripe`), `:1453` (статичный пример полоски); `crates/chrome/src/model.rs` (`container_color` — цвет аккаунта в модели вкладки).
- **Сделать:** (1) в `chrome.html` — кнопка на строке вкладки и список: «Обычная», аккаунты, «＋ новый», «Управление»; (2) новые `data-action` (выбрать аккаунт, создать, переименовать, удалить) — `build.rs` сгенерирует варианты `ChromeAction`; (3) в модель хрома — список аккаунтов из хранилища; (4) обработчики: назначить вкладке с перезагрузкой, CRUD (удаление снимает аккаунт со вкладок); (5) новая вкладка всегда без аккаунта; (6) снять `#![allow(dead_code)]` в `containers.rs`; (7) команда палитры.
- **Готово, когда:** на живом окне вкладка меняет аккаунт и после перезагрузки сайт видит другую сессию (вместе с `PRISM-1`); `cargo build -p lumen-chrome` и `cargo test -p lumen-chrome` зелёные; полный прогон графических тестов.
- **Зависит от:** `PRISM-2`.

## PRISM-4: изоляция куков пространства

**Status: MERGED** (2026-12-03, ветка `p1-prism-4`): `TabPartition::Workspace(id)` —
тот же ключ, `ws-<id>`; `TabPartition::resolve(container, workspace)` — аккаунт
всегда сильнее пространства; вкладка без аккаунта в активном пространстве с
включённым тумблером читает его партицию везде, где читалась партиция аккаунта
(jar `<data>/cookies/ws-<id>.db`, ключи Web Storage, каталог IndexedDB, хранилище
и перехватчик SW, суффикс HTTP-кэша). Хранилище — `Workspaces::set_cookie_partition`
(значение — тот же `ws-<id>`). UI — чипы `#workspaceBar`: 🔒/🔓-кнопка тумблера
(смена партиции — как `set_tab_container`: активная вкладка перезагружается,
фоновые — pending_reload) и ✎-кнопка переименования — shell-диалог prompt
(`PageDialog::rename_ws`, `#dialogBox`, Enter — сохранить, Esc — отмена;
автоматизация отвечает как page-prompt). Тесты: `tabs::containers` +5
(приоритет аккаунта, `ws-<id>`-ключи, ключи хранения двух пространств врозь),
`cookie_jars` +1 (приёмка: два изолированных пространства — разные сессии),
`workspaces` +1 (roundtrip тумблера), модель хрома (кнопки на чипе, глиф и
`.isolated` следуют флагу). Живая проверка: 13/13 на локальном сервере
(F7–F9-хук, снятый перед коммитом): общий jar до тумблера, свой jar после,
два изолированных пространства — alpha/beta врозь при переключении F6,
переименование через prompt-диалог, возврат в общий jar при выключении.
Гейт: clippy/storage/chrome/shell `-D warnings`,
scoped-test — известный красный main. Не входило: привязка вкладки к
пространству (PRISM-5 — «пространство вкладки» пока активное),
персистентность списка пространств (WS-DISK в ROADMAP).

- **Точка входа:** `crates/storage/src/workspaces.rs:7` (изоляция названа отдельной задачей), `:32` (`cookie_partition`), `:111` (вставка записи); `crates/storage/src/tab_sessions.rs:68` (`workspace_id` у вкладки сессии); `crates/shell/src/panels/workspace_panel.rs:1` (панель, `bind_workspace_bar`); `assets/chrome/chrome.html:1435` (`.sb-workspaces`).
- **Сделать:** (1) при включённом `cookie_partition` вкладка пространства без аккаунта получает партицию пространства — тот же механизм, что в `PRISM-1`; (2) тумблер изоляции и переименование пространства в меню хрома; (3) хранилище: методы чтения и записи `cookie_partition` и имени.
- **Готово, когда:** тест: два пространства с изоляцией видят разные куки; тумблер и переименование работают на живом окне; clippy и тесты затронутых крейтов.
- **Зависит от:** `PRISM-1`.

## PRISM-5: группы — пространство и сохранение
- **Точка входа:** `crates/shell/src/tabs/groups.rs` (модель), `crates/storage/src/tab_groups.rs:83` (`open_in_memory`), `crates/shell/src/window_mode.rs:359` (shell открывает хранилище в памяти); `crates/shell/src/lumen/tabs_cmd.rs:455` (AddToNewGroup), `:470` (ToggleGroupCollapse), `:484` (RemoveFromGroup); `crates/shell/src/tabs/context_menu.rs:46` (пункты меню).
- **Сделать:** (1) открывать SQLite-хранилище, а не память, по образцу workspaces; (2) в сессию писать `group_id` вкладки и `workspace_id` группы, восстанавливать при старте; (3) действие переименования и пункт меню; (4) в рендере списка показывать группу только в её пространстве.
- **Готово, когда:** после перезапуска группы на месте и видны только в своём пространстве; переименование работает; тесты `lumen-storage` и `lumen-shell`.
- **Зависит от:** —.

## PRISM-6: скин prism

**Status: MERGED** (2026-12-08, ветка `p1-prism-6`): скин `prism` в `SKINS` и
кнопка «Призма» в настройках; вид по умолчанию не меняется. Отступление от
брифа: второго каркаса (`#chromePrism` с собственной рейкой) нет — по решению,
записанному в этом срезе, рейка собрана из существующего сайдбара, поэтому
выбор аккаунта (PRISM-3) и группы (PRISM-5) работают без повторной привязки.
Устройство, замеры и что осталось на PRISM-7 — `docs/state/ROADMAP.md` §PRISM-6
и `docs/how-it-works/subsystems/chrome.md` §Скины хрома. Замена `color-mix()`,
`backdrop-filter`, `clip-path` не понадобилась: сборка `lumen-chrome` приняла
макетные эффекты как есть (`clip-path` на логотипе и маркере пространства,
`color-mix()` в полосе вкладки).
- **Точка входа:** `crates/chrome/src/model.rs:37` (`SKINS`), `:41` (`skin_or_default`), `crates/chrome/src/model/tests.rs:242`; `assets/chrome/skins/deck/{skin.css,root.html}` (образец скина в своей папке; в собранном `chrome.html` его CSS — `:1015`, корень — `:2350`); `crates/shell/src/theme_tokens.rs`; макет — `docs/design/proposals-2026-12/prism-v2.html`, его экран описан в `README.md` §3.
- **Сделать:** (1) корень `#chromePrism`: верхняя линия, рейка слева, вьюпорт, статус-строка; при `data-skin="prism"` классический корень скрыт; (2) рейка строится на существующих `#sbTabs` и `.sb-workspaces`, а не с нуля — решение «расширять сайдбар или строить отдельный узел» принять после чтения `bind_model`; (3) CSS — только разбираемое собственным парсером: `color-mix()`, `backdrop-filter`, `clip-path` из макета подтвердить или заменить; (4) скин лежит в своей папке `assets/chrome/skins/prism/{skin.css,root.html}`, строки в `assets/chrome/parts.txt` — правила `docs/how-it-works/chrome-contract.md` §4.4–4.5; `prism` в `SKINS` и кнопка скина; (5) цвет пространства на каждой вкладке, двухцветное подчёркивание ссылок в скине.
- **Готово, когда:** `cargo test -p lumen-chrome` зелёный; скин переключается и переживает перезапуск; `python graphic_tests/dump_golden.py` и полный прогон с золотыми снимками тем же коммитом.
- **Зависит от:** `PRISM-3`, `PRISM-5` (список должен показать аккаунты и группы).

## PRISM-7: привязки скина

**Status: MERGED** (2026-12-09, ветка `p1-prism-7`): «ЛУЧ» (полоса загрузки,
суммарное время, красная точка блокировок), чип аккаунта рядом с адресом,
`data-tip` с источником у каждого узла скина, четыре команды палитры
(пространства, новое пространство, переименование группы, фокус «0 UI»).
Устройство и замеры — `docs/state/ROADMAP.md` §PRISM-7 и
`docs/how-it-works/subsystems/chrome.md` §Скины хрома. Осталось: счётчик
вкладок у пространства (нужна привязка вкладки к пространству, PRISM-5),
спектр этапов конвейера внутри «ЛУЧа», заголовки групп в рейке, действия
строки вкладки на наведении.

**Визуальный слой (2026-12-09):** верхняя линия, рейка, подвал рейки,
крошки «пространство › аккаунт › вкладка», спектрометр, кнопки и меню
профилей переложены по макету `prism-v2.html` (`skins/prism/{root.html,skin.css}`);
демо-элементы без действия помечены «(demo)». Попутно: `update_workspace_item`
искал иконку и подпись по индексу и писал в текст отступа демо-строки — в
живом окне строки пространств держали демо-имена, теперь поиск по классу;
на строке изолированного пространства — пунктирная метка.
- **Точка входа:** `crates/shell/src/chrome_action.rs` (диспетчер), `crates/chrome/src/model.rs:1268` (`bind_model`), `crates/shell/src/chrome_ui.rs:1119` (подсказки), `crates/shell/src/lumen/palette.rs:163` (образец действия палитры), флаг загрузки вкладки — `UX-LOADING` (`docs/state/ROADMAP.md:1099`).
- **Сделать:** (1) индикатор «ЛУЧ» на флаге загрузки вкладки с суммарным временем; (2) чип аккаунта рядом с адресом; (3) подсказка с источником на каждый элемент; (4) команды палитры: пространства, аккаунты, группы, фокус «0 UI».
- **Готово, когда:** живая проверка всех привязок; графические тесты.
- **Зависит от:** `PRISM-6`.

## PRISM-8: режимы cookie-баннеров
- **Точка входа:** `crates/js/src/cookie_banner.rs:1` (шим сам нажимает «Accept» по селекторам I-don't-care-about-cookies), `crates/storage/src/browser_settings.rs` (образец ключа настроек), секции настроек в `chrome.html` (`data-set`).
- **Сделать:** (1) ключ `cookie_banner_mode`: `reject`, `accept`, `off`; по умолчанию — как назвал владелец; (2) в шиме приоритет кнопок отказа (Reject, Decline и аналоги), затем согласия; (3) счётчик закрытых баннеров в модель хрома; (4) переключатель в настройках; (5) doc-sync: `docs/how-it-works/BROWSER-OVERVIEW.md`, `docs/state/CAPABILITIES.md`.
- **Готово, когда:** тесты выбора кнопки для трёх режимов; живая проверка на трёх–пяти сайтах с баннерами; clippy и тесты затронутых крейтов.
- **Зависит от:** —.

## PRISM-9: вкладка принадлежит пространству
- **Точка входа:** `crates/shell/src/tabs/strip.rs` (`TabEntry`, `visible_indices`), `crates/shell/src/tabs/containers.rs` (`TabPartition::resolve`), `crates/shell/src/lumen/panel_data.rs` (`active_partition`, `partition_for_tab`), `crates/shell/src/lumen/session.rs` + `crates/storage/src/session_store.rs` (`PersistedTab`), `crates/chrome/src/model.rs` (`bind_prism`, `.ws-item`).
- **Решение владельца 2026-12-09:** привязка полная — поле у вкладки, сессия, фильтр рейки, счётчики, группы без сброса, партиция по пространству вкладки. Перенос — пунктом контекстного меню вкладки.
- **Сделать:** (1) `TabEntry.workspace: Option<i64>`, новая вкладка и вкладка из ссылки — пространства родителя/активного; (2) сессия: колонки `workspace`, `group_id` (миграция v3), восстановление открывает пространство активной вкладки; (3) рейка: `visible_indices(workspace)` — чужие вкладки не рисуются, вкладка без пространства видна везде и живёт в партиции активного (PRISM-4); счётчики у строк пространств и «N вкл»; Ctrl+Tab в пределах пространства; (4) `apply_group_rows` больше не сбрасывает `group_id`; (5) `TabPartition` — изоляция пространства вкладки, а не активного; (6) «Перенести в пространство…» в `#tabCtxMenu` → полоса пространств, следующий выбор — адрес; перенос в изолированное пространство перезагружает вкладку.
- **Готово, когда:** вкладки двух пространств не смешиваются в рейке и в Ctrl+Tab, после перезапуска каждая на своём месте с группой и партицией; удалённое пространство оставляет свои вкладки как «без пространства»; гейт скина.
- **Зависит от:** `PRISM-5`, `PRISM-7`.

## PRISM-11: «ЛУЧ» — этапы конвейера и инспектор
- **Точка входа:** `crates/shell/src/load_marks.rs` (`LoadTimings`, новые `LoadStage`/`StageTimes`), `crates/shell/src/page_pipeline.rs` (`parse_and_layout`, `layout_page`, `render_bytes` — замеры), `crates/shell/src/app/user_event.rs` (`LoadDone` — конец сети, `RenderDone` — времена этапов), `crates/chrome/src/model.rs` (`bind_prism`, `.prism-beam`), `assets/chrome/skins/prism/{root.html,skin.css}`, `crates/shell/src/panels/command_palette.rs` + `crates/shell/src/lumen/palette.rs` (команда «Спектр: полный ряд»), `crates/storage/src/browser_settings.rs` (`prism_spectrum_full`).
- **Сделать:** шесть меток СЕТЬ/HTML/CSS/LAYOUT/PAINT/JS в `LoadMarks`; СЕТЬ — от старта навигации до запуска финального конвейера, HTML/CSS/JS/LAYOUT — замеры конвейера (LAYOUT — сумма всех проходов), PAINT — сборка display list; текущий этап публикуется через атомик и перепривязывает хром только на смене; клик по «ЛУЧу» открывает `#prismInspector` (этап/крейт/мс последней загрузки); `#prismStatPhase` читает живой этап; команда палитры разворачивает шесть ячеек и переживает перезапуск.
- **Готово, когда:** живая перезагрузка показывает смену этапа, инспектор — шесть времён; маппинг этапов покрыт тестом `load_marks`; «полный ряд» запоминается.
- **Зависит от:** `PRISM-7`.

## PRISM-12: спектрометр сети на данных журнала
- **Точка входа:** `crates/shell/src/devtools/network_panel.rs` (`NetworkLog`, `NetworkPanel`, `spectro_bars`/`spectro_height_px`), `crates/chrome/src/model.rs` (`ChromeNetworkModel`, `ChromeSpectroBar`, `bind_prism`), `assets/chrome/skins/prism/{root.html,skin.css}`, `crates/shell/src/app/window_event/redraw_requested.rs` (перепривязка на новой ревизии журнала), `crates/shell/src/page_load.rs` (перенос очистки журнала на старт навигации).
- **Сделать:** `#prismSpectro` показывает последние 12 запросов страницы: зелёный столбик — пропущенный, красный — заблокированный щитами, высота — корзина времени ответа (`<50 ms` 5 px … `>1 с` 15 px; без времени — 4 px). Данные — живой `NetworkLog` (тот же, что у панели DevTools), столбики пересобираются только при росте ревизии журнала; клик по спектрометру — `toggle-network`, журнал сети. Очистка журнала переехала со «страницы применена» на старт навигации: прежнее место стирало запросы самой страницы.
- **Готово, когда:** данные из лога совпадают со столбиками, `spectro_bars`/`spectro_height_px` покрыты тестом, клик в центр резолвится в `ToggleNetwork` боевой раскладкой, живая проверка на странице с блокировками.
- **Сделано (2026-12-10):** окно последних `SPECTRO_BARS = 12` запросов, корзины высот (`spectro_height_px`), `NetworkLog::revision`/`NetworkPanel::spectro_bars`; модель `ChromeNetworkModel::spectro` + привязка столбиков в `bind_prism`; `data-action="toggle-network"` на `#prismSpectro`. Тесты: `network_panel` (окно, корзины, красный у блокировки, ревизия переживает очистку), `lumen-chrome` (столбики и пустой журнал), `chrome_layout` (центр боевой раскладки → `ToggleNetwork`). Живая проверка `LUMEN_PRISM_SPECTRO_DEBUG` (временный хук, снят) на локальной странице с двумя рекламными URL и одним своим: журнал сети 5 записей / 3 заблокированы, спектрометр `bars=5 blocked=3`, высоты `[5,4,4,5,4]`; MCP-клик в центр (окно 1936×1048, dpr 1) → `actions=["toggle-network"]`. Заодно: очистка журнала в `page_load.rs` перенесена на старт навигации (прежняя стирала запросы только что применённой страницы — панель DevTools тоже показывала пусто).
- **Зависит от:** `PRISM-7`, `PRISM-11`.

## PRISM-13: вес страницы и разбор тяжести
- **Точка входа:** `crates/core/src/event.rs` (`RequestCompleted`), `crates/network/src/lib.rs` (эмит размера тела), `crates/shell/src/devtools/network_panel.rs` (`NetworkEntry::bytes`, `page_weight_bytes`), `crates/shell/src/page_weight.rs` (порог и подпись), `crates/chrome/src/model.rs` (`ChromePageWeightModel`, `bind_prism`), `crates/shell/src/lumen/hibernation.rs` (`sleep_active_tab`), `assets/chrome/skins/prism/{root.html,skin.css}`.
- **Сделать:** «⚖» в линзе показывает вес страницы (сумма тел ответов текущей загрузки) и «тяж.», если блокирующий JS дольше 500 мс; клик — карточка с «Усыпить вкладку» и «Перезагрузить без кэша». Размер ответа едет из сетевого слоя через `Event::RequestCompleted` в журнал, блокирующий JS — уже замеренный этап JS конвейера (`LoadTimings::stages`).
- **Готово, когда:** сумма веса и порог покрыты тестом, карточка усыпляет вкладку и перезагружает без кэша, живая проверка на тяжёлой странице.
- **Сделано (2026-12-10):** `RequestCompleted` несёт `bytes` (тело на проводе до Content-Encoding), журнал сети хранит его и складывает вес текущей загрузки (`page_weight_bytes`, чистится навигацией), `resource://network` больше не отдаёт `size_bytes: 0`; `page_weight.rs` — порог 500 мс и подпись через `human_bytes`; `ChromePageWeightModel` привязывает `⚖` («1.4 МБ · тяж.») и карточку `#prismWeightCard` с действиями `sleep-tab`/`reload-no-cache`; усыпление — парк в `bg_tabs` + выгрузка в SQLite, перезагрузка — путь Ctrl+F5. Живая проба `scripts/prism13_live_probe.py`: 11/11 на странице 1.5 МБ с блокирующим скриптом 650 мс.
- **Зависит от:** `PRISM-7`, `PRISM-11`, `PRISM-12`.

## После первой итерации

Заводить отдельными строками после решения владельца. На готовом ядре: Peek-карточка ссылки (название, адрес, пространство, аккаунт), бейдж тяжести из Resource Timing, кнопка читалки (`crates/shell/src/reader_view.rs`, сегодня `F9`), тумблер локального ИИ (фича `ai`, `crates/shell/Cargo.toml:50`; кнопка `chrome.html:1726`), счётчик баннеров, метки поиска на полосе прокрутки. Новые подсистемы: превью-миниатюры вкладок (ничего нет), снимок всей страницы из живого окна (есть `captureScreenshot` в `crates/shell/src/lumen/automation.rs:32`), принудительный тёмный режим, политика автозапуска и разрешение (`crates/storage/src/permissions.rs:50` — девять видов, автозапуска нет), озвучка (заготовка `crates/js/src/speech.rs:4`), выжимка ссылки через `crates/ai/src/rag.rs`.

## Ловушки

- `assets/chrome/chrome.html` руками не править: это сборка частей (`parts.txt`), `cargo build -p lumen-chrome` падает при расхождении. Правка вносится в часть под `assets/chrome/{base,skins}`, затем `python scripts/gen_chrome_assets.py`. Старый генератор из `docs/design/lumen-v3_3.html` удалён 2026-12-02.
- Тест `tests.rs:242` перебирает `SKINS`: новый скин обязан попасть в список.
- `docs/how-it-works/BROWSER-OVERVIEW.md` устарел в двух местах: скины `zen` и `deck` названы принадлежащими другой ветке (все шесть в `main`), «около 21 крейта» (под `crates/` 31 манифест).
- В макете внутренние адреса `lumen://…`, в Lumen — `about:…`.
- Аккаунты и пространства должны делить один ключ партиции (`PRISM-1` → `PRISM-4`), иначе получатся две несовместимые системы куков.

## Что не проверено — проверить в начале соответствующего среза

- пауза загрузки: позволяет ли сетевой слой приостановить и продолжить закачку;
- где регистрируется новое действие хрома (кодогенерация `build.rs`) и кнопки скинов в `chrome_action.rs`;
- отдаёт ли `--trace-nav` разбивку по этапам конвейера;
- массовые действия с вкладками, системные уведомления, масштаб по сайту, синхронизация, AV1, настройки новой вкладки.
