//! Where a document's bytes come from: the [`PageSource`] enum, its loading
//! methods, the [`RawPage`] they return, and the two helpers that turn an
//! automation- or JS-supplied URL string into a `PageSource`.
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3b); behaviour and
//! signatures are unchanged.

use crate::*;

/// Источник страницы. Запоминается в `Lumen`, чтобы reload (F5/Ctrl+R) мог
/// заново выполнить fetch/parse/layout/paint без аргументов командной строки.
#[derive(Debug, Clone)]
pub(crate) enum PageSource {
    /// Без аргументов — рисуем пустое окно. Reload no-op (грузить нечего).
    Empty,
    File(PathBuf),
    /// Сетевая страница. `body` — тело навигации (E2E-1): `None` у обычного
    /// перехода по ссылке/адресной строке, `Some` ровно у одной навигации —
    /// той, которую сейчас порождает отправка формы методом POST
    /// (`form_submit.rs`).
    ///
    /// Тело живёт **в источнике**, а не отдельным полем `Lumen`, потому что
    /// поток загрузки получает именно клон `PageSource`: разъехаться адресу и
    /// телу так просто негде. Обратная сторона — тело обязано быть
    /// одноразовым: `reload()` стирает его сразу после того, как передал
    /// источник загрузчику ([`PageSource::forget_nav_body`]), поэтому ни F5,
    /// ни back/forward, ни восстановление сессии не повторяют POST.
    Url {
        url: String,
        body: Option<Box<lumen_network::NavigationBody>>,
        /// UIR §4.1 steps 1-2: `true` when the document that initiated this
        /// navigation (link click, `window.open`, `location.*`, form
        /// submit) declared `upgrade-insecure-requests` — makes
        /// `load_bytes`/`load_bytes_streaming` send
        /// `Upgrade-Insecure-Requests: 1` on the request (GAP-CSPENF срез
        /// 54). `false` for every construction site with no CSP context to
        /// consult (address bar, history, automation, `iframe` navigation —
        /// not covered by this slice).
        upgrade_insecure_requests: bool,
        /// BUG-1156: final `Referer` of this navigation (initiator URL with the
        /// referrer policy already applied). `None` for user-initiated
        /// navigations (address bar, history, automation). Also seeds the new
        /// document's `document.referrer`.
        referrer: Option<String>,
    },
    /// `about:blank` — пустой документ без сетевого запроса (HTML spec §7.5).
    /// `url_str()` возвращает "about:blank" для адресной строки и истории.
    AboutBlank,
    /// Страница восстанавливается из bfcache: HTML уже есть в памяти,
    /// сетевой запрос не нужен. `base_url` — оригинальный URL страницы
    /// (для разрешения относительных ссылок внутри HTML).
    Snapshot { html: String, base_url: String },
    /// Внутренняя статическая страница (`about:newtab`): HTML генерируется
    /// в памяти, сетевой запрос не нужен. `url` — канонический about-URL,
    /// показывается в адресной строке и истории.
    Static { html: String, url: String },
}

/// If `url` is a `javascript:` URL (HTML LS §7.4.5), return the source code
/// after the scheme — the scheme match is ASCII case-insensitive (RFC 3986
/// §3.1). GAP-NAVCTX срез 1 (BUG-884): no percent-decoding of the code —
/// unlike a `data:` URL body, a `javascript:` URL's source rarely carries
/// `%XX` escapes in practice, and skipping it keeps this a plain substring
/// operation; revisit if a WPT id needs it.
pub(crate) fn javascript_url_code(url: &str) -> Option<&str> {
    const PREFIX: &str = "javascript:";
    let head = url.get(..PREFIX.len())?;
    head.eq_ignore_ascii_case(PREFIX).then(|| &url[PREFIX.len()..])
}

impl PageSource {
    /// Обычная GET-навигация на `url` — источник без тела запроса.
    ///
    /// Единственный способ собрать `PageSource::Url` вне отправки формы:
    /// оставляет `body` невыраженным в каждом из десятка call-site-ов, где
    /// тела заведомо нет (адресная строка, история, вкладки, автоматизация).
    pub(crate) fn url(url: impl Into<String>) -> Self {
        PageSource::Url { url: url.into(), body: None, upgrade_insecure_requests: false, referrer: None }
    }

    /// Set the `Upgrade-Insecure-Requests: 1` request flag (GAP-CSPENF срез
    /// 54) on an already-built `Url` source — no-op on every other variant,
    /// none of which makes a network request a server could react to. Call
    /// sites that know the initiating document's CSP gate
    /// (`csp_enforce::navigation_wants_uir_header`) chain this onto the
    /// `PageSource` they hand to `navigate_to`/`navigate_replace`.
    pub(crate) fn with_uir_header(mut self, flag: bool) -> Self {
        if let PageSource::Url { upgrade_insecure_requests, .. } = &mut self {
            *upgrade_insecure_requests = flag;
        }
        self
    }

    /// BUG-1156: attach the `Referer` (already policy-filtered) of a
    /// page-initiated navigation — no-op on every non-`Url` variant.
    pub(crate) fn with_referrer(mut self, value: Option<String>) -> Self {
        if let PageSource::Url { referrer, .. } = &mut self {
            *referrer = value;
        }
        self
    }

    /// Тело навигации, если этот источник — отправка формы методом POST.
    pub(crate) fn nav_body(&self) -> Option<&lumen_network::NavigationBody> {
        match self {
            PageSource::Url { body, .. } => body.as_deref(),
            _ => None,
        }
    }

    /// BUG-1780: `history.pushState`/`replaceState` переписывают URL текущей
    /// записи истории (HTML LS §7.4.3) — это и есть URL документа. reload
    /// (`location.reload()`, F5) перечитывает `self.source`, поэтому источник
    /// обязан следовать за same-document rewrite, иначе перезагрузка уходит на
    /// адрес, с которого документ когда-то стартовал (afisha `/auth/cb/`
    /// зацикливается: страница делает replaceState('/') + reload()).
    /// Обновляет только сетевой вариант; остальным same-document URL по
    /// построению не принадлежит.
    pub(crate) fn retarget_url(&mut self, url: &str) {
        if let PageSource::Url { url: u, .. } = self {
            *u = url.to_owned();
        }
    }

    /// Забыть тело навигации, оставив адрес.
    ///
    /// Вызывается ровно один раз — из `reload()`, сразу после того, как
    /// источник ушёл загрузчику. С этого момента запись истории, снимок
    /// сессии и любая последующая перезагрузка того же адреса — обычный GET:
    /// повторная отправка формы не происходит нигде и никогда (HTML LS не
    /// обязывает браузер её предлагать, а тихо ре-постить — худшее из
    /// поведений: платёж или регистрация ушли бы дважды).
    pub(crate) fn forget_nav_body(&mut self) {
        if let PageSource::Url { body, .. } = self {
            *body = None;
        }
    }

    /// The navigation was redirected to `final_url`: from now on the document
    /// lives there (PRISM-3). `reload()`, the address bar, the history entry
    /// written on navigate-away and the saved session all read this source,
    /// and each must name the page on screen — the start address is often a
    /// one-time link whose replay acts again (`/login?who=…` signs the tab in
    /// a second time, a form's `action` is requested as a bare GET). Under an
    /// account change that replay defeated the isolation itself: the reload
    /// meant to move the tab into a fresh account's virgin jar handed it the
    /// old login. Same move as the `pushState`/`replaceState` retarget
    /// (BUG-1780), for the server-driven case; the redirect consumed the POST
    /// body, so there is nothing left to replay (E2E-1).
    pub(crate) fn follow_redirect(&mut self, final_url: &str) {
        self.retarget_url(final_url);
        self.forget_nav_body();
    }

    pub(crate) fn from_arg(arg: Option<&str>) -> Self {
        match arg {
            Some(s) if s.starts_with("http://") || s.starts_with("https://") || is_data_url(s) => {
                PageSource::url(s)
            }
            Some("about:blank") => PageSource::AboutBlank,
            Some(s) if s == chrome_preview::URL => PageSource::Static {
                html: chrome_preview::HTML.to_owned(),
                url: chrome_preview::URL.to_owned(),
            },
            // BUG-651: a `file://` CLI arg must go through the same
            // scheme-stripping/drive-letter rule as `page_source_for_automation_url`
            // (`crate::resource_base::file_url_to_path`), or `PathBuf::from` sees the
            // whole `file://...` string and fails to open on Windows.
            Some(s) => match crate::resource_base::file_url_to_path(s) {
                Some(path) => PageSource::File(path),
                None => PageSource::File(PathBuf::from(s)),
            },
            None => PageSource::Empty,
        }
    }

