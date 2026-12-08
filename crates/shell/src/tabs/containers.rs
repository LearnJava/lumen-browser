//! Tab accounts (7D.2, «Призма» PRISM-1/PRISM-2): per-tab isolation for
//! cookies/storage and a coloured strip in the tab UI.
//!
//! An *account* is a logical bucket that scopes a tab's cookie jar, local
//! storage, IndexedDB and Service Worker registrations. Two tabs visiting
//! the same origin but under different accounts see independent state — the
//! classic use case is signing into two accounts of the same site without
//! profile switching.
//!
//! Since PRISM-2 accounts are *named*: every account except the built-in
//! kinds is a row in the `containers` table (`lumen_storage::containers`)
//! and [`ContainerKind::Custom`] carries that row's id. The id names the
//! account across restarts — a tab saved in a session with account id 7
//! finds the same account back, and the partition key derived from it names
//! the same files on disk. The user-visible list (label, colour, order)
//! lives in the store; the shell resolves a kind's label and colour through
//! the in-memory snapshot (`crate::lumen::accounts`).
//!
//! At UI level, an account draws a 3 px coloured vertical accent strip on
//! the tab button (DS-13) so accounts can be told apart at a glance. The
//! colour comes from [`ContainerKind::border_color`] (built-ins) or the
//! accounts snapshot (custom records).
//!
//! This module ships the data types ([`ContainerKind`], [`TabPartition`])
//! and pure helpers. Plumbing into `TabEntry` lives in
//! [`super::strip`]. The partition a tab reads is resolved in
//! `crates/shell/src/lumen/panel_data.rs` (`Lumen::active_partition`) and
//! consumed by the cookie jars (`lumen/cookie_jars.rs`), the storage
//! helpers (`storage_stores.rs`) and the Service Worker interceptors
//! (`resource_base.rs`), all keyed by [`TabPartition`] (PRISM-1).

// 7D.2 ships the data model and pure helpers ahead of the user-visible
// PRISM-3 wired the chrome command surface: every item below has a caller
// (the picker's actions or the isolation pipeline), so the module-wide
// dead-code tolerance from the pre-UI commits is gone.

use std::borrow::Cow;

use lumen_layout::Color;
use lumen_storage::{FINANCE_ACCOUNT_ID, PERSONAL_ACCOUNT_ID, SHOPPING_ACCOUNT_ID, WORK_ACCOUNT_ID};

/// The four built-in accounts, in seed/display order (PRISM-2): the shell
/// creates each as a `containers` record on first run, with the record id
/// from [`ContainerKind::record_id`] and the colour from
/// [`ContainerKind::border_color`].
pub(crate) const BUILTIN_KINDS: [ContainerKind; 4] = [
    ContainerKind::Personal,
    ContainerKind::Work,
    ContainerKind::Finance,
    ContainerKind::Shopping,
];

/// Kind of tab account. Drives the border-top colour in the tab strip
/// and the isolation key for cookies/storage.
///
/// `None` means "no account" — the default, shared state.
///
/// Built-in kinds (`Personal`/`Work`/`Finance`/`Shopping`) have fixed
/// brand colours chosen for high contrast against the dark tab strip; on
/// first run each is also created as a `containers` record with a fixed id
/// (see [`ContainerKind::record_id`]) so the UI can list, rename and
/// recolour it like any user account.
/// `Custom(id)` is a user-defined account carrying its `containers` record
/// id — that id, not a colour, is the account's identity now (PRISM-2).
///
/// Derive `Copy` so the type can flow through `KeyCommand` and other
/// `Copy`-typed shell command enums without boxing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerKind {
    /// No account — default shared cookie/storage state.
    None,
    /// Personal account — violet (#7B61FF). Conventional "private life" bucket.
    Personal,
    /// Work account — blue (#3B82F6). Office accounts, business sites.
    Work,
    /// Finance account — green (#22C55E). Banking, payments, brokerage.
    Finance,
    /// Shopping account — orange (#F97316). E-commerce, marketplaces.
    Shopping,
    /// User-defined account, identified by its `containers` record id
    /// (`lumen_storage::containers`). The label and colour resolve through
    /// the accounts snapshot (`crate::lumen::accounts`).
    Custom(i64),
}

