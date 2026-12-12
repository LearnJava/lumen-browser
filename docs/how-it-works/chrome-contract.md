# Контракт хрома Lumen

Контракт между файлами дизайна — части `assets/chrome/base/` и `assets/chrome/skins/<name>/`, собираемые в `assets/chrome/chrome.html`, — и движком: что дизайн может показать, чем он может управлять и какие имена для этого зарезервированы. Адресат — автор нового скина (дорожка PRISM) и программист, расширяющий хром.

Директива владельца (2026-12-01, 2026-12-02): контракт — полный список всего, что дизайн может показать и чем может управлять, с описанием каждой возможности простым языком и инструкцией, как ей воспользоваться из дизайна. Появилась новая возможность, которой можно управлять или которую можно вывести на экран, — она попадает в контракт тем же коммитом (раздел 5).

Источник истины — код. Разделы A–I в конце файла генерируются из кода скриптом и заменяются целиком; вручную их не править.

## 1. Как устроен хром

- **Разметка и CSS** — части в `assets/chrome/`: `base/` — общий каркас, `skins/<name>/` — своё у каждого скина. `assets/chrome/parts.txt` задаёт порядок, `python scripts/gen_chrome_assets.py` соединяет части в `assets/chrome/chrome.html` (2408 строк, переводы строк LF). Собранный файл руками не правят: правят часть и запускают сборщик, а `cargo build -p lumen-chrome` падает, если файл разошёлся с частями (`check_assembled` в конце `crates/chrome/build.rs`). Карта: `<head>` и `<style>` — `chrome.html:1`–`:13` → `base/00-head.html`; общий CSS — `:14`–`:971` → `base/10-chrome.css` (в конце — шапка раздела скинов `:950` и общее правило активной кнопки скина `:964`); CSS скинов — `midnight` `:972`–`:983`, `contrast` `:984`–`:995`, `compact` `:996`–`:1003`, `zen` `:1004`–`:1014`, `deck` `:1015`–`:1211` → `skins/<name>/skin.css`; `</style>` и разметка классического корня — `:1212`–`:2342` → `base/20-shell-body.html` (кнопки скинов — `:1941`–`:1946`); собственный корень `deck` — `#chromeDeck`, `:2343`–`:2406` → `skins/deck/root.html`; `default` — базовый CSS без своей папки. Список скинов — `SKINS` (`crates/chrome/src/model.rs:37`). Из устаревших надписей остался только комментарий `crates/shell/src/chrome_preview.rs:4`.
- **Сборка** — `crates/chrome/build.rs` читает файл, проверяет CSS гейтом (CC-3: сборка падает на свойстве или селекторе, которых нет в `lumen-layout`; исключения — раздел I; вызов — `build.rs:47`) и генерирует `ids::*`, `ChromeIds` и `ChromeAction` (`build.rs:97`, запись — `:125`).
- **Рантайм** — `parse_document` (`crates/chrome/src/lib.rs:89`) разбирает документ; `bind_model` (`crates/chrome/src/model.rs:1268`) отражает `ChromeModel` в DOM до каждой раскладки хрома; `dispatch_chrome_action` (`crates/shell/src/chrome_action.rs:168`) исполняет действие.
- **Как документ попадает в программу** — при сборке текст файла зашивается в бинарник: `include_str!` в `crates/shell/src/chrome_preview.rs:17`; окно хрома разбирает его в `crates/shell/src/window_mode.rs:439`. Тесты читают файл с диска (`crates/chrome/src/lib.rs:125`, `:139`, `:185`, `:209`, `:237`, `crates/chrome/src/model/dialog.rs:70`, `crates/chrome/src/model/hang_bar.rs:35`) или включают его (`crates/shell/src/panels/profile_menu.rs:284`). Это все места, которых касается изменение пути или способа сборки файла (§4.5).
- **Скины** — смена идёт через `apply_chrome_skin` (`chrome_action.rs:138`): меняется атрибут `body[data-skin]`, id сохраняется в настройках, делается одна перераскладка. Документ не перезагружается — переключение уже происходит на лету.

## 2. Правила для автора дизайна

Директива владельца (2026-12-01): дизайн пишется отдельно от кода движка, по правилам, которые учитывают все особенности браузера — настройки, отображение, управление.

1. **Дизайн только объявляет, движок исполняет.** В файле дизайна нет программного кода. Хотите что-то показать — узел с `id` и привязка (4.1); хотите чем-то управлять — элемент с `data-action` (4.2). Узел без привязки ничего не покажет, действие без обработчика не сработает.
2. **Все состояния приходят из модели.** Дизайн не хранит состояние сам: Rust пишет в узлы атрибуты, классы, текст и списки (разделы A, D, G), скин реагирует селекторами.
3. **Управлять и показывать можно только то, что есть в контракте.** Действия — раздел B, их параметры — C, настройки — H, CSS-переменные — E, описания — 5.1. Возможности в контракте нет — её сначала добавляет программист, и она приходит в контракт вместе с описанием (раздел 5).
4. **Только то, что браузер умеет отображать.** CSS дизайна проходит гейт CC-3: `cargo build -p lumen-chrome` падает на свойстве или селекторе, которых нет в движке (исключения — раздел I). Что умеет движок — `docs/state/CAPABILITIES.md` (единственный источник) и `docs/state/CSS-SPECS.md`.
5. **Плавность — без скриптов.** `transition` и `@keyframes` в CSS скина работают сами: при каждой перераскладке хрома планировщик сравнивает стили узлов (`crates/shell/src/chrome_ui.rs:341`). Интерполируются `opacity`, `transform`, `color`, `background-color`, `height` (`crates/engine/layout/src/animation.rs:44`); `width` — нет; обработки `@starting-style` в хроме нет (`chrome_ui.rs:344`), поэтому появление и исчезание узлов не анимируются. Циклы, пружины и инерция — драйвер в shell, задача программиста. Проверено по коду, живьём не измерялось.
6. **Подсказка у каждого элемента управления** — требование владельца к дизайну. Атрибут `data-tip`, запасные — `aria-label`, затем `title` (`crates/shell/src/chrome_ui.rs:1129`).
7. **Внутренние виды общие.** История, закладки и настройки живут в классической разметке: скин со своим корнем показывает классический каркас, пока такой вид открыт (образец — `model.rs:1301`).
8. **Один дизайн — своя папка, переключение на лету** — раздел 4.5.
9. **Хром не отнимает и не перекрывает окно сайта.** Полосы скина (шапка, `film`/`dock` у `deck`) лежат вне прямоугольника `#contentArea`/`#contentAreaDeck` и не рисуются поверх него; при заданном `--viewport` shell добирает окну высоту по живому прямоугольнику хрома (`crates/shell/src/chrome_ui.rs` — `corrected_window_size`), поэтому страница всегда получает ровно запрошенный вьюпорт (BUG-1878).

## 3. Четыре вида точек входа

| Вид | Кто объявляет | Кто использует | Что это даёт дизайну |
|---|---|---|---|
| `id="…"` | разметка | кодогенерация → `ids::…`, поиск `find_by_id` | узел, в который Rust пишет состояние (раздел F) |
| Атрибут состояния — `data-theme`, `data-layout`, … | Rust пишет | CSS селектором | дизайн реагирует селекторами (раздел A) |
| `data-action="…"` и параметры `data-*` | разметка | кодогенерация → `ChromeAction`, диспетчер | элемент управления (разделы B, C) |
| Разметка, которую Rust строит сам | Rust | — | можно только стилизовать по классам (раздел D) |

## 4. Правила расширения

### 4.1 Показать новую деталь

1. В части разметки (4.5) — узел с `id`, затем `python scripts/gen_chrome_assets.py`. Для повторяющихся узлов — `data-testid` или класс: по ним ищут `find_by_attr` (`model.rs:3545`) и `find_by_class` (`model.rs:3582`).
2. Поле в `ChromeModel` (`model.rs:51`) или во вложенной структуре (раздел G); заполнить его в снимке `chrome_model_snapshot` (`crates/shell/src/chrome_ui.rs:428`).
3. Привязка: функция `bind_*` в `model.rs` по образцу соседних и вызов из `bind_model`; для списков — `reconcile_row_list` (`model.rs:2877`).
4. Гейт по матрице `docs/how-to-work/commands.md`. Как минимум `cargo build -p lumen-chrome` (новый `id` попадает в кодогенерацию) и `cargo test -p lumen-chrome`; если правка двигает пиксели — полный `python graphic_tests/run.py --continue-on-fail` с обновлёнными золотыми снимками.
5. Перегенерировать приложение и добавить описание возможности (раздел 5).

### 4.2 Добавить действие

1. В части разметки (4.5) — `data-action="new-name"` и параметры `data-*` на том же элементе, затем `python scripts/gen_chrome_assets.py`.
2. `cargo build -p lumen-chrome` создаёт вариант `ChromeAction::NewName` (имя — `to_pascal_case`, `crates/chrome/src/gate.rs:182`).
3. Ветка в `dispatch_chrome_action` (`chrome_action.rs:168`). Параметры читаются у нажатого узла: `doc.get(nid).get_attr("data-…")`.
4. Клавиатура и палитра — вне этого контракта: `KeyCommand` (`crates/shell/src/input/keybindings.rs`) и `PaletteAction` (`crates/shell/src/lumen/palette.rs`).
5. Гейт: `cargo clippy -p lumen-shell --all-targets -- -D warnings`, `cargo test -p lumen-shell`; пиксели — графические тесты.
6. Перегенерировать приложение и добавить описание возможности (раздел 5).

### 4.3 Добавить настройку

Цепочка (`docs/tasks/PRISM.md:23`): ключ в `crates/storage/src/browser_settings.rs` (сеттер `set_<ключ>`, раздел H) → снимок `chrome_model_snapshot` (`chrome_ui.rs:428`) → поле модели (раздел G) → привязка (4.1) → действие (4.2). Раздел страницы настроек — контейнер с `data-set="…"` в `base/20-shell-body.html`. Образец — `translate_language`.

### 4.4 Добавить скин

1. Новая папка `skins/<name>/` с файлом `skin.css` — раздел `/* ── «Название» */` с блоками `body[data-skin="name"]`; строка `skins/<name>/skin.css` в `parts.txt` после предыдущего скина (сегодня порядок `midnight`, `contrast`, `compact`, `zen`, `deck` — в собранном файле `chrome.html:972`–`:1211`). Если разметка отличается — там же `root.html` с корнем по образцу `#chromeDeck` (`chrome.html:2350`) и его строка в `parts.txt` перед `base/90-tail.html` (образец — папка `skins/deck/`).
2. Строка-селектор в общем правиле активной кнопки (`base/10-chrome.css`, в собранном файле `chrome.html:964`–`:968`) и сама кнопка рядом с остальными (`base/20-shell-body.html`, `:1941`–`:1946`): `data-action="set-skin" data-skin="name"` (обработчик — `chrome_action.rs:1056`).
3. Запустить `python scripts/gen_chrome_assets.py`; добавить `name` в `SKINS` (`model.rs:37`), иначе кнопка скина вернёт `default` (`skin_or_default`, `model.rs:41`).
4. Тест перебирает `SKINS` (`crates/chrome/src/model/tests.rs:242`).
5. Doc-sync (`docs/how-to-work/doc-sync.md`): `docs/state/CAPABILITIES.md`, `docs/how-it-works/subsystems/chrome.md`.

Два «умолчания» у скина: настройка без значения даёт `deck` (`DEFAULT_SKIN`, `crates/storage/src/browser_settings.rs:75`), неизвестное или пустое имя — `default` (`skin_or_default`, `model.rs:41`).

### 4.5 Где живут файлы скина

Директива владельца (2026-12-01): каждый скин — свой файл в своей папке. Сделано 2026-12-02 (срез `CHROME-PARTS`):

| Часть | Содержимое |
|---|---|
| `assets/chrome/parts.txt` | порядок частей, по одной в строке |
| `assets/chrome/base/00-head.html` | `<head>` и открывающий `<style>` |
| `assets/chrome/base/10-chrome.css` | общий CSS |
| `assets/chrome/skins/<name>/skin.css` | CSS скина |
| `assets/chrome/skins/<name>/root.html` | свой корень, если разметка отличается (сегодня — только `deck`) |
| `assets/chrome/base/20-shell-body.html` | `</style>`, `</head>`, `<body>` и разметка классического корня |
| `assets/chrome/base/90-tail.html` | `</body>`, `</html>` |
| `assets/chrome/chrome.html` | документ, соединённый из частей |

1. Части — непрерывные отрезки прежнего файла. `chrome.html` получается соединением частей в порядке `parts.txt` и остаётся в дереве: его читают сборка, зашивка в бинарник, тесты и скрипты (§1).
2. Правка вносится в часть, затем запускается `python scripts/gen_chrome_assets.py`. Сборка сверяет: `cargo build -p lumen-chrome` падает, если `chrome.html` не равен соединению частей, а `--check` у сборщика даёт код 1. Прежний генератор из `docs/design/lumen-v3_3.html` заменён этим сборщиком.
3. Новый скин — папка `skins/<name>/` (`skin.css` обязателен) и строки в `parts.txt`; кнопка, селектор активной кнопки и `SKINS` — как в 4.4.
4. Приёмка переезда выполнена 2026-12-02: соединённый из частей документ побайтово равен `chrome.html` до переезда (193 974 байт); после этого в файле сменили только шапку — четыре строки комментария. `id`, действия и пиксели не изменились.
5. Макеты — ещё не скины: новая итерация дизайна — новый файл, прежние не меняются (директива владельца 2026-12-01); лежат в `docs/design/proposals-<год>-<месяц>/`.

### 4.6 Что ломает контракт

- Править `chrome.html` руками или забыть сборщик после правки части: сборка упадёт на расхождении, а правка в `chrome.html` пропадёт при следующей сборке.
- Переименовать или убрать `id`, атрибут или класс из разделов A, D, F: привязка или поиск молча перестанут срабатывать.
- Убрать последний `data-action="…"` из разметки: вариант исчезает из кодогенерации.
- CSS вне гейта (`build.rs:47`) или `id`, превращающийся в ключевое слово Rust (`build.rs:135`): сборка не пройдёт.
- Полоса скина, отнимающая высоту у `#contentArea` или рисующаяся поверх неё: при заданном `--viewport` страница обязана получать запрошенный вьюпорт целиком, иначе ломаются калибровка графических тестов и контракт `--viewport` (BUG-1878).

## 5. Как пополняется контракт

Директива владельца (2026-12-01, 2026-12-02): появилась в браузере возможность, которой можно управлять или которую можно вывести на экран, — в тот же коммит она попадает в контракт с описанием, как это сделать из дизайна.

1. **Кто добавил — тот и описал.** Коммит, добавивший или изменивший точку входа, тем же коммитом проходит нужное правило (4.1–4.4); если правилась часть дизайна — запускает `python scripts/gen_chrome_assets.py`; запускает `python scripts/gen_chrome_contract.py` — приложение A–I пересобирается из кода — и добавляет запись в 5.1. Как doc-sync (`docs/how-to-work/doc-sync.md`).
2. **Описание к каждой возможности** — строка в файле заметок `docs/how-it-works/chrome-contract-notes.tsv`: вид, имя и текст через табуляцию. Виды: `action` (действие из `data-action`, попадает в раздел B), `id` (значение `id`, F), `attr` (атрибут, который Rust пишет или читает, A), `set` (раздел настроек из `data-set`, H) и `setting` (ключ снимка настроек, H). Текст — простым языком, без названий функций: для чего возможность и что в узле окажется (текст, число, список) или что делает действие. Требование владельца: объяснять так, чтобы было понятно не программисту. Как воспользоваться из дизайна: для действия — готовый элемент в колонке B «Как из дизайна»; для показа — узел с этим `id` и колонка F «Rust пишет в узел»; для настройки — раздел `data-set` и ключ в H.
3. **Порог.** `--check` считает возможности без описания и сравнивает с числом в строке `# без описания допускается: N` в начале файла заметок; больше N — код 1. Порог опускают по мере заполнения и не поднимают: новая возможность без строки-описания ломает проверку. Заметка, у которой в коде не осталось носителя, — тоже код 1: её удаляют вместе с возможностью. Описание требуется только для `id` со ссылкой в Rust; узел без привязки дизайнер только стилизует, пользоваться из него нечем.
4. `python scripts/gen_chrome_contract.py --check` выходит с кодом 1, если приложение устарело или заметок без описания больше порога. С 2026-12-02 `--check` выполняется на сервере после каждой отправки (workflow «Chrome contract», `.github/workflows/chrome-contract.yml`; решение владельца).
5. Разделы 1–5.1 пишутся вручную; перед правкой по указателю строку сверить поиском.

### 5.1 Описания возможностей

Короткие описания существующих возможностей — по одной строке в файле заметок (раздел 5, правило 2); в приложении они стоят в колонке «Для чего». С 2026-12-02 порог равен нулю: все возможности, которые есть в коде, описаны. Здесь — образцы на случай, когда одной строки мало: несколько сущностей, работающих вместе.

Новые записи добавляются в начало списка.

- **Инспектор конвейера (PRISM-11).** Для чего: пользователь видит, где задерживается загрузка, и в каком крейте она стоит. Как из дизайна: «ЛУЧ» `<div id="prismBeam" data-action="toggle-prism-inspector">` открывает панель `#prismInspector` (класс `show`), в ней шесть строк — этап, крейт и миллисекунды последней загрузки (`#piNetMs`…`#piJsMs`); текущий этап показан в `#prismStatPhase` и в `#prismInspNow`. Шесть ячеек `.pb-stage` в полном ряду «ЛУЧа» появляются по классу `full`; включаются командой палитры «Спектр: полный ряд» и запоминаются в настройках. Образец — `assets/chrome/skins/prism/root.html`.

- **Смена скина (действие `set-skin`).** Для чего: пользователь выбирает оформление хрома; выбор применяется сразу и запоминается. Как из дизайна: кнопка `<button data-action="set-skin" data-skin="zen">`, где `zen` — имя из `SKINS` (`crates/chrome/src/model.rs:37`). Реакция дизайна: селектор `body[data-skin="zen"]`; активная кнопка подсвечивается общим правилом `chrome.html:964`. Образец — кнопки `chrome.html:1941`–`:1946`.

## Приложение

<!-- BEGIN GENERATED: scripts/gen_chrome_contract.py -->
### A. Атрибуты состояния

Что Rust пишет в DOM и что читает CSS. «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`; полные списки значений — в коде по указанным местам.

| Атрибут | Для чего | Значения | Rust | Селекторов в CSS |
|---|---|---|---|---|
| `aria-expanded` | Признак «раскрыто или свёрнуто» для вспомогательных технологий | `false`, `true` | пишет `model.rs:3253` | — |
| `aria-label` | Подпись элемента для вспомогательных технологий; запасная подсказка | `Аккаунт вкладки`, `Восстановить вкладку`, `Закрыть вкладку`, `Изоляция куков пространства`, `Обновить`, `Остановить`, `Отозвать`, `Переименовать аккаунт`, `Переименовать пространство`, `Удалить`, `Удалить аккаунт`, `Удалить закладку` (+3) | пишет `model.rs:1499` | — |
| `aria-selected` | Признак выбранной вкладки для вспомогательных технологий | `false`, `true` | пишет `model.rs:3834` | — |
| `checked` | Отметка включённого флажка или переключателя | — | пишет `model.rs:2706`; удаляет `model.rs:2708` | — |
| `data-acct-id` | Идентификатор аккаунта | — | пишет `model/accounts.rs:128` | — |
| `data-acct-tab` | Вкладка, для которой открыт список аккаунтов | — | пишет `model/accounts.rs:78` | — |
| `data-action` | Действие, которое элемент вызывает при клике (раздел B) | `archive-dismiss`, `archive-restore`, `close-tab`, `delete-account`, `delete-bookmark`, `delete-saved-login`, `delete-workspace`, `omni-go`, `open-bookmark`, `open-history-entry`, `open-knowledge-entry`, `open-tab-accounts` (+15) | пишет `model.rs:1615`; ищет узел со значением `reload` | — |
| `data-archive-id` | Идентификатор записи в архиве у кнопок панели архива | — | пишет `model.rs:2908` | — |
| `data-blocked` | На странице были блокировки: у «ЛУЧа» красная точка | `false`, `true` | пишет `model.rs:3371` | 1 |
| `data-bm-folder` | Папка закладки | — | пишет `model.rs:1750` | — |
| `data-bm-url` | Адрес закладки | — | пишет `model.rs:1773` | — |
| `data-cp-index` | Номер строки в палитре команд | — | пишет `model.rs:2130` | — |
| `data-deck-blank` | Признак пустой вкладки в «Колоде» | — | пишет `model.rs:1448`; удаляет `model.rs:1450` | 1 |
| `data-deck-cards` | Признак открытого обзора вкладок «Колоды» | — | пишет `model.rs:1438`; удаляет `model.rs:1440` | 2 |
| `data-deck-zen` | Признак режима «дзен» в «Колоде» | — | пишет `model.rs:1443`; удаляет `model.rs:1445` | 2 |
| `data-dl` | Действие кнопки в панели загрузок (например clear — очистить список) | — | пишет `model.rs:2841` | — |
| `data-dl-id` | Идентификатор загрузки | — | пишет `model.rs:2804` | — |
| `data-group-id` | Идентификатор группы вкладок | — | пишет `model.rs:3252` | — |
| `data-hist-title` | Заголовок записи истории | — | пишет `model.rs:1655` | — |
| `data-hist-url` | Адрес записи истории | — | пишет `model.rs:1616` | — |
| `data-kn-url` | Адрес, который откроет строка панели «Знания» | — | пишет `model.rs:1711` | — |
| `data-lang` | Код языка у переключателя в списке языков (перевод или орфография) | — | пишет `model.rs:1990` | — |
| `data-layout` | Раскладка вкладок: vertical — сайдбар, horizontal — полоса сверху | `horizontal`, `vertical` | на `<body>` при старте: `vertical`; пишет `model.rs:1423` | 4 |
| `data-loading` | Идёт навигация: «ЛУЧ» чертит полосу анимацией | `false`, `true` | пишет `model.rs:3370` | 1 |
| `data-login-origin` | Адрес сайта в предложении сохранить пароль | — | пишет `model.rs:1882` | — |
| `data-login-user` | Имя пользователя в предложении сохранить пароль | — | пишет `model.rs:1883` | — |
| `data-page-ctx` | Какой пункт меню страницы: браузер ставит на кнопки меню, которое создаёт сам | — | пишет `model.rs:2426` | — |
| `data-perm-kind` | Вид разрешения: камера, микрофон и другие | — | пишет `model.rs:1922` | — |
| `data-perm-origin` | Адрес сайта в списке разрешений | — | пишет `model.rs:1921` | — |
| `data-profile` | Профиль, для которого показан интерфейс: personal, work, anonymous, guest | `anonymous`, `guest`, `personal`, `work` | на `<body>` при старте: `personal`; пишет `model.rs:1430`; удаляет `model.rs:1431` | 17 |
| `data-read-later-id` | Идентификатор страницы «Читать позже» | — | пишет `model.rs:2594` | — |
| `data-sc-index` | Номер строки в списке сочетаний клавиш | — | пишет `model.rs:2628` | — |
| `data-site` | Адрес сайта в настройках: данные сайтов, разрешения | — | пишет `model.rs:2006` | — |
| `data-skin` | Выбранное оформление (одно из SKINS); на body — активный скин | `compact`, `contrast`, `deck`, `midnight`, `prism`, `zen` | пишет `model.rs:1435`; удаляет `model.rs:1434` | 220 |
| `data-spell-lang` | Язык проверки орфографии | — | пишет `model.rs:1958` | — |
| `data-sugg-idx` | Номер подсказки в выпадающем списке адресной строки | — | пишет `model.rs:2729` | — |
| `data-tab-id` | Идентификатор вкладки | — | пишет `model.rs:3434` | — |
| `data-testid` | Метка элемента для тестов и поиска; на показ не влияет | — | ищет узел со значением `workspace-switcher` | — |
| `data-theme` | Тема: light или dark | `dark`, `light` | на `<body>` при старте: `light`; пишет `model.rs:1422` | 25 |
| `data-tip` | Подсказка элемента при наведении; запасная — aria-label, затем title | — | пишет `model.rs:3404` | — |
| `data-view` | Открытый внутренний вид: page, history, bookmarks, settings | `bookmarks`, `history`, `knowledge`, `page`, `settings` | пишет `model.rs:1456` | 18 |
| `data-ws-id` | Идентификатор пространства | — | пишет `model.rs:2479` | — |
| `href` | Адрес ссылки или значка (у SVG-значка — #i-…) | `#i-pause`, `#i-play` | пишет `model.rs:1678` | — |
| `placeholder` | Подсказка в пустом поле ввода; «Призма» ставит текст макета | — | пишет `model.rs:3600` | — |
| `role` | Роль элемента для вспомогательных технологий, например tab | `button`, `tab` | пишет `model.rs:3250` | — |
| `selected` | Отметка выбранного пункта в списке | — | пишет `model.rs:2698`; удаляет `model.rs:2700` | — |
| `src` | Адрес картинки | — | пишет `model.rs:2346` | — |
| `title` | Подсказка элемента; у вкладки — «Гибернирована» | `Гибернирована`, `Развернуть группу`, `Свернуть группу` | пишет `model.rs:3260` | — |
| `value` | Значение поля ввода | — | пишет `model.rs:2098` | — |

