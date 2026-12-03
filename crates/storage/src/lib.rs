//! KV-хранилище для Lumen: cookies, history, profile data.
//!
//! Два бэкенда, реализующих `lumen_core::ext::StorageBackend`:
//! - [`InMemoryStorage`] — in-memory `HashMap` с snapshot-ами `LUMEN_KV_V1`
//!   на диск. Подходит для тестов и ephemeral session-state.
//! - [`SqliteStorage`] — persistent SQLite (exception #5 в §5). Подходит
//!   для history, bookmarks, notes, cookies-TTL, профилей — всего, что
//!   должно пережить рестарт. Создаёт одну таблицу `kv` с составным
//!   первичным ключом `(origin, top_level_site, key)`; WAL + synchronous
//!   NORMAL по умолчанию.
//!
//! Оба бэкенда соблюдают одинаковую семантику origin-партиционирования
//! (`None` и `Some("")` — один namespace) и реализуют тот же trait.

pub mod a11y_prefs;
pub mod adblock;
pub mod autofill;
pub mod browser_settings;
pub mod bfcache;
pub mod bookmarks;
pub mod broadcast_channels;
pub mod cache_storage;
pub mod cached_dns;
pub mod compat_signals;
pub mod containers;
pub mod cookies;
pub mod csp_policies;
pub mod dns_cache;
pub mod downloads;
pub mod external_browser_rules;
pub mod history;
pub mod hsts;
pub mod http_cache;
pub mod import;
pub mod import_logins;
pub mod import_logins_firefox;
pub mod indexed_db;
pub mod keyboard_shortcuts;
pub mod migrations;
pub mod omnibox_aliases;
pub mod newtab_tiles;
pub mod notifications;
pub mod print_prefs;
pub mod partition;
pub mod permissions;
pub mod permissions_policy;
pub mod plugins;
pub mod profile_vault;
pub mod profiles;
pub mod psl;
pub mod push_crypto;
pub mod push_messages;
pub mod push_store;
pub mod push_subscriptions;
pub mod referrer_policy;
pub mod safe_browsing;
pub mod search_history;
pub mod search_providers;
pub mod service_workers;
pub mod session_export;
pub mod session_store;
pub mod site_engagement;
pub mod sw_interceptor;
pub mod sw_store;
pub mod sqlite_store;
pub mod store;
pub mod saved_logins;
pub mod tab_groups;
pub mod tab_sessions;
pub mod tab_snapshot;
pub mod web_manifest;
pub mod workspaces;

pub use a11y_prefs::{A11yPrefs, A11yPrefsSnapshot, CursorSize};
pub use adblock::{AdblockStore, ListMeta, Subscription};
pub use autofill::{Autofill, AutofillEntry};
pub use saved_logins::{SaveOutcome, SavedLogin, SavedLogins};
pub use browser_settings::{BrowserSettings, BrowserSettingsSnapshot};
pub use bfcache::{BfCache, BfCacheEntry, BfCachePayload, FrozenPage};
pub use keyboard_shortcuts::{KeyboardShortcutEntry, KeyboardShortcuts};
pub use omnibox_aliases::{OmniboxAlias, OmniboxAliases};
pub use newtab_tiles::{NewtabTiles, PinnedTile, MAX_PINNED};
pub use bookmarks::{Bookmark, Bookmarks};
pub use broadcast_channels::{BroadcastChannels, ChannelRegistration};
pub use cache_storage::{CacheStorage, CachedEntry};
pub use containers::{
    ContainerRecord, Containers, FINANCE_ACCOUNT_ID, PERSONAL_ACCOUNT_ID, SHOPPING_ACCOUNT_ID,
    WORK_ACCOUNT_ID,
};
pub use cookies::{default_path, parse_set_cookie, parse_set_cookie_with_psl, Cookie, CookieJar, CookieJarProvider, SameSite};
pub use csp_policies::{parse_csp_header, CspPolicies, CspPolicy};
pub use hsts::{
    clear_shared_site as clear_hsts_shared_site, default_db_path as hsts_db_path, parse_sts_header, shared_store as shared_hsts_store, HstsEntry,
    HstsStore,
};
pub use cached_dns::{CachedDnsResolver, Clock, SystemClock};
pub use compat_signals::{CompatSignalStore, StoredSignal};
pub use dns_cache::{DnsCache, DnsEntry};
pub use downloads::{DownloadEntry, DownloadStatus, Downloads};
pub use external_browser_rules::{same_site, ExternalBrowserRule, ExternalBrowserRules, RULE_TTL_SECS};
pub use history::{History, HistoryEntry};
pub use http_cache::{CacheControl, CachedResponse, HttpCache};
pub use indexed_db::{IdbStore, NativeIdbStore};
pub use migrations::{run_migrations, set_common_pragmas, Migration};
pub use notifications::{Notification, Notifications};
pub use print_prefs::{PrintPrefs, PrintPrefsSnapshot};
pub use partition::{clear_site_data, PartitionKey, SiteDataReport, SiteDataTargets};
pub use permissions::{PermissionEntry, PermissionKind, PermissionState, Permissions};
pub use permissions_policy::{
    parse_permissions_policy, PermissionsAllowlist, PermissionsPolicies, PermissionsPolicy,
};
pub use plugins::{PluginManifest, Plugins};
pub use profiles::{Profile, ProfileRegistry};
pub use psl::PslProvider;
pub use push_messages::PushMessages;
pub use push_store::PushStore;
pub use push_subscriptions::{PushSubscription, PushSubscriptions};
pub use referrer_policy::{ReferrerPolicies, ReferrerPolicy};
pub use safe_browsing::{
    SafeBrowsingFilter, SafeBrowsingList, ThreatType, canonical_expression_variants,
    canonical_expression_variants_with_psl, hash_expression,
};
pub use search_history::{SearchHistory, SearchQuery};
pub use search_providers::{SearchProviderEntry, SearchProviders};
pub use service_workers::{ServiceWorkerRegistration, ServiceWorkers, UpdateViaCache};
pub use sw_interceptor::ServiceWorkerInterceptor;
pub use sw_store::SwStore;
pub use site_engagement::{SiteEngagement, SiteEngagementStore};
pub use sqlite_store::SqliteStorage;
pub use store::InMemoryStorage;
pub use session_export::{active_tab, from_json as session_from_json, to_json as session_to_json,
    ExportedTab, SessionFile};
pub use session_store::{PersistedTab, SessionStore};
pub use tab_groups::{PersistedGroup, TabGroups};
pub use tab_sessions::{SessionSnapshot, TabSession, TabSessions};
pub use tab_snapshot::{HibernatedTabData, TabSnapshotStore, SleepingTabStore, T2SleepData};
pub use web_manifest::{WebManifest, WebManifests};
pub use workspaces::{Workspace, Workspaces};