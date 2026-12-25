use crate::error::AppResult;
use crate::models::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::time::Duration;

pub fn now_iso() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn open(db_path: &Path) -> AppResult<Connection> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    init_schema(&conn)?;
    Ok(conn)
}

pub fn init_schema(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS accounts (
            id TEXT PRIMARY KEY,
            platform TEXT NOT NULL,
            account_name TEXT NOT NULL,
            nickname TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'unknown',
            cookie_file TEXT,
            cookie_blob BLOB,
            last_checked_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            UNIQUE(platform, account_name)
        );

        CREATE TABLE IF NOT EXISTS tasks (
            id TEXT PRIMARY KEY,
            platform TEXT NOT NULL,
            account_id TEXT NOT NULL,
            account_name TEXT NOT NULL,
            title TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            progress INTEGER NOT NULL DEFAULT 0,
            message TEXT NOT NULL DEFAULT '',
            payload_json TEXT NOT NULL,
            result_json TEXT,
            awaiting_input TEXT,
            heartbeat_at TEXT,
            publish_state TEXT,
            status_checked_at TEXT,
            status_checks INTEGER NOT NULL DEFAULT 0,
            status_next_check_at TEXT,
            status_fail_count INTEGER NOT NULL DEFAULT 0,
            batch_id TEXT,
            content_hash TEXT,
            retry_count INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at DESC);

        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS drafts (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        "#,
    )?;
    migrate_schema(conn)?;
    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, ddl: &str) -> AppResult<()> {
    let cols = table_columns(conn, table)?;
    if !cols.iter().any(|c| c == column) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"), [])?;
    }
    Ok(())
}

/// 版本化迁移（PRAGMA user_version）：旧库自动补齐列、索引并从 result_json 回填状态摘要。
pub fn migrate_schema(conn: &Connection) -> AppResult<()> {
    ensure_column(conn, "tasks", "awaiting_input", "TEXT")?;
    ensure_column(conn, "tasks", "heartbeat_at", "TEXT")?;
    ensure_column(conn, "tasks", "publish_state", "TEXT")?;
    ensure_column(conn, "tasks", "status_checked_at", "TEXT")?;
    ensure_column(conn, "tasks", "status_checks", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "tasks", "status_next_check_at", "TEXT")?;
    ensure_column(conn, "tasks", "status_fail_count", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "tasks", "batch_id", "TEXT")?;
    ensure_column(conn, "tasks", "content_hash", "TEXT")?;
    ensure_column(conn, "tasks", "retry_count", "INTEGER NOT NULL DEFAULT 0")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_tasks_status_next_check ON tasks(status, status_next_check_at);
         CREATE INDEX IF NOT EXISTS idx_tasks_batch ON tasks(batch_id);
         CREATE INDEX IF NOT EXISTS idx_tasks_content_hash ON tasks(content_hash);",
    )?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 3 {
        backfill_publish_summary(conn)?;
    }
    conn.pragma_update(None, "user_version", 5)?;
    Ok(())
}

