//! Where a page's relative URLs resolve from, and the HTTP client its
//! subresources are fetched with.
//!
//! [`ResourceBase`] is the page's own address — a file path or a URL — so a
//! `<link href>`, `<script src>` or `background-image: url(...)` can be turned
//! into a [`ResolvedResource`]. It also builds the `HttpClient` every
//! subresource pass uses, which is why the session-global Service Worker fetch
//! interceptors (PH3-20, one per tab partition — PRISM-1) live next to it
//! rather than in the shell's worker code: `http_client_for_subresource` is
//! their only reader.
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3d); behaviour and
//! signatures are unchanged.

use crate::*;

/// Откуда загружена страница — нужно для разрешения относительных URL в `<link>`.
///
/// Несёт и вкладку-владельца документа (`tab`, COMPAT-PANEL-TAB-SHIELDS):
/// `http_client_for_subresource*` штампует её на каждый клиент подресурсов,
/// чтобы разовый режим «без защит для этой вкладки» в `lumen_network` видел
/// СВОЮ вкладку в каждом запросе, а не дефолтную `TabId(0)`.
#[derive(Clone)]
pub(crate) struct ResourceBase {
    pub(crate) kind: ResourceBaseKind,
    pub(crate) tab: lumen_core::event::TabId,
    /// PRISM-1: the partition of the owning tab — shared, or the tab's
    /// account. Stamped once per document where the tab's page enters the
    /// window (`LoadEvent::LoadDone`, hibernation restore) and carried by
    /// every base derived from it, so the storage helpers, the cookie jar
    /// of subresources and the Service Worker interceptor of one document
    /// all answer the same account. `Shared` wherever no tab is involved
    /// (headless modes, tests).
    pub(crate) partition: crate::tabs::containers::TabPartition,
    /// BUG-1817: живой URL документа для сетевых баз — общая ячейка, которую
    /// same-document rewrite (`history.replaceState`/`pushState`) переписывает
    /// через [`ResourceBase::retarget_url`]. `url()` читает отсюда, поэтому
    /// `Referer` подресурсов и `fetch()`/XHR следуют за текущим `location.href`,
    /// а не за снимком на момент загрузки. `None` — файловая база (у `file:`
    /// нет tuple-origin, и реферер спецификацией не предусмотрен). Клоны базы
    /// разделяют ячейку (`Arc`), поэтому `frame_env.page_base` и построенный из
    /// неё JS-клиент видят одну и ту же переписанную величину.
    pub(crate) live_url: Option<Arc<Mutex<String>>>,
}

/// Адрес базы — файл или URL (бывший enum `ResourceBase`).
#[derive(Clone)]
pub(crate) enum ResourceBaseKind {
    /// Страница загружена из файла. `href` разрешается относительно директории файла.
    File(PathBuf),
    /// Страница загружена по URL. `href` разрешается относительно этого URL.
    Url(String),
}

/// Placeholder filename appended by [`ResourceBase::resolve_as_base`] when a
/// `<base href>` names a directory — see that method's doc comment.
const BASE_HREF_DIR_SENTINEL: &str = "_lumen_base_href_sentinel";

impl ResourceBase {
    /// База-файл без вкладки (тесты, tab-less пути).
    pub(crate) fn file_base(path: PathBuf) -> Self {
        Self {
            kind: ResourceBaseKind::File(path),
            tab: lumen_core::event::TabId(0),
            partition: crate::tabs::containers::TabPartition::Shared,
            live_url: None,
        }
    }

    /// База-URL без вкладки (тесты, tab-less пути).
    pub(crate) fn url_base(base_url: String) -> Self {
        Self {
            kind: ResourceBaseKind::Url(base_url.clone()),
            tab: lumen_core::event::TabId(0),
            partition: crate::tabs::containers::TabPartition::Shared,
            live_url: Some(Arc::new(Mutex::new(base_url))),
        }
    }

    /// Пометить базу вкладкой-владельцем документа (COMPAT-PANEL-TAB-SHIELDS).
    pub(crate) fn with_tab(mut self, tab: lumen_core::event::TabId) -> Self {
        self.tab = tab;
        self
    }

    /// Пометить базу партицией вкладки-владельца (PRISM-1).
    pub(crate) fn with_partition(
        mut self,
        partition: crate::tabs::containers::TabPartition,
    ) -> Self {
        self.partition = partition;
        self
    }