    pub(crate) fn describe(&self) -> String {
        match self {
            PageSource::Empty => "(пустая вкладка)".to_owned(),
            PageSource::File(p) => p.display().to_string(),
            PageSource::Url { url, .. } => url.clone(),
            PageSource::AboutBlank => "about:blank".to_owned(),
            PageSource::Snapshot { base_url, .. } => format!("[bfcache] {base_url}"),
            PageSource::Static { url, .. } => url.clone(),
        }
    }

    /// Origin string (scheme+host+port) for localStorage partitioning.
    /// Returns `None` for file: and empty sources (no cross-origin storage needed).
    pub(crate) fn origin_str(&self) -> Option<String> {
        let url_s = match self {
            PageSource::Url { url, .. } => url.as_str(),
            PageSource::Snapshot { base_url, .. } => base_url.as_str(),
                _ => return None,
        };
        lumen_core::url::Url::parse(url_s).ok().map(|u| {
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{}://{}{}", u.scheme(), u.host(), port)
        })
    }

    /// URL-строка страницы для bfcache-ключа. `None` если нет URL (пустая вкладка, файл).
    pub(crate) fn url_str(&self) -> Option<&str> {
        match self {
            PageSource::Url { url, .. } => Some(url.as_str()),
            PageSource::Snapshot { base_url, .. } => Some(base_url.as_str()),
            PageSource::AboutBlank => Some("about:blank"),
            PageSource::Static { url, .. } => Some(url.as_str()),
            _ => None,
        }
    }

    /// Base URL/path used to resolve this page's subresources (images, CSS).
    /// `None` for sources without a base (`Empty`/`AboutBlank`/`Static`).
    pub(crate) fn resource_base(&self) -> Option<ResourceBase> {
        match self {
            PageSource::File(p) => Some(ResourceBase::file_base(p.clone())),
            PageSource::Url { url, .. } => Some(ResourceBase::url_base(url.clone())),
            PageSource::Snapshot { base_url, .. } => Some(ResourceBase::url_base(base_url.clone())),
            PageSource::Empty | PageSource::AboutBlank | PageSource::Static { .. } => None,
        }
    }

    /// Resolve a relative or absolute `href` against this page's base URL/path.
    /// Returns the resolved string (absolute URL or absolute file path string).
    /// Falls back to the raw `href` when the base is `Empty` or resolution fails.
    pub(crate) fn resolve_href(&self, href: &str) -> String {
        match self.resource_base() {
            Some(base) => base.resolve_str(href),
            None => href.to_owned(),
        }
    }

