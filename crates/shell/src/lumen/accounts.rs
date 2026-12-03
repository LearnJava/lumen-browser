//! Named accounts registry (PRISM-2): the on-disk `containers` store plus
//! an in-memory snapshot for per-frame lookups.
//!
//! [`Accounts`] owns two things. The [`lumen_storage::Containers`] store —
//! `<data>/containers.db`, created on first run together with the four
//! built-in accounts ([`crate::tabs::containers::BUILTIN_KINDS`]) — and a
//! snapshot of its records, reloaded on every mutation, so the per-frame
//! chrome build (`chrome_ui.rs`) resolves an account's label and colour
//! without touching SQLite. The isolation mechanics themselves (which jar
//! and stores a partition maps to) live elsewhere: a
//! [`ContainerKind`](crate::tabs::containers::ContainerKind) on a tab is
//! all this registry ever sees.
//!
//! CRUD commands from the chrome UI land with PRISM-3 — until then the
//! store is write-on-seed and the snapshot is only read.

use std::borrow::Cow;
use std::path::PathBuf;

use lumen_layout::Color;
use lumen_storage::ContainerRecord;

use crate::tabs::containers::{BUILTIN_KINDS, ContainerKind};

/// The window's account registry: store + snapshot (see module docs).
pub(crate) struct Accounts {
    store: lumen_storage::Containers,
    snapshot: Vec<ContainerRecord>,
}

impl Accounts {
    /// Open the registry. `None` — a session that keeps no persistent
    /// state (automation, Tor): the store then lives in memory, same rule
    /// as the account cookie jars. On first run the four built-in accounts
    /// are seeded as fixed-id records; the snapshot is loaded either way.
    /// A store that cannot be opened falls back to an in-memory one with a
    /// note on stderr (mirrors the profile registry).
    // `expect`: below the in-memory SQLite there is no fallback at all (an
    // open can only fail on handle/OOM exhaustion); the disk-open path
    // already degrades to it. Same shape as the profile registry block in
    // `window_mode.rs`.
    #[allow(clippy::expect_used)]
    pub(crate) fn open(db: Option<PathBuf>) -> Self {
        let store = match db {
            Some(path) => lumen_storage::Containers::open(&path).unwrap_or_else(|e| {
                eprintln!("accounts: cannot open {} ({e}); using in-memory store", path.display());
                lumen_storage::Containers::open_in_memory().expect("in-memory containers always opens")
            }),
            None => lumen_storage::Containers::open_in_memory().expect("in-memory containers always opens"),
        };
        if store.count().unwrap_or(1) == 0 {
            seed_builtins(&store);
        }
        let mut this = Self { store, snapshot: Vec::new() };
        this.reload();
        this
    }

    /// The seeded store — the CRUD entry point for PRISM-3.
    // No caller until the chrome UI lands (PRISM-3); same module-wide
    // pattern as `tabs::containers.rs`' `#![allow(dead_code)]`.
    #[allow(dead_code)]
    pub(crate) fn store(&self) -> &lumen_storage::Containers {
        &self.store
    }

    /// Records in display order — the list the account UI shows (PRISM-3).
    #[allow(dead_code)]
    pub(crate) fn list(&self) -> &[ContainerRecord] {
        &self.snapshot
    }

    /// One record by id, if it still exists.
    #[allow(dead_code)]
    pub(crate) fn record(&self, id: i64) -> Option<&ContainerRecord> {
        self.snapshot.iter().find(|r| r.id == id)
    }

    /// Re-read the snapshot from the store; call after any mutation.
    pub(crate) fn reload(&mut self) {
        self.snapshot = self.store.list_all().unwrap_or_default();
    }

    /// Accent strip colour of `kind`'s account (DS-13): built-ins carry a
    /// fixed colour, a custom one its `containers` record's. `None` — no
    /// account, or a record without (or with an unparsable) colour.
    pub(crate) fn color_of(&self, kind: ContainerKind) -> Option<Color> {
        match kind {
            ContainerKind::Custom(id) => self.record(id).and_then(|r| hex_to_color(&r.color)),
            other => other.border_color(),
        }
    }

    /// User-visible label of `kind`'s account: a custom record's chosen
    /// name, else the kind's fixed/fallback name (also the answer for a
    /// record that has been deleted — its data partition survives).
    // No caller until the account list UI lands (PRISM-3).
    #[allow(dead_code)]
    pub(crate) fn display_name<'a>(&'a self, kind: ContainerKind) -> Cow<'a, str> {
        match kind {
            ContainerKind::Custom(id) => match self.record(id) {
                Some(r) => Cow::Borrowed(r.name.as_str()),
                None => kind.name(),
            },
            other => other.name(),
        }
    }
}

