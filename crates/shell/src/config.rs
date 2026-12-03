//! Fingerprint profile configuration (9F.1).
//!
//! Lets the user pin the browser's anti-fingerprinting surface to a fixed set
//! of values via a small TOML file, so every page sees a consistent, chosen
//! identity instead of the engine defaults.
//!
//! Path (resolved by [`config_path`]): `<exe_dir>/data/fingerprint.toml`
//! (portable browser-data folder, see BUG-238).
//!
//! The file is a flat `key = value` subset of TOML (no tables/arrays). Unknown
//! keys are ignored; malformed values fall back to the profile default. Example:
//!
//! ```toml
//! # <exe_dir>/data/fingerprint.toml
//! http_profile        = "chrome"        # chrome|firefox|safari|edge|tor|lumen|strict
//! tls_profile         = "standard"      # standard|strict|tor (default: derived from http_profile)
//! screen_width        = 1920
//! screen_height       = 1080
//! color_depth         = 24
//! timezone_offset     = 0               # absent = host zone (BUG-1617); 0 = every Date/Intl API in UTC; other = getTimezoneOffset() only
//! hardware_concurrency = 8
//! device_memory       = 8
//! platform            = "Win32"
//! languages           = "en-US,en"      # comma-separated; first entry = navigator.language; also the Accept-Language list. Absent = OS language list (Anonymous and Tor: en-US,en)
//! doh_url             = "https://cloudflare-dns.com/dns-query"  # DNS over HTTPS resolver (optional)
//! http3               = true            # HTTP/3 (QUIC) via Alt-Svc discovery (default: false)
//! identity            = "chrome_lumen"   # chrome_lumen|chrome_unbranded (env LUMEN_IDENTITY wins; default chrome_lumen)
//! ```
//!
//! `identity = "chrome_lumen"` (the default) appends the `Lumen/x.y` token to
//! the User-Agent of the `chrome`/`strict` profiles in every layer (HTTP,
//! `navigator.*`, Client Hints brand) and changes nothing else;
//! `chrome_unbranded` removes both the token and the brand — the A/B knob of
//! ADR-034 §1.
//!
//! Applied at startup: [`FingerprintProfile::install_navigator`] pushes the
//! navigator/screen/timezone values into the process-global JS profile, and
//! [`FingerprintProfile::apply_http`] stamps the HTTP/TLS fingerprint onto an
//! [`HttpClient`].

use lumen_core::url::Url;
use lumen_core::IdentityVariant;
use lumen_network::{
    DiskHttpCache, HttpCache, HttpCacheBackend, HttpClient, HttpProfile, Socks5Proxy, TlsProfile,
};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Process-global fingerprint profile, loaded once at startup.
///
/// Set via [`init_global`]; read via [`global`]. Falls back to
/// [`FingerprintProfile::default`] when never initialised (e.g. in tests).
static GLOBAL: OnceLock<FingerprintProfile> = OnceLock::new();

/// Install the process-global fingerprint profile. Idempotent: the first call
/// wins, subsequent calls are ignored (returns whether this call set it).
///
/// BUG-1210: a second call used to be a silent no-op — e.g. `--proxy`/`--tor`
/// cloning the already-installed profile, mutating the clone, and calling this
/// again, which never took effect. Callers must fold every CLI override into
/// the profile *before* the single call that installs it; a repeat call here
/// is now a bug, flagged loudly in debug builds instead of failing silently.
pub fn init_global(profile: FingerprintProfile) -> bool {
    // ADR-034: the User-Agent token is read by the HTTP header builders and the
    // JS identity, so it must be selected before the first request is built.
    let identity = profile.identity;
    let set = GLOBAL.set(profile).is_ok();
    if set {
        lumen_core::set_identity_variant(identity);
    }
    debug_assert!(
        set,
        "config::init_global вызван повторно — OnceLock уже занят, профиль отброшен молча (BUG-1210)"
    );
    set
}

/// Return the process-global fingerprint profile, or the default if unset.
#[must_use]
pub fn global() -> &'static FingerprintProfile {
    GLOBAL.get_or_init(FingerprintProfile::default)
}

/// Process-global cross-navigation HTTP cache (RFC 7234), shared by every
/// [`HttpClient`] built through [`FingerprintProfile::apply_http`].
///
/// Initialised lazily on first use:
/// - normal session → [`DiskHttpCache`] at `<exe_dir>/data/cache/http_cache.db`
///   (browser-folder storage policy; survives restarts, gives warm-cache speedups
///   on repeat visits);
/// - `no_persistent_state` / Tor → in-memory [`HttpCache`] only, discarded at exit
///   (no cached responses written to disk).
///
/// `None` means caching is disabled (disk DB could not be opened); requests then
/// behave as before — always fetched from the network.
static HTTP_CACHE: OnceLock<Option<Arc<dyn HttpCacheBackend>>> = OnceLock::new();

