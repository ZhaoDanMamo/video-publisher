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
    // 轻量迁移：兼容此前创建的本地数据库（tasks 表没有 awaiting_input 列）。
    let mut has_awaiting_input = false;
    {
        let mut stmt = conn.prepare("PRAGMA table_info(tasks)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in rows {
            if col? == "awaiting_input" {
                has_awaiting_input = true;
                break;
            }
        }
    }
    if !has_awaiting_input {
        conn.execute("ALTER TABLE tasks ADD COLUMN awaiting_input TEXT", [])?;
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
const TASK_COLS: &str = "id, platform, account_id, account_name, title, status, progress, message, created_at, updated_at, payload_json, result_json, awaiting_input";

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
    let id = format!("task_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let now = now_iso();
    conn.execute(
        "INSERT INTO tasks (id, platform, account_id, account_name, title, status, progress, message, payload_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'queued', 0, '排队中', ?6, ?7, ?7)",
        params![id, platform, account_id, account_name, title, payload_json, now],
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
        created_at: now.clone(),
        updated_at: now,
    })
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

pub fn reset_task_for_retry(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE tasks SET status = 'queued', progress = 0, message = '重试排队中', result_json = NULL, awaiting_input = NULL, updated_at = ?2 WHERE id = ?1",
        params![id, now_iso()],
    )?;
    Ok(())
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
