use crate::crypto;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::models::*;
use crate::worker::{terminate_process_group, WorkerConfig};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

pub struct Core {
    pub data_dir: PathBuf,
    pub db: Mutex<Connection>,
    pub worker: WorkerConfig,
    pub master_key: [u8; 32],
    logins: Mutex<HashMap<String, LoginTicket>>,
    login_pids: Mutex<HashMap<String, u32>>,
    running_pids: Mutex<HashMap<String, u32>>,
    /// 发布并发信号量：不同账号/平台可并发，同一账号仍由 profile_locks 串行。
    publish_semaphore: Arc<Semaphore>,
    /// 按账号串行化所有会使用持久化 Chromium 档案的操作（发布/检测/作品/状态回查），
    /// 避免同一账号档案目录并发锁冲突。
    profile_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl Core {
    pub fn new(data_dir: PathBuf) -> AppResult<Arc<Self>> {
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(data_dir.join("cookies"))?;
        std::fs::create_dir_all(data_dir.join("qrcodes"))?;
        let conn = db::open(&data_dir.join("app.db"))?;
        // 跨进程安全阈值：仅恢复超过 45 分钟无进展的非终态任务（正常情况下单个发布最长 30 分钟），
        // 避免 MCP 进程启动时误伤另一个正在运行的任务。
        let stale_before =
            (chrono::Local::now() - chrono::Duration::minutes(45)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if let Ok(n) = db::recover_stale_tasks(&conn, &stale_before) {
            if n > 0 {
                eprintln!("[core] recovered {n} stale running/queued task(s) as failed for retry");
            }
        }
        // 清理已恢复为失败/终态任务的遗留 worker 进程组（45 分钟前的孤儿进程）
        cleanup_orphan_workers(&conn, &data_dir);
        prune_old_files(&data_dir.join("logs"), 200);
        prune_old_files(&data_dir.join("failures"), 200);
        let max_history = db::read_settings(&conn).map(|s| s.max_history).unwrap_or(100);
        if let Ok(n) = db::prune_finished_tasks(&conn, max_history) {
            if n > 0 {
                eprintln!("[core] pruned {n} old finished task(s) beyond max_history={max_history}");
            }
        }
        // 默认与四平台数量一致：一次多平台发布的平台子任务可同时开始（单账号仍由 profile 锁串行）。
        let concurrency = std::env::var("VIDEO_PUBLISHER_PUBLISH_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(4)
            .clamp(1, 4);
        let master_key = crypto::load_or_create_master_key(&data_dir)?;
        let worker = WorkerConfig::discover();
        Ok(Arc::new(Self {
            data_dir,
            db: Mutex::new(conn),
            worker,
            master_key,
            logins: Mutex::new(HashMap::new()),
            login_pids: Mutex::new(HashMap::new()),
            running_pids: Mutex::new(HashMap::new()),
            publish_semaphore: Arc::new(Semaphore::new(concurrency)),
            profile_locks: Mutex::new(HashMap::new()),
        }))
    }

    /// 账号级隔离锁：进程内 tokio 互斥 + 跨进程 flock 文件锁（browser_profiles/.locks/<account>.lock）。
    async fn lock_profile(&self, account_id: &str, timeout: Duration) -> AppResult<ProfileGuard> {
        let lock = {
            let mut map = self.profile_locks.lock().unwrap();
            map.entry(account_id.to_string())
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        let local = tokio::time::timeout(timeout, lock.lock_owned())
            .await
            .map_err(|_| AppError::Msg("账号正在被其他任务使用，请稍后重试".into()))?;
        let lock_dir = self.data_dir.join("browser_profiles").join(".locks");
        let safe_id: String = account_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
            .collect();
        let path = lock_dir.join(format!("{safe_id}.lock"));
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(file) = try_acquire_file_lock(&path) {
                return Ok(ProfileGuard { _local: local, _file: file });
            }
            if Instant::now() >= deadline {
                return Err(AppError::Msg(
                    "该账号正在被其他进程的任务使用（浏览器档案已锁定），请稍后重试".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn mark_account_invalid(&self, account_id: &str) {
        let conn = self.db.lock().unwrap();
        let _ = db::set_account_status(&conn, account_id, "invalid", Some(&db::now_iso()));
    }

    // ------------------------------------------------------------------
    // Settings
    // ------------------------------------------------------------------
    pub fn get_settings(&self) -> AppResult<Settings> {
        let conn = self.db.lock().unwrap();
        db::read_settings(&conn)
    }

    // ------------------------------------------------------------------
    // 「作品类型一键套用」自定义映射（按平台保存，重启后沿用）
    // ------------------------------------------------------------------
    pub fn get_preset_overrides(&self) -> AppResult<PresetOverrides> {
        let conn = self.db.lock().unwrap();
        db::read_preset_overrides(&conn)
    }

    pub fn save_preset_override(
        &self,
        kind: &str,
        actions: HashMap<String, PresetAction>,
    ) -> AppResult<PresetOverrides> {
        if !is_valid_preset_kind(kind) {
            return Err(AppError::Msg(format!("不支持的一键套用类型：{kind}")));
        }
        let mut normalized: HashMap<String, PresetAction> = HashMap::new();
        for (platform, action) in actions {
            if !is_valid_platform(&platform) {
                return Err(AppError::Msg(format!("不支持的平台：{platform}")));
            }
            let action = normalize_preset_action(&platform, action).map_err(AppError::Msg)?;
            normalized.insert(platform, action);
        }
        // 保存完整四平台映射：未提交的平台沿用系统默认值，避免后续平台元数据变化导致缺失
        let mut full: HashMap<String, PresetAction> = HashMap::new();
        for platform in ["douyin", "kuaishou", "tencent", "weibo"] {
            let action = normalized
                .remove(platform)
                .or_else(|| default_preset_action(platform, kind))
                .ok_or_else(|| AppError::Msg(format!("无法生成 {platform} 的默认映射")))?;
            let action = normalize_preset_action(platform, action).map_err(AppError::Msg)?;
            full.insert(platform.to_string(), action);
        }
        let mut overrides = self.get_preset_overrides()?;
        if let Some(map) = overrides.map_mut(kind) {
            *map = full;
        }
        {
            let conn = self.db.lock().unwrap();
            db::write_preset_overrides(&conn, &overrides)?;
        }
        Ok(overrides)
    }

    pub fn reset_preset_override(&self, kind: &str) -> AppResult<PresetOverrides> {
        if !is_valid_preset_kind(kind) {
            return Err(AppError::Msg(format!("不支持的一键套用类型：{kind}")));
        }
        let mut overrides = self.get_preset_overrides()?;
        if let Some(map) = overrides.map_mut(kind) {
            map.clear();
        }
        {
            let conn = self.db.lock().unwrap();
            db::write_preset_overrides(&conn, &overrides)?;
        }
        Ok(overrides)
    }

    pub fn update_settings(&self, settings: Settings) -> AppResult<Settings> {
        {
            let conn = self.db.lock().unwrap();
            db::write_settings(&conn, &settings)?;
            let _ = db::prune_finished_tasks(&conn, settings.max_history.clamp(10, 500));
        }
        self.get_settings()
    }

    // ------------------------------------------------------------------
    // 数据备份与恢复
    // ------------------------------------------------------------------
    pub fn list_backups(&self) -> AppResult<Vec<BackupInfo>> {
        let dir = self.data_dir.join("backups");
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(out);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("db") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Local> = t.into();
                    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                })
                .unwrap_or_default();
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            out.push(BackupInfo {
                name,
                path: path.to_string_lossy().to_string(),
                size_bytes: meta.len(),
                modified_at: modified,
            });
        }
        out.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
        Ok(out)
    }

    pub fn backup_database(&self) -> AppResult<String> {
        let dir = self.data_dir.join("backups");
        ensure_private_dir(&dir)?;
        let path = unique_backup_path(&dir, "app_backup");
        {
            let conn = self.db.lock().unwrap();
            vacuum_into(&conn, &path)?;
        }
        set_private_file(&path);
        prune_backup_files(&dir, 10);
        Ok(path.to_string_lossy().to_string())
    }

    pub fn restore_database(&self, backup_path: &str) -> AppResult<String> {
        let backups_dir = self.data_dir.join("backups");
        let backups_canon = std::fs::canonicalize(&backups_dir)
            .map_err(|_| AppError::Msg("备份目录不存在，请先创建备份".into()))?;
        let candidate = std::fs::canonicalize(backup_path.trim())
            .map_err(|_| AppError::Msg("备份文件不存在".into()))?;
        if !candidate.starts_with(&backups_canon) {
            return Err(AppError::Msg("只允许恢复 backups 目录内的备份文件".into()));
        }
        if candidate.extension().and_then(|s| s.to_str()) != Some("db") {
            return Err(AppError::Msg("备份文件格式无效（需 .db）".into()));
        }
        {
            let check = Connection::open_with_flags(
                &candidate,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|e| AppError::Msg(format!("无法打开备份文件：{e}")))?;
            let integrity: String = check
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .map_err(|e| AppError::Msg(format!("备份完整性校验失败：{e}")))?;
            if integrity != "ok" {
                return Err(AppError::Msg(format!("备份文件损坏：{integrity}")));
            }
            let tables: i64 = check.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('tasks','accounts','settings')",
                [],
                |r| r.get(0),
            )?;
            if tables < 3 {
                return Err(AppError::Msg("备份文件不是有效的应用数据库（缺少必要数据表）".into()));
            }
        }

        let mut guard = self.db.lock().unwrap();
        let active: i64 = guard.query_row(
            "SELECT COUNT(*) FROM tasks WHERE status IN ('queued', 'running')",
            [],
            |r| r.get(0),
        )?;
        if active > 0 {
            return Err(AppError::Msg("有任务正在排队或执行，请等待完成后再恢复备份".into()));
        }
        let _ = guard.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        ensure_private_dir(&backups_dir)?;
        let pre_path = unique_backup_path(&backups_dir, "pre_restore");
        vacuum_into(&guard, &pre_path)?;
        set_private_file(&pre_path);

        let placeholder = Connection::open_in_memory()?;
        let old = std::mem::replace(&mut *guard, placeholder);
        drop(old);
        let db_path = self.data_dir.join("app.db");
        for suffix in ["-wal", "-shm"] {
            let mut side = db_path.as_os_str().to_os_string();
            side.push(suffix);
            let _ = std::fs::remove_file(side);
        }
        std::fs::copy(&candidate, &db_path)
            .map_err(|e| AppError::Msg(format!("覆盖数据库失败：{e}")))?;
        set_private_file(&db_path);
        let reopened = db::open(&db_path)?;
        *guard = reopened;
        drop(guard);
        prune_backup_files(&backups_dir, 10);
        Ok(candidate.to_string_lossy().to_string())
    }

    // ------------------------------------------------------------------
    // Accounts
    // ------------------------------------------------------------------
    pub fn list_accounts(&self) -> AppResult<Vec<Account>> {
        let conn = self.db.lock().unwrap();
        db::list_accounts(&conn)
    }

    pub fn get_account(&self, id: &str) -> AppResult<Account> {
        let conn = self.db.lock().unwrap();
        db::get_account(&conn, id)?.ok_or_else(|| AppError::Msg(format!("账号不存在：{id}")))
    }

    pub fn delete_account(&self, id: &str) -> AppResult<()> {
        let (cookie_file, profile_dir) = {
            let conn = self.db.lock().unwrap();
            let account = db::get_account(&conn, id)?;
            db::delete_account(&conn, id)?;
            let cookie_file = account.as_ref().and_then(|a| a.cookie_file.clone());
            let profile_dir = account
                .as_ref()
                .map(|a| self.data_dir.join("browser_profiles").join(format!("{}_{}", a.platform, a.id)));
            (cookie_file, profile_dir)
        };
        if let Some(name) = cookie_file {
            let _ = std::fs::remove_file(self.data_dir.join("cookies").join(name));
        }
        if let Some(dir) = profile_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Login (扫码登录，独立长驻子进程 + 后台线程读取事件)
    // ------------------------------------------------------------------
    pub fn login_start(self: &Arc<Self>, platform: &str, account_name: Option<String>) -> AppResult<LoginTicket> {
        if !is_valid_platform(platform) {
            return Err(AppError::Msg(format!("不支持的平台：{platform}")));
        }
        let settings = self.get_settings()?;
        let account_name = match account_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(name) => name,
            None => format!("{platform}_{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
        };
        if account_name.chars().count() > 40 {
            return Err(AppError::Msg("账号别名过长（最多 40 个字符）".into()));
        }
        if account_name.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\' || c == ':') {
            return Err(AppError::Msg("账号别名不能包含空白或 / \\ : 等字符".into()));
        }

        let account_id = {
            let conn = self.db.lock().unwrap();
            match db::find_account_id(&conn, platform, &account_name)? {
                Some(id) => id,
                None => format!("acc_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]),
            }
        };

        let login_id = format!("login_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let ticket = LoginTicket {
            login_id: login_id.clone(),
            platform: platform.to_string(),
            account_name: account_name.clone(),
            account_id: None,
            status: "starting".into(),
            message: "正在启动登录流程…".into(),
            qr_data_url: None,
            progress: 0,
        };
        self.logins.lock().unwrap().insert(login_id.clone(), ticket.clone());

        let mut cmd = self.worker.std_command("login", &self.data_dir, settings.fake_mode);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.update_login(&login_id, |t| {
                    t.status = "failed".into();
                    t.message = format!("无法启动 Python worker：{e}（{}）", self.worker.python.display());
                });
                return self.login_ticket(&login_id);
            }
        };
        let pid = child.id();
        self.login_pids.lock().unwrap().insert(login_id.clone(), pid);
        let payload = json!({
            "platform": platform,
            "accountId": account_id.clone(),
            "accountName": account_name,
            "headless": settings.headless,
        });
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(format!("{payload}\n").as_bytes());
            let _ = stdin.flush();
        }
        // stdin 在此 drop，worker 读完一行 JSON 后不再等待输入。

        let core = Arc::clone(self);
        let lid = login_id.clone();
        let platform_owned = platform.to_string();
        let account_name_owned = account_name.clone();
        let fake = settings.fake_mode;
        std::thread::spawn(move || {
            core.login_thread(lid, child, platform_owned, account_name_owned, account_id, fake);
        });
        Ok(ticket)
    }

    pub fn login_status(&self, login_id: &str) -> AppResult<LoginTicket> {
        self.login_ticket(login_id)
    }

    pub fn login_cancel(&self, login_id: &str) -> AppResult<LoginTicket> {
        let ticket = self.login_ticket(login_id)?;
        if matches!(ticket.status.as_str(), "success" | "failed" | "cancelled") {
            return Ok(ticket);
        }
        let pid = self.login_pids.lock().unwrap().get(login_id).copied();
        self.update_login(login_id, |t| {
            t.status = "cancelled".into();
            t.message = "已取消登录".into();
        });
        if let Some(pid) = pid {
            terminate_process_group(pid);
        }
        self.login_ticket(login_id)
    }

    fn login_ticket(&self, login_id: &str) -> AppResult<LoginTicket> {
        self.logins
            .lock()
            .unwrap()
            .get(login_id)
            .cloned()
            .ok_or_else(|| AppError::Msg(format!("登录会话不存在：{login_id}")))
    }

    fn update_login<F: FnOnce(&mut LoginTicket)>(&self, login_id: &str, f: F) {
        if let Some(ticket) = self.logins.lock().unwrap().get_mut(login_id) {
            f(ticket);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn login_thread(
        self: Arc<Self>,
        login_id: String,
        mut child: std::process::Child,
        platform: String,
        account_name: String,
        account_id: String,
        _fake: bool,
    ) {
        let stdout = child.stdout.take();
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    eprintln!("[worker:login] {line}");
                }
            });
        }

        let mut final_event: Option<(bool, String, Option<Value>)> = None;
        if let Some(stdout) = stdout {
            use std::io::{BufRead, BufReader};
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                match ev.get("event").and_then(|v| v.as_str()).unwrap_or("") {
                    "qr" => {
                        if let Some(b64) = ev.get("pngBase64").and_then(|v| v.as_str()) {
                            let msg = ev
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("请使用手机 App 扫描二维码登录")
                                .to_string();
                            let data_url = format!("data:image/png;base64,{b64}");
                            self.update_login(&login_id, |t| {
                                if matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                                    return;
                                }
                                t.status = "waiting_scan".into();
                                t.qr_data_url = Some(data_url);
                                t.message = msg;
                                t.progress = 20;
                            });
                        }
                    }
                    "status" => {
                        if let Some(msg) = ev.get("message").and_then(|v| v.as_str()) {
                            let msg = msg.to_string();
                            self.update_login(&login_id, |t| {
                                if matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                                    return;
                                }
                                t.message = msg;
                            });
                        }
                    }
                    "progress" => {
                        let p = ev.get("progress").and_then(|v| v.as_i64()).unwrap_or(0);
                        let msg = ev.get("message").and_then(|v| v.as_str()).map(|s| s.to_string());
                        self.update_login(&login_id, |t| {
                            if matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                                return;
                            }
                            t.progress = p;
                            if let Some(m) = msg {
                                t.message = m;
                            }
                            if t.qr_data_url.is_some() && p >= 60 && t.status == "waiting_scan" {
                                t.status = "scanned".into();
                            }
                        });
                    }
                    "result" => {
                        let ok = ev.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                        let message = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let data = ev.get("data").cloned();
                        final_event = Some((ok, message, data));
                        break;
                    }
                    _ => {}
                }
            }
        }
        let exit_status = child.wait().ok();
        self.login_pids.lock().unwrap().remove(&login_id);
        let cancelled = self
            .logins
            .lock()
            .unwrap()
            .get(&login_id)
            .map(|t| t.status == "cancelled")
            .unwrap_or(false);
        if cancelled {
            let _ = std::fs::remove_file(self.data_dir.join("cookies").join(relative_cookie_name(&platform, &account_name)));
            return;
        }
        match final_event {
            Some((true, message, data)) => {
                let cookie_path = data
                    .as_ref()
                    .and_then(|d| d.get("accountFile"))
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.data_dir.join("cookies").join(relative_cookie_name(&platform, &account_name)));
                match self.ingest_cookie(&account_id, &platform, &account_name, &cookie_path) {
                    Ok(()) => self.update_login(&login_id, |t| {
                        t.status = "success".into();
                        t.message = if message.is_empty() { "登录成功".into() } else { message };
                        t.progress = 100;
                        t.account_id = Some(account_id.clone());
                    }),
                    Err(e) => self.update_login(&login_id, |t| {
                        t.status = "failed".into();
                        t.message = format!("登录成功但 Cookie 加密保存失败：{e}");
                    }),
                }
            }
            Some((false, message, _)) => self.update_login(&login_id, |t| {
                t.status = "failed".into();
                t.message = if message.is_empty() { "登录失败".into() } else { message };
            }),
            None => {
                let msg = match exit_status {
                    Some(s) if !s.success() => format!("登录进程异常退出（{s}）"),
                    _ => "登录进程已结束但未返回结果".to_string(),
                };
                self.update_login(&login_id, |t| {
                    t.status = "failed".into();
                    t.message = msg;
                });
            }
        }
    }

    fn ingest_cookie(&self, account_id: &str, platform: &str, account_name: &str, cookie_path: &Path) -> AppResult<()> {
        let bytes = std::fs::read(cookie_path).map_err(|e| AppError::Msg(format!("读取 Cookie 失败：{e}")))?;
        let blob = crypto::encrypt(&self.master_key, &bytes)?;
        let cookie_file = relative_cookie_name(platform, account_name);
        {
            let conn = self.db.lock().unwrap();
            db::upsert_account(&conn, account_id, platform, account_name, account_name, &cookie_file, &blob)?;
        }
        let _ = std::fs::remove_file(cookie_path);
        Ok(())
    }

    /// 把加密的 Cookie 解密到 0700/0600 临时文件，供 worker 使用；返回账号信息。
    fn prepare_cookie_file(&self, account_id: &str) -> AppResult<(Account, Option<PathBuf>)> {
        let (account, blob) = {
            let conn = self.db.lock().unwrap();
            db::get_account_with_blob(&conn, account_id)?
                .ok_or_else(|| AppError::Msg(format!("账号不存在：{account_id}")))?
        };
        let Some(blob) = blob else {
            return Ok((account, None));
        };
        let plaintext = crypto::decrypt(&self.master_key, &blob)?;
        let dir = self.data_dir.join("cookies");
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let file_name = account
            .cookie_file
            .clone()
            .unwrap_or_else(|| relative_cookie_name(&account.platform, &account.account_name));
        let path = dir.join(&file_name);
        std::fs::write(&path, plaintext)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok((account, Some(path)))
    }

    /// worker 可能刷新了 Cookie：如果明文文件存在则重新加密写回数据库并删除明文。
    fn reseal_cookie(&self, account_id: &str) {
        let cookie_file = {
            let conn = self.db.lock().unwrap();
            match db::get_account(&conn, account_id) {
                Ok(Some(a)) => a.cookie_file,
                _ => None,
            }
        };
        let Some(name) = cookie_file else { return };
        let path = self.data_dir.join("cookies").join(&name);
        if !path.is_file() {
            return;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(blob) = crypto::encrypt(&self.master_key, &bytes) {
                let conn = self.db.lock().unwrap();
                let _ = db::update_cookie_blob(&conn, account_id, &name, &blob);
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    fn cleanup_cookie_file(&self, account_id: &str) {
        let cookie_file = {
            let conn = self.db.lock().unwrap();
            match db::get_account(&conn, account_id) {
                Ok(Some(a)) => a.cookie_file,
                _ => None,
            }
        };
        if let Some(name) = cookie_file {
            let _ = std::fs::remove_file(self.data_dir.join("cookies").join(name));
        }
    }

    // ------------------------------------------------------------------
    // Account check
    // ------------------------------------------------------------------
    pub async fn account_check(self: &Arc<Self>, account_id: &str) -> AppResult<Account> {
        let _profile_guard = self.lock_profile(account_id, Duration::from_secs(300)).await?;
        let settings = self.get_settings()?;
        let (account, cookie_path) = self.prepare_cookie_file(account_id)?;
        if cookie_path.is_none() {
            {
                let conn = self.db.lock().unwrap();
                db::set_account_status(&conn, account_id, "invalid", Some(&db::now_iso()))?;
            }
            return self.get_account(account_id);
        }
        {
            let conn = self.db.lock().unwrap();
            db::set_account_status(&conn, account_id, "checking", None)?;
        }
        let payload = json!({
            "platform": account.platform,
            "accountId": account.id,
            "accountName": account.account_name,
            "headless": settings.headless,
        });
        let outcome = self
            .run_worker_json("check", &payload, &settings, Duration::from_secs(180))
            .await;
        self.reseal_cookie(account_id);
        self.cleanup_cookie_file(account_id);
        let ok = matches!(outcome, Ok((true, _, _)));
        {
            let conn = self.db.lock().unwrap();
            db::set_account_status(&conn, account_id, if ok { "valid" } else { "invalid" }, Some(&db::now_iso()))?;
        }
        self.get_account(account_id)
    }

    // ------------------------------------------------------------------
    // Video analysis / auto cover
    // ------------------------------------------------------------------
    fn video_cache_key(video: &Path) -> String {
        use std::hash::{Hash, Hasher};
        let meta = std::fs::metadata(video).ok();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        video.to_string_lossy().hash(&mut hasher);
        if let Some(meta) = meta {
            meta.len().hash(&mut hasher);
            if let Ok(modified) = meta.modified() {
                if let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH) {
                    elapsed.as_secs().hash(&mut hasher);
                    elapsed.subsec_nanos().hash(&mut hasher);
                }
            }
        }
        format!("{:016x}", hasher.finish())
    }

    fn video_frames_script(&self) -> PathBuf {
        self.worker
            .script
            .parent()
            .map(|dir| dir.join("video_frames.py"))
            .unwrap_or_else(|| PathBuf::from("worker/video_frames.py"))
    }

    fn run_video_frames_script(
        &self,
        video: &Path,
        out_dir: &Path,
        prefix: &str,
        count: usize,
        thumbnails: bool,
    ) -> AppResult<Value> {
        let script = self.video_frames_script();
        if !script.is_file() {
            return Err(AppError::Msg(format!("缺少视频分析脚本：{}", script.display())));
        }
        let payload = json!({
            "video": video.to_string_lossy(),
            "outDir": out_dir.to_string_lossy(),
            "prefix": prefix,
            "count": count,
            "thumbnails": thumbnails,
        });
        let mut child = self
            .worker
            .script_command(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                AppError::Msg(format!(
                    "无法启动视频分析脚本（{}）：{e}",
                    self.worker.python.display()
                ))
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.to_string().as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|e| AppError::Msg(format!("视频分析脚本执行失败：{e}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let parsed: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
            let extra = if stderr.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", stderr.trim())
            };
            AppError::Msg(format!("视频分析脚本输出异常：{}{}", stdout.trim(), extra))
        })?;
        if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let msg = parsed
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("视频分析失败");
            return Err(AppError::Msg(msg.to_string()));
        }
        Ok(parsed)
    }

    /// 仅允许 mp4 / mov 视频文件（按扩展名，忽略大小写）。
    pub fn video_format_supported(path: &str) -> bool {
        Path::new(path.trim())
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mov"))
            .unwrap_or(false)
    }

    fn ensure_supported_video(path: &str) -> AppResult<()> {
        if Self::video_format_supported(path) {
            return Ok(());
        }
        let name = Path::new(path.trim())
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        Err(AppError::Msg(format!(
            "仅支持 mp4 / mov 格式的视频文件，不支持「{name}」，请重新选择"
        )))
    }

    /// 分析本地视频：返回时长/分辨率/帧率与若干候选封面帧（含 3:4 / 4:3 裁剪文件与缩略图）。
    pub fn analyze_video(&self, video_path: &str) -> AppResult<VideoAnalysis> {
        let video_path = video_path.trim();
        let video = Path::new(video_path);
        if !video.is_file() {
            return Err(AppError::Msg(format!("视频文件不存在：{video_path}")));
        }
        Self::ensure_supported_video(video_path)?;
        let key = Self::video_cache_key(video);
        let out_dir = self.data_dir.join("derived_covers").join(format!("v_{key}"));
        let value = self.run_video_frames_script(video, &out_dir, "frame", 6, true)?;
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FramesOutput {
            duration: f64,
            fps: f64,
            width: u32,
            height: u32,
            frames: Vec<VideoFrame>,
        }
        let parsed: FramesOutput = serde_json::from_value(value)
            .map_err(|e| AppError::Msg(format!("解析视频分析结果失败：{e}")))?;
        if parsed.frames.is_empty() {
            return Err(AppError::Msg("未能从视频抓取到可用画面".into()));
        }
        let poster = parsed.frames.first().and_then(|f| f.thumbnail.clone());
        Ok(VideoAnalysis {
            path: video_path.to_string(),
            duration: parsed.duration,
            fps: parsed.fps,
            width: parsed.width,
            height: parsed.height,
            frames: parsed.frames,
            poster,
        })
    }

    /// 自动抓取视频首帧作为封面，返回生成并裁剪好的竖版封面文件路径。
    pub fn extract_auto_cover(&self, video_path: &str) -> AppResult<String> {
        let video_path = video_path.trim();
        let video = Path::new(video_path);
        if !video.is_file() {
            return Err(AppError::Msg(format!("视频文件不存在：{video_path}")));
        }
        Self::ensure_supported_video(video_path)?;
        let key = Self::video_cache_key(video);
        let out_dir = self.data_dir.join("derived_covers").join(format!("v_{key}"));
        let value = self.run_video_frames_script(video, &out_dir, "frame", 1, false)?;
        let path = value
            .get("frames")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|f| f.get("portraitPath"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if path.is_empty() || !Path::new(&path).is_file() {
            return Err(AppError::Msg("自动抓取封面失败（未生成封面文件）".into()));
        }
        Ok(path)
    }

    // ------------------------------------------------------------------
    // Publish / tasks
    // ------------------------------------------------------------------
    pub fn publish_submit(self: &Arc<Self>, req: PublishRequest) -> AppResult<PublishResult> {
        let settings = self.get_settings()?;
        if req.items.is_empty() {
            return Err(AppError::Msg("请至少选择一个发布平台".into()));
        }
        let video = req.video_path.trim().to_string();
        if video.is_empty() {
            return Err(AppError::Msg("请选择要发布的视频文件".into()));
        }
        Self::ensure_supported_video(&video)?;
        if !settings.fake_mode {
            let meta = std::fs::metadata(&video)
                .map_err(|_| AppError::Msg(format!("视频文件不存在或无法读取：{video}")))?;
            if meta.len() == 0 {
                return Err(AppError::Msg(format!("视频文件为空：{video}")));
            }
        }
        // 一次发布提交 = 一个发布任务：同一批次的各平台子任务共享 batch_id。
        let requested_batch = req
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        if let Some(id) = &requested_batch {
            if id.len() > 80
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(AppError::Msg("requestId 格式无效（最多 80 位字母数字/-/_/.）".into()));
            }
            let existing = {
                let conn = self.db.lock().unwrap();
                db::list_tasks_by_batch(&conn, id)?
            };
            if !existing.is_empty() {
                if req.auto_start {
                    for t in existing.iter().filter(|t| t.status == "queued") {
                        if let Err(e) = self.spawn_task(t.id.clone()) {
                            self.fail_task(&t.id, Some(0), &format!("无法启动任务调度：{e}"));
                        }
                    }
                }
                return Ok(PublishResult {
                    task_ids: existing.into_iter().map(|t| t.id).collect(),
                    batch_id: requested_batch,
                });
            }
        }
        let batch_id = Some(requested_batch.unwrap_or_else(|| {
            format!("pub_{}", &uuid::Uuid::new_v4().simple().to_string()[..16])
        }));
        let accounts = self.list_accounts()?;
        struct PreparedItem {
            platform: String,
            account_id: String,
            account_name: String,
            title: String,
            payload_json: String,
            content_hash: String,
        }
        // 先完整校验并准备所有平台请求，再统一落库/入队：任一项校验失败不会留下半成品任务。
        let mut prepared: Vec<PreparedItem> = Vec::new();
        let mut seen_platforms: HashSet<String> = HashSet::new();

        for (idx, item) in req.items.iter().enumerate() {
            let platform = item.platform.as_str();
            if !is_valid_platform(platform) {
                return Err(AppError::Msg(format!("不支持的平台：{platform}")));
            }
            let label = platform_name(platform).unwrap_or(platform);
            if !seen_platforms.insert(platform.to_string()) {
                return Err(AppError::Msg(format!(
                    "{label}：同一平台只能提交一个发布任务，请勿重复添加"
                )));
            }
            let account = accounts
                .iter()
                .find(|a| a.id == item.account_id)
                .ok_or_else(|| AppError::Msg(format!("{label}：未选择有效账号，请先在账号管理添加账号")))?;
            if account.platform != platform {
                return Err(AppError::Msg(format!("{label}：账号与平台不匹配")));
            }
            if !account.has_cookie {
                return Err(AppError::Msg(format!("{label}：账号「{}」尚未完成登录，请先扫码登录", account.account_name)));
            }
            if account.status == "invalid" {
                return Err(AppError::Msg(format!("{label}：账号「{}」登录态已失效，请重新登录后再发布", account.account_name)));
            }
            let title = item.title.trim();
            if let Some(limit) = title_limit(platform) {
                if title.chars().count() > limit {
                    return Err(AppError::Msg(format!(
                        "{label}：标题最多 {limit} 个字（当前 {} 字）",
                        title.chars().count()
                    )));
                }
            }
            let desc_trim = item.desc.trim();
            let desc_limit = if platform == "kuaishou" { 500 } else { 1000 };
            if desc_trim.chars().count() > desc_limit {
                return Err(AppError::Msg(format!(
                    "{label}：简介最多 {desc_limit} 个字（当前 {} 字）",
                    desc_trim.chars().count()
                )));
            }
            let schedule = item.schedule.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(s) = &schedule {
                if !supports_schedule(platform) {
                    return Err(AppError::Msg(format!("{label}：当前版本暂不支持定时发布")));
                }
                let when = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
                    .map_err(|_| AppError::Msg(format!("{label}：定时时间格式应为 YYYY-MM-DD HH:MM")))?;
                if when <= chrono::Local::now().naive_local() + chrono::Duration::minutes(1) {
                    return Err(AppError::Msg(format!(
                        "{label}：定时发布时间必须晚于当前时间至少 1 分钟"
                    )));
                }
            }
            let effective_cover = clean_opt(&item.cover);
            let effective_portrait = clean_opt(&item.cover_portrait);
            let effective_landscape = clean_opt(&item.cover_landscape);
            let mut effective_cover = effective_cover;
            if cover_required(platform) && effective_cover.is_none() && effective_portrait.is_none() {
                if settings.fake_mode && !Path::new(&video).is_file() {
                    return Err(AppError::Msg(format!(
                        "{label}：发布视频必须上传封面图（选择 3:4 竖版封面，或选择有效视频后自动抓取）"
                    )));
                }
                let auto = self.extract_auto_cover(&video).map_err(|e| {
                    AppError::Msg(format!("{label}：未上传封面且自动抓取封面失败：{e}"))
                })?;
                effective_cover = Some(auto);
            }
            for (field_label, p) in [
                ("封面", &effective_cover),
                ("横版封面", &effective_landscape),
                ("竖版封面", &effective_portrait),
            ] {
                if let Some(p) = p.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    let path = Path::new(p);
                    if !settings.fake_mode && !path.is_file() {
                        return Err(AppError::Msg(format!("{label}：{field_label}文件不存在：{p}")));
                    }
                }
            }
            if platform == "weibo" {
                for (field_label, p) in [
                    ("封面", &effective_cover),
                    ("竖版封面", &effective_portrait),
                ] {
                    if let Some(p) = p.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        if let Ok(meta) = std::fs::metadata(p) {
                            if meta.len() > 5 * 1024 * 1024 {
                                return Err(AppError::Msg(format!("微博：{field_label}图片需小于 5MB")));
                            }
                        }
                    }
                }
            }
            // 作品类型 / 声明校验（四平台都必须经过统一归一化；不合法直接拒绝，不静默降级）
            let decl = normalize_declaration(platform, item).map_err(AppError::Msg)?;
            let tags: Vec<String> = item
                .tags
                .iter()
                .map(|t| t.trim().trim_start_matches('#').to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if tags.len() > 9 {
                return Err(AppError::Msg(format!("{label}：话题标签最多 9 个")));
            }
            let payload = json!({
                "platform": platform,
                "accountId": account.id,
                "accountName": account.account_name,
                "videoPath": video,
                "title": title,
                "desc": item.desc.trim(),
                "tags": tags,
                "schedule": schedule,
                "cover": effective_cover,
                "coverPortrait": effective_portrait,
                "coverLandscape": effective_landscape,
                "collection": clean_opt(&item.collection),
                "shortTitle": clean_opt(&item.short_title),
                "contentDeclaration": decl.content_declaration,
                "videoType": decl.video_type,
                "isOriginal": decl.is_original,
                "originalCategory": decl.original_category,
                "repostSource": decl.repost_source,
                "shootDate": decl.shoot_date,
                "shootRegion": decl.shoot_region,
                "extraStatement": decl.extra_statement,
                "draft": item.draft,
                "clientIndex": idx,
            });
            let content_hash = content_fingerprint(item, platform, &account.id, &video);
            prepared.push(PreparedItem {
                platform: platform.to_string(),
                account_id: account.id.clone(),
                account_name: account.account_name.clone(),
                title: title.to_string(),
                payload_json: payload.to_string(),
                content_hash,
            });
        }

        if req.auto_start && tokio::runtime::Handle::try_current().is_err() {
            return Err(AppError::Msg(
                "任务调度器未在异步运行时上下文中（内部错误：publish_submit 必须在 Tokio runtime 内调用）".into(),
            ));
        }

        let duplicate_since = (chrono::Local::now() - chrono::Duration::hours(24))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let created: Vec<String> = {
            let mut conn = self.db.lock().unwrap();
            let tx = conn.transaction()?;
            let mut ids = Vec::new();
            for item in prepared {
                if !req.allow_duplicate {
                    if let Some(dup) = db::find_recent_duplicate_task(
                        &tx,
                        &item.content_hash,
                        &duplicate_since,
                    )? {
                        let label = platform_name(&item.platform).unwrap_or(&item.platform);
                        return Err(AppError::Msg(format!(
                            "{label}：检测到 24 小时内已提交过相同视频与标题/简介（任务 {}，状态 {}），请确认是否重复发布；可修改标题/简介，或设置 allowDuplicate=true 强制发布",
                            dup.id, dup.status
                        )));
                    }
                }
                let task = db::create_task_with_batch(
                    &tx,
                    &item.platform,
                    &item.account_id,
                    &item.account_name,
                    &item.title,
                    &item.payload_json,
                    batch_id.as_deref(),
                    Some(&item.content_hash),
                )?;
                ids.push(task.id);
            }
            tx.commit()?;
            ids
        };

        let mut task_ids = Vec::with_capacity(created.len());
        let mut spawn_error: Option<String> = None;
        for task_id in created {
            task_ids.push(task_id.clone());
            if req.auto_start {
                if let Err(e) = self.spawn_task(task_id.clone()) {
                    let msg = format!("无法启动任务调度：{e}");
                    self.fail_task(&task_id, Some(0), &msg);
                    spawn_error.get_or_insert(msg);
                }
            }
        }
        if let Some(err) = spawn_error {
            return Err(AppError::Msg(err));
        }
        Ok(PublishResult { task_ids, batch_id })
    }

    pub fn spawn_task(self: &Arc<Self>, task_id: String) -> AppResult<()> {
        // 必须在 Tokio 运行时上下文中调用（例如 Tauri async command 或 MCP 的 rt.block_on 内）。
        // 之前的实现直接 `tokio::spawn`，当从同步 Tauri command（主线程）调用时会在
        // `tokio::task::spawn` 内部 panic（TryCurrentError），导致整个桌面应用 SIGABRT 崩溃。
        let handle = tokio::runtime::Handle::try_current().map_err(|_| {
            AppError::Msg("任务调度器未在异步运行时上下文中（内部错误：spawn_task 必须在 Tokio runtime 内调用）".into())
        })?;
        let core = Arc::clone(self);
        handle.spawn(async move {
            core.run_task(task_id).await;
        });
        Ok(())
    }

    async fn run_task(self: Arc<Self>, task_id: String) {
        let _permit = match self.publish_semaphore.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => return,
        };
        let task = {
            let conn = self.db.lock().unwrap();
            match db::get_task(&conn, &task_id) {
                Ok(Some(t)) => t,
                _ => return,
            }
        };
        if task.status != "queued" {
            return;
        }
        // 同一账号的检测/作品/状态回查与发布串行，避免共用 Chromium 档案目录并发冲突
        let _profile_guard = match self.lock_profile(&task.account_id, Duration::from_secs(35 * 60)).await {
            Ok(guard) => guard,
            Err(e) => {
                self.fail_task(&task_id, Some(0), &format!("等待账号锁失败：{e}"));
                return;
            }
        };
        let settings = match self.get_settings() {
            Ok(s) => s,
            Err(e) => {
                self.fail_task(&task_id, Some(0), &format!("读取设置失败：{e}"));
                return;
            }
        };
        let (_account, cookie_path) = match self.prepare_cookie_file(&task.account_id) {
            Ok((a, Some(p))) => (a, p),
            Ok((_, None)) => {
                self.fail_task(&task_id, Some(0), "账号未登录或 Cookie 缺失，请重新扫码登录");
                return;
            }
            Err(e) => {
                self.fail_task(&task_id, Some(0), &format!("准备登录态失败：{e}"));
                return;
            }
        };
        let _ = cookie_path;
        let scheduled = {
            let conn = self.db.lock().unwrap();
            match db::mark_task_running_if_queued(&conn, &task_id) {
                Ok(v) => v,
                Err(e) => {
                    self.fail_task(&task_id, Some(0), &format!("更新任务状态失败：{e}"));
                    return;
                }
            }
        };
        if !scheduled {
            // 任务在排队期间已被取消（或状态已变化），不再启动 worker
            self.cleanup_cookie_file(&task.account_id);
            return;
        }
        if task.platform == "douyin" {
            let _ = std::fs::remove_file(self.data_dir.join("verify_code.txt"));
        }

        let payload = task.payload.clone().unwrap_or(Value::Null);
        let log_path = self.data_dir.join("logs").join(format!("task_{task_id}.log"));
        let log_str = log_path.to_string_lossy().to_string();
        let log_file = prepare_task_log_file(&log_path, &task);
        let mut cmd = self.worker.tokio_command("publish", &self.data_dir, settings.fake_mode);
        if let Some(file) = log_file {
            cmd.stderr(Stdio::from(file));
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                append_task_log(&log_path, &format!("[spawn-error] {e}"));
                self.reseal_cookie(&task.account_id);
                self.cleanup_cookie_file(&task.account_id);
                let fail_result = json!({ "logFile": log_str }).to_string();
                self.fail_task_with_result(&task_id, Some(5), &format!("无法启动 worker：{e}"), Some(&fail_result));
                return;
            }
        };
        let worker_pid = child.id();
        let _pid_guard = worker_pid.and_then(|pid| {
            write_pid_file(
                &self.data_dir.join("workers").join(format!("task_{task_id}.pid")),
                pid,
            )
        });
        if let Some(pid) = worker_pid {
            self.running_pids.lock().unwrap().insert(task_id.clone(), pid);
        }
        // 取消可能在准备 Cookie / 启动进程的间隙发生：再次确认状态，若已取消立即结束进程组
        let cancelled_after_spawn = {
            let conn = self.db.lock().unwrap();
            db::get_task_status(&conn, &task_id).ok().flatten().as_deref() == Some("cancelled")
        };
        if cancelled_after_spawn {
            append_task_log(&log_path, "[cancelled] task cancelled before worker started");
            self.running_pids.lock().unwrap().remove(&task_id);
            if let Some(pid) = worker_pid {
                let _ = tokio::task::spawn_blocking(move || terminate_process_group(pid)).await;
            } else {
                let _ = child.kill().await;
            }
            let _ = child.wait().await;
            self.reseal_cookie(&task.account_id);
            self.cleanup_cookie_file(&task.account_id);
            return;
        }
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
            let _ = stdin.flush().await;
        }
        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                append_task_log(&log_path, "[error] worker stdout unavailable");
                self.running_pids.lock().unwrap().remove(&task_id);
                self.reseal_cookie(&task.account_id);
                self.cleanup_cookie_file(&task.account_id);
                let fail_result = json!({ "logFile": log_str, "errorCode": "WORKER_START_FAILED" }).to_string();
                self.fail_task_with_result(&task_id, Some(5), "worker stdout 不可用", Some(&fail_result));
                return;
            }
        };
        let heartbeat_timeout_secs = std::env::var("VIDEO_PUBLISHER_HEARTBEAT_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(120)
            .clamp(10, 900);
        let total_timeout = Duration::from_secs(30 * 60);
        let started = Instant::now();
        let mut lines = BufReader::new(stdout).lines();
        let mut final_event: Option<(bool, String, Option<Value>, Option<String>)> = None;
        let mut stop_reason: Option<&'static str> = None;
        loop {
            if started.elapsed() >= total_timeout {
                stop_reason = Some("total_timeout");
                break;
            }
            let remaining = total_timeout.saturating_sub(started.elapsed());
            let wait = remaining.min(Duration::from_secs(heartbeat_timeout_secs));
            match tokio::time::timeout(wait, lines.next_line()).await {
                Err(_) => {
                    stop_reason = Some(if started.elapsed() >= total_timeout {
                        "total_timeout"
                    } else {
                        "heartbeat_timeout"
                    });
                    break;
                }
                Ok(Ok(None)) => break,
                Ok(Err(_)) => break,
                Ok(Ok(Some(line))) => {
                    let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                    match ev.get("event").and_then(|v| v.as_str()).unwrap_or("") {
                        "heartbeat" => {
                            let conn = self.db.lock().unwrap();
                            let _ = db::touch_task_heartbeat(&conn, &task_id);
                        }
                        "progress" => {
                            let p = ev
                                .get("progress")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0)
                                .round()
                                .clamp(0.0, 100.0) as i64;
                            let msg = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let conn = self.db.lock().unwrap();
                            let _ = db::update_task(&conn, &task_id, Some("running"), Some(p), Some(&msg), None);
                            let _ = db::touch_task_heartbeat(&conn, &task_id);
                        }
                        "status" => {
                            let msg = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let conn = self.db.lock().unwrap();
                            let _ = db::update_task(&conn, &task_id, None, None, Some(&msg), None);
                            let _ = db::touch_task_heartbeat(&conn, &task_id);
                        }
                        "sms_required" => {
                            let msg = ev
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("平台要求短信验证：请输入手机收到的验证码")
                                .to_string();
                            let input = ev.get("input").and_then(|v| v.as_str()).unwrap_or("sms_code").to_string();
                            let conn = self.db.lock().unwrap();
                            let _ = db::set_task_awaiting_input(&conn, &task_id, Some(&input));
                            let _ = db::update_task(&conn, &task_id, Some("running"), None, Some(&msg), None);
                            let _ = db::touch_task_heartbeat(&conn, &task_id);
                        }
                        "sms_submitted" => {
                            let msg = ev
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("已收到短信验证码，正在提交给平台验证…")
                                .to_string();
                            let conn = self.db.lock().unwrap();
                            let _ = db::set_task_awaiting_input(&conn, &task_id, None);
                            let _ = db::update_task(&conn, &task_id, None, None, Some(&msg), None);
                        }
                        "result" => {
                            let ok = ev.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                            let message = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let data = ev.get("data").cloned();
                            let code = ev.get("code").and_then(|v| v.as_str()).map(|s| s.to_string());
                            final_event = Some((ok, message, data, code));
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
        let exit_status = if stop_reason.is_some() {
            // 以进程组方式结束，回收 worker 启动的 Chromium 等子进程，避免残留后台进程
            if let Some(pid) = worker_pid {
                let _ = tokio::task::spawn_blocking(move || terminate_process_group(pid)).await;
            } else {
                let _ = child.kill().await;
            }
            let _ = child.wait().await;
            None
        } else {
            child.wait().await.ok()
        };
        self.running_pids.lock().unwrap().remove(&task_id);
        {
            let conn = self.db.lock().unwrap();
            let _ = db::set_task_awaiting_input(&conn, &task_id, None);
        }
        if task.platform == "douyin" {
            let _ = std::fs::remove_file(self.data_dir.join("verify_code.txt"));
        }
        self.reseal_cookie(&task.account_id);
        self.cleanup_cookie_file(&task.account_id);

        let cancelled = {
            let conn = self.db.lock().unwrap();
            db::get_task_status(&conn, &task_id).ok().flatten().as_deref() == Some("cancelled")
        };
        if let Some(reason) = stop_reason {
            let (msg, log_line) = if reason == "total_timeout" {
                ("worker 执行超时（30 分钟）".to_string(), "[timeout] worker exceeded 30 minutes; process group terminated".to_string())
            } else {
                (
                    format!("worker 超过 {heartbeat_timeout_secs} 秒无心跳，页面可能已卡死，任务已自动终止"),
                    format!("[heartbeat-timeout] no worker heartbeat for {heartbeat_timeout_secs}s; process group terminated"),
                )
            };
            append_task_log(&log_path, &log_line);
            if !cancelled {
                let fail_result = json!({
                    "logFile": log_str,
                    "errorCode": if reason == "total_timeout" { "TIMEOUT" } else { "HEARTBEAT_TIMEOUT" }
                })
                .to_string();
                self.fail_task_with_result(&task_id, None, &msg, Some(&fail_result));
                let code = if reason == "total_timeout" { "TIMEOUT" } else { "HEARTBEAT_TIMEOUT" };
                self.maybe_schedule_auto_retry(&task_id, code);
            }
            return;
        }
        if cancelled {
            append_task_log(&log_path, "[cancelled] task cancelled");
        }
        match final_event {
            Some((true, message, data, _code)) => {
                let mut data = data.unwrap_or(Value::Null);
                if !data.is_object() {
                    data = json!({});
                }
                if let Some(obj) = data.as_object_mut() {
                    obj.insert("logFile".into(), json!(log_str));
                }
                normalize_initial_publish_status(&mut data);
                append_task_log(&log_path, &format!("[result] ok=true message={message}"));
                let publish_state = data
                    .get("publishStatus")
                    .and_then(|s| s.get("state"))
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let checked_at = data
                    .get("publishStatus")
                    .and_then(|s| s.get("checkedAt"))
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let checks = data
                    .get("publishStatus")
                    .and_then(|s| s.get("checks"))
                    .and_then(Value::as_u64)
                    .unwrap_or(1) as i64;
                let next_check = publish_state
                    .as_deref()
                    .and_then(|st| next_status_check_iso(st, checks, 0));
                let result_json = data.to_string();
                let conn = self.db.lock().unwrap();
                let _ = db::update_task(
                    &conn,
                    &task_id,
                    Some("success"),
                    Some(100),
                    Some(if message.is_empty() { "发布完成" } else { &message }),
                    Some(&result_json),
                );
                if let Some(state) = publish_state.as_deref() {
                    let _ = db::update_task_publish_summary(
                        &conn,
                        &task_id,
                        Some(state),
                        checked_at.as_deref(),
                        checks,
                        next_check.as_deref(),
                        0,
                    );
                }
            }
            Some((false, message, data, code)) => {
                let error_code = code
                    .unwrap_or_else(|| classify_worker_error(&message).to_string());
                append_task_log(
                    &log_path,
                    &format!("[result] ok=false code={error_code} message={message}"),
                );
                if !cancelled {
                    if error_code == "LOGIN_REQUIRED" {
                        self.mark_account_invalid(&task.account_id);
                    }
                    let mut data = data.unwrap_or(Value::Null);
                    if !data.is_object() {
                        data = json!({});
                    }
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("logFile".into(), json!(log_str));
                        obj.insert("errorCode".into(), json!(error_code));
                    }
                    let result_json = data.to_string();
                    let msg = if message.is_empty() { "发布失败".to_string() } else { message };
                    let conn = self.db.lock().unwrap();
                    let _ = db::update_task(&conn, &task_id, Some("failed"), None, Some(&msg), Some(&result_json));
                    drop(conn);
                    self.maybe_schedule_auto_retry(&task_id, &error_code);
                }
            }
            None => {
                let end_msg = match exit_status {
                    Some(s) if !s.success() => format!("worker 异常退出（{s}）"),
                    _ => "worker 未返回结果".to_string(),
                };
                append_task_log(&log_path, &format!("[error] {end_msg}"));
                if !cancelled {
                    let fail_result = json!({ "logFile": log_str, "errorCode": "WORKER_EXITED" }).to_string();
                    self.fail_task_with_result(&task_id, None, &end_msg, Some(&fail_result));
                    self.maybe_schedule_auto_retry(&task_id, "WORKER_EXITED");
                }
            }
        }
    }

    /// 对临时性错误安排自动重试：更新任务为 queued、递增 retry_count 并延迟重新执行。
    fn maybe_schedule_auto_retry(self: &Arc<Self>, task_id: &str, error_code: &str) {
        if !is_retryable_error(error_code) {
            return;
        }
        let max_retries = auto_retry_max();
        if max_retries <= 0 {
            return;
        }
        let scheduled = {
            let conn = self.db.lock().unwrap();
            let Some(task) = db::get_task(&conn, task_id).ok().flatten() else {
                return;
            };
            if task.status != "failed" || task.retry_count >= max_retries {
                return;
            }
            let attempt = task.retry_count + 1;
            let delay = auto_retry_delay_secs(attempt);
            let msg = format!(
                "临时错误（{error_code}），{} 秒后自动重试（第 {}/{} 次）",
                delay, attempt, max_retries
            );
            db::schedule_auto_retry(&conn, task_id, &msg, max_retries).unwrap_or(false)
        };
        if !scheduled {
            return;
        }
        let core = Arc::clone(self);
        let id = task_id.to_string();
        let attempt_count = {
            let conn = self.db.lock().unwrap();
            db::get_task(&conn, &id)
                .ok()
                .flatten()
                .map(|t| t.retry_count)
                .unwrap_or(1)
        };
        let delay = auto_retry_delay_secs(attempt_count);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(Duration::from_secs(delay)).await;
                let still_queued = {
                    let conn = core.db.lock().unwrap();
                    db::get_task_status(&conn, &id).ok().flatten().as_deref() == Some("queued")
                };
                if still_queued {
                    core.run_task(id).await;
                }
            });
        }
    }

    /// 读取任务日志尾部（最多 64KB / 指定行数），供任务详情抽屉展示。
    pub fn task_log_tail(&self, task_id: &str, max_lines: Option<usize>) -> AppResult<String> {
        if task_id.is_empty()
            || !task_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(AppError::Msg("任务 ID 格式无效".into()));
        }
        let path = self.data_dir.join("logs").join(format!("task_{task_id}.log"));
        if !path.is_file() {
            return Ok("（暂无发布日志：任务尚未开始或日志尚未生成）".into());
        }
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(&path)?;
        let len = file.metadata()?.len();
        let max_bytes: u64 = 64 * 1024;
        let start = len.saturating_sub(max_bytes);
        file.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.lines().collect();
        let keep = max_lines.unwrap_or(200).clamp(10, 2000);
        let tail: Vec<&str> = if lines.len() > keep {
            lines[lines.len() - keep..].to_vec()
        } else {
            lines
        };
        let mut out = String::new();
        if start > 0 {
            out.push_str("…（仅显示日志尾部）\n");
        }
        out.push_str(&tail.join("\n"));
        Ok(strip_ansi_sequences(&out))
    }

    fn fail_task(&self, task_id: &str, progress: Option<i64>, message: &str) {
        self.fail_task_with_result(task_id, progress, message, None);
    }

    fn fail_task_with_result(
        &self,
        task_id: &str,
        progress: Option<i64>,
        message: &str,
        result_json: Option<&str>,
    ) {
        let conn = self.db.lock().unwrap();
        let _ = db::set_task_awaiting_input(&conn, task_id, None);
        let _ = db::update_task(&conn, task_id, Some("failed"), progress, Some(message), result_json);
    }

    pub fn task_list(&self, limit: Option<i64>) -> AppResult<Vec<Task>> {
        let conn = self.db.lock().unwrap();
        db::list_tasks(&conn, limit.unwrap_or(50))
    }

    pub fn history_list(&self, limit: Option<i64>) -> AppResult<Vec<Task>> {
        let conn = self.db.lock().unwrap();
        db::list_history(&conn, limit.unwrap_or(100))
    }

    pub fn task_get(&self, id: &str) -> AppResult<Task> {
        let conn = self.db.lock().unwrap();
        db::get_task(&conn, id)?.ok_or_else(|| AppError::Msg(format!("任务不存在：{id}")))
    }

    pub fn task_cancel(&self, id: &str) -> AppResult<Task> {
        let task = self.task_get(id)?;
        if matches!(task.status.as_str(), "success" | "failed" | "cancelled") {
            return Ok(task);
        }
        {
            let conn = self.db.lock().unwrap();
            let _ = db::set_task_awaiting_input(&conn, id, None);
            db::update_task(&conn, id, Some("cancelled"), None, Some("已手动取消"), None)?;
        }
        if let Some(pid) = self.running_pids.lock().unwrap().get(id).copied() {
            terminate_process_group(pid);
        }
        self.task_get(id)
    }

    /// 桌面端收到短信验证码后提交给正在等待的任务（worker 轮询数据目录下的 verify_code.txt）。
    pub fn task_submit_sms_code(&self, id: &str, code: &str) -> AppResult<Task> {
        let task = self.task_get(id)?;
        if task.status != "running" {
            return Err(AppError::Msg("任务未在运行中，无法提交验证码".into()));
        }
        if task.awaiting_input.as_deref() != Some("sms_code") {
            return Err(AppError::Msg("当前任务没有在等待短信验证码".into()));
        }
        let code = code.trim();
        if code.len() < 4 || code.len() > 8 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(AppError::Msg("请输入短信中的数字验证码（4–8 位）".into()));
        }
        let path = self.data_dir.join("verify_code.txt");
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            file.write_all(code.as_bytes())?;
            file.flush()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&path, code)?;
        }
        {
            let conn = self.db.lock().unwrap();
            db::set_task_awaiting_input(&conn, id, None)?;
            db::update_task(
                &conn,
                id,
                None,
                None,
                Some("验证码已提交，正在等待平台验证…"),
                None,
            )?;
        }
        self.task_get(id)
    }

    /// 对已完成任务回查平台作品状态（审核中 / 已发布 / 未通过等），并更新任务结果与消息。
    pub async fn task_refresh_status(self: &Arc<Self>, id: &str) -> AppResult<Task> {
        let task = self.task_get(id)?;
        if task.status != "success" {
            return Err(AppError::Msg("只有已提交成功的任务可以刷新平台状态".into()));
        }
        if !is_valid_platform(&task.platform) {
            return Err(AppError::Msg(format!("不支持的平台：{}", task.platform)));
        }
        if task.platform == "weibo" {
            return Err(AppError::Msg("微博暂不支持自动回查审核状态，请到微博后台查看".into()));
        }
        let settings = self.get_settings()?;
        if settings.fake_mode {
            return Err(AppError::Msg("演练模式不支持刷新平台状态".into()));
        }
        // 标题为选填：无标题作品用描述（或话题）辅助定位，并带上提交时间供按发布时间匹配最新作品
        let caption = status_lookup_caption(task.payload.as_ref());
        let published_at = task
            .result
            .as_ref()
            .and_then(|r| r.get("submittedAt"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| task.updated_at.clone());
        let base_checks = task
            .status_checks
            .max(
                task.result
                    .as_ref()
                    .and_then(|r| r.get("publishStatus"))
                    .and_then(|s| s.get("checks"))
                    .and_then(Value::as_u64)
                    .unwrap_or(1) as i64,
            )
            .max(1);
        let base_fails = task.status_fail_count.max(0);
        let _profile_guard = self
            .lock_profile(&task.account_id, Duration::from_secs(180))
            .await?;
        let (account, cookie_path) = match self.prepare_cookie_file(&task.account_id) {
            Ok(v) => v,
            Err(e) => {
                self.schedule_status_failure(id, base_checks, base_fails);
                return Err(e);
            }
        };
        if cookie_path.is_none() {
            self.schedule_status_failure(id, base_checks, base_fails);
            return Err(AppError::Msg("账号未登录，无法刷新平台状态".into()));
        }
        let payload = json!({
            "platform": account.platform,
            "accountId": account.id,
            "accountName": account.account_name,
            "headless": settings.headless,
            "title": task.title,
            "caption": caption,
            "publishedAt": published_at,
        });
        let outcome = self
            .run_worker_json("status", &payload, &settings, Duration::from_secs(150))
            .await;
        self.reseal_cookie(&task.account_id);
        self.cleanup_cookie_file(&task.account_id);
        let (ok, message, data) = match outcome {
            Ok(v) => v,
            Err(e) => {
                self.schedule_status_failure(id, base_checks, base_fails);
                return Err(e);
            }
        };
        if !ok {
            let login_required = data
                .as_ref()
                .and_then(|d| d.get("loginRequired"))
                .and_then(Value::as_bool)
                == Some(true)
                || message.contains("登录态已失效")
                || message.contains("重新扫码");
            self.schedule_status_failure(id, base_checks, base_fails);
            if login_required {
                self.mark_account_invalid(&task.account_id);
                let conn = self.db.lock().unwrap();
                let _ = db::update_task(
                    &conn,
                    id,
                    None,
                    None,
                    Some("账号登录态已失效，请重新扫码登录后回查平台状态"),
                    None,
                );
                return Err(AppError::Msg("账号登录态已失效，请重新扫码登录".into()));
            }
            return Err(AppError::Msg(if message.trim().is_empty() {
                "刷新平台状态失败".into()
            } else {
                message
            }));
        }
        let Some(status) = data.as_ref().and_then(|d| d.get("publishStatus")).cloned() else {
            self.schedule_status_failure(id, base_checks, base_fails);
            return Err(AppError::Msg("worker 未返回平台状态".into()));
        };
        let state = status
            .get("state")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        if state == "unknown" {
            self.schedule_status_failure(id, base_checks, base_fails);
            return Err(AppError::Msg("未识别到该作品的平台状态，请稍后重试或到平台后台查看".into()));
        }
        let mut result = task
            .result
            .clone()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        let merged = merge_refreshed_publish_status(&mut result, status);
        let label = merged
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(state.as_str())
            .to_string();
        let merged_checks = merged
            .get("checks")
            .and_then(Value::as_u64)
            .map(|v| v as i64)
            .unwrap_or(base_checks + 1)
            .max(base_checks + 1);
        let checked_at = merged
            .get("checkedAt")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let next_check = next_status_check_iso(&state, merged_checks, 0);
        let pname = platform_name(&task.platform).unwrap_or(&task.platform);
        let msg = format!("{pname}：平台状态「{label}」");
        let result_json = result.to_string();
        {
            let conn = self.db.lock().unwrap();
            db::update_task(&conn, id, None, None, Some(&msg), Some(&result_json))?;
            db::update_task_publish_summary(
                &conn,
                id,
                Some(&state),
                checked_at.as_deref(),
                merged_checks,
                next_check.as_deref(),
                0,
            )?;
        }
        self.task_get(id)
    }

    fn schedule_status_failure(&self, id: &str, checks: i64, fail_count: i64) {
        let new_fails = fail_count.saturating_add(1);
        let delay = fail_backoff_secs(new_fails);
        let next = iso_after_seconds(delay);
        let conn = self.db.lock().unwrap();
        let _ = db::update_task_publish_summary(&conn, id, None, None, checks, Some(&next), new_fails);
    }

    /// 后端自动回查一次：挑选一个到期且可回查的任务执行（跨重启持久化调度、租约式串行）。
    pub async fn auto_refresh_status_once(self: &Arc<Self>) -> AppResult<Option<Task>> {
        let settings = self.get_settings()?;
        if settings.fake_mode {
            return Ok(None);
        }
        let now = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let candidate = {
            let conn = self.db.lock().unwrap();
            db::find_due_status_task(&conn, &now)?
        };
        let Some(task) = candidate else {
            return Ok(None);
        };
        match self.task_refresh_status(&task.id).await {
            Ok(updated) => Ok(Some(updated)),
            Err(e) => Err(e),
        }
    }

    pub fn task_retry(self: &Arc<Self>, id: &str) -> AppResult<Task> {
        let task = self.task_get(id)?;
        if !matches!(task.status.as_str(), "failed" | "cancelled") {
            return Err(AppError::Msg("只有失败或已取消的任务可以重试".into()));
        }
        {
            let conn = self.db.lock().unwrap();
            db::reset_task_for_retry(&conn, id)?;
        }
        if let Err(e) = self.spawn_task(id.to_string()) {
            self.fail_task(id, Some(0), &format!("无法启动任务调度：{e}"));
            return Err(e);
        }
        self.task_get(id)
    }

    // ------------------------------------------------------------------
    // Worker diagnostics
    // ------------------------------------------------------------------
    pub async fn worker_ping(&self) -> AppResult<Value> {
        let settings = self.get_settings()?;
        let (ok, message, data) = self
            .run_worker_json("ping", &json!({}), &settings, Duration::from_secs(30))
            .await?;
        if ok {
            Ok(data.unwrap_or_else(|| json!({})))
        } else {
            Err(AppError::Msg(format!("worker 自检失败：{message}")))
        }
    }

    async fn run_worker_json(
        &self,
        method: &str,
        payload: &Value,
        settings: &Settings,
        timeout: Duration,
    ) -> AppResult<(bool, String, Option<Value>)> {
        let mut cmd = self.worker.tokio_command(method, &self.data_dir, settings.fake_mode);
        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::Msg(format!("无法启动 worker：{e}（{}）", self.worker.python.display())))?;
        let worker_pid = child.id();
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(format!("{payload}\n").as_bytes()).await?;
            let _ = stdin.flush().await;
        }
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::Msg("worker stdout 不可用".into()))?;
        let mut lines = BufReader::new(stdout).lines();
        let mut final_event: Option<(bool, String, Option<Value>)> = None;
        let read_fut = async {
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                if ev.get("event").and_then(|v| v.as_str()) == Some("result") {
                    let ok = ev.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    let message = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let data = ev.get("data").cloned();
                    final_event = Some((ok, message, data));
                    break;
                }
            }
        };
        match tokio::time::timeout(timeout, read_fut).await {
            Ok(()) => {
                let _ = child.wait().await;
                final_event.ok_or_else(|| AppError::Msg("worker 未返回结果".into()))
            }
            Err(_) => {
                // 超时以进程组方式结束，确保 worker 启动的浏览器子进程一并被回收
                if let Some(pid) = worker_pid {
                    let _ = tokio::task::spawn_blocking(move || terminate_process_group(pid)).await;
                } else {
                    let _ = child.kill().await;
                }
                let _ = child.wait().await;
                Err(AppError::Msg("worker 执行超时".into()))
            }
        }
    }

    pub fn app_info(&self) -> Value {
        let upstream_commit = self
            .worker
            .upstream_dir
            .parent()
            .map(|p| p.join("UPSTREAM_COMMIT"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .or_else(|| {
                self.worker
                    .project_root
                    .as_ref()
                    .map(|r| r.join("worker/upstream/UPSTREAM_COMMIT"))
                    .and_then(|p| std::fs::read_to_string(p).ok())
            })
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "dataDir": self.data_dir.to_string_lossy(),
            "worker": {
                "python": self.worker.python.to_string_lossy(),
                "script": self.worker.script.to_string_lossy(),
                "upstreamDir": self.worker.upstream_dir.to_string_lossy(),
                "browsersPath": self.worker.browsers_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                "sitePackages": self.worker.site_packages.as_ref().map(|p| p.to_string_lossy().to_string()),
                "bundled": self.worker.bundled,
                "upstreamCommit": upstream_commit,
            },
            "mcp": {
                "command": std::env::current_exe().ok().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
                "args": ["--mcp"],
                "env": { "VIDEO_PUBLISHER_DATA_DIR": self.data_dir.to_string_lossy() }
            }
        })
    }

    pub fn worker_config(&self) -> WorkerConfig {
        self.worker.clone()
    }

    // ------------------------------------------------------------------
    // Drafts
    // ------------------------------------------------------------------
    pub fn list_drafts(&self) -> AppResult<Vec<Draft>> {
        let conn = self.db.lock().unwrap();
        db::list_drafts(&conn)
    }

    pub fn save_draft(&self, input: DraftInput) -> AppResult<Draft> {
        let conn = self.db.lock().unwrap();
        db::save_draft(&conn, &input)
    }

    pub fn delete_draft(&self, id: &str) -> AppResult<()> {
        let conn = self.db.lock().unwrap();
        db::delete_draft(&conn, id)
    }
}

