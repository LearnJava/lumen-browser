# SITES-RECRAWL-1 — по-сайтовая таблица точки abroad, 2026-12-04

`dev-release` от `fc272dace3`, Chrome for Testing `153.0.8010.12`, маршрут через локальный прокси
(выходной IP `85.208.119.27`), прогон 15:33–21:48. Команда точки abroad — запись COMPAT-CORPUS-2-BASE
от 2026-10-20 в [journal](../journal.md); разбор прогона — запись SITES-RECRAWL-1 от 2026-12-04 там же.
«До» — точка abroad 2026-10-20. Сырьё обоих прогонов лежит вне репозитория:
`.tmp/compat-crawl-c-2026-12-04/results.jsonl` и `.tmp/compat-crawl-2026-10-20/abroad.results.jsonl`.

- **Статус** — исход Lumen (таксономия `perf_audit`): до → после. **Паритет** — пройдены все пять проверок против Chrome.
- **Поток занят** (`+`) — проба не выполнилась за 5 с (`engine thread busy`), снимка Lumen нет: сайт попадает в `blank:near-empty`.
- **Память, МБ** — рабочее множество окна Lumen на входе в сайт → на выходе (пик), сборщик 1 Гц с сайта 18. **CPU, с** — процессорное время окна за сайт.
- **Прокрутка** — корень страницы на момент пробы: `v` вертикальная, `h` горизонтальная, число — лишняя ширина, px. Проба с сайта 28 и только там, где Lumen ответил на eval.

Итог: CPR 5,5 % (27 из 493) против 5,9 % (29 из 494); `HUNG + TIMEOUT` 128 против 168; паритет потерян на 22 сайтах, приобретён на 20; поток занят на 256 сайтах; проба прокрутки есть у 91.

