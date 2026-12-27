//! ffmpeg 偵測與呼叫。ScreenCutA 不打包 ffmpeg（授權見 README）：
//! 依序找 設定指定路徑 → 執行檔旁的 ffmpeg/ 子目錄或同目錄 →
//! 執行檔上層目錄（最多 4 層）的 ffmpeg/ 子目錄 → 系統 PATH。
//! 上層查找涵蓋開發佈局（exe 在 src-tauri/target/release/、ffmpeg/ 在專案根），
//! 只認 ffmpeg/ 子目錄且以 exe 位置為錨，不查 cwd（避免 binary planting）。

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::process::Stdio;

use crate::util;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegStatus {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub encoder: Option<String>,
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// 檔名是否像 ffmpeg（ffmpeg / ffmpeg.exe / ffmpeg-<suffix>）。
pub fn looks_like_ffmpeg(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    stem == "ffmpeg" || stem.starts_with("ffmpeg-") || stem.starts_with("ffmpeg_")
}

/// save_settings 用：空字串（自動偵測）或存在且檔名像 ffmpeg 才接受。
pub fn validate_configured_ffmpeg(configured: &str) -> Result<(), String> {
    let configured = configured.trim();
    if configured.is_empty() {
        return Ok(());
    }
    let path = Path::new(configured);
    if !looks_like_ffmpeg(path) {
        return Err("ffmpeg 路徑的檔名必須是 ffmpeg（或 ffmpeg.exe）".into());
    }
    if !path.is_file() {
        return Err(format!("ffmpeg 路徑不存在或不是檔案：{configured}"));
    }
    Ok(())
}

/// exe 上層目錄的 ffmpeg/ 候選（近到遠，最多 4 層）。
fn ancestor_ffmpeg_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    exe_dir
        .ancestors()
        .skip(1)
        .take(4)
        .map(|a| a.join("ffmpeg").join(exe_name("ffmpeg")))
        .collect()
}

fn candidates(configured: &str) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if !configured.trim().is_empty() && looks_like_ffmpeg(Path::new(configured.trim())) {
        list.push(PathBuf::from(configured.trim()));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            list.push(dir.join("ffmpeg").join(exe_name("ffmpeg")));
            list.push(dir.join(exe_name("ffmpeg")));
            list.extend(ancestor_ffmpeg_candidates(dir));
            // macOS .app：exe 在 Contents/MacOS/，也找 Contents/Resources 與 .app 同層
            #[cfg(target_os = "macos")]
            {
                if let Some(contents) = dir.parent() {
                    list.push(contents.join("Resources").join("ffmpeg").join("ffmpeg"));
                    list.push(contents.join("Resources").join("ffmpeg"));
                    if let Some(app_parent) = contents.parent().and_then(|a| a.parent()) {
                        list.push(app_parent.join("ffmpeg").join("ffmpeg"));
                        list.push(app_parent.join("ffmpeg"));
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        list.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        list.push(PathBuf::from("/usr/local/bin/ffmpeg"));
    }
    // Linux AppImage：APPIMAGE 指向 .AppImage 檔，找其同層目錄
    #[cfg(target_os = "linux")]
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        if let Some(dir) = Path::new(&appimage).parent() {
            list.push(dir.join("ffmpeg").join("ffmpeg"));
            list.push(dir.join("ffmpeg"));
        }
    }
    // 開發模式：專案根目錄的 ffmpeg/（scripts/download-ffmpeg.* 的落點）。
    // S6：cwd 候選只在 debug build 啟用，避免 release 從 cwd 載入被植入的 binary。
    #[cfg(debug_assertions)]
    if let Ok(cwd) = std::env::current_dir() {
        list.push(cwd.join("ffmpeg").join(exe_name("ffmpeg")));
    }
    if let Some(dir) = APP_FFMPEG_DIR.get() {
        list.push(dir.join(exe_name("ffmpeg")));
    }
    list.push(PathBuf::from(exe_name("ffmpeg")));
    list
}

static FIND_CACHE: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

/// 找到可執行的 ffmpeg 路徑（以 `-version` 能跑為準）。
/// 成功結果快取（依 configured 為 key、檔案仍存在才用），
/// 避免每次錄製/查狀態都 spawn 多個 -version 探測程序。
pub fn find_ffmpeg(configured: &str) -> Option<PathBuf> {
    {
        let cache = FIND_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((key, path)) = cache.as_ref() {
            if key == configured && path.exists() {
                return Some(path.clone());
            }
        }
    }
    for cand in candidates(configured) {
        let is_path = cand.components().count() > 1;
        if is_path && !cand.exists() {
            continue;
        }
        let ok = util::hidden_command(&cand)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            *FIND_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((configured.to_string(), cand.clone()));
            return Some(cand);
        }
    }
    None
}

