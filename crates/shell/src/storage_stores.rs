//! Per-origin storage partitions handed to a document: localStorage,
//! sessionStorage, IndexedDB and the Service Worker registration store.
//!
//! All four are keyed by the origin derived from a [`ResourceBase`] *and* the
//! base's tab partition (PRISM-1): the shared partition keeps the bare origin
//! as its key, an account's adds its own key after it, so the same origin
//! under two accounts is two unrelated stores. A `file:` base has no
//! persistent partition, so each getter answers `None` there and the caller
//! falls back to an ephemeral in-memory store.
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3c); behaviour and
//! signatures are unchanged.

use crate::*;
use crate::tabs::containers::{TabPartition, storage_key};
/// Returns the portable directory for per-origin IndexedDB SQLite files,
/// creating it if it does not exist.
///
/// Path: `<exe_dir>/data/idb/` via [`adblock::browser_data_dir`] — the project's
/// portable-data convention (user decision 2026-06-16: keep all browser data in
/// the browser folder, never in OS dirs like `%APPDATA%`/`~/.config`).
///
/// Returns `None` when directory creation fails — the caller falls back to
/// ephemeral in-memory IDB storage for the session.
pub(crate) fn lumen_idb_dir() -> Option<std::path::PathBuf> {
    let dir = adblock::browser_data_dir().join("idb");

    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("idb: не удалось создать директорию {}: {e}", dir.display());
        return None;
    }
    Some(dir)
}

/// The IndexedDB directory of partition `partition` (PRISM-1): `idb_dir`
/// itself in the shared partition, its subdirectory `<idb_dir>/<partition
/// key>/` in an account, created on demand. `None` when `idb_dir` is `None`
/// or the subdirectory cannot be created — the caller then keeps the account's
/// IndexedDB in memory for this session.
pub(crate) fn idb_dir_for(partition: TabPartition, idb_dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let dir = idb_dir?;
    match partition {
        TabPartition::Shared => Some(dir.to_path_buf()),
        account => {
            let dir = dir.join(account.key().as_ref());
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("idb: не удалось создать директорию {}: {e}", dir.display());
                return None;
            }
            Some(dir)
        }
    }
}

