//! Cookie jars of one profile scope, one per tab partition (PRISM-1).
//!
//! A tab without an account reads the shared jar; a tab with an account gets
//! that account's own jar, opened lazily on first use. Two tabs of the same
//! origin under different accounts therefore never see each other's cookies.
//!
//! A window holds two sets (ADR-020, untouched): the regular one, whose
//! account jars live in `<data>/cookies/<partition key>.db` and survive a
//! restart unless the session keeps no persistent state (`no_persistent_state`,
//! Tor), and the Anonymous one, which is entirely in memory and is replaced
//! whole whenever Anonymous becomes the active profile. The shared jar itself
//! stays in memory as before — persisting it is a separate decision.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lumen_storage::CookieJar;

use crate::tabs::containers::TabPartition;

/// Cookie jars of one profile scope, keyed by [`TabPartition`].
pub(crate) struct CookieJars {
    /// The jar of tabs without an account ([`TabPartition::Shared`]).
    shared: Arc<CookieJar>,
    /// One jar per account, opened lazily on first use.
    accounts: Mutex<HashMap<TabPartition, Arc<CookieJar>>>,
    /// Directory of the account jars' SQLite files; `None` keeps them in memory.
    dir: Option<PathBuf>,
}

impl CookieJars {
    /// Every jar in memory — ephemeral profiles and tests.
    pub(crate) fn in_memory() -> lumen_core::Result<Self> {
        Self::with_dir(None)
    }

    /// Shared jar in memory; account jars as SQLite files under `dir`
    /// (created on demand), or in memory when `dir` is `None`.
    pub(crate) fn with_dir(dir: Option<PathBuf>) -> lumen_core::Result<Self> {
        Ok(Self {
            shared: Arc::new(CookieJar::open_in_memory()?),
            accounts: Mutex::new(HashMap::new()),
            dir,
        })
    }

    /// The jar a tab of partition `partition` reads and writes.
    pub(crate) fn get(&self, partition: TabPartition) -> Arc<CookieJar> {
        match partition {
            TabPartition::Shared => Arc::clone(&self.shared),
            TabPartition::Container(_) | TabPartition::Workspace(_) => {
                // A poisoned lock still guards a usable map: take it over
                // rather than drop every account's cookies over one panic.
                let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
                Arc::clone(
                    accounts
                        .entry(partition)
                        .or_insert_with(|| self.open_account_jar(partition)),
                )
            }
        }
    }

    /// The shared jar — what a tab without an account reads.
    #[must_use]
    pub(crate) fn shared(&self) -> Arc<CookieJar> {
        Arc::clone(&self.shared)
    }

    /// Every jar of this scope: the shared one plus each account jar opened
    /// so far. For profile-wide maintenance such as "clear site data".
    pub(crate) fn all(&self) -> Vec<Arc<CookieJar>> {
        let mut jars = vec![Arc::clone(&self.shared)];
        if let Ok(accounts) = self.accounts.lock() {
            jars.extend(accounts.values().map(Arc::clone));
        }
        jars
    }

