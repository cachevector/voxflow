use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;
use uuid::Uuid;
use voxflow_config::data_dir;

#[derive(Debug, Error)]
pub enum HistoryError {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config: {0}")]
    Config(String),
}

fn migrate_connection(conn: &Connection) -> Result<(), HistoryError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS history (
            id TEXT PRIMARY KEY,
            text TEXT NOT NULL,
            raw_transcript TEXT NOT NULL DEFAULT '',
            inserted_text TEXT NOT NULL DEFAULT '',
            corrected_text TEXT,
            created_at TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            engine TEXT NOT NULL DEFAULT 'whisper',
            locale TEXT,
            confidence REAL,
            fallback_reason TEXT,
            metrics_json TEXT NOT NULL DEFAULT '{}',
            duration_raw_secs REAL NOT NULL,
            duration_billable_secs REAL NOT NULL,
            active_app_id TEXT,
            estimated_usd REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS usage_monthly (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            month INTEGER NOT NULL,
            year INTEGER NOT NULL,
            data_json TEXT NOT NULL
        );",
    )?;
    for (name, definition) in [
        ("raw_transcript", "TEXT NOT NULL DEFAULT ''"),
        ("inserted_text", "TEXT NOT NULL DEFAULT ''"),
        ("corrected_text", "TEXT"),
        ("engine", "TEXT NOT NULL DEFAULT 'whisper'"),
        ("locale", "TEXT"),
        ("confidence", "REAL"),
        ("fallback_reason", "TEXT"),
        ("metrics_json", "TEXT NOT NULL DEFAULT '{}'"),
    ] {
        if !column_exists(conn, "history", name)? {
            conn.execute(
                &format!("ALTER TABLE history ADD COLUMN {name} {definition}"),
                [],
            )?;
        }
    }
    conn.execute_batch(
        "UPDATE history SET raw_transcript = text WHERE raw_transcript = '';
         UPDATE history SET inserted_text = text WHERE inserted_text = '';
         PRAGMA user_version = 2;",
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Current display text. Retained for API compatibility with older clients.
    pub text: String,
    pub raw_transcript: String,
    pub inserted_text: String,
    pub corrected_text: Option<String>,
    pub created_at: DateTime<Utc>,
    pub provider: String,
    pub model: String,
    pub engine: String,
    pub locale: Option<String>,
    pub confidence: Option<f32>,
    pub fallback_reason: Option<String>,
    pub metrics_json: String,
    pub duration_raw_secs: f32,
    pub duration_billable_secs: f32,
    pub active_app_id: Option<String>,
    pub estimated_usd: f32,
}

/// Thread-safe history store — opens SQLite per operation.
#[derive(Debug, Default, Clone)]
pub struct HistoryStore;

impl HistoryStore {
    pub fn open() -> Result<Self, HistoryError> {
        let store = Self;
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), HistoryError> {
        let conn = self.connect()?;
        migrate_connection(&conn)
    }

