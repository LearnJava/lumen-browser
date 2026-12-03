//! Preload-сканер для HTML chunks (HTML Living Standard §13.2.6.4.7
//! «Speculative HTML parsing»).
//!
//! Бежит поверх [`crate::tokenizer::Tokenizer`] и эмитит ссылки на
//! subresource-ы, которые shell может **начать загружать ещё ДО** того,
//! как main parser построит DOM. Это даёт parallelism: пока tree-builder
//! доделывает обработку HTML, network-слой уже тянет CSS, картинки,
//! шрифты, скрипты.
//!
//! Что распознаём:
//!
//! * `<link rel="stylesheet" href="...">` — внешний CSS;
//! * `<link rel="preload" href="..." as="...">` — author-явный hint;
//! * `<link rel="modulepreload" href="...">` и `<link rel="prefetch" href="...">`
//!   — остальные два вида author-хинтов (BUG-826: до этого оба токена не
//!   попадали ни в один вариант `match`, поэтому для них не было даже строки
//!   в сетевом логе);
//! * `<link rel="preconnect|dns-prefetch" href="...">` — connection-уровневые
//!   подсказки, эмитим как `Preconnect { url }` (тип = только origin, но
//!   мы не парсим URL — это работа shell);
//! * `<script src="...">` — внешний JS (хотя в Phase 0 мы JS не исполняем);
//! * `<img src="...">` и `<img srcset="..." sizes="...">` — растровая графика;
//! * `<source srcset="...">` внутри `<picture>` — растровая графика с
//!   media-conditions (сам media-фильтр не применяем здесь — выбор
//!   правильного кандидата делает picker по факту resize-а; preload
//!   качает все потенциальные candidate-URL для самой нижней ветки,
//!   но в Phase 0 я эмитю только `srcset`-строку, чтобы caller сам
//!   решил, что с ней делать).
//!
//! Что **не** делаем:
//!
//! * Не строим DOM (это работа `tree_builder`).
//! * Не резолвим относительные URL — caller (shell) должен сам прогнать
//!   через `Url::resolve(base)`.
//! * Не парсим внутренности `srcset`/`sizes` — отдаём сырыми строками,
//!   чтобы caller мог либо прокачать через [`crate::srcset::parse_srcset`],
//!   либо просто фетчить кандидатов pessimistically.
//! * Не валидируем URL — пустую строку и whitespace-only `href` мы
//!   silently пропускаем (lenient, как и tokenizer).
//! * Не фильтруем по `media` / `type` на `<source>` — preload должен
//!   быть speculative, поэтому фетчим все candidate URL; финальный
//!   pick зависит от viewport-а в момент layout-а.
//!
//! Случаи, когда у одного тега несколько hints, сейчас не возникают —
//! `<link rel>` может быть multi-token (`rel="preload stylesheet"`), и
//! тогда мы эмитим оба hint-а в порядке `rel`-токенов: тип каждого
//! токена обрабатывается независимо. Дубликаты по URL — на совести
//! caller-а (shell может дедуплицировать через свой fetch-кэш).

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use crate::push_tokenizer::PushTokenizer;
use crate::tokenizer::{Token, Tokenizer};

/// Один speculative-fetch hint, извлечённый preload-сканером.
///
/// URL — сырая строка из атрибута, без trim-а (HTML5 `Reflect.IDL` для
/// `href`/`src` сохраняет whitespace, но мы сами trim-аем в самом
/// сканере; caller получает уже trimmed-form). Резолв относительно
/// base URL — работа shell-а.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreloadHint {
    /// `<link rel="stylesheet" href="...">`. Caller должен дополнительно
    /// проверить, что у author-а нет `disabled`-атрибута (для Phase 0
    /// мы это не делаем — disabled-stylesheets редкие).
    Stylesheet {
        /// Значение атрибута `href` (trimmed).
        url: String,
        /// Значение атрибута `media` как есть (trimmed), `None` если атрибут
        /// отсутствует или пуст. Матчинг против текущего media-контекста —
        /// работа caller-а (BUG-268: print-only листы не должны попадать
        /// в экранный каскад).
        media: Option<String>,
        /// `fetchpriority` (HTML LS §2.5.7), нормализован в `"high"`/`"low"`;
        /// `None` — атрибут отсутствует, `"auto"` или невалиден, caller
        /// должен упасть на эвристику `FetchPriority::for_kind`.
        fetch_priority: Option<String>,
        /// Атрибут `nonce` как есть, `None` — атрибута нет. CSP
        /// (`style-src-elem 'nonce-…'`) пропускает по нему запрос раньше,
        /// чем смотрит на URL: без него ранний прогрев листа под
        /// nonce-политикой был бы невозможен (BUG-1185).
        nonce: Option<String>,
    },
    /// `<script src="...">`. Без `type="module"` и атрибутов defer/async —
    /// caller-у достаточно URL.
    Script {
        url: String,
        /// См. `Stylesheet::fetch_priority`.
        fetch_priority: Option<String>,
        /// См. `Stylesheet::nonce` (`script-src-elem 'nonce-…'`).
        nonce: Option<String>,
        /// Атрибут `integrity` как есть (SRI-метаданные): хэш-источники
        /// `script-src-elem` пропускают запрос по нему (CSP3 §6.7.1.1).
        integrity: Option<String>,
    },
    /// `<img src="...">` или fallback-fetch одиночного `<img>`. `srcset`
    /// и `sizes` отделены для удобства caller-а; при отсутствии срабатывает
    /// только `src`.
    Image {
        url: Option<String>,
        srcset: Option<String>,
        sizes: Option<String>,
        /// См. `Stylesheet::fetch_priority`.
        fetch_priority: Option<String>,
        /// `loading="lazy"` (HTML LS §2.6.6.9): байтовый прогрев (LOAD-5)
        /// такую картинку пропускает — ближе к вьюпорту её грузит
        /// IntersectionObserver-путь, греть заранее запрещает сам атрибут.
        lazy: bool,
    },
    /// `<source srcset="...">` внутри `<picture>` / `<video>` / `<audio>`.
    /// `media`-атрибут специально не учитываем — речь о preload, fetch
    /// должен быть speculative для всех media-веток. Caller волен
    /// фильтровать post-factum.
    SourceSet { srcset: String, sizes: Option<String> },
    /// `<link rel="preload" href="..." as="...">`. `as_kind` — нормализован
    /// в lower-case (HTML5 §4.6.7 «The link element» — destination keyword).
    /// Caller сам решает, какой fetch-приоритет / Accept-header выставить.
    Preload {
        url: String,
        as_kind: Option<String>,
        /// См. `Stylesheet::fetch_priority`.
        fetch_priority: Option<String>,
        /// См. `Stylesheet::nonce`: пропускает хинт `as=script`/`as=style`
        /// под nonce-политикой (BUG-1491).
        nonce: Option<String>,
    },
    /// `<link rel="modulepreload" href="...">`. `as` спекой ограничен
    /// script-подобными destination-ами, поэтому здесь не хранится: caller
    /// (JS-шим) перечитывает атрибут с самого элемента.
    ModulePreload {
        url: String,
        /// См. `Stylesheet::nonce` (`script-src-elem 'nonce-…'`, BUG-1491).
        nonce: Option<String>,
    },
    /// `<link rel="prefetch" href="...">` — ресурс для будущей навигации.
    /// Destination-агностичен: `as`/`type` его не фильтруют.
    Prefetch { url: String },
    /// `<link rel="preconnect">` / `rel="dns-prefetch"`. URL — это origin
    /// (по spec — `href`, обычно `https://cdn.example/`). Caller-у этого
    /// достаточно, чтобы открыть TCP/TLS-сокет / резолвить DNS заранее.
    Preconnect {
        url: String,
        /// `true` если `rel="dns-prefetch"` (легче — только DNS), `false`
        /// для `rel="preconnect"` (полный TCP+TLS handshake).
        dns_only: bool,
    },
}