| № | сайт | статус до → после | ready_s | паритет | не прошло | поток занят | память, МБ | CPU, с | прокрутка Lumen | Chrome | флаг |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | mail-ru | DEGRADED → BROKEN_RENDER | 19.7 | нет | status,walls,pixels,a11y | + | — | — | нет пробы | — |  |
| 2 | yandex-ru | TIMEOUT → DEGRADED | 20.2 | нет | status,walls,pixels,a11y | + | — | — | нет пробы | — |  |
| 3 | nic-ru | OK → DEGRADED | 20.2 | нет | walls,pixels,a11y | + | — | — | нет пробы | — |  |
| 4 | reg-ru | DEGRADED → DEGRADED | 5.4 | нет | walls,pixels,a11y | + | — | — | нет пробы | — |  |
| 5 | vk-com | DEGRADED → BROKEN_RENDER | 21.1 | нет | status,pixels,a11y | + | — | — | нет пробы | — |  |
| 6 | mts-ru | DEGRADED → OK | 24.2 | нет | status,a11y |  | — | — | нет пробы | — |  |
| 7 | ozon-ru | SITE_REFUSED → SITE_REFUSED | 1.9 | нет | status,walls,a11y |  | — | — | нет пробы | — |  |
| 8 | ok-ru | DEGRADED → DEGRADED | 24.6 | нет | pixels,a11y | + | — | — | нет пробы | — |  |
| 9 | drom-ru | DEGRADED → DEGRADED | 12.5 | нет | exceptions,a11y |  | — | — | нет пробы | — |  |
| 10 | ivi-ru | TIMEOUT → DEGRADED | 14.6 | нет | status,walls,pixels,a11y | + | — | — | нет пробы | — |  |
| 11 | gosuslugi-ru | BROKEN_RENDER → DEGRADED | 11.0 | нет | pixels,a11y | + | — | — | нет пробы | — |  |
| 12 | sberbank-ru | NET_FAIL → NET_FAIL | 6.0 | нет | pixels,a11y |  | — | — | нет пробы | — |  |
| 13 | wildberries-ru | OK → OK | 3.3 | нет | status,pixels,a11y |  | — | — | нет пробы | — |  |
| 14 | avito-ru | OK → NET_FAIL | 0.9 | нет | status,walls,a11y |  | — | — | нет пробы | — |  |
| 15 | consultant-ru | OK → DEGRADED | 12.4 | нет | exceptions |  | — | — | нет пробы | — |  |
| 16 | wb-ru | OK → OK | 5.9 | нет | status,pixels,a11y |  | — | — | нет пробы | — |  |
| 17 | rt-ru | DEGRADED → DEGRADED | 25.4 | нет | exceptions,pixels,a11y |  | — | — | нет пробы | — |  |
| 18 | pikabu-ru | HUNG → DEGRADED | 24.6 | нет | walls,pixels,a11y | + | 2072 → 2068 (2078) | 16 | нет пробы | — |  |
| 19 | tbank-ru | NET_FAIL → NET_FAIL | 5.3 | нет | status,walls,pixels,a11y |  | 2065 → 2044 (2069) | 61 | нет пробы | — |  |
| 20 | rustore-ru | OK → DEGRADED | 32.5 | нет | status,walls,pixels,a11y | + | 2047 → 2569 (2629) | 251 | нет пробы | — |  |
| 21 | t2-ru | OK → DEGRADED | 6.1 | нет | status,pixels,a11y | + | 2475 → 2476 (2487) | 103 | нет пробы | — |  |
| 22 | megafon-ru | DEGRADED → DEGRADED | 15.3 | нет | status,walls,pixels,a11y | + | 2475 → 2764 (2862) | 112 | нет пробы | — |  |
| 23 | kontur-ru | OK → DEGRADED | 9.6 | нет | walls,pixels,a11y | + | 2785 → 2900 (3006) | 208 | нет пробы | — |  |
| 24 | gismeteo-ru | DEGRADED → DEGRADED | 10.3 | нет | status,walls,pixels,a11y | + | 2900 → 2942 (2942) | 81 | нет пробы | — |  |
| 25 | rutube-ru | TIMEOUT → TIMEOUT | 45.3 | нет | walls,pixels,a11y |  | 2954 → 4082 (4299) | 207 | нет пробы | — |  |
| 26 | tabor-ru | OK → TIMEOUT | 46.2 | нет | walls,pixels,a11y |  | 4209 → 3595 (4209) | 189 | нет пробы | — |  |
| 27 | beboo-ru | OK → TIMEOUT | 0.0 | нет | walls,pixels,a11y |  | 3595 → 3587 (3614) | 200 | нет пробы | — |  |
| 28 | max-ru | BROKEN_RENDER → HUNG | 42.8 | нет | walls,pixels,a11y |  | 1750 → 413 (1769) | -22 | нет пробы | v— +0 |  |
| 29 | rbc-ru | OK → OK | 2.7 | да | — |  | 413 → 1066 (1066) | 7 | v— +1 | v— +0 |  |
| 30 | mangabuff-ru | TIMEOUT → TIMEOUT | 40.4 | нет | walls,pixels,a11y |  | 458 → 1327 (1591) | 124 | нет пробы | v— +0 |  |
| 31 | imgsrc-ru | TIMEOUT → NET_FAIL | 0.9 | — | — |  | 1319 → 1355 (1406) | 31 | —— +0 | —— +0 |  |
| 32 | dns-shop-ru | OK → SITE_REFUSED | 1.4 | нет | status,a11y |  | 1359 → 1581 (1581) | 103 | —— +0 | v— +0 | нет V |
| 33 | rambler-ru | OK → DEGRADED | 8.6 | нет | status,walls,pixels,a11y | + | 1584 → 1731 (1852) | 120 | нет пробы | v— +0 |  |
| 34 | beeline-ru | DEGRADED → DEGRADED | 20.6 | нет | status,walls,pixels,a11y | + | 1737 → 2647 (2647) | 293 | нет пробы | v— +0 |  |
| 35 | vkvideo-ru | DEGRADED → DEGRADED | 9.3 | нет | status,pixels,a11y | + | 2656 → 2708 (2842) | 129 | нет пробы | v— +0 |  |
| 36 | vtb-ru | NET_FAIL → NET_FAIL | 6.2 | нет | walls,pixels,a11y |  | 2712 → 2652 (2765) | 55 | нет пробы | v— +0 |  |
| 37 | mirtesen-ru | DEGRADED → DEGRADED | 9.9 | нет | walls,pixels,a11y | + | 2674 → 2714 (2866) | 185 | нет пробы | v— +0 |  |
| 38 | hh-ru | HUNG → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 2743 → 4233 (4235) | 298 | нет пробы | v— +0 |  |
| 39 | askona-ru | DEGRADED → DEGRADED | 12.9 | нет | walls,pixels,a11y | + | 4234 → 4362 (4366) | 136 | нет пробы | v— +0 |  |
| 40 | kinopoisk-ru | OK → DEGRADED | 6.3 | нет | status,walls,pixels,a11y | + | 4362 → 4468 (4468) | 53 | нет пробы | v— +0 |  |
| 41 | mos-ru | OK → DEGRADED | 11.1 | нет | status,walls,pixels,a11y | + | 4467 → 4565 (4588) | 96 | нет пробы | v— +0 |  |
| 42 | ria-ru | DEGRADED → TIMEOUT | 46.5 | нет | walls,pixels,a11y |  | 4566 → 4763 (4767) | 223 | нет пробы | v— +0 |  |
| 43 | magnit-ru | HUNG → DEGRADED | 41.2 | нет | walls,pixels,a11y | + | 4763 → 5411 (5797) | 372 | нет пробы | v— +0 |  |
| 44 | 2gis-ru | OK → TIMEOUT | 45.9 | нет | walls,pixels,a11y |  | 5412 → 5345 (5548) | 153 | нет пробы | —— +0 |  |
| 45 | x5-ru | TIMEOUT → OK | 1.8 | нет | pixels |  | 458 → 852 (870) | 7 | v— +0 | v— +0 |  |
| 46 | cdek-ru | OK → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 852 → 1613 (1615) | 63 | нет пробы | v— +8 |  |
| 47 | tutu-ru | OK → DEGRADED | 14.1 | нет | status,walls,pixels,a11y | + | 1613 → 3721 (3978) | 153 | нет пробы | v— +0 |  |
| 48 | smi2-ru | HUNG → DEGRADED | 27.2 | нет | walls,pixels,a11y | + | 3724 → 3880 (3924) | 195 | нет пробы | v— +0 |  |
| 49 | raiffeisen-ru | OK → DEGRADED | 7.6 | нет | status,walls,pixels,a11y | + | 3927 → 4320 (4320) | 92 | нет пробы | v— +0 |  |
| 50 | alfabank-ru | NET_FAIL → NET_FAIL | 5.4 | нет | status,walls,pixels,a11y |  | 4322 → 4390 (4404) | 72 | нет пробы | v— +0 |  |
| 51 | profi-ru | DEGRADED → DEGRADED | 9.8 | нет | walls,pixels,a11y | + | 4390 → 4268 (4435) | 191 | нет пробы | v— +0 |  |
| 52 | lenta-ru | DEGRADED → DEGRADED | 27.1 | нет | walls,pixels,a11y | + | 4268 → 4632 (4650) | 198 | нет пробы | vh +48 |  |
| 53 | vkusvill-ru | DEGRADED → DEGRADED | 26.1 | нет | walls,pixels,a11y | + | 4636 → 4431 (4636) | 117 | нет пробы | v— +0 |  |
| 54 | hse-ru | OK → DEGRADED | 23.9 | нет | status,walls,pixels,a11y | + | 4431 → 4855 (4864) | 101 | нет пробы | v— +0 |  |
| 55 | aeroflot-ru | OK → DEGRADED | 6.6 | нет | status,pixels,a11y | + | 4866 → 4714 (4870) | 39 | нет пробы | —— +0 |  |
| 56 | saby-ru | TIMEOUT → DEGRADED | 28.0 | нет | walls,pixels,a11y | + | 4714 → 4828 (4839) | 79 | нет пробы | —— +0 |  |
| 57 | cbr-ru | DEGRADED → DEGRADED | 13.4 | нет | walls,pixels,a11y |  | 4838 → 3518 (4905) | 121 | нет пробы | v— +0 |  |
| 58 | cian-ru | DEGRADED → TIMEOUT | 0.0 | нет | walls,pixels,a11y |  | 3518 → 3411 (3520) | 202 | нет пробы | v— +0 |  |
| 59 | garant-ru | HUNG → TIMEOUT | 0.0 | нет | walls,pixels,a11y |  | 3411 → 3406 (3411) | 1 | нет пробы | v— +0 |  |
| 60 | goldapple-ru | OK → OK | 1.1 | да | — |  | 455 → 1235 (1235) | 22 | —— +0 | —— +0 |  |
| 61 | tass-ru | OK → DEGRADED | 31.7 | нет | walls,pixels,a11y | + | 1182 → 1504 (1545) | 86 | нет пробы | v— +15 |  |
| 62 | kp-ru | HUNG → DEGRADED | 11.6 | нет | status,walls,pixels,a11y | + | 1493 → 1877 (1877) | 151 | нет пробы | v— +0 |  |
| 63 | finam-ru | OK → DEGRADED | 24.7 | нет | status,walls,pixels,a11y | + | 1883 → 2669 (2669) | 127 | нет пробы | v— +0 |  |
| 64 | banki-ru | TIMEOUT → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 2670 → 3044 (3078) | 236 | нет пробы | v— +0 |  |
| 65 | rzd-ru | NET_FAIL → NET_FAIL | 5.3 | нет | status,walls,pixels,a11y |  | 3044 → 3061 (3061) | 43 | нет пробы | v— +0 |  |
| 66 | vkplay-ru | BROKEN_RENDER → BROKEN_RENDER | 7.2 | нет | walls,pixels,a11y | + | 3063 → 3155 (3261) | 107 | нет пробы | v— +0 |  |
| 67 | vseinstrumenti-ru | SITE_REFUSED → BROKEN_RENDER | 23.1 | нет | status,pixels,a11y | + | 3156 → 2932 (3351) | 139 | нет пробы | v— +0 |  |
| 68 | fotostrana-ru | TIMEOUT → TIMEOUT | 46.7 | нет | status,walls,pixels,a11y |  | 2937 → 3069 (3193) | 260 | нет пробы | v— +0 |  |
| 69 | mk-ru | DEGRADED → DEGRADED | 22.1 | нет | status,walls,pixels,a11y | + | 3078 → 3197 (3206) | 105 | нет пробы | v— +0 |  |
| 70 | sports-ru | HUNG → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3208 → 4956 (4992) | 233 | нет пробы | v— +0 |  |
| 71 | aif-ru | DEGRADED → DEAD | 13.8 | нет | walls,pixels,a11y |  | 4993 → 472 (5172) | -1543 | нет пробы | v— +0 |  |
| 72 | thepoizon-ru | OK → DEGRADED | 20.6 | нет | exceptions,pixels,a11y |  | 472 → 1485 (1485) | 86 | —— +0 | —— +0 |  |
| 73 | pochta-ru | DEGRADED → OK | 17.6 | да | — |  | 1487 → 1931 (2134) | 173 | —— +0 | —— +0 |  |
| 74 | samokat-ru | OK → BROKEN_RENDER | 7.2 | нет | status,pixels,a11y | + | 1932 → 1898 (2105) | 63 | нет пробы | —— +0 |  |
| 75 | aliexpress-ru | TIMEOUT → TIMEOUT | 40.2 | нет | walls,pixels,a11y |  | 458 → 1201 (1201) | 99 | нет пробы | v— +0 |  |
| 76 | litres-ru | OK → DEGRADED | 23.1 | нет | status,walls,pixels,a11y | + | 1212 → 2089 (2089) | 97 | нет пробы | v— +0 |  |
| 77 | vedomosti-ru | DEGRADED → DEGRADED | 14.6 | нет | status,walls,pixels,a11y | + | 2162 → 3327 (3618) | 140 | нет пробы | v— +0 |  |
| 78 | liveinternet-ru | TIMEOUT → DEGRADED | 8.2 | нет | status,walls,pixels,a11y | + | 3328 → 2586 (3335) | 41 | нет пробы | v— +0 |  |
| 79 | rg-ru | DEGRADED → DEGRADED | 7.3 | нет | walls,pixels,a11y | + | 2584 → 2760 (2762) | 80 | нет пробы | v— +0 |  |
| 80 | kommersant-ru | OK → DEGRADED | 14.4 | нет | status,walls,pixels,a11y | + | 2760 → 3045 (3046) | 55 | нет пробы | v— +0 |  |
| 81 | gazprombank-ru | HUNG → DEGRADED | 26.8 | нет | status,walls,pixels,a11y | + | 3045 → 4783 (4783) | 140 | нет пробы | v— +0 |  |
| 82 | drive2-ru | OK → DEGRADED | 15.5 | нет | status,pixels,a11y | + | 4785 → 4107 (4958) | 47 | нет пробы | v— +0 |  |
| 83 | farpost-ru | OK → OK | 8.7 | да | — |  | 3923 → 3372 (3941) | 21 | v— +0 | v— +0 |  |
| 84 | iz-ru | DEGRADED → DEGRADED | 33.7 | нет | walls,pixels,a11y | + | 3372 → 3581 (3636) | 195 | нет пробы | v— +0 |  |
| 85 | bspb-ru | NET_FAIL → NET_FAIL | 6.2 | нет | walls,pixels,a11y |  | 3581 → 3250 (3592) | 28 | нет пробы | v— +0 |  |
| 86 | interfax-ru | DEGRADED → DEGRADED | 18.9 | нет | status,walls,pixels,a11y | + | 3327 → 3032 (3348) | 122 | нет пробы | v— +0 |  |
| 87 | rusprofile-ru | OK → DEGRADED | 26.2 | нет | status,walls,pixels,a11y | + | 3038 → 3225 (3311) | 100 | нет пробы | v— +0 |  |
| 88 | aviasales-ru | OK → DEGRADED | 20.6 | нет | status,walls,pixels,a11y | + | 3225 → 3254 (3322) | 89 | нет пробы | v— +0 |  |
| 89 | sovcombank-ru | NET_FAIL → NET_FAIL | 5.2 | нет | status,walls,pixels,a11y |  | 3256 → 3258 (3261) | 23 | нет пробы | v— +0 |  |
| 90 | vc-ru | TIMEOUT → HUNG | 42.2 | нет | walls,pixels,a11y |  | 458 → 412 (1124) | 0 | нет пробы | v— +0 |  |
| 91 | auto-ru | OK → DEGRADED | 18.8 | нет | walls,pixels,a11y | + | 422 → 1651 (1651) | 70 | нет пробы | v— +0 |  |
| 92 | azbyka-ru | OK → OK | 9.4 | нет | a11y |  | 1505 → 1443 (1663) | 35 | v— +0 | v— +0 |  |
| 93 | uchi-ru | OK → OK | 3.9 | нет | pixels |  | 1444 → 1994 (2009) | 71 | v— +0 | v— +0 |  |
| 94 | nspk-ru | NET_FAIL → NET_FAIL | 0.3 | нет | status,walls,pixels,a11y |  | 1994 → 1985 (1994) | 24 | нет пробы | v— +0 |  |
| 95 | kion-ru | DEGRADED → TIMEOUT | 40.2 | нет | walls,pixels,a11y |  | 1980 → 2396 (2401) | 164 | нет пробы | v— +0 |  |
| 96 | playground-ru | DEGRADED → DEGRADED | 29.7 | нет | status,walls,pixels,a11y | + | 2377 → 2240 (2628) | 162 | нет пробы | v— +0 |  |
| 97 | sportbox-ru | TIMEOUT → HUNG | 47.4 | нет | status,walls,pixels,a11y |  | 2255 → 410 (2306) | -542 | нет пробы | v— +0 |  |
| 98 | smotrim-ru | HUNG → DEGRADED | 15.0 | нет | walls,pixels,a11y | + | 418 → 1599 (1633) | 46 | нет пробы | v— +8 |  |
| 99 | dellin-ru | SITE_REFUSED → SITE_REFUSED | 6.1 | нет | status,walls,pixels,a11y | + | 1599 → 1426 (1633) | 20 | нет пробы | v— +0 |  |
| 100 | stihi-ru | OK → DEGRADED | 6.2 | нет | walls,pixels,a11y | + | 1424 → 1803 (1803) | 32 | нет пробы | —— +0 |  |
| 101 | s7-ru | OK → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 1803 → 1822 (1823) | 54 | нет пробы | v— +0 |  |
| 102 | gazeta-ru | BROKEN_RENDER → BROKEN_RENDER | 5.8 | нет | status,walls,pixels,a11y | + | 1847 → 1738 (1911) | 23 | нет пробы | v— +0 |  |
| 103 | irecommend-ru | OK → DEGRADED | 30.9 | нет | walls,pixels,a11y | + | 1740 → 2095 (2116) | 278 | нет пробы | v— +0 |  |
| 104 | eapteka-ru | DEGRADED → TIMEOUT | 45.3 | нет | status,walls,pixels,a11y |  | 2093 → 2485 (2486) | 181 | нет пробы | v— +0 |  |
| 105 | radiopotok-ru | OK → DEGRADED | 18.4 | нет | exceptions |  | 458 → 1372 (1417) | 83 | v— +0 | v— +0 |  |
| 106 | sudrf-ru | DEGRADED → DEGRADED | 1.1 | да | — |  | 1373 → 1331 (1402) | 8 | —— +0 | —— +0 |  |
| 107 | gdebenz-ru | OK → DEGRADED | 23.7 | нет | walls,pixels,a11y | + | 1314 → 2017 (2087) | 143 | нет пробы | —— +0 |  |
| 108 | lamoda-ru | OK → BROKEN_RENDER | 13.9 | нет | status,pixels,a11y | + | 2100 → 2110 (2213) | 76 | нет пробы | —— +0 |  |
| 109 | prodoctorov-ru | OK → DEGRADED | 6.8 | нет | pixels,a11y | + | 2111 → 2252 (2252) | 49 | нет пробы | v— +0 |  |
| 110 | aniwaves-ru | TIMEOUT → DEGRADED | 7.4 | нет | status,walls,pixels,a11y | + | 2253 → 2484 (2490) | 47 | нет пробы | v— +0 |  |
| 111 | matchtv-ru | DEGRADED → DEGRADED | 34.2 | нет | walls,pixels,a11y | + | 2486 → 4845 (4959) | 223 | нет пробы | v— +0 |  |
| 112 | domclick-ru | SITE_REFUSED → SITE_REFUSED | 10.8 | нет | status,a11y |  | 4356 → 3297 (4933) | 71 | —— +0 | v— +0 | нет V |
| 113 | 1tv-ru | HUNG → DEGRADED | 32.3 | нет | status,walls,pixels,a11y | + | 3297 → 4089 (4089) | 161 | нет пробы | v— +0 |  |
| 114 | ntv-ru | DEGRADED → DEGRADED | 11.8 | нет | status,walls,pixels,a11y | + | 4098 → 3998 (4169) | 109 | нет пробы | v— +0 |  |
| 115 | pravda-ru | OK → DEGRADED | 8.3 | нет | status,walls,pixels,a11y | + | 4002 → 4155 (4155) | 71 | нет пробы | v— +0 |  |
| 116 | heroeswm-ru | OK → DEGRADED | 11.3 | нет | status,walls,pixels,a11y | + | 4161 → 4691 (4691) | 132 | нет пробы | v— +0 |  |
| 117 | iamcook-ru | DEGRADED → HUNG | 47.1 | нет | status,walls,pixels,a11y |  | 4691 → 420 (4808) | -1201 | нет пробы | v— +0 |  |
| 118 | mvideo-ru | BROKEN_RENDER → BROKEN_RENDER | 0.9 | нет | status,walls,pixels,a11y | + | 420 → 1042 (1042) | 29 | нет пробы | —— +0 |  |
| 119 | soccer365-ru | TIMEOUT → DEGRADED | 23.2 | нет | walls,pixels,a11y | + | 1053 → 1841 (1841) | 90 | нет пробы | v— +0 |  |
| 120 | litmarket-ru | NET_FAIL → DEGRADED | 23.7 | нет | walls,pixels,a11y | + | 465 → 1586 (1685) | 86 | нет пробы | v— +0 |  |
| 121 | wartank-ru | OK → OK | 1.6 | да | — |  | 1502 → 1522 (1522) | 12 | —— +0 | —— +0 |  |
| 122 | sport-express-ru | DEGRADED → DEGRADED | 22.2 | нет | walls,pixels,a11y | + | 1480 → 1915 (1984) | 140 | нет пробы | v— +0 |  |
| 123 | minecraft-inside-ru | OK → OK | 12.7 | да | — |  | 1916 → 2024 (2158) | 75 | v— +0 | v— +0 |  |
| 124 | popcornnews-ru | OK → OK | 14.6 | нет | a11y |  | 2026 → 2136 (2147) | 191 | v— +0 | v— +0 |  |
| 125 | forbes-ru | DEGRADED → OK | 1.0 | нет | a11y |  | 2132 → 2350 (2350) | 69 | —— +0 | v— +0 | нет V |
| 126 | yoomoney-ru | OK → DEGRADED | 13.0 | нет | walls,pixels,a11y | + | 2353 → 2716 (2976) | 165 | нет пробы | v— +0 |  |
| 127 | progorod43-ru | OK → TIMEOUT | 40.2 | нет | walls,pixels,a11y |  | 2740 → 2787 (2796) | 96 | нет пробы | v— +0 |  |
| 128 | sefan-ru | OK → OK | 0.6 | да | — |  | 2780 → 2755 (2791) | 23 | —— +0 | —— +0 |  |
| 129 | hibiny-ru | OK → TIMEOUT | 0.0 | нет | walls,pixels,a11y |  | 2754 → 2568 (2756) | 194 | нет пробы | v— +0 |  |
| 130 | avidreaders-ru | OK → TIMEOUT | 0.0 | нет | status,walls,pixels,a11y |  | 2568 → 2549 (2570) | 185 | нет пробы | v— +0 |  |
| 131 | litboom-ru | OK → TIMEOUT | 0.0 | нет | status,walls,pixels,a11y |  | 2548 → 2548 (2549) | 202 | нет пробы | v— +0 |  |
| 132 | litgorod-ru | OK → TIMEOUT | 0.0 | нет | status,walls,pixels,a11y |  | 2548 → 2548 (2549) | 210 | нет пробы | v— +0 |  |
| 133 | progoroduhta-ru | OK → TIMEOUT | 0.0 | нет | status,walls,pixels,a11y |  | 2548 → 2548 (2549) | 190 | нет пробы | v— +0 |  |
| 134 | playwekings-ru | TIMEOUT → TIMEOUT | 0.0 | нет | status,pixels,a11y |  | 2548 → 2548 (2550) | 201 | нет пробы | v— +0 |  |
| 135 | prochepetsk-ru | OK → DEGRADED | 14.6 | нет | walls,pixels,a11y | + | 458 → 1259 (1271) | 63 | нет пробы | v— +0 |  |
| 136 | lipetsknews-ru | OK → DEGRADED | 21.3 | нет | exceptions |  | 1247 → 1221 (1247) | 33 | v— +0 | v— +0 |  |
| 137 | ngs-ru | HUNG → TIMEOUT | 40.2 | нет | walls,pixels,a11y |  | 1221 → 2017 (2087) | 27 | нет пробы | v— +0 |  |
| 138 | mosreg-ru | OK → DEGRADED | 18.2 | нет | walls,pixels,a11y | + | 2017 → 1796 (2128) | 71 | нет пробы | v— +0 |  |
| 139 | evotor-ru | OK → DEGRADED | 10.1 | нет | walls,pixels,a11y | + | 1815 → 2633 (2690) | 71 | нет пробы | v— +0 |  |
| 140 | klerk-ru | DEGRADED → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 2636 → 2937 (2981) | 157 | нет пробы | v— +0 |  |
| 141 | gid-ru | OK → DEGRADED | 6.8 | нет | walls,pixels,a11y | + | 2938 → 2788 (3028) | 81 | нет пробы | v— +0 |  |
| 142 | nso-ru | TIMEOUT → TIMEOUT | 45.4 | нет | walls,pixels,a11y |  | 2788 → 4647 (4658) | 337 | нет пробы | —— +0 |  |
| 143 | lesta-ru | DEGRADED → DEGRADED | 7.9 | нет | walls,pixels,a11y | + | 4654 → 3445 (4660) | 162 | нет пробы | v— +0 |  |
| 144 | ostrovok-ru | TIMEOUT → DEGRADED | 14.6 | нет | walls,pixels,a11y | + | 3460 → 4579 (5457) | 295 | нет пробы | v— +0 |  |
| 145 | lenreg-ru | OK → DEGRADED | 7.1 | — | — | + | 4583 → 4261 (4584) | 68 | нет пробы | —— +0 |  |
| 146 | fontanka-ru | TIMEOUT → TIMEOUT | 45.5 | нет | status,walls,pixels,a11y |  | 4267 → 4937 (5352) | 326 | нет пробы | v— +0 |  |
| 147 | happ-su | DEGRADED → OK | 2.3 | да | — |  | 4938 → 4213 (4938) | 51 | —— +0 | —— +0 |  |
| 148 | e1-ru | DEGRADED → TIMEOUT | 40.3 | нет | status,walls,pixels,a11y |  | 4213 → 4070 (4216) | 247 | нет пробы | v— +0 |  |
| 149 | cloudpayments-ru | DEGRADED → DEGRADED | 8.8 | нет | walls,pixels,a11y | + | 4070 → 4562 (4562) | 110 | нет пробы | v— +0 |  |
| 150 | loveplanet-ru | OK → DEGRADED | 16.7 | нет | exceptions,a11y |  | 457 → 1042 (1062) | 38 | v— +0 | v— +0 |  |
| 151 | khl-ru | DEGRADED → OK | 13.2 | нет | pixels,a11y |  | 1042 → 1891 (1961) | 79 | vh +329 | v— +0 | лишняя H |
| 152 | dnevnik-ru | DEGRADED → DEGRADED | 8.0 | нет | pixels,a11y | + | 1903 → 2070 (2110) | 66 | нет пробы | v— +0 |  |
| 153 | cikrf-ru | NET_FAIL → DEGRADED | 9.9 | — | — | + | 2070 → 2028 (2138) | 73 | нет пробы | —— +0 |  |
| 154 | detmir-ru | DEGRADED → DEGRADED | 14.8 | нет | status,walls,pixels,a11y | + | 2035 → 2517 (2517) | 218 | нет пробы | v— +0 |  |
| 155 | mamba-ru | BROKEN_RENDER → TIMEOUT | 45.3 | нет | status,walls,pixels,a11y |  | 2518 → 2371 (2519) | 95 | нет пробы | v— +0 |  |
| 156 | rp5-ru | OK → DEGRADED | 9.8 | нет | walls,pixels,a11y | + | 2371 → 3267 (3267) | 75 | нет пробы | v— +0 |  |
| 157 | profinance-ru | OK → DEGRADED | 7.9 | нет | status,walls,pixels,a11y | + | 3267 → 3205 (3345) | 91 | нет пробы | —— +0 |  |
| 158 | vesti-ru | OK → DEGRADED | 12.4 | нет | status,walls,pixels,a11y | + | 3207 → 3282 (3333) | 85 | нет пробы | v— +0 |  |
| 159 | sutochno-ru | DEGRADED → DEGRADED | 14.3 | нет | walls,pixels,a11y | + | 3282 → 3480 (3480) | 95 | нет пробы | v— +0 |  |
| 160 | letu-ru | BROKEN_RENDER → BROKEN_RENDER | 11.4 | нет | status,pixels,a11y | + | 3480 → 3607 (3615) | 80 | нет пробы | v— +0 |  |
| 161 | urfu-ru | HUNG → DEGRADED | 24.4 | нет | status,walls,pixels,a11y | + | 3609 → 3890 (3943) | 136 | нет пробы | v— +0 |  |
| 162 | tanki-su | HUNG → DEGRADED | 19.2 | нет | walls,pixels,a11y | + | 3890 → 4283 (4283) | 95 | нет пробы | v— +0 |  |
| 163 | t-j-ru | OK → DEGRADED | 15.6 | нет | status,walls,pixels,a11y | + | 4301 → 4246 (4305) | 59 | нет пробы | v— +0 |  |
| 164 | komus-ru | OK → TIMEOUT | 45.2 | нет | status,pixels,a11y |  | 4250 → 4759 (4761) | 157 | нет пробы | —— +0 |  |
| 165 | topwar-ru | OK → DEGRADED | 16.9 | нет | exceptions,pixels,a11y |  | 466 → 1450 (1488) | 39 | v— +0 | v— +0 |  |
| 166 | cnews-ru | DEGRADED → DEGRADED | 18.5 | нет | status,walls,pixels,a11y | + | 1430 → 1832 (1933) | 107 | нет пробы | v— +0 |  |
| 167 | news-ru | OK → DEGRADED | 25.7 | нет | walls,pixels,a11y | + | 1854 → 2023 (2262) | 128 | нет пробы | v— +0 |  |
| 168 | skyeng-ru | DEGRADED → DEGRADED | 17.9 | нет | walls,pixels,a11y | + | 2024 → 2348 (2348) | 87 | нет пробы | v— +0 |  |
| 169 | b2b-center-ru | OK → DEGRADED | 12.2 | нет | status,walls,pixels,a11y | + | 2350 → 2706 (2758) | 75 | нет пробы | v— +0 |  |
| 170 | vz-ru | DEGRADED → DEGRADED | 10.4 | нет | walls,pixels,a11y | + | 2708 → 3127 (3151) | 169 | нет пробы | v— +0 |  |
| 171 | dtf-ru | DEGRADED → DEGRADED | 41.3 | нет | walls,pixels,a11y | + | 3128 → 3523 (3642) | 167 | нет пробы | v— +0 |  |
| 172 | spbu-ru | OK → DEGRADED | 35.9 | нет | walls,pixels,a11y | + | 3524 → 3764 (3764) | 177 | нет пробы | v— +0 |  |
| 173 | film-ru | DEGRADED → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3765 → 3853 (4006) | 214 | нет пробы | vh +15 |  |
| 174 | livelib-ru | DEGRADED → HUNG | 47.1 | нет | status,walls,pixels,a11y |  | 3798 → 418 (3881) | -1186 | нет пробы | v— +0 |  |
| 175 | sima-land-ru | DEGRADED → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 410 → 658 (658) | 2 | нет пробы | v— +0 |  |
| 176 | cyberleninka-ru | OK → OK | 15.0 | да | — |  | 658 → 1533 (1566) | 36 | v— +0 | v— +0 |  |
| 177 | ati-su | DEGRADED → DEGRADED | 27.6 | нет | walls,pixels,a11y | + | 1533 → 1964 (2124) | 167 | нет пробы | v— +0 |  |
| 178 | perekrestok-ru | OK → BROKEN_RENDER | 15.3 | нет | status,pixels,a11y | + | 1901 → 1832 (2015) | 65 | нет пробы | v— +0 |  |
| 179 | trudvsem-ru | OK → DEGRADED | 20.0 | нет | walls,pixels,a11y | + | 1831 → 2103 (2137) | 68 | нет пробы | v— +0 |  |
| 180 | woman-ru | OK → TIMEOUT | 40.3 | нет | status,walls,pixels,a11y |  | 458 → 788 (820) | 2 | нет пробы | v— +0 |  |
| 181 | mts-link-ru | TIMEOUT → TIMEOUT | 41.5 | нет | walls,pixels,a11y |  | 788 → 2887 (3123) | 72 | нет пробы | v— +0 |  |
| 182 | afisha-ru | BROKEN_RENDER → BROKEN_RENDER | 1.1 | нет | walls,a11y |  | 2877 → 2971 (2971) | 66 | —— +0 | v— +0 | нет V |
| 183 | tatar-ru | OK → OK | 8.3 | да | — |  | 2980 → 2924 (3049) | 97 | v— +0 | v— +0 |  |
| 184 | 5ka-ru | OK → BROKEN_RENDER | 6.8 | нет | status,pixels,a11y | + | 2958 → 3147 (3147) | 55 | нет пробы | v— +0 |  |
| 185 | tgstat-ru | DEGRADED → DEGRADED | 13.0 | нет | walls,pixels,a11y | + | 3154 → 3297 (3381) | 122 | нет пробы | v— +0 |  |
| 186 | vgtimes-ru | OK → DEGRADED | 13.6 | нет | walls,pixels,a11y | + | 3324 → 3575 (3672) | 75 | нет пробы | v— +0 |  |
| 187 | labirint-ru | TIMEOUT → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3581 → 4037 (4096) | 227 | нет пробы | v— +0 |  |
| 188 | barbars-ru | OK → DEGRADED | 5.9 | нет | pixels,a11y | + | 4048 → 4082 (4130) | 77 | нет пробы | —— +0 |  |
| 189 | ingos-ru | DEGRADED → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 4086 → 4096 (4160) | 218 | нет пробы | v— +0 |  |
| 190 | lemanapro-ru | SITE_REFUSED → SITE_REFUSED | 6.3 | нет | status,walls,pixels,a11y | + | 4095 → 3420 (4114) | 87 | нет пробы | v— +0 |  |
| 191 | citilink-ru | DEAD → DEGRADED | 10.8 | нет | status,walls,pixels,a11y | + | 3428 → 3498 (3498) | 92 | нет пробы | v— +0 |  |
| 192 | sportmaster-ru | DEAD → SITE_REFUSED | 6.2 | нет | status,walls,pixels,a11y | + | 3501 → 3463 (3508) | 53 | нет пробы | v— +0 |  |
| 193 | kuper-ru | DEAD → TIMEOUT | 45.2 | нет | pixels,a11y |  | 3463 → 3306 (3566) | 54 | нет пробы | v— +0 |  |
| 194 | kaspersky-ru | DEAD → DEGRADED | 9.7 | нет | status,walls,pixels,a11y | + | 3313 → 3481 (3647) | 205 | нет пробы | v— +0 |  |
| 195 | megamarket-ru | OK → BROKEN_RENDER | 4.0 | нет | pixels,a11y | + | 99 → 692 (729) | 10 | нет пробы | —— +0 |  |
| 196 | eldorado-ru | OK → DEGRADED | 14.3 | нет | status,walls,pixels,a11y | + | 692 → 2586 (2586) | 104 | нет пробы | v— +0 |  |
| 197 | leroymerlin-ru | SITE_REFUSED → DEGRADED | 5.5 | — | — | + | 2624 → 2436 (2650) | 30 | нет пробы | —— +0 |  |
| 198 | nalog-gov-ru | DEGRADED → DEGRADED | 8.0 | нет | status,walls,pixels,a11y | + | 2436 → 2878 (2883) | 51 | нет пробы | v— +0 |  |
| 199 | pfr-gov-ru | OK → DEGRADED | 21.7 | нет | status,walls,pixels,a11y | + | 2878 → 3310 (3319) | 99 | нет пробы | v— +0 |  |
| 200 | sfr-gov-ru | HUNG → DEGRADED | 27.2 | нет | walls,pixels,a11y | + | 3310 → 3448 (3458) | 92 | нет пробы | v— +0 |  |
| 201 | google-com | OK → OK | 19.3 | нет | pixels |  | 3184 → 2748 (3221) | 39 | vh +13713 | —— +0 | лишняя H, лишняя V |
| 202 | cloudflare-com | DEGRADED → HUNG | 42.1 | нет | status,walls,pixels,a11y |  | 2749 → 410 (3528) | -436 | нет пробы | v— +0 |  |
| 203 | microsoft-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 420 → 962 (962) | 74 | нет пробы | v— +0 |  |
| 204 | apple-com | OK → DEGRADED | 7.5 | нет | status,walls,pixels,a11y | + | 968 → 1826 (1960) | 69 | нет пробы | v— +0 |  |
| 205 | youtube-com | TIMEOUT → BROKEN_RENDER | 11.2 | нет | status,pixels,a11y | + | 1827 → 1994 (2109) | 81 | нет пробы | v— +0 |  |
| 206 | instagram-com | NET_FAIL → DEGRADED | 10.4 | нет | status,pixels,a11y | + | 1995 → 2547 (2547) | 83 | нет пробы | v— +0 |  |
| 207 | linkedin-com | TIMEOUT → DEGRADED | 16.8 | нет | status,walls,pixels,a11y | + | 2547 → 2501 (2575) | 103 | нет пробы | —— +0 |  |
| 208 | amazon-com | BROKEN_RENDER → BROKEN_RENDER | 7.0 | нет | status,walls,pixels,a11y | + | 2502 → 2580 (2580) | 69 | нет пробы | v— +0 |  |
| 209 | github-com | HUNG → TIMEOUT | 45.3 | нет | walls,pixels,a11y |  | 2580 → 3616 (3814) | 184 | нет пробы | v— +0 |  |
| 210 | wikipedia-org | OK → OK | 3.0 | да | — |  | 457 → 986 (993) | 6 | v— +0 | v— +0 |  |
| 211 | netflix-com | SITE_REFUSED → OK | 13.3 | нет | pixels,a11y |  | 987 → 1814 (1874) | 98 | vh +186 | v— +0 | лишняя H |
| 212 | x-com | TIMEOUT → OK | 4.4 | нет | a11y |  | 1820 → 1957 (1957) | 47 | v— +0 | —— -15 | лишняя V |
| 213 | icloud-com | BROKEN_RENDER → BROKEN_RENDER | 4.6 | нет | walls,exceptions,pixels,a11y |  | 1957 → 2288 (2383) | 57 | —— +0 | —— +0 |  |
| 214 | pinterest-com | BROKEN_RENDER → BROKEN_RENDER | 28.5 | нет | exceptions,a11y |  | 2281 → 3091 (3153) | 110 | v— +186 | v— +0 |  |
| 215 | tiktok-com | BROKEN_RENDER → BROKEN_RENDER | 24.8 | нет | status,pixels,a11y | + | 3091 → 3177 (3253) | 120 | нет пробы | —— +0 |  |
| 216 | yahoo-com | OK → DEGRADED | 16.7 | нет | status,walls,pixels,a11y | + | 3177 → 4470 (4470) | 114 | нет пробы | v— +0 |  |
| 217 | adobe-com | HUNG → BROKEN_RENDER | 8.6 | нет | status,walls,pixels,a11y | + | 4470 → 5139 (5153) | 72 | нет пробы | v— +0 |  |
| 218 | zoom-us | TIMEOUT → DEGRADED | 24.2 | нет | status,walls,pixels,a11y | + | 5140 → 5284 (5557) | 140 | нет пробы | v— +0 |  |
| 219 | roblox-com | DEGRADED → DEGRADED | 19.6 | нет | status,walls,pixels,a11y | + | 5224 → 5227 (5388) | 119 | нет пробы | v— +0 |  |
| 220 | spotify-com | OK → BROKEN_RENDER | 10.3 | нет | status,walls,pixels,a11y | + | 5228 → 5172 (5228) | 83 | нет пробы | —— +12 |  |
| 221 | baidu-com | OK → TIMEOUT | 45.3 | нет | status,pixels,a11y |  | 5170 → 5022 (5170) | 182 | нет пробы | —— +0 |  |
| 222 | qq-com | TIMEOUT → DEGRADED | 15.7 | нет | status,walls,pixels,a11y | + | 5022 → 5040 (5146) | 147 | нет пробы | v— +0 |  |
| 223 | vimeo-com | TIMEOUT → TIMEOUT | 45.2 | нет | walls,pixels,a11y |  | 5040 → 4893 (5040) | 59 | нет пробы | v— +0 |  |
| 224 | chatgpt-com | SITE_REFUSED → TIMEOUT | 45.2 | нет | pixels,a11y |  | 4893 → 4825 (4893) | 53 | нет пробы | —h +200 |  |
| 225 | t-me | NET_FAIL → DEGRADED | 4.0 | нет | exceptions |  | 456 → 1099 (1105) | 12 | v— +0 | v— +0 |  |
| 226 | reddit-com | BROKEN_RENDER → SITE_REFUSED | 0.9 | да | — |  | 1099 → 1127 (1128) | 8 | v— +0 | —— +0 | лишняя V |
| 227 | epicgames-com | NET_FAIL → SITE_REFUSED | 3.2 | нет | exceptions |  | 1127 → 1318 (1318) | 36 | —— +0 | —— +0 |  |
| 228 | openai-com | DEGRADED → DEGRADED | 22.0 | нет | status,walls,pixels,a11y | + | 1324 → 2143 (2201) | 116 | нет пробы | v— +0 |  |
| 229 | samsung-com | BROKEN_RENDER → DEGRADED | 31.1 | нет | status,walls,pixels,a11y | + | 2155 → 2449 (2634) | 132 | нет пробы | v— +0 |  |
| 230 | dropbox-com | DEGRADED → OK | 26.8 | да | — |  | 2452 → 2908 (2938) | 126 | v— +0 | v— +0 |  |
| 231 | intuit-com | HUNG → TIMEOUT | 45.7 | нет | status,walls,pixels,a11y |  | 2909 → 3283 (3290) | 197 | нет пробы | v— +0 |  |
| 232 | nih-gov | SITE_REFUSED → BROKEN_RENDER | 8.0 | нет | status,pixels,a11y | + | 3289 → 3101 (3294) | 64 | нет пробы | —— +0 |  |
| 233 | snapchat-com | TIMEOUT → DEGRADED | 11.1 | нет | status,walls,pixels,a11y | + | 3102 → 3518 (3518) | 73 | нет пробы | v— +0 |  |
| 234 | archive-org | DEGRADED → NET_FAIL | 30.4 | — | — |  | 3521 → 2615 (3526) | 161 | —— +0 | — |  |
| 235 | godaddy-com | TIMEOUT → BROKEN_RENDER | 2.7 | нет | status |  | 2618 → 2734 (2802) | 46 | —— +0 | —— +0 |  |
| 236 | tumblr-com | HUNG → DEGRADED | 14.3 | нет | status,walls,pixels,a11y | + | 2741 → 2781 (2794) | 65 | нет пробы | v— +0 |  |
| 237 | nytimes-com | TIMEOUT → HUNG | 46.8 | нет | status,walls,pixels,a11y |  | 2818 → 411 (2895) | -1065 | нет пробы | v— +8 |  |
| 238 | shopify-com | OK → DEGRADED | 15.3 | нет | status,walls,pixels,a11y | + | 411 → 2092 (2108) | 57 | нет пробы | v— +0 |  |
| 239 | paypal-com | OK → DEGRADED | 32.0 | нет | status,walls,pixels,a11y | + | 2037 → 3461 (3461) | 107 | нет пробы | v— +0 |  |
| 240 | discord-com | TIMEOUT → OK | 17.3 | нет | pixels,a11y |  | 197 → 2427 (2427) | 126 | v— +0 | v— +0 |  |
| 241 | t-online-de | TIMEOUT → OK | 21.0 | нет | pixels,a11y |  | 2439 → 2654 (2724) | 133 | vh +2166 | —— +0 | лишняя H, лишняя V |
| 242 | flickr-com | DEGRADED → DEGRADED | 7.7 | нет | walls,pixels,a11y | + | 2654 → 2744 (2806) | 76 | нет пробы | v— +0 |  |
| 243 | soundcloud-com | TIMEOUT → DEGRADED | 7.2 | нет | walls,pixels,a11y | + | 2745 → 2745 (2825) | 70 | нет пробы | v— +0 |  |
| 244 | theguardian-com | OK → TIMEOUT | 0.0 | нет | walls,pixels,a11y |  | 2752 → 2242 (2784) | 26 | нет пробы | v— +0 |  |
| 245 | medium-com | HUNG → DEAD | 0.0 | нет | status,pixels,a11y |  | 448 → 448 (448) | 0 | нет пробы | —— +0 |  |
| 246 | cnn-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 458 → 1430 (1432) | 58 | нет пробы | v— +0 |  |
| 247 | ebay-com | HUNG → SITE_REFUSED | 1.9 | да | — |  | 1414 → 1492 (1562) | 19 | —— +0 | —— +0 |  |
| 248 | forbes-com | DEGRADED → DEGRADED | 7.5 | нет | status,walls,pixels,a11y | + | 1493 → 2323 (2323) | 82 | нет пробы | —— -15 |  |
| 249 | bbc-com | HUNG → DEGRADED | 13.2 | нет | status,walls,pixels,a11y | + | 2350 → 2596 (2596) | 130 | нет пробы | v— +0 |  |
| 250 | sciencedirect-com | DEGRADED → DEGRADED | 13.3 | нет | status,walls,pixels,a11y | + | 2669 → 3245 (3245) | 139 | нет пробы | v— +0 |  |
| 251 | mit-edu | OK → DEGRADED | 9.9 | нет | status,walls,pixels,a11y | + | 3250 → 3387 (3883) | 98 | нет пробы | v— +0 |  |
| 252 | twitch-tv | BROKEN_RENDER → BROKEN_RENDER | 19.6 | нет | status,walls,pixels,a11y | + | 3376 → 2993 (3384) | 68 | нет пробы | —— +0 |  |
| 253 | researchgate-net | DEGRADED → DEGRADED | 10.8 | нет | status,pixels,a11y | + | 2997 → 3021 (3027) | 61 | нет пробы | —— +0 |  |
| 254 | stripe-com | TIMEOUT → DEGRADED | 11.2 | нет | walls,pixels,a11y | + | 2972 → 3661 (3868) | 94 | нет пробы | v— +0 |  |
| 255 | sourceforge-net | OK → SITE_REFUSED | 2.1 | да | — |  | 184 → 751 (755) | 31 | —— +0 | —— +0 |  |
| 256 | namecheap-com | NET_FAIL → SITE_REFUSED | 2.5 | нет | status,exceptions,a11y |  | 754 → 974 (974) | 46 | —— +0 | v— +0 | нет V |
| 257 | hubspot-com | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 981 → 1861 (1861) | 180 | нет пробы | v— +0 |  |
| 258 | roku-com | TIMEOUT → OK | 23.9 | да | — |  | 1873 → 2987 (3129) | 169 | v— +0 | vh +8 | нет H |
| 259 | linktr-ee | TIMEOUT → DEGRADED | 27.5 | нет | walls,pixels,a11y | + | 3014 → 3338 (3389) | 118 | нет пробы | v— +0 |  |
| 260 | reuters-com | SITE_REFUSED → DEGRADED | 8.1 | нет | status,pixels,a11y | + | 3340 → 3505 (3505) | 64 | нет пробы | —— +0 |  |
| 261 | weather-com | SITE_REFUSED → DEGRADED | 15.4 | нет | status,walls,pixels,a11y | + | 3512 → 3701 (3720) | 95 | нет пробы | —— +0 |  |
| 262 | hp-com | OK → TIMEOUT | 46.9 | нет | status,walls,pixels,a11y |  | 3717 → 3919 (3919) | 130 | нет пробы | v— +0 |  |
| 263 | springer-com | NET_FAIL → NET_FAIL | 15.9 | нет | status,walls,pixels,a11y |  | 3927 → 2890 (3932) | 68 | —— +0 | v— +0 | нет V |
| 264 | www-gov-uk | OK → OK | 5.5 | нет | pixels |  | 2896 → 2746 (2896) | 52 | v— +0 | v— +0 |  |
| 265 | autodesk-com | SITE_REFUSED → DEGRADED | 24.3 | нет | status,walls,pixels,a11y | + | 2751 → 3325 (3468) | 184 | нет пробы | v— +0 |  |
| 266 | nature-com | NET_FAIL → DEGRADED | 6.7 | нет | status,walls,pixels,a11y | + | 3329 → 3336 (3377) | 78 | нет пробы | v— +0 |  |
| 267 | steampowered-com | TIMEOUT → DEGRADED | 16.6 | нет | status,walls,pixels,a11y | + | 3410 → 3010 (3444) | 113 | нет пробы | v— +0 |  |
| 268 | salesforce-com | TIMEOUT → HUNG | 47.2 | нет | status,walls,pixels,a11y |  | 3014 → 411 (3923) | -1363 | нет пробы | vh +15 |  |
| 269 | alibaba-com | HUNG → DEGRADED | 24.0 | нет | walls,pixels,a11y | + | 411 → 1987 (1987) | 102 | нет пробы | v— +0 |  |
| 270 | mi-com | HUNG → BROKEN_RENDER | 18.4 | нет | status,walls,pixels,a11y | + | 265 → 2312 (2312) | 98 | нет пробы | v— +0 |  |
| 271 | wiley-com | TIMEOUT → TIMEOUT | 45.5 | нет | status,walls,pixels,a11y |  | 2338 → 2107 (2558) | 185 | нет пробы | v— +0 |  |
| 272 | etsy-com | SITE_REFUSED → SITE_REFUSED | 1.2 | нет | pixels |  | 2105 → 1525 (2105) | 60 | v— +0 | —— +0 | лишняя V |
| 273 | bilibili-com | TIMEOUT → DEGRADED | 7.1 | нет | status,walls,pixels,a11y | + | 1527 → 2863 (2980) | 95 | нет пробы | v— +0 |  |
| 274 | dell-com | HUNG → DEGRADED | 14.8 | нет | exceptions,a11y |  | 2885 → 2344 (2885) | 81 | v— +0 | v— +0 |  |
| 275 | naver-com | DEGRADED → DEGRADED | 6.9 | нет | exceptions,a11y |  | 2345 → 3017 (3017) | 92 | v— +0 | v— +0 |  |
| 276 | slack-com | TIMEOUT → HUNG | 42.4 | нет | walls,pixels,a11y |  | 3027 → 410 (4153) | -631 | нет пробы | v— +0 |  |
| 277 | ea-com | DEGRADED → DEAD | 0.0 | нет | status,walls,pixels,a11y |  | 410 → 463 (1194) | -0 | нет пробы | v— +0 |  |
| 278 | mobile-de | SITE_REFUSED → SITE_REFUSED | 2.1 | нет | status,a11y |  | 466 → 839 (839) | 6 | v— +0 | v— +0 |  |
| 279 | nasa-gov | TIMEOUT → DEGRADED | 16.2 | нет | exceptions,pixels |  | 845 → 2728 (3014) | 116 | v— +2200 | v— +0 |  |
| 280 | brave-com | OK → DEGRADED | 46.2 | нет | walls,pixels,a11y | + | 2731 → 3809 (4256) | 199 | нет пробы | v— +0 |  |
| 281 | tp-link-com | TIMEOUT → DEGRADED | 23.7 | нет | status,walls,pixels,a11y | + | 3916 → 4198 (4198) | 143 | нет пробы | v— +0 |  |
| 282 | cdc-gov | DEGRADED → DEGRADED | 12.5 | нет | status,pixels,a11y | + | 4200 → 4292 (4471) | 91 | нет пробы | v— +0 |  |
| 283 | washingtonpost-com | TIMEOUT → DEGRADED | 20.0 | нет | status,walls,pixels,a11y | + | 4293 → 4828 (4886) | 131 | нет пробы | —— +0 |  |
| 284 | gitlab-com | TIMEOUT → DEGRADED | 11.4 | нет | status,walls,pixels,a11y | + | 4828 → 5235 (5235) | 80 | нет пробы | v— +0 |  |
| 285 | tradingview-com | TIMEOUT → HUNG | 42.3 | нет | status,walls,pixels,a11y |  | 458 → 411 (2075) | 0 | нет пробы | v— +0 |  |
| 286 | nvidia-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 411 → 3042 (3050) | 87 | нет пробы | v— +15 |  |
| 287 | bloomberg-com | TIMEOUT → HUNG | 43.1 | нет | status,walls,pixels,a11y |  | 3042 → 418 (4063) | -88 | нет пробы | v— +0 |  |
| 288 | wsj-com | TIMEOUT → SITE_REFUSED | 2.9 | нет | pixels |  | 425 → 697 (711) | 32 | v— +0 | —— +0 | лишняя V |
| 289 | globo-com | SITE_REFUSED → OK | 34.7 | нет | pixels,a11y |  | 702 → 2247 (2303) | 203 | v— +0 | v— +23 |  |
| 290 | bsky-app | TIMEOUT → TIMEOUT | 45.1 | нет | walls,pixels,a11y |  | 2230 → 2156 (2342) | 127 | нет пробы | v— +0 |  |
| 291 | calendly-com | DEGRADED → TIMEOUT | 40.1 | нет | walls,pixels,a11y |  | 2156 → 2582 (2582) | 164 | нет пробы | v— +0 |  |
| 292 | unsplash-com | HUNG → TIMEOUT | 45.3 | нет | walls,pixels,a11y |  | 2496 → 2340 (2501) | 112 | нет пробы | v— +0 |  |
| 293 | go-com | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 2340 → 2352 (2477) | 123 | нет пробы | v— +0 |  |
| 294 | indeed-com | SITE_REFUSED → SITE_REFUSED | 40.5 | нет | pixels,a11y |  | 2383 → 2550 (2582) | 114 | нет пробы | —— +0 |  |
| 295 | duckduckgo-com | OK → HUNG | 42.1 | нет | walls,pixels,a11y |  | 2553 → 447 (2680) | -890 | нет пробы | v— +15 |  |
| 296 | line-me | TIMEOUT → NET_FAIL | 1.9 | — | — |  | 447 → 591 (591) | 1 | —— +0 | —— +0 |  |
| 297 | claude-ai | NET_FAIL → SITE_REFUSED | 2.0 | нет | status,exceptions,pixels,a11y |  | 591 → 828 (828) | 34 | —— +0 | v— +0 | нет V |
| 298 | steamcommunity-com | DEGRADED → DEGRADED | 12.2 | нет | walls,pixels,a11y | + | 835 → 2032 (2068) | 72 | нет пробы | v— +0 |  |
| 299 | temu-com | OK → DEGRADED | 9.8 | нет | status,pixels,a11y | + | 2081 → 1918 (2172) | 61 | нет пробы | —— +0 |  |
| 300 | dailymotion-com | TIMEOUT → BROKEN_RENDER | 2.2 | нет | walls,a11y |  | 82 → 962 (962) | 40 | —— +0 | v— +0 | нет V |
| 301 | supercell-com | DEGRADED → DEGRADED | 6.6 | нет | walls,pixels,a11y | + | 964 → 3689 (3829) | 55 | нет пробы | v— +0 |  |
| 302 | huawei-com | DEGRADED → DEGRADED | 25.2 | нет | exceptions,pixels,a11y |  | 3689 → 3027 (3697) | 93 | vh +426 | v— +0 | лишняя H |
| 303 | substack-com | NET_FAIL → SITE_REFUSED | 2.2 | нет | exceptions |  | 3043 → 2830 (3171) | 38 | —— +0 | —— +0 |  |
| 304 | taobao-com | HUNG → DEGRADED | 17.5 | нет | walls,pixels,a11y | + | 2832 → 3458 (3458) | 123 | нет пробы | v— +1128 |  |
| 305 | duolingo-com | OK → DEGRADED | 13.9 | нет | status,walls,pixels,a11y | + | 3472 → 3783 (3786) | 122 | нет пробы | v— +0 |  |
| 306 | fandom-com | TIMEOUT → DEGRADED | 15.8 | нет | status,walls,pixels,a11y | + | 3791 → 3933 (4286) | 113 | нет пробы | v— +0 |  |
| 307 | aol-com | TIMEOUT → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3925 → 4148 (4256) | 297 | нет пробы | v— +0 |  |
| 308 | businessinsider-com | TIMEOUT → DEGRADED | 19.0 | нет | status,walls,pixels,a11y | + | 4152 → 4646 (4716) | 163 | нет пробы | v— +0 |  |
| 309 | pixabay-com | NET_FAIL → OK | 11.8 | да | — |  | 4649 → 4352 (4836) | 222 | vh +85 | v— +0 | лишняя H |
| 310 | arxiv-org | OK → DEGRADED | 7.9 | нет | walls,pixels,a11y | + | 4355 → 3783 (4380) | 91 | нет пробы | v— +0 |  |
| 311 | grammarly-com | TIMEOUT → DEGRADED | 11.7 | нет | status,walls,pixels,a11y | + | 3785 → 3511 (3788) | 91 | нет пробы | vh +8 |  |
| 312 | speedtest-net | TIMEOUT → DEGRADED | 12.9 | нет | status,walls,pixels,a11y | + | 3514 → 3418 (3525) | 90 | нет пробы | v— +0 |  |
| 313 | aliexpress-com | BROKEN_RENDER → DEGRADED | 16.9 | нет | status,walls,pixels,a11y | + | 3418 → 3557 (3565) | 116 | нет пробы | v— +0 |  |
| 314 | cnbc-com | TIMEOUT → DEGRADED | 22.5 | нет | status,walls,pixels,a11y | + | 3565 → 3785 (3910) | 134 | нет пробы | v— +0 |  |
| 315 | walmart-com | OK → DEGRADED | 10.7 | нет | status,walls,pixels,a11y | + | 456 → 1162 (1162) | 52 | нет пробы | v— +0 |  |
| 316 | goodreads-com | TIMEOUT → HUNG | 42.7 | нет | status,walls,pixels,a11y |  | 1162 → 411 (1409) | -53 | нет пробы | v— +0 |  |
| 317 | quora-com | TIMEOUT → SITE_REFUSED | 2.3 | нет | exceptions |  | 502 → 774 (774) | 31 | —— +0 | —— +0 |  |
| 318 | shein-com | NET_FAIL → DEGRADED | 14.4 | нет | status,walls,pixels,a11y | + | 783 → 1270 (1310) | 84 | нет пробы | v— +0 |  |
| 319 | npr-org | NET_FAIL → DEGRADED | 36.1 | нет | status,walls,pixels,a11y | + | 1279 → 2062 (2062) | 185 | нет пробы | v— +0 |  |
| 320 | noaa-gov | TIMEOUT → DEGRADED | 20.4 | нет | status,walls,pixels,a11y | + | 2070 → 2511 (2511) | 130 | нет пробы | v— +0 |  |
| 321 | scribd-com | DEGRADED → DEGRADED | 26.3 | нет | exceptions,a11y |  | 2515 → 2571 (2843) | 101 | v— +0 | v— +0 |  |
| 322 | indiatimes-com | TIMEOUT → DEGRADED | 14.8 | нет | status,walls,pixels,a11y | + | 2573 → 4741 (4741) | 212 | нет пробы | v— +15 |  |
| 323 | behance-net | DEAD → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 4750 → 3802 (4805) | 224 | нет пробы | v— +0 |  |
| 324 | foxnews-com | DEAD → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 3819 → 4225 (4225) | 298 | нет пробы | v— +0 |  |
| 325 | eventbrite-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 4228 → 4494 (4494) | 214 | нет пробы | v— +0 |  |
| 326 | slideshare-net | OK → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 4502 → 4305 (4502) | 220 | нет пробы | v— +0 |  |
| 327 | uol-com-br | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 4310 → 4514 (4514) | 248 | нет пробы | v— +0 |  |
| 328 | capcut-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 4519 → 4638 (4638) | 232 | нет пробы | v— +0 |  |
| 329 | ft-com | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 4642 → 4820 (4820) | 222 | нет пробы | v— +0 |  |
| 330 | fast-com | HUNG → OK | 1.3 | нет | a11y |  | 129 → 2184 (2184) | 14 | —— +0 | —— +0 |  |
| 331 | free-fr | TIMEOUT → DEGRADED | 13.6 | нет | status,walls,pixels,a11y | + | 2230 → 2097 (2332) | 43 | нет пробы | —— +0 |  |
| 332 | tandfonline-com | SITE_REFUSED → SITE_REFUSED | 15.5 | да | — |  | 2167 → 1742 (2171) | 55 | —— +0 | —— +0 |  |
| 333 | rakuten-co-jp | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 1749 → 2098 (2098) | 247 | нет пробы | v— +0 |  |
| 334 | deviantart-com | TIMEOUT → SITE_REFUSED | 0.7 | да | — |  | 2120 → 2162 (2162) | 63 | —— +0 | —— +0 |  |
| 335 | tripadvisor-com | SITE_REFUSED → SITE_REFUSED | 1.3 | нет | pixels |  | 2168 → 2345 (2364) | 93 | v— +0 | —— +0 | лишняя V |
| 336 | wps-com | DEGRADED → OK | 4.7 | да | — |  | 2348 → 2798 (2868) | 117 | v— +0 | v— +0 |  |
| 337 | threads-com | TIMEOUT → OK | 16.1 | нет | pixels,a11y |  | 2784 → 3703 (3703) | 106 | v— +0 | v— +0 |  |
| 338 | ca-gov | OK → OK | 10.4 | да | — |  | 3683 → 3838 (3838) | 65 | vh +100 | v— +0 | лишняя H |
| 339 | playstation-com | DEGRADED → DEGRADED | 26.2 | нет | status,walls,pixels,a11y | + | 3802 → 5120 (5162) | 116 | нет пробы | v— +633 |  |
| 340 | usatoday-com | SITE_REFUSED → DEGRADED | 16.8 | нет | status,walls,pixels,a11y | + | 5178 → 3764 (5178) | 179 | нет пробы | —— +0 |  |
| 341 | target-com | OK → DEGRADED | 18.7 | нет | status,walls,pixels,a11y | + | 3769 → 3877 (3880) | 103 | нет пробы | —— +0 |  |
| 342 | ovh-net | OK → DEGRADED | 16.3 | нет | status,walls,pixels,a11y | + | 3877 → 3981 (3997) | 99 | нет пробы | v— +0 |  |
| 343 | atlassian-com | TIMEOUT → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3981 → 5148 (5148) | 219 | нет пробы | —— +0 |  |
| 344 | mdpi-com | DEGRADED → TIMEOUT | 45.8 | нет | status,walls,pixels,a11y |  | 5132 → 5306 (5324) | 223 | нет пробы | v— +0 |  |
| 345 | wix-com | HUNG → TIMEOUT | 40.3 | нет | status,walls,pixels,a11y |  | 223 → 1208 (1324) | 54 | нет пробы | v— +0 |  |
| 346 | accuweather-com | TIMEOUT → OK | 2.5 | нет | pixels,a11y |  | 1210 → 1554 (1583) | 44 | v— +0 | —— +0 | лишняя V |
| 347 | ikea-com | SITE_REFUSED → OK | 5.7 | нет | a11y |  | 1552 → 2711 (2717) | 82 | v— +0 | v— +8 |  |
| 348 | nintendo-com | DEGRADED → TIMEOUT | 41.8 | нет | status,walls,pixels,a11y |  | 2714 → 3001 (3004) | 246 | нет пробы | v— +0 |  |
| 349 | ups-com | TIMEOUT → OK | 4.5 | нет | pixels,a11y |  | 3007 → 3118 (3195) | 147 | —— +0 | v— +0 | нет V |
| 350 | merriam-webster-com | HUNG → SITE_REFUSED | 3.8 | нет | status,pixels,a11y |  | 3118 → 3214 (3233) | 204 | —— +0 | v— +0 | нет V |
| 351 | jotform-com | OK → DEGRADED | 10.4 | нет | status,pixels,a11y | + | 3221 → 3661 (3767) | 115 | нет пробы | —— +0 |  |
| 352 | dailymail-com | HUNG → HUNG | 47.2 | нет | status,walls,pixels,a11y |  | 3661 → 410 (4100) | -916 | нет пробы | —— +42 |  |
| 353 | nike-com | TIMEOUT → HUNG | 42.1 | нет | status,walls,pixels,a11y |  | 415 → 450 (1034) | -0 | нет пробы | —— +0 |  |
| 354 | elpais-com | TIMEOUT → DEGRADED | 26.1 | нет | walls,pixels,a11y | + | 414 → 1573 (1659) | 72 | нет пробы | —— +0 |  |
| 355 | britannica-com | DEGRADED → BROKEN_RENDER | 7.2 | нет | status,walls,pixels,a11y | + | 1475 → 1293 (1531) | 39 | нет пробы | v— +0 |  |
| 356 | perplexity-ai | SITE_REFUSED → BROKEN_RENDER | 6.0 | нет | status,pixels,a11y | + | 1293 → 1330 (1330) | 25 | нет пробы | —— +0 |  |
| 357 | surveymonkey-com | SITE_REFUSED → DEGRADED | 11.3 | нет | status,walls,pixels,a11y | + | 1330 → 1568 (1568) | 80 | нет пробы | v— +0 |  |
| 358 | cambridge-org | TIMEOUT → SITE_REFUSED | 10.1 | нет | status,exceptions,a11y |  | 1575 → 1666 (1828) | 50 | —— +0 | v— +0 | нет V |
| 359 | lemonde-fr | TIMEOUT → DEGRADED | 10.4 | да | — |  | 1675 → 1934 (1934) | 76 | —— +0 | —— +0 |  |
| 360 | kick-com | DEGRADED → HUNG | 42.3 | нет | walls,pixels,a11y |  | 459 → 411 (1375) | -0 | нет пробы | —— +0 |  |
| 361 | cbsnews-com | OK → DEGRADED | 16.3 | нет | status,walls,pixels,a11y | + | 420 → 1844 (2125) | 73 | нет пробы | v— +0 |  |
| 362 | yelp-com | TIMEOUT → SITE_REFUSED | 31.6 | да | — |  | 1840 → 1342 (1923) | 70 | —— +0 | —— +0 |  |
| 363 | viber-com | TIMEOUT → BROKEN_RENDER | 2.1 | да | — |  | 1343 → 1758 (1788) | 63 | v— +0 | v— +0 |  |
| 364 | airbnb-com | DEGRADED → BROKEN_RENDER | 1.5 | нет | walls,a11y |  | 1746 → 1814 (1814) | 72 | —— +0 | —— -15 |  |
| 365 | shopee-com-br | SITE_REFUSED → BROKEN_RENDER | 11.3 | нет | walls,pixels,a11y | + | 1814 → 2168 (2168) | 85 | нет пробы | —— +0 |  |
| 366 | ring-com | TIMEOUT → DEGRADED | 23.3 | нет | walls,pixels,a11y | + | 2173 → 2803 (2982) | 163 | нет пробы | v— +0 |  |
| 367 | marriott-com | DEGRADED → BROKEN_RENDER | 7.7 | нет | status,pixels,a11y | + | 2804 → 2548 (2857) | 70 | нет пробы | —— +0 |  |
| 368 | uber-com | NET_FAIL → DEGRADED | 13.6 | нет | status,walls,pixels,a11y | + | 2548 → 2925 (2954) | 100 | нет пробы | v— +0 |  |
| 369 | itch-io | NET_FAIL → DEGRADED | 12.8 | нет | walls,pixels,a11y | + | 2927 → 2931 (3083) | 106 | нет пробы | v— +0 |  |
| 370 | box-com | DEGRADED → DEGRADED | 14.4 | нет | status,walls,pixels,a11y | + | 2931 → 2889 (2963) | 109 | нет пробы | v— +108 |  |
| 371 | independent-co-uk | TIMEOUT → DEGRADED | 17.5 | нет | status,walls,pixels,a11y | + | 2887 → 3634 (3865) | 225 | нет пробы | v— +0 |  |
| 372 | asus-com | DEGRADED → DEGRADED | 11.2 | нет | walls,pixels,a11y | + | 3635 → 3663 (3852) | 64 | нет пробы | v— +0 |  |
| 373 | allegro-pl | SITE_REFUSED → SITE_REFUSED | 5.9 | нет | status,walls,pixels,a11y | + | 3669 → 3660 (3700) | 31 | нет пробы | —— +0 |  |
| 374 | python-org | OK → DEGRADED | 10.1 | нет | status,walls,pixels,a11y | + | 3660 → 3722 (3730) | 44 | нет пробы | v— +0 |  |
| 375 | mediafire-com | OK → DEGRADED | 8.2 | нет | exceptions,a11y |  | 197 → 1832 (1838) | 104 | v— +0 | v— +0 |  |
| 376 | imgur-com | TIMEOUT → OK | 19.2 | нет | a11y |  | 1827 → 1698 (1849) | 76 | —— +0 | —— +0 |  |
| 377 | homedepot-com | SITE_REFUSED → TIMEOUT | 40.1 | нет | status,pixels,a11y |  | 1698 → 1228 (1699) | 98 | нет пробы | —— +0 |  |
| 378 | bild-de | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1227 → 1228 (1231) | 25 | нет пробы | —— +0 |  |
| 379 | mlb-com | TIMEOUT → TIMEOUT | 40.2 | нет | status,pixels,a11y |  | 1230 → 1242 (1244) | 94 | нет пробы | —— +0 |  |
| 380 | nikkei-com | HUNG → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 1266 → 1406 (1406) | 122 | нет пробы | v— +0 |  |
| 381 | seznam-cz | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1395 → 2004 (2162) | 156 | нет пробы | v— +0 |  |
| 382 | zillow-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1940 → 1977 (1977) | 162 | нет пробы | —— +0 |  |
| 383 | craigslist-org | OK → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1944 → 1855 (1979) | 126 | нет пробы | v— +0 |  |
| 384 | bestbuy-com | SITE_REFUSED → TIMEOUT | 40.1 | нет | status,pixels,a11y |  | 1855 → 1701 (1855) | 3 | нет пробы | —— +0 |  |
| 385 | welt-de | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1693 → 1703 (1703) | 0 | нет пробы | —— +0 |  |
| 386 | wattpad-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1703 → 1711 (1711) | 1 | нет пробы | v— +0 |  |
| 387 | apnews-com | NET_FAIL → SITE_REFUSED | 40.1 | нет | status,walls,pixels,a11y |  | 1711 → 1712 (1712) | 0 | нет пробы | v— +908 |  |
| 388 | lenovo-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1712 → 1722 (1722) | 0 | нет пробы | v— +0 |  |
| 389 | ameblo-jp | TIMEOUT → TIMEOUT | 40.1 | нет | walls,pixels,a11y |  | 1718 → 1718 (1719) | 0 | нет пробы | v— +0 |  |
| 390 | fiverr-com | NET_FAIL → TIMEOUT | 40.9 | нет | status,walls,pixels,a11y |  | 460 → 2199 (2416) | 92 | нет пробы | v— +0 |  |
| 391 | wp-pl | DEGRADED → DEGRADED | 23.9 | нет | status,walls,pixels,a11y | + | 2204 → 3405 (3539) | 99 | нет пробы | —— +0 |  |
| 392 | disneyplus-com | OK → TIMEOUT | 46.5 | нет | status,walls,pixels,a11y |  | 3405 → 5382 (5382) | 137 | нет пробы | v— +0 |  |
| 393 | att-com | SITE_REFUSED → DEGRADED | 40.6 | нет | status,walls,pixels,a11y | + | 5518 → 5715 (6774) | 120 | нет пробы | v— +0 |  |
| 394 | zoho-com | OK → DEGRADED | 12.8 | нет | status,walls,pixels,a11y | + | 5716 → 5704 (5774) | 59 | нет пробы | v— +0 |  |
| 395 | usps-com | NET_FAIL → DEGRADED | 15.2 | нет | status,walls,pixels,a11y | + | 5702 → 6190 (6217) | 83 | нет пробы | v— +0 |  |
| 396 | deepl-com | OK → DEGRADED | 44.4 | нет | status,walls,pixels,a11y | + | 6190 → 5607 (6726) | 179 | нет пробы | v— +0 |  |
| 397 | discogs-com | SITE_REFUSED → BROKEN_RENDER | 7.1 | нет | status,walls,pixels,a11y | + | 5612 → 5569 (5632) | 61 | нет пробы | v— +0 |  |
| 398 | lefigaro-fr | NET_FAIL → DEGRADED | 45.9 | нет | status,walls,pixels,a11y | + | 5572 → 6261 (6396) | 133 | нет пробы | —— +0 |  |
| 399 | academia-edu | TIMEOUT → BROKEN_RENDER | 6.5 | нет | status,walls,pixels,a11y | + | 6261 → 6210 (6338) | 30 | нет пробы | v— +0 |  |
| 400 | agoda-com | TIMEOUT → DEGRADED | 28.7 | нет | status,walls,pixels,a11y | + | 6209 → 6691 (7007) | 87 | нет пробы | v— +0 |  |
| 401 | ryanair-com | BROKEN_RENDER → BROKEN_RENDER | 11.1 | нет | status,walls,pixels,a11y | + | 6689 → 6914 (6970) | 39 | нет пробы | v— +0 |  |
| 402 | pexels-com | TIMEOUT → DEGRADED | 25.7 | нет | status,pixels,a11y | + | 6914 → 6840 (7207) | 76 | нет пробы | —— +0 |  |
| 403 | curseforge-com | SITE_REFUSED → BROKEN_RENDER | 6.3 | нет | status,walls,pixels,a11y | + | 6843 → 6676 (6843) | 28 | нет пробы | v— +0 |  |
| 404 | chess-com | TIMEOUT → DEGRADED | 18.6 | нет | status,walls,pixels,a11y | + | 6676 → 6809 (6879) | 58 | нет пробы | v— +0 |  |
| 405 | biblegateway-com | NET_FAIL → OK | 9.5 | нет | pixels,a11y |  | 456 → 1703 (1703) | 68 | v— +0 | v— +0 | лишние элем. H |
| 406 | figma-com | OK → TIMEOUT | 46.5 | нет | status,walls,pixels,a11y |  | 1735 → 1870 (1970) | 156 | нет пробы | v— +0 |  |
| 407 | nbcnews-com | NET_FAIL → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 1759 → 1666 (1826) | 34 | нет пробы | v— +8 |  |
| 408 | focus-de | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1662 → 1669 (1670) | 1 | нет пробы | —— -15 |  |
| 409 | daum-net | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1669 → 1674 (1674) | 1 | нет пробы | v— +0 |  |
| 410 | coupang-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,pixels,a11y |  | 1672 → 1671 (1672) | 1 | нет пробы | —— +0 |  |
| 411 | mayoclinic-org | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1671 → 1679 (1680) | 1 | нет пробы | v— +0 |  |
| 412 | latimes-com | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1677 → 1681 (1681) | 1 | нет пробы | —— +0 |  |
| 413 | lg-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1681 → 1690 (1696) | 1 | нет пробы | v— +0 |  |
| 414 | bankofamerica-com | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 1642 → 1658 (1658) | 0 | нет пробы | v— +0 |  |
| 415 | kleinanzeigen-de | SITE_REFUSED → SITE_REFUSED | 40.2 | нет | pixels,a11y |  | 1641 → 1641 (1641) | 0 | нет пробы | —— +0 |  |
| 416 | classlink-com | TIMEOUT → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1641 → 1653 (1653) | 1 | нет пробы | v— +0 |  |
| 417 | mercadolivre-com-br | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1653 → 1642 (1653) | 2 | нет пробы | v— +0 |  |
| 418 | mercadolibre-com-ar | NET_FAIL → TIMEOUT | 40.1 | нет | status,walls,pixels,a11y |  | 1642 → 1640 (1642) | 1 | нет пробы | v— +0 |  |
| 419 | patreon-com | SITE_REFUSED → SITE_REFUSED | 40.1 | нет | pixels,a11y |  | 1640 → 1640 (1640) | 0 | нет пробы | —— +0 |  |
| 420 | genius-com | SITE_REFUSED → SITE_REFUSED | 1.8 | нет | exceptions,a11y |  | 490 → 897 (897) | 31 | —— +0 | —— +0 |  |
| 421 | state-gov | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 900 → 1610 (1610) | 248 | нет пробы | v— +0 |  |
| 422 | note-com | HUNG → DEGRADED | 8.5 | нет | walls,exceptions,a11y |  | 1614 → 1749 (2097) | 51 | v— +0 | v— +0 |  |
| 423 | poki-com | TIMEOUT → DEGRADED | 35.6 | нет | status,walls,pixels,a11y | + | 1727 → 2529 (2529) | 132 | нет пробы | v— +0 |  |
| 424 | character-ai | TIMEOUT → BROKEN_RENDER | 42.5 | нет | exceptions,a11y |  | 2430 → 2698 (3037) | 129 | vh +186 | v— +0 | лишняя H |
| 425 | flipkart-com | NET_FAIL → DEGRADED | 40.1 | нет | status,walls,pixels,a11y | + | 2706 → 3123 (3459) | 112 | нет пробы | —— +0 |  |
| 426 | repubblica-it | TIMEOUT → DEGRADED | 36.4 | нет | status,walls,pixels,a11y | + | 3129 → 3251 (3536) | 170 | нет пробы | v— +0 |  |
| 427 | otto-de | SITE_REFUSED → TIMEOUT | 45.2 | нет | status,walls,pixels,a11y |  | 3254 → 3733 (3736) | 291 | нет пробы | v— +0 |  |
| 428 | fidelity-com | TIMEOUT → OK | 17.8 | нет | a11y |  | 3739 → 3331 (3739) | 209 | —— +0 | —— +0 |  |
| 429 | hm-com | OK → TIMEOUT | 45.6 | нет | status,pixels,a11y |  | 3330 → 3573 (3573) | 235 | нет пробы | —— +0 |  |
| 430 | trendyol-com | NET_FAIL → DEGRADED | 24.4 | нет | status,walls,pixels,a11y | + | 3594 → 3693 (3816) | 174 | нет пробы | v— +0 |  |
| 431 | corriere-it | OK → HUNG | 47.2 | нет | status,walls,pixels,a11y |  | 3694 → 412 (3961) | -1822 | нет пробы | v— -15 |  |
| 432 | xiaohongshu-com | HUNG → HUNG | 42.1 | нет | status,walls,pixels,a11y |  | 418 → 410 (1535) | -1 | нет пробы | v— +0 |  |
| 433 | lowes-com | OK → OK | 1.5 | да | — |  | 410 → 595 (595) | 1 | —— +0 | —— +0 |  |
| 434 | onet-pl | NET_FAIL → DEGRADED | 16.5 | нет | status,walls,pixels,a11y | + | 595 → 1698 (1726) | 57 | нет пробы | —— -15 |  |
| 435 | change-org | DEGRADED → OK | 11.8 | нет | a11y |  | 82 → 1320 (1320) | 72 | v— +0 | v— +0 |  |
| 436 | caixa-gov-br | TIMEOUT → SITE_REFUSED | 7.4 | нет | pixels,a11y | + | 1320 → 1336 (1339) | 43 | нет пробы | —— +0 |  |
| 437 | nexusmods-com | DEGRADED → BROKEN_RENDER | 5.8 | нет | status,walls,pixels,a11y | + | 1336 → 1368 (1370) | 40 | нет пробы | v— +0 |  |
| 438 | ancestry-com | NET_FAIL → SITE_REFUSED | 5.8 | нет | pixels,a11y | + | 1374 → 1416 (1419) | 32 | нет пробы | v— +0 |  |
| 439 | sofascore-com | TIMEOUT → DEGRADED | 6.1 | нет | status,pixels,a11y | + | 1416 → 1590 (1590) | 60 | нет пробы | —— +0 |  |
| 440 | kwai-com | DEGRADED → DEGRADED | 19.1 | нет | status,pixels,a11y | + | 1588 → 1821 (1851) | 91 | нет пробы | —— +0 |  |
| 441 | costco-com | DEGRADED → DEGRADED | 17.4 | нет | status,walls,pixels,a11y | + | 1821 → 2005 (2212) | 117 | нет пробы | v— +0 |  |
| 442 | flightradar24-com | DEGRADED → DEGRADED | 10.2 | нет | status,pixels,a11y | + | 2005 → 2211 (2214) | 63 | нет пробы | —— +0 |  |
| 443 | flashscore-com | HUNG → DEGRADED | 21.4 | нет | status,walls,pixels,a11y | + | 2210 → 2393 (2397) | 130 | нет пробы | v— +0 |  |
| 444 | webmd-com | TIMEOUT → DEGRADED | 12.6 | нет | status,walls,pixels,a11y | + | 2380 → 2730 (2730) | 81 | нет пробы | v— +0 |  |
| 445 | clever-com | TIMEOUT → DEGRADED | 14.9 | нет | status,walls,pixels,a11y | + | 2730 → 3127 (3186) | 97 | нет пробы | v— +0 |  |
| 446 | hilton-com | HUNG → BROKEN_RENDER | 7.0 | нет | status,pixels,a11y | + | 3128 → 3125 (3203) | 68 | нет пробы | v— +0 |  |
| 447 | konami-net | OK → DEGRADED | 8.0 | — | — | + | 3126 → 3109 (3172) | 45 | нет пробы | —— +0 |  |
| 448 | bol-com | BROKEN_RENDER → DEGRADED | 6.5 | нет | status,walls,pixels,a11y | + | 3109 → 3195 (3199) | 49 | нет пробы | v— +0 |  |
| 449 | nexon-com | DEGRADED → DEGRADED | 9.0 | нет | status,walls,pixels,a11y | + | 3195 → 3193 (3199) | 61 | нет пробы | v— +0 |  |
| 450 | elmundo-es | TIMEOUT → DEGRADED | 31.7 | нет | status,walls,pixels,a11y | + | 455 → 2160 (2160) | 106 | нет пробы | —— +0 |  |
| 451 | ecosia-org | TIMEOUT → DEGRADED | 10.3 | нет | status,walls,pixels,a11y | + | 2169 → 2006 (2261) | 72 | нет пробы | v— +0 |  |
| 452 | healthline-com | SITE_REFUSED → DEGRADED | 30.9 | нет | status,walls,pixels,a11y | + | 2006 → 2342 (2408) | 126 | нет пробы | vh +8 |  |
| 453 | docomo-ne-jp | NET_FAIL → DEGRADED | 31.6 | нет | walls,pixels,a11y | + | 2342 → 2279 (2849) | 135 | нет пробы | v— +0 |  |
| 454 | kohls-com | SITE_REFUSED → DEGRADED | 11.6 | нет | status,pixels,a11y | + | 2300 → 2136 (2332) | 60 | нет пробы | —— +0 |  |
| 455 | letterboxd-com | HUNG → SITE_REFUSED | 6.0 | нет | pixels,a11y | + | 2136 → 2167 (2168) | 25 | нет пробы | —— +0 |  |
| 456 | theatlantic-com | NET_FAIL → DEGRADED | 6.6 | нет | status,walls,pixels,a11y | + | 2168 → 2230 (2230) | 31 | нет пробы | v— +0 |  |
| 457 | olx-pl | SITE_REFUSED → DEGRADED | 17.7 | нет | status,walls,pixels,a11y | + | 2264 → 2139 (2349) | 74 | нет пробы | v— +0 |  |
| 458 | huffpost-com | TIMEOUT → DEGRADED | 21.7 | нет | status,walls,pixels,a11y | + | 2139 → 2324 (2404) | 152 | нет пробы | v— +0 |  |
| 459 | garmin-com | DEGRADED → BROKEN_RENDER | 15.4 | нет | status,pixels,a11y | + | 2334 → 2012 (2484) | 52 | нет пробы | —— +0 |  |
| 460 | wise-com | SITE_REFUSED → SITE_REFUSED | 5.7 | нет | pixels,a11y | + | 2013 → 2101 (2109) | 30 | нет пробы | —— +0 |  |
| 461 | infobae-com | TIMEOUT → DEGRADED | 11.6 | нет | status,walls,pixels,a11y | + | 2102 → 2216 (2216) | 76 | нет пробы | v— +0 |  |
| 462 | n-tv-de | TIMEOUT → DEGRADED | 15.4 | нет | status,walls,pixels,a11y | + | 2216 → 2364 (2463) | 70 | нет пробы | v— +0 |  |
| 463 | moneycontrol-com | NET_FAIL → TIMEOUT | 46.2 | нет | status,walls,pixels,a11y |  | 2364 → 2910 (2910) | 251 | нет пробы | v— +0 |  |
| 464 | ameba-jp | NET_FAIL → DEGRADED | 11.1 | нет | status,walls,pixels,a11y | + | 2911 → 2551 (2934) | 117 | нет пробы | v— +0 |  |
| 465 | starlink-com | BROKEN_RENDER → BROKEN_RENDER | 1.8 | нет | pixels,a11y |  | 81 → 1121 (1224) | 29 | vh +59 | v— +0 | лишняя H |
| 466 | pbs-org | DEGRADED → DEGRADED | 10.3 | нет | status,walls,pixels,a11y | + | 1126 → 1315 (1361) | 56 | нет пробы | v— +0 |  |
| 467 | ouest-france-fr | NET_FAIL → DEGRADED | 28.4 | нет | status,walls,pixels,a11y | + | 1315 → 2226 (2228) | 114 | нет пробы | —— -15 |  |
| 468 | skroutz-gr | SITE_REFUSED → BROKEN_RENDER | 6.0 | нет | status,walls,pixels,a11y | + | 2227 → 2274 (2274) | 52 | нет пробы | v— +8 |  |
| 469 | instructure-com | TIMEOUT → TIMEOUT | 45.1 | нет | status,walls,pixels,a11y |  | 2274 → 3106 (3106) | 252 | нет пробы | v— +0 |  |
| 470 | goal-com | NET_FAIL → DEGRADED | 21.8 | нет | status,walls,pixels,a11y | + | 3104 → 3502 (3502) | 221 | нет пробы | v— +0 |  |
| 471 | terra-com-br | TIMEOUT → DEGRADED | 12.2 | нет | status,walls,pixels,a11y | + | 3506 → 3804 (3805) | 177 | нет пробы | v— +0 |  |
| 472 | as-com | DEAD → DEGRADED | 41.2 | нет | walls,pixels,a11y | + | 3804 → 3889 (3926) | 333 | нет пробы | —— +0 |  |
| 473 | magnific-com | TIMEOUT → DEGRADED | 16.8 | нет | status,walls,pixels,a11y | + | 3889 → 4562 (4677) | 195 | нет пробы | v— +0 |  |
| 474 | bfmtv-com | NET_FAIL → TIMEOUT | 45.4 | нет | status,walls,pixels,a11y |  | 4562 → 4904 (4907) | 312 | нет пробы | —— +0 |  |
| 475 | crazygames-com | TIMEOUT → DEGRADED | 10.3 | нет | status,walls,pixels,a11y | + | 4902 → 5126 (5126) | 193 | нет пробы | v— +0 |  |
| 476 | ilovepdf-com | DEGRADED → DEGRADED | 11.5 | нет | status,walls,pixels,a11y | + | 5133 → 5645 (5652) | 166 | нет пробы | v— +0 |  |
| 477 | douyin-com | DEGRADED → DEGRADED | 9.9 | нет | status,walls,pixels,a11y | + | 5646 → 5610 (5681) | 243 | нет пробы | —— +0 |  |
| 478 | marca-com | TIMEOUT → TIMEOUT | 45.3 | нет | status,walls,pixels,a11y |  | 5610 → 5954 (5965) | 272 | нет пробы | —— -15 |  |
| 479 | tabelog-com | NET_FAIL → SITE_REFUSED | 6.1 | нет | pixels,a11y | + | 5956 → 5948 (5962) | 79 | нет пробы | —— +0 |  |
| 480 | huggingface-co | HUNG → OK | 25.7 | нет | a11y |  | 468 → 2691 (2773) | 122 | v— +0 | v— +0 |  |
| 481 | interia-pl | TIMEOUT → TIMEOUT | 41.2 | нет | status,walls,pixels,a11y |  | 2895 → 2671 (3115) | 170 | нет пробы | v— +0 |  |
| 482 | aparat-com | BROKEN_RENDER → BROKEN_RENDER | 13.1 | нет | status,walls,pixels,a11y | + | 2673 → 2700 (2700) | 57 | нет пробы | v— +0 |  |
| 483 | wordwall-net | DEGRADED → OK | 18.4 | да | — |  | 2700 → 2779 (2797) | 73 | нет пробы | v— +0 |  |
| 484 | gofundme-com | HUNG → DEGRADED | 16.8 | нет | exceptions,a11y |  | 2780 → 3194 (3522) | 90 | v— +0 | v— +8 |  |
| 485 | finn-no | TIMEOUT → DEGRADED | 40.2 | нет | status,walls,pixels,a11y | + | 3195 → 4138 (4138) | 166 | нет пробы | —— +0 |  |
| 486 | gsmarena-com | OK → DEGRADED | 33.1 | нет | status,walls,pixels,a11y | + | 4151 → 4399 (4399) | 142 | нет пробы | v— +0 |  |
| 487 | giphy-com | OK → TIMEOUT | 45.2 | нет | walls,pixels,a11y |  | 4400 → 4502 (4555) | 223 | нет пробы | v— +0 |  |
| 488 | cookpad-com | OK → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 4502 → 4153 (4502) | 77 | нет пробы | v— +0 |  |
| 489 | t-mobile-com | SITE_REFUSED → TIMEOUT | 40.4 | нет | status,walls,pixels,a11y |  | 4153 → 3706 (4153) | 68 | нет пробы | v— +0 |  |
| 490 | nypost-com | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 3706 → 3743 (3762) | 195 | нет пробы | v— +0 |  |
| 491 | aftonbladet-se | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 3767 → 3375 (3767) | 209 | нет пробы | —— -15 |  |
| 492 | hltv-org | TIMEOUT → TIMEOUT | 40.7 | нет | status,walls,pixels,a11y |  | 3376 → 3063 (3376) | 185 | нет пробы | v— +0 |  |
| 493 | hotpepper-jp | TIMEOUT → TIMEOUT | 40.2 | нет | status,walls,pixels,a11y |  | 3065 → 3121 (3126) | 237 | нет пробы | v— +0 |  |
| 494 | vivo-com | DEGRADED → TIMEOUT | 40.2 | нет | status,pixels,a11y |  | 3123 → 2892 (3123) | 197 | нет пробы | v— +0 |  |
| 495 | kickstarter-com | TIMEOUT → SITE_REFUSED | 2.1 | нет | status,exceptions,a11y |  | 454 → 801 (801) | 46 | —— +0 | v— +0 | нет V |
| 496 | skysports-com | OK → DEGRADED | 22.3 | нет | walls,pixels,a11y | + | 812 → 1880 (1952) | 118 | нет пробы | —— +0 |  |
| 497 | riotgames-com | TIMEOUT → DEGRADED | 37.8 | нет | exceptions,a11y |  | 1902 → 4480 (4999) | 233 | v— +1411 | v— +0 |  |
| 498 | lanacion-com-ar | HUNG → DEGRADED | 41.4 | нет | status,walls,pixels,a11y | + | 4820 → 3988 (4820) | 221 | нет пробы | v— +0 |  |
| 499 | one-com | DEGRADED → TIMEOUT | 45.3 | нет | status,walls,pixels,a11y |  | 3989 → 5359 (5359) | 240 | нет пробы | v— +0 |  |
| 500 | clarin-com | HUNG → DEGRADED | 18.7 | нет | status,walls,pixels,a11y | + | 5366 → 5335 (5794) | 168 | нет пробы | v— +0 |  |
