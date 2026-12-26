//! SQLite memory backend: one table, FTS5 trigram index, WAL mode.
//!
//! [`SqliteStore`] reads and writes the database file directly (command-line
//! tools). Servers use [`super::sqlite_mem::MemSqliteStore`], which keeps a
//! copy in memory and writes changes back to the file.

use super::{Backend, Change, MemoryItem, apply_changes};
use crate::fail::{Fail, Kind};
use crate::util;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct SqliteStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memories(
  id TEXT PRIMARY KEY, owner TEXT NOT NULL, text TEXT NOT NULL, tags TEXT NOT NULL,
  date TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL, status TEXT NOT NULL,
  source TEXT NOT NULL, reason TEXT NOT NULL, expires TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS memories_owner ON memories(owner);
CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(text, tags, content='memories', content_rowid='rowid', tokenize='trigram');
CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
  INSERT INTO memories_fts(rowid, text, tags) VALUES (new.rowid, new.text, new.tags); END;
CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
  INSERT INTO memories_fts(memories_fts, rowid, text, tags) VALUES('delete', old.rowid, old.text, old.tags); END;
CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
  INSERT INTO memories_fts(memories_fts, rowid, text, tags) VALUES('delete', old.rowid, old.text, old.tags);
  INSERT INTO memories_fts(rowid, text, tags) VALUES (new.rowid, new.text, new.tags); END;
";

pub(super) const COLS: &str = "id, owner, text, tags, date, created, updated, status, source, reason, expires";

pub(super) fn row(r: &rusqlite::Row) -> rusqlite::Result<MemoryItem> {
    let tags: String = r.get(3)?;
    Ok(MemoryItem {
        id: r.get(0)?,
        owner: r.get(1)?,
        text: r.get(2)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        date: r.get(4)?,
        created: r.get(5)?,
        updated: r.get(6)?,
        status: r.get(7)?,
        source: r.get(8)?,
        reason: r.get(9)?,
        expires: r.get(10)?,
    })
}

pub(super) fn e(x: rusqlite::Error) -> String {
    format!("sqlite: {x}")
}

/// Refuse symlinks, create the folder, open the file in WAL mode with the schema.
pub(super) fn open_file(path: &Path) -> Result<Connection, String> {
    let is_link = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    if is_link(path) || path.parent().is_some_and(is_link) {
        return Err(format!("{}: memory database and its folder must not be symlinks", path.display()));
    }
    if let Some(d) = path.parent()
        && !d.as_os_str().is_empty()
    {
        std::fs::create_dir_all(d).map_err(|x| format!("{}: {x}", d.display()))?;
    }
    let conn = Connection::open(path).map_err(e)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
    conn.pragma_update(None, "journal_mode", "WAL").map_err(e)?;
    conn.execute_batch(SCHEMA).map_err(e)?;
    Ok(conn)
}

pub(super) fn insert(c: &Connection, m: &MemoryItem) -> Result<(), String> {
    c.execute(
        &format!("INSERT INTO memories({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
        params![m.id, m.owner, m.text, serde_json::to_string(&m.tags).unwrap(), m.date, m.created, m.updated, m.status, m.source, m.reason, m.expires],
    )
    .map_err(e)?;
    Ok(())
}

/// Insert or overwrite the row with this id (the FTS triggers follow).
pub(super) fn upsert(c: &Connection, m: &MemoryItem) -> Result<(), String> {
    c.execute(
        &format!(
            "INSERT INTO memories({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(id) DO UPDATE SET owner=excluded.owner, text=excluded.text, \
             tags=excluded.tags, date=excluded.date, created=excluded.created, updated=excluded.updated, status=excluded.status, source=excluded.source, \
             reason=excluded.reason, expires=excluded.expires"
        ),
        params![m.id, m.owner, m.text, serde_json::to_string(&m.tags).unwrap(), m.date, m.created, m.updated, m.status, m.source, m.reason, m.expires],
    )
    .map_err(e)?;
    Ok(())
}

pub(super) fn query(c: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<MemoryItem>, String> {
    let mut st = c.prepare(sql).map_err(e)?;
    let rows = st.query_map(p, row).map_err(e)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(e)
}

pub(super) fn get(c: &Connection, id: &str) -> Result<Option<MemoryItem>, String> {
    c.query_row(&format!("SELECT {COLS} FROM memories WHERE id=?1"), [id], row).optional().map_err(e)
}

pub(super) fn all(c: &Connection) -> Result<Vec<MemoryItem>, String> {
    query(c, &format!("SELECT {COLS} FROM memories ORDER BY owner, date, created, id"), &[])
}

/// Apply changes for one owner in one write transaction; returns the rows
/// written (as stored).
pub(super) fn apply_on(c: &mut Connection, owner: &str, changes: &[Change]) -> Result<Vec<MemoryItem>, Fail> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
    // Load the owner's current rows inside the write transaction and reuse
    // the shared change logic so both backends behave identically.
    let mut items: Vec<MemoryItem> = {
        let mut st = tx.prepare(&format!("SELECT {COLS} FROM memories WHERE owner=?1")).map_err(e)?;
        st.query_map([owner], row).map_err(e)?.collect::<Result<_, _>>().map_err(e)?
    };
    let before: Vec<String> = items.iter().map(|m| m.id.clone()).collect();
    if let Some(Change::Insert(m)) = changes.iter().find(|c| matches!(c, Change::Insert(m) if !before.contains(&m.id)))
        && tx.query_row("SELECT 1 FROM memories WHERE id=?1", [&m.id], |_| Ok(())).optional().map_err(e)?.is_some()
    {
        return Err(Kind::Exists.with(format!("memory {} already exists", m.id)));
    }
    apply_changes(&mut items, owner, changes)?;
    crate::accept::begin()?;
    let mut written = Vec::new();
    for c in changes {
        match c {
            Change::Insert(m) => {
                insert(&tx, m)?;
                written.push(m.clone());
            }
            Change::Replace { item: m, .. } => {
                tx.execute(
                    "UPDATE memories SET text=?2, tags=?3, date=?4, created=?5, updated=?6, status=?7, source=?8, reason=?9, expires=?10 WHERE id=?1",
                    params![m.id, m.text, serde_json::to_string(&m.tags).unwrap(), m.date, m.created, m.updated, m.status, m.source, m.reason, m.expires],
                )
                .map_err(e)?;
                // the owner never changes in a replace
                written.push(MemoryItem { owner: owner.to_string(), ..m.clone() });
            }
        }
    }
    tx.commit().map_err(e)?;
    Ok(written)
}

pub(super) fn replace_all_on(c: &mut Connection, items: &[MemoryItem]) -> Result<(), String> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
    tx.execute("DELETE FROM memories", []).map_err(e)?;
    for m in items {
        insert(&tx, m)?;
    }
    tx.commit().map_err(e)
}

/// Delete rows so that no page of the file has their text: not in the table, the
/// search index, the free pages or the log. What stays for now is told.
pub(super) fn purge_on(c: &mut Connection, ids: &[String]) -> Result<Vec<String>, String> {
    c.pragma_update(None, "secure_delete", true).map_err(e)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
    for id in ids {
        tx.execute("DELETE FROM memories WHERE id=?1", [id]).map_err(e)?;
    }
    tx.execute("INSERT INTO memories_fts(memories_fts) VALUES('rebuild')", []).map_err(e)?;
    tx.commit().map_err(e)?;
    let clean = || -> Result<bool, String> {
        c.execute_batch("VACUUM").map_err(e)?;
        c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0)).map(|busy| busy == 0).map_err(e)
    };
    Ok(match clean() {
        Ok(true) => Vec::new(),
        Ok(false) => vec!["another program reads the database, so its log (-wal) may have the old text until that ends".into()],
        Err(x) => vec![format!("the entry is deleted, but the free space of the database was not cleaned: {x}")],
    })
}

