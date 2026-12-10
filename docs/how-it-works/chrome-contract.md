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
| `aria-expanded` | Признак «раскрыто или свёрнуто» для вспомогательных технологий | `false`, `true` | пишет `model.rs:3415` | — |
| `aria-label` | Подпись элемента для вспомогательных технологий; запасная подсказка | `Аккаунт вкладки`, `Восстановить вкладку`, `Закрыть вкладку`, `Изоляция куков пространства`, `Обновить`, `Остановить`, `Отозвать`, `Переименовать аккаунт`, `Переименовать пространство`, `Удалить`, `Удалить аккаунт`, `Удалить закладку` (+3) | пишет `model.rs:1367` | — |
| `aria-selected` | Признак выбранной вкладки для вспомогательных технологий | `false`, `true` | пишет `model.rs:3386` | — |
| `checked` | Отметка включённого флажка или переключателя | — | пишет `model.rs:2519`; удаляет `model.rs:2521` | — |
| `data-acct-id` | Идентификатор аккаунта | — | пишет `model/accounts.rs:128` | — |
| `data-acct-tab` | Вкладка, для которой открыт список аккаунтов | — | пишет `model/accounts.rs:78` | — |
| `data-action` | Действие, которое элемент вызывает при клике (раздел B) | `archive-dismiss`, `archive-restore`, `close-tab`, `delete-account`, `delete-bookmark`, `delete-saved-login`, `delete-workspace`, `omni-go`, `open-bookmark`, `open-history-entry`, `open-tab-accounts`, `read-later-delete` (+13) | пишет `model.rs:1477`; ищет узел со значением `reload` | — |
| `data-archive-id` | Идентификатор записи в архиве у кнопок панели архива | — | пишет `model.rs:2721` | — |
| `data-blocked` | На странице были блокировки: у «ЛУЧа» красная точка | `false`, `true` | пишет `model.rs:3015` | 1 |
| `data-bm-folder` | Папка закладки | — | пишет `model.rs:1563` | — |
| `data-bm-url` | Адрес закладки | — | пишет `model.rs:1586` | — |
| `data-cp-index` | Номер строки в палитре команд | — | пишет `model.rs:1943` | — |
| `data-deck-blank` | Признак пустой вкладки в «Колоде» | — | пишет `model.rs:1317`; удаляет `model.rs:1319` | 1 |
| `data-deck-cards` | Признак открытого обзора вкладок «Колоды» | — | пишет `model.rs:1307`; удаляет `model.rs:1309` | 2 |
| `data-deck-zen` | Признак режима «дзен» в «Колоде» | — | пишет `model.rs:1312`; удаляет `model.rs:1314` | 2 |
| `data-dl` | Действие кнопки в панели загрузок (например clear — очистить список) | — | пишет `model.rs:2654` | — |
| `data-dl-id` | Идентификатор загрузки | — | пишет `model.rs:2617` | — |
| `data-hist-title` | Заголовок записи истории | — | пишет `model.rs:1517` | — |
| `data-hist-url` | Адрес записи истории | — | пишет `model.rs:1478` | — |
| `data-lang` | Код языка у переключателя в списке языков (перевод или орфография) | — | пишет `model.rs:1803` | — |
| `data-layout` | Раскладка вкладок: vertical — сайдбар, horizontal — полоса сверху | `horizontal`, `vertical` | на `<body>` при старте: `vertical`; пишет `model.rs:1292` | 4 |
| `data-loading` | Идёт навигация: «ЛУЧ» чертит полосу анимацией | `false`, `true` | пишет `model.rs:3014` | 1 |
| `data-login-origin` | Адрес сайта в предложении сохранить пароль | — | пишет `model.rs:1695` | — |
| `data-login-user` | Имя пользователя в предложении сохранить пароль | — | пишет `model.rs:1696` | — |
| `data-page-ctx` | Какой пункт меню страницы: браузер ставит на кнопки меню, которое создаёт сам | — | пишет `model.rs:2239` | — |
| `data-perm-kind` | Вид разрешения: камера, микрофон и другие | — | пишет `model.rs:1735` | — |
| `data-perm-origin` | Адрес сайта в списке разрешений | — | пишет `model.rs:1734` | — |
| `data-profile` | Профиль, для которого показан интерфейс: personal, work, anonymous, guest | `anonymous`, `guest`, `personal`, `work` | на `<body>` при старте: `personal`; пишет `model.rs:1299`; удаляет `model.rs:1300` | 17 |
| `data-read-later-id` | Идентификатор страницы «Читать позже» | — | пишет `model.rs:2407` | — |
| `data-sc-index` | Номер строки в списке сочетаний клавиш | — | пишет `model.rs:2441` | — |
| `data-site` | Адрес сайта в настройках: данные сайтов, разрешения | — | пишет `model.rs:1819` | — |
| `data-skin` | Выбранное оформление (одно из SKINS); на body — активный скин | `compact`, `contrast`, `deck`, `midnight`, `prism`, `zen` | пишет `model.rs:1304`; удаляет `model.rs:1303` | 182 |
| `data-spell-lang` | Язык проверки орфографии | — | пишет `model.rs:1771` | — |
| `data-sugg-idx` | Номер подсказки в выпадающем списке адресной строки | — | пишет `model.rs:2542` | — |
| `data-tab-id` | Идентификатор вкладки | — | пишет `model.rs:3078` | — |
| `data-testid` | Метка элемента для тестов и поиска; на показ не влияет | — | ищет узел со значением `workspace-switcher` | — |
| `data-theme` | Тема: light или dark | `dark`, `light` | на `<body>` при старте: `light`; пишет `model.rs:1291` | 25 |
| `data-tip` | Подсказка элемента при наведении; запасная — aria-label, затем title | — | пишет `model.rs:3048` | — |
| `data-view` | Открытый внутренний вид: page, history, bookmarks, settings | `bookmarks`, `history`, `page`, `settings` | пишет `model.rs:1325` | 18 |
| `data-ws-id` | Идентификатор пространства | — | пишет `model.rs:2292` | — |
| `href` | Адрес ссылки или значка (у SVG-значка — #i-…) | `#i-pause`, `#i-play` | пишет `model.rs:1540` | — |
| `placeholder` | Подсказка в пустом поле ввода; «Призма» ставит текст макета | — | пишет `model.rs:3152` | — |
| `role` | Роль элемента для вспомогательных технологий, например tab | `tab` | пишет `model.rs:3366` | — |
| `selected` | Отметка выбранного пункта в списке | — | пишет `model.rs:2511`; удаляет `model.rs:2513` | — |
| `src` | Адрес картинки | — | пишет `model.rs:2159` | — |
| `title` | Подсказка элемента; у вкладки — «Гибернирована» | `Гибернирована` | пишет `model.rs:3424` | — |
| `value` | Значение поля ввода | — | пишет `model.rs:1911` | — |

### B. Действия (`data-action`)

Клик по элементу с `data-action` уходит в `dispatch_chrome_action` (`crates/shell/src/chrome_action.rs`). «Параметры» — другие `data-*` на том же элементе в разметке; «Читает» — атрибуты, которые читает ветка обработчика и методы, которые она вызывает в том же файле (эвристика по тексту). «Создаёт Rust» — число мест, где `set_attr` ставит это действие на узел, построенный в рантайме. «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`; «Как из дизайна» — атрибуты, которые ставят на элемент управления (первые четыре параметра).

| Действие | Для чего | Как из дизайна | Вариант | Строки в chrome.html | Параметры | Читает | Обработчики в Rust | Создаёт Rust |
|---|---|---|---|---|---|---|---|---|
| `access-set-cursor` | Задать размер курсора мыши: обычный, большой или огромный (специальные возможности) | `<… data-action="access-set-cursor" data-value>` | `ChromeAction::AccessSetCursor` | L2603, L2604, L2605 | `data-value` | — | `chrome_action.rs:1042` | — |
| `access-set-font` | Задать масштаб шрифта интерфейса: от 0.8× до 2× (специальные возможности) | `<… data-action="access-set-font" data-value>` | `ChromeAction::AccessSetFont` | L2594, L2595, L2596 (+2) | `data-value` | `data-value` | `chrome_action.rs:1042:1048` | — |
| `access-toggle-colors` | Включить или выключить принудительные цвета | `<… data-action="access-toggle-colors">` | `ChromeAction::AccessToggleColors` | L2601 | — | — | `chrome_action.rs:1069` | — |
| `access-toggle-motion` | Включить или выключить уменьшение анимации | `<… data-action="access-toggle-motion">` | `ChromeAction::AccessToggleMotion` | L2600 | — | — | `chrome_action.rs:1065` | — |
| `add-account` | Создать новый аккаунт | `<… data-action="add-account">` | `ChromeAction::AddAccount` | L1766 | — | — | `chrome_action.rs:858` | — |
| `add-workspace` | Создать новое пространство | `<… data-action="add-workspace" data-tip>` | `ChromeAction::AddWorkspace` | L1733, L2444, L2792 | `data-tip` | — | `chrome_action.rs:803` | — |
| `archive-card` | Зарезервировано для карточки «прочитать позже» в закладках — действие пока не работает | `<… data-action="archive-card">` | `ChromeAction::ArchiveCard` | L2169, L2170 | — | — | `chrome_action.rs:1337` | — |
| `archive-dismiss` | Удалить вкладку из архива | `<… data-action="archive-dismiss">` | `ChromeAction::ArchiveDismiss` | L2434 | — | `data-archive-id` | `chrome_action.rs:359` | 1 |
| `archive-restore` | Восстановить вкладку из архива и убрать её из списка | `<… data-action="archive-restore">` | `ChromeAction::ArchiveRestore` | L2433 | — | `data-archive-id` | `chrome_action.rs:348` | 1 |
| `bookmark-current-page` | Добавить текущую страницу в закладки (та же кнопка, что Ctrl+D) | `<… data-action="bookmark-current-page">` | `ChromeAction::BookmarkCurrentPage` | L1909 | — | — | `chrome_action.rs:1290` | — |
| `bookmark-history-entry` | Добавить запись истории в закладки | `<… data-action="bookmark-history-entry">` | `ChromeAction::BookmarkHistoryEntry` | L2132, L2134, L2138 (+2) | — | `data-hist-title`, `data-hist-url` | `chrome_action.rs:556` | — |
| `cancel-acct-rename` | Отменить переименование аккаунта | `<… data-action="cancel-acct-rename">` | `ChromeAction::CancelAcctRename` | L1763 | — | — | `chrome_action.rs:908` | — |
| `check-for-updates` | Проверить наличие обновлений браузера сейчас | `<… data-action="check-for-updates">` | `ChromeAction::CheckForUpdates` | L2204 | — | — | `chrome_action.rs:336`; `update_ui.rs:354` | — |
| `clear-autofill` | Удалить все сохранённые подсказки автозаполнения и банковские карты | `<… data-action="clear-autofill">` | `ChromeAction::ClearAutofill` | L2296 | — | — | `chrome_action.rs:671` | — |
| `clear-console` | Очистить журнал консоли разработчика | `<… data-action="clear-console">` | `ChromeAction::ClearConsole` | L2367 | — | — | `chrome_action.rs:462` | — |
| `clear-history` | Удалить всю историю посещений и сохранённые сведения о сайтах | `<… data-action="clear-history">` | `ChromeAction::ClearHistory` | L2127 | — | — | `chrome_action.rs:588` | — |
| `clear-network` | Очистить журнал сетевых запросов | `<… data-action="clear-network">` | `ChromeAction::ClearNetwork` | L2377 | — | — | `chrome_action.rs:423` | — |
| `clear-site-data` | Удалить данные выбранного сайта: cookie, кэш, хранилища | `<… data-action="clear-site-data" data-site>` | `ChromeAction::ClearSiteData` | L2305 | `data-site` | `data-site` | `chrome_action.rs:655` | — |
| `close-modal` | Закрыть открытый диалог: сертификат, печать, горячие клавиши, специальные возможности | `<… data-action="close-modal">` | `ChromeAction::CloseModal` | L2530, L2535, L2560 (+10) | — | — | `chrome_action.rs:1008` | — |
| `close-note` | Закрыть просмотр заметки | `<… data-action="close-note">` | `ChromeAction::CloseNote` | L2519 | — | — | `chrome_action.rs:427` | — |
| `close-palette` | Закрыть палитру команд | `<… data-action="close-palette">` | `ChromeAction::ClosePalette` | L2461 | — | — | `chrome_action.rs:1000` | — |
| `close-right-sidebar` | Закрыть боковую панель справа (ИИ-помощник или веб-панель) | `<… data-action="close-right-sidebar">` | `ChromeAction::CloseRightSidebar` | L2663 | — | — | `chrome_action.rs:1104` | — |
| `close-tab` | Закрыть вкладку | `<… data-action="close-tab">` | `ChromeAction::CloseTab` | L1779, L1786, L1793 (+8) | — | `data-tab-id` | `chrome_action.rs:732` | 4 |
| `commit-acct-rename` | Сохранить новое имя аккаунта | `<… data-action="commit-acct-rename">` | `ChromeAction::CommitAcctRename` | L1762 | — | — | `chrome_action.rs:896` | — |
| `compat-chip-dismiss` | Скрыть плашку «Сайт работает не так?» (не показывать её неделю) | `<… data-action="compat-chip-dismiss">` | `ChromeAction::CompatChipDismiss` | L1906 | — | — | `chrome_action.rs:1173` | — |
| `compat-chip-open` | Открыть панель с шагами починки сайта (по плашке «Сайт работает не так?») | `<… data-action="compat-chip-open">` | `ChromeAction::CompatChipOpen` | L1906 | — | — | `chrome_action.rs:1172` | — |
| `compat-details` | Показать подробности об исправлениях совместимости для сайта | `<… data-action="compat-details">` | `ChromeAction::CompatDetails` | L1981 | — | — | `chrome_action.rs:1160` | — |
| `compat-disable-reload` | Выключить исправления совместимости для сайта и перезагрузить страницу | `<… data-action="compat-disable-reload">` | `ChromeAction::CompatDisableReload` | L1982 | — | — | `chrome_action.rs:1176` | — |
| `compat-handoff` | Открыть эту страницу в другом браузере — адрес передаётся один раз | `<… data-action="compat-handoff">` | `ChromeAction::CompatHandoff` | L1989 | — | — | `chrome_action.rs:1170` | — |
| `compat-nocache` | Перезагрузить страницу, загрузив всё заново без кэша | `<… data-action="compat-nocache">` | `ChromeAction::CompatNocache` | L1987 | — | — | `chrome_action.rs:1166` | — |
| `compat-report` | Открыть форму сообщения о проблеме с сайтом (сначала покажет, что войдёт в отчёт) | `<… data-action="compat-report">` | `ChromeAction::CompatReport` | L1990 | — | — | `chrome_action.rs:1171` | — |
| `compat-reset` | Сбросить данные сайта: cookie, кэш, хранилища, разрешения (сначала покажет предупреждение) | `<… data-action="compat-reset">` | `ChromeAction::CompatReset` | L1988 | — | — | `chrome_action.rs:1167` | — |
| `compat-reset-cancel` | Отменить сброс данных сайта | `<… data-action="compat-reset-cancel">` | `ChromeAction::CompatResetCancel` | L1994 | — | — | `chrome_action.rs:1169` | — |
| `compat-reset-confirm` | Удалить данные сайта и перезагрузить страницу | `<… data-action="compat-reset-confirm">` | `ChromeAction::CompatResetConfirm` | L1994 | — | — | `chrome_action.rs:1168` | — |
| `compat-worked-no` | Ответить «нет» на вопрос «Заработало?» — покажет следующие шаги | `<… data-action="compat-worked-no">` | `ChromeAction::CompatWorkedNo` | L1998 | — | — | `chrome_action.rs:1175` | — |
| `compat-worked-yes` | Ответить «да» на вопрос «Заработало?» — браузер запомнит, что помогло | `<… data-action="compat-worked-yes">` | `ChromeAction::CompatWorkedYes` | L1998 | — | — | `chrome_action.rs:1174` | — |
| `copy-history-entry` | Скопировать ссылку из записи истории | `<… data-action="copy-history-entry">` | `ChromeAction::CopyHistoryEntry` | L2132, L2134, L2138 (+2) | — | `data-hist-url` | `chrome_action.rs:573` | — |
| `cycle-cookie-banner-mode` | Переключить режим cookie-баннеров: отклонять → принимать → ничего не делать (сохраняется в настройках) | `<… data-action="cycle-cookie-banner-mode">` | `ChromeAction::CycleCookieBannerMode` | L2245 | — | — | `chrome_action.rs:1308` | — |
| `cycle-print-orientation` | Переключить ориентацию бумаги: книжная или альбомная (в диалоге печати) | `<… data-action="cycle-print-orientation">` | `ChromeAction::CyclePrintOrientation` | L2634 | — | — | `chrome_action.rs:376` | — |
| `deck-next` | В оформлении deck перейти к следующей вкладке | `<… data-action="deck-next">` | `ChromeAction::DeckNext` | L2700 | — | — | `chrome_action.rs:1260` | — |
| `deck-prev` | В оформлении deck перейти к предыдущей вкладке | `<… data-action="deck-prev">` | `ChromeAction::DeckPrev` | L2699 | — | — | `chrome_action.rs:1259` | — |
| `delete-account` | Удалить аккаунт и снять его со вкладок | `<… data-action="delete-account" data-acct-id>` | `ChromeAction::DeleteAccount` | L1751, L1757 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:912` | 1 |
| `delete-autofill-entry` | Удалить одну сохранённую подсказку автозаполнения | `<… data-action="delete-autofill-entry" data-af-field data-af-origin data-af-value>` | `ChromeAction::DeleteAutofillEntry` | L2295 | `data-af-field`, `data-af-origin`, `data-af-value` | `data-af-field`, `data-af-origin`, `data-af-value` | `chrome_action.rs:607` | — |
| `delete-bookmark` | Удалить закладку | `<… data-action="delete-bookmark">` | `ChromeAction::DeleteBookmark` | L2166, L2167, L2168 (+1) | — | `data-bm-url` | `chrome_action.rs:689` | 1 |
| `delete-history-entry` | Удалить запись из истории посещений | `<… data-action="delete-history-entry">` | `ChromeAction::DeleteHistoryEntry` | L2132, L2134, L2138 (+2) | — | `data-hist-url` | `chrome_action.rs:579` | — |
| `delete-saved-card` | Удалить сохранённую банковскую карту | `<… data-action="delete-saved-card" data-card-last4>` | `ChromeAction::DeleteSavedCard` | L2295 | `data-card-last4` | `data-card-last4` | `chrome_action.rs:664` | — |
| `delete-saved-login` | Удалить сохранённый пароль для сайта | `<… data-action="delete-saved-login" data-login-origin data-login-user>` | `ChromeAction::DeleteSavedLogin` | L2289 | `data-login-origin`, `data-login-user` | `data-login-origin`, `data-login-user` | `chrome_action.rs:599` | 1 |
| `delete-workspace` | Удалить пространство (последнее удалить нельзя) | `<… data-action="delete-workspace">` | `ChromeAction::DeleteWorkspace` | L2443 | — | `data-ws-id` | `chrome_action.rs:753` | 1 |
| `dialog-cancel` | Нажать «Отмена» в диалоговом окне, показанном страницей | `<… data-action="dialog-cancel">` | `ChromeAction::DialogCancel` | L1675 | — | — | `chrome_action.rs:259` | — |
| `dialog-focus-pass` | Перевести ввод с клавиатуры на поле пароля в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-pass">` | `ChromeAction::DialogFocusPass` | L1672 | — | — | `chrome_action.rs:270` | — |
| `dialog-focus-user` | Перевести ввод с клавиатуры на поле имени пользователя в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-user">` | `ChromeAction::DialogFocusUser` | L1670 | — | — | `chrome_action.rs:269` | — |
| `dialog-ok` | Нажать «OK» в диалоговом окне, показанном страницей | `<… data-action="dialog-ok">` | `ChromeAction::DialogOk` | L1676 | — | — | `chrome_action.rs:248` | — |
| `dismiss-login` | Закрыть предложение браузера о пароле для этого сайта | `<… data-action="dismiss-login">` | `ChromeAction::DismissLogin` | L1624 | — | — | `chrome_action.rs:277`; `lumen/login_offer.rs:304` | — |
| `dismiss-media-bar` | Скрыть панель про недостающий кодек до конца сессии | `<… data-action="dismiss-media-bar">` | `ChromeAction::DismissMediaBar` | L1639, L1642 | — | — | `chrome_action.rs:232` | — |
| `dismiss-update` | Скрыть уведомление об обновлении | `<… data-action="dismiss-update">` | `ChromeAction::DismissUpdate` | L1611 | — | — | `chrome_action.rs:333`; `update_ui.rs:352` | — |
| `download-update` | Скачать обновление браузера | `<… data-action="download-update">` | `ChromeAction::DownloadUpdate` | L1614 | — | — | `chrome_action.rs:334`; `update_ui.rs:353` | — |
| `edit-translate-model` | Перейти к правке названия модели перевода в настройках | `<… data-action="edit-translate-model">` | `ChromeAction::EditTranslateModel` | L2320 | — | — | `chrome_action.rs:650` | — |
| `find-use-original` | Искать по исходному тексту страницы, а не по переводу | `<… data-action="find-use-original">` | `ChromeAction::FindUseOriginal` | L2356 | — | — | `chrome_action.rs:293` | — |
| `hang-reload` | Перезагрузить страницу после остановки зависшего скрипта | `<… data-action="hang-reload">` | `ChromeAction::HangReload` | L1656 | — | — | `chrome_action.rs:237` | — |
| `hang-stop` | Остановить зависший скрипт на странице | `<… data-action="hang-stop">` | `ChromeAction::HangStop` | L1657 | — | — | `chrome_action.rs:234` | — |
| `hang-wait` | Подождать: закрыть предупреждение и дать скрипту доработать | `<… data-action="hang-wait">` | `ChromeAction::HangWait` | L1652, L1655 | — | — | `chrome_action.rs:233` | — |
| `inspector-tab-computed` | Показать в инспекторе итоговые (вычисленные) стили элемента | `<… data-action="inspector-tab-computed">` | `ChromeAction::InspectorTabComputed` | L2389 | — | — | `chrome_action.rs:415` | — |
| `inspector-tab-elements` | Показать в инспекторе структуру страницы (элементы) | `<… data-action="inspector-tab-elements">` | `ChromeAction::InspectorTabElements` | L2387 | — | — | `chrome_action.rs:407` | — |
| `inspector-tab-network` | Показать в инспекторе сетевые запросы страницы | `<… data-action="inspector-tab-network">` | `ChromeAction::InspectorTabNetwork` | L2390 | — | — | `chrome_action.rs:419` | — |
| `inspector-tab-styles` | Показать в инспекторе правила стилей элемента | `<… data-action="inspector-tab-styles">` | `ChromeAction::InspectorTabStyles` | L2388 | — | — | `chrome_action.rs:411` | — |
| `never-save-login` | Никогда не предлагать сохранять пароль для этого сайта | `<… data-action="never-save-login">` | `ChromeAction::NeverSaveLogin` | L1629 | — | — | `chrome_action.rs:274`; `lumen/login_offer.rs:323` | — |
| `new-tab` | Открыть новую вкладку | `<… data-action="new-tab" data-tip>` | `ChromeAction::NewTab` | L1890, L2691, L2790 | `data-tip` | — | `chrome_action.rs:271` | — |
| `next-login` | Подставить в форму другой сохранённый аккаунт этого сайта | `<… data-action="next-login">` | `ChromeAction::NextLogin` | L1628 | — | — | `chrome_action.rs:275`; `lumen/login_offer.rs:302` | — |
| `no-proxy-presets` | Добавить готовый список сайтов, открываемых в обход прокси (банки, Госуслуги) | `<… data-action="no-proxy-presets">` | `ChromeAction::NoProxyPresets` | L1975 | — | — | `chrome_action.rs:1155` | — |
| `omni-go` | Перейти по выбранной подсказке в адресной строке | `<… data-action="omni-go">` | `ChromeAction::OmniGo` | L1916 | — | `data-sugg-idx` | `chrome_action.rs:950` | 1 |
| `open-ai-sidebar` | Открыть или закрыть панель с ИИ-помощником | `<… data-action="open-ai-sidebar">` | `ChromeAction::OpenAiSidebar` | L1936, L2050, L2739 | — | — | `chrome_action.rs:323` | — |
| `open-bookmark` | Открыть закладку | `<… data-action="open-bookmark">` | `ChromeAction::OpenBookmark` | L2166, L2167, L2168 (+1) | — | `data-bm-url` | `chrome_action.rs:682` | 1 |
| `open-cert-viewer` | Показать сведения о сертификате сайта | `<… data-action="open-cert-viewer">` | `ChromeAction::OpenCertViewer` | L1903 | — | — | `chrome_action.rs:278` | — |
| `open-history-entry` | Открыть страницу из истории (панель истории закроется) | `<… data-action="open-history-entry">` | `ChromeAction::OpenHistoryEntry` | L2131, L2133, L2137 (+2) | — | `data-hist-url` | `chrome_action.rs:545` | 1 |
| `open-media-install` | Открыть страницу установки недостающего кодека (или скопировать команду установки) | `<… data-action="open-media-install">` | `ChromeAction::OpenMediaInstall` | L1643 | — | — | `chrome_action.rs:224` | — |
| `open-print-dialog` | Открыть или закрыть диалог печати | `<… data-action="open-print-dialog">` | `ChromeAction::OpenPrintDialog` | L2054 | — | — | `chrome_action.rs:367` | — |
| `open-tab-accounts` | Открыть список аккаунтов для вкладки | `<… data-action="open-tab-accounts" data-tab-id data-tip>` | `ChromeAction::OpenTabAccounts` | L1778, L1800, L2775 | `data-tab-id`, `data-tip` | `data-tab-id` | `chrome_action.rs:824` | 1 |
| `open-web-sidebar` | Открыть или закрыть веб-панель сбоку | `<… data-action="open-web-sidebar">` | `ChromeAction::OpenWebSidebar` | L2049 | — | — | `chrome_action.rs:317` | — |
| `print-confirm` | Напечатать страницу | `<… data-action="print-confirm">` | `ChromeAction::PrintConfirm` | L2642 | — | — | `chrome_action.rs:391`; `lumen/printing.rs:88` | — |
| `read-later-delete` | Убрать статью из списка «Прочитать позже» | `<… data-action="read-later-delete">` | `ChromeAction::ReadLaterDelete` | L2457 | — | `data-read-later-id` | `chrome_action.rs:455` | 1 |
| `read-later-open` | Открыть сохранённую статью «Прочитать позже» и отметить прочитанной | `<… data-action="read-later-open">` | `ChromeAction::ReadLaterOpen` | L2457 | — | `data-read-later-id` | `chrome_action.rs:442` | 1 |
| `rebind-shortcut` | Начать переназначение выбранной горячей клавиши | `<… data-action="rebind-shortcut" data-sc-index>` | `ChromeAction::RebindShortcut` | L2575 | `data-sc-index` | `data-sc-index` | `chrome_action.rs:1029` | 1 |
| `reload` | Обновить страницу (во время загрузки кнопка останавливает загрузку) | `<… data-action="reload">` | `ChromeAction::Reload` | L1898, L2690 | — | — | `chrome_action.rs:177:182` | — |
| `rename-account` | Начать переименование аккаунта | `<… data-action="rename-account" data-acct-id>` | `ChromeAction::RenameAccount` | L1750, L1756 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:888` | 1 |
| `rename-workspace` | Переименовать пространство (диалог с полем ввода) | `<… data-action="rename-workspace">` | `ChromeAction::RenameWorkspace` | L2443 | — | `data-ws-id` | `chrome_action.rs:811` | 1 |
| `restart-to-update` | Перезапустить браузер и установить обновление | `<… data-action="restart-to-update">` | `ChromeAction::RestartToUpdate` | L1615 | — | — | `chrome_action.rs:335`; `update_ui.rs:356` | — |
| `revoke-site-permission` | Отозвать разрешение, выданное сайту | `<… data-action="revoke-site-permission" data-perm-kind data-perm-origin>` | `ChromeAction::RevokeSitePermission` | L2302 | `data-perm-kind`, `data-perm-origin` | `data-perm-kind`, `data-perm-origin` | `chrome_action.rs:618` | 1 |
| `save-login` | Сохранить логин и пароль этого сайта в браузере | `<… data-action="save-login">` | `ChromeAction::SaveLogin` | L1630 | — | — | `chrome_action.rs:273`; `lumen/login_offer.rs:267:284:320` | — |
| `security-back` | Вернуться с экрана предупреждения о безопасности | `<… data-action="security-back">` | `ChromeAction::SecurityBack` | L1691 | — | — | `chrome_action.rs:196` | — |
| `security-other-browser` | Открыть сайт в другом браузере — для ГОСТ-сертификатов и электронной подписи | `<… data-action="security-other-browser">` | `ChromeAction::SecurityOtherBrowser` | L1688 | — | — | `chrome_action.rs:201` | — |
| `security-other-browser-any` | Открыть сайт в обычном браузере, установленном в системе | `<… data-action="security-other-browser-any">` | `ChromeAction::SecurityOtherBrowserAny` | L1689 | — | — | `chrome_action.rs:209` | — |
| `security-proceed` | Продолжить открывать сайт, несмотря на предупреждение о сертификате | `<… data-action="security-proceed">` | `ChromeAction::SecurityProceed` | L1687 | — | — | `chrome_action.rs:192` | — |
| `security-time-settings` | Открыть настройки даты и времени Windows (когда проблема из-за часов) | `<… data-action="security-time-settings">` | `ChromeAction::SecurityTimeSettings` | L1690 | — | — | `chrome_action.rs:217` | — |
| `select-account` | Назначить вкладке выбранный аккаунт | `<… data-action="select-account" data-acct-id>` | `ChromeAction::SelectAccount` | L1742, L1747, L1753 | `data-acct-id` | `data-acct-id` | `chrome_action.rs:834` | 2 |
| `select-folder` | Выбрать папку в списке закладок | `<… data-action="select-folder">` | `ChromeAction::SelectFolder` | L2152, L2153, L2154 (+1) | — | `data-bm-folder` | `chrome_action.rs:699` | 1 |
| `select-tab` | Перейти на выбранную вкладку | `<… data-action="select-tab" data-title data-url data-ws>` | `ChromeAction::SelectTab` | L1774, L1782, L1789 (+15) | `data-title`, `data-url`, `data-ws` | `data-tab-id` | `app/window_event/mouse_input.rs:44`; `chrome_action.rs:707`; `tabs/strip.rs:8` | 4 |
| `select-workspace` | Переключиться на выбранное пространство | `<… data-action="select-workspace" data-tip data-ws>` | `ChromeAction::SelectWorkspace` | L1724, L1727, L1730 (+5) | `data-tip`, `data-ws` | `data-ws-id` | `chrome_action.rs:740` | 3 |
| `set-permission` | Разрешить или запретить сайту доступ, например к камере | `<… data-action="set-permission" data-perm>` | `ChromeAction::SetPermission` | L2007, L2008, L2015 (+7) | `data-perm` | `data-perm` | `chrome_action.rs:969` | — |
| `set-profile` | Выбрать профиль: Личный, Рабочий, Аноним или Гость | `<… data-action="set-profile" data-profile>` | `ChromeAction::SetProfile` | L1713, L1714, L1715 (+5) | `data-profile` | `data-profile` | `chrome_action.rs:1189`; `chrome_ui.rs:1486` | — |
| `set-settings-section` | Переключить раздел настроек | `<… data-action="set-settings-section" data-section>` | `ChromeAction::SetSettingsSection` | L2181, L2182, L2183 (+8) | `data-section` | `data-section` | `chrome_action.rs:1073`; `lumen/state.rs:177` | — |
| `set-sidebar-tab` | Переключить правую боковую панель между ИИ-помощником и веб-панелью | `<… data-action="set-sidebar-tab" data-rs-tab>` | `ChromeAction::SetSidebarTab` | L2660, L2661 | `data-rs-tab` | `data-rs-tab` | `chrome_action.rs:1085` | — |
| `set-skin` | Сменить оформление интерфейса браузера | `<… data-action="set-skin" data-skin>` | `ChromeAction::SetSkin` | L2276, L2277, L2278 (+4) | `data-skin` | `data-skin` | `chrome_action.rs:1217`; `lumen/state.rs:158` | — |
| `set-translate-language` | Выбрать язык, на который переводить страницы | `<… data-action="set-translate-language" data-lang>` | `ChromeAction::SetTranslateLanguage` | L2323 | `data-lang` | `data-lang` | `chrome_action.rs:644` | 1 |
| `show-view` | Открыть выбранный экран: страницу, историю, закладки или настройки (повторное нажатие закрывает) | `<… data-action="show-view" data-tip data-view>` | `ChromeAction::ShowView` | L1921, L1926, L1931 (+7) | `data-tip`, `data-view` | `data-view` | `chrome_action.rs:481` | — |
| `tab-shields-once` | Выключить защиту для этой вкладки (только она) | `<… data-action="tab-shields-once">` | `ChromeAction::TabShieldsOnce` | L1961 | — | — | `chrome_action.rs:1143` | — |
| `toggle-acct-manage` | Показать кнопки переименования и удаления аккаунтов | `<… data-action="toggle-acct-manage">` | `ChromeAction::ToggleAcctManage` | L1767 | — | — | `chrome_action.rs:883` | — |
| `toggle-archive` | Открыть или закрыть архив вкладок | `<… data-action="toggle-archive">` | `ChromeAction::ToggleArchive` | L2051, L2079, L2425 (+1) | — | — | `chrome_action.rs:341`; `tabs/archive.rs:21` | — |
| `toggle-auto-update` | Включить или выключить автоматическую проверку обновлений | `<… data-action="toggle-auto-update">` | `ChromeAction::ToggleAutoUpdate` | L2203 | — | — | `chrome_action.rs:337`; `update_ui.rs:355` | — |
| `toggle-deck-cards` | Показать или скрыть обзор вкладок колодой (в оформлении deck) | `<… data-action="toggle-deck-cards">` | `ChromeAction::ToggleDeckCards` | L2693 | — | — | `chrome_action.rs:1255`; `lumen/state.rs:164` | — |
| `toggle-devtools` | Открыть или закрыть инструменты разработчика (консоль) | `<… data-action="toggle-devtools" data-tip>` | `ChromeAction::ToggleDevtools` | L2055, L2368, L2740 (+1) | `data-tip` | — | `chrome_action.rs:395` | — |
| `toggle-downloads` | Открыть или закрыть панель загрузок | `<… data-action="toggle-downloads">` | `ChromeAction::ToggleDownloads` | L2052, L2401, L2737 | — | — | `chrome_action.rs:329` | — |
| `toggle-find` | Открыть или закрыть поиск по странице | `<… data-action="toggle-find">` | `ChromeAction::ToggleFind` | L2048, L2360 | — | — | `chrome_action.rs:298` | — |
| `toggle-fingerprint-mode` | Включить или выключить маскировку отпечатка браузера | `<… data-action="toggle-fingerprint-mode">` | `ChromeAction::ToggleFingerprintMode` | L2233 | — | — | `chrome_action.rs:1181` | — |
| `toggle-focus` | Запустить или остановить режим фокуса с помодоро-таймером | `<… data-action="toggle-focus">` | `ChromeAction::ToggleFocus` | L2473 | — | — | `chrome_action.rs:1281` | — |
| `toggle-focus-timer` | Поставить таймер фокуса на паузу или продолжить отсчёт | `<… data-action="toggle-focus-timer">` | `ChromeAction::ToggleFocusTimer` | L2472 | — | — | `chrome_action.rs:1273` | — |
| `toggle-inspector` | Открыть или закрыть инспектор страницы | `<… data-action="toggle-inspector">` | `ChromeAction::ToggleInspector` | L2385 | — | — | `chrome_action.rs:403` | — |
| `toggle-layout` | Включить или выключить вертикальные вкладки (сохраняется в настройках) | `<… data-action="toggle-layout">` | `ChromeAction::ToggleLayout` | L2268 | — | — | `chrome_action.rs:1263` | — |
| `toggle-network` | Открыть или закрыть панель сетевых запросов | `<… data-action="toggle-network" data-tip>` | `ChromeAction::ToggleNetwork` | L2378, L2781 | `data-tip` | — | `chrome_action.rs:399` | — |
| `toggle-print-backgrounds` | Печатать фоновые цвета и изображения страницы | `<… data-action="toggle-print-backgrounds">` | `ChromeAction::TogglePrintBackgrounds` | L2636 | — | — | `chrome_action.rs:383` | — |
| `toggle-prism-inspector` | Открыть или закрыть инспектор этапов конвейера у «ЛУЧа» (скин «призма») | `<… data-action="toggle-prism-inspector" data-blocked data-loading data-tip>` | `ChromeAction::TogglePrismInspector` | L2759, L2763 | `data-blocked`, `data-loading`, `data-tip` | — | `chrome_action.rs:1303` | — |
| `toggle-privacy` | Открыть или закрыть панель приватности | `<… data-action="toggle-privacy">` | `ChromeAction::TogglePrivacy` | L2449 | — | — | `chrome_action.rs:431` | — |
| `toggle-profile-menu` | Открыть или закрыть меню профиля | `<… data-action="toggle-profile-menu" data-testid data-tip>` | `ChromeAction::ToggleProfileMenu` | L1706, L1866, L2784 | `data-testid`, `data-tip` | — | `chrome_action.rs:466` | — |
| `toggle-read-later` | Открыть или закрыть список «Прочитать позже» | `<… data-action="toggle-read-later">` | `ChromeAction::ToggleReadLater` | L2456 | — | — | `chrome_action.rs:435` | — |
| `toggle-shield-popover` | Показать или спрятать панель защиты сайта (щит в адресной строке) | `<… data-action="toggle-shield-popover" data-testid data-tip>` | `ChromeAction::ToggleShieldPopover` | L1908, L1910, L2782 (+1) | `data-testid`, `data-tip` | — | `chrome_action.rs:284` | — |
| `toggle-shields` | Включить или выключить блокировку рекламы (настройка по умолчанию) | `<… data-action="toggle-shields">` | `ChromeAction::ToggleShields` | L2229 | — | — | `chrome_action.rs:1119`; `lumen/panel_keys.rs:201` | — |
| `toggle-shortcuts` | Открыть или закрыть панель горячих клавиш (Ctrl+Shift+/) | `<… data-action="toggle-shortcuts" data-tip>` | `ChromeAction::ToggleShortcuts` | L2808 | `data-tip` | — | `chrome_action.rs:1295` | — |
| `toggle-sidebar` | Свернуть или развернуть левый сайдбар | `<… data-action="toggle-sidebar">` | `ChromeAction::ToggleSidebar` | L1856 | — | — | `chrome_action.rs:816`; `lumen/state.rs:151` | — |
| `toggle-site-no-proxy` | Открывать этот сайт напрямую, в обход прокси (вкл/выкл) | `<… data-action="toggle-site-no-proxy">` | `ChromeAction::ToggleSiteNoProxy` | L1968 | — | — | `chrome_action.rs:1149` | — |
| `toggle-site-shields` | Включить или выключить защиту для текущего сайта | `<… data-action="toggle-site-shields">` | `ChromeAction::ToggleSiteShields` | L1954 | — | — | `chrome_action.rs:1133` | — |
| `toggle-spell-language` | Включить или выключить проверку орфографии для выбранного языка | `<… data-action="toggle-spell-language" data-spell-lang>` | `ChromeAction::ToggleSpellLanguage` | L2314 | `data-spell-lang` | `data-spell-lang` | `chrome_action.rs:635` | 1 |
| `toggle-spellcheck` | Включить или выключить проверку орфографии | `<… data-action="toggle-spellcheck">` | `ChromeAction::ToggleSpellcheck` | L2311 | — | — | `chrome_action.rs:628` | — |
| `toggle-switch` | Переключатель в настройках без реального действия (например, «Принудительный HTTPS») — пока ничего не меняет | `<… data-action="toggle-switch">` | `ChromeAction::ToggleSwitch` | L2237, L2337, L2338 (+1) | — | — | `chrome_action.rs:1337` | — |
| `toggle-tab-subtree` | Свернуть или развернуть ветку вкладок | `<… data-action="toggle-tab-subtree">` | `ChromeAction::ToggleTabSubtree` | L1783 | — | `data-tab-id` | `chrome_action.rs:716` | 1 |
| `toggle-vim` | Включить или выключить режим ввода Vim (сохраняется в настройках) | `<… data-action="toggle-vim">` | `ChromeAction::ToggleVim` | L2272 | — | — | `chrome_action.rs:1301` | — |
| `toggle-workspace-isolation` | Включить или выключить изоляцию куков пространства | `<… data-action="toggle-workspace-isolation">` | `ChromeAction::ToggleWorkspaceIsolation` | L2443 | — | `data-ws-id` | `chrome_action.rs:805` | 1 |
| `toggle-zen` | Включить или выключить дзен-режим (в оформлении deck прячет нижнюю панель) | `<… data-action="toggle-zen" data-tip>` | `ChromeAction::ToggleZen` | L2056, L2694, L2741 (+1) | `data-tip` | — | `chrome_action.rs:137:1230`; `lumen/state.rs:160` | — |
| `translate-page` | Перевести страницу или вернуть исходный текст | `<… data-action="translate-page">` | `ChromeAction::TranslatePage` | L2053 | — | — | `chrome_action.rs:366` | — |
| `use-generated-password` | Подставить в форму сгенерированный браузером пароль | `<… data-action="use-generated-password">` | `ChromeAction::UseGeneratedPassword` | L1627 | — | — | `chrome_action.rs:276`; `lumen/login_offer.rs:303` | — |
| `zoom-reset` | Сбросить масштаб страницы к 100% | `<… data-action="zoom-reset">` | `ChromeAction::ZoomReset` | L1907 | — | — | `chrome_action.rs:272` | — |

### C. Атрибуты-параметры (`data-*`)

Атрибуты, которыми разметка передаёт данные обработчику (например, `data-tab-id` у кнопки закрытия вкладки). «Действия» — ветки обработчика, читающие атрибут.

| Атрибут | Элементов в разметке | Читает Rust | Пишет Rust | Действия |
|---|---|---|---|---|
| `data-acct-id` | 6 | — | 6 (`model/accounts.rs:128`) | `delete-account`, `rename-account`, `select-account` |
| `data-acct-tab` | 1 | — | 1 (`model/accounts.rs:78`) | — |
| `data-action` | 296 | `app/window_event/mouse_input.rs`×1, `chrome_action.rs`×1, `chrome_ui.rs`×1 | 35 (`model.rs:1477`) | — |
| `data-af-field` | 1 | — | — | `delete-autofill-entry` |
| `data-af-origin` | 1 | — | — | `delete-autofill-entry` |
| `data-af-value` | 1 | — | — | `delete-autofill-entry` |
| `data-archive-id` | — | — | 2 (`model.rs:2721`) | `archive-dismiss`, `archive-restore` |
| `data-blocked` | 1 | — | 1 (`model.rs:3015`) | — |
| `data-bm-folder` | — | — | 1 (`model.rs:1563`) | `select-folder` |
| `data-bm-url` | — | — | 2 (`model.rs:1586`) | `delete-bookmark`, `open-bookmark` |
| `data-card-last4` | 1 | — | — | `delete-saved-card` |
| `data-cp-index` | — | — | 1 (`model.rs:1943`) | — |
| `data-deck-blank` | — | — | 1 (`model.rs:1317`) | — |
| `data-deck-cards` | — | — | 1 (`model.rs:1307`) | — |
| `data-deck-zen` | — | — | 1 (`model.rs:1312`) | — |
| `data-dl` | 1 | — | 1 (`model.rs:2654`) | — |
| `data-dl-id` | — | — | 2 (`model.rs:2617`) | — |
| `data-hist-title` | — | — | 1 (`model.rs:1517`) | `bookmark-history-entry` |
| `data-hist-url` | — | — | 2 (`model.rs:1478`) | `bookmark-history-entry`, `copy-history-entry`, `delete-history-entry`, `open-history-entry` |
| `data-lang` | 1 | — | 1 (`model.rs:1803`) | `set-translate-language` |
| `data-layout` | 1 | — | 1 (`model.rs:1292`) | — |
| `data-loading` | 1 | — | 1 (`model.rs:3014`) | — |
| `data-login-origin` | 1 | — | 1 (`model.rs:1695`) | `delete-saved-login` |
| `data-login-user` | 1 | — | 1 (`model.rs:1696`) | `delete-saved-login` |
| `data-lumen-input-open` | — | `lumen/click.rs`×1 | — | — |
| `data-lumen-modal` | — | `forms.rs`×1 | — | — |
| `data-lumen-select-open` | — | `lumen/click.rs`×1 | — | — |
| `data-page-ctx` | — | — | 1 (`model.rs:2239`) | — |
| `data-perm` | 10 | `chrome_action.rs`×1 | — | `set-permission` |
| `data-perm-kind` | 1 | — | 1 (`model.rs:1735`) | `revoke-site-permission` |
| `data-perm-origin` | 1 | — | 1 (`model.rs:1734`) | `revoke-site-permission` |
| `data-pip` | 4 | — | — | — |
| `data-profile` | 9 | `chrome_action.rs`×1 | 1 (`model.rs:1299`) | `set-profile` |
| `data-read-later-id` | — | — | 2 (`model.rs:2407`) | `read-later-delete`, `read-later-open` |
| `data-rs-tab` | 2 | `chrome_action.rs`×1 | — | `set-sidebar-tab` |
| `data-sc-index` | 1 | `chrome_action.rs`×1 | 1 (`model.rs:2441`) | `rebind-shortcut` |
| `data-section` | 11 | `chrome_action.rs`×1 | — | `set-settings-section` |
| `data-set` | 11 | — | — | — |
| `data-site` | 1 | — | 1 (`model.rs:1819`) | `clear-site-data` |
| `data-skin` | 7 | `chrome_action.rs`×1 | 1 (`model.rs:1304`) | `set-skin` |
| `data-spell-lang` | 1 | — | 1 (`model.rs:1771`) | `toggle-spell-language` |
| `data-sugg-idx` | — | — | 1 (`model.rs:2542`) | `omni-go` |
| `data-tab-ctx` | 16 | — | — | — |
| `data-tab-id` | 2 | `chrome_ui.rs`×1 | 15 (`model.rs:3078`) | `close-tab`, `open-tab-accounts`, `select-tab`, `toggle-tab-subtree` |
| `data-testid` | 8 | — | — | — |
| `data-theme` | 1 | — | 1 (`model.rs:1291`) | — |
| `data-tip` | 35 | — | 1 (`model.rs:3048`) | — |
| `data-title` | 18 | — | — | — |
| `data-url` | 18 | — | — | — |
| `data-value` | 8 | `chrome_action.rs`×1 | — | `access-set-font` |
| `data-view` | 10 | `chrome_action.rs`×1 | 1 (`model.rs:1325`) | `show-view` |
| `data-ws` | 24 | — | — | — |
| `data-ws-id` | — | — | 11 (`model.rs:2292`) | `delete-workspace`, `rename-workspace`, `select-workspace`, `toggle-workspace-isolation` |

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
| `active` | пишет, переключает | `model.rs:1439:1624:1636:1890…`; `model/accounts.rs:115:119` |
| `af-row` | пишет | `model.rs:1857` |
| `allow` | ищет | `model.rs:2830` |
| `arc-actions` | пишет | `model.rs:2712` |
| `arc-card` | пишет | `model.rs:2682` |
| `arc-dismiss` | пишет | `model.rs:2725` |
| `arc-fav` | пишет | `model.rs:2695` |
| `arc-list` | ищет | `model.rs:2672` |
| `arc-restore` | пишет | `model.rs:2715` |
| `arc-row` | пишет | `model.rs:2685` |
| `arc-stripe` | пишет | `model.rs:2689` |
| `arc-text` | пишет | `model.rs:2700` |
| `arc-title` | пишет | `model.rs:2702` |
| `arc-url` | пишет | `model.rs:2706` |
| `blk` | пишет | `model.rs:3174` |
| `bm-actions` | пишет | `model.rs:1604` |
| `bm-card` | пишет | `model.rs:1583` |
| `bm-fav` | пишет | `model.rs:1589` |
| `bm-grid` | ищет | `model.rs:1573` |
| `bm-title` | пишет | `model.rs:1594` |
| `bm-toolbar` | ищет | `model.rs:1568` |
| `bm-tree` | ищет | `model.rs:1548` |
| `bm-url` | пишет | `model.rs:1599` |
| `collapsed` | переключает | `model.rs:1339` |
| `container-stripe` | пишет, ищет | `model.rs:3430:3515` |
| `cp-empty` | пишет, ищет | `model.rs:1922:1928` |
| `cp-row` | пишет | `model.rs:1928` |
| `dd-icon` | пишет | `model.rs:1949` |
| `dd-row` | пишет | `model.rs:2540` |
| `dd-sub` | пишет | `model.rs:1959` |
| `dd-tag` | пишет | `model.rs:2562` |
| `dd-text` | пишет | `model.rs:1953` |
| `dd-title` | пишет | `model.rs:1955` |
| `deck-cf-fav` | пишет | `model.rs:3325` |
| `deck-cf-ft` | пишет | `model.rs:3349` |
| `deck-cf-hd` | пишет | `model.rs:3322` |
| `deck-cf-in` | пишет | `model.rs:3318` |
| `deck-cf-shot` | пишет | `model.rs:3340` |
| `deck-cf-tag` | пишет | `model.rs:3352` |
| `deck-cf-title` | пишет | `model.rs:3343` |
| `deck-cf-url` | пишет | `model.rs:3329` |
| `deck-cf-x` | пишет | `model.rs:3333` |
| `deck-fc-fav` | пишет | `model.rs:3244` |
| `deck-fc-title` | пишет | `model.rs:3249` |
| `deck-fc-x` | пишет | `model.rs:3255` |
| `deny` | ищет | `model.rs:2832` |
| `dl-actions` | пишет | `model.rs:2650` |
| `dl-card` | пишет | `model.rs:2616` |
| `dl-header` | ищет | `model.rs:2603` |
| `dl-icon` | пишет | `model.rs:2622` |
| `dl-list` | ищет | `model.rs:2606` |
| `dl-meta` | пишет | `model.rs:2632` |
| `dl-name` | пишет | `model.rs:2628` |
| `dl-progress-fill` | пишет | `model.rs:2642` |
| `dl-progress-track` | пишет | `model.rs:2640` |
| `dl-row` | пишет | `model.rs:2620` |
| `dlg-focus` | переключает | `model/dialog.rs:74:78` |
| `empty` | переключает | `model.rs:2157` |
| `error` | переключает | `model.rs:2582` |
| `fill` | переключает | `model/login_bar.rs:32` |
| `full` | переключает | `model.rs:3031` |
| `generate` | переключает | `model/login_bar.rs:33` |
| `group-stripe` | пишет, ищет | `model.rs:3422:3505` |
| `has-acct` | переключает | `model/accounts.rs:224:245:249` |
| `has-auth` | переключает | `model/dialog.rs:50` |
| `has-finished` | переключает | `model.rs:2604` |
| `has-input` | переключает | `model/dialog.rs:49` |
| `has-other` | переключает | `model/security.rs:38` |
| `has-time` | переключает | `model/security.rs:40` |
| `hbar-tab` | пишет, ищет | `model.rs:3678:3699` |
| `hbar-ws` | ищет | `model.rs:1361` |
| `hbar-ws-pill` | пишет | `model.rs:3752` |
| `hidden` | переключает | `model/update_bar.rs:59:62` |
| `hide` | переключает | `model.rs:2185` |
| `hist-actions` | пишет | `model.rs:1507` |
| `hist-day` | пишет | `model.rs:1459` |
| `hist-fav` | пишет | `model.rs:1481` |
| `hist-item` | пишет | `model.rs:1473` |
| `hist-time` | пишет | `model.rs:1497` |
| `hist-title` | пишет | `model.rs:1487` |
| `hist-url` | пишет | `model.rs:1491` |
| `hist-wrap` | ищет | `model.rs:1452` |
| `icon` | пишет | `model.rs:1538` |
| `insp-key` | пишет | `model.rs:2106` |
| `insp-val` | пишет | `model.rs:2112` |
| `lbl` | пишет | `model.rs:3596` |
| `loading` | переключает | `model.rs:1366` |
| `locked` | пишет, переключает | `model/accounts.rs:125:187` |
| `manage` | переключает | `model/accounts.rs:74` |
| `no-cancel` | переключает | `model/dialog.rs:51` |
| `no-proceed` | переключает | `model/security.rs:39` |
| `on` | пишет, переключает | `model.rs:1643:1646:1652:1746…`; `model/update_bar.rs:65` |
| `open` | переключает | `model.rs:1885:1909:1972:1992…`; `model/accounts.rs:73` (+6) |
| `page-ctx-row` | пишет | `model.rs:2238` |
| `perm-actions` | ищет | `model.rs:2824` |
| `perm-row` | пишет, ищет | `model.rs:1719:2817` |
| `playing` | переключает | `model.rs:2150` |
| `pv-dot` | пишет | `model.rs:2372` |
| `pv-row` | пишет | `model.rs:2370` |
| `pv-text` | пишет | `model.rs:2375` |
| `pw-row` | пишет | `model.rs:1680` |
| `read` | пишет | `model.rs:2416` |
| `rebinding` | пишет | `model.rs:2439` |
| `renaming` | переключает | `model/accounts.rs:75` |
| `rl-badge` | пишет | `model.rs:2416` |
| `rl-delete` | пишет | `model.rs:2420` |
| `rl-row` | пишет | `model.rs:2401` |
| `rl-text` | пишет | `model.rs:2403` |
| `sb` | пишет | `model.rs:3174` |
| `sc-key` | пишет | `model.rs:2447` |
| `sc-label` | пишет | `model.rs:2443` |
| `sc-row` | пишет | `model.rs:2439` |
| `selected-allow` | переключает | `model.rs:2831` |
| `selected-deny` | переключает | `model.rs:2833` |
| `sep` | пишет | `model.rs:2238` |
| `set-main` | ищет | `model.rs:1627` |
| `set-nav` | ищет | `model.rs:1621` |
| `set-row` | пишет | `model.rs:1680` |
| `show` | переключает | `model.rs:2138:2197:2200:2784…` |
| `spell-lang-row` | пишет | `model.rs:1760` |
| `st-desc` | пишет | `model.rs:1688` |
| `st-text` | пишет | `model.rs:1682` |
| `st-title` | пишет | `model.rs:1684` |
| `tab-acct` | пишет, ищет | `model/accounts.rs:219:239` |
| `tab-arrow` | пишет, ищет | `model.rs:3412:3494` |
| `tab-badge` | пишет, ищет | `model.rs:3449:3539` |
| `tab-close` | пишет, ищет | `model.rs:3455:3540` |
| `tab-row` | ищет | `model.rs:2988` |
| `tab-title` | пишет | `model.rs:3441` |
| `tb-btn` | пишет | `model.rs:1514` |
| `thumb` | пишет | `model.rs:1773` |
| `toggle` | пишет | `model.rs:1769` |
| `translate-lang-row` | пишет | `model.rs:1792` |
| `tree-line` | пишет, ищет | `model.rs:3406:3485` |
| `tried` | переключает | `model.rs:2193` |
| `upd-check` | пишет | `model.rs:1693` |
| `v` | ищет | `model.rs:1978` |
| `ws-cnt` | пишет | `model.rs:3602` |
| `ws-icon` | пишет | `model.rs:3590` |
| `ws-iso` | пишет | `model.rs:3609` |
| `ws-item` | пишет | `model.rs:3583` |
| `wsb-del` | пишет | `model.rs:2310` |
| `wsb-lock` | пишет | `model.rs:2296` |
| `wsb-name` | пишет | `model.rs:2290` |
| `wsb-ren` | пишет | `model.rs:2303` |
| `{}` | пишет | `model.rs:2370` |

### E. CSS-переменные

Те, что Rust пишет через `style`; остальное — внутренние переменные разметки.

| Переменная | Откуда пишет Rust | Определена в CSS (раз) | Использована в CSS (раз) |
|---|---|---|---|
| `--ws-color` | `model.rs:2281:2995:2997:3585…` | **нет** | 9 |

Определены в `<style>` (29): `--accent`, `--accent-soft`, `--blue-badge`, `--font-mono`, `--font-ui`, `--green`, `--orange`, `--overlay-bg`,
`--profile-label`, `--radius-lg`, `--radius-md`, `--radius-sm`, `--red-badge`, `--sidebar-w`, `--sidebar-w-collapsed`, `--space-1`,
`--space-2`, `--space-3`, `--space-4`, `--space-6`, `--stroke`, `--surface-0`, `--surface-1`, `--surface-2`,
`--tab-h`, `--text-primary`, `--text-secondary`, `--toolbar-h`, `--yellow`.

### F. Идентификаторы (`id`)

Всего 313, из них с прямой ссылкой `ids::…` в производственном коде — 195. `id` попадает в кодогенерацию, только если он есть в разметке. В рантайме привязки ищут узлы по `ids::…` через `find_by_id`; отсутствующий узел — пропущенная привязка, а не отказ хрома. Полный набор требует тест `resolves_every_id_on_the_real_asset` (`crates/chrome/src/lib.rs`): он проверяет `chrome.html`, другого документа не касается. «Rust пишет в узел» — эвристика по `crates/chrome/src`: ищет обращения `doc.find_by_id(ids::…)` и то, что делается с найденным узлом в теле условия, — имена атрибутов и классов, факт записи текста, запись детям (`doc.get(v).children`) и функции, которым узел передаётся. «—» при наличии ссылки — браузер находит узел или передаёт его дальше, сам в него не пишет; сейчас это `contentArea`, `contentAreaDeck`, `deckKeys`, `profileFrame`. Из них `contentArea` и `contentAreaDeck` — место страницы: рамку узла изымает из дерева хрома `take_content_area` (`crates/shell/src/chrome_ui.rs:1738`); `deckKeys` остаётся в дереве хрома, когда место страницы изымается (`SALVAGED_POPOVER_IDS`, `crates/shell/src/chrome_ui.rs:1694`); `profileFrame` — плавающая рамка окна (`crates/shell/src/chrome_float.rs:260`). «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`.

| `id` | Строка в chrome.html | Тег | Константа | Ссылок в Rust | Rust пишет в узел | Для чего |
|---|---|---|---|---|---|---|
| `acColorsToggle` | 2601 | div | `ids::AC_COLORS_TOGGLE` | 1 | классы: `on` | Переключатель «Принудительные цвета» (специальные возможности) |
| `acCursorPills` | 2602 | div | `ids::AC_CURSOR_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера курсора мыши (специальные возможности) |
| `acFontPills` | 2593 | div | `ids::AC_FONT_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера шрифта интерфейса (специальные возможности) |
| `acMotionToggle` | 2600 | div | `ids::AC_MOTION_TOGGLE` | 1 | классы: `on` | Переключатель «Уменьшить анимацию» (специальные возможности) |
| `accessOverlay` | 2585 | div | `ids::ACCESS_OVERLAY` | 3 | классы: `open` | Окно настроек специальных возможностей |
| `acctPopover` | 1740 | div | `ids::ACCT_POPOVER` | 1 | классы: `manage`, `open`, `renaming`; атрибуты: `data-acct-tab` | Список аккаунтов, который открывает чип на строке вкладки |
| `acctPopoverTitle` | 1741 | h4 | `ids::ACCT_POPOVER_TITLE` | 1 | текст | Заголовок списка аккаунтов с именем аккаунта вкладки |
| `acctRenameInput` | 1761 | input | `ids::ACCT_RENAME_INPUT` | 1 | атрибуты: `value` | Поле для нового имени аккаунта |
| `acctRowNone` | 1742 | div | `ids::ACCT_ROW_NONE` | 1 | классы: `active` | Строка «Обычная» — вкладка без аккаунта |
| `afDesc` | 2294 | div | `ids::AF_DESC` | 1 | текст | Пояснение в разделе настроек автозаполнения |
| `afList` | 2295 | div | `ids::AF_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых значений автозаполнения |
| `appFrame` | 1700 | div | `ids::APP_FRAME` | — | без привязки | — |
| `archivePanel` | 2424 | div | `ids::ARCHIVE_PANEL` | 1 | классы: `open` | Панель архива закрытых вкладок |
| `archiveToggleBtn` | 2051 | button | `ids::ARCHIVE_TOGGLE_BTN` | — | без привязки | — |
| `avatarBtn` | 1706 | div | `ids::AVATAR_BTN` | — | без привязки | — |
| `certOverlay` | 2530 | div | `ids::CERT_OVERLAY` | 3 | классы: `open`; через `find_descendant_by_class`, `find_descendant_by_tag`, `find_descendants_by_class` | Окно с ошибкой сертификата сайта |
| `chromeDeck` | 2688 | div | `ids::CHROME_DECK` | — | без привязки | — |
| `collapseIcon` | 1856 | use | `ids::COLLAPSE_ICON` | — | без привязки | — |
| `compatRow` | 1977 | div | `ids::COMPAT_ROW` | 1 | классы: `show` | Строка настроек совместимости |
| `compatText` | 1979 | div | `ids::COMPAT_TEXT` | 1 | текст | Надпись о числе исправлений совместимости для сайта |
| `contentArea` | 2063 | div | `ids::CONTENT_AREA` | 1 | — | Место, где показывается страница сайта |
| `contentAreaDeck` | 2702 | div | `ids::CONTENT_AREA_DECK` | 1 | — | Место, где показывается страница в оформлении «Колода» |
| `cookieBannerCount` | 2244 | b | `ids::COOKIE_BANNER_COUNT` | 1 | текст | Счётчик закрытых cookie-баннеров за всё время |
| `cookieBannerMode` | 2245 | span | `ids::COOKIE_BANNER_MODE` | 1 | текст | Режим cookie-баннеров в настройках (отклонять, принимать или ничего не делать) |
| `cpInput` | 2463 | input | `ids::CP_INPUT` | 1 | атрибуты: `value` | Поле ввода палитры команд |
| `cpList` | 2464 | div | `ids::CP_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список команд палитры |
| `cpOverlay` | 2461 | div | `ids::CP_OVERLAY` | 3 | классы: `open` | Подложка палитры команд |
| `deckCards` | 2698 | div | `ids::DECK_CARDS` | 2 | через `rebuild_deck_cards` | Карточки вкладок в обзоре «Колоды» |
| `deckCardsBtn` | 2693 | button | `ids::DECK_CARDS_BTN` | — | без привязки | — |
| `deckDock` | 2734 | div | `ids::DECK_DOCK` | — | без привязки | — |
| `deckFilm` | 2733 | div | `ids::DECK_FILM` | 1 | через `rebuild_deck_film` | Лента вкладок «Колоды» |
| `deckKeys` | 2703 | div | `ids::DECK_KEYS` | 1 | — | Панель «Горячие клавиши» в оформлении «Колода» (справочник клавиш) |
| `deckOmniInput` | 2692 | input | `ids::DECK_OMNI_INPUT` | 3 | атрибуты: `value` | Адресная строка «Колоды» |
| `deckStage` | 2697 | div | `ids::DECK_STAGE` | — | без привязки | — |
| `deckTop` | 2689 | div | `ids::DECK_TOP` | — | без привязки | — |
| `devtools` | 2364 | div | `ids::DEVTOOLS` | 2 | классы: `open` | Область инструментов разработчика |
| `devtoolsBtn` | 2055 | button | `ids::DEVTOOLS_BTN` | — | без привязки | — |
| `dialogAuth` | 1668 | div | `ids::DIALOG_AUTH` | — | без привязки | — |
| `dialogBox` | 1662 | div | `ids::DIALOG_BOX` | 3 | классы: `has-auth`, `has-input`, `no-cancel`, `open` | Диалоговое окно: вопрос или предупреждение |
| `dialogCancelBtn` | 1675 | button | `ids::DIALOG_CANCEL_BTN` | 1 | текст | Кнопка «Отмена» диалогового окна |
| `dialogInput` | 1667 | div | `ids::DIALOG_INPUT` | 1 | текст | Поле ввода в диалоговом окне |
| `dialogMessage` | 1665 | div | `ids::DIALOG_MESSAGE` | 1 | текст | Текст сообщения в диалоговом окне |
| `dialogOkBtn` | 1676 | button | `ids::DIALOG_OK_BTN` | 1 | текст | Кнопка «OK» диалогового окна |
| `dialogPass` | 1672 | div | `ids::DIALOG_PASS` | 1 | текст; классы: `dlg-focus` | Поле пароля в диалоге, где сайт просит логин и пароль |
| `dialogTitle` | 1665 | div | `ids::DIALOG_TITLE` | 1 | текст | Заголовок диалогового окна |
| `dialogUser` | 1670 | div | `ids::DIALOG_USER` | 1 | текст; классы: `dlg-focus` | Поле имени пользователя в диалоге, где сайт просит логин и пароль |
| `dlActions` | 2406 | div | `ids::DL_ACTIONS` | — | без привязки | — |
| `dlActive` | 2403 | div | `ids::DL_ACTIVE` | — | без привязки | — |
| `dlFill` | 2405 | div | `ids::DL_FILL` | — | без привязки | — |
| `dlMeta` | 2404 | div | `ids::DL_META` | — | без привязки | — |
| `dlToggleBtn` | 2052 | button | `ids::DL_TOGGLE_BTN` | — | без привязки | — |
| `downloadsPanel` | 2400 | div | `ids::DOWNLOADS_PANEL` | 3 | классы: `open` | Панель загрузок |
| `dt-console` | 2370 | div | `ids::DT_CONSOLE` | 1 | через `attach_child`, `remove_children_with_class` | Вкладка консоли инструментов разработчика |
| `dt-network` | 2380 | div | `ids::DT_NETWORK` | 1 | через `bind_net_rows` | Вкладка сети инструментов разработчика |
| `dtConsoleTitle` | 2366 | div | `ids::DT_CONSOLE_TITLE` | 1 | текст | Заголовок вкладки консоли |
| `dtNetworkTitle` | 2376 | div | `ids::DT_NETWORK_TITLE` | 1 | текст | Заголовок вкладки сети |
| `findBar` | 2354 | div | `ids::FIND_BAR` | 2 | классы: `open` | Панель поиска по странице |
| `findCount` | 2357 | span | `ids::FIND_COUNT` | 1 | текст; классы: `error` | Счётчик совпадений поиска: найдено и всего |
| `findFix` | 2356 | span | `ids::FIND_FIX` | 1 | классы: `open` | Кнопка «искать исходное» в поиске (различение «е» и «ё») |
| `findFixOriginal` | 2356 | a | `ids::FIND_FIX_ORIGINAL` | — | без привязки | — |
| `findFixText` | 2356 | span | `ids::FIND_FIX_TEXT` | 1 | текст | Текст кнопки «искать исходное» |
| `findInput` | 2355 | input | `ids::FIND_INPUT` | 1 | атрибуты: `value` | Поле поиска по странице |
| `fixAsk` | 1996 | div | `ids::FIX_ASK` | 1 | классы: `show` | Блок «Заработало?» после шагов исправления сайта |
| `fixAskText` | 1997 | div | `ids::FIX_ASK_TEXT` | 1 | текст | Вопрос «Заработало?» после исправления |
| `fixConfirm` | 1992 | div | `ids::FIX_CONFIRM` | 1 | классы: `show` | Подтверждение сброса данных сайта: «Сбросить и перезагрузить» и «Отмена» |
| `fixHandoff` | 1989 | button | `ids::FIX_HANDOFF` | 1 | классы: `tried` | Кнопка «Открыть в другом браузере» |
| `fixNoCache` | 1987 | button | `ids::FIX_NO_CACHE` | 1 | классы: `tried` | Кнопка «Обновить без кэша» |
| `fixNote` | 2000 | div | `ids::FIX_NOTE` | 1 | текст | Примечание под лесенкой «Сайт работает не так?» (текст ставит браузер) |
| `fixPanel` | 1984 | div | `ids::FIX_PANEL` | — | без привязки | — |
| `fixReport` | 1990 | button | `ids::FIX_REPORT` | — | без привязки | — |
| `fixReset` | 1988 | button | `ids::FIX_RESET` | 1 | классы: `tried` | Кнопка «Сбросить данные сайта» |
| `fixSteps` | 1986 | div | `ids::FIX_STEPS` | 1 | классы: `hide` | Шаги исправления сайта в лесенке «Сайт работает не так?» |
| `focusDone` | 2475 | div | `ids::FOCUS_DONE` | 1 | классы: `show` | Сообщение о завершении таймера фокуса |
| `focusTime` | 2471 | span | `ids::FOCUS_TIME` | 1 | текст | Время на таймере фокуса |
| `focusTimer` | 2469 | div | `ids::FOCUS_TIMER` | 1 | классы: `open` | Таймер фокуса (помодоро) |
| `focusToggle` | 2472 | button | `ids::FOCUS_TOGGLE` | — | без привязки | — |
| `focusToggleIcon` | 2472 | use | `ids::FOCUS_TOGGLE_ICON` | 1 | атрибуты: `href` | Значок кнопки включения фокуса |
| `hangBar` | 1648 | div | `ids::HANG_BAR` | 2 | классы: `open` | Панель «Страница не отвечает» |
| `hangMeta` | 1651 | div | `ids::HANG_META` | 1 | текст | Пояснение на панели «Страница не отвечает» |
| `hangReloadBtn` | 1656 | button | `ids::HANG_RELOAD_BTN` | — | без привязки | — |
| `hangStopBtn` | 1657 | button | `ids::HANG_STOP_BTN` | — | без привязки | — |
| `hangTitle` | 1651 | div | `ids::HANG_TITLE` | — | без привязки | — |
| `hangWaitBtn` | 1655 | button | `ids::HANG_WAIT_BTN` | — | без привязки | — |
| `hbarTabs` | 1882 | div | `ids::HBAR_TABS` | 3 | через `apply_hbar_tab_freeze`, `rebuild_hbar_tab_list` | Список вкладок при горизонтальной раскладке |
| `helpChip` | 1906 | div | `ids::HELP_CHIP` | 1 | классы: `show` | Чип «Сайт работает не так?» |
| `helpChipDismiss` | 1906 | button | `ids::HELP_CHIP_DISMISS` | — | без привязки | — |
| `helpChipOpen` | 1906 | button | `ids::HELP_CHIP_OPEN` | — | без привязки | — |
| `helpChipText` | 1906 | span | `ids::HELP_CHIP_TEXT` | 1 | текст | Текст чипа «Сайт работает не так?» |
| `histBanner` | 2122 | div | `ids::HIST_BANNER` | 1 | атрибуты: `style` | Предупреждение, что история в этой сессии не сохраняется |
| `i-back` | 1566 | symbol | `ids::I_BACK` | — | без привязки | — |
| `i-bell` | 1590 | symbol | `ids::I_BELL` | — | без привязки | — |
| `i-book` | 1574 | symbol | `ids::I_BOOK` | — | без привязки | — |
| `i-calendar` | 1591 | symbol | `ids::I_CALENDAR` | — | без привязки | — |
| `i-camera` | 1585 | symbol | `ids::I_CAMERA` | — | без привязки | — |
| `i-chevleft` | 1596 | symbol | `ids::I_CHEVLEFT` | — | без привязки | — |
| `i-chevright` | 1597 | symbol | `ids::I_CHEVRIGHT` | — | без привязки | — |
| `i-clock` | 1575 | symbol | `ids::I_CLOCK` | — | без привязки | — |
| `i-code` | 1594 | symbol | `ids::I_CODE` | — | без привязки | — |
| `i-copy` | 1589 | symbol | `ids::I_COPY` | — | без привязки | — |
| `i-down` | 1568 | symbol | `ids::I_DOWN` | — | без привязки | — |
| `i-download` | 1579 | symbol | `ids::I_DOWNLOAD` | — | без привязки | — |
| `i-ext` | 1588 | symbol | `ids::I_EXT` | — | без привязки | — |
| `i-folder` | 1582 | symbol | `ids::I_FOLDER` | — | без привязки | — |
| `i-fwd` | 1567 | symbol | `ids::I_FWD` | — | без привязки | — |
| `i-gear` | 1578 | symbol | `ids::I_GEAR` | — | без привязки | — |
| `i-grid` | 1583 | symbol | `ids::I_GRID` | — | без привязки | — |
| `i-list` | 1584 | symbol | `ids::I_LIST` | — | без привязки | — |
| `i-lock` | 1598 | symbol | `ids::I_LOCK` | — | без привязки | — |
| `i-menu` | 1592 | symbol | `ids::I_MENU` | — | без привязки | — |
| `i-mic` | 1586 | symbol | `ids::I_MIC` | — | без привязки | — |
| `i-moon` | 1581 | symbol | `ids::I_MOON` | — | без привязки | — |
| `i-panel` | 1593 | symbol | `ids::I_PANEL` | — | без привязки | — |
| `i-pause` | 1600 | symbol | `ids::I_PAUSE` | — | без привязки | — |
| `i-play` | 1599 | symbol | `ids::I_PLAY` | — | без привязки | — |
| `i-plus` | 1576 | symbol | `ids::I_PLUS` | — | без привязки | — |
| `i-printer` | 1602 | symbol | `ids::I_PRINTER` | — | без привязки | — |
| `i-reload` | 1569 | symbol | `ids::I_RELOAD` | — | без привязки | — |
| `i-search` | 1570 | symbol | `ids::I_SEARCH` | — | без привязки | — |
| `i-shield` | 1572 | symbol | `ids::I_SHIELD` | — | без привязки | — |
| `i-spark` | 1573 | symbol | `ids::I_SPARK` | — | без привязки | — |
| `i-star` | 1571 | symbol | `ids::I_STAR` | — | без привязки | — |
| `i-sun` | 1580 | symbol | `ids::I_SUN` | — | без привязки | — |
| `i-tabicon` | 1595 | symbol | `ids::I_TABICON` | — | без привязки | — |
| `i-translate` | 1601 | symbol | `ids::I_TRANSLATE` | — | без привязки | — |
| `i-trash` | 1587 | symbol | `ids::I_TRASH` | — | без привязки | — |
| `i-x` | 1577 | symbol | `ids::I_X` | — | без привязки | — |
| `inspHint` | 2394 | div | `ids::INSP_HINT` | 1 | текст | Подсказка инспектора |
| `inspLabel` | 2392 | div | `ids::INSP_LABEL` | 1 | текст | Заголовок инспектора |
| `inspNet` | 2396 | div | `ids::INSP_NET` | 1 | через `bind_net_rows` | Список сетевых запросов страницы в инспекторе |
| `inspNode` | 2393 | div | `ids::INSP_NODE` | 1 | текст | Узел, выбранный в инспекторе |
| `inspPanel` | 2384 | div | `ids::INSP_PANEL` | 2 | классы: `open` | Панель инспектора |
| `inspPos` | 2385 | span | `ids::INSP_POS` | 1 | текст | Заголовок панели инспектора |
| `inspRows` | 2395 | div | `ids::INSP_ROWS` | 1 | через `attach_child`, `remove_children_with_class` | Строки свойств выбранного элемента в инспекторе |
| `inspTabComputed` | 2389 | button | `ids::INSP_TAB_COMPUTED` | 1 | классы: `active` | Вкладка «Computed» инспектора |
| `inspTabElements` | 2387 | button | `ids::INSP_TAB_ELEMENTS` | 1 | классы: `active` | Вкладка «Elements» инспектора |
| `inspTabNetwork` | 2390 | button | `ids::INSP_TAB_NETWORK` | 1 | классы: `active` | Вкладка «Network» инспектора |
| `inspTabStyles` | 2388 | button | `ids::INSP_TAB_STYLES` | 1 | классы: `active` | Вкладка «Styles» инспектора |
| `lockBtn` | 1903 | button | `ids::LOCK_BTN` | — | без привязки | — |
| `loginBar` | 1620 | div | `ids::LOGIN_BAR` | 2 | классы: `fill`, `generate`, `open` | Панель предложения сохранить пароль |
| `loginGenBtn` | 1627 | button | `ids::LOGIN_GEN_BTN` | — | без привязки | — |
| `loginMeta` | 1623 | div | `ids::LOGIN_META` | 1 | текст | Пояснение на панели сохранения пароля |
| `loginNeverBtn` | 1629 | button | `ids::LOGIN_NEVER_BTN` | 1 | текст | Кнопка «Никогда для этого сайта» при сохранении пароля |
| `loginNextBtn` | 1628 | button | `ids::LOGIN_NEXT_BTN` | — | без привязки | — |
| `loginSaveBtn` | 1630 | button | `ids::LOGIN_SAVE_BTN` | 1 | текст | Кнопка «Сохранить» пароль |
| `loginTitle` | 1623 | div | `ids::LOGIN_TITLE` | 1 | текст | Заголовок панели сохранения пароля |
| `mainCol` | 1860 | div | `ids::MAIN_COL` | 1 | атрибуты: `style` | Колонка страницы справа от рейки: в скине «Призма» она несёт рамку цвета пространства вокруг страницы |
| `mediaBar` | 1635 | div | `ids::MEDIA_BAR` | 2 | классы: `open` | Панель воспроизведения медиа |
| `mediaHideBtn` | 1642 | button | `ids::MEDIA_HIDE_BTN` | — | без привязки | — |
| `mediaInstallBtn` | 1643 | button | `ids::MEDIA_INSTALL_BTN` | 1 | текст | Кнопка установки кодека для медиа (текст ставит браузер) |
| `mediaMeta` | 1638 | div | `ids::MEDIA_META` | 1 | текст | Пояснение на панели медиа |
| `mediaTitle` | 1638 | div | `ids::MEDIA_TITLE` | 1 | текст | Заголовок панели медиа |
| `networkPanel` | 2374 | div | `ids::NETWORK_PANEL` | 2 | классы: `open` | Панель сети инструментов разработчика |
| `noProxyBtn` | 1968 | button | `ids::NO_PROXY_BTN` | 1 | текст | Кнопка «Напрямую» — открыть сайт в обход прокси |
| `noProxyPresetBtn` | 1975 | button | `ids::NO_PROXY_PRESET_BTN` | — | без привязки | — |
| `noProxyPresetRow` | 1970 | div | `ids::NO_PROXY_PRESET_ROW` | 1 | классы: `show` | Строка «Пресеты «напрямую»» в настройках с кнопкой «Добавить»; видна, только когда прокси настроен |
| `noProxyRow` | 1963 | div | `ids::NO_PROXY_ROW` | 1 | классы: `show` | Строка настройки «напрямую» (без прокси) |
| `noteComment` | 2524 | div | `ids::NOTE_COMMENT` | 1 | текст | Поле комментария к заметке |
| `noteOverlay` | 2515 | div | `ids::NOTE_OVERLAY` | 2 | классы: `open` | Окно заметки о фрагменте страницы |
| `noteSel` | 2523 | blockquote | `ids::NOTE_SEL` | 1 | текст | Выделенный фрагмент страницы в заметке |
| `noteUrl` | 2522 | div | `ids::NOTE_URL` | 1 | текст | Адрес страницы в заметке |
| `omniDropdown` | 1915 | div | `ids::OMNI_DROPDOWN` | 1 | классы: `open`; через `attach_child`, `remove_children_with_class` | Выпадающий список подсказок адресной строки |
| `omniInput` | 1904 | input | `ids::OMNI_INPUT` | 4 | атрибуты: `placeholder`, `value` | Адресная строка: поиск или адрес |
| `omniWarn` | 1913 | div | `ids::OMNI_WARN` | 1 | классы: `show`; через `append_text`, `attach_child` | Предупреждение об омоглифах в адресе |
| `pageCtxMenu` | 2498 | div | `ids::PAGE_CTX_MENU` | 2 | классы: `open`; атрибуты: `style`; через `attach_child`, `remove_children_with_class` | Меню страницы по правой кнопке |
| `pageTitle` | 2093 | h1 | `ids::PAGE_TITLE` | — | без привязки | — |
| `pageUrl` | 2092 | div | `ids::PAGE_URL` | — | без привязки | — |
| `pbStageCss` | 2759 | i | `ids::PB_STAGE_CSS` | 1 | атрибуты: `data-tip` | Ячейка CSS в полном ряду этапов «ЛУЧа» |
| `pbStageHtml` | 2759 | i | `ids::PB_STAGE_HTML` | 1 | атрибуты: `data-tip` | Ячейка HTML в полном ряду этапов «ЛУЧа» |
| `pbStageJs` | 2759 | i | `ids::PB_STAGE_JS` | 1 | атрибуты: `data-tip` | Ячейка JS в полном ряду этапов «ЛУЧа» |
| `pbStageLayout` | 2759 | i | `ids::PB_STAGE_LAYOUT` | 1 | атрибуты: `data-tip` | Ячейка LAYOUT в полном ряду этапов «ЛУЧа» |
| `pbStageNet` | 2759 | i | `ids::PB_STAGE_NET` | 1 | атрибуты: `data-tip` | Ячейка СЕТЬ в полном ряду этапов «ЛУЧа» |
| `pbStagePaint` | 2759 | i | `ids::PB_STAGE_PAINT` | 1 | атрибуты: `data-tip` | Ячейка PAINT в полном ряду этапов «ЛУЧа» |
| `permDesc` | 2301 | div | `ids::PERM_DESC` | 1 | текст | Пояснение в разделе разрешений сайтов |
| `permDomain` | 2002 | span | `ids::PERM_DOMAIN` | 1 | текст | Адрес сайта в поповере разрешений |
| `permList` | 2302 | div | `ids::PERM_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список разрешений сайта |
| `permPopover` | 1943 | div | `ids::PERM_POPOVER` | 2 | классы: `open`; детям — текст, классы: `show` | Поповер разрешений сайта |
| `piCssMs` | 2766 | span | `ids::PI_CSS_MS` | 1 | текст | Время этапа CSS в инспекторе конвейера «ЛУЧа» |
| `piHtmlMs` | 2765 | span | `ids::PI_HTML_MS` | 1 | текст | Время этапа HTML в инспекторе конвейера «ЛУЧа» |
| `piJsMs` | 2769 | span | `ids::PI_JS_MS` | 1 | текст | Время этапа JS в инспекторе конвейера «ЛУЧа» |
| `piLayoutMs` | 2767 | span | `ids::PI_LAYOUT_MS` | 1 | текст | Время этапа LAYOUT в инспекторе конвейера «ЛУЧа» |
| `piNetMs` | 2764 | span | `ids::PI_NET_MS` | 1 | текст | Время этапа СЕТЬ в инспекторе конвейера «ЛУЧа» |
| `piPaintMs` | 2768 | span | `ids::PI_PAINT_MS` | 1 | текст | Время этапа PAINT в инспекторе конвейера «ЛУЧа» |
| `pipCard` | 2501 | div | `ids::PIP_CARD` | 2 | классы: `open`, `playing`; атрибуты: `style` | Карточка «картинка-в-картинке» |
| `pipClose` | 2505 | button | `ids::PIP_CLOSE` | — | без привязки | — |
| `pipHeader` | 2503 | div | `ids::PIP_HEADER` | — | без привязки | — |
| `pipPlay` | 2507 | button | `ids::PIP_PLAY` | — | без привязки | — |
| `pipPoster` | 2502 | img | `ids::PIP_POSTER` | 1 | классы: `empty`; атрибуты: `src` | Кадр видео в «картинке-в-картинке» |
| `pipTitle` | 2504 | div | `ids::PIP_TITLE` | 1 | текст | Заголовок «картинки-в-картинке» |
| `popupBtn` | 1908 | button | `ids::POPUP_BTN` | 1 | классы: `show` | Кнопка «Всплывающее окно заблокировано» |
| `popupLabel` | 1908 | span | `ids::POPUP_LABEL` | 1 | текст | Число заблокированных всплывающих окон |
| `printBgCheck` | 2636 | input | `ids::PRINT_BG_CHECK` | 1 | атрибуты: `checked` | Флажок «Фон и графика» в диалоге печати |
| `printOrientationSelect` | 2634 | select | `ids::PRINT_ORIENTATION_SELECT` | 1 | детям — атрибуты: `selected` | Выбор ориентации в диалоге печати |
| `printOverlay` | 2615 | div | `ids::PRINT_OVERLAY` | 3 | классы: `open` | Диалог печати |
| `prismAcct` | 2775 | button | `ids::PRISM_ACCT` | 1 | атрибуты: `data-tab-id` | Чип аккаунта активной вкладки в крошках верхней линии (скин «призма») |
| `prismAcctDot` | 2775 | span | `ids::PRISM_ACCT_DOT` | 1 | атрибуты: `style` | Точка цвета аккаунта в чипе крошек |
| `prismAcctName` | 2775 | span | `ids::PRISM_ACCT_NAME` | 1 | текст | Имя аккаунта в чипе крошек |
| `prismBeam` | 2759 | div | `ids::PRISM_BEAM` | 1 | классы: `full`; атрибуты: `data-blocked`, `data-loading` | Индикатор «ЛУЧ»: полоса загрузки, время последней загрузки, точка блокировок (скин «призма») |
| `prismBeamBar` | 2759 | span | `ids::PRISM_BEAM_BAR` | 1 | атрибуты: `style` | Полоса «ЛУЧа» — ход загрузки страницы |
| `prismBeamBlk` | 2759 | span | `ids::PRISM_BEAM_BLK` | — | без привязки | — |
| `prismBeamMs` | 2759 | i | `ids::PRISM_BEAM_MS` | 1 | текст | Метка «ЛУЧа» — суммарное время последней загрузки |
| `prismBeamStages` | 2759 | span | `ids::PRISM_BEAM_STAGES` | — | без привязки | — |
| `prismBrand` | 2758 | div | `ids::PRISM_BRAND` | — | без привязки | — |
| `prismCrumbTab` | 2777 | span | `ids::PRISM_CRUMB_TAB` | 1 | текст | Крошка активной вкладки в верхней линии «Призмы» |
| `prismCrumbWs` | 2773 | span | `ids::PRISM_CRUMB_WS` | 1 | текст; атрибуты: `data-ws-id` | Крошка пространства в верхней линии «Призмы»; клик переключает пространство |
| `prismCrumbs` | 2772 | div | `ids::PRISM_CRUMBS` | — | без привязки | — |
| `prismDialBtn` | 2786 | button | `ids::PRISM_DIAL_BTN` | — | без привязки | — |
| `prismInspNow` | 2763 | button | `ids::PRISM_INSP_NOW` | 1 | текст | Строка «сейчас: этап» в инспекторе конвейера; клик закрывает инспектор |
| `prismInspector` | 2762 | div | `ids::PRISM_INSPECTOR` | 1 | классы: `show` | Инспектор конвейера «Призмы»: шесть этапов загрузки с крейтом и временем |
| `prismKnowBtn` | 2783 | button | `ids::PRISM_KNOW_BTN` | — | без привязки | — |
| `prismLens` | 2795 | div | `ids::PRISM_LENS` | 2 | классы: `show` | Панель инструментов страницы «Призмы»: видна только на http(s), кнопки demo |
| `prismLogo` | 2757 | div | `ids::PRISM_LOGO` | — | без привязки | — |
| `prismProfileBtn` | 2784 | button | `ids::PRISM_PROFILE_BTN` | — | без привязки | — |
| `prismRailFoot` | 2789 | div | `ids::PRISM_RAIL_FOOT` | — | без привязки | — |
| `prismRight` | 2780 | div | `ids::PRISM_RIGHT` | — | без привязки | — |
| `prismShieldBtn` | 2782 | button | `ids::PRISM_SHIELD_BTN` | — | без привязки | — |
| `prismSpectro` | 2781 | div | `ids::PRISM_SPECTRO` | 1 | через `reconcile_row_list` | Спектрометр сети «Призмы»: столбики последних запросов, красный — заблокирован щитами; клик открывает журнал сети |
| `prismStatNet` | 2800 | span | `ids::PRISM_STAT_NET` | 1 | текст | Строка статуса «Призмы»: запросы и блокировки из модели, остальное — demo |
| `prismStatPhase` | 2801 | span | `ids::PRISM_STAT_PHASE` | 1 | текст | Строка статуса «Призмы»: этап конвейера загрузки прямо сейчас |
| `prismStatShields` | 2804 | span | `ids::PRISM_STAT_SHIELDS` | 1 | текст | Строка статуса «Призмы»: ЩИТЫ ВКЛ/ВЫКЛ по site_shields_on |
| `prismStatSkin` | 2807 | span | `ids::PRISM_STAT_SKIN` | — | без привязки | — |
| `prismStatTabs` | 2791 | span | `ids::PRISM_STAT_TABS` | 1 | текст | Счётчик подвала рейки «Призмы»: сколько вкладок открыто |
| `prismStatVim` | 2806 | span | `ids::PRISM_STAT_VIM` | 1 | текст | Строка статуса «Призмы»: живой режим ввода — Normal, Insert или Выкл |
| `prismStatus` | 2799 | div | `ids::PRISM_STATUS` | — | без привязки | — |
| `prismZenBtn` | 2785 | button | `ids::PRISM_ZEN_BTN` | — | без привязки | — |
| `privacyPanel` | 2448 | div | `ids::PRIVACY_PANEL` | 2 | классы: `open` | Панель приватности |
| `profileFrame` | 1696 | div | `ids::PROFILE_FRAME` | 3 | — | Рамка окна, окрашенная по профилю |
| `profileMenu` | 1711 | div | `ids::PROFILE_MENU` | 2 | классы: `open`; через `find_descendants_by_class` | Меню профилей |
| `profileMenuH` | 1867 | div | `ids::PROFILE_MENU_H` | 1 | классы: `open`; через `find_descendants_by_class` | Меню профилей при горизонтальной раскладке |
| `profileName` | 1708 | div | `ids::PROFILE_NAME` | — | без привязки | — |
| `profileNameH` | 1866 | span | `ids::PROFILE_NAME_H` | — | без привязки | — |
| `profileSub` | 1709 | div | `ids::PROFILE_SUB` | — | без привязки | — |
| `pvAllowed` | 2450 | span | `ids::PV_ALLOWED` | 1 | текст | Число разрешённых запросов в панели приватности |
| `pvBlocked` | 2450 | span | `ids::PV_BLOCKED` | 1 | текст | Число заблокированных запросов в панели приватности |
| `pvList` | 2451 | div | `ids::PV_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список запросов в панели приватности |
| `pvPosition` | 2450 | span | `ids::PV_POSITION` | 1 | текст | Указатель прокрутки списка запросов в панели приватности: «показано/всего»; пуст, когда список помещается целиком |
| `pwDesc` | 2288 | div | `ids::PW_DESC` | 1 | текст | Пояснение в разделе сохранённых паролей |
| `pwList` | 2289 | div | `ids::PW_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых паролей |
| `readLaterPanel` | 2455 | div | `ids::READ_LATER_PANEL` | 2 | классы: `open` | Панель «Читать позже» |
| `rightSidebar` | 2655 | div | `ids::RIGHT_SIDEBAR` | 1 | классы: `open`; через `find_descendant_by_class` | Правая боковая панель |
| `rlList` | 2457 | div | `ids::RL_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список страниц «Читать позже» |
| `rlTitle` | 2456 | span | `ids::RL_TITLE` | 1 | текст | Заголовок панели «Читать позже» |
| `rsBodyAi` | 2665 | div | `ids::RS_BODY_AI` | 1 | атрибуты: `style` | Область переписки с ИИ в правой панели |
| `rsBodyWeb` | 2670 | div | `ids::RS_BODY_WEB` | 1 | атрибуты: `style` | Область веб-результатов в правой панели (по умолчанию скрыта) |
| `rsTitle` | 2658 | div | `ids::RS_TITLE` | 1 | текст | Заголовок правой панели |
| `sbSectionLabel` | 1772 | div | `ids::SB_SECTION_LABEL` | — | без привязки | — |
| `sbTabs` | 1771 | div | `ids::SB_TABS` | 3 | через `rebuild_tab_list` | Список вкладок в сайдбаре |
| `scList` | 2575 | div | `ids::SC_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сочетаний клавиш |
| `securityBackBtn` | 1691 | button | `ids::SECURITY_BACK_BTN` | — | без привязки | — |
| `securityBox` | 1681 | div | `ids::SECURITY_BOX` | 2 | классы: `has-other`, `has-time`, `no-proceed`, `open` | Окно предупреждения безопасности сайта |
| `securityDetail` | 1684 | div | `ids::SECURITY_DETAIL` | 1 | текст | Подробности предупреждения безопасности |
| `securityMessage` | 1684 | div | `ids::SECURITY_MESSAGE` | 1 | текст | Сообщение предупреждения безопасности |
| `securityOtherAnyBtn` | 1689 | button | `ids::SECURITY_OTHER_ANY_BTN` | — | без привязки | — |
| `securityOtherBtn` | 1688 | button | `ids::SECURITY_OTHER_BTN` | — | без привязки | — |
| `securityProceedBtn` | 1687 | button | `ids::SECURITY_PROCEED_BTN` | 1 | текст | Кнопка перехода на сайт вопреки предупреждению |
| `securityTimeBtn` | 1690 | button | `ids::SECURITY_TIME_BTN` | — | без привязки | — |
| `securityTitle` | 1684 | div | `ids::SECURITY_TITLE` | 1 | текст | Заголовок предупреждения безопасности |
| `setLayoutLabel` | 2268 | span | `ids::SET_LAYOUT_LABEL` | 1 | текст | Надпись текущей раскладки вкладок: «Вертикальные» или «Горизонтальные» |
| `shieldBtn` | 1910 | button | `ids::SHIELD_BTN` | — | без привязки | — |
| `shieldSiteRow` | 1949 | div | `ids::SHIELD_SITE_ROW` | — | без привязки | — |
| `shieldSiteState` | 1952 | div | `ids::SHIELD_SITE_STATE` | 1 | текст | Состояние щитов для сайта |
| `shieldSiteToggle` | 1954 | div | `ids::SHIELD_SITE_TOGGLE` | 1 | классы: `on` | Переключатель щитов для текущего сайта |
| `shieldStats` | 1944 | div | `ids::SHIELD_STATS` | — | без привязки | — |
| `shieldTabOnceBtn` | 1961 | button | `ids::SHIELD_TAB_ONCE_BTN` | 1 | текст | Кнопка «Отключить» щиты на один раз для вкладки |
| `shieldTabOnceRow` | 1956 | div | `ids::SHIELD_TAB_ONCE_ROW` | 1 | классы: `show` | Строка «щиты на один раз» в настройках |
| `shortcutsOverlay` | 2567 | div | `ids::SHORTCUTS_OVERLAY` | 3 | классы: `open` | Окно со списком сочетаний клавиш |
| `sidebar` | 1704 | aside | `ids::SIDEBAR` | 1 | классы: `collapsed` | Сайдбар с вкладками |
| `siteDataBtn` | 2305 | button | `ids::SITE_DATA_BTN` | 1 | атрибуты: `data-site` | Кнопка удаления данных сайта |
| `siteDataDesc` | 2304 | div | `ids::SITE_DATA_DESC` | — | без привязки | — |
| `siteDataSite` | 2305 | div | `ids::SITE_DATA_SITE` | 1 | текст | Адрес сайта в списке данных сайтов |
| `siteLogo` | 2087 | div | `ids::SITE_LOGO` | — | без привязки | — |
| `spellDesc` | 2310 | div | `ids::SPELL_DESC` | 1 | текст | Пояснение в разделе орфографии |
| `spellLangList` | 2314 | div | `ids::SPELL_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков проверки орфографии |
| `spellToggle` | 2311 | div | `ids::SPELL_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять орфографию» |
| `statAds` | 1946 | span | `ids::STAT_ADS` | — | без привязки | — |
| `statFp` | 1947 | span | `ids::STAT_FP` | — | без привязки | — |
| `statTrackers` | 1945 | span | `ids::STAT_TRACKERS` | 1 | текст | Счётчик заблокированных трекеров |
| `tabCtxClose` | 2480 | button | `ids::TAB_CTX_CLOSE` | — | без привязки | — |
| `tabCtxCloseOthers` | 2488 | button | `ids::TAB_CTX_CLOSE_OTHERS` | — | без привязки | — |
| `tabCtxCloseRight` | 2489 | button | `ids::TAB_CTX_CLOSE_RIGHT` | — | без привязки | — |
| `tabCtxDuplicate` | 2479 | button | `ids::TAB_CTX_DUPLICATE` | — | без привязки | — |
| `tabCtxMenu` | 2478 | div | `ids::TAB_CTX_MENU` | 2 | классы: `open`; атрибуты: `style` | Меню вкладки по правой кнопке |
| `tabCtxMoveWs` | 2483 | button | `ids::TAB_CTX_MOVE_WS` | — | без привязки | — |
| `tabCtxNewGroup` | 2484 | button | `ids::TAB_CTX_NEW_GROUP` | — | без привязки | — |
| `tabCtxNewWindow` | 2482 | button | `ids::TAB_CTX_NEW_WINDOW` | — | без привязки | — |
| `tabCtxOther` | 2491 | button | `ids::TAB_CTX_OTHER` | — | без привязки | — |
| `tabCtxOtherCalls` | 2494 | button | `ids::TAB_CTX_OTHER_CALLS` | — | без привязки | — |
| `tabCtxOtherCrypto` | 2492 | button | `ids::TAB_CTX_OTHER_CRYPTO` | — | без привязки | — |
| `tabCtxOtherDrm` | 2493 | button | `ids::TAB_CTX_OTHER_DRM` | — | без привязки | — |
| `tabCtxPin` | 2481 | button | `ids::TAB_CTX_PIN` | 1 | текст | Пункт «Закрепить» в меню вкладки |
| `tabCtxRenameGroup` | 2487 | button | `ids::TAB_CTX_RENAME_GROUP` | — | без привязки | — |
| `tabCtxReopen` | 2490 | button | `ids::TAB_CTX_REOPEN` | — | без привязки | — |
| `tabCtxToggleGroup` | 2485 | button | `ids::TAB_CTX_TOGGLE_GROUP` | 1 | текст | Пункт «Свернуть или развернуть группу» в меню вкладки |
| `tabCtxUngroup` | 2486 | button | `ids::TAB_CTX_UNGROUP` | — | без привязки | — |
| `translateLangList` | 2323 | div | `ids::TRANSLATE_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков перевода |
| `translateModel` | 2320 | div | `ids::TRANSLATE_MODEL` | 1 | текст | Поле модели перевода |
| `updAutoToggle` | 2203 | div | `ids::UPD_AUTO_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять обновления автоматически» |
| `updCheckStatus` | 2204 | div | `ids::UPD_CHECK_STATUS` | 1 | текст | Строка версии и проверки обновлений |
| `updDownloadBtn` | 1614 | button | `ids::UPD_DOWNLOAD_BTN` | 1 | классы: `hidden` | Кнопка «Скачать» обновление |
| `updMeta` | 1610 | div | `ids::UPD_META` | 1 | текст | Пояснение на панели обновления |
| `updRestartBtn` | 1615 | button | `ids::UPD_RESTART_BTN` | 1 | классы: `hidden` | Кнопка «Перезапустить и обновить» |
| `updTitle` | 1610 | div | `ids::UPD_TITLE` | 1 | текст | Заголовок панели обновления |
| `updateBar` | 1607 | div | `ids::UPDATE_BAR` | 3 | классы: `open` | Панель обновления браузера |
| `view-bookmarks` | 2149 | div | `ids::VIEW_BOOKMARKS` | 2 | классы: `active` | Вид «Закладки» |
| `view-history` | 2120 | div | `ids::VIEW_HISTORY` | 2 | классы: `active` | Вид «История» |
| `view-newtab` | 2066 | div | `ids::VIEW_NEWTAB` | — | без привязки | — |
| `view-page` | 2084 | div | `ids::VIEW_PAGE` | 1 | классы: `active` | Вид «Страница» |
| `view-settings` | 2178 | div | `ids::VIEW_SETTINGS` | 2 | классы: `active` | Вид «Настройки» |
| `vimToggle` | 2272 | div | `ids::VIM_TOGGLE` | 1 | классы: `on` | Тумблер «Режим ввода Vim» в разделе Appearance настроек |
| `workspaceBar` | 2442 | div | `ids::WORKSPACE_BAR` | 2 | классы: `open` | Панель пространств |
| `wsbChips` | 2443 | div | `ids::WSB_CHIPS` | 1 | через `reconcile_row_list` | Строка пространств (чипы) |
| `zenBtn` | 2056 | button | `ids::ZEN_BTN` | — | без привязки | — |
| `zoomBtn` | 1907 | button | `ids::ZOOM_BTN` | 1 | классы: `show` | Кнопка масштаба страницы; клик сбрасывает масштаб |
| `zoomLabel` | 1907 | span | `ids::ZOOM_LABEL` | 1 | текст | Надпись масштаба страницы |

### G. Модель (`crates/chrome/src`)

`bind_model` отражает эти структуры в DOM до каждой раскладки хрома.

**`ChromeIdError`** (struct, `lib.rs:46`)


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
| `workspaces` | `Vec<ChromeWorkspaceModel>` | Workspaces shown in the sidebar switcher. |
| `workspace_bar_open` | `bool` | `true` shows `#workspaceBar` (UX-CHROME-PANELS) — mirrors `WorkspacePanel::visible`. |
| `nav_beam` | `ChromeNavBeam` | «ЛУЧ» (PRISM-7): the prism skin's compressed load spectrum — mirrors |
| `active_account` | `ChromeActiveAccount` | Account chip next to the address in the prism top line (PRISM-7). |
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
| `permissions` | `[ChromePermState; 5]` | Grant state for the five permission rows, in asset order (`Камера`, |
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
| `settings` | `ChromeSettingsModel` | `#view-settings` snapshot (CC-10b). |
| `right_sidebar` | `ChromeRightSidebarModel` | `#rightSidebar` snapshot (CC-10b). |
| `update` | `ChromeUpdateModel` | `#updateBar` + settings "Обновления" snapshot (UPD-9). |
| `login_offer` | `ChromeLoginOfferModel` | `#loginBar` «сохранить пароль?» (UX-PASSWORDS). |
| `media_bar` | `ChromeMediaBarModel` | `#mediaBar` «для видео нужен компонент ОС» (COMPAT-MEDIA-OSDEC-WIN-BAR). |
| `hang_bar` | `ChromeHangBarModel` | `#hangBar` «страница не отвечает» (COMPAT-HANG). |
| `dialog` | `ChromeDialogModel` | `#dialogBox` — диалоги страницы (UX-DIALOGS), auth-credentials |
| `security` | `ChromeSecurityModel` | `#securityBox` — ошибка сертификата / вредоносный сайт (UX-SECURITY-UI). |

**`ChromeContentView`** (enum, `model.rs:245`)


| Элемент | Данные | Описание |
|---|---|---|
| `Page` | — | The active tab's page — `#view-page`. |
| `History` | — | `#view-history`. |
| `Bookmarks` | — | `#view-bookmarks`. |
| `Settings` | — | `#view-settings`. |

**`ChromeHistoryModel`** (struct, `model.rs:259`)


| Элемент | Тип | Описание |
|---|---|---|
| `banner` | `bool` | `true` shows `#histBanner` (mirrors the legacy DS-16 "Anonymous, |
| `rows` | `Vec<ChromeHistoryRow>` | Day-group headers and entry rows, in display order — mirrors |

**`ChromeHistoryRow`** (enum, `model.rs:272`)


| Элемент | Данные | Описание |
|---|---|---|
| `Group` | `String)` | A `.hist-day` date-group label (e.g. `"Сегодня"`). |
| `Entry` | `{` | A `.hist-item` entry. Since BUG-422 |

**`ChromeBookmarksModel`** (struct, `model.rs:293`)


| Элемент | Тип | Описание |
|---|---|---|
| `folders` | `Vec<ChromeBookmarkFolderModel>` | `.bm-tree` folder rows, in display order — `"Все закладки"` (the |
| `title` | `String` | `.bm-toolbar .title` — the active folder's display name. |
| `cards` | `Vec<ChromeBookmarkCardModel>` | `.bm-grid` cards, in `BookmarkPanel::visible_entries()` order. |

**`ChromeBookmarkFolderModel`** (struct, `model.rs:308`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Folder label (`"Все закладки"` for the root/no-filter entry). |
| `active` | `bool` | `true` for the currently selected filter — adds `.active`. |
| `filter` | `Option<String>` | The `BookmarkPanel::selected_folder` value this row sets when clicked |

**`ChromeBookmarkCardModel`** (struct, `model.rs:325`)


| Элемент | Тип | Описание |
|---|---|---|
| `fav_letter` | `String` | `.bm-fav` single-letter fallback (first letter of `title`/`url`). |
| `title` | `String` | `.bm-title`. |
| `url` | `String` | `.bm-url`. |

**`ChromeSettingsModel`** (struct, `model.rs:351`)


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

**`ChromeRightSidebarModel`** (struct, `model.rs:403`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows `#rightSidebar` — mirrors `AiPanel::visible \|\| |
| `tab` | `ChromeSidebarTab` | Which tab is active. |

**`ChromeSidebarTab`** (enum, `model.rs:413`)


| Элемент | Данные | Описание |
|---|---|---|
| `Ai` | — | AI assistant chat — `#rsBodyAi`. |
| `Web` | — | Embedded web widget — `#rsBodyWeb`. Its content is a real secondary |

**`ChromeDropdownModel`** (struct, `model.rs:426`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the dropdown — mirrors the legacy gate |
| `suggestions` | `Vec<ChromeSuggestionModel>` | Suggestion rows, in display order. |

**`ChromeSuggestionModel`** (struct, `model.rs:442`)


| Элемент | Тип | Описание |
|---|---|---|
| `idx` | `usize` | Round-trips through `data-sugg-idx` so a click on the rebuilt row can |
| `label` | `String` | Main text (`.dd-title`). |
| `sub_label` | `String` | Secondary text (`.dd-sub`). |
| `color` | `String` | `#RRGGBB` accent for the `.dd-icon` swatch background. |
| `tag` | `String` | Suggestion-kind label shown right-aligned in the row (`.dd-tag`, |

**`ChromeFindModel`** (struct, `model.rs:461`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the bar — mirrors `FindState::is_open()`. |
| `value` | `String` | Written into `#findInput`'s `value` attribute. |
| `count_label` | `String` | Written into `#findCount`'s text (e.g. `"2/5"` or `"0/0"`). |
| `error` | `bool` | `true` when `count_label` is `"ERR"` (invalid regex pattern) — toggles |
| `layout_fix` | `String` | UX-LAYOUT-FIX: запрос, найденный после перевода раскладки (`привет`); |

**`ChromeDownloadModel`** (struct, `model.rs:484`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `u32` | Round-trips through `data-dl-id` (`DownloadId`, opaque here). |
| `ext_label` | `String` | Uppercase extension badge text (`.dl-icon`), e.g. `"PDF"`. |
| `name` | `String` | File name (`.dl-name`). |
| `meta` | `String` | Size/status line (`.dl-meta`), e.g. `"2.1 MB — идёт загрузка…"`. |
| `progress_fraction` | `Option<f32>` | `Some(fraction)` shows a `.dl-progress-track`/`.dl-progress-fill` bar |
| `actions` | `Vec<ChromeDownloadAction>` | Buttons under the card (`.dl-actions`): Open + Reveal for finished |

**`ChromeDownloadAction`** (enum, `model.rs:504`)


| Элемент | Данные | Описание |
|---|---|---|
| `Open` | — | Open the file (`data-dl="open"`). |
| `Reveal` | — | Reveal the file in the OS file manager (`data-dl="reveal"`). |
| `Cancel` | — | Cancel the transfer (`data-dl="cancel"`). |

**`ChromeArchiveEntryModel`** (struct, `model.rs:545`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `usize` | Round-trips through `data-archive-id` (`ArchivedTab::id`, opaque |
| `fav_letter` | `String` | `.arc-fav` single-letter fallback (first letter of `title`), mirroring |
| `title` | `String` | `.arc-title`. |
| `url` | `String` | `.arc-url`. |
| `container_color` | `Option<String>` | `#RRGGBB` accent for the `.arc-stripe` left-edge strip — the caller |

**`ChromePaletteModel`** (struct, `model.rs:566`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CommandPalette::visible`. |
| `query` | `String` | Written into `#cpInput`'s `value` attribute. |
| `results` | `Vec<ChromePaletteResultModel>` | Result rows, in ranked order (already capped to the same |

**`ChromePaletteResultModel`** (struct, `model.rs:585`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Main text (`.dd-title`) — command name or bookmark/history title. |
| `sub_label` | `String` | Secondary text (`.dd-sub`) — keyboard shortcut for commands, URL for |
| `selected` | `bool` | `true` for the keyboard-highlighted row — since the design has no |
| `index` | `usize` | Index into the palette's *filtered* list (scroll offset included) — |

**`ChromeCertModel`** (struct, `model.rs:614`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CertPanel::visible`. |
| `title` | `String` | `<h3>` title text, e.g. `"Сертификат — example.com"`. |
| `rows` | `[String; 6]` | The 6 `.cert-row` values, in the design's fixed document order: |
| `fingerprint` | `String` | `.cert-fp` text. |

**`ChromeShortcutRowModel`** (struct, `model.rs:628`)


| Элемент | Тип | Описание |
|---|---|---|
| `index` | `usize` | Index into `ShortcutsPanel::rows` — written to `data-sc-index` so a |
| `label` | `String` | Action label, e.g. `"Перезагрузить"`. |
| `binding` | `String` | Binding badge, e.g. `"Ctrl+R"`, or the rebind prompt. |
| `rebinding` | `bool` | `true` while this row awaits a new keypress. |

**`ChromeShortcutsModel`** (struct, `model.rs:645`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `ShortcutsPanel::visible`. |
| `rows` | `Vec<ChromeShortcutRowModel>` | Rows rendered into `#scList`. |

**`ChromeConsoleLineModel`** (struct, `model.rs:654`)


| Элемент | Тип | Описание |
|---|---|---|
| `level` | `u8` | `0` log, `1` warn, `2` error — same encoding as the JS runtime's |
| `text` | `String` | Message text. |

**`ChromeConsoleModel`** (struct, `model.rs:667`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ConsolePanel::visible`. |
| `total` | `usize` | Number of stored messages (shown in the tab title). |
| `lines` | `Vec<ChromeConsoleLineModel>` | Lines rendered into `#dt-console`, oldest first. |

**`ChromeNetworkRowModel`** (struct, `model.rs:678`)


| Элемент | Тип | Описание |
|---|---|---|
| `method` | `String` | HTTP method. |
| `status` | `String` | Status text: numeric code, `blocked`, failure stage or `…`. |
| `status_class` | `u8` | `2`/`3`/`4` pick the `.status-badge` colour (2xx / 3xx / 4xx-5xx, |
| `time` | `String` | Timing text (`123 ms`, `…`, `—`). |
| `url` | `String` | Request URL (the chrome clips it with CSS). |
| `blocked` | `bool` | Request was blocked by the shields. |
| `failed` | `bool` | Request failed at the network level. |

**`ChromeNetworkModel`** (struct, `model.rs:701`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `NetworkPanel::visible`. |
| `total` | `usize` | Number of recorded requests (shown in the tab title). |
| `rows` | `Vec<ChromeNetworkRowModel>` | Rows rendered into `#dt-network`. |
| `spectro` | `Vec<ChromeSpectroBar>` | PRISM-12: bars of the prism skin's network spectrometer. |

**`ChromeSpectroBar`** (struct, `model.rs:715`)


| Элемент | Тип | Описание |
|---|---|---|
| `blocked` | `bool` | The content filter blocked the request (bar is red). |
| `height_px` | `u8` | Bar height in CSS px (`SPECTRO_MIN_PX`..=`SPECTRO_MAX_PX`), taller = |

**`ChromeFocusModel`** (struct, `model.rs:726`)


| Элемент | Тип | Описание |
|---|---|---|
| `active` | `bool` | `true` shows the pill — focus mode is engaged. |
| `running` | `bool` | `true` while the countdown runs (pause icon); `false` shows play. |
| `finished` | `bool` | Session complete: shows the `#focusDone` banner. |
| `label` | `String` | Remaining time as `MM:SS`. |

**`ChromePipModel`** (struct, `model.rs:739`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the card. |
| `x` | `f32` | Left edge in window CSS px. |
| `y` | `f32` | Top edge in window CSS px. |
| `playing` | `bool` | Nominally playing — the centre button shows pause bars, else a triangle. |
| `title` | `String` | Title-bar text; empty falls back to «Picture-in-Picture». |
| `poster` | `String` | Poster image URL; empty leaves the grey frame. |

**`ChromeTabCtxModel`** (struct, `model.rs:756`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `pinned` | `bool` | Target tab is pinned — the row reads «Открепить». |
| `collapsed` | `bool` | Target tab's group is collapsed — the row reads «Развернуть группу». |

**`ChromeFixPanelModel`** (struct, `model.rs:773`)


| Элемент | Тип | Описание |
|---|---|---|
| `steps_enabled` | `bool` | The page is an http(s) one, so the steps apply; `false` hides the ladder. |
| `confirm_reset` | `bool` | Show the «you will be signed out» confirmation instead of the ladder. |
| `asking` | `Option<String>` | The question text («Заработало?» with the step name) while one is pending. |
| `tried` | `[bool; 3]` | Steps already tried on this site, in ladder order: no cache, reset, |
| `note` | `String` | Line under the section: a step's result or why there are no steps. |

**`ChromePageCtxModel`** (struct, `model.rs:789`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `suggestions` | `Vec<String>` | Suggestion / saved-value rows, in order. |
| `spell_footer` | `bool` | Append the «Добавить в словарь» / «Пропустить» rows (spell menu only). |
| `extra_rows` | `Vec<(String, String)>` | Rows `(data-page-ctx value, label)` appended after the suggestions |

**`ChromeNoteModel`** (struct, `model.rs:807`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the modal. |
| `url` | `String` | Source URL the note was taken on. |
| `selection` | `String` | Highlighted text from the source page. |
| `comment` | `String` | User comment; empty hides the row. |

**`ChromePrivacyRowModel`** (struct, `model.rs:820`)


| Элемент | Тип | Описание |
|---|---|---|
| `host` | `String` | Tracker domain (primary line). |
| `sub` | `String` | Secondary line: matched filter or HTTP status. |
| `state` | `String` | `blocked` / `allowed` / `pending` — picks the dot and text colour. |

**`ChromePrivacyModel`** (struct, `model.rs:834`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `PrivacyPanel::visible`. |
| `blocked` | `usize` | Blocked requests in the snapshot. |
| `allowed` | `usize` | Allowed (sent) requests in the snapshot. |
| `position` | `String` | `shown/total` scroll indicator; empty when the list fits. |
| `rows` | `Vec<ChromePrivacyRowModel>` | Rows rendered into `#pvList`. |

**`ChromeReadLaterRowModel`** (struct, `model.rs:849`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Store id; round-trips through `data-read-later-id` on both buttons. |
| `title` | `String` | Page title. |
| `meta` | `String` | `host  ·  date` line. |
| `status` | `String` | Badge text (`Unread` / `Read` / `Archived`). |
| `read` | `bool` | `true` paints the green read badge instead of the blue unread one. |

**`ChromeReadLaterModel`** (struct, `model.rs:866`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ReadLaterPanel::visible`. |
| `total` | `usize` | Number of saved pages (shown in the header). |
| `rows` | `Vec<ChromeReadLaterRowModel>` | Rows rendered into `#rlList`. |

**`ChromeInspectorRowModel`** (struct, `model.rs:877`)


| Элемент | Тип | Описание |
|---|---|---|
| `kind` | `u8` | `0` property row (`key: value`), `1` rule selector header, `2` separator |
| `key` | `String` | Property name or selector text. |
| `value` | `String` | Property value (empty for selector and separator lines). |

**`ChromeInspectorModel`** (struct, `model.rs:893`)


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

**`ChromeAccessModel`** (struct, `model.rs:914`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `A11yPanel::visible`. |
| `font_value` | `String` | `data-value` of the active `#acFontPills` pill (`"1"`, `"1.25"`, …). |
| `reduced_motion` | `bool` | `#acMotionToggle` state (prefers-reduced-motion). |
| `forced_colors` | `bool` | `#acColorsToggle` state (forced colors). |
| `cursor_value` | `String` | `data-value` of the active `#acCursorPills` pill (`normal`/`large`/`extra`). |

**`ChromePrintModel`** (struct, `model.rs:943`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `PrintPanel::visible`. |
| `landscape` | `bool` | `true` selects "Альбомная" (landscape) — mirrors |
| `backgrounds` | `bool` | `true` checks "Фон и графика" — mirrors `PrintPanel::print_backgrounds`. |

**`ChromePermState`** (enum, `model.rs:957`)


| Элемент | Данные | Описание |
|---|---|---|
| `Allow` | — | Adds `.selected-allow` to the row's `.perm-btn.allow` button. |
| `Deny` | — | Adds `.selected-deny` to the row's `.perm-btn.deny` button. |
| `Ask` | — | Neither button is marked selected. |

**`OmniboxModel`** (struct, `model.rs:975`)


| Элемент | Тип | Описание |
|---|---|---|
| `value` | `String` | Text written into `#omniInput`'s `value` attribute: the current |
| `warning` | `Option<String>` | `Some(message)` shows `#omniWarn` (adds `.show`) with this spoof-guard |
| `zoom_percent` | `Option<u32>` | `Some(percent)` shows the `#zoomBtn` page-zoom indicator with this |
| `popups_blocked` | `u32` | `n > 0` shows the `#popupBtn` blocked-popup indicator with this count |
| `help_chip` | `Option<String>` | `Some(text)` shows the `#helpChip` next to the address bar with this question |

**`ChromeTabModel`** (struct, `model.rs:999`)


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

**`ChromeTabTree`** (struct, `model.rs:1042`)


| Элемент | Тип | Описание |
|---|---|---|
| `depth` | `usize` | Nesting depth: 0 for a root tab, one more per opener above it. |
| `expanded` | `Option<bool>` | `Some(expanded)` for a tab with children — renders the `.tab-arrow` |

**`ChromeTabGroup`** (struct, `model.rs:1056`)


| Элемент | Тип | Описание |
|---|---|---|
| `color` | `String` | `#RRGGBB` accent for `.group-stripe`, derived from `GroupColor::color()` |
| `name` | `String` | Group label (`TabGroup::label`), written as the stripe's `title` |
| `collapsed` | `bool` | `true` when the group is collapsed (`TabGroup::collapsed`). A |

**`ChromeWorkspaceModel`** (struct, `model.rs:1077`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Stable id (`WsEntry::id`) — round-tripped through `data-ws-id`. |
| `name` | `String` | Workspace display name, shown in `.lbl` and used to derive the |
| `active` | `bool` | `true` for the active workspace — adds the `.active` class. |
| `color` | `String` | `#RRGGBB` accent colour, written as the `--ws-color` custom property |
| `isolated` | `bool` | Cookie isolation is on (PRISM-4): the switcher chip shows the 🔒 |
| `tabs` | `usize` | Tabs belonging to this workspace (PRISM-9) — the `.ws-cnt` counter on |

**`ChromeNavBeam`** (struct, `model.rs:1101`)


| Элемент | Тип | Описание |
|---|---|---|
| `loading` | `bool` | A navigation is live — the bar sweeps, the label reads «луч…». |
| `total_ms` | `Option<f64>` | Total time of the last finished load, ms (first frame after the final |
| `blocked` | `bool` | The current page blocked something (shields) — the red dot shows. |
| `stage` | `Option<&'static str>` | PRISM-11: the pipeline stage running right now (label from |
| `full_row` | `bool` | PRISM-11: «Спектр: полный ряд» — the beam shows six stage cells. |
| `inspector_open` | `bool` | PRISM-11: `#prismInspector` (stage inspector) is open. |
| `stages` | `Vec<ChromeNavStage>` | PRISM-11: the six stages of the last measured load, display order. |

**`ChromeNavStage`** (struct, `model.rs:1122`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `&'static str` | «СЕТЬ», «HTML», … — stage label. |
| `krate` | `&'static str` | Which crate performs the stage — shown in the inspector. |
| `ms` | `Option<f64>` | Cost of the stage in the last load, ms; `None` — not measured. |

**`ChromeActiveAccount`** (struct, `model.rs:1134`)


| Элемент | Тип | Описание |
|---|---|---|
| `name` | `String` | Display name («Обычная» when the tab has no account). |
| `color` | `Option<String>` | `#RRGGBB` of the account's colour, `None` for no account. |
| `tab_id` | `usize` | `TabEntry::id` of the active tab — the chip's `data-tab-id`, so |

**`ChromeMutations`** (struct, `model.rs:1146`)


| Элемент | Тип | Описание |
|---|---|---|
| `selector` | `HashMap<NodeId, SelectorTouch>` | Nodes whose *selector-relevant* state changed — an attribute value (most |
| `content` | `HashSet<NodeId>` | Nodes whose *content* changed — text-node data, an element's child list, |

**`SelectorTouch`** (struct, `model.rs:1185`)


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

Ключи с сеттером в `BrowserSettings` (`browser_settings.rs`): `active_workspace`, `compat_chip_limiter`, `compat_entry_disabled`, `compat_pack_off`, `compat_reported_sites`, `cookie_banner_closed`, `cookie_banner_mode`, `doh_enabled`, `download_path`, `fingerprint_mode`, `font_size`, `homepage`, `no_proxy_site`, `nuc_consent_hosts`, `panel_layout`, `prism_spectrum_full`, `search_engine_id`, `shields_enabled`, `skin`, `tab_layout`, `theme`, `translate_language`, `translate_model`, `vim_mode`.

**`BrowserSettingsSnapshot`** (`crates/storage/src/browser_settings.rs:93`)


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

**`BrowserSettings`** (`crates/storage/src/browser_settings.rs:139`)


| Ключ | Тип | Описание |
|---|---|---|

### I. Разрешения гейта CSS

Сборка `cargo build -p lumen-chrome` падает на свойстве или селекторе, которых нет в `lumen-layout`; исключения перечислены вручную в `crates/chrome/src/gate.rs`.

| Константа | Строка | Исключения |
|---|---|---|
| `ALLOWED_UNKNOWN_PROPERTIES` | 19 | `-webkit-font-smoothing` |

<!-- END GENERATED -->
