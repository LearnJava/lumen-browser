//! Persistent browser settings backed by SQLite.
//!
//! A thin key-value table `browser_settings` with one row per setting name.
//! Covers four sections exposed by the settings panel (D-7):
//!
//! - **General**: homepage URL, default search engine ID.
//! - **Privacy**: shields enabled, fingerprint resistance mode, DoH enabled.
//! - **Appearance**: base font size (px), UI theme name.
//! - **Downloads**: default download directory path.

use std::path::Path;
use std::sync::Mutex;

use lumen_core::{Error, Result};
use rusqlite::{params, Connection};

use crate::migrations::{run_migrations, set_common_pragmas, Migration};

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: "CREATE TABLE IF NOT EXISTS browser_settings (
                key   TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );",
}];

// ── Setting keys (keep in sync with SettingsSection in settings_panel) ─────

const KEY_HOMEPAGE: &str = "homepage";
const KEY_SEARCH_ENGINE_ID: &str = "search_engine_id";
const KEY_SHIELDS_ENABLED: &str = "shields_enabled";
const KEY_FINGERPRINT_MODE: &str = "fingerprint_mode";
const KEY_DOH_ENABLED: &str = "doh_enabled";
const KEY_FONT_SIZE: &str = "font_size";
const KEY_THEME: &str = "theme";
const KEY_DOWNLOAD_PATH: &str = "download_path";
const KEY_TAB_LAYOUT: &str = "tab_layout";
const KEY_PANEL_LAYOUT: &str = "panel_layout";
const KEY_TRANSLATE_LANGUAGE: &str = "translate_language";
const KEY_TRANSLATE_MODEL: &str = "translate_model";
const KEY_COMPAT_PACK_OFF: &str = "compat_pack_off";
const KEY_COMPAT_DISABLED: &str = "compat_disabled_ids";
const KEY_COMPAT_JOURNAL: &str = "compat_journal";
const KEY_COMPAT_CHIP: &str = "compat_chip_limiter";
const KEY_COMPAT_REPORTED: &str = "compat_reported_sites";
const KEY_NUC_CONSENT: &str = "nuc_consent_hosts";
const KEY_NO_PROXY_SITES: &str = "no_proxy_sites";
const KEY_SKIN: &str = "skin";
/// PRISM-9: активное пространство — id строки `workspaces`, `""`/нет ключа —
/// «без пространства». Хранится отдельно от вкладок: пространство без вкладок
/// после перезапуска тоже должно остаться открытым.
const KEY_ACTIVE_WORKSPACE: &str = "active_workspace";
/// PRISM-10: vim-режим ввода переживает перезапуск (тумблер в настройках).
const KEY_VIM_MODE: &str = "vim_mode";
/// PRISM-11: «Спектр: полный ряд» — шесть ячеек этапов в «ЛУЧе» вместо метки.
const KEY_PRISM_SPECTRUM_FULL: &str = "prism_spectrum_full";
/// PRISM-8: политика для cookie-баннеров — `"off"`, `"reject"` или `"accept"`.
const KEY_COOKIE_BANNER_MODE: &str = "cookie_banner_mode";
/// PRISM-8: сколько баннеров шим закрыл за всё время — показывается в настройках.
const KEY_COOKIE_BANNER_CLOSED: &str = "cookie_banner_closed";
/// PRISM-18: origin вида `scheme://host[:port]`, для которых включён ночной режим.
const KEY_NIGHT_MODE_ORIGINS: &str = "night_mode_origins";

/// The compat-pack change journal keeps only the newest this-many lines.
pub const COMPAT_JOURNAL_MAX: usize = 50;

// ── Defaults ────────────────────────────────────────────────────────────────

