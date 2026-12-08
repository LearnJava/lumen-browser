# BUG-1873 — «engine thread busy»: изоляция зависаний в сценариях (P2, M)

**Роль.** P2, дорожка совместимости сайтов (одна из двух активных по правилу владельца).
**Решение владельца не требуется** — это триаж и воспроизведение; крупный фикс уходит
владельцу движка (P1/P3) с готовым кейсом, маленький чинится в том же срезе.
**Заведено:** [BUG-1873](https://github.com/LearnJava/lumen-browser/issues/335),
строка [`docs/state/BUGS.md:383`](../state/BUGS.md).

## Зачем сейчас

Полный SPR-w 2026-12-06 ([журнал](../perf/journal.md), запись 2026-12-06) сделал зависания
провалом №1: **13 из 29** провалов с экраном `hang`, RU просел до **19,6 %** против **31 %**
в базе 2026-10-20. Срез RU — 9 провалов-зависаний на 20 сценариев. До тех пор, пока это
не изолировано, ни один RU-замер SPR-w не сравни́м с базой, а триаж сайтов видит
«занятый поток» вместо настоящей причины.

## Что известно

- Симптом в логах прогона: `Eval error: engine thread busy: eval not run within 5.0 s (running task from <file>:<line> for N s); retry or pass a larger timeout_ms`.
- Порог 5 с — [`QUERY_TIMEOUT`](../../crates/shell/src/engine_thread.rs) (`engine_thread.rs:64`), сообщение — `eval_busy_message` ([`automation_cmds.rs:1455`](../../crates/shell/src/app/automation_cmds.rs)). Комментарий у `engine_thread.rs:342` прямо говорит, что FIFO-очередь задач может держать запрос за долгой задачей (BUG-935 срез 6).
- В прогоне краулера 2026-12-04 ([журнал](../perf/journal.md)) поток движка был занят у **51 %** сайтов; задача на потоке шла ≥ 5 с в 184 случаях, ≥ 20 с в 115, максимум 543 с. Доля росла с памятью окна (28 % при <1 ГБ, 62–66 % при ≥ 3 ГБ).
- Родственная, но закрытая как «Phase 3+»: BUG-1778 (`docs/state/BUGS.md:348`) — тот же `about_to_wait.rs`; не переоткрывать без улики, но сверить.
- Прибор отдельно: [BUG-1877](https://github.com/LearnJava/lumen-browser/issues/339) (`BUS.md:387`) — снимок/проба теряются при занятом потоке. Половина «пустых страниц» краулера — его рук дело, не смешивать с настоящим зависанием.

## Сценарии, где встал прогон 2026-12-06

| id | URL | RU-проход |
|---|---|---|
| bank-vtb | https://online.vtb.ru/login | hang |
| bank-alfa | https://web.alfabank.ru/ | hang |
| gov-gosuslugi-home | https://www.gosuslugi.ru/ | hang |
| gov-mos-ru | https://www.mos.ru/ | hang |
| pay-cloudpayments-demo | https://cloudpayments.ru/ | hang |
| shop-ozon | https://www.ozon.ru/ | hang |
| social-vk | https://vk.com/ | hang |
| login-sber-id | https://id.sber.ru/ | fail (экран hang) |
| video-rutube | https://rutube.ru/ | fail (экран hang) |

EN-проход: `bank-chase` (https://www.chase.com/), `login-facebook` (https://www.facebook.com/login/?locale=en_US), `video-youtube` (https://www.youtube.com/watch?v=jNQXAC9IVRw), `search-duckduckgo` (https://duckduckgo.com/?q=rust+programming+language&ia=web) — все `hang`.
Сырьё: `.tmp/spr-2026-12-06-{ru,en}/` в слоте `p2-work` (`results.jsonl`, `summary.{md,json}`).

## Шаги

1. **Прочитать метод** (до любой пробы): [`compat-scenarios.md`](../how-to-work/compat-scenarios.md) §Исходы §Согласие НУЦ, [`automation.md`](../how-to-work/automation.md) §Flags, [`probe-method.md`](../how-to-work/probe-method.md), [`engine-gaps.md`](../how-to-work/engine-gaps.md). Правила багов — [`SITES-TRIAGE.md`](../tasks/SITES-TRIAGE.md) §Общие правила для срезов 2–4 и [`dev-roles.md`](../how-to-work/dev-roles.md) §Bug ownership and result rules.
2. **Воспроизвести 6 представителей на пустой машине** (RU — напрямую):
   ```
   python scripts/compat_scenarios.py --nightly --lang ru --env LUMEN_NO_SYSTEM_PROXY=1 \
     --no-rerun --only gov-mos-ru,gov-gosuslugi-home,bank-vtb,bank-alfa,shop-ozon,social-vk \
     --exe target/dev-release/lumen.exe --out .tmp/hang-2026-12-07
   ```
   по логам каждого окна (`live.stderr.*.log`) выписать: `running task from <file>:<line>`, её длительность, память окна, что грузилось в этот момент.
3. **Отделить движок от прибора.** На тех же страницах:
   - повторить `eval` с `timeout_ms` больше 5 с (в раннере сейчас не передаётся; добавить ключ `--eval-timeout-ms` — это маленькая правка раннера с тестом; MCP принимает `timeout_ms` в `js::Eval`);
   - снять кадр через `resource://screenshot` и `--maximized`;
   - если поток отвечает позже 5 с, но отвечает — это голодание/прибор; если задача реально идёт минутами (`about_to_wait.rs`, `smil.rs`, длинный скрипт) — движок.
4. **Свести таблицу** `сценарий | URL | занятая задача | длительность | вердикт (движок/прибор/не наш)`. Для «движка» — минимальный живой репро (`--maximized`, `LUMEN_NO_ADBLOCK=1`, адрес), при возможности локальная фикстура по `probe-method.md`.
5. **Записать в BUG-1873**: таблица + сайты + класс; при совпадении с BUG-1778 — дописать туда строкой со ссылкой, не дублируя; для «не наш» (гео-стена, антибот) — отметка и никакого бага.
6. **Фикс.** Маленький (например, FIFO-очередь не должна ставить `eval` за долгой задачей, или тайм-аут пробы должен возвращать «ещё занято» без потери кадра) — в этой же ветке по матрице гейтов [`commands.md`](../how-to-work/commands.md) §Gate discipline. Крупный — задача движку (P1/P3) с таблицей и репро; в BUGS.md строка OPEN, указатель в `STATUS-P3` по весу.
7. **Перезамер.** После фикса или разметки — повторить RU-проход сценариев тем же методом и записать в журнал SPR-w RU и число зависаний (в базе 2026-10-20 — 31 %, 2026-12-06 — 19,6 %, 9 зависаний).

## Готово, когда

- у всех 13 сценариев есть вердикт и улика (файл:строка, длительность);
- BUG-1873 (и при необходимости BUG-1778) обновлены, новые мелкие дефекты — задачи/P3, «не наш» — отмечены;
- маленькие фиксы влиты с гейтом, крупные — заведены в очередь;
- RU-проход SPR-w перемерен, число в журнале; строка BUG-1873 в `BUGS.md` отражает состояние.

## Ловушки

- RU-сайты — **напрямую**: `--env LUMEN_NO_SYSTEM_PROXY=1` (по умолчанию Lumen читает системный прокси и уходит за границу). EN — через системный прокси.
- Согласие НУЦ раннер выдаёт сам (`nuc_consent_hosts` в `target/dev-release/data/settings.db`); после краха окна перезапускает его и повторяет сценарий один раз.
- `worktree-pool.sh release` отказывает, пока локальный `main` в корне отстаёт от `origin/main` — парковать вручную: `git checkout --detach origin/main`, затем `git branch -D`.
- На диске D: ~7 ГБ; перед сборками проверить, иначе `cargo test` падает на записи кеша.
- `graphic_tests/run.py` иногда срывается на калибровке TEST-00 (BUG-1062) — повторить без `--build`.
- Не чинить «на глаз»: правило ADR-037 — задача закрывается числом, а не «стало лучше».

## Ссылки

- Задача: [issue 335](https://github.com/LearnJava/lumen-browser/issues/335) · [`BUGS.md:383`](../state/BUGS.md) · прибор [`BUGS.md:387`](../state/BUGS.md) · бывшая семья [`BUGS.md:348`](../state/BUGS.md)
- Замеры: [journal](../perf/journal.md) записи 2026-12-04 и 2026-12-06 · [план, снимок SPR-w](../plan/development-plan-2026-11.md) · [ADR-037](../decisions/ADR-037-measured-site-outcomes.md)
- Метод: [compat-scenarios](../how-to-work/compat-scenarios.md) · [automation](../how-to-work/automation.md) · [probe-method](../how-to-work/probe-method.md) · [engine-gaps](../how-to-work/engine-gaps.md) · [SITES-TRIAGE](../tasks/SITES-TRIAGE.md) · [dev-roles](../how-to-work/dev-roles.md) · [commands](../how-to-work/commands.md)
- Код: [`engine_thread.rs`](../../crates/shell/src/engine_thread.rs) (`QUERY_TIMEOUT`, очередъ задач) · [`automation_cmds.rs`](../../crates/shell/src/app/automation_cmds.rs) (`eval_busy_message`, `MAX_EVAL_TIMEOUT`)
- Сценарии: [`docs/perf/scenarios/`](../perf/scenarios/) (`bank-pay-gov.toml`, `login.toml`, `media-mail-docs.toml`, `web.toml`) · раннер `scripts/compat_scenarios.py` · прогон `scripts/perf_audit.py`

## Результат 2026-12-07 — ветка `p2-bug-1873`

**Стенд.** `dev-release` от `5e72323`, RU напрямую (`--env LUMEN_NO_SYSTEM_PROXY=1`), EN — через системный прокси `127.0.0.1:12334`; сырьё `.tmp/hang-2026-12-07{,-60s,-en,-fixed}`, полный RU — `.tmp/spr-2026-12-07-ru/`. Машина свободна, диск D: освобождён от `target/debug`.

**Почему адрес в ошибке читался неверно.** `eval_busy_message` называет место *постановки* исполняемой задачи (`about_to_wait.rs:32…`), а раннер обрезал текст до 160 символов — на деле это `:322` (батч `tick_timers`+пампы). Задача ставилась на движковый FIFO на каждой итерации `about_to_wait` без стража «предыдущая ещё идёт». У `bank-vtb` на 5-й секунде исполняемая задача была возрастом 0,3 с: eval стоял за накопленной очередью тиков, а не за одной длинной задачей.

**Малый фикс (в этой ветке).** `pump_task_inflight` по образцу `raf_task_inflight` (`app/about_to_wait.rs`, поле в `lumen/state.rs`): пока батч на движке, новый не ставится; флаг снимается `Drop`-стражем, в том числе при панике. Проверка: те же сценарии на дефолтных 5 с — `bank-vtb` pass 8,9 с, `bank-alfa` pass 16,4 с, `gov-gosuslugi-home` pass 10,1 с, `pay-cloudpayments-demo` pass 17,9 с (были `hang`).

**Вердикты (13 сценариев).** «Длительность» — возраст занятой задачи в момент отказа по 5 с (для прошедших — время сценария); тик плавает от прогона к прогону.

| сценарий | URL | занятая задача | длительность | вердикт |
|---|---|---|---|---|
| bank-vtb | online.vtb.ru/login | `about_to_wait.rs:322` (памп) | 0,3 с при 5 с → pass 8,9 с | голодание из-за очереди, **исправлено** стражем |
| bank-alfa | web.alfabank.ru | `about_to_wait.rs:352` (памп) | 13,0 с (отдельный прогон — pass 16,4 с) | движок: одиночный длинный тик |
| gov-gosuslugi-home | gosuslugi.ru | `about_to_wait.rs:352` | 5,0 с (отдельный прогон — pass 10,1 с) | движок: тик на пороге 5 с |
| gov-mos-ru | mos.ru | `about_to_wait.rs:352`, затем `automation_cmds.rs:1201` | 8,0–13,3 с | движок: длинный тик |
| pay-cloudpayments-demo | cloudpayments.ru | `relayout.rs:1459` (rAF) | 5,5 с → pass 17,9 с | голодание на пороге, **исправлено** |
| shop-ozon | ozon.ru | `animation_events.rs:52` (на стене сайта) | — | **не наш**: стена «Disable VPN», HTTP 307 |
| social-vk | vk.com | `about_to_wait.rs:352` | 13,1 с; при 60 с — `content` | движок: длинный тик |
| login-sber-id | id.sber.ru | — | — | не busy: `wait Visible("input")` таймаут, экран `blank` |
| video-rutube | rutube.ru | `about_to_wait.rs:352` | 7,6 с | движок: длинный тик |
| bank-chase (EN) | chase.com | — | pass 11,9 с | проходит |
| login-facebook (EN) | facebook.com | `about_to_wait.rs:352` | 9,0 с | движок: длинный тик |
| video-youtube (EN) | youtube.com | `relayout.rs:1459` (rAF) | 10,1 с | движок: длинный rAF-тик |
| search-duckduckgo (EN) | duckduckgo.com | — | pass 17,1 с | проходит |

**Перезамер RU (дефолтные 5 с).** Полный проход: **21,2 % (11 из 52, 5/22)**, зависаний 5. На выборке 2026-12-06 (20 сценариев, вес 46 — без двух `ref_fail`, которые в том прогоне давали `skip`) — **23,9 % (11/46), зависаний 5 вместо 9**. `bank-vtb` и `pay-cloudpayments-demo` перешли в pass; `ozon` — стена, `sber-id` — `blank` без busy. Запись — [journal](../perf/journal.md) §2026-12-07.

**Остаток (крупное, P1/P3).** Семь сценариев держат поток одной задачей 5–13 с — это тот же класс, что BUG-1778: `tick_timers`/rAF внутри одной задачи, вероятно same-tick флаши раскладки. Страж пампов убирает рост очереди, но не сокращает сам тик. Улики — в таблице и `.tmp/hang-2026-12-07*/`; строка добавлена в BUG-1778.

