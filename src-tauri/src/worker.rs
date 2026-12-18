use std::path::{Path, PathBuf};

/// Python worker 的路径与启动配置。所有路径都可以通过环境变量覆盖，便于测试与后续打包。
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub project_root: Option<PathBuf>,
    pub python: PathBuf,
    pub script: PathBuf,
    pub upstream_dir: PathBuf,
    pub browsers_path: Option<PathBuf>,
}

impl WorkerConfig {
    pub fn discover() -> Self {
        let root = find_project_root();
        let bundle_worker_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.join("../Resources/worker")))
            .filter(|p| p.join("worker.py").is_file());

        let worker_dir = root
            .as_ref()
            .map(|r| r.join("worker"))
            .filter(|p| p.join("worker.py").is_file())
            .or(bundle_worker_dir)
            .or_else(|| std::env::current_dir().ok().map(|c| c.join("worker")))
            .unwrap_or_else(|| PathBuf::from("worker"));

        let script = env_path("VIDEO_PUBLISHER_WORKER").unwrap_or_else(|| worker_dir.join("worker.py"));

        let python = env_path("VIDEO_PUBLISHER_PYTHON").unwrap_or_else(|| {
            if let Some(r) = &root {
                let venv_python = r.join(".venv/bin/python");
                if venv_python.is_file() {
                    return venv_python;
                }
            }
            let bundled = worker_dir.join("../runtime/python/bin/python3");
            if bundled.is_file() {
                return bundled;
            }
            PathBuf::from("python3")
        });

        let upstream_dir = env_path("VIDEO_PUBLISHER_UPSTREAM_DIR")
            .unwrap_or_else(|| worker_dir.join("upstream/social-auto-upload"));

        let browsers_path = env_path("PLAYWRIGHT_BROWSERS_PATH").or_else(|| {
            root.as_ref().map(|r| r.join(".toolchain/browsers")).filter(|p| p.is_dir())
        });

        Self {
            project_root: root,
            python,
            script,
            upstream_dir,
            browsers_path,
        }
    }

    fn apply_env(&self, cmd: &mut std::process::Command, data_dir: &Path, fake: bool) {
        cmd.env("VIDEO_PUBLISHER_DATA_DIR", data_dir)
            .env("VIDEO_PUBLISHER_UPSTREAM_DIR", &self.upstream_dir)
            .env("VIDEO_PUBLISHER_FAKE", if fake { "1" } else { "0" })
            .env("PYTHONUNBUFFERED", "1")
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8");
        if let Some(b) = &self.browsers_path {
            cmd.env("PLAYWRIGHT_BROWSERS_PATH", b);
        }
        if let Some(root) = &self.project_root {
            cmd.env("VIDEO_PUBLISHER_PROJECT_ROOT", root);
        }
        if std::env::var_os("VIDEO_PUBLISHER_KEY_FILE").is_some() {
            cmd.env("VIDEO_PUBLISHER_KEY_FILE", "1");
        }
    }

    /// 同步子进程（登录流程需要用线程读取 stdout 并支持取消）。
    pub fn std_command(&self, method: &str, data_dir: &Path, fake: bool) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.python);
        cmd.arg(&self.script).arg(method);
        if fake {
            cmd.arg("--fake");
        }
        self.apply_env(&mut cmd, data_dir, fake);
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
        cmd
    }

    /// 异步子进程（校验、发布、ping）。
    pub fn tokio_command(&self, method: &str, data_dir: &Path, fake: bool) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.python);
        cmd.arg(&self.script).arg(method);
        if fake {
            cmd.arg("--fake");
        }
        cmd.env("VIDEO_PUBLISHER_DATA_DIR", data_dir)
            .env("VIDEO_PUBLISHER_UPSTREAM_DIR", &self.upstream_dir)
            .env("VIDEO_PUBLISHER_FAKE", if fake { "1" } else { "0" })
            .env("PYTHONUNBUFFERED", "1")
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8");
        if let Some(b) = &self.browsers_path {
            cmd.env("PLAYWRIGHT_BROWSERS_PATH", b);
        }
        if let Some(root) = &self.project_root {
            cmd.env("VIDEO_PUBLISHER_PROJECT_ROOT", root);
        }
        if std::env::var_os("VIDEO_PUBLISHER_KEY_FILE").is_some() {
            cmd.env("VIDEO_PUBLISHER_KEY_FILE", "1");
        }
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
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
        cmd
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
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
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}
