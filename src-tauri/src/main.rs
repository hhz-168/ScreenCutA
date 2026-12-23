// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|a| a.as_str()) == Some("--self-test") {
        let dir = args.get(2).map(|s| s.as_str()).unwrap_or(".");
        std::process::exit(screencuta_lib::cli_self_test(dir));
    }
    screencuta_lib::run()
}
