> **Справочник.** Высокоуровневый план фаз (Phase 0 — Phase N). Актуальный прогресс — в `docs/state/CAPABILITIES.md` и `docs/state/STATUS-PN.md`. Этот файл читать только при планировании новой фазы.

> **Текущий план работ** (горизонты, бюджеты, решения по очередям) — [`development-plan-2026-11.md`](development-plan-2026-11.md).

## Где проект сейчас

**Фаза 2 — v0.5 «Interactive», завершена**; версия приложения **v0.5.0**. Фаза 0 (прототип) закрыта 2026-05-26, фаза 1 «Reader» в основном завершена. Фаза 2 дала: встроенный JS-движок (сначала QuickJS, заменён на V8 в S12b, 2026-08-04 — `docs/how-it-works/subsystems/js.md`), Canvas 2D, CSS Grid, Shadow DOM, дерево доступности, формы, поиск по странице, DevTools/CDP, слой знаний.

## Политика версий и фаз

**Единственный источник версии — `[workspace.package] version` в `Cargo.toml`.** Все машиночитаемые строки версии (User-Agent, Sec-CH-UA, CDP `Browser.getVersion`, заголовок окна, стартовый баннер) выводятся из `CARGO_PKG_VERSION` — **номер версии в коде не хардкодить**. Ручных мест бампа версии Lumen не осталось: UA по умолчанию — грамматика Chrome с токеном `Lumen/x.y` (ADR-034 §1 в редакции поправки 2026-11-19 / BUG-1832; `IdentityVariant::ChromeLumen` в `crates/core/src/identity.rs`), мажор Chrome — единственный макрос `chrome_major!` в `crates/core/src/identity.rs`, из `lumen_core::Identity` выводятся и HTTP-заголовки, и `navigator.*` (BUG-1614).

Соответствие версия↔фаза: фаза 1 → v0.1, **фаза 2 → v0.5** (цель на момент завершения фазы), фаза 3 → v1.0. Внутри фазы версия растёт к целевой; выход на фазу 3 → 1.0.0. Метку фазы держать синхронной в `README.md`, этом файле и стартовом баннере шелла (`CLAUDE.md` намеренно только ссылается на этот файл).

## 16. Фазы разработки (реалистично)

### Фаза 0 — Прототип (3 месяца) ✅ закрыта 2026-05-26
- ✅ Workspace, base crates.
- 🟡 HTML parser — минимум готов (см. выше).
- 🟡 CSS parser — минимум готов (см. выше).
- ✅ DOM (арена + базовые типы).
- ✅ Layout: block-flow + word-wrapping (TextMeasurer + FontMeasurer).
- 🟡 Paint: FillRect через wgpu готов; глифы — позже.
- 🟡 UI: одно окно (готово), вкладки и адресная строка — нет.
- ⬜ HTTP/1.1 + HTTPS.
- ⬜ **Automation foundation (ADR-006, §6.11)** — критично для собственного тестирования, **не отложить на потом**:
  - **`lumen-driver` крейт** с trait `BrowserSession` и `InProcessSession`. Шелл переписать как первый клиент trait-а (окно/winit/wgpu становятся одним из транспортов, не центром).
  - **Off-screen рендер** в `lumen-paint` (`Renderer::render_to_image() -> Image`) для `session.screenshot()` без winit-окна.
  - **Software rasterizer для тестов** (`tiny-skia`, opt-in под `cfg(test)`) — детерминизм пикселей между Windows/macOS/Linux CI.
  - **Тестовая пирамида уровни 2-3 включены** (§15): структурные ассерты + in-process snapshot вместо текущей ffmpeg/gdigrab-схемы. Уровень 4 (vs Edge) переезжает в ночной job.
  - **Миграция `graphic_tests/`**: каждый из 22 текущих HTML-тестов получает (а) Rust-тест в `crates/lumen-driver/tests/` со структурными ассертами по `COVERAGE.md`, (б) PNG-эталон в `graphic_tests/snapshots/`.