### B. Действия (`data-action`)

Клик по элементу с `data-action` уходит в `dispatch_chrome_action` (`crates/shell/src/chrome_action.rs`). «Параметры» — другие `data-*` на том же элементе в разметке; «Читает» — атрибуты, которые читает ветка обработчика и методы, которые она вызывает в том же файле (эвристика по тексту). «Создаёт Rust» — число мест, где `set_attr` ставит это действие на узел, построенный в рантайме. «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`; «Как из дизайна» — атрибуты, которые ставят на элемент управления (первые четыре параметра).

| Действие | Для чего | Как из дизайна | Вариант | Строки в chrome.html | Параметры | Читает | Обработчики в Rust | Создаёт Rust |
|---|---|---|---|---|---|---|---|---|
| `access-set-cursor` | Задать размер курсора мыши: обычный, большой или огромный (специальные возможности) | `<… data-action="access-set-cursor" data-value>` | `ChromeAction::AccessSetCursor` | L2784, L2785, L2786 | `data-value` | — | `chrome_action.rs:1190` | — |
| `access-set-font` | Задать масштаб шрифта интерфейса: от 0.8× до 2× (специальные возможности) | `<… data-action="access-set-font" data-value>` | `ChromeAction::AccessSetFont` | L2775, L2776, L2777 (+2) | `data-value` | `data-value` | `chrome_action.rs:1190:1196` | — |
| `access-toggle-colors` | Включить или выключить принудительные цвета | `<… data-action="access-toggle-colors">` | `ChromeAction::AccessToggleColors` | L2782 | — | — | `chrome_action.rs:1217` | — |
| `access-toggle-motion` | Включить или выключить уменьшение анимации | `<… data-action="access-toggle-motion">` | `ChromeAction::AccessToggleMotion` | L2781 | — | — | `chrome_action.rs:1213` | — |
| `add-account` | Создать новый аккаунт | `<… data-action="add-account">` | `ChromeAction::AddAccount` | L1917 | — | — | `chrome_action.rs:1006` | — |
| `add-workspace` | Создать новое пространство | `<… data-action="add-workspace" data-tip>` | `ChromeAction::AddWorkspace` | L1884, L2625, L2977 | `data-tip` | — | `chrome_action.rs:951` | — |
| `archive-card` | Зарезервировано для карточки «прочитать позже» в закладках — действие пока не работает | `<… data-action="archive-card">` | `ChromeAction::ArchiveCard` | L2350, L2351 | — | — | `chrome_action.rs:1564` | — |
| `archive-dismiss` | Удалить вкладку из архива | `<… data-action="archive-dismiss">` | `ChromeAction::ArchiveDismiss` | L2615 | — | `data-archive-id` | `chrome_action.rs:403` | 1 |
| `archive-restore` | Восстановить вкладку из архива и убрать её из списка | `<… data-action="archive-restore">` | `ChromeAction::ArchiveRestore` | L2614 | — | `data-archive-id` | `chrome_action.rs:392` | 1 |
| `bookmark-current-page` | Добавить текущую страницу в закладки (та же кнопка, что Ctrl+D) | `<… data-action="bookmark-current-page">` | `ChromeAction::BookmarkCurrentPage` | L2070 | — | — | `chrome_action.rs:1438` | — |
| `bookmark-history-entry` | Добавить запись истории в закладки | `<… data-action="bookmark-history-entry">` | `ChromeAction::BookmarkHistoryEntry` | L2313, L2315, L2319 (+2) | — | `data-hist-title`, `data-hist-url` | `chrome_action.rs:604` | — |
| `cancel-acct-rename` | Отменить переименование аккаунта | `<… data-action="cancel-acct-rename">` | `ChromeAction::CancelAcctRename` | L1914 | — | — | `chrome_action.rs:1056` | — |
| `capture-page-shot` | Снимок страницы у «📷» в линзе «Призмы»: PNG на диск и просмотр в новой вкладке | `<… data-action="capture-page-shot" data-tip>` | `ChromeAction::CapturePageShot` | L2981 | `data-tip` | — | `chrome_action.rs:1508` | — |
| `check-for-updates` | Проверить наличие обновлений браузера сейчас | `<… data-action="check-for-updates">` | `ChromeAction::CheckForUpdates` | L2385 | — | — | `chrome_action.rs:380`; `update_ui.rs:354` | — |
| `clear-autofill` | Удалить все сохранённые подсказки автозаполнения и банковские карты | `<… data-action="clear-autofill">` | `ChromeAction::ClearAutofill` | L2477 | — | — | `chrome_action.rs:779` | — |
| `clear-console` | Очистить журнал консоли разработчика | `<… data-action="clear-console">` | `ChromeAction::ClearConsole` | L2548 | — | — | `chrome_action.rs:506` | — |
| `clear-history` | Удалить всю историю посещений и сохранённые сведения о сайтах | `<… data-action="clear-history">` | `ChromeAction::ClearHistory` | L2308 | — | — | `chrome_action.rs:636` | — |
| `clear-network` | Очистить журнал сетевых запросов | `<… data-action="clear-network">` | `ChromeAction::ClearNetwork` | L2558 | — | — | `chrome_action.rs:467` | — |
| `clear-site-data` | Удалить данные выбранного сайта: cookie, кэш, хранилища | `<… data-action="clear-site-data" data-site>` | `ChromeAction::ClearSiteData` | L2486 | `data-site` | `data-site` | `chrome_action.rs:763` | — |
| `close-link-peek` | Закрыть Peek-карточку ссылки (та же кнопка, что Esc) | `<… data-action="close-link-peek" data-tip>` | `ChromeAction::CloseLinkPeek` | L3001 | `data-tip` | — | `chrome_action.rs:1468` | — |
| `close-modal` | Закрыть открытый диалог: сертификат, печать, горячие клавиши, специальные возможности | `<… data-action="close-modal">` | `ChromeAction::CloseModal` | L2711, L2716, L2741 (+10) | — | — | `chrome_action.rs:1156` | — |
| `close-note` | Закрыть просмотр заметки | `<… data-action="close-note">` | `ChromeAction::CloseNote` | L2700 | — | — | `chrome_action.rs:471` | — |
| `close-palette` | Закрыть палитру команд | `<… data-action="close-palette">` | `ChromeAction::ClosePalette` | L2642 | — | — | `chrome_action.rs:1148` | — |
| `close-right-sidebar` | Закрыть боковую панель справа (ИИ-помощник или веб-панель) | `<… data-action="close-right-sidebar">` | `ChromeAction::CloseRightSidebar` | L2844 | — | — | `chrome_action.rs:1252` | — |
| `close-tab` | Закрыть вкладку | `<… data-action="close-tab">` | `ChromeAction::CloseTab` | L1933, L1940, L1947 (+8) | — | `data-tab-id` | `chrome_action.rs:840` | 4 |
| `commit-acct-rename` | Сохранить новое имя аккаунта | `<… data-action="commit-acct-rename">` | `ChromeAction::CommitAcctRename` | L1913 | — | — | `chrome_action.rs:1044` | — |
| `compat-chip-dismiss` | Скрыть плашку «Сайт работает не так?» (не показывать её неделю) | `<… data-action="compat-chip-dismiss">` | `ChromeAction::CompatChipDismiss` | L2067 | — | — | `chrome_action.rs:1321` | — |
| `compat-chip-open` | Открыть панель с шагами починки сайта (по плашке «Сайт работает не так?») | `<… data-action="compat-chip-open">` | `ChromeAction::CompatChipOpen` | L2067 | — | — | `chrome_action.rs:1320` | — |
| `compat-details` | Показать подробности об исправлениях совместимости для сайта | `<… data-action="compat-details">` | `ChromeAction::CompatDetails` | L2142 | — | — | `chrome_action.rs:1308` | — |
| `compat-disable-reload` | Выключить исправления совместимости для сайта и перезагрузить страницу | `<… data-action="compat-disable-reload">` | `ChromeAction::CompatDisableReload` | L2143 | — | — | `chrome_action.rs:1324` | — |
| `compat-handoff` | Открыть эту страницу в другом браузере — адрес передаётся один раз | `<… data-action="compat-handoff">` | `ChromeAction::CompatHandoff` | L2150 | — | — | `chrome_action.rs:1318` | — |
| `compat-nocache` | Перезагрузить страницу, загрузив всё заново без кэша | `<… data-action="compat-nocache">` | `ChromeAction::CompatNocache` | L2148 | — | — | `chrome_action.rs:1314` | — |
| `compat-report` | Открыть форму сообщения о проблеме с сайтом (сначала покажет, что войдёт в отчёт) | `<… data-action="compat-report">` | `ChromeAction::CompatReport` | L2151 | — | — | `chrome_action.rs:1319` | — |
| `compat-reset` | Сбросить данные сайта: cookie, кэш, хранилища, разрешения (сначала покажет предупреждение) | `<… data-action="compat-reset">` | `ChromeAction::CompatReset` | L2149 | — | — | `chrome_action.rs:1315` | — |
| `compat-reset-cancel` | Отменить сброс данных сайта | `<… data-action="compat-reset-cancel">` | `ChromeAction::CompatResetCancel` | L2155 | — | — | `chrome_action.rs:1317` | — |
| `compat-reset-confirm` | Удалить данные сайта и перезагрузить страницу | `<… data-action="compat-reset-confirm">` | `ChromeAction::CompatResetConfirm` | L2155 | — | — | `chrome_action.rs:1316` | — |
| `compat-worked-no` | Ответить «нет» на вопрос «Заработало?» — покажет следующие шаги | `<… data-action="compat-worked-no">` | `ChromeAction::CompatWorkedNo` | L2159 | — | — | `chrome_action.rs:1323` | — |
| `compat-worked-yes` | Ответить «да» на вопрос «Заработало?» — браузер запомнит, что помогло | `<… data-action="compat-worked-yes">` | `ChromeAction::CompatWorkedYes` | L2159 | — | — | `chrome_action.rs:1322` | — |
| `copy-history-entry` | Скопировать ссылку из записи истории | `<… data-action="copy-history-entry">` | `ChromeAction::CopyHistoryEntry` | L2313, L2315, L2319 (+2) | — | `data-hist-url` | `chrome_action.rs:621` | — |
| `cycle-cookie-banner-mode` | Переключить режим cookie-баннеров: отклонять → принимать → ничего не делать (сохраняется в настройках) | `<… data-action="cycle-cookie-banner-mode">` | `ChromeAction::CycleCookieBannerMode` | L2426 | — | — | `chrome_action.rs:1535` | — |
| `cycle-print-orientation` | Переключить ориентацию бумаги: книжная или альбомная (в диалоге печати) | `<… data-action="cycle-print-orientation">` | `ChromeAction::CyclePrintOrientation` | L2815 | — | — | `chrome_action.rs:420` | — |
| `deck-next` | В оформлении deck перейти к следующей вкладке | `<… data-action="deck-next">` | `ChromeAction::DeckNext` | L2885 | — | — | `chrome_action.rs:1408` | — |
| `deck-prev` | В оформлении deck перейти к предыдущей вкладке | `<… data-action="deck-prev">` | `ChromeAction::DeckPrev` | L2884 | — | — | `chrome_action.rs:1407` | — |
| `delete-account` | Удалить аккаунт и снять его со вкладок | `<… data-action="delete-account" data-acct-id>` | `ChromeAction::DeleteAccount` | L1902, L1908 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:1060` | 1 |
| `delete-autofill-entry` | Удалить одну сохранённую подсказку автозаполнения | `<… data-action="delete-autofill-entry" data-af-field data-af-origin data-af-value>` | `ChromeAction::DeleteAutofillEntry` | L2476 | `data-af-field`, `data-af-origin`, `data-af-value` | `data-af-field`, `data-af-origin`, `data-af-value` | `chrome_action.rs:715` | — |
| `delete-bookmark` | Удалить закладку | `<… data-action="delete-bookmark">` | `ChromeAction::DeleteBookmark` | L2347, L2348, L2349 (+1) | — | `data-bm-url` | `chrome_action.rs:797` | 1 |
| `delete-history-entry` | Удалить запись из истории посещений | `<… data-action="delete-history-entry">` | `ChromeAction::DeleteHistoryEntry` | L2313, L2315, L2319 (+2) | — | `data-hist-url` | `chrome_action.rs:627` | — |
| `delete-saved-card` | Удалить сохранённую банковскую карту | `<… data-action="delete-saved-card" data-card-last4>` | `ChromeAction::DeleteSavedCard` | L2476 | `data-card-last4` | `data-card-last4` | `chrome_action.rs:772` | — |
| `delete-saved-login` | Удалить сохранённый пароль для сайта | `<… data-action="delete-saved-login" data-login-origin data-login-user>` | `ChromeAction::DeleteSavedLogin` | L2470 | `data-login-origin`, `data-login-user` | `data-login-origin`, `data-login-user` | `chrome_action.rs:707` | 1 |
| `delete-workspace` | Удалить пространство (последнее удалить нельзя) | `<… data-action="delete-workspace">` | `ChromeAction::DeleteWorkspace` | L2624 | — | `data-ws-id` | `chrome_action.rs:901` | 1 |
| `dialog-cancel` | Нажать «Отмена» в диалоговом окне, показанном страницей | `<… data-action="dialog-cancel">` | `ChromeAction::DialogCancel` | L1826 | — | — | `chrome_action.rs:303` | — |
| `dialog-focus-pass` | Перевести ввод с клавиатуры на поле пароля в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-pass">` | `ChromeAction::DialogFocusPass` | L1823 | — | — | `chrome_action.rs:314` | — |
| `dialog-focus-user` | Перевести ввод с клавиатуры на поле имени пользователя в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-user">` | `ChromeAction::DialogFocusUser` | L1821 | — | — | `chrome_action.rs:313` | — |
| `dialog-ok` | Нажать «OK» в диалоговом окне, показанном страницей | `<… data-action="dialog-ok">` | `ChromeAction::DialogOk` | L1827 | — | — | `chrome_action.rs:292` | — |
| `dismiss-autoplay-bar` | Скрыть плашку заблокированного автозапуска до конца страницы | `<… data-action="dismiss-autoplay-bar">` | `ChromeAction::DismissAutoplayBar` | L1790, L1793 | — | — | `chrome_action.rs:273` | — |
| `dismiss-login` | Закрыть предложение браузера о пароле для этого сайта | `<… data-action="dismiss-login">` | `ChromeAction::DismissLogin` | L1762 | — | — | `chrome_action.rs:321`; `lumen/login_offer.rs:304` | — |
| `dismiss-media-bar` | Скрыть панель про недостающий кодек до конца сессии | `<… data-action="dismiss-media-bar">` | `ChromeAction::DismissMediaBar` | L1777, L1780 | — | — | `chrome_action.rs:265` | — |
| `dismiss-update` | Скрыть уведомление об обновлении | `<… data-action="dismiss-update">` | `ChromeAction::DismissUpdate` | L1749 | — | — | `chrome_action.rs:377`; `update_ui.rs:352` | — |
| `download-update` | Скачать обновление браузера | `<… data-action="download-update">` | `ChromeAction::DownloadUpdate` | L1752 | — | — | `chrome_action.rs:378`; `update_ui.rs:353` | — |
| `edit-translate-model` | Перейти к правке названия модели перевода в настройках | `<… data-action="edit-translate-model">` | `ChromeAction::EditTranslateModel` | L2501 | — | — | `chrome_action.rs:758` | — |
| `export-notes` | Скопировать все заметки в Markdown в буфер обмена | `<… data-action="export-notes" data-tip>` | `ChromeAction::ExportNotes` | L2294 | `data-tip` | — | `chrome_action.rs:674` | — |
| `find-use-original` | Искать по исходному тексту страницы, а не по переводу | `<… data-action="find-use-original">` | `ChromeAction::FindUseOriginal` | L2537 | — | — | `chrome_action.rs:337` | — |
| `hang-reload` | Перезагрузить страницу после остановки зависшего скрипта | `<… data-action="hang-reload">` | `ChromeAction::HangReload` | L1807 | — | — | `chrome_action.rs:281` | — |
| `hang-stop` | Остановить зависший скрипт на странице | `<… data-action="hang-stop">` | `ChromeAction::HangStop` | L1808 | — | — | `chrome_action.rs:278` | — |
| `hang-wait` | Подождать: закрыть предупреждение и дать скрипту доработать | `<… data-action="hang-wait">` | `ChromeAction::HangWait` | L1803, L1806 | — | — | `chrome_action.rs:277` | — |
| `inspector-tab-computed` | Показать в инспекторе итоговые (вычисленные) стили элемента | `<… data-action="inspector-tab-computed">` | `ChromeAction::InspectorTabComputed` | L2570 | — | — | `chrome_action.rs:459` | — |
| `inspector-tab-elements` | Показать в инспекторе структуру страницы (элементы) | `<… data-action="inspector-tab-elements">` | `ChromeAction::InspectorTabElements` | L2568 | — | — | `chrome_action.rs:451` | — |
| `inspector-tab-network` | Показать в инспекторе сетевые запросы страницы | `<… data-action="inspector-tab-network">` | `ChromeAction::InspectorTabNetwork` | L2571 | — | — | `chrome_action.rs:463` | — |
| `inspector-tab-styles` | Показать в инспекторе правила стилей элемента | `<… data-action="inspector-tab-styles">` | `ChromeAction::InspectorTabStyles` | L2569 | — | — | `chrome_action.rs:455` | — |
| `never-save-login` | Никогда не предлагать сохранять пароль для этого сайта | `<… data-action="never-save-login">` | `ChromeAction::NeverSaveLogin` | L1767 | — | — | `chrome_action.rs:318`; `lumen/login_offer.rs:323` | — |
| `new-tab` | Открыть новую вкладку | `<… data-action="new-tab" data-tip>` | `ChromeAction::NewTab` | L2051, L2876, L2975 | `data-tip` | — | `chrome_action.rs:315` | — |
| `next-login` | Подставить в форму другой сохранённый аккаунт этого сайта | `<… data-action="next-login">` | `ChromeAction::NextLogin` | L1766 | — | — | `chrome_action.rs:319`; `lumen/login_offer.rs:302` | — |
| `no-proxy-presets` | Добавить готовый список сайтов, открываемых в обход прокси (банки, Госуслуги) | `<… data-action="no-proxy-presets">` | `ChromeAction::NoProxyPresets` | L2136 | — | — | `chrome_action.rs:1303` | — |
| `note-from-selection` | Сохранить выделенный текст страницы заметкой вместе с адресом страницы | `<… data-action="note-from-selection" data-tip>` | `ChromeAction::NoteFromSelection` | L2293 | `data-tip` | — | `chrome_action.rs:683` | — |
| `omni-go` | Перейти по выбранной подсказке в адресной строке | `<… data-action="omni-go">` | `ChromeAction::OmniGo` | L2077 | — | `data-sugg-idx` | `chrome_action.rs:1098` | 1 |
| `open-ai-sidebar` | Открыть или закрыть панель с ИИ-помощником | `<… data-action="open-ai-sidebar">` | `ChromeAction::OpenAiSidebar` | L2097, L2219, L2924 | — | — | `chrome_action.rs:367` | — |
| `open-bookmark` | Открыть закладку | `<… data-action="open-bookmark">` | `ChromeAction::OpenBookmark` | L2347, L2348, L2349 (+1) | — | `data-bm-url` | `chrome_action.rs:790` | 1 |
| `open-cert-viewer` | Показать сведения о сертификате сайта | `<… data-action="open-cert-viewer">` | `ChromeAction::OpenCertViewer` | L2064 | — | — | `chrome_action.rs:322` | — |
| `open-history-entry` | Открыть страницу из истории (панель истории закроется) | `<… data-action="open-history-entry">` | `ChromeAction::OpenHistoryEntry` | L2312, L2314, L2318 (+2) | — | `data-hist-url` | `chrome_action.rs:593` | 1 |
| `open-knowledge-entry` | Открыть адрес строки панели «Знания» | `<… data-action="open-knowledge-entry" data-kn-url>` | `ChromeAction::OpenKnowledgeEntry` | L2296 | `data-kn-url` | `data-kn-url` | `chrome_action.rs:666`; `panels/knowledge_panel.rs:6` | 1 |
| `open-link-peek` | Открыть ссылку из Peek-карточки в той вкладке, где она наведена | `<… data-action="open-link-peek" data-tip>` | `ChromeAction::OpenLinkPeek` | L3001 | `data-tip` | — | `chrome_action.rs:1469` | — |
| `open-media-install` | Открыть страницу установки недостающего кодека (или скопировать команду установки) | `<… data-action="open-media-install">` | `ChromeAction::OpenMediaInstall` | L1781 | — | — | `chrome_action.rs:257` | — |
| `open-print-dialog` | Открыть или закрыть диалог печати | `<… data-action="open-print-dialog">` | `ChromeAction::OpenPrintDialog` | L2223 | — | — | `chrome_action.rs:411` | — |
| `open-tab-accounts` | Открыть список аккаунтов для вкладки | `<… data-action="open-tab-accounts" data-tab-id data-tip>` | `ChromeAction::OpenTabAccounts` | L1929, L1954, L2960 | `data-tab-id`, `data-tip` | `data-tab-id` | `chrome_action.rs:972` | 1 |
| `open-tab-menu` | Открыть меню вкладки (то же, что правый клик по её строке) | `<… data-action="open-tab-menu" data-tab-id>` | `ChromeAction::OpenTabMenu` | L1932 | `data-tab-id` | `data-tab-id` | `chrome_action.rs:864` | — |
| `open-web-sidebar` | Открыть или закрыть веб-панель сбоку | `<… data-action="open-web-sidebar">` | `ChromeAction::OpenWebSidebar` | L2218 | — | — | `chrome_action.rs:361` | — |
| `print-confirm` | Напечатать страницу | `<… data-action="print-confirm">` | `ChromeAction::PrintConfirm` | L2823 | — | — | `chrome_action.rs:435`; `lumen/printing.rs:88` | — |
| `read-later-delete` | Убрать статью из списка «Прочитать позже» | `<… data-action="read-later-delete">` | `ChromeAction::ReadLaterDelete` | L2638 | — | `data-read-later-id` | `chrome_action.rs:499` | 1 |
| `read-later-open` | Открыть сохранённую статью «Прочитать позже» и отметить прочитанной | `<… data-action="read-later-open">` | `ChromeAction::ReadLaterOpen` | L2638 | — | `data-read-later-id` | `chrome_action.rs:486` | 1 |
| `rebind-shortcut` | Начать переназначение выбранной горячей клавиши | `<… data-action="rebind-shortcut" data-sc-index>` | `ChromeAction::RebindShortcut` | L2756 | `data-sc-index` | `data-sc-index` | `chrome_action.rs:1177` | 1 |
| `reload` | Обновить страницу (во время загрузки кнопка останавливает загрузку) | `<… data-action="reload">` | `ChromeAction::Reload` | L2059, L2875 | — | — | `chrome_action.rs:210:215` | — |
| `reload-no-cache` | Перезагрузить страницу в обход кэша (как Ctrl+F5) — кнопка в карточке веса | `<… data-action="reload-no-cache" data-tip>` | `ChromeAction::ReloadNoCache` | L2988 | `data-tip` | — | `chrome_action.rs:1487` | — |
| `rename-account` | Начать переименование аккаунта | `<… data-action="rename-account" data-acct-id>` | `ChromeAction::RenameAccount` | L1901, L1907 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:1036` | 1 |
| `rename-workspace` | Переименовать пространство (диалог с полем ввода) | `<… data-action="rename-workspace">` | `ChromeAction::RenameWorkspace` | L2624 | — | `data-ws-id` | `chrome_action.rs:959` | 1 |
| `restart-to-update` | Перезапустить браузер и установить обновление | `<… data-action="restart-to-update">` | `ChromeAction::RestartToUpdate` | L1753 | — | — | `chrome_action.rs:379`; `update_ui.rs:356` | — |
| `resume-autoplay` | Запустить заблокированный автозапуск — сыграть видео вручную один раз | `<… data-action="resume-autoplay">` | `ChromeAction::ResumeAutoplay` | L1794 | — | — | `chrome_action.rs:268` | — |
| `revoke-site-permission` | Отозвать разрешение, выданное сайту | `<… data-action="revoke-site-permission" data-perm-kind data-perm-origin>` | `ChromeAction::RevokeSitePermission` | L2483 | `data-perm-kind`, `data-perm-origin` | `data-perm-kind`, `data-perm-origin` | `chrome_action.rs:726` | 1 |
| `save-login` | Сохранить логин и пароль этого сайта в браузере | `<… data-action="save-login">` | `ChromeAction::SaveLogin` | L1768 | — | — | `chrome_action.rs:317`; `lumen/login_offer.rs:267:284:320` | — |
| `security-back` | Вернуться с экрана предупреждения о безопасности | `<… data-action="security-back">` | `ChromeAction::SecurityBack` | L1842 | — | — | `chrome_action.rs:229` | — |
| `security-other-browser` | Открыть сайт в другом браузере — для ГОСТ-сертификатов и электронной подписи | `<… data-action="security-other-browser">` | `ChromeAction::SecurityOtherBrowser` | L1839 | — | — | `chrome_action.rs:234` | — |
| `security-other-browser-any` | Открыть сайт в обычном браузере, установленном в системе | `<… data-action="security-other-browser-any">` | `ChromeAction::SecurityOtherBrowserAny` | L1840 | — | — | `chrome_action.rs:242` | — |
| `security-proceed` | Продолжить открывать сайт, несмотря на предупреждение о сертификате | `<… data-action="security-proceed">` | `ChromeAction::SecurityProceed` | L1838 | — | — | `chrome_action.rs:225` | — |
| `security-time-settings` | Открыть настройки даты и времени Windows (когда проблема из-за часов) | `<… data-action="security-time-settings">` | `ChromeAction::SecurityTimeSettings` | L1841 | — | — | `chrome_action.rs:250` | — |
| `select-account` | Назначить вкладке выбранный аккаунт | `<… data-action="select-account" data-acct-id>` | `ChromeAction::SelectAccount` | L1893, L1898, L1904 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:982` | 2 |
| `select-folder` | Выбрать папку в списке закладок | `<… data-action="select-folder">` | `ChromeAction::SelectFolder` | L2333, L2334, L2335 (+1) | — | `data-bm-folder` | `chrome_action.rs:807` | 1 |
| `select-tab` | Перейти на выбранную вкладку | `<… data-action="select-tab" data-title data-url data-ws>` | `ChromeAction::SelectTab` | L1925, L1936, L1943 (+15) | `data-title`, `data-url`, `data-ws` | `data-tab-id` | `app/window_event/mouse_input.rs:44`; `chrome_action.rs:815`; `tabs/strip.rs:8` | 4 |
| `select-workspace` | Переключиться на выбранное пространство | `<… data-action="select-workspace" data-tip data-ws>` | `ChromeAction::SelectWorkspace` | L1875, L1878, L1881 (+5) | `data-tip`, `data-ws` | `data-ws-id` | `chrome_action.rs:888` | 3 |
| `set-permission` | Разрешить или запретить сайту доступ, например к камере | `<… data-action="set-permission" data-perm>` | `ChromeAction::SetPermission` | L2168, L2169, L2176 (+9) | `data-perm` | `data-perm` | `chrome_action.rs:1117` | — |
| `set-profile` | Выбрать профиль: Личный, Рабочий, Аноним или Гость | `<… data-action="set-profile" data-profile>` | `ChromeAction::SetProfile` | L1864, L1865, L1866 (+5) | `data-profile` | `data-profile` | `chrome_action.rs:1337`; `chrome_ui.rs:1558` | — |
| `set-settings-section` | Переключить раздел настроек | `<… data-action="set-settings-section" data-section>` | `ChromeAction::SetSettingsSection` | L2362, L2363, L2364 (+8) | `data-section` | `data-section` | `chrome_action.rs:1221`; `lumen/state.rs:192` | — |
| `set-sidebar-tab` | Переключить правую боковую панель между ИИ-помощником и веб-панелью | `<… data-action="set-sidebar-tab" data-rs-tab>` | `ChromeAction::SetSidebarTab` | L2841, L2842 | `data-rs-tab` | `data-rs-tab` | `chrome_action.rs:1233` | — |
| `set-skin` | Сменить оформление интерфейса браузера | `<… data-action="set-skin" data-skin>` | `ChromeAction::SetSkin` | L2457, L2458, L2459 (+4) | `data-skin` | `data-skin` | `chrome_action.rs:1365`; `lumen/state.rs:173` | — |
| `set-translate-language` | Выбрать язык, на который переводить страницы | `<… data-action="set-translate-language" data-lang>` | `ChromeAction::SetTranslateLanguage` | L2504 | `data-lang` | `data-lang` | `chrome_action.rs:752` | 1 |
| `show-view` | Открыть выбранный экран: страницу, историю, закладки или настройки (повторное нажатие закрывает) | `<… data-action="show-view" data-tip data-view>` | `ChromeAction::ShowView` | L2082, L2087, L2092 (+7) | `data-tip`, `data-view` | `data-view` | `chrome_action.rs:525` | — |
| `sleep-tab` | Усыпить активную вкладку: снимок на диск, память освобождается, выбор вкладки вернёт её | `<… data-action="sleep-tab" data-tab-id data-tip>` | `ChromeAction::SleepTab` | L1931, L2988 | `data-tab-id`, `data-tip` | `data-tab-id` | `chrome_action.rs:1473` | — |
| `tab-shields-once` | Выключить защиту для этой вкладки (только она) | `<… data-action="tab-shields-once">` | `ChromeAction::TabShieldsOnce` | L2122 | — | — | `chrome_action.rs:1291` | — |
| `toggle-acct-manage` | Показать кнопки переименования и удаления аккаунтов | `<… data-action="toggle-acct-manage">` | `ChromeAction::ToggleAcctManage` | L1918 | — | — | `chrome_action.rs:1031` | — |
| `toggle-archive` | Открыть или закрыть архив вкладок | `<… data-action="toggle-archive">` | `ChromeAction::ToggleArchive` | L2220, L2248, L2606 (+1) | — | — | `chrome_action.rs:385`; `tabs/archive.rs:21` | — |
| `toggle-auto-update` | Включить или выключить автоматическую проверку обновлений | `<… data-action="toggle-auto-update">` | `ChromeAction::ToggleAutoUpdate` | L2384 | — | — | `chrome_action.rs:381`; `update_ui.rs:355` | — |
| `toggle-deck-cards` | Показать или скрыть обзор вкладок колодой (в оформлении deck) | `<… data-action="toggle-deck-cards">` | `ChromeAction::ToggleDeckCards` | L2878 | — | — | `chrome_action.rs:1403`; `lumen/state.rs:179` | — |
| `toggle-devtools` | Открыть или закрыть инструменты разработчика (консоль) | `<… data-action="toggle-devtools" data-tip>` | `ChromeAction::ToggleDevtools` | L2224, L2549, L2925 (+1) | `data-tip` | — | `chrome_action.rs:439` | — |
| `toggle-downloads` | Открыть или закрыть панель загрузок | `<… data-action="toggle-downloads">` | `ChromeAction::ToggleDownloads` | L2221, L2582, L2922 | — | — | `chrome_action.rs:373` | — |
| `toggle-find` | Открыть или закрыть поиск по странице | `<… data-action="toggle-find">` | `ChromeAction::ToggleFind` | L2217, L2541 | — | — | `chrome_action.rs:342` | — |
| `toggle-fingerprint-mode` | Включить или выключить маскировку отпечатка браузера | `<… data-action="toggle-fingerprint-mode">` | `ChromeAction::ToggleFingerprintMode` | L2414 | — | — | `chrome_action.rs:1329` | — |
| `toggle-focus` | Запустить или остановить режим фокуса с помодоро-таймером | `<… data-action="toggle-focus">` | `ChromeAction::ToggleFocus` | L2654 | — | — | `chrome_action.rs:1429` | — |
| `toggle-focus-timer` | Поставить таймер фокуса на паузу или продолжить отсчёт | `<… data-action="toggle-focus-timer">` | `ChromeAction::ToggleFocusTimer` | L2653 | — | — | `chrome_action.rs:1421` | — |
| `toggle-group` | Свернуть или развернуть группу вкладок кликом по её заголовку в рейке | `<… data-action="toggle-group" data-group-id>` | `ChromeAction::ToggleGroup` | L1965 | `data-group-id` | `data-group-id` | `chrome_action.rs:849` | 1 |
| `toggle-inspector` | Открыть или закрыть инспектор страницы | `<… data-action="toggle-inspector">` | `ChromeAction::ToggleInspector` | L2566 | — | — | `chrome_action.rs:447` | — |
| `toggle-knowledge` | Открыть или закрыть панель «Знания»: заметки, читать позже, закладки, история | `<… data-action="toggle-knowledge" data-tip>` | `ChromeAction::ToggleKnowledge` | L2968 | `data-tip` | — | `chrome_action.rs:650` | — |
| `toggle-layout` | Включить или выключить вертикальные вкладки (сохраняется в настройках) | `<… data-action="toggle-layout">` | `ChromeAction::ToggleLayout` | L2449 | — | — | `chrome_action.rs:1411` | — |
| `toggle-network` | Открыть или закрыть панель сетевых запросов | `<… data-action="toggle-network" data-tip>` | `ChromeAction::ToggleNetwork` | L2559, L2966 | `data-tip` | — | `chrome_action.rs:443` | — |
| `toggle-night-mode` | Ночной режим для сайта по адресу (PRISM-18): тёмная таблица включается и снимается без перезагрузки, состояние хранится по origin | `<… data-action="toggle-night-mode" data-tip>` | `ChromeAction::ToggleNightMode` | L2981 | `data-tip` | — | `chrome_action.rs:1462` | — |
| `toggle-page-weight` | Открыть или закрыть карточку веса страницы у «⚖» в линзе «Призмы» | `<… data-action="toggle-page-weight" data-tip>` | `ChromeAction::TogglePageWeight` | L2981, L2985 | `data-tip` | — | `chrome_action.rs:1456` | — |
| `toggle-pin` | Закрепить или открепить вкладку кнопкой на её строке в рейке | `<… data-action="toggle-pin" data-tab-id>` | `ChromeAction::TogglePin` | L1930 | `data-tab-id` | `data-tab-id` | `chrome_action.rs:855` | — |
| `toggle-print-backgrounds` | Печатать фоновые цвета и изображения страницы | `<… data-action="toggle-print-backgrounds">` | `ChromeAction::TogglePrintBackgrounds` | L2817 | — | — | `chrome_action.rs:427` | — |
| `toggle-prism-inspector` | Открыть или закрыть инспектор этапов конвейера у «ЛУЧа» (скин «призма») | `<… data-action="toggle-prism-inspector" data-blocked data-loading data-tip>` | `ChromeAction::TogglePrismInspector` | L2944, L2948 | `data-blocked`, `data-loading`, `data-tip` | — | `chrome_action.rs:1451` | — |
| `toggle-privacy` | Открыть или закрыть панель приватности | `<… data-action="toggle-privacy">` | `ChromeAction::TogglePrivacy` | L2630 | — | — | `chrome_action.rs:475` | — |
| `toggle-profile-menu` | Открыть или закрыть меню профиля | `<… data-action="toggle-profile-menu" data-testid data-tip>` | `ChromeAction::ToggleProfileMenu` | L1857, L2027, L2969 | `data-testid`, `data-tip` | — | `chrome_action.rs:510` | — |
| `toggle-read-aloud` | Прочитать текст страницы системным голосом или прервать чтение (кнопка «♪» в линзе) | `<… data-action="toggle-read-aloud" data-tip>` | `ChromeAction::ToggleReadAloud` | L2981 | `data-tip` | — | `chrome_action.rs:1506` | — |
| `toggle-read-later` | Открыть или закрыть список «Прочитать позже» | `<… data-action="toggle-read-later">` | `ChromeAction::ToggleReadLater` | L2637 | — | — | `chrome_action.rs:479` | — |
| `toggle-reader-view` | Включить или выключить режим чтения — статью без обвязки сайта (кнопка «☰» в линзе, F9) | `<… data-action="toggle-reader-view" data-tip>` | `ChromeAction::ToggleReaderView` | L2981 | `data-tip` | — | `chrome_action.rs:1500` | — |
| `toggle-shield-popover` | Показать или спрятать панель защиты сайта (щит в адресной строке) | `<… data-action="toggle-shield-popover" data-testid data-tip>` | `ChromeAction::ToggleShieldPopover` | L2069, L2071, L2967 (+1) | `data-testid`, `data-tip` | — | `chrome_action.rs:328` | — |
| `toggle-shields` | Включить или выключить блокировку рекламы (настройка по умолчанию) | `<… data-action="toggle-shields">` | `ChromeAction::ToggleShields` | L2410 | — | — | `chrome_action.rs:1267`; `lumen/panel_keys.rs:201` | — |
| `toggle-shortcuts` | Открыть или закрыть панель горячих клавиш (Ctrl+Shift+/) | `<… data-action="toggle-shortcuts" data-tip>` | `ChromeAction::ToggleShortcuts` | L3013 | `data-tip` | — | `chrome_action.rs:1443` | — |
| `toggle-sidebar` | Свернуть или развернуть левый сайдбар | `<… data-action="toggle-sidebar">` | `ChromeAction::ToggleSidebar` | L2017 | — | — | `chrome_action.rs:964`; `lumen/state.rs:166` | — |
| `toggle-site-no-proxy` | Открывать этот сайт напрямую, в обход прокси (вкл/выкл) | `<… data-action="toggle-site-no-proxy">` | `ChromeAction::ToggleSiteNoProxy` | L2129 | — | — | `chrome_action.rs:1297` | — |
| `toggle-site-shields` | Включить или выключить защиту для текущего сайта | `<… data-action="toggle-site-shields">` | `ChromeAction::ToggleSiteShields` | L2115 | — | — | `chrome_action.rs:1281` | — |
| `toggle-spell-language` | Включить или выключить проверку орфографии для выбранного языка | `<… data-action="toggle-spell-language" data-spell-lang>` | `ChromeAction::ToggleSpellLanguage` | L2495 | `data-spell-lang` | `data-spell-lang` | `chrome_action.rs:743` | 1 |
| `toggle-spellcheck` | Включить или выключить проверку орфографии | `<… data-action="toggle-spellcheck">` | `ChromeAction::ToggleSpellcheck` | L2492 | — | — | `chrome_action.rs:736` | — |
| `toggle-switch` | Переключатель в настройках без реального действия (например, «Принудительный HTTPS») — пока ничего не меняет | `<… data-action="toggle-switch">` | `ChromeAction::ToggleSwitch` | L2418, L2518, L2519 (+1) | — | — | `chrome_action.rs:1564` | — |
| `toggle-tab-subtree` | Свернуть или развернуть ветку вкладок | `<… data-action="toggle-tab-subtree">` | `ChromeAction::ToggleTabSubtree` | L1937 | — | `data-tab-id` | `chrome_action.rs:824` | 1 |
| `toggle-vim` | Включить или выключить режим ввода Vim (сохраняется в настройках) | `<… data-action="toggle-vim">` | `ChromeAction::ToggleVim` | L2453 | — | — | `chrome_action.rs:1449` | — |
| `toggle-workspace-isolation` | Включить или выключить изоляцию куков пространства | `<… data-action="toggle-workspace-isolation">` | `ChromeAction::ToggleWorkspaceIsolation` | L2624 | — | `data-ws-id` | `chrome_action.rs:953` | 1 |
| `toggle-zen` | Включить или выключить дзен-режим (в оформлении deck прячет нижнюю панель) | `<… data-action="toggle-zen" data-tip>` | `ChromeAction::ToggleZen` | L2225, L2879, L2926 (+1) | `data-tip` | — | `chrome_action.rs:170:1378`; `lumen/state.rs:175` | — |
| `translate-page` | Перевести страницу или вернуть исходный текст | `<… data-action="translate-page">` | `ChromeAction::TranslatePage` | L2222 | — | — | `chrome_action.rs:410` | — |
| `use-generated-password` | Подставить в форму сгенерированный браузером пароль | `<… data-action="use-generated-password">` | `ChromeAction::UseGeneratedPassword` | L1765 | — | — | `chrome_action.rs:320`; `lumen/login_offer.rs:303` | — |
| `zoom-reset` | Сбросить масштаб страницы к 100% | `<… data-action="zoom-reset">` | `ChromeAction::ZoomReset` | L2068 | — | — | `chrome_action.rs:316` | — |