/// Пробежать по HTML и вернуть все subresource-hint-ы, найденные в
/// start-тегах.
///
/// Не строит DOM, не исполняет скрипты. Использует общий
/// [`Tokenizer`] — поведение RAWTEXT/RCDATA одинаковое с main parser-ом.
/// Это значит, что внутри `<script>`/`<style>` мы не извлекаем hint-ов
/// (там литеральный текст до `</tag` — `<img src=...>` в комментарии
/// `<style>...</style>` не парсится как тег). Это правильно: spec-овский
/// scanner делает то же самое.
///
/// End-теги, текст, комментарии, doctype — игнорируются.
///
/// Для streaming-обработки используйте [`PreloadScanner`].
pub fn scan_preload_hints(input: &str) -> Vec<PreloadHint> {
    let tokens: Vec<Token> = Tokenizer::new(input).collect();
    collect_hints_from_tokens(&tokens)
}

/// [`scan_preload_hints`] плюс текст каждой `<meta http-equiv="Content-Security-Policy">`
/// документа (как [`PreloadScanner::meta_csp`]): однопроходному вызывающему,
/// у которого нет DOM, нужны обе половины, чтобы проверить хинты CSP до
/// запроса (BUG-1491).
pub fn scan_preload_hints_with_meta_csp(input: &str) -> (Vec<PreloadHint>, Vec<String>) {
    let tokens: Vec<Token> = Tokenizer::new(input).collect();
    let mut meta_csp = Vec::new();
    collect_meta_csp(&tokens, &mut meta_csp);
    (collect_hints_from_tokens(&tokens), meta_csp)
}

fn collect_link_hints(attrs: &[(String, String)], out: &mut Vec<PreloadHint>) {
    let rel = find_attr(attrs, "rel").map(|v| v.to_ascii_lowercase());
    let href = find_attr(attrs, "href").map(str::trim).filter(|s| !s.is_empty());
    let as_kind = find_attr(attrs, "as").map(|v| v.trim().to_ascii_lowercase());
    let media = find_attr(attrs, "media")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // `fetchpriority` — content-атрибут самого `<link>`, один и тот же для
    // всех hint-ов, эмитированных из multi-token `rel` (HTML LS §2.5.7).
    let fetch_priority = normalize_fetch_priority(attrs);

    let Some(rel) = rel else {
        return;
    };
    let Some(href) = href else {
        return;
    };

    // `rel` может содержать список keywords (`rel="preload stylesheet"`).
    // Каждый эмитится отдельным hint-ом.
    for token in rel.split_ascii_whitespace() {
        match token {
            "stylesheet" => out.push(PreloadHint::Stylesheet {
                url: href.to_string(),
                media: media.clone(),
                fetch_priority: fetch_priority.clone(),
                nonce: find_attr(attrs, "nonce").map(str::to_string),
            }),
            "preload" => out.push(PreloadHint::Preload {
                url: href.to_string(),
                as_kind: as_kind
                    .as_ref()
                    .filter(|s| !s.is_empty())
                    .cloned(),
                fetch_priority: fetch_priority.clone(),
                nonce: find_attr(attrs, "nonce").map(str::to_string),
            }),
            "modulepreload" => out.push(PreloadHint::ModulePreload {
                url: href.to_string(),
                nonce: find_attr(attrs, "nonce").map(str::to_string),
            }),
            "prefetch" => out.push(PreloadHint::Prefetch {
                url: href.to_string(),
            }),
            "preconnect" => out.push(PreloadHint::Preconnect {
                url: href.to_string(),
                dns_only: false,
            }),
            "dns-prefetch" => out.push(PreloadHint::Preconnect {
                url: href.to_string(),
                dns_only: true,
            }),
            _ => {}
        }
    }
}

fn collect_script_hint(attrs: &[(String, String)], out: &mut Vec<PreloadHint>) {
    if let Some(src) = find_attr(attrs, "src").map(str::trim)
        && !src.is_empty()
    {
        out.push(PreloadHint::Script {
            url: src.to_string(),
            fetch_priority: normalize_fetch_priority(attrs),
            nonce: find_attr(attrs, "nonce").map(str::to_string),
            integrity: find_attr(attrs, "integrity").map(str::to_string),
        });
    }
}

fn collect_img_hint(attrs: &[(String, String)], out: &mut Vec<PreloadHint>) {
    let src = find_attr(attrs, "src")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let srcset = find_attr(attrs, "srcset")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let sizes = find_attr(attrs, "sizes")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if src.is_none() && srcset.is_none() {
        return;
    }
    let lazy = find_attr(attrs, "loading")
        .map(|v| v.trim().eq_ignore_ascii_case("lazy"))
        .unwrap_or(false);
    out.push(PreloadHint::Image { url: src, srcset, sizes, fetch_priority: normalize_fetch_priority(attrs), lazy });
}