/// Search candidates: FTS5 trigram match when every term has 3 or more
/// characters, else every row of the owner.
pub(super) fn candidates_on(c: &Connection, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
    let owner = owner.unwrap_or("");
    if !terms.is_empty() && terms.iter().all(|t| t.chars().count() >= 3) {
        let q = terms.iter().map(|t| format!("\"{}\"", t.replace('"', "\"\""))).collect::<Vec<_>>().join(" AND ");
        let cols: String = COLS.split(", ").map(|c| format!("m.{c}")).collect::<Vec<_>>().join(", ");
        return query(
            c,
            &format!("SELECT {cols} FROM memories m JOIN memories_fts f ON f.rowid = m.rowid WHERE memories_fts MATCH ?1 AND (?2 = '' OR m.owner = ?2)"),
            &[&q, &owner],
        );
    }
    query(c, &format!("SELECT {COLS} FROM memories WHERE (?1 = '' OR owner = ?1)"), &[&owner])
}

/// Change detector of a database file (the file and its WAL).
pub(super) fn file_signature(path: &Path) -> String {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    // always as they are now: the store may have written since a check began
    let ((a, b), _) = util::stamp_now(path);
    let ((c, d), _) = util::stamp_now(Path::new(&wal));
    format!("{a}:{b}:{c}:{d}")
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = open_file(path)?;
        Ok(SqliteStore { path: path.to_path_buf(), conn: Mutex::new(conn) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Backend for SqliteStore {
    fn kind(&self) -> &'static str {
        "sqlite"
    }
    fn location(&self) -> &Path {
        &self.path
    }
    fn all(&self) -> Result<Vec<MemoryItem>, String> {
        all(&self.conn())
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        get(&self.conn(), id)
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), Fail> {
        apply_on(&mut self.conn(), owner, changes).map(|_| ())
    }
    fn purge(&self, _owner: &str, ids: &[String]) -> Result<Vec<String>, String> {
        purge_on(&mut self.conn(), ids)
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        replace_all_on(&mut self.conn(), items)
    }
    fn signature(&self) -> String {
        file_signature(&self.path)
    }
    fn candidates(&self, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
        candidates_on(&self.conn(), terms, owner)
    }
    fn accepted(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        super::sqlite_mem::with_unwritten(&self.path, || self.all())
    }
}