fn backfill_publish_summary(conn: &Connection) -> AppResult<()> {
    let mut stmt = conn.prepare(
        "SELECT id, result_json FROM tasks WHERE result_json LIKE '%publishStatus%' AND publish_state IS NULL",
    )?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .filter_map(Result::ok)
        .collect();
    for (id, raw) in rows {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(status) = value.get("publishStatus") else {
            continue;
        };
        let state = status.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if state.is_empty() {
            continue;
        }
        let checked_at = status.get("checkedAt").and_then(|v| v.as_str());
        let checks = status
            .get("checks")
            .and_then(|v| v.as_u64())
            .unwrap_or_else(|| status.get("history").and_then(|v| v.as_array()).map(|a| a.len() as u64).unwrap_or(1)) as i64;
        conn.execute(
            "UPDATE tasks SET publish_state = ?2, status_checked_at = ?3, status_checks = ?4 WHERE id = ?1",
            params![id, state, checked_at, checks],
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------
const ACCOUNT_COLS: &str =
    "id, platform, account_name, nickname, status, cookie_file, (cookie_blob IS NOT NULL) AS has_cookie, last_checked_at, created_at, updated_at";

fn row_to_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        platform: row.get(1)?,
        account_name: row.get(2)?,
        nickname: row.get(3)?,
        status: row.get(4)?,
        cookie_file: row.get(5)?,
        has_cookie: row.get::<_, i64>(6)? != 0,
        last_checked_at: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub fn list_accounts(conn: &Connection) -> AppResult<Vec<Account>> {
    let sql = format!(
        "SELECT {ACCOUNT_COLS} FROM accounts ORDER BY CASE platform WHEN 'douyin' THEN 1 WHEN 'kuaishou' THEN 2 WHEN 'tencent' THEN 3 WHEN 'weibo' THEN 4 ELSE 9 END, created_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_account)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_account(conn: &Connection, id: &str) -> AppResult<Option<Account>> {
    let sql = format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE id = ?1");
    Ok(conn.query_row(&sql, params![id], row_to_account).optional()?)
}

pub fn get_account_with_blob(conn: &Connection, id: &str) -> AppResult<Option<(Account, Option<Vec<u8>>)>> {
    let account = match get_account(conn, id)? {
        Some(a) => a,
        None => return Ok(None),
    };
    let blob: Option<Vec<u8>> = conn
        .query_row("SELECT cookie_blob FROM accounts WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(Some((account, blob)))
}

pub fn find_account_id(conn: &Connection, platform: &str, account_name: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM accounts WHERE platform = ?1 AND account_name = ?2",
            params![platform, account_name],
            |r| r.get(0),
        )
        .optional()?)
}

#[allow(clippy::too_many_arguments)]
pub fn upsert_account(
    conn: &Connection,
    id: &str,
    platform: &str,
    account_name: &str,
    nickname: &str,
    cookie_file: &str,
    cookie_blob: &[u8],
) -> AppResult<()> {
    let now = now_iso();
    conn.execute(
        r#"
        INSERT INTO accounts (id, platform, account_name, nickname, status, cookie_file, cookie_blob, last_checked_at, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, 'valid', ?5, ?6, ?7, ?7, ?7)
        ON CONFLICT(platform, account_name) DO UPDATE SET
            nickname = excluded.nickname,
            status = 'valid',
            cookie_file = excluded.cookie_file,
            cookie_blob = excluded.cookie_blob,
            last_checked_at = excluded.last_checked_at,
            updated_at = excluded.updated_at
        "#,
        params![id, platform, account_name, nickname, cookie_file, cookie_blob, now],
    )?;
    Ok(())
}

pub fn update_cookie_blob(conn: &Connection, id: &str, cookie_file: &str, blob: &[u8]) -> AppResult<()> {
    conn.execute(
        "UPDATE accounts SET cookie_file = ?2, cookie_blob = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, cookie_file, blob, now_iso()],
    )?;
    Ok(())
}

pub fn set_account_status(conn: &Connection, id: &str, status: &str, checked_at: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE accounts SET status = ?2, last_checked_at = COALESCE(?3, last_checked_at), updated_at = ?4 WHERE id = ?1",
        params![id, status, checked_at, now_iso()],
    )?;
    Ok(())
}

pub fn delete_account(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------
const TASK_COLS: &str = "id, platform, account_id, account_name, title, status, progress, message, created_at, updated_at, payload_json, result_json, awaiting_input, heartbeat_at, publish_state, status_checked_at, status_checks, status_next_check_at, status_fail_count, batch_id, retry_count";

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    let payload_json: String = row.get(10)?;
    let result_json: Option<String> = row.get(11)?;
    let awaiting_input: Option<String> = row.get(12)?;
    Ok(Task {
        id: row.get(0)?,
        platform: row.get(1)?,
        account_id: row.get(2)?,
        account_name: row.get(3)?,
        title: row.get(4)?,
        status: row.get(5)?,
        progress: row.get(6)?,
        message: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        payload: serde_json::from_str(&payload_json).ok(),
        result: result_json.and_then(|s| serde_json::from_str(&s).ok()),
        awaiting_input,
        heartbeat_at: row.get(13)?,
        publish_state: row.get(14)?,
        status_checked_at: row.get(15)?,
        status_checks: row.get::<_, Option<i64>>(16)?.unwrap_or(0),
        status_next_check_at: row.get(17)?,
        status_fail_count: row.get::<_, Option<i64>>(18)?.unwrap_or(0),
        batch_id: row.get(19)?,
        retry_count: row.get::<_, Option<i64>>(20)?.unwrap_or(0),
    })
}

pub fn create_task(
    conn: &Connection,
    platform: &str,
    account_id: &str,
    account_name: &str,
    title: &str,
    payload_json: &str,
) -> AppResult<Task> {
    create_task_with_batch(conn, platform, account_id, account_name, title, payload_json, None, None)
}

#[allow(clippy::too_many_arguments)]
pub fn create_task_with_batch(
    conn: &Connection,
    platform: &str,
    account_id: &str,
    account_name: &str,
    title: &str,
    payload_json: &str,
    batch_id: Option<&str>,
    content_hash: Option<&str>,
) -> AppResult<Task> {
    let id = format!("task_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let now = now_iso();
    conn.execute(
        "INSERT INTO tasks (id, platform, account_id, account_name, title, status, progress, message, payload_json, batch_id, content_hash, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'queued', 0, '排队中', ?6, ?7, ?8, ?9, ?9)",
        params![id, platform, account_id, account_name, title, payload_json, batch_id, content_hash, now],
    )?;
    Ok(Task {
        id,
        platform: platform.to_string(),
        account_id: account_id.to_string(),
        account_name: account_name.to_string(),
        title: title.to_string(),
        status: "queued".into(),
        progress: 0,
        message: "排队中".into(),
        payload: serde_json::from_str(payload_json).ok(),
        result: None,
        awaiting_input: None,
        heartbeat_at: None,
        publish_state: None,
        status_checked_at: None,
        status_checks: 0,
        status_next_check_at: None,
        status_fail_count: 0,
        batch_id: batch_id.map(|s| s.to_string()),
        retry_count: 0,
        created_at: now.clone(),
        updated_at: now,
    })
}

pub fn find_recent_duplicate_task(
    conn: &Connection,
    content_hash: &str,
    since_iso: &str,
) -> AppResult<Option<Task>> {
    let sql = format!(
        "SELECT {TASK_COLS} FROM tasks WHERE content_hash = ?1 AND status IN ('queued', 'running', 'success') AND created_at >= ?2 ORDER BY created_at DESC LIMIT 1"
    );
    Ok(conn.query_row(&sql, params![content_hash, since_iso], row_to_task).optional()?)
}

pub fn list_tasks_by_batch(conn: &Connection, batch_id: &str) -> AppResult<Vec<Task>> {
    let sql = format!("SELECT {TASK_COLS} FROM tasks WHERE batch_id = ?1 ORDER BY created_at ASC, rowid ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![batch_id], row_to_task)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_task(conn: &Connection, id: &str) -> AppResult<Option<Task>> {
    let sql = format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1");
    Ok(conn.query_row(&sql, params![id], row_to_task).optional()?)
}

pub fn get_task_status(conn: &Connection, id: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row("SELECT status FROM tasks WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?)
}

pub fn list_tasks(conn: &Connection, limit: i64) -> AppResult<Vec<Task>> {
    let sql = format!("SELECT {TASK_COLS} FROM tasks ORDER BY created_at DESC, rowid DESC LIMIT ?1");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit.clamp(1, 500)], row_to_task)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_history(conn: &Connection, limit: i64) -> AppResult<Vec<Task>> {
    let sql = format!(
        "SELECT {TASK_COLS} FROM tasks WHERE status IN ('success', 'failed', 'cancelled') ORDER BY updated_at DESC, rowid DESC LIMIT ?1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit.clamp(1, 500)], row_to_task)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn update_task(
    conn: &Connection,
    id: &str,
    status: Option<&str>,
    progress: Option<i64>,
    message: Option<&str>,
    result_json: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        r#"
        UPDATE tasks SET
            status = COALESCE(?2, status),
            progress = COALESCE(?3, progress),
            message = COALESCE(?4, message),
            result_json = COALESCE(?5, result_json),
            updated_at = ?6
        WHERE id = ?1
        "#,
        params![id, status, progress, message, result_json, now_iso()],
    )?;
    Ok(())
}

pub fn set_task_awaiting_input(conn: &Connection, id: &str, waiting: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE tasks SET awaiting_input = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, waiting, now_iso()],
    )?;
    Ok(())
}

pub fn mark_task_running_if_queued(conn: &Connection, id: &str) -> AppResult<bool> {
    let now = now_iso();
    let updated = conn.execute(
        "UPDATE tasks SET status = 'running', progress = 5, message = '正在启动自动化 worker…', awaiting_input = NULL, heartbeat_at = ?2, updated_at = ?2 WHERE id = ?1 AND status = 'queued'",
        params![id, now],
    )?;
    Ok(updated > 0)
}

pub fn touch_task_heartbeat(conn: &Connection, id: &str) -> AppResult<()> {
    let now = now_iso();
    conn.execute(
        "UPDATE tasks SET heartbeat_at = ?2, updated_at = ?2 WHERE id = ?1 AND status = 'running'",
        params![id, now],
    )?;
    Ok(())
}

pub fn update_task_publish_summary(
    conn: &Connection,
    id: &str,
    state: Option<&str>,
    checked_at: Option<&str>,
    checks: i64,
    next_check_at: Option<&str>,
    fail_count: i64,
) -> AppResult<()> {
    conn.execute(
        "UPDATE tasks SET publish_state = COALESCE(?2, publish_state), status_checked_at = COALESCE(?3, status_checked_at), status_checks = ?4, status_next_check_at = ?5, status_fail_count = ?6, updated_at = ?7 WHERE id = ?1",
        params![id, state, checked_at, checks, next_check_at, fail_count, now_iso()],
    )?;
    Ok(())
}

pub fn find_due_status_task(conn: &Connection, now_iso: &str) -> AppResult<Option<Task>> {
    let sql = format!(
        "SELECT {TASK_COLS} FROM tasks WHERE status = 'success' AND platform IN ('douyin', 'kuaishou', 'tencent') AND publish_state IN ('reviewing', 'submitted', 'unknown') AND status_checks <= 14 AND (status_next_check_at IS NULL OR status_next_check_at = '' OR status_next_check_at <= ?1) AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = tasks.account_id AND a.status = 'invalid') AND NOT EXISTS (SELECT 1 FROM tasks r WHERE r.status IN ('queued', 'running')) ORDER BY CASE WHEN status_next_check_at IS NULL OR status_next_check_at = '' THEN 0 ELSE 1 END, status_next_check_at ASC, updated_at ASC LIMIT 1"
    );
    Ok(conn.query_row(&sql, params![now_iso], row_to_task).optional()?)
}

pub fn prune_finished_tasks(conn: &Connection, keep: i64) -> AppResult<usize> {
    let keep = keep.clamp(1, 5000);
    let n = conn.execute(
        "DELETE FROM tasks WHERE status IN ('success', 'failed', 'cancelled') AND id NOT IN (SELECT id FROM tasks WHERE status IN ('success', 'failed', 'cancelled') ORDER BY updated_at DESC, rowid DESC LIMIT ?1)",
        params![keep],
    )?;
    Ok(n)
}

pub fn recover_stale_tasks(conn: &Connection, older_than_iso: &str) -> AppResult<usize> {
    let n = conn.execute(
        "UPDATE tasks SET status = 'failed', message = '任务长时间无进展（可能因应用异常退出中断），可点击重试', awaiting_input = NULL, updated_at = ?1 WHERE status IN ('running', 'queued') AND updated_at < ?2",
        params![now_iso(), older_than_iso],
    )?;
    Ok(n)
}

pub fn reset_task_for_retry(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE tasks SET status = 'queued', progress = 0, message = '重试排队中', result_json = NULL, awaiting_input = NULL, retry_count = 0, updated_at = ?2 WHERE id = ?1",
        params![id, now_iso()],
    )?;
    Ok(())
}

pub fn schedule_auto_retry(
    conn: &Connection,
    id: &str,
    message: &str,
    max_retries: i64,
) -> AppResult<bool> {
    let updated = conn.execute(
        "UPDATE tasks SET status = 'queued', progress = 0, message = ?2, result_json = NULL, awaiting_input = NULL, retry_count = retry_count + 1, updated_at = ?3 WHERE id = ?1 AND status = 'failed' AND retry_count < ?4",
        params![id, message, now_iso(), max_retries],
    )?;
    Ok(updated > 0)
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------
fn get_setting(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
        .optional()?)
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn read_preset_overrides(conn: &Connection) -> AppResult<PresetOverrides> {
    match get_setting(conn, "declaration_preset_overrides")? {
        Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or_default()),
        None => Ok(PresetOverrides::default()),
    }
}

pub fn write_preset_overrides(conn: &Connection, overrides: &PresetOverrides) -> AppResult<()> {
    let raw = serde_json::to_string(overrides)?;
    set_setting(conn, "declaration_preset_overrides", &raw)
}

pub fn read_settings(conn: &Connection) -> AppResult<Settings> {
    let env_fake = std::env::var("VIDEO_PUBLISHER_FAKE").map(|v| v == "1").unwrap_or(false);
    let fake_mode = match get_setting(conn, "fake_mode")? {
        Some(v) => v == "1",
        None => env_fake,
    };
    let headless = match get_setting(conn, "headless")? {
        Some(v) => v != "0",
        None => true,
    };
    let max_history = get_setting(conn, "max_history")?
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(10, 500);
    Ok(Settings {
        fake_mode,
        headless,
        max_history,
    })
}

pub fn write_settings(conn: &Connection, settings: &Settings) -> AppResult<()> {
    set_setting(conn, "fake_mode", if settings.fake_mode { "1" } else { "0" })?;
    set_setting(conn, "headless", if settings.headless { "1" } else { "0" })?;
    set_setting(conn, "max_history", &settings.max_history.clamp(10, 500).to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Drafts
// ---------------------------------------------------------------------------
fn row_to_draft(row: &rusqlite::Row<'_>) -> rusqlite::Result<Draft> {
    let payload_json: String = row.get(2)?;
    Ok(Draft {
        id: row.get(0)?,
        name: row.get(1)?,
        payload: serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null),
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

pub fn list_drafts(conn: &Connection) -> AppResult<Vec<Draft>> {
    let mut stmt = conn.prepare("SELECT id, name, payload_json, created_at, updated_at FROM drafts ORDER BY updated_at DESC")?;
    let rows = stmt.query_map([], row_to_draft)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn save_draft(conn: &Connection, input: &DraftInput) -> AppResult<Draft> {
    let now = now_iso();
    let name = if input.name.trim().is_empty() {
        "未命名草稿".to_string()
    } else {
        input.name.trim().to_string()
    };
    let payload_json = serde_json::to_string(&input.payload)?;
    if let Some(id) = input.id.as_deref().filter(|s| !s.is_empty()) {
        let exists: Option<String> = conn
            .query_row("SELECT id FROM drafts WHERE id = ?1", params![id], |r| r.get(0))
            .optional()?;
        if exists.is_some() {
            conn.execute(
                "UPDATE drafts SET name = ?2, payload_json = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, name, payload_json, now],
            )?;
            return Ok(Draft {
                id: id.to_string(),
                name,
                payload: input.payload.clone(),
                created_at: String::new(),
                updated_at: now,
            });
        }
    }
    let id = format!("draft_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    conn.execute(
        "INSERT INTO drafts (id, name, payload_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![id, name, payload_json, now],
    )?;
    Ok(Draft {
        id,
        name,
        payload: input.payload.clone(),
        created_at: now.clone(),
        updated_at: now,
    })
}

pub fn delete_draft(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute("DELETE FROM drafts WHERE id = ?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn accounts_and_tasks_crud() {
        let conn = mem();
        upsert_account(&conn, "acc_1", "douyin", "douyin_a", "douyin_a", "douyin_douyin_a.json", b"blob").unwrap();
        let accounts = list_accounts(&conn).unwrap();
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].has_cookie);
        assert_eq!(find_account_id(&conn, "douyin", "douyin_a").unwrap().as_deref(), Some("acc_1"));

        let task = create_task(&conn, "douyin", "acc_1", "douyin_a", "标题", r#"{"platform":"douyin"}"#).unwrap();
        assert_eq!(task.status, "queued");
        update_task(&conn, &task.id, Some("running"), Some(30), Some("上传中"), None).unwrap();
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.progress, t.message.as_str()), ("running", 30, "上传中"));
        update_task(&conn, &task.id, Some("success"), Some(100), Some("完成"), Some(r#"{"fake":true}"#)).unwrap();
        let history = list_history(&conn, 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "success");
    }

    #[test]
    fn settings_roundtrip() {
        let conn = mem();
        std::env::remove_var("VIDEO_PUBLISHER_FAKE");
        let defaults = read_settings(&conn).unwrap();
        assert!(!defaults.fake_mode);
        assert!(defaults.headless);
        write_settings(&conn, &Settings { fake_mode: true, headless: false, max_history: 50 }).unwrap();
        let s = read_settings(&conn).unwrap();
        assert!(s.fake_mode);
        assert!(!s.headless);
        assert_eq!(s.max_history, 50);
    }

    #[test]
    fn stale_tasks_are_recovered_without_touching_recent_or_finished() {
        let conn = mem();
        let old_running = create_task(&conn, "douyin", "acc_1", "dy", "旧运行任务", "{}").unwrap();
        let old_queued = create_task(&conn, "kuaishou", "acc_2", "ks", "旧排队任务", "{}").unwrap();
        let recent_running = create_task(&conn, "tencent", "acc_3", "tc", "进行中", "{}").unwrap();
        let old_success = create_task(&conn, "weibo", "acc_4", "wb", "旧成功任务", "{}").unwrap();
        update_task(&conn, &old_running.id, Some("running"), Some(50), Some("发布中"), None).unwrap();
        update_task(&conn, &old_queued.id, Some("queued"), Some(0), Some("排队中"), None).unwrap();
        update_task(&conn, &recent_running.id, Some("running"), Some(20), None, None).unwrap();
        update_task(&conn, &old_success.id, Some("success"), Some(100), Some("完成"), None).unwrap();
        set_task_awaiting_input(&conn, &old_running.id, Some("sms_code")).unwrap();
        conn.execute(
            "UPDATE tasks SET updated_at = '2026-01-01T00:00:00+08:00' WHERE id IN (?1, ?2, ?4)",
            params![old_running.id, old_queued.id, recent_running.id, old_success.id],
        )
        .unwrap();
        let cutoff = "2026-06-01T00:00:00+08:00";
        let n = recover_stale_tasks(&conn, cutoff).unwrap();
        assert_eq!(n, 2);
        let r1 = get_task(&conn, &old_running.id).unwrap().unwrap();
        assert_eq!(r1.status, "failed");
        assert!(r1.awaiting_input.is_none());
        assert!(r1.message.contains("可点击重试"));
        let r2 = get_task(&conn, &old_queued.id).unwrap().unwrap();
        assert_eq!(r2.status, "failed");
        let r3 = get_task(&conn, &recent_running.id).unwrap().unwrap();
        assert_eq!(r3.status, "running");
        let r4 = get_task(&conn, &old_success.id).unwrap().unwrap();
        assert_eq!(r4.status, "success");
    }

    #[test]
    fn due_status_task_scheduler_and_prune_and_columns() {
        let conn = mem();
        upsert_account(&conn, "acc_1", "douyin", "dy", "dy", "douyin_dy.json", b"blob").unwrap();
        let due = create_task(&conn, "douyin", "acc_1", "dy", "待回查", "{}").unwrap();
        update_task(&conn, &due.id, Some("success"), Some(100), Some("完成"), Some(r#"{"publishStatus":{"state":"reviewing"}}"#)).unwrap();
        update_task_publish_summary(&conn, &due.id, Some("reviewing"), Some("2026-12-20T00:00:00+08:00"), 2, Some("2026-12-20T00:00:00+08:00"), 0).unwrap();
        let now = "2026-12-20T00:05:00+08:00";
        let picked = find_due_status_task(&conn, now).unwrap().unwrap();
        assert_eq!(picked.id, due.id);
        // 未到期不返回
        update_task_publish_summary(&conn, &due.id, None, None, 2, Some("2026-12-20T01:00:00+08:00"), 0).unwrap();
        assert!(find_due_status_task(&conn, now).unwrap().is_none());
        // 账号失效 / 有运行中任务时不返回
        update_task_publish_summary(&conn, &due.id, None, None, 2, Some("2026-12-20T00:00:00+08:00"), 0).unwrap();
        set_account_status(&conn, "acc_1", "invalid", None).unwrap();
        assert!(find_due_status_task(&conn, now).unwrap().is_none());
        set_account_status(&conn, "acc_1", "valid", None).unwrap();
        let running = create_task(&conn, "kuaishou", "acc_2", "ks", "运行中", "{}").unwrap();
        update_task(&conn, &running.id, Some("running"), Some(10), Some("运行"), None).unwrap();
        assert!(find_due_status_task(&conn, now).unwrap().is_none());
        update_task(&conn, &running.id, Some("success"), Some(100), Some("完成"), None).unwrap();

        // 无标题作品同样进入自动回查调度（先把上一条到期任务推到稍后，便于断言选中最新无标题任务）
        update_task_publish_summary(&conn, &due.id, None, None, 2, Some("2026-12-20T02:00:00+08:00"), 0).unwrap();
        let untitled = create_task(&conn, "kuaishou", "acc_2", "ks", "", "{}").unwrap();
        update_task(&conn, &untitled.id, Some("success"), Some(100), Some("完成"), Some(r#"{"publishStatus":{"state":"reviewing"}}"#)).unwrap();
        update_task_publish_summary(&conn, &untitled.id, Some("reviewing"), Some("2026-12-20T00:00:00+08:00"), 1, Some("2026-12-20T00:00:00+08:00"), 0).unwrap();
        let picked_untitled = find_due_status_task(&conn, now).unwrap().unwrap();
        assert_eq!(picked_untitled.id, untitled.id);
        assert!(picked_untitled.title.is_empty());
        conn.execute("DELETE FROM tasks WHERE id = ?1", params![untitled.id]).unwrap();

        // 历史清理：只保留最近 keep 条已结束任务
        for i in 0..5 {
            let t = create_task(&conn, "douyin", "acc_1", "dy", &format!("旧任务{i}"), "{}").unwrap();
            update_task(&conn, &t.id, Some("success"), Some(100), Some("完成"), None).unwrap();
            let ts = format!("2026-12-19T0{i}:00:00+08:00");
            conn.execute("UPDATE tasks SET updated_at = ?2 WHERE id = ?1", params![t.id, ts]).unwrap();
        }
        let removed = prune_finished_tasks(&conn, 3).unwrap();
        assert!(removed > 0);
        assert_eq!(list_history(&conn, 100).unwrap().len(), 3);

        // 迁移后的新列存在
        let cols = table_columns(&conn, "tasks").unwrap();
        for col in ["heartbeat_at", "publish_state", "status_checked_at", "status_checks", "status_next_check_at", "status_fail_count", "batch_id", "content_hash", "retry_count"] {
            assert!(cols.iter().any(|c| c == col), "missing {col}: {cols:?}");
        }
    }

    #[test]
    fn auto_retry_schedule_respects_status_and_max() {
        let conn = mem();
        let task = create_task(&conn, "douyin", "acc_1", "dy", "自动重试", "{}").unwrap();
        update_task(&conn, &task.id, Some("failed"), Some(30), Some("临时网络错误"), Some(r#"{"errorCode":"NETWORK"}"#)).unwrap();
        assert!(schedule_auto_retry(&conn, &task.id, "5 秒后自动重试（第 1/2 次）", 2).unwrap());
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!(t.status, "queued");
        assert_eq!(t.retry_count, 1);
        assert!(t.result.is_none());
        // 已 queued 时重复调度不会再次累加
        assert!(!schedule_auto_retry(&conn, &task.id, "不应生效", 2).unwrap());
        // 第二次失败后允许再重试一次
        update_task(&conn, &task.id, Some("failed"), Some(40), Some("再次失败"), None).unwrap();
        assert!(schedule_auto_retry(&conn, &task.id, "15 秒后自动重试（第 2/2 次）", 2).unwrap());
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!(t.retry_count, 2);
        // 达到上限后不再调度
        update_task(&conn, &task.id, Some("failed"), Some(50), Some("仍失败"), None).unwrap();
        assert!(!schedule_auto_retry(&conn, &task.id, "超过上限", 2).unwrap());
        // 手动重试会重置 retry_count
        reset_task_for_retry(&conn, &task.id).unwrap();
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!(t.retry_count, 0);
        assert_eq!(t.status, "queued");
    }

    #[test]
    fn awaiting_input_roundtrip_and_legacy_migration() {
        let conn = mem();
        let task = create_task(&conn, "douyin", "acc_1", "douyin_a", "标题", "{}").unwrap();
        assert!(task.awaiting_input.is_none());

        set_task_awaiting_input(&conn, &task.id, Some("sms_code")).unwrap();
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!(t.awaiting_input.as_deref(), Some("sms_code"));

        reset_task_for_retry(&conn, &task.id).unwrap();
        let t = get_task(&conn, &task.id).unwrap().unwrap();
        assert_eq!(t.status, "queued");
        assert!(t.awaiting_input.is_none());

        // 旧版本数据库没有 awaiting_input 列，init_schema 应自动补列。
        let legacy = Connection::open_in_memory().unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE tasks (
                    id TEXT PRIMARY KEY, platform TEXT NOT NULL, account_id TEXT NOT NULL,
                    account_name TEXT NOT NULL, title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'queued',
                    progress INTEGER NOT NULL DEFAULT 0, message TEXT NOT NULL DEFAULT '',
                    payload_json TEXT NOT NULL, result_json TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
                );",
            )
            .unwrap();
        init_schema(&legacy).unwrap();
        let mut stmt = legacy.prepare("PRAGMA table_info(tasks)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(cols.iter().any(|c| c == "awaiting_input"), "columns: {cols:?}");
    }

    #[test]
    fn drafts_roundtrip() {
        let conn = mem();
        let d = save_draft(&conn, &DraftInput { id: None, name: "草稿".into(), payload: serde_json::json!({"title":"x"}) }).unwrap();
        assert_eq!(list_drafts(&conn).unwrap().len(), 1);
        let d2 = save_draft(&conn, &DraftInput { id: Some(d.id.clone()), name: "草稿2".into(), payload: serde_json::json!({"title":"y"}) }).unwrap();
        assert_eq!(d.id, d2.id);
        delete_draft(&conn, &d.id).unwrap();
        assert!(list_drafts(&conn).unwrap().is_empty());
    }
}