/// Нормализует `fetchpriority` (HTML LS §2.5.7) на `<link>`/`<img>`/`<script>`:
/// `"high"`/`"low"` (case-insensitive) сохраняются как lower-case, всё
/// остальное — отсутствие атрибута, `"auto"`, опечатка — `None`, сигнализируя
/// caller-у упасть на эвристику `FetchPriority::for_kind`. Тот же контракт,
/// что и `lumen_dom`'s `normalize_fetch_priority` для `<iframe>`, но не
/// шарится напрямую — `lumen-html-parser` не зависит от `lumen-dom`.
fn normalize_fetch_priority(attrs: &[(String, String)]) -> Option<String> {
    match find_attr(attrs, "fetchpriority")?.trim().to_ascii_lowercase().as_str() {
        "high" => Some("high".to_string()),
        "low" => Some("low".to_string()),
        _ => None,
    }
}

fn collect_source_hint(attrs: &[(String, String)], out: &mut Vec<PreloadHint>) {
    let Some(srcset) = find_attr(attrs, "srcset")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let sizes = find_attr(attrs, "sizes")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    out.push(PreloadHint::SourceSet {
        srcset: srcset.to_string(),
        sizes,
    });
}

/// Инкрементальный preload-сканер (HTML LS §13.2.6.4.7).
///
/// В отличие от [`scan_preload_hints`], которая принимает полную HTML-строку,
/// `PreloadScanner` обрабатывает HTML **chunk-ами** — по мере прихода байт
/// из сети. Hint-ы эмитятся немедленно при обнаружении, ещё до того как
/// tree-builder получил и разобрал полный документ.
///
/// Это даёт реальный выигрыш: stylesheet/шрифты после первых 8 КБ HTML
/// (за пределами окна `STREAM_CHUNK_BYTES`) не теряются — каждый `HtmlChunk`
/// сканируется отдельно, а shell аккумулирует хинты по всем chunk-ам.
///
/// # Использование
///
/// ```rust,no_run
/// use lumen_html_parser::preload_scanner::PreloadScanner;
///
/// let html_chunks: &[&[u8]] = &[];
/// let mut scanner = PreloadScanner::new();
/// for chunk in html_chunks {
///     for hint in scanner.feed_bytes(chunk) {
///         // ранний fetch
///         let _ = hint;
///     }
/// }
/// for hint in scanner.end() {
///     // финальные hint-ы из незавершённого хвоста
///     let _ = hint;
/// }
/// ```
pub struct PreloadScanner {
    push: PushTokenizer,
    meta_csp: Vec<String>,
    meta_referrer: Vec<String>,
}

impl PreloadScanner {
    /// Создаёт новый инкрементальный сканер.
    pub fn new() -> Self {
        Self { push: PushTokenizer::new(), meta_csp: Vec::new(), meta_referrer: Vec::new() }
    }

    /// Скармливает очередной chunk сырых байт и возвращает все hint-ы,
    /// найденные в полностью разобранных токенах этого chunk-а.
    ///
    /// Незавершённые теги на границе chunk-а автоматически буферизуются
    /// и обрабатываются при следующем `feed_bytes` или `end`.
    pub fn feed_bytes(&mut self, chunk: &[u8]) -> Vec<PreloadHint> {
        let tokens = self.push.feed_bytes(chunk);
        collect_meta_csp(&tokens, &mut self.meta_csp);
        collect_meta_referrer(&tokens, &mut self.meta_referrer);
        collect_hints_from_tokens(&tokens)
    }

    /// Завершает ввод и возвращает hint-ы из буферизованного хвоста.
    ///
    /// После вызова `end` объект нельзя использовать для дальнейшего `feed_bytes`.
    pub fn end(&mut self) -> Vec<PreloadHint> {
        let tokens = self.push.end();
        collect_meta_csp(&tokens, &mut self.meta_csp);
        collect_meta_referrer(&tokens, &mut self.meta_referrer);
        collect_hints_from_tokens(&tokens)
    }

    /// Текст каждой `<meta http-equiv="Content-Security-Policy" content>`,
    /// встреченной до сих пор, в порядке документа — включая встреченные в
    /// том же chunk-е, что и последние hint-ы (BUG-1185). Caller обязан
    /// проверить ими ранний прогрев так же, как CSP заголовка ответа: DOM
    /// ещё не построен, и окончательный гейт этих политик пока не видит.
    /// Политика из того же chunk-а применяется и к hint-ам до неё — строже
    /// спецификации, но цена ошибки — лишь пропущенный прогрев.
    pub fn meta_csp(&self) -> &[String] {
        &self.meta_csp
    }

    /// `content` каждого `<meta name="referrer">`, встреченного до сих пор, в
    /// порядке документа (LOAD-3C). Раннему прогреву скриптов нужна та же
    /// referrer-политика, с которой финальный проход возьмёт тот же URL, а DOM
    /// с `Document::meta_referrer` на этом этапе ещё не построен.
    pub fn meta_referrer(&self) -> &[String] {
        &self.meta_referrer
    }
}

/// Дописать в `out` `content` каждого `<meta name="referrer">` из `tokens` —
/// тот же отбор, что у разборщика DOM (`Document::add_meta_referrer`).
fn collect_meta_referrer(tokens: &[Token], out: &mut Vec<String>) {
    for tok in tokens {
        if let Token::StartTag { name, attrs, .. } = tok
            && name == "meta"
            && find_attr(attrs, "name").is_some_and(|v| v.eq_ignore_ascii_case("referrer"))
            && let Some(content) = find_attr(attrs, "content")
        {
            out.push(content.to_string());
        }
    }
}

/// Дописать в `out` `content` каждого `<meta http-equiv="Content-Security-Policy">`
/// из `tokens` — тот же отбор, что у shell-ового `collect_meta_csp` по DOM.
fn collect_meta_csp(tokens: &[Token], out: &mut Vec<String>) {
    for tok in tokens {
        if let Token::StartTag { name, attrs, .. } = tok
            && name == "meta"
            && find_attr(attrs, "http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-security-policy"))
            && let Some(content) = find_attr(attrs, "content")
        {
            out.push(content.to_string());
        }
    }
}

impl Default for PreloadScanner {
    fn default() -> Self {
        Self::new()
    }
}