    pub(crate) fn resolve(&self, href: &str) -> ResolvedResource {
        if href.starts_with("http://") || href.starts_with("https://") {
            return ResolvedResource::Url(href.to_owned());
        }
        match &self.kind {
            ResourceBaseKind::File(base_path) => {
                // BUG-440: `href` may carry its own scheme (`about:`, `data:`,
                // `mailto:`, `file:`, ...) — that addresses a resource outside
                // this file's directory, not a path relative to it, so it must
                // not be joined onto `dir` below.
                if let Some(scheme) = href_scheme(href) {
                    // `file:` is the one foreign scheme that still names a
                    // local file, so it resolves to a path instead: handing the
                    // whole `file://…` string on as a URL only moves the defect
                    // one caller along, where `PathBuf` receives it verbatim.
                    if scheme.eq_ignore_ascii_case("file")
                        && let Some(path) = file_url_to_path(href)
                    {
                        return ResolvedResource::File(path);
                    }
                    return ResolvedResource::Url(href.to_owned());
                }
                let dir = base_path.parent().unwrap_or(std::path::Path::new("."));
                // BUG-440: a GET form submission appends `?query` to the
                // action, and a bare `#fragment` reference is legal too — a
                // filesystem path never contains either, so both are cut
                // before the join, and the percent-escapes the rest is spelled
                // with are decoded (a URL reference names `my file.html` as
                // `my%20file.html`). An empty remainder (`"?q=1"`, `"#sec"`)
                // means "this same file" (RFC 3986 §5.3's empty-reference
                // case), which `ResourceBaseKind::File` cannot express any other
                // way since it carries no query/fragment of its own.
                let path_part = url_path_component(href);
                if path_part.is_empty() {
                    ResolvedResource::File(base_path.clone())
                } else {
                    ResolvedResource::File(dir.join(path_part))
                }
            }
            ResourceBaseKind::Url(base_url) => {
                // Resolve через структурированный Url из lumen-core; при сбое
                // base (не должно случаться — base сами и положили в загрузке
                // страницы) откатываемся на raw href, чтобы из-за одного
                // битого <link> не валить весь рендер.
                let resolved = lumen_core::url::Url::parse(base_url)
                    .and_then(|u| u.resolve(href))
                    .map(|u| u.as_str().to_owned())
                    .unwrap_or_else(|_| href.to_owned());
                ResolvedResource::Url(resolved)
            }
        }
    }

    /// Резолвить `href` (значение атрибута `<base href>`) относительно этой
    /// базы и вернуть результат как новую базу — реализация HTML LS §4.2.3
    /// «base URL страницы» на стороне движка (BUG-752). Дальнейшие резолвы
    /// подресурсов должны идти через возвращённое значение, а не через `self`;
    /// эта база остаётся источником Origin/CORS-проверок — `<base>` их не меняет.
    pub(crate) fn resolve_as_base(&self, href: &str) -> ResourceBase {
        match self.resolve(href) {
            ResolvedResource::File(p) => {
                // `<base href>` typically names a *directory* (`<base
                // href="/other/">`), but `ResourceBaseKind::File` always treats
                // its stored path as a *file* and resolves further hrefs
                // against `.parent()` — same convention the page's own path
                // uses. `Path::parent()` does not know a trailing `/` means
                // anything, so handing it the directory verbatim would make
                // it climb one level too high. Append a sentinel filename
                // whose parent is exactly the resolved directory instead;
                // nothing ever opens the sentinel itself, only `resolve()`'s
                // `.parent()` call reads it.
                let href_path = href.split(['?', '#']).next().unwrap_or(href);
                if href_path.ends_with('/') {
                    let mut out = Self::file_base(p.join(BASE_HREF_DIR_SENTINEL));
                    out.tab = self.tab;
                    out.partition = self.partition;
                    out
                } else {
                    let mut out = Self::file_base(p);
                    out.tab = self.tab;
                    out.partition = self.partition;
                    out
                }
            }
            ResolvedResource::Url(u) => {
                let mut out = Self::url_base(u);
                out.tab = self.tab;
                out.partition = self.partition;
                out
            }
        }
    }

