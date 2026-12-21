use std::path::{Path, PathBuf};

/// Python worker 的路径与启动配置。所有路径都可以通过环境变量覆盖，便于测试与打包。
///
/// 路径优先级：
/// 1. 环境变量显式覆盖；
/// 2. 自包含 `.app` / 安装目录内 `Resources/{worker,runtime,browser}`；
/// 3. 开发期项目根目录（`.toolchain` / `.venv` / `worker/upstream`）。
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub project_root: Option<PathBuf>,
    pub python: PathBuf,
    pub script: PathBuf,
    pub upstream_dir: PathBuf,
    pub browsers_path: Option<PathBuf>,
    pub site_packages: Option<PathBuf>,
    /// 是否来自自包含 bundle 的 Resources 目录。
    pub bundled: bool,
}

/// 去掉 Windows canonicalize 产生的 `\\?\` 扩展路径前缀。
/// 该前缀传给 Python / Node(Playwright) / Chromium 等外部程序时兼容性不佳
/// （部分程序会把它当 UNC/非法路径处理），普通长度路径统一转回 `C:\...`。
#[cfg(windows)]
fn strip_verbatim_path(path: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    let mut out = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => PathBuf::from(format!("{}:\\", letter as char)),
        Prefix::VerbatimUNC(server, share) => PathBuf::from(format!(
            "\\\\{}\\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        )),
        _ => return None,
    };
    for comp in components {
        if let Component::Normal(part) = comp {
            out.push(part);
        }
    }
    if out.to_string_lossy().encode_utf16().count() < 260 {
        Some(out)
    } else {
        None
    }
}

fn canonical(path: PathBuf) -> PathBuf {
    let resolved = std::fs::canonicalize(&path).unwrap_or(path);
    #[cfg(windows)]
    {
        if let Some(simplified) = strip_verbatim_path(&resolved) {
            return simplified;
        }
    }
    resolved
}

/// 可执行文件旁的资源目录候选（macOS: Contents/Resources，Windows/Linux: resources / Resources）。
fn resource_dir_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [
                dir.join("../Resources"),
                dir.join("Resources"),
                dir.join("resources"),
                dir.join("../resources"),
            ] {
                if cand.is_dir() {
                    let c = canonical(cand);
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
    }
    out
}

/// 当前可执行文件是否运行在自带 worker 的自包含 bundle 中。
pub fn bundled_resources_dir() -> Option<PathBuf> {
    resource_dir_candidates()
        .into_iter()
        .find(|dir| dir.join("worker/worker.py").is_file())
}

impl WorkerConfig {
    pub fn discover() -> Self {
        let resources = bundled_resources_dir();
        let project_root = if resources.is_some() {
            None
        } else {
            find_project_root()
        };

        let worker_dir = env_path("VIDEO_PUBLISHER_WORKER")
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .or_else(|| resources.as_ref().map(|r| r.join("worker")))
            .filter(|p| p.join("worker.py").is_file())
            .or_else(|| {
                project_root
                    .as_ref()
                    .map(|r| r.join("worker"))
                    .filter(|p| p.join("worker.py").is_file())
            })
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|p| p.join("../Resources/worker")))
                    .filter(|p| p.join("worker.py").is_file())
            })
            .or_else(|| std::env::current_dir().ok().map(|c| c.join("worker")))
            .unwrap_or_else(|| PathBuf::from("worker"));

        let script = env_path("VIDEO_PUBLISHER_WORKER").unwrap_or_else(|| worker_dir.join("worker.py"));

        let bundled_python = resources.as_ref().and_then(|r| {
            let candidates = [
                r.join("runtime/python/bin/python3"),
                r.join("runtime/python/bin/python3.12"),
                r.join("runtime/python/python.exe"),
            ];
            candidates.into_iter().find(|p| p.is_file())
        });

        let python = env_path("VIDEO_PUBLISHER_PYTHON").unwrap_or_else(|| {
            if let Some(bundled) = bundled_python {
                return bundled;
            }
            if let Some(r) = &project_root {
                let venv_python = r.join(".venv/bin/python");
                if venv_python.is_file() {
                    return venv_python;
                }
                let win_venv = r.join(".venv/Scripts/python.exe");
                if win_venv.is_file() {
                    return win_venv;
                }
            }
            let bundled_legacy = worker_dir.join("../runtime/python/bin/python3");
            if bundled_legacy.is_file() {
                return bundled_legacy;
            }
            PathBuf::from("python3")
        });

        let site_packages = resources
            .as_ref()
            .map(|r| r.join("runtime/site-packages"))
            .filter(|p| p.is_dir());

        let upstream_dir = env_path("VIDEO_PUBLISHER_UPSTREAM_DIR").unwrap_or_else(|| {
            worker_dir.join("upstream/social-auto-upload")
        });

        let browsers_path = env_path("PLAYWRIGHT_BROWSERS_PATH").or_else(|| {
            let bundled_browser = resources
                .as_ref()
                .map(|r| r.join("browser"))
                .filter(|p| p.is_dir());
            if bundled_browser.is_some() {
                return bundled_browser;
            }
            if let Some(r) = &project_root {
                let dev = r.join(".toolchain/browsers");
                if dev.is_dir() {
                    return Some(dev);
                }
            }
            // 独立安装版（轻量包）浏览器可解压到客户端私有缓存目录。
            cache_browser_dirs()
                .into_iter()
                .find(|p| p.is_dir())
        });

        Self {
            project_root,
            python,
            script,
            upstream_dir,
            browsers_path,
            site_packages,
            bundled: resources.is_some(),
        }
    }

    /// 所有 Python 子进程共用的运行时环境：编码与自包含 bundle 的 site-packages 路径。
    /// 自包含安装包里 Python 运行时与 site-packages 分开放置，必须通过 PYTHONPATH 注入，
    /// 否则子进程无法 import cv2 / patchright 等依赖。
    fn apply_python_env(&self, cmd: &mut impl CommandEnv) {
        cmd.set_env("PYTHONUNBUFFERED", "1");
        cmd.set_env("PYTHONUTF8", "1");
        cmd.set_env("PYTHONIOENCODING", "utf-8");
        if let Some(sp) = &self.site_packages {
            let mut paths = vec![sp.clone()];
            if let Some(old) = std::env::var_os("PYTHONPATH") {
                for p in std::env::split_paths(&old) {
                    if !p.as_os_str().is_empty() && !paths.contains(&p) {
                        paths.push(p);
                    }
                }
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                cmd.set_env("PYTHONPATH", joined);
            }
        }
        if let Some(root) = &self.project_root {
            cmd.set_env("VIDEO_PUBLISHER_PROJECT_ROOT", root);
        }
    }

    fn apply_common_env(&self, cmd: &mut impl CommandEnv, data_dir: &Path, fake: bool) {
        cmd.set_env("VIDEO_PUBLISHER_DATA_DIR", data_dir);
        cmd.set_env("VIDEO_PUBLISHER_UPSTREAM_DIR", &self.upstream_dir);
        cmd.set_env("VIDEO_PUBLISHER_FAKE", if fake { "1" } else { "0" });
        if let Some(b) = &self.browsers_path {
            cmd.set_env("PLAYWRIGHT_BROWSERS_PATH", b);
        }
        self.apply_python_env(cmd);
        if std::env::var_os("VIDEO_PUBLISHER_KEY_FILE").is_some() {
            cmd.set_env("VIDEO_PUBLISHER_KEY_FILE", "1");
        }
    }

    /// 直接调用 Python（不经过 worker.py，例如 video_frames.py）：注入运行时环境并隐藏
    /// Windows 子进程控制台窗口。
    pub fn python_command(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.python);
        self.apply_python_env(&mut cmd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }

    /// 直接运行某个独立 Python 脚本，参数与 stdio 由调用方补充。
    pub fn script_command(&self, script: &Path) -> std::process::Command {
        let mut cmd = self.python_command();
        cmd.arg(script);
        cmd
    }

    /// 同步子进程（登录流程需要用线程读取 stdout 并支持取消）。
    pub fn std_command(&self, method: &str, data_dir: &Path, fake: bool) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.python);
        cmd.arg(&self.script).arg(method);
        if fake {
            cmd.arg("--fake");
        }
        self.apply_common_env(&mut cmd, data_dir, fake);
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // 新会话 + 新进程组：取消/退出时可用 kill(-pid) 回收 Python 与浏览器子进程。
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // 隐藏 Windows 子进程控制台窗口（CREATE_NO_WINDOW）
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }

    /// 异步子进程（校验、发布、ping）。
    pub fn tokio_command(&self, method: &str, data_dir: &Path, fake: bool) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.python);
        cmd.arg(&self.script).arg(method);
        if fake {
            cmd.arg("--fake");
        }
        self.apply_common_env(&mut cmd, data_dir, fake);
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            // 不用 inherit：Windows GUI 进程从资源管理器启动时没有控制台/有效 stderr 句柄，
            // 继承可能让 Python 子进程 stderr 失效。发布任务会在调用方覆盖为日志文件。
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            // 隐藏 Windows 子进程控制台窗口（CREATE_NO_WINDOW）
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }
}