- ⬜ **Tab lifecycle архитектурные инварианты** (§11.4, [ADR-008](../decisions/ADR-008-tab-lifecycle-memory-tiers.md)) — **обязательно до Phase 1 finalize**, иначе ретрофит 5-10×:
  - **Invariant 1: DOM arena** — `lumen-dom` audit: убедиться что node graph на `NodeId(u32)` без `Rc<RefCell>`; добавить `bincode::serialize` для DOM snapshot; clippy lint запрещает `Rc<RefCell>` в node-модулях (трек 10B).
  - **Invariant 2: JsRuntime suspend/resume API** — расширить trait в `lumen-core::ext::JsRuntime` методами `pause()` / `unpause()` / `suspend()` / `resume()`; имплементация для активного движка (V8; `rquickjs` удалён в S12b), детали сериализации — трек 10C.
  - **Invariant 3: pure layout + paint** — audit `lumen-layout` и `lumen-paint::display_list` на отсутствие `static MUT` / `lazy_static` / `OnceCell` внутри hot path; cross-tab кэши (glyph atlas, image decode) — отдельные крейты с explicit eviction (трек 10D).
- **Цель:** открыть простую текстовую статью без стилей. Доказательство концепции, **проверяемое из Rust без запуска отдельного процесса**, с зафиксированными tier-инвариантами для будущей лёгкости вкладки.

### Фаза 1 — v0.1 «Reader» (9 месяцев от старта) ✅ в основном выполнена
- **Базовая пригодность shell** — без этого «открыть Habr-статью» невозможно как демо:
  - **Font fallback / matcher.** Рендерер сейчас всегда `Inter Regular` — любая страница с эмодзи / CJK / `font-family: Roboto` падает в `?`-глифы. Минимум: системный font-loader (Win32 GDI / fontconfig / CoreText — без сторонних crate-ов), cascade «Inter → системный по unicode-блоку». Парсер `font-family` уже есть, не используется в paint.
  - **HiDPI / DPR-awareness.** ✅ paint-side: `Renderer` хранит `scale_factor` и делит viewport uniform на него (1 CSS px = `scale_factor` device px на 4K). ✅ Layout-side: viewport читается из `Renderer::viewport_size()` на каждый resize; `LayoutSource {document, stylesheet}` хранится в `Lumen` и переиспользуется для relayout без re-fetch/re-parse.
  - **Scroll + базовый input в shell.** Без scroll длинные страницы недоступны.
  - ✅ **Progressive / streaming rendering pipeline (PH1-2).** Реализовано: окно создаётся первым + троттлинг ~60 Гц + параллельный fetch CSS (PH1-2), TCP-level streaming HTML body (PH1-2a), инкрементальный dirty-subtree layout (PH1-2b), прогрессивная подгрузка картинок (PH1-2c). Детали — `git log --grep="PH1-2"`, текущее состояние — `docs/state/CAPABILITIES.md`.
