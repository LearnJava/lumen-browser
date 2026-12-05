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

- **Смена скина (действие `set-skin`).** Для чего: пользователь выбирает оформление хрома; выбор применяется сразу и запоминается. Как из дизайна: кнопка `<button data-action="set-skin" data-skin="zen">`, где `zen` — имя из `SKINS` (`crates/chrome/src/model.rs:37`). Реакция дизайна: селектор `body[data-skin="zen"]`; активная кнопка подсвечивается общим правилом `chrome.html:964`. Образец — кнопки `chrome.html:1941`–`:1946`.

## Приложение

<!-- BEGIN GENERATED: scripts/gen_chrome_contract.py -->
### A. Атрибуты состояния

Что Rust пишет в DOM и что читает CSS. «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`; полные списки значений — в коде по указанным местам.

| Атрибут | Для чего | Значения | Rust | Селекторов в CSS |
|---|---|---|---|---|
| `aria-expanded` | Признак «раскрыто или свёрнуто» для вспомогательных технологий | `false`, `true` | пишет `model.rs:3180` | — |
| `aria-label` | Подпись элемента для вспомогательных технологий; запасная подсказка | `Восстановить вкладку`, `Закрыть вкладку`, `Изоляция куков пространства`, `Обновить`, `Остановить`, `Отозвать`, `Переименовать пространство`, `Удалить`, `Удалить закладку`, `Удалить из архива`, `Удалить пароль`, `Удалить пространство` | пишет `model.rs:1348` | — |
| `aria-selected` | Признак выбранной вкладки для вспомогательных технологий | `false`, `true` | пишет `model.rs:3151` | — |
| `checked` | Отметка включённого флажка или переключателя | — | пишет `model.rs:2515`; удаляет `model.rs:2517` | — |
| `data-action` | Действие, которое элемент вызывает при клике (раздел B) | `archive-dismiss`, `archive-restore`, `close-tab`, `delete-bookmark`, `delete-saved-login`, `delete-workspace`, `omni-go`, `open-bookmark`, `open-history-entry`, `read-later-delete`, `read-later-open`, `rebind-shortcut` (+9) | пишет `model.rs:1485`; ищет узел со значением `reload` | — |
| `data-archive-id` | Идентификатор записи в архиве у кнопок панели архива | — | пишет `model.rs:2717` | — |
| `data-bm-folder` | Папка закладки | — | пишет `model.rs:1571` | — |
| `data-bm-url` | Адрес закладки | — | пишет `model.rs:1594` | — |
| `data-cp-index` | Номер строки в палитре команд | — | пишет `model.rs:1939` | — |
| `data-deck-blank` | Признак пустой вкладки в «Колоде» | — | пишет `model.rs:1300`; удаляет `model.rs:1302` | 1 |
| `data-deck-cards` | Признак открытого обзора вкладок «Колоды» | — | пишет `model.rs:1290`; удаляет `model.rs:1292` | 2 |
| `data-deck-zen` | Признак режима «дзен» в «Колоде» | — | пишет `model.rs:1295`; удаляет `model.rs:1297` | 2 |
| `data-demo` | На body: форма демонстрационной панели (например card, compact) | `bar`, `card`, `compact`, `dock`, `grid`, `mini`, `wide` | на `<body>` при старте: `card`; пишет `model.rs:1284` | 29 |
| `data-demo-variant` | Вариант формы демонстрационной панели | — | ищет узел | — |
| `data-dl` | Действие кнопки в панели загрузок (например clear — очистить список) | — | пишет `model.rs:2650` | — |
| `data-dl-id` | Идентификатор загрузки | — | пишет `model.rs:2613` | — |
| `data-hist-title` | Заголовок записи истории | — | пишет `model.rs:1525` | — |
| `data-hist-url` | Адрес записи истории | — | пишет `model.rs:1486` | — |
| `data-lang` | Код языка у переключателя в списке языков (перевод или орфография) | — | пишет `model.rs:1799` | — |
| `data-layout` | Раскладка вкладок: vertical — сайдбар, horizontal — полоса сверху | `horizontal`, `vertical` | на `<body>` при старте: `vertical`; пишет `model.rs:1274`; ищет узел | 2 |
| `data-login-origin` | Адрес сайта в предложении сохранить пароль | — | пишет `model.rs:1691` | — |
| `data-login-user` | Имя пользователя в предложении сохранить пароль | — | пишет `model.rs:1692` | — |
| `data-page-ctx` | Какой пункт меню страницы: браузер ставит на кнопки меню, которое создаёт сам | — | пишет `model.rs:2235` | — |
| `data-perm-kind` | Вид разрешения: камера, микрофон и другие | — | пишет `model.rs:1731` | — |
| `data-perm-origin` | Адрес сайта в списке разрешений | — | пишет `model.rs:1730` | — |
| `data-profile` | Профиль, для которого показан интерфейс: personal, work, anonymous, guest | `anonymous`, `guest`, `personal`, `work` | на `<body>` при старте: `personal`; пишет `model.rs:1281`; удаляет `model.rs:1282`; ищет узел | 9 |
| `data-read-later-id` | Идентификатор страницы «Читать позже» | — | пишет `model.rs:2403` | — |
| `data-sc-index` | Номер строки в списке сочетаний клавиш | — | пишет `model.rs:2437` | — |
| `data-site` | Адрес сайта в настройках: данные сайтов, разрешения | — | пишет `model.rs:1815` | — |
| `data-skin` | Выбранное оформление (одно из SKINS); на body — активный скин | `compact`, `contrast`, `deck`, `midnight`, `zen` | пишет `model.rs:1287`; удаляет `model.rs:1286` | 42 |
| `data-spell-lang` | Язык проверки орфографии | — | пишет `model.rs:1767` | — |
| `data-sugg-idx` | Номер подсказки в выпадающем списке адресной строки | — | пишет `model.rs:2538` | — |
| `data-tab-id` | Идентификатор вкладки | — | пишет `model.rs:3006` | — |
| `data-testid` | Метка элемента для тестов и поиска; на показ не влияет | — | ищет узел со значением `workspace-switcher` | — |
| `data-theme` | Тема: light или dark | `dark`, `light` | на `<body>` при старте: `light`; пишет `model.rs:1273` | 24 |
| `data-view` | Открытый внутренний вид: page, history, bookmarks, settings | `bookmarks`, `history`, `page`, `settings` | пишет `model.rs:1308` | 18 |
| `data-ws-id` | Идентификатор пространства | — | пишет `model.rs:2288` | — |
| `href` | Адрес ссылки или значка (у SVG-значка — #i-…) | `#i-pause`, `#i-play` | пишет `model.rs:1548` | — |
| `role` | Роль элемента для вспомогательных технологий, например tab | `tab` | пишет `model.rs:3131` | — |
| `selected` | Отметка выбранного пункта в списке | — | пишет `model.rs:2507`; удаляет `model.rs:2509` | — |
| `src` | Адрес картинки | — | пишет `model.rs:2155` | — |
| `title` | Подсказка элемента; у вкладки — «Гибернирована» | `Гибернирована` | пишет `model.rs:3189` | — |
| `value` | Значение поля ввода | — | пишет `model.rs:1907` | — |

### B. Действия (`data-action`)