trait CommandEnv {
    fn set_env<K: AsRef<std::ffi::OsStr>, V: AsRef<std::ffi::OsStr>>(&mut self, key: K, value: V);
}

impl CommandEnv for std::process::Command {
    fn set_env<K: AsRef<std::ffi::OsStr>, V: AsRef<std::ffi::OsStr>>(&mut self, key: K, value: V) {
        self.env(key, value);
    }
}

impl CommandEnv for tokio::process::Command {
    fn set_env<K: AsRef<std::ffi::OsStr>, V: AsRef<std::ffi::OsStr>>(&mut self, key: K, value: V) {
        self.env(key, value);
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn cache_browser_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            dirs.push(
                PathBuf::from(local)
                    .join("com.videopublisher.app")
                    .join("browsers"),
            );
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join("Library/Caches/com.videopublisher.app/browsers"));
        dirs.push(home.join(".cache/com.videopublisher.app/browsers"));
    }
    dirs
}

/// 从当前可执行文件 / 工作目录向上查找项目根目录（包含 worker/worker.py）。
/// 开发期 .app 位于项目内，因此双击启动也能自动定位 worker 与隔离数据目录。
pub fn find_project_root() -> Option<PathBuf> {
    if let Some(root) = env_path("VIDEO_PUBLISHER_PROJECT_ROOT") {
        if root.join("worker/worker.py").is_file() {
            return Some(root);
        }
    }
    let starts: Vec<PathBuf> = [std::env::current_exe().ok(), std::env::current_dir().ok()]
        .into_iter()
        .flatten()
        .collect();
    for start in starts {
        for ancestor in start.ancestors() {
            if ancestor.join("worker/worker.py").is_file() {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

/// 以进程组方式结束子进程（包括它启动的 Chromium 等子进程）。
pub fn terminate_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(150));
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Windows 兼容层：taskkill /T 递归结束 worker 及其 Chromium 子进程。
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        cmd.creation_flags(0x0800_0000);
        let _ = cmd.output();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}