    /// Прочитать байты страницы с диска или из сети, плюс вернуть базу для
    /// относительных URL и подсказку о content-type. Используется и обычным
    /// `load`, и dump-режимами. `partition` — партиция вкладки-владельца
    /// (PRISM-1): в аккаунте HTTP-кэш документного запроса ключуется и им.
    pub(crate) fn load_bytes(
        &self,
        sink: Arc<dyn EventSink>,
        cookie_jar: Option<Arc<lumen_storage::CookieJar>>,
        tab: lumen_core::event::TabId,
        partition: crate::tabs::containers::TabPartition,
    ) -> Result<RawPage, Box<dyn Error>> {
        match self {
            PageSource::Empty => Err("источник пуст — нечего загружать".into()),
            PageSource::AboutBlank => Ok(RawPage {
                bytes: b"<!DOCTYPE html><html><head></head><body></body></html>".to_vec(),
                base: ResourceBase::url_base("about:blank".to_owned()),
                content_type: Some("text/html".to_owned()),
                cross_origin_isolated: false,
                cache_control_no_store: false,
                csp_header: Vec::new(),
                referrer_policy_header: None,
                permissions_policy_header: None,
                document_referrer: None,
                report_to_endpoints: HashMap::new(),
                sync_xhr_document_policy: None,
                sync_xhr_permissions_policy: None,
                status: 0,
                redirected: false,
                cert_info: None,
                gate: None,
            }),
            PageSource::File(path) => {
                let bytes = std::fs::read(path)?;
                Ok(RawPage {
                    bytes,
                    base: ResourceBase::file_base(path.clone()),
                    content_type: None,
                    cross_origin_isolated: false,
                    cache_control_no_store: false,
                    csp_header: Vec::new(),
                    referrer_policy_header: None,
                permissions_policy_header: None,
                document_referrer: None,
                    report_to_endpoints: HashMap::new(),
                    sync_xhr_document_policy: None,
                    sync_xhr_permissions_policy: None,
                    status: 0,
                    redirected: false,
                    cert_info: None,
                gate: None,
                })
            }
            PageSource::Url { url, body, upgrade_insecure_requests, referrer } => {
                use lumen_core::url::Url;
                use lumen_network::HttpClient;

                let lumen_url = Url::parse(url)?;
                let mut builder = HttpClient::new()
                    .with_sink(Arc::clone(&sink))
                    .with_content_decoders(lumen_network::default_content_decoders());
                let warm_jar = cookie_jar.clone();
                if let Some(jar) = cookie_jar {
                    builder = builder.with_cookie_jar(
                        Arc::new(lumen_storage::CookieJarProvider::new(jar)),
                        initiator_site(referrer.as_deref()),
                    );
                    // BUG-1628: партиция навигации — сайт ЦЕЛЕВОГО документа
                    // (он и станет сайтом верхнего уровня), а не инициатора.
                    // Запрошенный URL — приближение финального: при
                    // кросс-сайтовом редиректе промежуточные Set-Cookie лягут
                    // в раздел сайта запроса.
                    builder = builder.with_cookie_partition(Some(
                        crate::config::connection_site(&lumen_url),
                    ));
                }
                let mut client = crate::config::global()
                    .apply_http_in_partition(builder, partition)
                    // COMPAT-PANEL-TAB-SHIELDS: навигация несёт вкладку —
                    // разовый режим «без защит» виден уже документному запросу.
                    .with_tab(tab)
                    .with_connection_site(&crate::config::connection_site(&lumen_url))
                    .with_navigation_referrer(referrer.clone());
                // COMPAT-PACK-IDENTITY: запись `identity` хоста документа —
                // тот же профиль, что получит её JS-рантайм (ADR-034 §1).
                if let Some(profile) = crate::lumen::compat::compat_identity_for_url(url) {
                    client = client.with_identity(profile.identity());
                }
                // PERF-1: HTTP request for the main document (nested inside the
                // `fetch-document` span); its `size` arg is the response body.
                let mut fetch_span = lumen_core::trace::span(format!("GET {url}"), "net");
                let lumen_network::PageResponse { body: bytes, headers: resp_headers, final_url, status, early_hint_links, cert_info } =
                    client.fetch_page(&lumen_url, body.as_deref(), *upgrade_insecure_requests)?;
                // BUG-640: redirect signal — the only one obtainable without
                // a `lumen-network` change (`fetch_with_redirect`'s hop
                // countdown is never surfaced as a count).
                let redirected = final_url != lumen_url;
                fetch_span.set_bytes(bytes.len());
                eprintln!("Получено {} байт", bytes.len());
                emit_early_hints(&early_hint_links, &final_url, &sink);
                emit_response_link_headers(&resp_headers, &final_url, &sink, warm_jar);
                let coop = resp_headers.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("cross-origin-opener-policy"))
                    .map(|(_, v)| v.as_str());
                let coep = resp_headers.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("cross-origin-embedder-policy"))
                    .map(|(_, v)| v.as_str());
                let cross_origin_isolated = lumen_network::CrossOriginIsolationState::from_headers(coop, coep).is_cross_origin_isolated();
                let gate = crate::gate_detect::inspect(
                    status, &resp_headers, &bytes, &final_url.to_string(), response_content_type(&resp_headers).as_deref(),
                );
                Ok(RawPage {
                    bytes,
                    // BUG-757: база документа — адрес, с которого пришёл
                    // финальный ответ, а не аргумент навигации. После
                    // серверного редиректа они разные, и от базы зависят
                    // `location.*`/`document.baseURI`, разрешение
                    // относительных подресурсов и origin хранилищ.
                    // COMPAT-PANEL-TAB-SHIELDS: base несёт вкладку-владельца —
                    // все подресурсы документа уйдут с её tab_id.
                    base: ResourceBase::url_base(final_url.to_string()).with_tab(tab),
                    content_type: response_content_type(&resp_headers),
                    cross_origin_isolated,
                    cache_control_no_store: cache_control_no_store(&resp_headers),
                    csp_header: content_security_policy_header(&resp_headers),
                    referrer_policy_header: referrer_policy_header(&resp_headers),
                    permissions_policy_header: joined_header(&resp_headers, "permissions-policy"),
                    document_referrer: referrer.clone(),
                    report_to_endpoints: report_to_endpoints(&resp_headers),
                    sync_xhr_document_policy: document_policy_sync_xhr_disposition(&resp_headers),
                    sync_xhr_permissions_policy: permissions_policy_sync_xhr_disposition(&resp_headers),
                    status,
                    redirected,
                    cert_info,
                    gate,
                })
            }
            PageSource::Snapshot { html, base_url } => {
                // bfcache restoration: HTML already in memory, no network request.
                Ok(RawPage {
                    bytes: html.as_bytes().to_vec(),
                    base: ResourceBase::url_base(base_url.clone()),
                    content_type: Some("text/html".to_owned()),
                    cross_origin_isolated: false,
                    cache_control_no_store: false,
                    csp_header: Vec::new(),
                    referrer_policy_header: None,
                permissions_policy_header: None,
                document_referrer: None,
                    report_to_endpoints: HashMap::new(),
                    sync_xhr_document_policy: None,
                    sync_xhr_permissions_policy: None,
                    status: 0,
                    redirected: false,
                    cert_info: None,
                gate: None,
                })
            }
            PageSource::Static { html, url } => {
                // Internal about: page: HTML generated in memory, no network request.
                Ok(RawPage {
                    bytes: html.as_bytes().to_vec(),
                    base: ResourceBase::url_base(url.clone()),
                    content_type: Some("text/html".to_owned()),
                    cross_origin_isolated: false,
                    cache_control_no_store: false,
                    csp_header: Vec::new(),
                    referrer_policy_header: None,
                permissions_policy_header: None,
                document_referrer: None,
                    report_to_endpoints: HashMap::new(),
                    sync_xhr_document_policy: None,
                    sync_xhr_permissions_policy: None,
                    status: 0,
                    redirected: false,
                    cert_info: None,
                gate: None,
                })
            }
        }
    }

    /// Как `load_bytes`, но для сетевых (URL) источников тело финального
    /// 2xx-ответа стримится: каждая декодированная порция передаётся в
    /// `on_chunk` ещё до полного скачивания (PH1-2a). Для несетевых источников
    /// (File/Snapshot/Static) делегирует в `load_bytes` без вызовов `on_chunk`
    /// — caller сам нарежет уже-загруженное тело. Возвращаемый `RawPage.bytes`
    /// — полное декодированное тело (как у `load_bytes`).
    ///
    /// Второй аргумент `on_chunk` — URL, с которого течёт тело: после
    /// редиректа он отличается от запрошенного, и относительные ссылки в
    /// потоке (preload-хинты) обязаны резолвиться именно от него (BUG-757).
    /// Третий — заголовки того же ответа: ранний прогрев подресурсов обязан
    /// уважать их `Content-Security-Policy` ещё до `RawPage::csp_header`
    /// (BUG-1185).
    pub(crate) fn load_bytes_streaming(
        &self,
        sink: Arc<dyn EventSink>,
        cookie_jar: Option<Arc<lumen_storage::CookieJar>>,
        tab: lumen_core::event::TabId,
        partition: crate::tabs::containers::TabPartition,
        on_chunk: lumen_network::PageChunkSink<'_>,
    ) -> Result<RawPage, Box<dyn Error>> {
        let PageSource::Url { url, body, upgrade_insecure_requests, referrer } = self else {
            return self.load_bytes(sink, cookie_jar, tab, partition);
        };
        use lumen_core::url::Url;
        use lumen_network::HttpClient;

        let lumen_url = Url::parse(url)?;
        let mut builder = HttpClient::new()
            .with_sink(Arc::clone(&sink))
            .with_content_decoders(lumen_network::default_content_decoders());
        let warm_jar = cookie_jar.clone();
        if let Some(jar) = cookie_jar {
            builder = builder.with_cookie_jar(
                Arc::new(lumen_storage::CookieJarProvider::new(jar)),
                initiator_site(referrer.as_deref()),
            );
            // BUG-1628: см. `load_bytes` — партиция навигации это сайт
            // целевого документа.
            builder = builder.with_cookie_partition(Some(
                crate::config::connection_site(&lumen_url),
            ));
        }
        let mut client = crate::config::global()
            .apply_http_in_partition(builder, partition)
            .with_tab(tab)
            .with_connection_site(&crate::config::connection_site(&lumen_url))
            .with_navigation_referrer(referrer.clone());
        // COMPAT-PACK-IDENTITY: см. `load_bytes`.
        if let Some(profile) = crate::lumen::compat::compat_identity_for_url(url) {
            client = client.with_identity(profile.identity());
        }
        let lumen_network::PageResponse { body: bytes, headers: resp_headers, final_url, status, early_hint_links, cert_info } =
            client.fetch_page_streaming(&lumen_url, on_chunk, body.as_deref(), *upgrade_insecure_requests)?;
        // BUG-640: see `load_bytes` for why this can't be an exact hop count.
        let redirected = final_url != lumen_url;
        eprintln!("Получено {} байт (streaming)", bytes.len());
        emit_early_hints(&early_hint_links, &final_url, &sink);
        emit_response_link_headers(&resp_headers, &final_url, &sink, warm_jar);
        let coop = resp_headers.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cross-origin-opener-policy"))
            .map(|(_, v)| v.as_str());
        let coep = resp_headers.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cross-origin-embedder-policy"))
            .map(|(_, v)| v.as_str());
        let cross_origin_isolated = lumen_network::CrossOriginIsolationState::from_headers(coop, coep)
            .is_cross_origin_isolated();
        let gate = crate::gate_detect::inspect(
            status, &resp_headers, &bytes, &final_url.to_string(), response_content_type(&resp_headers).as_deref(),
        );
        Ok(RawPage {
            // BUG-757: см. `load_bytes` — база из финального URL ответа. Тот же
            // адрес приходит и в `on_chunk` (вторым аргументом), поэтому
            // preload-хинты из потока резолвятся от той же базы, что документ.
            base: ResourceBase::url_base(final_url.to_string()).with_tab(tab),
            bytes,
            content_type: response_content_type(&resp_headers),
            cross_origin_isolated,
            cache_control_no_store: cache_control_no_store(&resp_headers),
            csp_header: content_security_policy_header(&resp_headers),
            referrer_policy_header: referrer_policy_header(&resp_headers),
                    permissions_policy_header: joined_header(&resp_headers, "permissions-policy"),
                    document_referrer: referrer.clone(),
            report_to_endpoints: report_to_endpoints(&resp_headers),
            sync_xhr_document_policy: document_policy_sync_xhr_disposition(&resp_headers),
            sync_xhr_permissions_policy: permissions_policy_sync_xhr_disposition(&resp_headers),
            status,
            redirected,
            cert_info,
            gate,
        })
    }

    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    pub(crate) fn load(
        &self,
        sink: Arc<dyn EventSink>,
        viewport: Size,
        ls_store: Option<Arc<std::sync::Mutex<lumen_core::WebStorage>>>,
        ss_store: Option<Arc<std::sync::Mutex<lumen_core::WebStorage>>>,
        idb_backend: Option<Arc<dyn lumen_core::ext::IdbBackend>>,
        sw_backend: Option<Arc<dyn lumen_core::ext::SwBackend>>,
        hp: &dyn HyphenationProvider,
        cookie_banner_mode: lumen_core::CookieBannerMode,
    ) -> Result<(LoadedPage, Option<LayoutSource>, Option<Arc<dyn PersistentJs>>), Box<dyn Error>> {
        if matches!(self, PageSource::Empty | PageSource::AboutBlank) {
            return Ok((LoadedPage::empty(), None, None));
        }
        let raw = self.load_bytes(sink.clone(), None, lumen_core::event::TabId(0), Default::default())?;
        // This fallback path (headless/tests — no GpuSession window) has no
        // access to the App's session-scoped stores, same as `cache_backend`
        // below (also always `None` here); the live-tab path is
        // `app/user_event.rs` where both are threaded from `self`.
        let push_backend: Option<Arc<dyn lumen_core::ext::PushBackend>> = None;
        let (page, layout_source, js_ctx) =
            render_bytes(&raw.bytes, raw.content_type.as_deref(), &raw.base, sink, viewport, &mut std::collections::HashSet::new(), ls_store, ss_store, idb_backend, sw_backend, hp, cookie_banner_mode, deterministic::DetConfig::default(), false, None, raw.cross_origin_isolated, None, None, push_backend, lumen_core::ColorSpace::Srgb, raw.cache_control_no_store, raw.status, raw.redirected, &raw.csp_header, &raw.report_to_endpoints, raw.sync_xhr_document_policy, raw.sync_xhr_permissions_policy, raw.referrer_policy_header.as_deref(), raw.document_referrer.as_deref(), None, crate::compat_inject::CompatInject::none())?;
        Ok((page, Some(layout_source), js_ctx))
    }
}