Клик по элементу с `data-action` уходит в `dispatch_chrome_action` (`crates/shell/src/chrome_action.rs`). «Параметры» — другие `data-*` на том же элементе в разметке; «Читает» — атрибуты, которые читает ветка обработчика и методы, которые она вызывает в том же файле (эвристика по тексту). «Создаёт Rust» — число мест, где `set_attr` ставит это действие на узел, построенный в рантайме. «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`; «Как из дизайна» — атрибуты, которые ставят на элемент управления (первые четыре параметра).

| Действие | Для чего | Как из дизайна | Вариант | Строки в chrome.html | Параметры | Читает | Обработчики в Rust | Создаёт Rust |
|---|---|---|---|---|---|---|---|---|
| `access-set-cursor` | Задать размер курсора мыши: обычный, большой или огромный (специальные возможности) | `<… data-action="access-set-cursor" data-value>` | `ChromeAction::AccessSetCursor` | L2280, L2281, L2282 | `data-value` | — | `chrome_action.rs:887` | — |
| `access-set-font` | Задать масштаб шрифта интерфейса: от 0.8× до 2× (специальные возможности) | `<… data-action="access-set-font" data-value>` | `ChromeAction::AccessSetFont` | L2271, L2272, L2273 (+2) | `data-value` | `data-value` | `chrome_action.rs:887:893` | — |
| `access-toggle-colors` | Включить или выключить принудительные цвета | `<… data-action="access-toggle-colors">` | `ChromeAction::AccessToggleColors` | L2278 | — | — | `chrome_action.rs:914` | — |
| `access-toggle-motion` | Включить или выключить уменьшение анимации | `<… data-action="access-toggle-motion">` | `ChromeAction::AccessToggleMotion` | L2277 | — | — | `chrome_action.rs:910` | — |
| `add-workspace` | Создать новое пространство | `<… data-action="add-workspace">` | `ChromeAction::AddWorkspace` | L1459, L2122 | — | — | `chrome_action.rs:757` | — |
| `archive-card` | Зарезервировано для карточки «прочитать позже» в закладках — действие пока не работает | `<… data-action="archive-card">` | `ChromeAction::ArchiveCard` | L1859, L1860 | — | — | `chrome_action.rs:1260` | — |
| `archive-dismiss` | Удалить вкладку из архива | `<… data-action="archive-dismiss">` | `ChromeAction::ArchiveDismiss` | L2112 | — | `data-archive-id` | `chrome_action.rs:351` | 1 |
| `archive-restore` | Восстановить вкладку из архива и убрать её из списка | `<… data-action="archive-restore">` | `ChromeAction::ArchiveRestore` | L2111 | — | `data-archive-id` | `chrome_action.rs:340` | 1 |
| `bookmark-history-entry` | Добавить запись истории в закладки | `<… data-action="bookmark-history-entry">` | `ChromeAction::BookmarkHistoryEntry` | L1822, L1824, L1828 (+2) | — | `data-hist-title`, `data-hist-url` | `chrome_action.rs:548` | — |
| `check-for-updates` | Проверить наличие обновлений браузера сейчас | `<… data-action="check-for-updates">` | `ChromeAction::CheckForUpdates` | L1894 | — | — | `chrome_action.rs:328`; `update_ui.rs:354` | — |
| `clear-autofill` | Удалить все сохранённые подсказки автозаполнения и банковские карты | `<… data-action="clear-autofill">` | `ChromeAction::ClearAutofill` | L1974 | — | — | `chrome_action.rs:663` | — |
| `clear-console` | Очистить журнал консоли разработчика | `<… data-action="clear-console">` | `ChromeAction::ClearConsole` | L2045 | — | — | `chrome_action.rs:454` | — |
| `clear-history` | Удалить всю историю посещений и сохранённые сведения о сайтах | `<… data-action="clear-history">` | `ChromeAction::ClearHistory` | L1817 | — | — | `chrome_action.rs:580` | — |
| `clear-network` | Очистить журнал сетевых запросов | `<… data-action="clear-network">` | `ChromeAction::ClearNetwork` | L2055 | — | — | `chrome_action.rs:415` | — |
| `clear-site-data` | Удалить данные выбранного сайта: cookie, кэш, хранилища | `<… data-action="clear-site-data" data-site>` | `ChromeAction::ClearSiteData` | L1983 | `data-site` | `data-site` | `chrome_action.rs:647` | — |
| `close-modal` | Закрыть открытый диалог: сертификат, печать, горячие клавиши, специальные возможности | `<… data-action="close-modal">` | `ChromeAction::CloseModal` | L2207, L2212, L2237 (+10) | — | — | `chrome_action.rs:853` | — |
| `close-note` | Закрыть просмотр заметки | `<… data-action="close-note">` | `ChromeAction::CloseNote` | L2196 | — | — | `chrome_action.rs:419` | — |
| `close-palette` | Закрыть палитру команд | `<… data-action="close-palette">` | `ChromeAction::ClosePalette` | L2139 | — | — | `chrome_action.rs:845` | — |
| `close-right-sidebar` | Закрыть боковую панель справа (ИИ-помощник или веб-панель) | `<… data-action="close-right-sidebar">` | `ChromeAction::CloseRightSidebar` | L2340 | — | — | `chrome_action.rs:949` | — |
| `close-tab` | Закрыть вкладку | `<… data-action="close-tab">` | `ChromeAction::CloseTab` | L1470, L1477, L1484 (+8) | — | `data-tab-id` | `chrome_action.rs:724` | 4 |
| `compat-chip-dismiss` | Скрыть плашку «Сайт работает не так?» (не показывать её неделю) | `<… data-action="compat-chip-dismiss">` | `ChromeAction::CompatChipDismiss` | L1596 | — | — | `chrome_action.rs:1018` | — |
| `compat-chip-open` | Открыть панель с шагами починки сайта (по плашке «Сайт работает не так?») | `<… data-action="compat-chip-open">` | `ChromeAction::CompatChipOpen` | L1596 | — | — | `chrome_action.rs:1017` | — |
| `compat-details` | Показать подробности об исправлениях совместимости для сайта | `<… data-action="compat-details">` | `ChromeAction::CompatDetails` | L1671 | — | — | `chrome_action.rs:1005` | — |
| `compat-disable-reload` | Выключить исправления совместимости для сайта и перезагрузить страницу | `<… data-action="compat-disable-reload">` | `ChromeAction::CompatDisableReload` | L1672 | — | — | `chrome_action.rs:1021` | — |
| `compat-handoff` | Открыть эту страницу в другом браузере — адрес передаётся один раз | `<… data-action="compat-handoff">` | `ChromeAction::CompatHandoff` | L1679 | — | — | `chrome_action.rs:1015` | — |
| `compat-nocache` | Перезагрузить страницу, загрузив всё заново без кэша | `<… data-action="compat-nocache">` | `ChromeAction::CompatNocache` | L1677 | — | — | `chrome_action.rs:1011` | — |
| `compat-report` | Открыть форму сообщения о проблеме с сайтом (сначала покажет, что войдёт в отчёт) | `<… data-action="compat-report">` | `ChromeAction::CompatReport` | L1680 | — | — | `chrome_action.rs:1016` | — |
| `compat-reset` | Сбросить данные сайта: cookie, кэш, хранилища, разрешения (сначала покажет предупреждение) | `<… data-action="compat-reset">` | `ChromeAction::CompatReset` | L1678 | — | — | `chrome_action.rs:1012` | — |
| `compat-reset-cancel` | Отменить сброс данных сайта | `<… data-action="compat-reset-cancel">` | `ChromeAction::CompatResetCancel` | L1684 | — | — | `chrome_action.rs:1014` | — |
| `compat-reset-confirm` | Удалить данные сайта и перезагрузить страницу | `<… data-action="compat-reset-confirm">` | `ChromeAction::CompatResetConfirm` | L1684 | — | — | `chrome_action.rs:1013` | — |
| `compat-worked-no` | Ответить «нет» на вопрос «Заработало?» — покажет следующие шаги | `<… data-action="compat-worked-no">` | `ChromeAction::CompatWorkedNo` | L1688 | — | — | `chrome_action.rs:1020` | — |
| `compat-worked-yes` | Ответить «да» на вопрос «Заработало?» — браузер запомнит, что помогло | `<… data-action="compat-worked-yes">` | `ChromeAction::CompatWorkedYes` | L1688 | — | — | `chrome_action.rs:1019` | — |
| `copy-history-entry` | Скопировать ссылку из записи истории | `<… data-action="copy-history-entry">` | `ChromeAction::CopyHistoryEntry` | L1822, L1824, L1828 (+2) | — | `data-hist-url` | `chrome_action.rs:565` | — |
| `cycle-print-orientation` | Переключить ориентацию бумаги: книжная или альбомная (в диалоге печати) | `<… data-action="cycle-print-orientation">` | `ChromeAction::CyclePrintOrientation` | L2311 | — | — | `chrome_action.rs:368` | — |
| `deck-next` | В оформлении deck перейти к следующей вкладке | `<… data-action="deck-next">` | `ChromeAction::DeckNext` | L2377 | — | — | `chrome_action.rs:1133` | — |
| `deck-prev` | В оформлении deck перейти к предыдущей вкладке | `<… data-action="deck-prev">` | `ChromeAction::DeckPrev` | L2376 | — | — | `chrome_action.rs:1132` | — |
| `delete-autofill-entry` | Удалить одну сохранённую подсказку автозаполнения | `<… data-action="delete-autofill-entry" data-af-field data-af-origin data-af-value>` | `ChromeAction::DeleteAutofillEntry` | L1973 | `data-af-field`, `data-af-origin`, `data-af-value` | `data-af-field`, `data-af-origin`, `data-af-value` | `chrome_action.rs:599` | — |
| `delete-bookmark` | Удалить закладку | `<… data-action="delete-bookmark">` | `ChromeAction::DeleteBookmark` | L1856, L1857, L1858 (+1) | — | `data-bm-url` | `chrome_action.rs:681` | 1 |
| `delete-history-entry` | Удалить запись из истории посещений | `<… data-action="delete-history-entry">` | `ChromeAction::DeleteHistoryEntry` | L1822, L1824, L1828 (+2) | — | `data-hist-url` | `chrome_action.rs:571` | — |
| `delete-saved-card` | Удалить сохранённую банковскую карту | `<… data-action="delete-saved-card" data-card-last4>` | `ChromeAction::DeleteSavedCard` | L1973 | `data-card-last4` | `data-card-last4` | `chrome_action.rs:656` | — |
| `delete-saved-login` | Удалить сохранённый пароль для сайта | `<… data-action="delete-saved-login" data-login-origin data-login-user>` | `ChromeAction::DeleteSavedLogin` | L1967 | `data-login-origin`, `data-login-user` | `data-login-origin`, `data-login-user` | `chrome_action.rs:591` | 1 |
| `delete-workspace` | Удалить пространство (последнее удалить нельзя) | `<… data-action="delete-workspace">` | `ChromeAction::DeleteWorkspace` | L2121 | — | `data-ws-id` | `chrome_action.rs:740` | 1 |
| `dialog-cancel` | Нажать «Отмена» в диалоговом окне, показанном страницей | `<… data-action="dialog-cancel">` | `ChromeAction::DialogCancel` | L1403 | — | — | `chrome_action.rs:254` | — |
| `dialog-focus-pass` | Перевести ввод с клавиатуры на поле пароля в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-pass">` | `ChromeAction::DialogFocusPass` | L1400 | — | — | `chrome_action.rs:262` | — |
| `dialog-focus-user` | Перевести ввод с клавиатуры на поле имени пользователя в диалоге, где сайт просит логин и пароль | `<… data-action="dialog-focus-user">` | `ChromeAction::DialogFocusUser` | L1398 | — | — | `chrome_action.rs:261` | — |
| `dialog-ok` | Нажать «OK» в диалоговом окне, показанном страницей | `<… data-action="dialog-ok">` | `ChromeAction::DialogOk` | L1404 | — | — | `chrome_action.rs:247` | — |
| `dismiss-login` | Закрыть предложение браузера о пароле для этого сайта | `<… data-action="dismiss-login">` | `ChromeAction::DismissLogin` | L1352 | — | — | `chrome_action.rs:269`; `lumen/login_offer.rs:304` | — |
| `dismiss-media-bar` | Скрыть панель про недостающий кодек до конца сессии | `<… data-action="dismiss-media-bar">` | `ChromeAction::DismissMediaBar` | L1367, L1370 | — | — | `chrome_action.rs:231` | — |
| `dismiss-update` | Скрыть уведомление об обновлении | `<… data-action="dismiss-update">` | `ChromeAction::DismissUpdate` | L1339 | — | — | `chrome_action.rs:325`; `update_ui.rs:352` | — |
| `download-update` | Скачать обновление браузера | `<… data-action="download-update">` | `ChromeAction::DownloadUpdate` | L1342 | — | — | `chrome_action.rs:326`; `update_ui.rs:353` | — |
| `drag-panel` | Перетащить демо-панель по экрану за заголовок (двойной клик вернёт на место) | `<… data-action="drag-panel">` | `ChromeAction::DragPanel` | L1269 | — | — | `chrome_action.rs:1259`; `chrome_float.rs:299` | — |
| `edit-translate-model` | Перейти к правке названия модели перевода в настройках | `<… data-action="edit-translate-model">` | `ChromeAction::EditTranslateModel` | L1998 | — | — | `chrome_action.rs:642` | — |
| `find-use-original` | Искать по исходному тексту страницы, а не по переводу | `<… data-action="find-use-original">` | `ChromeAction::FindUseOriginal` | L2034 | — | — | `chrome_action.rs:285` | — |
| `hang-reload` | Перезагрузить страницу после остановки зависшего скрипта | `<… data-action="hang-reload">` | `ChromeAction::HangReload` | L1384 | — | — | `chrome_action.rs:236` | — |
| `hang-stop` | Остановить зависший скрипт на странице | `<… data-action="hang-stop">` | `ChromeAction::HangStop` | L1385 | — | — | `chrome_action.rs:233` | — |
| `hang-wait` | Подождать: закрыть предупреждение и дать скрипту доработать | `<… data-action="hang-wait">` | `ChromeAction::HangWait` | L1380, L1383 | — | — | `chrome_action.rs:232` | — |
| `inspector-tab-computed` | Показать в инспекторе итоговые (вычисленные) стили элемента | `<… data-action="inspector-tab-computed">` | `ChromeAction::InspectorTabComputed` | L2067 | — | — | `chrome_action.rs:407` | — |
| `inspector-tab-elements` | Показать в инспекторе структуру страницы (элементы) | `<… data-action="inspector-tab-elements">` | `ChromeAction::InspectorTabElements` | L2065 | — | — | `chrome_action.rs:399` | — |
| `inspector-tab-network` | Показать в инспекторе сетевые запросы страницы | `<… data-action="inspector-tab-network">` | `ChromeAction::InspectorTabNetwork` | L2068 | — | — | `chrome_action.rs:411` | — |
| `inspector-tab-styles` | Показать в инспекторе правила стилей элемента | `<… data-action="inspector-tab-styles">` | `ChromeAction::InspectorTabStyles` | L2066 | — | — | `chrome_action.rs:403` | — |
| `never-save-login` | Никогда не предлагать сохранять пароль для этого сайта | `<… data-action="never-save-login">` | `ChromeAction::NeverSaveLogin` | L1357 | — | — | `chrome_action.rs:266`; `lumen/login_offer.rs:323` | — |
| `new-tab` | Открыть новую вкладку | `<… data-action="new-tab">` | `ChromeAction::NewTab` | L1308, L1580, L2368 | — | — | `chrome_action.rs:263` | — |
| `next-login` | Подставить в форму другой сохранённый аккаунт этого сайта | `<… data-action="next-login">` | `ChromeAction::NextLogin` | L1356 | — | — | `chrome_action.rs:267`; `lumen/login_offer.rs:302` | — |
| `no-proxy-presets` | Добавить готовый список сайтов, открываемых в обход прокси (банки, Госуслуги) | `<… data-action="no-proxy-presets">` | `ChromeAction::NoProxyPresets` | L1665 | — | — | `chrome_action.rs:1000` | — |
| `omni-go` | Перейти по выбранной подсказке в адресной строке | `<… data-action="omni-go">` | `ChromeAction::OmniGo` | L1606 | — | `data-sugg-idx` | `chrome_action.rs:795` | 1 |
| `open-ai-sidebar` | Открыть или закрыть панель с ИИ-помощником | `<… data-action="open-ai-sidebar">` | `ChromeAction::OpenAiSidebar` | L1626, L1740, L2416 | — | — | `chrome_action.rs:315` | — |
| `open-bookmark` | Открыть закладку | `<… data-action="open-bookmark">` | `ChromeAction::OpenBookmark` | L1856, L1857, L1858 (+1) | — | `data-bm-url` | `chrome_action.rs:674` | 1 |
| `open-cert-viewer` | Показать сведения о сертификате сайта | `<… data-action="open-cert-viewer">` | `ChromeAction::OpenCertViewer` | L1593 | — | — | `chrome_action.rs:270` | — |
| `open-history-entry` | Открыть страницу из истории (панель истории закроется) | `<… data-action="open-history-entry">` | `ChromeAction::OpenHistoryEntry` | L1821, L1823, L1827 (+2) | — | `data-hist-url` | `chrome_action.rs:537` | 1 |
| `open-media-install` | Открыть страницу установки недостающего кодека (или скопировать команду установки) | `<… data-action="open-media-install">` | `ChromeAction::OpenMediaInstall` | L1371 | — | — | `chrome_action.rs:223` | — |
| `open-print-dialog` | Открыть или закрыть диалог печати | `<… data-action="open-print-dialog">` | `ChromeAction::OpenPrintDialog` | L1744 | — | — | `chrome_action.rs:359` | — |
| `open-web-sidebar` | Открыть или закрыть веб-панель сбоку | `<… data-action="open-web-sidebar">` | `ChromeAction::OpenWebSidebar` | L1739 | — | — | `chrome_action.rs:309` | — |
| `print-confirm` | Напечатать страницу | `<… data-action="print-confirm">` | `ChromeAction::PrintConfirm` | L2319 | — | — | `chrome_action.rs:383`; `lumen/printing.rs:88` | — |
| `read-later-delete` | Убрать статью из списка «Прочитать позже» | `<… data-action="read-later-delete">` | `ChromeAction::ReadLaterDelete` | L2135 | — | `data-read-later-id` | `chrome_action.rs:447` | 1 |
| `read-later-open` | Открыть сохранённую статью «Прочитать позже» и отметить прочитанной | `<… data-action="read-later-open">` | `ChromeAction::ReadLaterOpen` | L2135 | — | `data-read-later-id` | `chrome_action.rs:434` | 1 |
| `rebind-shortcut` | Начать переназначение выбранной горячей клавиши | `<… data-action="rebind-shortcut" data-sc-index>` | `ChromeAction::RebindShortcut` | L2252 | `data-sc-index` | `data-sc-index` | `chrome_action.rs:874` | 1 |
| `reload` | Обновить страницу (во время загрузки кнопка останавливает загрузку) | `<… data-action="reload">` | `ChromeAction::Reload` | L1588, L2367 | — | — | `chrome_action.rs:176:181` | — |
| `rename-workspace` | Переименовать пространство (диалог с полем ввода) | `<… data-action="rename-workspace">` | `ChromeAction::RenameWorkspace` | L2121 | — | `data-ws-id` | `chrome_action.rs:780` | 1 |
| `restart-to-update` | Перезапустить браузер и установить обновление | `<… data-action="restart-to-update">` | `ChromeAction::RestartToUpdate` | L1343 | — | — | `chrome_action.rs:327`; `update_ui.rs:356` | — |
| `revoke-site-permission` | Отозвать разрешение, выданное сайту | `<… data-action="revoke-site-permission" data-perm-kind data-perm-origin>` | `ChromeAction::RevokeSitePermission` | L1980 | `data-perm-kind`, `data-perm-origin` | `data-perm-kind`, `data-perm-origin` | `chrome_action.rs:610` | 1 |
| `save-login` | Сохранить логин и пароль этого сайта в браузере | `<… data-action="save-login">` | `ChromeAction::SaveLogin` | L1358 | — | — | `chrome_action.rs:265`; `lumen/login_offer.rs:267:284:320` | — |
| `security-back` | Вернуться с экрана предупреждения о безопасности | `<… data-action="security-back">` | `ChromeAction::SecurityBack` | L1419 | — | — | `chrome_action.rs:195` | — |
| `security-other-browser` | Открыть сайт в другом браузере — для ГОСТ-сертификатов и электронной подписи | `<… data-action="security-other-browser">` | `ChromeAction::SecurityOtherBrowser` | L1416 | — | — | `chrome_action.rs:200` | — |
| `security-other-browser-any` | Открыть сайт в обычном браузере, установленном в системе | `<… data-action="security-other-browser-any">` | `ChromeAction::SecurityOtherBrowserAny` | L1417 | — | — | `chrome_action.rs:208` | — |
| `security-proceed` | Продолжить открывать сайт, несмотря на предупреждение о сертификате | `<… data-action="security-proceed">` | `ChromeAction::SecurityProceed` | L1415 | — | — | `chrome_action.rs:191` | — |
| `security-time-settings` | Открыть настройки даты и времени Windows (когда проблема из-за часов) | `<… data-action="security-time-settings">` | `ChromeAction::SecurityTimeSettings` | L1418 | — | — | `chrome_action.rs:216` | — |
| `select-folder` | Выбрать папку в списке закладок | `<… data-action="select-folder">` | `ChromeAction::SelectFolder` | L1842, L1843, L1844 (+1) | — | `data-bm-folder` | `chrome_action.rs:691` | 1 |
| `select-tab` | Перейти на выбранную вкладку | `<… data-action="select-tab" data-title data-url data-ws>` | `ChromeAction::SelectTab` | L1466, L1473, L1480 (+15) | `data-title`, `data-url`, `data-ws` | `data-tab-id` | `app/window_event/mouse_input.rs:44`; `chrome_action.rs:699`; `tabs/strip.rs:8` | 4 |
| `select-workspace` | Переключиться на выбранное пространство | `<… data-action="select-workspace" data-ws>` | `ChromeAction::SelectWorkspace` | L1450, L1453, L1456 (+4) | `data-ws` | `data-ws-id` | `chrome_action.rs:732` | 3 |
| `set-demo-variant` | Выбрать вид демо-панели: Карточка, Компакт, Полоса, Док, Сетка, Панель или Мини | `<… data-action="set-demo-variant" data-demo-variant>` | `ChromeAction::SetDemoVariant` | L1277, L1278, L1279 (+4) | `data-demo-variant` | `data-demo-variant` | `chrome_action.rs:1066`; `chrome_float.rs:374` | — |
| `set-layout` | Задать вид панели вкладок: вертикальный или горизонтальный | `<… data-action="set-layout" data-layout>` | `ChromeAction::SetLayout` | L1300, L1301 | `data-layout` | `data-layout` | `chrome_action.rs:1149` | — |
| `set-permission` | Разрешить или запретить сайту доступ, например к камере | `<… data-action="set-permission" data-perm>` | `ChromeAction::SetPermission` | L1697, L1698, L1705 (+7) | `data-perm` | `data-perm` | `chrome_action.rs:814` | — |
| `set-profile` | Выбрать профиль: Личный, Рабочий, Аноним или Гость | `<… data-action="set-profile" data-profile>` | `ChromeAction::SetProfile` | L1289, L1290, L1291 (+9) | `data-profile` | `data-profile` | `chrome_action.rs:1039`; `chrome_ui.rs:1396` | — |
| `set-settings-section` | Переключить раздел настроек | `<… data-action="set-settings-section" data-section>` | `ChromeAction::SetSettingsSection` | L1871, L1872, L1873 (+8) | `data-section` | `data-section` | `chrome_action.rs:918`; `lumen/state.rs:177` | — |
| `set-sidebar-tab` | Переключить правую боковую панель между ИИ-помощником и веб-панелью | `<… data-action="set-sidebar-tab" data-rs-tab>` | `ChromeAction::SetSidebarTab` | L2337, L2338 | `data-rs-tab` | `data-rs-tab` | `chrome_action.rs:930` | — |
| `set-skin` | Сменить оформление интерфейса браузера | `<… data-action="set-skin" data-skin>` | `ChromeAction::SetSkin` | L1955, L1956, L1957 (+3) | `data-skin` | `data-skin` | `chrome_action.rs:1090`; `lumen/state.rs:158` | — |
| `set-translate-language` | Выбрать язык, на который переводить страницы | `<… data-action="set-translate-language" data-lang>` | `ChromeAction::SetTranslateLanguage` | L2001 | `data-lang` | `data-lang` | `chrome_action.rs:636` | 1 |
| `show-view` | Открыть выбранный экран: страницу, историю, закладки или настройки (повторное нажатие закрывает) | `<… data-action="show-view" data-view>` | `ChromeAction::ShowView` | L1309, L1310, L1311 (+10) | `data-view` | `data-view` | `chrome_action.rs:473` | — |
| `tab-shields-once` | Выключить защиту для этой вкладки (только она) | `<… data-action="tab-shields-once">` | `ChromeAction::TabShieldsOnce` | L1651 | — | — | `chrome_action.rs:988` | — |
| `toggle-archive` | Открыть или закрыть архив вкладок | `<… data-action="toggle-archive">` | `ChromeAction::ToggleArchive` | L1741, L1769, L2103 (+1) | — | — | `chrome_action.rs:333`; `tabs/archive.rs:21` | — |
| `toggle-auto-update` | Включить или выключить автоматическую проверку обновлений | `<… data-action="toggle-auto-update">` | `ChromeAction::ToggleAutoUpdate` | L1893 | — | — | `chrome_action.rs:329`; `update_ui.rs:355` | — |
| `toggle-deck-cards` | Показать или скрыть обзор вкладок колодой (в оформлении deck) | `<… data-action="toggle-deck-cards">` | `ChromeAction::ToggleDeckCards` | L2370 | — | — | `chrome_action.rs:1128`; `lumen/state.rs:164` | — |
| `toggle-demo-info` | Показать или скрыть сведения о прототипе | `<… data-action="toggle-demo-info">` | `ChromeAction::ToggleDemoInfo` | L1273, L1328 | — | — | `chrome_action.rs:1138` | — |
| `toggle-demo-mini` | Развернуть или свернуть демо-панель | `<… data-action="toggle-demo-mini">` | `ChromeAction::ToggleDemoMini` | L1272 | — | — | `chrome_action.rs:1134` | — |
| `toggle-devtools` | Открыть или закрыть инструменты разработчика (консоль) | `<… data-action="toggle-devtools">` | `ChromeAction::ToggleDevtools` | L1745, L2046, L2417 | — | — | `chrome_action.rs:387` | — |
| `toggle-downloads` | Открыть или закрыть панель загрузок | `<… data-action="toggle-downloads">` | `ChromeAction::ToggleDownloads` | L1742, L2079, L2414 | — | — | `chrome_action.rs:321` | — |
| `toggle-find` | Открыть или закрыть поиск по странице | `<… data-action="toggle-find">` | `ChromeAction::ToggleFind` | L1738, L2038 | — | — | `chrome_action.rs:290` | — |
| `toggle-fingerprint-mode` | Включить или выключить маскировку отпечатка браузера | `<… data-action="toggle-fingerprint-mode">` | `ChromeAction::ToggleFingerprintMode` | L1923 | — | — | `chrome_action.rs:1026` | — |
| `toggle-focus` | Запустить или остановить режим фокуса с помодоро-таймером | `<… data-action="toggle-focus">` | `ChromeAction::ToggleFocus` | L1319, L2151 | — | — | `chrome_action.rs:1180` | — |
| `toggle-focus-timer` | Поставить таймер фокуса на паузу или продолжить отсчёт | `<… data-action="toggle-focus-timer">` | `ChromeAction::ToggleFocusTimer` | L2150 | — | — | `chrome_action.rs:1172` | — |
| `toggle-inspector` | Открыть или закрыть инспектор страницы | `<… data-action="toggle-inspector">` | `ChromeAction::ToggleInspector` | L2063 | — | — | `chrome_action.rs:395` | — |
| `toggle-layout` | Включить или выключить вертикальные вкладки (сохраняется в настройках) | `<… data-action="toggle-layout">` | `ChromeAction::ToggleLayout` | L1950 | — | — | `chrome_action.rs:1162` | — |
| `toggle-network` | Открыть или закрыть панель сетевых запросов | `<… data-action="toggle-network">` | `ChromeAction::ToggleNetwork` | L2056 | — | — | `chrome_action.rs:391` | — |
| `toggle-print-backgrounds` | Печатать фоновые цвета и изображения страницы | `<… data-action="toggle-print-backgrounds">` | `ChromeAction::TogglePrintBackgrounds` | L2313 | — | — | `chrome_action.rs:375` | — |
| `toggle-privacy` | Открыть или закрыть панель приватности | `<… data-action="toggle-privacy">` | `ChromeAction::TogglePrivacy` | L2127 | — | — | `chrome_action.rs:423` | — |
| `toggle-profile-menu` | Открыть или закрыть меню профиля | `<… data-action="toggle-profile-menu" data-testid>` | `ChromeAction::ToggleProfileMenu` | L1434, L1556 | `data-testid` | — | `chrome_action.rs:458` | — |
| `toggle-qa-panel` | Открыть панель тестировщика (QA) — в браузере её пока нет, нажатие ничего не делает | `<… data-action="toggle-qa-panel">` | `ChromeAction::ToggleQaPanel` | L1320 | — | — | `chrome_action.rs:1262` | — |
| `toggle-read-later` | Открыть или закрыть список «Прочитать позже» | `<… data-action="toggle-read-later">` | `ChromeAction::ToggleReadLater` | L2134 | — | — | `chrome_action.rs:427` | — |
| `toggle-shield-popover` | Показать или спрятать панель защиты сайта (щит в адресной строке) | `<… data-action="toggle-shield-popover" data-testid>` | `ChromeAction::ToggleShieldPopover` | L1598, L1600 | `data-testid` | — | `chrome_action.rs:276` | — |
| `toggle-shields` | Включить или выключить блокировку рекламы (настройка по умолчанию) | `<… data-action="toggle-shields">` | `ChromeAction::ToggleShields` | L1919 | — | — | `chrome_action.rs:964`; `lumen/panel_keys.rs:201` | — |
| `toggle-sidebar` | Свернуть или развернуть левый сайдбар | `<… data-action="toggle-sidebar">` | `ChromeAction::ToggleSidebar` | L1546 | — | — | `chrome_action.rs:785`; `lumen/state.rs:151` | — |
| `toggle-site-no-proxy` | Открывать этот сайт напрямую, в обход прокси (вкл/выкл) | `<… data-action="toggle-site-no-proxy">` | `ChromeAction::ToggleSiteNoProxy` | L1658 | — | — | `chrome_action.rs:994` | — |
| `toggle-site-shields` | Включить или выключить защиту для текущего сайта | `<… data-action="toggle-site-shields">` | `ChromeAction::ToggleSiteShields` | L1644 | — | — | `chrome_action.rs:978` | — |
| `toggle-spell-language` | Включить или выключить проверку орфографии для выбранного языка | `<… data-action="toggle-spell-language" data-spell-lang>` | `ChromeAction::ToggleSpellLanguage` | L1992 | `data-spell-lang` | `data-spell-lang` | `chrome_action.rs:627` | 1 |
| `toggle-spellcheck` | Включить или выключить проверку орфографии | `<… data-action="toggle-spellcheck">` | `ChromeAction::ToggleSpellcheck` | L1989 | — | — | `chrome_action.rs:620` | — |
| `toggle-switch` | Переключатель в настройках без реального действия (например, «Принудительный HTTPS») — пока ничего не меняет | `<… data-action="toggle-switch">` | `ChromeAction::ToggleSwitch` | L1927, L2015, L2016 (+1) | — | — | `chrome_action.rs:1261` | — |
| `toggle-tab-subtree` | Свернуть или развернуть ветку вкладок | `<… data-action="toggle-tab-subtree">` | `ChromeAction::ToggleTabSubtree` | L1474 | — | `data-tab-id` | `chrome_action.rs:708` | 1 |
| `toggle-theme` | Переключить светлую и тёмную тему интерфейса | `<… data-action="toggle-theme">` | `ChromeAction::ToggleTheme` | L1299 | — | — | `chrome_action.rs:1198` | — |
| `toggle-workspace-isolation` | Включить или выключить изоляцию куков пространства | `<… data-action="toggle-workspace-isolation">` | `ChromeAction::ToggleWorkspaceIsolation` | L2121 | — | `data-ws-id` | `chrome_action.rs:774` | 1 |
| `toggle-zen` | Включить или выключить дзен-режим (в оформлении deck прячет нижнюю панель) | `<… data-action="toggle-zen">` | `ChromeAction::ToggleZen` | L1746, L2371, L2418 | — | — | `chrome_action.rs:136:1103`; `lumen/state.rs:160` | — |
| `translate-page` | Перевести страницу или вернуть исходный текст | `<… data-action="translate-page">` | `ChromeAction::TranslatePage` | L1743 | — | — | `chrome_action.rs:358` | — |
| `use-generated-password` | Подставить в форму сгенерированный браузером пароль | `<… data-action="use-generated-password">` | `ChromeAction::UseGeneratedPassword` | L1355 | — | — | `chrome_action.rs:268`; `lumen/login_offer.rs:303` | — |
| `zoom-reset` | Сбросить масштаб страницы к 100% | `<… data-action="zoom-reset">` | `ChromeAction::ZoomReset` | L1597 | — | — | `chrome_action.rs:264` | — |