static STATUS_CACHE: Mutex<Option<(String, Instant, FfmpegStatus)>> = Mutex::new(None);

/// ffmpeg_status 快取（30 秒），避免每次開設定頁都 spawn 多個程序。
pub fn status(configured: &str) -> FfmpegStatus {
    {
        let cache = STATUS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((key, at, value)) = cache.as_ref() {
            if key == configured && at.elapsed() < Duration::from_secs(30) {
                return value.clone();
            }
        }
    }
    let value = status_uncached(configured);
    *STATUS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((configured.to_string(), Instant::now(), value.clone()));
    value
}

fn status_uncached(configured: &str) -> FfmpegStatus {
    match find_ffmpeg(configured) {
        Some(path) => {
            let version = util::hidden_command(&path)
                .arg("-version")
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(|l| l.trim().to_string())
                });
            let encoder = encoder_for(&path).to_string();
            FfmpegStatus {
                found: true,
                path: Some(path.to_string_lossy().into_owned()),
                version,
                encoder: Some(encoder),
            }
        }
        None => FfmpegStatus {
            found: false,
            path: None,
            version: None,
            encoder: None,
        },
    }
}

static ENCODER_CACHE: Mutex<Option<(PathBuf, &'static str)>> = Mutex::new(None);

pub fn encoder_for(ffmpeg: &PathBuf) -> &'static str {
    {
        let cache = ENCODER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((path, encoder)) = cache.as_ref() {
            if path == ffmpeg {
                return encoder;
            }
        }
    }
    let encoder = encoder_for_uncached(ffmpeg);
    *ENCODER_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((ffmpeg.clone(), encoder));
    encoder
}

fn encoder_for_uncached(ffmpeg: &PathBuf) -> &'static str {
    let out = util::hidden_command(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    util::pick_encoder(&out)
}