/// Hard reload (Ctrl+F5 / Shift+F5): the next navigation is loaded around the
/// HTTP cache. `NEXT` is armed by the user action, `ACTIVE` is what that
/// navigation's clients read ([`FingerprintProfile::apply_http`]); the next
/// navigation start overwrites it, so an ordinary load never inherits it.
/// Process-wide on purpose: a page's subresource clients are built on many
/// threads and none of them knows which navigation asked.
static HARD_RELOAD_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HARD_RELOAD_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Arm the hard-reload mode for the navigation that starts next.
pub fn request_hard_reload() {
    HARD_RELOAD_NEXT.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// A navigation starts: the armed hard-reload request (if any) becomes its mode.
pub fn begin_navigation_cache_mode() {
    use std::sync::atomic::Ordering::SeqCst;
    HARD_RELOAD_ACTIVE.store(HARD_RELOAD_NEXT.swap(false, SeqCst), SeqCst);
}

/// Whether the current navigation bypasses the HTTP cache.
#[must_use]
pub fn hard_reload_active() -> bool {
    HARD_RELOAD_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

/// Lazily build (once) and return the shared HTTP cache for this session.
///
/// `private` selects an in-memory cache (nothing written to disk) instead of the
/// persistent on-disk SQLite cache. The choice is made on the first call and
/// frozen for the process lifetime (the privacy mode is fixed at startup).
fn shared_http_cache(private: bool) -> Option<Arc<dyn HttpCacheBackend>> {
    HTTP_CACHE.get_or_init(|| build_http_cache(private)).clone()
}

/// UX-PARTITION: delete every cached response whose URL belongs to `site`.
/// Returns 0 when the shared cache has not been created yet (nothing cached).
/// Covers every account's entries too (PRISM-1): their keys keep the URL.
pub fn clear_http_cache_site(site: &lumen_storage::PartitionKey) -> usize {
    HTTP_CACHE
        .get()
        .and_then(Option::as_ref)
        .map_or(0, |cache| cache.clear_matching(&|url| site.matches(url)))
}

/// The session's HTTP cache as seen from tab partition `partition` (PRISM-1):
/// the shared partition uses it as is (`None` — the client keeps what
/// [`Config::apply_http`] gave it), an account gets the very same cache behind
/// a key suffix of its own.
///
/// A response stored under one account's cookies — a `private` page, a
/// personalised API answer — must never answer another account's or a shared
/// request for the same URL, and `Vary` is not honoured here, so the key
/// carries the account instead. The suffix is a reserved query parameter: a
/// fragment would not do (both caches strip it from the key), and a query keeps
/// the host where [`clear_http_cache_site`] looks for it.
fn http_cache_for(partition: crate::tabs::containers::TabPartition) -> Option<Arc<dyn HttpCacheBackend>> {
    let param = match partition {
        crate::tabs::containers::TabPartition::Shared => return None,
        account => format!("__lumen_partition={}", account.key()),
    };
    let inner = HTTP_CACHE.get().and_then(Option::as_ref)?;
    Some(Arc::new(AccountHttpCache { inner: Arc::clone(inner), param }) as Arc<dyn HttpCacheBackend>)
}

/// The session cache under one account's key suffix — see [`http_cache_for`].
struct AccountHttpCache {
    inner: Arc<dyn HttpCacheBackend>,
    param: String,
}

impl AccountHttpCache {
    fn key(&self, url: &str) -> String {
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}{}", self.param)
    }
}

impl HttpCacheBackend for AccountHttpCache {
    fn get(&self, url: &str) -> Option<lumen_network::http_cache::CacheEntrySnapshot> {
        self.inner.get(&self.key(url))
    }

    fn store(&self, url: &str, status: u16, body: Vec<u8>, headers: &[(String, String)]) {
        self.inner.store(&self.key(url), status, body, headers);
    }

    fn revalidate(&self, url: &str, headers_304: &[(String, String)]) {
        self.inner.revalidate(&self.key(url), headers_304);
    }

    /// Account keys keep their URL, so one site match reaches every partition.
    fn clear_matching(&self, matches: &dyn Fn(&str) -> bool) -> usize {
        self.inner.clear_matching(matches)
    }

    fn remove(&self, url: &str) {
        self.inner.remove(&self.key(url));
    }
}

/// Construct the HTTP cache backend for the requested privacy mode (no global
/// state). Split out from [`shared_http_cache`] so it can be unit-tested without
/// freezing the process-global `OnceLock`.
fn build_http_cache(private: bool) -> Option<Arc<dyn HttpCacheBackend>> {
    if private {
        // Private / Tor session: cache in RAM only, never touch disk.
        return Some(Arc::new(HttpCache::new()) as Arc<dyn HttpCacheBackend>);
    }
    let path = crate::adblock::browser_data_dir()
        .join("cache")
        .join("http_cache.db");
    match DiskHttpCache::new(&path) {
        Ok(cache) => Some(Arc::new(cache) as Arc<dyn HttpCacheBackend>),
        Err(e) => {
            eprintln!(
                "http-cache: cannot open {} ({e}); HTTP caching disabled",
                path.display()
            );
            None
        }
    }
}

/// Initialise the ad-block subsystem and install the process-global filter.
///
/// Opens the persistent `AdblockStore` (`<exe_dir>/data/adblock/adblock.db`),
/// seeds the default subscriptions (EasyList + EasyPrivacy) on first run, then
/// loads any cached list bodies from disk, merges + parses them, and installs
/// the result via `lumen_network::install_global_adblock_filter`. On a cold
/// first run (no bodies downloaded yet) it falls back to the binary-embedded
/// `DefaultFilterList` so blocking works immediately.
///
/// The returned [`AdblockStore`] handle is passed to the background refresh
/// thread (see `main.rs`) which performs conditional GETs and hot-swaps the
/// filter when a list changes. The filter is consulted by every `HttpClient`
/// request on every fetch path; the per-tab checkbox flips it via
/// `lumen_network::install_shield_decisions`. Left disabled here to match
/// the default `TabEntry::adblock = false` of the initial tab — subscriptions
/// are still loaded and installed so the filter is ready the moment the user
/// opts in.
#[must_use]
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn init_adblock() -> std::sync::Arc<lumen_storage::adblock::AdblockStore> {
    use lumen_storage::adblock::AdblockStore;

    crate::adblock::ensure_dirs();
    let store = match AdblockStore::open(crate::adblock::db_path()) {
        Ok(s) => std::sync::Arc::new(s),
        Err(e) => {
            // Persistent store unavailable — fall back to in-memory + bundled list.
            eprintln!("adblock: cannot open store ({e}); using in-memory defaults");
            std::sync::Arc::new(
                AdblockStore::open_in_memory().expect("in-memory sqlite always opens"),
            )
        }
    };
    if let Err(e) = store.seed_defaults_if_empty(&crate::adblock::default_subscriptions()) {
        eprintln!("adblock: seeding defaults failed: {e}");
    }
    let count = crate::adblock::load_and_install(&store);
    eprintln!("adblock: filter installed ({count} rules)");
    lumen_network::install_shield_decisions(false, &[]);
    store
}

/// User-configurable fingerprint identity (9F.1).
///
/// Fields with `None` (TLS) or carrying the [`Default`] navigator values mean
/// "use the engine default". Built from `fingerprint.toml` via [`parse`], or
/// [`FingerprintProfile::default`] when no config file is present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FingerprintProfile {
    /// HTTP layer fingerprint (header order/casing, H2 SETTINGS, Client Hints).
    /// Defaults to [`HttpProfile::Chrome`].
    pub http_profile: HttpProfile,
    /// TLS ClientHello fingerprint. `None` derives it from `http_profile` via
    /// `lumen_network::http_to_tls_profile`; `Some` overrides explicitly.
    pub tls_profile: Option<TlsProfile>,
    /// `navigator.hardwareConcurrency` — reported logical CPU count.
    pub hardware_concurrency: u32,
    /// `navigator.deviceMemory` — reported RAM in GiB.
    pub device_memory: u32,
    /// `navigator.platform` — UA platform string.
    pub platform: String,
    /// `navigator.languages` (ordered); first entry is `navigator.language`.
    pub languages: Vec<String>,
    /// `true` when `languages` was set by the `languages` key of
    /// `fingerprint.toml`: an explicit choice wins over the OS list in every
    /// profile except Tor.
    pub languages_explicit: bool,
    /// `noise_exceptions` of `fingerprint.toml`: extra hosts (and their
    /// sub-domains) where canvas / audio fingerprint noise is switched off, on
    /// top of the built-in checks / banks / state services list.
    pub noise_exceptions: Vec<String>,
    /// The OS language list (expanded, see [`lumen_network::http::expand_language_list`]),
    /// filled once at startup by [`use_os_languages`](Self::use_os_languages).
    /// Empty — the OS list is not in use and `languages` stays authoritative.
    pub os_languages: Vec<String>,
    /// `screen.width` / `screen.availWidth` in CSS pixels.
    pub screen_width: u32,
    /// `screen.height` / `screen.availHeight` in CSS pixels.
    pub screen_height: u32,
    /// `screen.colorDepth` / `screen.pixelDepth` in bits.
    pub color_depth: u32,
    /// Time-zone normalisation in minutes (+ = behind UTC); `None` keeps the host
    /// zone (BUG-1617). See [`lumen_js::NavigatorProfile::timezone_offset`].
    pub timezone_offset: Option<i32>,
    /// DNS over HTTPS resolver URL. `None` disables DoH; falls back to system DNS.
    /// Example: `https://cloudflare-dns.com/dns-query`.
    pub doh_url: Option<String>,
    /// HTTP proxy URL. `None` means no proxy; goes directly to target.
    /// Example: `http://proxy.local:3128` or `http://user:pass@proxy.local:8080`.
    pub proxy: Option<String>,
    /// SOCKS5 proxy URL for tunnelling all connections (RFC 1928).
    /// Format: `socks5://[user:pass@]host:port`.
    /// `None` with `http_profile = TorBrowser` auto-wires `socks5://127.0.0.1:9050`
    /// (local Tor daemon default); set explicitly to override the address or
    /// to use SOCKS5 without the TorBrowser HTTP fingerprint.
    pub socks5_proxy: Option<String>,
    /// When `true`, no cookies, localStorage, or session data are written to
    /// disk.  All storage is in-memory and discarded when the session ends.
    /// Automatically `true` when `http_profile = TorBrowser` and not
    /// overridden explicitly.
    pub no_persistent_state: bool,
    /// Enable the HTTP/3 (QUIC) dispatch path (RFC 9114 / RFC 7838).
    /// Off by default: every request goes over H2 / H1.1. When `true`,
    /// [`apply_http`](Self::apply_http) builds the client with
    /// `HttpClient::with_http3()`: https responses are scanned for
    /// `Alt-Svc: h3` advertisements and a request to an origin with a fresh
    /// cached `h3` alternative takes the QUIC leg before any TCP work, with a
    /// transparent fallback to H2 / H1.1 on failure.
    pub http3: bool,
    /// Chromium-grammar identity variant (token or not). Applies to the
    /// `chrome`/`strict` HTTP profiles only; Edge, Firefox, Safari, Tor and
    /// Lumen keep their own User-Agent.
    pub identity: IdentityVariant,
}