/// Извлечь hint-ы из готовых токенов (общая логика для `scan_preload_hints`
/// и `PreloadScanner`).
fn collect_hints_from_tokens(tokens: &[Token]) -> Vec<PreloadHint> {
    let mut out = Vec::new();
    for tok in tokens {
        let Token::StartTag { name, attrs, .. } = tok else {
            continue;
        };
        match name.as_str() {
            "link" => collect_link_hints(attrs, &mut out),
            "script" => collect_script_hint(attrs, &mut out),
            "img" => collect_img_hint(attrs, &mut out),
            "source" => collect_source_hint(attrs, &mut out),
            _ => {}
        }
    }
    out
}

/// ASCII case-insensitive lookup атрибута. Имена в нашем tokenizer-е
/// уже lower-case (HTML5 §13.2.5.32), но lookup всё равно делаем
/// case-insensitive для robustness к будущим изменениям токенайзера.
fn find_attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Разобрать значение HTTP-заголовка `Link` (RFC 8288 §3) в те же
/// [`PreloadHint`], что эмитит HTML-сканер для `<link rel>` — GAP-EARLYHINTS
/// срез 3 (RFC 8297 103 Early Hints): преконнект/прелоад-хинты из
/// заголовка должны стартовать так же, как author-хинты из разметки,
/// переиспользуя один и тот же `rel`-словарь ([`collect_link_hints`] для
/// `<link>`-тегов).
///
/// Формат одного элемента: `<url-reference>; param1=value1; param2="value 2"`,
/// элементы разделены запятой. `rel` может нести несколько keyword-ов
/// (`rel="preload stylesheet"`) — каждый эмитится отдельным hint-ом, как и
/// в HTML-сканере. Неизвестные `rel`-токены и элементы без `<url>`/`rel`
/// молча пропускаются (лениво, как и весь остальной модуль).
///
/// URL не резолвится относительно базы — тот же контракт, что и у
/// [`scan_preload_hints`]: caller прогоняет через `Url::resolve(base)`.
pub fn parse_link_header(header: &str) -> Vec<PreloadHint> {
    let mut out = Vec::new();
    for entry in split_link_header_entries(header) {
        let Some((url, params)) = parse_link_header_entry(entry) else {
            continue;
        };
        let rel = find_param(&params, "rel").map(str::to_ascii_lowercase);
        let Some(rel) = rel else {
            continue;
        };
        let as_kind = find_param(&params, "as")
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .filter(|s| !s.is_empty());
        for token in rel.split_ascii_whitespace() {
            match token {
                // RFC 8288 не определяет параметр `fetchpriority` — только
                // HTML-атрибут несёт author-override (срез 4); заголовочные
                // hint-ы всегда падают на эвристику `FetchPriority::for_kind`.
                "stylesheet" => out.push(PreloadHint::Stylesheet { url: url.clone(), media: None, fetch_priority: None, nonce: None }),
                "preload" => out.push(PreloadHint::Preload { url: url.clone(), as_kind: as_kind.clone(), fetch_priority: None, nonce: None }),
                "modulepreload" => out.push(PreloadHint::ModulePreload { url: url.clone(), nonce: None }),
                "prefetch" => out.push(PreloadHint::Prefetch { url: url.clone() }),
                "preconnect" => out.push(PreloadHint::Preconnect { url: url.clone(), dns_only: false }),
                "dns-prefetch" => out.push(PreloadHint::Preconnect { url: url.clone(), dns_only: true }),
                _ => {}
            }
        }
    }
    out
}