pub(crate) fn sanitize_account_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .collect()
}

pub(crate) fn relative_cookie_name(platform: &str, account_name: &str) -> String {
    format!("{platform}_{}.json", sanitize_account_name(account_name))
}

/// 无标题作品回查状态时的辅助定位文本：优先用描述，其次用话题标签（#a #b）。
fn status_lookup_caption(payload: Option<&Value>) -> String {
    let Some(p) = payload else {
        return String::new();
    };
    let desc = p.get("desc").and_then(Value::as_str).unwrap_or("").trim();
    if !desc.is_empty() {
        return desc.to_string();
    }
    p.get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|t| t.trim().trim_start_matches('#').trim())
                .filter(|t| !t.is_empty())
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// 平台状态历史条目所需的精简字段。
fn status_history_entry(status: &Value) -> Value {
    json!({
        "state": status.get("state").cloned().unwrap_or_else(|| json!("unknown")),
        "label": status.get("label").cloned().unwrap_or_else(|| json!("")),
        "source": status.get("source").cloned().unwrap_or_else(|| json!("unknown")),
        "checkedAt": status.get("checkedAt").cloned().unwrap_or(Value::Null),
    })
}

/// 发布成功落库前为 publishStatus 补充 checks=1 与首条历史（保持旧任务兼容）。
fn normalize_initial_publish_status(data: &mut Value) {
    let Some(status) = data.get_mut("publishStatus").and_then(Value::as_object_mut) else {
        return;
    };
    let snapshot = Value::Object(status.clone());
    let entry = status_history_entry(&snapshot);
    status.entry("checks".to_string()).or_insert_with(|| json!(1));
    if !status.contains_key("history") {
        status.insert("history".to_string(), json!([entry]));
    } else if let Some(history) = status.get_mut("history").and_then(Value::as_array_mut) {
        if history.is_empty() {
            history.push(entry);
        }
    }
}