- **`Url` как структурированный тип** — `struct { scheme, host, port, path, query, fragment }`. Сейчас `Url` это тонкая обёртка над String, network ad-hoc парсит то же самое. Дедуплицировать парсинг до того, как появятся CSP / cookie jar / cross-origin checks. Несколько часов работы пока потребителей мало.
- ✅ **EventSink в network (network log).** `HttpClient::with_sink/with_tab` builder, эмит `RequestStarted` (после `parse_url`, до сокета) и `RequestCompleted` (после статус-строки, до анализа кода) — отдельная пара на каждый редирект-хоп. `StdoutEventSink` в shell печатает `→ GET <url>` / `← <status> <url>` / `✗ <url> (<reason>)`.
- ✅ **`RequestFilter` hook + `Event::RequestBlocked`.** `HttpClient::with_filter(Arc<dyn RequestFilter>)`: trait `should_block(&Url) -> Option<String>` живёт в `lumen-core::ext`, отделён от `FilterListSource` (загрузчика правил). При срабатывании эмитится `RequestBlocked { tab_id, url, reason }` ДО `RequestStarted` и до TCP — блокированный запрос не покидает клиент. Каждый redirect-hop проверяется независимо. Реализаций фильтров пока нет — место для интеграции с EasyList / собственным adblock-матчером готово.
- ✅ **`cargo bench` baseline (lumen-bench).** Бинарь, прогоняющий `decode → parse → layout → paint` на `samples/page.html` нужное число итераций и печатающий min/median/mean/p95/max на фазу + TOTAL; без сторонних deps, `LUMEN_BENCH_ITERS` env override. Регрессии при росте функциональности теперь отслеживаются (300ms cold start, <100MB RAM — точки отсчёта зафиксированы).
- ✅ **`[profile.dev.package."*"] opt-level=3`** — full optimization для зависимостей (wgpu, winit, rustls) в dev профиле, наш код остаётся на opt-level=1. wgpu в чистом debug режиме невыносим.
- CSS 2.1 + flexbox.
- Картинки.
- Вкладки, история, закладки.
- Network service в отдельном процессе.
- Storage service.
- Базовый adblock, DoH.
- **Tab session export / import** (§12.7) — простая фича, экономит много боли.
- Пакеты под Linux/macOS/Windows.
- **Browser fundamentals — критичные подсистемы, обнаруженные при аудите против Chromium / Firefox / Servo / Ladybird** (полный список с обоснованиями — в [docs/state/ROADMAP.md](../state/ROADMAP.md), трек «Browser fundamentals»):
  - **HTML event loop + microtasks + rendering steps + observers** (`[P4]`) — контракт shell-а, не JS-движка. Без него ни Promise.then, ни ResizeObserver/IntersectionObserver/MutationObserver/PerformanceObserver, ни rAF не работают.
  - **Stacking contexts + правильный CSS Painting Order** (`[P1+P2]`, CSS 2.1 Appendix E) — сейчас paint в порядке DOM-обхода, z-index работает случайно. P1 — модель stacking-ов в layout; P2 — paint-side traversal.
  - **Compositor thread + property trees** (`[P2+P1]`) — TransformTree/ScrollTree/EffectTree/ClipTree на отдельном thread, off-main-thread scroll. Расширяет существующий план `compositor` крейта архитектурой. P2 — compositor pipeline + GPU; P1 — property trees от style/layout.
  - **Stacking-aware hit testing** (`[P2]`) — отдельная структура с z-index/pointer-events awareness, привязана к compositor layer tree.
  - ✅ **Quirks mode vs standards mode** (`[P1]`) — detection + application полностью реализованы 2026-05-24.
  - **Same-Origin Policy enforcement + CORS preflight** (`[P3]`) — SOP checks при fetch/postMessage/storage; OPTIONS preflight для non-simple requests.
  - **Mixed-content blocking + `<iframe sandbox>`** (`[P3]`) — HTTPS не грузит HTTP-script; sandbox flags.
  - **Preload scanner** (`[P1+P4]`) — отдельный pre-parser стартует fetch до DOM construction. Особенно важно над streaming pipeline. P1 — отдельный mode tokenizer-а; P4 — shell оркестрация.
