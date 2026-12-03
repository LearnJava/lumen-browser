//! Mixed Content classification по W3C Mixed Content
//! <https://w3c.github.io/webappsec-mixed-content/>.
//!
//! Идея: secure (HTTPS) top-level context не должен ослабляться загрузкой
//! non-secure (HTTP) sub-resource-ов — это нивелирует TLS-гарантии.
//!
//! Spec выделяет две градации:
//! - **Blockable** — scripts, css, iframes, fonts, XHR/fetch, worker, etc.
//!   Загружать **запрещено** в secure-контексте.
//! - **Optionally blockable** — images, audio, video, prefetch. Spec
//!   допускает загрузку, но рекомендует апгрейд / блокировку UA-выбором.
//!   В Lumen политика по умолчанию: optionally-blockable также блокируем,
//!   но возвращаем отдельный уровень — это даёт shell-у точку решения
//!   (например, показать «mixed content» индикатор и не падать на всех
//!   старых сайтах с `<img src=http://...>` на HTTPS-странице).
//!
//! Решение по запросу: [`classify_subresource_request`] на вход берёт
//! origin top-level документа и URL подресурса + его destination
//! (по терминологии Fetch spec — что грузит request: `Script`, `Style`,
//! `Image`, ...).
//!
//! Этот модуль — **классификатор**, не enforcer. Enforcement (отказать
//! в fetch) — отдельный слой, который примет решение по политике
//! пользователя (strict-block / allow optionally / etc.).

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use crate::origin::Origin;
use lumen_core::url::Url;

/// Назначение подресурса по Fetch spec §3.2.7 «request destination» —
/// определяет, какой блокируемости подвергается mixed-content для этого
/// типа запроса.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestDestination {
    /// `<script>`, worker scripts, importScripts.
    Script,
    /// `<link rel=stylesheet>`, `@import`.
    Style,
    /// `<iframe>`, `<frame>`, `<object>`, `<embed>` document/subdocument.
    Document,
    /// `@font-face` URL.
    Font,
    /// `XMLHttpRequest`, `fetch()`, EventSource, beacon, WebSocket open.
    Connect,
    /// `<img>`, `<picture>`, favicon, SVG image.
    Image,
    /// `<audio>`, `<video>`, `<track>`.
    Media,
    /// `<link rel=prefetch / preload / prerender>`.
    Prefetch,
    /// Worker module / SharedWorker / ServiceWorker bootstrap.
    Worker,
    /// Manifest, report-to, audioworklet — всё, что spec явно перечисляет как
    /// blockable, но в Phase 0 мы их не отдельно классифицируем.
    Other,
}

impl RequestDestination {
    /// Destination of a `<link rel=preload as=…>` request (BUG-1116): HTML LS
    /// §4.6.7 «translate a preload destination» — the `as` keyword *is* the
    /// destination, not a generic «prefetch». `None` for an absent or
    /// unrecognized keyword: such a preload is in no state and obtains no
    /// resource at all (the JS shim's `_LUMEN_LINK_AS_DESTINATIONS` gate), so
    /// nobody may fetch it on its behalf either.
    ///
    /// A preload's bytes are later handed to the real consumer (`<script
    /// src>`, `<link rel=stylesheet>`, `<img>`, `@font-face`) without a second
    /// request, so the preload must pass the gates that consumer's own fetch
    /// would: a script fetched as optionally-blockable [`Self::Prefetch`] would
    /// reach `<script src>` on an HTTPS page although [`Self::Script`] is
    /// blockable. Valid keywords with no own variant here map to
    /// [`Self::Other`], which is blockable too.
    pub fn for_preload_as(as_kind: &str) -> Option<Self> {
        Some(match as_kind {
            "script" | "worker" | "sharedworker" | "serviceworker" | "audioworklet"
            | "paintworklet" => Self::Script,
            "style" => Self::Style,
            "image" => Self::Image,
            "font" => Self::Font,
            "audio" | "video" | "track" => Self::Media,
            "fetch" | "json" => Self::Connect,
            "document" | "iframe" | "frame" | "embed" | "object" => Self::Document,
            "manifest" | "report" | "webidentity" | "xslt" => Self::Other,
            _ => return None,
        })
    }

    /// The request's destination as the Fetch Standard §3.2.7 spells it —
    /// the value of `Sec-Fetch-Dest`. `""` for [`Self::Connect`]/
    /// [`Self::Other`] (Fetch's empty destination serialises as `empty` only
    /// in the header). [`Self::Prefetch`] has no destination of its own in
    /// Fetch either; it is spelled `prefetch` here so that a consumer can
    /// tell it from a stylesheet (PERF-15).
    pub fn as_fetch_dest(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Style => "style",
            Self::Document => "document",
            Self::Font => "font",
            Self::Image => "image",
            Self::Media => "video",
            Self::Prefetch => "prefetch",
            Self::Worker => "worker",
            Self::Connect | Self::Other => "",
        }
    }
}