/// ffprobe 路徑：與 ffmpeg 同目錄優先，否則 PATH。
pub fn find_ffprobe(ffmpeg: &PathBuf) -> PathBuf {
    if let Some(dir) = ffmpeg.parent() {
        let sibling = dir.join(exe_name("ffprobe"));
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(exe_name("ffprobe"))
}

/// 驗證 ffmpeg 輸入檔：擋 URL/協定/選項字串，canonicalize 後必須是檔案
/// 且副檔名在白名單。回傳 canonical 路徑（之後一律用它，避免 TOCTOU 換檔）。
pub fn validate_input_file(path: &str, allowed_exts: &[&str]) -> Result<PathBuf, String> {
    if !util::ffmpeg_input_string_ok(path) {
        return Err("不接受 URL 或協定形式的輸入路徑".into());
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| format!("輸入檔案不存在：{path}"))?;
    // symlink/掛載指向 UNC 網路路徑也拒（canonical 後檢查）
    if util::is_unc_path(&canonical.to_string_lossy()) {
        return Err("不接受 UNC 網路路徑".into());
    }
    if !canonical.is_file() {
        return Err("輸入路徑不是檔案".into());
    }
    if !util::extension_allowed(&canonical, allowed_exts) {
        return Err(format!(
            "不支援的檔案類型（允許：{}）",
            allowed_exts.join(", ")
        ));
    }
    Ok(util::strip_verbatim_prefix(canonical))
}

/// 輸出不可與輸入相同（canonical 比對；輸出尚不存在時比對 parent canonical + 檔名）。
pub fn ensure_output_differs(input: &Path, output: &Path) -> Result<(), String> {
    let input_c = std::fs::canonicalize(input).unwrap_or_else(|_| input.to_path_buf());
    let output_c = match std::fs::canonicalize(output) {
        Ok(p) => p,
        Err(_) => {
            let parent = output.parent().unwrap_or_else(|| Path::new("."));
            let parent_c = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            match output.file_name() {
                Some(name) => parent_c.join(name),
                None => parent_c,
            }
        }
    };
    if input_c == output_c {
        return Err("輸出路徑不可與輸入相同".into());
    }
    Ok(())
}

pub fn run(ffmpeg: &PathBuf, args: &[String]) -> Result<(), String> {
    // 統一加 -nostats -loglevel error（args 已有則不重複）
    let mut full: Vec<String> = Vec::new();
    if !args.iter().any(|a| a == "-nostats") {
        full.push("-nostats".into());
    }
    if !args.iter().any(|a| a == "-loglevel") {
        full.extend(["-loglevel".into(), "error".into()]);
    }
    // 每個檔案輸入加 protocol/format whitelist（擋協定/concat 參照）
    full.extend(util::with_ffmpeg_input_whitelists(args));
    let output = util::hidden_command(ffmpeg)
        .args(&full)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("無法執行 ffmpeg：{e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = stderr.lines().rev().take(6).collect();
        Err(format!(
            "ffmpeg 失敗（{}）：{}",
            output.status,
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub codec: Option<String>,
    /// 是否有音軌（剪輯拼接 filter 分支、波形顯示用）
    pub has_audio: bool,
    /// 影格率（r_frame_rate 解析；未知 0，前端逐幀步進 fallback 30）
    pub fps: f64,
    /// 整檔位元率 bps（format.bit_rate；未知 0，匯出大小估計用）
    pub bitrate_bps: u64,
    pub file_size_bytes: u64,
}

/// "30000/1001" 形式影格率 → f64；異常回 0。
pub fn parse_frame_rate(s: &str) -> f64 {
    let mut parts = s.split('/');
    let num: f64 = parts.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0.0);
    let den: f64 = parts.next().and_then(|v| v.trim().parse().ok()).unwrap_or(1.0);
    if den <= 0.0 || num <= 0.0 || !num.is_finite() || !den.is_finite() {
        return 0.0;
    }
    let fps = num / den;
    if fps.is_finite() && fps > 0.0 && fps <= 1000.0 {
        fps
    } else {
        0.0
    }
}

pub fn probe(ffmpeg: &PathBuf, path: &str) -> Result<VideoInfo, String> {
    if !util::ffmpeg_input_string_ok(path) {
        return Err("不接受 URL 或協定形式的輸入路徑".into());
    }
    let ffprobe = find_ffprobe(ffmpeg);
    let output = util::hidden_command(&ffprobe)
        .args([
            "-v",
            "quiet",
            "-protocol_whitelist",
            util::FFMPEG_PROTOCOL_WHITELIST,
            "-format_whitelist",
            util::FFMPEG_FORMAT_WHITELIST,
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            path,
        ])
        .output()
        .map_err(|e| format!("無法執行 ffprobe：{e}"))?;
    if !output.status.success() {
        return Err("ffprobe 讀取影片失敗".into());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let duration = json["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let stream = json["streams"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|s| s["codec_type"].as_str() == Some("video"))
        })
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let has_audio = json["streams"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .any(|s| s["codec_type"].as_str() == Some("audio"))
        })
        .unwrap_or(false);
    let fps = stream["r_frame_rate"]
        .as_str()
        .map(parse_frame_rate)
        .filter(|f| *f > 0.0)
        .or_else(|| stream["avg_frame_rate"].as_str().map(parse_frame_rate))
        .unwrap_or(0.0);
    let bitrate_bps = json["format"]["bit_rate"]
        .as_str()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let file_size_bytes = json["format"]["size"]
        .as_str()
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| std::fs::metadata(path).map(|m| m.len()).ok())
        .unwrap_or(0);
    Ok(VideoInfo {
        duration_secs: duration,
        width: stream["width"].as_u64().unwrap_or(0) as u32,
        height: stream["height"].as_u64().unwrap_or(0) as u32,
        codec: stream["codec_name"].as_str().map(|s| s.to_string()),
        has_audio,
        fps,
        bitrate_bps,
        file_size_bytes,
    })
}

/// 執行 ffmpeg 並擷取 stdout 位元組（波形 PCM 用），上限 cap bytes，
/// 超過即截斷（峰值計算不受影響太多，避免長影片吃爆記憶體）。
pub fn run_capture_stdout(
    ffmpeg: &PathBuf,
    args: &[String],
    cap: usize,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut child = util::hidden_command(ffmpeg)
        .args(util::with_ffmpeg_input_whitelists(args))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("無法執行 ffmpeg：{e}"))?;
    let mut buf = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let mut chunk = [0u8; 65536];
        loop {
            match out.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if buf.len() < cap {
                        let take = n.min(cap - buf.len());
                        buf.extend_from_slice(&chunk[..take]);
                    }
                    // 超過 cap 仍繼續讀完，避免 ffmpeg 寫管線阻塞
                }
                Err(_) => break,
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() || !buf.is_empty() {
        Ok(buf)
    } else {
        Err("ffmpeg 擷取音訊失敗".into())
    }
}

