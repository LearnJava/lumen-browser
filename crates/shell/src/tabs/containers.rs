//! Tab containers (7D.2): per-tab isolation for cookies/storage and a
//! coloured strip in the tab UI.
//!
//! A *container* is a logical bucket that scopes a tab's cookie jar, local
//! storage, IndexedDB and Service Worker registrations. Two tabs visiting
//! the same origin but in different containers see independent state — the
//! classic use case is signing into two accounts of the same site without
//! profile switching.
//!
//! At UI level, a non-`None` container draws a 3 px coloured vertical accent
//! strip on the tab button (DS-13) so the user can tell containers apart at
//! a glance. The colour comes from [`ContainerKind::border_color`].
//!
//! This module ships the data types ([`ContainerKind`], [`TabPartition`])
//! and pure helpers. Plumbing into `TabEntry` lives in
//! [`super::strip`]. The partition a tab reads is resolved in
//! `crates/shell/src/lumen/panel_data.rs` (`Lumen::active_partition`) and
//! consumed by the cookie jars (`lumen/cookie_jars.rs`), the storage
//! helpers (`storage_stores.rs`) and the Service Worker interceptors
//! (`resource_base.rs`), all keyed by [`TabPartition`] (PRISM-1).

// 7D.2 ships the data model and pure helpers ahead of the user-visible
// command surface: the chrome wiring that calls
// `KeyCommand::SetTabContainer(...)` with a non-`None` variant lands in a
// follow-up (PRISM-3). Tolerate dead-code warnings module-wide until then;
// cargo clippy with `-D warnings` would otherwise reject this commit even
// though every item is covered by unit tests.
#![allow(dead_code)]

use std::borrow::Cow;

use lumen_layout::Color;

/// Kind of tab container. Drives the border-top colour in the tab strip
/// and the isolation key for cookies/storage.
///
/// `None` means "no container" — the default, shared state.
///
/// Built-in kinds (`Personal`/`Work`/`Finance`/`Shopping`) have fixed
/// brand colours chosen for high contrast against the dark tab strip.
/// `Custom(r, g, b)` lets the user pick an arbitrary RGB colour for
/// user-defined containers.
///
/// Derive `Copy` so the type can flow through `KeyCommand` and other
/// `Copy`-typed shell command enums without boxing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerKind {
    /// No container — default shared cookie/storage state.
    None,
    /// Personal container — violet (#7B61FF). Conventional "private life" bucket.
    Personal,
    /// Work container — blue (#3B82F6). Office accounts, business sites.
    Work,
    /// Finance container — green (#22C55E). Banking, payments, brokerage.
    Finance,
    /// Shopping container — orange (#F97316). E-commerce, marketplaces.
    Shopping,
    /// User-defined container with an arbitrary RGB border colour.
    Custom(u8, u8, u8),
}

impl ContainerKind {
    /// Accent strip colour, or `None` for [`ContainerKind::None`].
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
            ContainerKind::Custom(r, g, b) => Some(Color { r, g, b, a: 255 }),
        }
    }

    /// Human-readable container name for UI labels.
    ///
    /// Returns `"None"` for [`ContainerKind::None`] and `"Custom"` for
    /// every [`ContainerKind::Custom`] regardless of its RGB tuple — the
    /// per-instance label is the user's responsibility to maintain.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ContainerKind::None => "None",
            ContainerKind::Personal => "Personal",
            ContainerKind::Work => "Work",
            ContainerKind::Finance => "Finance",
            ContainerKind::Shopping => "Shopping",
            ContainerKind::Custom(_, _, _) => "Custom",
        }
    }

    /// Stable key of the container (PRISM-1) — the suffix that names an
    /// account's cookie jar and IndexedDB directory on disk and its rows in
    /// the in-memory storage maps.
    ///
    /// Unlike the enum's ordinal or [`ContainerKind::name`], this never
    /// changes between runs, so data written under it is found again after a
    /// restart. `Custom` is keyed by its RGB tuple.
    #[must_use]
    pub fn key(self) -> Cow<'static, str> {
        match self {
            ContainerKind::None => Cow::Borrowed("none"),
            ContainerKind::Personal => Cow::Borrowed("personal"),
            ContainerKind::Work => Cow::Borrowed("work"),
            ContainerKind::Finance => Cow::Borrowed("finance"),
            ContainerKind::Shopping => Cow::Borrowed("shopping"),
            ContainerKind::Custom(r, g, b) => Cow::Owned(format!("custom-{r:02x}{g:02x}{b:02x}")),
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
/// One key serves cookies, storage and Service Workers; PRISM-4 adds the
/// workspace partition as another variant of this same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabPartition {
    /// The shared partition — tabs without an account.
    Shared,
    /// The partition of one account. Never holds [`ContainerKind::None`]:
    /// build it through [`TabPartition::of`], which answers [`TabPartition::Shared`]
    /// for that case.
    Container(ContainerKind),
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

    /// Stable string key — `shared`, or the account's [`ContainerKind::key`].
    /// Names the account's files on disk.
    #[must_use]
    pub fn key(self) -> Cow<'static, str> {
        match self {
            TabPartition::Shared => Cow::Borrowed("shared"),
            TabPartition::Container(account) => account.key(),
        }
    }
}

/// Storage key of `origin` inside partition `partition` (PRISM-1).
///
/// In the shared partition it is the origin itself — the keys (and so the
/// data) every store used before accounts existed stay as they were. In an
/// account the account's key is appended after [`STORAGE_KEY_SEP`], which no
/// origin contains. [`storage_key_origin`] takes a key back to its origin.
#[must_use]
pub(crate) fn storage_key(origin: &str, partition: TabPartition) -> String {
    match partition {
        TabPartition::Shared => origin.to_owned(),
        TabPartition::Container(account) => format!("{origin}{STORAGE_KEY_SEP}{}", account.key()),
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
    fn border_color_custom_uses_given_rgb() {
        let c = ContainerKind::Custom(10, 20, 30).border_color().expect("Custom has colour");
        assert_eq!((c.r, c.g, c.b, c.a), (10, 20, 30, 255));
    }

    #[test]
    fn name_for_each_variant() {
        assert_eq!(ContainerKind::None.name(), "None");
        assert_eq!(ContainerKind::Personal.name(), "Personal");
        assert_eq!(ContainerKind::Work.name(), "Work");
        assert_eq!(ContainerKind::Finance.name(), "Finance");
        assert_eq!(ContainerKind::Shopping.name(), "Shopping");
        assert_eq!(ContainerKind::Custom(0, 0, 0).name(), "Custom");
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
            TabPartition::of(ContainerKind::Custom(1, 2, 3)),
            TabPartition::Container(ContainerKind::Custom(1, 2, 3))
        );
    }

    #[test]
    fn partition_key_is_stable_and_file_safe() {
        assert_eq!(TabPartition::Shared.key(), "shared");
        assert_eq!(TabPartition::of(ContainerKind::Personal).key(), "personal");
        assert_eq!(TabPartition::of(ContainerKind::Work).key(), "work");
        assert_eq!(TabPartition::of(ContainerKind::Finance).key(), "finance");
        assert_eq!(TabPartition::of(ContainerKind::Shopping).key(), "shopping");
        assert_eq!(TabPartition::of(ContainerKind::Custom(10, 20, 255)).key(), "custom-0a14ff");
        // Every key is a plain file-name-safe token: no separators to escape.
        for kind in [ContainerKind::None, ContainerKind::Personal, ContainerKind::Custom(0, 0, 0)] {
            assert!(TabPartition::of(kind).key().chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        }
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
