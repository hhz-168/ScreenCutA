//! Whisper 自動字幕（v0.21.0）：whisper.cpp CLI + small 量化模型（ggml-small-q5_1）。
//! 比照 ffmpeg 機制：不打包引擎/模型，使用者同意後才下載固定版本，
//! SHA-256 pin 驗證通過才安裝（fail-closed），落點 app 資料目錄 whisper/。
//! 引擎：Windows/Linux 用上游 b-tag 官方資產；macOS 上游無 CLI 資產，
//! 偵測 PATH/Homebrew 的 whisper-cli，沒有時明示 brew install whisper-cpp。
//! 模型：Hugging Face ggerganov/whisper.cpp 官方 ggml-small-q5_1.bin（約 190MB）。
//! 辨識全程本機離線：ffmpeg 抽 16kHz mono wav → whisper-cli --output-json 解析段落。

use serde::Serialize;
use std::io::{BufRead, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::ffmpeg;
use crate::util;

/// 上游引擎版本（b-tag；v-tag 只有原始碼無 CLI 資產）。更新時連同下方 SHA 一起改。
pub const ENGINE_TAG: &str = "b5907";
pub const MODEL_FILE: &str = "ggml-small-q5_1.bin";
pub const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin";
pub const MODEL_SHA256: &str =
    "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
pub const MODEL_SIZE: u64 = 190_085_487;

static APP_WHISPER_DIR: OnceLock<PathBuf> = OnceLock::new();

/// app 資料目錄下的 whisper 安裝目錄（setup 時設定，偵測候選之一）。
pub fn set_app_whisper_dir(dir: PathBuf) {
    let _ = APP_WHISPER_DIR.set(dir);
}


fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// 同時只允許一個下載/辨識作業；取消旗標由 cancel_whisper 設定，
/// 下載輪詢與辨識子程序監看都會檢查並終止子程序。
static BUSY: Mutex<bool> = Mutex::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn request_cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

fn cancelled() -> bool {
    CANCEL.load(Ordering::SeqCst)
}

struct BusyGuard;
impl BusyGuard {
    fn acquire() -> Result<Self, String> {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if *busy {
            return Err("Whisper 作業進行中，請等它完成或先取消".into());
        }
        *busy = true;
        CANCEL.store(false, Ordering::SeqCst);
        Ok(BusyGuard)
    }
}
impl Drop for BusyGuard {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
}

struct EngineAsset {
    url: String,
    sha256: &'static str,
    file_name: &'static str,
    size: u64,
}

/// 本平台可下載的引擎資產；macOS/其他架構回 None（走系統安裝偵測）。
fn engine_asset() -> Option<EngineAsset> {
    let mk = |asset: &str, sha256: &'static str, file_name: &'static str, size: u64| {
        Some(EngineAsset {
            url: format!(
                "https://github.com/ggml-org/whisper.cpp/releases/download/{ENGINE_TAG}/{asset}"
            ),
            sha256,
            file_name,
            size,
        })
    };
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        mk(
            "whisper-bin-x64.zip",
            "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
            "whisper-engine.zip",
            9_168_428,
        )
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        mk(
            "whisper-bin-ubuntu-x64.tar.gz",
            "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
            "whisper-engine.tar.gz",
            10_413_708,
        )
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        mk(
            "whisper-bin-ubuntu-arm64.tar.gz",
            "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef",
            "whisper-engine.tar.gz",
            4_623_550,
        )
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64")
    )))]
    {
        None
    }
}