/// 時間軸縮圖軌：等間隔抽 count 張 160px 寬 JPEG 到 dir/thumb-%03d.jpg。
/// 回傳實際產生的檔案路徑（依序）。duration 未知時用 fps=1 抽前 count 張。
pub fn extract_timeline_thumbs(
    ffmpeg: &PathBuf,
    input: &Path,
    dir: &Path,
    count: u32,
    duration_secs: f64,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let count = util::clamp_thumb_count(count);
    // fps filter 間隔：duration/count 秒一張；首張在 t≈0
    let fps_expr = if duration_secs > 0.0 && duration_secs.is_finite() {
        format!("fps={:.6}", count as f64 / duration_secs)
    } else {
        "fps=1".to_string()
    };
    let pattern = dir.join("thumb-%03d.jpg");
    let args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-vf".into(),
        format!("{fps_expr},scale=160:-2"),
        "-frames:v".into(),
        count.to_string(),
        "-q:v".into(),
        "5".into(),
        pattern.to_string_lossy().into_owned(),
    ];
    run(ffmpeg, &args)?;
    let mut out = Vec::new();
    for i in 1..=count {
        let f = dir.join(format!("thumb-{i:03}.jpg"));
        if f.is_file() {
            out.push(f);
        }
    }
    if out.is_empty() {
        return Err("時間軸縮圖產生失敗".into());
    }
    Ok(out)
}