/// Сырые байты страницы + контекст, необходимый для последующего парсинга и
/// разрешения относительных ссылок. Возвращается `PageSource::load_bytes`.
pub(crate) struct RawPage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) base: ResourceBase,
    pub(crate) content_type: Option<String>,
    /// True when the server sent `Cross-Origin-Opener-Policy: same-origin` +
    /// `Cross-Origin-Embedder-Policy: require-corp` on this document, enabling
    /// `window.crossOriginIsolated` and unlocking SharedArrayBuffer / high-res timers.
    pub(crate) cross_origin_isolated: bool,
    /// True when the response carried `Cache-Control: no-store`. Disqualifies
    /// the page from a full bfcache freeze (HTML LS §8.6) — the shell falls
    /// back to the existing HTML-snapshot bfcache path on navigate-away.
    pub(crate) cache_control_no_store: bool,
    /// Raw `Content-Security-Policy` header(s) of the response, one entry per
    /// occurrence (GAP-CSPENF срез 5, срез 41 split the single joined
    /// `String` into independent entries — see `content_security_policy_header`).
    /// Stamped onto the parsed [`Document`] so that every enforcement point —
    /// which only ever gets a `&Document` — sees the header(s) alongside the
    /// document's `<meta>` policies. Empty for every non-network source
    /// (file / snapshot / `about:` page).
    pub(crate) csp_header: Vec<String>,
    /// Raw `Referrer-Policy` response header text (GAP-REFERRER срез 3),
    /// stamped onto the parsed [`Document`] next to `csp_header` for the same
    /// reason — `None` for every non-network source, same as `csp_header`.
    pub(crate) referrer_policy_header: Option<String>,
    /// Raw `Permissions-Policy` response header text (UX-PARTITION-10); only
    /// recorded into the profile store, not enforced from here. `None` off-network.
    pub(crate) permissions_policy_header: Option<String>,
    /// BUG-1156: the `Referer` this navigation sent — becomes `document.referrer`.
    pub(crate) document_referrer: Option<String>,
    /// `{group name -> endpoint URLs}` resolved from the response's
    /// `Report-To` header(s) (GAP-CSPENF срез 59, see `report_to_endpoints`).
    /// Stamped onto the parsed [`Document`] next to `csp_header` — a CSP
    /// policy's `report-to <group>` directive resolves against this map.
    /// Empty for every non-network source, same as `csp_header`.
    pub(crate) report_to_endpoints: HashMap<String, Vec<String>>,
    /// `sync-xhr` disposition from the response's `Document-Policy`(`-Report-Only`)
    /// headers (GAP-POLICYREPORT, BUG-953). `None` for every non-network source,
    /// same as `csp_header`.
    pub(crate) sync_xhr_document_policy: Option<lumen_core::ext::PolicyDisposition>,
    /// Same, from `Permissions-Policy`(`-Report-Only`) (GAP-POLICYREPORT, BUG-953).
    pub(crate) sync_xhr_permissions_policy: Option<lumen_core::ext::PolicyDisposition>,
    /// HTTP status of the response, or `0` for a non-network source
    /// (`File`/`Snapshot`/`Static`/`AboutBlank`) or a fresh HTTP-cache hit.
    /// Threaded from `lumen_network::PageResponse::status` for
    /// `PerformanceNavigationTiming.responseStatus` (BUG-640).
    pub(crate) status: u16,
    /// Whether the final URL differs from the originally-requested one — see
    /// `nav_timing`'s doc comment for why this can't be an exact hop count.
    pub(crate) redirected: bool,
    /// Real TLS certificate info for the response (ph3-tls-hardening,
    /// live-wiring slice) — threaded from `lumen_network::PageResponse::cert_info`
    /// into `LoadedPage::cert_info` by the `LoadDone`/`RenderDone` handler.
    /// `None` for every non-network source, same as `csp_header`.
    pub(crate) cert_info: Option<lumen_network::CertInfo>,
    /// COMPAT-GATE-DETECT: антибот-стена или баннер «браузер не поддерживается»,
    /// опознанные в ответе. `None` — обычная страница и любой не сетевой источник.
    pub(crate) gate: Option<crate::gate_detect::Verdict>,
}

impl RawPage {
    /// Where a redirect chain brought the navigation (PRISM-3): the address
    /// the document on screen lives at. `None` for a direct response and for
    /// every non-network source — those are the address that was asked for.
    pub(crate) fn redirect_target(&self) -> Option<String> {
        self.redirected
            .then(|| self.base.url())
            .flatten()
            .map(|u| u.to_string())
    }
}

/// Сайт инициатора навигации (BUG-1616): registrable domain из `Referer`, уже
/// прошедшего referrer policy. Он идёт в `HttpClient::with_cookie_jar` как
/// site-for-cookies: по нему `SameSite=Strict` не уходит с межсайтового клика,
/// а `Lax` уходит (top-level GET). `None` — адресная строка, история,
/// автоматизация, `Referrer-Policy: no-referrer`: инициатора нет, cookie едут
/// все.
fn initiator_site(referrer: Option<&str>) -> Option<String> {
    let url = lumen_core::url::Url::parse(referrer?).ok()?;
    if url.host().is_empty() {
        return None;
    }
    Some(crate::config::connection_site(&url))
}

/// Parse every `Link:` header value collected from `103 Early Hints`
/// informational responses (GAP-EARLYHINTS срез 3, RFC 8297) and dispatch the
/// resulting preload/preconnect hints the same way the HTML preload-scanner
/// dispatches author hints found in markup ([`crate::page_pipeline::dispatch_preload_hints`]).
///
/// Runs once `fetch_page`/`fetch_page_streaming` has already returned — RFC
/// 8297's whole point is to start these fetches **before** the final
/// response arrives, but `lumen-network`'s client is synchronous end-to-end
/// (see the срез 3 note in `docs/tasks/ph3-early-hints.md`), so this is the
/// earliest point available today: still strictly before the HTML
/// preload-scanner would see the same `<link>` in markup, since the body
/// hasn't been parsed yet.
///
/// Uses a fresh, call-local `seen` set rather than the `preload_seen` set
/// `parse_and_layout` accumulates across the HTML scan — `load_bytes`/
/// `load_bytes_streaming` run before that set exists, and threading it
/// through every call site (dump modes, omnibox, streaming navigation) for a
/// dedup-only benefit is not worth the churn: the event itself is a stderr
/// log line (`Event::SubresourceHintFound`'s doc comment), and the connection
/// warm-up below (LOAD-8) collapses a duplicate against the later HTML scan
/// into "this origin is already connected" inside the pool, so a duplicate
/// costs nothing but a log line.
fn emit_early_hints(early_hint_links: &[String], final_url: &lumen_core::url::Url, sink: &Arc<dyn EventSink>) {
    let hints: Vec<lumen_html_parser::PreloadHint> = early_hint_links
        .iter()
        .flat_map(|v| lumen_html_parser::parse_link_header(v))
        .collect();
    if hints.is_empty() {
        return;
    }
    let base = ResourceBase::url_base(final_url.to_string());
    crate::page_pipeline::dispatch_preload_hints(&hints, &base, sink, &mut std::collections::HashSet::new());
    // LOAD-8: `rel=preconnect` is the hint 103 Early Hints exists for; unlike
    // the byte cache there is no cookie-bearing content to poison.
    crate::page_pipeline::warm_preconnect_hints(&hints, &base, sink);
}