impl ContainerKind {
    /// Accent strip colour of a *built-in* account, or `None` for
    /// [`ContainerKind::None`] — and for [`ContainerKind::Custom`], whose
    /// colour lives in its `containers` record: resolve it through the
    /// accounts snapshot (`crate::lumen::accounts::Accounts::color_of`),
    /// which falls back to this method for the built-ins.
    ///
    /// Returned colour is fully opaque (`a = 255`). Caller draws a thin
    /// rounded vertical strip along the left edge of the tab button (DS-13).
    #[must_use]
    pub fn border_color(self) -> Option<Color> {
        match self {
            ContainerKind::None => None,
            ContainerKind::Personal => Some(Color { r: 0x7B, g: 0x61, b: 0xFF, a: 255 }),
            ContainerKind::Work => Some(Color { r: 0x3B, g: 0x82, b: 0xF6, a: 255 }),
            ContainerKind::Finance => Some(Color { r: 0x22, g: 0xC5, b: 0x5E, a: 255 }),
            ContainerKind::Shopping => Some(Color { r: 0xF9, g: 0x73, b: 0x16, a: 255 }),
            ContainerKind::Custom(_) => None,
        }
    }

    /// Fallback label of the account, without consulting the `containers`
    /// store: the built-ins answer their fixed names, a custom account its
    /// `"Account <id>"` placeholder. The user-chosen name of a custom
    /// record comes from the accounts snapshot
    /// (`crate::lumen::accounts::Accounts::display_name`), which falls
    /// back to this method when the record is gone.
    #[must_use]
    pub fn name(self) -> Cow<'static, str> {
        match self {
            ContainerKind::None => Cow::Borrowed("None"),
            ContainerKind::Personal => Cow::Borrowed("Personal"),
            ContainerKind::Work => Cow::Borrowed("Work"),
            ContainerKind::Finance => Cow::Borrowed("Finance"),
            ContainerKind::Shopping => Cow::Borrowed("Shopping"),
            ContainerKind::Custom(id) => Cow::Owned(format!("Account {id}")),
        }
    }

    /// The account's `containers` record id (PRISM-2): what the saved
    /// session stores and what [`Self::from_record_id`] maps back. `None`
    /// for [`ContainerKind::None`] — "no account" is not a record.
    #[must_use]
    pub fn record_id(self) -> Option<i64> {
        match self {
            ContainerKind::None => None,
            ContainerKind::Personal => Some(PERSONAL_ACCOUNT_ID),
            ContainerKind::Work => Some(WORK_ACCOUNT_ID),
            ContainerKind::Finance => Some(FINANCE_ACCOUNT_ID),
            ContainerKind::Shopping => Some(SHOPPING_ACCOUNT_ID),
            ContainerKind::Custom(id) => Some(id),
        }
    }

    /// The account a persisted record id stands for (PRISM-2 session
    /// restore): the four built-in ids map to their variants, anything
    /// else to a custom account. `None` — no account. A dangling id (its
    /// record deleted) still restores as `Custom(id)`: the account's data
    /// partition on disk remains addressable, only its label falls back.
    #[must_use]
    pub fn from_record_id(id: Option<i64>) -> Self {
        match id {
            None => ContainerKind::None,
            Some(PERSONAL_ACCOUNT_ID) => ContainerKind::Personal,
            Some(WORK_ACCOUNT_ID) => ContainerKind::Work,
            Some(FINANCE_ACCOUNT_ID) => ContainerKind::Finance,
            Some(SHOPPING_ACCOUNT_ID) => ContainerKind::Shopping,
            Some(other) => ContainerKind::Custom(other),
        }
    }

    /// Stable key of the account (PRISM-1) — the suffix that names an
    /// account's cookie jar and IndexedDB directory on disk and its rows in
    /// the in-memory storage maps.
    ///
    /// Unlike the enum's ordinal or [`ContainerKind::name`], this never
    /// changes between runs, so data written under it is found again after a
    /// restart. Built-ins are keyed by their fixed string; `Custom` by its
    /// `containers` record id (`custom-<id>`), which `AUTOINCREMENT` hands
    /// out once and never reuses (PRISM-2). The pre-PRISM-2
    /// `custom-<rgb>` keys named no real data: the command that could assign
    /// a `Custom` account was unreachable from the UI, so no migration.
    #[must_use]
    pub fn key(self) -> Cow<'static, str> {
        match self {
            ContainerKind::None => Cow::Borrowed("none"),
            ContainerKind::Personal => Cow::Borrowed("personal"),
            ContainerKind::Work => Cow::Borrowed("work"),
            ContainerKind::Finance => Cow::Borrowed("finance"),
            ContainerKind::Shopping => Cow::Borrowed("shopping"),
            ContainerKind::Custom(id) => Cow::Owned(format!("custom-{id}")),
        }
    }
}