    /// Резолвить `href` относительно base и вернуть строковое представление.
    /// Для `File` base — абсолютный путь; для `Url` base — абсолютный URL.
    /// Используется в preload-dispatcher, где нужна строка (не `ResolvedResource`).
    pub(crate) fn resolve_str(&self, href: &str) -> String {
        match self.resolve(href) {
            ResolvedResource::File(p) => p.to_string_lossy().into_owned(),
            ResolvedResource::Url(u) => u,
        }
    }

    /// Извлечь Origin страницы, если base — URL (не файл).
    pub(crate) fn origin(&self) -> Option<lumen_network::Origin> {
        if let ResourceBaseKind::Url(base_url) = &self.kind
            && let Ok(url) = lumen_core::url::Url::parse(base_url)
        {
            return lumen_network::Origin::from_url(&url).ok();
        }
        None
    }

    /// Собственный URL страницы (GAP-REFERRER срез 1) — источник `Referer`
    /// для `fetch()`/`XMLHttpRequest`/`sendBeacon` и (срез 2) для подресурсов
    /// (`<img>`/`<script src>`/`<link>`/…), см.
    /// `HttpClient::with_document_context`. `None` для файловой base:
    /// `file:` не несёт tuple origin, поэтому реферер спецификацией не
    /// предусмотрен для таких документов.
    ///
    /// BUG-1817: читает живую ячейку `live_url`, если она есть, — после
    /// `history.replaceState`/`pushState` это текущий `location.href`, а не
    /// снимок загрузки. Откат на `kind` — только при отсутствии/отравлении
    /// ячейки либо для file-базы.
    pub(crate) fn url(&self) -> Option<lumen_core::url::Url> {
        if let Some(cell) = &self.live_url
            && let Ok(guard) = cell.lock()
            && let Ok(parsed) = lumen_core::url::Url::parse(&guard)
        {
            return Some(parsed);
        }
        if let ResourceBaseKind::Url(base_url) = &self.kind {
            return lumen_core::url::Url::parse(base_url).ok();
        }
        None
    }

    /// BUG-1817: переписать живой URL документа после same-document rewrite
    /// (`history.replaceState`/`pushState`). Без ячейки (`file:`-база) — no-op:
    /// несетевой базе URL по построению не принадлежит.
    pub(crate) fn retarget_url(&self, url: &str) {
        if let Some(cell) = &self.live_url
            && let Ok(mut guard) = cell.lock()
        {
            *guard = url.to_owned();
        }
    }

    /// Построить `HttpClient` для загрузки подресурсов. Если страница загружена
    /// по HTTPS, подключает mixed-content enforcement (SpecDefault по W3C Mixed
    /// Content spec). Caller выбирает `RequestDestination` и вызывает
    /// `fetch_subresource`, а не `fetch`.
    pub(crate) fn http_client_for_subresource(
        &self,
        sink: Arc<dyn EventSink>,
        cookie_jar: Option<DocCookieJar>,
    ) -> lumen_network::HttpClient {
        // GAP-REFERRER срез 3: callers that hold a `&Document` (and so can
        // resolve `<meta name=referrer>`/the `Referrer-Policy` header) go
        // through `http_client_for_subresource_with_policy` instead — see its
        // doc comment for which call sites still land here on the default.
        self.http_client_for_subresource_with_policy(
            sink,
            cookie_jar,
            lumen_network::ReferrerPolicy::default_policy(),
        )
    }

