use crate::crypto;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::models::*;
use crate::worker::{terminate_process_group, WorkerConfig};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex as AsyncMutex;

pub struct Core {
    pub data_dir: PathBuf,
    pub db: Mutex<Connection>,
    pub worker: WorkerConfig,
    pub master_key: [u8; 32],
    logins: Mutex<HashMap<String, LoginTicket>>,
    login_pids: Mutex<HashMap<String, u32>>,
    running_pids: Mutex<HashMap<String, u32>>,
    publish_gate: AsyncMutex<()>,
}

impl Core {
    pub fn new(data_dir: PathBuf) -> AppResult<Arc<Self>> {
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(data_dir.join("cookies"))?;
        std::fs::create_dir_all(data_dir.join("qrcodes"))?;
        let conn = db::open(&data_dir.join("app.db"))?;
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
            publish_gate: AsyncMutex::new(()),
        }))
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
        }
        self.get_settings()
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
        let mut child = std::process::Command::new(&self.worker.python)
            .arg(&script)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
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

    /// 分析本地视频：返回时长/分辨率/帧率与若干候选封面帧（含 3:4 / 4:3 裁剪文件与缩略图）。
    pub fn analyze_video(&self, video_path: &str) -> AppResult<VideoAnalysis> {
        let video_path = video_path.trim();
        let video = Path::new(video_path);
        if !video.is_file() {
            return Err(AppError::Msg(format!("视频文件不存在：{video_path}")));
        }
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
        if !settings.fake_mode && !Path::new(&video).is_file() {
            return Err(AppError::Msg(format!("视频文件不存在：{video}")));
        }
        let accounts = self.list_accounts()?;
        let mut task_ids = Vec::new();

        for (idx, item) in req.items.iter().enumerate() {
            let platform = item.platform.as_str();
            if !is_valid_platform(platform) {
                return Err(AppError::Msg(format!("不支持的平台：{platform}")));
            }
            let label = platform_name(platform).unwrap_or(platform);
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
            let schedule = item.schedule.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(s) = &schedule {
                if !supports_schedule(platform) {
                    return Err(AppError::Msg(format!("{label}：当前版本暂不支持定时发布")));
                }
                chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
                    .map_err(|_| AppError::Msg(format!("{label}：定时时间格式应为 YYYY-MM-DD HH:MM")))?;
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
            let task = {
                let conn = self.db.lock().unwrap();
                db::create_task(&conn, platform, &account.id, &account.account_name, title, &payload.to_string())?
            };
            task_ids.push(task.id.clone());
            if req.auto_start {
                if let Err(e) = self.spawn_task(task.id.clone()) {
                    self.fail_task(&task.id, Some(0), &format!("无法启动任务调度：{e}"));
                    return Err(e);
                }
            }
        }
        Ok(PublishResult { task_ids })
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
        let _gate = self.publish_gate.lock().await;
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
        {
            let conn = self.db.lock().unwrap();
            let _ = db::update_task(&conn, &task_id, Some("running"), Some(5), Some("正在启动自动化 worker…"), None);
            let _ = db::set_task_awaiting_input(&conn, &task_id, None);
        }
        if task.platform == "douyin" {
            let _ = std::fs::remove_file(self.data_dir.join("verify_code.txt"));
        }

        let payload = task.payload.clone().unwrap_or(Value::Null);
        let mut cmd = self.worker.tokio_command("publish", &self.data_dir, settings.fake_mode);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.reseal_cookie(&task.account_id);
                self.fail_task(&task_id, Some(5), &format!("无法启动 worker：{e}"));
                return;
            }
        };
        if let Some(pid) = child.id() {
            self.running_pids.lock().unwrap().insert(task_id.clone(), pid);
        }
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
            let _ = stdin.flush().await;
        }
        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                self.running_pids.lock().unwrap().remove(&task_id);
                self.reseal_cookie(&task.account_id);
                self.fail_task(&task_id, Some(5), "worker stdout 不可用");
                return;
            }
        };
        let mut lines = BufReader::new(stdout).lines();
        let mut final_event: Option<(bool, String, Option<Value>)> = None;
        let read_fut = async {
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                match ev.get("event").and_then(|v| v.as_str()).unwrap_or("") {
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
                    }
                    "status" => {
                        let msg = ev.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let conn = self.db.lock().unwrap();
                        let _ = db::update_task(&conn, &task_id, None, None, Some(&msg), None);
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
                        final_event = Some((ok, message, data));
                        break;
                    }
                    _ => {}
                }
            }
        };
        let timed_out = tokio::time::timeout(Duration::from_secs(30 * 60), read_fut).await.is_err();
        let exit_status = if timed_out {
            let _ = child.kill().await;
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
        if timed_out {
            if !cancelled {
                self.fail_task(&task_id, None, "worker 执行超时（30 分钟）");
            }
            return;
        }
        match final_event {
            Some((true, message, data)) => {
                let result_json = data.unwrap_or(Value::Null).to_string();
                let conn = self.db.lock().unwrap();
                let _ = db::update_task(
                    &conn,
                    &task_id,
                    Some("success"),
                    Some(100),
                    Some(if message.is_empty() { "发布完成" } else { &message }),
                    Some(&result_json),
                );
            }
            Some((false, message, data)) => {
                if !cancelled {
                    let result_json = data.unwrap_or(Value::Null).to_string();
                    let msg = if message.is_empty() { "发布失败".to_string() } else { message };
                    let conn = self.db.lock().unwrap();
                    let _ = db::update_task(&conn, &task_id, Some("failed"), None, Some(&msg), Some(&result_json));
                }
            }
            None => {
                if !cancelled {
                    let msg = match exit_status {
                        Some(s) if !s.success() => format!("worker 异常退出（{s}）"),
                        _ => "worker 未返回结果".to_string(),
                    };
                    self.fail_task(&task_id, None, &msg);
                }
            }
        }
    }

    fn fail_task(&self, task_id: &str, progress: Option<i64>, message: &str) {
        let conn = self.db.lock().unwrap();
        let _ = db::set_task_awaiting_input(&conn, task_id, None);
        let _ = db::update_task(&conn, task_id, Some("failed"), progress, Some(message), None);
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
        let (account, cookie_path) = self.prepare_cookie_file(&task.account_id)?;
        if cookie_path.is_none() {
            return Err(AppError::Msg("账号未登录，无法刷新平台状态".into()));
        }
        let payload = json!({
            "platform": account.platform,
            "accountId": account.id,
            "accountName": account.account_name,
            "headless": settings.headless,
            "title": task.title,
        });
        let outcome = self
            .run_worker_json("status", &payload, &settings, Duration::from_secs(150))
            .await;
        self.reseal_cookie(&task.account_id);
        self.cleanup_cookie_file(&task.account_id);
        let (ok, message, data) = outcome?;
        if !ok {
            return Err(AppError::Msg(if message.trim().is_empty() {
                "刷新平台状态失败".into()
            } else {
                message
            }));
        }
        let Some(status) = data.as_ref().and_then(|d| d.get("publishStatus")).cloned() else {
            return Err(AppError::Msg("worker 未返回平台状态".into()));
        };
        let state = status.get("state").and_then(|v| v.as_str()).unwrap_or("unknown");
        if state == "unknown" {
            return Err(AppError::Msg("未识别到该作品的平台状态，请稍后重试或到平台后台查看".into()));
        }
        let label = status.get("label").and_then(|v| v.as_str()).unwrap_or(state);
        let pname = platform_name(&task.platform).unwrap_or(&task.platform);
        let msg = format!("{pname}：平台状态「{label}」");
        let mut result = task
            .result
            .clone()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        if let Some(obj) = result.as_object_mut() {
            obj.insert("publishStatus".into(), status);
        }
        let result_json = result.to_string();
        {
            let conn = self.db.lock().unwrap();
            db::update_task(&conn, id, None, None, Some(&msg), Some(&result_json))?;
        }
        self.task_get(id)
    }

    /// 读取账号在平台的作品资产列表（抖音 / 快手 / 视频号；微博暂未适配）。
    pub async fn works_list(self: &Arc<Self>, platform: &str, account_id: &str) -> AppResult<Vec<PlatformWork>> {
        if !is_valid_platform(platform) {
            return Err(AppError::Msg(format!("不支持的平台：{platform}")));
        }
        if platform == "weibo" {
            return Err(AppError::Msg("微博账号资产管理与撤销发布暂未适配，请到微博后台处理".into()));
        }
        let settings = self.get_settings()?;
        if settings.fake_mode {
            return Err(AppError::Msg("演练模式不支持读取真实平台作品".into()));
        }
        let (account, cookie_path) = self.prepare_cookie_file(account_id)?;
        if account.platform != platform {
            return Err(AppError::Msg("账号与平台不匹配".into()));
        }
        if cookie_path.is_none() {
            return Err(AppError::Msg("账号未登录，请先完成扫码登录".into()));
        }
        let payload = json!({
            "action": "list",
            "platform": account.platform,
            "accountId": account.id,
            "accountName": account.account_name,
            "headless": settings.headless,
        });
        let outcome = self
            .run_worker_json("works", &payload, &settings, Duration::from_secs(180))
            .await;
        self.reseal_cookie(account_id);
        self.cleanup_cookie_file(account_id);
        let (ok, message, data) = outcome?;
        if !ok {
            return Err(AppError::Msg(if message.trim().is_empty() {
                "读取作品列表失败".into()
            } else {
                message
            }));
        }
        let works_value = data
            .as_ref()
            .and_then(|d| d.get("works"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        serde_json::from_value(works_value)
            .map_err(|e| AppError::Msg(format!("解析作品列表失败：{e}")))
    }

    /// 撤销并删除账号下指定作品（按标题 / 作品 ID 定位，删除后重新拉取列表确认）。
    pub async fn work_delete(
        self: &Arc<Self>,
        platform: &str,
        account_id: &str,
        work_id: &str,
        title: &str,
    ) -> AppResult<Value> {
        if !is_valid_platform(platform) {
            return Err(AppError::Msg(format!("不支持的平台：{platform}")));
        }
        if platform == "weibo" {
            return Err(AppError::Msg("微博账号资产管理与撤销发布暂未适配，请到微博后台处理".into()));
        }
        let title = title.trim();
        if title.is_empty() {
            return Err(AppError::Msg("缺少要删除的作品标题".into()));
        }
        let settings = self.get_settings()?;
        if settings.fake_mode {
            return Err(AppError::Msg("演练模式不支持删除真实平台作品".into()));
        }
        let (account, cookie_path) = self.prepare_cookie_file(account_id)?;
        if account.platform != platform {
            return Err(AppError::Msg("账号与平台不匹配".into()));
        }
        if cookie_path.is_none() {
            return Err(AppError::Msg("账号未登录，请先完成扫码登录".into()));
        }
        let payload = json!({
            "action": "delete",
            "platform": account.platform,
            "accountId": account.id,
            "accountName": account.account_name,
            "headless": settings.headless,
            "workId": work_id.trim(),
            "title": title,
        });
        let outcome = self
            .run_worker_json("works", &payload, &settings, Duration::from_secs(180))
            .await;
        self.reseal_cookie(account_id);
        self.cleanup_cookie_file(account_id);
        let (ok, message, data) = outcome?;
        if !ok {
            return Err(AppError::Msg(if message.trim().is_empty() {
                "删除作品失败".into()
            } else {
                message
            }));
        }
        Ok(data.unwrap_or_else(|| json!({ "deleted": true })))
    }

    pub fn task_retry(self: &Arc<Self>, id: &str) -> AppResult<Task> {
        let task = self.task_get(id)?;
        if matches!(task.status.as_str(), "queued" | "running") {
            return Err(AppError::Msg("任务正在进行中，不能重试".into()));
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
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(AppError::Msg("worker 执行超时".into()))
            }
        }
    }

    pub fn app_info(&self) -> Value {
        let upstream_commit = self
            .worker
            .project_root
            .as_ref()
            .map(|r| r.join("worker/upstream/UPSTREAM_COMMIT"))
            .and_then(|p| std::fs::read_to_string(p).ok())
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

fn clean_opt(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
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

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn works_validation_errors() {
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let dir = std::env::temp_dir().join(format!("vp-works-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.clone()).unwrap();
        core.update_settings(Settings { fake_mode: true, headless: true, max_history: 50 }).unwrap();

        let err = core.works_list("douyin", "acc_x").await.unwrap_err().to_string();
        assert!(err.contains("演练模式"), "unexpected error: {err}");
        let err = core.works_list("weibo", "acc_x").await.unwrap_err().to_string();
        assert!(err.contains("暂未适配"), "unexpected error: {err}");
        let err = core.work_delete("kuaishou", "acc_x", "w1", "  ").await.unwrap_err().to_string();
        assert!(err.contains("缺少要删除的作品标题"), "unexpected error: {err}");

        core.update_settings(Settings { fake_mode: false, headless: true, max_history: 50 }).unwrap();
        let err = core.work_delete("weibo", "acc_x", "w1", "标题").await.unwrap_err().to_string();
        assert!(err.contains("暂未适配"), "unexpected error: {err}");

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
        let status = std::process::Command::new(&core.worker.python)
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