    fn connect(&self) -> Result<Connection, HistoryError> {
        let path = db_path().ok_or_else(|| HistoryError::Config("data dir unavailable".into()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(parent) = path.parent() {
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| HistoryError::Config(e.to_string()))?;
            }
        }
        let connection = Connection::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| HistoryError::Config(e.to_string()))?;
        }
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.pragma_update(None, "secure_delete", true)?;
        migrate_connection(&connection)?;
        Ok(connection)
    }

    pub fn insert(&self, entry: &HistoryEntry) -> Result<(), HistoryError> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO history (id, text, raw_transcript, inserted_text, corrected_text, created_at, provider, model, engine, locale, confidence, fallback_reason, metrics_json, duration_raw_secs, duration_billable_secs, active_app_id, estimated_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                entry.id,
                entry.text,
                entry.raw_transcript,
                entry.inserted_text,
                entry.corrected_text,
                entry.created_at.to_rfc3339(),
                entry.provider,
                entry.model,
                entry.engine,
                entry.locale,
                entry.confidence,
                entry.fallback_reason,
                entry.metrics_json,
                entry.duration_raw_secs,
                entry.duration_billable_secs,
                entry.active_app_id,
                entry.estimated_usd,
            ],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: u32) -> Result<Vec<HistoryEntry>, HistoryError> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, text, raw_transcript, inserted_text, corrected_text, created_at, provider, model, engine, locale, confidence, fallback_reason, metrics_json, duration_raw_secs, duration_billable_secs, active_app_id, estimated_usd
             FROM history ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], history_entry_from_row)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(HistoryError::from)
    }

    pub fn get(&self, id: &str) -> Result<Option<HistoryEntry>, HistoryError> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, text, raw_transcript, inserted_text, corrected_text, created_at, provider, model, engine, locale, confidence, fallback_reason, metrics_json, duration_raw_secs, duration_billable_secs, active_app_id, estimated_usd
             FROM history WHERE id = ?1 LIMIT 1",
        )?;
        let mut rows = stmt.query([id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Ok(Some(history_entry_from_row(row)?))
    }

    pub fn update_text(&self, id: &str, text: &str) -> Result<bool, HistoryError> {
        let conn = self.connect()?;
        Ok(conn.execute(
            "UPDATE history SET text = ?1, corrected_text = ?1 WHERE id = ?2",
            params![text, id],
        )? > 0)
    }

    pub fn delete_older_than_days(&self, days: u32) -> Result<u64, HistoryError> {
        let conn = self.connect()?;
        let cutoff = Utc::now() - chrono::Duration::days(days as i64);
        let count = conn.execute(
            "DELETE FROM history WHERE created_at < ?1",
            params![cutoff.to_rfc3339()],
        )?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(count as u64)
    }

    pub fn clear(&self) -> Result<(), HistoryError> {
        let conn = self.connect()?;
        conn.execute("DELETE FROM history", [])?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
        Ok(())
    }

    pub fn enforce_limit(&self, max_entries: u32) -> Result<(), HistoryError> {
        if max_entries == u32::MAX {
            return Ok(());
        }
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM history WHERE id NOT IN (
                SELECT id FROM history ORDER BY created_at DESC LIMIT ?1
            )",
            params![max_entries],
        )?;
        Ok(())
    }

    pub fn export_json(&self, limit: u32) -> Result<String, HistoryError> {
        let entries = self.list(limit)?;
        Ok(serde_json::to_string_pretty(&entries)?)
    }

    pub fn export_csv(&self, limit: u32) -> Result<String, HistoryError> {
        let entries = self.list(limit)?;
        let mut csv = String::from("id,created_at,engine,model,locale,confidence,fallback_reason,duration_secs,raw_transcript,inserted_text,corrected_text\n");
        for e in entries {
            let raw = e.raw_transcript.replace('"', "\"\"");
            let inserted = e.inserted_text.replace('"', "\"\"");
            let corrected = e.corrected_text.unwrap_or_default().replace('"', "\"\"");
            csv.push_str(&format!(
                "{},{},{},{},{},{},{},{:.2},\"{}\",\"{}\",\"{}\"\n",
                e.id,
                e.created_at.to_rfc3339(),
                e.engine,
                e.model,
                e.locale.unwrap_or_default(),
                e.confidence
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                e.fallback_reason.unwrap_or_default(),
                e.duration_billable_secs,
                raw,
                inserted,
                corrected,
            ));
        }
        Ok(csv)
    }

    pub fn save_monthly_usage(
        &self,
        month: u32,
        year: i32,
        json: &str,
    ) -> Result<(), HistoryError> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM usage_monthly WHERE month = ?1 AND year = ?2",
            params![month, year],
        )?;
        conn.execute(
            "INSERT INTO usage_monthly (month, year, data_json) VALUES (?1, ?2, ?3)",
            params![month, year, json],
        )?;
        Ok(())
    }

    pub fn load_monthly_usage(
        &self,
        month: u32,
        year: i32,
    ) -> Result<Option<String>, HistoryError> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT data_json FROM usage_monthly WHERE month = ?1 AND year = ?2 LIMIT 1",
        )?;
        let mut rows = stmt.query(params![month, year])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn new_entry(
    raw_transcript: String,
    inserted_text: String,
    provider: &str,
    model: &str,
    duration_raw: f32,
    duration_billable: f32,
    active_app_id: Option<String>,
    estimated_usd: f32,
) -> HistoryEntry {
    HistoryEntry {
        id: Uuid::new_v4().to_string(),
        text: inserted_text.clone(),
        raw_transcript,
        inserted_text,
        corrected_text: None,
        created_at: Utc::now(),
        provider: provider.into(),
        model: model.into(),
        engine: provider.into(),
        locale: None,
        confidence: None,
        fallback_reason: None,
        metrics_json: "{}".into(),
        duration_raw_secs: duration_raw,
        duration_billable_secs: duration_billable,
        active_app_id,
        estimated_usd,
    }
}

fn history_entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
    Ok(HistoryEntry {
        id: row.get(0)?,
        text: row.get(1)?,
        raw_transcript: row.get(2)?,
        inserted_text: row.get(3)?,
        corrected_text: row.get(4)?,
        created_at: DateTime::parse_from_rfc3339(&row.get::<_, String>(5)?)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
        provider: row.get(6)?,
        model: row.get(7)?,
        engine: row.get(8)?,
        locale: row.get(9)?,
        confidence: row.get(10)?,
        fallback_reason: row.get(11)?,
        metrics_json: row.get(12)?,
        duration_raw_secs: row.get(13)?,
        duration_billable_secs: row.get(14)?,
        active_app_id: row.get(15)?,
        estimated_usd: row.get(16)?,
    })
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in names {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn db_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("voxflow.db"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_rows_are_backfilled_and_migration_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                id TEXT PRIMARY KEY, text TEXT NOT NULL, created_at TEXT NOT NULL,
                provider TEXT NOT NULL, model TEXT NOT NULL,
                duration_raw_secs REAL NOT NULL, duration_billable_secs REAL NOT NULL,
                active_app_id TEXT, estimated_usd REAL NOT NULL
            );
            INSERT INTO history VALUES ('1', 'legacy text', '2026-01-01T00:00:00Z', 'local-whisper', 'small.en', 1, 1, NULL, 0);",
        ).unwrap();
        migrate_connection(&conn).unwrap();
        migrate_connection(&conn).unwrap();
        let row: (String, String, String) = conn
            .query_row(
                "SELECT raw_transcript, inserted_text, engine FROM history WHERE id = '1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            ("legacy text".into(), "legacy text".into(), "whisper".into())
        );
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            2
        );
    }
}