/// 合并一次平台状态回查：更新 checkedAt/label/checks，并在状态变化时追加历史（最多保留 20 条）。
fn merge_refreshed_publish_status(result: &mut Value, new_status: Value) -> Value {
    let old_status = result.get("publishStatus").cloned();
    let mut history = old_status
        .as_ref()
        .and_then(|s| s.get("history"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let old_checks = old_status
        .as_ref()
        .and_then(|s| s.get("checks"))
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            if old_status.as_ref().and_then(|s| s.get("state")).is_some() {
                1
            } else {
                0
            }
        });
    if history.is_empty() {
        if let Some(old) = old_status.as_ref().filter(|s| s.get("state").is_some()) {
            history.push(status_history_entry(old));
        }
    }
    let new_state = new_status
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let last_state = history
        .last()
        .and_then(|e| e.get("state"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    if last_state.as_deref() != Some(new_state.as_str()) {
        history.push(status_history_entry(&new_status));
    }
    if history.len() > 20 {
        let start = history.len() - 20;
        history = history.split_off(start);
    }
    let mut merged = new_status.as_object().cloned().unwrap_or_default();
    merged.insert("history".to_string(), Value::Array(history));
    merged.insert("checks".to_string(), json!(old_checks.saturating_add(1)));
    let merged = Value::Object(merged);
    if let Some(obj) = result.as_object_mut() {
        obj.insert("publishStatus".into(), merged.clone());
    }
    merged
}

struct ProfileFileLock {
    _file: std::fs::File,
}

impl Drop for ProfileFileLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

struct ProfileGuard {
    _local: tokio::sync::OwnedMutexGuard<()>,
    _file: ProfileFileLock,
}

fn try_acquire_file_lock(path: &Path) -> Option<ProfileFileLock> {
    use std::fs::OpenOptions;
    let dir = path.parent()?;
    let _ = std::fs::create_dir_all(dir);
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(windows)]
    {
        // Windows 没有 flock：以独占共享模式打开锁文件（share_mode(0)），其他进程/句柄
        // 再次打开会收到 sharing violation；文件句柄关闭时自动释放。
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0);
    }
    let file = opts.open(path).ok()?;
    #[cfg(unix)]
    {
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return None;
        }
    }
    Some(ProfileFileLock { _file: file })
}