/// Разбить значение `Link`-заголовка на элементы по запятым верхнего
/// уровня — запятая внутри `<...>` (URL-reference) или `"..."` (quoted
/// param value) не считается разделителем (RFC 8288 §3, RFC 7230 §3.2.6
/// quoted-string).
fn split_link_header_entries(header: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut angle_depth = 0i32;
    let mut in_quotes = false;
    let mut start = 0usize;
    for (i, b) in header.bytes().enumerate() {
        match b {
            b'<' if !in_quotes => angle_depth += 1,
            b'>' if !in_quotes => angle_depth -= 1,
            b'"' => in_quotes = !in_quotes,
            b',' if angle_depth <= 0 && !in_quotes => {
                out.push(&header[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&header[start..]);
    out
}

/// Разобрать один элемент `Link`-заголовка в `(url, [(param, value)])`.
/// `None` если `<url-reference>` отсутствует или пуст.
fn parse_link_header_entry(entry: &str) -> Option<(String, Vec<(String, String)>)> {
    let entry = entry.trim();
    let open = entry.find('<')?;
    let close = entry[open..].find('>').map(|i| open + i)?;
    let url = entry[open + 1..close].trim();
    if url.is_empty() {
        return None;
    }
    let mut params = Vec::new();
    for part in entry[close + 1..].split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some(eq) = part.find('=') else { continue };
        let key = part[..eq].trim().to_owned();
        let mut value = part[eq + 1..].trim();
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = &value[1..value.len() - 1];
        }
        params.push((key, value.to_owned()));
    }
    Some((url.to_owned(), params))
}

/// ASCII case-insensitive lookup среди `Link`-заголовка параметров
/// (`find_attr`-аналог для `(String, String)` пар, разобранных
/// [`parse_link_header_entry`]).
fn find_param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_yields_no_hints() {
        assert!(scan_preload_hints("").is_empty());
        assert!(scan_preload_hints("  \n  ").is_empty());
        assert!(scan_preload_hints("<p>hello</p>").is_empty());
    }

    #[test]
    fn link_stylesheet() {
        let hints = scan_preload_hints(r#"<link rel="stylesheet" href="theme.css">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet {
                url: "theme.css".into(),
                media: None, fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_stylesheet_media_attr_preserved() {
        // BUG-268: атрибут media должен дойти до caller-а, чтобы shell
        // мог не вливать print-only лист в экранный каскад.
        let hints = scan_preload_hints(r#"<link rel="stylesheet" media="print" href="print.css">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet {
                url: "print.css".into(),
                media: Some("print".into()), fetch_priority: None, nonce: None }]
        );
        // Пустой/whitespace-only media эквивалентен отсутствию атрибута.
        let hints = scan_preload_hints(r#"<link rel="stylesheet" media="  " href="a.css">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet { url: "a.css".into(), media: None , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_stylesheet_case_insensitive() {
        // HTML — case-insensitive в tag/attr names; tokenizer уже
        // нормализует в lower-case.
        let hints = scan_preload_hints(r#"<LINK REL="Stylesheet" HREF="theme.css">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet {
                url: "theme.css".into(),
                media: None, fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_preload_with_as() {
        let hints =
            scan_preload_hints(r#"<link rel="preload" href="font.woff2" as="font">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload {
                url: "font.woff2".into(),
                as_kind: Some("font".into()), fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_preload_without_as() {
        // `as` отсутствует — caller увидит None и сам решит default.
        let hints = scan_preload_hints(r#"<link rel="preload" href="x.bin">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload {
                url: "x.bin".into(),
                as_kind: None, fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_preconnect_full() {
        let hints =
            scan_preload_hints(r#"<link rel="preconnect" href="https://cdn.example/">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preconnect {
                url: "https://cdn.example/".into(),
                dns_only: false,
            }]
        );
    }

    #[test]
    fn link_dns_prefetch() {
        let hints =
            scan_preload_hints(r#"<link rel="dns-prefetch" href="//cdn.example/">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preconnect {
                url: "//cdn.example/".into(),
                dns_only: true,
            }]
        );
    }

    #[test]
    fn link_rel_with_multiple_tokens_emits_both() {
        // `rel="preload stylesheet"` — крайний случай: эмитим оба hint-а.
        // Order: как в `rel`-атрибуте.
        let hints = scan_preload_hints(
            r#"<link rel="preload stylesheet" href="hero.css" as="style">"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preload {
                    url: "hero.css".into(),
                    as_kind: Some("style".into()), fetch_priority: None, nonce: None },
                PreloadHint::Stylesheet {
                    url: "hero.css".into(),
                    media: None, fetch_priority: None, nonce: None },
            ]
        );
    }

    #[test]
    fn link_modulepreload_and_prefetch() {
        // BUG-826: оба токена сканер раньше не знал вовсе.
        let hints = scan_preload_hints(
            r#"<link rel="modulepreload" href="mod.js">
               <link rel="prefetch" href="/next.html">"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::ModulePreload { url: "mod.js".into(), nonce: None },
                PreloadHint::Prefetch { url: "/next.html".into() },
            ]
        );
    }

    #[test]
    fn link_unknown_rel_skipped() {
        // `rel="icon"`/`canonical`/`manifest` — не subresource preload.
        let hints = scan_preload_hints(
            r#"<link rel="icon" href="/favicon.ico">
               <link rel="canonical" href="https://example/">"#,
        );
        assert!(hints.is_empty());
    }

    #[test]
    fn link_without_href_skipped() {
        let hints = scan_preload_hints(r#"<link rel="stylesheet">"#);
        assert!(hints.is_empty());
    }

    #[test]
    fn link_without_rel_skipped() {
        let hints = scan_preload_hints(r#"<link href="theme.css">"#);
        assert!(hints.is_empty());
    }

    #[test]
    fn link_empty_href_skipped() {
        let hints = scan_preload_hints(r#"<link rel="stylesheet" href="">"#);
        assert!(hints.is_empty());
        let hints = scan_preload_hints(r#"<link rel="stylesheet" href="   ">"#);
        assert!(hints.is_empty());
    }

    #[test]
    fn script_with_src() {
        let hints = scan_preload_hints(r#"<script src="app.js"></script>"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Script {
                url: "app.js".into()
            , fetch_priority: None, nonce: None, integrity: None }]
        );
    }

    #[test]
    fn inline_script_without_src_skipped() {
        // Inline <script> без src — не subresource. И его тело (RAWTEXT)
        // не должно дать ложных match-ов на `<img>` внутри.
        let hints = scan_preload_hints(
            r#"<script>var s = '<img src="fake.png">'; console.log(s);</script>"#,
        );
        assert!(hints.is_empty());
    }

    #[test]
    fn style_body_does_not_match() {
        // `<style>` тело — RAWTEXT, в нём `<img>` буквальный текст и
        // токенизатор его не парсит как старт-тег.
        let hints = scan_preload_hints(
            r#"<style>body { background: url(real.png); }</style>
               <img src="actual.jpg">"#,
        );
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("actual.jpg".into()),
                srcset: None,
                sizes: None, fetch_priority: None, lazy: false }]
        );
    }

    #[test]
    fn img_with_src() {
        let hints = scan_preload_hints(r#"<img src="cat.png">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("cat.png".into()),
                srcset: None,
                sizes: None, fetch_priority: None, lazy: false }]
        );
    }

    #[test]
    fn img_with_srcset_and_sizes() {
        let hints = scan_preload_hints(
            r#"<img srcset="s.png 480w, m.png 1024w" sizes="100vw" src="fb.png">"#,
        );
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("fb.png".into()),
                srcset: Some("s.png 480w, m.png 1024w".into()),
                sizes: Some("100vw".into()), fetch_priority: None, lazy: false }]
        );
    }

    #[test]
    fn img_srcset_only_no_src() {
        // `<img srcset="...">` без `src` — валидный кейс, picker сам
        // выберет кандидата.
        let hints = scan_preload_hints(r#"<img srcset="hi.png 2x">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: None,
                srcset: Some("hi.png 2x".into()),
                sizes: None, fetch_priority: None, lazy: false }]
        );
    }

    #[test]
    fn img_without_src_or_srcset_skipped() {
        let hints = scan_preload_hints(r#"<img alt="no source">"#);
        assert!(hints.is_empty());
    }

    #[test]
    fn source_inside_picture() {
        let hints = scan_preload_hints(
            r#"<picture>
                 <source srcset="hi.webp 1x, hi2.webp 2x" type="image/webp">
                 <img src="hi.jpg">
               </picture>"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::SourceSet {
                    srcset: "hi.webp 1x, hi2.webp 2x".into(),
                    sizes: None,
                },
                PreloadHint::Image {
                    url: Some("hi.jpg".into()),
                    srcset: None,
                    sizes: None, fetch_priority: None, lazy: false },
            ]
        );
    }

    #[test]
    fn source_without_srcset_skipped() {
        // `<source>` без srcset — невалиден; пропускаем.
        let hints = scan_preload_hints(r#"<source src="x.png">"#);
        assert!(hints.is_empty());
    }

    #[test]
    fn source_media_ignored_for_preload() {
        // Preload-сканер не фильтрует по media — фетчим все candidate URLs
        // pessimistically. Caller / picker post-factum выберет нужный
        // вариант по viewport-у.
        let hints = scan_preload_hints(
            r#"<source media="(min-width: 5000px)" srcset="never.webp">
               <source srcset="always.webp">"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::SourceSet {
                    srcset: "never.webp".into(),
                    sizes: None,
                },
                PreloadHint::SourceSet {
                    srcset: "always.webp".into(),
                    sizes: None,
                },
            ]
        );
    }

    #[test]
    fn full_page_order_preserved() {
        // Hints должны идти в source-order — это важно для shell-а:
        // первые fetch-и стартуют раньше.
        let hints = scan_preload_hints(
            r#"<!DOCTYPE html>
               <html>
               <head>
                 <link rel="preconnect" href="https://cdn.example/">
                 <link rel="stylesheet" href="reset.css">
                 <link rel="stylesheet" href="theme.css">
                 <script src="lib.js"></script>
               </head>
               <body>
                 <img src="hero.png" width="1200" height="600">
                 <picture>
                   <source srcset="thumb.webp" type="image/webp">
                   <img src="thumb.jpg">
                 </picture>
               </body>
               </html>"#,
        );
        assert_eq!(hints.len(), 7);
        assert!(matches!(hints[0], PreloadHint::Preconnect { .. }));
        assert!(matches!(hints[1], PreloadHint::Stylesheet { .. }));
        assert!(matches!(hints[2], PreloadHint::Stylesheet { .. }));
        assert!(matches!(hints[3], PreloadHint::Script { .. }));
        assert!(matches!(hints[4], PreloadHint::Image { .. }));
        assert!(matches!(hints[5], PreloadHint::SourceSet { .. }));
        assert!(matches!(hints[6], PreloadHint::Image { .. }));
    }

    #[test]
    fn cyrillic_attribute_values_preserved() {
        // Принцип №7: русский — first-class. URL с кириллицей в пути
        // должен дойти до caller-а без mangling-а.
        let hints =
            scan_preload_hints(r#"<link rel="stylesheet" href="/тема.css">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet {
                url: "/тема.css".into(),
                media: None, fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn href_attribute_trimmed() {
        // HTML5 не trim-ит href, но мы trim-аем — лидирующий/trailing
        // whitespace в URL почти всегда означает author-typo.
        let hints =
            scan_preload_hints(r#"<link rel="stylesheet" href="  theme.css  ">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet {
                url: "theme.css".into(),
                media: None, fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn self_closing_void_tags_processed() {
        // `<link>` и `<img>` — void elements, парсятся даже без `/>`.
        let hints = scan_preload_hints(r#"<link rel="stylesheet" href="x.css" /><img src="y.png" />"#);
        assert_eq!(hints.len(), 2);
    }

    // ---- GAP-EARLYHINTS срез 3: parse_link_header (RFC 8288 `Link:` header) ----

    #[test]
    fn link_header_preload_with_as() {
        let hints = parse_link_header(r#"<https://example.test/style.css>; rel=preload; as=style"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload {
                url: "https://example.test/style.css".into(),
                as_kind: Some("style".into()), fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_header_preconnect_and_dns_prefetch() {
        let hints = parse_link_header(
            r#"<https://cdn.example/>; rel=preconnect, <https://cdn2.example/>; rel="dns-prefetch""#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preconnect { url: "https://cdn.example/".into(), dns_only: false },
                PreloadHint::Preconnect { url: "https://cdn2.example/".into(), dns_only: true },
            ]
        );
    }

    #[test]
    fn link_header_multiple_entries_preserve_order() {
        let hints = parse_link_header(
            r#"</a.css>; rel=preload; as=style, </b.js>; rel=preload; as=script"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preload { url: "/a.css".into(), as_kind: Some("style".into()) , fetch_priority: None, nonce: None },
                PreloadHint::Preload { url: "/b.js".into(), as_kind: Some("script".into()) , fetch_priority: None, nonce: None },
            ]
        );
    }

    #[test]
    fn link_header_multi_token_rel_emits_both() {
        let hints = parse_link_header(r#"</hero.css>; rel="preload stylesheet"; as=style"#);
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preload { url: "/hero.css".into(), as_kind: Some("style".into()) , fetch_priority: None, nonce: None },
                PreloadHint::Stylesheet { url: "/hero.css".into(), media: None , fetch_priority: None, nonce: None },
            ]
        );
    }

    #[test]
    fn link_header_modulepreload_and_prefetch() {
        let hints = parse_link_header(
            r#"</mod.js>; rel=modulepreload, </next.html>; rel=prefetch"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::ModulePreload { url: "/mod.js".into(), nonce: None },
                PreloadHint::Prefetch { url: "/next.html".into() },
            ]
        );
    }

    #[test]
    fn link_header_unknown_rel_skipped() {
        assert!(parse_link_header(r#"</icon.png>; rel=icon"#).is_empty());
    }

    #[test]
    fn link_header_missing_rel_skipped() {
        assert!(parse_link_header(r#"</x.css>; as=style"#).is_empty());
    }

    #[test]
    fn link_header_empty_url_skipped() {
        assert!(parse_link_header(r#"<>; rel=preload"#).is_empty());
    }

    #[test]
    fn link_header_no_angle_brackets_skipped() {
        assert!(parse_link_header("rel=preload").is_empty());
        assert!(parse_link_header("").is_empty());
    }

    #[test]
    fn link_header_quoted_param_value_unquoted() {
        let hints = parse_link_header(r#"</f.woff2>; rel=preload; as="font""#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload { url: "/f.woff2".into(), as_kind: Some("font".into()) , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_header_param_comma_inside_quotes_not_a_separator() {
        // Гипотетический param со значением, содержащим запятую в кавычках —
        // не должен разбить элемент пополам.
        let hints = parse_link_header(r#"</a.css>; rel=preload; as=style; title="a, b""#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload { url: "/a.css".into(), as_kind: Some("style".into()) , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_header_case_insensitive_rel_and_param_names() {
        let hints = parse_link_header(r#"</x.css>; REL=Preload; AS=Style"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload { url: "/x.css".into(), as_kind: Some("style".into()) , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn link_preload_empty_as_attr_yields_none() {
        // `as=""` — empty after trim. None, а не Some("").
        let hints =
            scan_preload_hints(r#"<link rel="preload" href="x.bin" as="">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload {
                url: "x.bin".into(),
                as_kind: None, fetch_priority: None, nonce: None }]
        );
    }

    // ---- срез 4: `fetchpriority` на `<link>`/`<img>`/`<script>` ----

    #[test]
    fn link_fetchpriority_high_and_low() {
        let hints = scan_preload_hints(
            r#"<link rel="stylesheet" href="a.css" fetchpriority="high">
               <link rel="preload" href="b.woff2" as="font" fetchpriority="LOW">"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Stylesheet {
                    url: "a.css".into(),
                    media: None,
                    fetch_priority: Some("high".into()),
                    nonce: None,
                },
                PreloadHint::Preload {
                    url: "b.woff2".into(),
                    as_kind: Some("font".into()),
                    fetch_priority: Some("low".into()),
                    nonce: None,
                },
            ]
        );
    }

    #[test]
    fn link_fetchpriority_auto_and_invalid_yield_none() {
        let hints = scan_preload_hints(
            r#"<link rel="stylesheet" href="a.css" fetchpriority="auto">
               <link rel="stylesheet" href="b.css" fetchpriority="bogus">
               <link rel="stylesheet" href="c.css">"#,
        );
        for hint in &hints {
            let PreloadHint::Stylesheet { fetch_priority, .. } = hint else { panic!() };
            assert_eq!(*fetch_priority, None);
        }
    }

    #[test]
    fn link_fetchpriority_shared_across_multi_token_rel() {
        // `fetchpriority` — content-атрибут самого `<link>`, применяется к
        // обоим hint-ам multi-token `rel`.
        let hints = scan_preload_hints(
            r#"<link rel="preload stylesheet" href="hero.css" as="style" fetchpriority="high">"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preload {
                    url: "hero.css".into(),
                    as_kind: Some("style".into()),
                    fetch_priority: Some("high".into()),
                    nonce: None,
                },
                PreloadHint::Stylesheet {
                    url: "hero.css".into(),
                    media: None,
                    fetch_priority: Some("high".into()),
                    nonce: None,
                },
            ]
        );
    }

    #[test]
    fn img_fetchpriority_high() {
        let hints = scan_preload_hints(r#"<img src="hero.png" fetchpriority="high">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("hero.png".into()),
                srcset: None,
                sizes: None,
                fetch_priority: Some("high".into()),
                lazy: false,
            }]
        );
    }

    #[test]
    fn img_loading_lazy_flagged() {
        // LOAD-5: байтовый прогрев сканера пропускает `loading="lazy"`.
        let hints = scan_preload_hints(r#"<img src="cat.png" loading="lazy">"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("cat.png".into()),
                srcset: None,
                sizes: None,
                fetch_priority: None,
                lazy: true,
            }]
        );
        // Любое другое значение атрибута — eager, как отсутствие атрибута.
        let hints = scan_preload_hints(r#"<img src="cat.png" loading="eager">"#);
        assert!(matches!(hints[..], [PreloadHint::Image { lazy: false, .. }]));
    }

    #[test]
    fn script_fetchpriority_low() {
        let hints = scan_preload_hints(r#"<script src="ads.js" fetchpriority="low"></script>"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Script {
                url: "ads.js".into(),
                fetch_priority: Some("low".into()),
                nonce: None,
                integrity: None,
            }]
        );
    }

    #[test]
    fn link_header_never_sets_fetchpriority() {
        // RFC 8288 не определяет параметр `fetchpriority` — только
        // HTML-атрибут несёт author-override; заголовочные hint-ы (Early
        // Hints/обычный ответ) всегда падают на эвристику `for_kind`.
        let hints = parse_link_header(r#"<a.css>; rel=preload; as=style; fetchpriority=high"#);
        assert_eq!(
            hints,
            vec![PreloadHint::Preload {
                url: "a.css".into(),
                as_kind: Some("style".into()),
                fetch_priority: None,
                nonce: None,
            }]
        );
    }
}

#[cfg(test)]
mod streaming_tests {
    use super::*;

    /// Вспомогательная функция: скармливает HTML по одному байту через
    /// `PreloadScanner::feed_bytes`. Результат — все hint-ы в source-order.
    fn scan_byte_by_byte(input: &str) -> Vec<PreloadHint> {
        let mut scanner = PreloadScanner::new();
        let mut out = Vec::new();
        for byte in input.as_bytes() {
            out.extend(scanner.feed_bytes(std::slice::from_ref(byte)));
        }
        out.extend(scanner.end());
        out
    }

    /// Скармливает чанками фиксированного размера.
    fn scan_chunked(input: &str, chunk_size: usize) -> Vec<PreloadHint> {
        let mut scanner = PreloadScanner::new();
        let mut out = Vec::new();
        let bytes = input.as_bytes();
        let mut pos = 0;
        while pos < bytes.len() {
            let end = (pos + chunk_size).min(bytes.len());
            out.extend(scanner.feed_bytes(&bytes[pos..end]));
            pos = end;
        }
        out.extend(scanner.end());
        out
    }

    /// BUG-1491: `nonce` у `preload`/`modulepreload` доезжает до caller-а, а
    /// `<meta http-equiv=Content-Security-Policy>` — отдельным списком.
    #[test]
    fn preload_hints_carry_nonce_and_meta_csp_is_collected() {
        let (hints, meta) = scan_preload_hints_with_meta_csp(
            r#"<meta http-equiv="Content-Security-Policy" content="script-src 'none'">
               <link rel=preload as=script href=a.js nonce=n1><link rel=modulepreload href=m.js nonce=n2>"#,
        );
        assert_eq!(meta, vec!["script-src 'none'".to_owned()]);
        assert_eq!(
            hints,
            vec![
                PreloadHint::Preload {
                    url: "a.js".into(),
                    as_kind: Some("script".into()),
                    fetch_priority: None,
                    nonce: Some("n1".into()),
                },
                PreloadHint::ModulePreload { url: "m.js".into(), nonce: Some("n2".into()) },
            ]
        );
    }

    /// BUG-1185: `nonce`/`integrity` доезжают до caller-а — по ним CSP
    /// пропускает ранний прогрев под nonce- и хэш-политиками.
    #[test]
    fn script_and_stylesheet_carry_nonce_and_integrity() {
        let hints = scan_preload_hints(
            r#"<link rel=stylesheet href=a.css nonce=n1><script src=b.js nonce=n2 integrity="sha256-x"></script>"#,
        );
        assert_eq!(
            hints,
            vec![
                PreloadHint::Stylesheet {
                    url: "a.css".into(),
                    media: None,
                    fetch_priority: None,
                    nonce: Some("n1".into()),
                },
                PreloadHint::Script {
                    url: "b.js".into(),
                    fetch_priority: None,
                    nonce: Some("n2".into()),
                    integrity: Some("sha256-x".into()),
                },
            ]
        );
    }

    /// BUG-1185: сканер копит `<meta http-equiv=Content-Security-Policy>`
    /// через границы chunk-ов; прочие `http-equiv` и `<meta>` без `content`
    /// не в счёт.
    #[test]
    fn scanner_collects_meta_csp_across_chunks() {
        let html = r#"<meta http-equiv="refresh" content="5"><meta http-equiv="Content-Security-Policy" content="script-src 'none'"><meta http-equiv=content-security-policy><META HTTP-EQUIV="content-security-policy" CONTENT="style-src 'self'">"#;
        let mut scanner = PreloadScanner::new();
        assert!(scanner.meta_csp().is_empty());
        for b in html.as_bytes() {
            scanner.feed_bytes(std::slice::from_ref(b));
        }
        scanner.end();
        assert_eq!(scanner.meta_csp(), ["script-src 'none'", "style-src 'self'"]);
    }

    /// LOAD-3C: `<meta name=referrer>` доходит до раннего прогрева — тот же
    /// набор, что у DOM (`Document::meta_referrer`), включая границы chunk-ов.
    #[test]
    fn scanner_collects_meta_referrer_across_chunks() {
        let html = r#"<meta name="viewport" content="width=1"><meta name="Referrer" content="origin"><meta name=referrer><meta name="referrer" content="no-referrer">"#;
        let mut scanner = PreloadScanner::new();
        for b in html.as_bytes() {
            scanner.feed_bytes(std::slice::from_ref(b));
        }
        scanner.end();
        assert_eq!(scanner.meta_referrer(), ["origin", "no-referrer"]);
    }

    #[test]
    fn streaming_matches_batch_simple() {
        let html = r#"<link rel="stylesheet" href="theme.css"><img src="hero.png">"#;
        let batch = scan_preload_hints(html);
        let streaming = scan_byte_by_byte(html);
        assert_eq!(batch, streaming);
    }

    #[test]
    fn streaming_matches_batch_full_page() {
        let html = r#"<!DOCTYPE html>
<html><head>
  <link rel="preconnect" href="https://cdn.example/">
  <link rel="stylesheet" href="reset.css">
  <link rel="preload" href="font.woff2" as="font">
  <script src="lib.js"></script>
</head><body>
  <img src="hero.png">
  <picture>
    <source srcset="hi.webp" type="image/webp">
    <img src="hi.jpg">
  </picture>
</body></html>"#;
        let batch = scan_preload_hints(html);
        let streaming_1 = scan_byte_by_byte(html);
        let streaming_8 = scan_chunked(html, 8);
        let streaming_64 = scan_chunked(html, 64);
        assert_eq!(batch, streaming_1, "byte-by-byte != batch");
        assert_eq!(batch, streaming_8, "chunk-8 != batch");
        assert_eq!(batch, streaming_64, "chunk-64 != batch");
    }

    #[test]
    fn stylesheet_tag_split_across_chunks() {
        // Атрибут href разрезан на границе chunk-а — hint всё равно выдаётся корректно.
        let html = r#"<link rel="stylesheet" href="styles.css">"#;
        // Разрезаем посредине `href="sty|les.css"`.
        let split_at = html.find("sty").unwrap() + 3;
        let mut scanner = PreloadScanner::new();
        let mut hints: Vec<PreloadHint> = scanner.feed_bytes(&html.as_bytes()[..split_at]);
        hints.extend(scanner.feed_bytes(&html.as_bytes()[split_at..]));
        hints.extend(scanner.end());
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet { url: "styles.css".into(), media: None , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn hints_beyond_first_chunk_window() {
        // Stylesheet встречается ПОСЛЕ первых 8192 байт — это именно то,
        // что PH1-8 исправляет: batch-scan первого chunk-а его не видел.
        let padding = "<!-- ".to_string() + &"x".repeat(8200) + " -->";
        let html = format!(r#"{padding}<link rel="stylesheet" href="late.css">"#);
        let batch = scan_preload_hints(&html);
        let streaming = scan_chunked(&html, 8192);
        assert_eq!(batch, streaming);
        assert_eq!(
            streaming,
            vec![PreloadHint::Stylesheet { url: "late.css".into(), media: None , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn empty_stream_yields_no_hints() {
        let mut scanner = PreloadScanner::new();
        assert!(scanner.feed_bytes(b"").is_empty());
        assert!(scanner.end().is_empty());
    }

    #[test]
    fn cyrillic_url_preserved_in_streaming() {
        let html = r#"<link rel="stylesheet" href="/тема.css">"#;
        let hints = scan_byte_by_byte(html);
        assert_eq!(
            hints,
            vec![PreloadHint::Stylesheet { url: "/тема.css".into(), media: None , fetch_priority: None, nonce: None }]
        );
    }

    #[test]
    fn rawtext_in_streaming_does_not_leak_inner_tags() {
        // `<img>` внутри `<script>` не должен давать hint — токенайзер
        // трактует тело <script> как RAWTEXT.
        let html = r#"<script>var s = '<img src="fake.png">';</script><img src="real.png">"#;
        let hints = scan_chunked(html, 8);
        assert_eq!(
            hints,
            vec![PreloadHint::Image {
                url: Some("real.png".into()),
                srcset: None,
                sizes: None, fetch_priority: None, lazy: false }]
        );
    }

    #[test]
    fn source_order_preserved_across_chunks() {
        // Порядок hint-ов должен совпадать с source-order независимо от chunk-границ.
        let html = r#"<link rel="preconnect" href="https://cdn.example/">
<link rel="stylesheet" href="a.css">
<link rel="stylesheet" href="b.css">
<script src="main.js"></script>"#;
        let batch = scan_preload_hints(html);
        // Проверяем разные chunk-размеры.
        for chunk_size in [1usize, 4, 16, 64, 256] {
            let streaming = scan_chunked(html, chunk_size);
            assert_eq!(batch, streaming, "source-order mismatch at chunk_size={chunk_size}");
        }
    }
}