/// Mixed-content уровень для запроса в secure-контексте.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixedContentLevel {
    /// Sub-resource — secure (HTTPS / data: / blob: / same-origin file:) или
    /// top-level — non-secure (нет проблемы mixed content). Запрос
    /// разрешён без ограничений.
    NotMixed,
    /// Optionally blockable mixed content — image / audio / video / prefetch.
    /// Spec разрешает, но Lumen рекомендует блокировку по умолчанию.
    OptionallyBlockable,
    /// Blockable mixed content — script / style / fetch / iframe / font / worker.
    /// **Запрос обязан быть отвергнут** в secure-контексте.
    Blockable,
}

impl MixedContentLevel {
    /// Должны ли мы блокировать запрос по строгому режиму. По умолчанию
    /// в Lumen — да для обеих категорий mixed content (см. модульный комментарий).
    pub fn is_strict_blocked(self) -> bool {
        matches!(self, Self::Blockable | Self::OptionallyBlockable)
    }

    /// Должны ли мы блокировать запрос по spec-default режиму
    /// (как делают современные браузеры в дефолтном режиме):
    /// блокируем blockable, пропускаем optionally-blockable.
    pub fn is_spec_default_blocked(self) -> bool {
        matches!(self, Self::Blockable)
    }
}

/// Является ли URL "a priori authenticated" (Mixed Content spec §3.1):
/// 1) potentially trustworthy origin, ИЛИ
/// 2) UA-внутренние схемы без origin (`data:`, `blob:`, `about:`, `file:`).
///    `data:` URL-ы наследуют trust от контекста, не создают mixed-content.
fn is_authenticated_url(url: &Url) -> bool {
    let scheme = url.scheme();
    if matches!(scheme, "data" | "blob" | "about" | "file" | "javascript") {
        return true;
    }
    match Origin::from_url(url) {
        Ok(o) => o.is_potentially_trustworthy(),
        Err(_) => true,
    }
}

/// Классификация подресурса для secure top-level контекста.
///
/// Если top-level **не** secure-context — возвращаем `NotMixed` всегда
/// (нет TLS-гарантии, которую можно «смешать»).
///
/// Если subresource — authenticated URL — тоже `NotMixed`.
///
/// Иначе — категория по `destination`.
pub fn classify_subresource_request(
    top_level: &Origin,
    subresource: &Url,
    destination: RequestDestination,
) -> MixedContentLevel {
    if !top_level.is_potentially_trustworthy() {
        return MixedContentLevel::NotMixed;
    }
    if is_authenticated_url(subresource) {
        return MixedContentLevel::NotMixed;
    }
    level_for_destination(destination)
}

fn level_for_destination(destination: RequestDestination) -> MixedContentLevel {
    match destination {
        RequestDestination::Image
        | RequestDestination::Media
        | RequestDestination::Prefetch => MixedContentLevel::OptionallyBlockable,
        RequestDestination::Script
        | RequestDestination::Style
        | RequestDestination::Document
        | RequestDestination::Font
        | RequestDestination::Connect
        | RequestDestination::Worker
        | RequestDestination::Other => MixedContentLevel::Blockable,
    }
}

/// Режим enforcement-а для mixed-content в `HttpClient`. Классификатор
/// `classify_subresource_request` сам по себе не блокирует — решение «что
/// делать с Optionally/Blockable» принимается на уровне политики, которую
/// caller (shell) задаёт через builder. `Disabled` нужен для совместимости
/// с существующими fetch-вызовами top-level navigation, у которых нет
/// собственного secure-context — там mixed-content неприменим по определению.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MixedContentMode {
    /// Не делать enforcement: classifier игнорируется. Поведение HttpClient
    /// идентично состоянию до подключения mixed-content policy.
    #[default]
    Disabled,
    /// Spec-default по W3C Mixed Content: блокируем `Blockable` (scripts /
    /// styles / iframes / fonts / fetch / worker), пропускаем
    /// `OptionallyBlockable` (images / media / prefetch). Такое же поведение
    /// у современных браузеров в дефолтном режиме.
    SpecDefault,
    /// Strict: блокируем обе категории, в т.ч. `OptionallyBlockable`. На
    /// старых сайтах с `<img src=http://...>` на HTTPS-странице картинки
    /// не загрузятся — это цена максимальной гарантии TLS.
    Strict,
}

/// Связка top-level origin + режим, передаваемая в `HttpClient` через
/// builder `with_mixed_content_policy`. Origin документа неизменен между
/// subresource-запросами (top-level navigation создаёт новый client с
/// новым policy), поэтому хранится by-value.
#[derive(Debug, Clone)]
pub struct MixedContentPolicy {
    top_level: Origin,
    mode: MixedContentMode,
}