/// Every `Link:` header value of the final document response (BUG-906).
pub(crate) fn response_link_headers(resp_headers: &[(String, String)]) -> Vec<String> {
    resp_headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("link"))
        .map(|(_, v)| v.clone())
        .collect()
}

/// HTML LS §4.6.6 «Link headers»: the final response's `Link:` header is
/// processed like the equivalent `<link>` elements. Document-response entry
/// point of [`emit_link_hints`]; gated by the response's own CSP header
/// (BUG-1491) because the `<meta>` policies are not known yet at this stage.
fn emit_response_link_headers(
    resp_headers: &[(String, String)],
    final_url: &lumen_core::url::Url,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<Arc<lumen_storage::CookieJar>>,
) {
    let csp: Vec<_> = content_security_policy_header(resp_headers)
        .iter()
        .map(|p| lumen_network::csp::parse_csp_header(p))
        .collect();
    // BUG-1628: preload-хинты финального ответа идут в партиции ЭТОГО
    // документа — он и есть верхний уровень своей страницы.
    let cookies = cookie_jar.map(|jar| DocCookieJar::for_url(jar, final_url));
    emit_link_hints(&response_link_headers(resp_headers), final_url, sink, cookies, &csp);
}

/// Starts what the `Link:` header values of a response at `base_url` ask for
/// (BUG-906): preload/modulepreload/prefetch hints fetch into `PREFETCH_CACHE`
/// (an element has the JS shim for that, a header has no element), the rest are
/// logged like early hints. Runs with the document's cookie jar, unlike
/// [`emit_early_hints`]. Shared by the document response and by the stylesheet/
/// script subresource responses.
pub(crate) fn emit_link_hints(
    links: &[String],
    base_url: &lumen_core::url::Url,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    csp: &[lumen_network::csp::CspPolicy],
) {
    let hints: Vec<lumen_html_parser::PreloadHint> = links
        .iter()
        .flat_map(|v| lumen_html_parser::parse_link_header(v))
        .collect();
    if hints.is_empty() {
        return;
    }
    let base = ResourceBase::url_base(base_url.to_string());
    crate::page_pipeline::dispatch_preload_hints(&hints, &base, sink, &mut std::collections::HashSet::new());
    crate::page_pipeline::warm_preload_cache(&hints, &base, sink, cookie_jar, csp);
}

/// Whether `resp_headers` carry `Cache-Control: no-store`, per RFC 9111 §5.2.
///
/// Extracted as a free function (rather than inline in `load_bytes`) so it is
/// unit-testable without a network round-trip.
pub(crate) fn cache_control_no_store(resp_headers: &[(String, String)]) -> bool {
    resp_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
        .is_some_and(|(_, v)| lumen_storage::http_cache::CacheControl::parse(v).no_store)
}

/// The response's own `Content-Type` header (GAP-XMLDOC срез 32, BUG-786/
/// BUG-685): both network `RawPage` constructors used to hardcode
/// `Some("text/html")` regardless of what the server actually sent, which made
/// `is_xml_flavoured_document`'s Content-Type branch dead code for every
/// network load — an `.xhtml`/`.svg`-flavoured response was only ever
/// recognised by its URL's extension, never by this header, even though the
/// header was already sitting in `resp_headers` for COOP/COEP to read two
/// lines below each call site. `None` (missing header) falls through to the
/// same URL-extension heuristic `is_xml_flavoured_document` already has.
pub(crate) fn response_content_type(resp_headers: &[(String, String)]) -> Option<String> {
    resp_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
}

/// The response's `Content-Security-Policy` header text, one entry per
/// occurrence of the header (GAP-CSPENF срез 41; srez 5 introduced this
/// function, returning a single joined `String`).
///
/// `Content-Security-Policy-Report-Only` is deliberately **not** matched: this
/// slice enforces, and a report-only policy must never block anything — the
/// exact-name comparison keeps it out (a `starts_with` would swallow it).
///
/// A response may repeat the header, and each occurrence is an independent
/// policy per CSP3 §3.4 — `document_csp_policy` needs each one as its own
/// element, not joined with `"; "`: joining first (as this function did
/// through срез 40) turns a directive repeated across two header instances
/// into a single `HashMap` entry, so a later, laxer occurrence of e.g.
/// `script-src` silently overrides an earlier, stricter one instead of both
/// being enforced independently.
///
/// Extracted as a free function so it is unit-testable without a network
/// round-trip, like its two neighbours above.
pub(crate) fn content_security_policy_header(resp_headers: &[(String, String)]) -> Vec<String> {
    resp_headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The response's `Referrer-Policy` header text (GAP-REFERRER срез 3), or
/// `None` if the server sent none. Unlike `content_security_policy_header`
/// (each occurrence its own independent policy per CSP3 §3.4), a repeated
/// `Referrer-Policy` header is one comma-separated list per RFC 9110 §5.3 —
/// joining every occurrence with `,` and letting
/// `ReferrerPolicy::parse_list`'s existing last-valid-token rule resolve it
/// reproduces that combination without a second parsing path.
pub(crate) fn referrer_policy_header(resp_headers: &[(String, String)]) -> Option<String> {
    let values: Vec<&str> = resp_headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("referrer-policy"))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .collect();
    if values.is_empty() { None } else { Some(values.join(",")) }
}

/// Parse one `Report-To` response header instance (Reporting API v0,
/// <https://www.w3.org/TR/reporting-1/>) into `(group name, endpoint URLs)`.
///
/// `group` defaults to `"default"` when absent, per spec. `endpoints` must be
/// a non-empty array of objects each carrying a string `url`; anything else
/// (malformed JSON, missing/empty `endpoints`, an endpoint with no `url`) is
/// treated the same permissive way CSP treats an unrecognised directive
/// (CSP3 §2.3) — this instance defines nothing, silently skipped by the
/// caller rather than surfaced as an error. `max_age`/`priority`/`weight` and
/// any other fields are accepted but ignored: this slice only needs "does
/// this group have at least one URL to POST to", not staleness or ordering.
fn parse_report_to_header(header: &str) -> Option<(String, Vec<String>)> {
    let value: serde_json::Value = serde_json::from_str(header).ok()?;
    let obj = value.as_object()?;
    let group = obj
        .get("group")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default")
        .to_owned();
    let urls: Vec<String> = obj
        .get("endpoints")?
        .as_array()?
        .iter()
        .filter_map(|ep| ep.get("url")?.as_str().map(str::to_owned))
        .collect();
    if urls.is_empty() {
        return None;
    }
    Some((group, urls))
}

/// Resolve every `Report-To` response header instance into a
/// `{group name -> endpoint URLs}` map (GAP-CSPENF срез 59) — the piece a CSP
/// policy's `report-to <group>` directive needs but cannot carry itself,
/// unlike `report-uri` whose target URL sits right inside the CSP header text
/// (see `crates/js/src/csp.rs`'s module doc comment).
///
/// A response may repeat the header; when two instances name the same group,
/// the later instance replaces the earlier one's endpoint list wholesale for
/// that group — Reporting API v0 has no defined merge behaviour for this
/// case (unlike RFC 8941 Dictionaries, `Report-To` is a bespoke JSON header,
/// not a Structured Field), and "last one wins, whole-group" is the simplest
/// rule that does not silently combine two operators' endpoint lists into
/// one. Groups from different instances do not interact.
pub(crate) fn report_to_endpoints(resp_headers: &[(String, String)]) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    for (k, v) in resp_headers {
        if !k.eq_ignore_ascii_case("report-to") {
            continue;
        }
        if let Some((group, urls)) = parse_report_to_header(v.trim()) {
            map.insert(group, urls);
        }
    }
    map
}

/// Join every occurrence of `header_name` in `resp_headers` with `", "`, the
/// Structured-Fields way multiple header instances of the same field combine
/// (RFC 8941 §3.2) — unlike CSP3 policies (independently enforced, joined
/// with `"; "` by [`content_security_policy_header`]), repeated
/// `Document-Policy`/`Permissions-Policy` instances are one Dictionary whose
/// members simply concatenate.
fn joined_header(resp_headers: &[(String, String)], header_name: &str) -> Option<String> {
    let parts: Vec<&str> = resp_headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(header_name))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join(", "))
}

