use crate::config::compute_config_version;
use anyhow::{bail, Context, Result};
use rusqlite::{params, types::Value as SqlValue, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS media (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    camera_id TEXT NOT NULL,
    camera_name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL,
    filename TEXT NOT NULL,
    path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    duration_s REAL NOT NULL DEFAULT 0.0,
    created_at REAL NOT NULL,
    trigger_reason TEXT NOT NULL DEFAULT 'motion',
    sent_via_ward INTEGER NOT NULL DEFAULT 0,
    caption TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_media_created ON media(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_camera ON media(camera_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_kind ON media(kind, created_at DESC);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp REAL NOT NULL,
    camera_id TEXT NOT NULL,
    camera_name TEXT NOT NULL DEFAULT '',
    level TEXT NOT NULL DEFAULT 'info',
    category TEXT NOT NULL DEFAULT 'system',
    message TEXT NOT NULL,
    details_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_events_ts ON events(timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_events_cat ON events(category, timestamp DESC);

CREATE TABLE IF NOT EXISTS nodes (
    camera_id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL DEFAULT 'dumb',
    last_seen REAL NOT NULL DEFAULT 0,
    status_json TEXT NOT NULL DEFAULT '{}',
    config_overrides_json TEXT NOT NULL DEFAULT '{}',
    last_snapshot_path TEXT NOT NULL DEFAULT '',
    ip_address TEXT NOT NULL DEFAULT ''
);
"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MediaItem {
    pub id: i64,
    pub camera_id: String,
    pub camera_name: String,
    pub kind: String,
    pub filename: String,
    pub path: String,
    pub size_bytes: u64,
    pub duration_s: f64,
    pub created_at: f64,
    pub trigger_reason: String,
    pub sent_via_ward: bool,
    pub caption: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventItem {
    pub id: i64,
    pub timestamp: f64,
    pub camera_id: String,
    pub camera_name: String,
    pub level: String,
    pub category: String,
    pub message: String,
    pub details: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NodeItem {
    pub camera_id: String,
    pub name: String,
    pub mode: String,
    pub last_seen: f64,
    pub status: Value,
    pub config_overrides: Value,
    pub reported_config: Value,
    pub capabilities: Value,
    pub pending_commands: Vec<Value>,
    pub config_version: String,
    pub last_snapshot_path: String,
    pub ip_address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatsSummary {
    pub videos: u64,
    pub video_bytes: u64,
    pub stills: u64,
    pub still_bytes: u64,
    pub total_bytes: u64,
    pub events: u64,
    pub qr_events: u64,
    pub nodes: u64,
}

fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn safe_json_obj(raw: Option<String>) -> Value {
    match raw {
        Some(s) if !s.is_empty() => match serde_json::from_str::<Value>(&s) {
            Ok(v @ Value::Object(_)) => v,
            _ => json!({}),
        },
        _ => json!({}),
    }
}

fn safe_json_arr(raw: Option<String>) -> Vec<Value> {
    match raw {
        Some(s) if !s.is_empty() => match serde_json::from_str::<Value>(&s) {
            Ok(Value::Array(arr)) => arr,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn row_to_media(row: &Row<'_>) -> rusqlite::Result<MediaItem> {
    Ok(MediaItem {
        id: row.get("id")?,
        camera_id: row.get("camera_id")?,
        camera_name: row.get("camera_name")?,
        kind: row.get("kind")?,
        filename: row.get("filename")?,
        path: row.get("path")?,
        size_bytes: row.get::<_, i64>("size_bytes")?.max(0) as u64,
        duration_s: row.get("duration_s")?,
        created_at: row.get("created_at")?,
        trigger_reason: row.get("trigger_reason")?,
        sent_via_ward: row.get::<_, i64>("sent_via_ward")? != 0,
        caption: row.get("caption")?,
    })
}

fn row_to_event(row: &Row<'_>) -> rusqlite::Result<EventItem> {
    let details_raw: Option<String> = row.get("details_json")?;
    Ok(EventItem {
        id: row.get("id")?,
        timestamp: row.get("timestamp")?,
        camera_id: row.get("camera_id")?,
        camera_name: row.get("camera_name")?,
        level: row.get("level")?,
        category: row.get("category")?,
        message: row.get("message")?,
        details: safe_json_obj(details_raw),
    })
}

fn row_to_node(row: &Row<'_>) -> rusqlite::Result<NodeItem> {
    Ok(NodeItem {
        camera_id: row.get("camera_id")?,
        name: row.get("name")?,
        mode: row.get("mode")?,
        last_seen: row.get("last_seen")?,
        status: safe_json_obj(row.get("status_json")?),
        config_overrides: safe_json_obj(row.get("config_overrides_json")?),
        reported_config: safe_json_obj(row.get("reported_config_json").ok()),
        capabilities: safe_json_obj(row.get("capabilities_json").ok()),
        pending_commands: safe_json_arr(row.get("pending_commands_json").ok()),
        config_version: row.get::<_, String>("config_version").unwrap_or_default(),
        last_snapshot_path: row.get("last_snapshot_path")?,
        ip_address: row.get("ip_address")?,
    })
}

pub struct MediaStore {
    db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl MediaStore {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let db_path = db_path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let conn = Connection::open(&db_path)
            .with_context(|| format!("Failed to open SQLite database at {}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;\nPRAGMA synchronous=NORMAL;\n",
        )?;
        conn.execute_batch(SCHEMA)?;
        Self::migrate_nodes_table(&conn)?;
        Ok(Self {
            db_path,
            conn: Mutex::new(conn),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn migrate_nodes_table(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(nodes)")?;
        let cols: HashSet<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();

        let migrations = [
            ("reported_config_json", "TEXT NOT NULL DEFAULT '{}'"),
            ("capabilities_json", "TEXT NOT NULL DEFAULT '{}'"),
            ("pending_commands_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("config_version", "TEXT NOT NULL DEFAULT ''"),
        ];
        for (col, ddl) in migrations {
            if !cols.contains(col) {
                conn.execute(&format!("ALTER TABLE nodes ADD COLUMN {col} {ddl}"), [])?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ Media

    #[allow(clippy::too_many_arguments)]
    pub fn add_media(
        &self,
        camera_id: &str,
        camera_name: &str,
        kind: &str,
        path: &Path,
        duration_s: f64,
        trigger_reason: &str,
        caption: &str,
        sent_via_ward: bool,
        created_at: Option<f64>,
    ) -> Result<MediaItem> {
        let abs_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let size_bytes = fs::metadata(&abs_path)
            .map(|m| if m.is_file() { m.len() } else { 0 })
            .unwrap_or(0);
        let filename = abs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let ts = created_at.unwrap_or_else(now_unix);

        let row_id = {
            let conn = self.conn.lock().expect("store mutex poisoned");
            conn.execute(
                "INSERT INTO media (
                    camera_id, camera_name, kind, filename, path,
                    size_bytes, duration_s, created_at, trigger_reason,
                    sent_via_ward, caption
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    camera_id,
                    camera_name,
                    kind,
                    filename,
                    abs_path.to_string_lossy().as_ref(),
                    size_bytes as i64,
                    duration_s,
                    ts,
                    trigger_reason,
                    if sent_via_ward { 1i64 } else { 0i64 },
                    caption,
                ],
            )?;
            conn.last_insert_rowid()
        };

        self.get_media(row_id)?
            .context("Inserted media row missing")
    }

    pub fn get_media(&self, media_id: i64) -> Result<Option<MediaItem>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let item = conn
            .query_row(
                "SELECT * FROM media WHERE id = ?1",
                params![media_id],
                row_to_media,
            )
            .optional()?;
        Ok(item)
    }

    pub fn list_media(
        &self,
        camera_id: Option<&str>,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MediaItem>> {
        let mut clauses: Vec<&str> = Vec::new();
        let mut bind_vals: Vec<SqlValue> = Vec::new();

        if let Some(cid) = camera_id.filter(|s| !s.is_empty()) {
            clauses.push("camera_id = ?");
            bind_vals.push(SqlValue::Text(cid.to_string()));
        }
        if let Some(k) = kind.filter(|s| !s.is_empty()) {
            clauses.push("kind = ?");
            bind_vals.push(SqlValue::Text(k.to_string()));
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        bind_vals.push(SqlValue::Integer(limit.clamp(1, 500) as i64));
        bind_vals.push(SqlValue::Integer(offset as i64));

        let sql = format!(
            "SELECT * FROM media {where_sql} ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
        );
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_vals), row_to_media)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_media_sent(&self, media_id: i64, sent: bool) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE media SET sent_via_ward = ?1 WHERE id = ?2",
            params![if sent { 1i64 } else { 0i64 }, media_id],
        )?;
        Ok(())
    }

    pub fn delete_media(&self, media_id: i64, unlink: bool) -> Result<bool> {
        let path_opt: Option<String> = {
            let conn = self.conn.lock().expect("store mutex poisoned");
            let p: Option<String> = conn
                .query_row(
                    "SELECT path FROM media WHERE id = ?1",
                    params![media_id],
                    |r| r.get(0),
                )
                .optional()?;
            if p.is_some() {
                conn.execute("DELETE FROM media WHERE id = ?1", params![media_id])?;
            }
            p
        };

        let Some(path_str) = path_opt else {
            return Ok(false);
        };

        if unlink {
            let p = Path::new(&path_str);
            if p.exists() {
                if let Err(e) = fs::remove_file(p) {
                    tracing::warn!("Failed to remove media file {}: {}", p.display(), e);
                }
            }
        }
        Ok(true)
    }

    pub fn prune_media(
        &self,
        max_count: usize,
        max_storage_mb: u64,
        retention_days: u64,
    ) -> Result<usize> {
        let mut removed = 0usize;
        let now = now_unix();

        if retention_days > 0 {
            let cutoff = now - (retention_days as f64 * 86400.0);
            let old_ids: Vec<i64> = {
                let conn = self.conn.lock().expect("store mutex poisoned");
                let mut stmt = conn.prepare(
                    "SELECT id FROM media WHERE created_at < ?1 ORDER BY created_at ASC",
                )?;
                let rows = stmt.query_map(params![cutoff], |r| r.get(0))?;
                rows.filter_map(|r| r.ok()).collect()
            };
            for id in old_ids {
                if self.delete_media(id, true)? {
                    removed += 1;
                }
            }
        }

        if max_count > 0 {
            let excess_ids: Vec<i64> = {
                let conn = self.conn.lock().expect("store mutex poisoned");
                let mut stmt = conn.prepare(
                    "SELECT id FROM media WHERE kind = 'video' ORDER BY created_at DESC, id DESC",
                )?;
                let all_ids: Vec<i64> = stmt
                    .query_map([], |r| r.get(0))?
                    .filter_map(|r| r.ok())
                    .collect();
                all_ids.into_iter().skip(max_count).collect()
            };
            for id in excess_ids {
                if self.delete_media(id, true)? {
                    removed += 1;
                }
            }
        }

        if max_storage_mb > 0 {
            let limit_bytes = max_storage_mb * 1024 * 1024;
            let (rows, mut total): (Vec<(i64, u64)>, u64) = {
                let conn = self.conn.lock().expect("store mutex poisoned");
                let mut stmt = conn
                    .prepare("SELECT id, size_bytes FROM media ORDER BY created_at ASC, id ASC")?;
                let items: Vec<(i64, u64)> = stmt
                    .query_map([], |r| {
                        let id: i64 = r.get(0)?;
                        let sz: i64 = r.get(1)?;
                        Ok((id, sz.max(0) as u64))
                    })?
                    .filter_map(|r| r.ok())
                    .collect();
                let sum: u64 = items.iter().map(|(_, s)| *s).sum();
                (items, sum)
            };
            for (id, sz) in rows {
                if total <= limit_bytes {
                    break;
                }
                if self.delete_media(id, true)? {
                    total = total.saturating_sub(sz);
                    removed += 1;
                }
            }
        }

        Ok(removed)
    }

    // ------------------------------------------------------------------ Events

    #[allow(clippy::too_many_arguments)]
    pub fn add_event(
        &self,
        camera_id: &str,
        category: &str,
        message: &str,
        level: &str,
        camera_name: &str,
        details: Option<&Value>,
        timestamp: Option<f64>,
    ) -> Result<EventItem> {
        let ts = timestamp.unwrap_or_else(now_unix);
        let details_val = details.cloned().unwrap_or_else(|| json!({}));
        let details_json = serde_json::to_string(&details_val)?;

        let ev_id = {
            let conn = self.conn.lock().expect("store mutex poisoned");
            conn.execute(
                "INSERT INTO events (timestamp, camera_id, camera_name, level, category, message, details_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![ts, camera_id, camera_name, level, category, message, details_json],
            )?;
            let id = conn.last_insert_rowid();
            conn.execute(
                "DELETE FROM events WHERE id <= (SELECT COALESCE(MAX(id), 0) - 5000 FROM events)",
                [],
            )?;
            id
        };

        Ok(EventItem {
            id: ev_id,
            timestamp: ts,
            camera_id: camera_id.to_string(),
            camera_name: camera_name.to_string(),
            level: level.to_string(),
            category: category.to_string(),
            message: message.to_string(),
            details: details_val,
        })
    }

    pub fn list_events(
        &self,
        camera_id: Option<&str>,
        category: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventItem>> {
        let mut clauses: Vec<&str> = Vec::new();
        let mut bind_vals: Vec<SqlValue> = Vec::new();

        if let Some(cid) = camera_id.filter(|s| !s.is_empty()) {
            clauses.push("camera_id = ?");
            bind_vals.push(SqlValue::Text(cid.to_string()));
        }
        if let Some(cat) = category.filter(|s| !s.is_empty()) {
            clauses.push("category = ?");
            bind_vals.push(SqlValue::Text(cat.to_string()));
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        bind_vals.push(SqlValue::Integer(limit.clamp(1, 1000) as i64));

        let sql =
            format!("SELECT * FROM events {where_sql} ORDER BY timestamp DESC, id DESC LIMIT ?");
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_vals), row_to_event)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ------------------------------------------------------------------ Nodes

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_node(
        &self,
        camera_id: &str,
        name: &str,
        mode: &str,
        status: Option<&Value>,
        last_snapshot_path: Option<&str>,
        ip_address: &str,
        last_seen: Option<f64>,
        reported_config: Option<&Value>,
        capabilities: Option<&Value>,
    ) -> Result<NodeItem> {
        let ts = last_seen.unwrap_or_else(now_unix);
        {
            let conn = self.conn.lock().expect("store mutex poisoned");
            let existing = conn
                .query_row(
                    "SELECT status_json, reported_config_json, capabilities_json FROM nodes WHERE camera_id = ?1",
                    params![camera_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1).unwrap_or_else(|_| "{}".to_string()),
                            r.get::<_, String>(2).unwrap_or_else(|_| "{}".to_string()),
                        ))
                    },
                )
                .optional()?;

            match existing {
                None => {
                    let effective_name = if name.is_empty() { camera_id } else { name };
                    conn.execute(
                        "INSERT INTO nodes (
                            camera_id, name, mode, last_seen, status_json,
                            config_overrides_json, last_snapshot_path, ip_address,
                            reported_config_json, capabilities_json, pending_commands_json, config_version
                        ) VALUES (?1, ?2, ?3, ?4, ?5, '{}', ?6, ?7, ?8, ?9, '[]', '')",
                        params![
                            camera_id,
                            effective_name,
                            mode,
                            ts,
                            serde_json::to_string(status.unwrap_or(&json!({})))?,
                            last_snapshot_path.unwrap_or(""),
                            ip_address,
                            serde_json::to_string(reported_config.unwrap_or(&json!({})))?,
                            serde_json::to_string(capabilities.unwrap_or(&json!({})))?,
                        ],
                    )?;
                }
                Some((old_status, old_rep, old_caps)) => {
                    let new_status = match status {
                        Some(v) => serde_json::to_string(v)?,
                        None => old_status,
                    };
                    let new_rep = match reported_config {
                        Some(v) => serde_json::to_string(v)?,
                        None => old_rep,
                    };
                    let new_caps = match capabilities {
                        Some(v) => serde_json::to_string(v)?,
                        None => old_caps,
                    };
                    conn.execute(
                        "UPDATE nodes SET
                            name = COALESCE(NULLIF(?1, ''), name),
                            mode = ?2,
                            last_seen = ?3,
                            status_json = ?4,
                            last_snapshot_path = COALESCE(NULLIF(?5, ''), last_snapshot_path),
                            ip_address = COALESCE(NULLIF(?6, ''), ip_address),
                            reported_config_json = ?7,
                            capabilities_json = ?8
                         WHERE camera_id = ?9",
                        params![
                            name,
                            mode,
                            ts,
                            new_status,
                            last_snapshot_path.unwrap_or(""),
                            ip_address,
                            new_rep,
                            new_caps,
                            camera_id,
                        ],
                    )?;
                }
            }
        }
        self.get_node(camera_id)?
            .context("Upserted node missing")
    }

    pub fn get_node(&self, camera_id: &str) -> Result<Option<NodeItem>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let node = conn
            .query_row(
                "SELECT * FROM nodes WHERE camera_id = ?1",
                params![camera_id],
                row_to_node,
            )
            .optional()?;
        Ok(node)
    }

    pub fn list_nodes(&self) -> Result<Vec<NodeItem>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare("SELECT * FROM nodes ORDER BY camera_id ASC")?;
        let rows = stmt
            .query_map([], row_to_node)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_node_config_overrides(
        &self,
        camera_id: &str,
        overrides: &Value,
    ) -> Result<Option<NodeItem>> {
        let clean = if overrides.is_object() {
            overrides.clone()
        } else {
            json!({})
        };
        let ver = compute_config_version(&clean);
        let raw = serde_json::to_string(&clean)?;
        {
            let conn = self.conn.lock().expect("store mutex poisoned");
            let changed = conn.execute(
                "UPDATE nodes SET config_overrides_json = ?1, config_version = ?2 WHERE camera_id = ?3",
                params![raw, ver, camera_id],
            )?;
            if changed == 0 {
                return Ok(None);
            }
        }
        self.get_node(camera_id)
    }

    pub fn enqueue_node_command(
        &self,
        camera_id: &str,
        action: &str,
        params_val: Option<&Value>,
    ) -> Result<Value> {
        let cmd = json!({
            "action": action,
            "params": params_val.cloned().unwrap_or_else(|| json!({})),
            "queued_at": now_unix(),
        });
        let conn = self.conn.lock().expect("store mutex poisoned");
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT pending_commands_json FROM nodes WHERE camera_id = ?1",
                params![camera_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw_opt else {
            bail!("Satellite '{camera_id}' not found");
        };
        let mut cmds = safe_json_arr(Some(raw));
        cmds.push(cmd.clone());
        if cmds.len() > 50 {
            let drain_count = cmds.len() - 50;
            cmds.drain(0..drain_count);
        }
        conn.execute(
            "UPDATE nodes SET pending_commands_json = ?1 WHERE camera_id = ?2",
            params![serde_json::to_string(&cmds)?, camera_id],
        )?;
        Ok(cmd)
    }

    pub fn pop_node_commands(&self, camera_id: &str) -> Result<Vec<Value>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT pending_commands_json FROM nodes WHERE camera_id = ?1",
                params![camera_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw_opt else {
            return Ok(Vec::new());
        };
        let cmds = safe_json_arr(Some(raw));
        if !cmds.is_empty() {
            conn.execute(
                "UPDATE nodes SET pending_commands_json = '[]' WHERE camera_id = ?1",
                params![camera_id],
            )?;
        }
        Ok(cmds)
    }

    pub fn delete_node(&self, camera_id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let changed = conn.execute("DELETE FROM nodes WHERE camera_id = ?1", params![camera_id])?;
        Ok(changed > 0)
    }

    pub fn stats_summary(&self) -> Result<StatsSummary> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let (vid_count, vid_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM media WHERE kind = 'video'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (still_count, still_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM media WHERE kind = 'still'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let event_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
        let qr_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM events WHERE category = 'qr'",
            [],
            |r| r.get(0),
        )?;
        let node_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0))?;

        let vb = vid_bytes.max(0) as u64;
        let sb = still_bytes.max(0) as u64;
        Ok(StatsSummary {
            videos: vid_count.max(0) as u64,
            video_bytes: vb,
            stills: still_count.max(0) as u64,
            still_bytes: sb,
            total_bytes: vb + sb,
            events: event_count.max(0) as u64,
            qr_events: qr_count.max(0) as u64,
            nodes: node_count.max(0) as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_media_crud_and_pruning() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("gander.db");
        let store = MediaStore::open(&db).unwrap();

        let v1 = dir.path().join("v1.mp4");
        let v2 = dir.path().join("v2.mp4");
        let s1 = dir.path().join("s1.jpg");
        fs::write(&v1, vec![1u8; 1024]).unwrap();
        fs::write(&v2, vec![2u8; 2048]).unwrap();
        fs::write(&s1, vec![3u8; 512]).unwrap();

        let m1 = store
            .add_media("cam1", "Cam 1", "video", &v1, 5.0, "motion", "cap1", false, Some(100.0))
            .unwrap();
        let m2 = store
            .add_media("cam1", "Cam 1", "video", &v2, 6.0, "motion", "cap2", false, Some(200.0))
            .unwrap();
        let _m3 = store
            .add_media("cam1", "Cam 1", "still", &s1, 0.0, "motion", "", false, Some(300.0))
            .unwrap();

        store.mark_media_sent(m2.id, true).unwrap();
        assert!(store.get_media(m2.id).unwrap().unwrap().sent_via_ward);

        let vids = store.list_media(Some("cam1"), Some("video"), 10, 0).unwrap();
        assert_eq!(vids.len(), 2);
        assert_eq!(vids[0].id, m2.id);

        let stats = store.stats_summary().unwrap();
        assert_eq!(stats.videos, 2);
        assert_eq!(stats.stills, 1);
        assert_eq!(stats.total_bytes, 1024 + 2048 + 512);

        // Prune to max_count = 1 video
        let removed = store.prune_media(1, 0, 0).unwrap();
        assert_eq!(removed, 1);
        assert!(store.get_media(m1.id).unwrap().is_none());
        assert!(!v1.exists());
    }

    #[test]
    fn test_events_and_nodes_commands() {
        let dir = tempdir().unwrap();
        let store = MediaStore::open(dir.path().join("gander.db")).unwrap();

        let ev = store
            .add_event("cam1", "qr", "Matched rule", "info", "Cam 1", Some(&json!({"k": "v"})), None)
            .unwrap();
        assert_eq!(ev.category, "qr");
        let events = store.list_events(Some("cam1"), Some("qr"), 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].details["k"], "v");

        let node = store
            .upsert_node(
                "sat-01",
                "Backyard",
                "dumb",
                Some(&json!({"armed": true})),
                None,
                "192.168.1.50",
                None,
                None,
                None,
            )
            .unwrap();
        assert_eq!(node.name, "Backyard");

        let updated = store
            .set_node_config_overrides("sat-01", &json!({"node": {"armed": false}}))
            .unwrap()
            .unwrap();
        assert!(!updated.config_version.is_empty());

        store
            .enqueue_node_command("sat-01", "snapshot", Some(&json!({"fast": true})))
            .unwrap();
        let cmds = store.pop_node_commands("sat-01").unwrap();
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0]["action"], "snapshot");
        assert!(store.pop_node_commands("sat-01").unwrap().is_empty());
        assert!(store.delete_node("sat-01").unwrap());
    }

    #[test]
    fn test_idempotent_migration_on_legacy_nodes_table() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE nodes (
                    camera_id TEXT PRIMARY KEY,
                    name TEXT NOT NULL DEFAULT '',
                    mode TEXT NOT NULL DEFAULT 'dumb',
                    last_seen REAL NOT NULL DEFAULT 0,
                    status_json TEXT NOT NULL DEFAULT '{}',
                    config_overrides_json TEXT NOT NULL DEFAULT '{}',
                    last_snapshot_path TEXT NOT NULL DEFAULT '',
                    ip_address TEXT NOT NULL DEFAULT ''
                );
                INSERT INTO nodes (camera_id, name) VALUES ('old-cam', 'Old');",
            )
            .unwrap();
        }
        let store = MediaStore::open(&db).unwrap();
        let node = store.get_node("old-cam").unwrap().unwrap();
        assert_eq!(node.name, "Old");
        assert_eq!(node.config_version, "");
        assert!(node.pending_commands.is_empty());
    }
}