impl Default for FingerprintProfile {
    fn default() -> Self {
        // Defaults mirror lumen_js::NavigatorProfile::default() and the
        // HttpClient default profile, so an absent config changes nothing.
        Self {
            http_profile: HttpProfile::Chrome,
            tls_profile: None,
            // Как у Chrome — реальное число логических ядер, а не фиксированная
            // двойка (BUG-1835). `NavigatorProfile::default` считает так же.
            hardware_concurrency: std::thread::available_parallelism()
                .map_or(2, |n| n.get() as u32),
            device_memory: 8,
            platform: "Win32".to_string(),
            languages: vec!["en-US".to_string(), "en".to_string()],
            languages_explicit: false,
            noise_exceptions: Vec::new(),
            os_languages: Vec::new(),
            screen_width: 1920,
            screen_height: 1080,
            color_depth: 24,
            timezone_offset: None,
            doh_url: None,
            proxy: None,
            socks5_proxy: None,
            no_persistent_state: false,
            http3: false,
            identity: IdentityVariant::default(),
        }
    }
}

impl FingerprintProfile {
    /// Let `LUMEN_IDENTITY` (`chrome_unbranded` | `chrome_lumen`) override the
    /// `identity` key — the knob `perf_audit.py --env LUMEN_IDENTITY=…` turns for
    /// the A/B run, without editing `fingerprint.toml`. An unset, empty or
    /// unknown value leaves the profile as loaded.
    pub fn apply_identity_env(&mut self, env_value: Option<&str>) {
        if let Some(v) = env_value.and_then(IdentityVariant::parse) {
            self.identity = v;
        }
    }

    /// Resolve the effective TLS profile: explicit override, else derived from
    /// the HTTP profile.
    #[must_use]
    pub fn effective_tls_profile(&self) -> TlsProfile {
        self.tls_profile
            .unwrap_or_else(|| lumen_network::http_to_tls_profile(self.http_profile))
    }

    /// Build the JS-side [`lumen_js::NavigatorProfile`] from this config.
    ///
    /// When `http_profile == TorBrowser`, screen is pinned to 1000×900 and
    /// `platform` to `"Win32"` to match the Tor Browser uniform fingerprint
    /// (anti-fingerprinting via population uniformity, TB §10.3).
    #[cfg(all(feature = "v8", test))]
    #[must_use]
    pub fn navigator_profile(&self) -> lumen_js::NavigatorProfile {
        self.navigator_profile_for(false)
    }

    /// Fill the OS language list. Skipped by the caller for automation and Tor
    /// sessions, which keep the deterministic `en-US` default.
    pub fn use_os_languages(&mut self) {
        self.os_languages = lumen_network::http::expand_language_list(crate::os_locale::preferred_languages());
    }

    /// The one ordered language list behind both `Accept-Language` and
    /// `navigator.languages`, so the two can never disagree:
    /// - Tor Browser — `en-US, en`, always;
    /// - an explicit `languages` key of `fingerprint.toml` — verbatim;
    /// - a profile in crowd-identity mode (Anonymous, Guest) — `en-US, en`, the
    ///   shared "crowd" value;
    /// - otherwise the OS list, falling back to the built-in default.
    #[must_use]
    pub fn effective_languages(&self, crowd: bool) -> Vec<String> {
        let crowd_languages = || vec!["en-US".to_string(), "en".to_string()];
        if self.http_profile == HttpProfile::TorBrowser {
            return crowd_languages();
        }
        if self.languages_explicit {
            return self.languages.clone();
        }
        if crowd {
            return crowd_languages();
        }
        if self.os_languages.is_empty() {
            return self.languages.clone();
        }
        self.os_languages.clone()
    }

    /// Push the `Accept-Language` for the active browser profile into the
    /// network layer (every protocol and every thread read the same value).
    pub fn install_accept_language(&self, crowd: bool) {
        let header = lumen_network::http::accept_language_header(&self.effective_languages(crowd));
        lumen_network::http::set_global_accept_language(Some(header));
    }

    /// [`navigator_profile`](Self::navigator_profile) for the active browser
    /// profile (`crowd` — the profile's identity mode is "crowd":
    /// `en-US` + UTC, see `panels::profile_menu::IdentityMode`).
    #[cfg(feature = "v8")]
    #[must_use]
    pub fn navigator_profile_for(&self, crowd: bool) -> lumen_js::NavigatorProfile {
        let is_tor = self.http_profile == HttpProfile::TorBrowser;
        lumen_js::NavigatorProfile {
            hardware_concurrency: self.hardware_concurrency,
            device_memory: self.device_memory,
            // Tor Browser always reports "Win32" regardless of actual OS.
            platform: if is_tor { "Win32".to_string() } else { self.platform.clone() },
            // Same list as `Accept-Language`; Tor Browser pins it to en-US.
            languages: self.effective_languages(crowd),
            // Tor Browser letterboxes viewport; screen reports 1000×900 default.
            screen_width: if is_tor { 1000 } else { self.screen_width },
            screen_height: if is_tor { 900 } else { self.screen_height },
            color_depth: self.color_depth,
            // COMPAT-PRIVACY-UNBREAK-PROFILE: UTC in the crowd mode, like the
            // language an explicit `timezone_offset` key of `fingerprint.toml` wins.
            timezone_offset: if is_tor { Some(0) } else { self.timezone_offset.or(crowd.then_some(0)) },
        }
    }

    /// Install the canvas / audio noise policy of the active browser profile
    /// (COMPAT-PRIVACY-UNBREAK-NOISE): a stable secret derived from the
    /// installation secret and `profile_id` for a persistent profile, none
    /// (a fresh secret per run) for Anonymous, Tor and an unknown profile; plus
    /// the `noise_exceptions` hosts. Call after the active profile changed and
    /// once at startup.
    #[cfg(feature = "v8")]
    pub fn install_noise(&self, anonymous: bool, profile_id: Option<i64>) {
        let stable = !anonymous && self.http_profile != HttpProfile::TorBrowser;
        let secret = match profile_id {
            Some(id) if stable => Some(crate::noise_secret::derive(
                &crate::noise_secret::installation_secret(),
                &id.to_string(),
            )),
            _ => None,
        };
        lumen_js::set_noise_secret(secret);
        lumen_js::set_noise_exceptions(&self.noise_exceptions);
    }