impl MixedContentPolicy {
    pub fn new(top_level: Origin, mode: MixedContentMode) -> Self {
        Self { top_level, mode }
    }

    pub fn top_level(&self) -> &Origin {
        &self.top_level
    }

    pub fn mode(&self) -> MixedContentMode {
        self.mode
    }

    /// Возвращает `Some(level)`, если запрос подресурса должен быть
    /// заблокирован по текущему режиму; `None` — если разрешён (либо
    /// NotMixed, либо OptionallyBlockable в SpecDefault, либо mode=Disabled).
    pub fn evaluate(
        &self,
        subresource: &Url,
        destination: RequestDestination,
    ) -> Option<MixedContentLevel> {
        if matches!(self.mode, MixedContentMode::Disabled) {
            return None;
        }
        let level = classify_subresource_request(&self.top_level, subresource, destination);
        let block = match self.mode {
            MixedContentMode::Disabled => false,
            MixedContentMode::SpecDefault => level.is_spec_default_blocked(),
            MixedContentMode::Strict => level.is_strict_blocked(),
        };
        if block { Some(level) } else { None }
    }
}

/// Текстовая причина для `Event::RequestBlocked.reason` — стабильный формат
/// `mixed-content: <level>`, чтобы UI / network log могли отличить блок-причины
/// друг от друга (mixed-content vs ad-block vs CORS).
pub fn block_reason(level: MixedContentLevel) -> String {
    let suffix = match level {
        MixedContentLevel::Blockable => "blockable",
        MixedContentLevel::OptionallyBlockable => "optionally-blockable",
        MixedContentLevel::NotMixed => "not-mixed",
    };
    format!("mixed-content: {suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn secure_top() -> Origin {
        Origin::from_url(&url("https://example.com/")).unwrap()
    }

    fn insecure_top() -> Origin {
        Origin::from_url(&url("http://example.com/")).unwrap()
    }

    #[test]
    fn http_script_on_https_page_is_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_css_on_https_page_is_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/x.css"),
                RequestDestination::Style,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_iframe_on_https_page_is_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://embed.example.org/widget"),
                RequestDestination::Document,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_font_on_https_page_is_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/inter.woff2"),
                RequestDestination::Font,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_fetch_on_https_page_is_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://api.example.org/v1"),
                RequestDestination::Connect,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_image_on_https_page_is_optionally_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/pic.png"),
                RequestDestination::Image,
            ),
            MixedContentLevel::OptionallyBlockable
        );
    }

    #[test]
    fn http_video_on_https_page_is_optionally_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/clip.mp4"),
                RequestDestination::Media,
            ),
            MixedContentLevel::OptionallyBlockable
        );
    }

    #[test]
    fn preload_as_maps_to_consumer_destination() {
        // BUG-1116: a preloaded script must be gated as a script (blockable),
        // not as an optionally-blockable prefetch — its bytes feed the real
        // `<script src>` without a second request.
        let d = RequestDestination::for_preload_as;
        assert_eq!(d("script"), Some(RequestDestination::Script));
        assert_eq!(d("style"), Some(RequestDestination::Style));
        assert_eq!(d("image"), Some(RequestDestination::Image));
        assert_eq!(d("font"), Some(RequestDestination::Font));
        assert_eq!(d("fetch"), Some(RequestDestination::Connect));
        assert_eq!(d("video"), Some(RequestDestination::Media));
        assert_eq!(d("manifest"), Some(RequestDestination::Other));
        assert_eq!(d("bogus"), None);
        assert_eq!(d(""), None);
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn fetch_dest_round_trips_the_consumer_keywords() {
        // PERF-15: the site memory stores `as_fetch_dest` and replays with the
        // destination it maps back to — the four it replays must round-trip
        // through the `as` keyword of the same name.
        for dest in ["script", "style", "image", "font"] {
            let d = RequestDestination::for_preload_as(dest).unwrap();
            assert_eq!(d.as_fetch_dest(), dest);
        }
        assert_eq!(RequestDestination::Prefetch.as_fetch_dest(), "prefetch");
        assert_eq!(RequestDestination::Connect.as_fetch_dest(), "");
    }

    #[test]
    fn http_prefetch_on_https_page_is_optionally_blockable() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://cdn.example.org/next"),
                RequestDestination::Prefetch,
            ),
            MixedContentLevel::OptionallyBlockable
        );
    }

    #[test]
    fn https_script_on_https_page_is_not_mixed() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("https://cdn.example.org/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn wss_connect_on_https_page_is_not_mixed() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("wss://api.example.org/"),
                RequestDestination::Connect,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn ws_connect_on_https_page_is_blockable() {
        // Plain ws:// — non-authenticated, secure-context — blockable.
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("ws://api.example.org/"),
                RequestDestination::Connect,
            ),
            MixedContentLevel::Blockable
        );
    }

    #[test]
    fn http_script_to_loopback_on_https_page_is_not_mixed() {
        // localhost — potentially trustworthy, mixed-content не возникает.
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://localhost:3000/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn http_script_to_127_loopback_on_https_page_is_not_mixed() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("http://127.0.0.1:8080/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn data_url_on_https_page_is_not_mixed() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("data:image/png;base64,iVBORw0KGgo="),
                RequestDestination::Image,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn blob_url_on_https_page_is_not_mixed() {
        assert_eq!(
            classify_subresource_request(
                &secure_top(),
                &url("blob:https://example.com/uuid"),
                RequestDestination::Connect,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn http_anything_on_http_page_is_not_mixed() {
        // top-level не secure — концепции mixed content нет.
        assert_eq!(
            classify_subresource_request(
                &insecure_top(),
                &url("http://cdn.example.org/lib.js"),
                RequestDestination::Script,
            ),
            MixedContentLevel::NotMixed
        );
    }

    #[test]
    fn strict_blocks_optionally_blockable() {
        assert!(MixedContentLevel::OptionallyBlockable.is_strict_blocked());
        assert!(MixedContentLevel::Blockable.is_strict_blocked());
        assert!(!MixedContentLevel::NotMixed.is_strict_blocked());
    }

    #[test]
    fn spec_default_lets_optionally_blockable_through() {
        assert!(!MixedContentLevel::OptionallyBlockable.is_spec_default_blocked());
        assert!(MixedContentLevel::Blockable.is_spec_default_blocked());
        assert!(!MixedContentLevel::NotMixed.is_spec_default_blocked());
    }

    fn policy(mode: MixedContentMode) -> MixedContentPolicy {
        MixedContentPolicy::new(secure_top(), mode)
    }

    #[test]
    fn policy_disabled_never_blocks_anything() {
        let p = policy(MixedContentMode::Disabled);
        assert!(
            p.evaluate(&url("http://cdn.example.org/lib.js"), RequestDestination::Script)
                .is_none()
        );
        assert!(
            p.evaluate(&url("http://cdn.example.org/pic.png"), RequestDestination::Image)
                .is_none()
        );
    }

    #[test]
    fn policy_spec_default_blocks_blockable_only() {
        let p = policy(MixedContentMode::SpecDefault);
        assert_eq!(
            p.evaluate(&url("http://cdn.example.org/lib.js"), RequestDestination::Script),
            Some(MixedContentLevel::Blockable)
        );
        assert!(
            p.evaluate(&url("http://cdn.example.org/pic.png"), RequestDestination::Image)
                .is_none()
        );
    }

    #[test]
    fn policy_strict_blocks_both_categories() {
        let p = policy(MixedContentMode::Strict);
        assert_eq!(
            p.evaluate(&url("http://cdn.example.org/lib.js"), RequestDestination::Script),
            Some(MixedContentLevel::Blockable)
        );
        assert_eq!(
            p.evaluate(&url("http://cdn.example.org/pic.png"), RequestDestination::Image),
            Some(MixedContentLevel::OptionallyBlockable)
        );
    }

    #[test]
    fn policy_allows_https_subresource_in_any_mode() {
        for mode in [MixedContentMode::SpecDefault, MixedContentMode::Strict] {
            let p = policy(mode);
            assert!(
                p.evaluate(&url("https://cdn.example.org/lib.js"), RequestDestination::Script)
                    .is_none()
            );
        }
    }

    #[test]
    fn policy_with_insecure_top_level_never_blocks() {
        // top-level HTTP — концепции mixed-content нет, любая под-схема допустима
        // в любом режиме enforcement-а.
        let p = MixedContentPolicy::new(insecure_top(), MixedContentMode::Strict);
        assert!(
            p.evaluate(&url("http://cdn.example.org/lib.js"), RequestDestination::Script)
                .is_none()
        );
    }

    #[test]
    fn policy_allows_loopback_http_in_strict() {
        // Mixed Content §3.1: loopback — potentially trustworthy, не mixed.
        let p = policy(MixedContentMode::Strict);
        assert!(
            p.evaluate(&url("http://localhost/lib.js"), RequestDestination::Script)
                .is_none()
        );
    }

    #[test]
    fn block_reason_strings_are_stable() {
        assert_eq!(block_reason(MixedContentLevel::Blockable), "mixed-content: blockable");
        assert_eq!(
            block_reason(MixedContentLevel::OptionallyBlockable),
            "mixed-content: optionally-blockable"
        );
    }

    #[test]
    fn mixed_content_mode_default_is_disabled() {
        assert_eq!(MixedContentMode::default(), MixedContentMode::Disabled);
    }
}