### C. Атрибуты-параметры (`data-*`)

Атрибуты, которыми разметка передаёт данные обработчику (например, `data-tab-id` у кнопки закрытия вкладки). «Действия» — ветки обработчика, читающие атрибут.

| Атрибут | Элементов в разметке | Читает Rust | Пишет Rust | Действия |
|---|---|---|---|---|
| `data-action` | 290 | `app/window_event/mouse_input.rs`×1, `chrome_action.rs`×1, `chrome_ui.rs`×1 | 30 (`model.rs:1485`) | — |
| `data-af-field` | 1 | — | — | `delete-autofill-entry` |
| `data-af-origin` | 1 | — | — | `delete-autofill-entry` |
| `data-af-value` | 1 | — | — | `delete-autofill-entry` |
| `data-archive-id` | — | — | 2 (`model.rs:2717`) | `archive-dismiss`, `archive-restore` |
| `data-bm-folder` | — | — | 1 (`model.rs:1571`) | `select-folder` |
| `data-bm-url` | — | — | 2 (`model.rs:1594`) | `delete-bookmark`, `open-bookmark` |
| `data-card-last4` | 1 | — | — | `delete-saved-card` |
| `data-cp-index` | — | — | 1 (`model.rs:1939`) | — |
| `data-deck-blank` | — | — | 1 (`model.rs:1300`) | — |
| `data-deck-cards` | — | — | 1 (`model.rs:1290`) | — |
| `data-deck-zen` | — | — | 1 (`model.rs:1295`) | — |
| `data-demo` | 1 | — | 1 (`model.rs:1284`) | — |
| `data-demo-variant` | 7 | `chrome_action.rs`×1 | — | `set-demo-variant` |
| `data-dl` | 1 | — | 1 (`model.rs:2650`) | — |
| `data-dl-id` | — | — | 2 (`model.rs:2613`) | — |
| `data-hist-title` | — | — | 1 (`model.rs:1525`) | `bookmark-history-entry` |
| `data-hist-url` | — | — | 2 (`model.rs:1486`) | `bookmark-history-entry`, `copy-history-entry`, `delete-history-entry`, `open-history-entry` |
| `data-lang` | 1 | — | 1 (`model.rs:1799`) | `set-translate-language` |
| `data-layout` | 3 | `chrome_action.rs`×1 | 1 (`model.rs:1274`) | `set-layout` |
| `data-login-origin` | 1 | — | 1 (`model.rs:1691`) | `delete-saved-login` |
| `data-login-user` | 1 | — | 1 (`model.rs:1692`) | `delete-saved-login` |
| `data-lumen-input-open` | — | `lumen/click.rs`×1 | — | — |
| `data-lumen-modal` | — | `forms.rs`×1 | — | — |
| `data-lumen-select-open` | — | `lumen/click.rs`×1 | — | — |
| `data-page-ctx` | — | — | 1 (`model.rs:2235`) | — |
| `data-perm` | 10 | `chrome_action.rs`×1 | — | `set-permission` |
| `data-perm-kind` | 1 | — | 1 (`model.rs:1731`) | `revoke-site-permission` |
| `data-perm-origin` | 1 | — | 1 (`model.rs:1730`) | `revoke-site-permission` |
| `data-pip` | 4 | — | — | — |
| `data-profile` | 13 | `chrome_action.rs`×1 | 1 (`model.rs:1281`) | `set-profile` |
| `data-read-later-id` | — | — | 2 (`model.rs:2403`) | `read-later-delete`, `read-later-open` |
| `data-rs-tab` | 2 | `chrome_action.rs`×1 | — | `set-sidebar-tab` |
| `data-sc-index` | 1 | `chrome_action.rs`×1 | 1 (`model.rs:2437`) | `rebind-shortcut` |
| `data-section` | 11 | `chrome_action.rs`×1 | — | `set-settings-section` |
| `data-set` | 11 | — | — | — |
| `data-site` | 1 | — | 1 (`model.rs:1815`) | `clear-site-data` |
| `data-skin` | 6 | `chrome_action.rs`×1 | 1 (`model.rs:1287`) | `set-skin` |
| `data-spell-lang` | 1 | — | 1 (`model.rs:1767`) | `toggle-spell-language` |
| `data-sugg-idx` | — | — | 1 (`model.rs:2538`) | `omni-go` |
| `data-tab-ctx` | 15 | — | — | — |
| `data-tab-id` | — | `chrome_ui.rs`×1 | 12 (`model.rs:3006`) | `close-tab`, `select-tab`, `toggle-tab-subtree` |
| `data-testid` | 8 | — | — | — |
| `data-theme` | 1 | — | 1 (`model.rs:1273`) | — |
| `data-title` | 18 | — | — | — |
| `data-url` | 18 | — | — | — |
| `data-value` | 8 | `chrome_action.rs`×1 | — | `access-set-font` |
| `data-view` | 13 | `chrome_action.rs`×1 | 1 (`model.rs:1308`) | `show-view` |
| `data-ws` | 24 | — | — | — |
| `data-ws-id` | — | — | 10 (`model.rs:2288`) | `delete-workspace`, `rename-workspace`, `select-workspace`, `toggle-workspace-isolation` |