/// Resolve the `sync-xhr` [`PolicyDisposition`](lumen_core::ext::PolicyDisposition)
/// carried by the response's `Document-Policy`/`Document-Policy-Report-Only`
/// headers (GAP-POLICYREPORT, BUG-953).
///
/// Unlike CSP, Document Policy has no `<meta>` form (WICG spec §3) — the
/// response header is the only source, so this needs no later merge step the
/// way `csp_enforce::document_csp_policy` merges `csp_header` with `<meta>`.
/// Enforce takes priority over report-only per CSP3-style disposition
/// semantics: a document that disables `sync-xhr` in the enforcing header is
/// blocked regardless of what the report-only header says.
pub(crate) fn document_policy_sync_xhr_disposition(
    resp_headers: &[(String, String)],
) -> Option<lumen_core::ext::PolicyDisposition> {
    if joined_header(resp_headers, "document-policy")
        .is_some_and(|v| lumen_network::document_policy::parse_document_policy_header(&v).feature_disabled("sync-xhr"))
    {
        return Some(lumen_core::ext::PolicyDisposition::Enforce);
    }
    if joined_header(resp_headers, "document-policy-report-only")
        .is_some_and(|v| lumen_network::document_policy::parse_document_policy_header(&v).feature_disabled("sync-xhr"))
    {
        return Some(lumen_core::ext::PolicyDisposition::Report);
    }
    None
}

/// Resolve the `sync-xhr` [`PolicyDisposition`](lumen_core::ext::PolicyDisposition)
/// carried by the response's `Permissions-Policy`/`Permissions-Policy-Report-Only`
/// headers (GAP-POLICYREPORT, BUG-953). See
/// [`document_policy_sync_xhr_disposition`] for why no `<meta>` merge is needed
/// and why enforce wins over report-only.
///
/// `allows_feature("sync-xhr", None)` checks the allowlist against `"self"`
/// (the document's own origin) — the only origin that matters for a
/// same-document feature check like a synchronous `XMLHttpRequest.send()`.
pub(crate) fn permissions_policy_sync_xhr_disposition(
    resp_headers: &[(String, String)],
) -> Option<lumen_core::ext::PolicyDisposition> {
    if joined_header(resp_headers, "permissions-policy")
        .is_some_and(|v| !lumen_network::permissions_policy::parse_permissions_policy_header(&v).allows_feature("sync-xhr", None))
    {
        return Some(lumen_core::ext::PolicyDisposition::Enforce);
    }
    if joined_header(resp_headers, "permissions-policy-report-only")
        .is_some_and(|v| !lumen_network::permissions_policy::parse_permissions_policy_header(&v).allows_feature("sync-xhr", None))
    {
        return Some(lumen_core::ext::PolicyDisposition::Report);
    }
    None
}

/// BUG-1636: `data:` is resolved in-process by the fetcher
/// (`fetch_with_redirect`, DATAURL-1), so a CLI / automation argument with it
/// must become a `PageSource::Url`, not a file path (`os error 123` on Windows).
/// The scheme is ASCII case-insensitive (RFC 3986 §3.1).
fn is_data_url(s: &str) -> bool {
    s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))
}

/// Resolve an `AutomationCommand::Navigate` URL string to a `PageSource` (SDC-2/SDC-3).
///
/// Mirrors `PageSource::from_arg`'s http(s)/`about:blank` cases, but also
/// parses a `file://` prefix into a real filesystem path. Automation callers
/// (BiDi/MCP/graphic_tests) pass full `file:///abs/path` URLs, not bare CLI
/// paths — `from_arg`'s "anything else is a literal path" fallback would
/// otherwise hand `PathBuf` the whole `file://...` string, which doesn't
/// exist on disk (and on Windows, a naive `strip_prefix("file://")` alone
/// leaves a leading slash before the drive letter — `/D:/foo` — which also
/// doesn't resolve; this strips that slash only when a drive letter follows,
/// so `file:///home/x` (POSIX, where the slash IS the root) is untouched).
pub(crate) fn page_source_for_automation_url(url: &str) -> PageSource {
    if url.starts_with("http://") || url.starts_with("https://") || is_data_url(url) {
        return PageSource::url(url);
    }
    if url == "about:blank" {
        return PageSource::AboutBlank;
    }
    if url == chrome_preview::URL {
        return PageSource::Static {
            html: chrome_preview::HTML.to_owned(),
            url: chrome_preview::URL.to_owned(),
        };
    }
    // BUG-440: the `file://`-to-path rule itself lives in
    // `resource_base::file_url_to_path`, shared with a `file:` href resolved
    // against a local page, so the two callers cannot disagree about what a
    // `file://` URL names. The bare-path fallback below stays a path: a CLI
    // argument is not a URL, so its `?`, `#` and `%` are literal characters of
    // a filename and must not be cut or decoded.
    if let Some(path) = crate::resource_base::file_url_to_path(url) {
        return PageSource::File(path);
    }
    PageSource::File(PathBuf::from(url))
}