- **Automation Phase 1 (ADR-006, §6.11):**
  - **`lumen-mcp-server` крейт** — Model Context Protocol over stdio/UNIX socket. Resources: `screenshot`, `a11y_tree`, `layout`, `console`, `network`. Tools: `click`, `type`, `scroll`, `navigate`, `wait`, `eval`. Запуск через `lumen --mcp` или `lumen --mcp-port N`. Это первый внешний транспорт — фастрастущий сегмент AI-агентов (Claude Computer Use, OpenAI Operator, Browser Use). MCP проще BiDi: JSON-RPC, маленькая спека.
  - **Native input injection** в шелле — `BrowserSession::input_event()` подаёт события в event loop тем же путём, что winit-события от ОС. Никаких `dispatchEvent` синтетических.
  - **Auto-wait внутри движка** — `wait_for(Cond::Visible/Stable/NetworkIdle/JsIdle)` на тиках layout/network/JS, не в SDK retry-loop.
  - **Per-context isolation по умолчанию** — каждая `BrowserSession` изолирована (cookies/storage/cache/viewport/UA/fingerprint).
  - **Deterministic mode** — `set_clock` / `set_rng_seed` / `freeze_fingerprint` для repeatable-тестов. Опирается на §9.5 anti-fingerprinting инфраструктуру.
  - **A11y tree first-class** — крейт `lumen-a11y` (P1) поднимается до уровня semantic locator surface; `BrowserSession::query(Role/Name/Text)` использует его, а не DOM-селекторы.
- **Tab lifecycle Phase 1** (§11.4, [ADR-008](../decisions/ADR-008-tab-lifecycle-memory-tiers.md)):
  - **`TabState` enum + state machine T0-T4** (трек 10A) — состояния, transitions, per-user конфиг таймаутов.
  - **`MemoryPressureSource` trait** ✅ + три OS-impls (Win32 / Linux PSI / macOS `host_statistics64`) (трек 10H).
  - **Image decode cache LRU + viewport-gating** (трек 10E) — главный источник экономии T0: `ImageHandle` индирекция вместо прямых `DecodedImage` ссылок; decode только viewport ± 2 экрана; scroll-discard.
  - **Базовый T1 (paused)** — JS event loop pause/unpause при hide/show вкладки.
- **Цель:** ежедневный браузер для чтения статей; AI-агенты могут управлять Lumen через MCP без обёрток; **простая вкладка занимает ≤ 100 MB peak RSS**.

### Фаза 2 — v0.5 «Interactive» (18–24 месяца) ✅ завершена (app v0.5.0)
- Интеграция JS-движка (QuickJS → V8 в S12b, 2026-08-04).
- Tier 1 Web APIs.
- Формы, базовая интерактивность.
- HTTP/2.
- GPU compositor (wgpu).
- CSS Grid.
- Site isolation.
- Профили, шифрование.
- Anti-fingerprinting.
- **Knowledge layer ядро (§12):**
  - `lumen-knowledge` крейт: FTS-индекс над историей (§12.1).
  - Аннотации и заметки (§12.2).
  - Read-later / офлайн-чтение (§12.3).
  - Поиск по содержимому открытых вкладок (§12.4).
  - Focus mode (§12.6).
- **`<meta viewport>` parsing + page zoom (Ctrl+/Ctrl-).** Без этого мобильная вёрстка всегда «как desktop», и нет ручного управления масштабом.
- **Кастомизация UI** — drag&drop панелей, темы (§12.10).
- **Browser fundamentals — Phase 2** (полный список — в [docs/state/ROADMAP.md](../state/ROADMAP.md), трек «Browser fundamentals»):
  - **Shadow DOM + custom elements + `<template>` + `<slot>`** (`[P1+P4]`) — Web Components. Без них половина современных сайтов сломается. P1 — cascade + composed tree + template/slot tree-builder; P4 — JS bindings + lifecycle.
  - **Accessibility tree + platform bridges** (`[P1+P4]`) — обязательно для NVDA / Orca / VoiceOver. «Русский first-class» требует. P1 — tree construction из DOM/layout + ARIA + focus model; P4 — platform bridges (UIA / AT-SPI / NSAccessibility) + focus dispatch.
  - **Forms runtime** (`[P1+P4]`) — Constraint Validation API, submission algorithm, file picker, autofill UI поверх существующего storage. P1 — ValidityState + validation pseudo-classes + submission algorithm; P4 — native pickers + autofill popup + validation tooltip.
  - ✅ **`<picture>` / `srcset` / `sizes` + `loading="lazy"`** (`[P1+P2]`) — P1 завершён: srcset, sizes, picture-picker, IntersectionObserver event source для lazy (rootMargin). P2 — image GPU upload.
  - **IME composition events** (`[P4]`) — без них японский / китайский / корейский ввод сломан.
  - ✅ **Connection pooling + keep-alive + Brotli + Range requests** (`[P3]`) — pooling/keep-alive (`with_pool`, LIFO idle, retry-on-stale), Brotli (`BrotliContentDecoder`), Range (single + multi + suffix + If-Range, `fetch_range`/`fetch_multi_range`) — все реализованы в `lumen-network` (70 range-тестов). Без keep-alive реальный сайт = 50× TCP handshakes.
  - **Find in page (Ctrl+F)** (`[P4]`).
  - **DevTools / Inspector минимум через CDP** (`[P4]`) — DOM tree + computed styles + network log. Без этого debug собственного движка невозможен.
  - **`mix-blend-mode` / `backdrop-filter` / `isolation`** (`[P1+P2]`) — нужны isolation groups в compositor pipeline. P1 — parsing + stacking model; P2 — paint pipeline + isolation groups.