    /// Install the navigator/screen/timezone values into the process-global JS
    /// profile. Must be called once at startup, before any page loads.
    ///
    /// Also mirrors the network layer's Global Privacy Control decision onto the
    /// JS side (BUG-397): `navigator.globalPrivacyControl` is derived from the
    /// same `http_profile` predicate that decides whether `Sec-GPC: 1` goes out,
    /// so the two can never contradict each other. There is no separate toggle —
    /// GPC is on exactly for `http_profile = "strict" | "lumen"`.
    #[cfg(feature = "v8")]
    pub fn install_navigator(&self) {
        self.install_navigator_for(false);
    }

    /// [`install_navigator`](Self::install_navigator) for the active browser
    /// profile; also (re)installs `Accept-Language` from the same language
    /// list. Called again when the active profile changes, so the next page
    /// and the next request already carry the new locale and time zone.
    #[cfg(feature = "v8")]
    pub fn install_navigator_for(&self, crowd: bool) {
        self.install_accept_language(crowd);
        lumen_js::set_navigator_profile(self.navigator_profile_for(crowd));
        // BUG-1614: the JS-visible name of the browser comes from the very
        // User-Agent the HTTP profile sends, so the layers cannot disagree.
        lumen_js::set_identity(lumen_core::Identity::from_user_agent(
            lumen_network::http::profile_user_agent(self.http_profile),
        ));
        lumen_js::set_global_privacy_control(lumen_network::sends_global_privacy_control(
            self.http_profile,
        ));
    }

    /// Stamp the HTTP and TLS fingerprint onto an [`HttpClient`] builder, and
    /// wire the process-wide providers every production client must share:
    /// HSTS enforcement, DoH resolver, proxies and the HTTP cache.
    ///
    /// Every `HttpClient` the shell builds must go through here — a client that
    /// skips it silently opts out of all of the above (BUG-402).
    /// [`Self::apply_http`] for a request made on behalf of tab partition
    /// `partition` (PRISM-1): in an account the HTTP cache is keyed by that
    /// account as well — see [`http_cache_for`].
    #[must_use]
    pub fn apply_http_in_partition(
        &self,
        client: HttpClient,
        partition: crate::tabs::containers::TabPartition,
    ) -> HttpClient {
        let client = self.apply_http(client);
        match http_cache_for(partition) {
            Some(cache) => client.with_http_cache(cache),
            None => client,
        }
    }

    #[must_use]
    pub fn apply_http(&self, mut client: HttpClient) -> HttpClient {
        client = client
            .with_fingerprint_profile(self.http_profile)
            .with_tls_profile(self.effective_tls_profile());

        // Приватный режим (Tor / no_persistent_state) для всего, что иначе
        // легло бы на диск: HSTS-store ниже и HTTP-кэш в конце.
        let private = self.no_persistent_state || self.http_profile == HttpProfile::TorBrowser;

        // Wire HSTS enforcement (RFC 6797). Без этого http→https upgrade не
        // выполняется вообще — ни по выученной policy, ни по встроенному
        // preload-листу, — и downgrade-атака (MITM понижает https до http)
        // работает против браузера в полный рост (BUG-402). Store общий на
        // процесс: одна политика для навигации, subresource-fetch, загрузок и
        // медиа, иначе один и тот же хост апгрейдился бы через раз.
        if let Some(hsts) = lumen_storage::shared_hsts_store(private) {
            client = client.with_hsts(hsts);
        }

        // Opt into the HTTP/3 (QUIC) dispatch path. Off by default — the
        // absent handle keeps the fetch path from touching the Alt-Svc cache
        // at all (see HttpClient::h3_alt_svc).
        if self.http3 {
            client = client.with_http3();
        }

        // Wire DoH resolver if configured
        if let Some(doh_url) = &self.doh_url
            && let Ok(endpoint) = Url::parse(doh_url)
        {
            let bootstrap_client = std::sync::Arc::new(
                HttpClient::new()
                    .with_fingerprint_profile(self.http_profile)
                    .with_tls_profile(self.effective_tls_profile()),
            );
            let doh_resolver = std::sync::Arc::new(
                lumen_network::DohResolver::new(endpoint, bootstrap_client),
            );
            let cached = std::sync::Arc::new(
                lumen_network::CachedDnsResolver::new(doh_resolver),
            );
            client = client.with_dns_resolver(cached);
        }

        // HTTP-AUTH-LIVE-1: единый процесс-глобальный провайдер credentials —
        // одной точкой накрывает навигацию, подресурсы, JS-fetch и медиа.
        // Кэш в памяти по (origin, realm, scheme); без живого окна UI не
        // зарегистрирован и 401 пробрасывается как до задачи.
        client = client.with_credentials(crate::auth_provider::shared());

        client = self.apply_proxies(client);

        // Wire the shared cross-navigation HTTP cache (RFC 7234). One cache is
        // shared by every client via `Arc`, so subresources fetched on one
        // navigation are served from cache (or revalidated with 304) on the next
        // — including repeat visits to the same site. Tor / private sessions get
        // an in-memory cache that never persists to disk.
        if let Some(cache) = shared_http_cache(private) {
            client = client.with_http_cache(cache).with_cache_bypass(hard_reload_active());
        }

        // PERF-13: process-wide connection pools, so an HTTP/2 origin keeps
        // one multiplexed connection across navigations and subresource
        // batches instead of a handshake per client. The route string holds
        // everything that makes connections non-interchangeable; the caller
        // narrows it to the document's site with `with_connection_site`.
        // Not behind an HTTP proxy: there the pooled HTTP/1.1 key is the
        // proxy itself, and a CONNECT tunnel to one origin must never be
        // handed to a request for another.
        if self.proxy.is_none() {
            let route = format!(
                "{private}|{:?}|{:?}|{:?}|{:?}",
                self.http_profile,
                self.effective_tls_profile(),
                self.socks5_proxy,
                self.doh_url,
            );
            client = client.with_shared_connection_pools(&route);
        }

        client
    }

    /// Wire only the configured HTTP / SOCKS5 proxies into `client` (and switch off
    /// AIA downloads when one is set). Used by [`apply_http`](Self::apply_http) and by
    /// headless sessions that build their own client (BUG-1635).
    #[must_use]
    pub fn apply_proxies(&self, mut client: HttpClient) -> HttpClient {
        // Wire HTTP proxy if configured
        if let Some(proxy_str) = &self.proxy
            && let Some(proxy) = parse_http_proxy(proxy_str)
        {
            client = client.with_proxy(std::sync::Arc::new(proxy));
        }

        // Wire SOCKS5 proxy.
        // Explicit `socks5_proxy` field takes precedence; otherwise, when the
        // TorBrowser HTTP profile is active, auto-wire to the local Tor daemon
        // at 127.0.0.1:9050 (the standard Tor socks5 port).
        if let Some(s5) = self.effective_socks5_proxy() {
            client = client.with_socks5_proxy(std::sync::Arc::new(s5));
        }

        // COMPAT-TRUST-AIA: downloading a missing intermediate is a direct
        // connection, which a proxy or Tor user must not get behind their back.
        // Only ever switched off here: a later client built without a proxy
        // (another profile) must not turn it back on for this process.
        if self.proxy.is_some() || self.effective_socks5_proxy().is_some() {
            lumen_network::tls::aia::set_enabled(false);
        }
        client
    }