    /// Same as [`Self::http_client_for_subresource`], with the document's own
    /// resolved referrer policy (GAP-REFERRER срез 3,
    /// [`document_referrer_policy`]) instead of always the project default.
    ///
    /// Not every one of `http_client_for_subresource`'s six call sites has a
    /// `&Document` in scope without further plumbing (the `<img>`/
    /// `@font-face`/video/preload-scanner fetch chains don't) — those still
    /// call the plain, default-policy method above. Wired so far: the
    /// top-level document's own `fetch()`/`XMLHttpRequest`/`sendBeacon`/
    /// `Worker`/`<embed>`/`<object>`/media client (`page_pipeline.rs`,
    /// `tab_lifecycle::hibernate.rs`), `<script src>`
    /// (`scripts.rs::resolve_script_sources`) — both already receiving
    /// `&Document` for CSP gating — and (GAP-REFERRER срез 4) `<link
    /// rel=stylesheet>`/`@import` (`stylesheets.rs::load_linked_stylesheets`/
    /// `inline_css_imports`, both already taking `&Document`) and `<iframe
    /// src>` (`frames.rs::spawn_frame`, which already locks the parent
    /// `Document` for `csp_gate`).
    pub(crate) fn http_client_for_subresource_with_policy(
        &self,
        sink: Arc<dyn EventSink>,
        cookie_jar: Option<DocCookieJar>,
        referrer_policy: lumen_network::ReferrerPolicy,
    ) -> lumen_network::HttpClient {
        use lumen_network::{HttpClient, MixedContentMode};
        let mut builder = HttpClient::new()
            .with_sink(sink)
            // COMPAT-PANEL-TAB-SHIELDS: requests carry the owning tab so the
            // per-tab one-off «без защит» mode applies to this tab's requests
            // (and only them).
            .with_tab(self.tab)
            .with_content_decoders(lumen_network::default_content_decoders())
            // GAP-CANVASORIGIN срез 2: `fetch_cors` (real `Origin`-header +
            // ACAO validation for `<img crossorigin>`) refuses to run without
            // a cache attached. One cache per built client — this function is
            // called fresh per fetch batch, so cross-navigation preflight
            // reuse is not the goal here, only enabling the call at all.
            .with_cors_cache(Arc::new(lumen_network::PreflightCache::new()));
        // BUG-1616/1628: site-for-cookies и партиция cookie — сайт ВЕРХНЕГО
        // документа (`DocCookieJar.partition_site`): SameSite сравнивает
        // запрос с верхним уровнем, а раздел `cookies.top_level_site` — тот
        // же ключ. У фрейма `self.url()` — адрес фрейма, он годится только
        // как legacy-fallback для `DocCookieJar::new` без сайта.
        let document_url = self.url();
        if let Some(cookies) = cookie_jar {
            let site = cookies
                .partition_site
                .clone()
                .or_else(|| document_url.as_ref().map(crate::config::connection_site));
            builder = builder
                .with_cookie_jar(
                    Arc::new(lumen_storage::CookieJarProvider::new(Arc::clone(&cookies.jar))),
                    site.clone(),
                )
                .with_cookie_partition(site);
        }
        // PRISM-1: in an account the HTTP cache is keyed by the account too,
        // so a response stored under its cookies never answers another
        // partition's request for the same URL.
        let mut client = crate::config::global().apply_http_in_partition(builder, self.partition);
        // PH3-20: attach the session's Service Worker fetch interceptor of the
        // document's partition (PRISM-1) so that subresource + page `fetch()`/XHR
        // requests are served cache-first by an active SW execution thread of the
        // same account — or of the shared partition — before hitting the network.
        // Installed once in `run_window_mode`; absent in headless/PDF/dump modes
        // (loop stays open).
        if let Some(interceptor) =
            sw_fetch_interceptors().and_then(|sw| sw.interceptor_for(self.partition))
        {
            client = client.with_interceptor(interceptor);
        }
        // GAP-REFERRER срез 2: same `Referer` the JS fetch client already
        // attaches (`page_pipeline.rs`, срез 1) — every subresource pass
        // (`<img>`/`<script src>`/`<link>`/`@import`/`@font-face`/…) shares
        // this one `HttpClient` constructor, so wiring it once here reaches
        // all of them instead of repeating the call at each of the six
        // `http_client_for_subresource` call sites. срез 3: `referrer_policy`
        // is the caller's resolved policy (see this method's doc comment) —
        // still the project default at every call site not yet upgraded.
        // COMPAT-PACK-IDENTITY: субресурсы документа уходят с тем же профилем,
        // что и сам документ и его JS (`document_url` = адрес документа;
        // один конструктор покрывает все шесть мест вызова).
        let identity_profile = document_url
            .as_ref()
            .and_then(|u| crate::lumen::compat::compat_identity_for_url(u.as_str()));
        if let Some(document_url) = document_url {
            // PERF-13: pooled connections are partitioned by document site.
            client = client.with_connection_site(&crate::config::connection_site(&document_url));
            // BUG-1817: referrer/Origin/Sec-Fetch-* follow the live cell so a
            // `history.replaceState`/`pushState` retargets them in place;
            // fallback to the snapshot only for a base without a cell.
            client = match self.live_url.clone() {
                Some(cell) => client.with_document_context_cell(cell, referrer_policy),
                None => client.with_document_context(document_url, referrer_policy),
            };
        }
        if let Some(profile) = identity_profile {
            client = client.with_identity(profile.identity());
        }
        if let Some(origin) = self.origin()
            && origin.is_potentially_trustworthy()
        {
            return client.with_mixed_content_policy(origin, MixedContentMode::SpecDefault);
        }
        client
    }
}

