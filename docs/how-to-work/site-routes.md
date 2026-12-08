# Маршрут сети на прогонах по живым сайтам

Один ответ на вопрос «каким маршрутом гонять этот набор сайтов и какие флаги для этого нужны».
Маршрут — часть условий замера: прогоны с разным маршрутом несравнимы (ADR-037), поэтому его
записывают в журнал рядом с числом.

## Кто решает маршрут

| Слой | Правило |
|---|---|
| Lumen | `--proxy <url>` или `proxy = "<url>"` в `data/fingerprint.toml` рядом с `lumen.exe`; если не задано — системный прокси Windows (`HKCU\…\Internet Settings`, `ProxyEnable`/`ProxyServer`, BUG-1803); если и его нет — напрямую |
| Выключить системный | `LUMEN_NO_SYSTEM_PROXY=1` — только системный прокси; явный `--proxy`/`proxy =` продолжает действовать |
| Chrome for Testing (эталон) | тот же системный прокси Windows; `--no-proxy-server` — напрямую |
| Не читается | `HTTP_PROXY`/`HTTPS_PROXY` в окружении Lumen не читает; PAC (`AutoConfigURL`) не исполняется |
| Всегда напрямую | loopback (`localhost`, `127.0.0.1`, `::1`) прокси не видит |
| Вручную | тумблер «Напрямую» для сайта в настройках — пользовательский, прогоны его не выставляют |

Здесь системный прокси — Hiddify на `127.0.0.1:12334`: RU-сайты при его включённом системном прокси
открываются, иностранные уходят в туннель (выходной IP на 2026-12-07 — `85.208.119.27`).

## Что каким маршрутом

| Прогон | Сайты | Маршрут | Запуск |
|---|---|---|---|
| `compat_crawl.py`, точка abroad (корпус C) | `corpus-c-ru.txt` + `corpus-c-global.txt`, 500 главных без `--inner` | **системный прокси, оба плеча** | `python scripts/compat_crawl.py --corpus .tmp/corpus-c-main.txt --env LUMEN_NO_ADBLOCK=1 --no-rerun --timeout 40 --exe target/dev-release/lumen.exe --out .tmp/compat-crawl-c-<дата>` |
| `corpus_c.py run --point ru\|abroad` | ночной план корпуса C | точку выбирает владелец (машина/IP); `ru` — домашний маршрут напрямую, `abroad` — через прокси | [`docs/perf/corpus-c.md`](../perf/corpus-c.md) §Ночной прогон |
| `compat_scenarios.py --lang ru` | RU-сценарии корпуса S (банки, Госуслуги, маркетплейсы, почта) | **напрямую** — с зарубежной точки RU-сайты отдают стену | `--lang ru --env LUMEN_NO_SYSTEM_PROXY=1` |
| `compat_scenarios.py --lang en` | EN-сценарии корпуса S | **через системный прокси** — RU-точка режет иностранные сайты | `--lang en --lumen-arg=--proxy --lumen-arg=http://127.0.0.1:12334` |
| `perf_audit.py` (живой аудит) | `docs/perf/corpus.txt` | как задано системой/`fingerprint.toml`; маршрут не менять внутри одного сравнения | `--proxy`/`proxy =` переопределяют; обход VPN — `scripts/split_proxy.py` |
| `scripts/perf/site_ab.py` | один сайт, Lumen ↔ Chrome | **оба напрямую**: Lumen `LUMEN_NO_SYSTEM_PROXY=1`, Chrome `--no-proxy-server` | иначе системный прокси забирает оба плеча |
| WPT (`tests/wpt/run_corpus.py`, wptrunner) | `web-platform.test` (loopback-имена) | **напрямую**, `LUMEN_NO_SYSTEM_PROXY=1` (BUG-1828) | иначе прокси не знает имя → 502 → TIMEOUT |
| `captcha_stand.py` | `docs/perf/corpus-captcha.tsv` | метка `--route <label>`; сравнивать только одинаковые метки | live network, per-IP |
| `graphic_tests/`, `samples/` | локальные файлы | сети нет | — |

## Что писать в журнал

Маршрут, выходной IP, версию Chrome, состояние прокси (`ProxyEnable`) — рядом с метриками прогона.
Для `compat_crawl` оба плеча должны идти одним маршрутом: если Chrome-эталон не открыл сайт так же,
как Lumen, это, скорее всего, маршрут, а не совместимость.

## Ловушки

- **Туннель Hiddify может лежать при живом `ProxyEnable=1`.** Симптом: NET_FAIL ровным блоком на
  иностранном сегменте, ошибка `tls: … (os error 10054)`, и у Chrome-плеча в тех же записях `ok=false`.
  Проверка — `curl.exe -x http://127.0.0.1:12334 -s -o NUL -w "%{http_code}" https://<сайт>/`;
  негодные записи вырезать из `results.jsonl` и перегнать `--resume` тем же бинарём/конфигом.
  Случай 2026-12-07: сайты 201–250 корпуса C (`corpus-c-global.txt`) ушли в NET_FAIL, с 251 маршрут ожил.
- **RU через зарубежный туннель** — стены и таймауты банков; **global напрямую из РФ** — сбросы TLS и
  гео-блоки (поэтому CPR-Global точки `ru` в `corpus-c.md` завышен симметричной гео-блокировкой).
- **Один прогон за раз**: краулер и второй `cargo`/браузер делят машину, а нагрузка — главный
  конфаундер busy/ready (2026-12-04).
- **`--maximized` и выключенный блокировщик** обязательны для живого замера
  ([`automation.md`](automation.md) §Flags).