### D. Классы, которые пишет или ищет Rust

Разметку списков (вкладки, пространства, загрузки, история) Rust строит сам и сам ставит на неё классы; дизайн может их только стилизовать.

| Класс | Что делает Rust | Где |
|---|---|---|
| `active` | пишет, переключает | `model.rs:1419:1423:1428:1447…` |
| `af-row` | пишет | `model.rs:1853` |
| `allow` | ищет | `model.rs:2826` |
| `arc-actions` | пишет | `model.rs:2708` |
| `arc-card` | пишет | `model.rs:2678` |
| `arc-dismiss` | пишет | `model.rs:2721` |
| `arc-fav` | пишет | `model.rs:2691` |
| `arc-list` | ищет | `model.rs:2668` |
| `arc-restore` | пишет | `model.rs:2711` |
| `arc-row` | пишет | `model.rs:2681` |
| `arc-stripe` | пишет | `model.rs:2685` |
| `arc-text` | пишет | `model.rs:2696` |
| `arc-title` | пишет | `model.rs:2698` |
| `arc-url` | пишет | `model.rs:2702` |
| `bm-actions` | пишет | `model.rs:1612` |
| `bm-card` | пишет | `model.rs:1591` |
| `bm-fav` | пишет | `model.rs:1597` |
| `bm-grid` | ищет | `model.rs:1581` |
| `bm-title` | пишет | `model.rs:1602` |
| `bm-toolbar` | ищет | `model.rs:1576` |
| `bm-tree` | ищет | `model.rs:1556` |
| `bm-url` | пишет | `model.rs:1607` |
| `collapsed` | переключает | `model.rs:1323` |
| `container-stripe` | пишет, ищет | `model.rs:3195:3276` |
| `cp-empty` | пишет, ищет | `model.rs:1918:1924` |
| `cp-row` | пишет | `model.rs:1924` |
| `dd-icon` | пишет | `model.rs:1945` |
| `dd-row` | пишет | `model.rs:2536` |
| `dd-sub` | пишет | `model.rs:1955` |
| `dd-tag` | пишет | `model.rs:2558` |
| `dd-text` | пишет | `model.rs:1949` |
| `dd-title` | пишет | `model.rs:1951` |
| `deck-cf-fav` | пишет | `model.rs:3090` |
| `deck-cf-ft` | пишет | `model.rs:3114` |
| `deck-cf-hd` | пишет | `model.rs:3087` |
| `deck-cf-in` | пишет | `model.rs:3083` |
| `deck-cf-shot` | пишет | `model.rs:3105` |
| `deck-cf-tag` | пишет | `model.rs:3117` |
| `deck-cf-title` | пишет | `model.rs:3108` |
| `deck-cf-url` | пишет | `model.rs:3094` |
| `deck-cf-x` | пишет | `model.rs:3098` |
| `deck-fc-fav` | пишет | `model.rs:3009` |
| `deck-fc-title` | пишет | `model.rs:3014` |
| `deck-fc-x` | пишет | `model.rs:3020` |
| `deny` | ищет | `model.rs:2828` |
| `dl-actions` | пишет | `model.rs:2646` |
| `dl-card` | пишет | `model.rs:2612` |
| `dl-header` | ищет | `model.rs:2599` |
| `dl-icon` | пишет | `model.rs:2618` |
| `dl-list` | ищет | `model.rs:2602` |
| `dl-meta` | пишет | `model.rs:2628` |
| `dl-name` | пишет | `model.rs:2624` |
| `dl-progress-fill` | пишет | `model.rs:2638` |
| `dl-progress-track` | пишет | `model.rs:2636` |
| `dl-row` | пишет | `model.rs:2616` |
| `dlg-focus` | переключает | `model/dialog.rs:72:76` |
| `empty` | переключает | `model.rs:2153` |
| `error` | переключает | `model.rs:2578` |
| `fill` | переключает | `model/login_bar.rs:32` |
| `generate` | переключает | `model/login_bar.rs:33` |
| `group-stripe` | пишет, ищет | `model.rs:3187:3266` |
| `has-auth` | переключает | `model/dialog.rs:48` |
| `has-finished` | переключает | `model.rs:2600` |
| `has-input` | переключает | `model/dialog.rs:47` |
| `has-other` | переключает | `model/security.rs:38` |
| `has-time` | переключает | `model/security.rs:40` |
| `hbar-tab` | пишет, ищет | `model.rs:3392:3413` |
| `hbar-ws` | ищет | `model.rs:1342` |
| `hbar-ws-pill` | пишет | `model.rs:3466` |
| `hidden` | переключает | `model/update_bar.rs:59:62` |
| `hide` | переключает | `model.rs:2181` |
| `hist-actions` | пишет | `model.rs:1515` |
| `hist-day` | пишет | `model.rs:1467` |
| `hist-fav` | пишет | `model.rs:1489` |
| `hist-item` | пишет | `model.rs:1481` |
| `hist-time` | пишет | `model.rs:1505` |
| `hist-title` | пишет | `model.rs:1495` |
| `hist-url` | пишет | `model.rs:1499` |
| `hist-wrap` | ищет | `model.rs:1460` |
| `icon` | пишет | `model.rs:1546` |
| `insp-key` | пишет | `model.rs:2102` |
| `insp-val` | пишет | `model.rs:2108` |
| `lbl` | пишет | `model.rs:3352` |
| `loading` | переключает | `model.rs:1347` |
| `mini-open` | переключает | `model.rs:1415` |
| `no-cancel` | переключает | `model/dialog.rs:49` |
| `no-proceed` | переключает | `model/security.rs:39` |
| `on` | пишет, переключает | `model.rs:1651:1654:1742:1765…`; `model/update_bar.rs:65` |
| `open` | переключает | `model.rs:1432:1881:1905:1968…`; `model/dialog.rs:46` (+5) |
| `page-ctx-row` | пишет | `model.rs:2234` |
| `perm-actions` | ищет | `model.rs:2820` |
| `perm-row` | пишет, ищет | `model.rs:1715:2813` |
| `playing` | переключает | `model.rs:2146` |
| `pv-dot` | пишет | `model.rs:2368` |
| `pv-row` | пишет | `model.rs:2366` |
| `pv-text` | пишет | `model.rs:2371` |
| `pw-row` | пишет | `model.rs:1676` |
| `read` | пишет | `model.rs:2412` |
| `rebinding` | пишет | `model.rs:2435` |
| `rl-badge` | пишет | `model.rs:2412` |
| `rl-delete` | пишет | `model.rs:2416` |
| `rl-row` | пишет | `model.rs:2397` |
| `rl-text` | пишет | `model.rs:2399` |
| `sc-key` | пишет | `model.rs:2443` |
| `sc-label` | пишет | `model.rs:2439` |
| `sc-row` | пишет | `model.rs:2435` |
| `selected-allow` | переключает | `model.rs:2827` |
| `selected-deny` | переключает | `model.rs:2829` |
| `sep` | пишет | `model.rs:2234` |
| `set-main` | ищет | `model.rs:1635` |
| `set-nav` | ищет | `model.rs:1629` |
| `set-row` | пишет | `model.rs:1676` |
| `show` | переключает | `model.rs:2134:2193:2196:2780…` |
| `spell-lang-row` | пишет | `model.rs:1756` |
| `st-desc` | пишет | `model.rs:1684` |
| `st-text` | пишет | `model.rs:1678` |
| `st-title` | пишет | `model.rs:1680` |
| `tab-arrow` | пишет, ищет | `model.rs:3177:3255` |
| `tab-badge` | пишет, ищет | `model.rs:3212:3295` |
| `tab-close` | пишет, ищет | `model.rs:3218:3296` |
| `tab-title` | пишет | `model.rs:3206` |
| `tb-btn` | пишет | `model.rs:1522` |
| `thumb` | пишет | `model.rs:1769` |
| `toggle` | пишет | `model.rs:1765` |
| `translate-lang-row` | пишет | `model.rs:1788` |
| `tree-line` | пишет, ищет | `model.rs:3171:3246` |
| `tried` | переключает | `model.rs:2189` |
| `upd-check` | пишет | `model.rs:1689` |
| `v` | ищет | `model.rs:1974` |
| `ws-icon` | пишет | `model.rs:3346` |
| `ws-item` | пишет | `model.rs:3339` |
| `wsb-del` | пишет | `model.rs:2306` |
| `wsb-lock` | пишет | `model.rs:2292` |
| `wsb-name` | пишет | `model.rs:2286` |
| `wsb-ren` | пишет | `model.rs:2299` |
| `{}` | пишет | `model.rs:2366` |

### E. CSS-переменные

Те, что Rust пишет через `style`; остальное — внутренние переменные разметки.

| Переменная | Откуда пишет Rust | Определена в CSS (раз) | Использована в CSS (раз) |
|---|---|---|---|
| `--ws-color` | `model.rs:2277:3341:3469` | **нет** | 5 |

Определены в `<style>` (29): `--accent`, `--accent-soft`, `--blue-badge`, `--font-mono`, `--font-ui`, `--green`, `--orange`, `--overlay-bg`,
`--profile-label`, `--radius-lg`, `--radius-md`, `--radius-sm`, `--red-badge`, `--sidebar-w`, `--sidebar-w-collapsed`, `--space-1`,
`--space-2`, `--space-3`, `--space-4`, `--space-6`, `--stroke`, `--surface-0`, `--surface-1`, `--surface-2`,
`--tab-h`, `--text-primary`, `--text-secondary`, `--toolbar-h`, `--yellow`.

### F. Идентификаторы (`id`)

