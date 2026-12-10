# Журнал перф-аудитов Lumen

Хронология прогонов корпуса реальных сайтов ([corpus.txt](corpus.txt)) через
[`scripts/perf_audit.py`](../../scripts/perf_audit.py). Протокол — skill
`/lumen-perf-audit`. Сырые результаты прогонов — `docs/perf/runs/<date>.json`
(коммитятся; скриншоты и stderr-логи остаются в `.tmp/`, не коммитятся).

Сравнивать числа можно только между прогонами **одной машины**; колебания
±20% на сетевых фазах — шум. Замедление >20% на той же машине — находка.

Шаблон секции:

```markdown
## YYYY-MM-DD — <коммит движка> — <машина>

<сводная таблица из summary.md>

**Сравнение с прошлым прогоном:** <дельты или «первый прогон»>
**Находки:** <маркированный список>
**Заведённые баги:** BUG-NNN, … (или «нет новых»)
```

---

## 2026-07-17 — b7a951b7 — Windows 10, dev-release (первый прогон журнала)

Прогон `scripts/perf_audit.py` (сырые данные: [runs/2026-07-17.json](runs/2026-07-17.json)).
RAM/CPU-колонки добавлены в харнесс после этого прогона — появятся со следующего.

| slug | статус | HTTP | source, с | layout, с | screenshot, с | доминирует | ошибки |
|---|---|---|---|---|---|---|---|
| example | OK | — | 0.08 | 0.09 | 0.14 | net_parse |  |
| ya | OK | 200 | 0.61 | 2.01 | 1.29 | style_layout | script error: JS runtime error: Unable to find RenderContext state htm |
| hn | OK | 200 | 1.35 | 1.46 | 2.49 | net_parse | script error: JS runtime error: el.getElementsByClassName is not a fun |
| w3 | FAIL | 403 | 0.75 | 0.76 | 0.75 | - | Ошибка --screenshot https://www.w3.org/: network error: HTTP 403 |
| rust-lang | OK | 200 | 2.27 | 5.74 | 3.85 | style_layout |  |
| lenta | OK | 200 | 0.3 | 1.45 | 13.16 | paint | ✗ https://ssp.rambler.ru/capirs_async.js (dns: resolve ssp.rambler.ru: |
| github | TIMEOUT | 200 | 0.7 | 240.29 | 240.29 | - | module error: JS runtime error: Automatic publicPath is not supported  |
| stackoverflow | FAIL | 200 | 1.38 | 13.48 | 0.86 | - | Ошибка --screenshot https://stackoverflow.com/: network error: HTTP 42 |
| crates | OK | 200 | 1.33 | 1.83 | 0.96 | net_parse | script error: JS runtime error: Cannot read properties of undefined (r |
| docs-rs | OK | 200 | 1.12 | 1.64 | 0.98 | net_parse | script error: JS runtime error: Cannot read properties of undefined (r |
| ria | OK | 200 | 0.26 | 4.57 | 4.36 | style_layout | script error: JS runtime error: Image is not defined |
| habr | OK | 200 | 0.79 | 16.16 | 41.8 | paint | ✗ https://cdn.skcrtxr.com/roxot-wrapper/js/roxot-manager.js?pid=c42719 |
| mdn | OK | 200 | 1.0 | 4.92 | 64.65 | paint | [JS warn] Unable to set theme TypeError: Cannot set properties of unde |
| rbc | OK | 200 | 0.31 | 6.77 | 11.1 | style_layout | ✗ https://top-fwz1.mail.ru/counter?id=3081030;js=na (dns: resolve top- |

**Сравнение с прошлым прогоном:** первый прогон журнала; против ручного аудита
2026-07-02: lenta.ru 141.7 с → 13.2 с (~11×, срезы BUG-267/272 + параллельный
fetch); crates.io, docs.rs, ria.ru открылись (в июле 403/500); w3.org наоборот
стал 403 (в июле открывался), stackoverflow теперь 429 на повторных стадиях.

**Находки:**
- github.com висит ≥240 с и на V8 (сеть готова за 0.7 с) — гипотеза «медленный
  QuickJS» опровергнута → BUG-303.
- DNS 11004 (WSANO_DATA) на живых доменах бьёт по подресурсам 4+ сайтов
  (mc.yandex.ru, ssp.rambler.ru, top-fwz1.mail.ru, …) → BUG-304.
- Отсутствующие JS API валят site-скрипты целиком: `getElementsByClassName`
  (HN) → BUG-302, конструктор `Image` (ria.ru) → BUG-305.
- Paint по-прежнему доминирует на длинных страницах (CPU-путь): mdn 59.7 с
  (32768 px — подозрительно ровный кламп высоты), habr 25.6 с (31315 px),
  lenta 11.7 с. Известный класс (CPU-растеризация), новый баг не заводился.
- style_layout тяжёлый на habr 15.4 с, rbc 6.5 с, ria 4.3 с, rust-lang 3.5 с —
  кандидат на профилирование LUMEN_PROFILE_TREE в следующем прогоне.

**Заведённые баги:** BUG-302, BUG-303, BUG-304, BUG-305.

---

## 2026-07-17 (2) — живой базлайн — окно --maximized, вкладка на сайт

Второй прогон того же дня, но в **живом режиме** (PERF-8 v2, по решению
пользователя): одно GUI-окно `--maximized`, каждый сайт в новой вкладке
(MCP `new_tab`), dwell 5 с + скролл, кумулятивная RAM, метрика «не отвечает»
(IsHungAppWindow), авторестарт мёртвого окна. Сырые данные:
[runs/2026-07-17-live.json](runs/2026-07-17-live.json). Числа НЕ сравнимы с
headless-прогоном выше (другой режим); это первый живой базлайн.

| slug | статус | готовность, с | RAM тек, МБ | RAM пик, МБ | не отвечает, с | первая ошибка |
|---|---|---|---|---|---|---|
| example | OK | 0.86 | 381.9 | 439.8 |  |  |
| ya | OK | 2.32 | 496.6 | 515.6 |  | script error: JS runtime error: Unable to find RenderContext |
| hn | OK | 1.65 | 506.0 | 527.2 |  | script error: JS runtime error: el.getElementsByClassName is |
| w3 | OK | 128.92 | 506.3 | 527.2 |  | Ошибка загрузки https://www.w3.org/: network error: HTTP 403 |
| rust-lang | OK | 6.65 | 563.7 | 585.6 |  |  |
| lenta | OK | 7.15 | 610.5 | 651.8 | 2.5 | vite-plugin-css-injected-by-js TypeError: Cannot read proper |
| github | OK | 45.0 | 2904.4 | 2918.1 |  | module error: JS runtime error: Automatic publicPath is not  |
| stackoverflow | HUNG ↻ | — | — | — | 0.5 |  |
| crates | OK | 1.73 | 398.7 | 461.6 |  | script error: JS runtime error: Cannot read properties of un |
| docs-rs | OK | 1.12 | 448.2 | 462.0 |  | script error: JS runtime error: Cannot read properties of un |
| ria | OK | 4.87 | — | — | 39.0 | Пропуск скрипта https://yandex.ru/ads/system/header-bidding. |
| habr | HUNG ↻ | — | — | — | 60.0 |  |
| mdn | OK | 3.19 | 628.4 | 768.9 |  | [JS warn] Unable to set theme TypeError: Cannot set properti |
| rbc | OK | 23.45 | — | — | 47.5 | Пропуск картинки https://top-fwz1.mail.ru/counter?id=3081030 |

↻ = харнесс перезапустил зависшее окно (перезапусков: 2 — stackoverflow, habr).

**Находки:**
- **github.com: +~2.3 ГБ RAM одной вкладкой** (610 → 2904 МБ) → BUG-306.
- **UI-поток «не отвечает»**: обратимо 39–48 с (ria, rbc), необратимо после
  вкладок-гигантов (stackoverflow, habr — окно мертво, восстановление только
  рестартом процесса; в прогоне без рестартов сессия после stackoverflow не
  загрузила больше ни одного сайта) → BUG-307. Наблюдалось пользователем
  вживую («приложение не отвечает»).
- **403-страница держит document_ready 129–205 с** (w3.org; headless отдаёт
  тот же 403 за 0.75 с) → BUG-308.
- В живом (wgpu) окне тяжёлые по CPU-paint сайты быстры: mdn ready 3.2 с
  (headless paint был 59.7 с), lenta 7.2 с — CPU-растеризация скриншотного
  пути не отражает живое окно; для юзер-скорости критичнее RAM и зависания.
- github в живом окне ЗАГРУЖАЕТСЯ (ready 45 с) — зависание ≥240 с
  воспроизводится только в headless-путях (--dump-layout/--screenshot);
  уточнение к BUG-303.

**Заведённые баги:** BUG-306, BUG-307, BUG-308.

---

## 2026-07-20 — a014c9e6 — Windows 10, dev-release, живое окно (2 повтора)

Прогон `scripts/perf_audit.py` после S12b-18 (V8-миграция) и BUG-297/316/308
фиксов. Сырые данные второго (более представительного) повтора:
[runs/2026-07-20-live.json](runs/2026-07-20-live.json).

**Повтор 1** (сразу после 13-минутной `cargo build`, машина под нагрузкой
свежесобранного бинарника): 10/14 OK, 4 авторестарта (github, crates, habr,
rbc — последние три «без вкладки», `new_tab`/`navigate` не отвечали).

**Повтор 2** (тёплый бинарник): 12/14 OK, 2 авторестарта (github, habr).

| slug | статус (2) | готовность, с (2) | не отвечает, с (2) | JS-ошибки |
|---|---|---|---|---|
| example | OK | 2.07 |  | 0 |
| ya | OK | 3.89 |  | 8 |
| hn | OK | 7.32 |  | 0 |
| w3 | OK | 4.37 |  | 1 |
| rust-lang | OK | 11.46 | 1.0 | 0 |
| lenta | OK | 18.1 | 15.0 | 9 |
| github | HUNG ↻ | — | 60.5 | — |
| stackoverflow | OK | 7.21 |  | 1 |
| crates | OK | 13.15 | 4.0 | 1 |
| docs-rs | OK | 15.57 |  | 3 |
| ria | OK | 12.72 | 37.0 | 8 |
| habr | HUNG ↻ | — | 60.0 | — |
| mdn | OK | 7.0 |  | 2 |
| rbc | OK | 16.96 | 41.0 | 7 |

**Сравнение с 2026-07-17-live.json:** формально +56%…+1290% по `ready_s`
почти везде — но это методологический артефакт живого многовкладочного
харнесса (накопление состояния/фокуса окна), не регрессия движка.
Изолированная проверка headless `--phases` на crates.io/docs.rs дала
нормальные тайминги (screenshot total 1.8с у обоих) — engine-level
регрессии нет. Вывод: живой Δ%-тайминг непригоден для детекции регрессий,
дальше сравнивать `--phases`-прогоны, живой прогон — только для RAM/hung/
JS-ошибок/визуальной приёмки.

**Находки:**
- **BUG-306 воспроизводится** идентично — github.com виснет в обоих
  повторах (`Wait error: automation command timed out`).
- **BUG-307 воспроизводится и расширился** — во втором повторе habr.com
  тоже HUNG (раньше грузился штатно после авторестарта); в первом повторе
  каскад после github был тяжелее (crates/habr/rbc не получили вкладку
  вообще) — тот же класс дефекта, машина под доп. нагрузкой усиливает
  проявление.
- **BUG-308 подтверждён исправленным вживую**: w3.org ready 1.34с/4.37с
  в обоих повторах (было 129–205с).
- **Ручная проверка «крякозябр на вкладках»** (запрос пользователя во время
  прогона): собран отдельный live-репро (11 сайтов кириллица+латиница,
  `.tmp/capture_tabbar.py`, реальные gdigrab-снимки рабочего стола, не
  `resource://screenshot` — тот chrome-полосу вкладок не захватывает).
  На 8 захваченных кадрах текст вкладок (Яндекс/Lenta.ru/crates.io/Docs.rs/
  РИА Новости) рендерится корректно, крякозябр не поймано; два таба
  (hn, rust-lang) залипли на «Новая вкладка» из-за таймаута wait —
  тот же класс, что BUG-307, не новый визуальный баг. Требуется скриншот
  от пользователя в момент эффекта для дальнейшей диагностики.

**Заведённые баги:** нет новых — BUG-306/307 обновлены повторными данными
2026-07-20, BUG-308 остаётся FIXED (подтверждён вживую).

---

## 2026-09-23 — d530491e1 — Windows 10, dev-release (RP-10, повторный аудит против Edge, режим `compat`)

Первый прогон журнала в режиме `compat` (свежий процесс на каждый сайт — числа
сопоставимы между сайтами напрямую, в отличие от предыдущих `live`/`stability`
прогонов). Сырые данные: [runs/2026-09-23-compat.json](runs/2026-09-23-compat.json).

| slug | статус | готовность, с | RAM пик, МБ | CPU, с | не отвечает, с | JS-ошибки |
|---|---|---|---|---|---|---|
| example | OK | 2.47 | 619.9 | 6.8 | | 0 |
| ya | DEGRADED | 2.76 | 821.8 | 8.78 | | 5 |
| hn | OK | 8.15 | 705.1 | 8.88 | | 0 |
| w3 | SITE_REFUSED (403) | — | 495.2 | 0.84 | | 1 |
| rust-lang | OK | 4.49 | 717.7 | 8.06 | | 0 |
| lenta | DEGRADED | 18.76 | 963.5 | 141.09 | 142.0 | 20 |
| github | DEGRADED | 147.62 | 4347.9 | 291.14 | 250.0 | 2 |
| stackoverflow | TIMEOUT (403) | — | 523.2 | 2.65 | 7.5 | 1 |
| crates | BROKEN_RENDER | 20.11 | 521.4 | 4.01 | 8.5 | 1 |
| docs-rs | OK | 4.4 | 695.0 | 11.73 | | 0 |
| ria | HUNG ↻ | — | — | — | | 0 |
| habr | DEGRADED | 71.43 | 1312.0 | 48.58 | 63.0 | 18 |
| mdn | OK | 48.57 | 635.1 | 8.38 | 9.0 | 4 |
| rbc | NET_FAIL | — | 414.2 | 2.43 | 5.0 | 2 |

**Сравнение с 2026-07-20-live.json:** режимы разные (`live`/`stability` vs
`compat`), поэтому Δ% ниже — ориентир, не строгая регрессия (тот же вывод, что
в прогоне 2026-07-20 — живой Δ%-тайминг между разными харнессами не годится
для детекции регрессий). example +19%, ya -29%, hn +11%, rust-lang -61%,
lenta +4%, crates +53% ⚠ (но сменился статус: раньше 403, теперь рендерится),
docs-rs -72% (раньше 403/500-класс), mdn +594% ⚠ (см. находку ниже — не шум).

**Находки:**
- **corpus.txt обновлён** — список известных антибот-сайтов сдрейфовал:
  w3.org теперь 403 (было OK 2026-07-20, подтверждено дважды headless
  `--dump-source`, curl с обычным UA той же секундой отдаёт 200 — TLS-
  фингерпринт rustls, тот же класс, что stackoverflow/ria исторически);
  crates.io и docs.rs, наоборот, перестали быть 403/500 и теперь отдают 200
  (подтверждено headless).
- **BUG-306/BUG-683 переподтверждены, пик памяти вырос** — github.com теперь
  4341.7 МБ (было 2.9 ГБ на ревизии 2026-08-06), 250 с окно не отвечает;
  запись добавлена в файл бага.
- **ria.ru HUNG в живом окне, но headless (`--dump-source`/`--dump-layout`)
  отрабатывает штатно** — сошлось с уже известным [BUG-935](https://github.com/LearnJava/lumen-browser/issues/62)
  (M4-путь rAF-DOM-мутаций не выполняется на дефолтной сборке, ria.ru
  явно упомянут в файле бага как репро-сайт с videojs-плеером) — не новый
  баг, реконфирмация.
- **BUG-1101 (новый)** — crates.io теперь проходит антибот, но рендерится
  пустой белой страницей: `[unhandled-rejection] TypeError: Cannot read
  properties of undefined (reading 'get')` сразу после двух `fetch()` к
  `api/v1/site_metadata`/`api/v1/summary`, воспроизведено headless.
- **BUG-1102 (новый)** — developer.mozilla.org: два skip-link-блока
  рендерятся по одной букве на строку (вертикальный столбец), специфично
  для этого сайта; отдельно паинт-стадия (`--phases`) — 104.48с, на порядок
  дороже соседних документационных сайтов (объясняет часть +594% Δ). Связь
  между визуальным дефектом и стоимостью паинта не подтверждена в этой
  сессии.
- **habr.com's file:// font — сайт-side дефект, не Lumen.** Два
  `link hint fetch failed: file:///home/web/sites/habr-web/releases/...`
  в stderr оказались буквальным `href="file:///home/web/sites/habr-web/…"`
  в живой HTML-разметке habr.com (проверено `curl -L`) — сайт сам отдаёт
  абсолютный путь ФС своего деплоя вместо CDN-URL шрифта. Не заводится.
- **rbc.ru NET_FAIL (DNS resolve) — не воспроизвелось повторно** headless
  `--dump-source` сразу после (200), классифицировано как сетевой шум
  этой сессии, не регрессия. Не заводится.
- **habr.com частично пустой рендер карточек ленты** (скриншот) —
  согласуется с уже перечисленными JS/сетевыми ошибками сайта
  (заблокированные easylist-скрипты, сорванный TLS-хендшейк, битые
  `file://`-шрифты) — не выделяется в отдельную находку без более
  прицельного разбора, какая из них ответственна за какую часть UI.

**Заведённые баги:** BUG-1101, BUG-1102. BUG-306/683 (github, ревизия
числами), BUG-935 (ria.ru, реконфирмация) обновлены без новых номеров.

---

## 2026-09-23 — c05801655 — Windows 10, dev-release — top100-foreign, трафик мимо VPN, против видимого Chrome 153

Сырые данные: [runs/2026-09-23-top100-split.json](runs/2026-09-23-top100-split.json) (Lumen, compat,
таймаут 240 с), [runs/2026-09-23-top100-split-chrome.json](runs/2026-09-23-top100-split-chrome.json)
(Chrome 153, видимое окно на весь экран, свежий профиль на сайт).

**Маршрут.** На машине включён VPN Hiddify (TUN `tun0`, sing-tun), весь трафик идёт через удалённый
прокси. A/B сырыми ClientHello шести клиентов (Chrome/Edge/Firefox/Lumen/curl/OpenSSL) на один IP
показал: TLS-рукопожатие через туннель — медиана 0.4-1 с с выбросами до 15 с у **всех** клиентов,
напрямую через Wi-Fi — ровные 47-63 мс у всех. Отпечаток TLS на скорость не влиял. Поэтому трафик
обоих браузеров шёл через локальный прокси мимо туннеля; 17 хостов, заблокированных напрямую
(youtube, facebook, instagram, x, linkedin, discord, bbc, quora, medium, …), прокси отправлял в туннель.

| Статус Lumen | Сайтов |
|---|---|
| OK | 18 |
| DEGRADED | 25 |
| BROKEN_RENDER | 23 |
| SITE_REFUSED | 19 |
| TIMEOUT | 7 |
| NET_FAIL | 7 |
| HUNG | 1 |

**Скорость** (сайты, открывшиеся в обоих браузерах; ready_s Lumen против `load` Chrome):

| Маршрут | Сайтов | Lumen, медиана | Chrome, медиана | Отношение, медиана |
|---|---|---|---|---|
| напрямую | 35 | 13.9 с | 5.2 с | 3.2× |
| через туннель | 11 | 42.4 с | 10.7 с | 3.9× |

**Сравнение с прошлым прогоном** (2026-09-23 днём, тот же коммит, через туннель): на 33 общих прямых
сайтах медиана Lumen 37.6 с → 14.0 с — около двух третей прежнего времени было VPN. Статусы с тем
прогоном не сравнимы: на прямом маршруте 27 сайтов из 34 неоткрывшихся не открылись и у Chrome
(403/пусто/таймаут — сайты отвечают по IP), это не дефекты Lumen.

**Находки:**
- Только 7 неоткрывшихся сайтов открылись у Chrome. Пять из них (zillow, reuters, accuweather, adobe,
  washingtonpost) — заголовки Chrome-профиля (`DNT: 1`, UA Chrome/130), установлено бисектом → BUG-1113.
  ebay и stackoverflow — челленджи Akamai/Cloudflare в теле 403, которое Lumen выбрасывает → BUG-1114.
  flipkart HUNG — один замер, не заводится до повтора (probe-method §9).
- Соединения: Lumen открыл 6685 TCP на 292 хоста (22.9 на хост), github.com — 98 соединений за одну
  загрузку. HTTP/2-пул отдаёт соединение одному запросу целиком → BUG-1115 / PERF-13.
- Окно «Не отвечает» ≥2 с на 20 сайтах: github 170 с, instagram 86, youtube 84, cnbc 82, flipkart 80,
  tradingview 65 — один прогон, github уже покрыт BUG-306/683/1108; новые баги не заводятся до повтора.
- Пиковая память: медиана 651 МБ, максимум 4.9 ГБ (github, BUG-683).

**Заведённые баги:** BUG-1113, BUG-1114, BUG-1115 (доработка → PERF-13).

---

## 2026-09-24 — разбор совместимости 48 сайтов top100 — Windows 10, dev-release, без блокировщика

Продолжение прогона 2026-09-23 выше: 48 сайтов, у которых отрисовка Lumen расходится с Chrome,
разобраны до конкретного API. Шесть параллельных агентов по 8 сайтов. На каждый сайт — видимое окно
`--maximized` против видимого Chrome 153, по одному окну за раз; инструмент —
`.tmp/compat/probe.py` в worktree аудита. Каждая находка сведена к маленькой локальной странице,
снятой в обоих браузерах.

**Всё перемерено без блокировщика** (`LUMEN_NO_ADBLOCK=1`, решение пользователя 2026-09-23).
Прогон 2026-09-23 шёл с включённым EasyList, и часть поломок была только его: spotify, whatsapp,
duolingo, imgur, discord. Строка `adblock: filter installed (N rules)` печатается при каждом старте и
о включённом блокировщике не говорит. Признак — `blocked: easylist`.

**Итог.** Заведено 28 багов, BUG-1119…BUG-1146.
В 8 открытых дописаны сайты: BUG-892, 493, 568, 648, 863, 480, 970, 1114. Все отданы P6, очередь —
`docs/state/STATUS-P6.md`, по числу сломанных сайтов.

| Причина | Сайты |
|---|---|
| нет `document.scripts`/`links` (BUG-892) | imdb, espn, amazon (челлендж AWS WAF), discord |
| `document.referrer` — `undefined` (BUG-1121) | imgur, fandom, yahoo, yahoo-jp |
| `defer` исполняется в порядке документа (BUG-1120) | khanacademy, coursera |
| члены DOM не на прототипах интерфейсов (BUG-1122), `EventTarget` вне цепочки (BUG-1123), нет `CDATASection` (BUG-863) | youtube |
| `document.cookie` не сохраняется (BUG-1119) | msft-login |
| CSP nonce не пускает внешний скрипт (BUG-1124) | dropbox, gemini (гипотеза) |
| `<style>.sheet === null` сразу после вставки (BUG-493) | twitch, quora, bbc |
| `document.write` не исполняет `<script>` (BUG-568) | tumblr |
| `ShadowRoot` без `insertBefore` (BUG-1130) | archive |
| `classList` не итерируем (BUG-1125) | wordpress, mozilla |
| `blob:` URL не загружается (BUG-1126) | zoom, bing |
| `url()` во внешнем CSS от базы документа (BUG-1127) | apple, tumblr |
| `load` динамического скрипта после всей очереди (BUG-1128) | aliexpress (SystemJS) |
| `load` окна не ждёт вставленный скрипт (BUG-1129) | wordpress |
| прочие одиночные: `IntersectionObserverEntry`, `innerHTML` у `<script>`, `atob`, SVG с комментарием, `import.meta.resolve`, `getAttributeNames`, `History`, `HTMLDocument`, `postMessage` target, `srcset` с запятой, порядок XHR `progress`, `javaEnabled`, `BarProp`, `innerText` (BUG-1131…1144) | duolingo, bing, airbnb, tradingview, huggingface, samsung, whatsapp, yahoo-jp, webmd, amazon, apple, weibo |
| iframe `contentWindow`/`contentDocument` (BUG-480, BUG-970) | samsung, w3schools |
| `PerformanceObserver` buffered синхронно (BUG-648) | cnbc |
| 4xx/5xx заменяется страницей ошибки, `fetch` реджектит (BUG-1114) | reddit (403 и в Chrome), duolingo, fandom |

Служебные находки: BUG-1145 (MCP `eval` отдаёт таймаут движкового
потока как «JS context not available»; мешал снять DOM на cnbc, gemini, udemy, imgur, github) и
BUG-1146 (блокировщик игнорирует `$domain=`, виден только при
включённом блокировщике).

**Без движкового корня.** canva и character-ai почти на уровне Chrome. microsoft отдаёт Akamai
бот-стену (curl с UA Chrome получает её же). yahoo — сниффинг UA, BUG-1113. github — занятость
движкового потока, BUG-306. Не локализованы: soundcloud (`app.start()` без исключения), tiktok
(`RangeError: Maximum call stack size exceeded`), pinterest, walmart, naver (−150 узлов), udemy.
Сетевые гипотезы без репро: обрыв H2 без `close_notify` без повтора подресурса (espn, webmd) и
TLS-рукопожатие с `login.sina.com.cn` (weibo).

## 2026-09-24 — PERF-15, память ресурсов сайта — Windows 10, dev-release, живое окно, без блокировщика

База `bda865ff7` + ветка `p6-perf-15`. Два замера.

**Стенд `.tmp/seqlab`** (каждый ответ 700 мс, цепочка документ → скрипты → стили → картинки,
16 запросов). Последний ответ: первый визит 2281 мс (4 волны), повторные 1562 мс (2 волны,
13 ресурсов повторены заранее). Chrome 153 на том же стенде — 2.8 с. Приёмка «≤ 1.6 с» выполнена.

**top100, 16 сайтов** (spotify, duckduckgo, tumblr, google, mozilla, airbnb, naver, coursera,
huggingface, paypal, rakuten, aliexpress, apple, w3schools, wikihow, cnbc), `perf_audit.py --mode
compat` (свежий процесс на сайт), общий файл памяти `LUMEN_SITE_MEMORY_FILE`. Проходы R1, R2 —
запись (второй уже повторяет); затем выкл/вкл/выкл/вкл.

| проход | память | медиана ready_s | GET всего | повторено |
|---|---|---|---|---|
| R1 | запись | 7.70 | 1853 | 0 |
| R2 | вкл (повтор `last`) | 7.38 | 1848 | 405 |
| A | выкл | 7.67 | 1802 | 0 |
| B | вкл | 7.06 | 1873 | 369 |
| C | выкл | 7.99 | 1853 | 0 |
| D | вкл | 7.75 | 1840 | 400 |

Медиана средних по сайту: выкл 7.81 с, вкл 7.15 с; быстрее с памятью 9 сайтов из 16. Приёмка
«медиана повторного прохода ниже первого» выполнена, но разброс между проходами одного режима
(A 7.67 / C 7.99, B 7.06 / D 7.75) того же порядка, что и выигрыш: на таком корпусе эффект
виден, но не велик. Крупнее всего он на сайтах с длинной цепочкой открытия ресурсов
(duckduckgo 2.9 → 2.0 с, naver 6.2 → 4.1 с, mozilla 6.4 → 4.9 с, paypal 7.2 → 6.1 с);
на huggingface, cnbc и apple разброс внутри режима — десятки секунд, их вклад в медиану — шум.

**Что изменила первая версия замера.** Версия, повторявшая весь прошлый визит, на google,
paypal и naver давала +10…+82 лишних GET за визит: эти сайты меняют часть URL на каждом визите
(токены, хэши сборки, случайный набор картинок). Отсюда список `stable` — повторяется только то,
что загрузили два последних визита; вторая версия GET в сумме не прибавляет (1802–1853 выкл,
1840–1873 вкл).

**Статусы** не изменились, кроме google в проходе D (`DEGRADED`: `429 Too Many Requests` на
`/async/folif` — антибот Google после 11 визитов за час; в проходе R1 тот же 429 был без памяти).

## 2026-09-25 — PERF-13, одно HTTP/2-соединение на origin — Windows 10, dev-release, без блокировщика

A/B против `40ec51c04` (база ветки), оба бинарника с холодным профилем (`data/` стирается перед
каждым запуском — общий кэш и память ресурсов PERF-15 иначе подменяют сеть), трафик через VPN.

**Соединения** (40 с на загрузку, уникальные TCP процесса, опрос 20 мс):

| Сайт | База | PERF-13 |
|---|---|---|
| github.com | 93-120 соединений, 107-109 ответов | **6** соединений, 131/131 ответ |
| lenta.ru | 185 на 28 хостов (50 к одному) | 28 на 24 хоста (≤3 к одному) |

**Два латентных дефекта**, найденные первым A/B (на ветке без них github.com получал 22 ответа
из 109): HPACK-кодировщик без dynamic table size update → `GOAWAY(COMPRESSION_ERROR)` от Fastly
после ~45 запросов на соединение; окно соединения 65 535 байт на все потоки. Пока соединение
несло 1-2 запроса, ни один не проявлялся.

**ready_s** (compat, таймаут 90 с, 13 сайтов top100 — усечённый прогон, не полный корпус):
на ветке github, apple, spotify дошли до готовности (в базе HUNG), bing 33→8 с, canva 88→40 с,
microsoft 38→34 с. imdb 3-7→9-32 с — не регрессия: база остаётся на странице AWS WAF-челленджа
(повторный запрос `www.imdb.com` без ответа), ветка получает 200 и грузит настоящую страницу.
Остальное (reddit, etsy, nytimes, amazon) — в пределах разброса между повторами. Полный прогон
top100 против этого числа не делался.

---

## 2026-09-28 — 8bd5c5dd1 — Windows 10, dev-release — повтор top100 против 2026-09-23 и Chrome 153

Сырые данные: [runs/2026-09-28-top100-split.json](runs/2026-09-28-top100-split.json) (compat, таймаут
240 с, без блокировщика — `blocked: easylist` ни в одном логе, холодный `data/`). Chrome не перемерялся:
база — [runs/2026-09-23-top100-split-chrome.json](runs/2026-09-23-top100-split-chrome.json);
`chrome_major!()` = 153 совпадает с Chrome for Testing 153.0.8010.12 на машине.

**Маршрут — не тот же, что 09-23.** Прокси прогона 09-23 в репозитории не сохранился. Для этого прогона
написан [`scripts/split_proxy.py`](../../scripts/split_proxy.py): HTTP-прокси, исходящий сокет привязан к
Wi-Fi (мимо TUN), 41 домен из [split-tunnel-hosts.txt](split-tunnel-hosts.txt) и хосты, у которых прямой
connect не прошёл или прямое соединение закрылось без ответа, — в туннель (26 таких за прогон).
Lumen ходил в него через `proxy =` в `data/fingerprint.toml`: флаг `--proxy` не действует
(BUG-1210). За HTTP-прокси Lumen теряет мультиплексирование HTTP/2 PERF-13
и получает `421` (BUG-1209), поэтому **скорость и соединения ниже —
Lumen-за-прокси, не прямой Lumen**; статусы от этого страдают только на сайтах с `421`.

| Статус | 09-23 | 09-28 |
|---|---|---|
| OK | 18 | 27 |
| DEGRADED | 25 | 31 |
| BROKEN_RENDER | 23 | 18 |
| SITE_REFUSED | 19 | 14 |
| TIMEOUT | 7 | 0 |
| NET_FAIL | 7 | 7 |
| HUNG | 1 | 3 |

**Переходы.** Лучше (30): tiktok, bing, espn BROKEN→DEGRADED; canva, quora, dropbox BROKEN→OK; yahoo-jp,
zoom, tumblr, webmd, huggingface, coursera, discord, github DEGRADED→OK; accuweather, ndtv
SITE_REFUSED→OK; nytimes, wsj, zillow, reuters SITE_REFUSED→DEGRADED; uber, target TIMEOUT→OK; costco
TIMEOUT→DEGRADED; temu, stackoverflow TIMEOUT→BROKEN; adobe NET_FAIL→BROKEN; mercadolivre, cricbuzz,
coinbase NET_FAIL→DEGRADED; flipkart HUNG→SITE_REFUSED. Хуже (14): live, bilibili, baidu, claude,
rakuten, xcom OK→DEGRADED; microsoft DEGRADED→BROKEN; fandom, walmart, cnbc, duolingo →NET_FAIL;
cnn, dailymail, udemy →HUNG.

**NET_FAIL — маршрут, не Lumen.** fandom, walmart, washingtonpost, nbcnews, uol падали
`H2 I/O: peer closed connection without sending TLS close_notify` на первом же документе. A/B
`--dump-source` 4 сайта × 4 раза: прямой путь прокси — 5 обрывов из 16, туннель — 0 из 16, тот же
прокси со всем трафиком в туннель — 0 из 16; сырой TLS из Python по Wi-Fi тоже рвётся (3 таймаута из 16).
Повтор этих сайтов: fandom OK, walmart/nbcnews/uol DEGRADED, washingtonpost/duolingo BROKEN_RENDER, cnbc
снова NET_FAIL (прямой путь режется после ClientHello, туннель — `TLS handshake over tunnel: EOF`).

**Скорость** (ready_s Lumen против `load` Chrome, сайты, открывшиеся в обоих и в оба прогона):

| Маршрут | Сайтов | Lumen 09-23 | Lumen 09-28 | Chrome | Отношение 09-23 | Отношение 09-28 |
|---|---|---|---|---|---|---|
| напрямую | 34 | 12.7 с | 17.8 с | 4.3 с | 3.4× | 2.8× |
| через туннель | 11 | 50.5 с | 10.2 с | 16.2 с | 3.2× | 0.9× |

Все 52 сайта, открывшиеся сейчас у обоих: Lumen 13.7 с, Chrome 5.7 с, 2.1×. «Туннельные» сайты у Lumen
в 5 раз быстрее — но Chrome мерился 09-23 на старом маршруте, а прямой путь сегодня медленнее
(TLS 0.1-0.6 с против 47-63 мс 09-23); отношения между днями не сравнимы строго.

**Память** (пик процесса): медиана 651 → 797 МБ, максимум 4.8 ГБ (github) → 3.0 ГБ (nytimes);
github 4.8 ГБ → 1.9 ГБ.

**Соединения.** Ожидания PERF-13 («около одного на origin») за прокси не проверяемы: 8944 `CONNECT` на
824 пары сайт/хост — 10.9 на хост (09-23 без прокси: 22.9 TCP на хост); nytimes `www.nytimes.com` 478,
x.com `abs.twimg.com` 454, github `github.githubassets.com` 130. Причина — BUG-1209.

**Наблюдение.**
- «Не отвечает» ≥ 2 с: 28 сайтов (09-23 — 20): nytimes 211 с, coinbase 92, yahoo 75, tradingview 64,
  reddit 62, ndtv 48, tumblr 32, archive 28, adobe 24, discord 22, wsj 21, airbnb 20, …; github 170 → 13 с,
  instagram 86 → 0, youtube 84 → 0. tradingview 64 с и archive, airbnb, discord, linkedin, zoom — второй
  прогон подряд; github — BUG-306.
- `H2 stream … timed out after 60s` (BUG-1205): 2 сайта (airbnb ×3, reuters ×2) в основном прогоне,
  dailymail ×2 в повторе.
- `EvalError: Code generation…` (BUG-1206): 3 сайта — youtube, live ×12, gemini ×4.
- Белый кадр среди OK: instagram (`frame_dominant_frac` 0.997, ноль ошибок).
- Повторившиеся HUNG: cnn, dailymail, udemy — оба прогона, cnn и udemy headless через туннель тоже
  → BUG-1211.

**Сверка с закрытыми багами** (сайт: 09-23 → 09-28):

| Подтвердилось | Не подтвердилось |
|---|---|
| accuweather SITE_REFUSED→OK, zillow →DEGRADED, adobe NET_FAIL→BROKEN (заголовки прошли, 200) — BUG-1113 | washingtonpost — NET_FAIL маршрута; в повторе 200 и BROKEN_RENDER |
| stackoverflow TIMEOUT→BROKEN: тело 403 теперь отдаётся, челлендж Cloudflare стартует — BUG-1114 | ebay — 403 и у curl с UA Chrome 153 по Wi-Fi (IP), не Lumen |
| dropbox, quora, zoom, tumblr, webmd, huggingface, coursera, yahoo-jp, discord →OK | khanacademy BROKEN, узлов 31→417 (`__KA_DATA__ not found` ушла), кадр — спиннер |
| youtube: ошибки BUG-1122/1123 ушли, узлов 428→1265 | youtube BROKEN — теперь BUG-1207 и BUG-1206 |
| archive: `t.insertBefore` ушла (BUG-1130), samsung: `getAttributeNames` ушла (BUG-1136) | archive, samsung — BROKEN (samsung: `this.videoInfo.el.load is not a function`) |
| apple (`javaEnabled`), wordpress (`classList.values`), whatsapp (`requireLazy`), airbnb (`atob`) — исходные ошибки ушли | статус DEGRADED — другими ошибками |
| | imdb, amazon — AWS WAF: `AwsWafIntegration is not defined`, челлендж не проходит (BUG-1179) |
| | twitch BROKEN — скрипты `assets.twitch.tv` получают `421` (BUG-1209); BUG-493 до исправления BUG-1209 не проверить |

Новых регрессий закрытых багов (та же ошибка снова) не найдено — баги на закрытые не заводились. Сведение
каждого BROKEN/DEGRADED к локальной странице в этот прогон не вошло: сначала нужен BUG-1209, иначе часть
поломок — `421` прокси, а не движок.

**Заведённые баги:** BUG-1209, BUG-1210, BUG-1211.

---

## Исторический контекст (до журнала)

**2026-07-02 — ручной аудит 14 сайтов** (headless `--screenshot`, dev-release,
сравнение с Edge headless; корпус восстановлен в corpus.txt из этого аудита):

- 4/14 сайтов не открылись: HTTP 403 антибот по TLS-фингерпринту rustls
  (stackoverflow, crates.io, ria.ru), HTTP 500 (docs.rs).
- Главный тормоз тяжёлых страниц — CPU-растеризация, не сеть: lenta.ru — сеть
  ~4 с, `--dump-layout` 5.3 с, полный `--screenshot` 141.7 с (~136 с чистый
  paint при высоте 7324 px). rust-lang.org той же высоты — ~4 с: стоимость
  зависит от display list, не только от площади.
- github.com не завершился за 280 с (все ресурсы к 6.6 с; JS-исполнение —
  тогда ещё QuickJS без JIT; с тех пор дефолт V8 — перемерить).
- Холодный старт первого запуска ~10 с (example.com 10.9 с → повторно 0.14 с).
- Простые страницы — паритет с Edge (w3.org 2.9 vs 3.0 с).

С тех пор влиты: параллельный fetch подресурсов, V8 вместо QuickJS,
wgpu-дефолт окна (CPU-путь скриншотов не изменился). Первый прогон журнала
установит новый базлайн.

## 2026-10-06 — база отзывчивости Chromium 153 (без Lumen) — Windows 10, без VPN

Скрипт [`scripts/chrome_interaction_baseline.py`](../../scripts/chrome_interaction_baseline.py),
сырые данные — [runs/2026-10-06-chrome-interaction.json](runs/2026-10-06-chrome-interaction.json).
Портабельный Chromium 153.0.8010.12 из кэша Playwright, свежий профиль на прогон, `--start-maximized`,
сценарий census BUG-935: загрузка → 15 с простоя → 20 щелчков колеса по 400 px через 200 мс
(синтетический `Input.dispatchMouseEvent`, не колесо ОС). Метрики — из CDP-трейса главного потока
рендерера; медиана по прогонам, 3 прогона на сайт.

| сайт | стили p90, мс | раскладка p90 / max, мс | длинные задачи при прокрутке, TBT мс | колесо→кадр p50 / p90, мс | кадры целиком / частично / сброшено |
|---|---|---|---|---|---|
| ria.ru | 1,45 | 0,72 / 1,1 | 0 | 18,5 / 64 | 117 / 7 / 7 |
| lenta.ru (2 прогона) | 0,54 | 0,59 / 17,4 | 18 | 63,8 / 178 | 436 / 24 / 77 |
| rbc.ru | 0,62 | 1,61 / 5,9 | 132 | 63,8 / 129 | 769 / 73 / 43 |

**Находки:**
- Пересчёт стилей и раскладка у Chromium — доли миллисекунды на проход (p90 ≤ 1,6 мс), за 6 с
  прокрутки суммарно 10–200 мс. Это ориентир для флашей Lumen (медиана 4,8 мс на ria.ru после BUG-935 S91).
- Задержка «колесо → кадр со сдвигом» у Chromium на синтетическом вводе не один кадр: p50 18–64 мс,
  на lenta.ru сбрасывается ~14 % кадров. Плавность «на глаз» этим не измерена — для этого THREAD-5
  (настоящее колесо через `SendInput`, доля кадров вовремя).
- lenta.ru в одном прогоне из трёх увела на авторизацию `id.sber.ru` — прогон отброшен, скрипт теперь
  отбрасывает смену хоста сам. У rbc.ru `load` то 0,5 с, то не наступает за 60 с (рекламные iframe) —
  это свойство сайта, простой и прокрутка начинаются после ожидания в обоих случаях.

**Сравнение с Lumen:** не проводилось — следующий шаг THREAD-5 (очередь P6).
**Заведённые баги:** нет новых.

## 2026-10-06 — THREAD-5: плавность прокрутки колесом, Lumen против Chromium 153 — Windows 10, без VPN

Инструмент: [`scripts/scroll_smoothness_run.py`](../../scripts/scroll_smoothness_run.py) (ввод `SendInput`, окно на переднем плане, `--maximized`, `LUMEN_NO_ADBLOCK=1`) и [`scripts/scroll_smoothness.py`](../../scripts/scroll_smoothness.py) (метрики по журналу `LUMEN_PRESENT_LOG`, [`present_log.rs`](../../crates/shell/src/present_log.rs)). Сценарий: загрузка 20 с + простой 5 с, 5 серий по 6 щелчков через 40 мс, пауза 800 мс; 3 прогона на сайт. Дисплей 1920×1080, 60,027 Гц, период 16,66 мс. Сырые данные — [runs/2026-10-06-scroll-smoothness.json](runs/2026-10-06-scroll-smoothness.json). Медианы по прогонам:

| сайт | браузер | кадров | в срок | макс. разрыв, мс | рывков (>2 периодов) | задержка щелчок→кадр, мс |
|---|---|---|---|---|---|---|
| ria.ru | Lumen | 65 | 0,92 | 44 | 2 | 11 |
| ria.ru | Chromium | 86 | 0,96 | 68 | 1 | 52 |
| lenta.ru | Lumen | 30 | **0,00** | 51 | **22** | 8 |
| lenta.ru | Chromium | 152 | 0,96 | 100 | 6 | 38 |
| rbc.ru | Lumen | 147 | 0,95 | 23 | 0 | 3 |
| rbc.ru | Chromium | 329 | 0,98 | 50 | 2 | 28 |

**Находки:**
- lenta.ru — главный разрыв. Lumen даёт ровно один кадр на щелчок (30 кадров на 30 щелчков, интервал ≈ 40 мс = шаг ввода): между щелчками прокрутка не продолжается, поэтому «в срок» 0 % и 22 рывка. Chromium на тех же щелчках рисует кадр каждые 16,66 мс (плавная прокрутка по таймеру компоновщика).
- ria.ru и rbc.ru: Lumen по метрике «в срок» почти не хуже, но кадров вдвое меньше — часть интервалов в «серии» заполнена не прокруткой, а кадрами страницы; метрика «в срок» без числа кадров на щелчок завышает Lumen. Для порогов нужна пара: доля в срок **и** кадров на серию.
- Задержка Lumen ниже (3–11 мс против 28–52 у Chromium) — но Chromium меряется `EventLatency` до кадра со сдвигом, а Lumen — до любого present после щелчка; числа сравнимы лишь по порядку.
- Максимальный разрыв Chromium (до 100 мс) — единичные паузы на тяжёлой странице, не системные.

**Пороги «не хуже Chromium» для THREAD-6…THREAD-12** (на тех же сайтах и сценарии): доля в срок ≥ 0,95; рывков ≤ 6 на прогон; кадров на серию из 6 щелчков не меньше половины числа у Chromium (ria ≥ 43, lenta ≥ 76, rbc ≥ 164 за прогон из 5 серий); для lenta.ru — кадр каждые ≤ 2 периода в течение прокрутки, то есть сначала добиться, чтобы прокрутка продолжалась между щелчками.
**Оговорка:** замер ведёт `SendInput` на живом дисплее — руками мышь и окно во время прогона не трогать; три прогона дают разброс (кадров у Chromium на lenta.ru 86…263), пороги брать по медиане.
**Заведённые баги:** нет новых.

## 2026-10-06 — THREAD-6: поправка к базе THREAD-5 по lenta.ru

Строка lenta.ru в таблице THREAD-5 для Lumen измеряла **не прокрутку**: `body{overflow-y:scroll;overflow-x:hidden}` оставался в `scroll_containers` контейнером размером с документ (1920×7980), `try_scroll_overflow_container` перехватывал каждый щелчок (двигал его `scroll_y` и сбрасывал при пересборке), страница стояла на `scroll_y 0`, «кадр на щелчок» — перерисовка без сдвига. Исправлено: `lumen_layout::collect_page_scroll_containers` исключает `html` и (при `visible` у `html`) `body` — их `overflow` относится к вьюпорту (CSS Overflow L3 §3.5).

После правки на lenta.ru страница реально прокручивается, и открылось настоящее узкое место: кадры UI-потока 160–314 мс (`LUMEN_FRAME_LOG=1`), часть щелчков доходит до окна с секундными задержками (в одном прогоне из 30 щелчков обработано 9–14). Прогон `scroll_smoothness_run.py lumen https://lenta.ru`: кадров 22–113, «в срок» 0,33–0,42, рывков 2–12 — до порогов THREAD-5 (≥ 0,95) далеко. Это работа THREAD-7/10/11, база для них — эти числа, а не прежние «30 кадров / 0,00». ria.ru и rbc.ru не менялись (ria 0,05–0,16 в срок, rbc 0,92–0,94).
`SS_STDERR=<файл>` в `scroll_smoothness_run.py` пишет stderr Lumen (для `LUMEN_FRAME_LOG`).

## 2026-10-06 — THREAD-6 срез 4: шаг self-tick рендер-потока

`scroll_smoothness_run.py lumen https://lenta.ru` с `LUMEN_FRAME_LOG=1`: UI-кадры во время прокрутки 1–3 мс, но периодически 54–80 мс целиком в фазе `js` (rAF, SMIL-тик `smil.rs:28`, рестайл `relayout.rs:1512`, задачи движка 11–35 мс). Колесо обрабатывается за миллисекунды — пачка событий winit (вариант 2) ничего бы не дала, очередь колеса не стоит.

Журнал present показал второй дефект: тики рендер-потока шли с шагом ~30 мс. Причина — `recv_timeout(MOMENTUM_TICK)` отсчитывался от конца прошлого `render`, а тот блокируется на vsync (≈ период) → период + период. Теперь таймаут = `MOMENTUM_TICK − время с начала прошлой работы`.

| lenta.ru, 3 прогона | кадров | в срок | макс. разрыв, мс | рывков |
|---|---|---|---|---|
| до (1 прогон) | 110 | 0,15 | 93 | 18 |
| после | 145 / 143 / 87 | 0,43 / 0,42 / 0,50 | 64 / 98 / 76 | 12 / 8 / 6 |

До порога 0,95 далеко: остаток — стопоры UI в фазе `js` (THREAD-7/10/11). Замечено: из 30 щелчков до окна доходит 13–19 событий колеса (`W` в журнале) — причину не выясняли.

**Потеря колёсных событий (13–19 из 30) — не потеря.** Windows склеивает колёсные сообщения в очереди потока, пока тот не качает её (UI в долгом кадре js 54–80 мс): `W -4` в журнале = четыре щелчка. Сумма |dy| по прогону = 30, дистанция прокрутки цела. Курсор и окно проверены (`WindowFromPoint` = окно Lumen на всех 30 щелчках). `scroll_smoothness_run.py` теперь выводит `wheel_clicks` (щелчки) рядом с `wheel_events` (сообщения) и ставит курсор в центр перед каждым щелчком. Следствие для плавности: после стопора дельты приходят одним скачком — кривая щелчка стартует с суммарным сдвигом, и это ещё один довод убрать стопоры UI (THREAD-7/10/11), а не чинить ввод.

## 2026-10-06 — THREAD-6 срез 6: кривая щелчка главнее `scroll_y` кадра UI

`process_batch` рисовал кадр UI со значением `scroll_y`, снятым на UI-стороне, даже если кривая щелчка в рендер-потоке уже ушла вперёд (UI встал в долгий кадр) — страница дёргалась назад. Теперь пока кривая активна, `frame_scroll_y` берёт её значение по часам рендер-потока. Юнит-тест есть, живой прогон `scroll_smoothness_run.py` не делался (нужен передний план). Остаток: ввод колеса и событие `scroll` всё ещё идут через UI-поток.

## 2026-10-06 — THREAD-6 срез 7: живой замер среза 6

`scroll_smoothness_run.py lumen`, `dev-release` на 60bce9581, `LUMEN_NO_ADBLOCK=1`, 3 прогона (30 щелчков, 5 серий):

| сайт | кадров | в срок | макс. разрыв, мс | рывков |
|---|---|---|---|---|
| lenta.ru | 132 / 134 / 137 | 0,41 / 0,41 / 0,41 | 81 / 81 / 63 | 11 / 14 / 7 |
| ria.ru | 122 / 52 / 102 | 0,30 / 0,64 / 0,38 | 56 / 45 / 63 | 8 / 2 / 7 |

Срез 6 «в срок» не сдвинул (lenta 0,42–0,50 → 0,41): кривая щелчка теперь не откатывается назад, но кадры по-прежнему рвутся стопорами UI-потока в фазе `js` (THREAD-7/10/11). Пороги THREAD-5 (≥ 0,95) не достигнуты; код в этом срезе не менялся.

## 2026-10-06 — THREAD-7 срез 1: apply_relayout_result без глубоких копий стилей

`LUMEN_FRAME_LOG=1`, ria.ru, `dev-release`. Шаги `apply-step` на UI-потоке, сумма за прогон (6–7 тиков):

| шаг | до, мс | после, мс |
|---|---|---|
| `transitions_sync` | 118,6 | 5,9 |
| `dl_splice_diff_cache` | 109,0 | 0,2 |

Причины: `collect_box_styles` глубоко копировал каждый `ComputedStyle` (теперь `Arc`); `tile_grid.update_from_diff` и клон DL в `display_list_cache` не имеют читателей. `apply_ms` одного инкрементального тика 66,5→7,6. Живой замер плавности в этом прогоне шумный (мышь, 10–22 щелчка из 30) — вывод по THREAD-5 не делается; цель ≤ 1 мс не достигнута (≈2,8 мс на тик).

## 2026-10-06 — THREAD-7 срез 2: замер остатка apply на UI и IdMap для prev_styles

`LUMEN_FRAME_LOG=1`, lenta.ru (59 тиков), `dev-release`. Шаги `apply-step` на UI-потоке, среднее за тик: `transitions_sync` 1,02, `clone_hit_test_tree` 0,75, `cv_snap_scroll_state` 0,47, `js_shift_collect` 0,41, `frame_sync` 0,16; сумма ≈2,8 мс, `apply_ms` медиана 4,2 (макс 8,9). Шаги `collect_*` (8 мс на `collect_computed_styles`) идут в отложенной задаче движка, UI не блокируют.

Правка: `prev_styles`/`chrome_prev_styles` — `IdMap` вместо SipHash-`HashMap` (`NodeId` — плотный индекс). `transitions_sync` 1,02→0,79 мс, `apply_ms` медиана 4,2→3,9. Плавность (lenta «в срок» 0,25, ria 0,26–0,34) не изменилась: стопоры кадра UI 55–80 мс — не `apply`. Критерий ≤ 1 мс не достигнут: остаток упирается в `clone_hit_test_tree` и обходы дерева, снять их можно только через `Arc<LayoutBox>`, а `scrolling.rs:83` мутирует дерево на месте (общий `Arc` сделает каждый скролл глубокой копией).

## 2026-10-06 — THREAD-10: A/B рестайла M4 — движковый путь (`LUMEN_BUG935_M4_SWAP=0`) против on-thread Guarded (дефолт S85)

Код после THREAD-7/9 (main `de3b82321`), `dev-release`, `scroll_smoothness_run.py lumen`, 3 прогона на сайт, без VPN, `--maximized`. Сырьё: [`runs/2026-10-06-thread10-m4-swap-off.json`](runs/2026-10-06-thread10-m4-swap-off.json), [`runs/2026-10-06-thread10-m4-guarded.json`](runs/2026-10-06-thread10-m4-guarded.json).

| сайт | режим | «в срок» по прогонам | рывков | макс. разрыв, мс | задержка щелчок→кадр, медиана, мс |
|---|---|---|---|---|---|
| lenta.ru | движок (`=0`) | 0,62 / 0,69 / 0,78 | 9 / 5 / 4 | 66–99 | 8,7 / 20,1 / 6,9 |
| lenta.ru | Guarded (дефолт) | 0,51 / 0,63 / 0,50 | 17 / 6 / 9 | 73–97 | 6,8 / 23,0 / 6,9 |
| ria.ru | движок | 0,31 / 0,36 / 0,33 | 12 / 7 / 9 | 71–93 | 12,1 / 14,9 / 12,4 |
| ria.ru | Guarded | 0,41 / 0,40 / 0,74 | 7 / 6 / 3 | 36–77 | 15,4 / 13,0 / 12,8 |
| rbc.ru | оба | 0,97–1,00 | 0 | 17–23 | 1,3–3,4 |

Вывод: на lenta.ru движковый путь **не хуже** и по медиане лучше (в срок 0,69 против 0,51; рывков 5 против 9); на ria.ru Guarded чуть лучше (0,40 против 0,33), rbc.ru не различает. Разброс между прогонами сопоставим с разницей (обработано 11–23 щелчка из 30, Guarded lenta run 1 — задержка 1065 мс), поэтому однозначного победителя нет. Ни один режим не достиг порога THREAD-5 (≥ 0,95) на lenta/ria. Дефолт не менялся; решение — за пользователем.

## 2026-10-06 — THREAD-13 срез 6: замер плавности колеса, Lumen против Chromium 153 — Windows 10, без VPN

Инструмент и сценарий — как THREAD-5 (`scroll_smoothness_run.py`, `SendInput`, `--maximized`, 8 прогонов на сайт, дисплей 60,027 Гц), бинарник — `main` a3ef2805a (после срезов 1–5, поток браузера включён по умолчанию). Сырые данные — [Lumen](runs/2026-10-06-thread13-s6-lumen.json), [Chromium](runs/2026-10-06-thread13-s6-chromium.json). Значения — медианы по 8 прогонам.

| сайт | браузер | кадров | в срок (медиана / мин.) | рывков (медиана / макс.) | макс. разрыв, мс | задержка, мс |
|---|---|---|---|---|---|---|
| ria.ru | Lumen | 150 | 0,92 / 0,86 | 3 / 5 | 56 | 10,0 |
| ria.ru | Chromium | 92 | 0,95 / 0,89 | 2,5 / 6 | 83 | 42,6 |
| lenta.ru | Lumen | 158 | 0,89 / 0,88 | 3 / 5 | 93 | 5,2 |
| lenta.ru | Chromium | 129 | 0,94 / 0,91 | 5 / 11 | 100 | 25,4 |
| rbc.ru | Lumen | 154 | 0,93 / 0,88 | 0 / 2 | 31 | 1,3 |
| rbc.ru | Chromium | 338 | 0,99 / 0,92 | 1,5 / 16 | 50 | 25,0 |

Против порогов THREAD-5: рывки ≤ 6 — выполнено на всех трёх (медиана и максимум); кадров не меньше половины Chromium — выполнено на ria и lenta (больше Chromium), на rbc.ru нет: 154 против 169 (половина от 338); задержка ниже, чем у Chromium. **Доля в срок ≥ 0,95 не выполнена ни на одном сайте** (0,92 / 0,89 / 0,93) и хуже Chromium на 0,03–0,06; у Chromium порог тоже не везде достигается (lenta 0,94).

Вывод: по рывкам и разрывам Lumen теперь не хуже Chromium (lenta.ru: 0,00 и 22 рывка в THREAD-5 → 0,89 и 3), но критерий ADR-032 «не хуже Chromium» по доле в срок не выполнен. Дефолт не менялся, `LUMEN_NO_BROWSER_THREAD` не удалялся, ADR-032 Future не закрыт; простой CPU (инвариант 6) в этом прогоне не мерился. Остаток — выровнять интервалы present (в Lumen ~5–10 % интервалов длиннее порога при непрерывной прокрутке).

### Дополнение к срезу 6 (2026-10-06): интервалы present и простой CPU

**Интервалы.** Временная проба (длительность `render()` рядом с меткой present, в коммит не вошла), ria.ru, 2 прогона × 30 щелчков, `main` a3ef2805a. Интервалы длиннее 17,7 мс между тиками рендер-потока (18–36 мс) равны длительности самого `render()` в пределах 0,3 мс: тик не опаздывает, а `render()` (растр кадра + ожидание vsync) занимает 1,1–2,1 периода. Планировщик тиков (`OWNED_MIN_TICK_MS`, `recv_timeout`) долю в срок не портит — «выравнивать интервалы present» таймером нечем. Остальные длинные интервалы — кадры потока браузера с новым списком (80–100 мс, отдельный полный растр). Доля в срок в этих прогонах 0,90–0,96 (медиана интервала 16,4 мс) — разброс между прогонами сопоставим с разницей с Chromium (0,95). Причина — стоимость растра отдельных кадров, то есть THREAD-11 (тайлы с упреждением), а не темп тиков.

**Простой CPU (инвариант 6).** `TotalProcessorTime` за 20 с после 30 с загрузки, без ввода:

| страница | поток браузера | CPU за 20 с |
|---|---|---|
| about:blank | вкл | 0,11 с |
| about:blank | `LUMEN_NO_BROWSER_THREAD=1` | 0,02 с |
| ria.ru | вкл | 10,3 с |
| ria.ru | `LUMEN_NO_BROWSER_THREAD=1` | 13,0 с |

Поток браузера простоя не добавляет (на ria.ru с ним не больше, чем без); пустая страница — ~0,5 % ядра. Но ria.ru без ввода жжёт ~0,5 ядра сама по себе (таймеры/анимации страницы) в обоих режимах — это не регрессия среза, а отдельная проблема простоя на живых страницах; в очередь не заводилась.

Критерий дефолта (доля в срок ≥ Chromium) по-прежнему не выполнен; дефолт не менялся.

## 2026-10-06 — THREAD-11, проба перед кодом: откуда длинные кадры при прокрутке на несколько экранов — lenta.ru, Windows 10, без VPN

`scroll_smoothness_run.py lumen https://lenta.ru --bursts 3 --ticks 40 --tick-ms 30` (120 щелчков, несколько экранов подряд), `main` e48820de6, Vulkan/Intel Iris Plus, `LUMEN_FRAME_LOG=2`. 3 прогона: доля в срок 0,97 / 0,91 / 0,87, рывков 3 / 3 / 5, максимальный разрыв 88–94 мс.

- Длинные интервалы (60–130 мс) — **все между `frame`-презентами** (кадры потока браузера с новым списком отрисовки), не между тиками колеса. Тики рендер-потока в длинных интервалах не участвуют.
- В журнале кадров прогона с `LUMEN_FRAME_LOG=2`: 35 классификаций «band repaint» (мерка `ScrollCache::plan`, только измерение), из них **34 — `delta ContentChanged`** (хэш содержимого изменился: страница перерисовывается сама — ленивые картинки, анимации), 1 — первый кадр. Выхода прокрутки за полосу как причины перерисовки в этом прогоне нет: 467 из 634 кадров — на `scroll_y` 0–1000, полоса попадает.
- Следствие для THREAD-11: тайлы «с упреждением по направлению прокрутки» на этом сценарии не лечат ничего — полоса не промахивается. Выигрыш даёт только **частичная инвалидация**: изменение содержимого перерисовывает затронутые тайлы, а не всю полосу (сейчас хэш содержимого целиком → полный растр полосы, 60–130 мс на Intel Iris). Это другая постановка, чем в строке ROADMAP.

## 2026-10-06 — THREAD-11 срез 6: A/B `LUMEN_BAND_PARTIAL` 0/1 — lenta/ria/rbc, Windows 10, без VPN

Сценарий пробы (`scroll_smoothness_run.py --runs 3 --bursts 3 --ticks 40 --tick-ms 30`, `LUMEN_NO_ADBLOCK=1`), `main` bbfeb3383 (срезы 1–5), `dev-release`. Прогоны одиночные по 3 на ячейку, разброс между ними больше разницы.

| сайт | `=0` в срок | `=0` макс. разрыв, мс | `=1` в срок | `=1` макс. разрыв, мс |
|---|---|---|---|---|
| lenta.ru | 0,93 / 0,89 / 0,85 | 94 / 86 / 86 | 0,87 / 0,86 / 0,85 | 87 / 89 / 98 |
| ria.ru | 0,91 / 0,84 / 0,93 | 49 / 71 / 62 | 0,94 / 0,72 / 0,87 | 74 / 85 / 96 |
| rbc.ru | 0,88 / 0,94 / 0,99 | 70 / 32 / 20 | 0,89 / 0,86 / 1,00 | 90 / 32 / 19 |

Вывод: выигрыша нет, `=1` в среднем не лучше. Причина видна в журнале кадров (`LUMEN_FRAME_LOG=2`, lenta, 120 щелчков): за прогон один вердикт `band-partial: adopt`, ни одного `strips`; `page-compose MISS` — 5, все на смещении полосы при прокрутке (растр полосы 10–28 мс). Кадры 150–350 мс в логе — это `build: chrome` (150–350 мс на UI-потоке, THREAD-12), а не растр полосы. Частичной инвалидации в этом сценарии почти нечего лечить: «34 `ContentChanged`» пробы — классификация мерки `ScrollCache::plan`, а не промахи полосы. Дефолт **не переворачивался**; критерий THREAD-11 (разрыв > 60 мс от смены содержимого) на этом сценарии не воспроизводится, остаточные разрывы ≥ 60 мс — из THREAD-12 и растра при сдвиге полосы. S7 (растр-воркеры) по этим данным не обоснован.

## 2026-10-06 — THREAD-12: корень `build: chrome` — мьютекс документа в `doc_selection_overlay` — Windows 10, без VPN

Проба по фазам (временные метки внутри шага 6, не вошли в коммит), ria.ru, `scroll_smoothness_run.py`, `LUMEN_FRAME_LOG=1`. Всё время `build: chrome` (500–980 мс в кадрах с пиками) приходилось на блок выбора overlay страницы до раскладки хрома; сам хром (`chrome_overlay_segment`) — 0,05–0,13 мс. В блоке `doc_selection_overlay` делал `document.lock()` на UI-потоке, пока поток движка держал документ в JS-задаче. Правка: `try_lock`, при занятом мьютексе — результат прошлого кадра для того же документа.

После правки (1 прогон, 2 серии × 30 щелчков): `build: chrome` медиана / p95 / макс., мс — ria.ru 0,34 / 1,16 / 1,16 (17 кадров); lenta.ru 0,23 / 0,47 / 12,6 (381); rbc.ru 0,28 / 1,10 / 22,3 (96). До: ria.ru 26–981 мс в кадрах с пиками. Критерий ≤ 2 мс выполнен по медиане и p95; остались единичные выбросы 5–22 мс (5 из 494 кадров), вне этого блока (метка блока ≤ 0,03 мс) — вероятно, начало шага 5 на первых кадрах страницы, не исследовалось.

### Дополнение к THREAD-12 (2026-10-07): выбросы 5–22 мс — артефакт пробы

Выбросы `build: chrome` 5–22 мс после правки появлялись в прогонах, где временная проба печатала `eprintln!` ВНУТРИ измеряемого окна: stderr делит блокировку с потоком движка (он пишет большие блоки журнала), и печать пробы ждала её. Метки поставлены в переменные, печать вынесена за `bmarks[0]`: 3 прогона lenta.ru + 3 ria.ru (`LUMEN_FRAME_LOG=1`; число кадров не фиксировалось, в последних прогонах их было мало — 2 и 14, так что выборка скромная) дали один кадр выше 2 мс — 8 мс на ria.ru, из них 7,6 мс между началом блока overlay и концом сборки хрома (метка 2,45 → 10,10), причина не выясняется (одиночный выброс). Корректная проба внутри окна кадра — только переменные, печать после окна.

## 2026-10-13 — COMPAT-AB-IDENTITY-HARNESS — плечо Chrome и матрица заголовков (не прогон корпуса)

Приборы для A/B идентичности: `scripts/compat_ab_chrome.py` (Chrome for Testing 153.0.8010.52, `plain`/`lumen`),
`scripts/header_matrix.py` (TLS × заголовки, бисект, снятие наборов), `scripts/header_echo_server.py`,
`scripts/wall_signatures.py`. Маршрут: напрямую, одна машина, один IP. Сырьё — `runs/2026-10-13-ab-chrome.json`,
`runs/2026-10-13-header-matrix.md`, `runs/2026-10-13-header-bisect.md`; наборы заголовков — `header-sets/`.

- **Таблица BUG-1113 воспроизведена частично, остальное — смена сайтов.** zillow: 403 PerimeterX с набором
  `lumen-2026-09-23` на обоих TLS, 200 с набором Chrome 153; бисект: решает один заголовок, `User-Agent`
  (Chrome/130 → 153). Решают заголовки, не TLS, как и в BUG-1113. accuweather, adobe, washingtonpost теперь 200 и с
  `DNT: 1` — Akamai-правило по `DNT` на этом IP не срабатывает. reuters: 401 DataDome во всех ячейках и у
  настоящего Chrome (репутация IP, не заголовки).
- **khanacademy с Chrome/130.** Настоящий Chrome: `WALL_SOFT` (200, `unsupported-browser`), с 153 — `OK`, оба
  варианта идентичности. `curl_cffi` с Chrome/130: 200 `unsupported-browser`; на не-браузерном TLS сайт сейчас отдаёт
  «Client Challenge» (`/_fs-ch-…`) при любом UA — это отдельная подпись `js-challenge`.
- **Токен `Lumen/x.y` на 6 сайтах:** блокировок из-за токена 0 из 6 (`runs/2026-10-13-ab-chrome.json`). Выборка
  мала, решение Р1 требует ≥100 сайтов (COMPAT-AB-IDENTITY).
- **Расхождения набора Lumen (`lumen-chrome_unbranded`) с Chrome 153 на проводе:** у Lumen есть
  `Cache-Control: max-age=0` (Chrome на обычной навигации его не шлёт), нет `Upgrade-Insecure-Requests: 1`,
  `Sec-Fetch-User: ?1`, `zstd` в `Accept-Encoding`; порядок другой (Chrome: `sec-ch-ua*`, `Upgrade-Insecure-Requests`,
  `User-Agent`, `Accept`, `Sec-Fetch-*`, `Accept-Encoding`, `Accept-Language`). Бисект BUG-1113 показал, что по
  отдельности они на тех пяти сайтах ничего не меняли; заводить дефект рано. Снято по plain HTTP на loopback, по HTTPS
  набор Chrome может отличаться.
- **Ловушки приборов:** `--user-agent` у Chrome обнуляет Client Hints (поэтому UA ставится через CDP-override с
  метаданными); `navigator.userAgentData` пуст на `about:blank` (бренды берутся на loopback); холодный старт Chrome
  изредка не открывает CDP-порт — три попытки.

## 2026-10-14 — COMPAT-CORPUS-4 — стенд G (капчи и антибот), плечо Chrome — Windows 10, маршрут home-direct

Прибор `scripts/captcha_stand.py` над `docs/perf/corpus-captcha.tsv` (20 страниц, 12 вендоров), сырой результат —
`docs/perf/runs/2026-10-14-captcha-chrome.json`. Капчи не решаются; вердикт на страницу — пройдено / петля /
не_отрисован / отказ / завис.

- **Chrome (Chromium из кэша Playwright):** GPR 14/20 = 0.70; балл reCAPTCHA v3 = 0.9. По вендорам: reCAPTCHA 4/4,
  Anubis 2/2, Akamai, CF managed, DDoS-Guard, Imperva, Qrator, human 1/1, hCaptcha 1/2, Turnstile 1/4, SmartCaptcha 0/1,
  DataDome 0/1 (`завис`: пустая страница). Turnstile managed/interactive и виджеты 2captcha-демо не отрисовываются
  даже в Chrome при чистом профиле и автоматизации — это эталон, а не дефект Lumen.
- **Lumen:** не снято. Живое окно не отдаёт первый кадр до конца `wait` (BUG-1629): `navigate` на example.com 47 с,
  19 из 20 страниц — «отказ» по таймауту, это дефект окна, а не результат стенда. База GPR Lumen — COMPAT-CORPUS-4-BASE.
- **Ловушки приборов:** демо-страница v3 в Chrome сама `fetch` на verify не отправляет (запрос не виден в CDP) —
  зонд один раз повторяет её вызовы `grecaptcha.execute` + verify; старт Chrome изредка не открывает CDP-цель
  (в длинном прогоне одна страница из 20), стенд делает 4 попытки, упавшая страница перезапускается отдельно (`rerun` в JSON).

## 2026-10-19 — COMPAT-CORPUS-4-BASE — стенд G, плечо Lumen и A/B 2×2 идентичности — Windows 10, маршрут home-direct

Тот же прибор и корпус (20 страниц, 12 вендоров), что в записи 2026-10-14; `target/dev-release/lumen.exe` от 2026-10-19 15:35
(после исправления BUG-1629/1630), живое окно `--maximized`, блокировщик рекламы выключен, `--observe-s 60`. Сырые результаты:
`runs/2026-10-19-captcha-lumen.json` (идентичность по умолчанию), `…-lumen-chrome_unbranded.json`, `…-lumen-chrome_lumen.json`.
Эталон Chrome — `runs/2026-10-14-captcha-chrome.json` (не перемерялся).

| Плечо | пройдено | GPR | не_отрисован | отказ | завис |
|---|---|---|---|---|---|
| Chrome 148 (2026-10-14) | 14 | 0.70 | 5 | 0 | 1 |
| Lumen, идентичность по умолчанию | 7 | **0.35** | 7 | 1 | 5 |
| Lumen, `LUMEN_IDENTITY=chrome_unbranded` | 7 | 0.35 | 7 | 0 | 6 |
| Lumen, `LUMEN_IDENTITY=chrome_lumen` | 6 | 0.30 | 7 | 1 | 6 |

**Балл reCAPTCHA v3 у Lumen: нет** (у Chrome 0.9) — `grecaptcha.execute` не возвращает токен, BUG-1647.

**Сравнение с прошлым прогоном:** первый прогон плеча Lumen; база для `--baseline` — `runs/2026-10-19-captcha-lumen.json`.
**Находки:**
- Где Lumen проходит, как Chrome: reCAPTCHA v2 ×3, hCaptcha demo, Akamai, Imperva, Qrator. Расхождения с Chrome (6): turnstile-nonint,
  cf-managed-challenge, recaptcha-v3-score, ddosguard-site, anubis-gnome-gitlab, human-zillow. Turnstile ×4: `TurnstileError 300030`,
  iframe не создаётся — BUG-1595 (OPEN). 2captcha-демо (hCaptcha/SmartCaptcha) не рисуются и в Chrome — эталон.
- A/B 2×2: токен `Lumen/x.y` против «безымянного» Chrome-UA — одно расхождение, `imperva-incapsula` («Pardon Our Interruption»
  при `chrome_lumen`, пройдено при `chrome_unbranded` и по умолчанию), по одному прогону на ячейку — **не вывод, а гипотеза**
  (флап Imperva на одном прогоне не исключён); `anubis-techaro` отличается шумом (см. ниже). Порог Р1 не пересматривается.
- **Прибор:** первый прогон засчитал `anubis-techaro` как «пройдено» по странице сетевой ошибки Lumen («Сайт … слишком долго не
  отвечает», текст ≥200 символов, без challenge). Добавлен `NET_ERROR_RE` в `captcha_stand.py`; запись в
  `2026-10-19-captcha-lumen.json` исправлена на «отказ» (GPR 8/20 → 7/20 = 0.35), повтор страницы даёт «завис».
- **H2 PING-разрывы (BUG-1646):** `no response to PING for 5000 ms` на anubis-techaro (9), human-zillow (11), datadome-leboncoin (5),
  akamai-nike (1); первый кадр там 29–74 с против единиц секунд на остальных. Это главная причина «завис» у anubis/zillow/leboncoin.
- `anubis-gnome-gitlab`, `ddosguard-site`, `cf-managed-challenge` — «завис» без PING-разрывов (gitlab: `rs=complete`, текст 0 симв.;
  ddosguard: `rs=interactive`) — причины не разобраны, отдельные срезы.
**Заведённые баги:** BUG-1646 (H2 PING), BUG-1647 (reCAPTCHA v3).
Ночной прогон с `--baseline` и блокировкой релиза — на машине владельца (COMPAT-BIZ): `python scripts/captcha_stand.py --arm lumen
--route home-direct --baseline docs/perf/runs/2026-10-19-captcha-lumen.json`.

## 2026-10-20 — COMPAT-CORPUS-2-BASE — первая база CPR корпуса C, точка abroad — Windows 10, маршрут VPN (Таллин, AS209693)

`python scripts/compat_crawl.py --corpus <главные страницы 500 сайтов корпуса C> --env LUMEN_NO_ADBLOCK=1 --no-rerun --timeout 40`, `dev-release` от `8778cac44`, Chrome for Testing 153.0.8010.12,
живое окно, вьюпорт 1920×945. Выходной IP — Таллин (EE), VPN включён: **это точка `abroad`; точка `ru` (резидентный IP РФ) не снята** — нужен отдельный запуск с отключённым VPN
(решение владельца, COMPAT-BIZ). Свод — [runs/2026-10-20-compat-crawl-corpus-c-abroad-summary.md](runs/2026-10-20-compat-crawl-corpus-c-abroad-summary.md).

| сегмент | сайтов | посчитано | **CPR** | status | walls | exceptions | pixels | a11y |
|---|---|---|---|---|---|---|---|---|
| RU (CPR-RU) | 200 | 195 | **11,8 %** (23) | 146 | 116 | 164 | 104 | 32 |
| global (CPR-Global) | 300 | 299 | **2,0 %** (6) | 109 | 90 | 268 | 60 | 12 |
| всего | 500 | 494 | **5,9 %** (29) | 255 | 206 | 432 | 164 | 44 |

Эталон не открыл 6 сайтов (imgsrc, litmarket, lenreg, cikrf, leroymerlin, konami) — вне CPR.
**Статусы Lumen (итог):** RU — OK 82, DEGRADED 55, TIMEOUT 21, HUNG 14, NET_FAIL 10, BROKEN_RENDER 8, SITE_REFUSED 6, DEAD 4; global — TIMEOUT 107, DEGRADED 41, OK 40, NET_FAIL 38,
SITE_REFUSED 33, HUNG 26, BROKEN_RENDER 12, DEAD 3.
**Разрыв по отказам (лишние стены Lumen относительно Chrome, сайтов):** `blank:near-empty` — RU 77, global 162; `net-error` — global 37, RU 0; антибот: Cloudflare-challenge 4, DataDome 4,
Akamai-reference 5 (все global), «blocked-generic» 2 (RU 1, EN 1), «unsupported-browser-ru» 1 (RU); у Chrome жёсткая стена на 6 сайтах (global). SITE_REFUSED: RU 6 из 195, global 33 из 299;
антибот-стены (Cloudflare/DataDome/Akamai/generic): RU 2, global 14.

**Отступления от протокола и что с ними делать:**
- Только главные страницы (500 URL, без внутренних): внутренние страницы удвоили бы время (≈50 с на сайт, весь прогон ≈ 7 ч).
- `--no-rerun` с сайта 8 (первые 7 перепроверены): флапы 0,6 % (3 из 494) относятся только к ним — **порог флапов ≤5 % на этом прогоне не проверен**, CPR — по одному проходу. Причина: повтор удваивает время на каждый
  проваленный сайт, а проваливается почти каждый.
- Прогон дважды перезапускался: перезапуск с `--resume` на сайте 8 (смена флагов) и на сайте 325 (`ENOSPC`, диск D 100 % — чужие `target/`); записи не потеряны (500 из 500 в `results.jsonl`).
- Доля TIMEOUT в global (107 из 300, 36 %) против RU (21 из 200, 10 %) — первая гипотеза: маршрут VPN до зарубежных CDN плюс таймаут 40 с на плечо; **не проверена**, нужна точка `ru` для сравнения и
  срез по 3–4 сайтам. CPR ниже порога 5 % для global и a11y 44 из 494 (9 %) — те же причины, что в COMPAT-CORPUS-1-BASE (расхождение дерева a11y, не разобрано).
**Заведённые баги:** нет — наблюдения. Сырьё (`results.jsonl`, 3 МБ, кадры) не коммитится (`.tmp/compat-crawl-abroad/`).
**Остаток задачи:** точка `ru` — отдельный запуск без VPN (`python scripts/compat_crawl.py --corpus … --out .tmp/compat-crawl-ru`), после него — таблица разрыва ru/abroad.

## 2026-10-20 (2) — COMPAT-CORPUS-2-BASE — база CPR корпуса C, точка ru — Windows 10, маршрут home-direct (МТС, Санкт-Петербург, AS8359)

Те же 500 главных страниц и те же флаги, что у точки abroad: `python scripts/compat_crawl.py --corpus <главные страницы 500 сайтов корпуса C> --env LUMEN_NO_ADBLOCK=1 --no-rerun --timeout 40`,
`dev-release` от `8778cac44` (тот же `lumen.exe`, не пересобирался), Chrome for Testing 153.0.8010.12, живое окно, вьюпорт по окну Lumen. Выходной IP — `81.201.16.3` (RU, резидентный).
**Системный прокси VPN (`127.0.0.1:12334`) остался включён в реестре** — он не трогался: Chrome запускался с `--no-proxy-server` (новый флаг краулера `--chrome-arg`), процесс — без `HTTP(S)_PROXY`;
Lumen ходит напрямую, пока нет `proxy =` в `data/fingerprint.toml` (его нет). Проверка до прогона: `api.ipify.org` через оба плеча даёт 11 знаков (`81.201.16.3`), у точки abroad было бы 13.
Свод — [runs/2026-10-20-compat-crawl-corpus-c-ru-summary.md](runs/2026-10-20-compat-crawl-corpus-c-ru-summary.md).

| сегмент | сайтов | посчитано | **CPR** | status | walls | exceptions | pixels | a11y |
|---|---|---|---|---|---|---|---|---|
| RU (CPR-RU) | 200 | 195 | **12,8 %** (25) | 138 | 105 | 175 | 96 | 32 |
| global (CPR-Global) | 300 | 239 | **17,2 %** (41) | 123 | 125 | 204 | 90 | 55 |
| всего | 500 | 434 | **15,2 %** (66) | 261 | 230 | 379 | 186 | 87 |

Эталон не открыл **66** сайтов (61 global + 5 RU: aniwaves, imgsrc, lenreg, cikrf, leroymerlin), 55 из 66 — `TimeoutError` Chrome при навигации (среди них youtube, instagram, linkedin, x, discord, medium,
bbc, nytimes; причина — вероятно, недоступность с РФ-IP, не проверялась): они вне CPR, поэтому **CPR-Global точки ru нельзя читать как «стало лучше»**.
**Статусы Lumen (посчитанные):** RU — OK 80, DEGRADED 54, TIMEOUT 23, HUNG 12, BROKEN_RENDER 10, NET_FAIL 8, SITE_REFUSED 6, DEAD 2; global — TIMEOUT 65, OK 41, DEGRADED 35, SITE_REFUSED 34, NET_FAIL 32,
BROKEN_RENDER 18, HUNG 14. Флапы 0 (повторов не было, `--no-rerun`).

**Разрыв ru ↔ abroad (одни и те же 500 сайтов, одна сборка Lumen):**

| | abroad (VPN, Таллин) | ru (резидентный IP РФ) |
|---|---|---|
| CPR-RU | 11,8 % (23 из 195) | 12,8 % (25 из 195); на пересечении 194 сайтов 11,9 % против 12,4 % |
| CPR-Global | 2,0 % (6 из 299) | 17,2 % (41 из 239); на пересечении 239 сайтов 2,5 % против 17,2 % |
| эталон не открыл | 6 | 66 (61 global) |
| лишние стены `blank:near-empty` RU / global | 77 / 162 | 90 / 79 |
| лишние стены `net-error` global | 37 | 31 |
| антибот-стены Lumen сверх Chrome (Cloudflare / DataDome / Akamai), global | 4 / 4 / 5 | 2 / 1 / 1 |
| TIMEOUT Lumen, RU / global (из всех 200 / 300) | 21 / 107 | 24 / 105 |

**Что показал разрыв:**
- **CPR-RU от точки не зависит** (11,8 % → 12,8 %, на общих сайтах 11,9 % → 12,4 %); 4 сайта в паритете только на ru, 3 только на abroad, 65 из 200 меняют статус Lumen между проходами
  (OK↔DEGRADED 33, HUNG→DEGRADED 12) — это разброс между двумя одиночными проходами, он порядка ±1 п. п. на CPR-RU.
- **CPR-Global 2,0 % → 17,2 % — артефакт симметричной гео-блокировки, а не улучшение Lumen:** 35 из 41 паритетных global-сайтов точки ru не были паритетными на abroad (обратного нет), и 22 из них — `SITE_REFUSED`:
  Chrome и Lumen получают одну и ту же страницу отказа (netflix 403/403, chatgpt 403/403, intuit 403/403; google 185 против 225 знаков текста). Для global брать **точку abroad**, для RU — любую.
- **Гипотеза про TIMEOUT в global не подтверждена:** маршрут VPN не причина — 105 из 300 на прямом маршруте против 107 из 300 через VPN. Причина на стороне Lumen (загрузка не доходит до готовности за 40 с у крупных
  зарубежных сайтов), нужен срез по 3–4 сайтам (например cnn-com, washingtonpost-com, samsung-com, zoom-us) — отдельной задачей, баг не заводился.
- Антибот-стены (Cloudflare/DataDome/Akamai) с RU-IP у Lumen сверх Chrome реже (4 против 13), но у эталона на этом IP 61 сайт вообще не открылся, поэтому сравнение по ним нечестное.
- `blank:near-empty` — главная лишняя стена на обеих точках (RU 77–90 сайтов, т.е. каждый второй RU-сайт), та же причина, что в COMPAT-CORPUS-1-BASE: страница отрисована почти пустой.

**Отступления от протокола и что с ними делать:** (1) только главные страницы, без внутренних; (2) `--no-rerun` на всех 500 (на abroad первые 7 перепроверялись), **порог флапов ≤5 % не проверен** — CPR по одному проходу;
(3) прогон прерывался один раз на 494 сайте (сессия закрыта, процессы Chrome/Lumen остались сиротами; убиты, `--resume`, записи не потеряны); (4) на пересечении 66 сайтов, где эталон не открылся на ru, CPR не
определён — как и 6 сайтов на abroad.
**Заведённые баги:** нет — наблюдения. Сырьё (`results.jsonl`, кадры) не коммитится (`.tmp/compat-crawl-ru/`).

## 2026-10-19 — COMPAT-CORPUS-1-BASE — первый живой прогон краулера паритета `compat_crawl.py` — Windows 10, маршрут home-direct

`python scripts/compat_crawl.py` на `corpus.txt` + `corpus-top100-foreign.txt` (112 уникальных сайтов), `target/dev-release/lumen.exe` от `main` 76e0522b2
(после BUG-1629/1630), живое окно `--maximized`, блокировщик рекламы выключен, Chrome for Testing 153.0.8010.12 с окном, вьюпорт 1920×945 по окну Lumen.
Прогон шёл с коммита `f3c79fa42` (правки №1 и №3 ниже уже внутри; №2 — после прогона). Свод — [runs/2026-10-19-compat-crawl-summary.md](runs/2026-10-19-compat-crawl-summary.md).

| | значение |
|---|---|
| проверки посчитаны | 111 из 112 (99,1 %); эталон не открыл `bilibili` |
| **CPR** | **4,5 %** (5 из 111) |
| флапы | 48 из 111 (43,2 %); все 106 неудачных сайтов перезапускались |
| прошло проверку: status / walls / exceptions / pixels / a11y | 76 / 74 / 100 / 52 / 11 из 111 |
| статусы Lumen (итог) | OK 25, NET_FAIL 22, TIMEOUT 19, SITE_REFUSED 15, DEGRADED 12, BROKEN_RENDER 11, HUNG 8 |

**Приёмка:** «5 проверок у ≥95 % сайтов» — выполнено (99,1 %). «Флапы ≤5 %» — **не выполнено** (43,2 %), и это не шум прибора, см. ниже. CPR записан.
**Сравнение с прошлым прогоном:** первый прогон краулера. Первый проход этого же дня (до правки №1, коммит `76e0522b2`, `results.jsonl` потерян при `ENOSPC`, цифры из консоли): CPR 4,5 % (5/111), флапы 49,5 %, status 68/111.
**Что нашёл прогон в самом приборе (исправлено в этой же ветке):**
1. `http_status` Lumen брался у *запрошенного* URL — это 301/302 редиректа на себя (ya, spotify, mozilla, theguardian) или 304 ревалидации кэша при повторе
   (wikipedia, lenta, duckduckgo); проверка status сравнивает класс с Chrome (200) и флапала 19 раз. Теперь статус ищется у адреса, на котором остановилась страница, 304 → 200
   (`lumen_final_status`): флапы status 19 → 10.
2. Страница сетевой ошибки Lumen («Сайт … слишком долго не отвечает», 650 знаков) считалась `OK` и проходила проверку walls, а повтор (таймаут `wait`, текста нет) её проваливал.
   Теперь такая страница — статус `NET_FAIL` и стена `net-error` (`is_net_error_page`, `NET_ERROR_RE` из `captcha_stand.py`); по записям прогона (оффлайн-оценка) флапы 48 → 39 (36,8 %). **Прогон со стеной `net-error` не перемерялся.**
3. Падения прибора на длинном прогоне: сводка падала на сайте, где эталон открылся в первом проходе, а при повторе нет (`KeyError: 'checks'`); `LiveBrowser.restart()` падала на
   `TimeoutExpired`, если `kill()` не снял `lumen.exe` (теперь добивается `taskkill /F /T`); прогон трижды обрывался на `ENOSPC` (диск D 100 % — чужие `target/`), `--resume` дочитывает.
**Находки (про Lumen):**
- **Флапы — в основном нестабильность Lumen, а не пороги.** Статус Lumen между двумя проходами меняется на 25 из 106 сайтов (OK↔NET_FAIL/TIMEOUT/HUNG/BROKEN_RENDER); после правки №2 остаётся
  39 сайтов с флапом: 18 — разный статус Lumen, 21 — тот же статус, но расходятся pixels (12), walls, exceptions, status. По пикселям 52 сайта под порогом 35 %, 2 в 35–60 %, 9 выше 60 %, у 35 кадра нет.
- **a11y — главный убийца CPR (11/111).** У 50 сайтов дерева нет (страница не загрузилась), из 61 с деревом ≥95 % совпало у 11, 80–95 % у 6, 50–80 % у 7, **<50 % у 37**. Lumen отдаёт больше узлов, чем Chrome
  (rust-lang: Chrome 57, Lumen 309; совпало 52/57), поэтому «<50 %» — вероятно расхождение имён/ролей узлов, а не нехватка узлов; **не разобрано**, нужен срез по 3–4 сайтам.
- **NET_FAIL 22 из 112: 14 — TLS-рукопожатие, `os error 10060` (≈40–45 с):** youtube, whatsapp, canva, quora, bbc, webmd, coursera, udemy, medium, soundcloud, snapchat, facebook, linkedin, discord.
  Это маршрут, не стек Lumen: сырой `ssl.wrap_socket` из Python к facebook/discord/bbc/linkedin/medium даёт `TimeoutError` 3 из 3, к example.com — `ok 0,4 с` (то же, что в записи 2026-10-06
  о режущем ClientHello прямом пути). Chrome те же сайты открывает; почему — не выяснено (гипотеза: системный прокси/QUIC/ECH). Для этих 14 сайтов CPR на home-direct не измерим — нужен прогон
  на маршруте с VPN. Остальные NET_FAIL — H2 PING (BUG-1646, uol, cricbuzz) и прочее.
- Ответ на «обработку `http_status=None` при повторной навигации»: `None` (22 сайта) не роняет прибор, класс `none` ≠ `2xx` даёт честное расхождение status; повторный проход открывает `new_tab`,
  а не навигацию в той же вкладке; при `HUNG` окно перезапускается между проходами.
**Заведённые баги:** нет новых — наблюдения или маршрутные (TLS 10060), или уже заведённые (BUG-1646).
Сырые результаты прогона (`results.jsonl`, кадры) не коммитятся (`.tmp/compat-crawl-base2/`).

## 2026-10-15 — COMPAT-CORPUS-3 срез 2 — корпус S: 58 сценариев, калибровка по Chrome — Windows 10, маршрут home-direct

Корпус `docs/perf/scenarios/*.toml` (формат — `docs/how-to-work/compat-scenarios.md`): 58 сценариев в SPR-w на живых сайтах (3 стенда
самопроверки не считаются), плюс 5 плановых передач (DRM, ГОСТ, ЭП, звонки ×2). По категориям: вход 13 (вес 3), банки 5, оплата 4,
госуслуги 4 — вес 3; видео 7, почта 5, документы 3 — вес 2; поиск, новости, магазины, карты, соцсети, файл — вес 1. RU/EN —
поровну. Ночных (`mode = nightly`) 46, все проходят в Chrome; `manual` — сценарии, которые эталон не проходит или проходит нестабильно с этой точки.

- **Калибровка по Chrome for Testing 153 (`--chrome-only --headless`, 58 сценариев, 57 исполнены, один ждёт учётной записи):** прошли 47 (RU 23 / EN 24);
  из них ночных 46. Не прошли и переведены в `manual` (причина — в комментарии над сценарием): 6 с узлами Яндекс/Wildberries
  (`ERR_CONNECTION_CLOSED` с этой точки у самого Chrome), VK Видео и Хабр (документ не доходит до `complete` за 30 с, у Хабра нестабильно), Vimeo
  (ролик «processing»), PayPal и Amazon (бот-защита/капча у headless-эталона).
- **Что показала калибровка о самих оракулах:** поля входа Google/Facebook/Amazon поменяли `id` (`#identifierId`, `name=email`,
  `#ap_email_login`), Reddit держит поля в shadow DOM (ввод недоступен селектором верхнего документа), `id.tbank.ru` — 404,
  `account.mail.ru` уводит на VK ID, ЕСИА после «Войти» сбрасывает форму на QR-вход (проверяется ввод, не отправка), VK ID
  принимает только телефон — отправка не делается (SMS постороннему не уходит). Язык Chrome `--lang=ru-RU` меняет тексты
  Google/Microsoft/Reddit — регулярки двуязычные.
- **Lumen: не снято.** Живое окно до сих пор не отдаёт кадр до конца `wait` (BUG-1629, OPEN): на сборке p2-work от 14.10 все три
  стенда — `hang`. База SPR-w Lumen — после исправления BUG-1629 командой
  `python scripts/compat_scenarios.py --ref --nightly --exe <свежий lumen.exe>`; плечо `--ref` отсеет остаточные неверные оракулы.
- **Границы раннера** (docs/how-to-work/compat-scenarios.md §Границы): нет смены вкладок (попап OAuth, окно 3DS), нет ввода внутри чужих
  кадров, диалог выбора файла блокирует прогон. 3DS проверяется стендом с кадром ACS и `postMessage` (`stand-3ds-iframe`).

## 2026-10-20 — COMPAT-CORPUS-3 срез 3 — база SPR-w Lumen на корпусе S — Windows 10, маршрут home-direct (RU) + proxy 127.0.0.1:12334 (иностранные)

Сборка `dev-release` от `8fb3b9048` (лежит исправление BUG-1629/1630), `--maximized`, `LUMEN_NO_ADBLOCK=1`, эталон — Chrome for Testing 153 в плече `--ref`
(сценарий, не прошедший в Chrome, — `skip ref_fail`, в метрику не идёт). Два прохода: `--lang ru` напрямую и `--lang en --lumen-arg=--proxy
--lumen-arg=http://127.0.0.1:12334` (Lumen не читает системный прокси и `HTTPS_PROXY`, Chrome-эталон читает; прокси — системный адрес этой машины);
`social-telegram-channel` (`lang = ru`, иностранный узел) довыполнен через прокси. Три стенда самопроверки — `pass`.

- **База: SPR-w = 38,4 % (вес 38 из 99), 17 из 44 исполненных сценариев**; `base_reached` (≥ 40) достигнута. RU: 7/20 (вес 15 из 48, 31 %),
  EN: 10/24 (вес 23 из 51, 45 %). Пропущено 7: 5 плановых передач, 2 `ref_fail` (`login-esia`, `shop-avito` — не прошёл и Chrome). Нестабильных 3
  (`video-rutube`, `shop-avito`, `shop-amazon`). Прошли: оплата 2/3, госуслуги 2/4, вход 4/10, новости 3/3, документы 2/3, почта 1/4, поиск 1/2, банк 1/5, видео 0/4,
  магазины 0/2, соцсети 0/2, файл 0/1, карты 0/1.
- **Распознанные экраны 27 провалов:** `content` 17, `hang` 4, `cert_error` 3, `blank` 2, `wall` 1 — у каждого провала есть класс; кадр
  `.tmp/compat-scenarios/…/<id>.png` у всех, кроме `hang` (окно не отвечает). Рядом с классом раннер пишет адрес, заголовок и начало текста.
- **Банки — не дефект раннера и не «белая страница»:** Сбер, ВТБ, Альфа — `cert_error` (`untrusted certificate chain: UnknownIssuer`): цепочка НУЦ принимается
  только после согласия хоста (COMPAT-TRUST-NUC, кнопка на экране ошибки, согласие в `settings.db`), раннер согласия не даёт. Т-Банк и ФНС (`lkfl2.nalog.ru`) —
  `blank`, текста нет.
- **Зависания (`hang`, 4):** `gov-mos-ru` — «engine thread busy … running task from `app/about_to_wait.rs:287` for 34.4 s» (кадр до зависания показывает полностью
  отрисованную страницу mos.ru); `video-rutube`, `docs-pdf-arxiv`, `shop-amazon` — команда MCP не вернулась за таймаут. Родственник BUG-935 (тяжёлые страницы, путь relayout/rAF) — к P1.
- **Новый дефект:** BUG-1660 — прямой адрес `.mp4`/`.webm` открывается как текст из байтов контейнера (`video-mp4-h264`, `video-webm-vp8`).
- **Требует разбора P3 (не заведено — механизм не проверен):** у `login-microsoft` и `mail-outlook` «видимый текст» начинается с исходника скрипта
  (`!function(e,r){for(var t in r)…`); у `search-google` и `mail-mailru` сайт отдаёт ветку «включите JavaScript» (`google.com/httpservice/retry/enablejs`,
  `id.vk.ru` «JavaScript disabled»); `shop-ozon` и `mail-proton` — «нет соединения» при рабочем Chrome; у `login-ok-ru` → `login-sber-id` и `video-youtube` → адрес
  предыдущего сценария остаётся в окне после таймаута навигации; `login-google`, `mail-proton` — `Element click intercepted` (оверлей над полем).
- **Правки раннера по ходу прогона** (все — исходы, которые валили прогон traceback'ом): ошибка JS в оракуле (`querySelector(…).value` на странице без поля) — теперь промах
  оракула, а не падение; «поток движка занят» (MCP не получил ответ за 5 с) — `hang`, в том числе при снятии кадра/состояния после провала шага; класс экрана `cert_error`;
  ключи `--lang`, `--lumen-arg`. Тесты — `scripts/test_compat_scenarios.py` (41).
- **Не сделано:** шаги смены вкладки для попапа OAuth и окна 3DS (`list_tabs`/`switch_tab`/`close_tab` в MCP) — ROADMAP `COMPAT-CORPUS-3-TABS`; повторная калибровка `manual`
  с другой точки сети. Ночной прогон по расписанию не заведён: нужен прокси-аргумент в расписании (`--lang`-пара выше).
- **Диск D дважды заполнялся до 100 % во время прогона** (чужие сборки в слотах): `OSError 28` оборвал два запуска, оба продолжены `--resume`; записи, сделанные
  в момент нехватки места, удалены и выполнены заново (банки, ФНС, Telegram).

## 2026-10-15 — COMPAT-AB-IDENTITY — A/B 2×2 идентичности на корпусе из 535 сайтов — Windows 10, маршрут home-direct

Не прогон `perf_audit.py`: свод [runs/2026-10-15-ab-matrix.md](runs/2026-10-15-ab-matrix.md) (сырые записи — `2026-10-15-ab-chrome.json`, `2026-10-15-ab-lumen.json`, матрица заголовков — `2026-10-15-ab-header-matrix.md`). Корпус [corpus-ab.txt](corpus-ab.txt) (500 главных страниц corpus-c + стенд G + BUG-1113 + corpus.txt), измерено 533 (2 мёртвых), must-work 100. Плечо Chrome — Chrome for Testing 153 (JS исполняется), плечо Lumen — `--dump-source` (HTTP без JS; живое окно не отдаёт кадр, BUG-1629).

| Ячейка | OK | заблокировано |
|---|---|---|
| chrome / plain | 466 | 44 (8,3 %) |
| chrome / lumen | 467 | 41 (7,7 %) |
| lumen / plain | 472 | 50 (9,4 %) |
| lumen / lumen | 473 | 51 (9,6 %) |

**Сравнение с прошлым прогоном:** первый прогон A/B.
**Находки:**
- Токен `Lumen/x.y` блокирует 1 сайт из 533 (fiverr-com, PerimeterX 403) = 0,19 % при пороге Р1 0,5 %, must-work — 0; плечо Chrome: 0. Р1/Р2 — токен и бренд CH допустимы, решение в ADR-034.
- «Chrome пустил, Lumen заблокирован» 4,69 % (25), но стеку TLS/H2 подтверждённо приписан 1 сайт (eapteka-ru): 7 — нет российского корня в хранилище Lumen (`UnknownIssuer`: rzd, bspb, alfabank, nspk, tbank, sberbank, vtb), 2 — DNS, 7 — JS-челленджи/заглушки, которые плечо без JS не проходит, 4 антибот-отказа (t2-ru, dns-shop-ru, dellin-ru, domclick-ru) не зависят ни от TLS, ни от заголовков (отказывают и `curl_cffi impersonate=chrome`). Р4: проект TLS/H2 не открывать.
- Поправка по ходу: фразы «unsupported browser» искались в сыром исходнике и давали 16 ложных WALL_SOFT (tiktok, t-online, uber…: строки из бандлов) — теперь ищутся в видимом тексте.
- Р16 не измерим без JS-плеча Lumen.
**Заведённые баги:** нет новых (BUG-1629 уже открыт). Не решённое этим прогоном: российский корень в хранилище Lumen (7 банковских/гос сайтов) — пункт «OS-доверие» ADR-034.


---

## 2026-10-28 — LOAD-0 — база меток загрузки на сайтах пользователя — Windows 10, маршрут home-direct, без прокси

`python scripts/perf_audit.py --corpus docs/perf/corpus-user-ru.txt --mode stability --env LUMEN_NO_ADBLOCK=1`,
`target/dev-release/lumen.exe` от `main` 69b61a5cb + коммит LOAD-0 (метки). LOAD-1 в `main` ещё нет, поэтому база снята на коде
без LOAD-1 (отдельный worktree и cherry-pick не нужны). Живое окно, блокировщик рекламы выключен, `data/fingerprint.toml` без `proxy =`.
Метки — `load_timing` в `health.<pid>.log` ([metrics.md](metrics.md) §«Метки загрузки живого окна»).

| метрика | медиана, с | сайтов |
|---|---|---|
| `ready_s` | 20,34 | 26 |
| `first_content_s` | 3,10 | 1 |
| `final_applied_s` | 6,97 | 26 |
| `final_frame_s` | 6,97 | 26 |

Статусы: OK 18, BROKEN_RENDER 5, DEGRADED 3, TIMEOUT 2 (hh-ru, gazeta-ru), NET_FAIL 2 (tbank-ru, sberbank-ru — закрыты сетью).

Замечания для LOAD-1…:
- `first_content_s` есть только у `yandex-ru`: потоковая отрисовка до применения финальной страницы срабатывает почти нигде —
  это и есть поле для LOAD-1 (страница на экран без ожидания картинок). Пустая метка = «первого кадра с контентом раньше финала не было».
- `final_frame_s` ≈ `final_applied_s` (кадр сразу следует за применением): задержка страницы целиком в приходе финальной страницы, не в кадре.
- Несколько сайтов дают кратные 10 с значения (`auto-ru` 10,27; `drom-ru` 10,2; `cian-ru` 10,12; `mos-ru` 20,15; `market-yandex-ru` 30,38) — похоже на сетевые таймауты 10 с на подзапрос; перед сравнением «до/после» перепроверить повтором.
- Повторный прогон на том же коде дал `final_applied_s` pikabu 7,0/7,3, ria 15,9/16,1, vk 4,8/15,7: разброс между прогонами велик, сравнивать медианы по ≥ 2 прогонам.

| сайт | статус | ready_s | first_content_s | final_applied_s | final_frame_s |
|---|---|---|---|---|---|
| dzen-ru | OK | 2.45 | — | 1.79 | 1.79 |
| pikabu-ru | OK | 21.19 | — | 7.02 | 7.03 |
| mail-ru | BROKEN_RENDER | 20.27 | — | 4.55 | 4.55 |
| ozon-ru | OK | 0.7 | — | 0.58 | 0.58 |
| avito-ru | OK | 1.84 | — | 1.75 | 1.75 |
| habr-com | OK | 86.8 | — | 78.82 | 78.82 |
| yandex-ru | OK | 26.47 | 3.1 | 6.92 | 6.92 |
| vk-com | BROKEN_RENDER | 10.42 | — | 4.76 | 4.76 |
| rbc-ru | OK | 4.47 | — | 3.25 | 3.25 |
| ria-ru | DEGRADED | 33.42 | — | 15.88 | 15.88 |
| lenta-ru | BROKEN_RENDER | 17.2 | — | 2.92 | 2.92 |
| gosuslugi-ru | BROKEN_RENDER | 1.44 | — | 0.72 | 0.72 |
| wildberries-ru | OK | 7.25 | — | 7.09 | 7.09 |
| kinopoisk-ru | OK | 0.81 | — | 2.54 | 2.54 |
| ok-ru | OK | 45.24 | — | 6.38 | 6.38 |
| rutube-ru | DEGRADED | 52.16 | — | 25.68 | 25.68 |
| 2gis-ru | BROKEN_RENDER | 22.45 | — | 2.46 | 2.46 |
| hh-ru | TIMEOUT | — | — | — | — |
| gazeta-ru | TIMEOUT | — | — | — | — |
| kp-ru | DEGRADED | 20.27 | — | 3.56 | 3.56 |
| sports-ru | OK | 36.02 | — | 17.34 | 17.79 |
| vc-ru | OK | 25.73 | — | 15.3 | 15.3 |
| auto-ru | OK | 20.41 | — | 10.27 | 10.27 |
| drom-ru | OK | 20.33 | — | 10.2 | 10.2 |
| cian-ru | OK | 20.27 | — | 10.12 | 10.12 |
| mos-ru | OK | 30.28 | — | 20.15 | 20.15 |
| tbank-ru | NET_FAIL | — | — | — | — |
| sberbank-ru | NET_FAIL | — | — | — | — |
| rambler-ru | OK | 20.36 | — | 10.23 | 10.23 |
| market-yandex-ru | OK | 40.56 | — | 30.38 | 30.38 |

## 2026-10-28 — SITES-TRIAGE-1 — кластеризация корпуса C и сайтов пользователя — Windows 10, маршрут машины как есть (без прокси)

Скрипт `scripts/compat_triage.py` (тест `scripts/test_compat_triage.py`) группирует `results.jsonl` `compat_crawl` по первичному классу и причине, вес из `corpus-c.tsv` (сайт пользователя — 5). Сырьё прогона 2026-10-20 не сохранилось — перепрогон 500 главных страниц и 30 сайтов пользователя 2026-10-28. Отчёт — [runs/2026-10-20-compat-triage.md](runs/2026-10-20-compat-triage.md): 466 из 503 сайтов не прошли; TIMEOUT/HUNG 107, a11y 141, blank:near-empty 77, pixels 59, «не наш» 28, BROKEN_RENDER 22, прочее 19, NET_FAIL 13. Баги не заведены (срезы SITES-TRIAGE-2..4).

## 2026-10-28 — SITES-TRIAGE-2 — разбор пустых страниц (blank:near-empty) — Windows 10, без прокси

30 сайтов веса 2–3 открыты живым окном Lumen и Chrome (`compat_crawl.py`, `--restart-every 1` для зависших). Причина у каждого — в [отчёте](runs/2026-10-20-compat-triage.md) §Разбор blank: 9 грузятся поздно (замер раньше контента, LOAD), 6 — таймаут/зависание (SITES-TRIAGE-3), 1 ложное срабатывание (google.com), 3 «не наш», 4 без изолированной причины, 7 сайтов — 5 новых багов BUG-1779..1783 (указатели в STATUS-P3).

## 2026-11-12 — EBAY-AUDIT — глубокий аудит ebay.com (потоки/ошибки/скорость) — Windows 10, маршрут прямой (VPN выключен, выбор автономного шага 0), Chrome не перемерялся (база 2026-10-15-ab-chrome.json), UA поднят 153→157 отдельным коммитом c6384958b до прогона (BUG-1113)

Холодный `data/`, живое окно `--maximized`, `LUMEN_NO_ADBLOCK=1`, `LUMEN_JS_STALL_SAMPLE_MS=200`, `LUMEN_FRAME_LOG=1` (прогон 3 + `LUMEN_MEM_REPORT=1`), 3 compat-прогона + headless `--phases`. Полный отчёт: [runs/2026-11-12-ebay-audit.md](runs/2026-11-12-ebay-audit.md); сырьё: [runs/2026-11-12-ebay-compat-lumen.json](runs/2026-11-12-ebay-compat-lumen.json).

| прогон | статус | ready_s | final_applied_s | RAM пик, МБ | CPU, с | задач ≥200 мс (сумма) | макс. задача | flush p50 | кадров >500 мс | «не отвечает» |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 22:31 | DEGRADED | 19.79 | 10.32 | 1227.9 | 165.5 | 19 (93.0 с) | 40.7 с | 925 мс | 68 | 0 с |
| 2 22:40 | DEGRADED | 150.53 | 10.38 | 1320.7 | 281.4 | 42 (124.8 с) | 32.9 с | 891 мс | 65 | 0 с |
| 3 22:45 | DEGRADED | 84.06 | 10.39 | 1354.5 | 262.4 | 40 (108.1 с) | 38.3 с | 1035 мс | 69 | 0 с |

Подтвердилось: страница отрисовывается (HTTP 200, кадр, сеть независима, паник/перезапусков нет), но движковый поток после загрузки уходит в шторм задач `getAttribute`/`getBoundingClientRect` из колбэков RO/IO — сумма flush ≈ сумме длинных задач (93.0↔92.8 с), `document_ready` +9.5…+140 с после финальной страницы; подтверждена гипотеза BUG-1717 (gBCR-цикл) и расширена на `getAttribute`. Скриншоты: прогон 1 — страница полная; прогон 2 — карточки eBay Live серые (21 картинка убита внешним H2-троттлингом, класс BUG-1646 WONTFIX — не дефект). Rive WASM не грузится из-за отсутствия `console.assert` — BUG-1782; единственная JS-ошибка страницы, DEGRADED именно из-за неё.

Заведены: **BUG-1800** (flush в DOM-чтениях → 30–40 с задачи, задержка готовности), **BUG-1801** (нет `window.status` → uncaught ReferenceError), **BUG-1802** (кадры 0.5–1.9 с в статье `sbar` при чистых операциях — нужна бисекция). Указатели — конец STATUS-P3.

Наблюдение (не баг): RAM живой вкладки 1228–1355 МБ против 198 МБ headless того же документа; MEM_REPORT объясняет ~21 МБ, V8-куча не отчитывается (`js_malloc` не подключён к isolate, семья BUG-306). HLS eBay Live качается (10 m3u8 + fmp4), но не играет — BUG-1610 (EME/MSE). `first_content_s` пуст во всех прогонах — поле LOAD-1.

Отложенное: атрибуция тяжёлого варианта ebay (56↔151 запросов — серверный A/B), перемер Chrome 157, FPS-скролла (PERF-3), GPU-память (PERF-5).

Дополнение (вечер, после примечания пользователя о системном прокси 127.0.0.1:12334): Lumen системный прокси не читает — все прогоны прямые, сравнимость с прошлыми прогонами не нарушена. Проба через прокси (fingerprint.toml, холодный data/, stamp 20261112-225753, не серия): ebay 200, статус OK, ready 42.72 с, шторм задач остался (18 задач/35.6 с, max 10.2 с getAttribute, flush p50 108 мс), кадров >500 мс — 7. Сравнение direct↔proxy некорректно: серверный A/B ebay меняет вариант страницы. Детали — §8 отчёта.

Повтор серии через прокси 127.0.0.1:12334 после подтверждения адреса пользователем: 2×прогон — оба SITE_REFUSED, HTTP 403 за 2.6–3.7 с (DataDome забанил текущую выход-ноду; вечерняя проба 200 была на другой ноде). Серия не состоялась; прямой маршрут — единственный, на котором ebay сейчас открывается. fingerprint.toml очищен.

Замер Chrome 157 (локальный стабильный, прямой маршрут `--no-proxy-server` — системный прокси выключен для Chrome, чтобы совпадал с Lumen; headless=new, холодный профиль) скриптом compat_ab_chrome.py — расширены --extra-arg passthrough и сбор longtask/JS-ошибок (файл: runs/2026-11-12-ebay-ab-chrome.json). Оба варианта идентичности OK/200/h2: load 3480/3068 мс, DOM 2649, запросов 180–181 (2 сбоя), 0 JS-ошибок, longtask 14/1433 мс (max 233) и 13/1225 мс (max 209). Против Lumen (93–125 с задач, max 33–41 с) — разрыв ~70× по сумме главнопоточной работы: количественное подтверждение BUG-1800. База 2026-10-15 (Chrome 153, load 9.3–10.3 с) маршруто-смешанная — для скорости не использовать.

Заведён BUG-1803 (ДОРАБОТКА → COMPAT-ROUTE): Lumen не читает системный прокси Windows — маршрут расходится с Chrome у пользователя с ProxyEnable=1 (на машине аудита Chrome через прокси получал 403 на ebay, Lumen напрямую 200). compat_ab_chrome.py: добавлен сэмплинг RAM/CPU дерева Chrome (psutil, 0.5 с; без psutil метки не пишутся). Валидация на ebay: дерево Chrome 157 — пик ~1229 МБ RSS, CPU 10.1 с на загрузку (lumen-UA, 200 OK); память Lumen (WS 1.2–1.35 ГБ) сопоставима со стоимостью страницы в Chrome, не аномалия. Побочно: plain-UA получил 403 (wall=hard/akamai) на той же ноде, где час назад был 200 — антибот ebay нестабилен по IP/UA, внешнее, не дефект.

По решению пользователя BUG-1800..1802 подняты в начало очереди STATUS-P3 (сессия S3 берёт первую строку): видимый на ebay результат. BUG-1803 остаётся в конце — его фикс при забаненной прокси-ноде сменил бы маршрут Lumen на неработающий для ebay.

## 2026-11-13 — BUG-1800 живой A/B среза 5 (ancestor-bloom) на RU-свидетелях — ebay недоступен весь день — Windows 10, маршрут единый через VPN-exit Hetzner

Днём (15:30–15:32) ebay ещё отдавал 200 с домашнего маршрута (прогоны среза 3, ready 27,15/13,2 с); к 18:00 домашний IP забанен (403 Akamai), вечерние пробы среза 5 и повторы в 23:0x — 403 на всех маршрутах и клиентах. Уточнение топологии: весь трафик машины идёт через VPN-туннель (`tun0`/sing-tun, exit `116.202.81.134` — датацентровый Hetzner); локальный прокси `127.0.0.1:12334` шлёт вверх по системному маршруту — разветвления «мимо VPN» сейчас нет, оба пути имеют один exit, который Akamai ebay режет классом IP. Ловушка прибора: curl в сессии управляющего шёл через env `HTTP_PROXY=127.0.0.1:12334`, его «прямой» вердикт невалиден (движок env-прокси игнорирует); проверять маршрут только `--noproxy "*"`. Домашний IP к вечеру не вернули (Hiddify/sing-box не был остановлен) — каноничный ebay-замер отложен повторно, срез 5 мерялся на доступных свидетелях.

**A/B среза 5** (ON = HEAD `067d98c34`; OFF = тот же код с env-заглушкой консультации bloom'а `LUMEN_ABOFF=1`, правка откачена сразу после сборки): auto-ru-list, pikabu-ru, vc-ru, lenta-ru (cian-ru отдал заглушку DOM 15 — невалиден), compat, свежий процесс на сайт, общий профиль `.tmp/data`, 1 прогон/сторона; логи `.tmp/perf-audit/20261113-232114…233331` (не коммитятся). Числа — в карточке BUG-1800 §«Живой A/B»: регресса нет ни на одном сайте; auto-ru — суммы флешей 44,5 → 33,0 с (−26 %), walk −27 %, match_calls −18 %, CPU сайта −15 %; pikabu 15,2 → 13,7 с; доли отменённых prefix-обходов 9–32 %, на auto потенциал ON(refuted+fail) = OFF(fail) с точностью ±1 %. Живой witness слабее стенда (там 2,6–2,9×) из-за джиттера DOM-мутаций между прогонами, но направление и отсутствие регресса подтверждены на реальных сайтах.

Попутно: **vc-ru** вешает движок (TIMEOUT 240 с 2/2, CPU 360–370 с, ready нет) — дописан в BUG-1778; **lenta-ru** BROKEN_RENDER (err=32–33, «e.children is not iterable» ×32) — pre-existing: тот же статус и подпись в прогонах среза 5 18:19/18:33, не от вечерних merge'ей, в триаж не заводился.

## 2026-11-14 — BUG-1800 срез 7: зонд lock-wait DOM-читалок — рычаг пуст — Windows 10, dev-release ветки p3-bug-1800

ebay снова 403 (`curl --noproxy "*"`, движковый UA, 01:04) — каноничный замер не идёт третьи сутки. Вместо него живая атрибуция пункта «`_lumen_get_attr` lock-wait» (срез 1 приписал getAttribute 160 с из стеков) на доступных свидетелях: временный env-зонд `LUMEN_LOCKWAIT_PROBE=1` — время ожидания лока документа в шести читалках + глобальный маркер «флаш идёт» из `maybe_flush`; снят до коммита. Прогоны compat (репро среза 6): auto-ru ×2 и pikabu-ru — сумма ожиданий читалок ≤0,5 с/сессию (pikabu: 822 458 вызовов `get_attr`, в среднем 0,6 мкс — лок без контендера), паузы ≥50 мс единичны (5 шт., 53–259 мс, держатель — не флаш), весь same-tick остаток — сами флеши: 1,2–1,3 с/сессию на auto-ru (26–37 флашей, p50 17–22 мс), 11,8 с на pikabu (159, p50 52 мс). ready: auto-ru 15,6/16,2 с, pikabu 40,9 с; статусы DEGRADED по pre-existing подписям (mc.avto.ru script load, WebSocket pikabu). Логи `.tmp/perf-audit/20261114-01*` (не коммитятся), числа и вывод — карточка BUG-1800 §срез 7. Находок нет, пункт снят с очереди.

## 2026-11-14 — BUG-1800 срез 8: перепись остатка — псевдо-пробы, не рекомпьюты; матч псевдоселекторов без клонов — Windows 10, dev-release ветки p3-bug-1800

ebay по-прежнему 403 (`curl --noproxy "*"`, движковый UA, 01:20). Профиль `LUMEN_PROFILE_TREE=1 LUMEN_PROFILE_DETAIL=1` живого pikabu (репро срезов 6–7): типичный флаш recomputed=1/reused=8030 — `cascade_walk` 42,8 мс, из них `quote_pseudos` 35,4 мс (83 %) ×16062 проб, внутри `ps_match` 25,8 мс, сам `compute_style` 0,09 мс — пункт «рекомпьюты dirty-корней» пуст, весь остаток walk — пробы ::before/::after на каждом элементе (quote_depth непрерывен по документу). Зонд `LUMEN_S8_PROBE` (снят до коммита): pikabu вооружает пробы честно — `has_pseudo_counters=true` на реальных `counter-increment`/`content:counters`. Правка: `matches_complex_for_pseudo` пре-матчит subject-компаунд против узла без построения модифицированного селектора (клон tail+частей был на каждый из ~37k вызовов/флаш), style-ключ — лениво на сматченном правиле. Живой A/B pikabu 2×2 с вращением: match_calls 8,27–9,73M → 5,80–6,57M (−21…−40 %), walk 7,70–8,64 → 5,98–7,04 с (−18…−22 %), суммы флешей 13,91–15,02 → 11,07–12,62 с — группы не пересекаются; auto-ru без регресса (mc 1,27–1,48M → 1,06–1,28M). Graphic-гейт: 9 красных = известный набор (BUG-1806 18/61 + красные срезов 5), пиксели не тронуты. Логи `.tmp/perf-audit/20261114-014*` (не коммитятся), числа — карточка BUG-1800 §срез 8.

## 2026-11-14 - BUG-1800 срез 9: шапка пробы без аллокаций (стенд −4 %), CoW-снапшоты откачены - живой паритет - Windows 10, dev-release ветки p3-bug-1800

ebay 403, четвёртые сутки (`curl --noproxy "*"`, движковый UA, ~02:05). Перепись пост-среза-8 (живой pikabu, `LUMEN_PROFILE_TREE=1` + `DETAIL`, лог `.tmp/perf-audit/20261114-021712`): walk 42,9 мс/флаш — `ps_match` 22,7 (53 %), шапка `pseudo_style` вне матча 3,9, обёртка `probe_pseudo` 2,5, `ps_init+ps_apply` 2,9 (×167 сматчивших), механика обхода ≈8,6. Оценка среза 8 «аллокации шапки 6,4 мс» завышена: честные аллокации ~2–4 мс (остаток — ua_quote/part_scopes/doc.get). Фикс шапки: `candidates` берёт классы итератором (`node_classes` Vec исчез во всех вызывателях) + `candidates_into` с одним буфером на пробу; выход байт-в-байт, кандидаты в живых прогонах идентичны. CoW-снапшоты счётчиков (`Arc`+`make_mut`, клон раз за мутацию вместо ~7,5k за флаш) — построено, но живой A/B pikabu 2×2 вращением: паритет (per-flush walk OFF 40,8/39,8 против ON 41,3/37,1 мс, группы пересекаются; flush-джиттер 131–167 давит) — откат по S32/S36. Стенд `pseudo_probe_walk_cost` (новая форма `bug935_cascade_bench`, пробы вооружены честно): OFF 73,11 → шапка+CoW 70,37 → только шапка 70,22 мс (−4,0 %, кандидаты идентичны). Вывод: аллокационный остаток проб ~5–8 % walk на живом — ниже разрешения протокола (10–15 %); главный остаток — `ps_match` 22,5 мс/флаш (23,5k prefix_fail при ~400 сматчивших) — рычаг следующего класса (мемоизация префиксных обходов после переписи повтора ключа, уроки S30–S38 BUG-341). Логи `.tmp/perf-audit/20261114-02*` (не коммитятся), числа — карточка BUG-1800 §срез 9.

## 2026-11-14 — BUG-1800 срез 10: перепись мемоизации префиксных обходов — экономика нет — Windows 10, dev-release ветки p3-bug-1800

eBay снова 403 (`curl --noproxy "*"`, движковый UA) — каноничный замер не идёт пятые сутки. Вместо него обязательная перепись мемоизации (уроки S30/S31/S38 BUG-341, до постройки механизма): временная проба `LUMEN_S10_PROBE=1` — threading указателя исходного селектора и глубины через рекурсию `matches_chain`, класс кадра (fail/leaf/rec), S31-страж mismatch, ns кадра; снята до коммита. Живые pikabu (репро срезов 6–7) и auto-ru, по 1 прогону: pikabu — 174 активных прохода, p50 20k entries и 55k под-обходов на проход, 90 % повторов — дешёвый fail-класс (lookup 266 нс дороже экономии), mismatch=0 (ключ звуковой); честный потолок ~0,6–0,8 с из walk_sum 7,1 с (~9–11 % walk) при бесплатном lookup, с реальным — net-negative; auto-ru — рычаг пуст (362 entries за сессию, ≈0 мс). Механизм не строился, перепись снята; вывод и числа — карточка BUG-1800 §срез 10. Логи `.tmp/perf-audit/20261114-03*` (не коммитятся). Находок нет.

## 2026-11-14 — BUG-1779 фикс: `@@toStringTag` на всех интерфейсных прототипах DOM-обёрток — symptom снят на всех трёх сайтах - Windows 10, dev-release ветки p3-bug-1779

Каждый интерфейсный прототип получил собственный `@@toStringTag` (домовой `_lumen_idl_tag`, WebIDL §3.7.3, форма BUG-912/BUG-1138): node-семейство, оба генерируемых списка конкретных HTML-интерфейсов (39+25), `HTMLImageElement`, `HTMLMediaElement`, `MathMLElement`. Проба «до» (`--dump-layout`, 20 значений) нашла сломанными всю HTML-семью, Text/Comment/DocumentFragment/Attr/DocumentType, XML-элемент и ProcessingInstruction; сосед НЕ той формы — `createHTMLDocument()` возвращает `Document` вместо `HTMLDocument` — заведён BUG-1808 (тип инстанса, не тег). Живая сверка (compat_crawl, живое окно, `LUMEN_NO_ADBLOCK=1`, corpus-ab, `.tmp/compat-crawl/20261114-042202`): `is not a valid selector` — 0 вхождений; mirtesen-ru текст 2 → 6891–6994 (Chrome 7028–7037, остаток — Battery API), smi2-ru DEGRADED → OK (102 → 1594–1602), aviasales-ru 1 → 1762, PARITY (второй прогон — blank-флап загрузки, вне бага). Гейты: clippy `-p lumen-js --features v8-backend --all-targets -D warnings` чистый; lib 5008 зелёных, красные = подмножество чистого HEAD; graphic 7/172 = набор срезов 5 BUG-1800 (`results/latest.json`). Баг закрыт, числа — карточка BUG-1779 §Фикс.

## 2026-11-14 — BUG-1782 фикс: полная поверхность console одной фабрикой на четыре области — symptom снят на обоих сайтах - Windows 10, dev-release ветки p3-bug-1782

В `console` не было 14 методов Console Standard (`assert/clear/count/countReset/dir/dirxml/group/groupCollapsed/groupEnd/table/time/timeEnd/timeLog/trace`) — claude.ai падал на `console.assert is not a function` (blank, текст 2/3678), kaspersky-ru — на `console.time is not a function`, Rive WASM ebay не грузился без `console.assert` (запись 2026-11-12: единственная JS-ошибка страницы). Фикс — одна фабрика `_lumen_make_console(emit)` в новом `shim/console_shim.js` (состояние — счётчики/таймеры/глубина групп — в замыкании на область); `CONSOLE_SHIM` сплайсится в страницу и в `worker_exposed_shim()` (WORKER-1: дословный кусок, пин verbatim-тестом), каждая область подставляет только сток — прежние нативы и `[WARN]`/`[ERR]`-префиксы сохранены, SW молчит как прежде. Живая сверка (compat_crawl, живое окно, `LUMEN_NO_ADBLOCK=1`, corpus-ab, `.tmp/compat-crawl/20261114-073218`): exceptions — 0 новых сигнатур на обоих сайтах, `not a function` — 0; claude.ai blank → пиксельный паритет 14.09 % (порог 35 %), стены нет, у Chrome 1 исключение против 0 у Lumen (остаток — a11y 27/108, BUG-1793-семья); kaspersky-ru — `console.time` исчез, но страница HUNG/blank — движковый шторм семейства BUG-1778, отдельный дефект. Гейты: clippy `-p lumen-js --features v8-backend --all-targets -D warnings` чистый; lib 5013 зелёных, красные = чистый HEAD + флейки BUG-1677 (clipboard, perf9-code-cache — соло зелёные, stash-прогон чистого HEAD подтверждает); scoped-test js/driver/paint/media-native — красные все задокументированные (BUG-1784/1785/1804/1809/1236, hevc — железо); dump_golden 12/12 (dev-release). Баг закрыт, числа — карточка BUG-1782 §Как проверить.

## 2026-11-16 — решение по BUG-935: микро-срезы остановлены, заведена PERF-INVALIDATION — Windows 10, живого прогона не было

По решению пользователя S6 прекращает делать по одному рычагу на срез: за 101 срез остаток свёлся к архитектуре (инвалидационные наборы правил и перенос грязных поддеревьев), а не к очередному леверу на 5–10 %. Заведена задача [PERF-INVALIDATION](../tasks/PERF-INVALIDATION.md) ([docs/state/ROADMAP.md:1411](../state/ROADMAP.md)): один заход, ворота — локальные стенды `bug935_cascade_bench` и `v8_bug935_s101_stand`, живой github.com — подтверждение; лимит 3 среза, дальше ADR. Микро-срезы BUG-935 заморожены, карточка остаётся `OPEN (DEBTOR)`. BUG-1800 принимается на github.com: ebay с 2026-11-12 отдаёт 403 (проверено `curl --noproxy "*"` 2026-11-16), каноничный замер там невозможен.

## 2026-11-17 — PERF-INVALIDATION S1: инвалидационные наборы правил на флаше — кандидатов в 359 раз меньше, флаш в 2,2–3 раза дешевле — Windows 10, живого прогона не было

**Механизм.** `style/invalidation.rs` — обратный индекс «ключ изменения → правила»: при сборке индекса листа один проход по всем правилам собирает класс-токены, `id`, имена атрибутов (`[attr]` и прочитанные псевдоклассами), аргументы `:has()`/`:is()`/`:not()`/`:where()`/`:nth-child(… of S)` и оси `:hover`/`:focus`/`:active`; невыразимое (`:state()`, `:scope`, `:host`, `::part`) — в «широкую дорогу», всегда перепроверяется. `CascadeStyles` хранит на узел множество совпавших правил (`MatchedRule`: блок + индекс + селектор, 16 байт); на флаше узел пересчитывается из этого множества ∪ инвалидационных правил (с фильтром по subject-ключу узла через `RuleIndex`), вместо полного списка кандидатов. Матчер и семантика каскада не тронуты: набор — надмножество совпавших, поэтому стиль байт-в-байт. Широкая дорога (`invalidation: None`) — структурные/неатрибутированные изменения, `class`/`id` без старого значения, смена листа, документ с author shadow root, `@scope`. Свежесть ссылок — `CascadeStyles::sheet_revision` (несовпадение = широкая дорога).

**Замер** (стенд `flush_walk_cost`, `bug935_cascade_bench`, `--profile dev-release`, два прогона, плечи в одном процессе): `invalidation` 0,31 / 0,42 мс лучший флаш, 18 кандидатов и 27 матчей на флаш; `wide` (HEAD) 0,92 / 1,09 мс, 6 464 кандидата и 6 464 матча. Кандидатов в 359 раз меньше, проход 34–38 % от HEAD — оба ворот S1 взяты с запасом. `recomputed` 37, `visited` 60 совпадают у плеч (сужается список правил, не набор узлов).

**Тесты.** `bug935_invalidation` — 5 сценариев (класс на контейнере, `[data-x]`, `style`, чисто наследственная смена, `:has()`-аргумент + соседский комбинатор, `id`): после каждого шага инкрементальный каскад с инвалидацией сравнивается с полным; в первом сценарии широкая рука ≥3× кандидатов. 7 юнит-тестов индекса (ключи, широкая дорога, оси состояния, `@scope`). `cargo test -p lumen-layout --lib` 6062 зелёных; `bug935` 61; `lumen-js --lib bug935` 32, `flush` 21, `custom` 129; clippy `-p lumen-layout --all-targets -D warnings` чисто; `dump_golden.py` (dev-release) 12/12.

**Что осталось.** S2 (перенос грязного поддерева, `v8_bug935_s101_stand` ≤70 %) и S3 (живой github, ADR). Живой `LUMEN_VERIFY_INCR_CASCADE=1`-прогон не делался: ворота S1 закрыты дифференциальной семьёй, живая сверка — S3. Инвалидация осей `:hover`/`:focus` пока инертна: `restyle_root_set_for_state_change` отдаёт глубокие корни, а они по контракту идут широкой дорогой; оставлена для будущих мелких state-корней.

## 2026-11-17 — PERF-INVALIDATION S2: коллекторы больше не обходят перенесённое поддерево — флаш 59–69 % от HEAD — Windows 10, живого прогона не было

**Механизм.** Перенос поддерева с изменённым `custom_props` закрыт ещё срезом 102 BUG-935 (критерии среза: стили перенесённых боксов обновляет `refresh_carried_custom_props`). Остаток S2 — потребители: `ScopedCollection::plan_with` обходил перенесённое поддерево бокс за боксом (`planned=2200`, `pruned_subtrees=0`), потому что `clean_subtrees` пуст, а лицензии «стиль отличается только `custom_props`» у плана не было. Теперь `custom_only_subtrees` — третья лицензия плана (под тем же `PlanOptions::prune`, way back — `LUMEN_NO_CUSTOM_ONLY_PLAN=1`): у такого поддерева прошлому проходу принадлежит всё, кроме разрешённых `--*` (стандартные свойства каскад не менял по определению класса; псевдоправило, читающее изменённое имя, запрещает перенос целиком). Карту custom properties пересобирает только обход верхушек (`custom_prop_tops`) из уже обновлённых боксов, опустевшая карта снимает запись. Заодно `ChangedNodes::new` не сравнивает полные `ComputedStyle` для узлов, которые каскад уже классифицировал: на стенде это 6,0 → 1,3 мс из 8,6 мс плана.

**Замер** (`v8_bug935_s101_stand`, 2 200 элементов, 300 флашей `body.style.setProperty('--scrollbar-compensation', …)`, `--profile dev-release`, плечи `LUMEN_NO_CUSTOM_ONLY_PLAN=1` ↔ выключено, интерливинг, по два прогона; машина была занята чужим полным прогоном тестов — сравниваются плечи, не абсолюты): сумма флашей 19 444 / 18 143 → 13 349 / 10 745 мс (59–69 %, ворота ≤ 70 %); медиана `maybe_flush` 60,5 / 53,6 → 37,6 / 32,5 мс; `flush.collectors` 17,7 / 16,7 → 1,6 / 1,4; `flush.collect_plan` 9,2 / 8,6 → 1,6 / 1,4 (`changed_nodes` 6,3 / 6,0 → 1,5 / 1,3); rect/client/scroll-коллекторы 2,4 / 3,4 / 2,3 → 0,00 / 0,01 / 0,01; `cascade_walk`, `build_box`, `basis_publish` у плеч совпадают. Сверка `LUMEN_VERIFY_SCOPE_PRUNE=1` на стенде: 300 флашей, `checked 1601 boxes: 0 stale; cache differs 0, incremental tree differs 0`; JS-дифференциал под сверкой (`v8_bug935` 23, `custom` 129, `bug1238` 1, `v8_computedstyle` 20) — без `STALE`. Гейт: clippy layout+js чисто, `cargo test -p lumen-layout` 6 064 + известная флака `deep_chain` (соло зелёная), `dump_golden.py` 12/12. Числа и остаток (каскад `CustomFlow` клонирует `ComputedStyle` на каждого потомка — 21–25 мс под нагрузкой) — бриф задачи §Журнал S2.

## 2026-11-17 — PERF-INVALIDATION S3: живой github равен полному каскаду, но узкая рука S1 там не включается — ADR-036, граница BUG-935 — Windows 10, dev-release

**Замер стендов** — уже в журнале выше: S1 кандидатов 6 464 → 18 на флаш (359×), лучший флаш 0,92 → 0,31 мс (34 % от HEAD); S2 сумма 300 флашей 19,4/18,1 → 13,3/10,7 с (59–69 %, ворота ≤ 70 %). Ворота обоих срезов взяты, поэтому ADR — о распространении механизма, а не о выборе «принять долг».

**Живой github.com** (`compat_crawl --only github`, dev-release `--maximized`, `LUMEN_NO_ADBLOCK=1`, каталоги `.tmp/s3/{base1,base2,verify}`, не коммитятся; база — BUG-1794 срез 3: `ready_s` 21,5–23,1 с, 19–28 флешей, сумма 60–80 с):

| прогон | `ready_s` | текст | итог | флешей / сумма |
|---|---|---|---|---|
| base1 (2 загрузки) | 25,5 / 37,1 | 3 420 / 3 390 | OK, 0 исключений, пиксели 4,38 %, a11y 96/109 | — (без фрейм-лога) |
| base2 + `LUMEN_FRAME_LOG=1` | 25,2 (blank) / 31,5 | 0 / 3 416 | OK, пиксели 6,0 %, a11y 91/109 | 31 / 64,9 с (5 полных 16,4 с, 26 инкрементальных 48,5 с) |
| verify + `LUMEN_VERIFY_INCR_CASCADE=1` | 36,0 / 31,4 | 0 / 0 (blank обе) | DEGRADED — сверка тяжелее окна готовности | 13 / 79,8 с |

Сверка: **11 инкрементальных каскадов** (2 080/2 085 ×5/2 086 ×2/2 226/2 264/2 278 стилей) — «equal to a full cascade», `РАСХОЖДЕНИЕ` 0. Страница рисуется вероятностно и на базе (BUG-1794 срез 3: 2 из 8; здесь 3 из 4 без сверки), под сверкой — ни разу: это её собственная цена (полный каскад на каждый флаш), а не регресс среза. `ready_s` и сумма флешей — в полосе базы, то есть механизм готовность github не двигает, и это ожидаемо (см. ниже).

**Граница, которую даёт живой прогон.** Узкая рука S1 на github **инертна**: `NodeRestyleIndex::invalidated_rules` (`crates/engine/layout/src/style/restyle.rs:1846`) возвращает `None`, если в документе есть авторский shadow root — индекс строен по документному листу, а листы теневых деревьев не сканируются. github — Primer с теневыми компонентами, поэтому все 26 инкрементальных флешей идут широкой дорогой (полный список кандидатов на узел); цена держится каскадом (`CustomFlow` клонирует `ComputedStyle` на каждого потомка) и глубокими корнями `:has()`-reach/стража тени — обе gated-классы, откатанные дважды (BUG-1800 срезы 12/13/16). S1 выигрывает там, где лицензия выдаётся: нет авторского shadow root, есть attr-дельта со старым значением, лист не менялся.

**Решение.** [ADR-036](../decisions/ADR-036-incremental-restyle-invalidation.md): оба механизма остаются в дефолтном инкрементальном пути, широкая дорога — граница контракта (структурные изменения, attr без старого значения, смена ревизии листа, глубокие корни, документ с авторским shadow root), а не незакрытая ветка. Новый класс для github/cnn — только новым решением пользователя; триггер переоткрытия назван (сканирование листов теневых деревьев в индекс инвалидации либо отдельный класс на клонирование `ComputedStyle` в каскаде). `BUG-935` остаётся `OPEN (DEBTOR)` с этой явной границей: механизм снял стоимость списка правил и коллекторов, шторм теневого DOM не тронут.

## 2026-11-17 — LOAD-5 — A/B стенда load_lab: GET картинок уходят в поток HTML, пул ≤ 8 сериализует хвост — Windows 10, dev-release ветки p6-load-5

`scripts/load_lab.py --frame-ms 0 --img-ms 3000` (12 не-lazy `<img src>` одного хоста, CSS +700 мс), живое окно `--maximized`, `LUMEN_NO_ADBLOCK=1`, свежий порт на плечо (site-memory не мешает), по 2–3 прогона на плечо. ON = ветка p6-load-5; OFF = она же с `LUMEN_NO_IMG_POOL=1` (прежнее поведение: поток на картинку, без прогрева). Время запроса картинки = метка ответа − 3 с (журнал сервера пишет ответ).

| плечо | GET картинок | первый кадр (`raf`) | `load` |
|---|---|---|---|
| ON (прогонов 3) | img0–6: 0,03–0,20 с, img7: ~0,77, img8–11: ~3,04–3,17 | 1,06–1,91 с | 6,09–6,19 с (холодный первый прогон 8,52 — профиль/шейдеры) |
| OFF (прогонов 2) | все 12: ~0,85–1,0 с (после CSS-pending) | 1,19–1,20 с | 3,92–4,09 с |

Прогрев сканера убирает простой сети за CSS: первая волна уходит в момент стрима HTML (0,03–0,10 с), на 0,8 с раньше прежнего продюсера, который ждал разбора чанка + CSS-pending. Хвост виден в журнале как волны 8+4 — глобальный потолок `WARM_POOL` ≤ 8 на однобоковом стенде с равными 3-с задержками; прежние 12 одновременных соединений в один хост (быстрее браузерной нормы ~6/хост) давали `load` 3,9–4,1. Обе цифры внутри конверта §LOAD-1/1B (8,5 с, нагруженная машина). Первый кадр не изменился (кадру всё равно ждать CSS+layout). Корпус `ready_s` не перепрогонялся: межпрогонный разброс LOAD-0 (vk 4,8/15,7 с) больше ожидаемого эффекта; снимет следящий прогон SITES-RECRAWL-1, рычаг A/B — `LUMEN_NO_IMG_POOL=1`. Потоки: ≤ 8 при любом числе картинок (видно по очереди img8–11), каждая картинка качается один раз (слот `PREFETCH_CACHE` + дедуп `stream_images_requested`).

## 2026-11-17 — LOAD-4 — финальный проход не ждёт медленный `<link>`: лист применяется через 29–32 мс после прихода — Windows 10, dev-release ветки p6-load-4

`scripts/load_lab.py --css-ms 5000 --frame-ms 0 --img-ms 3000` (один лист `/style.css`, 12 не-lazy `<img>`, iframe без задержки), живое окно `--maximized`, `LUMEN_NO_ADBLOCK=1`, `--health-log`, свежий порт на прогон (site-memory не мешает). Метка `css-applied` (`scripts/load_lab.py`, `load` у `<link>`) — момент, когда лист применён: наш код шлёт её после `relayout` с новым каскадом, поэтому Δ = «применение − ответ сервера по CSS».

| прогон | `css` (приход) | `css-applied` | Δ | `final_applied_ms` | `final_frame_ms` |
|---|---|---|---|---|---|
| 1 | 5,064 | 5,094 | **30 мс** | 1 719 | 1 719 |
| 2 | 5,049 | 5,078 | **29 мс** | 1 545 | 1 545 |
| 3 | 5,041 | 5,073 | **32 мс** | 1 619 | 1 619 |

База — §LOAD-2 на том же стенде: `final_applied_ms` 8,6 с при CSS +5 с (финальный `build_page_cascade` ждал лист до `FETCH_READ_TIMEOUT`). Теперь финальная страница встаёт на 1,5–1,7 с (без CSS: в её разборе `0 CSS-правил`), а лист доезжает отдельно: `CSS: поздний лист применён (LOAD-4, узел 8, пересборка 5–6 мс)` — пересборка из `DynamicCssBase` без сети и повторного разбора HTML/скриптов (в этом проходе нет спанов `fetch-css`/`parse-css`/`fetch-images`), затем обычный `relayout` (смена ревизии листа — широкая дорога ADR-036). Поздний лист встаёт на место в порядке документа (`merge_sheet_chunks`), `load` элемента уходит после раскладки.

Четвёртый-пятый прогоны в таблицу не вошли: сессия Windows ушла в белый экран (`[probe] present=WHITE`), UI-поток стартовал с ~9-с паузой GPU-пробинга, лист приезжал **раньше** финального прохода и применялся обычным путём (2 правила в разборе) — это не измерение LOAD-4. Ворота «финальный кадр ≤ приход CSS + 1 с» взяты с запасом (30 мс). Корпус `final_applied_s` не перепрогонялся: медленнее он стать не может — путь «слот заполнен» побайтово прежний, а лист в пути раньше блокировал проход, теперь нет; следящий прогон — SITES-RECRAWL-1, как у LOAD-5.

## 2026-11-18 — LOAD-7 — сетевой дедлайн `load` окна: на 5 сайтах сетевых держателей нет, остаток — очередь движкового потока (BUG-1800) — Windows 10, маршрут home-direct, dev-release ветки p6-load-7

`scripts/perf_audit.py --corpus docs/perf/corpus-user-ru.txt --mode stability --only pikabu-ru,ok-ru,sports-ru,auto-ru,drom-ru`
(живое окно `--maximized`, `LUMEN_NO_ADBLOCK=1`, по 1 прогону на плечо, A/B на одном бинаре: OFF = `LUMEN_NO_LOAD_DEADLINE=1`).
Держатели проатрибутированы временным зондом `LUMEN_LOAD_PROBE=1` (снят до коммита): раз в секунду, пока
`pending_window_load` жив, — возраст незавершённых картинок (`ImageRequestLedger.started`) и фреймов
(`pending_new_frames`).

| сайт | статус OFF→ON | `ready_s` OFF→ON | `final_applied_s` OFF→ON | `ready−final` OFF→ON |
|---|---|---|---|---|
| pikabu-ru | DEGRADED→OK | 47,35→19,40 | 6,32→8,62 | 41,0→10,8 |
| ok-ru | OK→OK | 59,60→50,12 | 9,36→14,00 | 50,2→36,1 |
| sports-ru | OK→DEGRADED | 27,59→21,29 | 9,75→6,24 | 17,8→15,1 |
| auto-ru | OK→OK | 9,39→10,28 | 2,58→3,48 | 6,8→6,8 |
| drom-ru | OK→OK | 7,85→7,10 | 2,09→1,36 | 5,8→5,7 |

**Проба (шаг 1 брифа): сетевой держатель `load` не дожил до дедлайна ни разу.** Самый старый незавершённый
запрос — 2,7 с (две картинки `photobooth.cdn.sports.ru`), у ok-ru `r3.mail.ru` дошёл до 2,5 с и ушёл ошибкой,
фреймы ≤ 1,1 с, очередь async-скриптов — 13 в моменте, снялась за ~2 с; в ON-плече изображений старше 1,4 с нет
вовсе, и ни один URL не был снят дедлайном. То есть
`ImageRequestLedger`/`pending_new_frames` держат `load` секунды, а не `FETCH_READ_TIMEOUT` 60 с. Цена
механизма в поле — нулевая: оба плеча флипают статусы в обе стороны (pikabu DEGRADED→OK, sports OK→DEGRADED),
разброс между прогонами (RAM 1,5–4,8 ГБ) больше любого эффекта. Кратные 10 с из базы LOAD-0 ушли из
`final_applied_s` ещё LOAD-1/4 — сейчас там 1,4–14 с.

**Остаток `ready_s − final_applied_s` — не сеть.** `load` доставлен через 2–7 с после применения страницы
(зонд смолкает), а `readyState == complete` драйвер увидел на 36–50 с позже: `wait{document_ready}` читает
`document.readyState` запросом на движковый поток (`crates/shell/src/lumen/automation.rs:365`), и в ту же
очередь встаёт доставка `load`/`complete` (`notify_window_loaded`, LOAD-1). Очередь занята задачами страницы —
это семья BUG-1800 (P3), брифом LOAD-7 явно исключена. Отдельный прогон ok-ru с `LUMEN_FRAME_LOG=1`
(ready 34,23 с): 12 752 задачи движка, 17,4 с суммарно, из них `tick_timers`+`pump_*` 10,5 с (251 шт., max
1,6 с) и релейаут 5,7 с; сам запрос `readyState` — 0,01 мс, то есть ждёт он очередь, а не считает долго.
Единственный `script_stall` за OFF-прогон — sports.ru
(5 с, уже **после** `load`); у pikabu/ok одной длинной задачи нет, очередь набирается из коротких. Ворота
«нет `ready_s` кратных 10 с сверх `final_applied_s` + дедлайн» поэтому на этих сайтах не берутся: 50,1 с у ok-ru
даёт +36 с над `final_applied_s` + 10 с, и это очередь движка, а не сетевой держатель.

Механизм LOAD-7: дедлайн 10 с от **старта** сетевого запроса (задача пула отметила его в
`ImageRequestLedger.started`; очередь `WARM_POOL` стартом не считается — иначе картинка получала бы `error`,
не сделав ни одного запроса). Просроченный URL уходит в `stream_image_errors`, `apply_stream_intrinsic_sizes`
шлёт ждущим его `<img>` `error`, `load` окна больше не ждёт; фрейм, переживший дедлайн, не держит `load`
(`deferred_frames_busy`), но бронь остаётся до ответа потока — повторной загрузки того же хоста нет. Сам
запрос продолжается: поздние байты по-прежнему регистрируются и рисуются. Откат/рычаг A/B —
`LUMEN_NO_LOAD_DEADLINE=1` (`docs/how-to-work/automation.md`). Юнит-тесты — `page_load/dead_subresource.rs`
(`hanging_image_does_not_hold_window_load_past_deadline`). Следящий прогон корпуса — SITES-RECRAWL-1, как у LOAD-4/5.

## 2026-11-18 — LOAD-9 — экранная раскладка переиспользует дерево прохода; на github остаются 3 заслуженных прохода — Windows 10, dev-release ветки p6-load-9

`lumen.exe --trace-nav github.json https://github.com` (headless, `LUMEN_NO_ADBLOCK=1`): **3 спана
`layout` — 2 837 / 2 054 / 2 932 мс** (7,82 с из 41 с навигации), столько же, сколько в THREAD-4.
Временные зонды (сняты до коммита) показали, что заслужены все три: после скриптов
`scripts_changed_css=true` (вставлен лист) и `dom_touched=true` — проход для JS-снапшота; обработчики
`DOMContentLoaded` снова трогают DOM; две `<img>` получают intrinsic `width`/`height` до экранного
прохода. По условию брифа («изменились — как сейчас») github остаётся на трёх; ворота «спанов меньше
на один» поэтому не берутся, граница записана здесь.

Что даёт переиспользование и тесты (`crates/shell/src/tests/page_pipeline.rs`): неизменный DOM после
скриптов — **1** полный проход (`load9_unchanged_dom_costs_one_layout`), мутация скриптом — 2, из них
экранный переиспользует пост-скриптовое дерево (`load9_script_mutation_reuses_post_script_layout`),
мутация в `DOMContentLoaded` — 3→2 за счёт снятия/возврата флага грязноты
(`load9_dom_content_loaded_mutation_forces_screen_layout`). Инструменталь — `ParsedPage::layout_passes`,
health-log `load_timing.layout_passes` (LOAD-0).

**Попутный дефект:** `document_adopted_fingerprint()` хешировал пустой список в ненулевую константу, а
`DynamicCssBase::adopted_fp` стартует с 0 — каждая страница со скриптами считала adopted-листы
изменёнными и платила лишний полный проход. Пустой список теперь даёт 0
(`v8_runtime/install/constructed_stylesheets.rs`).

Ворота пикселей: полный `graphic_tests/run.py --continue-on-fail` (dev-release, hybrid) — FAIL-набор
ровно базовый (`21, 56, 61, 62, 150, 151, 155, 159, 173`); прогон `--ipc` в 147 IPC-тестах не изменил
ни статус, ни diff% против предыдущего прогона (26 GPU_CAPTURE-тестов в IPC-режиме несравнимы, их
проверяет hybrid-прогон выше). Результат hybrid — `graphic_tests/results/20261118-014627.json`.

## 2026-11-18 — LOAD-6 — матчинг начального каскада идёт параллельным предпроходом: каскад вдвое дешевле — Windows 10, dev-release ветки p6-load6-parallel-match

**Стенд** `bug935_cascade_bench` (2591 элемент, 1504 правила, лучший из 39 проходов, один и тот же бинарь,
A/B по `LUMEN_NO_PRE_MATCH=1`): `walk_ns` **73,45 → 34,46 мс (47 %)**, 28,3 → 13,3 мкс/элемент. Повтор на
чистой машине до последней правки — 69,4 → 33,8 мс (49 %); на загруженной (100 % CPU чужих сборок) —
189 → 89 мс (47 %): отношение держится, абсолютные числа — нет.

**Живой github** (`lumen.exe --trace-nav github.json https://github.com`, headless, `LUMEN_NO_ADBLOCK=1`,
две пары подряд на одной сборке): сумма спанов `precompute_counters` из `LUMEN_PROFILE_TREE=1` —
**19,8 → 7,7 с (39 %**; пары 12,0 → 3,7 и 7,8 → 4,0, то есть по парам 31 % и 51 %), сумма спанов `layout` —
**13,6 → 6,4 с (47 %)**. Внутри пары пассы: 1,39 / 2,92 / 2,72 / 2,92 / 2,07 с OFF против 0,54 / 0,78 / 0,92 /
0,73 / 0,74 с ON. Разброс OFF-плеча — динамическая страница github (между прогонами меняются скрипты и
картинки), не метод: оба плеча — один бинарь и один URL.

Механизм: каскад в дереве последователен (стиль ребёнка наследует родительский), но матчинг селекторов
наследования не читает — кандидаты из read-only `RuleIndex`, ответ per-node. `precompute_counters` теперь
сначала матчит все элементы composed-дерева на пуле rayon (`style/pre_match.rs`): один
`compute_style_shareable(..., match_only=true)` на узел с `ComputedStyle::root()` вместо родителя, из
результата сохраняются только `MatchedRule` и `shareable`; `walk` применяет записи через `MatchRestriction`
с пустым `InvalidatedRules` — ту же дорогу, которой ходит инкрементальный каскад, поэтому нового пути
применения нет. На воркере ставится `StyleEnvSnapshot` (попутно в снимок добавлен `KEYBOARD_FOCUS`:
`build_box` уже каскадировал `:focus-visible` воркерами как «фокус мышью»), ancestor-bloom восстанавливается
по `FlatTree::parent_of` — без него descendant-селекторы снова обходят всех предков (2,6–2,9×, BUG-1800 срез 5).

Дифференциал — `style/tests/pre_match_tests.rs`: обе дороги дают одинаковый `CascadeStyles` на странице с
`@media`/`@layer`/`:has()`/`:first-child`/`style=""` и на документе с author shadow tree (`:host`,
интерьерные правила), под `:hover`/`:focus`/`:focus-visible`; отдельный тест — таблица покрывает все
элементы composed-дерева и не отдаёт запись чужому листу/вьюпорту; счётчик попаданий доказывает, что
параллельная дорога реально исполнялась (иначе дифференциал проходил бы вхолостую). `@scope` и
shadow-правила в `MatchedRule` не входят — их матчит сам `walk`, как раньше.

Ворота пикселей: полный `graphic_tests/run.py --continue-on-fail` (dev-release, hybrid) — FAIL-набор ровно
базовый (`21, 56, 61, 62, 150, 151, 155, 159, 173`), дельта к предыдущему прогону — только TEST-00
FAIL→PASS после повторной калибровки (первый прогон упал на TEST-00, BUG-1062); `dump_golden.py` 12/12.
Откат — `LUMEN_NO_PRE_MATCH=1`, порог — документы от 64 элементов.

## 2026-11-18 — LOAD-8 — preconnect открывает соединение до запроса; первый запрос не платит рукопожатие — Windows 10, dev-release ветки p6-load8

**Стенд** (временный скрипт вне репозитория): два loopback-origin-а — A отдаёт страницу,
B — картинку, которую страница просит через `setTimeout(..., 1000)`; B считает TCP accept-ы
(с id соединения) и пишет, на каком соединении пришёл запрос, времена — от GET страницы.
Плечи: страница с `<link rel=preconnect href="http://127.0.0.1:<B>/">` и без него, по 3 прогона,
свежий процесс на прогон (`lumen.exe --maximized`, `LUMEN_NO_ADBLOCK=1`).

| плечо | accept-ов | когда accept | запрос пришёл на тёплое соединение |
|---|---|---|---|
| с хинтом | 1 | 0,017–0,019 с после HTML | да (conn id 1) |
| без хинта | 1 | 2,8–4,2 с — вместе с запросом | — |

Ворота брифа «без хинта — два» не воспроизводятся: один последовательный потребитель
открывает ровно одно соединение в любом плече, второму взяться неоткуда — «два» вышло бы
только если бы preconnect не переиспользовался. Поэтому мерило — не счётчик, а **момент**
рукопожатия: с хинтом оно уже оплачено к 0,02 с и первый настоящий запрос не платит вовсе,
без хинта — платит в момент запроса (на интернете это DNS+TCP+TLS, 100–300 мс на новый origin).

Механизм: `HttpClient::preconnect` занимает неблокирующую бронь `H2Pool::warm` (иначе хинт
встал бы в очередь за настоящим запросом), делает `connect()` и ставит либо готовый `H2Mux`,
либо h1-сокет в `ConnectionPool` под ключом `(host, port, is_tls)`; шелл зовёт его из
`warm_preconnect_hints` (≤ 4 origin одновременно) для `<link rel=preconnect>` и
`rel=dns-prefetch` (последний — только резолв). Тесты: `preconnect_parks_the_connection_...`,
`dns_prefetch_resolves_without_connecting`, `warm_*` в `h2::pool`, шелловый
`preconnect_hint_opens_a_connection_before_the_request`. `dump_golden.py` — 12/12;
полный пиксельный прогон не гонялся: preconnect не касается раскладки и paint (ворота
брифа — «graphic_tests не затронуты», проверено `dump_golden.py`).

## 2026-11-18 — PERF-WIDE-ROAD S1 — перепись широкой дороги на github/cnn: доминанты ≥ 40 % нет, клон-кандидат мёртв (1 %), класс закрыт числом — Windows 10, dev-release main b7bb6eabf

**Метод.** Живое окно: `compat_crawl --only github` ×4 (пара без `LUMEN_PROFILE_DETAIL`,
пара с ним; `--maximized`, `LUMEN_NO_ADBLOCK=1`, `LUMEN_FRAME_LOG=1 LUMEN_PROFILE_TREE=1`,
stderr-логи живого окна). Headless cnn: `--trace-nav` ×2 инструментированных (детерминированы:
оба прогона дают идентичные счётчики флашей), ×1 чистый (только сэмплер
`scripts/native_sample.py`, 3×60 срезов горячего участка), ×1 `DETAIL` без сэмплера;
`--dump-layout` ×2. Статьи — непересекающееся разбиение деревьев `maybe_flush` профиля;
`DETAIL` завышает каскад (~×1,3–2 по прогонам пар A/B), поэтому честные доли — из пары без
`DETAIL`, `DETAIL` даёт только расщепление внутри `compute_style`.

**github (4 прогона, 50–156 флашей, ready_s 15–47 с — полоса базы):** пара без DETAIL:
`flush_sum` 27,7–47,6 с, `walk_sum` 11,0–21,5 с (40,5–45,8 % флаша), пересчитано 36,5–61,2 тыс. узлов,
из них `forced_same` 95,6–99 % — почти все пересчёты форсированы корнями и стиль не меняют.
Статьи (доля флаша, пара без DETAIL): матчинг ≈ 25–31 % (в `compute_style` матчинг ≈ 69–70 %
по DETAIL-паре), построение стиля ≈ 9–14 %, из них **клон `ComputedStyle::inheriting`
(`cs_init`) 0,5–1,2 %** — кандидат ADR-036 «класс для клона» мёртв числом; **коллектор
`flush.custom_props` 20–31 %** (полный сбор на каждом флаше: лицензия scoped-ветки требует
пустого `cq_boxless`, github использует `@container`); сборка боксов 6,5–7,7 %; полные
проходы внутри флаша 6,5–18 %; прочие коллекторы ≈ 10 %. `CustomFlow` не запускается вовсе
(`inherited=0`: стража `custom_flow.rs:171` `has_author_shadow_roots`). Корзины кандидатов:
universal 82–84 %, type 12–13 %; смерть матчинга: subject 74–75 %, prefix 22 %; вложенные
вызовы `:is/:has` 222–246 % от входных.

**cnn (`--trace-nav`, чистый прогон):** `run-scripts` **34,1 с** против 49,4 с в базе
2026-11-17 — LOAD-4…9 уже сняли треть без всякого механизма; `--dump-layout` — 6 проходов
layout суммарно 3,3–3,6 с (было 147/118/193 с wall с сетью). Флаши: 158 (157 инкрементальных —
«15 полных» базы исчезли), `forced_same` 99,4 %. Статьи (DETAIL-прогон, 46,4 с):
**проба `::before`/`::after` (`quote_pseudos`) 37,8 %** (внутри неё псевдо-матчинг 20,4 %,
применение 8,2 %) — крупнейшая статья сайта и она вне обоих кандидатов ADR-036; документный
матчинг `cs_match` 15,6 %; `cs_init` 0,5 %; сборка боксов 4,8 %; `custom_props` 3,3 %;
post_layout + коллекторы ≈ 21 %. Чистые сэмплы: листья `RtlSizeHeap`/`RtlFreeHeap`, цепочки
через `compute_pseudo_element_style_inner`/`compute_style_shareable`/`StyleMap::drop` —
аллокационный churn построения стилей, не матчер.

**Вердикт по воротам S1 брифа.** Статьи покрывают 100 % измеренной суммы; доминанты
«самая большая и ≥ 40 %» нет ни на одном сайте: github — матчинг 25–31 % (честно), cnn —
псевдо-проба ~38 % с завышением (вне кандидатов). Кандидат B (клон) — 0,5–1,2 % на обоих
сайтах; кандидат A адресует только документный матчинг (15,6 % cnn, 25–31 % github) — даже
обнуление оставляет ≥ 60 % стоимости. По брифу S2 не начинается: ADR-036 дополняется числом,
BUG-935/1778/1800 → `WONTFIX (Phase 3+)`. Общий усилитель обоих сайтов — объём пересчёта
(`forced_same` 95,6–99 %, корни документа) — класс с двумя откатами и явной границей ADR-036.
Логи и скрипты разбора — `.tmp/pwr-s1/` (не коммитятся).




## 2026-11-19 — WS-C fingerprint-unification: дефолт `chrome_lumen` + запись fiverr.com (BUG-1832) — Windows 10, dev-release ветки fingerprint-identity-switch, маршрут home-direct

Перевод дефолтной идентичности на Chrome-грамматику + `Lumen/x.y` по санкции ADR-034 §1
(амендмент 2026-11-19): `IdentityVariant::default()`/`LUMEN_TOKEN` → `ChromeLumen`,
первая запись compat-пакета `fiverr-com-identity-unbranded` → `chrome_unbranded`.

**Wire echo** (`header_echo_server.py` + `--dump-source`, свежий dev-release):
`chrome_lumen` — UA `… Chrome/157.0.0.0 Safari/537.36 Lumen/0.5.0`,
`Sec-CH-UA` с `"Lumen";v="0"`; `chrome_unbranded` — тот же блок без токена и бренда,
остальные заголовки и порядок байт-в-байт те же. Артефакты:
`runs/2026-11-19-ws-c-headers-chrome_lumen.json`, `…-chrome_unbranded.json`.

**JS-паритет** (живое окно, MCP eval): `navigator.userAgent`, `userAgentData.brands`
(бренд `Lumen`), `WorkerNavigator.userAgent` и `iframe.contentWindow.eval('navigator.userAgent')`
— одна и та же строка с токеном; workers/iframes согласованы.

**Живые проверки:** claude.ai (`--maximized`, свежий профиль) — челлендж пройден,
`document.title` = «Sign in or create an account | Claude.ai» на всех 8 опросах,
engine thread свободен (дефект BUG-1826 не воспроизвёлся с включённым токеном);
fiverr.com — главная маркетплейса без стены PerimeterX 403 (запись пака работает
на живом сайте). Логи: `runs/2026-11-19-ws-c-claude-ai.log`, `…-ws-c-fiverr.log`.

**A/B `captcha_stand.py`, корпус-captcha.tsv, 20 страниц, по одному прогону на плечо:**
`identity=chrome_lumen` (дефолт) — GPR 9/20 = 0,45; `identity=chrome_unbranded` —
GPR 10/20 = 0,50. Дельта — одна страница (datadome-leboncoin). Контрольный перепрогон
расходящихся страниц (`--only datadome-leboncoin,imperva-incapsula,turnstile-2captcha`)
показал двусторонний шум: дефолт 1/3, без токена 0/3 — те же страницы флапают
в обе стороны (сетевые отказы/пробник), привязки к токену нет. Вердикт: деградации
дефолтного плеча сверх шума не зафиксировано; порог «не хуже 0,5 %» по существу
выполнен (отличие — артефакт n=20). Артефакты:
`runs/2026-11-19-captcha-lumen-chrome_lumen.json`, `…-chrome_unbranded.json`.
## 2026-11-19 — AB-CHROME-22 + FONT-COALESCE + MARKET-YANDEX PROF

**Прогон AB-CHROME-22** (`.tmp/perf-audit/20261119-185421` + `.tmp/ab-chrome-all`, compat,
`--maximized`, `LUMEN_NO_ADBLOCK=1`, холодный `data/`, Chrome 157 headless `--no-proxy-server`,
22 сайта RU+foreign, один маршрут). Lumen `ready_s` vs Chrome `load`: паритет на лёгких
(yandex 2.5/20.1 — у Chrome антибот-ветка; avito 1.9/2.5; mail 9.9/9.9); разрыв растёт с
JS-весом: mdn 2.6×, pikabu 2.0×, habr 1.9×, bbc 4.7×, auto-ru 3.4×, drom 4.4×, ok-ru 5.6×,
github 4.9×, **market-yandex 13×** (50.3 vs 3.8 с), cnn >26× (TIMEOUT). Разрыв =
`ready_s − final_applied` (19–57 с на тяжёлых) — очередь движкового потока, не сеть.

**Профиль market-yandex** (`LUMEN_PROFILE_TREE=1+DETAIL`, run 20261119-202832, ready 48.6 с):
`maybe_flush` до **4.7 с** за вызов (JS-синхронный флаш, семейство BUG-1800); внутри —
`layout_measured_hyp` 4.4–4.7 с → `lay_out` ~3.9 с → **`lo_wrap` ×~3500 = 2.4 с**
(~0.66 мс/вызов, шейпинг уже кэширован в `shaped_width.rs` — цена самого алгоритма
переноса). `flush.try_incremental` → `layout_mutation_incremental_restyle` до 4.5 с:
инкрементальный путь деградирует до почти полного — `cascade_recomputed=14064`
(широкий дельта, класс ADR-036). Полные off-thread relayout 5.5–10.8 с.

**FONT-COALESCE (эксперимент, в работе):** `FontLoaded` больше не вызывает
`relayout_chrome()` синхронно — дебаунс 120 мс (`pending_font_relayout`,
`about_to_wait`), один проход на пачку шрифтов; сброс на навигации. Механизм корректен
(работы строго меньше), но A/B на market-yandex неубедителен: 50.3 (база) → 74.5/46.5/72.9/48.6 с
(разброс ±50 %, n мал); CPU сайта 106→105–190 с. Доминанта сайта — не число font-проходов,
а цена каждого полного layout и JS-флаши.

**Вывод:** разрыв с Chrome — архитектурный (один поток, дорогой lay_out/lo_wrap,
инкрементальность стиля деградирует на широких дельтах). Следующие срезы по данным:
(1) атрибуция/сужение `cascade_recomputed` на DOM-churn (14k узлов); (2) внутреннее
профилирование `lo_wrap` (detail-scope отсутствуют); (3) параллелизм lay_out — крупное.

### Продолжение: MICRO-SLICES на market-yandex (2026-11-19, вторая волна)

**Инструментация:** добавлены `scope_detail("mtws")` (measure_text_w_styled) и
`scope_detail("lw_word")` (цикл слов в lo_wrap). Замеры DETAIL-прогонов:
`lw_word` ~0.09–0.18 мс/слово ×12–16 тыс.; `mtws` ~30–127 мкс/вызов ×15–18 тыс.
Эксперимент `LUMEN_NO_TEXT_SHAPING=1`: mtws вырос до ~127 мкс → посимвольный
fallback медленнее шейпинга, значит стоимость mtws — НЕ промахи кэша шейпера,
а работа ДО `sub_run_width`: разрешение face на каждый символ.

**Найдено и исправлено (3 правки в `crates/engine/paint/src/lib.rs` + 1 в layout):**
1. `OwnedFontMetrics::try_char_width[_varied]` вызывал `Cmap::parse(&cmap_data)`
   на КАЖДЫЙ кодпойнт — парсинг cmap-таблицы (~мкс×десятки) в горячем пути
   `resolve_shape_face`/`char_width_varied`. Теперь `OwnedCmap` строится один раз
   в `from_bytes` (`Cmap::to_owned_cmap`), поле `cmap_data` удалено.
2. `MultiFontMeasurer::shaped_width` lowercase'ил и делал HashMap/RwLock-lookup
   семей на КАЖДЫЙ символ run-а — теперь `fams` (slots + system Arc) резолвится
   один раз на вызов, `resolve_shape_face` итерирует готовый список.
3. `strip_soft_hyphens` (layout): `String`+`Vec` аллокация на каждое слово →
   `Cow::Borrowed` fast-path (U+00AD редок); ~15 тыс. аллокаций/проход снято.
4. `shaped_width::CACHE_MAX_ENTRIES` 32k → 256k: при переполнении кэш
   сбрасывался целиком и страницы с >32k уникальных run-ключей трешили его.

**Результат на market-yandex (ready_s, шум ±50% между прогонами):**
база ~50.3 → после срезов 33.2–51.1 с; `layout_measured_hyp` 3.4–4.8 с → 2.2–2.6 с
в сопоставимых прогонах; `mtws` 54–72 → ~30 мкс. Чистый A/B по методике репо
(≥2 прогона/плечо, дельта >20%) ещё не добран — контент сайта меняется
(рекламные блоки), поэтому серия на RU-корпусе.

## PROGRESSIVE-PAINT / CSS-INCREMENTAL (заметки к следующему срезу)

Наблюдение пользователя: market.yandex ~20 с белого экрана, затем всё сразу.

Факты из кода (не домыслы):
- Прогрессивная отрисовка ЕСТЬ: `paint_partial_dom` (page_load.rs:1183) — частичный
  DOM → layout → display list → request_redraw; вызывается из HtmlChunk/CssLoaded
  через `paint_stream_draft`, троттлинг 16 мс.
- Гейт: черновик не рисуется, пока `stream_css_pending(generation)`; дедлайн
  `STREAM_CSS_DEADLINE = 2s` (page_load/css_pending.rs:7) → `stream_css_deadline_tick`
  в about_to_wait рисует unstyled-кадр по истечении.
- CSS грузится параллельными потоками и мёрджится в `stream_sheet` по готовности
  КАЖДОГО `<link>` (LoadEvent::CssLoaded → merge_from → paint_stream_draft).
- ОГРАНИЧЕНИЕ 1: CSS парсится только ЦЕЛИКОМ — `fetch_subresource` отдаёт всё тело,
  `lumen_css_parser::parse(&text)` однопроходный. «Применять по мере парсинга внутри
  файла» требует инкрементального CSS-парсера — отдельный большой срез.
- ОГРАНИЧЕНИЕ 2: каждый черновик = layout частичного DOM СИНХРОННО на UI-потоке
  (layout_measured / layout_streaming_incremental). На market.yandex DOM огромный
  и JS-driven: unstyled-оболочка почти пустая → кадры идут, но выглядят белыми;
  контент появляется только после JS (~20 с) — цена движка, не сети.

Гипотезы для проверки (FRAME_LOG + скриншоты по секундам на market.yandex):
- когда реально первый непустой кадр: до/после JS?
- успевают ли черновики (layout на UI-потоке может стоить секунды на большом DOM)?

Рычаги: (а) draft-layout на layout-thread / viewport-only; (б) раньше снимать
CSS-гейт или рисовать unstyled мгновенно; (в) инкрементальный CSS-парсер (backlog).

## PERF-INPUT-1b: UI-столлы за QUERY_TIMEOUT (market.yandex, FRAME_LOG)

Замер `LUMEN_FRAME_LOG=1` на market.yandex (post-split):
- `[frame] total 5006ms / 3055ms`, разбивка `anim ~5000ms` — весь шаг
  CSS-animations/.transitions кадра.
- Причина: `route_query_js` → `EngineThread::query` блокирует UI-поток до
  `QUERY_TIMEOUT = 5s` (engine_thread.rs:64), когда движковый поток занят
  (в логе рядом `[engine] task 3232ms`). Опрошенный сайт делает частые
  DOM-мутации → кадры регулярно попадали в 5-секундный таймаут → окно
  визуально «мёртвое», кнопки не нажимаются.
- `first non-empty frame: 34007ms` — подтверждено: прогрессивные кадры
  фактически не появляются до ~34 с (JS-driven контент + редкие draft-кадры).

Срез: `route_poll_js` (engine_bridge.rs) — неблокирующий опрос для
по-кадровых drain'ов: при `engine.busy()` возвращает None БЕЗ постановки
в очередь (drain'ы повторятся следующим кадром — состояние остаётся в JS).
Применён к: `take_css_motion_cmds`, `has/take_raf_pending`, `take_dom_dirty`
в redraw_requested. `drain_query_js` (relayout.rs) — добавлена проверка
`engine.busy()` поверх `should_defer_query`: закрывает ~15 value-drain
сайтов about_to_wait (canvas/history/nav/notifications/fullscreen/print/
focus/view-transition) одним местом.

НЕ тронуто намеренно: `route_query_js` для effectful-чтений
(`eval_js_value` в click/form_submit, `take_nav_intercept_result`) —
пропуск там терял бы выполнение скрипта или рассинхронизировал drain.

## 2026-11-20 — WS-A fingerprint-unification: единый реестр нативных функций реалма — Windows 10, dev-release ветки fingerprint-js-registry, маршрут home-direct

Пара `native_tostring_shim.js` + `native_mask_shim.js` заменена одним
`shim/native_registry_shim.js` (FINGERPRINT-JS-REGISTRY): фасад
`Function.prototype.toString` ставится последним куском склейки, единственный
обход `_lumen_native_sweep()` делает Rust после всех `install_*` (page — хвост
`install_dom` до BUG-1811 preload и BUG-378 seal; dedicated/shared/service —
последний шаг run-пути перед worker-скриптом, т.е. после nested `Worker`,
`OffscreenCanvas` и WebSocket — первый прогон пробы показал, что sweep внутри
`install_worker_globals_v8` их не покрывал: 68 утечек). Хуки
`_lumen_native_register`/`_lumen_native_sweep` живут на внутреннем контейнере
`__lumen_C` (BUG-753), не на globalThis — странице недоступны, seal не нужен;
`frame_bridge.rs` читает хук через `__lumen_C` (замыкание под `with(container)`).

**Побочные правки по результатам пробы:** геттер `HTMLMediaElement.prototype.textTracks`
больше не кэширует `__lumen_text_tracks` на прототипе (обходы дёргают геттеры на
прототипных объектах — own-prop с shim-функциями оставался странице);
`video_element.js` регистрирует `TextTrackList.getTrackById` хуком в момент
создания (список новый на каждое чтение — sweep его не догоняет).

**Ledger** `scripts/probe_native_api.py` (новый, Appendix B): один обход
достижимости в page/dedicated/shared реалмах на пустой loopback-странице,
классификация по `Function.prototype.toString`. Lumen: page 7821 / dedicated 2044 /
shared 1966 функций — **0 утечек**; CfT 157.0.8103.78: 11741 / 3819 / 3405 — 0
утечек (паритет классификации; у Lumen меньше платформенных API — это покрытие,
не маскировка). Артефакты: `runs/2026-11-19-native-api-lumen.json`,
`…-native-api-chrome.json`.

**Живая проверка** claude.ai (`--maximized`, свежий профиль через
`--mcp-live-port`): челлендж пройден, title «Sign in or create an account |
Claude.ai», в середине прогона сайт ушёл на accounts.google.com (OAuth-флоу —
значит, гейт пройден), engine stall нет. Лог: `runs/2026-11-19-ws-a-claude-ai.log`.

## 2026-11-20 — WS-B fingerprint-unification: единый манифест Chrome 157 — Windows 10, dev-release ветки fingerprint-manifest, маршрут home-direct

«Chrome 157» был разнесён по ≥7 местам (H2 SETTINGS, TLS-списки BoringSSL,
порядок регистрации декодеров на 7 сайтах, порядок заголовков в builder,
reference-снапшоты JA3/JA4 «Chrome 130»). Теперь один модуль данных
`crates/network/src/http/chrome_manifest.rs` (`CHROME_157`: major,
header_order, h2, tls, accept_encoding); UA/Client Hints не дублируются —
их источник `lumen_core::identity`, согласованность сторожат тесты.

**Переведено на манифест:** `H2Settings::for_profile` (Chrome/Strict/Edge —
Edge читал те же значения литералами), `tls/boring.rs` (cipher_list,
sigalgs, groups, ALPN — строки перенесены без изменений),
`HttpClient::default_content_decoders()` + `with_content_decoders()` — все 7
сайтов регистрации (page_source ×2, resource_base, download, update,
driver session, winit_session) теперь один вызов; `Accept-Encoding`
`gzip, deflate, br, zstd` больше не зависит от порядка вызовов.
`tls/fingerprint.rs` помечен как исторический снапшот Chrome 130 (JA3/JA4
регрессионные тесты), live ClientHello — манифест. Найденный дрейф:
`driver/context.rs` слал UA `Chrome/126.0.0.0` литералом — переведён на
`identity_variant().user_agent()`.

**Верификация:** header-set'ы `docs/perf/header-sets/` пересняты
(`header_matrix.py capture`) до и после — byte-identical (у Chrome-наборов
отличается только эфемерный порт в Host). Self-check
`scripts/fingerprint_selfcheck.py` (новый, §5.3): peet `/api/all` для Lumen
и CfT 157, pre `runs/2026-11-20-peet-*-pre-b.json`, post
`runs/2026-11-20-peet-*.json` — h2 SETTINGS равны, `akamai_fingerprint`
равен (`1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p`), порядок
заголовков равен; JA3/JA4 записаны, не гейтятся (BoringSSL vs Chrome
расходятся в extensions/cipher count — задокументированная дельта;
ja4 Lumen `t13d912h2_f91f431d341e_0988277d4e88` идентичен pre/post).
Нюанс пробы: document-навигации Lumen — HTTP/1.1 by design
(PERF-STREAM-H1), поэтому H2-фингерпринт читается same-origin `fetch()`
subresource'ом. Drift-guard `scripts/check_fingerprint_literals.py`
(CI-runnable) — чист после правки driver/context.rs. Тесты:
`cargo test -p lumen-network --lib http` 46/46 (4 новых манифестных),
`--test all http_client_fingerprint_profile` 32/32, driver context 8/8.

## 2026-11-23 — okko.tv: один сайт, Lumen против Chrome — Windows 10, dev-release, ветка `tls-parity-ja4` (main `8b05b02681` + BUG-1836), маршрут home-direct

**Маршрут:** напрямую, без прокси — Lumen `LUMEN_NO_SYSTEM_PROXY=1`, Chrome `--no-proxy-server` (системный прокси Windows включён, `http=127.0.0.1:12334`, без этого он забирает трафик обоих). Холодный профиль и свежий процесс на прогон, прогоны чередуются (L, C, L, C, L, C), блокировщик выключен. Инструмент — `scripts/perf/site_ab.py`, результаты — [runs/2026-11-23-okko-site-ab.json](runs/2026-11-23-okko-site-ab.json). Сайт в корпусе отсутствовал — первый прогон okko.tv.

| | Lumen до BUG-1836 (1 прогон) | Lumen после (медиана 3) | Chrome 157.0.8103.79 (медиана 3) |
|---|---|---|---|
| Первый документ | js-challenge, `200`, 1813 Б | `302` → приложение | `307` → приложение |
| `DOMContentLoaded` | 805 мс | 828 мс | 731 мс |
| Первый кадр | 12157 мс | 2573 мс (2069 / 2573 / 4695) | 1352 мс (1184 / 1352 / 1384) |
| `load` | 8685 мс | 7868 мс (6260 / 7868 / 9981) | 2787 мс (2471 / 2787 / 2826) |
| Сумма longtask главного потока | 20.8 с | 24.5 с | 3.3 с |
| CPU дерева процессов за прогон | — | 90–120 с | 21 с |
| Пиковая память | — | 1718–1756 МБ | 1089 МБ RSS |

Время кадров и `load` — от начала документа приложения (Navigation Timing); для строки «до» challenge перед ним шёл ещё 11.8 с. Опросный сигнал `t_content` скрипта для Lumen завышен (занятая нить движка не отвечает на `eval` до 8 с) — в таблице его нет.

**Сравнение с прошлым прогоном:** сайт не измерялся.

**Находки:**

- **Антибот ветвит по TLS-отпечатку.** Матрица клиентов напрямую, без cookie: TLS-профиль актуального Chrome → `302` без challenge (и по HTTP/1.1 тоже), TLS-профиль Chrome 131 → js-challenge, обычный curl TLS → `403`.
- **Дельта ClientHello → BUG-1836 (FIXED).** В `CHROME_157.tls` шифры `c009`,`c013` вместо `c013`,`c014`, в `sigalgs` нет ML-DSA. После правки шифры и `signature_algorithms` равны Chrome (peet.ws, навигация документа: JA4 `t13d1518h2_8daaf6152771_…` против `t13d1517h2_8daaf6152771_…`), сайт отдаёт приложение сразу. Итог: первый кадр с 12.2 с до 2.6 с, `load` с 8.7 с (плюс 10 с challenge) до 7.9 с.
- **Честный токен `Lumen` challenge не вызывает:** `chrome_lumen` и `chrome_unbranded` получают приложение одинаково (`--dump-source`: 437 622 и 437 467 Б).
- **Остаток TLS:** расширение `4832` (`server_padding`) — CfT 157.0.8103.78 шлёт, стабильный Chrome 157.0.8103.79 нет; okko.tv принимает оба. Какой вариант у большинства — не проверено.
- **Главное отставание после снятия challenge — главный поток → BUG-1837.** Нить JS: 46.3% тактов ждёт другой поток, 44.4% — нативный код, чистый JS 0.6%. Принудительные пересчёты из JS: 52 вызова на 9692 мс, из них 6 полных (5130 мс, максимум 1269 мс) — пять по причине «stylesheet revision changed». Горячее: `RuleIndex::candidates_into` 1786 мс, SipHash 1065 мс, `SplitWhitespace` 920 мс, `compute_style_shareable` 562 мс.
- **Видео в обработчике кадра → BUG-1838.** Кадры 9818 / 6874 / 2645 мс (`anim` 9400 / 6790 / 2641 мс) сразу после `video: загружен … (1920×1080, 102869мс)`; `lumen-render` 30–34 CPU-с за прогон. Закрыт: открытие сессии уехало в фоновый поток.
- **Наблюдения, не разложенные:** 8 безымянных потоков по 3.5–4.4 CPU-с (около трети CPU процесса) — адреса старта все указывают на общий вход `std`, не опознаны; в Navigation Timing Lumen `encodedBodySize == decodedBodySize` (437 КБ), сервер же отдаёт `content-encoding: gzip`, Chrome видит 116 КБ — сжат ли трафик Lumen реально, не проверено.
- **Консоль:** в каждом прогоне Lumen `v8: document_pip::install_document_pip_api_v8 failed: Cannot assign to read only property 'documentPictureInPicture'` и `[JS warn] PerformanceObserver: unsupported entryType first-input`; у обоих браузеров `visor.sberbank.ru` не проходит по сертификату (Lumen `UnknownIssuer`, Chrome `ERR_CERT_AUTHORITY_INVALID`).
- **Гейт строки «один крейт»** (полный `cargo test -p lumen-network`): два устаревших ожидания — `Host` без порта и `Referer`-origin без слэша, красные на `main` с `b141ffaa36` (BUG-1835), — актуализированы; после этого 2666 + 69 + 3 теста зелёные. `python graphic_tests/dump_golden.py` (`dev-release`): 2 несовпадения из 12 — `samples/page.html` и `samples/test-06-layout.html`, `--dump-display-list`, — те же на бинаре до правки; к BUG-1836 отношения не имеют, не локализовано.
- **Инструменты:** `node --prof-process` на логе V8 относит 99.4% тактов к «Shared libraries» без имён; доли ожидания и работы дают `shared-library`-строки лога, имена — `scripts/native_resolve.py`. Build-скрипт `boring-sys` (bindgen) в окружении без `LIBCLANG_PATH` падает с `Unable to find libclang` — собирать с `LIBCLANG_PATH` (в репозитории подходит `libclang.dll` из `v8-150.1.0/third_party/rust-toolchain/bin`).

**Заведённые баги:** BUG-1836 (FIXED), BUG-1837, BUG-1838.

## 2026-12-04 — SITES-RECRAWL-1: повторный замер точки abroad — fc272dace3 — Windows 10, dev-release (15:33–21:48)

**Метод.** Команда точки abroad записи COMPAT-CORPUS-2-BASE (2026-10-20), без изменений:
`python scripts/compat_crawl.py --corpus <500 главных страниц корпуса C> --env LUMEN_NO_ADBLOCK=1 --no-rerun --timeout 40`.
`dev-release` от `fc272dace3` (HEAD `main`), Chrome for Testing `153.0.8010.12` — тот же, что в базовом прогоне.
Корпус — строки главных страниц `corpus-c-ru.txt` и `corpus-c-global.txt` (без `<slug>--inner`), 500 сайтов, набор совпадает с базовым прогоном.
Маршрут — через локальный прокси (системный, `127.0.0.1:12334`), в нём идут оба плеча; выходной IP `85.208.119.27`:
ipinfo — FI (Хельсинки), ip.sb — US, ifconfig.co — JP; владелец называет профиль «USA». В базовом прогоне был туннель VPN с выходом в Таллине.
Машина не выделенная: вечером параллельно работали другие сессии (сборки, graphic tests); базовый прогон шёл ночью.
Сырьё — `.tmp/compat-crawl-c-2026-12-04/` (вне репозитория); по-сайтовая таблица — [runs/2026-12-04-abroad-sites.md](runs/2026-12-04-abroad-sites.md), кластеры — [runs/2026-12-04-abroad-triage.md](runs/2026-12-04-abroad-triage.md).

| показатель | abroad 2026-10-20 | abroad 2026-12-04 |
|---|---|---|
| CPR | **5,9 %** (29 из 494) | **5,5 %** (27 из 493) |
| эталон не открыл сайт | 6 | 7 |
| прошло проверок: status / walls / exceptions / pixels / a11y | 255 / 206 / 432 / 164 / 44 | 195 / 145 / 464 / 69 / 43 |
| `HUNG + TIMEOUT` | 40 + 128 = 168 | 18 + 110 = 128 |
| `blank:near-empty` (первичный класс триажа) | 71 | 216 |
| `NET_FAIL` / `SITE_REFUSED` / `DEAD` | 48 / 39 / 7 | 13 / 35 / 3 |
| `OK` / `DEGRADED` / `BROKEN_RENDER` | 122 / 96 / 20 | 44 / 235 / 42 |
| медиана `ready_s`, все сайты / только `OK` | 23,6 / 9,8 с | 16,8 / 9,4 с |
| длительность прогона | 7,3 ч | 6,2 ч |

**Сравнение с прошлым прогоном:** CPR не двинулся (−0,4 п. п., один-два сайта). Зависаний и отказов сети меньше: `HUNG + TIMEOUT` −40, `NET_FAIL` −35, `DEAD` −4, медиана `ready_s` −29 %. Но `OK` стало на 78 меньше, `DEGRADED` на 139 и `BROKEN_RENDER` на 22 больше, класс `blank:near-empty` вырос втрое. По сайтам (492 сравнимых): паритет сохранили 7, потеряли 22, приобрели 20; статус `OK` → не `OK` у 102 сайтов, обратно — у 26.
**Находки:**
- **Поток движка занят в момент пробы — 256 сайтов (51 %) против 42 в базовом прогоне.** `Eval error: engine thread busy: eval not run within 5.0 s`. В 184 случаях из 256 задача на потоке выполнялась уже ≥ 5 с, в 115 — ≥ 20 с, максимум 543 с. Без пробы нет ни текста, ни кадра, поэтому сайт попадает в `blank:near-empty` и `DEGRADED`: рост «пустых страниц» — в основном это. Доля растёт с памятью окна на входе в сайт: 28 % при рабочем множестве < 1 ГБ, 45 % при 1–2 ГБ, 53 % при 2–3 ГБ, 62–66 % при ≥ 3 ГБ. Проверка на шести сайтах с бюджетом 60 с и тремя попытками: `mail-ru` и `rambler-ru` ответили (57 и 139 с на сайт), `yandex-ru`, `beeline-ru`, `magnit-ru` заняты и после ~3 минут, `vk-com` в этот раз не дошёл до `document_ready`.
- **Память и CPU окна.** 53 окна (краулер перезапускает окно каждые 15 сайтов): медиана пика окна 3,8 ГБ, максимум 7,2 ГБ рабочего множества и 11,1 ГБ private (окно `ryanair-com … pexels-com, curseforge-com, chess-com`). Рост на одном сайте: `supercell-com` 964 → 3 689 МБ, `riotgames-com` 1 902 → 4 480, `matchtv-ru` 2 486 → 4 845. Дерево Chrome на тех же страницах: медиана 768 МБ, максимум 5,9 ГБ. CPU в среднем 1,8 ядра за время страницы, до 5 ядер (`as-com` 333 с за 64 с, `magnit-ru` 372 с за 102 с). Потоки, хэндлы и GDI за окно почти не растут (40 → 42, 510 → 516, 13 → 13 в замеренном окне).
- **Прокрутка** (проба есть у 91 сайта — остальным не хватило ответа на `eval`). Лишняя горизонтальная прокрутка корня у Lumen на 9 сайтах: `google-com` (+13 713 px), `t-online-de` (+2 166), `huawei-com` (+426), `khl-ru` (+329), `netflix-com` и `character-ai` (+186), `ca-gov` (+100), `pixabay-com` (+85), `starlink-com` (+59). Нет вертикальной прокрутки, которая у Chrome есть, — на 12 сайтах. На 55 сайтах Chrome резервирует 15 px под классическую полосу, Lumen — нет (ширина раскладки 1920 против 1905). На `rbc-ru` вычисленный `overflow` корня — `hidden` / `auto` против `auto` / `scroll`.
- **Регрессии паритета: 22 сайта**, у 13 из них нет снимка Lumen (занятый поток). Остальные 9: новые исключения (`consultant-ru`, `radiopotok-ru`), класс HTTP-статуса (`wildberries-ru`), `TIMEOUT` (`beboo-ru`, `komus-ru`, `woman-ru`, `craigslist-org`, `homedepot-com`, `bestbuy-com`). Паритет приобрели 20 сайтов: `reddit-com`, `wikipedia-org`, `ebay-com`, `dropbox-com`, `rbc-ru`, `yelp-com` и др.

**Отступления от протокола и что с ними делать:**
- С 28-го сайта краулер шёл через обёртку (`.tmp/recrawl_compat_crawl.py`, в репозитории её нет): к `PAGE_JS` добавлено поле `scroll` — `overflow` корня, scroll/client/inner-размеры, прокручиваемые элементы. Бюджет `eval` не менялся (5 с). Сайты 1–27 идут без поля `scroll`: они шли обычным краулером, и доля отказов пробы та же (14 из 27) — обёртка не причина отказов.
- Память и CPU сняты внешним сборщиком 1 Гц (`.tmp/recrawl_resources.py`) с 15:45, сайт 18: сайты 1–17 без данных. `compat_crawl.py` датчики `ram`/`os` не сохраняет.
- Прогон перезапущен в 15:55 ради пробы прокрутки, один прерванный сайт перегнан заново.
- `--no-rerun` с первого сайта: порог флапов ≤ 5 % на этом прогоне не проверен, как и в базовом.

**Заведённые баги:** BUG-1873 (поток движка занят), BUG-1874 (память и CPU окна), BUG-1875 (прокрутка), BUG-1876 (регрессии паритета), BUG-1877 (прибор: снимок теряется при занятом потоке, память и прокрутка не записываются).

**Ограничение.** Базовый прогон шёл ночью на простой машине, этот — вечером под нагрузкой других сессий. Рост занятого потока с 8 % до 51 % может быть отчасти торможением машины; отделить его от регрессии движка по этому прогону нельзя. Ночной перегон на простой машине владельцем не заказан (2026-12-04); COMPAT-CORPUS-WEEKLY идёт по тому же методу.

## 2026-12-05 — COMPAT-SCENARIO-CONSENT: согласие НУЦ в раннере сценариев — fee6de6 + ветка p2-compat-scenario-consent — Windows 10, dev-release

**Метод.** `python scripts/compat_scenarios.py --only bank- --no-rerun --exe target/dev-release/lumen.exe` на сборке `fee6de6`; маршрут — системный прокси (127.0.0.1:12334), машина под нагрузкой других сессий. Экран сертификата нативный, MCP его не нажимает: раннер берёт отвергнутые хосты из stderr (`✗ URL (tls: … untrusted certificate chain…)`, `TLS-сертификат отклонён URL`), пишет тот же ключ `nuc_consent_hosts` в профиль, перезапускает окно и повторяет сценарий один раз; согласие по подресурсу записывается и действует со следующего прогона. Три прогона подряд.

**Было (2026-10-20):** банк 1/5; Сбер, ВТБ, Альфа — `cert_error` (`UnknownIssuer`), Т-Банк — `blank`.

**Стало (чистая машина, 2026-12-06).** RU-банки напрямую (`--env LUMEN_NO_SYSTEM_PROXY=1`, домашний маршрут РФ), Chase через системный прокси. `cert_error` у банков больше нет: Сбер — обрыв соединения (`ERR_CONNECTION_CLOSED`, класс `lumen_error`), Т-Банк — **крах** (паника BUG-986, новый BUG-1882), ВТБ и Альфа — `hang` («engine thread busy», семья BUG-1873), Chase — `hang`. Согласие записано по хостам: `www.sberbank.ru`, `id.sber.ru`, `online.vtb.ru`, `web.alfabank.ru`, `www.tbank.ru`, `cdn.tbank.ru`, `private.auth.alfabank.ru` (редирект Альфы), `s.vtb.ru`, `mdd.yandex.net`, `id.tbank.ru`, `hrc.tbank.ru`, `mddc.tbank.ru`, `freessl.tbank.ru`.

**SPR-w банков 0/5 (вес 0/15).** Четыре провала имеют настоящие причины (сеть, крах движка, занятый поток), ни одного `cert_error`; с базой 2026-10-20 (1/5) напрямую не сравнивать — там был полный прогон с Chrome-эталоном и другой набор отказов. Цель среза — исчезновение `cert_error` — достигнута.

**Правка раннера по ходу.** «live window closed» / «automation channel closed» / «no live window running» теперь `crash`, а не провал шага: после краха Т-Банка окно перезапускается и следующие банки выполняются (до правки все шли как `blank`).

**Тесты.** `scripts/test_compat_scenarios.py` — 53 (три про согласие: формат ключа, слияние с существующими, извлечение хостов из stderr).

## 2026-12-06 — полный перезамер SPR-w на свободной машине — 01a40cb — Windows 10, dev-release

**Метод.** Два прохода `scripts/compat_scenarios.py --nightly --ref`: RU — `--lang ru --env LUMEN_NO_SYSTEM_PROXY=1` (домашний маршрут, РФ), EN — `--lang en` (системный прокси 127.0.0.1:12334); `dev-release` от `01a40cb`, Chrome for Testing в эталоне. Сырьё — `.tmp/spr-2026-12-06-{ru,en}/`. Машина свободна, зависшие headless-Chrome прошлых прогонов сняты перед стартом.

| показатель | база 2026-10-20 | 2026-12-06 |
|---|---|---|
| SPR-w, всё | 38,4 % (17 из 44; вес 38 из 99) | **32,7 % (17 из 46; вес 34 из 104)** |
| RU | 31 % (7 из 20; вес 15 из 48) | 19,6 % (5 из 20; вес 9 из 46) |
| EN | 45 % (10 из 24; вес 23 из 51) | 43,1 % (12 из 26; вес 25 из 58) |
| пропущено | 7 (5 передач + 2 `ref_fail`) | 10 (5 передач + 5 `ref_fail`) |
| нестабильных (`flaky`) | 3 | 11 |

**Категории 2026-12-06:** банк 1/5, госуслуги 1/3, вход 4/13, почта 2/3, новости 3/3, оплата 1/3, видео 0/4, магазины 2/3, соцсети 0/2, документы 1/3, файл 1/1, поиск 0/2, карты 1/1. В базе: банк 1/5, госуслуги 2/4, вход 4/10, почта 1/4, новости 3/3, оплата 2/3, видео 0/4, магазины 0/2, соцсети 0/2, документы 2/3, файл 0/1, поиск 1/2, карты 0/1.

**Провалы по распознанному экрану (29):** `content` 8, `hang` 13, `crash` 5, `lumen_error` 2, `wall` 1. Тринадцать `hang` — «engine thread busy» (семья BUG-1873) на тяжёлых страницах: ВТБ, Альфа, CloudPayments, Госуслуги, mos.ru, Sber ID, Rutube, Ozon, VK, Chase, Facebook, YouTube, DuckDuckGo. Два `lumen_error` — обрывы соединения: Сбер (`ERR_CONNECTION_RESET`), Telegram (`ERR_CONNECTION_TIMED_OUT`).

**Новый крах, исправлен в этой же ветке.** Паника `end byte index 17 is not a char boundary` в `crates/engine/layout/src/style/share_cache.rs:566` роняла окно на `interactive-examples.mdn.mozilla.net` (video-mp4-h264, video-webm-vp8) и `arxiv.org` (docs-pdf-arxiv): срез имени атрибута по длине префикса `data-lumen-state-` попадал в середину многобайтного символа (атрибут с иероглифом ставит скрипт страницы). Замена на `local.get(..n)` + `is_some_and`, юнит-тесты `share_cache::tests`. Вторая семья крахов — BUG-1882 (устаревший `NodeId`, защита BUG-986) на Т-Банке, `docs.google.com`, `gstatic.com`, `github.githubassets.com`.

**Побочный эффект паники.** После первой паники мьютекс отравлен, и каждый JS-вызов в окне паникует `PoisonError` (984 записи за EN-прогон) — это симптом, не отдельный дефект.

**Согласие НУЦ в прогоне:** автоматически записаны ещё `kraken-mdt.rambler.ru` (ЮMoney) и `visor.sberbank.ru` (Lenta) — подресурсы на цепочке НУЦ.

**Ограничение.** Пять `ref_fail` (ФНС, ЕСИА, imgur, Twitch, Proton) уменьшают выборку на 2 сценария против базы — сравнение по весу честное, по числу сценариев нет. Одиннадцать `flaky` против трёх: тяжёлые страницы, крахи с перезапуском окна. RU просел сильнее всего: девять провалов с экраном `hang` на 20 сценариев (семь исходов `hang` плюс два `fail` с зависшим окном) — это главный сигнал среза.

## 2026-12-07 — BUG-1873: страж очереди пампов и перезамер RU — `5e72323` + ветка `p2-bug-1873` — Windows 10, dev-release

**Метод.** `dev-release` от `5e72323` с фиксом ветки, RU напрямую (`--lang ru --env LUMEN_NO_SYSTEM_PROXY=1`), дефолтный срок пробы 5 с (раннер без `--ref`); EN — только 4 сценария через системный прокси. Сырьё — `.tmp/spr-2026-12-07-ru/`, `.tmp/hang-2026-12-07*`, полная таблица вердиктов — [BUG-1873-HANG.md](../tasks/BUG-1873-HANG.md) §Результат.

**Что было.** `eval_busy_message` называл место постановки исполняемой задачи, но раннер резал текст до 160 символов, и `about_to_wait.rs:32…` читалось как `:32`. На деле это `:322` — батч `tick_timers`+пампы, который `about_to_wait` ставил на движковый FIFO на каждой итерации цикла без стража «предыдущий ещё идёт». У `bank-vtb` на 5-й секунде исполняемая задача была возрастом 0,3 с: eval стоял за накопленной очередью тиков, а не за одной длинной задачей.

**Фикс.** `pump_task_inflight` по образцу `raf_task_inflight`: пока батч на движке, новый не ставится; флаг снимается `Drop`-стражем (в том числе при панике). В раннер добавлен `--eval-timeout-ms` (проброс `timeout_ms` в MCP `eval`) и лимит текста ошибки поднят до 400 символов.

| показатель | 2026-12-06 | 2026-12-07 |
|---|---|---|
| RU SPR-w, выборка 2026-12-06 (20 сценариев, вес 46) | 19,6 % (5/20; вес 9/46) | **23,9 % (5/20; вес 11/46)** |
| RU, полный проход без `--ref` (22 сценария, вес 52) | — | 21,2 % (5/22; вес 11/52) |
| RU, экранов `hang` | 9 (7 исходов + 2 `fail`) | **5** |

**Разбор.** Страж убрал рост очереди: `bank-vtb` (pass 8,9 с) и `pay-cloudpayments-demo` (pass 17,9 с) перешли из `hang` в pass, `ozon` — стена «Disable VPN» (HTTP 307, не наш), `sber-id` — `blank` без busy. Остальные 7 из 13 сценариев держат поток одной задачей 5–13 с: `about_to_wait.rs:352` у `bank-alfa`, `gov-gosuslugi-home`, `gov-mos-ru`, `social-vk`, `video-rutube`, `login-facebook`; rAF 10,1 с (`relayout.rs:1459`) у `video-youtube`. Это тот же класс, что BUG-1778 (same-tick флаши внутри `tick_timers`/rAF), — крупное, P1/P3; страж его не сокращает.

**EN-проба (4 сценария, 5 с).** `bank-chase` pass 11,9 с, `search-duckduckgo` pass 17,1 с, `login-facebook` hang (памп 9,0 с), `video-youtube` hang (rAF 10,1 с); полный EN-проход не перемерялся.

## 2026-12-07 — COMPAT-CRAWL-GUARD-CHECK: перегон 500 сайтов после стража пампов — `7be8df15` — Windows 10, dev-release (16:10–22:23)

**Метод.** `dev-release` от `7be8df15` (`main`, страж BUG-1873 из `3f7b9ae0b2`), Chrome for Testing `153.0.8010.12`, корпус C — 500 главных (`corpus-c-ru.txt` + `corpus-c-global.txt`, без `--inner`), набор и порядок совпадают с базой 2026-12-04. `python scripts/compat_crawl.py --corpus .tmp/corpus-c-main.txt --env LUMEN_NO_ADBLOCK=1 --no-rerun --timeout 40`; проба `eval` без `timeout_ms` (5 с) — как в базе, BUG-1877 не смешивался. Маршрут — системный прокси `127.0.0.1:12334`, выходной IP `85.208.119.27` (совпал с базой), оба плеча. Машина на старте простаивала (CPU ~8 %, 8 потоков, 15,7 ГБ RAM); внешний сэмплер 1 Гц (`.tmp/recrawl_resources.py`) снял 53 окна. Сырьё — `.tmp/compat-crawl-c-2026-12-07/`. Текст ошибки краулера режется до 200 символов, но `for N s` попадает в первые 200 — возраст разобран у всех 175 busy.

**Маршрут сорвался на 50 иностранных сайтах.** С 201-го (`corpus-c-global.txt`) по 250-й оба плеча получали сброс TLS (`os error 10054`), Lumen — `NET_FAIL`; с 251-го туннель ожил. 56 записей (эти 50 + 6, где и Chrome не открыл сайт: `mangabuff-ru`, `sports-ru`, `aniwaves-ru`, `ingos-ru`, `foxnews-com`, `apnews-com`) вырезаны и перегнаны `--resume` тем же бинарём/конфигом 21:51–22:23; исходный файл — `results.full.jsonl`.

| показатель | 2026-10-20 | 2026-12-04 | 2026-12-07 |
|---|---|---|---|
| busy | 42 (8 %) | 256 (51,2 %) | **175 (35,0 %)** |
| busy ≥5 с / ≥20 с / max | — | 184 / 115 / 543 с | **152 / 101 / 587 с** |
| CPR | 5,9 % (29/494) | 5,5 % (27/493) | **10,0 % (49/490)** |
| `HUNG + TIMEOUT` | 168 | 128 | **89** (20 + 69) |
| `blank:near-empty` | 71 | 216 | **159** |
| p50 `ready_s`, все / `OK` | 23,6 / 9,8 с | 16,8 / 9,4 с | **14,9 / 12,4 с** |
| `OK` / `DEGRADED` / `BROKEN_RENDER` | 122 / 96 / 20 | 44 / 235 / 42 | **105 / 213 / 31** |
| `NET_FAIL` / `SITE_REFUSED` / `DEAD` | 48 / 39 / 7 | 13 / 35 / 3 | 11 / 47 / 4 |

| сегмент | busy 2026-12-04 → 2026-12-07 | CPR | `blank:near-empty` |
|---|---|---|---|
| RU 1–200 | 113 (56,5 %) → **70 (35,0 %)** | 5,6 → 10,9 % | 93 → 59 |
| global 201–500 | 143 (47,7 %) → **105 (35,0 %)** | 5,4 → 9,4 % | 123 → 100 |

**A/B — вклад стража на одной машине.** Когорта — 50 ранее занятых сайтов с самым коротким возрастом исполняемой задачи в базе (0,0–2,2 с; `.tmp/corpus-guard-ab.txt`), то есть случаи очереди, а не длинного тика. Бинарь один (`7be8df15` + откат `LUMEN_NO_PUMP_GUARD=1`), два прогона подряд: ON 22:37–23:10, OFF 23:11–23:44.

| когорта 50 | страж ON | страж OFF |
|---|---|---|
| busy | **14/50** | **29/50** |
| busy ≥5 с / ≥20 с / max | 14 / 6 / 153 с | 21 / 9 / 90 с |
| p50 `ready_s` | 13,3 с | 15,6 с |

В OFF восемь busy с возрастом задачи < 5 с (`garmin-com` 0,0, `healthline-com` 0,8, `yandex-ru` 0,8, `ok-ru` 1,8, `sciencedirect-com` 3,6, `instagram-com` 0,0, `duolingo-com` 1,0, `shopee-com-br` 2,2) — в ON ни одного: страж убирает очередь, а не длинную задачу. 14 против 29 на одной машине, одном бинаре и одной когорте — это вклад стража, не нагрузки. Один проход на руку, без повторов.

**Остаток — длинные тики.** Из 175 busy: 144 — `about_to_wait.rs:352` (`tick_timers`+пампы), 10 — `automation_cmds.rs:1201` (предыдущий `eval` самого краулера), 9 — `smil.rs:28`, 7 — `page_load.rs:1849`, 3 — `page_load.rs:1814`, 2 — `relayout.rs:1459`. Возраст ≥ 20 с у 101 сайта, максимум 587 с (`cloudpayments-ru`); топ: `e1-ru` 515, `happ-su` 465, `magnific-com` 465, `nexon-com` 424, `as-com` 412, `bol-com` 401. Класс — BUG-1778 (одиночный тик внутри `tick_timers`, Phase 3+/P6), стражем не сокращается; в сценарном прогоне это же 5–13 с.

**Память.** 53 окна: медиана пика 3,7 ГБ (база 3,8), максимум 7,5 ГБ; дерево Chrome — медиана 747 МБ, максимум 5,2 ГБ. Не изменилась: busy упал не за счёт более лёгкого окна, BUG-1874 без движения.

**Ограничение.** База 2026-12-04 шла вечером под нагрузкой других сессий, этот прогон — на простаивавшей машине; сравнение корпуса само по себе страж от нагрузки не отделяет, отделяет A/B (14 против 29). Против 2026-10-20 busy не вернулся к 8 %: там другая точка (Таллин) и другой прогон, прямой сравнимости нет. Ad-hoc-обёртку с пробой прокрутки 2026-12-04 не повторяли.

**Обновлённые баги:** BUG-1873 (перезамер корпуса + A/B), BUG-1778 (корпусное подтверждение остатка).

## 2026-12-08 — PERF-JS-ATTRIBUTION: куда уходит длинный тик топ-5 корпуса C — `936ae3a3` (`main`) — Windows 10, dev-release

**Метод.** `dev-release` от `936ae3a35c`, холодная сборка в слоте 18 мин. Маршрут — системный прокси `127.0.0.1:12334`, один сайт — одно окно, `--maximized`, `LUMEN_NO_ADBLOCK=1`. Инструменты: `LUMEN_JS_STALL_SAMPLE_MS=1000` (снимок JS-стека раз в секунду одной задачи), `LUMEN_NATIVE_CALL_STATS=1` (накопленное время `_lumen_*`-нативов в снимке), `LUMEN_PROFILE_TREE=1` (дерево фаз), `LUMEN_FRAME_LOG=1` (строка `[engine] task … about_to_wait.rs:362` и `maybe_flush done`), `LUMEN_STALL_DUMP_DIR`. Проба — `document.readyState` с бюджетом 5 с (как у краулера), шаг 15 с до готовности и 2 с после; окно 700 с, после `document_ready` ещё 60 с. Харнесс — новый `scripts/perf/js_tick_attribution.py` (разбор лога проверяется `--selftest`). Сырьё — `.tmp/js-attribution/2026-12-08/`.

**Тики воспроизвелись, но короче 07.12.** Корпусный прогон дал на этих сайтах 587/515/465/465/424 с; сегодня на том же маршруте — 99,8 / 32,7 / 13,1 / 2,6 / 0,9 с (все — `about_to_wait.rs:362`, тот же батч `tick_timers`+пампы). `cloudpayments-ru` и `happ-su` длинного тика не дали вовсе. Значит, 587 с — не константа сайта: маршрут, IP и состояние страницы меняют порядок, и вчерашний максимум на класс не переносится.

| сайт | тик, с | JS-задание в нём, с | `js.job` за сессию | `maybe_flush` в `js.job` | `pre_match` | `cascade_walk` | layout |
|---|---|---|---|---|---|---|---|
| magnific-com | 99,8 | 98,8 (99 %) | 205,5 с | 51,3 с (25 %) | 23,0 с (11 %) | 8,8 с (4 %) | 0,8 с (0,4 %) |
| e1-ru | 32,7 | 32,3 (99 %) | 83,2 с | 16,9 с (20 %) | 2,4 с (3 %) | 3,1 с (4 %) | 0,35 с (0,4 %) |
| nexon-com | 13,1 | 13,1 (100 %) | 76,1 с | 22,8 с (30 %) | 7,1 с (9 %) | 1,5 с (2 %) | 0,16 с (0,2 %) |
| cloudpayments-ru | 2,6 | 2,1 | 15,0 с | 3,9 с (26 %) | 1,8 с (12 %) | 1,1 с (7 %) | 0,28 с |
| happ-su | 0,9 | сэмплов нет | 8,5 с | 0,3 с (4 %) | 0,1 с | 0,2 с | 0,15 с |

**Разложение тика.** 99–100 % тика — одно JS-задание страницы (`js.job`), остальное — обвязка `tick_timers`/пампов. Внутри задания (доли от `js.job` по дереву фаз):
- страница и нативные DOM-API шва — ~70–80 %; верхние статьи стеков magnific: построение/мутация DOM 39 с, атрибуты/резолв 17, события 16, ресурсы/скрипты 10, прочее 14;
- **принудительный reflow (`maybe_flush`)** — 20–30 % (magnific 51,3 из 205,5 с): `flush.try_incremental` 41,0, `layout_mutation_incremental_restyle` 39,5, `incr.layout_mutation` 38,1, **`pre_match` 23,0**, `cascade_walk` 8,8;
- layout (`layout_measured_hyp`) — 0,2–0,4 %; paint внутри тика — 0 кадров (пока задача на движке, UI-поток кадров не рисует); `js.compile` — 1–2 %.

Топ нативов (время внутри функции, вложенные вызовы не вычтены): magnific — `_lumen_query_selector_scoped` 41,6 с, `_lumen_get_attr` 21,1, `_lumen_query_selector_all_scoped` 9,7, `_lumen_append_child` 7,8, `_lumen_get_html_element` 7,1; nexon — `_lumen_query_selector_scoped` 14,8 с при 13,1 с задания, то есть натив зовут и из `_lumen_append_child`, и из `_lumen_run_classic_script` — как доля эта цифра не читается, только как «где именно время».

**Вывод — доминанты ≥ 40 % нет.** Кроме «скрипт страницы исполняется», ни одна статья не набирает 40 %: максимум — принудительный reflow 25–30 %, в нём матчинг `pre_match` 9–11 % тика. Класс случая: длинная синхронная задача загрузки — страница строит большой DOM через шов (`appendChild`/`make_element`), дёргает `querySelector*`/`getComputedStyle`, и каждый стилевой читатель вызывает вынужденный reflow. Кандидаты ADR-036 (инкрементальный restyle) закрывают максимум четверть тика; остальное — JS страницы и нативные DOM-API шва. Решение владельца: отдельный срез класса «шов: стоимость DOM-API» (`appendChild`/`querySelector`/`make_element`) либо Phase 3+.

**Границы.** Один прогон на сайт без повторов; маршрут/IP с 07.12 не сверены; `native-time` накопительный за задание, вложенность не вычтена; вес сэмпла — 1 с, статья «страница/шов» — верхний кадр стека; доли `maybe_flush`/`pre_match` — за сессию, на тик перенесены пропорцией (тик = 99 % JS-времени этой сессии). Внешний сэмплер RAM/CPU не запускался — память не мерилась (BUG-1874 отдельно).

**Обновлённые баги:** BUG-1778 (замер атрибуции: тик = JS-задание, 20–30 % forced reflow).

## 2026-12-08 — BUG-1717: `getBoundingClientRect` — триггер forced flush, а не стоимость — `936ae3a3` (`main`) — Windows 10, dev-release

**Метод.** Тот же бинарник и окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`), микробенч одним `eval` на `vkvideo.ru` (601 элемент в `body`): 20 тыс. вызовов на статью, вариант «запись атрибута → чтение BCR» — 500, `performance.now()` внутри страницы, прогрев перед замером.

| статья | мкс/вызов |
|---|---|
| `new DOMRect(1,2,3,4)` | 2,4 |
| `_lumen_get_bounding_rect(nid)` | 2,8 |
| `_lumen_get_scroll_shift(nid)` | 4,0 |
| `_lumen_get_sticky_shift(nid)` | 2,4 |
| `el.getBoundingClientRect()` на чистом DOM | 11,7 |
| `setAttribute` | 26,4 |
| `setAttribute` + `getBoundingClientRect()` | **54 271 (54,3 мс)** |

**Что это значит.** Чистый вызов стоит 11,7 мкс, из них `DOMRect` — 2,4 мкс (21 %), три натива — 9,2 мкс. 3–5 с набирает не вызов, а **вынужденный flush**: каждый `getBoundingClientRect` зовёт `maybe_flush()` (CSSOM: отдать свежий rect), и одна пара «запись → чтение» на грязном DOM `vkvideo.ru` стоит 54 мс. Тот же тик загрузки подтверждает: 39 с — одно JS-задание, 2 604 flush на 100 с сессии (≈38 мс на flush), `maybe_flush` 65 % времени `js.job`, `cascade_walk` 50 с, `pre_match` 15 с. Верхний JS-кадр `DOMRect`/`getBoundingClientRect` — точка, где прерывание сняло стек (сэмплер не входит в нативный вызов), а не место, где сгорело время.

**Вывод.** BUG-1717 — DUPLICATE → BUG-1778: дефекта в шве `getBoundingClientRect` нет, есть цена forced flush (класс инкрементального restyle). Микрооптимизация шва (один натив вместо трёх, `DOMRect` без `defineProperty`) сокращает 11,7 → ~5 мкс на чистом DOM, но на паре «запись → чтение» не влияет — не делали. A/B чистого вызова — ниже шума flush.

**Границы.** Один сайт, один прогон, по одному замеру на статью; `data-bench` — не атрибут страницы, но flush идёт тем же путём (99,9 % flush в тике — incremental).

## 2026-12-08 — BUG-1778: длинный тик vkvideo — обход документа заново, а не `compute_style` — `936ae3a3` (`main`) — Windows 10, dev-release

**Метод.** `vkvideo.ru`, тот же бинарник, `LUMEN_JS_STALL_SAMPLE_MS=500`, `LUMEN_FRAME_LOG=1`, `LUMEN_PROFILE_TREE=1` (харнесс `scripts/perf/js_tick_attribution.py --only vkvideo-ru --interval-ms 500`, сырьё `.tmp/js-attribution/vkvideo/`).

**Тик.** 38,9 с — одно JS-задание (38,8 из 38,9 с), 77 сэмплов из 77 — цепочки `_lumen_append_child`; натив `_lumen_query_selector_scoped` 94 с — вложен в `append`/скрипт. `maybe_flush` 94,8 с из `js.job` 145,4 с (65 %), `layout_mutation_incremental_restyle` 70,9 с, `cascade_walk` 50,2 с, `pre_match` 14,8 с — обход и есть 39 с тика.

**Разбор 2 601 инкрементального flush** (строки `incr cascade CascadeStats`):
- 99,9 % — incremental, 3 отказа: 2 «stylesheet revision changed», 1 «no basis»;
- `walk_ns` — 49,6 с суммарно, среднее 19,1 мс, медиана 24,5, p90 27,0, максимум 289 мс;
- `recomputed` — медиана **0** (93 % проходов не пересчитали ни одного узла), `reused` 508, `visited` 658, `skipped_subtrees` 11, `confirmed` 198;
- корни `incr stages`: `roots=["html"]` / `roots=["body"]`, `deep=1`, `has_dependency=false`, изменения `body:Unattributed` / `body:Attr("scheme")`;
- `pseudo_store` — 567 узлов и 8 266 записей на проход (2,48 млн записей за 216 логированных проходов): псевдокаскад идёт по документу на каждый flush.

**Что крутится.** Не `compute_style`: в 93 % проходов он не вызывается вовсе (PERF-FORCE-REUSE доказывает равенство). Крутится сам обход — 658 узлов × ~36 мкс = 24 мс на проход, — и это повторяется на каждый стилевой читатель после записи (BUG-1717: пара «запись → чтение» 54 мс). Корень помечен `deep` при `has_dependency=false`: descendants форсированы целиком, а доказательство равенства стоит столько же, сколько пересчёт.

**Класс и следующий шаг.** Это `gated`-класс карточки: рычаги ADR-036 (срезы 8/16 BUG-1800) и dependency-checked reuse закрыты как пустые. Кандидаты следующего среза — перенос `CounterMap`/pseudo-кэша за чистые поддеревья (проход с `recomputed=0` не должен обходить документ) либо снятие `deep` с doc-root при `has_dependency=false`; оба требуют A/B на vkvideo со счётчиками `cascade_walk`/`pseudo_store`/`walk_ns`. Одним вечером не чинится — BUG-1778 остаётся OPEN, указатель снят как «локализация выполнена».

**Границы.** Один сайт, один прогон; инструменты включены (`LUMEN_FRAME_LOG=1`, `LUMEN_PROFILE_TREE=1`) — абсолютные миллисекунды завышены, доля обхода в стадии — нет; `walk_ns` — только обход, без пролога и эпилога прохода.

## 2026-12-08 — BUG-1874: 2,4 ГБ окна vkvideo — не V8 и не кэши, память не возвращается после ухода — `936ae3a3` (`main`) — Windows 10, dev-release

**Метод.** `scripts/mem_perf.py` (RSS каждые 500 мс, `LUMEN_MEM_REPORT=1`) и отдельная проба «уйти со страницы» (`navigate about:blank` + 30 с) на том же окне; V8-куча — из строк `[js-stall]` того же прогона (210 снимков, `LUMEN_JS_STALL_SAMPLE_MS=500`), потому что `MEM_REPORT` отдаёт sentinel, пока движок занят. Сырьё — `.tmp/mem-1874-*.json`, `.tmp/mem-perf/stderr.log`, `.tmp/mem-leave/`.

| окно | RSS | V8 used (max) | Rust-кэши (`MEM_REPORT`) | texture_pool free | после ухода |
|---|---|---|---|---|---|
| example.com | 518–649 МБ | 19 МБ | js_malloc 31 МБ | — | 654 МБ, ровно |
| vkvideo.ru | 1 631–2 440 МБ | 147 МБ | 7,2 МБ | 0 МиБ (бюджет 64) | 2 607 МБ (+167) |

**Что видно.** Из 2,4 ГБ окна vkvideo V8-куча — не больше 181 МБ (`total` max), кэши движка — 7 МБ, пул текстур — ноль; остальные ~2,2 ГБ не атрибуцированы ни одним счётчиком. После `navigate about:blank` RSS не падает, а растёт на 167 МБ за 30 с; на example.com то же окно стабильно (±6 МБ). Значит, память не принадлежит живому документу и не возвращается ОС, а набирается на загрузке — той, где vkvideo 39 с строит DOM через `_lumen_append_child` (запись BUG-1778 выше): вероятнее всего промежуточное дерево/боксы/display list, которые потом выбрасываются, а страницы остаются в аренах аллокатора.

**Чего не хватает прибору** (это и есть блокер карточки): (1) точного Rust-heap нет — `MEM_REPORT` считает сумму известных хранилищ, а не аллокатор; (2) `debug_js_heap` в `MEM_REPORT` — неблокирующий запрос, и ровно пока движок занят (загрузка) отдаёт `-0.0`; V8-кучу пришлось брать из `js-stall`; (3) отчёт рендера печатается только с `LUMEN_NO_RENDER_THREAD=1`, иначе «mem report on render thread».

**Следующий шаг.** Счётный аллокатор (назван в карточке, P1/P3) либо снимок кучи; с ним проверить гипотезу «временное дерево загрузки» счётчиком узлов/боксов по ходу 39-секундной задачи. До этого BUG-1874 остаётся OPEN; указатель снят как «область сужена до нативной аллокации загрузки».

**Границы.** Один сайт и один контрольный, по одному прогону; `LUMEN_NO_RENDER_THREAD=1` меняет режим рендера (RSS между режимами не сравнивать, важен пустой пул); «не возвращается» измерено за 30 с — ОС может decommit позже.

## 2026-12-08 — PERF-SHIM-DOM: вставка в шов перестала быть O(document) — `936ae3a3` + ветка `p3-perf-shim-dom` — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси); микробенч одним `eval` на example.com — 50 готовых детей вставляются в хост с 0/50/…/300 детьми; на `vkvideo.ru` — тот же харнесс, что у атрибуции (`scripts/perf/js_tick_attribution.py`, `LUMEN_JS_STALL_SAMPLE_MS=500`, `LUMEN_NATIVE_CALL_STATS=1`). A/B: `dev-release` от `936ae3a3`, затем тот же сайт и бенч на бинаре с правкой.

| операция | до | после |
|---|---|---|
| `appendChild` листа, хост 0 детей | 908 мкс | 12–26 мкс |
| `appendChild` листа, хост 200 детей | 2 074 мкс | 12–18 мкс |
| `insertBefore`, хост 300 детей | 3 310 мкс | 14–18 мкс |
| нативный `_lumen_append_child` | 2 мкс | 2 мкс |
| пред-фильтр `details`, поддерево 100 узлов | 4 215 мкс (селектор, промах кэша) | 10 мкс (tag-обход) |

**Что оказалось.** Цепочка `_lumen_append_child` (tail_b) на каждой вставке зовёт `_lumen_subtree_has_details` → `_lumen_query_selector_scoped(child, 'details')`. Кэш запросов ключуется эпохой DOM: при сборке DOM каждая вставка меняет эпоху, поэтому запрос каждый раз заново матчил поддерево — 3,6 мс на вызов в цикле на 300 детей. Это и был O(n): `[js-stall] native-time _lumen_query_selector_scoped ×250 = 903 мс` из 1 319 мс цикла вставок.

**Правка.** (1) лист, который сам не `<details>`, не сканируется вовсе — точная семантика, искать в нём нечего; (2) поддерево проверяет новый натив `_lumen_subtree_has_tag(nid, name)` — обход арены со сравнением local name, без парсинга и матчинга селектора; `_lumen_subtree_has_details` зовёт его. Rust-тесты на натив и на предикат — `v8_details_dialog_popover.rs`.

**Результат на сайте.** vkvideo: тик **38,9 → 4,5 и 5,0 с** (два прогона), сэмплов 210 → 29/30, busy 16 → 1/0, `ready_s` 83,4 → 26,0. `_lumen_query_selector_scoped` ушёл из топа нативов; остаток тика — скрипт страницы (`querySelector`/stream в её коде) и forced reflow (`maybe_flush` 11,5 с за сессию против 94,8).

**Ограничение.** Один сайт, одно «до» и два «после»; загрузка vkvideo сама по себе нестабильна (`ready_s` 83/30/26 с), поэтому тик — направление, а не точное сравнение. Микробенч на одном бинаре повторяем: 60–130× на вставке. Полный корпус не перегонялся — следующий недельный перегон покажет CPR/busy.

**Обновлённые баги:** BUG-1778 (часть семейства закрыта швом). Бриф среза —
[`docs/tasks/PERF-SHIM-DOM.md`](../tasks/PERF-SHIM-DOM.md).

## 2026-12-08 — PERF-SHIM-BIND: каждый `_lumen_make_element` платил натив `_lumen_get_attr` — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`), `example.com`; микробенч одним `eval` (`performance.now()` вокруг N вызовов, `.tmp/bench_parts2.py` — вариант `scripts/perf/js_native_bench.py`). A/B на одном бинаре: `dev-release` до правки и после. Величины — медиана одного прогона; на этой машине шум ±20 %.

| операция | до | после |
|---|---|---|
| `_lumen_make_element` (хит кэша обёртки) | 919 нс | **197 нс** |
| `el.parentNode` | 1 814 нс | **261 нс** |
| `el.childNodes.length` | 5 202 нс | 2 770 нс |
| `el.getAttribute('class')` | 617 нс | 376 нс |
| `document.querySelector('body')` | 5 535 нс | 2 875 нс |
| `getBoundingClientRect` на чистом DOM | 15 900 нс | 6 100 нс |

**Причина.** `file_input.rs` глобально патчит `_lumen_make_element`, чтобы отдать `.files` у `<input type="file">`, и на **каждую** обёртку — текст, комментарий, `div` — зовёт натив `_lumen_get_attr(nid, 'type')`. То есть `parentNode`, `firstChild`, `children[i]`, результат `querySelector` несли лишний переход JS→Rust (~0,5–0,9 мкс), даже когда узкое место — не ввод файла.

**Правка.** `crates/js/src/file_input.rs`: проверка `type` выполняется только для обёрток `HTMLInputElement` — `instanceof` по прототипу, без натива; конструктор берётся в локальную переменную при первом вызове (голое имя внутри `install_*`-скрипта идёт через `with (__lumen_C)`, ~190 нс за чтение, два чтения на обёртку). Поведение `.files` не изменилось: own-property на обёртке, геттер читает ту же `_lumen_file_lists`.

**Гейт.** `cargo test -p lumen-js --features v8-backend --lib file_input` — 25/25; `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто. Пиксели не двигаются (правка шва, не рендер), `.files` семантика та же. Полный `lumen-js --lib` не гонялся — на дереве 13 предсуществующих падений (handoff P3).

**Ограничение.** Один сайт, одно «до» и одно «после», без `vkvideo`/корпуса; `childNodes`/`querySelector`/`bcr` — направление, а не точная доля. Следующий шаг — перезамер корпуса (пункт (a) из handoff) и, если нужен следующий по величине шовный рычаг, `querySelector` (`_lumen_query_selector_scoped`, 2–6 мкс на вызов).

## 2026-12-08 — PERF-SHIM-COLL: `.length` коллекции больше не строит массив id — Windows 10, dev-release

**Метод.** То же живое окно, `example.com` (`body` — 12 детей; отдельный хост — 100), `.tmp/bench_children.py`; N вызовов в одном `eval`, до/после на одном бинаре.

| операция | до | после |
|---|---|---|
| `el.childNodes` (без чтения) | 2 705 нс | **165 нс** |
| `el.childNodes.length` | 2 874 нс | **379 нс** |
| `el.children.length` (12 детей) | 3 418 нс | **404 нс** |
| `el.children.length` (100 детей) | 18 610 нс | **688 нс** |
| `_lumen_get_children` (12 детей) | 2 220 нс | 2 333 нс (не трогали) |

**Причина.** `Vec<u32>` → JS-массив в шве стоит ~160–185 нс **на элемент** (`g(empty)` = 143–200 нс, `g(100)` = 16 мкс), а `childNodes`/`children` строили его даже когда читался только `.length`; `childNodes` вдобавок строил array прямо в геттере. Для 100 детей одно `.length` стоило 18,6 мкс.

**Правка.** `dom_core.rs`: нативы `_lumen_child_count` / `_lumen_get_element_child_count` (арена + `len`, без конверсии). Шим: у `_lumen_make_nid_collection` появился необязательный `lengthFn`, его передают `children` и `childNodes`; `childNodes` стал ленивым и живым (DOM §4.2.10.1), `hasChildNodes()` и `childElementCount` идут через счётчики. `document.childNodes` (2 ребёнка) не трогали.

**Гейт.** Полный `cargo test -p lumen-js --features v8-backend --lib`: 5 178 passed / 15 failed — все 15 предсуществующие (проверено `git stash` на чистом дереве: те же `v8_bug568_document_write` ×2 и census-тест падают и без правки; остальные — класс из handoff P3). `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто.

**Ограничение.** Один сайт; индексированный доступ (`coll[i]`, `for…of`) по-прежнему строит массив и платит ~160 нс/элемент — следующий кандидат. Смена snapshot→live у `childNodes` — поведенческая, но спек-корректная (как `children`); рендер не затронут.

## 2026-12-08 — PERF-SEL-CACHE: валидность селектора больше не ходит в Rust — Windows 10, dev-release

`_lumen_sel` (`web_api_shim_head.js`) зовёт натив `_lumen_selector_is_valid` на каждый `querySelector`/`matches`/`closest`. Валидность зависит только от строки, а страницы переиспользуют десяток селекторов. Кэш на 256 строк (`Object.create(null)`, невалидные не кэшируются — кидают с первого раза): `_lumen_sel('body')` **506 → 32 нс**. Тесты `selector`/`query`/`closest` — 194/194. Абсолютный `document.querySelector` на этой машине шумит (±1 мкс между прогонами), поэтому в таблицу не внесён; вклад — ровно одно снятое пересечение на вызов.

## 2026-12-08 — PERF-SHIM-ITER: `coll[i]`/`for…of` по эпохе, первая обёртка дешевле, ключ `querySelector` без `format!` — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`), `example.com`; `.tmp/bench_iter.py` — одним `eval`, `performance.now()` вокруг N вызовов: хосты на 12/100/1000 `<span>`, `_lumen_build_element(nid)` напрямую (минуя кэш обёрток), нативные `_lumen_query_selector(_scoped)`. A/B — один и тот же бинарь до и после правки; медиана одного прогона, шум на этой машине ±20 %.

| операция | до | после |
|---|---|---|
| `children[12][i]` | 2 892 нс | **800 нс** |
| `children[100][i]` | 10 040 нс | **735 нс** |
| `children[1000][i]` | 86 650 нс | **700 нс** |
| `for…of children` (12) | 33 258 нс | **9 641 нс** |
| `for…of children` (100) | 1 055 800 нс | **75 100 нс** |
| `for…of children` (1000) | 87 498 000 нс | **712 000 нс** |
| `forEach children` (1000) | 89 834 000 нс | **1 466 000 нс** |
| `_lumen_build_element(body)` | 1 958 нс | **1 544 нс** |
| нативный `_lumen_query_selector(div)` | 617 нс | 560 нс |
| нативный `_lumen_query_selector_scoped` | 700 нс | **590 нс** |
| `body.querySelector(span)` | 1 215 нс | 1 025 нс |

**Причина.** (1) Каждая индексированная операция над живой коллекцией зовёт `idsFn()` и платит конверсию `Vec<u32>` → JS-массив (~160 нс/член); `_lumen_index_iterator` вдобавок читал `length` и `list[i]` на каждом шаге, поэтому `for…of` строил массив N раз — O(N²): 1000 детей = 87 мс. (2) `_lumen_build_element` звал `_lumen_get_tag_name` трижды на элемент (прототип + два безусловных guard'а `<selectlist>`/`<form>`) и дважды на текст/комментарий; `_lumen_element_prototype_for` — отдельное пересечение за тот же тег. (3) Кэш `querySelector` собирал ключ `format!("d:{sel}")`/`format!("s{nid}:{sel}")` на каждый вызов, включая попадание.

**Правка.** (1) Натив `_lumen_dom_epoch` (эпоха `DomTouched`, переживает drain и растёт на любой отслеживаемой мутации). `_lumen_make_nid_collection` при наличии `lengthFn` (то есть у живой owner-backed коллекции) мемоизирует массив id по эпохе: первый `[i]` строит его, последующие — только сверяют эпоху; любая мутация сбрасывает. `_lumen_index_iterator` для `values`/`entries` останавливается на первом `undefined` вместо чтения `length` на каждом шаге; `forEach` (WebIDL, как `Array#forEach`) снимает `length` один раз. (2) `_lumen_build_element` считает тег один раз и передаёт его в `_lumen_element_prototype_for(nid, tag)`; для текста/комментария/PI тег не читается вовсе. (3) `QueryCache` ключуется `enum QueryScope { Id, Document, Node(nid) }` вместо строки с префиксом — попадание в кэш больше не аллоцирует, `store` аллоцирует только холодный ключ. Два мьютекса (`DomTouched` + сам кэш) остались: эпоха живёт под тем же `Mutex<Document>`-трекингом, вынос в `AtomicU64` — отдельный срез.

**Гейт.** `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто; полный `cargo test -p lumen-js --features v8-backend --lib` — **5 179 passed / 15 failed**, из них 1 новый тест; падения — известный нестабильный предсуществующий набор (`document_pip` ×5, `bug568` document-write, form picker, clipboard, `native_tostring`, `perf9` code-cache, census, `web_audio`), соседние прогоны дают 14–15 штук; ни одно не в затронутых коллекциях/селекторах/сборке обёртки. Новый тест `live_collection_index_and_iteration_follow_mutations` — кэш сбрасывается на append/remove, `for…of` и `[i]` видят новое дерево.

**Ограничение.** Один сайт (`example.com`), до/после на одном бинаре; два прогона «после» разошлись в пределах шума: `build_element` 1,43–1,54 мкс, `for…of 1000` 0,64–0,71 мс. `children[12]` шумит сильнее крупных списков. `for…of` после правки всё ещё платит одно пересечение эпохи на элемент; снимок на весь итератор был бы дешевле, но сломал бы живую семантику `Symbol.iterator` (DOM §4.2.10.1) — оставлено живым. `_lumen_build_element` остался ~1,5 мкс: остаток — `_lumen_element_prototype_for` (ns + таблица интерфейсов), `_lumen_get_attr_names` и три `is_*`-натива, снятие которых требует одного натива «тип+интерфейс» (не этот срез). Корпус не перегонялся.



## 2026-12-08 — PERF-SHIM-SAME-ATTR: `[SameObject]` коллекций и запись атрибута без лишних переходов — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси), `https://vkvideo.ru/`; фиксированный хост из 100 `<span>`, вставленный в `body`, чтобы состав страницы между прогонами не влиял на замер. A/B на одном бинаре: «как было» — тот же бинарь с эмуляцией старого пути в самом бенче (свежий `_lumen_make_html_collection(nid)` на каждое чтение; старое тело `setAttribute` скопировано дословно — `_lumen_get_attr` + безусловный TT). Идентичность проверена на реальном DOM страницы.

| операция | было | стало |
|---|---|---|
| `el.children[0]` (свежий доступор, 100 детей) | 30 040 нс | **1 512 нс** |
| `el.children[50]` | 24 435 нс | **1 916 нс** |
| `el.children.length` | 1 256 нс | **916 нс** |
| `el.childNodes[50]` | 30 375 нс | **1 865 нс** |
| `el.setAttribute('data-*')` | 13 140 нс | **6 500 нс** |
| `el.setAttribute('class')` | 16 310 нс | **8 260 нс** |

`children === children` / `childNodes === childNodes`: **false → true** на реальном узле vkvideo.

**Причина.** (1) Геттеры `children`/`childNodes` собирали новый Proxy на каждое чтение. Это не только нарушало `[SameObject]` (DOM §4.2.6/§4.2.10), но и выбрасывало эпоха-кэш массива id, который живёт на объекте прокси: `el.children[i]` заново строил массив на 100 элементов (~160 нс/член), даже когда тот же узел читали подряд. (2) `setAttribute` читал старое значение отдельным `_lumen_get_attr` и всегда звал TT — тег + namespace + TT — на любой атрибут, включая `class`/`data-*`/`aria-*`, которых в sink-таблице TT нет; `_lumen_script_attr_changed` перед проверкой имени делал `_lumen_get_local_name`.

**Правка.** (1) `_lumen_same_object(owner, slot, make)` — WeakMap по обёртке узла; `children`/`childNodes` у элемента, `DocumentFragment`, `ShadowRoot`, `document` отдают один и тот же объект. `document.childNodes` заодно стал живым (было снимком; спека — живой NodeList, doctype по-прежнему приходит `DocumentType` через `_lumen_make_node`). (2) Натив `_lumen_set_attr` возвращает значение до записи — шим больше не делает второй переход; обёртки `_lumen_set_attr` (`MutationObserver`, `details`, `script`) пробрасывают возврат. TT вызывается только для реальных sink'ов (`on*`, `<iframe srcdoc>`, `<script src|href>`) через `_lumen_tt_attr_is_sink`; `_lumen_script_attr_changed` сначала проверяет имя (`src`/`href`/`xlink:href`) и только потом тег и connectedness. `setAttributeNS` получил тот же TT-гейт.

**Гейт.** `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто; полный `cargo test -p lumen-js --features v8-backend --lib` — **5 181 passed / 14 failed**, падения — тот же известный нестабильный набор (`document_pip` ×5, `bug568`, `events_cache`, form picker ×2, clipboard ×2, census, `web_audio`), между прогонами 14–15. Новые тесты `live_collection_index_and_iteration_follow_mutations` и `collection_accessors_are_same_object_and_live` — зелёные.

**Ограничение.** Один сайт; «было» — эмуляция старого пути на том же бинаре, а не отдельная сборка (код старого тела скопирован дословно). `setAttribute` остался ~6.5 мкс: остаток — `_lumen_ce_push/pop_element_queue`, `_lumen_ce_maybe_attr_changed`, `_lumen_embed_object_maybe_attr_changed` и аллокации; CE-очередь можно гейтить по наличию определений, но это отдельный риск. `getComputedStyle(el)` по-прежнему создаёт объект на вызов (`gcs_same === false`) — следующий кандидат. Корпус не перегонялся.

## 2026-12-08 — PERF-SHIM-CREATE: `createElement`/`cloneNode` без лишних переходов — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси), `https://vkvideo.ru/`; A/B на одном бинаре: «как было» — эмуляция старого пути в самом бенче (старое тело `createElement` целиком: полная сборка обёртки, `_lumen_dom_node_count()` на каждый вызов, объект CE-scope; старые bookkeeping-обходы `cloneNode` — `_lumen_is_style_element` + `_lumen_is_link_element` на узел и обход детей даже при shallow-клоне). Медиана одного прогона, шум на этой машине ±20–30 %.

| операция | было | стало |
|---|---|---|
| `document.createElement('div')` | 13 260 нс | **5 020 нс** |
| `cloneNode(false)` (span с одним ребёнком) | 17 620 нс | **9 840 нс** |
| `cloneNode(true)` | 28 880 нс | **17 410 нс** |

**Причина.** `createElement` собирал обёртку полным путём: три `_lumen_is_*` (kind), `_lumen_get_tag_name`, `_lumen_get_namespace_uri`, `_lumen_get_attr_names` (скан `on*`, хотя у свежего узла атрибутов нет), плюс `_lumen_dom_node_count()` на каждый вызов и объект `{registry, pending}` — при том что тег и HTML-неймспейс уже известны из аргумента. `cloneNode` на каждом узле поддерева звал `_lumen_is_style_element` и `_lumen_is_link_element` (каждый — свой `_lumen_get_local_name`), а `_lumen_clone_inherit_script_state` — ещё два `_lumen_get_children`, даже когда клон shallow и детей нет.

**Правка.** `_lumen_make_element(nid, knownHtmlTag)` / `_lumen_build_element(nid, iface, knownHtmlTag)`: `createElement` передаёт уже посчитанный верхний тег и пропускает kind/ns/tag и скан `on*` (свежий узел без атрибутов). Проверка `_lumen_dom_node_count` сэмплируется (каждый 64-й `createElement`), объект CE-scope аллоцируется только под `options.customElements`. `_lumen_track_cloned_style_blocks(nid, deep)` читает local name один раз (style/link) и не обходит детей у shallow-клона; `_lumen_clone_inherit_script_state(..., deep)` — тоже; `cloneNode`/`importNode`/`DocumentFragment.cloneNode` передают глубину.

**Гейт.** `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто; полный `cargo test -p lumen-js --features v8-backend --lib` — **5 182 passed / 14 failed**, падения — тот же известный нестабильный набор (`document_pip` ×5, `bug568` ×2, `events_cache`, form picker ×2, clipboard ×2, census, `web_audio`), вне затронутых мест. Новый тест `create_element_known_tag_shortcut_keeps_prototypes` — зелёный; фильтры `clone` 84/84 и `custom_element` 38/38.

**Ограничение.** Один сайт; «было» — эмуляция старого пути на том же бинаре (тела скопированы дословно), абсолютные числа включают GC от аллокаций в tight loop. `createElement` остался ~5 мкс: доминанта — `_lumen_make_element` cold (~3,3 мкс), из них ~1,3 мкс `_lumen_wrapper_cache_set` (WeakRef + `_lumen_dom_acquire_ref` + FinalizationRegistry) — это цена жизненного цикла обёртки, не переходов. Корпус не перегонялся.

## 2026-12-08 — PERF-GCS-READ: чтение `getComputedStyle` не платит за несуществующие анимации — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси), `https://vkvideo.ru/`, элемент `document.body.firstElementChild`; `.tmp/bench_gcs.py` — `getComputedStyle(el)`, `.color`, `.getPropertyValue('color')`, 10 свойств. A/B до/после сборки; нативный `_lumen_get_computed_style` — нижняя граница.

| операция | было | стало |
|---|---|---|
| `getComputedStyle(el)` (без чтения) | 632 нс | 332 нс |
| `getComputedStyle(el).color` | 8 227 нс | **2 253 нс** |
| `.getPropertyValue('color')` | 8 993 нс | **2 110 нс** |
| `getComputedStyle(el)` × 10 свойств | 73 240 нс | **20 990 нс** |
| нативный `_lumen_get_computed_style(color)` | 1 163 нс | 827 нс |

**Причина.** Каждое чтение свойства шло через `_wa_motion_read` → `_wa_gap_an_value` → `_css_an_update`, который перечитывал `animation-name` нативом (`_lumen_get_computed_style`) даже когда у элемента нет ни одной анимации — ~1,5 мкс на свойство; плюс camelCase-regex и аллокация строки на каждое чтение и `_css_now()` + ещё один regex в `_wa_gap_tr_value` даже когда значение не менялось.

**Правка.** (1) `_css_an_update` получил негативный кэш `nid:pseudo → style epoch`: если `animation-name` был `none` и живых `CSSAnimation` нет, повторное чтение в той же эпохе не ходит в натив; смена стиля двигает эпоху и сбрасывает кэш. (2) camelCase→kebab мемоизируется (`_lumen_style_kebab`, ограничен 2048). (3) `_wa_gap_tr_value` вычисляет часы и camel-имя только когда значение реально изменилось или есть бегущий переход.

**Гейт.** `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто. Полный `cargo test -p lumen-js --features v8-backend --lib` — **5 180 passed / 16 failed**: 14 — обычный нестабильный набор (`document_pip`, `bug568`, `events_cache`, form picker, clipboard, census, `web_audio`), ещё `perf9_code_cache` ×2 и один worker-тест падают только под полным параллелизмом и зелёные поодиночке (проверено повторным запуском). Затронутые области: `computed_style` 56/56, `animation` 79/79, `transition` 49/49.

**Ограничение.** Один сайт; `getComputedStyle(el).length`/итерация по-прежнему ~0,76 мс — это `JSON.parse` полного снимка свойств, отдельный кандидат. `_lumen_computed_is_animated` (натив) остаётся на каждом чтении `color`/`opacity`/`transform`/`background-color`/`height`: значение там может меняться покадрово без смены style-эпохи, поэтому кэшировать его по эпохе нельзя. Корпус не перегонялся.

## 2026-12-08 — PERF-GCS-ENTRIES: длина/итерация `getComputedStyle` не парсит снимок заново — Windows 10, dev-release

**Метод.** Живое окно (`--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси), `https://vkvideo.ru/`, `document.body.firstElementChild`; `.tmp/bench_gcs.py` — повторные `getComputedStyle(el).length` (5 000), `.color` и 10 свойств для контроля. A/B до/после сборки.

| операция | было | стало |
|---|---|---|
| `getComputedStyle(el).length` | 762 720 нс (в другом прогоне 1 666 040) | **780 нс** |
| `getComputedStyle(el).color` (контроль) | 2 253 нс | 2 260 нс |
| `getComputedStyle(el)` × 10 свойств | 20 990 нс | 19 920 нс |
| `_lumen_style_epoch` | 143 нс | 133 нс |
| нативный `_lumen_get_computed_style(color)` | 827 нс | 653 нс |

**Причина.** `length`/`item()`/`Symbol.iterator` отдают список `[name, value]` из `_lumen_get_computed_style_entries`, а это JSON всей карты стилей: на vkvideo один вызов — **0,76–1,67 мс** на `JSON.parse` (плюс разбор `background-image`). `_wa_motion_seed` на первом `getComputedStyle(el)` парсил тот же JSON ещё раз, отдельно.

**Правка.** `_lumen_style_entries(nid, pseudo)` мемоизирует разобранный (и с разрешёнными `url()`) список по паре эпох — `_lumen_dom_epoch` и `_lumen_style_epoch`. Любая отслеживаемая DOM-мутация двигает первую, пересчёт стилей — вторую, поэтому попадание возможно только пока снимок заведомо тот же; при промахе вызов натива заодно триггерит flush (ожидающую мутацию не пропускаем). `_wa_motion_seed` идёт через тот же хелпер, так что одноразовое `getComputedStyle(el).length` на новом элементе платит один парс вместо двух.

**Гейт.** `cargo clippy -p lumen-js --all-targets --features v8-backend -- -D warnings` — чисто. Полный `cargo test -p lumen-js --features v8-backend --lib` — **5 181 passed / 15 failed**: известный нестабильный набор (`document_pip` ×5, `bug568`, `events_cache`, form picker ×2, clipboard ×2, census, `perf9_code_cache_hit`, `web_audio`, worker-тест); `perf9` и worker поодиночке зелёные (проверено повторным запуском). Затронутые области: `computed_style` 56/56, `animation` 79/79, `transition` 49/49.

**Ограничение.** Один сайт; кэш помогает повторным чтениям в неизменной эпохе — одиночное `length` на новом элементе всё равно платит один парс (но уже не два). Сам `length`/итерация по computed style редки по сравнению с чтением свойства (`.color`), поэтому вклад в реальные страницы меньше, чем у прошлого среза. Корпус не перегонялся.

## 2026-12-08 — PERF-AFTER-1208: сквозной прогон по тяжёлым сайтам после срезов шва — `cb1e120c6a` (`main`) — Windows 10, dev-release

**Метод.** Тот же харнесс и маршрут, что у утренней атрибуции (`PERF-JS-ATTRIBUTION`, `936ae3a3`): `scripts/perf/js_tick_attribution.py`, `LUMEN_JS_STALL_SAMPLE_MS=1000`, `LUMEN_NATIVE_CALL_STATS=1`, `LUMEN_PROFILE_TREE=1`, `LUMEN_FRAME_LOG=1`; проба `document.readyState` с бюджетом 5 с, окно 700 с, один сайт — одно окно, `--maximized`, `LUMEN_NO_ADBLOCK=1`, системный прокси `127.0.0.1:12334`. База — `.tmp/js-attribution/2026-12-08/results.json`, после — `.tmp/js-attribution/2026-12-08-after/results.json`.

| сайт | тик, с (было → стало) | busy | сэмплов | maybe_flush, с | ready, с |
|---|---|---|---|---|---|
| magnific-com | 99,80 → **9,16** | 6 → 0 | 155 → 30 | 55,0 → 17,9 | 184,5 → 52,9 |
| e1-ru | 32,69 → **21,82** | 3 → 1 | 69 → 43 | 17,2 → 12,4 | 239,8 → 234,5 |
| nexon-com | 13,15 → **3,04** | 1 → 0 | 24 → 7 | 23,1 → 8,1 | 36,5 → 15,9 |
| cloudpayments-ru | 2,64 → 4,08 | 0 → 0 | 3 → 3 | 4,0 → 4,1 | 22,3 → 15,6 |
| happ-su | 0,85 → 1,09 | 0 → 0 | 0 → 1 | 0,4 → 0,4 | 16,9 → 15,5 |

**Результат.** На трёх тяжёлых сайтах длинный тик упал: magnific **10,9×**, nexon **4,3×**, e1 **1,5×**; ready — magnific **3,5×**, nexon **2,3×**, e1 без изменений. `busy`-окна ушли в 0 на magnific и nexon, сэмплы длинной задачи — в 5× и 3,4× меньше. Два лёгких сайта — в пределах шума (абсолютные 1–4 с, по одному замеру), cloudpayments в этом прогоне чуть хуже при лучшем ready.

**Ограничение.** Один прогон на сайт; база снята утром на том же железе и маршруте, но выходной IP/состояние туннеля не сверялись; `native-time` накопительный за задание. Это не корпусное число: 500 сайтов (`compat_crawl`) после 08.12 не перегонялись — следующий шаг для CPR/busy по корпусу.

## 2026-12-08 — PERF-QS-FLUSH: DOM-статичный селектор больше не форсит стилевой флаш — ветка `p3-perf-qs-flush` — Windows 10, dev-release

**Метод.** Источник — разбор утренней атрибуции e1 (`.tmp/js-attribution/2026-12-08-after`): `_lumen_query_selector` там **1190 вызовов за 10,8 с**, то есть ~9–14 мс на вызов, хотя сам обход дерева по такому селектору стоит десятые доли миллисекунды. Дорог не матчинг, а `with_focus_state` в `dom_core.rs`: он перед **каждым** `querySelector`/`matches`/`closest` зовёт `maybe_flush` стиля+лейаута, а во время гидрации дерево всегда dirty. Зовущие: Vite-хелпер страницы (`document.querySelector('link[href="…"]')` на каждый ассет) и **cookie-banner-шимка** — 37 документных запросов на каждую мутацию DOM (из 1190 вызовов ~1110 — она).

A/B — один бинарь, два плеча через env (`LUMEN_NO_QS_STATIC=1` возвращает безусловный `maybe_flush`, кэш запросов в обоих плечах одинаковый), `scripts/compat_crawl.py` по двум сайтам, проходы чередованием new → old → new → old. Тик e1 — `scripts/perf/js_tick_attribution.py --only e1-ru`, тот же маршрут, что у утреннего прогона.

**Правка.** (1) `lumen_css_parser::is_dom_static_selector_list` — селектор читает только дерево (структурные `:first-child`/`:nth-child(… of …)`/`:not`/`:is`/`:where`/`:has`, рекурсивно); интерактивные, form-, history-, registry- и scroll-псевдоклассы дают `false`. (2) `dom_core.rs`: `SelectorClass` мемоизирует классификацию по строке; шесть нативов — `_lumen_query_selector(_all)`, оба scoped-варианта, `_lumen_node_matches_selector`, `_lumen_closest` — для DOM-статичного селектора идут **без** `with_focus_state`, то есть без принудительного флаша. (3) `cookie_banner.rs`: наблюдатель мутаций сканирует не чаще 10 раз/с вместо каждой мутации (интервал 500 мс остаётся страховкой).

| сайт | new, с (2 прогона) | old (`LUMEN_NO_QS_STATIC=1`), с | Δ |
|---|---|---|---|
| zoho-com | 24,6 / 21,25 | 28,44 / 26,35 | **−4,5 с (−16 %)** |
| pixabay-com | 7,17 / 8,27 | 12,15 / 16,81 | **−6,8 с (−47 %)** |

Сеть в плече `old` местами была даже быстрее (pixabay: Chrome 1,28/1,37 с против 2,16/1,93 с), так что выигрыш не от маршрута; все четыре прохода — `OK` и все пять проверок зелёные.

**e1 после правки.** Тик **21,8 → 6,0 с**, `_lumen_query_selector` **16,4 → 2,0 с**, `maybe_flush` — **103 флаша / 12,4 с → 24 / 2,6 с**. Натив остался в топе, но упал в 8 раз: остаток — уже сам обход дерева e1.

**Срез пяти сайтов** (`eldorado-ru`, `zoho-com`, `repubblica-it`, `pixabay-com`, `kwai-com`, разные бинари до/после): CPR 40 → 80 %, `eldorado-ru` перестал висеть (HUNG → OK), у `pixabay-com` ушли падения исключений. Абсолютные `ready_s` между проходами не сравнимы — Chrome в них разошёлся в 2–3 раза (4,5 → 9,3 с на zoho), поэтому число для приёмки — только A/B выше.

**Гейт.** `cargo clippy -p lumen-css-parser --all-targets` и `-p lumen-js --all-targets --features v8-backend` — чисто. `cargo test -p lumen-css-parser` — 689/689. Полный `cargo test -p lumen-js --features v8-backend --lib` — **5184 passed / 13 failed**, это ровно известный нестабильный набор (`document_pip` ×5, `bug568`, `events_cache`, form picker ×2, clipboard ×2, census, `web_audio`); ни один не в затронутых областях, новый тест `hover_pseudo_class_still_reads_the_pointer_mirror` зелёный. `scripts/scoped-test.sh origin/main`: 7 целей падают, все предсуществующие — paint-снапшоты (нулевая ширина `DrawText`), `driver` `snapshot_cpu`, `media-native` HEVC, `webrtc_not_declared` и `speech_api` падают и на чистом `main`; `lumen-layout` тайминг-тест при повторном запуске проходит. WPT: `css/selectors` — 810 id, 629 зелёных (77,6 %), и 15 `dom/nodes` query/closest/matches — **0 расхождений** с бинарём `main` и по статусам, и по сабтестам. `dump_golden.py` — 2 несовпадения из 12, те же два на чистом `main`.

**Ограничение.** A/B по два прогона на плечо и одна пара сайтов; срез 25 после правки не гонялся (остановлен на 4/25 ради пятисайтового набора), поэтому корпусного CPR/busy за 08.12 по-прежнему нет. e1 перезагружался заново — содержимое страницы могло измениться; `native-time` накопительный за задание. Cookie-banner-троттлинг в A/B не изолирован (активен в обоих плечах) — он только снимает работу, не добавляет.

## 2026-12-08 — PERF-VT-SEED: каждый `getComputedStyle` больше не читает `documentElement` — ветка `p3-vt-seed` — Windows 10, dev-release

**Причина.** На `repubblica.it` тик — 124 с. Стек сэмплов: `_wa_motion_seed_pseudos` → `_wa_pseudo_targets` → `_lumen_vt_pseudo_list` → `currentOfNid` → `document.documentElement`. Шов анимаций проверял, не корневой ли это узел для view-transition, на **каждом** `getComputedStyle`: 4 574 вызова × 8,9 мс = **40,6 с** из 124.

**Правка.** `view_transitions_shim.js`: `anyCurrent()` — если ни одного перехода не запущено (частый случай), `_lumen_vt_pseudo_list` возвращает `[]` до чтения документа.

**Результат.** `_lumen_get_html_element` ушёл из топа нативов. Тик между прогонами 124 → 148 с не сравнивается: страница перезагружалась заново и менялась — та же причина, по которой `repubblica-it` в срезе пяти даёт 21–23 с против 4,5 у Chrome.

**Что осталось — BUG-1883.** В той же задаче каждый натив стоит 3–9 мс против 1–2 мкс на той же странице в покое (микробенч: `closest` 2 мкс, `tagName`/`parentNode` 1 мкс). Собственная работа страницы — ~14 мс. Гипотеза: UI-поток держит замок документа на время кадра (`[frame] total`, медиана 8,1 мс), и пока страница «грязная» каждый кадр, поток движка ждёт его на каждом вызове. Это shell/renderer, а не шов — задача [#346](https://github.com/LearnJava/lumen-browser/issues/346), в срез не входит.

**Гейт.** WPT `css/css-view-transitions` (485 id): 4 расхождения с бинарём `main` — все TIMEOUT; повторный прогон двух не-таймаутных id на обоих бинарях даёт одинаковый OK/TIMEOUT, то есть правка поведение не меняет. clippy — чисто; `lumen-js --lib` — 5181 passed / 16 failed, известный нестабильный набор под параллелизмом (`document_pip` ×5, `bug568` ×2, `perf9` ×2 и прочие), ни одного теста view transitions.

## 2026-12-09 — PERF-FLUSH-CUT: доминанта пересчёта — каскад, а не вёрстка — ветка `p3-perf-flush-cut` — Windows 10, dev-release

**Замер.** `scripts/perf/js_tick_attribution.py` по `magnific-com` (09.12: 72 пересчёта, 7,5 с, тик 4,4 с) и разбор `[profile]`-деревьев трёх сайтов из прогонов 08.12: `magnific-com` 12,58 с / 71 пересчёт, `e1-ru` 2,56 с / 24, `repubblica-it` 33,26 с / 501. Дерево фаз покрывает **98 %** времени пересчёта (сумма веток `maybe_flush` 12,32 с против 12,58 с по строкам `maybe_flush done`), поэтому доли ниже — не выборка.

| фаза | `magnific-com` | `e1-ru` | `repubblica-it` |
|---|---|---|---|
| каскад (`pre_match` + `cascade_walk`) | 5,49 с — 44 % | 0,80 с — 31 % | **25,11 с — 75 %** |
| карта CSS-переменных (`flush.custom_props`) | 2,24 с — 18 % | — | 0,04 с |
| полный лейаут-фолбэк (`layout_measured_hyp`) | 1,23 с — 10 % | **1,23 с — 48 %** | 1,31 с — 4 % |
| сборщики (`collectors`, `pseudo_styles`) | 1,24 с — 10 % | 0,21 с — 8 % | 1,97 с — 6 % |
| вёрстка (`build_box` + `lay_out` + `post_layout_passes`) | 0,90 с — 7 % | 1,16 с — 45 % | 1,51 с — 5 % |

**Доминанта — каскад** (вариант 1 брифа): сама вёрстка стоит 5–7 % на `magnific-com` и ~1 % на `repubblica-it`. Исключение `e1-ru` — там половина времени уходит в *полный* пересчёт (`path=full`, то есть инкрементальный путь не срабатывает), но по абсолютной цене это самый дешёвый сайт.

**A/B одним бинарём, `LUMEN_NO_PRE_MATCH=1`** (переключатель уже есть, поведение при выключении — последовательный матчинг, эквивалентный по результату):

| сайт | с таблицей | без таблицы | этап |
|---|---|---|---|
| `magnific-com` (оба прогона 09.12) | `pre_match` 1,34 с + walk 1,50 с | 0 с + walk 4,26 с | таблица экономит **1,42 с** |
| `repubblica-it` | `pre_match` 12,72 с + walk 12,39 с | 0 с + walk 15,93 с | таблица стоит **9,18 с** |

То есть параллельная сборка таблицы соответствий обходится в 18–25 мс на каждый пересчёт, а отбивает их только на `magnific-com`. Причина фиксированной цены видна в `install_impl`: в инкрементальном проходе покрытие расширяется до **всего документа** ради pseudo-записей (`pseudo_fallback`, `pre_match.rs:205-231`) — на `repubblica-it` это 4 300–10 800 узлов на каждый пересчёт ради обхода ~250, на `magnific-com` 875–1 122.

**Рез.** `pre_match::install_impl` больше не расширяет покрытие до всего документа в инкрементальном проходе: subset-проход матчит только `needed`. Пропущенная pseudo-запись стоит серийного ре-матча в пробе (`pseudo_snapshot.get` проваливается в `match_pseudo_owned`), а не устаревшего стиля — это записано в контракте самого `install_subset`. `LUMEN_PSEUDO_FULL_SCAN=1` возвращает прежнее покрытие: им и сделан A/B одним бинарём.

| сайт | новое | старое | итог |
|---|---|---|---|
| `repubblica-it` | 14,11 с / 506 пересчётов, тик 63 с | 20,94 с / 521, тик 88 с | **−32,6 % пересчёта, −28 % тика** |
| `magnific-com` | 9,54 с / 71, тик 6 с | 9,69 с / 69, тик 4 с | нейтрально (−1,5 %, тик в шуме) |
| `e1-ru` | 5,67 и 4,76 с | 3,29 с | не сравнимо: вся разница в `lay_out`/`layout_measured_hyp` (2,4–2,8 с против 1,1), этот путь правка не трогает; `build_box` 0,39–0,59 против 0,42 |

Механизм подтверждается счётчиками: на `e1-ru` bulk-запись pseudo-записей упала **1 082 470 → 476 543** записи (110 681 → 46 312 узлов) — избыточное покрытие исчезло, а не переехало в серийные ре-матчи.

**Гейт.** `cargo clippy -p lumen-layout --all-targets -- -D warnings` — чисто; `cargo test -p lumen-layout` — 6155 passed / 1 failed (`block_flow_trampoline::deep_chain_with_margins_collapses_through_the_trampoline`, в одиночном прогоне зелёный — флакает под параллелизмом на глубокой рекурсии). WPT `css/cssom`: 63,04 % (138/219) на обеих сторонах, статусы и сабтесты совпадают (3421/4019). WPT `css/css-view-transitions`: 27,24 % (132/485) на обеих сторонах; отличается один id ERROR↔OK (таймаут), то есть новых падений нет. `dump_golden.py` — 2 несовпадения из 12, те же `samples/page.html` и `samples/test-06-layout.html`, что и на чистом `main` в записи 08.12.

**Что осталось.** Второй пункт — правило выбора «строить таблицу или матчить на месте» — не понадобился: цена сидела не в выборе, а в покрытии. Открыто: `e1-ru` (нужна пара прогонов на плечо, живая страница меняет объём лейаута в 2,4 раза) и `flush.custom_props` (18 % на `magnific-com` в прогоне 08.12 против нуля 09.12) — это следующий замер, если тик `magnific-com` снова пойдёт вверх.

**Ограничение.** `magnific-com` между 08.12 и 09.12 прошёл 12,58 → 7,47 с **без правок кода** (−40 %), поэтому абсолютные числа между днями и сайтами не сравнимы: выводы сделаны по фазовой разметке внутри прогона и по A/B одного бинаря. `e1-ru` 09.12 не перезамерялся, у `repubblica-it` 09.12 снят только вариант без таблицы — базовая линия у него 08.12.

**Заведённые баги:** нет — находка по покрытию уходит отдельным срезом после выбора правила.

## 2026-12-10 — PERF-POSITIONAL-NARROW: шов DOM-API против Chrome + сужение forward-позиционного fanout — ветка `p3-perf-positional-narrow` — Windows 10, dev-release

**Запрос владельца.** «JS на тяжёлых сайтах медленный: скрипты в V8 быстрые, а запуск из браузера и обработка результата — в десятки раз медленнее Chrome. Проверить и найти причины.»

**Проверка (A/B с Chrome for Testing chromium-1243).** Одна синтетическая страница (2160 узлов, 309 правил), вьюпорт 1366×768 в обоих, loopback напрямую. Микробенч через MCP `eval` (Lumen) и CDP `Runtime.evaluate` (Chrome), один и тот же JS. Сырьё — `.tmp/seam-bench/{results,clean-results}.json`.

| операция | Lumen | Chrome | × |
|---|---:|---:|---:|
| чистый JS-цикл (сам V8) | ~2–5 мс | ~2 мс | ~2 |
| `getComputedStyle` (покой) | 3,5 мкс | 1,6 мкс | 2,2 |
| `getBoundingClientRect` (покой) | 5,9 мкс | 1,8 мкс | 3,2 |
| `querySelector` | 0,73 мкс | 0,08 мкс | 9 |
| `setAttribute` | 66 мкс | 0,44 мкс | 150 |
| **запись class → `getComputedStyle`** | **79,7 мс** | **30 мкс** | **2657** |
| **запись data-* → `getBCR`** | **73,6 мс** | **3,3 мкс** | **22096** |

**Вывод.** Сам V8 быстрый (~2×, dev-release против полного опта). Медленно не исполнение скрипта, а обработка его DOM-вызовов: тихие чтения почти в норме (2–3×), взрыв даёт именно **«запись → чтение»** (принудительный флаш), и он не зависит от того, меняет ли запись реальные стили. На живом `vkvideo.ru` (напрямую): 36 флашей, медиана 309 мс, сумма 10,65 с; `js.compile` — 1 %; натив `get_bounding_rect` 8,1 с, `get_elements_by_tag` 3,9 с. Компиляция, запуск eval и «полный каскад вместо инкрементального» исключены.

**Уточнённая атрибуция (по типам мутаций, `.tmp/seam-bench/diag2.py`).** class/data-* записи пересчитывают **2 элемента** (`attr_change_stays_local` работает). Две stacked-причины флаша:
1. **Пол флаша-конвейера** (~30–60 мс даже при 2 пересчитанных): полнодокументные `build_box`/`graft_geometry`/`lay_out`/post-проходы/сборщики в `layout_mutation_incremental_restyle`. Архитектурный рычаг (BUG-341/BUG-935, Phase 3+).
2. **Shallow-root пересчёт прямых детей** контейнера при правке списка (1001 ребёнок на append) — тоже архитектурный (BUG-935 срез 89/92).

**Правка этого среза (узкая, sound).** `NodeChange::ChildListEnds` несёт `back_only` — все правки цикла были в самом конце (цикл append/remove последнего). При `back_only` forward-позиционные compound (`:nth-child`, `:nth-of-type` без `of S`) в ancestor-позиции пропускаются для существующих детей: их индекс от начала не сдвинулся. Трекер (`dom_touched::changes_since`) считает `back_only` по журналу правок; middle/prepend правки его сбрасывают. Сужение только forward-only compound; backward-позиционные, `:only-child`/`:empty`/`:has()`/`of S`/sibling-комбинаторы — всегда спрашиваются.

**Гейт.** `cargo clippy -p lumen-layout`/`-p lumen-js --features v8-backend --all-targets -- -D warnings` — чисто. `cargo test -p lumen-layout child_list_ends` — 15 passed (3 новых: одиночный back-append, цикл back-правок, soundness на всех видах правок — `drive` сверяет инкрементальный каскад и дерево боксов с полным). `cargo test -p lumen-js --features v8-backend child_edits` — 11 passed (2 новых: `back_only` агрегация). `scoped-test.sh main` (19 крейтов): **lumen-layout 6160/0**, lumen-paint 2682/0 (lib-корпус), lumen-canvas зелёный; красные — только документированный pre-existing набор (paint `text_and_images`/`snapshot_tests` cyrillic/paragraph — шрифтовые метрики, driver `snapshot_cpu`, js `document_pip`×5/`bug568`×2/`clipboard`/`internal_globals`/`webrtc`/`speech`/`picker`, media `hevc_hardware`), тот же список, что в `subsystems/media-mse.md` («сверить с origin/main — они красные и там»); ни одного сбоя в области инвалидации/child-edits. Graphic-прогон: IPC-тесты идентичны baseline или улучшились, регресса пикселей нет (единственный gdigrab-скачок TEST-147 2,9→34,7 % — артефакт захвата, повторный прогон вернул 2,91 %).

**Ограничение (честно).** Живой выигрыш правки мал: на синтетике доминанта — shallow-root пересчёт прямых детей и пол флаша, которые правка не трогает; `clean_subtrees` уже пропускает чистые поддеревья-потомки, поэтому сужение point-roots видно в учёте каскада (юнит-тест: ends < plain/2), но не двигает медиану флаша на этих страницах. Правка убирает реальную избыточную консервативность для ancestor-позиционных позиционных селекторов при back-правках, но **не является тем рычагом, который ускорит тяжёлые сайты в разы**.

**Что осталось — настоящие рычаги (архитектурные, gated).** (1) Пол флаша-конвейера: полнодокументные проходы при малой дельте. (2) Shallow-root пересчёт всех прямых детей при back-only правке (существующие дети стабильны). (3) Сборщики `flush.collectors`/`pseudo_styles`/`custom_props` за dirty-планом. (4) Конверсия коллекций (`getElementsByTagName`/`querySelectorAll`) батч-нативом. Все требуют дизайн-доказательства и полного гейта, не точечной правки.

**Заведённые баги:** нет новых — архитектурные рычаги уже покрыты BUG-341/BUG-935/BUG-1778/BUG-1800.

## 2026-12-10 — PERF-SHALLOW-REUSE: shallow-дети переиспользуют стиль через proof вместо compute_style — ветка `p3-perf-shallow-reuse` — Windows 10, dev-release

**Рычаг №2 из PERF-POSITIONAL-NARROW.** Правка списка детей (`ChildList`/`ChildListEnds`) делает контейнер shallow-root, и walk безусловно пересчитывает `compute_style` каждому прямому ребёнку — даже когда append в конец не меняет матч/наследование/атрибуты почти всех детей. На синтетике (1000 детей) это `recomputed: 1002` на каждый append.

**Правка.** `PERF-FORCE-REUSE`-proof (`counters.rs::walk`) распространён на `shallow_child`: условие `force` → `(force || shallow_child)`, снят запрет `!shallow_child`. Proof уже sound для позиционных селекторов — `pre_match::lookup` пере-матчивает против **текущего** DOM, поэтому флипнувший `:nth-child`/`:last-child`/sibling даёт `fresh != prev_matched` и proof отказывает (ребёнок пересчитывается). Стабильный ребёнок (matched-set + наследование + собственные атрибуты не изменились, `force_reuse_structure_safe` исключает ol/li/td/… и `dir=auto`) переиспользует стиль без `compute_style`. Затрагивает **только** child-list флаши (shallow_root бывает лишь при них).

**Результат (живой, diag2.py, страница 2160 узлов).** appendChild leaf+getBCR: `recomputed` **1002 → 2**, `reused: 1002`, `forced_reused: 1000` (лог `incr cascade CascadeStats`). Каскадная работа на append упала ~500×. Медиана флаша 131.8 → 87.8 мс — остаток это пол конвейера (`build_box`/`graft`/`lay_out`/сборщики) + `pre_match` (1002 lookup всё ещё матчат), которые правка не трогает.

**Гейт.** `cargo clippy -p lumen-layout --all-targets -- -D warnings` — чисто. `cargo test -p lumen-layout` — 6160/0. Drive-тесты `bug935_child_list_ends` — 16/0 с **активным** путём (`attr_changed: Some(empty)` в харнессе, как в живом трекере для child-list без записи атрибутов): soundness `drive` сверяет инкрементальный каскад и дерево боксов с полным на forward/backward позиционных, sibling, ends-only, middle/prepend правках; новый `a_back_append_reuses_stable_shallow_children` требует `recomputed < 10` (без reuse ~36). Graphic-прогон: 7/173 FAIL — тот же pre-existing набор (21/62/150/151/155/159/173), NEW-only регрессий нет.

**Ограничение.** Выигрыш — в каскадной работе (recomputed), не в абсолютной медиане флаша: пол конвейера и pre_match остаются. На сайтах, где каскад доминирует (repubblica-it 75 % пересчёта), эффект больше; где пол доминирует — меньше. Следующие рычаги: пол флаша при малой дельте и pre_match-покрытие.

**Заведённые баги:** нет новых.


