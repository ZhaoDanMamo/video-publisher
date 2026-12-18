#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
    video_publisher_lib::run_app();
}