Всего 266, из них с прямой ссылкой `ids::…` в производственном коде — 160. `id` попадает в кодогенерацию, только если он есть в разметке. В рантайме привязки ищут узлы по `ids::…` через `find_by_id`; отсутствующий узел — пропущенная привязка, а не отказ хрома. Полный набор требует тест `resolves_every_id_on_the_real_asset` (`crates/chrome/src/lib.rs`): он проверяет `chrome.html`, другого документа не касается. «Rust пишет в узел» — эвристика по `crates/chrome/src`: ищет обращения `doc.find_by_id(ids::…)` и то, что делается с найденным узлом в теле условия, — имена атрибутов и классов, факт записи текста, запись детям (`doc.get(v).children`) и функции, которым узел передаётся. «—» при наличии ссылки — браузер находит узел или передаёт его дальше, сам в него не пишет; сейчас это `contentArea`, `contentAreaDeck`, `deckKeys`, `profileFrame`. Из них `contentArea` и `contentAreaDeck` — место страницы: рамку узла изымает из дерева хрома `take_content_area` (`crates/shell/src/chrome_ui.rs:1738`); `deckKeys` остаётся в дереве хрома, когда место страницы изымается (`SALVAGED_POPOVER_IDS`, `crates/shell/src/chrome_ui.rs:1694`); `profileFrame` — плавающая рамка окна (`crates/shell/src/chrome_float.rs:260`). «Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`.

| `id` | Строка в chrome.html | Тег | Константа | Ссылок в Rust | Rust пишет в узел | Для чего |
|---|---|---|---|---|---|---|
| `acColorsToggle` | 2278 | div | `ids::AC_COLORS_TOGGLE` | 1 | классы: `on` | Переключатель «Принудительные цвета» (специальные возможности) |
| `acCursorPills` | 2279 | div | `ids::AC_CURSOR_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера курсора мыши (специальные возможности) |
| `acFontPills` | 2270 | div | `ids::AC_FONT_PILLS` | 1 | через `find_descendants_by_class` | Варианты размера шрифта интерфейса (специальные возможности) |
| `acMotionToggle` | 2277 | div | `ids::AC_MOTION_TOGGLE` | 1 | классы: `on` | Переключатель «Уменьшить анимацию» (специальные возможности) |
| `accessOverlay` | 2262 | div | `ids::ACCESS_OVERLAY` | 3 | классы: `open` | Окно настроек специальных возможностей |
| `afDesc` | 1972 | div | `ids::AF_DESC` | 1 | текст | Пояснение в разделе настроек автозаполнения |
| `afList` | 1973 | div | `ids::AF_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых значений автозаполнения |
| `appFrame` | 1428 | div | `ids::APP_FRAME` | — | без привязки | — |
| `archivePanel` | 2102 | div | `ids::ARCHIVE_PANEL` | 1 | классы: `open` | Панель архива закрытых вкладок |
| `archiveToggleBtn` | 1741 | button | `ids::ARCHIVE_TOGGLE_BTN` | — | без привязки | — |
| `avatarBtn` | 1434 | div | `ids::AVATAR_BTN` | — | без привязки | — |
| `certOverlay` | 2207 | div | `ids::CERT_OVERLAY` | 3 | классы: `open`; через `find_descendant_by_class`, `find_descendant_by_tag`, `find_descendants_by_class` | Окно с ошибкой сертификата сайта |
| `chromeDeck` | 2365 | div | `ids::CHROME_DECK` | — | без привязки | — |
| `collapseIcon` | 1546 | use | `ids::COLLAPSE_ICON` | — | без привязки | — |
| `compatRow` | 1667 | div | `ids::COMPAT_ROW` | 1 | классы: `show` | Строка настроек совместимости |
| `compatText` | 1669 | div | `ids::COMPAT_TEXT` | 1 | текст | Надпись о числе исправлений совместимости для сайта |
| `contentArea` | 1753 | div | `ids::CONTENT_AREA` | 1 | — | Место, где показывается страница сайта |
| `contentAreaDeck` | 2379 | div | `ids::CONTENT_AREA_DECK` | 1 | — | Место, где показывается страница в оформлении «Колода» |
| `cpInput` | 2141 | input | `ids::CP_INPUT` | 1 | атрибуты: `value` | Поле ввода палитры команд |
| `cpList` | 2142 | div | `ids::CP_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список команд палитры |
| `cpOverlay` | 2139 | div | `ids::CP_OVERLAY` | 3 | классы: `open` | Подложка палитры команд |
| `deckCards` | 2375 | div | `ids::DECK_CARDS` | 2 | через `rebuild_deck_cards` | Карточки вкладок в обзоре «Колоды» |
| `deckCardsBtn` | 2370 | button | `ids::DECK_CARDS_BTN` | — | без привязки | — |
| `deckDock` | 2411 | div | `ids::DECK_DOCK` | — | без привязки | — |
| `deckFilm` | 2410 | div | `ids::DECK_FILM` | 1 | через `rebuild_deck_film` | Лента вкладок «Колоды» |
| `deckKeys` | 2380 | div | `ids::DECK_KEYS` | 1 | — | Панель «Горячие клавиши» в оформлении «Колода» (справочник клавиш) |
| `deckOmniInput` | 2369 | input | `ids::DECK_OMNI_INPUT` | 3 | атрибуты: `value` | Адресная строка «Колоды» |
| `deckStage` | 2374 | div | `ids::DECK_STAGE` | — | без привязки | — |
| `deckTop` | 2366 | div | `ids::DECK_TOP` | — | без привязки | — |
| `demoBar` | 1268 | div | `ids::DEMO_BAR` | 5 | классы: `mini-open`; через `collect_by_attr` | Демонстрационная панель: перетаскивается за шапку, форма задаётся признаком data-demo на body |
| `demoHeader` | 1269 | div | `ids::DEMO_HEADER` | — | без привязки | — |
| `demoSwitch` | 1276 | div | `ids::DEMO_SWITCH` | — | без привязки | — |
| `devtools` | 2042 | div | `ids::DEVTOOLS` | 2 | классы: `open` | Область инструментов разработчика |
| `devtoolsBtn` | 1745 | button | `ids::DEVTOOLS_BTN` | — | без привязки | — |
| `dialogAuth` | 1396 | div | `ids::DIALOG_AUTH` | — | без привязки | — |
| `dialogBox` | 1390 | div | `ids::DIALOG_BOX` | 2 | классы: `has-auth`, `has-input`, `no-cancel`, `open` | Диалоговое окно: вопрос или предупреждение |
| `dialogCancelBtn` | 1403 | button | `ids::DIALOG_CANCEL_BTN` | 1 | текст | Кнопка «Отмена» диалогового окна |
| `dialogInput` | 1395 | div | `ids::DIALOG_INPUT` | 1 | текст | Поле ввода в диалоговом окне |
| `dialogMessage` | 1393 | div | `ids::DIALOG_MESSAGE` | 1 | текст | Текст сообщения в диалоговом окне |
| `dialogOkBtn` | 1404 | button | `ids::DIALOG_OK_BTN` | 1 | текст | Кнопка «OK» диалогового окна |
| `dialogPass` | 1400 | div | `ids::DIALOG_PASS` | 1 | текст; классы: `dlg-focus` | Поле пароля в диалоге, где сайт просит логин и пароль |
| `dialogTitle` | 1393 | div | `ids::DIALOG_TITLE` | 1 | текст | Заголовок диалогового окна |
| `dialogUser` | 1398 | div | `ids::DIALOG_USER` | 1 | текст; классы: `dlg-focus` | Поле имени пользователя в диалоге, где сайт просит логин и пароль |
| `dlActions` | 2084 | div | `ids::DL_ACTIONS` | — | без привязки | — |
| `dlActive` | 2081 | div | `ids::DL_ACTIVE` | — | без привязки | — |
| `dlFill` | 2083 | div | `ids::DL_FILL` | — | без привязки | — |
| `dlMeta` | 2082 | div | `ids::DL_META` | — | без привязки | — |
| `dlToggleBtn` | 1742 | button | `ids::DL_TOGGLE_BTN` | — | без привязки | — |
| `downloadsPanel` | 2078 | div | `ids::DOWNLOADS_PANEL` | 3 | классы: `open` | Панель загрузок |
| `dt-console` | 2048 | div | `ids::DT_CONSOLE` | 1 | через `attach_child`, `remove_children_with_class` | Вкладка консоли инструментов разработчика |
| `dt-network` | 2058 | div | `ids::DT_NETWORK` | 1 | через `bind_net_rows` | Вкладка сети инструментов разработчика |
| `dtConsoleTitle` | 2044 | div | `ids::DT_CONSOLE_TITLE` | 1 | текст | Заголовок вкладки консоли |
| `dtNetworkTitle` | 2054 | div | `ids::DT_NETWORK_TITLE` | 1 | текст | Заголовок вкладки сети |
| `findBar` | 2032 | div | `ids::FIND_BAR` | 2 | классы: `open` | Панель поиска по странице |
| `findCount` | 2035 | span | `ids::FIND_COUNT` | 1 | текст; классы: `error` | Счётчик совпадений поиска: найдено и всего |
| `findFix` | 2034 | span | `ids::FIND_FIX` | 1 | классы: `open` | Кнопка «искать исходное» в поиске (различение «е» и «ё») |
| `findFixOriginal` | 2034 | a | `ids::FIND_FIX_ORIGINAL` | — | без привязки | — |
| `findFixText` | 2034 | span | `ids::FIND_FIX_TEXT` | 1 | текст | Текст кнопки «искать исходное» |
| `findInput` | 2033 | input | `ids::FIND_INPUT` | 1 | атрибуты: `value` | Поле поиска по странице |
| `fixAsk` | 1686 | div | `ids::FIX_ASK` | 1 | классы: `show` | Блок «Заработало?» после шагов исправления сайта |
| `fixAskText` | 1687 | div | `ids::FIX_ASK_TEXT` | 1 | текст | Вопрос «Заработало?» после исправления |
| `fixConfirm` | 1682 | div | `ids::FIX_CONFIRM` | 1 | классы: `show` | Подтверждение сброса данных сайта: «Сбросить и перезагрузить» и «Отмена» |
| `fixHandoff` | 1679 | button | `ids::FIX_HANDOFF` | 1 | классы: `tried` | Кнопка «Открыть в другом браузере» |
| `fixNoCache` | 1677 | button | `ids::FIX_NO_CACHE` | 1 | классы: `tried` | Кнопка «Обновить без кэша» |
| `fixNote` | 1690 | div | `ids::FIX_NOTE` | 1 | текст | Примечание под лесенкой «Сайт работает не так?» (текст ставит браузер) |
| `fixPanel` | 1674 | div | `ids::FIX_PANEL` | — | без привязки | — |
| `fixReport` | 1680 | button | `ids::FIX_REPORT` | — | без привязки | — |
| `fixReset` | 1678 | button | `ids::FIX_RESET` | 1 | классы: `tried` | Кнопка «Сбросить данные сайта» |
| `fixSteps` | 1676 | div | `ids::FIX_STEPS` | 1 | классы: `hide` | Шаги исправления сайта в лесенке «Сайт работает не так?» |
| `focusDone` | 2153 | div | `ids::FOCUS_DONE` | 1 | классы: `show` | Сообщение о завершении таймера фокуса |
| `focusTime` | 2149 | span | `ids::FOCUS_TIME` | 1 | текст | Время на таймере фокуса |
| `focusTimer` | 2147 | div | `ids::FOCUS_TIMER` | 1 | классы: `open` | Таймер фокуса (помодоро) |
| `focusToggle` | 2150 | button | `ids::FOCUS_TOGGLE` | — | без привязки | — |
| `focusToggleIcon` | 2150 | use | `ids::FOCUS_TOGGLE_ICON` | 1 | атрибуты: `href` | Значок кнопки включения фокуса |
| `hangBar` | 1376 | div | `ids::HANG_BAR` | 2 | классы: `open` | Панель «Страница не отвечает» |
| `hangMeta` | 1379 | div | `ids::HANG_META` | 1 | текст | Пояснение на панели «Страница не отвечает» |
| `hangReloadBtn` | 1384 | button | `ids::HANG_RELOAD_BTN` | — | без привязки | — |
| `hangStopBtn` | 1385 | button | `ids::HANG_STOP_BTN` | — | без привязки | — |
| `hangTitle` | 1379 | div | `ids::HANG_TITLE` | — | без привязки | — |
| `hangWaitBtn` | 1383 | button | `ids::HANG_WAIT_BTN` | — | без привязки | — |
| `hbarTabs` | 1572 | div | `ids::HBAR_TABS` | 3 | через `apply_hbar_tab_freeze`, `rebuild_hbar_tab_list` | Список вкладок при горизонтальной раскладке |
| `helpChip` | 1596 | div | `ids::HELP_CHIP` | 1 | классы: `show` | Чип «Сайт работает не так?» |
| `helpChipDismiss` | 1596 | button | `ids::HELP_CHIP_DISMISS` | — | без привязки | — |
| `helpChipOpen` | 1596 | button | `ids::HELP_CHIP_OPEN` | — | без привязки | — |
| `helpChipText` | 1596 | span | `ids::HELP_CHIP_TEXT` | 1 | текст | Текст чипа «Сайт работает не так?» |
| `histBanner` | 1812 | div | `ids::HIST_BANNER` | 1 | атрибуты: `style` | Предупреждение, что история в этой сессии не сохраняется |
| `i-back` | 1227 | symbol | `ids::I_BACK` | — | без привязки | — |
| `i-bell` | 1251 | symbol | `ids::I_BELL` | — | без привязки | — |
| `i-book` | 1235 | symbol | `ids::I_BOOK` | — | без привязки | — |
| `i-calendar` | 1252 | symbol | `ids::I_CALENDAR` | — | без привязки | — |
| `i-camera` | 1246 | symbol | `ids::I_CAMERA` | — | без привязки | — |
| `i-chevleft` | 1257 | symbol | `ids::I_CHEVLEFT` | — | без привязки | — |
| `i-chevright` | 1258 | symbol | `ids::I_CHEVRIGHT` | — | без привязки | — |
| `i-clock` | 1236 | symbol | `ids::I_CLOCK` | — | без привязки | — |
| `i-code` | 1255 | symbol | `ids::I_CODE` | — | без привязки | — |
| `i-copy` | 1250 | symbol | `ids::I_COPY` | — | без привязки | — |
| `i-down` | 1229 | symbol | `ids::I_DOWN` | — | без привязки | — |
| `i-download` | 1240 | symbol | `ids::I_DOWNLOAD` | — | без привязки | — |
| `i-ext` | 1249 | symbol | `ids::I_EXT` | — | без привязки | — |
| `i-folder` | 1243 | symbol | `ids::I_FOLDER` | — | без привязки | — |
| `i-fwd` | 1228 | symbol | `ids::I_FWD` | — | без привязки | — |
| `i-gear` | 1239 | symbol | `ids::I_GEAR` | — | без привязки | — |
| `i-grid` | 1244 | symbol | `ids::I_GRID` | — | без привязки | — |
| `i-list` | 1245 | symbol | `ids::I_LIST` | — | без привязки | — |
| `i-lock` | 1259 | symbol | `ids::I_LOCK` | — | без привязки | — |
| `i-menu` | 1253 | symbol | `ids::I_MENU` | — | без привязки | — |
| `i-mic` | 1247 | symbol | `ids::I_MIC` | — | без привязки | — |
| `i-moon` | 1242 | symbol | `ids::I_MOON` | — | без привязки | — |
| `i-panel` | 1254 | symbol | `ids::I_PANEL` | — | без привязки | — |
| `i-pause` | 1261 | symbol | `ids::I_PAUSE` | — | без привязки | — |
| `i-play` | 1260 | symbol | `ids::I_PLAY` | — | без привязки | — |
| `i-plus` | 1237 | symbol | `ids::I_PLUS` | — | без привязки | — |
| `i-printer` | 1263 | symbol | `ids::I_PRINTER` | — | без привязки | — |
| `i-reload` | 1230 | symbol | `ids::I_RELOAD` | — | без привязки | — |
| `i-search` | 1231 | symbol | `ids::I_SEARCH` | — | без привязки | — |
| `i-shield` | 1233 | symbol | `ids::I_SHIELD` | — | без привязки | — |
| `i-spark` | 1234 | symbol | `ids::I_SPARK` | — | без привязки | — |
| `i-star` | 1232 | symbol | `ids::I_STAR` | — | без привязки | — |
| `i-sun` | 1241 | symbol | `ids::I_SUN` | — | без привязки | — |
| `i-tabicon` | 1256 | symbol | `ids::I_TABICON` | — | без привязки | — |
| `i-translate` | 1262 | symbol | `ids::I_TRANSLATE` | — | без привязки | — |
| `i-trash` | 1248 | symbol | `ids::I_TRASH` | — | без привязки | — |
| `i-x` | 1238 | symbol | `ids::I_X` | — | без привязки | — |
| `infoPanel` | 1327 | div | `ids::INFO_PANEL` | 4 | классы: `open` | Панель подробностей (демонстрационная) |
| `inspHint` | 2072 | div | `ids::INSP_HINT` | 1 | текст | Подсказка инспектора |
| `inspLabel` | 2070 | div | `ids::INSP_LABEL` | 1 | текст | Заголовок инспектора |
| `inspNet` | 2074 | div | `ids::INSP_NET` | 1 | через `bind_net_rows` | Список сетевых запросов страницы в инспекторе |
| `inspNode` | 2071 | div | `ids::INSP_NODE` | 1 | текст | Узел, выбранный в инспекторе |
| `inspPanel` | 2062 | div | `ids::INSP_PANEL` | 2 | классы: `open` | Панель инспектора |
| `inspPos` | 2063 | span | `ids::INSP_POS` | 1 | текст | Заголовок панели инспектора |
| `inspRows` | 2073 | div | `ids::INSP_ROWS` | 1 | через `attach_child`, `remove_children_with_class` | Строки свойств выбранного элемента в инспекторе |
| `inspTabComputed` | 2067 | button | `ids::INSP_TAB_COMPUTED` | 1 | классы: `active` | Вкладка «Computed» инспектора |
| `inspTabElements` | 2065 | button | `ids::INSP_TAB_ELEMENTS` | 1 | классы: `active` | Вкладка «Elements» инспектора |
| `inspTabNetwork` | 2068 | button | `ids::INSP_TAB_NETWORK` | 1 | классы: `active` | Вкладка «Network» инспектора |
| `inspTabStyles` | 2066 | button | `ids::INSP_TAB_STYLES` | 1 | классы: `active` | Вкладка «Styles» инспектора |
| `lockBtn` | 1593 | button | `ids::LOCK_BTN` | — | без привязки | — |
| `loginBar` | 1348 | div | `ids::LOGIN_BAR` | 2 | классы: `fill`, `generate`, `open` | Панель предложения сохранить пароль |
| `loginGenBtn` | 1355 | button | `ids::LOGIN_GEN_BTN` | — | без привязки | — |
| `loginMeta` | 1351 | div | `ids::LOGIN_META` | 1 | текст | Пояснение на панели сохранения пароля |
| `loginNeverBtn` | 1357 | button | `ids::LOGIN_NEVER_BTN` | 1 | текст | Кнопка «Никогда для этого сайта» при сохранении пароля |
| `loginNextBtn` | 1356 | button | `ids::LOGIN_NEXT_BTN` | — | без привязки | — |
| `loginSaveBtn` | 1358 | button | `ids::LOGIN_SAVE_BTN` | 1 | текст | Кнопка «Сохранить» пароль |
| `loginTitle` | 1351 | div | `ids::LOGIN_TITLE` | 1 | текст | Заголовок панели сохранения пароля |
| `mediaBar` | 1363 | div | `ids::MEDIA_BAR` | 2 | классы: `open` | Панель воспроизведения медиа |
| `mediaHideBtn` | 1370 | button | `ids::MEDIA_HIDE_BTN` | — | без привязки | — |
| `mediaInstallBtn` | 1371 | button | `ids::MEDIA_INSTALL_BTN` | 1 | текст | Кнопка установки кодека для медиа (текст ставит браузер) |
| `mediaMeta` | 1366 | div | `ids::MEDIA_META` | 1 | текст | Пояснение на панели медиа |
| `mediaTitle` | 1366 | div | `ids::MEDIA_TITLE` | 1 | текст | Заголовок панели медиа |
| `networkPanel` | 2052 | div | `ids::NETWORK_PANEL` | 2 | классы: `open` | Панель сети инструментов разработчика |
| `noProxyBtn` | 1658 | button | `ids::NO_PROXY_BTN` | 1 | текст | Кнопка «Напрямую» — открыть сайт в обход прокси |
| `noProxyPresetBtn` | 1665 | button | `ids::NO_PROXY_PRESET_BTN` | — | без привязки | — |
| `noProxyPresetRow` | 1660 | div | `ids::NO_PROXY_PRESET_ROW` | 1 | классы: `show` | Строка «Пресеты «напрямую»» в настройках с кнопкой «Добавить»; видна, только когда прокси настроен |
| `noProxyRow` | 1653 | div | `ids::NO_PROXY_ROW` | 1 | классы: `show` | Строка настройки «напрямую» (без прокси) |
| `noteComment` | 2201 | div | `ids::NOTE_COMMENT` | 1 | текст | Поле комментария к заметке |
| `noteOverlay` | 2192 | div | `ids::NOTE_OVERLAY` | 2 | классы: `open` | Окно заметки о фрагменте страницы |
| `noteSel` | 2200 | blockquote | `ids::NOTE_SEL` | 1 | текст | Выделенный фрагмент страницы в заметке |
| `noteUrl` | 2199 | div | `ids::NOTE_URL` | 1 | текст | Адрес страницы в заметке |
| `omniDropdown` | 1605 | div | `ids::OMNI_DROPDOWN` | 1 | классы: `open`; через `attach_child`, `remove_children_with_class` | Выпадающий список подсказок адресной строки |
| `omniInput` | 1594 | input | `ids::OMNI_INPUT` | 3 | атрибуты: `value` | Адресная строка: поиск или адрес |
| `omniWarn` | 1603 | div | `ids::OMNI_WARN` | 1 | классы: `show`; через `append_text`, `attach_child` | Предупреждение об омоглифах в адресе |
| `pageCtxMenu` | 2175 | div | `ids::PAGE_CTX_MENU` | 2 | классы: `open`; атрибуты: `style`; через `attach_child`, `remove_children_with_class` | Меню страницы по правой кнопке |
| `pageTitle` | 1783 | h1 | `ids::PAGE_TITLE` | — | без привязки | — |
| `pageUrl` | 1782 | div | `ids::PAGE_URL` | — | без привязки | — |
| `permDesc` | 1979 | div | `ids::PERM_DESC` | 1 | текст | Пояснение в разделе разрешений сайтов |
| `permDomain` | 1692 | span | `ids::PERM_DOMAIN` | 1 | текст | Адрес сайта в поповере разрешений |
| `permList` | 1980 | div | `ids::PERM_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список разрешений сайта |
| `permPopover` | 1633 | div | `ids::PERM_POPOVER` | 2 | классы: `open`; детям — текст, классы: `show` | Поповер разрешений сайта |
| `pipCard` | 2178 | div | `ids::PIP_CARD` | 2 | классы: `open`, `playing`; атрибуты: `style` | Карточка «картинка-в-картинке» |
| `pipClose` | 2182 | button | `ids::PIP_CLOSE` | — | без привязки | — |
| `pipHeader` | 2180 | div | `ids::PIP_HEADER` | — | без привязки | — |
| `pipPlay` | 2184 | button | `ids::PIP_PLAY` | — | без привязки | — |
| `pipPoster` | 2179 | img | `ids::PIP_POSTER` | 1 | классы: `empty`; атрибуты: `src` | Кадр видео в «картинке-в-картинке» |
| `pipTitle` | 2181 | div | `ids::PIP_TITLE` | 1 | текст | Заголовок «картинки-в-картинке» |
| `popupBtn` | 1598 | button | `ids::POPUP_BTN` | 1 | классы: `show` | Кнопка «Всплывающее окно заблокировано» |
| `popupLabel` | 1598 | span | `ids::POPUP_LABEL` | 1 | текст | Число заблокированных всплывающих окон |
| `printBgCheck` | 2313 | input | `ids::PRINT_BG_CHECK` | 1 | атрибуты: `checked` | Флажок «Фон и графика» в диалоге печати |
| `printOrientationSelect` | 2311 | select | `ids::PRINT_ORIENTATION_SELECT` | 1 | детям — атрибуты: `selected` | Выбор ориентации в диалоге печати |
| `printOverlay` | 2292 | div | `ids::PRINT_OVERLAY` | 3 | классы: `open` | Диалог печати |
| `privacyPanel` | 2126 | div | `ids::PRIVACY_PANEL` | 2 | классы: `open` | Панель приватности |
| `profileFrame` | 1424 | div | `ids::PROFILE_FRAME` | 3 | — | Рамка окна, окрашенная по профилю |
| `profileMenu` | 1439 | div | `ids::PROFILE_MENU` | 1 | классы: `open`; через `find_descendants_by_class` | Меню профилей |
| `profileMenuH` | 1557 | div | `ids::PROFILE_MENU_H` | 1 | классы: `open`; через `find_descendants_by_class` | Меню профилей при горизонтальной раскладке |
| `profileName` | 1436 | div | `ids::PROFILE_NAME` | — | без привязки | — |
| `profileNameH` | 1556 | span | `ids::PROFILE_NAME_H` | — | без привязки | — |
| `profileSub` | 1437 | div | `ids::PROFILE_SUB` | — | без привязки | — |
| `pvAllowed` | 2128 | span | `ids::PV_ALLOWED` | 1 | текст | Число разрешённых запросов в панели приватности |
| `pvBlocked` | 2128 | span | `ids::PV_BLOCKED` | 1 | текст | Число заблокированных запросов в панели приватности |
| `pvList` | 2129 | div | `ids::PV_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список запросов в панели приватности |
| `pvPosition` | 2128 | span | `ids::PV_POSITION` | 1 | текст | Указатель прокрутки списка запросов в панели приватности: «показано/всего»; пуст, когда список помещается целиком |
| `pwDesc` | 1966 | div | `ids::PW_DESC` | 1 | текст | Пояснение в разделе сохранённых паролей |
| `pwList` | 1967 | div | `ids::PW_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сохранённых паролей |
| `readLaterPanel` | 2133 | div | `ids::READ_LATER_PANEL` | 2 | классы: `open` | Панель «Читать позже» |
| `rightSidebar` | 2332 | div | `ids::RIGHT_SIDEBAR` | 1 | классы: `open`; через `find_descendant_by_class` | Правая боковая панель |
| `rlList` | 2135 | div | `ids::RL_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список страниц «Читать позже» |
| `rlTitle` | 2134 | span | `ids::RL_TITLE` | 1 | текст | Заголовок панели «Читать позже» |
| `rsBodyAi` | 2342 | div | `ids::RS_BODY_AI` | 1 | атрибуты: `style` | Область переписки с ИИ в правой панели |
| `rsBodyWeb` | 2347 | div | `ids::RS_BODY_WEB` | 1 | атрибуты: `style` | Область веб-результатов в правой панели (по умолчанию скрыта) |
| `rsTitle` | 2335 | div | `ids::RS_TITLE` | 1 | текст | Заголовок правой панели |
| `sbSectionLabel` | 1464 | div | `ids::SB_SECTION_LABEL` | — | без привязки | — |
| `sbTabs` | 1463 | div | `ids::SB_TABS` | 2 | через `rebuild_tab_list` | Список вкладок в сайдбаре |
| `scList` | 2252 | div | `ids::SC_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список сочетаний клавиш |
| `securityBackBtn` | 1419 | button | `ids::SECURITY_BACK_BTN` | — | без привязки | — |
| `securityBox` | 1409 | div | `ids::SECURITY_BOX` | 2 | классы: `has-other`, `has-time`, `no-proceed`, `open` | Окно предупреждения безопасности сайта |
| `securityDetail` | 1412 | div | `ids::SECURITY_DETAIL` | 1 | текст | Подробности предупреждения безопасности |
| `securityMessage` | 1412 | div | `ids::SECURITY_MESSAGE` | 1 | текст | Сообщение предупреждения безопасности |
| `securityOtherAnyBtn` | 1417 | button | `ids::SECURITY_OTHER_ANY_BTN` | — | без привязки | — |
| `securityOtherBtn` | 1416 | button | `ids::SECURITY_OTHER_BTN` | — | без привязки | — |
| `securityProceedBtn` | 1415 | button | `ids::SECURITY_PROCEED_BTN` | 1 | текст | Кнопка перехода на сайт вопреки предупреждению |
| `securityTimeBtn` | 1418 | button | `ids::SECURITY_TIME_BTN` | — | без привязки | — |
| `securityTitle` | 1412 | div | `ids::SECURITY_TITLE` | 1 | текст | Заголовок предупреждения безопасности |
| `setLayoutLabel` | 1950 | span | `ids::SET_LAYOUT_LABEL` | 1 | текст | Надпись текущей раскладки вкладок: «Вертикальные» или «Горизонтальные» |
| `shieldBtn` | 1600 | button | `ids::SHIELD_BTN` | — | без привязки | — |
| `shieldSiteRow` | 1639 | div | `ids::SHIELD_SITE_ROW` | — | без привязки | — |
| `shieldSiteState` | 1642 | div | `ids::SHIELD_SITE_STATE` | 1 | текст | Состояние щитов для сайта |
| `shieldSiteToggle` | 1644 | div | `ids::SHIELD_SITE_TOGGLE` | 1 | классы: `on` | Переключатель щитов для текущего сайта |
| `shieldStats` | 1634 | div | `ids::SHIELD_STATS` | — | без привязки | — |
| `shieldTabOnceBtn` | 1651 | button | `ids::SHIELD_TAB_ONCE_BTN` | 1 | текст | Кнопка «Отключить» щиты на один раз для вкладки |
| `shieldTabOnceRow` | 1646 | div | `ids::SHIELD_TAB_ONCE_ROW` | 1 | классы: `show` | Строка «щиты на один раз» в настройках |
| `shortcutsOverlay` | 2244 | div | `ids::SHORTCUTS_OVERLAY` | 3 | классы: `open` | Окно со списком сочетаний клавиш |
| `sidebar` | 1432 | aside | `ids::SIDEBAR` | 1 | классы: `collapsed` | Сайдбар с вкладками |
| `siteDataBtn` | 1983 | button | `ids::SITE_DATA_BTN` | 1 | атрибуты: `data-site` | Кнопка удаления данных сайта |
| `siteDataDesc` | 1982 | div | `ids::SITE_DATA_DESC` | — | без привязки | — |
| `siteDataSite` | 1983 | div | `ids::SITE_DATA_SITE` | 1 | текст | Адрес сайта в списке данных сайтов |
| `siteLogo` | 1777 | div | `ids::SITE_LOGO` | — | без привязки | — |
| `spellDesc` | 1988 | div | `ids::SPELL_DESC` | 1 | текст | Пояснение в разделе орфографии |
| `spellLangList` | 1992 | div | `ids::SPELL_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков проверки орфографии |
| `spellToggle` | 1989 | div | `ids::SPELL_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять орфографию» |
| `statAds` | 1636 | span | `ids::STAT_ADS` | — | без привязки | — |
| `statFp` | 1637 | span | `ids::STAT_FP` | — | без привязки | — |
| `statTrackers` | 1635 | span | `ids::STAT_TRACKERS` | 1 | текст | Счётчик заблокированных трекеров |
| `tabCtxClose` | 2158 | button | `ids::TAB_CTX_CLOSE` | — | без привязки | — |
| `tabCtxCloseOthers` | 2165 | button | `ids::TAB_CTX_CLOSE_OTHERS` | — | без привязки | — |
| `tabCtxCloseRight` | 2166 | button | `ids::TAB_CTX_CLOSE_RIGHT` | — | без привязки | — |
| `tabCtxDuplicate` | 2157 | button | `ids::TAB_CTX_DUPLICATE` | — | без привязки | — |
| `tabCtxMenu` | 2156 | div | `ids::TAB_CTX_MENU` | 2 | классы: `open`; атрибуты: `style` | Меню вкладки по правой кнопке |
| `tabCtxNewGroup` | 2161 | button | `ids::TAB_CTX_NEW_GROUP` | — | без привязки | — |
| `tabCtxNewWindow` | 2160 | button | `ids::TAB_CTX_NEW_WINDOW` | — | без привязки | — |
| `tabCtxOther` | 2168 | button | `ids::TAB_CTX_OTHER` | — | без привязки | — |
| `tabCtxOtherCalls` | 2171 | button | `ids::TAB_CTX_OTHER_CALLS` | — | без привязки | — |
| `tabCtxOtherCrypto` | 2169 | button | `ids::TAB_CTX_OTHER_CRYPTO` | — | без привязки | — |
| `tabCtxOtherDrm` | 2170 | button | `ids::TAB_CTX_OTHER_DRM` | — | без привязки | — |
| `tabCtxPin` | 2159 | button | `ids::TAB_CTX_PIN` | 1 | текст | Пункт «Закрепить» в меню вкладки |
| `tabCtxRenameGroup` | 2164 | button | `ids::TAB_CTX_RENAME_GROUP` | — | без привязки | — |
| `tabCtxReopen` | 2167 | button | `ids::TAB_CTX_REOPEN` | — | без привязки | — |
| `tabCtxToggleGroup` | 2162 | button | `ids::TAB_CTX_TOGGLE_GROUP` | 1 | текст | Пункт «Свернуть или развернуть группу» в меню вкладки |
| `tabCtxUngroup` | 2163 | button | `ids::TAB_CTX_UNGROUP` | — | без привязки | — |
| `themeBtn` | 1299 | button | `ids::THEME_BTN` | — | без привязки | — |
| `translateLangList` | 2001 | div | `ids::TRANSLATE_LANG_LIST` | 1 | через `attach_child`, `remove_children_with_class` | Список языков перевода |
| `translateModel` | 1998 | div | `ids::TRANSLATE_MODEL` | 1 | текст | Поле модели перевода |
| `updAutoToggle` | 1893 | div | `ids::UPD_AUTO_TOGGLE` | 1 | классы: `on` | Переключатель «Проверять обновления автоматически» |
| `updCheckStatus` | 1894 | div | `ids::UPD_CHECK_STATUS` | 1 | текст | Строка версии и проверки обновлений |
| `updDownloadBtn` | 1342 | button | `ids::UPD_DOWNLOAD_BTN` | 1 | классы: `hidden` | Кнопка «Скачать» обновление |
| `updMeta` | 1338 | div | `ids::UPD_META` | 1 | текст | Пояснение на панели обновления |
| `updRestartBtn` | 1343 | button | `ids::UPD_RESTART_BTN` | 1 | классы: `hidden` | Кнопка «Перезапустить и обновить» |
| `updTitle` | 1338 | div | `ids::UPD_TITLE` | 1 | текст | Заголовок панели обновления |
| `updateBar` | 1335 | div | `ids::UPDATE_BAR` | 2 | классы: `open` | Панель обновления браузера |
| `view-bookmarks` | 1839 | div | `ids::VIEW_BOOKMARKS` | 2 | классы: `active` | Вид «Закладки» |
| `view-history` | 1810 | div | `ids::VIEW_HISTORY` | 2 | классы: `active` | Вид «История» |
| `view-newtab` | 1756 | div | `ids::VIEW_NEWTAB` | — | без привязки | — |
| `view-page` | 1774 | div | `ids::VIEW_PAGE` | 1 | классы: `active` | Вид «Страница» |
| `view-settings` | 1868 | div | `ids::VIEW_SETTINGS` | 2 | классы: `active` | Вид «Настройки» |
| `workspaceBar` | 2120 | div | `ids::WORKSPACE_BAR` | 2 | классы: `open` | Панель пространств |
| `wsbChips` | 2121 | div | `ids::WSB_CHIPS` | 1 | через `reconcile_row_list` | Строка пространств (чипы) |
| `zenBtn` | 1746 | button | `ids::ZEN_BTN` | — | без привязки | — |
| `zoomBtn` | 1597 | button | `ids::ZOOM_BTN` | 1 | классы: `show` | Кнопка масштаба страницы; клик сбрасывает масштаб |
| `zoomLabel` | 1597 | span | `ids::ZOOM_LABEL` | 1 | текст | Надпись масштаба страницы |

### G. Модель (`crates/chrome/src`)

`bind_model` отражает эти структуры в DOM до каждой раскладки хрома.

**`ChromeIdError`** (struct, `lib.rs:44`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `&'static str` | The missing element id (one of the `ids::*` constants). |

