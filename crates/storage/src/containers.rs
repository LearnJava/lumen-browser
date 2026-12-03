//! Named accounts («Призма» PRISM-2) — persistent records behind a tab's
//! account (cookie/storage partition, PRISM-1).
//!
//! An *account* answers "who am I on this site": a named, coloured bucket a
//! tab can be assigned to, giving it its own cookies, localStorage,
//! IndexedDB and Service Worker registrations. The isolation mechanics live
//! in the shell (`crates/shell/src/tabs/containers.rs` — [`TabPartition`],
//! `CookieJars`); this store owns the durable part — the record list the UI
//! lists, renames and recolours, and whose ids name accounts across
//! restarts (a tab saved with account id 7 finds its account again after a
//! reboot).
//!
//! The four built-in accounts are seeded by the shell on first run with
//! fixed record ids ([`PERSONAL_ACCOUNT_ID`], [`WORK_ACCOUNT_ID`],
//! [`FINANCE_ACCOUNT_ID`], [`SHOPPING_ACCOUNT_ID`]) so a saved session can
//! map the built-in shell variants to rows and back. User-created accounts
//! get the next free row id; ids are never reused by this store.

use std::path::Path;
use std::sync::Mutex;

use lumen_core::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension};

use crate::migrations::{run_migrations, set_common_pragmas, Migration};

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
    CREATE TABLE IF NOT EXISTS containers (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        name       TEXT NOT NULL UNIQUE,
        color      TEXT NOT NULL DEFAULT '',
        position   INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS containers_position_idx
        ON containers(position ASC);
    "#,
}];

/// Record id reserved for the built-in «Personal» account (seeded on first
/// run). Fixed so a saved session can map the shell's built-in variants to
/// rows and back without a lookup.
pub const PERSONAL_ACCOUNT_ID: i64 = 1;
/// Record id reserved for the built-in «Work» account.
pub const WORK_ACCOUNT_ID: i64 = 2;
/// Record id reserved for the built-in «Finance» account.
pub const FINANCE_ACCOUNT_ID: i64 = 3;
/// Record id reserved for the built-in «Shopping» account.
pub const SHOPPING_ACCOUNT_ID: i64 = 4;

/// One named account: a row of the `containers` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRecord {
    /// Stable id — names the account across restarts (session column,
    /// partition key suffix on disk).
    pub id: i64,
    /// User-visible label (e.g. «Работа»).
    pub name: String,
    /// CSS colour for the UI accent strip (`#RRGGBB`).
    pub color: String,
    /// Display order in the account list (lower first).
    pub position: i64,
    /// Unix seconds when the account was created.
    pub created_at: i64,
}

/// SQLite-backed registry of named accounts.
pub struct Containers {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for Containers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Containers").finish()
    }
}