    /// Resolve the effective SOCKS5 proxy: explicit override first, then
    /// auto-detect for TorBrowser profile.
    ///
    /// Returns `None` when no SOCKS5 tunnel should be used.
    #[must_use]
    pub fn effective_socks5_proxy(&self) -> Option<Socks5Proxy> {
        if let Some(s5_str) = &self.socks5_proxy {
            return parse_socks5_proxy(s5_str);
        }
        // Auto-wire for TorBrowser: connect through local Tor daemon.
        if self.http_profile == HttpProfile::TorBrowser {
            return Some(Socks5Proxy::new("127.0.0.1", 9050));
        }
        None
    }
}

/// Connection-pool partition of a document at `url`: its registrable domain
/// (eTLD+1), or the bare host for IPs/localhost. Passed to
/// `HttpClient::with_connection_site` so pooled connections are never shared
/// between unrelated top-level sites (PERF-13).
#[must_use]
pub fn connection_site(url: &lumen_core::url::Url) -> String {
    use lumen_core::ext::PublicSuffixList;
    let host = url.host_ascii_normalized();
    // The PSL treats `127.0.0.1` as a name and returns `0.1`; an IP literal is
    // its own site (BUG-1616: the same value is the site-for-cookies).
    if host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok() {
        return host.to_owned();
    }
    lumen_storage::PslProvider::new()
        .registrable_domain(host)
        .unwrap_or(host)
        .to_owned()
}

/// Presets «напрямую» (COMPAT-NOPROXY): registrable domains of sites known to
/// refuse foreign IPs / VPN exit nodes (банки, Госуслуги, маркетплейсы). The
/// popover button adds them to the persisted no-proxy rule list in bulk.
pub const NO_PROXY_PRESETS: &[&str] = &[
    "gosuslugi.ru",
    "nalog.ru",
    "mos.ru",
    "sberbank.ru",
    "vtb.ru",
    "tbank.ru",
    "alfabank.ru",
    "rzd.ru",
    "ozon.ru",
    "wildberries.ru",
];

/// Whether the «этот сайт без прокси» rule is meaningful in this process
/// (COMPAT-NOPROXY): some proxy is configured and this is not the Tor profile —
/// в Tor-профиле правило недоступно, окно не показывает ни одной из его кнопок.
#[must_use]
pub fn no_proxy_rule_available() -> bool {
    let g = global();
    g.http_profile != HttpProfile::TorBrowser && (g.proxy.is_some() || g.socks5_proxy.is_some())
}

/// Resolve the path to the portable `fingerprint.toml`.
///
/// Path: `<exe_dir>/data/fingerprint.toml` via [`crate::adblock::browser_data_dir`]
/// — the project's portable-data convention (user decision 2026-06-16: keep all
/// browser state in the browser folder, never in OS dirs like `%APPDATA%` /
/// `~/.config`). See BUG-238.
///
/// Always returns `Some` (the portable path is derived from the executable
/// location, with a `./data` fallback); the `Option` is kept for API stability
/// with existing callers.
#[must_use]
pub fn config_path() -> Option<PathBuf> {
    Some(crate::adblock::browser_data_dir().join("fingerprint.toml"))
}

/// Load and parse the fingerprint profile from the default config path.
///
/// Returns `None` when the file does not exist or cannot be read; returns
/// `Some` (with defaults for any missing/invalid keys) when a file is present.
#[must_use]
pub fn load() -> Option<FingerprintProfile> {
    let path = config_path()?;
    let contents = std::fs::read_to_string(&path).ok()?;
    Some(parse(&contents))
}

/// Rewrite the `http3` key in the portable `fingerprint.toml`, preserving every
/// other line verbatim. Creates the file (and its parent directory) if absent.
///
/// Used by the settings panel's Network section. [`FingerprintProfile`] is
/// loaded once into a process-global [`OnceLock`] at startup ([`global`]), so
/// this only takes effect on the next launch — the caller is responsible for
/// surfacing a "restart required" hint.
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn set_http3(enabled: bool) -> std::io::Result<()> {
    let path = config_path().expect("config_path always returns Some");
    set_http3_at(&path, enabled)
}

/// Path-parameterised implementation of [`set_http3`] (unit-testable without
/// touching the real portable config file).
fn set_http3_at(path: &std::path::Path, enabled: bool) -> std::io::Result<()> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<&str> = existing
        .lines()
        .filter(|line| {
            let trimmed = strip_comment(line).trim();
            match trimmed.split_once('=') {
                Some((key, _)) => key.trim() != "http3",
                None => true,
            }
        })
        .collect();
    let http3_line = format!("http3 = {enabled}");
    lines.push(&http3_line);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, lines.join("\n") + "\n")
}

/// Parse a flat `key = value` TOML subset into a [`FingerprintProfile`].
///
/// Comments (`#` to end of line) and blank lines are skipped. Values may be
/// optionally quoted (`"..."` or `'...'`). Unknown keys are ignored; invalid
/// values for a known key leave that field at its default.
#[must_use]
pub fn parse(contents: &str) -> FingerprintProfile {
    let mut p = FingerprintProfile::default();
    for raw_line in contents.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = unquote(value.trim());
        apply_key(&mut p, key, value);
    }
    p
}

/// Drop a trailing `#` comment, ignoring `#` inside quoted strings.
fn strip_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Strip a single matching pair of surrounding quotes, if present.
fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

