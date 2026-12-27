// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // --self-test 只在 debug build 存在，release 移除
    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).map(|a| a.as_str()) == Some("--track-test") {
            let video = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let num = |i: usize| args.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            std::process::exit(screencuta_lib::cli_track_test(video, num(3), num(4), num(5), num(6), args.get(7).map(|s| s.as_str()).unwrap_or("face")));
        }
        if args.get(1).map(|a| a.as_str()) == Some("--whisper-test") {
            let dir = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let video = args.get(3).map(|s| s.as_str()).unwrap_or("");
            std::process::exit(screencuta_lib::cli_whisper_test(dir, video));
        }
        if args.get(1).map(|a| a.as_str()) == Some("--self-test") {
            let dir = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let record_secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(3);
            let pause_secs: u64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
            std::process::exit(screencuta_lib::cli_self_test(dir, record_secs, pause_secs));
        }
    }
    screencuta_lib::run()
}