### C. Атрибуты-параметры (`data-*`)

Атрибуты, которыми разметка передаёт данные обработчику (например, `data-tab-id` у кнопки закрытия вкладки). «Действия» — ветки обработчика, читающие атрибут.

| Атрибут | Элементов в разметке | Читает Rust | Пишет Rust | Действия |
|---|---|---|---|---|
| `data-acct-id` | 6 | — | 6 (`model/accounts.rs:128`) | `delete-account`, `rename-account`, `select-account` |
| `data-acct-tab` | 1 | — | 1 (`model/accounts.rs:78`) | — |
| `data-action` | 319 | `app/window_event/mouse_input.rs`×1, `chrome_action.rs`×1, `chrome_ui.rs`×1 | 39 (`model.rs:1615`) | — |
| `data-af-field` | 1 | — | — | `delete-autofill-entry` |
| `data-af-origin` | 1 | — | — | `delete-autofill-entry` |
| `data-af-value` | 1 | — | — | `delete-autofill-entry` |
| `data-archive-id` | — | — | 2 (`model.rs:2908`) | `archive-dismiss`, `archive-restore` |
| `data-blocked` | 1 | — | 1 (`model.rs:3371`) | — |
| `data-bm-folder` | — | — | 1 (`model.rs:1750`) | `select-folder` |
| `data-bm-url` | — | — | 2 (`model.rs:1773`) | `delete-bookmark`, `open-bookmark` |
| `data-card-last4` | 1 | — | — | `delete-saved-card` |
| `data-cp-index` | — | — | 1 (`model.rs:2130`) | — |
| `data-deck-blank` | — | — | 1 (`model.rs:1448`) | — |
| `data-deck-cards` | — | — | 1 (`model.rs:1438`) | — |
| `data-deck-zen` | — | — | 1 (`model.rs:1443`) | — |
| `data-dl` | 1 | — | 1 (`model.rs:2841`) | — |
| `data-dl-id` | — | — | 2 (`model.rs:2804`) | — |
| `data-group-id` | 1 | — | 1 (`model.rs:3252`) | `toggle-group` |
| `data-hist-title` | — | — | 1 (`model.rs:1655`) | `bookmark-history-entry` |
| `data-hist-url` | — | — | 2 (`model.rs:1616`) | `bookmark-history-entry`, `copy-history-entry`, `delete-history-entry`, `open-history-entry` |
| `data-kn-url` | 1 | — | 1 (`model.rs:1711`) | `open-knowledge-entry` |
| `data-lang` | 1 | — | 1 (`model.rs:1990`) | `set-translate-language` |
| `data-layout` | 1 | — | 1 (`model.rs:1423`) | — |
| `data-loading` | 1 | — | 1 (`model.rs:3370`) | — |
| `data-login-origin` | 1 | — | 1 (`model.rs:1882`) | `delete-saved-login` |
| `data-login-user` | 1 | — | 1 (`model.rs:1883`) | `delete-saved-login` |
| `data-lumen-input-open` | — | `lumen/click.rs`×1 | — | — |
| `data-lumen-modal` | — | `forms.rs`×1 | — | — |
| `data-lumen-select-open` | — | `lumen/click.rs`×1 | — | — |
| `data-page-ctx` | — | — | 1 (`model.rs:2426`) | — |
| `data-perm` | 12 | `chrome_action.rs`×1 | — | `set-permission` |
| `data-perm-kind` | 1 | — | 1 (`model.rs:1922`) | `revoke-site-permission` |
| `data-perm-origin` | 1 | — | 1 (`model.rs:1921`) | `revoke-site-permission` |
| `data-pip` | 4 | — | — | — |
| `data-profile` | 9 | `chrome_action.rs`×1 | 1 (`model.rs:1430`) | `set-profile` |
| `data-read-later-id` | — | — | 2 (`model.rs:2594`) | `read-later-delete`, `read-later-open` |
| `data-rs-tab` | 2 | `chrome_action.rs`×1 | — | `set-sidebar-tab` |
| `data-sc-index` | 1 | `chrome_action.rs`×1 | 1 (`model.rs:2628`) | `rebind-shortcut` |
| `data-section` | 11 | `chrome_action.rs`×1 | — | `set-settings-section` |
| `data-set` | 11 | — | — | — |
| `data-site` | 1 | — | 1 (`model.rs:2006`) | `clear-site-data` |
| `data-skin` | 7 | `chrome_action.rs`×1 | 1 (`model.rs:1435`) | `set-skin` |
| `data-spell-lang` | 1 | — | 1 (`model.rs:1958`) | `toggle-spell-language` |
| `data-sugg-idx` | — | — | 1 (`model.rs:2729`) | `omni-go` |
| `data-tab-ctx` | 16 | — | — | — |
| `data-tab-id` | 5 | `chrome_ui.rs`×1, `lumen/tab_preview.rs`×2 | 17 (`model.rs:3434`) | `close-tab`, `open-tab-accounts`, `open-tab-menu`, `select-tab`, `sleep-tab`, `toggle-pin`, `toggle-tab-subtree` |
| `data-testid` | 8 | — | — | — |
| `data-theme` | 1 | — | 1 (`model.rs:1422`) | — |
| `data-tip` | 44 | — | 2 (`model.rs:3404`) | — |
| `data-title` | 18 | — | — | — |
| `data-url` | 18 | — | — | — |
| `data-value` | 8 | `chrome_action.rs`×1 | — | `access-set-font` |
| `data-view` | 10 | `chrome_action.rs`×1 | 1 (`model.rs:1456`) | `show-view` |
| `data-ws` | 24 | — | — | — |
| `data-ws-id` | — | — | 11 (`model.rs:2479`) | `delete-workspace`, `rename-workspace`, `select-workspace`, `toggle-workspace-isolation` |