impl Default for ContainerKind {
    /// Default container kind is [`ContainerKind::None`].
    fn default() -> Self {
        ContainerKind::None
    }
}

/// Separator between the origin and the account key in a partitioned
/// storage key (see [`storage_key`]): a control character no origin can
/// contain, so the origin is always the part before the first one.
const STORAGE_KEY_SEP: char = '\u{1F}';

/// Which state a tab reads and writes (PRISM-1): whose cookie bag and which
/// localStorage / IndexedDB / Service Worker registrations.
///
/// A tab without an account ([`ContainerKind::None`]) lives in [`TabPartition::Shared`]
/// — the profile's shared jar and stores, exactly what every tab used before
/// accounts existed. A tab with an account lives in that account's own
/// partition: the same origin yields another cookie jar and another storage
/// key, so one site in two tabs under different accounts is two logins side
/// by side. Changing a tab's account moves the tab to another partition and
/// leaves the previous one untouched.
///
/// PRISM-4: a tab without an account in an *isolated* workspace lives in
/// that workspace's own partition ([`TabPartition::Workspace`]) — accounts
/// and workspaces share one key system, built through [`TabPartition::resolve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabPartition {
    /// The shared partition — tabs without an account.
    Shared,
    /// The partition of one account. Never holds [`ContainerKind::None`]:
    /// build it through [`TabPartition::of`], which answers [`TabPartition::Shared`]
    /// for that case.
    Container(ContainerKind),
    /// The partition of one isolated workspace (PRISM-4) — its `workspaces`
    /// record id. Workspace isolation applies only where an account does not:
    /// [`TabPartition::resolve`] never returns it for a tab with an account.
    Workspace(i64),
}

impl Default for TabPartition {
    /// Default partition is [`TabPartition::Shared`].
    fn default() -> Self {
        TabPartition::Shared
    }
}

impl TabPartition {
    /// The partition of a tab assigned `container`: an account gives its own
    /// partition, [`ContainerKind::None`] the shared one.
    #[must_use]
    pub fn of(container: ContainerKind) -> Self {
        match container {
            ContainerKind::None => TabPartition::Shared,
            account => TabPartition::Container(account),
        }
    }

    /// The partition of a tab of account `container` inside the active
    /// workspace `workspace` (PRISM-4). An account always wins — a tab that
    /// reads an account's jar must not jump jars when the user switches
    /// workspaces. Without an account, an isolated workspace (`Some(id)`)
    /// gives the tab its own partition; otherwise the state is shared.
    #[must_use]
    pub fn resolve(container: ContainerKind, workspace: Option<i64>) -> Self {
        match TabPartition::of(container) {
            TabPartition::Shared => workspace.map_or(TabPartition::Shared, TabPartition::Workspace),
            partition => partition,
        }
    }

    /// Stable string key — `shared`, the account's [`ContainerKind::key`],
    /// or `ws-<id>` for a workspace (PRISM-4). Names the partition's files
    /// on disk.
    #[must_use]
    pub fn key(self) -> Cow<'static, str> {
        match self {
            TabPartition::Shared => Cow::Borrowed("shared"),
            TabPartition::Container(account) => account.key(),
            TabPartition::Workspace(id) => Cow::Owned(format!("ws-{id}")),
        }
    }
}

/// Storage key of `origin` inside partition `partition` (PRISM-1).
///
/// In the shared partition it is the origin itself — the keys (and so the
/// data) every store used before accounts existed stay as they were. In an
/// account or an isolated workspace the partition's key is appended after
/// [`STORAGE_KEY_SEP`], which no origin contains. [`storage_key_origin`]
/// takes a key back to its origin.
#[must_use]
pub(crate) fn storage_key(origin: &str, partition: TabPartition) -> String {
    match partition {
        TabPartition::Shared => origin.to_owned(),
        partition => format!("{origin}{STORAGE_KEY_SEP}{}", partition.key()),
    }
}

