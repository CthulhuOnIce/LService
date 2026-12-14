//! SQLite storage: owner credentials, login sessions, audit log and action run history.
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;

pub struct Db {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sessions (
  token_hash TEXT PRIMARY KEY,
  created INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  stepup_until INTEGER NOT NULL DEFAULT 0,
  user_agent TEXT NOT NULL DEFAULT '',
  ip TEXT NOT NULL DEFAULT '',
  method TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS passkeys (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  public_key BLOB NOT NULL,
  sign_count INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  last_used INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL,
  ip TEXT NOT NULL,
  action TEXT NOT NULL,
  detail TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS runs (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL,
  app_name TEXT NOT NULL,
  started INTEGER NOT NULL,
  finished INTEGER,
  status TEXT NOT NULL,
  trigger TEXT NOT NULL,
  output TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS runs_app ON runs(app_id, started);
"#;

#[derive(Serialize)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: i64,
    pub ip: String,
    pub action: String,
    pub detail: String,
}

#[derive(Serialize, Clone)]
pub struct RunRow {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub started: i64,
    pub finished: Option<i64>,
    pub status: String,
    pub trigger: String,
    pub output: String,
}

#[derive(Serialize, Clone)]
pub struct SessionRow {
    pub id: String,
    pub created: i64,
    pub last_seen: i64,
    pub user_agent: String,
    pub ip: String,
    pub method: String,
}

#[derive(Clone)]
pub struct PasskeyRow {
    pub id: String,
    pub name: String,
    pub public_key: Vec<u8>,
    pub sign_count: u32,
    pub created: i64,
    pub last_used: i64,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        Self { conn: Mutex::new(conn) }
    }

    pub fn get(&self, k: &str) -> Option<String> {
        self.conn.lock().query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0)).optional().ok().flatten()
    }
    pub fn set(&self, k: &str, v: &str) {
        let _ = self.conn.lock().execute("INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v", params![k, v]);
    }
    pub fn del(&self, k: &str) {
        let _ = self.conn.lock().execute("DELETE FROM kv WHERE k=?1", [k]);
    }