**`ChromeDialogModel`** (struct, `model/dialog.rs:13`)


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

**`ChromeAuthModel`** (struct, `model/dialog.rs:35`)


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

**`ChromeModel`** (struct, `model.rs:51`)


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
| `tabs` | `Vec<ChromeTabModel>` | Open tabs, in strip order. |
| `workspaces` | `Vec<ChromeWorkspaceModel>` | Workspaces shown in the sidebar switcher. |
| `workspace_bar_open` | `bool` | `true` shows `#workspaceBar` (UX-CHROME-PANELS) — mirrors `WorkspacePanel::visible`. |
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
| `control_panel` | `ChromeControlPanelModel` | `#demoBar` floating control panel snapshot (CC-18). |
| `update` | `ChromeUpdateModel` | `#updateBar` + settings "Обновления" snapshot (UPD-9). |
| `login_offer` | `ChromeLoginOfferModel` | `#loginBar` «сохранить пароль?» (UX-PASSWORDS). |
| `media_bar` | `ChromeMediaBarModel` | `#mediaBar` «для видео нужен компонент ОС» (COMPAT-MEDIA-OSDEC-WIN-BAR). |
| `hang_bar` | `ChromeHangBarModel` | `#hangBar` «страница не отвечает» (COMPAT-HANG). |
| `dialog` | `ChromeDialogModel` | `#dialogBox` — `alert`/`confirm`/`prompt` страницы (UX-DIALOGS). |
| `security` | `ChromeSecurityModel` | `#securityBox` — ошибка сертификата / вредоносный сайт (UX-SECURITY-UI). |