/// First-run seeding: every built-in account becomes a `containers` record
/// with its reserved id, display position and strip colour, so the UI can
/// rename/recolor it like a user account (the enum keeps its defaults).
fn seed_builtins(store: &lumen_storage::Containers) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    for (position, kind) in BUILTIN_KINDS.iter().enumerate() {
        let Some(id) = kind.record_id() else { continue };
        let color = kind.border_color().map(color_to_hex).unwrap_or_default();
        if let Err(e) = store.insert_with_id(id, &kind.name(), &color, position as i64, now) {
            eprintln!("accounts: cannot seed built-in account {}: {e}", kind.name());
        }
    }
}

fn color_to_hex(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

/// `#RRGGBB` (or `#RGB`) — the colour format the `containers` table keeps.
fn hex_to_color(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    let (r, g, b) = match hex.len() {
        6 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
        ),
        3 => (
            u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?,
            u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?,
            u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?,
        ),
        _ => return None,
    };
    Some(Color { r, g, b, a: 255 })
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumen-accounts-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("containers.db")
    }

    #[test]
    fn open_seeds_the_four_builtins_with_their_colours() {
        let accounts = Accounts::open(None);
        let list = accounts.list();
        assert_eq!(list.len(), 4, "the built-ins only");
        for (position, record) in list.iter().enumerate() {
            assert_eq!(record.position, position as i64);
            let kind = ContainerKind::from_record_id(Some(record.id));
            assert_eq!(BUILTIN_KINDS[position], kind, "record id maps back to the seeded kind");
            assert_eq!(hex_to_color(&record.color), kind.border_color());
        }
        assert_eq!(list[0].name, "Personal");
        assert_eq!(list[0].color, "#7B61FF");
        assert_eq!(list[3].name, "Shopping");
    }

    #[test]
    fn builtin_display_names_and_colors_come_from_the_kind() {
        let accounts = Accounts::open(None);
        assert_eq!(accounts.display_name(ContainerKind::Work), "Work");
        assert_eq!(accounts.color_of(ContainerKind::Work), ContainerKind::Work.border_color());
        assert_eq!(accounts.color_of(ContainerKind::None), None);
    }

    #[test]
    fn custom_account_resolves_name_and_color_from_the_record() {
        let mut accounts = Accounts::open(None);
        let id = accounts
            .store()
            .create("Мой аккаунт", "#1122AA", 100)
            .expect("create custom account");
        accounts.reload();
        let kind = ContainerKind::Custom(id);
        assert_eq!(accounts.display_name(kind), "Мой аккаунт");
        let color = accounts.color_of(kind).expect("record colour parses");
        assert_eq!((color.r, color.g, color.b), (0x11, 0x22, 0xAA));
    }

    #[test]
    fn dangling_custom_account_falls_back_gracefully() {
        let accounts = Accounts::open(None);
        let kind = ContainerKind::Custom(999);
        assert_eq!(accounts.display_name(kind), "Account 999");
        assert_eq!(accounts.color_of(kind), None);
    }

    #[test]
    fn custom_color_column_can_be_empty() {
        let mut accounts = Accounts::open(None);
        let id = accounts.store().create("Без цвета", "", 100).expect("create");
        accounts.reload();
        assert_eq!(accounts.color_of(ContainerKind::Custom(id)), None);
        assert_eq!(accounts.display_name(ContainerKind::Custom(id)), "Без цвета");
    }

    #[test]
    fn list_survives_a_restart_from_disk() {
        let db = temp_db("restart");
        {
            let accounts = Accounts::open(Some(db.clone()));
            accounts
                .store()
                .create("Работа-2", "#0066CC", 100)
                .expect("create on disk");
        }
        // The next run opens the same file: built-ins plus the custom one.
        let accounts = Accounts::open(Some(db.clone()));
        let names: Vec<&str> = accounts.list().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Personal", "Work", "Finance", "Shopping", "Работа-2"]);
        let _ = std::fs::remove_dir_all(db.parent().expect("temp dir"));
    }

    #[test]
    fn unparsable_color_yields_no_stripe() {
        let mut accounts = Accounts::open(None);
        let id = accounts.store().create("Кривой цвет", "red", 100).expect("create");
        accounts.reload();
        assert_eq!(accounts.color_of(ContainerKind::Custom(id)), None);
    }

    #[test]
    fn hex_to_color_short_form() {
        let c = hex_to_color("#F0a").expect("short form parses");
        assert_eq!((c.r, c.g, c.b, c.a), (0xFF, 0x00, 0xAA, 255));
        assert_eq!(hex_to_color("#12345"), None);
        assert_eq!(hex_to_color("nohash"), None);
    }
}