/// Resolve a JS-initiated navigation URL (`window.open`, `location.href=`,
/// `location.assign/replace`) to a `PageSource`, honouring `file://` (BUG-293).
///
/// Only `file://` URLs get special treatment: they resolve to a
/// `PageSource::File` so the local page loads from disk instead of hitting the
/// http-only network path (which rejects them as `unsupported scheme: file`).
/// Every other URL — http(s), `about:*`, and relative URLs already resolved to
/// absolute by the JS engine — keeps the existing `PageSource::Url` path
/// untouched.
///
/// Security: a web page (`opener` is an http/https `PageSource::Url`) may not
/// navigate to a local `file://` resource — that returns `Err(reason)` and the
/// caller surfaces a clear diagnostic instead of loading the file. `file→file`
/// (a local page opening another local page) and non-web openers are allowed.
pub(crate) fn resolve_js_navigation(url: &str, opener: &PageSource) -> Result<PageSource, String> {
    // BUG-1268: `about:blank` is not a network resource — `PageSource::url`
    // sent it to the fetcher, which failed it as `unsupported scheme: about`
    // and left that error on the tab (`window.open()` / `win.location =
    // 'about:blank'`).
    if url == "about:blank" {
        return Ok(PageSource::AboutBlank);
    }
    if !url.starts_with("file://") {
        return Ok(PageSource::url(url));
    }
    let opener_is_web = matches!(
        opener,
        PageSource::Url { url: u, .. } if u.starts_with("http://") || u.starts_with("https://")
    );
    if opener_is_web {
        return Err(format!(
            "переход web-страницы на локальный файл заблокирован политикой безопасности: {url}"
        ));
    }
    Ok(page_source_for_automation_url(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_navigation_to_about_blank_is_not_a_network_fetch() {
        let opener = PageSource::url("http://localhost/");
        assert!(matches!(resolve_js_navigation("about:blank", &opener), Ok(PageSource::AboutBlank)));
        assert!(matches!(resolve_js_navigation("http://x/", &opener), Ok(PageSource::Url { .. })));
    }

    #[test]
    fn javascript_url_code_extracts_source() {
        assert_eq!(javascript_url_code("javascript:alert(1)"), Some("alert(1)"));
        assert_eq!(javascript_url_code("JavaScript:void(0)"), Some("void(0)"));
        assert_eq!(javascript_url_code("javascript:"), Some(""));
    }

    #[test]
    fn javascript_url_code_rejects_other_schemes() {
        assert_eq!(javascript_url_code("https://example.com"), None);
        assert_eq!(javascript_url_code("data:text/html,x"), None);
        assert_eq!(javascript_url_code("java"), None);
        assert_eq!(javascript_url_code(""), None);
    }

    /// PRISM-3: only a response the loader reports as redirected names the
    /// address the document lives at — a direct one is what was asked for.
    #[test]
    fn redirect_target_is_set_only_for_a_redirected_response() {
        let raw_page = |redirected| RawPage {
            bytes: Vec::new(),
            base: ResourceBase::url_base("https://example.com/welcome".to_owned()),
            content_type: None,
            cross_origin_isolated: false,
            cache_control_no_store: false,
            csp_header: Vec::new(),
            referrer_policy_header: None,
            permissions_policy_header: None,
            document_referrer: None,
            report_to_endpoints: HashMap::new(),
            sync_xhr_document_policy: None,
            sync_xhr_permissions_policy: None,
            status: 200,
            redirected,
            cert_info: None,
            gate: None,
        };
        assert_eq!(
            raw_page(true).redirect_target().as_deref(),
            Some("https://example.com/welcome")
        );
        assert_eq!(raw_page(false).redirect_target(), None);
    }

    // ---- GAP-XMLDOC срез 32 (BUG-786/BUG-685): response_content_type ----

    #[test]
    fn response_content_type_reads_the_real_header() {
        let headers = vec![
            ("Server".to_owned(), "nginx".to_owned()),
            ("Content-Type".to_owned(), "image/svg+xml".to_owned()),
        ];
        assert_eq!(response_content_type(&headers).as_deref(), Some("image/svg+xml"));
    }

    #[test]
    fn response_content_type_is_case_insensitive_on_the_header_name() {
        let headers = vec![("content-type".to_owned(), "application/xhtml+xml".to_owned())];
        assert_eq!(response_content_type(&headers).as_deref(), Some("application/xhtml+xml"));
    }

    #[test]
    fn response_content_type_none_when_header_absent() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert_eq!(response_content_type(&headers), None);
    }

    /// Corpus-measured regression: `svg/struct/reftests/support/
    /// html-resource-with-symbol-and-content-type-svg.html` is served with
    /// `Content-Type: image/svg+xml` despite its `.html` extension — before
    /// this срез, both network `RawPage` constructors hardcoded
    /// `content_type: Some("text/html")`, so `is_xml_flavoured_document`
    /// never saw this header and fell through to the (non-matching)
    /// extension check.
    #[test]
    fn xml_mime_wins_over_a_non_matching_extension_like_the_corpus_fixture() {
        let base = ResourceBase::url_base(
            "http://example.test/svg/struct/reftests/support/html-resource-with-symbol-and-content-type-svg.html".to_owned(),
        );
        let headers = vec![("Content-Type".to_owned(), "image/svg+xml".to_owned())];
        assert!(crate::page_pipeline::is_xml_flavoured_document(
            response_content_type(&headers).as_deref(),
            &base
        ));
    }

    // ---- GAP-CSPENF срез 5: content_security_policy_header ----

    #[test]
    fn csp_header_is_read_from_the_response() {
        let headers = vec![
            ("Server".to_owned(), "nginx".to_owned()),
            ("Content-Security-Policy".to_owned(), "script-src 'none'".to_owned()),
        ];
        assert_eq!(content_security_policy_header(&headers), vec!["script-src 'none'".to_owned()]);
    }

    #[test]
    fn csp_header_name_match_is_case_insensitive() {
        let headers = vec![("content-security-POLICY".to_owned(), "img-src 'self'".to_owned())];
        assert_eq!(content_security_policy_header(&headers), vec!["img-src 'self'".to_owned()]);
    }

    #[test]
    fn csp_header_none_when_absent() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert!(content_security_policy_header(&headers).is_empty());
    }

    /// Several `Content-Security-Policy` headers are independent policies
    /// (CSP3 §3.4, срез 41) — each occurrence stays its own element instead of
    /// being joined into one string, so `document_csp_policy` can enforce each
    /// as a separate policy.
    #[test]
    fn csp_header_repeated_stays_independent() {
        let headers = vec![
            ("Content-Security-Policy".to_owned(), "script-src 'none'".to_owned()),
            ("Content-Security-Policy".to_owned(), "img-src 'self'".to_owned()),
        ];
        assert_eq!(
            content_security_policy_header(&headers),
            vec!["script-src 'none'".to_owned(), "img-src 'self'".to_owned()]
        );
    }

    // ---- GAP-REFERRER срез 3: referrer_policy_header ----

    #[test]
    fn referrer_policy_header_is_read_from_the_response() {
        let headers = vec![
            ("Server".to_owned(), "nginx".to_owned()),
            ("Referrer-Policy".to_owned(), "no-referrer".to_owned()),
        ];
        assert_eq!(referrer_policy_header(&headers).as_deref(), Some("no-referrer"));
    }

    #[test]
    fn referrer_policy_header_name_match_is_case_insensitive() {
        let headers = vec![("referrer-POLICY".to_owned(), "same-origin".to_owned())];
        assert_eq!(referrer_policy_header(&headers).as_deref(), Some("same-origin"));
    }

    #[test]
    fn referrer_policy_header_none_when_absent() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert_eq!(referrer_policy_header(&headers), None);
    }

    /// Unlike CSP (each occurrence its own independent policy), a repeated
    /// `Referrer-Policy` header is one comma-separated list per RFC 9110
    /// §5.3 — joined so `ReferrerPolicy::parse_list`'s last-valid-token rule
    /// resolves the combination the same way a single header with commas
    /// would.
    #[test]
    fn referrer_policy_header_repeated_joins_with_comma() {
        let headers = vec![
            ("Referrer-Policy".to_owned(), "origin".to_owned()),
            ("Referrer-Policy".to_owned(), "unsafe-url".to_owned()),
        ];
        assert_eq!(referrer_policy_header(&headers).as_deref(), Some("origin,unsafe-url"));
    }

    /// Report-only must never block: it is a different header name and this
    /// срез enforces, so it is not picked up here.
    #[test]
    fn csp_report_only_header_is_not_enforced() {
        let headers = vec![(
            "Content-Security-Policy-Report-Only".to_owned(),
            "script-src 'none'".to_owned(),
        )];
        assert!(content_security_policy_header(&headers).is_empty());
    }

    #[test]
    fn csp_header_empty_value_is_ignored() {
        let headers = vec![("Content-Security-Policy".to_owned(), "   ".to_owned())];
        assert!(content_security_policy_header(&headers).is_empty());
    }

    // ---- GAP-CSPENF срез 59: report_to_endpoints ----

    #[test]
    fn report_to_resolves_named_group() {
        let headers = vec![(
            "Report-To".to_owned(),
            r#"{"group":"csp-endpoint","max_age":10886400,"endpoints":[{"url":"https://example.test/csp"}]}"#
                .to_owned(),
        )];
        let map = report_to_endpoints(&headers);
        assert_eq!(map.get("csp-endpoint"), Some(&vec!["https://example.test/csp".to_owned()]));
    }

    #[test]
    fn report_to_group_defaults_to_default_when_absent() {
        let headers = vec![(
            "Report-To".to_owned(),
            r#"{"max_age":10886400,"endpoints":[{"url":"https://example.test/r"}]}"#.to_owned(),
        )];
        let map = report_to_endpoints(&headers);
        assert_eq!(map.get("default"), Some(&vec!["https://example.test/r".to_owned()]));
    }

    #[test]
    fn report_to_collects_every_url_in_one_group() {
        let headers = vec![(
            "Report-To".to_owned(),
            r#"{"group":"g","endpoints":[{"url":"https://a.test/r"},{"url":"https://b.test/r"}]}"#.to_owned(),
        )];
        let map = report_to_endpoints(&headers);
        assert_eq!(
            map.get("g"),
            Some(&vec!["https://a.test/r".to_owned(), "https://b.test/r".to_owned()])
        );
    }

    #[test]
    fn report_to_header_name_match_is_case_insensitive() {
        let headers = vec![(
            "report-TO".to_owned(),
            r#"{"group":"g","endpoints":[{"url":"https://example.test/r"}]}"#.to_owned(),
        )];
        assert!(report_to_endpoints(&headers).contains_key("g"));
    }

    #[test]
    fn report_to_none_when_absent() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert!(report_to_endpoints(&headers).is_empty());
    }

    #[test]
    fn report_to_malformed_json_is_ignored() {
        let headers = vec![("Report-To".to_owned(), "not json".to_owned())];
        assert!(report_to_endpoints(&headers).is_empty());
    }

    #[test]
    fn report_to_missing_endpoints_is_ignored() {
        let headers = vec![("Report-To".to_owned(), r#"{"group":"g"}"#.to_owned())];
        assert!(report_to_endpoints(&headers).is_empty());
    }

    #[test]
    fn report_to_empty_endpoints_array_is_ignored() {
        let headers = vec![("Report-To".to_owned(), r#"{"group":"g","endpoints":[]}"#.to_owned())];
        assert!(report_to_endpoints(&headers).is_empty());
    }

    #[test]
    fn report_to_endpoint_without_url_is_skipped_not_fatal() {
        let headers = vec![(
            "Report-To".to_owned(),
            r#"{"group":"g","endpoints":[{"priority":1},{"url":"https://example.test/r"}]}"#.to_owned(),
        )];
        let map = report_to_endpoints(&headers);
        assert_eq!(map.get("g"), Some(&vec!["https://example.test/r".to_owned()]));
    }

    /// Two instances naming the same group — later instance replaces the
    /// earlier one's endpoint list wholesale (module doc comment on
    /// `report_to_endpoints`: Reporting API v0 has no defined merge rule).
    #[test]
    fn report_to_repeated_same_group_last_one_wins() {
        let headers = vec![
            (
                "Report-To".to_owned(),
                r#"{"group":"g","endpoints":[{"url":"https://old.test/r"}]}"#.to_owned(),
            ),
            (
                "Report-To".to_owned(),
                r#"{"group":"g","endpoints":[{"url":"https://new.test/r"}]}"#.to_owned(),
            ),
        ];
        let map = report_to_endpoints(&headers);
        assert_eq!(map.get("g"), Some(&vec!["https://new.test/r".to_owned()]));
    }

    /// Two instances naming different groups both survive.
    #[test]
    fn report_to_different_groups_both_kept() {
        let headers = vec![
            (
                "Report-To".to_owned(),
                r#"{"group":"a","endpoints":[{"url":"https://a.test/r"}]}"#.to_owned(),
            ),
            (
                "Report-To".to_owned(),
                r#"{"group":"b","endpoints":[{"url":"https://b.test/r"}]}"#.to_owned(),
            ),
        ];
        let map = report_to_endpoints(&headers);
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("a"), Some(&vec!["https://a.test/r".to_owned()]));
        assert_eq!(map.get("b"), Some(&vec!["https://b.test/r".to_owned()]));
    }

    // ---- GAP-POLICYREPORT (BUG-953): sync-xhr disposition ----

    // ---- GAP-EARLYHINTS срез 3: emit_early_hints ----

    struct CollectingSink(std::sync::Mutex<Vec<crate::Event>>);
    impl EventSink for CollectingSink {
        fn emit(&self, e: &crate::Event) {
            self.0.lock().unwrap().push(e.clone());
        }
    }

    #[test]
    fn emit_early_hints_dispatches_preload_and_preconnect_hints() {
        let sink: Arc<dyn EventSink> = Arc::new(CollectingSink(std::sync::Mutex::new(Vec::new())));
        let final_url = lumen_core::url::Url::parse("https://example.test/page").unwrap();
        let links = vec![
            r#"<https://cdn.example/>; rel=preconnect"#.to_owned(),
            r#"</font.woff2>; rel=preload; as=font"#.to_owned(),
        ];

        emit_early_hints(&links, &final_url, &sink);

        let sink_any = sink.as_ref() as *const dyn EventSink as *const CollectingSink;
        // SAFETY: see `dispatch_preload_hints_emits_events` (page_resources.rs)
        // for why this downcast is sound in a single-threaded test.
        let events = unsafe { (*sink_any).0.lock().unwrap() };
        assert_eq!(events.len(), 2);
        let crate::Event::SubresourceHintFound { url, .. } = &events[0] else { panic!() };
        assert_eq!(url, "https://cdn.example/");
        let crate::Event::SubresourceHintFound { url: url2, .. } = &events[1] else { panic!() };
        assert_eq!(url2, "https://example.test/font.woff2");
    }

    #[test]
    fn emit_early_hints_no_link_headers_is_a_silent_noop() {
        let sink: Arc<dyn EventSink> = Arc::new(CollectingSink(std::sync::Mutex::new(Vec::new())));
        let final_url = lumen_core::url::Url::parse("https://example.test/page").unwrap();

        emit_early_hints(&[], &final_url, &sink);

        let sink_any = sink.as_ref() as *const dyn EventSink as *const CollectingSink;
        // SAFETY: see above.
        let events = unsafe { (*sink_any).0.lock().unwrap() };
        assert!(events.is_empty());
    }

    // ---- BUG-906: `Link:` header of the final document response ----

    #[test]
    fn response_link_headers_collects_every_occurrence_case_insensitively() {
        let headers = vec![
            ("Content-Type".to_owned(), "text/html".to_owned()),
            ("Link".to_owned(), "</a.js>; rel=preload; as=script".to_owned()),
            ("link".to_owned(), "</b.css>; rel=prefetch".to_owned()),
        ];
        let links = response_link_headers(&headers);
        assert_eq!(links.len(), 2);
        let hints: Vec<_> = links.iter().flat_map(|v| lumen_html_parser::parse_link_header(v)).collect();
        assert!(matches!(&hints[0], lumen_html_parser::PreloadHint::Preload { url, .. } if url == "/a.js"));
        assert!(matches!(&hints[1], lumen_html_parser::PreloadHint::Prefetch { url } if url == "/b.css"));
    }

    #[test]
    fn response_without_link_header_has_no_link_values() {
        assert!(response_link_headers(&[("Content-Type".to_owned(), "text/html".to_owned())]).is_empty());
    }

    #[test]
    fn document_policy_no_header_is_none() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert_eq!(document_policy_sync_xhr_disposition(&headers), None);
    }

    #[test]
    fn document_policy_enforcing_header_blocks() {
        let headers = vec![("Document-Policy".to_owned(), "sync-xhr=?0".to_owned())];
        assert_eq!(
            document_policy_sync_xhr_disposition(&headers),
            Some(lumen_core::ext::PolicyDisposition::Enforce)
        );
    }

    #[test]
    fn document_policy_report_only_header_reports() {
        let headers = vec![("Document-Policy-Report-Only".to_owned(), "sync-xhr=?0".to_owned())];
        assert_eq!(
            document_policy_sync_xhr_disposition(&headers),
            Some(lumen_core::ext::PolicyDisposition::Report)
        );
    }

    #[test]
    fn document_policy_enforce_wins_over_report_only() {
        let headers = vec![
            ("Document-Policy".to_owned(), "sync-xhr=?0".to_owned()),
            ("Document-Policy-Report-Only".to_owned(), "sync-xhr=?1".to_owned()),
        ];
        assert_eq!(
            document_policy_sync_xhr_disposition(&headers),
            Some(lumen_core::ext::PolicyDisposition::Enforce)
        );
    }

    #[test]
    fn document_policy_enabled_feature_is_none() {
        let headers = vec![("Document-Policy".to_owned(), "sync-xhr=?1".to_owned())];
        assert_eq!(document_policy_sync_xhr_disposition(&headers), None);
    }

    #[test]
    fn permissions_policy_no_header_is_none() {
        let headers = vec![("Server".to_owned(), "nginx".to_owned())];
        assert_eq!(permissions_policy_sync_xhr_disposition(&headers), None);
    }

    #[test]
    fn permissions_policy_enforcing_header_blocks() {
        let headers = vec![("Permissions-Policy".to_owned(), "sync-xhr=()".to_owned())];
        assert_eq!(
            permissions_policy_sync_xhr_disposition(&headers),
            Some(lumen_core::ext::PolicyDisposition::Enforce)
        );
    }

    #[test]
    fn permissions_policy_report_only_header_reports() {
        let headers = vec![("Permissions-Policy-Report-Only".to_owned(), "sync-xhr=()".to_owned())];
        assert_eq!(
            permissions_policy_sync_xhr_disposition(&headers),
            Some(lumen_core::ext::PolicyDisposition::Report)
        );
    }

    #[test]
    fn permissions_policy_allowed_feature_is_none() {
        let headers = vec![("Permissions-Policy".to_owned(), "sync-xhr=*".to_owned())];
        assert_eq!(permissions_policy_sync_xhr_disposition(&headers), None);
    }

    #[test]
    fn initiator_site_is_registrable_domain_of_referrer() {
        assert_eq!(initiator_site(Some("https://shop.example.com/cart?x=1")).as_deref(), Some("example.com"));
        assert_eq!(initiator_site(Some("https://a.example.co.uk/")).as_deref(), Some("example.co.uk"));
        // IP / localhost: the bare host.
        assert_eq!(initiator_site(Some("http://127.0.0.1:8080/")).as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn initiator_site_absent_without_usable_referrer() {
        assert_eq!(initiator_site(None), None);
        assert_eq!(initiator_site(Some("not a url")), None);
        assert_eq!(initiator_site(Some("about:blank")), None);
    }
}
