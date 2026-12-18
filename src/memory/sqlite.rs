//! SQLite memory backend: one table, FTS5 trigram index, WAL mode.

use super::{Backend, Change, MemoryItem, apply_changes};
use crate::util;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct SqliteStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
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

const COLS: &str = "id, owner, text, tags, date, created, updated, status, source, reason, expires";

fn row(r: &rusqlite::Row) -> rusqlite::Result<MemoryItem> {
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

fn e(x: rusqlite::Error) -> String {
    format!("sqlite: {x}")
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self, String> {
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
        Ok(SqliteStore { path: path.to_path_buf(), conn: Mutex::new(conn) })
    }

    fn insert(tx: &rusqlite::Transaction, m: &MemoryItem) -> Result<(), String> {
        tx.execute(
            &format!("INSERT INTO memories({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
            params![m.id, m.owner, m.text, serde_json::to_string(&m.tags).unwrap(), m.date, m.created, m.updated, m.status, m.source, m.reason, m.expires],
        )
        .map_err(e)?;
        Ok(())
    }

    fn query(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<MemoryItem>, String> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = c.prepare(sql).map_err(e)?;
        let rows = st.query_map(p, row).map_err(e)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(e)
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
        self.query(&format!("SELECT {COLS} FROM memories ORDER BY owner, date, created, id"), &[])
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        c.query_row(&format!("SELECT {COLS} FROM memories WHERE id=?1"), [id], row).optional().map_err(e)
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), String> {
        let mut c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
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
            return Err(format!("memory {} already exists", m.id));
        }
        apply_changes(&mut items, owner, changes)?;
        for c in changes {
            match c {
                Change::Insert(m) => Self::insert(&tx, m)?,
                Change::Replace { item: m, .. } => {
                    tx.execute(
                        "UPDATE memories SET text=?2, tags=?3, date=?4, created=?5, updated=?6, status=?7, source=?8, reason=?9, expires=?10 WHERE id=?1",
                        params![m.id, m.text, serde_json::to_string(&m.tags).unwrap(), m.date, m.created, m.updated, m.status, m.source, m.reason, m.expires],
                    )
                    .map_err(e)?;
                }
            }
        }
        tx.commit().map_err(e)
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        let mut c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
        tx.execute("DELETE FROM memories", []).map_err(e)?;
        for m in items {
            Self::insert(&tx, m)?;
        }
        tx.commit().map_err(e)
    }
    fn signature(&self) -> String {
        let mut wal = self.path.as_os_str().to_owned();
        wal.push("-wal");
        let (a, b) = util::stamp(&self.path);
        let (c, d) = util::stamp(Path::new(&wal));
        format!("{a}:{b}:{c}:{d}")
    }
    fn candidates(&self, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
        let owner = owner.unwrap_or("");
        if !terms.is_empty() && terms.iter().all(|t| t.chars().count() >= 3) {
            let q = terms.iter().map(|t| format!("\"{}\"", t.replace('"', "\"\""))).collect::<Vec<_>>().join(" AND ");
            let cols: String = COLS.split(", ").map(|c| format!("m.{c}")).collect::<Vec<_>>().join(", ");
            return self.query(
                &format!("SELECT {cols} FROM memories m JOIN memories_fts f ON f.rowid = m.rowid WHERE memories_fts MATCH ?1 AND (?2 = '' OR m.owner = ?2)"),
                &[&q, &owner],
            );
        }
        self.query(&format!("SELECT {COLS} FROM memories WHERE (?1 = '' OR owner = ?1)"), &[&owner])
    }
}