struct PidFileGuard {
    path: PathBuf,
}

impl Drop for PidFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn write_pid_file(path: &Path, pid: u32) -> Option<PidFileGuard> {
    use std::fs::OpenOptions;
    let dir = path.parent()?;
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).ok()?;
    use std::io::Write;
    let _ = write!(file, "{pid}");
    let _ = file.flush();
    Some(PidFileGuard { path: path.to_path_buf() })
}

#[cfg(unix)]
fn process_command_contains(pid: u32, needle: &str) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(needle))
        .unwrap_or(false)
}

#[cfg(windows)]
fn process_command_contains(pid: u32, needle: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let script = format!(
        "$p = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}' -ErrorAction SilentlyContinue; if ($p) {{ $p.CommandLine }}"
    );
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    cmd.creation_flags(0x0800_0000);
    cmd.output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(needle))
        .unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
fn process_command_contains(_pid: u32, _needle: &str) -> bool {
    false
}

/// 启动时清理崩溃遗留的发布 worker 进程组：只处理任务已非 running 的 pid 文件（或超过 45 分钟）。
fn cleanup_orphan_workers(conn: &Connection, data_dir: &Path) {
    let dir = data_dir.join("workers");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("task_") || !name.ends_with(".pid") {
            continue;
        }
        let task_id = &name["task_".len()..name.len() - ".pid".len()];
        let pid = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if pid == 0 {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let status = db::get_task_status(conn, task_id).ok().flatten();
        let age_old = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| d > Duration::from_secs(45 * 60))
            .unwrap_or(false);
        if status.as_deref() != Some("running") || age_old {
            if process_command_contains(pid, "worker.py") {
                terminate_process_group(pid);
                eprintln!("[core] terminated orphan worker process group pid={pid} task={task_id}");
            }
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn prune_old_files(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((meta.modified().unwrap_or(std::time::UNIX_EPOCH), path))
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

fn iso_after_seconds(secs: i64) -> String {
    (chrono::Local::now() + chrono::Duration::seconds(secs))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn next_status_check_iso(state: &str, checks: i64, fail_count: i64) -> Option<String> {
    if matches!(state, "published" | "failed" | "draft") || checks > 14 {
        return None;
    }
    let delay = if fail_count > 0 {
        fail_backoff_secs(fail_count)
    } else if checks <= 2 {
        60
    } else if checks <= 4 {
        180
    } else if checks <= 8 {
        300
    } else {
        600
    };
    Some(iso_after_seconds(delay))
}

fn is_retryable_error(code: &str) -> bool {
    matches!(
        code,
        "NETWORK" | "TIMEOUT" | "HEARTBEAT_TIMEOUT" | "WORKER_EXITED" | "WORKER_START_FAILED"
    )
}

fn auto_retry_max() -> i64 {
    std::env::var("VIDEO_PUBLISHER_AUTO_RETRY_MAX")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(2)
        .clamp(0, 3)
}

fn auto_retry_delay_secs(attempt: i64) -> u64 {
    let base = std::env::var("VIDEO_PUBLISHER_AUTO_RETRY_DELAY_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(5);
    let shift = (attempt.max(1) - 1).min(3) as u32;
    base.saturating_mul(1u64 << shift).clamp(1, 600)
}

fn fail_backoff_secs(fail_count: i64) -> i64 {
    let shift = (fail_count.max(1) - 1).min(4) as u32;
    (120i64.saturating_mul(1i64 << shift)).min(1800)
}

fn classify_worker_error(message: &str) -> &'static str {
    let m = message.to_lowercase();
    if (m.contains("登录") && (m.contains("失效") || m.contains("重新扫码") || m.contains("未登录") || m.contains("过期")))
        || (m.contains("cookie") && (m.contains("不存在") || m.contains("缺失")))
        || m.contains("loginrequired")
    {
        return "LOGIN_REQUIRED";
    }
    if m.contains("超时") || m.contains("timeout") {
        return "TIMEOUT";
    }
    if m.contains("验证码") || m.contains("短信") {
        return "SMS_REQUIRED";
    }
    if m.contains("风控") || m.contains("滑块") || m.contains("captcha") || m.contains("risk") {
        return "RISK_CONTROL";
    }
    if m.contains("文件不存在") || m.contains("无法读取") || m.contains("封面") || m.contains("视频文件") {
        return "FILE_ERROR";
    }
    if m.contains("net::err") || m.contains("econn") || m.contains("network") || m.contains("网络") || m.contains("连接") {
        return "NETWORK";
    }
    if m.contains("未找到") || m.contains("找不到") || m.contains("选择器") || m.contains("页面结构") || m.contains("页面改版") {
        return "PLATFORM_UI";
    }
    if m.contains("审核未通过") || m.contains("平台拒绝") || m.contains("违规") {
        return "PLATFORM_REJECTED";
    }
    "WORKER_ERROR"
}

fn ensure_private_dir(dir: &Path) -> AppResult<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn set_private_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

fn unique_backup_path(dir: &Path, prefix: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    dir.join(format!("{prefix}_{stamp}_{suffix}.db"))
}

fn vacuum_into(conn: &Connection, path: &Path) -> AppResult<()> {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let escaped = path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}'"))?;
    Ok(())
}

fn prune_backup_files(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let meta = e.metadata().ok()?;
            if meta.is_file() && p.extension().and_then(|s| s.to_str()) == Some("db") {
                Some((meta.modified().unwrap_or(std::time::UNIX_EPOCH), p))
            } else {
                None
            }
        })
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(old);
    }
}