### D. Классы, которые пишет или ищет Rust

Разметку списков (вкладки, пространства, загрузки, история) Rust строит сам и сам ставит на неё классы; дизайн может их только стилизовать.

| Класс | Что делает Rust | Где |
|---|---|---|
| `acct-btn` | пишет | `model/accounts.rs:149` |
| `acct-del` | пишет | `model/accounts.rs:156` |
| `acct-dot` | пишет | `model/accounts.rs:133` |
| `acct-list` | ищет | `model/accounts.rs:90` |
| `acct-name` | пишет | `model/accounts.rs:145` |
| `acct-row` | пишет, ищет | `model/accounts.rs:108:125` |
| `active` | пишет, переключает | `model.rs:1577:1811:1823:2077…`; `model/accounts.rs:115:119` |
| `af-row` | пишет | `model.rs:2044` |
| `allow` | ищет | `model.rs:3017` |
| `arc-actions` | пишет | `model.rs:2899` |
| `arc-card` | пишет | `model.rs:2869` |
| `arc-dismiss` | пишет | `model.rs:2912` |
| `arc-fav` | пишет | `model.rs:2882` |
| `arc-list` | ищет | `model.rs:2859` |
| `arc-restore` | пишет | `model.rs:2902` |
| `arc-row` | пишет | `model.rs:2872` |
| `arc-stripe` | пишет | `model.rs:2876` |
| `arc-text` | пишет | `model.rs:2887` |
| `arc-title` | пишет | `model.rs:2889` |
| `arc-url` | пишет | `model.rs:2893` |
| `blk` | пишет | `model.rs:3622` |
| `bm-actions` | пишет | `model.rs:1791` |
| `bm-card` | пишет | `model.rs:1770` |
| `bm-fav` | пишет | `model.rs:1776` |
| `bm-grid` | ищет | `model.rs:1760` |
| `bm-title` | пишет | `model.rs:1781` |
| `bm-toolbar` | ищет | `model.rs:1755` |
| `bm-tree` | ищет | `model.rs:1735` |
| `bm-url` | пишет | `model.rs:1786` |
| `collapsed` | переключает | `model.rs:1471` |
| `container-stripe` | пишет, ищет | `model.rs:3878:3986` |
| `cp-empty` | пишет, ищет | `model.rs:2109:2115` |
| `cp-row` | пишет | `model.rs:2115` |
| `dd-icon` | пишет | `model.rs:2136` |
| `dd-row` | пишет | `model.rs:2727` |
| `dd-sub` | пишет | `model.rs:2146` |
| `dd-tag` | пишет | `model.rs:2749` |
| `dd-text` | пишет | `model.rs:2140` |
| `dd-title` | пишет | `model.rs:2142` |
| `deck-cf-fav` | пишет | `model.rs:3773` |
| `deck-cf-ft` | пишет | `model.rs:3797` |
| `deck-cf-hd` | пишет | `model.rs:3770` |
| `deck-cf-in` | пишет | `model.rs:3766` |
| `deck-cf-shot` | пишет | `model.rs:3788` |
| `deck-cf-tag` | пишет | `model.rs:3800` |
| `deck-cf-title` | пишет | `model.rs:3791` |
| `deck-cf-url` | пишет | `model.rs:3777` |
| `deck-cf-x` | пишет | `model.rs:3781` |
| `deck-fc-fav` | пишет | `model.rs:3692` |
| `deck-fc-title` | пишет | `model.rs:3697` |
| `deck-fc-x` | пишет | `model.rs:3703` |
| `deny` | ищет | `model.rs:3019` |
| `dl-actions` | пишет | `model.rs:2837` |
| `dl-card` | пишет | `model.rs:2803` |
| `dl-header` | ищет | `model.rs:2790` |
| `dl-icon` | пишет | `model.rs:2809` |
| `dl-list` | ищет | `model.rs:2793` |
| `dl-meta` | пишет | `model.rs:2819` |
| `dl-name` | пишет | `model.rs:2815` |
| `dl-progress-fill` | пишет | `model.rs:2829` |
| `dl-progress-track` | пишет | `model.rs:2827` |
| `dl-row` | пишет | `model.rs:2807` |
| `dlg-focus` | переключает | `model/dialog.rs:74:78` |
| `empty` | переключает | `model.rs:2344` |
| `error` | переключает | `model.rs:2769` |
| `fill` | переключает | `model/login_bar.rs:32` |
| `full` | переключает | `model.rs:3387` |
| `generate` | переключает | `model/login_bar.rs:33` |
| `gh-arrow` | пишет | `model.rs:3282` |
| `gh-count` | пишет | `model.rs:3277` |
| `gh-dot` | пишет | `model.rs:3267` |
| `gh-name` | пишет | `model.rs:3272` |
| `group-stripe` | пишет, ищет | `model.rs:3870:3976` |
| `has-acct` | переключает | `model/accounts.rs:224:245:249` |
| `has-auth` | переключает | `model/dialog.rs:50` |
| `has-finished` | переключает | `model.rs:2791` |
| `has-input` | переключает | `model/dialog.rs:49` |
| `has-other` | переключает | `model/security.rs:38` |
| `has-time` | переключает | `model/security.rs:40` |
| `hbar-tab` | пишет, ищет | `model.rs:4169:4190` |
| `hbar-ws` | ищет | `model.rs:1493` |
| `hbar-ws-pill` | пишет | `model.rs:4243` |
| `hidden` | переключает | `model/update_bar.rs:59:62` |
| `hide` | переключает | `model.rs:2372` |
| `hist-actions` | пишет | `model.rs:1645` |
| `hist-day` | пишет | `model.rs:1597` |
| `hist-fav` | пишет | `model.rs:1619` |
| `hist-item` | пишет | `model.rs:1611` |
| `hist-time` | пишет | `model.rs:1635` |
| `hist-title` | пишет | `model.rs:1625` |
| `hist-url` | пишет | `model.rs:1629` |
| `hist-wrap` | ищет | `model.rs:1590` |
| `icon` | пишет | `model.rs:1676` |
| `insp-key` | пишет | `model.rs:2293` |
| `insp-val` | пишет | `model.rs:2299` |
| `kn-wrap` | ищет | `model.rs:1688` |
| `lbl` | пишет | `model.rs:4087` |
| `loading` | переключает | `model.rs:1498` |
| `locked` | пишет, переключает | `model/accounts.rs:125:187` |
| `manage` | переключает | `model/accounts.rs:74` |
| `no-cancel` | переключает | `model/dialog.rs:51` |
| `no-proceed` | переключает | `model/security.rs:39` |
| `on` | пишет, переключает | `model.rs:1830:1833:1839:1933…`; `model/update_bar.rs:65` |
| `open` | переключает | `model.rs:1535:2072:2096:2159…`; `model/accounts.rs:73` (+6) |
| `page-ctx-row` | пишет | `model.rs:2425` |
| `pcorner` | ищет | `model.rs:3330` |
| `perm-actions` | ищет | `model.rs:3011` |
| `perm-row` | пишет, ищет | `model.rs:1906:3004` |
| `playing` | переключает | `model.rs:2337` |
| `pv-dot` | пишет | `model.rs:2559` |
| `pv-row` | пишет | `model.rs:2557` |
| `pv-text` | пишет | `model.rs:2562` |
| `pw-row` | пишет | `model.rs:1867` |
| `read` | пишет | `model.rs:2603` |
| `rebinding` | пишет | `model.rs:2626` |
| `renaming` | переключает | `model/accounts.rs:75` |
| `rl-badge` | пишет | `model.rs:2603` |
| `rl-delete` | пишет | `model.rs:2607` |
| `rl-row` | пишет | `model.rs:2588` |
| `rl-text` | пишет | `model.rs:2590` |
| `sb` | пишет | `model.rs:3622` |
| `sc-key` | пишет | `model.rs:2634` |
| `sc-label` | пишет | `model.rs:2630` |
| `sc-row` | пишет | `model.rs:2626` |
| `selected-allow` | переключает | `model.rs:3018` |
| `selected-deny` | переключает | `model.rs:3020` |
| `sep` | пишет | `model.rs:2425` |
| `set-main` | ищет | `model.rs:1814` |
| `set-nav` | ищет | `model.rs:1808` |
| `set-row` | пишет | `model.rs:1867` |
| `show` | переключает | `model.rs:2325:2384:2387:2971…` |
| `spell-lang-row` | пишет | `model.rs:1947` |
| `st-desc` | пишет | `model.rs:1875` |
| `st-text` | пишет | `model.rs:1869` |
| `st-title` | пишет | `model.rs:1871` |
| `tab-acct` | пишет, ищет | `model/accounts.rs:219:239` |
| `tab-act` | пишет | `model.rs:3909` |
| `tab-arrow` | пишет, ищет | `model.rs:3860:3965` |
| `tab-badge` | пишет, ищет | `model.rs:3920:4030` |
| `tab-close` | пишет, ищет | `model.rs:3926:4031` |
| `tab-group-head` | пишет, ищет | `model.rs:3190:3206:3249` |
| `tab-row` | ищет | `model.rs:3206:3344` |
| `tab-title` | пишет | `model.rs:3889` |
| `tb-btn` | пишет | `model.rs:1652` |
| `thumb` | пишет | `model.rs:1960` |
| `toggle` | пишет | `model.rs:1956` |
| `translate-lang-row` | пишет | `model.rs:1979` |
| `tree-line` | пишет, ищет | `model.rs:3854:3956` |
| `tried` | переключает | `model.rs:2380` |
| `upd-check` | пишет | `model.rs:1880` |
| `v` | ищет | `model.rs:2165` |
| `ws-cnt` | пишет | `model.rs:4093` |
| `ws-icon` | пишет | `model.rs:4081` |
| `ws-iso` | пишет | `model.rs:4100` |
| `ws-item` | пишет | `model.rs:4074` |
| `wsb-del` | пишет | `model.rs:2497` |
| `wsb-lock` | пишет | `model.rs:2483` |
| `wsb-name` | пишет | `model.rs:2477` |
| `wsb-ren` | пишет | `model.rs:2490` |
| `{class}` | пишет | `model.rs:3909` |
| `{}` | пишет | `model.rs:2557` |

### E. CSS-переменные

Те, что Rust пишет через `style`; остальное — внутренние переменные разметки.

| Переменная | Откуда пишет Rust | Определена в CSS (раз) | Использована в CSS (раз) |
|---|---|---|---|
| `--ws-color` | `model.rs:2468:3351:3353:4076…` | **нет** | 9 |

Определены в `<style>` (29): `--accent`, `--accent-soft`, `--blue-badge`, `--font-mono`, `--font-ui`, `--green`, `--orange`, `--overlay-bg`,
`--profile-label`, `--radius-lg`, `--radius-md`, `--radius-sm`, `--red-badge`, `--sidebar-w`, `--sidebar-w-collapsed`, `--space-1`,
`--space-2`, `--space-3`, `--space-4`, `--space-6`, `--stroke`, `--surface-0`, `--surface-1`, `--surface-2`,
`--tab-h`, `--text-primary`, `--text-secondary`, `--toolbar-h`, `--yellow`.

### F. Идентификаторы (`id`)

