# Кластеризация прогона корпуса C — точка abroad 2026-12-04 (SITES-RECRAWL-1)

Источники: `.tmp/compat-crawl-c-2026-12-04/results.jsonl`. Сайтов в прогоне: 500, не прошли: 482.

точка abroad 2026-12-04 (после), SITES-RECRAWL-1; разбор — docs/perf/journal.md, запись 2026-12-04.
Первичный класс — по приоритету: не наш → TIMEOUT/HUNG → NET_FAIL → blank:near-empty → BROKEN_RENDER → pixels (differing) → a11y → прочее. Вес сайта 1–3 из `corpus-c.tsv`, сайт пользователя — 5.

## Классы

| класс | сайтов | вес |
|---|---|---|
| не наш | 41 | 76 |
| TIMEOUT/HUNG | 125 | 240 |
| NET_FAIL | 13 | 33 |
| blank:near-empty | 216 | 431 |
| BROKEN_RENDER | 18 | 37 |
| pixels | 20 | 47 |
| a11y | 39 | 78 |
| прочее | 10 | 21 |
| **итого** | **482** | **963** |

## Кластеры по убыванию веса

### 1. [blank:near-empty] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 154, вес: 304
- примеры: adobe-com (https://adobe.com/, ready_s=8.6, в3); amazon-com (https://amazon.com/, ready_s=7.0, в3); apple-com (https://apple.com/, ready_s=7.5, в3); askona-ru (https://www.askona.ru/, ready_s=12.9, в3); bbc-com (https://bbc.com/, ready_s=13.2, в3)

### 2. [TIMEOUT/HUNG] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 45, вес: 93
- примеры: cdek-ru (https://cdek.ru/, ready_s=40.1, в3); cloudflare-com (https://cloudflare.com/, ready_s=42.1, в3); cnn-com (https://cnn.com/, ready_s=40.1, в3); github-com (https://github.com/, ready_s=45.3, в3); hh-ru (https://hh.ru/, ready_s=45.2, в3)

### 3. [TIMEOUT/HUNG] без улик

- сайтов: 41, вес: 73
- примеры: baidu-com (https://baidu.com/, ready_s=45.3, в3); beboo-ru (https://beboo.ru/, ready_s=—, в3); chatgpt-com (https://chatgpt.com/, ready_s=45.2, в3); nytimes-com (https://nytimes.com/, ready_s=46.8, в3); vimeo-com (https://vimeo.com/, ready_s=45.2, в3)

### 4. [не наш] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 23, вес: 46
- примеры: dns-shop-ru (https://dns-shop.ru/, ready_s=1.4, в3); ebay-com (https://ebay.com/, ready_s=1.9, в3); godaddy-com (https://godaddy.com/, ready_s=2.7, в3); ozon-ru (https://ozon.ru/, ready_s=1.9, в3); reddit-com (https://reddit.com/, ready_s=0.9, в3)

### 5. [a11y] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 21, вес: 40
- примеры: instagram-com (https://instagram.com/, ready_s=10.4, в3); mts-ru (https://mts.ru/, ready_s=24.2, в3); t2-ru (https://t2.ru/, ready_s=6.1, в3); vkvideo-ru (https://www.vkvideo.ru/, ready_s=9.3, в3); aeroflot-ru (https://aeroflot.ru/, ready_s=6.6, в2)

### 6. [pixels] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 13, вес: 31
- примеры: discord-com (https://discord.com/, ready_s=17.3, в3); netflix-com (https://netflix.com/, ready_s=13.3, в3); t-online-de (https://t-online.de/, ready_s=21.0, в3); wb-ru (https://wb.ru/, ready_s=5.9, в3); wildberries-ru (https://wildberries.ru/, ready_s=3.3, в3)

### 7. [BROKEN_RENDER] stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass

- сайтов: 11, вес: 22
- примеры: nih-gov (https://nih.gov/, ready_s=8.0, в3); youtube-com (https://youtube.com/, ready_s=11.2, в3); 5ka-ru (https://5ka.ru/, ready_s=6.8, в2); lamoda-ru (https://lamoda.ru/, ready_s=13.9, в2); letu-ru (https://letu.ru/, ready_s=11.4, в2)

### 8. [blank:near-empty] stderr: не декодируется URL

- сайтов: 10, вес: 22
- примеры: gismeteo-ru (https://gismeteo.ru/, ready_s=10.3, в3); raiffeisen-ru (https://raiffeisen.ru/, ready_s=7.6, в3); att-com (https://att.com/, ready_s=40.6, в2); fandom-com (https://fandom.com/, ready_s=15.8, в2); kp-ru (https://kp.ru/, ready_s=11.6, в2)

### 9. [NET_FAIL] сеть: ✗ URL (tls: TLS handshake: untrusted certificate chain: Unkn

- сайтов: 8, вес: 20
- примеры: alfabank-ru (https://alfabank.ru/, ready_s=5.4, в3); sberbank-ru (https://sberbank.ru/, ready_s=6.0, в3); tbank-ru (https://tbank.ru/, ready_s=5.3, в3); vtb-ru (https://www.vtb.ru/, ready_s=6.2, в3); bspb-ru (https://bspb.ru/, ready_s=6.2, в2)

### 10. [не наш] исключение: typeerror

- сайтов: 8, вес: 15
- примеры: epicgames-com (https://epicgames.com/, ready_s=3.2, в3); cambridge-org (https://cambridge.org/, ready_s=10.1, в2); claude-ai (https://claude.ai/, ready_s=2.0, в2); namecheap-com (https://namecheap.com/, ready_s=2.5, в2); quora-com (https://quora.com/, ready_s=2.3, в2)

### 11. [blank:near-empty] stderr: ⤷ preload js [medium] URL

- сайтов: 5, вес: 13
- примеры: rustore-ru (https://rustore.ru/, ready_s=32.5, в3); smi2-ru (https://smi2.ru/, ready_s=27.2, в3); yahoo-com (https://yahoo.com/, ready_s=16.7, в3); autodesk-com (https://autodesk.com/, ready_s=24.3, в2); litmarket-ru (https://litmarket.ru/, ready_s=23.7, в2)

### 12. [TIMEOUT/HUNG] stderr: не декодируется URL

- сайтов: 6, вес: 12
- примеры: 2gis-ru (https://2gis.ru/, ready_s=45.9, в3); disneyplus-com (https://disneyplus.com/, ready_s=46.5, в2); nvidia-com (https://nvidia.com/, ready_s=40.1, в2); rakuten-co-jp (https://rakuten.co.jp/, ready_s=40.2, в2); uol-com-br (https://uol.com.br/, ready_s=40.1, в2)

### 13. [blank:near-empty] stderr: повтор после сорванного tls-рукопожатия: URL

- сайтов: 4, вес: 10
- примеры: magnit-ru (https://magnit.ru/, ready_s=41.2, в3); sciencedirect-com (https://sciencedirect.com/, ready_s=13.3, в3); aviasales-ru (https://aviasales.ru/, ready_s=20.6, в2); pravda-ru (https://pravda.ru/, ready_s=8.3, в2)

### 14. [не наш] без улик

- сайтов: 5, вес: 7
- примеры: apnews-com (https://apnews.com/, ready_s=40.1, в2); homedepot-com (https://homedepot.com/, ready_s=40.1, в2); coupang-com (https://coupang.com/, ready_s=40.1, в1); kleinanzeigen-de (https://kleinanzeigen.de/, ready_s=40.2, в1); patreon-com (https://patreon.com/, ready_s=40.1, в1)

### 15. [TIMEOUT/HUNG] stderr: ⤷ preload js [medium] URL

- сайтов: 4, вес: 7
- примеры: tabor-ru (https://tabor.ru/, ready_s=46.2, в3); aol-com (https://aol.com/, ready_s=45.2, в2); figma-com (https://figma.com/, ready_s=46.5, в1); otto-de (https://otto.de/, ready_s=45.2, в1)

### 16. [blank:near-empty] stderr: не декодируется #maskN_N_N: формат изображения не распознан по сигнатуре

- сайтов: 3, вес: 6
- примеры: cnbc-com (https://cnbc.com/, ready_s=22.5, в2); mit-edu (https://mit.edu/, ready_s=9.9, в2); surveymonkey-com (https://surveymonkey.com/, ready_s=11.3, в2)

### 17. [прочее] сеть: ✗ URL (tls: TLS handshake: Удаленный хост принудительно разо

- сайтов: 3, вес: 6
- примеры: cikrf-ru (https://www.cikrf.ru/, ready_s=9.9, в2); lenreg-ru (https://www.lenreg.ru/, ready_s=7.1, в2); leroymerlin-ru (https://www.leroymerlin.ru/, ready_s=5.5, в2)

### 18. [NET_FAIL] сеть: ✗ URL (tls: TLS handshake: unexpected EOF)

- сайтов: 2, вес: 5
- примеры: archive-org (https://archive.org/, ready_s=30.4, в3); line-me (https://line.me/, ready_s=1.9, в2)

### 19. [прочее] исключение: script load failed: url typeerror: fetch: network error for url

- сайтов: 2, вес: 5
- примеры: consultant-ru (https://consultant.ru/, ready_s=12.4, в3); lipetsknews-ru (https://lipetsknews.ru/, ready_s=21.3, в2)

### 20. [TIMEOUT/HUNG] stderr: повтор после сорванного tls-рукопожатия: URL

- сайтов: 3, вес: 4
- примеры: cian-ru (https://cian.ru/, ready_s=—, в2); giphy-com (https://giphy.com/, ready_s=45.2, в1); marca-com (https://marca.com/, ready_s=45.3, в1)

### 21. [TIMEOUT/HUNG] stderr: повтор после сорванного tls-рукопожатия: URL (network e

- сайтов: 2, вес: 4
- примеры: e1-ru (https://e1.ru/, ready_s=40.3, в2); woman-ru (https://woman.ru/, ready_s=40.3, в2)

### 22. [a11y] нет API: cannot read properties of undefined (reading 'postmessage')

- сайтов: 2, вес: 4
- примеры: mediafire-com (https://mediafire.com/, ready_s=8.2, в2); naver-com (https://naver.com/, ready_s=6.9, в2)

### 23. [blank:near-empty] stderr: [js websocket] connect error: network error: ws: read response: failed to fill who

- сайтов: 2, вес: 4
- примеры: gdebenz-ru (https://gdebenz.ru/, ready_s=23.7, в2); ntv-ru (https://ntv.ru/, ready_s=11.8, в2)

### 24. [blank:near-empty] stderr: повтор после сорванного tls-рукопожатия: URL (network error: tls

- сайтов: 2, вес: 4
- примеры: heroeswm-ru (https://heroeswm.ru/, ready_s=11.3, в2); rusprofile-ru (https://rusprofile.ru/, ready_s=26.2, в2)

### 25. [a11y] нет API: cannot read properties of undefined (reading 'enumerable')

- сайтов: 2, вес: 3
- примеры: scribd-com (https://scribd.com/, ready_s=26.3, в2); riotgames-com (https://riotgames.com/, ready_s=37.8, в1)

### 26. [blank:near-empty] stderr: ⤷ preload img [low] URL

- сайтов: 2, вес: 3
- примеры: cnews-ru (https://cnews.ru/, ready_s=18.5, в2); clarin-com (https://clarin.com/, ready_s=18.7, в1)

### 27. [blank:near-empty] stderr: [js error] uncaught typeerror: d.name.split is not a function

- сайтов: 2, вес: 2
- примеры: docomo-ne-jp (https://www.docomo.ne.jp/, ready_s=31.6, в1); healthline-com (https://healthline.com/, ready_s=30.9, в1)

### Единичные причины (по одному сайту; в кластеры не сведены)

- **не наш**: 5 сайтов, вес 8 — allegro-pl, domclick-ru, yelp-com, hm-com, wise-com
- **TIMEOUT/HUNG**: 24 сайтов, вес 47 — rutube-ru, theguardian-com, aliexpress-ru, atlassian-com, banki-ru, bsky-app, dailymail-com, film-ru, fotostrana-ru, garant-ru, goodreads-com, hibiny-ru, iamcook-ru, kion-ru, kuper-ru, livelib-ru, mdpi-com, ngs-ru, salesforce-com, sportbox-ru, unsplash-com, daum-net, nbcnews-com, xiaohongshu-com
- **NET_FAIL**: 3 сайтов, вес 8 — avito-ru, imgsrc-ru, springer-com
- **blank:near-empty**: 32 сайтов, вес 63 — beeline-ru, icloud-com, mirtesen-ru, pikabu-ru, samsung-com, 1tv-ru, aniwaves-ru, b2b-center-ru, ea-com, eldorado-ru, grammarly-com, iz-ru, kaspersky-ru, lefigaro-fr, lesta-ru, nature-com, noaa-gov, npr-org, ostrovok-ru, rp5-ru, saby-ru, tanki-su, tass-ru, vz-ru, wp-pl …
- **BROKEN_RENDER**: 7 сайтов, вес 15 — pinterest-com, tiktok-com, vk-com, perekrestok-ru, vseinstrumenti-ru, character-ai, garmin-com
- **pixels**: 7 сайтов, вес 16 — google-com, rt-ru, huawei-com, khl-ru, nasa-gov, thepoizon-ru, topwar-ru
- **a11y**: 14 сайтов, вес 31 — drom-ru, gosuslugi-ru, medium-com, ok-ru, x-com, dell-com, drive2-ru, ikea-com, loveplanet-ru, prodoctorov-ru, reuters-com, temu-com, fidelity-com, gofundme-com
- **прочее**: 5 сайтов, вес 10 — t-me, lemonde-fr, radiopotok-ru, sudrf-ru, konami-net

## Топ-30 сайтов веса 3 и их класс

| сайт | класс | причина | ready_s |
|---|---|---|---|
| nih-gov | BROKEN_RENDER | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 8.0 |
| pinterest-com | BROKEN_RENDER | нет API: p is not a function | 28.5 |
| tiktok-com | BROKEN_RENDER | stderr: [js] error | 24.8 |
| vk-com | BROKEN_RENDER | stderr: ⤷ preload js [medium] URL | 21.1 |
| youtube-com | BROKEN_RENDER | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 11.2 |
| alfabank-ru | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: untrusted certificate chain: Unkn | 5.4 |
| archive-org | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: unexpected EOF) | 30.4 |
| avito-ru | NET_FAIL | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 0.9 |
| imgsrc-ru | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: Удаленный хост принудительно разо | 0.9 |
| sberbank-ru | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: untrusted certificate chain: Unkn | 6.0 |
| tbank-ru | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: untrusted certificate chain: Unkn | 5.3 |
| vtb-ru | NET_FAIL | сеть: ✗ URL (tls: TLS handshake: untrusted certificate chain: Unkn | 6.2 |
| 2gis-ru | TIMEOUT/HUNG | stderr: не декодируется URL | 45.9 |
| baidu-com | TIMEOUT/HUNG | без улик | 45.3 |
| beboo-ru | TIMEOUT/HUNG | без улик | — |
| cdek-ru | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 40.1 |
| chatgpt-com | TIMEOUT/HUNG | без улик | 45.2 |
| cloudflare-com | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 42.1 |
| cnn-com | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 40.1 |
| github-com | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 45.3 |
| hh-ru | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 45.2 |
| intuit-com | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 45.7 |
| mangabuff-ru | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 40.4 |
| max-ru | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 42.8 |
| microsoft-com | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 40.1 |
| nytimes-com | TIMEOUT/HUNG | без улик | 46.8 |
| ria-ru | TIMEOUT/HUNG | stderr: vN: document_pip::install_document_pip_api_vN failed: js runtime error: cannot ass | 46.5 |
| rutube-ru | TIMEOUT/HUNG | stderr: [sw URL vN script eval error: runtime("notification is no | 45.3 |
| tabor-ru | TIMEOUT/HUNG | stderr: ⤷ preload js [medium] URL | 46.2 |
| theguardian-com | TIMEOUT/HUNG | stderr: called `result::unwrap()` on an `err` value: poisonerror { .. } | — |

## Разбор вёрстки (SITES-TRIAGE-4)

**Метод.** Пары кадров `.lumen1.png`/`.chrome1.png` прогона 2026-12-04 (`.tmp/compat-crawl-c-2026-12-04/`). Кадр Lumen есть у 97 из 493 сайтов, `diff_pct` посчитан у 82 (остальные 396 — «нет кадра», BUG-1877); топ-30 по `вес × diff_pct`. Каждая пара просмотрена целиком (масштаб 25 %) и полосой первого расхождения (50 %). Спорные случаи перепроверены живым окном той же сборкой (`compat_crawl.py --exe target/dev-release/lumen.exe`, две мини-серии 7 и 6 сайтов, `.tmp/p2-probe{,-2}/`; во второй `--dwell 10`).

**Сайты пользователя.** Из четырёх с посчитанным кадром все попали в топ-30: avito (23,4 %, NET_FAIL), drom (21,4 %), rbc (7,0 %); ozon (3,9 %) — `SITE_REFUSED`, страница-стена, «не наш».

**Главный вывод.** Две трети расхождений — три кластера: не рисуются картинки (9 сайтов, вес 18), страница без применения CSS (4, вес 9), метрики шрифта и размер заголовка (5, вес 13). Остальное — раскладка hero (2), артефакты снимка (2) и «не наш»/состояние страницы (8). Причина картинок и CSS этим прогоном не изолирована: живые перепрогоны дали флапы (khl — TIMEOUT, ikea — без кадра, nasa — HUNG), см. «Живой перепрогон».

| сайт | вес | diff | статус | первое видимое расхождение |
|---|---|---|---|---|
| thepoizon-ru | 2 | 100,0 % | DEGRADED | кадр прогона белый; живьём страница рисуется целиком (33,5 с) — снимок взят до краски |
| ups-com | 2 | 94,1 % | OK | текст без применения CSS; живьём движок падает (panic, DEAD) |
| threads-com | 2 | 92,4 % | OK | не рисуются картинки поста и карточки входа (чёрные/пустые плашки) |
| springer-com | 2 | 90,9 % | NET_FAIL | вместо сайта страница Lumen «Сайт ... зациклил перенаправления» |
| discord-com | 3 | 59,1 % | OK | заголовок hero мельче и сдвинут; внизу нет cookie-полосы |
| rt-ru | 3 | 48,1 % | DEGRADED | нет промо-картинок и логотипа тарифа; виден баннер «У вас отключён JavaScript» |
| merriam-webster-com | 2 | 66,0 % | SITE_REFUSED | вместо словаря заглушка/стена безопасности |
| topwar-ru | 2 | 60,3 % | DEGRADED | hero: два заголовка наложены, второй блок поднят вверх |
| nasa-gov | 2 | 49,4 % | DEGRADED | пустой чёрный hero, нет фонового снимка и текста |
| khl-ru | 2 | 43,9 % | OK | нет hero-баннера, тёмное поле пустое |
| uchi-ru | 2 | 42,0 % | OK | нет фотографий героя и баннера акции |
| biblegateway-com | 1 | 77,7 % | OK | нет баннера/картинки, большой белый блок |
| www-gov-uk | 2 | 36,5 % | OK | состояние cookie-баннера (принят/не принят) — не вёрстка |
| avito-ru | 3 | 23,4 % | NET_FAIL | страница ошибки Lumen «Соединение прервано» (HTTP/2 I/O); живьём — стена сайта «проблемы с IP» |
| drom-ru | 3 | 21,4 % | DEGRADED | кадр белый, но в логе картинки загружены и CSS пересобран — прибор, не страница |
| ikea-com | 2 | 26,0 % | OK | нет фотографий, жёлтые блоки пустые |
| x-com | 3 | 13,1 % | OK | SVG-логотип X растянут во всю ширину и по центру, форма входа уехала вниз |
| lemonde-fr | 2 | 19,6 % | DEGRADED | окно согласия на другом языке/варианте (состояние) |
| scribd-com | 2 | 19,4 % | DEGRADED | метрики текста и вид cookie-полосы; макет совпадает |
| goldapple-ru | 2 | 19,3 % | OK | показан `<noscript>` при включённом JS; Chrome в этой точке тоже пуст |
| happ-su | 2 | 18,9 % | OK | нет фоновой «H» и карточек «Скачать/Документация» |
| consultant-ru | 3 | 10,3 % | DEGRADED | нет четвёртой колонки «Справочная информация», шрифт мельче |
| riotgames-com | 1 | 29,4 % | DEGRADED | другой слайд карусели (состояние) |
| wps-com | 2 | 13,8 % | OK | заголовок переносится раньше; в Chrome всплывающее окно |
| viber-com | 2 | 11,9 % | BROKEN_RENDER | в прогоне страница без CSS; живьём стили есть, hero — серая плашка без картинки |
| dns-shop-ru | 3 | 7,9 % | SITE_REFUSED | 403 сайта (антибот), не наш |
| mts-ru | 3 | 7,5 % | OK | часть блоков без стилей сырым списком |
| airbnb-com | 2 | 11,0 % | BROKEN_RENDER | страница без CSS (файл скачан, 200) |
| rbc-ru | 3 | 7,0 % | OK | только метрики шрифта, текст тот же |
| forbes-ru | 2 | 9,9 % | OK | нет hero-картинки новости |

### Сводка по кластерам

| кластер | сайтов | вес | сайты |
|---|---|---|---|
| Картинки не рисуются (пустые блоки на месте фото/фона) | 9 | 18 | threads-com, rt-ru, nasa-gov, khl-ru, uchi-ru, ikea-com, happ-su, biblegateway-com, forbes-ru |
| Страница без применения CSS | 4 | 9 | airbnb-com, viber-com, ups-com, mts-ru |
| Метрики шрифта / размер заголовка / переносы | 5 | 13 | discord-com, wps-com, rbc-ru, scribd-com, consultant-ru |
| Раскладка и позиционирование hero | 2 | 5 | x-com, topwar-ru |
| Артефакт снимка (белый или ранний кадр) | 2 | 5 | thepoizon-ru, drom-ru |
| Не вёрстка: стена, состояние страницы, сеть | 8 | 17 | avito-ru, springer-com, merriam-webster-com, dns-shop-ru, riotgames-com, lemonde-fr, www-gov-uk, goldapple-ru |

### Живой перепрогон

`.tmp/p2-probe` (7 сайтов, `--dwell 3`): **airbnb** — снова без CSS (BROKEN_RENDER, текст-проба 2 символа); **viber** — стили применились, но hero — серая плашка без картинки (86,4 % расхождения, в прогоне кадр был без CSS); **ups** — движок упал, `DEAD`: паника v8-потока `capacity overflow` (backtrace в `.tmp/p2-probe/live.stderr.2.log`); **mts** — DEGRADED, кадра нет (готовность 38,7 с); **goldapple** — OK, `<noscript>` виден, Chrome в этой точке тоже пуст; **thepoizon** — нарисовался целиком за 33,5 с; **drom** — кадр снова белый, но в stderr картинки загружены и «CSS пересобран после правки `<style>`: 673 правил» — снимок, не страница.

`.tmp/p2-probe2` (6 сайтов, `--dwell 10`): **avito** — OK, но это страница-стена «Страница не загрузилась из-за проблем с IP» (не наш); **springer** — снова NET_FAIL `ERR_TOO_MANY_REDIRECTS`; **khl** — TIMEOUT, **ikea** — без кадра, **nasa** — HUNG, **threads** — DEGRADED без кадра. Кластер «картинки не рисуются» этим прогоном не подтверждён: сайты ушли в таймаут/зависание на загруженной машине.

**Дымовая проверка CSS.** Страница с внешним стилем (bootstrap с cdnjs, другой origin) в Lumen стилизуется, а правило, дописанное в конец скачанного `client.…css` airbnb (1,85 МБ), применяется — парсер этот файл разбирает. Значит без CSS airbnb остаётся на пути живого окна или позднего применения стилей (`apply_late_stylesheet`), а не в разборе файла; нужна отдельная изоляция.

### Заведённые баги

| баг | сайты | суть | улика |
|---|---|---|---|
| [BUG-1879](https://github.com/LearnJava/lumen-browser/issues/341) | springer-com | ложный `ERR_TOO_MANY_REDIRECTS`: Chrome открывает сайт, Lumen крутит редиректы | кадр прогона + живой перепрогон 2× |
| [BUG-1880](https://github.com/LearnJava/lumen-browser/issues/342) | airbnb-com | живое окно рисует страницу без CSS, стилевой файл скачан (200) | кадр прогона + живой перепрогон 2× |
| [BUG-1881](https://github.com/LearnJava/lumen-browser/issues/343) | ups-com | паника v8-потока `capacity overflow` на скрипте страницы → окно DEAD | stderr с backtrace |
| [BUG-1877](https://github.com/LearnJava/lumen-browser/issues/339) | drom-com, thepoizon-com | белый/ранний кадр при нарисованной странице, `text_len` 2–5 при тексте на экране — дополнение к прибору | `.tmp/p2-probe/` |

Без бага остались: кластер «картинки не рисуются» (живой перепрогон ушёл в флапы — нужен чистый перепрогон на разгруженной машине), кластер шрифтов (метрики текста — известная семья BUG-1407), x-com/topwar (раскладка hero, причина не изолирована), стены и состояния страниц (avito, merriam-webster, dns-shop, riotgames, lemonde, www-gov-uk, goldapple) и mts/viber (флап: в прогоне без CSS, живьём частично стилизованы).