/// 开始执行发布任务前创建/追加私有日志文件（0600），便于无终端 GUI 启动时排查失败原因。
fn prepare_task_log_file(path: &Path, task: &Task) -> Option<std::fs::File> {
    use std::fs::OpenOptions;
    let dir = path.parent()?;
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = writeln!(
        file,
        "===== [{}] task={} platform={} account={} title={:?} =====",
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        task.id,
        task.platform,
        task.account_name,
        task.title
    );
    let _ = file.flush();
    Some(file)
}

fn append_task_log(path: &Path, line: &str) {
    use std::fs::OpenOptions;
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "[{}] {}",
            chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            line
        );
        let _ = file.flush();
    }
}

/// 24 小时重复内容保护指纹：平台 + 账号 + 标题 + 简介 + 标签 + 视频（路径/大小/修改时间）。
fn content_fingerprint(item: &PublishItem, platform: &str, account_id: &str, video: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    platform.hash(&mut hasher);
    account_id.hash(&mut hasher);
    item.title.trim().hash(&mut hasher);
    item.desc.trim().hash(&mut hasher);
    let mut tags: Vec<String> = item
        .tags
        .iter()
        .map(|t| t.trim().trim_start_matches('#').to_string())
        .filter(|t| !t.is_empty())
        .collect();
    tags.sort();
    tags.hash(&mut hasher);
    video.hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(video) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            if let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH) {
                elapsed.as_secs().hash(&mut hasher);
                elapsed.subsec_nanos().hash(&mut hasher);
            }
        }
    }
    format!("{:016x}", hasher.finish())
}

