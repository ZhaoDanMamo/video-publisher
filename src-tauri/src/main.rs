#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use video_publisher_lib::worker::WorkerConfig;

fn run_self_check() -> i32 {
    let cfg = WorkerConfig::discover();
    let data_dir = video_publisher_lib::default_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let run_ping = |fake: bool| -> serde_json::Value {
        match cfg.std_command("ping", &data_dir, fake).output() {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let last = stdout
                    .lines()
                    .rev()
                    .find(|l| l.contains("\"event\": \"result\""))
                    .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                    .unwrap_or_else(|| serde_json::json!({ "raw": stdout.trim() }));
                serde_json::json!({
                    "ok": out.status.success() && last.get("ok").and_then(|v| v.as_bool()) == Some(true),
                    "exit": out.status.code(),
                    "result": last,
                })
            }
            Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
        }
    };
    let fake = run_ping(true);
    let real = run_ping(false);
    let report = serde_json::json!({
        "bundled": cfg.bundled,
        "python": cfg.python.to_string_lossy(),
        "script": cfg.script.to_string_lossy(),
        "upstreamDir": cfg.upstream_dir.to_string_lossy(),
        "browsersPath": cfg.browsers_path.as_ref().map(|p| p.to_string_lossy().to_string()),
        "sitePackages": cfg.site_packages.as_ref().map(|p| p.to_string_lossy().to_string()),
        "projectRoot": cfg.project_root.as_ref().map(|p| p.to_string_lossy().to_string()),
        "dataDir": data_dir.to_string_lossy(),
        "fakePing": fake,
        "realPing": real,
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    if report["fakePing"]["ok"] == serde_json::Value::Bool(true)
        && report["realPing"]["ok"] == serde_json::Value::Bool(true)
    {
        0
    } else {
        1
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        let data_dir = video_publisher_lib::default_data_dir();
        if let Err(e) = video_publisher_lib::mcp::run_stdio(data_dir) {
            eprintln!("MCP server error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--self-check") {
        std::process::exit(run_self_check());
    }
    video_publisher_lib::run_app();
}