/// 音訊波形峰值：ffmpeg 解碼音軌為單聲道 f32le PCM（降採樣封頂），
/// 算 buckets 個峰值。無音軌/失敗回空 Vec（前端不畫波形，不報錯擋剪輯）。
pub fn extract_waveform_peaks(
    ffmpeg: &PathBuf,
    input: &Path,
    duration_secs: f64,
    buckets: usize,
) -> Vec<f32> {
    let rate = util::waveform_sample_rate(duration_secs);
    let args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:a:0".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        rate.to_string(),
        "-f".into(),
        "f32le".into(),
        "-".into(),
    ];
    // cap：約 200 萬樣本 * 4 bytes + 餘裕
    match run_capture_stdout(ffmpeg, &args, 12 * 1024 * 1024) {
        Ok(bytes) => util::peaks_from_pcm_f32le(&bytes, buckets),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_assets_pinned() {
        // 支援平台：資產 URL 為 https、SHA-256 pin 為 64 hex
        if let Ok(assets) = download_assets() {
            assert!(!assets.is_empty());
            for a in &assets {
                assert!(a.url.starts_with("https://"), "{}", a.url);
                assert_eq!(a.sha256.len(), 64);
                assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            }
        }
    }

    #[test]
    fn sha256_file_known_vector() {
        let dir = std::env::temp_dir().join(format!("screencuta-sha-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("abc.bin");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn looks_like_ffmpeg_names() {
        assert!(looks_like_ffmpeg(Path::new("/usr/bin/ffmpeg")));
        #[cfg(windows)]
        assert!(looks_like_ffmpeg(Path::new("C:\\tools\\ffmpeg.exe")));
        assert!(looks_like_ffmpeg(Path::new("/opt/ffmpeg-7.1")));
        assert!(!looks_like_ffmpeg(Path::new("/tmp/evil.exe")));
        assert!(!looks_like_ffmpeg(Path::new("/tmp/notffmpeg")));
    }

    #[test]
    fn ancestor_candidates_reach_project_root() {
        // 開發佈局：exe 在 <root>/src-tauri/target/release/，ffmpeg/ 在 <root>/
        let exe_dir = Path::new("/proj/src-tauri/target/release");
        let cands = ancestor_ffmpeg_candidates(exe_dir);
        assert_eq!(cands.len(), 4);
        assert_eq!(cands[2], Path::new("/proj").join("ffmpeg").join(exe_name("ffmpeg")));
        // 只認 ffmpeg/ 子目錄，不產出裸 ffmpeg 候選
        assert!(cands.iter().all(|c| c.parent().unwrap().file_name().unwrap() == "ffmpeg"));
    }

    #[test]
    fn validate_configured_ffmpeg_cases() {
        assert!(validate_configured_ffmpeg("").is_ok());
        assert!(validate_configured_ffmpeg("/nonexistent/ffmpeg").is_err());
        assert!(validate_configured_ffmpeg("/tmp/evil").is_err());
        let dir = std::env::temp_dir().join(format!("screencuta-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("ffmpeg");
        std::fs::write(&fake, b"x").unwrap();
        assert!(validate_configured_ffmpeg(&fake.to_string_lossy()).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_input_and_output_guard() {
        assert!(validate_input_file("https://example.com/a.mp4", &["mp4"]).is_err());
        assert!(validate_input_file(r"\\server\share\a.mp4", &["mp4"]).is_err());
        assert!(validate_input_file("//server/share/a.mp4", &["mp4"]).is_err());
        assert!(validate_input_file("-i", &["mp4"]).is_err());
        let dir = std::env::temp_dir().join(format!("screencuta-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("a.mp4");
        std::fs::write(&input, b"x").unwrap();
        assert!(validate_input_file(&input.to_string_lossy(), &["mp4"]).is_ok());
        assert!(validate_input_file(&input.to_string_lossy(), &["png"]).is_err());
        assert!(ensure_output_differs(&input, &input).is_err());
        assert!(ensure_output_differs(&input, &dir.join("b.mp4")).is_ok());
        // 輸出經由 ./ 指向同一檔也要擋
        assert!(ensure_output_differs(&input, &dir.join("./a.mp4")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn frame_rate_parse() {
        assert!((parse_frame_rate("30000/1001") - 29.97).abs() < 0.01);
        assert_eq!(parse_frame_rate("30/1"), 30.0);
        assert_eq!(parse_frame_rate("0/0"), 0.0);
        assert_eq!(parse_frame_rate("garbage"), 0.0);
        assert_eq!(parse_frame_rate(""), 0.0);
    }

}

// ---- 一鍵下載 ffmpeg（設定頁紅字 link）----
// ScreenCutA 不打包/散布 ffmpeg（LGPL/GPL 授權，見 README）；使用者點擊後
// 才自行下載固定版本，SHA-256 pin 驗證通過才安裝（fail-closed，與
// scripts/download-ffmpeg.* 同來源同 pin，更新時一起改）。
// 下載用系統 curl（Windows 10+/macOS/Linux 內建），解壓用系統 tar，
// 不引入 HTTP/TLS 依賴；進度以檔案大小輪詢回報。

use std::io::Read as _;
use std::sync::OnceLock;

static APP_FFMPEG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// app 資料目錄下的 ffmpeg 安裝目錄（setup 時設定，偵測候選之一）。
pub fn set_app_ffmpeg_dir(dir: PathBuf) {
    let _ = APP_FFMPEG_DIR.set(dir);
}

pub fn clear_caches() {
    *FIND_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *STATUS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *ENCODER_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    /// download | verify | extract | install | done
    pub stage: String,
    /// 0-100（總進度；下載段佔 0-80）
    pub percent: u32,
    pub downloaded: u64,
    pub total: u64,
}

struct Asset {
    url: String,
    sha256: &'static str,
    file_name: &'static str,
}

fn download_assets() -> Result<Vec<Asset>, String> {
    const TAG: &str = "autobuild-2026-11-30-12-45";
    const VER: &str = "n8.1.3-1018-g945159fc5b";
    let btbn = |asset: &str, sha256: &'static str, file_name: &'static str| Asset {
        url: format!("https://github.com/BtbN/FFmpeg-Builds/releases/download/{TAG}/{asset}"),
        sha256,
        file_name,
    };
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        Ok(vec![btbn(
            &format!("ffmpeg-{VER}-win64-lgpl-8.1.zip"),
            "a38f0e8a61686838186ac51e7b81afe3e23a5950b5e9346b38114689da8e02bc",
            "ffmpeg.zip",
        )])
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok(vec![btbn(
            &format!("ffmpeg-{VER}-linux64-lgpl-8.1.tar.xz"),
            "254dbd9798cfd2248168239121a3385f06c6d41919051ebe11a5317c2ac2af5e",
            "ffmpeg.tar.xz",
        )])
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Ok(vec![btbn(
            &format!("ffmpeg-{VER}-linuxarm64-lgpl-8.1.tar.xz"),
            "7bb6b61d7b6883f65ad77a674872e2884cbac6de4537bea9d7c99c99642c207c",
            "ffmpeg.tar.xz",
        )])
    }
    #[cfg(target_os = "macos")]
    {
        // evermeet.cx 靜態 build（x86_64 + GPL，Apple Silicon 以 Rosetta 2 執行；
        // 原生 arm64 請用 Homebrew 並在設定指定路徑，見 README）
        Ok(vec![
            Asset {
                url: "https://evermeet.cx/ffmpeg/ffmpeg-9.0.zip".into(),
                sha256: "b1bd0cbaa0c889a08589dc1d14e4a08eebf425b8726c31a7e270e08552d0f271",
                file_name: "ffmpeg.zip",
            },
            Asset {
                url: "https://evermeet.cx/ffmpeg/ffprobe-9.0.zip".into(),
                sha256: "66a5102de63ce1c6a203d05a463ac836100eba9403d16968674366de17452da6",
                file_name: "ffprobe.zip",
            },
        ])
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        target_os = "macos"
    )))]
    {
        Err("此平台/架構不支援一鍵下載，請手動安裝 ffmpeg 並在設定指定路徑".into())
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::Digest as _;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn curl_total_bytes(url: &str) -> u64 {
    let out = util::hidden_command(exe_name("curl"))
        .args(["-sIL", "--max-time", "20", url])
        .output();
    let Ok(out) = out else { return 0 };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-length") {
                v.trim().parse::<u64>().ok()
            } else {
                None
            }
        })
        .last()
        .unwrap_or(0)
}

fn find_in_tree(root: &Path, file_name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().map(|n| n == file_name).unwrap_or(false) {
                return Some(path);
            }
        }
    }
    None
}

/// 下載並安裝 ffmpeg+ffprobe 到 dest_dir，回傳 ffmpeg 路徑。
/// progress 回呼在下載執行緒呼叫（stage/percent）。
pub fn download_and_install(
    dest_dir: &Path,
    progress: &(dyn Fn(DownloadProgress) + Send + Sync),
) -> Result<PathBuf, String> {
    let assets = download_assets()?;
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let tmp = dest_dir.join(format!(
        ".download-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = download_and_install_inner(dest_dir, &tmp, &assets, progress);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

fn download_and_install_inner(
    dest_dir: &Path,
    tmp: &Path,
    assets: &[Asset],
    progress: &(dyn Fn(DownloadProgress) + Send + Sync),
) -> Result<PathBuf, String> {
    let total_all: u64 = assets.iter().map(|a| curl_total_bytes(&a.url)).sum();
    let mut downloaded_base: u64 = 0;
    let mut archives = Vec::new();
    for asset in assets {
        let archive = tmp.join(asset.file_name);
        let mut child = util::hidden_command(exe_name("curl"))
            .args([
                "-fL",
                "--retry",
                "3",
                "--connect-timeout",
                "20",
                "-o",
                &archive.to_string_lossy(),
                &asset.url,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("無法啟動 curl 下載：{e}"))?;
        loop {
            let size = std::fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
            let downloaded = downloaded_base + size;
            let percent = if total_all > 0 {
                ((downloaded.min(total_all) as f64 / total_all as f64) * 80.0) as u32
            } else {
                0
            };
            progress(DownloadProgress {
                stage: "download".into(),
                percent,
                downloaded,
                total: total_all,
            });
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(status) => {
                    if !status.success() {
                        return Err(format!(
                            "下載失敗（curl 結束碼 {}），請檢查網路後重試",
                            status.code().unwrap_or(-1)
                        ));
                    }
                    break;
                }
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        downloaded_base += std::fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
        progress(DownloadProgress {
            stage: "verify".into(),
            percent: 85,
            downloaded: downloaded_base,
            total: total_all,
        });
        let actual = sha256_file(&archive)?;
        if actual != asset.sha256 {
            return Err(format!(
                "SHA-256 不符，拒絕安裝。預期：{} 實際：{actual}（檔案可能損毀或上游已更換，請勿手動略過）",
                asset.sha256
            ));
        }
        archives.push(archive);
    }

    progress(DownloadProgress {
        stage: "extract".into(),
        percent: 92,
        downloaded: downloaded_base,
        total: total_all,
    });
    let extract = tmp.join("extract");
    std::fs::create_dir_all(&extract).map_err(|e| e.to_string())?;
    for archive in &archives {
        let status = util::hidden_command(exe_name("tar"))
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&extract)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("無法啟動 tar 解壓：{e}"))?;
        if !status.success() {
            return Err("解壓失敗，下載內容可能損毀".into());
        }
    }

    progress(DownloadProgress {
        stage: "install".into(),
        percent: 97,
        downloaded: downloaded_base,
        total: total_all,
    });
    for name in ["ffmpeg", "ffprobe"] {
        let file_name = exe_name(name);
        let src = find_in_tree(&extract, &file_name)
            .ok_or_else(|| format!("下載內容中找不到 {file_name}"))?;
        let dst = dest_dir.join(&file_name);
        std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
        }
        let ok = util::hidden_command(&dst)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return Err(format!("安裝後 {file_name} 無法執行"));
        }
    }
    clear_caches();
    progress(DownloadProgress {
        stage: "done".into(),
        percent: 100,
        downloaded: downloaded_base,
        total: total_all,
    });
    Ok(dest_dir.join(exe_name("ffmpeg")))
}