fn clean_opt(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 去除上游 loguru 写出的 ANSI 颜色/控制序列，任务详情日志抽屉里只展示纯文本。
fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            // CSI：ESC [ 参数/中间字节(0x20-0x3F)* 终止字节(0x40-0x7E)
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // OSC：ESC ] ... BEL 或 ESC \
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{07}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            Some(other) => {
                chars.next();
                let _ = other;
            }
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn wait_login(core: &Arc<Core>, id: &str) -> LoginTicket {
        for _ in 0..150 {
            let t = core.login_status(id).unwrap();
            if matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("login timeout: {:?}", core.login_status(id));
    }

    async fn wait_task(core: &Arc<Core>, id: &str) -> Task {
        for _ in 0..200 {
            let t = core.task_get(id).unwrap();
            if matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("task timeout: {:?}", core.task_get(id));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fake_login_publish_cancel_and_validation_flow() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-core-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings {
            fake_mode: true,
            headless: true,
            max_history: 50,
        })
        .unwrap();

        let ticket = core.login_start("douyin", Some("tester".into())).unwrap();
        let done = wait_login(&core, &ticket.login_id).await;
        assert_eq!(done.status, "success", "login failed: {done:?}");
        assert!(done
            .qr_data_url
            .as_deref()
            .unwrap_or("")
            .starts_with("data:image/png;base64,"));

        let accounts = core.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].platform, "douyin");
        assert!(accounts[0].has_cookie);
        assert_eq!(accounts[0].status, "valid");
        let cookie_file = accounts[0].cookie_file.clone().unwrap();
        // 登录完成后明文 Cookie 必须已加密入库并删除
        assert!(!dir.join("cookies").join(&cookie_file).exists());

        let checked = core.account_check(&accounts[0].id).await.unwrap();
        assert_eq!(checked.status, "valid");

        // 校验：标题超长
        let bad = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: accounts[0].id.clone(),
                title: "超长标题".repeat(10),
                ..Default::default()
            }],
        };
        assert!(core.publish_submit(bad).is_err());

        // 校验：标题选填（留空允许通过，不再强制“标题不能为空”）
        let optional_title = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: accounts[0].id.clone(),
                title: String::new(),
                ..Default::default()
            }],
        };
        assert!(core.publish_submit(optional_title).is_ok());

        // 校验：账号与平台不匹配
        let mismatch = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "weibo".into(),
                account_id: accounts[0].id.clone(),
                title: "标题".into(),
                ..Default::default()
            }],
        };
        assert!(core.publish_submit(mismatch).is_err());

        // 校验：微博不支持定时
        let schedule = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: accounts[0].id.clone(),
                title: "标题".into(),
                schedule: Some("不是时间".into()),
                ..Default::default()
            }],
        };
        assert!(core.publish_submit(schedule).is_err());

        // 校验：声明值必须属于平台允许的选项
        let bad_decl = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: accounts[0].id.clone(),
                title: "测试视频".into(),
                content_declaration: Some("乱填的声明".into()),
                ..Default::default()
            }],
        };
        let err = core.publish_submit(bad_decl).unwrap_err().to_string();
        assert!(err.contains("不支持的自主声明"), "unexpected error: {err}");

        // 正常提交（演练模式，后台任务队列由 worker 执行，携带作品类型声明）
        let req = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: true,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: accounts[0].id.clone(),
                title: "测试视频".into(),
                desc: "简介".into(),
                tags: vec!["生活".into(), "测试".into()],
                content_declaration: Some("内容由AI生成".into()),
                ..Default::default()
            }],
        };
        let res = core.publish_submit(req).unwrap();
        assert_eq!(res.task_ids.len(), 1);
        let task = wait_task(&core, &res.task_ids[0]).await;
        assert_eq!(task.status, "success", "task failed: {task:?}");
        assert_eq!(task.progress, 100);
        assert!(task.message.contains("演练"));
        // 发布日志落盘并写入结果 JSON（0600），便于无终端 GUI 排查
        let log_file = task
            .result
            .as_ref()
            .and_then(|r| r.get("logFile"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(!log_file.is_empty() && Path::new(log_file).is_file(), "missing task log: {log_file}");
        let log_text = std::fs::read_to_string(log_file).unwrap_or_default();
        assert!(log_text.contains("platform=douyin"), "unexpected log: {log_text}");
        assert_eq!(
            task.result
                .as_ref()
                .and_then(|r| r.get("declaration"))
                .and_then(|d| d.get("contentDeclaration"))
                .and_then(|v| v.as_str()),
            Some("内容由AI生成")
        );
        assert!(!dir.join("cookies").join(&cookie_file).exists());

        // 微博：封面必填 + 视频类型/内容声明透传到任务结果
        let wticket = core.login_start("weibo", Some("tester_wb".into())).unwrap();
        let wdone = wait_login(&core, &wticket.login_id).await;
        assert_eq!(wdone.status, "success", "weibo login failed: {wdone:?}");
        let accounts2 = core.list_accounts().unwrap();
        let wb = accounts2.iter().find(|a| a.platform == "weibo").unwrap().clone();

        let no_cover = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "weibo".into(),
                account_id: wb.id.clone(),
                title: "微博测试".into(),
                video_type: Some("转载".into()),
                content_declaration: Some("内容为转载".into()),
                ..Default::default()
            }],
        };
        let err = core.publish_submit(no_cover).unwrap_err().to_string();
        assert!(err.contains("必须上传封面图"), "unexpected error: {err}");

        let wb_req = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: true,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "weibo".into(),
                account_id: wb.id.clone(),
                title: "微博测试".into(),
                cover_portrait: Some("/tmp/fake-cover.png".into()),
                video_type: Some("转载".into()),
                content_declaration: Some("内容为转载".into()),
                extra_statement: Some("请理性适度消费".into()),
                ..Default::default()
            }],
        };
        let wres = core.publish_submit(wb_req).unwrap();
        let wtask = wait_task(&core, &wres.task_ids[0]).await;
        assert_eq!(wtask.status, "success", "weibo task failed: {wtask:?}");
        let wdecl = wtask
            .result
            .as_ref()
            .and_then(|r| r.get("declaration"))
            .cloned()
            .unwrap_or_default();
        assert_eq!(wdecl.get("videoType").and_then(|v| v.as_str()), Some("转载"));
        assert_eq!(wdecl.get("contentDeclaration").and_then(|v| v.as_str()), Some("内容为转载"));
        assert_eq!(wdecl.get("extraStatement").and_then(|v| v.as_str()), Some("请理性适度消费"));

        let history = core.history_list(Some(10)).unwrap();
        assert_eq!(history.len(), 2);
        let cancelled = core.task_cancel(&task.id).unwrap();
        assert_eq!(cancelled.status, "success");

        // 删除账号时同步清理持久化浏览器档案
        let profile_dir = dir.join("browser_profiles").join(format!("douyin_{}", accounts[0].id));
        std::fs::create_dir_all(&profile_dir).unwrap();
        std::fs::write(profile_dir.join("marker"), b"1").unwrap();

        core.delete_account(&accounts[0].id).unwrap();
        core.delete_account(&wb.id).unwrap();
        assert!(!profile_dir.exists());
        assert!(core.list_accounts().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 发布校验两阶段：多平台请求中后一项校验失败时，不应留下前面平台的半成品任务。
    #[test]
    fn publish_submit_is_atomic_on_validation_error() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-atomic-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings {
            fake_mode: true,
            headless: true,
            max_history: 50,
        })
        .unwrap();
        {
            let conn = core.db.lock().unwrap();
            db::upsert_account(&conn, "acc_dy", "douyin", "dy_demo", "dy_demo", "douyin_dy_demo.json", b"blob").unwrap();
            db::upsert_account(&conn, "acc_wb", "weibo", "wb_demo", "wb_demo", "weibo_wb_demo.json", b"blob").unwrap();
        }
        let req = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![
                PublishItem {
                    platform: "douyin".into(),
                    account_id: "acc_dy".into(),
                    title: "合法标题".into(),
                    ..Default::default()
                },
                PublishItem {
                    platform: "weibo".into(),
                    account_id: "acc_wb".into(),
                    title: "微博无封面应失败".into(),
                    ..Default::default()
                },
            ],
        };
        assert!(core.publish_submit(req).is_err());
        assert!(core.task_list(None).unwrap().is_empty(), "validation failure must not create partial tasks");

        // 同一平台重复提交被拒绝
        let dup_req = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![
                PublishItem {
                    platform: "douyin".into(),
                    account_id: "acc_dy".into(),
                    title: "标题一".into(),
                    ..Default::default()
                },
                PublishItem {
                    platform: "douyin".into(),
                    account_id: "acc_dy".into(),
                    title: "标题二".into(),
                    ..Default::default()
                },
            ],
        };
        let err = core.publish_submit(dup_req).unwrap_err().to_string();
        assert!(err.contains("同一平台"), "unexpected error: {err}");

        // 话题标签超过 9 个被拒绝
        let too_many_tags = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: "acc_dy".into(),
                title: "标签过多".into(),
                tags: (0..10).map(|i| format!("tag{i}")).collect(),
                ..Default::default()
            }],
        };
        let err = core.publish_submit(too_many_tags).unwrap_err().to_string();
        assert!(err.contains("最多 9 个"), "unexpected error: {err}");
        assert!(core.task_list(None).unwrap().is_empty());

        // 数据库层的原子状态切换：取消后的任务不可再被启动
        let task = {
            let conn = core.db.lock().unwrap();
            db::create_task(&conn, "douyin", "acc_dy", "dy_demo", "标题", "{}").unwrap()
        };
        {
            let conn = core.db.lock().unwrap();
            db::update_task(&conn, &task.id, Some("cancelled"), None, Some("已手动取消"), None).unwrap();
            assert!(!db::mark_task_running_if_queued(&conn, &task.id).unwrap());
            let after = db::get_task(&conn, &task.id).unwrap().unwrap();
            assert_eq!(after.status, "cancelled");
        }
        let task2 = {
            let conn = core.db.lock().unwrap();
            db::create_task(&conn, "douyin", "acc_dy", "dy_demo", "标题2", "{}").unwrap()
        };
        {
            let conn = core.db.lock().unwrap();
            assert!(db::mark_task_running_if_queued(&conn, &task2.id).unwrap());
            assert_eq!(db::get_task_status(&conn, &task2.id).unwrap().as_deref(), Some("running"));
            // 重复启动同一任务不会覆盖状态
            assert!(!db::mark_task_running_if_queued(&conn, &task2.id).unwrap());
        }
        // 成功任务不可重试（防止误触导致重复发布）
        let success_task = {
            let conn = core.db.lock().unwrap();
            let t = db::create_task(&conn, "douyin", "acc_dy", "dy_demo", "已完成", "{}").unwrap();
            db::update_task(&conn, &t.id, Some("success"), Some(100), Some("完成"), None).unwrap();
            t
        };
        let err = core.task_retry(&success_task.id).unwrap_err().to_string();
        assert!(err.contains("只有失败或已取消"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 短信验证码提交：写入数据目录 verify_code.txt 并清除等待状态；非法/多余输入被拒绝。
    #[test]
    fn task_submit_sms_code_writes_file_and_clears_waiting() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-sms-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        let task = {
            let conn = core.db.lock().unwrap();
            let t = db::create_task(&conn, "douyin", "acc_x", "tester", "标题", "{}").unwrap();
            db::update_task(&conn, &t.id, Some("running"), Some(60), Some("等待验证码"), None).unwrap();
            db::set_task_awaiting_input(&conn, &t.id, Some("sms_code")).unwrap();
            t
        };

        // 非法验证码被拒绝且保持等待状态
        let err = core.task_submit_sms_code(&task.id, "abc").unwrap_err().to_string();
        assert!(err.contains("数字验证码"), "unexpected error: {err}");
        assert_eq!(core.task_get(&task.id).unwrap().awaiting_input.as_deref(), Some("sms_code"));

        let updated = core.task_submit_sms_code(&task.id, " 123456 ").unwrap();
        assert!(updated.awaiting_input.is_none());
        assert!(updated.message.contains("验证码已提交"));
        assert_eq!(std::fs::read_to_string(dir.join("verify_code.txt")).unwrap(), "123456");

        // 已经在验证中（不再等待）时重复提交被拒绝
        let err = core.task_submit_sms_code(&task.id, "654321").unwrap_err().to_string();
        assert!(err.contains("没有在等待"), "unexpected error: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 数据库备份/恢复：VACUUM INTO 生成备份，恢复前自动 pre_restore 备份并重新加载数据；运行中任务拒绝恢复。
    #[test]
    fn database_backup_restore_and_validation() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-backup-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings {
            fake_mode: true,
            headless: false,
            max_history: 42,
        })
        .unwrap();
        {
            let conn = core.db.lock().unwrap();
            db::upsert_account(&conn, "acc_b", "douyin", "dy_b", "dy_b", "douyin_dy_b.json", b"blob").unwrap();
        }
        let backup = core.backup_database().unwrap();
        assert!(Path::new(&backup).is_file());
        assert_eq!(core.list_backups().unwrap().len(), 1);

        // 修改当前数据
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 10 }).unwrap();
        core.delete_account("acc_b").unwrap();
        assert!(core.list_accounts().unwrap().is_empty());

        // 运行中任务存在时拒绝恢复
        let running = {
            let conn = core.db.lock().unwrap();
            let t = db::create_task(&conn, "douyin", "acc_x", "dy", "运行", "{}").unwrap();
            db::update_task(&conn, &t.id, Some("running"), Some(10), Some("运行中"), None).unwrap();
            t
        };
        let err = core.restore_database(&backup).unwrap_err().to_string();
        assert!(err.contains("有任务正在排队或执行"), "unexpected error: {err}");
        core.task_cancel(&running.id).unwrap();

        // 非 backups 目录文件拒绝
        let outside = dir.join("outside.db");
        std::fs::write(&outside, b"not a db").unwrap();
        let err = core.restore_database(&outside.to_string_lossy()).unwrap_err().to_string();
        assert!(err.contains("只允许恢复 backups"), "unexpected error: {err}");

        // 正常恢复
        let restored = core.restore_database(&backup).unwrap();
        assert!(restored.ends_with(".db"));
        let settings = core.get_settings().unwrap();
        assert_eq!(settings.max_history, 42);
        assert!(!settings.headless);
        assert_eq!(core.list_accounts().unwrap().len(), 1);
        let backups = core.list_backups().unwrap();
        assert!(backups.iter().any(|b| b.name.starts_with("pre_restore_")), "backups: {backups:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 跨进程账号档案文件锁：同一文件锁被持有期间其他句柄无法再次获取，释放后可重新获取。
    #[test]
    fn profile_file_lock_is_exclusive_and_releases() {
        let dir = std::env::temp_dir().join(format!("vp-lock-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("acc_demo.lock");
        let guard = try_acquire_file_lock(&path).expect("first lock");
        assert!(try_acquire_file_lock(&path).is_none(), "second lock must be rejected while held");
        drop(guard);
        let guard2 = try_acquire_file_lock(&path).expect("lock after release");
        drop(guard2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 发布校验新增：请求幂等、定时未来时间、简介长度限制。
    #[test]
    fn publish_validation_idempotency_schedule_desc() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-validate2-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();
        {
            let conn = core.db.lock().unwrap();
            db::upsert_account(&conn, "acc_dy", "douyin", "dy", "dy", "douyin_dy.json", b"blob").unwrap();
            db::upsert_account(&conn, "acc_ks", "kuaishou", "ks", "ks", "kuaishou_ks.json", b"blob").unwrap();
        }
        let base = || PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: Some("req-idem-001".into()),
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: "acc_dy".into(),
                title: "幂等测试".into(),
                ..Default::default()
            }],
        };
        let first = core.publish_submit(base()).unwrap();
        let second = core.publish_submit(base()).unwrap();
        assert_eq!(first.task_ids, second.task_ids);
        assert_eq!(first.batch_id.as_deref(), Some("req-idem-001"));
        assert_eq!(second.batch_id, first.batch_id);
        assert_eq!(core.task_list(None).unwrap().len(), 1, "same request_id must not duplicate tasks");

        let past = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "douyin".into(),
                account_id: "acc_dy".into(),
                title: "过去时间".into(),
                schedule: Some("2020-01-01 10:00".into()),
                ..Default::default()
            }],
        };
        let err = core.publish_submit(past).unwrap_err().to_string();
        assert!(err.contains("晚于当前时间"), "unexpected error: {err}");

        let long_desc = PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: false,
            items: vec![PublishItem {
                platform: "kuaishou".into(),
                account_id: "acc_ks".into(),
                title: "太长简介".into(),
                desc: "字".repeat(501),
                ..Default::default()
            }],
        };
        let err = core.publish_submit(long_desc).unwrap_err().to_string();
        assert!(err.contains("简介最多 500"), "unexpected error: {err}");

        // 24 小时内相同平台/账号/视频/标题/简介重复提交被拒绝（可 allow_duplicate 强制）
        let mut same = base();
        same.request_id = Some("req-dup-content-2".into());
        let err = core.publish_submit(same).unwrap_err().to_string();
        assert!(err.contains("重复发布"), "unexpected error: {err}");
        let mut forced = base();
        forced.request_id = Some("req-dup-content-3".into());
        forced.allow_duplicate = true;
        assert!(core.publish_submit(forced).is_ok());
        let mut changed_title = base();
        changed_title.request_id = Some("req-dup-content-4".into());
        changed_title.items[0].title = "改了标题就不重复".into();
        assert!(core.publish_submit(changed_title).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 一次发布提交（多平台）= 一个发布任务：所有平台子任务共享同一 batch_id，不同提交分组不同。
    #[test]
    fn publish_groups_multi_platform_into_single_batch() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-group-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();
        {
            let conn = core.db.lock().unwrap();
            db::upsert_account(&conn, "acc_dy", "douyin", "dy", "dy", "douyin_dy.json", b"blob").unwrap();
            db::upsert_account(&conn, "acc_ks", "kuaishou", "ks", "ks", "kuaishou_ks.json", b"blob").unwrap();
        }
        let req = |title: &str| PublishRequest {
            video_path: "/tmp/fake.mp4".into(),
            auto_start: false,
            request_id: None,
            allow_duplicate: true,
            items: vec![
                PublishItem {
                    platform: "douyin".into(),
                    account_id: "acc_dy".into(),
                    title: title.into(),
                    ..Default::default()
                },
                PublishItem {
                    platform: "kuaishou".into(),
                    account_id: "acc_ks".into(),
                    title: title.into(),
                    ..Default::default()
                },
            ],
        };
        let first = core.publish_submit(req("分组测试一")).unwrap();
        let second = core.publish_submit(req("分组测试二")).unwrap();
        assert_eq!(first.task_ids.len(), 2);
        let batch = first.batch_id.clone().expect("多平台提交应自动分配 batch_id");
        assert!(batch.starts_with("pub_"), "自动 batch_id 格式：{batch}");
        let tasks: Vec<Task> = first.task_ids.iter().map(|id| core.task_get(id).unwrap()).collect();
        assert!(
            tasks.iter().all(|t| t.batch_id.as_deref() == Some(batch.as_str())),
            "同一次发布的平台子任务必须共享同一 batch_id：{tasks:?}"
        );
        assert!(second.batch_id.is_some());
        assert_ne!(second.batch_id, first.batch_id, "不同发布应分属不同发布任务");
        assert_eq!(core.task_list(None).unwrap().len(), 4);
        let by_batch = db::list_tasks_by_batch(&core.db.lock().unwrap(), &batch).unwrap();
        assert_eq!(by_batch.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 视频格式限制：仅允许 mp4 / mov（忽略大小写），其他格式在分析、自动封面与发布提交时均被拒绝。
    #[test]
    fn video_format_only_mp4_mov_is_accepted() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-video-format-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();

        for name in ["clip.mp4", "clip.MP4", "clip.mov", "clip.MOV", "/a/b/片段.Mov"] {
            assert!(Core::video_format_supported(name), "{name} should be accepted");
        }
        for name in ["clip.avi", "clip.mkv", "clip.webm", "clip.flv", "clip.wmv", "clip.m4v", "clip", "clip.mp4.txt"] {
            assert!(!Core::video_format_supported(name), "{name} should be rejected");
        }

        // 分析视频：存在但非 mp4 / mov 的文件直接拒绝（不会调用 Python worker）
        let avi = dir.join("clip.avi");
        std::fs::write(&avi, b"not-a-video").unwrap();
        let err = core.analyze_video(avi.to_str().unwrap()).unwrap_err().to_string();
        assert!(err.contains("仅支持 mp4 / mov"), "analyze_video error: {err}");

        let submit_with = |path: &str| {
            core.publish_submit(PublishRequest {
                video_path: path.into(),
                auto_start: false,
                request_id: None,
                allow_duplicate: true,
                items: vec![PublishItem {
                    platform: "douyin".into(),
                    account_id: "acc_x".into(),
                    title: "格式校验".into(),
                    ..Default::default()
                }],
            })
            .unwrap_err()
            .to_string()
        };
        // 发布提交：非 mp4 / mov 在平台校验前即被拦截
        let err = submit_with("/tmp/clip.mkv");
        assert!(err.contains("仅支持 mp4 / mov"), "publish_submit error: {err}");
        let err = submit_with("/tmp/clip.webm");
        assert!(err.contains("仅支持 mp4 / mov"), "publish_submit error: {err}");
        // 大写 .MOV 可以通过格式校验（随后因账号不存在被拒，错误信息不再提格式）
        let err = submit_with("/tmp/clip.MOV");
        assert!(!err.contains("仅支持 mp4 / mov"), "uppercase MOV should pass format check: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 任务日志尾部去除 ANSI 颜色序列（含真彩色 SGR），保留纯文本与换行。
    #[test]
    fn strip_ansi_sequences_removes_sgr_codes() {
        let raw = "\u{1b}[38;2;156;191;221mINFO\u{1b}[0m: \u{1b}[97m正在上传视频中…\u{1b}[0m\n第二行 \u{1b}[31m红\u{1b}[0m";
        assert_eq!(strip_ansi_sequences(raw), "INFO: 正在上传视频中…\n第二行 红");
        assert_eq!(strip_ansi_sequences("no escape"), "no escape");
    }

    /// 默认发布并发与四平台数量一致：一次多平台发布可同时启动四个平台子任务（环境变量可覆盖）。
    #[test]
    fn default_publish_concurrency_is_four() {
        let _ = std::env::remove_var("VIDEO_PUBLISHER_PUBLISH_CONCURRENCY");
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-concurrency-default-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        assert_eq!(core.publish_semaphore.available_permits(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 多平台并发：不同账号的两个发布任务应同时在运行（受并发信号量控制），同账号仍由 profile 锁串行。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn publish_runs_different_accounts_concurrently() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-concurrency-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();
        let t1 = core.login_start("douyin", Some("cc_dy".into())).unwrap();
        let t2 = core.login_start("kuaishou", Some("cc_ks".into())).unwrap();
        let (r1, r2) = tokio::join!(wait_login(&core, &t1.login_id), wait_login(&core, &t2.login_id));
        assert_eq!(r1.status, "success", "douyin login failed: {r1:?}");
        assert_eq!(r2.status, "success", "kuaishou login failed: {r2:?}");
        let accounts = core.list_accounts().unwrap();
        let dy = accounts.iter().find(|a| a.platform == "douyin").unwrap().id.clone();
        let ks = accounts.iter().find(|a| a.platform == "kuaishou").unwrap().id.clone();
        let res = core
            .publish_submit(PublishRequest {
                video_path: "/tmp/fake.mp4".into(),
                auto_start: true,
                request_id: Some("req-parallel-001".into()),
                allow_duplicate: true,
                items: vec![
                    PublishItem {
                        platform: "douyin".into(),
                        account_id: dy,
                        title: "并发任务抖音".into(),
                        ..Default::default()
                    },
                    PublishItem {
                        platform: "kuaishou".into(),
                        account_id: ks,
                        title: "并发任务快手".into(),
                        ..Default::default()
                    },
                ],
            })
            .unwrap();
        assert_eq!(res.task_ids.len(), 2);
        let mut saw_parallel = false;
        for _ in 0..40 {
            let running = res
                .task_ids
                .iter()
                .filter(|id| core.task_get(id).map(|t| t.status == "running").unwrap_or(false))
                .count();
            if running >= 2 {
                saw_parallel = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        for id in &res.task_ids {
            let done = wait_task(&core, id).await;
            assert_eq!(done.status, "success", "task failed: {done:?}");
        }
        assert!(saw_parallel, "different-account publish tasks should overlap in time");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_retry_policy_classification() {
        for code in ["NETWORK", "TIMEOUT", "HEARTBEAT_TIMEOUT", "WORKER_EXITED", "WORKER_START_FAILED"] {
            assert!(is_retryable_error(code), "should retry {code}");
        }
        for code in ["LOGIN_REQUIRED", "RISK_CONTROL", "PLATFORM_UI", "FILE_ERROR", "SMS_REQUIRED", "PLATFORM_REJECTED"] {
            assert!(!is_retryable_error(code), "should not retry {code}");
        }
        assert!(auto_retry_delay_secs(1) >= 1);
        assert!(auto_retry_delay_secs(2) >= auto_retry_delay_secs(1));
    }

    /// 平台状态历史：首次补充 checks/history，回查在同状态只累加 checks，状态变化才追加时间线。
    #[test]
    fn publish_status_history_tracks_checks_and_transitions() {
        let mut result = json!({
            "fake": false,
            "publishStatus": {
                "state": "reviewing",
                "label": "审核中",
                "source": "title",
                "raw": ["审核中"],
                "checkedAt": "2026-12-19T10:00:00+08:00"
            }
        });
        normalize_initial_publish_status(&mut result);
        let status = merge_refreshed_publish_status(
            &mut result,
            json!({
                "state": "reviewing",
                "label": "审核中",
                "source": "title",
                "raw": ["审核中"],
                "checkedAt": "2026-12-19T10:02:00+08:00"
            }),
        );
        assert_eq!(status["checks"], 2);
        assert_eq!(status["history"].as_array().unwrap().len(), 1);
        assert_eq!(status["checkedAt"], "2026-12-19T10:02:00+08:00");

        let status = merge_refreshed_publish_status(
            &mut result,
            json!({
                "state": "published",
                "label": "已发布",
                "source": "title",
                "raw": ["已发布"],
                "checkedAt": "2026-12-19T10:05:00+08:00"
            }),
        );
        assert_eq!(status["checks"], 3);
        let history = status["history"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["state"], "reviewing");
        assert_eq!(history[1]["state"], "published");
        assert_eq!(result["publishStatus"]["state"], "published");

        // 旧任务没有 history/checks 时也能安全补齐
        let mut legacy = json!({
            "fake": false,
            "publishStatus": {"state": "reviewing", "label": "审核中", "checkedAt": "2026-12-19T09:00:00+08:00"}
        });
        let status = merge_refreshed_publish_status(
            &mut legacy,
            json!({"state": "published", "label": "已发布", "checkedAt": "2026-12-19T09:30:00+08:00"}),
        );
        assert!(status["checks"].as_u64().unwrap() >= 2);
        assert_eq!(status["history"].as_array().unwrap().len(), 2);
    }

    /// 无标题作品回查定位文本：描述优先，其次话题标签。
    #[test]
    fn status_lookup_caption_prefers_desc_then_tags() {
        assert_eq!(
            status_lookup_caption(Some(&json!({"desc": "  我的描述 ", "tags": ["a"]}))),
            "我的描述"
        );
        assert_eq!(
            status_lookup_caption(Some(&json!({"desc": " ", "tags": ["a", "#b", " "]}))),
            "#a #b"
        );
        assert_eq!(status_lookup_caption(Some(&json!({}))), "");
        assert_eq!(status_lookup_caption(None), "");
    }

    /// 平台状态刷新前置校验：仅成功任务可刷新；微博不支持自动回查；无 Cookie 报错。
    #[tokio::test]
    async fn task_refresh_status_validation() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-refresh-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();

        let task = {
            let conn = core.db.lock().unwrap();
            db::create_task(&conn, "douyin", "acc_missing", "tester", "标题", "{}").unwrap()
        };
        let err = core.task_refresh_status(&task.id).await.unwrap_err().to_string();
        assert!(err.contains("只有已提交成功"), "unexpected error: {err}");

        {
            let conn = core.db.lock().unwrap();
            db::update_task(&conn, &task.id, Some("success"), Some(100), Some("完成"), Some(r#"{"fake":false}"#)).unwrap();
        }
        // 演练模式拒绝刷新
        let err = core.task_refresh_status(&task.id).await.unwrap_err().to_string();
        assert!(err.contains("演练模式"), "unexpected error: {err}");

        core.update_settings(Settings { fake_mode: false, headless: true, max_history: 50 }).unwrap();
        // 无 Cookie/账号不存在时拒绝
        let err = core.task_refresh_status(&task.id).await.unwrap_err().to_string();
        assert!(err.contains("账号不存在"), "unexpected error: {err}");

        // 微博不支持自动回查
        let wb = {
            let conn = core.db.lock().unwrap();
            let t = db::create_task(&conn, "weibo", "acc_wb", "wb", "标题", "{}").unwrap();
            db::update_task(&conn, &t.id, Some("success"), Some(100), Some("完成"), Some(r#"{"fake":false}"#)).unwrap();
            t
        };
        let err = core.task_refresh_status(&wb.id).await.unwrap_err().to_string();
        assert!(err.contains("微博暂不支持"), "unexpected error: {err}");

        // 无标题任务同样允许回查（worker 按描述 / 发布时间定位最新作品），不再以「无标题」拒绝
        let empty = {
            let conn = core.db.lock().unwrap();
            let t = db::create_task(&conn, "douyin", "acc_empty", "dy", "", "{}").unwrap();
            db::update_task(&conn, &t.id, Some("success"), Some(100), Some("完成"), Some(r#"{"fake":false}"#)).unwrap();
            t
        };
        let err = core.task_refresh_status(&empty.id).await.unwrap_err().to_string();
        assert!(!err.contains("无标题"), "unexpected error: {err}");
        assert!(err.contains("账号不存在"), "unexpected error: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：桌面端同步 Tauri command 曾在主线程调用 Core::publish_submit / task_retry，
    /// 触发 `tokio::spawn` 的 TryCurrentError panic（SIGABRT）。Core 层现在必须返回可读错误而非 panic。
    #[test]
    fn spawn_task_outside_runtime_returns_error_instead_of_panicking() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-spawn-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();

        let err = core.spawn_task("task_x".into()).unwrap_err().to_string();
        assert!(err.contains("Tokio runtime"), "unexpected error: {err}");

        let task = {
            let conn = core.db.lock().unwrap();
            db::create_task(&conn, "douyin", "acc_x", "tester", "标题", "{}").unwrap()
        };
        {
            let conn = core.db.lock().unwrap();
            db::update_task(&conn, &task.id, Some("failed"), Some(0), Some("失败"), None).unwrap();
        }
        let err = core.task_retry(&task.id).unwrap_err().to_string();
        assert!(err.contains("Tokio runtime"), "unexpected error: {err}");
        let after = core.task_get(&task.id).unwrap();
        assert_eq!(after.status, "failed");
        assert!(after.message.contains("无法启动任务调度"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 视频分析（候选帧 + 裁剪封面）与微博缺失封面时自动抓取首帧。
    #[test]
    fn video_analyze_and_auto_cover_flow() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-video-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();

        // 用项目 venv 内的 OpenCV 生成一段 1 秒测试视频
        let video = dir.join("sample.mp4");
        let py = r#"
import cv2, sys, numpy as np
path = sys.argv[1]
w = cv2.VideoWriter(path, cv2.VideoWriter_fourcc(*"mp4v"), 10.0, (180, 320))
assert w.isOpened()
for i in range(12):
    frame = np.zeros((320, 180, 3), dtype=np.uint8)
    frame[:, :, 0] = i * 18
    frame[:, :, 1] = 140
    w.write(frame)
w.release()
"#;
        let status = core
            .worker
            .python_command()
            .arg("-c")
            .arg(py)
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success(), "failed to generate sample video");

        let analysis = core.analyze_video(video.to_str().unwrap()).unwrap();
        assert_eq!(analysis.width, 180);
        assert_eq!(analysis.height, 320);
        assert_eq!(analysis.frames.len(), 6);
        assert!(analysis
            .poster
            .as_deref()
            .unwrap_or("")
            .starts_with("data:image/jpeg;base64,"));
        for frame in &analysis.frames {
            assert!(Path::new(&frame.portrait_path).is_file());
            assert!(Path::new(&frame.landscape_path).is_file());
            assert!(frame
                .thumbnail
                .as_deref()
                .unwrap_or("")
                .starts_with("data:image/jpeg;base64,"));
        }

        let auto = core.extract_auto_cover(video.to_str().unwrap()).unwrap();
        assert!(Path::new(&auto).is_file());

        // 真实模式下微博不传封面：应自动抓帧并写入 payload
        core.update_settings(Settings {
            fake_mode: false,
            headless: true,
            max_history: 50,
        })
        .unwrap();
        {
            let conn = core.db.lock().unwrap();
            db::upsert_account(&conn, "acc_wb_auto", "weibo", "wb_auto", "wb_auto", "weibo_wb_auto.json", b"blob").unwrap();
        }
        let res = core
            .publish_submit(PublishRequest {
                video_path: video.to_string_lossy().to_string(),
                auto_start: false,
            request_id: None,
            allow_duplicate: false,
                items: vec![PublishItem {
                    platform: "weibo".into(),
                    account_id: "acc_wb_auto".into(),
                    title: "自动封面测试".into(),
                    ..Default::default()
                }],
            })
            .unwrap();
        let task = core.task_get(&res.task_ids[0]).unwrap();
        let payload = task.payload.unwrap();
        let cover = payload.get("cover").and_then(|v| v.as_str()).unwrap_or("");
        assert!(Path::new(cover).is_file(), "auto cover missing: {cover}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「作品类型一键套用」自定义映射：校验、保存、重启后沿用、恢复默认。
    #[test]
    fn preset_overrides_persist_validate_and_reset() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-preset-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        let initial = core.get_preset_overrides().unwrap();
        assert!(initial.original.is_empty() && initial.repost.is_empty() && initial.ai.is_empty());

        let mut actions = HashMap::new();
        actions.insert(
            "douyin".into(),
            PresetAction {
                content_declaration: "内容由AI生成".into(),
                video_type: None,
                is_original: None,
            },
        );
        actions.insert(
            "weibo".into(),
            PresetAction {
                content_declaration: "含AI生成内容".into(),
                video_type: Some("二创".into()),
                is_original: None,
            },
        );
        let saved = core.save_preset_override("ai", actions.clone()).unwrap();
        assert!(saved.repost.is_empty() && saved.original.is_empty());
        let ai = &saved.ai;
        assert_eq!(ai.len(), 4, "应补齐四平台完整映射: {ai:?}");
        assert_eq!(ai["douyin"].content_declaration, "内容由AI生成");
        assert_eq!(ai["weibo"].video_type.as_deref(), Some("二创"));
        // 未提交的平台使用默认值
        assert_eq!(
            ai["kuaishou"].content_declaration,
            default_preset_action("kuaishou", "ai").unwrap().content_declaration
        );

        // 重新打开 Core（模拟重启）仍沿用自定义映射
        drop(core);
        let core2 = Core::new(dir.clone()).unwrap();
        let loaded = core2.get_preset_overrides().unwrap();
        assert_eq!(loaded.ai, saved.ai);
        assert_eq!(loaded.get("ai", "weibo").and_then(|a| a.video_type.as_deref()), Some("二创"));

        // 非法声明 / 视频号冲突被拒绝且不污染已保存数据
        let mut bad = HashMap::new();
        bad.insert(
            "douyin".into(),
            PresetAction {
                content_declaration: "乱填".into(),
                video_type: None,
                is_original: None,
            },
        );
        assert!(core2.save_preset_override("ai", bad).is_err());
        let mut conflict = HashMap::new();
        conflict.insert(
            "tencent".into(),
            PresetAction {
                content_declaration: "内容为转载".into(),
                video_type: None,
                is_original: Some(true),
            },
        );
        assert!(core2.save_preset_override("repost", conflict).is_err());
        assert_eq!(core2.get_preset_overrides().unwrap().ai, saved.ai);

        // 恢复默认只清空对应类型
        let after_reset = core2.reset_preset_override("ai").unwrap();
        assert!(after_reset.ai.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