    /// Open an account jar: its SQLite file when `dir` is set, else in memory.
    /// A file that cannot be opened (no rights, corrupt) degrades to an
    /// in-memory jar for this session — the window matters more than its
    /// cookies — and says so on stderr. Should even in-memory SQLite fail
    /// (out of memory), the account reads the shared jar for this session
    /// rather than take the window down.
    fn open_account_jar(&self, partition: TabPartition) -> Arc<CookieJar> {
        let in_memory = |what: &str| match CookieJar::open_in_memory() {
            Ok(jar) => Arc::new(jar),
            Err(e) => {
                eprintln!(
                    "[lumen] cookies: account {} in-memory {what}: {e}; using the shared jar",
                    partition.key()
                );
                self.shared()
            }
        };
        let Some(dir) = &self.dir else {
            return in_memory("open");
        };
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("[lumen] cookies {}: {e}; using in-memory jar", dir.display());
            return in_memory("open");
        }
        let path = dir.join(format!("{}.db", partition.key()));
        match CookieJar::open(&path) {
            Ok(jar) => Arc::new(jar),
            Err(e) => {
                eprintln!("[lumen] cookies {}: {e}; using in-memory jar", path.display());
                in_memory("reopen")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::containers::ContainerKind;

    const ORIGIN_HOST: &str = "example.com";
    const NOW: i64 = 1_700_000_000;

    fn session_cookie(name: &str, value: &str) -> lumen_storage::Cookie {
        lumen_storage::Cookie {
            domain: ORIGIN_HOST.to_owned(),
            path: "/".to_owned(),
            name: name.to_owned(),
            value: value.to_owned(),
            expires_at: None,
            secure: true,
            http_only: false,
            same_site: lumen_storage::SameSite::default(),
        }
    }

    /// What a request to `https://example.com/` of this jar carries, as `(name, value)`.
    fn sent_cookies(jar: &CookieJar) -> Vec<(String, String)> {
        jar.get_for_request(ORIGIN_HOST, "/", true, NOW, Some("example.com"))
            .expect("get_for_request")
            .into_iter()
            .map(|c| (c.name, c.value))
            .collect()
    }

    #[test]
    fn two_tabs_of_one_origin_in_different_accounts_see_different_cookies() {
        let jars = CookieJars::in_memory().expect("jars");
        let personal = TabPartition::of(ContainerKind::Personal);
        let work = TabPartition::of(ContainerKind::Work);

        // Tab 1 signs in on https://example.com under «Personal».
        jars.get(personal).set(session_cookie("session", "personal-session"), Some("example.com")).expect("set");
        // Tab 2 — the same origin under «Work» — sees none of it, and neither
        // does the tab without an account: it reads the shared jar.
        assert!(sent_cookies(&jars.get(work)).is_empty());
        assert!(sent_cookies(&jars.get(TabPartition::Shared)).is_empty());

        // Tab 2 signs in on its own.
        jars.get(work).set(session_cookie("session", "work-session"), Some("example.com")).expect("set");

        // Each tab gets its own session back; the shared one stays empty.
        assert_eq!(sent_cookies(&jars.get(personal)), [("session".to_owned(), "personal-session".to_owned())]);
        assert_eq!(sent_cookies(&jars.get(work)), [("session".to_owned(), "work-session".to_owned())]);
        assert!(sent_cookies(&jars.get(TabPartition::Shared)).is_empty());
    }

    #[test]
    fn account_jar_is_the_same_instance_for_the_whole_session() {
        let jars = CookieJars::in_memory().expect("jars");
        let finance = TabPartition::of(ContainerKind::Finance);
        assert!(Arc::ptr_eq(&jars.get(finance), &jars.get(finance)));
        assert!(Arc::ptr_eq(&jars.get(TabPartition::Shared), &jars.shared()));
        assert!(!Arc::ptr_eq(&jars.get(finance), &jars.shared()));
    }

    /// Приёмка PRISM-4: two isolated workspaces on one origin are two
    /// independent sessions; the account-less tab of one never sees the
    /// other's (or the shared jar's) cookies.
    #[test]
    fn two_isolated_workspaces_see_different_cookies() {
        let jars = CookieJars::in_memory().expect("jars");
        let home = TabPartition::Workspace(1);
        let office = TabPartition::Workspace(2);

        // A tab in the «Home» workspace signs in.
        jars.get(home).set(session_cookie("session", "home-session"), Some("example.com")).expect("set");
        // A tab in «Office» — same origin, no account — sees none of it.
        assert!(sent_cookies(&jars.get(office)).is_empty());
        assert!(sent_cookies(&jars.get(TabPartition::Shared)).is_empty());

        jars.get(office).set(session_cookie("session", "office-session"), Some("example.com")).expect("set");

        assert_eq!(sent_cookies(&jars.get(home)), [("session".to_owned(), "home-session".to_owned())]);
        assert_eq!(sent_cookies(&jars.get(office)), [("session".to_owned(), "office-session".to_owned())]);
        assert!(sent_cookies(&jars.get(TabPartition::Shared)).is_empty());
    }

    #[test]
    fn all_lists_the_shared_jar_and_every_account_opened() {
        let jars = CookieJars::in_memory().expect("jars");
        assert_eq!(jars.all().len(), 1, "only the shared jar before any account is read");
        jars.get(TabPartition::of(ContainerKind::Personal));
        jars.get(TabPartition::of(ContainerKind::Shopping));
        jars.get(TabPartition::of(ContainerKind::Personal));
        assert_eq!(jars.all().len(), 3, "shared + two accounts, the repeated one counted once");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumen-cookie-jars-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn account_jar_survives_a_restart_from_disk() {
        let dir = temp_dir("persist");
        let work = TabPartition::of(ContainerKind::Work);
        {
            let jars = CookieJars::with_dir(Some(dir.clone())).expect("jars");
            jars.get(work).set(session_cookie("session", "kept"), Some("example.com")).expect("set");
        }
        assert!(dir.join("work.db").is_file(), "the account jar is a file named by its partition key");
        // The next run opens the same directory.
        let jars = CookieJars::with_dir(Some(dir.clone())).expect("jars");
        assert_eq!(sent_cookies(&jars.get(work)), [("session".to_owned(), "kept".to_owned())]);
        assert!(sent_cookies(&jars.get(TabPartition::of(ContainerKind::Personal))).is_empty(), "another account starts empty");
        assert!(sent_cookies(&jars.get(TabPartition::Shared)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_jar_is_never_written_to_disk() {
        let dir = temp_dir("shared");
        {
            let jars = CookieJars::with_dir(Some(dir.clone())).expect("jars");
            jars.shared().set(session_cookie("session", "ephemeral"), Some("example.com")).expect("set");
        }
        assert!(!dir.join("shared.db").exists(), "the shared jar stays in memory");
        assert!(!dir.exists(), "no account read — no directory even created");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