**`ChromeControlPanelModel`** (struct, `model.rs:227`)


| Элемент | Тип | Описание |
|---|---|---|
| `shape` | `ControlPanelShape` | Active `#demoSwitch` layout form — bound to `body[data-demo]` plus |
| `mini_open` | `bool` | `true` shows the expanded card even in [`ControlPanelShape::Mini`] |
| `info_open` | `bool` | `true` shows `#infoPanel` (`.open`). |

**`ControlPanelShape`** (enum, `model.rs:242`)


| Элемент | Данные | Описание |
|---|---|---|
| `Card` | — | Вертикальная карточка с подписями групп (bottom-left, default). |
| `Compact` | — | Узкая, без подписей. |
| `Bar` | — | Горизонтальная полоса, сверху по центру. |
| `Dock` | — | Высокий вертикальный рейл у правого края. |
| `Grid` | — | Кнопки группами по сетке 2×N. |
| `Wide` | — | Широкая, две колонки, снизу по центру. |
| `Mini` | — | Свёрнута в пилюлю (bottom-right); [`ChromeControlPanelModel::mini_open`] |

**`ChromeContentView`** (enum, `model.rs:296`)


| Элемент | Данные | Описание |
|---|---|---|
| `Page` | — | The active tab's page — `#view-page`. |
| `History` | — | `#view-history`. |
| `Bookmarks` | — | `#view-bookmarks`. |
| `Settings` | — | `#view-settings`. |

**`ChromeHistoryModel`** (struct, `model.rs:310`)