const DEFAULT_HOMEPAGE: &str = "about:blank";
const DEFAULT_SEARCH_ENGINE_ID: i64 = 1;
// Off by default (user decision 2026-09-23): the ad-blocker changes what a
// page loads, so with it on Lumen is not comparable with a stock browser —
// the user opts in through "Блокировать рекламу" in settings.
const DEFAULT_SHIELDS_ENABLED: bool = false;
const DEFAULT_FINGERPRINT_MODE: &str = "standard";
const DEFAULT_DOH_ENABLED: bool = false;
const DEFAULT_FONT_SIZE: f64 = 16.0;
const DEFAULT_THEME: &str = "dark";
const DEFAULT_DOWNLOAD_PATH: &str = "";
const DEFAULT_TAB_LAYOUT: &str = "horizontal";
const DEFAULT_PANEL_LAYOUT: &str = "";
const DEFAULT_TRANSLATE_LANGUAGE: &str = "ru";
const DEFAULT_TRANSLATE_MODEL: &str = "";
/// PRISM-8: по умолчанию баннеры отклоняются (решение владельца 2026-12-09).
pub const DEFAULT_COOKIE_BANNER_MODE: &str = "reject";
/// «Призма» — дефолтный скин (решение владельца 2026-12-08; до него дефолтом
/// была «Колода»): верхняя линия на всё окно, рейка пространств и вкладок,
/// страница в рамке цвета пространства. Остальные скины остаются доступными в
/// пикере настроек. Записанный в БД выбор пользователя не перезаписывается —
/// дефолт действует только при отсутствии ключа `skin`.
pub const DEFAULT_SKIN: &str = "prism";

/// All browser settings in a single value type for easy read/write.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserSettingsSnapshot {
    /// Start page / new-tab URL.
    pub homepage: String,
    /// ID of the default `SearchProviderEntry`; 0 = none configured.
    pub search_engine_id: i64,
    /// Whether the shields (tracker/ad blocker) are globally enabled.
    pub shields_enabled: bool,
    /// Fingerprint resistance mode: `"standard"`, `"strict"`, or `"off"`.
    pub fingerprint_mode: String,
    /// Whether DNS-over-HTTPS is enabled globally.
    pub doh_enabled: bool,
    /// Base font size in CSS pixels (e.g. 16.0).
    pub font_size: f64,
    /// UI theme name: `"dark"`, `"light"`, or `"system"`.
    pub theme: String,
    /// Absolute path to the default download directory. Empty = OS default.
    pub download_path: String,
    /// Tab layout mode: `"horizontal"` (default top strip) or `"vertical"` (left sidebar).
    ///
    /// Serialised as a string so future modes can be added without a schema migration.
    pub tab_layout: String,
    /// Serialised docked-panel layout (slot assignment + per-slot size +
    /// visibility), as produced by `SurfaceManager::serialize_layout`.
    ///
    /// Empty string means no saved layout — the shell uses built-in defaults.
    pub panel_layout: String,
}

impl Default for BrowserSettingsSnapshot {
    fn default() -> Self {
        Self {
            homepage: DEFAULT_HOMEPAGE.to_owned(),
            search_engine_id: DEFAULT_SEARCH_ENGINE_ID,
            shields_enabled: DEFAULT_SHIELDS_ENABLED,
            fingerprint_mode: DEFAULT_FINGERPRINT_MODE.to_owned(),
            doh_enabled: DEFAULT_DOH_ENABLED,
            font_size: DEFAULT_FONT_SIZE,
            theme: DEFAULT_THEME.to_owned(),
            download_path: DEFAULT_DOWNLOAD_PATH.to_owned(),
            tab_layout: DEFAULT_TAB_LAYOUT.to_owned(),
            panel_layout: DEFAULT_PANEL_LAYOUT.to_owned(),
        }
    }
}

/// Persistent settings store.
pub struct BrowserSettings {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for BrowserSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserSettings").finish_non_exhaustive()
    }
}