/// Apply a single parsed `key`/`value` pair, ignoring unknown keys and leaving
/// the field unchanged on a parse error.
fn apply_key(p: &mut FingerprintProfile, key: &str, value: &str) {
    match key {
        "http_profile" => {
            if let Some(profile) = parse_http_profile(value) {
                p.http_profile = profile;
            }
        }
        "tls_profile" => {
            if let Some(profile) = parse_tls_profile(value) {
                p.tls_profile = Some(profile);
            }
        }
        "hardware_concurrency" => {
            if let Ok(v) = value.parse() {
                p.hardware_concurrency = v;
            }
        }
        "device_memory" => {
            if let Ok(v) = value.parse() {
                p.device_memory = v;
            }
        }
        "platform" if !value.is_empty() => {
            p.platform = value.to_string();
        }
        "languages" => {
            let langs: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if !langs.is_empty() {
                p.languages = langs;
                p.languages_explicit = true;
            }
        }
        "noise_exceptions" => {
            p.noise_exceptions = value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        "screen_width" => {
            if let Ok(v) = value.parse() {
                p.screen_width = v;
            }
        }
        "screen_height" => {
            if let Ok(v) = value.parse() {
                p.screen_height = v;
            }
        }
        "color_depth" => {
            if let Ok(v) = value.parse() {
                p.color_depth = v;
            }
        }
        "timezone_offset" => {
            if let Ok(v) = value.parse() {
                p.timezone_offset = Some(v);
            }
        }
        "doh_url" if !value.is_empty() => {
            p.doh_url = Some(value.to_string());
        }
        "proxy" if !value.is_empty() => {
            p.proxy = Some(value.to_string());
        }
        "socks5_proxy" | "socks5" if !value.is_empty() => {
            p.socks5_proxy = Some(value.to_string());
        }
        "no_persistent_state" => {
            p.no_persistent_state = matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
        }
        "http3" => {
            p.http3 = matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
        }
        "identity" => {
            if let Some(v) = IdentityVariant::parse(value) {
                p.identity = v;
            }
        }
        _ => {}
    }
}

/// Parse an `http_profile` value (case-insensitive) into an [`HttpProfile`].
fn parse_http_profile(value: &str) -> Option<HttpProfile> {
    match value.to_ascii_lowercase().as_str() {
        "chrome" => Some(HttpProfile::Chrome),
        "firefox" => Some(HttpProfile::Firefox),
        "safari" => Some(HttpProfile::Safari),
        "edge" => Some(HttpProfile::Edge),
        "tor" | "torbrowser" | "tor-browser" => Some(HttpProfile::TorBrowser),
        "lumen" => Some(HttpProfile::Lumen),
        "strict" => Some(HttpProfile::Strict),
        _ => None,
    }
}

/// Parse a `tls_profile` value (case-insensitive) into a [`TlsProfile`].
fn parse_tls_profile(value: &str) -> Option<TlsProfile> {
    match value.to_ascii_lowercase().as_str() {
        "standard" => Some(TlsProfile::Standard),
        "strict" => Some(TlsProfile::Strict),
        "tor" => Some(TlsProfile::Tor),
        _ => None,
    }
}

/// Parse HTTP proxy URL into an [`HttpProxy`] struct.
/// Format: `http://[user:pass@]host:port` or `https://[user:pass@]host:port` (both treated as plain HTTP).
fn parse_http_proxy(proxy_url: &str) -> Option<lumen_network::HttpProxy> {
    use lumen_network::HttpProxy;

    // Strip scheme (http:// or https://)
    let url_str = proxy_url
        .strip_prefix("http://")
        .or_else(|| proxy_url.strip_prefix("https://"))?;

    // Parse [user:pass@]host:port
    let (auth_part, host_port) = if let Some(at_idx) = url_str.rfind('@') {
        (&url_str[..at_idx], &url_str[at_idx + 1..])
    } else {
        ("", url_str)
    };

    // Parse host:port
    let (host, port_str) = host_port.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;

    let mut proxy = HttpProxy::new(host.to_string(), port);
    if !auth_part.is_empty()
        && let Some(colon_idx) = auth_part.find(':')
    {
        let user = &auth_part[..colon_idx];
        let pass = &auth_part[colon_idx + 1..];
        proxy = proxy.with_basic_auth(user, pass);
    }
    Some(proxy)
}

/// Parse a SOCKS5 proxy URL into a [`Socks5Proxy`] struct.
///
/// Format: `socks5://[user:pass@]host:port`
fn parse_socks5_proxy(proxy_url: &str) -> Option<Socks5Proxy> {

    let url_str = proxy_url.strip_prefix("socks5://")?;

    let (auth_part, host_port) = if let Some(at_idx) = url_str.rfind('@') {
        (&url_str[..at_idx], &url_str[at_idx + 1..])
    } else {
        ("", url_str)
    };

    let (host, port_str) = host_port.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;

    let mut proxy = Socks5Proxy::new(host, port);
    if !auth_part.is_empty()
        && let Some(colon_idx) = auth_part.find(':')
    {
        let user = &auth_part[..colon_idx];
        let pass = &auth_part[colon_idx + 1..];
        proxy = proxy.with_auth(user, pass);
    }
    Some(proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_engine_defaults() {
        let p = FingerprintProfile::default();
        assert_eq!(p.http_profile, HttpProfile::Chrome);
        assert_eq!(p.tls_profile, None);
        assert_eq!(p.effective_tls_profile(), TlsProfile::Standard);
        let expected_hc = std::thread::available_parallelism().map_or(2, |n| n.get() as u32);
        assert_eq!(p.hardware_concurrency, expected_hc);
        assert_eq!(p.device_memory, 8);
        assert_eq!(p.platform, "Win32");
        assert_eq!(p.languages, vec!["en-US".to_string(), "en".to_string()]);
        assert_eq!(p.screen_width, 1920);
        assert_eq!(p.screen_height, 1080);
        assert_eq!(p.color_depth, 24);
        assert_eq!(p.timezone_offset, None);
    }

    #[test]
    fn empty_config_is_default() {
        assert_eq!(parse(""), FingerprintProfile::default());
    }

    #[test]
    fn private_http_cache_is_in_memory_and_present() {
        // Private/Tor mode must yield a cache (so repeat fetches still hit it)
        // but it is the in-memory variant — nothing reaches disk.
        let cache = build_http_cache(true);
        assert!(cache.is_some(), "private session should still cache in RAM");
    }

    #[test]
    fn apply_http_wires_hsts() {
        // BUG-402: HSTS был полностью реализован и протестирован, но
        // `with_hsts` не звался ни из одной продакшн-фабрики — тест на сам
        // механизм этого не ловил в принципе. Здесь проверяется именно
        // проводка: клиент, собранный шелловской фабрикой, несёт store.
        //
        // Профиль — TorBrowser: он даёт `private = true`, поэтому и HSTS, и
        // HTTP-кэш процесса замораживаются в in-memory варианте и тест ничего
        // не пишет на диск. Единственный тест крейта, зовущий `apply_http`.
        let p = FingerprintProfile {
            http_profile: HttpProfile::TorBrowser,
            ..FingerprintProfile::default()
        };
        assert!(
            p.apply_http(HttpClient::new()).has_hsts(),
            "каждый продакшн-HttpClient шелла обязан нести HSTS-store"
        );
    }

    #[test]
    fn http_cache_is_shared_via_arc() {
        // Two clones of the same backend must point at one cache so a response
        // stored by one HttpClient is visible to every other.
        let cache = build_http_cache(true).expect("in-memory cache builds");
        let alias = Arc::clone(&cache);
        assert_eq!(Arc::strong_count(&cache), 2);
        drop(alias);
        assert_eq!(Arc::strong_count(&cache), 1);
    }

    #[test]
    fn identity_key_parses_and_env_wins() {
        assert_eq!(FingerprintProfile::default().identity, IdentityVariant::ChromeLumen);
        let mut p = parse("identity = \"chrome_unbranded\"\n");
        assert_eq!(p.identity, IdentityVariant::ChromeUnbranded);
        // Unknown key values and unknown / empty env values leave it alone.
        assert_eq!(parse("identity = \"firefox_win\"\n").identity, IdentityVariant::ChromeLumen);
        p.apply_identity_env(Some(""));
        p.apply_identity_env(Some("bogus"));
        p.apply_identity_env(None);
        assert_eq!(p.identity, IdentityVariant::ChromeUnbranded);
        p.apply_identity_env(Some("chrome_lumen"));
        assert_eq!(p.identity, IdentityVariant::ChromeLumen);
    }

    #[test]
    fn parses_full_config() {
        let cfg = r#"
            http_profile = "firefox"
            tls_profile = "strict"
            hardware_concurrency = 8
            device_memory = 16
            platform = "Linux x86_64"
            languages = "de-DE, de, en"
            screen_width = 2560
            screen_height = 1440
            color_depth = 30
            timezone_offset = -120
        "#;
        let p = parse(cfg);
        assert_eq!(p.http_profile, HttpProfile::Firefox);
        assert_eq!(p.tls_profile, Some(TlsProfile::Strict));
        assert_eq!(p.effective_tls_profile(), TlsProfile::Strict);
        assert_eq!(p.hardware_concurrency, 8);
        assert_eq!(p.device_memory, 16);
        assert_eq!(p.platform, "Linux x86_64");
        assert_eq!(
            p.languages,
            vec!["de-DE".to_string(), "de".to_string(), "en".to_string()]
        );
        assert_eq!(p.screen_width, 2560);
        assert_eq!(p.screen_height, 1440);
        assert_eq!(p.color_depth, 30);
        assert_eq!(p.timezone_offset, Some(-120));
    }

    #[test]
    fn comments_and_blank_lines_ignored() {
        let cfg = "# a comment\n\n  screen_width = 1366  # inline comment\n";
        let p = parse(cfg);
        assert_eq!(p.screen_width, 1366);
        // Untouched fields keep defaults.
        assert_eq!(p.screen_height, 1080);
    }

    #[test]
    fn hash_inside_quotes_is_not_a_comment() {
        let p = parse(r#"platform = "Win#32""#);
        assert_eq!(p.platform, "Win#32");
    }

    #[test]
    fn unquoted_values_work() {
        let p = parse("http_profile = edge\nscreen_width = 800\n");
        assert_eq!(p.http_profile, HttpProfile::Edge);
        assert_eq!(p.screen_width, 800);
    }

    #[test]
    fn single_quotes_stripped() {
        let p = parse("platform = 'MacIntel'");
        assert_eq!(p.platform, "MacIntel");
    }

    #[test]
    fn unknown_keys_ignored() {
        let p = parse("totally_unknown = 42\nscreen_width = 640\n");
        assert_eq!(p.screen_width, 640);
        assert_eq!(
            p,
            FingerprintProfile {
                screen_width: 640,
                ..Default::default()
            }
        );
    }

    #[test]
    fn invalid_value_keeps_default() {
        // Non-numeric width must not clobber the default.
        let p = parse("screen_width = not_a_number");
        assert_eq!(p.screen_width, 1920);
    }

    #[test]
    fn invalid_profile_keeps_default() {
        let p = parse("http_profile = netscape");
        assert_eq!(p.http_profile, HttpProfile::Chrome);
    }

    #[test]
    fn http_profile_case_insensitive() {
        assert_eq!(parse("http_profile = CHROME").http_profile, HttpProfile::Chrome);
        assert_eq!(
            parse("http_profile = Tor-Browser").http_profile,
            HttpProfile::TorBrowser
        );
    }

    #[test]
    fn tor_http_derives_tor_tls() {
        let p = parse("http_profile = tor");
        assert_eq!(p.http_profile, HttpProfile::TorBrowser);
        assert_eq!(p.effective_tls_profile(), TlsProfile::Tor);
    }

    #[test]
    fn explicit_tls_overrides_derived() {
        let p = parse("http_profile = tor\ntls_profile = standard\n");
        assert_eq!(p.effective_tls_profile(), TlsProfile::Standard);
    }

    #[test]
    fn empty_languages_keeps_default() {
        let p = parse("languages = ,, ,");
        assert_eq!(p.languages, vec!["en-US".to_string(), "en".to_string()]);
        assert!(!p.languages_explicit);
    }

    fn tags(v: &[&str]) -> Vec<String> {
        v.iter().map(|t| (*t).to_string()).collect()
    }

    fn with_os_ru(mut p: FingerprintProfile) -> FingerprintProfile {
        p.os_languages = lumen_network::http::expand_language_list(&tags(&["ru-RU", "en-US"]));
        p
    }

    /// Personal/Work follow the OS list; Anonymous presents the shared en-US.
    #[test]
    fn languages_follow_the_os_except_in_anonymous() {
        let p = with_os_ru(FingerprintProfile::default());
        assert_eq!(p.effective_languages(false), tags(&["ru-RU", "ru", "en-US", "en"]));
        assert_eq!(p.effective_languages(true), tags(&["en-US", "en"]));
        assert_eq!(
            lumen_network::http::accept_language_header(&p.effective_languages(false)),
            "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7"
        );
    }

    /// COMPAT-PRIVACY-UNBREAK-NOISE: `noise_exceptions` is a comma list.
    #[test]
    fn noise_exceptions_are_parsed() {
        assert!(FingerprintProfile::default().noise_exceptions.is_empty());
        let p = parse("noise_exceptions = bank.example, *.shop.test ,");
        assert_eq!(p.noise_exceptions, tags(&["bank.example", "*.shop.test"]));
    }

    /// Without the OS list (automation, unreadable system) nothing changes.
    #[test]
    fn languages_default_without_os_list() {
        let p = FingerprintProfile::default();
        assert_eq!(p.effective_languages(false), tags(&["en-US", "en"]));
    }

    /// `languages` in fingerprint.toml reaches both layers, in every profile
    /// but Tor — one list feeds `navigator.languages` and `Accept-Language`.
    #[test]
    fn explicit_languages_win_over_os_and_anonymous_but_not_tor() {
        let p = with_os_ru(parse("languages = de-DE, de"));
        assert!(p.languages_explicit);
        assert_eq!(p.effective_languages(false), tags(&["de-DE", "de"]));
        assert_eq!(p.effective_languages(true), tags(&["de-DE", "de"]));
        assert_eq!(
            lumen_network::http::accept_language_header(&p.effective_languages(false)),
            "de-DE,de;q=0.9"
        );
        let tor = with_os_ru(parse("languages = de-DE, de\nhttp_profile = tor"));
        assert_eq!(tor.effective_languages(false), tags(&["en-US", "en"]));
    }

    #[cfg(feature = "v8")]
    #[test]
    fn navigator_languages_match_the_accept_language_list() {
        let p = with_os_ru(FingerprintProfile::default());
        assert_eq!(p.navigator_profile_for(false).languages, p.effective_languages(false));
        assert_eq!(p.navigator_profile_for(true).languages, tags(&["en-US", "en"]));
        assert_eq!(p.navigator_profile().languages, p.navigator_profile_for(false).languages);
    }

    /// COMPAT-PRIVACY-UNBREAK-PROFILE: the time zone follows the identity mode
    /// like the language list — host zone in the system mode, UTC in the crowd
    /// mode — and an explicit `timezone_offset` key wins over the mode.
    #[cfg(feature = "v8")]
    #[test]
    fn crowd_mode_switches_the_time_zone_to_utc() {
        let p = with_os_ru(FingerprintProfile::default());
        assert_eq!(p.navigator_profile_for(false).timezone_offset, None);
        assert_eq!(p.navigator_profile_for(true).timezone_offset, Some(0));
        let explicit = with_os_ru(parse("timezone_offset = -120"));
        assert_eq!(explicit.navigator_profile_for(false).timezone_offset, Some(-120));
        assert_eq!(explicit.navigator_profile_for(true).timezone_offset, Some(-120));
    }

    #[test]
    fn config_path_is_some() {
        // The portable path is derived from the executable location (with a
        // `./data` fallback), so it is always available — see BUG-238.
        assert!(config_path().is_some());
        let path = config_path().unwrap();
        assert!(path.ends_with("data/fingerprint.toml") || path.ends_with("data\\fingerprint.toml"));
    }

    // ── Tor / SOCKS5 tests ────────────────────────────────────────────────

    #[test]
    fn tor_profile_auto_wires_socks5() {
        let p = parse("http_profile = tor");
        let s5 = p.effective_socks5_proxy().expect("TorBrowser must auto-wire SOCKS5");
        assert_eq!(s5.host, "127.0.0.1");
        assert_eq!(s5.port, 9050);
        assert!(s5.auth.is_none());
    }

    #[test]
    fn non_tor_profile_no_auto_socks5() {
        let p = parse("http_profile = chrome");
        assert!(p.effective_socks5_proxy().is_none());
    }

    #[test]
    fn explicit_socks5_proxy_parsed() {
        let p = parse("socks5_proxy = socks5://127.0.0.1:9150");
        let s5 = p.effective_socks5_proxy().expect("explicit socks5");
        assert_eq!(s5.host, "127.0.0.1");
        assert_eq!(s5.port, 9150);
    }

    #[test]
    fn socks5_proxy_with_auth() {
        let p = parse("socks5_proxy = socks5://alice:secret@proxy.lan:1080");
        let s5 = p.effective_socks5_proxy().expect("socks5 with auth");
        assert_eq!(s5.host, "proxy.lan");
        assert_eq!(s5.port, 1080);
        let (user, pass) = s5.auth.expect("auth present");
        assert_eq!(user, "alice");
        assert_eq!(pass, "secret");
    }

    #[test]
    fn explicit_socks5_overrides_tor_auto() {
        // Explicit socks5 address overrides the auto-9050 even in Tor mode.
        let p = parse("http_profile = tor\nsocks5_proxy = socks5://10.0.0.1:9999");
        let s5 = p.effective_socks5_proxy().expect("explicit override");
        assert_eq!(s5.host, "10.0.0.1");
        assert_eq!(s5.port, 9999);
    }

    #[test]
    fn no_persistent_state_parsed() {
        let p = parse("no_persistent_state = true");
        assert!(p.no_persistent_state);
        let p2 = parse("no_persistent_state = false");
        assert!(!p2.no_persistent_state);
        let p3 = parse("no_persistent_state = 1");
        assert!(p3.no_persistent_state);
    }

    #[test]
    fn http3_off_by_default_and_parsed() {
        // Absent key → the client stays on the H2 / H1.1 path.
        assert!(!FingerprintProfile::default().http3);
        assert!(!parse("").http3);
        let p = parse("http3 = true");
        assert!(p.http3);
        let p2 = parse("http3 = false");
        assert!(!p2.http3);
        let p3 = parse("http3 = 1");
        assert!(p3.http3);
    }

    #[test]
    fn socks5_alias_key_works() {
        let p = parse("socks5 = socks5://127.0.0.1:9050");
        assert_eq!(p.socks5_proxy, Some("socks5://127.0.0.1:9050".to_string()));
    }

    // ── set_http3_at (settings-panel Network toggle) ─────────────────────────

    fn temp_toml_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lumen_test_set_http3_{name}.toml"))
    }

    #[test]
    fn set_http3_creates_missing_file() {
        let path = temp_toml_path("creates_missing");
        let _ = std::fs::remove_file(&path);
        set_http3_at(&path, true).unwrap();
        let p = parse(&std::fs::read_to_string(&path).unwrap());
        assert!(p.http3);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn set_http3_preserves_other_keys() {
        let path = temp_toml_path("preserves_keys");
        std::fs::write(&path, "screen_width = 1366\nplatform = \"Linux\"\n").unwrap();
        set_http3_at(&path, true).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        let p = parse(&contents);
        assert!(p.http3);
        assert_eq!(p.screen_width, 1366);
        assert_eq!(p.platform, "Linux");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn set_http3_toggle_round_trip() {
        let path = temp_toml_path("toggle_round_trip");
        set_http3_at(&path, true).unwrap();
        assert!(parse(&std::fs::read_to_string(&path).unwrap()).http3);
        set_http3_at(&path, false).unwrap();
        assert!(!parse(&std::fs::read_to_string(&path).unwrap()).http3);
        // No duplicate `http3 =` lines accumulate across repeated writes.
        let contents = std::fs::read_to_string(&path).unwrap();
        assert_eq!(contents.matches("http3").count(), 1);
        std::fs::remove_file(&path).ok();
    }

    #[cfg(feature = "v8")]
    #[test]
    fn tor_navigator_profile_pins_screen_and_platform() {
        let p = parse("http_profile = tor");
        let nav = p.navigator_profile();
        assert_eq!(nav.screen_width, 1000);
        assert_eq!(nav.screen_height, 900);
        assert_eq!(nav.platform, "Win32");
        assert_eq!(nav.languages, vec!["en-US".to_string(), "en".to_string()]);
        assert_eq!(nav.timezone_offset, Some(0));
    }
}

#[cfg(test)]
mod account_cache_tests {
    use super::*;
    use crate::tabs::containers::{ContainerKind, TabPartition};

    const URL: &str = "https://example.com/account";

    fn account(partition: TabPartition, inner: &Arc<dyn HttpCacheBackend>) -> Arc<dyn HttpCacheBackend> {
        Arc::new(AccountHttpCache {
            inner: Arc::clone(inner),
            param: format!("__lumen_partition={}", partition.key()),
        })
    }

    #[test]
    fn a_private_answer_stored_under_one_account_never_answers_another() {
        let shared: Arc<dyn HttpCacheBackend> = Arc::new(HttpCache::new());
        let work = account(TabPartition::of(ContainerKind::Work), &shared);
        let personal = account(TabPartition::of(ContainerKind::Personal), &shared);
        let headers = [("Cache-Control".to_owned(), "private, max-age=60".to_owned())];

        work.store(URL, 200, b"work-session".to_vec(), &headers);
        assert_eq!(work.get(URL).map(|e| e.body), Some(b"work-session".to_vec()));
        assert!(personal.get(URL).is_none(), "another account does not see it");
        assert!(shared.get(URL).is_none(), "nor does the shared partition");

        personal.store(URL, 200, b"personal-session".to_vec(), &headers);
        assert_eq!(personal.get(URL).map(|e| e.body), Some(b"personal-session".to_vec()));
        assert_eq!(work.get(URL).map(|e| e.body), Some(b"work-session".to_vec()), "each keeps its own");

        work.remove(URL);
        assert!(work.get(URL).is_none());
        assert!(personal.get(URL).is_some(), "removal is keyed by the account too");
    }

    #[test]
    fn clearing_a_site_reaches_every_accounts_entries() {
        let shared: Arc<dyn HttpCacheBackend> = Arc::new(HttpCache::new());
        let work = account(TabPartition::of(ContainerKind::Work), &shared);
        let headers = [("Cache-Control".to_owned(), "max-age=60".to_owned())];
        work.store(URL, 200, b"x".to_vec(), &headers);
        let site = lumen_storage::PartitionKey::parse("https://example.com").expect("site");
        // The same matcher `clear_http_cache_site` hands to the shared cache.
        assert_eq!(shared.clear_matching(&|url| site.matches(url)), 1);
        assert!(work.get(URL).is_none());
    }

    #[test]
    fn a_url_with_its_own_query_stays_apart_too() {
        let shared: Arc<dyn HttpCacheBackend> = Arc::new(HttpCache::new());
        let work = account(TabPartition::of(ContainerKind::Work), &shared);
        let finance = account(TabPartition::of(ContainerKind::Finance), &shared);
        let headers = [("Cache-Control".to_owned(), "max-age=60".to_owned())];
        let url = "https://example.com/account?tab=1";
        work.store(url, 200, b"w".to_vec(), &headers);
        assert_eq!(work.get(url).map(|e| e.body), Some(b"w".to_vec()));
        assert!(finance.get(url).is_none());
        assert!(shared.get(url).is_none());
    }
}