/// The `origin` part of a key built by [`storage_key`].
#[must_use]
pub(crate) fn storage_key_origin(key: &str) -> &str {
    key.split(STORAGE_KEY_SEP).next().unwrap_or(key)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_color_none_returns_none() {
        assert!(ContainerKind::None.border_color().is_none());
    }

    #[test]
    fn border_color_personal_is_violet() {
        let c = ContainerKind::Personal.border_color().expect("Personal has colour");
        assert_eq!((c.r, c.g, c.b, c.a), (0x7B, 0x61, 0xFF, 255));
    }

    #[test]
    fn border_color_work_is_blue() {
        let c = ContainerKind::Work.border_color().expect("Work has colour");
        assert_eq!((c.r, c.g, c.b, c.a), (0x3B, 0x82, 0xF6, 255));
    }

    #[test]
    fn border_color_finance_is_green() {
        let c = ContainerKind::Finance.border_color().expect("Finance has colour");
        assert_eq!((c.r, c.g, c.b, c.a), (0x22, 0xC5, 0x5E, 255));
    }

    #[test]
    fn border_color_shopping_is_orange() {
        let c = ContainerKind::Shopping.border_color().expect("Shopping has colour");
        assert_eq!((c.r, c.g, c.b, c.a), (0xF9, 0x73, 0x16, 255));
    }

    #[test]
    fn border_color_custom_comes_from_the_record_not_the_kind() {
        // A custom account's colour lives in its `containers` record; the
        // kind alone cannot answer it (resolved via the accounts snapshot).
        assert_eq!(ContainerKind::Custom(7).border_color(), None);
    }

    #[test]
    fn name_for_each_variant() {
        assert_eq!(ContainerKind::None.name(), "None");
        assert_eq!(ContainerKind::Personal.name(), "Personal");
        assert_eq!(ContainerKind::Work.name(), "Work");
        assert_eq!(ContainerKind::Finance.name(), "Finance");
        assert_eq!(ContainerKind::Shopping.name(), "Shopping");
        // Custom accounts answer a fallback label; the user-chosen name
        // comes from the accounts snapshot.
        assert_eq!(ContainerKind::Custom(7).name(), "Account 7");
    }

    #[test]
    fn record_id_roundtrips_through_from_record_id() {
        assert_eq!(ContainerKind::None.record_id(), None);
        assert_eq!(ContainerKind::from_record_id(None), ContainerKind::None);
        for kind in BUILTIN_KINDS {
            let id = kind.record_id().expect("built-in has a fixed record id");
            assert_eq!(ContainerKind::from_record_id(Some(id)), kind, "{kind:?} roundtrips");
        }
        let custom = ContainerKind::Custom(9);
        assert_eq!(custom.record_id(), Some(9));
        assert_eq!(ContainerKind::from_record_id(Some(9)), custom);
    }

    /// PRISM-3: the picker turns a row's record id into the kind through
    /// `from_record_id`, the same way session restore does — a `Custom(id)`
    /// built from a built-in's id would be another account as far as the
    /// partition is concerned, with a jar of its own.
    #[test]
    fn custom_twin_of_a_builtin_is_another_partition() {
        for kind in BUILTIN_KINDS {
            let id = kind.record_id().expect("built-in has a fixed record id");
            let twin = ContainerKind::Custom(id);
            assert_ne!(TabPartition::of(twin).key(), TabPartition::of(kind).key());
            assert_eq!(ContainerKind::from_record_id(twin.record_id()), kind);
        }
    }

    #[test]
    fn builtin_record_ids_are_the_reserved_storage_ids() {
        assert_eq!(ContainerKind::Personal.record_id(), Some(PERSONAL_ACCOUNT_ID));
        assert_eq!(ContainerKind::Work.record_id(), Some(WORK_ACCOUNT_ID));
        assert_eq!(ContainerKind::Finance.record_id(), Some(FINANCE_ACCOUNT_ID));
        assert_eq!(ContainerKind::Shopping.record_id(), Some(SHOPPING_ACCOUNT_ID));
    }

    #[test]
    fn dangling_record_id_still_restores_as_an_account() {
        // A deleted record must not collapse into "no account": the data
        // partition on disk stays addressable under the same key.
        let restored = ContainerKind::from_record_id(Some(999));
        assert_eq!(restored, ContainerKind::Custom(999));
        assert_eq!(restored.key(), "custom-999");
        assert_eq!(restored.name(), "Account 999");
    }

    #[test]
    fn default_is_none() {
        assert_eq!(ContainerKind::default(), ContainerKind::None);
    }

    #[test]
    fn kind_is_copy_and_eq() {
        // Compile-time-ish check: type implements Copy + Eq + Hash for KeyCommand wiring.
        let a = ContainerKind::Work;
        let b = a; // Copy
        assert_eq!(a, b);
        let mut map: std::collections::HashMap<ContainerKind, u32> = std::collections::HashMap::new();
        map.insert(ContainerKind::Personal, 1);
        assert_eq!(map.get(&ContainerKind::Personal), Some(&1));
    }

    #[test]
    fn partition_of_none_is_shared() {
        assert_eq!(TabPartition::of(ContainerKind::None), TabPartition::Shared);
        assert_eq!(TabPartition::default(), TabPartition::Shared);
    }

    #[test]
    fn partition_of_account_is_that_account() {
        assert_eq!(TabPartition::of(ContainerKind::Work), TabPartition::Container(ContainerKind::Work));
        assert_eq!(
            TabPartition::of(ContainerKind::Custom(7)),
            TabPartition::Container(ContainerKind::Custom(7))
        );
    }

    #[test]
    fn partition_key_is_stable_and_file_safe() {
        assert_eq!(TabPartition::Shared.key(), "shared");
        assert_eq!(TabPartition::of(ContainerKind::Personal).key(), "personal");
        assert_eq!(TabPartition::of(ContainerKind::Work).key(), "work");
        assert_eq!(TabPartition::of(ContainerKind::Finance).key(), "finance");
        assert_eq!(TabPartition::of(ContainerKind::Shopping).key(), "shopping");
        // Custom accounts key by their record id — stable across restarts.
        assert_eq!(TabPartition::of(ContainerKind::Custom(7)).key(), "custom-7");
        assert_eq!(TabPartition::of(ContainerKind::Custom(12)).key(), "custom-12");
        // PRISM-4: isolated workspaces key by their workspaces record id.
        assert_eq!(TabPartition::Workspace(7).key(), "ws-7");
        assert_eq!(TabPartition::Workspace(12).key(), "ws-12");
        // Every key is a plain file-name-safe token: no separators to escape.
        for kind in [ContainerKind::None, ContainerKind::Personal, ContainerKind::Custom(7)] {
            assert!(TabPartition::of(kind).key().chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        }
        assert!(TabPartition::Workspace(7).key().chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[test]
    fn resolve_gives_an_account_priority_over_the_workspace() {
        // PRISM-4: a tab with an account must not jump jars when the active
        // workspace is isolated — accounts and workspaces share one key system.
        assert_eq!(
            TabPartition::resolve(ContainerKind::Work, Some(7)),
            TabPartition::Container(ContainerKind::Work)
        );
    }

    #[test]
    fn resolve_sends_an_accountless_tab_to_the_isolated_workspace() {
        assert_eq!(TabPartition::resolve(ContainerKind::None, Some(7)), TabPartition::Workspace(7));
    }

    #[test]
    fn resolve_without_isolation_stays_shared() {
        assert_eq!(TabPartition::resolve(ContainerKind::None, None), TabPartition::Shared);
    }

    #[test]
    fn workspace_partitions_of_two_workspaces_stay_apart() {
        // Приёмка PRISM-4: two isolated workspaces on the same origin are two
        // independent sessions, and neither reads the shared partition.
        let origin = "https://example.com";
        let one = storage_key(origin, TabPartition::Workspace(1));
        let two = storage_key(origin, TabPartition::Workspace(2));
        assert_ne!(one, two);
        assert_ne!(one, origin);
        assert_eq!(storage_key_origin(&one), origin);
        assert_eq!(storage_key_origin(&two), origin);
    }

    #[test]
    fn storage_key_is_the_origin_in_the_shared_partition() {
        // Pre-existing keys (and so pre-existing data) must not move.
        assert_eq!(storage_key("https://example.com", TabPartition::Shared), "https://example.com");
        assert_eq!(storage_key_origin("https://example.com"), "https://example.com");
    }

    #[test]
    fn storage_key_separates_accounts_and_keeps_the_origin() {
        let origin = "https://bank.example:8443";
        let work = storage_key(origin, TabPartition::of(ContainerKind::Work));
        let finance = storage_key(origin, TabPartition::of(ContainerKind::Finance));
        assert_ne!(work, finance, "same origin + different account must isolate");
        assert_ne!(work, origin, "an account never reads the shared partition");
        assert_eq!(storage_key_origin(&work), origin);
        assert_eq!(storage_key_origin(&finance), origin);
    }

    #[test]
    fn storage_key_of_two_origins_in_one_account_stay_apart() {
        let partition = TabPartition::of(ContainerKind::Personal);
        assert_ne!(storage_key("https://a.example", partition), storage_key("https://b.example", partition));
    }

    #[test]
    fn partition_is_hashable_by_value() {
        let mut map: std::collections::HashMap<TabPartition, u8> = std::collections::HashMap::new();
        map.insert(TabPartition::Shared, 0);
        map.insert(TabPartition::Container(ContainerKind::Work), 1);
        assert_eq!(map.get(&TabPartition::Container(ContainerKind::Work)), Some(&1));
        assert_eq!(map.get(&TabPartition::Container(ContainerKind::Personal)), None);
    }
}