impl BrowserSettings {
    fn init(mut conn: Connection) -> Result<Self> {
        set_common_pragmas(&conn)
            .map_err(|e| Error::Storage(format!("browser_settings pragmas: {e}")))?;
        run_migrations(&mut conn, MIGRATIONS)
            .map_err(|e| Error::Storage(format!("browser_settings init: {e}")))?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Open (or create) an on-disk settings database.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| Error::Storage(e.to_string()))?;
        Self::init(conn)
    }

    /// Create an in-memory settings database (for tests / ephemeral sessions).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| Error::Storage(e.to_string()))?;
        Self::init(conn)
    }

    // ── Low-level helpers ────────────────────────────────────────────────────

    #[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn get_str(&self, key: &str, default: &str) -> String {
        let conn = self.conn.lock().expect("settings lock");
        conn.query_row(
            "SELECT value FROM browser_settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_else(|_| default.to_owned())
    }

    #[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn set_str(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().expect("settings lock");
        conn.execute(
            "INSERT INTO browser_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| Error::Storage(e.to_string()))?;
        Ok(())
    }

    fn get_bool(&self, key: &str, default: bool) -> bool {
        let s = self.get_str(key, if default { "1" } else { "0" });
        s == "1"
    }

    fn set_bool(&self, key: &str, value: bool) -> Result<()> {
        self.set_str(key, if value { "1" } else { "0" })
    }

    fn get_i64(&self, key: &str, default: i64) -> i64 {
        self.get_str(key, &default.to_string())
            .parse()
            .unwrap_or(default)
    }

    fn set_i64(&self, key: &str, value: i64) -> Result<()> {
        self.set_str(key, &value.to_string())
    }

    fn get_f64(&self, key: &str, default: f64) -> f64 {
        self.get_str(key, &default.to_string())
            .parse()
            .unwrap_or(default)
    }

    fn set_f64(&self, key: &str, value: f64) -> Result<()> {
        self.set_str(key, &value.to_string())
    }

    // ── Public typed accessors ───────────────────────────────────────────────

    /// Homepage / new-tab URL.
    pub fn homepage(&self) -> String {
        self.get_str(KEY_HOMEPAGE, DEFAULT_HOMEPAGE)
    }

    /// Set homepage URL.
    pub fn set_homepage(&self, url: &str) -> Result<()> {
        self.set_str(KEY_HOMEPAGE, url)
    }

    /// ID of the default search engine (`SearchProviderEntry::id`).
    pub fn search_engine_id(&self) -> i64 {
        self.get_i64(KEY_SEARCH_ENGINE_ID, DEFAULT_SEARCH_ENGINE_ID)
    }

    /// Set default search engine ID.
    pub fn set_search_engine_id(&self, id: i64) -> Result<()> {
        self.set_i64(KEY_SEARCH_ENGINE_ID, id)
    }

    /// Whether shields (tracker blocker) are globally enabled.
    pub fn shields_enabled(&self) -> bool {
        self.get_bool(KEY_SHIELDS_ENABLED, DEFAULT_SHIELDS_ENABLED)
    }

    /// Set shields on/off.
    pub fn set_shields_enabled(&self, enabled: bool) -> Result<()> {
        self.set_bool(KEY_SHIELDS_ENABLED, enabled)
    }

    /// Fingerprint resistance mode: `"standard"`, `"strict"`, or `"off"`.
    pub fn fingerprint_mode(&self) -> String {
        self.get_str(KEY_FINGERPRINT_MODE, DEFAULT_FINGERPRINT_MODE)
    }

    /// Set fingerprint resistance mode.
    pub fn set_fingerprint_mode(&self, mode: &str) -> Result<()> {
        self.set_str(KEY_FINGERPRINT_MODE, mode)
    }

    /// Whether DNS-over-HTTPS is enabled.
    pub fn doh_enabled(&self) -> bool {
        self.get_bool(KEY_DOH_ENABLED, DEFAULT_DOH_ENABLED)
    }

    /// Set DNS-over-HTTPS on/off.
    pub fn set_doh_enabled(&self, enabled: bool) -> Result<()> {
        self.set_bool(KEY_DOH_ENABLED, enabled)
    }

    /// Base font size in CSS px (e.g. 16.0).
    pub fn font_size(&self) -> f64 {
        self.get_f64(KEY_FONT_SIZE, DEFAULT_FONT_SIZE)
    }

    /// Set base font size.
    pub fn set_font_size(&self, px: f64) -> Result<()> {
        self.set_f64(KEY_FONT_SIZE, px)
    }

    /// UI theme: `"dark"`, `"light"`, or `"system"`.
    pub fn theme(&self) -> String {
        self.get_str(KEY_THEME, DEFAULT_THEME)
    }

    /// Set UI theme.
    pub fn set_theme(&self, theme: &str) -> Result<()> {
        self.set_str(KEY_THEME, theme)
    }

    /// Absolute path to the default download directory. Empty = OS default.
    pub fn download_path(&self) -> String {
        self.get_str(KEY_DOWNLOAD_PATH, DEFAULT_DOWNLOAD_PATH)
    }

    /// Set default download directory path.
    pub fn set_download_path(&self, path: &str) -> Result<()> {
        self.set_str(KEY_DOWNLOAD_PATH, path)
    }

    /// Tab layout mode: `"horizontal"` or `"vertical"` (GG-4).
    pub fn tab_layout(&self) -> String {
        self.get_str(KEY_TAB_LAYOUT, DEFAULT_TAB_LAYOUT)
    }

    /// Set tab layout mode.
    pub fn set_tab_layout(&self, mode: &str) -> Result<()> {
        self.set_str(KEY_TAB_LAYOUT, mode)
    }

    /// Serialised docked-panel layout string (F2-6c); empty = built-in defaults.
    pub fn panel_layout(&self) -> String {
        self.get_str(KEY_PANEL_LAYOUT, DEFAULT_PANEL_LAYOUT)
    }

    /// Persist the serialised docked-panel layout.
    pub fn set_panel_layout(&self, layout: &str) -> Result<()> {
        self.set_str(KEY_PANEL_LAYOUT, layout)
    }

    /// Target language code of page translation (BCP 47, e.g. `"ru"`).
    pub fn translate_language(&self) -> String {
        self.get_str(KEY_TRANSLATE_LANGUAGE, DEFAULT_TRANSLATE_LANGUAGE)
    }

    /// Set the page-translation target language.
    pub fn set_translate_language(&self, code: &str) -> Result<()> {
        self.set_str(KEY_TRANSLATE_LANGUAGE, code)
    }

    /// Local model name used for page translation. Empty = built-in default.
    pub fn translate_model(&self) -> String {
        self.get_str(KEY_TRANSLATE_MODEL, DEFAULT_TRANSLATE_MODEL)
    }

    /// Set the page-translation model name.
    pub fn set_translate_model(&self, model: &str) -> Result<()> {
        self.set_str(KEY_TRANSLATE_MODEL, model)
    }

    /// «Do not use the Lumen list» (`about:compat`, COMPAT-PACK-PAGE): when set, no compat-pack
    /// record applies on any host. Off by default.
    pub fn compat_pack_off(&self) -> bool {
        self.get_bool(KEY_COMPAT_PACK_OFF, false)
    }

    /// Set «do not use the Lumen list».
    pub fn set_compat_pack_off(&self, off: bool) -> Result<()> {
        self.set_bool(KEY_COMPAT_PACK_OFF, off)
    }

    /// Ids of compat-pack records the user switched off one by one (pack order is not kept).
    pub fn compat_disabled_ids(&self) -> Vec<String> {
        self.get_str(KEY_COMPAT_DISABLED, "")
            .split(',')
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Switch one compat-pack record off (`disabled`) or back on. Ids are `[a-z0-9_-]`
    /// (`CompatPack::validate`), so a comma-joined list is unambiguous; anything else is refused.
    pub fn set_compat_entry_disabled(&self, id: &str, disabled: bool) -> Result<()> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
            return Err(Error::Storage(format!("compat record id {id:?} is not [a-z0-9_-]+")));
        }
        let mut ids = self.compat_disabled_ids();
        ids.retain(|d| d != id);
        if disabled {
            ids.push(id.to_owned());
        }
        self.set_str(KEY_COMPAT_DISABLED, &ids.join(","))
    }

    /// Change journal of the compat pack, oldest first: `(unix seconds, text)`.
    pub fn compat_journal(&self) -> Vec<(i64, String)> {
        self.get_str(KEY_COMPAT_JOURNAL, "")
            .lines()
            .filter_map(|line| {
                let (at, text) = line.split_once('\t')?;
                Some((at.parse().ok()?, text.to_owned()))
            })
            .collect()
    }

    /// Append one line to the compat-pack journal, keeping the newest [`COMPAT_JOURNAL_MAX`].
    pub fn append_compat_journal(&self, unix: i64, text: &str) -> Result<()> {
        let mut lines = self.compat_journal();
        let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        lines.push((unix, clean));
        let skip = lines.len().saturating_sub(COMPAT_JOURNAL_MAX);
        let joined: Vec<String> = lines.iter().skip(skip).map(|(at, t)| format!("{at}\t{t}")).collect();
        self.set_str(KEY_COMPAT_JOURNAL, &joined.join("\n"))
    }

    /// Memory of the help-chip limiter (COMPAT-FRUSTRATION): when and where a chip was
    /// shown, snoozes, dismissal streak. An opaque line-based text owned by the shell.
    pub fn compat_chip_limiter(&self) -> String {
        self.get_str(KEY_COMPAT_CHIP, "")
    }

    /// Persist the help-chip limiter memory.
    pub fn set_compat_chip_limiter(&self, text: &str) -> Result<()> {
        self.set_str(KEY_COMPAT_CHIP, text)
    }

    /// Sites the user sent a breakage report about (COMPAT-REPORT): an opaque line-based text
    /// owned by the shell (`site day pack revision notified`). Local only, no client id.
    pub fn compat_reported_sites(&self) -> String {
        self.get_str(KEY_COMPAT_REPORTED, "")
    }

    /// Persist the reported-sites memory.
    pub fn set_compat_reported_sites(&self, text: &str) -> Result<()> {
        self.set_str(KEY_COMPAT_REPORTED, text)
    }

    /// PRISM-18: origins whose pages the user switched to the night sheet, as
    /// `scheme://host[:port]` (the serialised tuple origin). Only this list is
    /// consulted before a load, so the mode never follows a tab to another site.
    pub fn night_mode_origins(&self) -> Vec<String> {
        self.get_str(KEY_NIGHT_MODE_ORIGINS, "")
            .split(',')
            .filter(|o| !o.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Whether the night sheet is on for `origin`.
    pub fn night_mode_on(&self, origin: &str) -> bool {
        self.night_mode_origins().iter().any(|o| o == origin)
    }

    /// Switch the night sheet on or off for `origin` (PRISM-18). The list is
    /// comma-joined, so an origin containing any of the delimiters or control
    /// characters is refused instead of corrupting the neighbouring entries.
    pub fn set_night_mode(&self, origin: &str, on: bool) -> Result<()> {
        if origin.is_empty() || origin.chars().any(|c| matches!(c, ',' | '\n' | '\r' | ' ' | '\t')) {
            return Err(Error::Storage(format!("night-mode origin {origin:?} is not a serialised origin")));
        }
        let mut origins = self.night_mode_origins();
        origins.retain(|o| o != origin);
        if on {
            origins.push(origin.to_owned());
        }
        self.set_str(KEY_NIGHT_MODE_ORIGINS, &origins.join(","))
    }

    /// Hosts the user agreed to open under the Russian state CA (COMPAT-TRUST-NUC), one per
    /// line. Empty by default: the national CA is trusted nowhere until the user says so.
    pub fn nuc_consent_hosts(&self) -> String {
        self.get_str(KEY_NUC_CONSENT, "")
    }

    /// Persist the national-CA consent list.
    pub fn set_nuc_consent_hosts(&self, text: &str) -> Result<()> {
        self.set_str(KEY_NUC_CONSENT, text)
    }

    /// Sites with the «этот сайт без прокси» rule (COMPAT-NOPROXY), one
    /// lowercase registrable domain each, comma-joined. A covered site's
    /// connections go out direct, past the HTTP/SOCKS5 proxy.
    pub fn no_proxy_sites(&self) -> Vec<String> {
        self.get_str(KEY_NO_PROXY_SITES, "")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Add `site` to (or remove it from) the no-proxy rule list. `site` must be
    /// a lowercase hostname (the shell stores the eTLD+1); anything else is
    /// refused so the comma-joined list stays unambiguous.
    pub fn set_no_proxy_site(&self, site: &str, enabled: bool) -> Result<()> {
        if site.is_empty()
            || !site.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        {
            return Err(Error::Storage(format!("no-proxy site {site:?} is not a lowercase hostname")));
        }
        let mut sites = self.no_proxy_sites();
        sites.retain(|s| s != site);
        if enabled {
            sites.push(site.to_owned());
        }
        self.set_str(KEY_NO_PROXY_SITES, &sites.join(","))
    }

    /// Chrome skin id (`body[data-skin]` in the engine chrome): `"default"`,
    /// `"midnight"`, `"contrast"`, `"compact"`, `"zen"`, `"deck"`, `"prism"`.
    /// Unknown values fall back to `"default"` at the shell boundary.
    pub fn skin(&self) -> String {
        self.get_str(KEY_SKIN, DEFAULT_SKIN)
    }

    /// Persist the chrome skin id.
    pub fn set_skin(&self, skin: &str) -> Result<()> {
        self.set_str(KEY_SKIN, skin)
    }

    /// Active workspace (`workspaces` record id) at the last close (PRISM-9);
    /// `None` — «без пространства» or no key yet.
    pub fn active_workspace(&self) -> Option<i64> {
        self.get_str(KEY_ACTIVE_WORKSPACE, "").parse().ok()
    }

    /// Persist the active workspace id (`None` clears it).
    pub fn set_active_workspace(&self, id: Option<i64>) -> Result<()> {
        self.set_str(
            KEY_ACTIVE_WORKSPACE,
            &id.map(|i| i.to_string()).unwrap_or_default(),
        )
    }

    /// PRISM-10: vim-режим ввода включён (по умолчанию — нет).
    pub fn vim_mode(&self) -> bool {
        self.get_bool(KEY_VIM_MODE, false)
    }

    /// Persist the vim mode flag.
    pub fn set_vim_mode(&self, on: bool) -> Result<()> {
        self.set_bool(KEY_VIM_MODE, on)
    }

    /// PRISM-11: «Спектр: полный ряд» — в «ЛУЧе» видны шесть ячеек этапов
    /// (по умолчанию — нет).
    pub fn prism_spectrum_full(&self) -> bool {
        self.get_bool(KEY_PRISM_SPECTRUM_FULL, false)
    }

    /// Persist the prism spectrum full-row flag.
    pub fn set_prism_spectrum_full(&self, on: bool) -> Result<()> {
        self.set_bool(KEY_PRISM_SPECTRUM_FULL, on)
    }

    /// PRISM-8: cookie-banner policy, the `cookie_banner_mode` settings key.
    /// Default — `"reject"` (owner's decision 2026-12-09).
    pub fn cookie_banner_mode(&self) -> String {
        lumen_core::CookieBannerMode::from_settings(&self.get_str(
            KEY_COOKIE_BANNER_MODE,
            DEFAULT_COOKIE_BANNER_MODE,
        ))
        .as_str()
        .to_owned()
    }

    /// Persist the cookie-banner policy (`"off"`/`"reject"`/`"accept"`).
    pub fn set_cookie_banner_mode(&self, mode: &str) -> Result<()> {
        self.set_str(KEY_COOKIE_BANNER_MODE, mode)
    }

    /// PRISM-8: banners the auto-dismiss shim has closed so far.
    pub fn cookie_banner_closed(&self) -> i64 {
        self.get_i64(KEY_COOKIE_BANNER_CLOSED, 0)
    }

    /// Persist the closed-banners counter.
    pub fn set_cookie_banner_closed(&self, n: i64) -> Result<()> {
        self.set_i64(KEY_COOKIE_BANNER_CLOSED, n)
    }

    /// Read all settings into a snapshot value.
    pub fn snapshot(&self) -> BrowserSettingsSnapshot {
        BrowserSettingsSnapshot {
            homepage: self.homepage(),
            search_engine_id: self.search_engine_id(),
            shields_enabled: self.shields_enabled(),
            fingerprint_mode: self.fingerprint_mode(),
            doh_enabled: self.doh_enabled(),
            font_size: self.font_size(),
            theme: self.theme(),
            download_path: self.download_path(),
            tab_layout: self.tab_layout(),
            panel_layout: self.panel_layout(),
        }
    }

    /// Persist all fields from a snapshot in one call.
    pub fn apply_snapshot(&self, snap: &BrowserSettingsSnapshot) -> Result<()> {
        self.set_homepage(&snap.homepage)?;
        self.set_search_engine_id(snap.search_engine_id)?;
        self.set_shields_enabled(snap.shields_enabled)?;
        self.set_fingerprint_mode(&snap.fingerprint_mode)?;
        self.set_doh_enabled(snap.doh_enabled)?;
        self.set_font_size(snap.font_size)?;
        self.set_theme(&snap.theme)?;
        self.set_download_path(&snap.download_path)?;
        self.set_tab_layout(&snap.tab_layout)?;
        self.set_panel_layout(&snap.panel_layout)?;
        Ok(())
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> BrowserSettings {
        BrowserSettings::open_in_memory().expect("in-memory settings")
    }

    #[test]
    fn compat_switches_persist_and_validate() {
        let s = store();
        assert!(!s.compat_pack_off());
        assert!(s.compat_disabled_ids().is_empty());
        s.set_compat_pack_off(true).unwrap();
        s.set_compat_entry_disabled("a-css", true).unwrap();
        s.set_compat_entry_disabled("b_flag", true).unwrap();
        s.set_compat_entry_disabled("a-css", true).unwrap();
        assert!(s.compat_pack_off());
        assert_eq!(s.compat_disabled_ids(), ["b_flag", "a-css"]);
        s.set_compat_entry_disabled("b_flag", false).unwrap();
        assert_eq!(s.compat_disabled_ids(), ["a-css"]);
        assert!(s.set_compat_entry_disabled("a,b", true).is_err());
        assert!(s.set_compat_entry_disabled("", true).is_err());
    }

    #[test]
    fn night_mode_origins_persist_and_validate() {
        let s = store();
        assert!(!s.night_mode_on("https://habr.com"));
        s.set_night_mode("https://habr.com", true).unwrap();
        s.set_night_mode("http://localhost:8080", true).unwrap();
        assert!(s.night_mode_on("https://habr.com"));
        assert!(s.night_mode_on("http://localhost:8080"));
        assert!(!s.night_mode_on("https://example.com"), "чужой origin не включён");
        s.set_night_mode("https://habr.com", false).unwrap();
        assert!(!s.night_mode_on("https://habr.com"));
        assert!(s.night_mode_on("http://localhost:8080"), "снятие одного не трогает другой");
        // Запятая — разделитель списка: origin с ней испортил бы соседние записи.
        assert!(s.set_night_mode("https://a.com,b.com", true).is_err());
        assert!(s.set_night_mode("", true).is_err());
        assert_eq!(s.night_mode_origins(), ["http://localhost:8080"]);
    }

    #[test]
    fn no_proxy_sites_add_remove_validate() {
        let s = store();
        assert!(s.no_proxy_sites().is_empty());
        s.set_no_proxy_site("sberbank.ru", true).unwrap();
        s.set_no_proxy_site("gosuslugi.ru", true).unwrap();
        assert_eq!(s.no_proxy_sites(), ["sberbank.ru", "gosuslugi.ru"]);
        // Повторное добавление не дублирует.
        s.set_no_proxy_site("sberbank.ru", true).unwrap();
        assert_eq!(s.no_proxy_sites().len(), 2);
        s.set_no_proxy_site("sberbank.ru", false).unwrap();
        assert_eq!(s.no_proxy_sites(), ["gosuslugi.ru"]);
        // Не-имя хоста (URL, верхний регистр) отвергается.
        assert!(s.set_no_proxy_site("https://x.ru", true).is_err());
        assert!(s.set_no_proxy_site("Example.RU", true).is_err());
        assert!(s.set_no_proxy_site("", true).is_err());
    }

    #[test]
    fn active_workspace_roundtrip_including_none() {
        let s = store();
        assert_eq!(s.active_workspace(), None, "no key — «без пространства»");
        s.set_active_workspace(Some(7)).unwrap();
        assert_eq!(s.active_workspace(), Some(7));
        s.set_active_workspace(None).unwrap();
        assert_eq!(s.active_workspace(), None);
    }

    #[test]
    fn vim_mode_roundtrip_defaults_off() {
        let s = store();
        assert!(!s.vim_mode(), "no key — vim выключен");
        s.set_vim_mode(true).unwrap();
        assert!(s.vim_mode());
        s.set_vim_mode(false).unwrap();
        assert!(!s.vim_mode());
    }

    #[test]
    fn cookie_banner_mode_defaults_to_reject_and_roundtrips() {
        let s = store();
        assert_eq!(s.cookie_banner_mode(), "reject", "no key — отклонять");
        for mode in ["accept", "off", "reject"] {
            s.set_cookie_banner_mode(mode).unwrap();
            assert_eq!(s.cookie_banner_mode(), mode);
        }
        // A hand-edited or future value reads as the default, not as off.
        s.set_cookie_banner_mode("future-mode").unwrap();
        assert_eq!(s.cookie_banner_mode(), "reject");
    }

    #[test]
    fn cookie_banner_closed_counter_roundtrips() {
        let s = store();
        assert_eq!(s.cookie_banner_closed(), 0);
        s.set_cookie_banner_closed(42).unwrap();
        assert_eq!(s.cookie_banner_closed(), 42);
    }

    #[test]
    fn compat_journal_is_capped_and_single_line() {
        let s = store();
        for i in 0..(COMPAT_JOURNAL_MAX + 5) {
            s.append_compat_journal(i as i64, &format!("запись {i}\nвторая строка")).unwrap();
        }
        let j = s.compat_journal();
        assert_eq!(j.len(), COMPAT_JOURNAL_MAX);
        assert_eq!(j[0].0, 5);
        assert_eq!(j[0].1, "запись 5 вторая строка");
        assert_eq!(j.last().unwrap().0, (COMPAT_JOURNAL_MAX + 4) as i64);
    }

    #[test]
    fn defaults_match_spec() {
        let s = store();
        assert_eq!(s.homepage(), "about:blank");
        assert_eq!(s.search_engine_id(), 1);
        assert!(!s.shields_enabled());
        assert_eq!(s.fingerprint_mode(), "standard");
        assert!(!s.doh_enabled());
        assert!((s.font_size() - 16.0).abs() < f64::EPSILON);
        assert_eq!(s.theme(), "dark");
        assert_eq!(s.download_path(), "");
    }

    #[test]
    fn translate_settings_default_and_round_trip() {
        let s = store();
        assert_eq!(s.translate_language(), "ru");
        assert_eq!(s.translate_model(), "");
        s.set_translate_language("de").unwrap();
        s.set_translate_model("llama3").unwrap();
        assert_eq!(s.translate_language(), "de");
        assert_eq!(s.translate_model(), "llama3");
    }

    #[test]
    fn set_and_get_homepage() {
        let s = store();
        s.set_homepage("https://example.com").unwrap();
        assert_eq!(s.homepage(), "https://example.com");
    }

    #[test]
    fn set_and_get_search_engine_id() {
        let s = store();
        s.set_search_engine_id(42).unwrap();
        assert_eq!(s.search_engine_id(), 42);
    }

    #[test]
    fn shields_toggle() {
        let s = store();
        s.set_shields_enabled(false).unwrap();
        assert!(!s.shields_enabled());
        s.set_shields_enabled(true).unwrap();
        assert!(s.shields_enabled());
    }

    #[test]
    fn fingerprint_mode_round_trip() {
        let s = store();
        for mode in &["standard", "strict", "off"] {
            s.set_fingerprint_mode(mode).unwrap();
            assert_eq!(&s.fingerprint_mode(), mode);
        }
    }

    #[test]
    fn doh_toggle() {
        let s = store();
        s.set_doh_enabled(true).unwrap();
        assert!(s.doh_enabled());
    }

    #[test]
    fn font_size_round_trip() {
        let s = store();
        s.set_font_size(20.0).unwrap();
        assert!((s.font_size() - 20.0).abs() < f64::EPSILON);
    }

    #[test]
    fn theme_round_trip() {
        let s = store();
        s.set_theme("light").unwrap();
        assert_eq!(s.theme(), "light");
    }

    #[test]
    fn download_path_round_trip() {
        let s = store();
        s.set_download_path("/home/user/Downloads").unwrap();
        assert_eq!(s.download_path(), "/home/user/Downloads");
    }

    #[test]
    fn snapshot_apply_round_trip() {
        let s = store();
        let snap = BrowserSettingsSnapshot {
            homepage: "https://lumen.local".to_owned(),
            search_engine_id: 3,
            shields_enabled: false,
            fingerprint_mode: "strict".to_owned(),
            doh_enabled: true,
            font_size: 14.0,
            theme: "light".to_owned(),
            download_path: "/tmp/dl".to_owned(),
            tab_layout: "vertical".to_owned(),
            panel_layout: "1\npanel sidebar right 1\n".to_owned(),
        };
        s.apply_snapshot(&snap).unwrap();
        assert_eq!(s.snapshot(), snap);
    }

    #[test]
    fn tab_layout_default_is_horizontal() {
        let s = store();
        assert_eq!(s.tab_layout(), "horizontal");
    }

    #[test]
    fn tab_layout_round_trip() {
        let s = store();
        s.set_tab_layout("vertical").unwrap();
        assert_eq!(s.tab_layout(), "vertical");
        s.set_tab_layout("horizontal").unwrap();
        assert_eq!(s.tab_layout(), "horizontal");
    }

    #[test]
    fn panel_layout_default_is_empty() {
        assert_eq!(store().panel_layout(), "");
    }

    #[test]
    fn panel_layout_round_trip() {
        let s = store();
        s.set_panel_layout("1\npanel sidebar right 1\n").unwrap();
        assert_eq!(s.panel_layout(), "1\npanel sidebar right 1\n");
    }
}