/// BUG-1628 (Total Cookie Protection): cookie jar документа ВМЕСТЕ с ключом
/// его партиции — сайтом верхнего документа browsing context'а (не обязательно
/// сайтом самого документа: у `<iframe>` это сайт внешней страницы). Едет по
/// всему пути подресурсов вместо голого `Arc<CookieJar>`, чтобы HTTP-клиент и
/// `document.cookie` любого документа контекста видели один раздел
/// `cookies.top_level_site`.
#[derive(Clone)]
pub(crate) struct DocCookieJar {
    /// Общий jar профиля — раздел выбирается партицией, не копией хранилища.
    pub jar: Arc<lumen_storage::CookieJar>,
    /// Ключ партиции: registrable domain сайта ВЕРХНЕГО документа. `None` —
    /// верхний документ без хоста (`file:`, `about:`) либо legacy-вызовы:
    /// партиция деградирует до общего ключа `''`.
    pub partition_site: Option<String>,
}

impl DocCookieJar {
    /// Jar без привязки к сайту — тесты, headless, навигационные пути, где
    /// партиция вычисляется из целевого URL в `page_source`.
    pub(crate) fn new(jar: Arc<lumen_storage::CookieJar>) -> Self {
        Self {
            jar,
            partition_site: None,
        }
    }

    /// Jar, разбитый по сайту `base` — для документов, чей верхний уровень
    /// они и есть (top-level страница, её подресурсы).
    pub(crate) fn for_base(jar: Arc<lumen_storage::CookieJar>, base: &ResourceBase) -> Self {
        Self::for_site(jar, base.url().as_ref().map(crate::config::connection_site))
    }

    /// Jar, разбитый по сайту URL — для мест, где есть только адрес
    /// документа (например, `Link:`-хинты финального ответа навигации).
    pub(crate) fn for_url(jar: Arc<lumen_storage::CookieJar>, url: &lumen_core::url::Url) -> Self {
        Self::for_site(jar, Some(crate::config::connection_site(url)))
    }

    /// Jar с явным сайтом верхнего документа; пустой сайт — не сайт.
    pub(crate) fn for_site(jar: Arc<lumen_storage::CookieJar>, site: Option<String>) -> Self {
        Self {
            jar,
            partition_site: site.filter(|s| !s.is_empty()),
        }
    }
}

/// Resolve `doc`'s own referrer policy from `<meta name=referrer>` + the
/// `Referrer-Policy` response header (GAP-REFERRER срез 3) — the raw
/// materials `Document::referrer_policy_header`/`meta_referrer` carry,
/// combined the way spec §3/§8.3 combines header and markup: the header
/// (if it parses) first, then each `<meta>` in document order (if it
/// parses) overriding it — a later source always wins, an unparseable one
/// is simply skipped, same as `ReferrerPolicy::parse_list` already does
/// within a single comma-separated value. Falls back to the project default
/// (`docs/plan/privacy.md` §9.1) when nothing parses.
pub(crate) fn document_referrer_policy(doc: &Document) -> lumen_network::ReferrerPolicy {
    referrer_policy_of(doc.referrer_policy_header(), doc.meta_referrer())
}

/// The combination rule of [`document_referrer_policy`] over its raw
/// materials, for callers that have no `Document` yet — the streaming
/// preload warm-up (LOAD-3C) knows only the response header and the
/// `<meta name=referrer>` the scanner has met so far.
pub(crate) fn referrer_policy_of<S: AsRef<str>>(
    header: Option<&str>,
    metas: impl IntoIterator<Item = S>,
) -> lumen_network::ReferrerPolicy {
    let mut policy = lumen_network::ReferrerPolicy::default_policy();
    if let Some(header) = header
        && let Some(parsed) = lumen_network::ReferrerPolicy::parse_list(header)
    {
        policy = parsed;
    }
    for content in metas {
        if let Some(parsed) = lumen_network::ReferrerPolicy::parse_list(content.as_ref()) {
            policy = parsed;
        }
    }
    policy
}