Всего 337, из них с прямой ссылкой `ids::…` в производственном коде — 212. `id` попадает в кодогенерацию, только если он есть в разметке. В рантайме привязки ищут узлы по `ids::…` через `find_by_id`; отсутствующий узел — пропущенная привязка, а не отказ хрома. Полный набор требует тест `resolves_every_id_on_the_real_asset` (`crates/chrome/src/lib.rs`): он проверяет `chrome.html`, другого документа не касается. «Rust пишет в узел» — эвристика по `crates/chrome/src`: ищет обращения `doc.find_by_id(ids::…)` и то, что делается с найденным узлом в теле условия, — имена атрибутов и классов, факт записи текста, запись детям (`doc.get(v).children`) и функции, которым узел передаётся. «—» при наличии ссылки — браузер находит узел или передаёт его дальше, сам в него не пишет; сейчас это `contentArea`, `contentAreaDeck`, `deckKeys`, `profileFrame`. Из них `contentArea` и `contentAreaDeck` — место страницы: рамку узла изымает из дерева хрома `take_content_area` (`crates/shell/src/chrome_ui.rs:1738`); `deckKeys` остаётся в дереве хрома, когда место страницы изымается (`SALVAGED_POPOVER_IDS`, `crates/shell/src/chrome_ui.rs:1694`); `profileFrame` — плавающая рамка окна (`crates/shell/src/chrome_float.rs:260`). «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`.

| `id` | Строка в chrome.html | Тег | Константа | Ссылок в Rust | Rust пишет в узел | Для чего |
|---|---|---|---|---|---|---|
| `acColorsToggle` | 2782 | div | `ids::AC_COLORS_TOGGLE` | 1 | классы: `on` | Переключатель «Принудительные цвета» (специальные возможности) |
| `acCursorPills` | 2783 | div | `ids::AC_CURSOR_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера курсора мыши (специальные возможности) |
| `acFontPills` | 2774 | div | `ids::AC_FONT_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера шрифта интерфейса (специальные возможности) |
| `acMotionToggle` | 2781 | div | `ids::AC_MOTION_TOGGLE` | 1 | классы: `on` | Переключатель «Уменьшить анимацию» (специальные возможности) |
| `accessOverlay` | 2766 | div | `ids::ACCESS_OVERLAY` | 3 | классы: `open` | Окно настроек специальных возможностей |
| `acctPopover` | 1891 | div | `ids::ACCT_POPOVER` | 1 | классы: `manage`, `open`, `renaming`; атрибуты: `data-acct-tab` | Список аккаунтов, который открывает чип на строке вкладки |
| `acctPopoverTitle` | 1892 | h4 | `ids::ACCT_POPOVER_TITLE` | 1 | текст | Заголовок списка аккаунтов с именем аккаунта вкладки |
| `acctRenameInput` | 1912 | input | `ids::ACCT_RENAME_INPUT` | 1 | атрибуты: `value` | Поле для нового имени аккаунта |
| `acctRowNone` | 1893 | div | `ids::ACCT_ROW_NONE` | 1 | классы: `active` | Строка «Обычная» — вкладка без аккаунта |
| `afDesc` | 2475 | div | `ids::AF_DESC` | 1 | текст | Пояснение в разделе настроек автозаполнения |
| `afList` | 2476 | div | `ids::AF_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых значений автозаполнения |
| `appFrame` | 1851 | div | `ids::APP_FRAME` | — | без привязки | — |
| `archivePanel` | 2605 | div | `ids::ARCHIVE_PANEL` | 1 | классы: `open` | Панель архива закрытых вкладок |
| `archiveToggleBtn` | 2220 | button | `ids::ARCHIVE_TOGGLE_BTN` | — | без привязки | — |
| `autoplayBar` | 1786 | div | `ids::AUTOPLAY_BAR` | 2 | классы: `open` | Плашка «Автозапуск заблокирован»: видео не стартовало без разрешения, есть кнопка запуска вручную |
| `autoplayHideBtn` | 1793 | button | `ids::AUTOPLAY_HIDE_BTN` | — | без привязки | — |
| `autoplayResumeBtn` | 1794 | button | `ids::AUTOPLAY_RESUME_BTN` | — | без привязки | — |
| `avatarBtn` | 1857 | div | `ids::AVATAR_BTN` | — | без привязки | — |
| `certOverlay` | 2711 | div | `ids::CERT_OVERLAY` | 3 | классы: `open`; через `find_descendant_by_class`, `find_descendant_by_tag`, `find_descendants_by_class` | Окно с ошибкой сертификата сайта |
| `chromeDeck` | 2873 | div | `ids::CHROME_DECK` | — | без привязки | — |
| `collapseIcon` | 2017 | use | `ids::COLLAPSE_ICON` | — | без привязки | — |
| `compatRow` | 2138 | div | `ids::COMPAT_ROW` | 1 | классы: `show` | Строка настроек совместимости |
| `compatText` | 2140 | div | `ids::COMPAT_TEXT` | 1 | текст | Надпись о числе исправлений совместимости для сайта |
| `contentArea` | 2232 | div | `ids::CONTENT_AREA` | 1 | — | Место, где показывается страница сайта |
| `contentAreaDeck` | 2887 | div | `ids::CONTENT_AREA_DECK` | 1 | — | Место, где показывается страница в оформлении «Колода» |
| `cookieBannerCount` | 2425 | b | `ids::COOKIE_BANNER_COUNT` | 1 | текст | Счётчик закрытых cookie-баннеров за всё время |
| `cookieBannerMode` | 2426 | span | `ids::COOKIE_BANNER_MODE` | 1 | текст | Режим cookie-баннеров в настройках (отклонять, принимать или ничего не делать) |
| `cpInput` | 2644 | input | `ids::CP_INPUT` | 1 | атрибуты: `value` | Поле ввода палитры команд |
| `cpList` | 2645 | div | `ids::CP_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список команд палитры |
| `cpOverlay` | 2642 | div | `ids::CP_OVERLAY` | 3 | классы: `open` | Подложка палитры команд |
| `deckCards` | 2883 | div | `ids::DECK_CARDS` | 2 | через `rebuild_deck_cards` | Карточки вкладок в обзоре «Колоды» |
| `deckCardsBtn` | 2878 | button | `ids::DECK_CARDS_BTN` | — | без привязки | — |
| `deckDock` | 2919 | div | `ids::DECK_DOCK` | — | без привязки | — |
| `deckFilm` | 2918 | div | `ids::DECK_FILM` | 1 | через `rebuild_deck_film` | Лента вкладок «Колоды» |
| `deckKeys` | 2888 | div | `ids::DECK_KEYS` | 1 | — | Панель «Горячие клавиши» в оформлении «Колода» (справочник клавиш) |
| `deckOmniInput` | 2877 | input | `ids::DECK_OMNI_INPUT` | 3 | атрибуты: `value` | Адресная строка «Колоды» |
| `deckStage` | 2882 | div | `ids::DECK_STAGE` | — | без привязки | — |
| `deckTop` | 2874 | div | `ids::DECK_TOP` | — | без привязки | — |
| `devtools` | 2545 | div | `ids::DEVTOOLS` | 2 | классы: `open` | Область инструментов разработчика |
| `devtoolsBtn` | 2224 | button | `ids::DEVTOOLS_BTN` | — | без привязки | — |
| `dialogAuth` | 1819 | div | `ids::DIALOG_AUTH` | — | без привязки | — |
| `dialogBox` | 1813 | div | `ids::DIALOG_BOX` | 3 | классы: `has-auth`, `has-input`, `no-cancel`, `open` | Диалоговое окно: вопрос или предупреждение |
| `dialogCancelBtn` | 1826 | button | `ids::DIALOG_CANCEL_BTN` | 1 | текст | Кнопка «Отмена» диалогового окна |
| `dialogInput` | 1818 | div | `ids::DIALOG_INPUT` | 1 | текст | Поле ввода в диалоговом окне |
| `dialogMessage` | 1816 | div | `ids::DIALOG_MESSAGE` | 1 | текст | Текст сообщения в диалоговом окне |
| `dialogOkBtn` | 1827 | button | `ids::DIALOG_OK_BTN` | 1 | текст | Кнопка «OK» диалогового окна |
| `dialogPass` | 1823 | div | `ids::DIALOG_PASS` | 1 | текст; классы: `dlg-focus` | Поле пароля в диалоге, где сайт просит логин и пароль |
| `dialogTitle` | 1816 | div | `ids::DIALOG_TITLE` | 1 | текст | Заголовок диалогового окна |
| `dialogUser` | 1821 | div | `ids::DIALOG_USER` | 1 | текст; классы: `dlg-focus` | Поле имени пользователя в диалоге, где сайт просит логин и пароль |
| `dlActions` | 2587 | div | `ids::DL_ACTIONS` | — | без привязки | — |
| `dlActive` | 2584 | div | `ids::DL_ACTIVE` | — | без привязки | — |
| `dlFill` | 2586 | div | `ids::DL_FILL` | — | без привязки | — |
| `dlMeta` | 2585 | div | `ids::DL_META` | — | без привязки | — |
| `dlToggleBtn` | 2221 | button | `ids::DL_TOGGLE_BTN` | — | без привязки | — |
| `downloadsPanel` | 2581 | div | `ids::DOWNLOADS_PANEL` | 3 | классы: `open` | Панель загрузок |
| `dt-console` | 2551 | div | `ids::DT_CONSOLE` | 1 | через `attach_child`, `remove_children_with_class` | Вкладка консоли инструментов разработчика |
| `dt-network` | 2561 | div | `ids::DT_NETWORK` | 1 | через `bind_net_rows` | Вкладка сети инструментов разработчика |
| `dtConsoleTitle` | 2547 | div | `ids::DT_CONSOLE_TITLE` | 1 | текст | Заголовок вкладки консоли |
| `dtNetworkTitle` | 2557 | div | `ids::DT_NETWORK_TITLE` | 1 | текст | Заголовок вкладки сети |
| `findBar` | 2535 | div | `ids::FIND_BAR` | 2 | классы: `open` | Панель поиска по странице |
| `findCount` | 2538 | span | `ids::FIND_COUNT` | 1 | текст; классы: `error` | Счётчик совпадений поиска: найдено и всего |
| `findFix` | 2537 | span | `ids::FIND_FIX` | 1 | классы: `open` | Кнопка «искать исходное» в поиске (различение «е» и «ё») |
| `findFixOriginal` | 2537 | a | `ids::FIND_FIX_ORIGINAL` | — | без привязки | — |
| `findFixText` | 2537 | span | `ids::FIND_FIX_TEXT` | 1 | текст | Текст кнопки «искать исходное» |
| `findInput` | 2536 | input | `ids::FIND_INPUT` | 1 | атрибуты: `value` | Поле поиска по странице |
| `fixAsk` | 2157 | div | `ids::FIX_ASK` | 1 | классы: `show` | Блок «Заработало?» после шагов исправления сайта |
| `fixAskText` | 2158 | div | `ids::FIX_ASK_TEXT` | 1 | текст | Вопрос «Заработало?» после исправления |
| `fixConfirm` | 2153 | div | `ids::FIX_CONFIRM` | 1 | классы: `show` | Подтверждение сброса данных сайта: «Сбросить и перезагрузить» и «Отмена» |
| `fixHandoff` | 2150 | button | `ids::FIX_HANDOFF` | 1 | классы: `tried` | Кнопка «Открыть в другом браузере» |
| `fixNoCache` | 2148 | button | `ids::FIX_NO_CACHE` | 1 | классы: `tried` | Кнопка «Обновить без кэша» |
| `fixNote` | 2161 | div | `ids::FIX_NOTE` | 1 | текст | Примечание под лесенкой «Сайт работает не так?» (текст ставит браузер) |
| `fixPanel` | 2145 | div | `ids::FIX_PANEL` | — | без привязки | — |
| `fixReport` | 2151 | button | `ids::FIX_REPORT` | — | без привязки | — |
| `fixReset` | 2149 | button | `ids::FIX_RESET` | 1 | классы: `tried` | Кнопка «Сбросить данные сайта» |
| `fixSteps` | 2147 | div | `ids::FIX_STEPS` | 1 | классы: `hide` | Шаги исправления сайта в лесенке «Сайт работает не так?» |
| `focusDone` | 2656 | div | `ids::FOCUS_DONE` | 1 | классы: `show` | Сообщение о завершении таймера фокуса |
| `focusTime` | 2652 | span | `ids::FOCUS_TIME` | 1 | текст | Время на таймере фокуса |
| `focusTimer` | 2650 | div | `ids::FOCUS_TIMER` | 1 | классы: `open` | Таймер фокуса (помодоро) |
| `focusToggle` | 2653 | button | `ids::FOCUS_TOGGLE` | — | без привязки | — |
| `focusToggleIcon` | 2653 | use | `ids::FOCUS_TOGGLE_ICON` | 1 | атрибуты: `href` | Значок кнопки включения фокуса |
| `hangBar` | 1799 | div | `ids::HANG_BAR` | 2 | классы: `open` | Панель «Страница не отвечает» |
| `hangMeta` | 1802 | div | `ids::HANG_META` | 1 | текст | Пояснение на панели «Страница не отвечает» |
| `hangReloadBtn` | 1807 | button | `ids::HANG_RELOAD_BTN` | — | без привязки | — |
| `hangStopBtn` | 1808 | button | `ids::HANG_STOP_BTN` | — | без привязки | — |
| `hangTitle` | 1802 | div | `ids::HANG_TITLE` | — | без привязки | — |
| `hangWaitBtn` | 1806 | button | `ids::HANG_WAIT_BTN` | — | без привязки | — |
| `hbarTabs` | 2043 | div | `ids::HBAR_TABS` | 3 | через `apply_hbar_tab_freeze`, `rebuild_hbar_tab_list` | Список вкладок при горизонтальной раскладке |
| `helpChip` | 2067 | div | `ids::HELP_CHIP` | 1 | классы: `show` | Чип «Сайт работает не так?» |
| `helpChipDismiss` | 2067 | button | `ids::HELP_CHIP_DISMISS` | — | без привязки | — |
| `helpChipOpen` | 2067 | button | `ids::HELP_CHIP_OPEN` | — | без привязки | — |
| `helpChipText` | 2067 | span | `ids::HELP_CHIP_TEXT` | 1 | текст | Текст чипа «Сайт работает не так?» |
| `histBanner` | 2303 | div | `ids::HIST_BANNER` | 1 | атрибуты: `style` | Предупреждение, что история в этой сессии не сохраняется |
| `i-back` | 1704 | symbol | `ids::I_BACK` | — | без привязки | — |
| `i-bell` | 1728 | symbol | `ids::I_BELL` | — | без привязки | — |
| `i-book` | 1712 | symbol | `ids::I_BOOK` | — | без привязки | — |
| `i-calendar` | 1729 | symbol | `ids::I_CALENDAR` | — | без привязки | — |
| `i-camera` | 1723 | symbol | `ids::I_CAMERA` | — | без привязки | — |
| `i-chevleft` | 1734 | symbol | `ids::I_CHEVLEFT` | — | без привязки | — |
| `i-chevright` | 1735 | symbol | `ids::I_CHEVRIGHT` | — | без привязки | — |
| `i-clock` | 1713 | symbol | `ids::I_CLOCK` | — | без привязки | — |
| `i-code` | 1732 | symbol | `ids::I_CODE` | — | без привязки | — |
| `i-copy` | 1727 | symbol | `ids::I_COPY` | — | без привязки | — |
| `i-down` | 1706 | symbol | `ids::I_DOWN` | — | без привязки | — |
| `i-download` | 1717 | symbol | `ids::I_DOWNLOAD` | — | без привязки | — |
| `i-ext` | 1726 | symbol | `ids::I_EXT` | — | без привязки | — |
| `i-folder` | 1720 | symbol | `ids::I_FOLDER` | — | без привязки | — |
| `i-fwd` | 1705 | symbol | `ids::I_FWD` | — | без привязки | — |
| `i-gear` | 1716 | symbol | `ids::I_GEAR` | — | без привязки | — |
| `i-grid` | 1721 | symbol | `ids::I_GRID` | — | без привязки | — |
| `i-list` | 1722 | symbol | `ids::I_LIST` | — | без привязки | — |
| `i-lock` | 1736 | symbol | `ids::I_LOCK` | — | без привязки | — |
| `i-menu` | 1730 | symbol | `ids::I_MENU` | — | без привязки | — |
| `i-mic` | 1724 | symbol | `ids::I_MIC` | — | без привязки | — |
| `i-moon` | 1719 | symbol | `ids::I_MOON` | — | без привязки | — |
| `i-panel` | 1731 | symbol | `ids::I_PANEL` | — | без привязки | — |
| `i-pause` | 1738 | symbol | `ids::I_PAUSE` | — | без привязки | — |
| `i-play` | 1737 | symbol | `ids::I_PLAY` | — | без привязки | — |
| `i-plus` | 1714 | symbol | `ids::I_PLUS` | — | без привязки | — |
| `i-printer` | 1740 | symbol | `ids::I_PRINTER` | — | без привязки | — |
| `i-reload` | 1707 | symbol | `ids::I_RELOAD` | — | без привязки | — |
| `i-search` | 1708 | symbol | `ids::I_SEARCH` | — | без привязки | — |
| `i-shield` | 1710 | symbol | `ids::I_SHIELD` | — | без привязки | — |
| `i-spark` | 1711 | symbol | `ids::I_SPARK` | — | без привязки | — |
| `i-star` | 1709 | symbol | `ids::I_STAR` | — | без привязки | — |
| `i-sun` | 1718 | symbol | `ids::I_SUN` | — | без привязки | — |
| `i-tabicon` | 1733 | symbol | `ids::I_TABICON` | — | без привязки | — |
| `i-translate` | 1739 | symbol | `ids::I_TRANSLATE` | — | без привязки | — |
| `i-trash` | 1725 | symbol | `ids::I_TRASH` | — | без привязки | — |
| `i-x` | 1715 | symbol | `ids::I_X` | — | без привязки | — |
| `inspHint` | 2575 | div | `ids::INSP_HINT` | 1 | текст | Подсказка инспектора |
| `inspLabel` | 2573 | div | `ids::INSP_LABEL` | 1 | текст | Заголовок инспектора |
| `inspNet` | 2577 | div | `ids::INSP_NET` | 1 | через `bind_net_rows` | Список сетевых запросов страницы в инспекторе |
| `inspNode` | 2574 | div | `ids::INSP_NODE` | 1 | текст | Узел, выбранный в инспекторе |
| `inspPanel` | 2565 | div | `ids::INSP_PANEL` | 2 | классы: `open` | Панель инспектора |
| `inspPos` | 2566 | span | `ids::INSP_POS` | 1 | текст | Заголовок панели инспектора |
| `inspRows` | 2576 | div | `ids::INSP_ROWS` | 1 | через `attach_child`, `remove_children_with_class` | Строки свойств выбранного элемента в инспекторе |
| `inspTabComputed` | 2570 | button | `ids::INSP_TAB_COMPUTED` | 1 | классы: `active` | Вкладка «Computed» инспектора |
| `inspTabElements` | 2568 | button | `ids::INSP_TAB_ELEMENTS` | 1 | классы: `active` | Вкладка «Elements» инспектора |
| `inspTabNetwork` | 2571 | button | `ids::INSP_TAB_NETWORK` | 1 | классы: `active` | Вкладка «Network» инспектора |
| `inspTabStyles` | 2569 | button | `ids::INSP_TAB_STYLES` | 1 | классы: `active` | Вкладка «Styles» инспектора |
| `lockBtn` | 2064 | button | `ids::LOCK_BTN` | — | без привязки | — |
| `loginBar` | 1758 | div | `ids::LOGIN_BAR` | 2 | классы: `fill`, `generate`, `open` | Панель предложения сохранить пароль |
| `loginGenBtn` | 1765 | button | `ids::LOGIN_GEN_BTN` | — | без привязки | — |
| `loginMeta` | 1761 | div | `ids::LOGIN_META` | 1 | текст | Пояснение на панели сохранения пароля |
| `loginNeverBtn` | 1767 | button | `ids::LOGIN_NEVER_BTN` | 1 | текст | Кнопка «Никогда для этого сайта» при сохранении пароля |
| `loginNextBtn` | 1766 | button | `ids::LOGIN_NEXT_BTN` | — | без привязки | — |
| `loginSaveBtn` | 1768 | button | `ids::LOGIN_SAVE_BTN` | 1 | текст | Кнопка «Сохранить» пароль |
| `loginTitle` | 1761 | div | `ids::LOGIN_TITLE` | 1 | текст | Заголовок панели сохранения пароля |
| `mainCol` | 2021 | div | `ids::MAIN_COL` | 1 | атрибуты: `style` | Колонка страницы справа от рейки: в скине «Призма» она несёт рамку цвета пространства вокруг страницы |
| `mediaBar` | 1773 | div | `ids::MEDIA_BAR` | 2 | классы: `open` | Панель воспроизведения медиа |
| `mediaHideBtn` | 1780 | button | `ids::MEDIA_HIDE_BTN` | — | без привязки | — |
| `mediaInstallBtn` | 1781 | button | `ids::MEDIA_INSTALL_BTN` | 1 | текст | Кнопка установки кодека для медиа (текст ставит браузер) |
| `mediaMeta` | 1776 | div | `ids::MEDIA_META` | 1 | текст | Пояснение на панели медиа |
| `mediaTitle` | 1776 | div | `ids::MEDIA_TITLE` | 1 | текст | Заголовок панели медиа |
| `networkPanel` | 2555 | div | `ids::NETWORK_PANEL` | 2 | классы: `open` | Панель сети инструментов разработчика |
| `noProxyBtn` | 2129 | button | `ids::NO_PROXY_BTN` | 1 | текст | Кнопка «Напрямую» — открыть сайт в обход прокси |
| `noProxyPresetBtn` | 2136 | button | `ids::NO_PROXY_PRESET_BTN` | — | без привязки | — |
| `noProxyPresetRow` | 2131 | div | `ids::NO_PROXY_PRESET_ROW` | 1 | классы: `show` | Строка «Пресеты «напрямую»» в настройках с кнопкой «Добавить»; видна, только когда прокси настроен |
| `noProxyRow` | 2124 | div | `ids::NO_PROXY_ROW` | 1 | классы: `show` | Строка настройки «напрямую» (без прокси) |
| `noteComment` | 2705 | div | `ids::NOTE_COMMENT` | 1 | текст | Поле комментария к заметке |
| `noteOverlay` | 2696 | div | `ids::NOTE_OVERLAY` | 2 | классы: `open` | Окно заметки о фрагменте страницы |
| `noteSel` | 2704 | blockquote | `ids::NOTE_SEL` | 1 | текст | Выделенный фрагмент страницы в заметке |
| `noteUrl` | 2703 | div | `ids::NOTE_URL` | 1 | текст | Адрес страницы в заметке |
| `omniDropdown` | 2076 | div | `ids::OMNI_DROPDOWN` | 1 | классы: `open`; через `attach_child`, `remove_children_with_class` | Выпадающий список подсказок адресной строки |
| `omniInput` | 2065 | input | `ids::OMNI_INPUT` | 4 | атрибуты: `placeholder`, `value` | Адресная строка: поиск или адрес |
| `omniWarn` | 2074 | div | `ids::OMNI_WARN` | 1 | классы: `show`; через `append_text`, `attach_child` | Предупреждение об омоглифах в адресе |
| `pageCtxMenu` | 2679 | div | `ids::PAGE_CTX_MENU` | 2 | классы: `open`; атрибуты: `style`; через `attach_child`, `remove_children_with_class` | Меню страницы по правой кнопке |
| `pageTitle` | 2262 | h1 | `ids::PAGE_TITLE` | — | без привязки | — |
| `pageUrl` | 2261 | div | `ids::PAGE_URL` | — | без привязки | — |
| `pbStageCss` | 2944 | i | `ids::PB_STAGE_CSS` | 1 | атрибуты: `data-tip` | Ячейка CSS в полном ряду этапов «ЛУЧа» |
| `pbStageHtml` | 2944 | i | `ids::PB_STAGE_HTML` | 1 | атрибуты: `data-tip` | Ячейка HTML в полном ряду этапов «ЛУЧа» |
| `pbStageJs` | 2944 | i | `ids::PB_STAGE_JS` | 1 | атрибуты: `data-tip` | Ячейка JS в полном ряду этапов «ЛУЧа» |
| `pbStageLayout` | 2944 | i | `ids::PB_STAGE_LAYOUT` | 1 | атрибуты: `data-tip` | Ячейка LAYOUT в полном ряду этапов «ЛУЧа» |
| `pbStageNet` | 2944 | i | `ids::PB_STAGE_NET` | 1 | атрибуты: `data-tip` | Ячейка СЕТЬ в полном ряду этапов «ЛУЧа» |
| `pbStagePaint` | 2944 | i | `ids::PB_STAGE_PAINT` | 1 | атрибуты: `data-tip` | Ячейка PAINT в полном ряду этапов «ЛУЧа» |
| `permDesc` | 2482 | div | `ids::PERM_DESC` | 1 | текст | Пояснение в разделе разрешений сайтов |
| `permDomain` | 2163 | span | `ids::PERM_DOMAIN` | 1 | текст | Адрес сайта в поповере разрешений |
| `permList` | 2483 | div | `ids::PERM_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список разрешений сайта |
| `permPopover` | 2104 | div | `ids::PERM_POPOVER` | 3 | классы: `open`; детям — текст, классы: `show` | Поповер разрешений сайта |
| `piCssMs` | 2951 | span | `ids::PI_CSS_MS` | 1 | текст | Время этапа CSS в инспекторе конвейера «ЛУЧа» |
| `piHtmlMs` | 2950 | span | `ids::PI_HTML_MS` | 1 | текст | Время этапа HTML в инспекторе конвейера «ЛУЧа» |
| `piJsMs` | 2954 | span | `ids::PI_JS_MS` | 1 | текст | Время этапа JS в инспекторе конвейера «ЛУЧа» |
| `piLayoutMs` | 2952 | span | `ids::PI_LAYOUT_MS` | 1 | текст | Время этапа LAYOUT в инспекторе конвейера «ЛУЧа» |
| `piNetMs` | 2949 | span | `ids::PI_NET_MS` | 1 | текст | Время этапа СЕТЬ в инспекторе конвейера «ЛУЧа» |
| `piPaintMs` | 2953 | span | `ids::PI_PAINT_MS` | 1 | текст | Время этапа PAINT в инспекторе конвейера «ЛУЧа» |
| `pipCard` | 2682 | div | `ids::PIP_CARD` | 2 | классы: `open`, `playing`; атрибуты: `style` | Карточка «картинка-в-картинке» |
| `pipClose` | 2686 | button | `ids::PIP_CLOSE` | — | без привязки | — |
| `pipHeader` | 2684 | div | `ids::PIP_HEADER` | — | без привязки | — |
| `pipPlay` | 2688 | button | `ids::PIP_PLAY` | — | без привязки | — |
| `pipPoster` | 2683 | img | `ids::PIP_POSTER` | 1 | классы: `empty`; атрибуты: `src` | Кадр видео в «картинке-в-картинке» |
| `pipTitle` | 2685 | div | `ids::PIP_TITLE` | 1 | текст | Заголовок «картинки-в-картинке» |
| `popupBtn` | 2069 | button | `ids::POPUP_BTN` | 1 | классы: `show` | Кнопка «Всплывающее окно заблокировано» |
| `popupLabel` | 2069 | span | `ids::POPUP_LABEL` | 1 | текст | Число заблокированных всплывающих окон |
| `printBgCheck` | 2817 | input | `ids::PRINT_BG_CHECK` | 1 | атрибуты: `checked` | Флажок «Фон и графика» в диалоге печати |
| `printOrientationSelect` | 2815 | select | `ids::PRINT_ORIENTATION_SELECT` | 1 | детям — атрибуты: `selected` | Выбор ориентации в диалоге печати |
| `printOverlay` | 2796 | div | `ids::PRINT_OVERLAY` | 3 | классы: `open` | Диалог печати |
| `prismAcct` | 2960 | button | `ids::PRISM_ACCT` | 1 | атрибуты: `data-tab-id` | Чип аккаунта активной вкладки в крошках верхней линии (скин «призма») |
| `prismAcctDot` | 2960 | span | `ids::PRISM_ACCT_DOT` | 1 | атрибуты: `style` | Точка цвета аккаунта в чипе крошек |
| `prismAcctName` | 2960 | span | `ids::PRISM_ACCT_NAME` | 1 | текст | Имя аккаунта в чипе крошек |
| `prismBeam` | 2944 | div | `ids::PRISM_BEAM` | 1 | классы: `full`; атрибуты: `data-blocked`, `data-loading` | Индикатор «ЛУЧ»: полоса загрузки, время последней загрузки, точка блокировок (скин «призма») |
| `prismBeamBar` | 2944 | span | `ids::PRISM_BEAM_BAR` | 1 | атрибуты: `style` | Полоса «ЛУЧа» — ход загрузки страницы |
| `prismBeamBlk` | 2944 | span | `ids::PRISM_BEAM_BLK` | — | без привязки | — |
| `prismBeamMs` | 2944 | i | `ids::PRISM_BEAM_MS` | 1 | текст | Метка «ЛУЧа» — суммарное время последней загрузки |
| `prismBeamStages` | 2944 | span | `ids::PRISM_BEAM_STAGES` | — | без привязки | — |
| `prismBrand` | 2943 | div | `ids::PRISM_BRAND` | — | без привязки | — |
| `prismCorners` | 2860 | div | `ids::PRISM_CORNERS` | 4 | детям — атрибуты: `style` | Угловые засечки рамки страницы цветом активного пространства (скин «Призма»), декор поверх страницы |
| `prismCrumbTab` | 2962 | span | `ids::PRISM_CRUMB_TAB` | 1 | текст | Крошка активной вкладки в верхней линии «Призмы» |
| `prismCrumbWs` | 2958 | span | `ids::PRISM_CRUMB_WS` | 1 | текст; атрибуты: `data-ws-id` | Крошка пространства в верхней линии «Призмы»; клик переключает пространство |
| `prismCrumbs` | 2957 | div | `ids::PRISM_CRUMBS` | — | без привязки | — |
| `prismDialBtn` | 2971 | button | `ids::PRISM_DIAL_BTN` | — | без привязки | — |
| `prismInspNow` | 2948 | button | `ids::PRISM_INSP_NOW` | 1 | текст | Строка «сейчас: этап» в инспекторе конвейера; клик закрывает инспектор |
| `prismInspector` | 2947 | div | `ids::PRISM_INSPECTOR` | 1 | классы: `show` | Инспектор конвейера «Призмы»: шесть этапов загрузки с крейтом и временем |
| `prismKnowBtn` | 2968 | button | `ids::PRISM_KNOW_BTN` | — | без привязки | — |
| `prismLens` | 2980 | div | `ids::PRISM_LENS` | 2 | классы: `show` | Панель инструментов страницы «Призмы»: видна только на http(s), кнопки линзы |
| `prismLensNight` | 2981 | button | `ids::PRISM_LENS_NIGHT` | 1 | классы: `on`; атрибуты: `data-tip` | Кнопка «🌓» в линзе инструментов страницы: показывает и переключает ночной режим открытого сайта |
| `prismLensReader` | 2981 | button | `ids::PRISM_LENS_READER` | — | без привязки | Кнопка «☰» в линзе «Призмы»: режим чтения, тот же путь, что F9 |
| `prismLensShot` | 2981 | button | `ids::PRISM_LENS_SHOT` | — | без привязки | Кнопка «📷» в линзе «Призмы»: снимок страницы в PNG и показ в новой вкладке |
| `prismLensSpeak` | 2981 | button | `ids::PRISM_LENS_SPEAK` | — | без привязки | Кнопка «♪» в линзе «Призмы»: чтение страницы вслух, повторный клик — стоп |
| `prismLensWeight` | 2981 | button | `ids::PRISM_LENS_WEIGHT` | 1 | текст | Кнопка «⚖» в линзе «Призмы»: вес текущей загрузки и пометка «тяж.» при блокирующем JS дольше порога |
| `prismLinkPeek` | 2997 | div | `ids::PRISM_LINK_PEEK` | 3 | классы: `show`; атрибуты: `style` | Peek-карточка ссылки «Призмы»: у курсора после задержки наведения или сразу с Alt; «Закрыть»/«Открыть», Esc и увод снимают |
| `prismLinkPeekAcct` | 3000 | b | `ids::PRISM_LINK_PEEK_ACCT` | 2 | текст; атрибуты: `style` | Аккаунт вкладки, где откроется ссылка, — цветом аккаунта; без аккаунта серый |
| `prismLinkPeekClose` | 3001 | button | `ids::PRISM_LINK_PEEK_CLOSE` | — | без привязки | Кнопка «Закрыть» Peek-карточки ссылки |
| `prismLinkPeekOpen` | 3001 | button | `ids::PRISM_LINK_PEEK_OPEN` | — | без привязки | Кнопка «Открыть» Peek-карточки ссылки — ведёт адрес в той вкладке, где ссылка наведена |
| `prismLinkPeekTitle` | 2998 | b | `ids::PRISM_LINK_PEEK_TITLE` | 1 | текст | Название ссылки в Peek-карточке: title/текст <a>, иначе адрес |
| `prismLinkPeekUrl` | 2999 | span | `ids::PRISM_LINK_PEEK_URL` | 1 | текст | Адрес, куда ведёт ссылка, в Peek-карточке |
| `prismLinkPeekWs` | 3000 | b | `ids::PRISM_LINK_PEEK_WS` | 2 | текст; атрибуты: `style` | Пространство, где откроется ссылка, — цветом пространства (та же пара, что у половин подчёркивания) |
| `prismLogo` | 2942 | div | `ids::PRISM_LOGO` | — | без привязки | — |
| `prismProfileBtn` | 2969 | button | `ids::PRISM_PROFILE_BTN` | — | без привязки | — |
| `prismRailFoot` | 2974 | div | `ids::PRISM_RAIL_FOOT` | — | без привязки | — |
| `prismRight` | 2965 | div | `ids::PRISM_RIGHT` | — | без привязки | — |
| `prismShieldBtn` | 2967 | button | `ids::PRISM_SHIELD_BTN` | — | без привязки | — |
| `prismSpectro` | 2966 | div | `ids::PRISM_SPECTRO` | 1 | через `reconcile_row_list` | Спектрометр сети «Призмы»: столбики последних запросов, красный — заблокирован щитами; клик открывает журнал сети |
| `prismStatNet` | 3005 | span | `ids::PRISM_STAT_NET` | 1 | текст | Строка статуса «Призмы»: запросы и блокировки из модели, остальное — demo |
| `prismStatPhase` | 3006 | span | `ids::PRISM_STAT_PHASE` | 1 | текст | Строка статуса «Призмы»: этап конвейера загрузки прямо сейчас |
| `prismStatShields` | 3009 | span | `ids::PRISM_STAT_SHIELDS` | 1 | текст | Строка статуса «Призмы»: ЩИТЫ ВКЛ/ВЫКЛ по site_shields_on |
| `prismStatSkin` | 3012 | span | `ids::PRISM_STAT_SKIN` | — | без привязки | — |
| `prismStatTabs` | 2976 | span | `ids::PRISM_STAT_TABS` | 1 | текст | Счётчик подвала рейки «Призмы»: сколько вкладок открыто |
| `prismStatVim` | 3011 | span | `ids::PRISM_STAT_VIM` | 1 | текст | Строка статуса «Призмы»: живой режим ввода — Normal, Insert или Выкл |
| `prismStatus` | 3004 | div | `ids::PRISM_STATUS` | — | без привязки | — |
| `prismTabPreview` | 2991 | div | `ids::PRISM_TAB_PREVIEW` | 2 | классы: `show`; атрибуты: `style` | Карточка превью вкладки «Призмы»: справа от строки рейки после задержки наведения; закрывается уводом и Esc |
| `prismTabPreviewMeta` | 2994 | span | `ids::PRISM_TAB_PREVIEW_META` | 1 | текст | Строка меты карточки превью: группа · аккаунт · закрепление · память · история |
| `prismTabPreviewTitle` | 2992 | b | `ids::PRISM_TAB_PREVIEW_TITLE` | 1 | текст | Заголовок вкладки на карточке превью |
| `prismTabPreviewUrl` | 2993 | span | `ids::PRISM_TAB_PREVIEW_URL` | 1 | текст | Адрес вкладки на карточке превью |
| `prismWeightCard` | 2984 | div | `ids::PRISM_WEIGHT_CARD` | 2 | классы: `show` | Карточка веса страницы «Призмы»: сумма тел ответов, блокирующий JS и кнопки «Усыпить вкладку», «Перезагрузить без кэша» |
| `prismWeightJs` | 2987 | span | `ids::PRISM_WEIGHT_JS` | 1 | текст | Строка «блок. JS» в карточке веса — время JS-этапа конвейера на каркасе страницы |
| `prismWeightTotal` | 2986 | span | `ids::PRISM_WEIGHT_TOTAL` | 1 | текст | Строка «тело ответов» в карточке веса — сумма размеров ответов текущей загрузки |
| `prismZenBtn` | 2970 | button | `ids::PRISM_ZEN_BTN` | — | без привязки | — |
| `privacyPanel` | 2629 | div | `ids::PRIVACY_PANEL` | 2 | классы: `open` | Панель приватности |
| `profileFrame` | 1847 | div | `ids::PROFILE_FRAME` | 3 | — | Рамка окна, окрашенная по профилю |
| `profileMenu` | 1862 | div | `ids::PROFILE_MENU` | 2 | классы: `open`; через `find_descendants_by_class` | Меню профилей |
| `profileMenuH` | 2028 | div | `ids::PROFILE_MENU_H` | 1 | классы: `open`; через `find_descendants_by_class` | Меню профилей при горизонтальной раскладке |
| `profileName` | 1859 | div | `ids::PROFILE_NAME` | — | без привязки | — |
| `profileNameH` | 2027 | span | `ids::PROFILE_NAME_H` | — | без привязки | — |
| `profileSub` | 1860 | div | `ids::PROFILE_SUB` | — | без привязки | — |
| `pvAllowed` | 2631 | span | `ids::PV_ALLOWED` | 1 | текст | Число разрешённых запросов в панели приватности |
| `pvBlocked` | 2631 | span | `ids::PV_BLOCKED` | 1 | текст | Число заблокированных запросов в панели приватности |
| `pvList` | 2632 | div | `ids::PV_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список запросов в панели приватности |
| `pvPosition` | 2631 | span | `ids::PV_POSITION` | 1 | текст | Указатель прокрутки списка запросов в панели приватности: «показано/всего»; пуст, когда список помещается целиком |
| `pwDesc` | 2469 | div | `ids::PW_DESC` | 1 | текст | Пояснение в разделе сохранённых паролей |
| `pwList` | 2470 | div | `ids::PW_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых паролей |
| `readLaterPanel` | 2636 | div | `ids::READ_LATER_PANEL` | 2 | классы: `open` | Панель «Читать позже» |
| `rightSidebar` | 2836 | div | `ids::RIGHT_SIDEBAR` | 1 | классы: `open`; через `find_descendant_by_class` | Правая боковая панель |
| `rlList` | 2638 | div | `ids::RL_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список страниц «Читать позже» |
| `rlTitle` | 2637 | span | `ids::RL_TITLE` | 1 | текст | Заголовок панели «Читать позже» |
| `rsBodyAi` | 2846 | div | `ids::RS_BODY_AI` | 1 | атрибуты: `style` | Область переписки с ИИ в правой панели |
| `rsBodyWeb` | 2851 | div | `ids::RS_BODY_WEB` | 1 | атрибуты: `style` | Область веб-результатов в правой панели (по умолчанию скрыта) |
| `rsTitle` | 2839 | div | `ids::RS_TITLE` | 1 | текст | Заголовок правой панели |
| `sbSectionLabel` | 1923 | div | `ids::SB_SECTION_LABEL` | — | без привязки | — |
| `sbTabs` | 1922 | div | `ids::SB_TABS` | 5 | через `rebuild_tab_list` | Список вкладок в сайдбаре |
| `scList` | 2756 | div | `ids::SC_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сочетаний клавиш |
| `securityBackBtn` | 1842 | button | `ids::SECURITY_BACK_BTN` | — | без привязки | — |
| `securityBox` | 1832 | div | `ids::SECURITY_BOX` | 2 | классы: `has-other`, `has-time`, `no-proceed`, `open` | Окно предупреждения безопасности сайта |
| `securityDetail` | 1835 | div | `ids::SECURITY_DETAIL` | 1 | текст | Подробности предупреждения безопасности |
| `securityMessage` | 1835 | div | `ids::SECURITY_MESSAGE` | 1 | текст | Сообщение предупреждения безопасности |
| `securityOtherAnyBtn` | 1840 | button | `ids::SECURITY_OTHER_ANY_BTN` | — | без привязки | — |
| `securityOtherBtn` | 1839 | button | `ids::SECURITY_OTHER_BTN` | — | без привязки | — |
| `securityProceedBtn` | 1838 | button | `ids::SECURITY_PROCEED_BTN` | 1 | текст | Кнопка перехода на сайт вопреки предупреждению |
| `securityTimeBtn` | 1841 | button | `ids::SECURITY_TIME_BTN` | — | без привязки | — |
| `securityTitle` | 1835 | div | `ids::SECURITY_TITLE` | 1 | текст | Заголовок предупреждения безопасности |
| `setLayoutLabel` | 2449 | span | `ids::SET_LAYOUT_LABEL` | 1 | текст | Надпись текущей раскладки вкладок: «Вертикальные» или «Горизонтальные» |
| `shieldBtn` | 2071 | button | `ids::SHIELD_BTN` | — | без привязки | — |
| `shieldSiteRow` | 2110 | div | `ids::SHIELD_SITE_ROW` | — | без привязки | — |
| `shieldSiteState` | 2113 | div | `ids::SHIELD_SITE_STATE` | 1 | текст | Состояние щитов для сайта |
| `shieldSiteToggle` | 2115 | div | `ids::SHIELD_SITE_TOGGLE` | 1 | классы: `on` | Переключатель щитов для текущего сайта |
| `shieldStats` | 2105 | div | `ids::SHIELD_STATS` | — | без привязки | — |
| `shieldTabOnceBtn` | 2122 | button | `ids::SHIELD_TAB_ONCE_BTN` | 1 | текст | Кнопка «Отключить» щиты на один раз для вкладки |
| `shieldTabOnceRow` | 2117 | div | `ids::SHIELD_TAB_ONCE_ROW` | 1 | классы: `show` | Строка «щиты на один раз» в настройках |
| `shortcutsOverlay` | 2748 | div | `ids::SHORTCUTS_OVERLAY` | 3 | классы: `open` | Окно со списком сочетаний клавиш |
| `sidebar` | 1855 | aside | `ids::SIDEBAR` | 1 | классы: `collapsed` | Сайдбар с вкладками |
| `siteDataBtn` | 2486 | button | `ids::SITE_DATA_BTN` | 1 | атрибуты: `data-site` | Кнопка удаления данных сайта |
| `siteDataDesc` | 2485 | div | `ids::SITE_DATA_DESC` | — | без привязки | — |
| `siteDataSite` | 2486 | div | `ids::SITE_DATA_SITE` | 1 | текст | Адрес сайта в списке данных сайтов |
| `siteLogo` | 2256 | div | `ids::SITE_LOGO` | — | без привязки | — |
| `spellDesc` | 2491 | div | `ids::SPELL_DESC` | 1 | текст | Пояснение в разделе орфографии |
| `spellLangList` | 2495 | div | `ids::SPELL_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков проверки орфографии |
| `spellToggle` | 2492 | div | `ids::SPELL_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять орфографию» |
| `statAds` | 2107 | span | `ids::STAT_ADS` | — | без привязки | — |
| `statFp` | 2108 | span | `ids::STAT_FP` | — | без привязки | — |
| `statTrackers` | 2106 | span | `ids::STAT_TRACKERS` | 1 | текст | Счётчик заблокированных трекеров |
| `tabCtxClose` | 2661 | button | `ids::TAB_CTX_CLOSE` | — | без привязки | — |
| `tabCtxCloseOthers` | 2669 | button | `ids::TAB_CTX_CLOSE_OTHERS` | — | без привязки | — |
| `tabCtxCloseRight` | 2670 | button | `ids::TAB_CTX_CLOSE_RIGHT` | — | без привязки | — |
| `tabCtxDuplicate` | 2660 | button | `ids::TAB_CTX_DUPLICATE` | — | без привязки | — |
| `tabCtxMenu` | 2659 | div | `ids::TAB_CTX_MENU` | 2 | классы: `open`; атрибуты: `style` | Меню вкладки по правой кнопке |
| `tabCtxMoveWs` | 2664 | button | `ids::TAB_CTX_MOVE_WS` | — | без привязки | — |
| `tabCtxNewGroup` | 2665 | button | `ids::TAB_CTX_NEW_GROUP` | — | без привязки | — |
| `tabCtxNewWindow` | 2663 | button | `ids::TAB_CTX_NEW_WINDOW` | — | без привязки | — |
| `tabCtxOther` | 2672 | button | `ids::TAB_CTX_OTHER` | — | без привязки | — |
| `tabCtxOtherCalls` | 2675 | button | `ids::TAB_CTX_OTHER_CALLS` | — | без привязки | — |
| `tabCtxOtherCrypto` | 2673 | button | `ids::TAB_CTX_OTHER_CRYPTO` | — | без привязки | — |
| `tabCtxOtherDrm` | 2674 | button | `ids::TAB_CTX_OTHER_DRM` | — | без привязки | — |
| `tabCtxPin` | 2662 | button | `ids::TAB_CTX_PIN` | 1 | текст | Пункт «Закрепить» в меню вкладки |
| `tabCtxRenameGroup` | 2668 | button | `ids::TAB_CTX_RENAME_GROUP` | — | без привязки | — |
| `tabCtxReopen` | 2671 | button | `ids::TAB_CTX_REOPEN` | — | без привязки | — |
| `tabCtxToggleGroup` | 2666 | button | `ids::TAB_CTX_TOGGLE_GROUP` | 1 | текст | Пункт «Свернуть или развернуть группу» в меню вкладки |
| `tabCtxUngroup` | 2667 | button | `ids::TAB_CTX_UNGROUP` | — | без привязки | — |
| `translateLangList` | 2504 | div | `ids::TRANSLATE_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков перевода |
| `translateModel` | 2501 | div | `ids::TRANSLATE_MODEL` | 1 | текст | Поле модели перевода |
| `updAutoToggle` | 2384 | div | `ids::UPD_AUTO_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять обновления автоматически» |
| `updCheckStatus` | 2385 | div | `ids::UPD_CHECK_STATUS` | 1 | текст | Строка версии и проверки обновлений |
| `updDownloadBtn` | 1752 | button | `ids::UPD_DOWNLOAD_BTN` | 1 | классы: `hidden` | Кнопка «Скачать» обновление |
| `updMeta` | 1748 | div | `ids::UPD_META` | 1 | текст | Пояснение на панели обновления |
| `updRestartBtn` | 1753 | button | `ids::UPD_RESTART_BTN` | 1 | классы: `hidden` | Кнопка «Перезапустить и обновить» |
| `updTitle` | 1748 | div | `ids::UPD_TITLE` | 1 | текст | Заголовок панели обновления |
| `updateBar` | 1745 | div | `ids::UPDATE_BAR` | 3 | классы: `open` | Панель обновления браузера |
| `view-bookmarks` | 2330 | div | `ids::VIEW_BOOKMARKS` | 2 | классы: `active` | Вид «Закладки» |
| `view-history` | 2301 | div | `ids::VIEW_HISTORY` | 2 | классы: `active` | Вид «История» |
| `view-knowledge` | 2289 | div | `ids::VIEW_KNOWLEDGE` | 2 | классы: `active` | Вид «Знания»: заметки, читать позже, закладки и история одним списком |
| `view-newtab` | 2235 | div | `ids::VIEW_NEWTAB` | — | без привязки | — |
| `view-page` | 2253 | div | `ids::VIEW_PAGE` | 1 | классы: `active` | Вид «Страница» |
| `view-settings` | 2359 | div | `ids::VIEW_SETTINGS` | 2 | классы: `active` | Вид «Настройки» |
| `vimToggle` | 2453 | div | `ids::VIM_TOGGLE` | 1 | классы: `on` | Тумблер «Режим ввода Vim» в разделе Appearance настроек |
| `workspaceBar` | 2623 | div | `ids::WORKSPACE_BAR` | 2 | классы: `open` | Панель пространств |
| `wsbChips` | 2624 | div | `ids::WSB_CHIPS` | 1 | через `reconcile_row_list` | Строка пространств (чипы) |
| `zenBtn` | 2225 | button | `ids::ZEN_BTN` | — | без привязки | — |
| `zoomBtn` | 2068 | button | `ids::ZOOM_BTN` | 1 | классы: `show` | Кнопка масштаба страницы; клик сбрасывает масштаб |
| `zoomLabel` | 2068 | span | `ids::ZOOM_LABEL` | 1 | текст | Надпись масштаба страницы |