/// The account directories under `idb_dir` — one per account whose IndexedDB
/// was ever opened here (PRISM-1). Empty when `idb_dir` does not exist yet.
pub(crate) fn account_idb_dirs(idb_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(idb_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

/// Get-or-create the localStorage partition for the given `ResourceBase` origin
/// and tab partition (PRISM-1).
/// Returns `None` for file: bases (no persistent origin-partitioned storage).
pub(crate) fn ls_store_for_base(
    base: &ResourceBase,
    ls_storage: &mut HashMap<String, Arc<std::sync::Mutex<lumen_core::WebStorage>>>,
) -> Option<Arc<std::sync::Mutex<lumen_core::WebStorage>>> {
    let key = storage_key(&storage_origin_for_base(base)?, base.partition);
    Some(Arc::clone(ls_storage.entry(key).or_insert_with(|| {
        Arc::new(std::sync::Mutex::new(lumen_core::WebStorage::default()))
    })))
}

/// The `sessionStorage` partition for `base` (BUG-836).
///
/// Same origin + partition keying as [`ls_store_for_base`]; the difference is
/// the map it draws from — `ss_storage` is per *tab* (cleared when a tab is
/// opened, carried in the tab snapshot), so the store survives navigation
/// within the tab and nothing else, as HTML LS §12.2 requires.
pub(crate) fn ss_store_for_base(
    base: &ResourceBase,
    ss_storage: &mut HashMap<String, Arc<std::sync::Mutex<lumen_core::WebStorage>>>,
) -> Option<Arc<std::sync::Mutex<lumen_core::WebStorage>>> {
    let key = storage_key(&storage_origin_for_base(base)?, base.partition);
    Some(Arc::clone(ss_storage.entry(key).or_insert_with(|| {
        Arc::new(std::sync::Mutex::new(lumen_core::WebStorage::default()))
    })))
}

/// Origin key (`scheme://host[:port]`) used to partition Web Storage.
///
/// `None` for a `file:` base — an opaque origin gets no storage at all.
pub(crate) fn storage_origin_for_base(base: &ResourceBase) -> Option<String> {
    match &base.kind {
        ResourceBaseKind::Url(u) => lumen_core::url::Url::parse(u).ok().map(|parsed| {
            let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{}://{}{}", parsed.scheme(), parsed.host(), port)
        }),
        ResourceBaseKind::File(_) => None,
    }
}

/// Build the per-origin IndexedDB persistence handle for the given `ResourceBase`.
///
/// Returns `None` for `file:` bases (no origin storage). In an account the
/// files live under the account's own subdirectory ([`idb_dir_for`], PRISM-1).
/// When `idb_dir` is `Some`, opens or creates a dedicated SQLite file
/// `{idb_dir}/{sha256_hex(eTLD+1)[:16]}.db`; when `None` uses an ephemeral
/// in-memory store (tests / headless — no cross-reload persistence).
pub(crate) fn idb_store_for_base(
    base: &ResourceBase,
    idb_dir: Option<&std::path::Path>,
) -> Option<Arc<dyn lumen_core::ext::IdbBackend>> {
    let url = match &base.kind {
        ResourceBaseKind::Url(u) => u.as_str(),
        ResourceBaseKind::File(_) => return None,
    };
    idb_store_for_url(url, idb_dir_for(base.partition, idb_dir).as_deref())
}

/// Core IDB store builder — shared by [`idb_store_for_base`] and the reload path.
pub(crate) fn idb_store_for_url(
    url: &str,
    idb_dir: Option<&std::path::Path>,
) -> Option<Arc<dyn lumen_core::ext::IdbBackend>> {
    let parsed = lumen_core::url::Url::parse(url).ok()?;
    let host = parsed.host();
    if host.is_empty() {
        return None;
    }
    // eTLD+1 for key derivation; falls back to raw host (IPs, localhost, unknown TLDs).
    let etld_plus_one = {
        use lumen_core::ext::PublicSuffixList;
        lumen_storage::PslProvider::new()
            .registrable_domain(host)
            .unwrap_or(host)
            .to_string()
    };
    if let Some(dir) = idb_dir {
        // Phase 3: structured per-origin SQLite backend (idb_meta/stores/indexes/records
        // + snapshot-blob fallback). Falls back to ephemeral in-memory below when no dir.
        lumen_storage::NativeIdbStore::for_origin(&etld_plus_one, dir).ok()
    } else {
        let origin = format!("{}://{}", parsed.scheme(), parsed.host());
        Some(Arc::new(lumen_storage::IdbStore::new(
            Arc::new(Mutex::new(lumen_storage::store::InMemoryStorage::new())),
            origin,
        )))
    }
}

/// Build the per-origin Service Worker registration persistence handle for the
/// given `ResourceBase`. Returns `None` for `file:` bases (no persistent storage).
/// The returned `SwStore` shares `backend`, so SW registrations survive page reloads.
///
/// PRISM-1: the snapshot's compartment key in `backend` is the origin plus the
/// base's partition, so an account's registrations never load into another
/// account's or a shared page. The SQLite mirror keeps the bare origin — it is
/// a profile-wide list for "clear site data", not consulted for dispatch, and
/// registrations of two accounts for one `(origin, scope)` collapse there.
pub(crate) fn sw_store_for_base(
    base: &ResourceBase,
    backend: &Arc<std::sync::Mutex<dyn lumen_core::ext::StorageBackend>>,
    registry: Option<&Arc<lumen_storage::ServiceWorkers>>,
) -> Option<Arc<dyn lumen_core::ext::SwBackend>> {
    let origin = match &base.kind {
        ResourceBaseKind::Url(u) => lumen_core::url::Url::parse(u).ok().map(|parsed| {
            let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{}://{}{}", parsed.scheme(), parsed.host(), port)
        })?,
        ResourceBaseKind::File(_) => return None,
    };
    let store = lumen_storage::SwStore::new(
        Arc::clone(backend),
        storage_key(&origin, base.partition),
    );
    Some(match registry {
        Some(reg) => Arc::new(SwRegistryMirror { inner: store, registry: Arc::clone(reg), origin }),
        None => Arc::new(store),
    })
}

/// The four stores of a page about to be loaded *synchronously* from `source`
/// (the headless fallback of `Lumen::reload`, which has no base yet) — the same
/// per-origin, per-partition keying the `*_for_base` getters apply to a base.
pub(crate) fn stores_for_source(
    source: &PageSource,
    partition: TabPartition,
    idb_dir: Option<&std::path::Path>,
    sw_backend: &Arc<std::sync::Mutex<dyn lumen_core::ext::StorageBackend>>,
    ls_storage: &mut HashMap<String, WebStore>,
    ss_storage: &mut HashMap<String, WebStore>,
) -> SourceStores {
    let ls_store = source.origin_str().map(|o| web_storage_entry(ls_storage, &storage_key(&o, partition)));
    // BUG-836: sessionStorage lives in the tab-scoped map, so the entry outlives this
    // document and the next one loaded here reads what this one wrote.
    let ss_store = source.origin_str().map(|o| web_storage_entry(ss_storage, &storage_key(&o, partition)));
    let idb_backend = source
        .url_str()
        .and_then(|u| idb_store_for_url(u, idb_dir_for(partition, idb_dir).as_deref()));
    let sw_store = source.origin_str().map(|o| {
        Arc::new(lumen_storage::SwStore::new(Arc::clone(sw_backend), storage_key(&o, partition)))
            as Arc<dyn lumen_core::ext::SwBackend>
    });
    (ls_store, ss_store, idb_backend, sw_store)
}

type WebStore = Arc<std::sync::Mutex<lumen_core::WebStorage>>;

/// What [`stores_for_source`] hands a synchronous load: localStorage,
/// sessionStorage, IndexedDB and the Service Worker registration store.
type SourceStores = (
    Option<WebStore>,
    Option<WebStore>,
    Option<Arc<dyn lumen_core::ext::IdbBackend>>,
    Option<Arc<dyn lumen_core::ext::SwBackend>>,
);

/// The Web Storage store of `key` in `map`, created empty on first use.
fn web_storage_entry(map: &mut HashMap<String, WebStore>, key: &str) -> WebStore {
    Arc::clone(map.entry(key.to_owned()).or_insert_with(|| {
        Arc::new(std::sync::Mutex::new(lumen_core::WebStorage::default()))
    }))
}

/// `SwBackend`, который помимо снимка регистраций кладёт их в SQLite-реестр
/// профиля (`ServiceWorkers`), чтобы «Очистить данные сайта» (UX-PARTITION)
/// видел то, что страница зарегистрировала.
struct SwRegistryMirror {
    inner: lumen_storage::SwStore,
    registry: Arc<lumen_storage::ServiceWorkers>,
    origin: String,
}

impl lumen_core::ext::SwBackend for SwRegistryMirror {
    fn load(&self) -> Option<String> {
        self.inner.load()
    }

    fn save(&self, snapshot: &str) {
        self.inner.save(snapshot);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        sync_sw_registry(&self.registry, &self.origin, snapshot, now);
    }
}

/// Привести записи `origin` в реестре к JSON-снимку `[{scope, scriptURL}]`:
/// новые регистрации вставляются, исчезнувшие — удаляются. Best-effort.
fn sync_sw_registry(registry: &lumen_storage::ServiceWorkers, origin: &str, snapshot: &str, now: i64) {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(snapshot) else {
        return;
    };
    let mut live = std::collections::HashSet::new();
    for item in &items {
        let (Some(scope), Some(script)) = (
            item.get("scope").and_then(|v| v.as_str()),
            item.get("scriptURL").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        live.insert(scope.to_string());
        let _ = registry.register(origin, scope, script, lumen_storage::UpdateViaCache::Imports, now);
    }
    if let Ok(existing) = registry.list_for_origin(origin) {
        for reg in existing.into_iter().filter(|r| !live.contains(&r.scope)) {
            let _ = registry.unregister(reg.id);
        }
    }
}

#[cfg(test)]
mod sw_registry_tests {
    use super::*;

    #[test]
    fn snapshot_is_mirrored_and_pruned() {
        let reg = lumen_storage::ServiceWorkers::open_in_memory().unwrap();
        let o = "https://a.example";
        sync_sw_registry(&reg, o, r#"[{"scope":"/","scriptURL":"https://a.example/sw.js","state":"activated"},{"scope":"/x/","scriptURL":"https://a.example/x.js","state":"installing"}]"#, 10);
        assert_eq!(reg.list_for_origin(o).unwrap().len(), 2);
        sync_sw_registry(&reg, o, r#"[{"scope":"/","scriptURL":"https://a.example/sw2.js","state":"activated"}]"#, 11);
        let l = reg.list_for_origin(o).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].script_url, "https://a.example/sw2.js");
        sync_sw_registry(&reg, o, "garbage", 12);
        assert_eq!(reg.count().unwrap(), 1);
    }
}

#[cfg(test)]
mod partition_tests {
    use super::*;
    use crate::tabs::containers::{ContainerKind, TabPartition};

    fn base(url: &str, container: ContainerKind) -> ResourceBase {
        ResourceBase::url_base(url.to_owned()).with_partition(TabPartition::of(container))
    }

    #[test]
    fn storage_maps_see_another_key_per_account() {
        let mut ls: HashMap<String, Arc<std::sync::Mutex<lumen_core::WebStorage>>> = HashMap::new();
        let shared = ls_store_for_base(&base("https://example.com/", ContainerKind::None), &mut ls).unwrap();
        let work = ls_store_for_base(&base("https://example.com/", ContainerKind::Work), &mut ls).unwrap();
        // Origin, not path, keys the store: the same account meets its data again.
        let work_again = ls_store_for_base(&base("https://example.com/other/path", ContainerKind::Work), &mut ls).unwrap();
        assert!(Arc::ptr_eq(&work, &work_again), "same account + origin is one store");
        assert!(!Arc::ptr_eq(&work, &shared), "an account never reads the shared partition");
        assert!(ls.contains_key("https://example.com"), "the shared partition keeps the bare origin as key");
        assert_eq!(ls.len(), 2);

        let mut ss: HashMap<String, Arc<std::sync::Mutex<lumen_core::WebStorage>>> = HashMap::new();
        let shared = ss_store_for_base(&base("https://example.com/", ContainerKind::None), &mut ss).unwrap();
        let personal = ss_store_for_base(&base("https://example.com/", ContainerKind::Personal), &mut ss).unwrap();
        assert!(!Arc::ptr_eq(&personal, &shared));
        assert_eq!(ss.len(), 2);
    }

    #[test]
    fn file_base_has_no_storage_in_any_partition() {
        let mut ls: HashMap<String, Arc<std::sync::Mutex<lumen_core::WebStorage>>> = HashMap::new();
        let file = ResourceBase::file_base(std::path::PathBuf::from("page.html"))
            .with_partition(TabPartition::of(ContainerKind::Work));
        assert!(ls_store_for_base(&file, &mut ls).is_none());
        assert!(idb_store_for_base(&file, None).is_none());
        let backend: Arc<std::sync::Mutex<dyn lumen_core::ext::StorageBackend>> =
            Arc::new(std::sync::Mutex::new(lumen_storage::store::InMemoryStorage::new()));
        assert!(sw_store_for_base(&file, &backend, None).is_none());
    }

    #[test]
    fn idb_dir_of_an_account_is_its_own_subdirectory() {
        let root = std::path::Path::new("<data>/idb");
        assert_eq!(idb_dir_for(TabPartition::Shared, Some(root)), Some(root.to_path_buf()));
        assert_eq!(idb_dir_for(TabPartition::Shared, None), None);
        assert_eq!(idb_dir_for(TabPartition::of(ContainerKind::Work), None), None);

        let dir = std::env::temp_dir().join(format!("lumen-idb-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("abc.db"), b"").unwrap();
        let account = idb_dir_for(TabPartition::of(ContainerKind::Work), Some(&dir)).unwrap();
        assert_eq!(account, dir.join("work"));
        assert!(account.is_dir(), "created on demand");
        assert_eq!(account_idb_dirs(&dir), vec![dir.join("work")], "directories only, the shared files stay out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sw_registrations_of_one_account_do_not_load_in_another() {
        let backend: Arc<std::sync::Mutex<dyn lumen_core::ext::StorageBackend>> =
            Arc::new(std::sync::Mutex::new(lumen_storage::store::InMemoryStorage::new()));
        let store = |container: ContainerKind| {
            sw_store_for_base(&base("https://a.example/", container), &backend, None).unwrap()
        };
        store(ContainerKind::Work).save(r#"[{"scope":"/","scriptURL":"https://a.example/work.js"}]"#);

        assert!(store(ContainerKind::Personal).load().is_none(), "another account starts without registrations");
        assert!(store(ContainerKind::None).load().is_none(), "nor does the shared partition see them");
        assert!(store(ContainerKind::Work).load().unwrap().contains("work.js"));

        store(ContainerKind::None).save(r#"[{"scope":"/","scriptURL":"https://a.example/shared.js"}]"#);
        assert!(store(ContainerKind::Work).load().unwrap().contains("work.js"), "the shared save leaves the account alone");
        assert!(store(ContainerKind::Finance).load().is_none());
    }

    #[test]
    fn stores_of_a_source_are_keyed_by_account_too() {
        let source = PageSource::from_arg(Some("https://a.example/page"));
        let backend: Arc<std::sync::Mutex<dyn lumen_core::ext::StorageBackend>> =
            Arc::new(std::sync::Mutex::new(lumen_storage::store::InMemoryStorage::new()));
        let mut ls: HashMap<String, WebStore> = HashMap::new();
        let mut ss: HashMap<String, WebStore> = HashMap::new();
        let mut stores = |partition| {
            stores_for_source(&source, partition, None, &backend, &mut ls, &mut ss)
        };
        let (_, _, idb, sw) = stores(TabPartition::of(ContainerKind::Work));
        assert!(idb.is_some(), "a URL source gets an in-memory IndexedDB when there is no directory");
        sw.unwrap().save(r#"[{"scope":"/","scriptURL":"https://a.example/work.js"}]"#);

        let (_, _, _, sw) = stores(TabPartition::Shared);
        assert!(sw.unwrap().load().is_none(), "the shared partition does not see the account's registrations");
        assert_eq!(ls.len(), 2, "one localStorage entry per partition");
        assert!(ls.contains_key("https://a.example"), "the shared one under the bare origin");
        assert_eq!(ss.len(), 2);
    }
}