/// whisper-cli 是否可執行（--version 成功）。
fn engine_runs(path: &Path) -> bool {
    util::hidden_command(path)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn engine_candidates(dir: &Path) -> Vec<PathBuf> {
    let mut list = vec![dir.join(exe_name("whisper-cli"))];
    #[cfg(target_os = "macos")]
    {
        list.push(PathBuf::from("/opt/homebrew/bin/whisper-cli"));
        list.push(PathBuf::from("/usr/local/bin/whisper-cli"));
    }
    list.push(PathBuf::from(exe_name("whisper-cli"))); // PATH
    list
}

/// 找到可執行的 whisper-cli（app 目錄優先，其次 Homebrew/PATH）。
pub fn find_engine(dir: &Path) -> Option<PathBuf> {
    for cand in engine_candidates(dir) {
        let is_path = cand.components().count() > 1;
        if is_path && !cand.is_file() {
            continue;
        }
        if engine_runs(&cand) {
            return Some(cand);
        }
    }
    None
}

pub fn model_path(dir: &Path) -> PathBuf {
    dir.join(MODEL_FILE)
}

/// 模型就緒 = 檔案存在且大小正確（下載中斷的半成品不算；完整 SHA 在下載時已驗）。
fn model_ready(dir: &Path) -> bool {
    std::fs::metadata(model_path(dir))
        .map(|m| m.len() == MODEL_SIZE)
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperStatus {
    pub engine_ready: bool,
    pub engine_path: Option<String>,
    /// 本平台可否一鍵下載引擎（macOS 為 false，需 brew 安裝）
    pub engine_downloadable: bool,
    pub model_ready: bool,
    pub model_path: Option<String>,
    /// 尚缺部分合計下載量 bytes（前端確認對話框顯示）
    pub download_bytes: u64,
    /// 引擎不可下載且未安裝時的指引（macOS brew 等）
    pub hint: Option<String>,
}

pub fn status(dir: &Path) -> WhisperStatus {
    let engine = find_engine(dir);
    let asset = engine_asset();
    let model_ok = model_ready(dir);
    let mut download_bytes = 0u64;
    if engine.is_none() {
        if let Some(a) = &asset {
            download_bytes += a.size;
        }
    }
    if !model_ok {
        download_bytes += MODEL_SIZE;
    }
    let hint = if engine.is_none() && asset.is_none() {
        #[cfg(target_os = "macos")]
        {
            Some(
                "macOS 上游沒有 whisper.cpp CLI 下載包，請先用 Homebrew 安裝引擎：brew install whisper-cpp（模型仍可由 ScreenCutA 下載）"
                    .to_string(),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Some(
                "此平台/架構不支援一鍵下載 Whisper 引擎，請自行安裝 whisper.cpp 的 whisper-cli 並確保在 PATH 中（模型仍可由 ScreenCutA 下載）"
                    .to_string(),
            )
        }
    } else {
        None
    };
    WhisperStatus {
        engine_ready: engine.is_some(),
        engine_path: engine.map(|p| p.to_string_lossy().into_owned()),
        engine_downloadable: asset.is_some(),
        model_ready: model_ok,
        model_path: model_ok.then(|| model_path(dir).to_string_lossy().into_owned()),
        download_bytes,
        hint,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperDownloadProgress {
    /// download | verify | extract | install | done
    pub stage: String,
    /// engine | model | ""（verify/extract/install 段）
    pub part: String,
    /// 0-100 總進度（下載段佔 0-90，依 bytes 加權）
    pub percent: u32,
    pub downloaded: u64,
    pub total: u64,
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

/// curl 下載單檔（進度輪詢檔案大小；取消時 kill 子程序）。
/// on_size 回報目前已下載 bytes。
fn curl_download(
    url: &str,
    dest: &Path,
    on_size: &dyn Fn(u64),
) -> Result<(), String> {
    let mut child = util::hidden_command(exe_name("curl"))
        .args([
            "-fL",
            "--retry",
            "3",
            "--connect-timeout",
            "20",
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法啟動 curl 下載：{e}"))?;
    loop {
        on_size(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("已取消下載".into());
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => {
                if s.success() {
                    on_size(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
                    return Ok(());
                }
                return Err(format!(
                    "下載失敗（curl 結束碼 {}），請檢查網路後重試",
                    s.code().unwrap_or(-1)
                ));
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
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

/// 引擎安裝要複製的檔案：whisper-cli 本體 + 同目錄動態函式庫
/// （Windows *.dll；Linux lib*.so*，含 symlink）+ LICENSE。
/// 其餘 test/bench/server 等工具不複製。
fn is_engine_file(name: &str) -> bool {
    name == exe_name("whisper-cli")
        || name == "LICENSE"
        || (cfg!(windows) && name.to_lowercase().ends_with(".dll"))
        || (cfg!(target_os = "linux") && name.starts_with("lib") && name.contains(".so"))
        || (cfg!(target_os = "macos") && name.starts_with("lib") && name.ends_with(".dylib"))
}

fn copy_engine_dir(src_dir: &Path, dest_dir: &Path) -> Result<(), String> {
    let mut copied_cli = false;
    for entry in std::fs::read_dir(src_dir).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_engine_file(&name) {
            continue;
        }
        let src = entry.path();
        let dst = dest_dir.join(&name);
        let meta = std::fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&src).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(&dst);
                std::os::unix::fs::symlink(&target, &dst).map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            {
                std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
            }
        } else if meta.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
            }
        } else {
            continue;
        }
        if name == exe_name("whisper-cli") {
            copied_cli = true;
        }
    }
    if !copied_cli {
        return Err("下載內容中找不到 whisper-cli".into());
    }
    Ok(())
}

/// 下載尚缺的引擎/模型並安裝到 dest_dir（已就緒的部分跳過）。
/// macOS 引擎不可下載時只下載模型，引擎仍缺會在回傳狀態中明示（不假裝就緒）。
pub fn download_and_install(
    dest_dir: &Path,
    progress: &(dyn Fn(WhisperDownloadProgress) + Send + Sync),
) -> Result<WhisperStatus, String> {
    let _guard = BusyGuard::acquire()?;
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let asset = engine_asset();
    let need_engine = find_engine(dest_dir).is_none() && asset.is_some();
    let need_model = !model_ready(dest_dir);
    let total: u64 = (if need_engine { asset.as_ref().unwrap().size } else { 0 })
        + (if need_model { MODEL_SIZE } else { 0 });
    let emit = |stage: &str, part: &str, percent: u32, downloaded: u64| {
        progress(WhisperDownloadProgress {
            stage: stage.into(),
            part: part.into(),
            percent,
            downloaded,
            total,
        });
    };
    if total == 0 {
        emit("done", "", 100, 0);
        return Ok(status(dest_dir));
    }
    let tmp = dest_dir.join(format!(
        ".download-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = download_inner(dest_dir, &tmp, need_engine, need_model, total, &emit);
    let _ = std::fs::remove_dir_all(&tmp);
    result?;
    emit("done", "", 100, total);
    Ok(status(dest_dir))
}

fn download_inner(
    dest_dir: &Path,
    tmp: &Path,
    need_engine: bool,
    need_model: bool,
    total: u64,
    emit: &dyn Fn(&str, &str, u32, u64),
) -> Result<(), String> {
    let pct = |downloaded: u64| -> u32 {
        if total > 0 {
            ((downloaded.min(total) as f64 / total as f64) * 90.0) as u32
        } else {
            0
        }
    };
    let mut base: u64 = 0;

    // 1) 引擎壓縮包
    let mut engine_archive: Option<PathBuf> = None;
    if need_engine {
        let asset = engine_asset().expect("need_engine implies asset");
        let archive = tmp.join(asset.file_name);
        curl_download(&asset.url, &archive, &|size| {
            emit("download", "engine", pct(base + size), base + size);
        })?;
        emit("verify", "engine", 92, base + asset.size);
        let actual = sha256_file(&archive)?;
        if actual != asset.sha256 {
            return Err(format!(
                "Whisper 引擎 SHA-256 不符，拒絕安裝。預期：{} 實際：{actual}（檔案可能損毀或上游已更換，請勿手動略過）",
                asset.sha256
            ));
        }
        base += std::fs::metadata(&archive).map(|m| m.len()).unwrap_or(asset.size);
        engine_archive = Some(archive);
    }

    // 2) 模型
    let mut model_tmp: Option<PathBuf> = None;
    if need_model {
        let file = tmp.join(MODEL_FILE);
        curl_download(MODEL_URL, &file, &|size| {
            emit("download", "model", pct(base + size), base + size);
        })?;
        emit("verify", "model", 92, base + MODEL_SIZE);
        let actual = sha256_file(&file)?;
        if actual != MODEL_SHA256 {
            return Err(format!(
                "Whisper 模型 SHA-256 不符，拒絕安裝。預期：{MODEL_SHA256} 實際：{actual}（檔案可能損毀或上游已更換，請勿手動略過）"
            ));
        }
        base += MODEL_SIZE;
        model_tmp = Some(file);
    }

    // 3) 解壓 + 安裝
    if let Some(archive) = engine_archive {
        emit("extract", "engine", 95, base);
        let extract = tmp.join("extract");
        std::fs::create_dir_all(&extract).map_err(|e| e.to_string())?;
        let s = util::hidden_command(exe_name("tar"))
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&extract)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("無法啟動 tar 解壓：{e}"))?;
        if !s.success() {
            return Err("Whisper 引擎解壓失敗，下載內容可能損毀".into());
        }
        emit("install", "engine", 98, base);
        let cli = find_in_tree(&extract, &exe_name("whisper-cli"))
            .ok_or("下載內容中找不到 whisper-cli")?;
        let src_dir = cli.parent().ok_or("whisper-cli 路徑異常")?;
        copy_engine_dir(src_dir, dest_dir)?;
        let installed = dest_dir.join(exe_name("whisper-cli"));
        if !engine_runs(&installed) {
            return Err("安裝後 whisper-cli 無法執行（可能缺系統函式庫）".into());
        }
    }
    if let Some(file) = model_tmp {
        emit("install", "model", 98, base);
        let dst = model_path(dest_dir);
        // 同目錄樹內 rename；失敗退回 copy
        if std::fs::rename(&file, &dst).is_err() {
            std::fs::copy(&file, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// ---------- 辨識 ----------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeResult {
    pub segments: Vec<SubtitleSegment>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeProgress {
    /// extract | transcribe | done
    pub stage: String,
    pub percent: u32,
}

/// 段落正規化：去空白/空段、排序、end<=start 補 0.4s、重疊時前段 end 收至後段 start。
pub fn normalize_segments(mut segs: Vec<SubtitleSegment>) -> Vec<SubtitleSegment> {
    for s in &mut segs {
        s.text = s.text.trim().to_string();
        if !s.start.is_finite() || s.start < 0.0 {
            s.start = 0.0;
        }
        if !s.end.is_finite() || s.end <= s.start {
            s.end = s.start + 0.4;
        }
    }
    segs.retain(|s| !s.text.is_empty());
    segs.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    for i in 0..segs.len().saturating_sub(1) {
        if segs[i].end > segs[i + 1].start {
            segs[i].end = segs[i + 1].start.max(segs[i].start + 0.1);
        }
    }
    segs
}

/// whisper-cli --output-json 解析（offsets 毫秒）。
pub fn parse_whisper_json(text: &str) -> Result<TranscribeResult, String> {
    let json: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Whisper 輸出解析失敗：{e}"))?;
    let language = json["result"]["language"]
        .as_str()
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());
    let mut segments = Vec::new();
    if let Some(arr) = json["transcription"].as_array() {
        for item in arr {
            let from = item["offsets"]["from"].as_f64().unwrap_or(0.0) / 1000.0;
            let to = item["offsets"]["to"].as_f64().unwrap_or(0.0) / 1000.0;
            let text = item["text"].as_str().unwrap_or("").to_string();
            segments.push(SubtitleSegment { start: from, end: to, text });
        }
    }
    Ok(TranscribeResult {
        segments: normalize_segments(segments),
        language,
    })
}

fn parse_srt_time(s: &str) -> Option<f64> {
    // HH:MM:SS,mmm（也接受 MM:SS,mmm 與 . 分隔）
    let s = s.trim().replace('.', ",");
    let (hms, ms) = s.split_once(',')?;
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, sec) = match parts.len() {
        3 => (parts[0], parts[1], parts[2]),
        2 => ("0", parts[0], parts[1]),
        _ => return None,
    };
    Some(
        h.parse::<f64>().ok()? * 3600.0
            + m.parse::<f64>().ok()? * 60.0
            + sec.parse::<f64>().ok()?
            + ms.parse::<f64>().ok()? / 1000.0,
    )
}

/// SRT 解析（供未來匯入/測試；容忍 BOM、CRLF、序號缺失）。
#[allow(dead_code)]
pub fn parse_srt(text: &str) -> Vec<SubtitleSegment> {
    let text = text.trim_start_matches('\u{feff}');
    let mut segments = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((from, to)) = lines[ti].split_once("-->") else {
            continue;
        };
        let (Some(start), Some(end)) = (parse_srt_time(from), parse_srt_time(to)) else {
            continue;
        };
        let body = lines[ti + 1..].join("\n");
        segments.push(SubtitleSegment { start, end, text: body });
    }
    normalize_segments(segments)
}

/// whisper-cli stderr 進度行解析：`whisper_print_progress_callback: progress = 42%`
pub fn parse_progress_line(line: &str) -> Option<u32> {
    let idx = line.find("progress =")?;
    let rest = line[idx + "progress =".len()..].trim();
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse::<u32>().ok().map(|v| v.min(100))
}

fn transcribe_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
}

/// 辨識影片音軌：ffmpeg 抽 16kHz mono wav → whisper-cli（auto 語言）→ 段落。
/// input 須已驗證（validate_input_file）；has_audio 由呼叫端 probe 後傳入。
pub fn transcribe(
    dir: &Path,
    ffmpeg_path: &Path,
    input: &Path,
    has_audio: bool,
    progress: &(dyn Fn(TranscribeProgress) + Send + Sync),
) -> Result<TranscribeResult, String> {
    let _guard = BusyGuard::acquire()?;
    if !has_audio {
        return Err("此影片沒有音軌，無法自動上字幕".into());
    }
    let engine = find_engine(dir).ok_or_else(|| {
        status(dir)
            .hint
            .unwrap_or_else(|| "Whisper 引擎尚未下載，請先同意下載".into())
    })?;
    if !model_ready(dir) {
        return Err("Whisper 模型尚未下載，請先同意下載（約 190MB）".into());
    }
    let tmp = std::env::temp_dir().join(format!(
        "screencuta-whisper-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = transcribe_inner(dir, &engine, ffmpeg_path, input, &tmp, progress);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

fn transcribe_inner(
    dir: &Path,
    engine: &Path,
    ffmpeg_path: &Path,
    input: &Path,
    tmp: &Path,
    progress: &(dyn Fn(TranscribeProgress) + Send + Sync),
) -> Result<TranscribeResult, String> {
    progress(TranscribeProgress { stage: "extract".into(), percent: 0 });
    let wav = tmp.join("audio.wav");
    ffmpeg::run(
        &ffmpeg_path.to_path_buf(),
        &[
            "-y".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-map".into(),
            "0:a:0".into(),
            "-vn".into(),
            "-ac".into(),
            "1".into(),
            "-ar".into(),
            "16000".into(),
            "-c:a".into(),
            "pcm_s16le".into(),
            wav.to_string_lossy().into_owned(),
        ],
    )
    .map_err(|e| format!("抽取音軌失敗（影片可能沒有可用音軌）：{e}"))?;
    if cancelled() {
        return Err("已取消辨識".into());
    }

    progress(TranscribeProgress { stage: "transcribe".into(), percent: 0 });
    let out_base = tmp.join("out");
    let mut child = util::hidden_command(engine)
        .args([
            "-m",
            &model_path(dir).to_string_lossy(),
            "-f",
            &wav.to_string_lossy(),
            "-l",
            "auto",
            "--prompt",
            "以下是繁體中文的字幕。", // 引導中文輸出繁體（模型預設偏簡體）
            "-oj",
            "-of",
            &out_base.to_string_lossy(),
            "-pp",      // stderr 進度
            "-sns",     // suppress non-speech tokens（少 [音樂] 之類）
            "-ml",
            "42",       // 段落長度上限（字元），字幕一條不過長
            "-sow",     // 在詞邊界切段
            "-t",
            &transcribe_threads().to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法執行 whisper-cli：{e}"))?;

    // stderr 逐行讀進度；取消旗標由監看執行緒 kill 子程序（done 旗標收尾）
    let child_id = child.id();
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let done_w = done.clone();
    let watcher = std::thread::spawn(move || loop {
        if done_w.load(Ordering::SeqCst) {
            break;
        }
        if cancelled() {
            kill_pid(child_id);
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    });
    let mut stderr_tail: Vec<String> = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if let Some(p) = parse_progress_line(&line) {
                progress(TranscribeProgress { stage: "transcribe".into(), percent: p });
            } else if !line.trim().is_empty() {
                stderr_tail.push(line);
                if stderr_tail.len() > 8 {
                    stderr_tail.remove(0);
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string());
    let was_cancelled = cancelled();
    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    let status = status?;
    if was_cancelled {
        return Err("已取消辨識".into());
    }
    if !status.success() {
        return Err(format!(
            "Whisper 辨識失敗（結束碼 {}）：{}",
            status.code().unwrap_or(-1),
            stderr_tail.join("\n")
        ));
    }
    let json_path = tmp.join("out.json");
    let text = std::fs::read_to_string(&json_path)
        .map_err(|e| format!("Whisper 未產生輸出：{e}"))?;
    let result = parse_whisper_json(&text)?;
    if result.segments.is_empty() {
        return Err("未辨識到語音（音軌可能無人聲或音量太小）".into());
    }
    progress(TranscribeProgress { stage: "done".into(), percent: 100 });
    Ok(result)
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    let _ = util::hidden_command("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn kill_pid(pid: u32) {
    let _ = util::hidden_command("kill")
        .args(["-9", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_pinned() {
        assert_eq!(MODEL_SHA256.len(), 64);
        assert!(MODEL_URL.starts_with("https://"));
        if let Some(a) = engine_asset() {
            assert!(a.url.starts_with("https://github.com/ggml-org/whisper.cpp/"));
            assert!(a.url.contains(ENGINE_TAG));
            assert_eq!(a.sha256.len(), 64);
            assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(a.size > 0);
        }
    }

    #[test]
    fn parse_json_segments() {
        let text = r#"{
          "result": {"language": "zh"},
          "transcription": [
            {"timestamps": {"from": "00:00:00,000", "to": "00:00:02,500"},
             "offsets": {"from": 0, "to": 2500}, "text": " 大家好"},
            {"timestamps": {"from": "00:00:02,500", "to": "00:00:05,000"},
             "offsets": {"from": 2500, "to": 5000}, "text": " 歡迎收看"},
            {"offsets": {"from": 5000, "to": 5100}, "text": "  "}
          ]
        }"#;
        let r = parse_whisper_json(text).unwrap();
        assert_eq!(r.language.as_deref(), Some("zh"));
        assert_eq!(r.segments.len(), 2);
        assert_eq!(r.segments[0].text, "大家好");
        assert!((r.segments[0].end - 2.5).abs() < 1e-9);
        assert!((r.segments[1].start - 2.5).abs() < 1e-9);
    }

    #[test]
    fn parse_json_empty_and_bad() {
        let r = parse_whisper_json(r#"{"transcription": []}"#).unwrap();
        assert!(r.segments.is_empty());
        assert!(parse_whisper_json("not json").is_err());
    }

    #[test]
    fn parse_srt_blocks() {
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:03,500\r\n第一句\r\n\r\n2\r\n00:01:02,250 --> 00:01:04,000\r\n第二句\r\n跨行\r\n";
        let segs = parse_srt(srt);
        assert_eq!(segs.len(), 2);
        assert!((segs[0].start - 1.0).abs() < 1e-9);
        assert!((segs[0].end - 3.5).abs() < 1e-9);
        assert_eq!(segs[1].text, "第二句\n跨行");
        assert!((segs[1].start - 62.25).abs() < 1e-9);
    }

    #[test]
    fn normalize_fixes_overlap_and_short() {
        let segs = normalize_segments(vec![
            SubtitleSegment { start: 2.0, end: 2.0, text: " b ".into() },
            SubtitleSegment { start: 0.0, end: 3.0, text: "a".into() },
            SubtitleSegment { start: 5.0, end: 6.0, text: "  ".into() },
        ]);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].text, "a");
        assert!((segs[0].end - 2.0).abs() < 1e-9); // 重疊收至後段 start
        assert!((segs[1].end - 2.4).abs() < 1e-9); // end<=start 補 0.4
    }

    #[test]
    fn progress_line_parse() {
        assert_eq!(
            parse_progress_line("whisper_print_progress_callback: progress =  42%"),
            Some(42)
        );
        assert_eq!(parse_progress_line("whisper_model_load: loading"), None);
    }

    #[test]
    fn engine_file_filter() {
        assert!(is_engine_file(&exe_name("whisper-cli")));
        #[cfg(windows)]
        assert!(is_engine_file("ggml.dll"));
        #[cfg(target_os = "linux")]
        assert!(is_engine_file("libwhisper.so.1"));
        #[cfg(target_os = "linux")]
        assert!(is_engine_file("libggml-cpu-haswell.so"));
        assert!(is_engine_file("LICENSE"));
        assert!(!is_engine_file("whisper-server.exe"));
        assert!(!is_engine_file("test-whisper-zero-samples"));
        assert!(!is_engine_file("SDL2.dll") || cfg!(windows)); // dll 全收（Windows 依賴）
    }
}