- **Automation Phase 2 (ADR-006, §6.11):**
  - **`lumen-bidi-server` крейт** — WebDriver BiDi subset over WebSocket. Цель: `playwright.connect('ws://localhost:9222/session')` работает из коробки. Запуск через `lumen --bidi-port N`.
  - **Ship BiDi-gaps как built-in** — то, чего нет в W3C Working Draft (см. Playwright #32577, Cypress #30447): full response body access, `resourceType`, locale/timezone/offline emulation, per-context UA + extra headers, viewport-before-popup, per-context preload scripts, full download lifecycle, cookie change events, per-origin storage clear, дешёвая network interception. Документировать gap-mapping в `docs/how-it-works/subsystems/lumen-bidi-server.md`.
  - **Espresso/Computer-use bridge для тестировщиков** — заранее закладывается accessibility-tree query API через MCP, аналогичный Playwright `getByRole`, чтобы тесты не зависели от CSS-классов и переживали DOM-рефакторы.
- **Tab lifecycle Phase 2** (§11.4, [ADR-008](../decisions/ADR-008-tab-lifecycle-memory-tiers.md)):
  - **T2 (JS heap snapshot)** — async-save в SQLite при T1→T2 (трек 10I); async-load с indeterminate UI hint при > 100ms; zstd compression; cap 5 MB/tab disk.
  - **T3 (full hibernation)** — DOM serialization через `bincode + deflate` в SQLite (трек 10J); в RAM остаётся только `TabMetadata` (URL, title, scroll, favicon) <200 KB/tab.
  - **GPU layer LRU + texture recycling** (трек 10F) — `wgpu::Texture` pool для off-viewport stacking contexts.
  - **Glyph atlas LRU eviction** (трек 10G).
  - **UI affordance** (трек 10K) — иконка "Z" / fade-opacity на спящих вкладках в tab strip, tooltip с tier-info, loading-spinner при restore > 200ms.
  - **JS heap GC tuning per tier** (трек 10L) — мягкий GC для активной, агрессивный для idle.
- **Цель:** публичная альфа, форумы и простые SPA, в Lumen начинают **жить** долго; Playwright/Selenium/Cypress тесты сторонних команд работают на Lumen; **50 открытых вкладок ≤ 600 MB total RAM**.

### Фаза 3 — v1.0 (36–48 месяцев)
- ✅ Переход на V8 (`rusty_v8`) — выполнен в S12b (2026-08-04), см. Фазу 2.
- Tier 2 Web APIs.
- IndexedDB, Canvas 2D.
- HTTP/3.
- Service Workers.
- WebFonts (WOFF2).
- Расширения (свой минимальный формат).
- WPT pass rate ≥ 60% — **регрессионная сеть по подсистемам, не критерий готовности** (решение 2026-10-12, [ADR-034](../decisions/ADR-034-site-compatibility-strategy.md)): процент WPT насыщается и не показывает, работают ли реальные сайты (Ladybird проходит 93,8 % подтестов и остаётся пре-альфой — [исследование](../research/site-compat/report.md) §5). Готовность к v1.0 задают ворота ниже.
- **Опциональный AI-модуль (§12.5):** `lumen-ai` крейт за feature-флагом. Семантический поиск, суммаризация, RAG над собственной историей. Bundle без AI остаётся basic-вариантом.
- **Семантические закладки (§12.8)** — опционально, требует AI.
- **Browser fundamentals — Phase 3+** (полный список — в [docs/state/ROADMAP.md](../state/ROADMAP.md), трек «Browser fundamentals»):
  - **WebSockets (RFC 6455) + Server-Sent Events + Fetch API runtime с AbortController** (`[P3]`).
  - **HTTP auth (Basic + Digest)** (`[P3]`, готово) — `HttpClient::with_credentials` + RFC 7617/7616 в `lumen-network::auth`. Negotiate/NTLM + client certificates (mTLS) — отложены.
  - **OCSP stapling + CT log enforcement + invalid cert UI** (`[P3]`, готово) — `LumenVerifier` (`lumen-network::tls::verifier`) слоит A3 (стэплед-OCSP `revoked` → hard-fail) и A4 (CT SCT-сбор, ≥2 логов) поверх webpki chain-валидации; `CertInterstitial` (`lumen-shell::panels::cert_interstitial`) блокирует навигацию на `Error::CertInvalid` с Back/Proceed anyway, `tls::bypass` — session-scoped hostname-реестр обхода. `PanelCertData` несёт revocation/CT-строки (вердикт OCSP-стейплинга последнего полного рукопожатия с хостом; число SCT в листе и операторов с проверенной подписью) и красный заголовок при ошибке.
  - **Safe Browsing equivalent** (`[P3]`, готово) — `SafeBrowsingList` (SQLite) + `SafeBrowsingFilter` поверх `RequestFilter`-точки; полные SHA-256 + 20 канонических вариантов на URL; без облачного API.
  - **Back/forward cache (bfcache)** (`[P4]`).
  - **Navigation API + History API runtime** (`[P4]`, готово) — History API полностью привязан к реальному back-forward стеку; `window.navigation` (entries/navigate/back/forward/traverseTo, intercept round-trip, `navigate`/`navigatesuccess`/`navigateerror`/`currententrychange`) читает/пишет тот же стек; multi-step `history.go(n)`/`traverseTo(key)`, пересекающий полнодокументную границу, корректно перезагружает нужный документ перед применением same-document destination.
  - **Web Animations API runtime** (`[P1+P2+P4]`) — compositor-driven для transform/opacity. P1 — value interpolation в момент t; P2 — compositor offload; P4 — animation timeline scheduling.
  - **`<contenteditable>` + Input Events Level 2 + Selection / Range API** (`[P1+P4]`) — P1 — DOM mutations + Selection/Range типы + `beforeinput`/`input` event firing; P4 — input dispatch (keyboard / IME / drag-drop / paste) + undo stack.
  - **Service Worker runtime** (`[P3+P4]`) — fetch interception / push / background sync. P3 — fetch interception API + push delivery + bg sync queue; P4 — отдельный JS worker context + lifecycle.
  - **Spell check** (`[P3+P4]`) через Hunspell-словари — русский словарь обязателен. P3 — словарь loader / Hunspell-формат parser / storage; P4 — squiggly render + context menu + OS API integration.
  - **Variable fonts axes runtime** (`[P2]`) — `font-variation-settings`.
  - **Color management + Display P3 / Rec2020 / ICC** (`[P2]`).
  - **Print pipeline runtime** (`[P1+P2+P4]`) — pagination algorithm над уже parsed `@page` и break-* properties, PDF generation. P1 — pagination algorithm; P2 — PDF rendering из display list; P4 — print preview UI.
  - **GC integration JS ↔ DOM** (`[P1+P4]`) — cycle collector между Rust DOM и JS engine. Архитектурная задача при интеграции QuickJS / V8. P1 — DOM wrapper hooks; P4 — JS engine integration + cycle collector algorithm.
  - **Permission prompt UI + Download UI** (`[P4]`) поверх существующего permissions/downloads storage.
  - **GPU process / sandbox** (`[P4]`) — seccomp / AppContainer / App Sandbox, расширение site isolation.
- **Automation Phase 3 (опционально, по запросу):**
  - **`lumen-cdp-shim` крейт** — Chrome DevTools Protocol subset как **thin adapter** поверх `BrowserSession`. Triggered only by real named demand from a legacy Puppeteer-using project. До этого CDP-кода в Lumen нет (см. ADR-006 «Graduation triggers»).
- **Уровень 0 «сайт работает»** — дорожка `COMPAT` в [docs/state/ROADMAP.md](../state/ROADMAP.md), стратегия — [ADR-034](../decisions/ADR-034-site-compatibility-strategy.md), обоснование — [`docs/research/site-compat/report.md`](../research/site-compat/report.md) §7.
- **Ворота готовности (решение 2026-10-12).** Выпуск определяют метрики сквозных сценариев, а не список функций. Определения метрик — отчёт §7.8; пороги — предложение исследования, калибруются по базовому замеру этапа 1.
  1. **Закрытая альфа** (выход этапа 1, ~3 мес): идентичность согласована во всех слоях (ICR = 0, гейт CI); 0 тупиков в критичных сценариях — каждый либо проходит, либо даёт распознанный экран с выходом ≤ 2 кликов, включая «Открыть в другом браузере»; на Windows с антивирусом, проверяющим HTTPS, топ-50 сайтов открываются; есть базовые замеры всех метрик.
  2. **Публичная бета** (~6 мес): взвешенная доля пройденных сквозных сценариев (SPR-w) ≥ 90 %; 100 % провалов must-work объяснены и имеют передачу ≤ 2 кликов; пакет правок доставляется удалённо; банки на сертификатах НУЦ открываются после одного согласия; опубликован список «что в Lumen пока не работает».
  3. **Широкий релиз / v1.0** (выход этапа 2): SPR-w ≥ 95 %; критичные сценарии (вход Google/Яндекс/VK/ЕСИА, банки, 3-D Secure) — 100 % без передачи, кроме DRM, ГОСТ и электронной подписи; паритет с Chrome на корпусе ≥ 90 % (RU) / ≥ 85 % (global); ≤ 2 крахов и зависаний на 1000 загрузок корпуса; ≤ 1 сбой в критичных сценариях на человека за 14 дней в opt-in бете.
- **Цель:** стабильный релиз.

### Фаза 4 — После 1.0
- Подмножество WebGL (по запросам). 🟡 Базовый функциональный контекст готов (§7F): `canvas.getContext('webgl')` → `lumen_paint::SoftwareWebGl` (CPU-растеризатор), buffers/shaders/programs/attribs/uniforms/drawArrays/readPixels. **GLSL ES исполняется** — `crates/engine/paint/src/glsl.rs` (~1700 строк: парсер + интерпретатор; `draw_arrays_shaded` гоняет `exec_main` для vertex-шейдера и `run_fragment_at` для fragment-шейдера). Остаточный gap: фреймбуфер `SoftwareWebGl::pixels()` НЕ презентится в страничный `<canvas>` — результат доступен только через `readPixels` (в отличие от WebGPU-пути `canvas2d::present_rgba`). Доделать: present-путь webgl→canvas (аналог U-4c Stage 3 для WebGPU).
- Mobile (Android через NDK; iOS — упрётся в Apple-policy).
- **Sync через E2E (§12.11)** — self-host или P2P. Mobile-клиент критичен для real use-case.
- **Граф знаний (§12.9)** — визуализация коллекции.
- Локализация UI.

---