    // ---- sessions
    pub fn session_create(&self, token_hash: &str, ua: &str, ip: &str, method: &str) {
        let t = now();
        let _ = self.conn.lock().execute(
            "INSERT INTO sessions(token_hash,created,last_seen,user_agent,ip,method) VALUES(?1,?2,?2,?3,?4,?5)",
            params![token_hash, t, ua, ip, method],
        );
    }
    /// Returns (created, last_seen, stepup_until) if the session exists.
    pub fn session_get(&self, token_hash: &str) -> Option<(i64, i64, i64)> {
        self.conn
            .lock()
            .query_row("SELECT created,last_seen,stepup_until FROM sessions WHERE token_hash=?1", [token_hash], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .ok()
            .flatten()
    }
    pub fn session_touch(&self, token_hash: &str) {
        let _ = self.conn.lock().execute("UPDATE sessions SET last_seen=?2 WHERE token_hash=?1", params![token_hash, now()]);
    }
    pub fn session_stepup(&self, token_hash: &str, until: i64) {
        let _ = self.conn.lock().execute("UPDATE sessions SET stepup_until=?2 WHERE token_hash=?1", params![token_hash, until]);
    }
    pub fn session_delete(&self, token_hash: &str) {
        let _ = self.conn.lock().execute("DELETE FROM sessions WHERE token_hash=?1", [token_hash]);
    }
    pub fn session_delete_prefix(&self, id_prefix: &str) {
        let _ = self.conn.lock().execute("DELETE FROM sessions WHERE substr(token_hash,1,16)=?1", [id_prefix]);
    }
    pub fn sessions_clear(&self) {
        let _ = self.conn.lock().execute("DELETE FROM sessions", []);
    }
    pub fn sessions_prune(&self, max_idle_secs: i64) {
        let _ = self.conn.lock().execute("DELETE FROM sessions WHERE last_seen < ?1", [now() - max_idle_secs]);
    }
    pub fn sessions_list(&self) -> Vec<SessionRow> {
        let c = self.conn.lock();
        let mut st = c
            .prepare("SELECT substr(token_hash,1,16),created,last_seen,user_agent,ip,method FROM sessions ORDER BY last_seen DESC")
            .unwrap();
        st.query_map([], |r| {
            Ok(SessionRow { id: r.get(0)?, created: r.get(1)?, last_seen: r.get(2)?, user_agent: r.get(3)?, ip: r.get(4)?, method: r.get(5)? })
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    // ---- passkeys
    pub fn passkey_add(&self, id: &str, name: &str, pk: &[u8], count: u32) {
        let _ = self.conn.lock().execute(
            "INSERT OR REPLACE INTO passkeys(id,name,public_key,sign_count,created) VALUES(?1,?2,?3,?4,?5)",
            params![id, name, pk, count, now()],
        );
    }
    pub fn passkeys(&self) -> Vec<PasskeyRow> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT id,name,public_key,sign_count,created,last_used FROM passkeys ORDER BY created").unwrap();
        st.query_map([], |r| {
            Ok(PasskeyRow { id: r.get(0)?, name: r.get(1)?, public_key: r.get(2)?, sign_count: r.get(3)?, created: r.get(4)?, last_used: r.get(5)? })
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }
    pub fn passkey_used(&self, id: &str, count: u32) {
        let _ = self.conn.lock().execute("UPDATE passkeys SET sign_count=?2,last_used=?3 WHERE id=?1", params![id, count, now()]);
    }
    pub fn passkey_delete(&self, id: &str) {
        let _ = self.conn.lock().execute("DELETE FROM passkeys WHERE id=?1", [id]);
    }
    pub fn passkeys_clear(&self) {
        let _ = self.conn.lock().execute("DELETE FROM passkeys", []);
    }

    // ---- audit
    pub fn audit(&self, ip: &str, action: &str, detail: &str) {
        tracing::info!(target: "audit", ip, action, detail);
        let _ = self.conn.lock().execute("INSERT INTO audit(ts,ip,action,detail) VALUES(?1,?2,?3,?4)", params![now(), ip, action, detail]);
        // keep the log bounded
        let _ = self.conn.lock().execute("DELETE FROM audit WHERE id < (SELECT MAX(id) - 20000 FROM audit)", []);
    }
    pub fn audit_list(&self, before: Option<i64>, limit: i64, q: &str) -> Vec<AuditEntry> {
        let c = self.conn.lock();
        let mut st = c
            .prepare("SELECT id,ts,ip,action,detail FROM audit WHERE id < ?1 AND (?2 = '' OR action LIKE '%'||?2||'%' OR detail LIKE '%'||?2||'%') ORDER BY id DESC LIMIT ?3")
            .unwrap();
        st.query_map(params![before.unwrap_or(i64::MAX), q, limit], |r| {
            Ok(AuditEntry { id: r.get(0)?, ts: r.get(1)?, ip: r.get(2)?, action: r.get(3)?, detail: r.get(4)? })
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    // ---- runs
    pub fn run_insert(&self, r: &RunRow) {
        let _ = self.conn.lock().execute(
            "INSERT INTO runs(id,app_id,app_name,started,finished,status,trigger,output) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![r.id, r.app_id, r.app_name, r.started, r.finished, r.status, r.trigger, r.output],
        );
    }
    pub fn run_finish(&self, id: &str, status: &str, output: &str) {
        let _ = self.conn.lock().execute(
            "UPDATE runs SET finished=?2,status=?3,output=?4 WHERE id=?1",
            params![id, now(), status, output],
        );
        let _ = self.conn.lock().execute(
            "DELETE FROM runs WHERE id IN (SELECT id FROM runs ORDER BY started DESC LIMIT -1 OFFSET 2000)",
            [],
        );
    }
    pub fn runs(&self, app_id: Option<&str>, limit: i64) -> Vec<RunRow> {
        let c = self.conn.lock();
        let mut st = c
            .prepare("SELECT id,app_id,app_name,started,finished,status,trigger,'' FROM runs WHERE (?1 IS NULL OR app_id=?1) ORDER BY started DESC LIMIT ?2")
            .unwrap();
        st.query_map(params![app_id, limit], |r| {
            Ok(RunRow {
                id: r.get(0)?,
                app_id: r.get(1)?,
                app_name: r.get(2)?,
                started: r.get(3)?,
                finished: r.get(4)?,
                status: r.get(5)?,
                trigger: r.get(6)?,
                output: r.get(7)?,
            })
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }
    pub fn run_get(&self, id: &str) -> Option<RunRow> {
        self.conn
            .lock()
            .query_row("SELECT id,app_id,app_name,started,finished,status,trigger,output FROM runs WHERE id=?1", [id], |r| {
                Ok(RunRow {
                    id: r.get(0)?,
                    app_id: r.get(1)?,
                    app_name: r.get(2)?,
                    started: r.get(3)?,
                    finished: r.get(4)?,
                    status: r.get(5)?,
                    trigger: r.get(6)?,
                    output: r.get(7)?,
                })
            })
            .optional()
            .ok()
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kv_and_sessions() {
        let db = Db::memory();
        db.set("a", "1");
        assert_eq!(db.get("a").as_deref(), Some("1"));
        db.set("a", "2");
        assert_eq!(db.get("a").as_deref(), Some("2"));
        db.session_create("h", "ua", "1.2.3.4", "password");
        assert!(db.session_get("h").is_some());
        db.session_stepup("h", 99);
        assert_eq!(db.session_get("h").unwrap().2, 99);
        db.session_delete("h");
        assert!(db.session_get("h").is_none());
    }
}