| Элемент | Тип | Описание |
|---|---|---|
| `banner` | `bool` | `true` shows `#histBanner` (mirrors the legacy DS-16 "Anonymous, |
| `rows` | `Vec<ChromeHistoryRow>` | Day-group headers and entry rows, in display order — mirrors |

**`ChromeHistoryRow`** (enum, `model.rs:323`)


| Элемент | Данные | Описание |
|---|---|---|
| `Group` | `String)` | A `.hist-day` date-group label (e.g. `"Сегодня"`). |
| `Entry` | `{` | A `.hist-item` entry. Since BUG-422 |

**`ChromeBookmarksModel`** (struct, `model.rs:344`)


| Элемент | Тип | Описание |
|---|---|---|
| `folders` | `Vec<ChromeBookmarkFolderModel>` | `.bm-tree` folder rows, in display order — `"Все закладки"` (the |
| `title` | `String` | `.bm-toolbar .title` — the active folder's display name. |
| `cards` | `Vec<ChromeBookmarkCardModel>` | `.bm-grid` cards, in `BookmarkPanel::visible_entries()` order. |

**`ChromeBookmarkFolderModel`** (struct, `model.rs:359`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Folder label (`"Все закладки"` for the root/no-filter entry). |
| `active` | `bool` | `true` for the currently selected filter — adds `.active`. |
| `filter` | `Option<String>` | The `BookmarkPanel::selected_folder` value this row sets when clicked |

**`ChromeBookmarkCardModel`** (struct, `model.rs:376`)


| Элемент | Тип | Описание |
|---|---|---|
| `fav_letter` | `String` | `.bm-fav` single-letter fallback (first letter of `title`/`url`). |
| `title` | `String` | `.bm-title`. |
| `url` | `String` | `.bm-url`. |

**`ChromeSettingsModel`** (struct, `model.rs:402`)


| Элемент | Тип | Описание |
|---|---|---|
| `active_section` | `String` | `data-section`/`data-set` slug of the active `.set-nav` tab / |
| `ad_block_on` | `bool` | `SettingsPanel::draft.shields_enabled` — binds the "Блокировать |
| `fingerprint_on` | `bool` | `SettingsPanel::draft.fingerprint_mode != "off"` — binds the |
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

**`ChromeRightSidebarModel`** (struct, `model.rs:447`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows `#rightSidebar` — mirrors `AiPanel::visible \|\| |
| `tab` | `ChromeSidebarTab` | Which tab is active. |

**`ChromeSidebarTab`** (enum, `model.rs:457`)


| Элемент | Данные | Описание |
|---|---|---|
| `Ai` | — | AI assistant chat — `#rsBodyAi`. |
| `Web` | — | Embedded web widget — `#rsBodyWeb`. Its content is a real secondary |

**`ChromeDropdownModel`** (struct, `model.rs:470`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the dropdown — mirrors the legacy gate |
| `suggestions` | `Vec<ChromeSuggestionModel>` | Suggestion rows, in display order. |

**`ChromeSuggestionModel`** (struct, `model.rs:486`)


| Элемент | Тип | Описание |
|---|---|---|
| `idx` | `usize` | Round-trips through `data-sugg-idx` so a click on the rebuilt row can |
| `label` | `String` | Main text (`.dd-title`). |
| `sub_label` | `String` | Secondary text (`.dd-sub`). |
| `color` | `String` | `#RRGGBB` accent for the `.dd-icon` swatch background. |
| `tag` | `String` | Suggestion-kind label shown right-aligned in the row (`.dd-tag`, |

**`ChromeFindModel`** (struct, `model.rs:505`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the bar — mirrors `FindState::is_open()`. |
| `value` | `String` | Written into `#findInput`'s `value` attribute. |
| `count_label` | `String` | Written into `#findCount`'s text (e.g. `"2/5"` or `"0/0"`). |
| `error` | `bool` | `true` when `count_label` is `"ERR"` (invalid regex pattern) — toggles |
| `layout_fix` | `String` | UX-LAYOUT-FIX: запрос, найденный после перевода раскладки (`привет`); |

**`ChromeDownloadModel`** (struct, `model.rs:528`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `u32` | Round-trips through `data-dl-id` (`DownloadId`, opaque here). |
| `ext_label` | `String` | Uppercase extension badge text (`.dl-icon`), e.g. `"PDF"`. |
| `name` | `String` | File name (`.dl-name`). |
| `meta` | `String` | Size/status line (`.dl-meta`), e.g. `"2.1 MB — идёт загрузка…"`. |
| `progress_fraction` | `Option<f32>` | `Some(fraction)` shows a `.dl-progress-track`/`.dl-progress-fill` bar |
| `actions` | `Vec<ChromeDownloadAction>` | Buttons under the card (`.dl-actions`): Open + Reveal for finished |

**`ChromeDownloadAction`** (enum, `model.rs:548`)


| Элемент | Данные | Описание |
|---|---|---|
| `Open` | — | Open the file (`data-dl="open"`). |
| `Reveal` | — | Reveal the file in the OS file manager (`data-dl="reveal"`). |
| `Cancel` | — | Cancel the transfer (`data-dl="cancel"`). |

**`ChromeArchiveEntryModel`** (struct, `model.rs:589`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `usize` | Round-trips through `data-archive-id` (`ArchivedTab::id`, opaque |
| `fav_letter` | `String` | `.arc-fav` single-letter fallback (first letter of `title`), mirroring |
| `title` | `String` | `.arc-title`. |
| `url` | `String` | `.arc-url`. |
| `container_color` | `Option<String>` | `#RRGGBB` accent for the `.arc-stripe` left-edge strip — the caller |

**`ChromePaletteModel`** (struct, `model.rs:610`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CommandPalette::visible`. |
| `query` | `String` | Written into `#cpInput`'s `value` attribute. |
| `results` | `Vec<ChromePaletteResultModel>` | Result rows, in ranked order (already capped to the same |

**`ChromePaletteResultModel`** (struct, `model.rs:629`)


| Элемент | Тип | Описание |
|---|---|---|
| `label` | `String` | Main text (`.dd-title`) — command name or bookmark/history title. |
| `sub_label` | `String` | Secondary text (`.dd-sub`) — keyboard shortcut for commands, URL for |
| `selected` | `bool` | `true` for the keyboard-highlighted row — since the design has no |
| `index` | `usize` | Index into the palette's *filtered* list (scroll offset included) — |

**`ChromeCertModel`** (struct, `model.rs:658`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `CertPanel::visible`. |
| `title` | `String` | `<h3>` title text, e.g. `"Сертификат — example.com"`. |
| `rows` | `[String; 6]` | The 6 `.cert-row` values, in the design's fixed document order: |
| `fingerprint` | `String` | `.cert-fp` text. |

**`ChromeShortcutRowModel`** (struct, `model.rs:672`)


| Элемент | Тип | Описание |
|---|---|---|
| `index` | `usize` | Index into `ShortcutsPanel::rows` — written to `data-sc-index` so a |
| `label` | `String` | Action label, e.g. `"Перезагрузить"`. |
| `binding` | `String` | Binding badge, e.g. `"Ctrl+R"`, or the rebind prompt. |
| `rebinding` | `bool` | `true` while this row awaits a new keypress. |

**`ChromeShortcutsModel`** (struct, `model.rs:689`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `ShortcutsPanel::visible`. |
| `rows` | `Vec<ChromeShortcutRowModel>` | Rows rendered into `#scList`. |

**`ChromeConsoleLineModel`** (struct, `model.rs:698`)


| Элемент | Тип | Описание |
|---|---|---|
| `level` | `u8` | `0` log, `1` warn, `2` error — same encoding as the JS runtime's |
| `text` | `String` | Message text. |

**`ChromeConsoleModel`** (struct, `model.rs:711`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ConsolePanel::visible`. |
| `total` | `usize` | Number of stored messages (shown in the tab title). |
| `lines` | `Vec<ChromeConsoleLineModel>` | Lines rendered into `#dt-console`, oldest first. |

**`ChromeNetworkRowModel`** (struct, `model.rs:722`)


| Элемент | Тип | Описание |
|---|---|---|
| `method` | `String` | HTTP method. |
| `status` | `String` | Status text: numeric code, `blocked`, failure stage or `…`. |
| `status_class` | `u8` | `2`/`3`/`4` pick the `.status-badge` colour (2xx / 3xx / 4xx-5xx, |
| `time` | `String` | Timing text (`123 ms`, `…`, `—`). |
| `url` | `String` | Request URL (the chrome clips it with CSS). |
| `blocked` | `bool` | Request was blocked by the shields. |
| `failed` | `bool` | Request failed at the network level. |

**`ChromeNetworkModel`** (struct, `model.rs:745`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `NetworkPanel::visible`. |
| `total` | `usize` | Number of recorded requests (shown in the tab title). |
| `rows` | `Vec<ChromeNetworkRowModel>` | Rows rendered into `#dt-network`. |

**`ChromeFocusModel`** (struct, `model.rs:756`)


| Элемент | Тип | Описание |
|---|---|---|
| `active` | `bool` | `true` shows the pill — focus mode is engaged. |
| `running` | `bool` | `true` while the countdown runs (pause icon); `false` shows play. |
| `finished` | `bool` | Session complete: shows the `#focusDone` banner. |
| `label` | `String` | Remaining time as `MM:SS`. |

**`ChromePipModel`** (struct, `model.rs:769`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the card. |
| `x` | `f32` | Left edge in window CSS px. |
| `y` | `f32` | Top edge in window CSS px. |
| `playing` | `bool` | Nominally playing — the centre button shows pause bars, else a triangle. |
| `title` | `String` | Title-bar text; empty falls back to «Picture-in-Picture». |
| `poster` | `String` | Poster image URL; empty leaves the grey frame. |

**`ChromeTabCtxModel`** (struct, `model.rs:786`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `pinned` | `bool` | Target tab is pinned — the row reads «Открепить». |
| `collapsed` | `bool` | Target tab's group is collapsed — the row reads «Развернуть группу». |

**`ChromeFixPanelModel`** (struct, `model.rs:803`)


| Элемент | Тип | Описание |
|---|---|---|
| `steps_enabled` | `bool` | The page is an http(s) one, so the steps apply; `false` hides the ladder. |
| `confirm_reset` | `bool` | Show the «you will be signed out» confirmation instead of the ladder. |
| `asking` | `Option<String>` | The question text («Заработало?» with the step name) while one is pending. |
| `tried` | `[bool; 3]` | Steps already tried on this site, in ladder order: no cache, reset, |
| `note` | `String` | Line under the section: a step's result or why there are no steps. |

**`ChromePageCtxModel`** (struct, `model.rs:819`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the menu. |
| `x` | `f32` | Left edge in window CSS px (already clamped inside the window). |
| `y` | `f32` | Top edge in window CSS px (already clamped inside the window). |
| `suggestions` | `Vec<String>` | Suggestion / saved-value rows, in order. |
| `spell_footer` | `bool` | Append the «Добавить в словарь» / «Пропустить» rows (spell menu only). |
| `extra_rows` | `Vec<(String, String)>` | Rows `(data-page-ctx value, label)` appended after the suggestions |

**`ChromeNoteModel`** (struct, `model.rs:837`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the modal. |
| `url` | `String` | Source URL the note was taken on. |
| `selection` | `String` | Highlighted text from the source page. |
| `comment` | `String` | User comment; empty hides the row. |

**`ChromePrivacyRowModel`** (struct, `model.rs:850`)


| Элемент | Тип | Описание |
|---|---|---|
| `host` | `String` | Tracker domain (primary line). |
| `sub` | `String` | Secondary line: matched filter or HTTP status. |
| `state` | `String` | `blocked` / `allowed` / `pending` — picks the dot and text colour. |

**`ChromePrivacyModel`** (struct, `model.rs:864`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `PrivacyPanel::visible`. |
| `blocked` | `usize` | Blocked requests in the snapshot. |
| `allowed` | `usize` | Allowed (sent) requests in the snapshot. |
| `position` | `String` | `shown/total` scroll indicator; empty when the list fits. |
| `rows` | `Vec<ChromePrivacyRowModel>` | Rows rendered into `#pvList`. |

**`ChromeReadLaterRowModel`** (struct, `model.rs:879`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Store id; round-trips through `data-read-later-id` on both buttons. |
| `title` | `String` | Page title. |
| `meta` | `String` | `host  ·  date` line. |
| `status` | `String` | Badge text (`Unread` / `Read` / `Archived`). |
| `read` | `bool` | `true` paints the green read badge instead of the blue unread one. |

**`ChromeReadLaterModel`** (struct, `model.rs:896`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the panel — mirrors `ReadLaterPanel::visible`. |
| `total` | `usize` | Number of saved pages (shown in the header). |
| `rows` | `Vec<ChromeReadLaterRowModel>` | Rows rendered into `#rlList`. |

**`ChromeInspectorRowModel`** (struct, `model.rs:907`)


| Элемент | Тип | Описание |
|---|---|---|
| `kind` | `u8` | `0` property row (`key: value`), `1` rule selector header, `2` separator |
| `key` | `String` | Property name or selector text. |
| `value` | `String` | Property value (empty for selector and separator lines). |

**`ChromeInspectorModel`** (struct, `model.rs:923`)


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

**`ChromeAccessModel`** (struct, `model.rs:944`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `A11yPanel::visible`. |
| `font_value` | `String` | `data-value` of the active `#acFontPills` pill (`"1"`, `"1.25"`, …). |
| `reduced_motion` | `bool` | `#acMotionToggle` state (prefers-reduced-motion). |
| `forced_colors` | `bool` | `#acColorsToggle` state (forced colors). |
| `cursor_value` | `String` | `data-value` of the active `#acCursorPills` pill (`normal`/`large`/`extra`). |

**`ChromePrintModel`** (struct, `model.rs:973`)


| Элемент | Тип | Описание |
|---|---|---|
| `open` | `bool` | `true` shows the overlay — mirrors `PrintPanel::visible`. |
| `landscape` | `bool` | `true` selects "Альбомная" (landscape) — mirrors |
| `backgrounds` | `bool` | `true` checks "Фон и графика" — mirrors `PrintPanel::print_backgrounds`. |

**`ChromePermState`** (enum, `model.rs:987`)


| Элемент | Данные | Описание |
|---|---|---|
| `Allow` | — | Adds `.selected-allow` to the row's `.perm-btn.allow` button. |
| `Deny` | — | Adds `.selected-deny` to the row's `.perm-btn.deny` button. |
| `Ask` | — | Neither button is marked selected. |

**`OmniboxModel`** (struct, `model.rs:1005`)


| Элемент | Тип | Описание |
|---|---|---|
| `value` | `String` | Text written into `#omniInput`'s `value` attribute: the current |
| `warning` | `Option<String>` | `Some(message)` shows `#omniWarn` (adds `.show`) with this spoof-guard |
| `zoom_percent` | `Option<u32>` | `Some(percent)` shows the `#zoomBtn` page-zoom indicator with this |
| `popups_blocked` | `u32` | `n > 0` shows the `#popupBtn` blocked-popup indicator with this count |
| `help_chip` | `Option<String>` | `Some(text)` shows the `#helpChip` next to the address bar with this question |

**`ChromeTabModel`** (struct, `model.rs:1029`)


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

**`ChromeTabTree`** (struct, `model.rs:1072`)


| Элемент | Тип | Описание |
|---|---|---|
| `depth` | `usize` | Nesting depth: 0 for a root tab, one more per opener above it. |
| `expanded` | `Option<bool>` | `Some(expanded)` for a tab with children — renders the `.tab-arrow` |

**`ChromeTabGroup`** (struct, `model.rs:1086`)


| Элемент | Тип | Описание |
|---|---|---|
| `color` | `String` | `#RRGGBB` accent for `.group-stripe`, derived from `GroupColor::color()` |
| `name` | `String` | Group label (`TabGroup::label`), written as the stripe's `title` |
| `collapsed` | `bool` | `true` when the group is collapsed (`TabGroup::collapsed`). A |

**`ChromeWorkspaceModel`** (struct, `model.rs:1107`)


| Элемент | Тип | Описание |
|---|---|---|
| `id` | `i64` | Stable id (`WsEntry::id`) — round-tripped through `data-ws-id`. |
| `name` | `String` | Workspace display name, shown in `.lbl` and used to derive the |
| `active` | `bool` | `true` for the active workspace — adds the `.active` class. |
| `color` | `String` | `#RRGGBB` accent colour, written as the `--ws-color` custom property |
| `isolated` | `bool` | Cookie isolation is on (PRISM-4): the switcher chip shows the 🔒 |

**`ChromeMutations`** (struct, `model.rs:1128`)


| Элемент | Тип | Описание |
|---|---|---|
| `selector` | `HashMap<NodeId, SelectorTouch>` | Nodes whose *selector-relevant* state changed — an attribute value (most |
| `content` | `HashSet<NodeId>` | Nodes whose *content* changed — text-node data, an element's child list, |

**`SelectorTouch`** (struct, `model.rs:1167`)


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

Ключи с сеттером в `BrowserSettings` (`browser_settings.rs`): `compat_chip_limiter`, `compat_entry_disabled`, `compat_pack_off`, `compat_reported_sites`, `doh_enabled`, `download_path`, `fingerprint_mode`, `font_size`, `homepage`, `no_proxy_site`, `nuc_consent_hosts`, `panel_layout`, `search_engine_id`, `shields_enabled`, `skin`, `tab_layout`, `theme`, `translate_language`, `translate_model`.

**`BrowserSettingsSnapshot`** (`crates/storage/src/browser_settings.rs:79`)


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

**`BrowserSettings`** (`crates/storage/src/browser_settings.rs:125`)


| Ключ | Тип | Описание |
|---|---|---|

### I. Разрешения гейта CSS

Сборка `cargo build -p lumen-chrome` падает на свойстве или селекторе, которых нет в `lumen-layout`; исключения перечислены вручную в `crates/chrome/src/gate.rs`.

| Константа | Строка | Исключения |
|---|---|---|
| `ALLOWED_UNKNOWN_PROPERTIES` | 19 | `-webkit-font-smoothing` |

<!-- END GENERATED -->