impl Containers {
    /// Open an on-disk store at `path` (e.g. `<data>/containers.db`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)
            .map_err(|e| Error::Storage(format!("containers open: {e}")))?;
        Self::init(conn)
    }

    /// Open an in-memory store (tests, sessions without persistent state).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()
            .map_err(|e| Error::Storage(format!("containers open_in_memory: {e}")))?;
        Self::init(conn)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        set_common_pragmas(&conn)
            .map_err(|e| Error::Storage(format!("containers pragmas: {e}")))?;
        run_migrations(&mut conn, MIGRATIONS)
            .map_err(|e| Error::Storage(format!("containers init: {e}")))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Create an account; `position` defaults to `MAX(existing)+1`.
    /// Returns the record id the account keeps for its lifetime — ids are
    /// handed out by `AUTOINCREMENT` and never reused, so data on disk named
    /// by a deleted id stays addressable (and a dangling session reference
    /// can never alias a different account).
    pub fn create(&self, name: &str, color: &str, created_at: i64) -> Result<i64> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        let next_pos: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM containers",
                [],
                |r| r.get(0),
            )
            .map_err(|e| Error::Storage(format!("containers next_pos: {e}")))?;
        conn.execute(
            "INSERT INTO containers (name, color, position, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![name, color, next_pos, created_at],
        )
        .map_err(|e| Error::Storage(format!("containers create: {e}")))?;
        Ok(conn.last_insert_rowid())
    }

    /// Insert a record with an explicit id — how the shell seeds the four
    /// built-in accounts ([`PERSONAL_ACCOUNT_ID`] and friends) so their ids
    /// stay fixed no matter what user accounts were created before.
    pub fn insert_with_id(
        &self,
        id: i64,
        name: &str,
        color: &str,
        position: i64,
        created_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.execute(
            "INSERT INTO containers (id, name, color, position, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, color, position, created_at],
        )
        .map_err(|e| Error::Storage(format!("containers insert_with_id: {e}")))?;
        Ok(())
    }

    /// The record with id `id`, or `None` when no such account exists.
    pub fn get(&self, id: i64) -> Result<Option<ContainerRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.query_row(
            "SELECT id, name, color, position, created_at FROM containers WHERE id = ?1",
            params![id],
            row_to_record,
        )
        .optional()
        .map_err(|e| Error::Storage(format!("containers get: {e}")))
    }

    /// The record named `name`, or `None`.
    pub fn get_by_name(&self, name: &str) -> Result<Option<ContainerRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.query_row(
            "SELECT id, name, color, position, created_at FROM containers WHERE name = ?1",
            params![name],
            row_to_record,
        )
        .optional()
        .map_err(|e| Error::Storage(format!("containers get_by_name: {e}")))
    }

    /// All accounts in display order (`position` ASC).
    pub fn list_all(&self) -> Result<Vec<ContainerRecord>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, color, position, created_at
                 FROM containers ORDER BY position ASC",
            )
            .map_err(|e| Error::Storage(format!("containers list prepare: {e}")))?;
        let rows = stmt
            .query_map([], row_to_record)
            .map_err(|e| Error::Storage(format!("containers list query: {e}")))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| Error::Storage(format!("containers row: {e}")))?);
        }
        Ok(out)
    }

    /// Rename the account (`UNIQUE` — fails when the name is taken).
    pub fn rename(&self, id: i64, new_name: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.execute("UPDATE containers SET name = ?1 WHERE id = ?2", params![new_name, id])
            .map_err(|e| Error::Storage(format!("containers rename: {e}")))?;
        Ok(())
    }

    /// Change the account's accent colour (`#RRGGBB` string).
    pub fn set_color(&self, id: i64, color: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.execute("UPDATE containers SET color = ?1 WHERE id = ?2", params![color, id])
            .map_err(|e| Error::Storage(format!("containers set_color: {e}")))?;
        Ok(())
    }

    /// Move the account in the display order.
    pub fn set_position(&self, id: i64, position: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.execute("UPDATE containers SET position = ?1 WHERE id = ?2", params![position, id])
            .map_err(|e| Error::Storage(format!("containers set_position: {e}")))?;
        Ok(())
    }

    /// Delete the account record. Callers are responsible for unassigning
    /// the account from tabs (UI wiring lands with PRISM-3).
    pub fn delete(&self, id: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        conn.execute("DELETE FROM containers WHERE id = ?1", params![id])
            .map_err(|e| Error::Storage(format!("containers delete: {e}")))?;
        Ok(())
    }

    /// Number of account records.
    pub fn count(&self) -> Result<i64> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::Storage("containers mutex poisoned".into()))?;
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM containers", [], |r| r.get(0))
            .map_err(|e| Error::Storage(format!("containers count: {e}")))?;
        Ok(n)
    }
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ContainerRecord> {
    Ok(ContainerRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        position: row.get(3)?,
        created_at: row.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make() -> Containers {
        Containers::open_in_memory().unwrap()
    }

    #[test]
    fn create_and_get_roundtrip() {
        let c = make();
        let id = c.create("Работа", "#3B82F6", 100).unwrap();
        let r = c.get(id).unwrap().unwrap();
        assert_eq!(r.name, "Работа");
        assert_eq!(r.color, "#3B82F6");
        assert_eq!(r.position, 0);
    }

    #[test]
    fn builtin_ids_are_stable_constants() {
        assert_eq!(PERSONAL_ACCOUNT_ID, 1);
        assert_eq!(WORK_ACCOUNT_ID, 2);
        assert_eq!(FINANCE_ACCOUNT_ID, 3);
        assert_eq!(SHOPPING_ACCOUNT_ID, 4);
    }

    #[test]
    fn insert_with_id_keeps_the_explicit_id() {
        let c = make();
        c.insert_with_id(PERSONAL_ACCOUNT_ID, "Personal", "#7B61FF", 0, 100).unwrap();
        assert_eq!(c.get(PERSONAL_ACCOUNT_ID).unwrap().unwrap().name, "Personal");
    }

    #[test]
    fn create_picks_a_free_id_beyond_the_builtins() {
        let c = make();
        for (pos, id) in [PERSONAL_ACCOUNT_ID, WORK_ACCOUNT_ID, FINANCE_ACCOUNT_ID, SHOPPING_ACCOUNT_ID]
            .iter()
            .enumerate()
        {
            c.insert_with_id(*id, &format!("b{pos}"), "", pos as i64, 100).unwrap();
        }
        let custom = c.create("Мой", "#112233", 200).unwrap();
        assert!(custom > SHOPPING_ACCOUNT_ID, "custom id must not collide with builtins, got {custom}");
        assert_eq!(c.get(custom).unwrap().unwrap().position, 4);
    }

    #[test]
    fn duplicate_name_fails() {
        let c = make();
        c.create("X", "", 100).unwrap();
        assert!(c.create("X", "", 200).is_err());
    }

    #[test]
    fn position_auto_increments() {
        let c = make();
        let a = c.create("A", "", 100).unwrap();
        let b = c.create("B", "", 200).unwrap();
        let d = c.create("C", "", 300).unwrap();
        assert_eq!(c.get(a).unwrap().unwrap().position, 0);
        assert_eq!(c.get(b).unwrap().unwrap().position, 1);
        assert_eq!(c.get(d).unwrap().unwrap().position, 2);
    }

    #[test]
    fn list_all_ordered_by_position() {
        let c = make();
        c.create("Last", "", 300).unwrap();
        c.create("Mid", "", 100).unwrap();
        let top = c.create("First", "", 50).unwrap();
        c.set_position(top, -1).unwrap();
        let names: Vec<String> = c.list_all().unwrap().into_iter().map(|r| r.name).collect();
        assert_eq!(names, vec!["First", "Last", "Mid"]);
    }

    #[test]
    fn rename_and_get_by_name() {
        let c = make();
        let id = c.create("Old", "", 100).unwrap();
        c.rename(id, "New").unwrap();
        assert_eq!(c.get_by_name("New").unwrap().unwrap().id, id);
        assert!(c.get_by_name("Old").unwrap().is_none());
    }

    #[test]
    fn set_color_and_position() {
        let c = make();
        let id = c.create("X", "#000000", 100).unwrap();
        c.set_color(id, "#FF0000").unwrap();
        c.set_position(id, 7).unwrap();
        let r = c.get(id).unwrap().unwrap();
        assert_eq!(r.color, "#FF0000");
        assert_eq!(r.position, 7);
    }

    #[test]
    fn delete_removes() {
        let c = make();
        let id = c.create("X", "", 100).unwrap();
        c.delete(id).unwrap();
        assert!(c.get(id).unwrap().is_none());
    }

    #[test]
    fn deleted_id_is_not_reused_by_create() {
        let c = make();
        let id = c.create("X", "", 100).unwrap();
        c.delete(id).unwrap();
        let next = c.create("Y", "", 100).unwrap();
        assert!(next > id, "ids must never be reused, got {next} after deleting {id}");
    }

    #[test]
    fn cyrillic_name() {
        let c = make();
        let id = c.create("Личное", "#7B61FF", 100).unwrap();
        assert_eq!(c.get(id).unwrap().unwrap().name, "Личное");
    }

    #[test]
    fn count_and_get_missing() {
        let c = make();
        assert_eq!(c.count().unwrap(), 0);
        c.create("A", "", 100).unwrap();
        assert_eq!(c.count().unwrap(), 1);
        assert!(c.get(999).unwrap().is_none());
        assert!(c.get_by_name("nope").unwrap().is_none());
    }
}