### G. Модель (`crates/chrome/src`)

`bind_model` отражает эти структуры в DOM до каждой раскладки хрома.

**`ChromeIdError`** (struct, `lib.rs:47`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `&'static str` | The missing element id (one of the `ids::*` constants). |

**`ChromeAccountModel`** (struct, `model/accounts.rs:19`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Record id from the `containers` store, round-tripped through |
| `name` | `String` | Display name shown in `.acct-name`. |
| `color` | `Option<String>` | `#RRGGBB` dot colour; `None` — a record without (or with an |
| `deletable` | `bool` | `false` for the four built-in accounts (PRISM-2: renameable, never |

**`ChromeAccountPopoverModel`** (struct, `model/accounts.rs:42`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the popover (`.open` class). |
| `tab_id` | `usize` | The tab whose row opened the picker, round-tripped through |
| `current` | `Option<i64>` | The tab's current account id: the matching row gets `.active`; |
| `tab_account` | `Option<String>` | The target tab's account label (from the shell's `Accounts` snapshot, |
| `manage` | `bool` | `true` shows the per-row rename/delete controls (`.manage` class on |
| `rename` | `Option<(i64, String)>` | The open rename row: account id plus the editable buffer written |

**`ChromeDialogModel`** (struct, `model/dialog.rs:15`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает диалог (`.open`). |
| `title` | `String` | Заголовок: «example.com сообщает». |
| `message` | `String` | Текст страницы. |
| `input` | `Option<String>` | `Some` — это `prompt`: показать поле с текстом (каретка дописана вызывающим). |
| `show_cancel` | `bool` | `false` скрывает «Отмена» (`alert`). |
| `ok_label` | `String` | Подпись основной кнопки. |
| `cancel_label` | `String` | Подпись «Отмена»; пусто — «Отмена». |
| `auth` | `Option<ChromeAuthModel>` | HTTP-AUTH-LIVE-1: `Some` — auth-вариант диалога (два поля вместо |

**`ChromeAuthModel`** (struct, `model/dialog.rs:37`)


| Элемент | Тип | Описание |
|---|---|---|
| `username` | `String` | Текст поля «Имя пользователя». |
| `password_masked` | `String` | Пароль, уже замаскированный звёздочками вызывающим (символ на символ). |
| `username_focused` | `bool` | `true` — фокус в поле имени; `false` — в поле пароля. |

**`ChromeHangBarModel`** (struct, `model/hang_bar.rs:12`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает панель (`.open`). |
| `meta` | `String` | `#hangMeta`: сколько секунд скрипт не возвращает управление. |

**`ChromeLoginOfferModel`** (struct, `model/login_bar.rs:12`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает панель (`.open`). |
| `title` | `String` | `#loginTitle`: «Сохранить пароль?» или «Обновить пароль?». |
| `meta` | `String` | `#loginMeta`: сайт и логин. Пароль сюда не попадает. |
| `save_label` | `String` | Текст на кнопке `#loginSaveBtn`. |
| `fill` | `bool` | Режим «подставлен сохранённый аккаунт»: вместо «Сохранить» — «Другой аккаунт». |
| `generate` | `bool` | Режим «предложить сгенерированный пароль» (форма регистрации): кнопка «Использовать». |
| `never_label` | `String` | Текст на кнопке `#loginNeverBtn`; пусто — «Никогда для этого сайта». |

**`ChromeMediaBarModel`** (struct, `model/media_bar.rs:12`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает панель (`.open`). |
| `title` | `String` | `#mediaTitle`: что нужно поставить. |
| `meta` | `String` | `#mediaMeta`: пояснение. |
| `install_label` | `String` | Текст на кнопке `#mediaInstallBtn`. |

**`ChromeSecurityModel`** (struct, `model/security.rs:13`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает экран (`.open`). |
| `title` | `String` | Заголовок: «Ваше подключение не защищено». |
| `message` | `String` | Что произошло, для какого узла. |
| `detail` | `String` | Техническая причина (текст ошибки сертификата, тип угрозы). |
| `proceed_label` | `String` | Подпись опасного действия «Всё равно перейти». |
| `other_browser` | `bool` | `true` показывает кнопку «Открыть в другом браузере» (`.has-other`): |
| `proceed_blocked` | `bool` | `true` прячет кнопку «Всё равно перейти» (`.no-proceed`): HSTS-хост и |
| `time_settings` | `bool` | `true` показывает кнопку «Настройки времени Windows» (`.has-time`): |

**`ChromeUpdateAction`** (enum, `model/update_bar.rs:16`)


| Элемент | Данные | Описание |
|---|---|---|
| `None` | — | No action button: a download is running, or the bar only reports an |
| `Download` | — | `#updDownloadBtn` («Скачать») — a verified newer version is available. |
| `Restart` | — | `#updRestartBtn` («Перезапустить и обновить») — the archive is staged. |

**`ChromeUpdateModel`** (struct, `model/update_bar.rs:30`)


| Элемент | Тип | Описание |
|---|---|---|
| `bar_open` | `bool` | `true` shows `#updateBar` (`.open`). |
| `title` | `String` | `#updTitle` text, e.g. «Доступна версия 0.6.0». |
| `meta` | `String` | `#updMeta` text — current version, progress or the failure reason. |
| `action` | `ChromeUpdateAction` | Which action button is visible. |
| `auto_check` | `bool` | `#updAutoToggle`'s `.on` class — `UpdateState::auto_check_updates`. |
| `check_status` | `String` | `#updCheckStatus` text — the last manual/automatic check's result. |

**`ChromeModel`** (struct, `model.rs:52`)


| Элемент | Тип | Описание |
|---|---|---|
| `dark_theme` | `bool` | `true` for the dark palette — bound to `body[data-theme]`. |
| `layout_vertical` | `bool` | `true` for the vertical sidebar layout, `false` for the horizontal tab |
| `profile_slug` | `Option<String>` | Chrome `data-profile` slug (`"personal"`/`"work"`/`"anonymous"`/ |
| `skin` | `String` | Chrome skin id bound to `body[data-skin]` — one of [`SKINS`]; the CSS |
| `deck_cards_open` | `bool` | `true` shows the deck skin's coverflow tab overview |
| `deck_zen` | `bool` | `true` hides the deck skin's bottom dock (`body[data-deck-zen]` → |
| `deck_blank` | `bool` | `true` when the active tab shows a blank/new-tab page |
| `profile_menu_open` | `bool` | `true` shows the profile dropdown (`#profileMenu`/`#profileMenuH`, |
| `tabs` | `Vec<ChromeTabModel>` | Open tabs, in strip order — only those of the active workspace |
| `tabs_in_workspace` | `usize` | How many tabs the active workspace has (PRISM-9) — the prism skin's |
| `tab_groups` | `Vec<ChromeTabGroupHeadModel>` | PRISM-17: group headers drawn in the rail above their first member row. |
| `workspaces` | `Vec<ChromeWorkspaceModel>` | Workspaces shown in the sidebar switcher. |
| `workspace_bar_open` | `bool` | `true` shows `#workspaceBar` (UX-CHROME-PANELS) — mirrors `WorkspacePanel::visible`. |
| `nav_beam` | `ChromeNavBeam` | «ЛУЧ» (PRISM-7): the prism skin's compressed load spectrum — mirrors |
| `active_account` | `ChromeActiveAccount` | Account chip next to the address in the prism top line (PRISM-7). |
| `tab_preview` | `ChromeTabPreviewModel` | PRISM-16: hover card over a sidebar tab row. |
| `link_peek` | `ChromeLinkPeekModel` | PRISM-19: Peek card for the link under the cursor (`#prismLinkPeek`). |
| `vim_on` | `bool` | PRISM-10: vim keybinding mode is on — the prism status cell reads |
| `vim_insert` | `bool` | PRISM-10: the vim sub-mode is Insert (typing passes through). Only |
| `hbar_tab_width` | `Option<f32>` | UX-TAB-CLOSE-FREEZE: `Some(w)` pins every `.hbar-tab` to `w` CSS px |
| `omnibox` | `OmniboxModel` | Omnibox `#omniInput` value + spoof-warning banner (CC-7). |
| `sidebar_collapsed` | `bool` | `true` narrows the vertical sidebar to its icon rail (`#sidebar.collapsed`, |
| `dropdown` | `ChromeDropdownModel` | `#omniDropdown` suggestion list + open state (CC-9). |
| `find` | `ChromeFindModel` | `#findBar` snapshot (CC-9). |
| `downloads_open` | `bool` | `true` shows `#downloadsPanel` (CC-9) — mirrors `DownloadManager::visible`. |
| `downloads` | `Vec<ChromeDownloadModel>` | Download entries rendered into `#downloadsPanel`'s `.dl-list` (CC-9). |
| `downloads_clearable` | `bool` | `true` shows the header «Очистить» button (`.dl-clear`) — at least one |
| `archive_open` | `bool` | `true` shows `#archivePanel` (BUG-408) — mirrors `TabArchive::visible`. |
| `archive` | `Vec<ChromeArchiveEntryModel>` | Archived-tab entries rendered into `#archivePanel`'s `.arc-list` |
| `acct_popover` | `accounts::ChromeAccountPopoverModel` | Account picker state for `#acctPopover` (PRISM-3). |
| `accounts` | `Vec<accounts::ChromeAccountModel>` | The picker's rows — the shell's `Accounts` snapshot, pre-mapped (PRISM-3). |
| `popover_open` | `bool` | `true` shows `#permPopover` (CC-9) — the frozen design merges the |
| `blocked_total` | `u32` | Total blocked-request count written into `#statTrackers` (CC-9). |
| `permissions` | `[ChromePermState; 6]` | Grant state for the six permission rows, in asset order (`Камера`, |
| `popover_domain` | `String` | Host the popover applies to (`shieldSiteRow` + the `#permDomain` span in |
| `site_shields_on` | `bool` | Whether request filtering is on for [`Self::popover_domain`] — drives |
| `tab_shields_once_off` | `bool` | COMPAT-PANEL-TAB-SHIELDS: the active tab runs the one-off «без защит» |
| `no_proxy_visible` | `bool` | COMPAT-NOPROXY: a proxy is configured and this is not the Tor profile — |
| `no_proxy_site_on` | `bool` | COMPAT-NOPROXY: the current site (eTLD+1) is in the persisted no-proxy |
| `compat_fixes` | `u32` | Number of compatibility-list records applied to [`Self::popover_domain`] |
| `compat_note` | `Option<String>` | Replacement text for `#compatText` (COMPAT-PACK-PROTECTION): the shell |
| `fix` | `ChromeFixPanelModel` | «Сайт работает не так?» section of `#permPopover` (COMPAT-PANEL). |
| `palette` | `ChromePaletteModel` | `#cpOverlay` snapshot (CC-10) — mirrors `CommandPalette`. |
| `cert` | `ChromeCertModel` | `#certOverlay` snapshot (CC-10) — mirrors `CertPanel`. |
| `shortcuts` | `ChromeShortcutsModel` | `#shortcutsOverlay` snapshot (UX-CHROME-PANELS) — mirrors `ShortcutsPanel`. |
| `console` | `ChromeConsoleModel` | `#devtools` snapshot (UX-CHROME-PANELS) — mirrors `ConsolePanel`. |
| `network` | `ChromeNetworkModel` | `#networkPanel` snapshot (UX-CHROME-PANELS) — mirrors `NetworkPanel`. |
| `page_weight` | `ChromePageWeightModel` | PRISM-13: page weight for the prism lens (⚖ button + card). |
| `night_mode_on` | `bool` | PRISM-18: the prism lens' 🌓 is on for the current origin. |
| `read_later` | `ChromeReadLaterModel` | `#readLaterPanel` snapshot (UX-CHROME-PANELS) — mirrors `ReadLaterPanel`. |
| `privacy` | `ChromePrivacyModel` | `#privacyPanel` snapshot (UX-CHROME-PANELS) — mirrors `PrivacyPanel`. |
| `focus` | `ChromeFocusModel` | `.focus-timer` snapshot (UX-CHROME-PANELS) — mirrors `FocusModePanel`. |
| `note` | `ChromeNoteModel` | `#noteOverlay` snapshot (UX-CHROME-PANELS) — mirrors `NoteViewerPanel`. |
| `tab_ctx` | `ChromeTabCtxModel` | `#tabCtxMenu` snapshot (UX-CHROME-PANELS) — mirrors `TabContextMenu`. |
| `pip` | `ChromePipModel` | `#pipCard` snapshot (UX-CHROME-PANELS) — mirrors `PipWindow`. |
| `page_ctx` | `ChromePageCtxModel` | `#pageCtxMenu` snapshot (UX-CHROME-PANELS) — mirrors `PageContextMenu`. |
| `inspector` | `ChromeInspectorModel` | `#inspPanel` snapshot (UX-CHROME-PANELS) — mirrors `DomInspectorPanel`. |
| `access` | `ChromeAccessModel` | `#accessOverlay` snapshot (UX-CHROME-PANELS) — mirrors `A11yPanel`. |
| `print` | `ChromePrintModel` | `#printOverlay` snapshot (CC-10, extended BUG-420) — mirrors `PrintPanel`. |
| `content_view` | `ChromeContentView` | Which `#contentArea` view is shown (CC-10b). |
| `history` | `ChromeHistoryModel` | `#view-history` snapshot (CC-10b). |
| `bookmarks` | `ChromeBookmarksModel` | `#view-bookmarks` snapshot (CC-10b). |
| `knowledge` | `ChromeKnowledgeModel` | `#view-knowledge` snapshot (PRISM-15) — notes, read-later, bookmarks |
| `settings` | `ChromeSettingsModel` | `#view-settings` snapshot (CC-10b). |
| `right_sidebar` | `ChromeRightSidebarModel` | `#rightSidebar` snapshot (CC-10b). |
| `update` | `ChromeUpdateModel` | `#updateBar` + settings "Обновления" snapshot (UPD-9). |
| `login_offer` | `ChromeLoginOfferModel` | `#loginBar` «сохранить пароль?» (UX-PASSWORDS). |
| `media_bar` | `ChromeMediaBarModel` | `#mediaBar` «для видео нужен компонент ОС» (COMPAT-MEDIA-OSDEC-WIN-BAR). |
| `autoplay_bar` | `bool` | `#autoplayBar` «Автозапуск заблокирован» (PRISM-21) — видна, когда |
| `hang_bar` | `ChromeHangBarModel` | `#hangBar` «страница не отвечает» (COMPAT-HANG). |
| `dialog` | `ChromeDialogModel` | `#dialogBox` — диалоги страницы (UX-DIALOGS), auth-credentials |
| `security` | `ChromeSecurityModel` | `#securityBox` — ошибка сертификата / вредоносный сайт (UX-SECURITY-UI). |

**`ChromeContentView`** (enum, `model.rs:262`)


| Элемент | Данные | Описание |
|---|---|---|
| `Page` | — | The active tab's page — `#view-page`. |
| `History` | — | `#view-history`. |
| `Bookmarks` | — | `#view-bookmarks`. |
| `Knowledge` | — | `#view-knowledge`. |
| `Settings` | — | `#view-settings`. |

**`ChromeHistoryModel`** (struct, `model.rs:278`)


| Элемент | Тип | Описание |
|---|---|---|
| `banner` | `bool` | `true` shows `#histBanner` (mirrors the legacy DS-16 "Anonymous, |
| `rows` | `Vec<ChromeHistoryRow>` | Day-group headers and entry rows, in display order — mirrors |

**`ChromeHistoryRow`** (enum, `model.rs:291`)


| Элемент | Данные | Описание |
|---|---|---|
| `Group` | `String)` | A `.hist-day` date-group label (e.g. `"Сегодня"`). |
| `Entry` | `{` | A `.hist-item` entry. Since BUG-422 |

**`ChromeKnowledgeModel`** (struct, `model.rs:314`)


| Элемент | Тип | Описание |
|---|---|---|
| `rows` | `Vec<ChromeKnowledgeRow>` | Section headers (`.hist-day`, with the source's row count) and |

**`ChromeKnowledgeRow`** (enum, `model.rs:322`)


| Элемент | Данные | Описание |
|---|---|---|
| `Group` | `String)` | A section header, e.g. `"Заметки (3)"`. |
| `Entry` | `{` | A `.hist-item` entry; the row carries |

**`ChromeBookmarksModel`** (struct, `model.rs:340`)


| Элемент | Тип | Описание |
|---|---|---|
| `folders` | `Vec<ChromeBookmarkFolderModel>` | `.bm-tree` folder rows, in display order — `"Все закладки"` (the |
| `title` | `String` | `.bm-toolbar .title` — the active folder's display name. |
| `cards` | `Vec<ChromeBookmarkCardModel>` | `.bm-grid` cards, in `BookmarkPanel::visible_entries()` order. |

**`ChromeBookmarkFolderModel`** (struct, `model.rs:355`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Folder label (`"Все закладки"` for the root/no-filter entry). |
| `active` | `bool` | `true` for the currently selected filter — adds `.active`. |
| `filter` | `Option<String>` | The `BookmarkPanel::selected_folder` value this row sets when clicked |

**`ChromeBookmarkCardModel`** (struct, `model.rs:372`)


| Элемент | Тип | Описание |
|---|---|---|
| `fav_letter` | `String` | `.bm-fav` single-letter fallback (first letter of `title`/`url`). |
| `title` | `String` | `.bm-title`. |
| `url` | `String` | `.bm-url`. |

**`ChromeSettingsModel`** (struct, `model.rs:398`)


| Элемент | Тип | Описание |
|---|---|---|
| `active_section` | `String` | `data-section`/`data-set` slug of the active `.set-nav` tab / |
| `ad_block_on` | `bool` | `SettingsPanel::draft.shields_enabled` — binds the "Блокировать |
| `fingerprint_on` | `bool` | `SettingsPanel::draft.fingerprint_mode != "off"` — binds the |
| `vim_on` | `bool` | PRISM-10: vim mode on — binds the Appearance section's `#vimToggle`. |
| `cookie_banner_mode` | `&'static str` | PRISM-8: cookie-banner policy label shown in the Privacy section's |
| `cookie_banner_closed` | `u64` | PRISM-8: banners the shim closed so far (`#cookieBannerCount`). |
| `passwords` | `Vec<(String, String)>` | Сохранённые логины для раздела «Пароли» (UX-PASSWORDS, срез 5): |
| `passwords_available` | `bool` | `false` — хранилище недоступно (приватный режим, Tor): раздел это говорит. |
| `autofill` | `Vec<(String, String, String)>` | Сохранённые значения форм для раздела «Автозаполнение» (UX-AUTOFILL, |
| `cards` | `Vec<(String, String)>` | Сохранённые карты: `(последние четыре цифры, подпись)`; номер сюда не попадает. |
| `autofill_available` | `bool` | `false` — хранилище автозаполнения недоступно (приватный режим, Tor). |
| `site_permissions` | `Vec<(String, String, bool)>` | Решения сайтов для раздела «Разрешения» (UX-PERMISSIONS): |
| `current_site` | `Option<String>` | Top-level site текущей страницы для «Данные сайта» (UX-PARTITION); |
| `spell_enabled` | `bool` | Проверка орфографии включена (UX-SPELLCHECK) — `#spellToggle`. |
| `spell_languages` | `Vec<(String, bool)>` | Языки словарей `(стем, включён)` для `#spellLangList`; пусто — словари |
| `translate_languages` | `Vec<(String, String, bool)>` | Языки перевода страницы `(код, подпись, выбран)` для `#translateLangList` |
| `translate_model` | `String` | Модель перевода, показанная в `#translateModel`. |

**`ChromeRightSidebarModel`** (struct, `model.rs:450`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows `#rightSidebar` — mirrors `AiPanel::visible \|\| |
| `tab` | `ChromeSidebarTab` | Which tab is active. |

**`ChromeSidebarTab`** (enum, `model.rs:460`)


| Элемент | Данные | Описание |
|---|---|---|
| `Ai` | — | AI assistant chat — `#rsBodyAi`. |
| `Web` | — | Embedded web widget — `#rsBodyWeb`. Its content is a real secondary |

**`ChromeDropdownModel`** (struct, `model.rs:473`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the dropdown — mirrors the legacy gate |
| `suggestions` | `Vec<ChromeSuggestionModel>` | Suggestion rows, in display order. |

**`ChromeSuggestionModel`** (struct, `model.rs:489`)


| Элемент | Тип | Описание |
|---|---|---|
| `idx` | `usize` | Round-trips through `data-sugg-idx` so a click on the rebuilt row can |
| `label` | `String` | Main text (`.dd-title`). |
| `sub_label` | `String` | Secondary text (`.dd-sub`). |
| `color` | `String` | `#RRGGBB` accent for the `.dd-icon` swatch background. |
| `tag` | `String` | Suggestion-kind label shown right-aligned in the row (`.dd-tag`, |

**`ChromeFindModel`** (struct, `model.rs:508`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the bar — mirrors `FindState::is_open()`. |
| `value` | `String` | Written into `#findInput`'s `value` attribute. |
| `count_label` | `String` | Written into `#findCount`'s text (e.g. `"2/5"` or `"0/0"`). |
| `error` | `bool` | `true` when `count_label` is `"ERR"` (invalid regex pattern) — toggles |
| `layout_fix` | `String` | UX-LAYOUT-FIX: запрос, найденный после перевода раскладки (`привет`); |

**`ChromeDownloadModel`** (struct, `model.rs:531`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `u32` | Round-trips through `data-dl-id` (`DownloadId`, opaque here). |
| `ext_label` | `String` | Uppercase extension badge text (`.dl-icon`), e.g. `"PDF"`. |
| `name` | `String` | File name (`.dl-name`). |
| `meta` | `String` | Size/status line (`.dl-meta`), e.g. `"2.1 MB — идёт загрузка…"`. |
| `progress_fraction` | `Option<f32>` | `Some(fraction)` shows a `.dl-progress-track`/`.dl-progress-fill` bar |
| `actions` | `Vec<ChromeDownloadAction>` | Buttons under the card (`.dl-actions`): Open + Reveal for finished |

**`ChromeDownloadAction`** (enum, `model.rs:551`)


| Элемент | Данные | Описание |
|---|---|---|
| `Open` | — | Open the file (`data-dl="open"`). |
| `Reveal` | — | Reveal the file in the OS file manager (`data-dl="reveal"`). |
| `Cancel` | — | Cancel the transfer (`data-dl="cancel"`). |

**`ChromeArchiveEntryModel`** (struct, `model.rs:592`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `usize` | Round-trips through `data-archive-id` (`ArchivedTab::id`, opaque |
| `fav_letter` | `String` | `.arc-fav` single-letter fallback (first letter of `title`), mirroring |
| `title` | `String` | `.arc-title`. |
| `url` | `String` | `.arc-url`. |
| `container_color` | `Option<String>` | `#RRGGBB` accent for the `.arc-stripe` left-edge strip — the caller |

**`ChromePaletteModel`** (struct, `model.rs:613`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CommandPalette::visible`. |
| `query` | `String` | Written into `#cpInput`'s `value` attribute. |
| `results` | `Vec<ChromePaletteResultModel>` | Result rows, in ranked order (already capped to the same |

**`ChromePaletteResultModel`** (struct, `model.rs:632`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Main text (`.dd-title`) — command name or bookmark/history title. |
| `sub_label` | `String` | Secondary text (`.dd-sub`) — keyboard shortcut for commands, URL for |
| `selected` | `bool` | `true` for the keyboard-highlighted row — since the design has no |
| `index` | `usize` | Index into the palette's *filtered* list (scroll offset included) — |

**`ChromeCertModel`** (struct, `model.rs:661`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CertPanel::visible`. |
| `title` | `String` | `<h3>` title text, e.g. `"Сертификат — example.com"`. |
| `rows` | `[String; 6]` | The 6 `.cert-row` values, in the design's fixed document order: |
| `fingerprint` | `String` | `.cert-fp` text. |

**`ChromeShortcutRowModel`** (struct, `model.rs:675`)


| Элемент | Тип | Описание |
|---|---|---|
| `index` | `usize` | Index into `ShortcutsPanel::rows` — written to `data-sc-index` so a |
| `label` | `String` | Action label, e.g. `"Перезагрузить"`. |
| `binding` | `String` | Binding badge, e.g. `"Ctrl+R"`, or the rebind prompt. |
| `rebinding` | `bool` | `true` while this row awaits a new keypress. |

**`ChromeShortcutsModel`** (struct, `model.rs:692`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `ShortcutsPanel::visible`. |
| `rows` | `Vec<ChromeShortcutRowModel>` | Rows rendered into `#scList`. |

**`ChromeConsoleLineModel`** (struct, `model.rs:701`)


| Элемент | Тип | Описание |
|---|---|---|
| `level` | `u8` | `0` log, `1` warn, `2` error — same encoding as the JS runtime's |
| `text` | `String` | Message text. |

**`ChromeConsoleModel`** (struct, `model.rs:714`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ConsolePanel::visible`. |
| `total` | `usize` | Number of stored messages (shown in the tab title). |
| `lines` | `Vec<ChromeConsoleLineModel>` | Lines rendered into `#dt-console`, oldest first. |

**`ChromeNetworkRowModel`** (struct, `model.rs:725`)


| Элемент | Тип | Описание |
|---|---|---|
| `method` | `String` | HTTP method. |
| `status` | `String` | Status text: numeric code, `blocked`, failure stage or `…`. |
| `status_class` | `u8` | `2`/`3`/`4` pick the `.status-badge` colour (2xx / 3xx / 4xx-5xx, |
| `time` | `String` | Timing text (`123 ms`, `…`, `—`). |
| `url` | `String` | Request URL (the chrome clips it with CSS). |
| `blocked` | `bool` | Request was blocked by the shields. |
| `failed` | `bool` | Request failed at the network level. |

**`ChromeNetworkModel`** (struct, `model.rs:748`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `NetworkPanel::visible`. |
| `total` | `usize` | Number of recorded requests (shown in the tab title). |
| `rows` | `Vec<ChromeNetworkRowModel>` | Rows rendered into `#dt-network`. |
| `spectro` | `Vec<ChromeSpectroBar>` | PRISM-12: bars of the prism skin's network spectrometer. |

**`ChromeSpectroBar`** (struct, `model.rs:762`)


| Элемент | Тип | Описание |
|---|---|---|
| `blocked` | `bool` | The content filter blocked the request (bar is red). |
| `height_px` | `u8` | Bar height in CSS px (`SPECTRO_MIN_PX`..=`SPECTRO_MAX_PX`), taller = |

**`ChromePageWeightModel`** (struct, `model.rs:772`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `#prismWeightCard` is open (the ⚖ button toggled it). |
| `label` | `String` | Weight label (`0 Б`, `12 КБ`, `1.2 МБ`); empty keeps the asset's «— КБ». |
| `js_ms` | `Option<u64>` | Blocking JS of the last load, whole ms (`None` — not measured). |
| `heavy` | `bool` | [`Self::js_ms`] is over the heavy threshold — the ⚖ button reads «тяж.». |

**`ChromeFocusModel`** (struct, `model.rs:786`)


| Элемент | Тип | Описание |
|---|---|---|
| `active` | `bool` | `true` shows the pill — focus mode is engaged. |
| `running` | `bool` | `true` while the countdown runs (pause icon); `false` shows play. |
| `finished` | `bool` | Session complete: shows the `#focusDone` banner. |
| `label` | `String` | Remaining time as `MM:SS`. |

**`ChromePipModel`** (struct, `model.rs:799`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the card. |
| `x` | `f32` | Left edge in window CSS px. |
| `y` | `f32` | Top edge in window CSS px. |
| `playing` | `bool` | Nominally playing — the centre button shows pause bars, else a triangle. |
| `title` | `String` | Title-bar text; empty falls back to «Picture-in-Picture». |
| `poster` | `String` | Poster image URL; empty leaves the grey frame. |

**`ChromeTabCtxModel`** (struct, `model.rs:816`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `pinned` | `bool` | Target tab is pinned — the row reads «Открепить». |
| `collapsed` | `bool` | Target tab's group is collapsed — the row reads «Развернуть группу». |

**`ChromeFixPanelModel`** (struct, `model.rs:833`)


| Элемент | Тип | Описание |
|---|---|---|
| `steps_enabled` | `bool` | The page is an http(s) one, so the steps apply; `false` hides the ladder. |
| `confirm_reset` | `bool` | Show the «you will be signed out» confirmation instead of the ladder. |
| `asking` | `Option<String>` | The question text («Заработало?» with the step name) while one is pending. |
| `tried` | `[bool; 3]` | Steps already tried on this site, in ladder order: no cache, reset, |
| `note` | `String` | Line under the section: a step's result or why there are no steps. |

**`ChromePageCtxModel`** (struct, `model.rs:849`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `suggestions` | `Vec<String>` | Suggestion / saved-value rows, in order. |
| `spell_footer` | `bool` | Append the «Добавить в словарь» / «Пропустить» rows (spell menu only). |
| `extra_rows` | `Vec<(String, String)>` | Rows `(data-page-ctx value, label)` appended after the suggestions |

**`ChromeNoteModel`** (struct, `model.rs:867`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the modal. |
| `url` | `String` | Source URL the note was taken on. |
| `selection` | `String` | Highlighted text from the source page. |
| `comment` | `String` | User comment; empty hides the row. |

**`ChromePrivacyRowModel`** (struct, `model.rs:880`)


| Элемент | Тип | Описание |
|---|---|---|
| `host` | `String` | Tracker domain (primary line). |
| `sub` | `String` | Secondary line: matched filter or HTTP status. |
| `state` | `String` | `blocked` / `allowed` / `pending` — picks the dot and text colour. |

**`ChromePrivacyModel`** (struct, `model.rs:894`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `PrivacyPanel::visible`. |
| `blocked` | `usize` | Blocked requests in the snapshot. |
| `allowed` | `usize` | Allowed (sent) requests in the snapshot. |
| `position` | `String` | `shown/total` scroll indicator; empty when the list fits. |
| `rows` | `Vec<ChromePrivacyRowModel>` | Rows rendered into `#pvList`. |

**`ChromeReadLaterRowModel`** (struct, `model.rs:909`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Store id; round-trips through `data-read-later-id` on both buttons. |
| `title` | `String` | Page title. |
| `meta` | `String` | `host  ·  date` line. |
| `status` | `String` | Badge text (`Unread` / `Read` / `Archived`). |
| `read` | `bool` | `true` paints the green read badge instead of the blue unread one. |

**`ChromeReadLaterModel`** (struct, `model.rs:926`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ReadLaterPanel::visible`. |
| `total` | `usize` | Number of saved pages (shown in the header). |
| `rows` | `Vec<ChromeReadLaterRowModel>` | Rows rendered into `#rlList`. |

**`ChromeInspectorRowModel`** (struct, `model.rs:937`)


| Элемент | Тип | Описание |
|---|---|---|
| `kind` | `u8` | `0` property row (`key: value`), `1` rule selector header, `2` separator |
| `key` | `String` | Property name or selector text. |
| `value` | `String` | Property value (empty for selector and separator lines). |

**`ChromeInspectorModel`** (struct, `model.rs:953`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `DomInspectorPanel::visible`. |
| `tab` | `u8` | Active tab: `0` Elements, `1` Styles, `2` Computed, `3` Network. |
| `label` | `String` | Label of the pinned element (`div#main.card`); empty without selection. |
| `node` | `String` | `NodeId(n)` of the pinned element; empty without selection. |
| `hint` | `String` | Placeholder shown instead of rows (`Hover a box…`, `(no CSS rules matched)`). |
| `rows` | `Vec<ChromeInspectorRowModel>` | Property / selector lines of the active element tab. |
| `net_rows` | `Vec<ChromeNetworkRowModel>` | Request rows of the Network tab, oldest first. |
| `position` | `String` | `shown/total` scroll indicator; empty when everything fits. |

**`ChromeAccessModel`** (struct, `model.rs:974`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `A11yPanel::visible`. |
| `font_value` | `String` | `data-value` of the active `#acFontPills` pill (`"1"`, `"1.25"`, …). |
| `reduced_motion` | `bool` | `#acMotionToggle` state (prefers-reduced-motion). |
| `forced_colors` | `bool` | `#acColorsToggle` state (forced colors). |
| `cursor_value` | `String` | `data-value` of the active `#acCursorPills` pill (`normal`/`large`/`extra`). |

**`ChromePrintModel`** (struct, `model.rs:1003`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `PrintPanel::visible`. |
| `landscape` | `bool` | `true` selects "Альбомная" (landscape) — mirrors |
| `backgrounds` | `bool` | `true` checks "Фон и графика" — mirrors `PrintPanel::print_backgrounds`. |

**`ChromePermState`** (enum, `model.rs:1017`)


| Элемент | Данные | Описание |
|---|---|---|
| `Allow` | — | Adds `.selected-allow` to the row's `.perm-btn.allow` button. |
| `Deny` | — | Adds `.selected-deny` to the row's `.perm-btn.deny` button. |
| `Ask` | — | Neither button is marked selected. |

**`OmniboxModel`** (struct, `model.rs:1035`)


| Элемент | Тип | Описание |
|---|---|---|
| `value` | `String` | Text written into `#omniInput`'s `value` attribute: the current |
| `warning` | `Option<String>` | `Some(message)` shows `#omniWarn` (adds `.show`) with this spoof-guard |
| `zoom_percent` | `Option<u32>` | `Some(percent)` shows the `#zoomBtn` page-zoom indicator with this |
| `popups_blocked` | `u32` | `n > 0` shows the `#popupBtn` blocked-popup indicator with this count |
| `help_chip` | `Option<String>` | `Some(text)` shows the `#helpChip` next to the address bar with this question |

**`ChromeTabPreviewModel`** (struct, `model.rs:1061`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows `#prismTabPreview`; the shell arms it only after the hover |
| `title` | `String` | Tab title (`.tp-title`). |
| `url` | `String` | Page address (`.tp-url`) — empty for a tab that never loaded a page, |
| `meta` | `String` | The one meta line (`.tp-meta`), assembled by the shell from the same |
| `top` | `f32` | Card top in CSS px; the left edge is fixed by the skin's CSS (the rail's |

**`ChromeLinkPeekModel`** (struct, `model.rs:1082`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` показывает карточку; оболочка взводит её после задержки |
| `title` | `String` | Текст ссылки, а если его нет — хост адреса (`.lp-title`). |
| `url` | `String` | Полный адрес, куда пойдёт клик (`.lp-url`). |
| `workspace` | `String` | Название пространства назначения (`.lp-ws`), `«…»`. |
| `account` | `String` | Название аккаунта вкладки (`.lp-acct`), `«…»`. |
| `ws_color` | `String` | Цвет пространства — `color` для `.lp-ws` (`#RRGGBB`). |
| `acct_color` | `String` | Цвет аккаунта — `color` для `.lp-acct` (`#RRGGBB`). |
| `left` | `f32` | Левый верхний угол карточки в CSS px окна. |
| `top` | `f32` | То же по вертикали. |

**`ChromeTabModel`** (struct, `model.rs:1106`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `usize` | Stable id (`TabEntry::id`) — round-tripped through `data-tab-id` so a |
| `title` | `String` | Tab title, shown in `.tab-title` and used to derive the `.tab-fav` |
| `active` | `bool` | `true` for the foreground tab — adds the `.active` class. |
| `sleeping` | `bool` | `true` for a hibernated (T3) tab — adds the `.sleeping` class and |
| `loading` | `bool` | `true` while this tab's navigation is in flight (UX-LOADING) — the |
| `is_child` | `bool` | `true` when the tab has an opener (`TabEntry::opener_id`, tree-style |
| `tree` | `Option<ChromeTabTree>` | Tree-mode placement (UX-CHROME-PANELS 14, `Ctrl+Shift+B`): `Some` when |
| `container_color` | `Option<String>` | `#RRGGBB` accent for the container strip (`.container-stripe`) — the |
| `group` | `Option<ChromeTabGroup>` | Tab-group (CC-6) membership, or `None` for an ungrouped tab. |

**`ChromeTabTree`** (struct, `model.rs:1149`)


| Элемент | Тип | Описание |
|---|---|---|
| `depth` | `usize` | Nesting depth: 0 for a root tab, one more per opener above it. |
| `expanded` | `Option<bool>` | `Some(expanded)` for a tab with children — renders the `.tab-arrow` |

**`ChromeTabGroup`** (struct, `model.rs:1163`)


| Элемент | Тип | Описание |
|---|---|---|
| `color` | `String` | `#RRGGBB` accent for `.group-stripe`, derived from `GroupColor::color()` |
| `name` | `String` | Group label (`TabGroup::label`), written as the stripe's `title` |
| `collapsed` | `bool` | `true` when the group is collapsed (`TabGroup::collapsed`). A |

**`ChromeTabGroupHeadModel`** (struct, `model.rs:1189`)


| Элемент | Тип | Описание |
|---|---|---|
| `group_id` | `usize` | Group id (`TabGroup::id`), round-tripped through `data-group-id`. |
| `name` | `String` | Group label; the shell substitutes «Группа» for an empty one. |
| `color` | `String` | `#RRGGBB` accent for the header's colour dot. |
| `count` | `usize` | Number of member tabs in the group. |
| `collapsed` | `bool` | `true` when the group is collapsed — the arrow points right and the |
| `before_row` | `usize` | Index into [`ChromeModel::tabs`] of the group's first drawn row: the |

**`ChromeWorkspaceModel`** (struct, `model.rs:1208`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Stable id (`WsEntry::id`) — round-tripped through `data-ws-id`. |
| `name` | `String` | Workspace display name, shown in `.lbl` and used to derive the |
| `active` | `bool` | `true` for the active workspace — adds the `.active` class. |
| `color` | `String` | `#RRGGBB` accent colour, written as the `--ws-color` custom property |
| `isolated` | `bool` | Cookie isolation is on (PRISM-4): the switcher chip shows the 🔒 |
| `tabs` | `usize` | Tabs belonging to this workspace (PRISM-9) — the `.ws-cnt` counter on |

**`ChromeNavBeam`** (struct, `model.rs:1232`)


| Элемент | Тип | Описание |
|---|---|---|
| `loading` | `bool` | A navigation is live — the bar sweeps, the label reads «луч…». |
| `total_ms` | `Option<f64>` | Total time of the last finished load, ms (first frame after the final |
| `blocked` | `bool` | The current page blocked something (shields) — the red dot shows. |
| `stage` | `Option<&'static str>` | PRISM-11: the pipeline stage running right now (label from |
| `full_row` | `bool` | PRISM-11: «Спектр: полный ряд» — the beam shows six stage cells. |
| `inspector_open` | `bool` | PRISM-11: `#prismInspector` (stage inspector) is open. |
| `stages` | `Vec<ChromeNavStage>` | PRISM-11: the six stages of the last measured load, display order. |

**`ChromeNavStage`** (struct, `model.rs:1253`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `&'static str` | «СЕТЬ», «HTML», … — stage label. |
| `krate` | `&'static str` | Which crate performs the stage — shown in the inspector. |
| `ms` | `Option<f64>` | Cost of the stage in the last load, ms; `None` — not measured. |

**`ChromeActiveAccount`** (struct, `model.rs:1265`)


| Элемент | Тип | Описание |
|---|---|---|
| `name` | `String` | Display name («Обычная» when the tab has no account). |
| `color` | `Option<String>` | `#RRGGBB` of the account's colour, `None` for no account. |
| `tab_id` | `usize` | `TabEntry::id` of the active tab — the chip's `data-tab-id`, so |

**`ChromeMutations`** (struct, `model.rs:1277`)


| Элемент | Тип | Описание |
|---|---|---|
| `selector` | `HashMap<NodeId, SelectorTouch>` | Nodes whose *selector-relevant* state changed — an attribute value (most |
| `content` | `HashSet<NodeId>` | Nodes whose *content* changed — text-node data, an element's child list, |

**`SelectorTouch`** (struct, `model.rs:1316`)


| Элемент | Тип | Описание |
|---|---|---|
| `attrs` | `BTreeSet<String>` | Names of the attributes written to (or removed from) this node. |
| `structural` | `bool` | The node's child list changed. No attribute name describes that, and |

### H. Настройки

Разделы страницы настроек — контейнер с `data-set`. «Для чего» — из файла заметок.

| Раздел | Для чего |
|---|---|
| `appearance` | Оформление: тема, скин, раскладка вкладок |
| `autofill` | Автозаполнение форм |
| `ext` | Расширения |
| `general` | Общие настройки |
| `passwords` | Пароли |
| `permissions` | Разрешения сайтов |
| `privacy` | Приватность |
| `qa` | Служебные проверки (QA) |
| `spelling` | Орфография |
| `sync` | Синхронизация |
| `translate` | Перевод страниц |

Ключи с сеттером в `BrowserSettings` (`browser_settings.rs`): `active_workspace`, `compat_chip_limiter`, `compat_entry_disabled`, `compat_pack_off`, `compat_reported_sites`, `cookie_banner_closed`, `cookie_banner_mode`, `doh_enabled`, `download_path`, `fingerprint_mode`, `font_size`, `homepage`, `night_mode`, `no_proxy_site`, `nuc_consent_hosts`, `panel_layout`, `prism_spectrum_full`, `search_engine_id`, `shields_enabled`, `skin`, `tab_layout`, `theme`, `translate_language`, `translate_model`, `vim_mode`.

**`BrowserSettingsSnapshot`** (`crates/storage/src/browser_settings.rs:95`)


| Ключ | Тип | Описание | Для чего |
|---|---|---|---|
| `homepage` | `String` | Start page / new-tab URL. | Адрес стартовой страницы (новой вкладки) |
| `search_engine_id` | `i64` | ID of the default `SearchProviderEntry`; 0 = none configured. | Поисковая система по умолчанию |
| `shields_enabled` | `bool` | Whether the shields (tracker/ad blocker) are globally enabled. | Включены ли щиты (блокировка рекламы и трекеров) глобально |
| `fingerprint_mode` | `String` | Fingerprint resistance mode: `"standard"`, `"strict"`, or `"off"`. | Режим защиты от «отпечатка»: standard, strict или off |
| `doh_enabled` | `bool` | Whether DNS-over-HTTPS is enabled globally. | Включён ли DNS-over-HTTPS |
| `font_size` | `f64` | Base font size in CSS pixels (e.g. 16.0). | Базовый размер шрифта в пикселях |
| `theme` | `String` | UI theme name: `"dark"`, `"light"`, or `"system"`. | Тема интерфейса: dark, light или system |
| `download_path` | `String` | Absolute path to the default download directory. Empty = OS default. | Папка загрузок по умолчанию; пусто — системная |
| `tab_layout` | `String` | Tab layout mode: `"horizontal"` (default top strip) or `"vertical"` (left sidebar). | Раскладка вкладок: horizontal — полоса сверху, vertical — сайдбар |
| `panel_layout` | `String` | Serialised docked-panel layout (slot assignment + per-slot size + | Раскладка закреплённых панелей: слоты и размеры |

**`BrowserSettings`** (`crates/storage/src/browser_settings.rs:141`)


| Ключ | Тип | Описание |
|---|---|---|

### I. Разрешения гейта CSS

Сборка `cargo build -p lumen-chrome` падает на свойстве или селекторе, которых нет в `lumen-layout`; исключения перечислены вручную в `crates/chrome/src/gate.rs`.

| Константа | Строка | Исключения |
|---|---|---|
| `ALLOWED_UNKNOWN_PROPERTIES` | 19 | `-webkit-font-smoothing` |

<!-- END GENERATED -->