/// The URI scheme `s` begins with (RFC 3986 §3.1: `ALPHA *( ALPHA / DIGIT /
/// "+" / "-" / "." ) ":"`, the `:` not included) — `about`, `data`, `mailto`,
/// `file` — or `None` for a scheme-less reference. Mirrors `lumen_core::url`'s
/// private `has_scheme` (not exposed outside that crate) rather than depending
/// on it, to keep this a self-contained shell-side fix.
///
/// One deliberate narrowing against that function: a **single-letter** prefix
/// is not a scheme here, because on Windows it is a drive letter — reading
/// `D:/docs/x.html` as a `d:` URL would send a perfectly good local href to
/// the network layer. No scheme this engine can act on is one character long,
/// so the narrowing costs nothing.
fn href_scheme(s: &str) -> Option<&str> {
    let end = s.find(':')?;
    let scheme = &s[..end];
    if scheme.len() < 2 {
        return None;
    }
    let mut chars = scheme.chars();
    if !chars.next()?.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
        return None;
    }
    Some(scheme)
}

/// A `file://` URL as a filesystem path, or `None` when `url` is not one.
///
/// Shared by [`ResourceBase::resolve`] (a `file:` href on a local page) and
/// `page_source_for_automation_url` (a BiDi/MCP navigation), so the two cannot
/// disagree about what a `file://` URL names. On Windows a bare
/// `strip_prefix("file://")` leaves a slash in front of the drive letter
/// (`/D:/foo`), which does not resolve; that slash is dropped only when a
/// drive letter follows, so `file:///home/x` — where the slash IS the root —
/// is untouched. Query and fragment are cut and percent-escapes decoded for
/// the same reason as in `resolve`: this is a URL, not a path.
pub(crate) fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest
        .strip_prefix('/')
        .filter(|p| p.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(rest);
    Some(PathBuf::from(url_path_component(rest)))
}

/// A filesystem path as a `file://` URL string — the inverse of
/// [`file_url_to_path`], and the fix for [BUG-723](../../../bugs/BUG-723-OPEN.md):
/// a bare `format!("file://{}", path.display())` loses the drive-letter colon
/// on Windows. `file_url_to_path` strips the URL's leading `/` before a drive
/// letter (`/D:/foo` → `D:/foo`) so `PathBuf::from` accepts it; going back
/// without re-adding that `/` hands `_lumen_parse_url` (the JS-side URL
/// parser) `file://D:/foo`, which its `://`-authority scan reads as host
/// `"D"` + port `""` — the port is empty so the colon is dropped entirely
/// (`file://D/foo`), and every subresource fetch resolved against it 404s.
pub(crate) fn path_to_file_url(path: &std::path::Path) -> String {
    let s = path.display().to_string();
    if s.as_bytes().get(1) == Some(&b':') {
        format!("file:///{s}")
    } else {
        format!("file://{s}")
    }
}

/// The path component of a URL reference, percent-decoded: everything before
/// the first `?` or `#`, with `%XX` turned back into the byte it stands for.
///
/// A `%` that is not followed by two hex digits is kept verbatim rather than
/// dropped — a literal `%` is a legal character in a filename on every
/// filesystem this runs on, and silently eating it would send the caller
/// looking for a different file than the one that exists.
fn url_path_component(href: &str) -> String {
    let cut = href.find(['?', '#']).unwrap_or(href.len());
    let path = &href[..cut];
    if !path.contains('%') {
        return path.to_owned();
    }
    let bytes = path.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    // A decode that does not spell UTF-8 is not a path we can name; keeping the
    // encoded form at least leaves a readable diagnostic for the caller.
    String::from_utf8(out).unwrap_or_else(|_| path.to_owned())
}

/// Session-global Service Worker fetch interceptors, one per tab partition
/// (PH3-20, PRISM-1).
///
/// Installed once in `run_window_mode` after the `Lumen` state (which owns
/// the shared `sw_worker_store` + `cache_store`) is built.
/// `http_client_for_subresource` asks it for the interceptor of the
/// document's partition, and the page runtime is given the worker store of
/// that same partition — so a Service Worker started by a page of one
/// account is reached only by that account's own requests, never by another
/// account's or a shared one. `None` in headless modes — the interception
/// loop simply stays open there.
pub(crate) static SW_FETCH_INTERCEPTORS: std::sync::OnceLock<SwInterceptors> =
    std::sync::OnceLock::new();

/// The Service Worker side of every partition: the shared interceptor built
/// over the window's worker store, plus one worker store and interceptor per
/// account, created on first use.
pub(crate) struct SwInterceptors {
    shared: Arc<dyn lumen_core::ext::FetchInterceptor>,
    shared_workers: lumen_core::ext::SwWorkerStore,
    cache_store: Arc<lumen_storage::CacheStorage>,
    accounts: Mutex<HashMap<crate::tabs::containers::TabPartition, Arc<AccountSw>>>,
}

/// An account's own worker store and the interceptor reading it.
struct AccountSw {
    workers: lumen_core::ext::SwWorkerStore,
    /// `None` when its registry could not be opened: the account's requests
    /// then skip Service Worker interception altogether (the network answers)
    /// rather than fall back to the shared interceptor.
    interceptor: Option<Arc<dyn lumen_core::ext::FetchInterceptor>>,
}

impl SwInterceptors {
    /// Wrap the `shared` interceptor, built over `shared_workers`, and the
    /// cache store every account interceptor falls back to.
    pub(crate) fn new(
        shared: Arc<dyn lumen_core::ext::FetchInterceptor>,
        shared_workers: lumen_core::ext::SwWorkerStore,
        cache_store: Arc<lumen_storage::CacheStorage>,
    ) -> Self {
        Self {
            shared,
            shared_workers,
            cache_store,
            accounts: Mutex::new(HashMap::new()),
        }
    }

    /// The worker store and interceptor of an account's partition.
    fn account(&self, partition: crate::tabs::containers::TabPartition) -> Arc<AccountSw> {
        // A poisoned lock still guards a usable map: take it over rather
        // than spawn a second worker store for the same account.
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(accounts.entry(partition).or_insert_with(|| {
            let workers: lumen_core::ext::SwWorkerStore =
                Arc::new(Mutex::new(HashMap::new()));
            let interceptor = lumen_storage::ServiceWorkers::open_in_memory().map_or_else(
                |e| {
                    eprintln!(
                        "[lumen] sw registry for account {}: {e}; no Service Worker interception there",
                        partition.key()
                    );
                    None
                },
                |registry| {
                    Some(Arc::new(
                        lumen_storage::ServiceWorkerInterceptor::new(Arc::new(registry), Arc::clone(&self.cache_store))
                            .with_sw_workers(Arc::clone(&workers)),
                    ) as Arc<dyn lumen_core::ext::FetchInterceptor>)
                },
            );
            Arc::new(AccountSw { workers, interceptor })
        }))
    }

    /// The interceptor of `partition`, if it has one.
    pub(crate) fn interceptor_for(
        &self,
        partition: crate::tabs::containers::TabPartition,
    ) -> Option<Arc<dyn lumen_core::ext::FetchInterceptor>> {
        match partition {
            crate::tabs::containers::TabPartition::Shared => Some(Arc::clone(&self.shared)),
            account => self.account(account).interceptor.clone(),
        }
    }

    /// The worker store of `partition` — what a page runtime registers its
    /// Service Workers in.
    pub(crate) fn workers_for(
        &self,
        partition: crate::tabs::containers::TabPartition,
    ) -> lumen_core::ext::SwWorkerStore {
        match partition {
            crate::tabs::containers::TabPartition::Shared => Arc::clone(&self.shared_workers),
            account => Arc::clone(&self.account(account).workers),
        }
    }

    /// The worker store of every partition opened so far, the shared one
    /// first — for window-wide maintenance such as "clear site data".
    pub(crate) fn all_workers(&self) -> Vec<lumen_core::ext::SwWorkerStore> {
        let mut stores = vec![Arc::clone(&self.shared_workers)];
        if let Ok(accounts) = self.accounts.lock() {
            stores.extend(accounts.values().map(|a| Arc::clone(&a.workers)));
        }
        stores
    }
}

/// Read the session's SW interceptors, if any were installed.
pub(crate) fn sw_fetch_interceptors() -> Option<&'static SwInterceptors> {
    SW_FETCH_INTERCEPTORS.get()
}

/// What a `href` resolved to: a path to read off disk, or a URL to fetch.
///
/// `Debug` so a test that got the wrong variant can name what it got — the
/// BUG-440 cases differ only in which variant they land on, and an assertion
/// that can only say "expected File" is one bisect step short of useful.
#[derive(Debug)]
pub(crate) enum ResolvedResource {
    File(PathBuf),
    Url(String),
}
