mod audio;
mod capture;
mod ocr;
mod ffmpeg;
mod record;
mod settings;
mod track;
mod transparency;
mod util;
mod whisper;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    window::Color,
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use capture::{CaptureResult, MonitorInfo, WindowInfo};

/// 開機自動啟動時由 tauri-plugin-autostart 附加的參數（見 run() 外掛註冊）。
/// 帶此參數啟動 = 縮到托盤不跳主視窗；手動啟動無此參數，照舊開視窗。
const AUTOSTART_ARG: &str = "--autostart";

fn has_autostart_arg<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> bool {
    args.into_iter().any(|a| a.as_ref() == AUTOSTART_ARG)
}
use record::{RecordTarget, RecorderHandle, RecordingStatus};
use settings::Settings;

#[derive(Clone)]
struct PendingRegion {
    image_path: String,
    mode: String, // capture | record
    monitor_id: u32,
    scale_factor: f64,
    image_width: u32,
    image_height: u32,
}

/// 錄製狀態機（S5）：Starting/Stopping 佔位防止雙開與競態孤兒。
enum RecorderSlot {
    Idle,
    Starting,
    Recording(RecorderHandle),
    Stopping,
}

impl RecorderSlot {
    fn phase(&self) -> util::RecorderPhase {
        match self {
            RecorderSlot::Idle => util::RecorderPhase::Idle,
            RecorderSlot::Starting => util::RecorderPhase::Starting,
            RecorderSlot::Recording(_) => util::RecorderPhase::Recording,
            RecorderSlot::Stopping => util::RecorderPhase::Stopping,
        }
    }
}

struct AppState {
    pending_region: Mutex<Option<PendingRegion>>,
    recorder: Mutex<RecorderSlot>,
    record_session: Mutex<Option<RecordSession>>,
    /// 目前已註冊的快捷鍵（action, shortcut），供交易式換綁
    hotkeys: Mutex<Vec<(String, Shortcut)>>,
    tray_ok: AtomicBool,
    magnifier: Arc<record::MagnifierShared>,
    magnifier_generation: AtomicUsize,
    /// 程式主動關閉 overlay 的次數（Destroyed 事件要忽略的數量）
    overlay_suppress_cleanup: AtomicUsize,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            pending_region: Mutex::new(None),
            recorder: Mutex::new(RecorderSlot::Idle),
            record_session: Mutex::new(None),
            hotkeys: Mutex::new(Vec::new()),
            tray_ok: AtomicBool::new(false),
            magnifier: Arc::new(record::MagnifierShared::default()),
            magnifier_generation: AtomicUsize::new(0),
            overlay_suppress_cleanup: AtomicUsize::new(0),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn require_main(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("此操作只能由主視窗執行".into())
    }
}

fn require_main_or_recbar(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" || window.label() == "recbar" {
        Ok(())
    } else {
        Err("此操作只能由主視窗或錄製控制條執行".into())
    }
}

fn require_overlay(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "overlay" {
        Ok(())
    } else {
        Err("此操作只能由區域選取視窗執行".into())
    }
}

fn emit_app_error(app: &AppHandle, message: impl Into<String>) {
    let _ = app.emit("app-error", message.into());
}

/// S3：asset protocol 靜態 scope 為空，執行期只授權儲存目錄與 app cache。
fn grant_asset_scope(app: &AppHandle, settings: &Settings) {
    let scope = app.asset_protocol_scope();
    for dir in [&settings.screenshot_dir, &settings.video_dir] {
        if !dir.trim().is_empty() {
            let _ = std::fs::create_dir_all(dir);
            let _ = scope.allow_directory(dir, true);
        }
    }
    if let Ok(cache) = app.path().app_cache_dir() {
        let _ = std::fs::create_dir_all(&cache);
        let _ = scope.allow_directory(&cache, true);
    }
}

/// 使用者以 dialog 選的單一檔案：驗證通過後授權 asset protocol 讀取該檔。
fn grant_asset_file(app: &AppHandle, path: &Path) {
    let _ = app.asset_protocol_scope().allow_file(path);
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];
const VIDEO_EXTS: &[&str] = &["mp4", "mov", "mkv", "webm"];
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 96 * 1024 * 1024;
const MAX_PIXELS: u64 = 64_000_000;

/// 系統敏感目錄（即使副檔名合法也不讀）。
fn is_sensitive_path(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let prefixes = [
        "/etc/", "/usr/", "/bin/", "/sbin/", "/system/", "/private/etc/",
        "c:/windows/", "c:/program files/", "c:/program files (x86)/",
    ];
    if prefixes.iter().any(|p| text.starts_with(p)) {
        return true;
    }
    text.contains("/.ssh/") || text.contains("/.gnupg/") || text.contains("/.aws/")
}

/// 讀取類 command 的路徑驗證：canonicalize、必須是檔案、副檔名白名單、
/// 大小上限、非敏感目錄。儲存目錄與使用者 dialog 選的檔案都可通過。
fn validate_read_path(path: &str, allowed_exts: &[&str], max_bytes: u64) -> Result<PathBuf, String> {
    if !util::ffmpeg_input_string_ok(path) {
        return Err("不接受 URL 或協定形式的路徑".into());
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| format!("檔案不存在：{path}"))?;
    if !canonical.is_file() {
        return Err("路徑不是檔案".into());
    }
    if is_sensitive_path(&canonical) {
        return Err("不允許讀取系統目錄內的檔案".into());
    }
    if !util::extension_allowed(&canonical, allowed_exts) {
        return Err(format!("不支援的檔案類型（允許：{}）", allowed_exts.join(", ")));
    }
    let len = std::fs::metadata(&canonical).map(|m| m.len()).unwrap_or(0);
    if len > max_bytes {
        return Err(format!("檔案太大（上限 {}MB）", max_bytes / 1024 / 1024));
    }
    Ok(util::strip_verbatim_prefix(canonical))
}

fn validate_delay(delay_secs: u64) -> Result<(), String> {
    if delay_secs > 60 {
        return Err("延遲秒數上限為 60 秒".into());
    }
    Ok(())
}

/// Sidecar 伴隨標註檔路徑：圖片路徑 + ".screencut.json"（例 shot.png.screencut.json）。
fn sidecar_path_for(image: &Path) -> PathBuf {
    let mut os = image.as_os_str().to_owned();
    os.push(".screencut.json");
    PathBuf::from(os)
}

/// 是否為 sidecar 檔名：結尾 .{圖片|影片副檔名}.screencut.json（大小寫不敏感）。
/// 圖片=標註 sidecar，影片=剪輯專案 sidecar，兩者都不列入歷史清單。
fn is_sidecar_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let Some(stem) = lower.strip_suffix(".screencut.json") else {
        return false;
    };
    IMAGE_EXTS
        .iter()
        .chain(VIDEO_EXTS.iter())
        .any(|ext| stem.len() > ext.len() + 1 && stem.ends_with(&format!(".{ext}")))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingRegionInfo {
    image_path: String,
    mode: String,
    monitor_width: u32,
    monitor_height: u32,
    scale_factor: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryItem {
    path: String,
    name: String,
    kind: String,
    size_bytes: u64,
    modified_ms: i64,
    thumb_path: Option<String>,
    /// 影片有剪輯專案 sidecar（歷史剪刀圖示標示/載入用）。
    has_project: bool,
}

fn show_main(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn hide_main(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
}

/// 截圖後動作中的剪貼簿部分（編輯器開啟由前端依事件/回傳處理）。
fn maybe_copy_to_clipboard(app: &AppHandle, result: &CaptureResult) {
    let s = settings::load(app);
    if s.after_capture == "clipboard" || s.after_capture == "both" {
        if let Err(e) = copy_image_file_inner(app, &result.path) {
            emit_app_error(app, e);
        }
    }
}

fn check_pixel_cap(width: u32, height: u32) -> Result<(), String> {
    if width as u64 * height as u64 > MAX_PIXELS {
        return Err("圖片像素過大，無法複製到剪貼簿".into());
    }
    Ok(())
}

fn write_rgba_to_clipboard(app: &AppHandle, rgba: image::RgbaImage) -> Result<(), String> {
    check_pixel_cap(rgba.width(), rgba.height())?;
    let (w, h) = (rgba.width(), rgba.height());
    let tauri_image = tauri::image::Image::new_owned(rgba.into_raw(), w, h);
    app.clipboard()
        .write_image(&tauri_image)
        .map_err(|e| format!("複製到剪貼簿失敗：{e}"))
}

fn copy_image_file_inner(app: &AppHandle, path: &str) -> Result<(), String> {
    let canonical = validate_read_path(path, IMAGE_EXTS, MAX_IMAGE_BYTES)?;
    let (w, h) = image::image_dimensions(&canonical)
        .map_err(|e| format!("讀取圖片失敗：{e}"))?;
    check_pixel_cap(w, h)?;
    let img = image::open(&canonical).map_err(|e| format!("讀取圖片失敗：{e}"))?;
    write_rgba_to_clipboard(app, img.to_rgba8())
}

/// 隱藏主視窗後執行擷取，避免把自己拍進去；delay 先等再隱藏。
fn capture_with_hidden_main<T>(
    app: &AppHandle,
    delay_secs: u64,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if delay_secs > 0 {
        std::thread::sleep(Duration::from_secs(delay_secs));
    }
    hide_main(app);
    std::thread::sleep(Duration::from_millis(350));
    let result = f();
    show_main(app);
    result
}

fn emit_capture_done(app: &AppHandle, result: &CaptureResult) {
    maybe_copy_to_clipboard(app, result);
    show_main(app);
    let _ = app.emit("capture-done", result);
}

fn do_fullscreen(app: &AppHandle, monitor_id: Option<u32>, delay_secs: u64) -> Result<CaptureResult, String> {
    validate_delay(delay_secs)?;
    let dir = settings::load(app).screenshot_dir;
    let result = capture_with_hidden_main(app, delay_secs, || {
        capture::capture_fullscreen(monitor_id, 0, &dir)
    })?;
    maybe_copy_to_clipboard(app, &result);
    Ok(result)
}

fn start_region_select_inner(app: &AppHandle, mode: &str, delay_secs: u64) -> Result<(), String> {
    // 所有失敗路徑都要清理 pending/overlay 並恢復主視窗
    let result = start_region_select_impl(app, mode, delay_secs);
    if result.is_err() {
        *lock(&app.state::<AppState>().pending_region) = None;
        close_overlay(app);
        show_main(app);
    }
    result
}

fn start_region_select_impl(app: &AppHandle, mode: &str, delay_secs: u64) -> Result<(), String> {
    validate_delay(delay_secs)?;
    if mode != "capture" && mode != "record" {
        return Err("未知的區域選取模式".into());
    }
    if delay_secs > 0 {
        std::thread::sleep(Duration::from_secs(delay_secs));
    }
    // 游標所在螢幕（Tauri cursor_position 為實體座標）
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|pos| capture::monitor_at_physical_point(pos.x as i32, pos.y as i32).ok())
        .map(Ok)
        .unwrap_or_else(|| capture::find_monitor(None))?;

    hide_main(app);
    std::thread::sleep(Duration::from_millis(350));
    let image = monitor
        .capture_image()
        .map_err(|e| format!("擷取螢幕失敗：{e}"))?;

    let cache_dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
    let frozen_path = cache_dir.join("region-frozen.png");
    image
        .save(&frozen_path)
        .map_err(|e| format!("儲存凍結畫面失敗：{e}"))?;

    let scale = monitor.scale_factor().unwrap_or(1.0) as f64;
    let (img_w, img_h) = (image.width(), image.height());
    let logical_w = img_w as f64 / scale;
    let logical_h = img_h as f64 / scale;
    // 螢幕左上角邏輯座標：Windows xcap 給實體座標需除以 scale；
    // macOS 給 point（即邏輯座標）；Linux 多為 scale=1。
    #[cfg(target_os = "macos")]
    let (logical_x, logical_y) = (monitor.x().unwrap_or(0) as f64, monitor.y().unwrap_or(0) as f64);
    #[cfg(not(target_os = "macos"))]
    let (logical_x, logical_y) = (
        monitor.x().unwrap_or(0) as f64 / scale,
        monitor.y().unwrap_or(0) as f64 / scale,
    );

    let pending = PendingRegion {
        image_path: frozen_path.to_string_lossy().into_owned(),
        mode: mode.to_string(),
        monitor_id: monitor.id().unwrap_or(0),
        scale_factor: scale,
        image_width: img_w,
        image_height: img_h,
    };
    // 先關舊 overlay 再寫入 pending，避免舊視窗 Destroyed 事件清掉新 pending
    close_overlay(app);
    *lock(&app.state::<AppState>().pending_region) = Some(pending);
    grant_asset_scope(app, &settings::load(app));
    let overlay = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay".into()))
        .title("ScreenCutA Region")
        .decorations(false)
        .transparent(true)
        .background_color(Color(0, 0, 0, 0))
        .no_redirection_bitmap(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .position(logical_x, logical_y)
        .inner_size(logical_w, logical_h)
        .build()
        .map_err(|e| format!("無法建立選取視窗：{e}"))?;
    transparency::apply_macos_clear_window(&overlay);
    let _ = overlay.set_position(LogicalPosition::new(logical_x, logical_y));
    let _ = overlay.set_size(LogicalSize::new(logical_w, logical_h));
    let _ = overlay.set_focus();
    Ok(())
}

fn close_overlay(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        app.state::<AppState>()
            .overlay_suppress_cleanup
            .fetch_add(1, Ordering::SeqCst);
        let _ = overlay.close();
    }
}

fn start_recording_inner(
    app: &AppHandle,
    target: RecordTarget,
    overrides: Option<(audio::AudioMode, u32)>,
) -> Result<RecordingStatus, String> {
    let state = app.state::<AppState>();
    {
        let mut slot = lock(&state.recorder);
        if !slot.phase().can_start() {
            return Err("已經在錄製中".into());
        }
        *slot = RecorderSlot::Starting;
    }
    let s = settings::load(app);
    grant_asset_scope(app, &s);
    let app_tick = app.clone();
    let app_error = app.clone();
    let (audio_mode, fps) = overrides
        .unwrap_or_else(|| (audio::AudioMode::parse(&s.record_audio), s.record_fps));
    let app_mag = app.clone();
    let result = record::start_recording(
        target,
        fps,
        audio_mode,
        &s.video_dir,
        &s.ffmpeg_path,
        state.magnifier.clone(),
        move |b64| {
            let _ = app_mag.emit("magnifier-frame", b64);
        },
        move |elapsed, paused| {
            let _ = app_tick.emit(
                "recording-tick",
                serde_json::json!({ "elapsedSecs": elapsed, "paused": paused }),
            );
        },
        move |message| {
            set_tray_recording(&app_error, false);
            emit_app_error(&app_error, message);
        },
    );
    match result {
        Ok(handle) => {
            let status = handle.status();
            if let Some(warning) = &status.audio_warning {
                emit_app_error(app, warning.clone());
            }
            *lock(&state.recorder) = RecorderSlot::Recording(handle);
            Ok(status)
        }
        Err(e) => {
            *lock(&state.recorder) = RecorderSlot::Idle;
            Err(e)
        }
    }
}

fn stop_recording_inner(app: &AppHandle) -> Result<String, String> {
    let state = app.state::<AppState>();
    let handle = {
        let mut slot = lock(&state.recorder);
        match std::mem::replace(&mut *slot, RecorderSlot::Stopping) {
            RecorderSlot::Recording(handle) => handle,
            RecorderSlot::Idle => {
                *slot = RecorderSlot::Idle;
                return Err("目前沒有在錄製".into());
            }
            RecorderSlot::Starting => {
                *slot = RecorderSlot::Starting;
                return Err("錄製正在啟動，請稍候".into());
            }
            RecorderSlot::Stopping => {
                *slot = RecorderSlot::Stopping;
                return Err("錄製正在停止，請稍候".into());
            }
        }
    };
    let result = handle.stop();
    *lock(&state.recorder) = RecorderSlot::Idle;
    let path = result?;
    Ok(path.to_string_lossy().into_owned())
}

// ---------- 錄製 session（待命 → 錄製 → 預覽）與浮動控制條 ----------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalRectSer {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone)]
struct MonitorGeom {
    id: u32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
}

struct RecordSession {
    /// standby | starting | recording | preview
    /// starting：begin 進行中（CAS 佔位，cancel/update 不可介入，防孤兒錄製）
    phase: String,
    target: RecordTarget,
    monitor: MonitorGeom,
    region_logical: Option<LogicalRectSer>,
    audio_mode: String,
    fps: u32,
    countdown: bool,
    preview_path: Option<String>,
    level_monitor: Option<audio::LevelMonitor>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordSessionInfo {
    phase: String,
    region: Option<LogicalRectSer>,
    monitor_width: f64,
    monitor_height: f64,
    audio_mode: String,
    fps: u32,
    countdown: bool,
    preview_path: Option<String>,
    audio_level: f32,
    elapsed_secs: f64,
    paused: bool,
    language: String,
}

fn monitor_geom(monitor: &xcap::Monitor) -> MonitorGeom {
    let scale = monitor.scale_factor().unwrap_or(1.0) as f64;
    #[cfg(target_os = "macos")]
    let (x, y, w, h) = (
        monitor.x().unwrap_or(0) as f64,
        monitor.y().unwrap_or(0) as f64,
        monitor.width().unwrap_or(0) as f64,
        monitor.height().unwrap_or(0) as f64,
    );
    #[cfg(not(target_os = "macos"))]
    let (x, y, w, h) = (
        monitor.x().unwrap_or(0) as f64 / scale,
        monitor.y().unwrap_or(0) as f64 / scale,
        monitor.width().unwrap_or(0) as f64 / scale,
        monitor.height().unwrap_or(0) as f64 / scale,
    );
    MonitorGeom { id: monitor.id().unwrap_or(0), x, y, width: w, height: h, scale }
}

fn session_info(app: &AppHandle) -> Option<RecordSessionInfo> {
    let state = app.state::<AppState>();
    let session = lock(&state.record_session);
    let session = session.as_ref()?;
    let (elapsed, paused, rec_level) = {
        let slot = lock(&state.recorder);
        match &*slot {
            RecorderSlot::Recording(h) => {
                let st = h.status();
                (st.elapsed_secs, st.paused, st.audio_level)
            }
            _ => (0.0, false, 0.0),
        }
    };
    let level = if session.phase == "recording" {
        rec_level
    } else {
        session
            .level_monitor
            .as_ref()
            .map(|m| audio::read_level(&m.level))
            .unwrap_or(0.0)
    };
    Some(RecordSessionInfo {
        phase: session.phase.clone(),
        region: session.region_logical.clone(),
        monitor_width: session.monitor.width,
        monitor_height: session.monitor.height,
        audio_mode: session.audio_mode.clone(),
        fps: session.fps,
        countdown: session.countdown,
        preview_path: session.preview_path.clone(),
        audio_level: level,
        elapsed_secs: elapsed,
        paused,
        language: settings::load(app).language,
    })
}

fn emit_session(app: &AppHandle) {
    if let Some(info) = session_info(app) {
        let _ = app.emit("record-session", info);
    }
}

/// 托盤錄製狀態：錄製中紅點圖示＋tooltip，結束恢復預設圖示。
fn set_tray_recording(app: &AppHandle, recording: bool) {
    let Some(tray) = app.tray_by_id("main-tray") else { return };
    if recording {
        // 32x32 紅點（中心實心圓，透明底）
        let size = 32u32;
        let mut rgba = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - 15.5;
                let dy = y as f32 - 15.5;
                if dx * dx + dy * dy <= 11.0 * 11.0 {
                    let i = ((y * size + x) * 4) as usize;
                    rgba[i] = 229;
                    rgba[i + 1] = 57;
                    rgba[i + 2] = 53;
                    rgba[i + 3] = 255;
                }
            }
        }
        let _ = tray.set_icon(Some(tauri::image::Image::new_owned(rgba, size, size)));
        let _ = tray.set_tooltip(Some("ScreenCutA — 錄製中"));
    } else {
        if let Some(icon) = app.default_window_icon() {
            let _ = tray.set_icon(Some(icon.clone()));
        }
        let _ = tray.set_tooltip(Some("ScreenCutA"));
    }
}

const RECBAR_W: f64 = 600.0;
const RECBAR_H: f64 = 68.0;
const PREVIEW_H: f64 = 440.0;

fn bar_position(geom: &MonitorGeom, height: f64) -> (f64, f64) {
    (
        geom.x + ((geom.width - RECBAR_W) / 2.0).max(0.0),
        geom.y + (geom.height - height - 28.0).max(0.0),
    )
}

/// 開發/驗證用：debug build 且環境變數 SCREENCUTA_VERIFY_NO_PROTECT=1 時
/// 不啟用 content_protection，讓自動化截圖能看到 overlay 做像素驗證
/// （release 編譯移除，行為不受影響）。
fn verify_no_protect() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("SCREENCUTA_VERIFY_NO_PROTECT")
            .map(|v| v == "1")
            .unwrap_or(false)
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// 透明視窗三件套（overlay/recframe/recbar 共用）：transparent(true) 之外
/// 還要 background_color alpha 0 + no_redirection_bitmap(true) + shadow(false)，
/// 否則 Windows WebView2 透明區域會被填成不透明白（v0.9.0 白畫面根因：
/// CSS 已透明、window 已 layered，但 redirection bitmap 仍填白）。
/// 建立/重用錄製邊框 overlay 與浮動控制條。
/// 兩者 content_protected：Windows WDA_EXCLUDEFROMCAPTURE、macOS
/// NSWindowSharingNone，擷取時不入鏡（Linux 無標準做法，靠邊框畫在
/// 區域外側、控制條置底降低入鏡）。
/// 錄製邊框視窗 labels：正常模式單一全螢幕透明 recframe；
/// Linux 無 compositor 降級為四條不透明細邊框 recframe-t/b/l/r。
const RECFRAME_LABELS: [&str; 5] = [
    "recframe",
    "recframe-t",
    "recframe-b",
    "recframe-l",
    "recframe-r",
];

fn close_rec_frame_windows(app: &AppHandle) {
    for label in RECFRAME_LABELS {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.close();
        }
    }
}

fn ensure_rec_windows(
    app: &AppHandle,
    geom: &MonitorGeom,
    region: Option<&LogicalRectSer>,
) -> Result<(), String> {
    // Linux 無 compositor：透明視窗會變黑底，改降級模式（見 transparency.rs）
    let degraded = !transparency::transparent_windows_ok();
    if degraded {
        // 邊框：四條不透明細邊（區域外側/螢幕內緣），click-through
        if let Some(win) = app.get_webview_window("recframe") {
            let _ = win.close();
        }
        let edges = transparency::frame_edges(
            geom.x,
            geom.y,
            geom.width,
            geom.height,
            region.map(|r| (r.x, r.y, r.width, r.height)),
        );
        for (label, edge) in RECFRAME_LABELS[1..].iter().zip(edges.iter()) {
            match app.get_webview_window(label) {
                Some(win) => {
                    let _ = win.set_position(LogicalPosition::new(edge.x, edge.y));
                    let _ = win.set_size(LogicalSize::new(edge.width, edge.height));
                    let _ = win.show();
                }
                None => {
                    let win =
                        WebviewWindowBuilder::new(app, *label, WebviewUrl::App("recframe".into()))
                            .title("ScreenCutA Record Frame")
                            .decorations(false)
                            .transparent(false)
                            .background_color(Color(229, 57, 53, 255))
                            .shadow(false)
                            .always_on_top(true)
                            .skip_taskbar(true)
                            .resizable(false)
                            .focused(false)
                            .content_protected(!verify_no_protect())
                            .position(edge.x, edge.y)
                            .inner_size(edge.width, edge.height)
                            .build()
                            .map_err(|e| format!("無法建立錄製邊框視窗：{e}"))?;
                    let _ = win.set_ignore_cursor_events(true);
                }
            }
        }
    } else {
        // 邊框 overlay：全螢幕透明、click-through
        for label in &RECFRAME_LABELS[1..] {
            if let Some(win) = app.get_webview_window(label) {
                let _ = win.close();
            }
        }
        match app.get_webview_window("recframe") {
            Some(win) => {
                let _ = win.set_position(LogicalPosition::new(geom.x, geom.y));
                let _ = win.set_size(LogicalSize::new(geom.width, geom.height));
                let _ = win.show();
            }
            None => {
                let win =
                    WebviewWindowBuilder::new(app, "recframe", WebviewUrl::App("recframe".into()))
                        .title("ScreenCutA Record Frame")
                        .decorations(false)
                        .transparent(true)
                        .background_color(Color(0, 0, 0, 0))
                        .no_redirection_bitmap(true)
                        .shadow(false)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .resizable(false)
                        .focused(false)
                        .content_protected(!verify_no_protect())
                        .position(geom.x, geom.y)
                        .inner_size(geom.width, geom.height)
                        .build()
                        .map_err(|e| format!("無法建立錄製邊框視窗：{e}"))?;
                transparency::apply_macos_clear_window(&win);
                let _ = win.set_ignore_cursor_events(true);
            }
        }
    }
    let (bx, by) = bar_position(geom, RECBAR_H);
    match app.get_webview_window("recbar") {
        Some(win) => {
            let _ = win.set_size(LogicalSize::new(RECBAR_W, RECBAR_H));
            let _ = win.set_position(LogicalPosition::new(bx, by));
            let _ = win.show();
            let _ = win.set_focus();
        }
        None => {
            // 降級時控制條不透明底（深色），避免黑底/透明失效
            let win =
                WebviewWindowBuilder::new(app, "recbar", WebviewUrl::App("recbar".into()))
                    .title("ScreenCutA Record")
                    .decorations(false)
                    .transparent(!degraded)
                    .background_color(if degraded {
                        Color(24, 27, 34, 255)
                    } else {
                        Color(0, 0, 0, 0)
                    })
                    .no_redirection_bitmap(true)
                    .shadow(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .resizable(false)
                    .content_protected(!verify_no_protect())
                    .position(bx, by)
                    .inner_size(RECBAR_W, RECBAR_H)
                    .build()
                    .map_err(|e| format!("無法建立錄製控制條：{e}"))?;
            if !degraded {
                transparency::apply_macos_clear_window(&win);
            }
        }
    }
    Ok(())
}

fn close_rec_windows(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("recbar") {
        let _ = win.close();
    }
    close_rec_frame_windows(app);
}

fn prepare_recording(
    app: &AppHandle,
    target: RecordTarget,
    geom: MonitorGeom,
    region_logical: Option<LogicalRectSer>,
) -> Result<RecordSessionInfo, String> {
    let state = app.state::<AppState>();
    if lock(&state.record_session).is_some() {
        return Err("已有進行中的錄製工作階段".into());
    }
    if !lock(&state.recorder).phase().can_start() {
        return Err("已經在錄製中".into());
    }
    let s = settings::load(app);
    hide_main(app);
    std::thread::sleep(Duration::from_millis(200));
    if let Err(e) = ensure_rec_windows(app, &geom, region_logical.as_ref()) {
        show_main(app);
        return Err(e);
    }
    let session = RecordSession {
        phase: "standby".into(),
        target,
        monitor: geom,
        region_logical,
        audio_mode: s.record_audio.clone(),
        fps: s.record_fps,
        countdown: s.record_countdown,
        preview_path: None,
        level_monitor: Some(audio::LevelMonitor::start(audio::AudioMode::parse(
            &s.record_audio,
        ))),
    };
    *lock(&state.record_session) = Some(session);
    emit_session(app);
    session_info(app).ok_or_else(|| "錄製工作階段建立失敗".to_string())
}

fn prepare_fullscreen(app: &AppHandle, monitor_id: Option<u32>) -> Result<RecordSessionInfo, String> {
    let monitor = match monitor_id {
        Some(id) => capture::find_monitor(Some(id))?,
        None => app
            .cursor_position()
            .ok()
            .and_then(|pos| capture::monitor_at_physical_point(pos.x as i32, pos.y as i32).ok())
            .map(Ok)
            .unwrap_or_else(|| capture::find_monitor(None))?,
    };
    let geom = monitor_geom(&monitor);
    prepare_recording(
        app,
        RecordTarget {
            monitor_id: Some(geom.id),
            region: None,
            scale_factor: geom.scale,
            monitor_origin: (geom.x * geom.scale, geom.y * geom.scale),
        },
        geom,
        None,
    )
}

/// session 是否可取消：standby/preview 可；starting/recording 不可
/// （begin 進行中取消會留下無 session 的孤兒錄製，S1-6）。
fn can_cancel_session(phase: Option<&str>) -> bool {
    matches!(phase, None | Some("standby") | Some("preview"))
}

/// finish 失敗後是否收尾 session：recorder 已 Idle（停止已嘗試或本來
/// 就沒在錄）才收尾；Starting/Stopping 進行中不收尾，避免殺掉
/// 正在啟動的錄製 session 造成孤兒（S1-5/S1-6）。
fn finish_failure_should_cleanup(phase: util::RecorderPhase) -> bool {
    matches!(phase, util::RecorderPhase::Idle)
}

fn begin_recording(app: &AppHandle) -> Result<RecordSessionInfo, String> {
    let (target, audio_mode, fps) = {
        let state = app.state::<AppState>();
        let mut guard = lock(&state.record_session);
        let session = guard.as_mut().ok_or("沒有待命中的錄製")?;
        if session.phase != "standby" {
            return Err("錄製不在待命狀態".into());
        }
        // CAS：standby -> starting 佔位。啟動期間 cancel/update/再次 begin
        // 都被 phase 擋下，不會出現 session 已取消、錄製卻啟動的孤兒（S1-6）。
        session.phase = "starting".into();
        // 停待命監測，避免與錄製擷取搶裝置
        session.level_monitor = None;
        (
            session.target.clone(),
            audio::AudioMode::parse(&session.audio_mode),
            session.fps,
        )
    };
    emit_session(app);
    match start_recording_inner(app, target, Some((audio_mode, fps))) {
        Ok(_) => {
            let still_starting = {
                let state = app.state::<AppState>();
                let mut guard = lock(&state.record_session);
                match guard.as_mut() {
                    Some(session) if session.phase == "starting" => {
                        session.phase = "recording".into();
                        true
                    }
                    _ => false,
                }
            };
            if !still_starting {
                // 防禦：session 在啟動期間消失/被改（正常路徑已被 CAS 擋住），
                // 立刻停掉剛啟動的錄製，不留孤兒。
                let _ = stop_recording_inner(app);
                set_tray_recording(app, false);
                return Err("錄製工作階段遺失，已停止錄製".into());
            }
            set_tray_recording(app, true);
            emit_session(app);
            session_info(app).ok_or_else(|| "錄製工作階段遺失".to_string())
        }
        Err(e) => {
            // 失敗回待命（starting -> standby，重啟音量監測），可調整後再試或取消
            let state = app.state::<AppState>();
            {
                let mut guard = lock(&state.record_session);
                if let Some(session) = guard.as_mut() {
                    if session.phase == "starting" {
                        session.phase = "standby".into();
                        session.level_monitor =
                            Some(audio::LevelMonitor::start(audio::AudioMode::parse(
                                &session.audio_mode.clone(),
                            )));
                    }
                }
            }
            emit_session(app);
            Err(e)
        }
    }
}

/// 停止錄製並依 after_record 設定收尾：preview 浮動預覽卡 /
/// trim 直接進剪輯 / none 回主視窗。回傳檔案路徑。
fn finish_recording(app: &AppHandle) -> Result<String, String> {
    let path = match stop_recording_inner(app) {
        Ok(path) => path,
        Err(e) => {
            // 停止失敗也收尾（S1-5）：session/錄製視窗/托盤/主視窗回到
            // 未錄製狀態並明示錯誤，不讓 session 卡在 recording。
            // Starting/Stopping 進行中除外（見 finish_failure_should_cleanup）。
            let phase = lock(&app.state::<AppState>().recorder).phase();
            if finish_failure_should_cleanup(phase) {
                *lock(&app.state::<AppState>().record_session) = None;
                close_rec_windows(app);
                set_tray_recording(app, false);
                show_main(app);
                let _ = app.emit("capture-error", e.clone());
            }
            return Err(e);
        }
    };
    set_tray_recording(app, false);
    let after = settings::load(app).after_record;
    let has_session = lock(&app.state::<AppState>().record_session).is_some();
    if has_session && after == "preview" {
        let geom = {
            let state = app.state::<AppState>();
            let mut guard = lock(&state.record_session);
            let session = guard.as_mut().unwrap();
            session.phase = "preview".into();
            session.preview_path = Some(path.clone());
            session.monitor.clone()
        };
        close_rec_frame_windows(app);
        if let Some(win) = app.get_webview_window("recbar") {
            let (bx, by) = bar_position(&geom, PREVIEW_H);
            let _ = win.set_size(LogicalSize::new(RECBAR_W, PREVIEW_H));
            let _ = win.set_position(LogicalPosition::new(bx, by));
            let _ = win.show();
            let _ = win.set_focus();
        }
        emit_session(app);
    } else {
        *lock(&app.state::<AppState>().record_session) = None;
        close_rec_windows(app);
        show_main(app);
        if after == "none" && has_session {
            let _ = app.emit("recording-saved", serde_json::json!({ "path": path }));
        } else {
            let _ = app.emit("recording-done", serde_json::json!({ "path": path }));
        }
    }
    Ok(path)
}

fn cancel_session(app: &AppHandle) {
    *lock(&app.state::<AppState>().record_session) = None;
    close_rec_windows(app);
    show_main(app);
}

fn toggle_recording(app: &AppHandle) {
    // session 優先：待命按熱鍵 = 請控制條開始（含倒數）；預覽按熱鍵 = 關閉預覽
    let session_phase = lock(&app.state::<AppState>().record_session)
        .as_ref()
        .map(|s| s.phase.clone());
    match session_phase.as_deref() {
        Some("standby") => {
            let _ = app.emit("record-begin-request", ());
            return;
        }
        Some("preview") => {
            cancel_session(app);
            return;
        }
        _ => {}
    }
    let phase = lock(&app.state::<AppState>().recorder).phase();
    match phase {
        util::RecorderPhase::Recording => {
            // ffmpeg 已死亡的殘留 handle：先清理再重新待命
            let finished = {
                let state = app.state::<AppState>();
                let slot = lock(&state.recorder);
                matches!(&*slot, RecorderSlot::Recording(h) if h.is_finished())
            };
            if finished {
                let _ = stop_recording_inner(app);
                set_tray_recording(app, false);
                *lock(&app.state::<AppState>().record_session) = None;
                close_rec_windows(app);
                if let Err(e) = prepare_fullscreen(app, None) {
                    show_main(app);
                    let _ = app.emit("capture-error", e);
                }
                return;
            }
            // finish_recording 失敗時已自行收尾 session/視窗/托盤並 emit 錯誤
            let _ = finish_recording(app);
        }
        util::RecorderPhase::Idle => {
            // 熱鍵錄製：進待命控制條（主視窗隱藏，不跳出來入鏡）
            if let Err(e) = prepare_fullscreen(app, None) {
                show_main(app);
                let _ = app.emit("capture-error", e);
            }
        }
        _ => {}
    }
}

/// 真正結束 app：先停止錄製收尾（封裝 MP4）再 exit（S5）。
fn quit_app(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        *lock(&app.state::<AppState>().record_session) = None;
        if lock(&app.state::<AppState>().recorder).phase() == util::RecorderPhase::Recording {
            if let Err(e) = stop_recording_inner(&app) {
                eprintln!("[ScreenCutA] 結束前停止錄製失敗：{e}");
            }
        }
        app.exit(0);
    });
}

fn hotkey_action_handler(app: &AppHandle, action: &'static str, shortcut: Shortcut) -> Result<(), String> {
    let app_clone = app.clone();
    app.global_shortcut()
        .on_shortcut(shortcut, move |_app, _shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let app = app_clone.clone();
            std::thread::spawn(move || match action {
                "region" => {
                    if let Err(e) = start_region_select_inner(&app, "capture", 0) {
                        let _ = app.emit("capture-error", e);
                    }
                }
                "fullscreen" => match do_fullscreen(&app, None, 0) {
                    Ok(result) => emit_capture_done(&app, &result),
                    Err(e) => {
                        let _ = app.emit("capture-error", e);
                    }
                },
                "record" => toggle_recording(&app),
                "magnifier" => toggle_magnifier(&app),
                _ => {}
            });
        })
        .map_err(|e| e.to_string())
}

fn action_static(action: &str) -> &'static str {
    match action {
        "region" => "region",
        "fullscreen" => "fullscreen",
        "magnifier" => "magnifier",
        _ => "record",
    }
}

/// 交易式註冊快捷鍵：先註冊新的，全部成功才移除舊的；
/// 任一失敗就 rollback（移除已註冊的新綁定、恢復被佔用的舊綁定），
/// 舊綁定保留可用，並回傳錯誤（呼叫端 emit app-error / 回 Err）。
fn register_hotkeys(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let wanted: Vec<(&'static str, String)> = vec![
        ("region", settings.hotkey_region.trim().to_string()),
        ("fullscreen", settings.hotkey_fullscreen.trim().to_string()),
        ("record", settings.hotkey_record.trim().to_string()),
        ("magnifier", settings.hotkey_magnifier.trim().to_string()),
    ];
    // 解析 + 重複綁定驗證
    let mut parsed: Vec<(&'static str, Shortcut)> = Vec::new();
    for (action, text) in &wanted {
        if text.is_empty() {
            continue;
        }
        let shortcut = Shortcut::from_str(text)
            .map_err(|e| format!("快捷鍵格式錯誤「{text}」：{e}"))?;
        if parsed.iter().any(|(_, sc)| *sc == shortcut) {
            return Err(format!("快捷鍵「{text}」被重複綁定"));
        }
        parsed.push((action, shortcut));
    }

    let state = app.state::<AppState>();
    let current: Vec<(String, Shortcut)> = lock(&state.hotkeys).clone();
    let gs = app.global_shortcut();

    let mut staged: Vec<(&'static str, Shortcut)> = Vec::new();
    let mut displaced: Vec<(String, Shortcut)> = Vec::new();
    let mut failure: Option<String> = None;

    for (action, shortcut) in &parsed {
        // 同 action 同快捷鍵：已註冊，跳過
        if current.iter().any(|(a, sc)| a.as_str() == *action && sc == shortcut) {
            continue;
        }
        // 新快捷鍵被其他 action 的舊綁定佔用：先解除（失敗時恢復）
        for (old_action, old_sc) in &current {
            if old_sc == shortcut && old_action.as_str() != *action {
                let _ = gs.unregister(*old_sc);
                displaced.push((old_action.clone(), *old_sc));
            }
        }
        match hotkey_action_handler(app, action, *shortcut) {
            Ok(()) => staged.push((action, *shortcut)),
            Err(e) => {
                failure = Some(format!("註冊快捷鍵失敗（{action}）：{e}，已保留原綁定"));
                break;
            }
        }
    }

    if let Some(message) = failure {
        // rollback：移除新註冊、恢復被解除的舊綁定
        for (_, sc) in &staged {
            let _ = gs.unregister(*sc);
        }
        for (old_action, old_sc) in &displaced {
            let _ = hotkey_action_handler(app, action_static(old_action), *old_sc);
        }
        emit_app_error(app, message.clone());
        return Err(message);
    }

    // 全部成功：移除不再使用的舊綁定
    for (old_action, old_sc) in &current {
        let still_used = parsed.iter().any(|(a, sc)| *a == old_action.as_str() && sc == old_sc);
        let displaced_now = displaced.iter().any(|(a, sc)| a == old_action && sc == old_sc);
        if !still_used && !displaced_now {
            let _ = gs.unregister(*old_sc);
        }
    }
    *lock(&state.hotkeys) = parsed
        .into_iter()
        .map(|(a, sc)| (a.to_string(), sc))
        .collect();
    Ok(())
}


/// 放大鏡切換（熱鍵）：預覽鏡片視窗 content_protected 不入鏡、click-through
/// 跟隨游標；錄製時鏡片由 record 執行緒合成進幀（無回授）。
/// 未錄製時 poller 以截圖裁切餵預覽（10fps）。
fn toggle_magnifier(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mag = state.magnifier.clone();
    let now_on = !mag.enabled.load(Ordering::SeqCst);
    mag.enabled.store(now_on, Ordering::SeqCst);
    let generation = state
        .magnifier_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    if !now_on {
        if let Some(win) = app.get_webview_window("magnifier") {
            let _ = win.close();
        }
        return;
    }
    let s = settings::load(app);
    *lock(&mag.zoom) = s.magnifier_zoom;
    *lock(&mag.diameter) = s.magnifier_diameter;
    let diameter = s.magnifier_diameter as f64;
    let degraded = !transparency::transparent_windows_ok();
    match app.get_webview_window("magnifier") {
        Some(win) => {
            let _ = win.set_size(LogicalSize::new(diameter, diameter));
            let _ = win.show();
        }
        None => {
            let win = WebviewWindowBuilder::new(app, "magnifier", WebviewUrl::App("magnifier".into()))
                .title("ScreenCutA Magnifier")
                .decorations(false)
                .transparent(!degraded)
                .background_color(if degraded {
                    Color(24, 27, 34, 255)
                } else {
                    Color(0, 0, 0, 0)
                })
                .no_redirection_bitmap(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .focused(false)
                .content_protected(!verify_no_protect())
                .inner_size(diameter, diameter)
                .build();
            match win {
                Ok(win) => {
                    if !degraded {
                        transparency::apply_macos_clear_window(&win);
                    }
                    let _ = win.set_ignore_cursor_events(true);
                }
                Err(e) => {
                    mag.enabled.store(false, Ordering::SeqCst);
                    emit_app_error(app, format!("無法建立放大鏡視窗：{e}"));
                    return;
                }
            }
        }
    }
    // poller：更新游標位置、移動鏡片視窗、未錄製時截圖裁切餵預覽
    let app_poll = app.clone();
    std::thread::spawn(move || {
        let mut last_capture = std::time::Instant::now()
            - Duration::from_millis(200);
        loop {
            let state = app_poll.state::<AppState>();
            if state.magnifier_generation.load(Ordering::SeqCst) != generation
                || !mag.enabled.load(Ordering::SeqCst)
            {
                break;
            }
            if let Ok(pos) = app_poll.cursor_position() {
                *lock(&mag.cursor) = (pos.x, pos.y);
                if let Some(win) = app_poll.get_webview_window("magnifier") {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let d = *lock(&mag.diameter) as f64;
                    let _ = win.set_position(LogicalPosition::new(
                        pos.x / scale - d / 2.0,
                        pos.y / scale - d / 2.0,
                    ));
                }
                let recording =
                    lock(&state.recorder).phase() == util::RecorderPhase::Recording;
                if !recording && last_capture.elapsed() >= Duration::from_millis(100) {
                    last_capture = std::time::Instant::now();
                    if let Some(b64) = magnifier_screenshot_crop(&mag, pos.x, pos.y) {
                        let _ = app_poll.emit("magnifier-frame", b64);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    });
}

/// 未錄製預覽：截游標所在螢幕，裁切游標周邊編 PNG base64。
/// 鏡片視窗 content_protected，截圖不含鏡片本身，無遞迴。
fn magnifier_screenshot_crop(
    mag: &record::MagnifierShared,
    gx: f64,
    gy: f64,
) -> Option<String> {
    let monitors = xcap::Monitor::all().ok()?;
    for monitor in &monitors {
        let scale = monitor.scale_factor().unwrap_or(1.0) as f64;
        #[cfg(target_os = "macos")]
        let (ox, oy, mw, mh) = (
            monitor.x().unwrap_or(0) as f64 * scale,
            monitor.y().unwrap_or(0) as f64 * scale,
            monitor.width().unwrap_or(0) as f64 * scale,
            monitor.height().unwrap_or(0) as f64 * scale,
        );
        #[cfg(not(target_os = "macos"))]
        let (ox, oy, mw, mh) = (
            monitor.x().unwrap_or(0) as f64,
            monitor.y().unwrap_or(0) as f64,
            monitor.width().unwrap_or(0) as f64,
            monitor.height().unwrap_or(0) as f64,
        );
        if gx < ox || gy < oy || gx >= ox + mw || gy >= oy + mh {
            continue;
        }
        let img = monitor.capture_image().ok()?;
        let (w, h) = (img.width(), img.height());
        let cx = (gx - ox) * w as f64 / mw.max(1.0);
        let cy = (gy - oy) * h as f64 / mh.max(1.0);
        return record::magnifier_crop_png_base64(
            img.as_raw(),
            w,
            h,
            cx,
            cy,
            *lock(&mag.diameter),
            *lock(&mag.zoom),
        );
    }
    None
}

fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let region = MenuItem::with_id(app, "tray-region", "區域截圖", true, None::<&str>)?;
    let fullscreen = MenuItem::with_id(app, "tray-fullscreen", "全螢幕截圖", true, None::<&str>)?;
    let record = MenuItem::with_id(app, "tray-record", "開始／停止錄製", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "tray-show", "開啟 ScreenCutA", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "結束", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&region, &fullscreen, &record, &show, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("ScreenCutA")
        .on_menu_event(|app, event| {
            let app = app.clone();
            match event.id().as_ref() {
                "tray-region" => {
                    std::thread::spawn(move || {
                        if let Err(e) = start_region_select_inner(&app, "capture", 0) {
                            show_main(&app);
                            let _ = app.emit("capture-error", e);
                        }
                    });
                }
                "tray-fullscreen" => {
                    std::thread::spawn(move || match do_fullscreen(&app, None, 0) {
                        Ok(result) => emit_capture_done(&app, &result),
                        Err(e) => {
                            let _ = app.emit("capture-error", e);
                        }
                    });
                }
                "tray-record" => {
                    std::thread::spawn(move || toggle_recording(&app));
                }
                "tray-show" => show_main(&app),
                "tray-quit" => quit_app(&app),
                _ => {}
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

// ---------- Tauri commands ----------

/// 開發/驗證用：環境變數 SCREEN_CUTA_OPEN_IMAGE / SCREEN_CUTA_OPEN_VIDEO
/// 讓 app 啟動時直接開啟編輯器/剪輯頁（例如自動化截圖檢查）。
#[tauri::command]
fn get_launch_target(window: WebviewWindow) -> Result<Option<serde_json::Value>, String> {
    require_main(&window)?;
    // env 後門只在 debug build 存在，release 移除
    #[cfg(debug_assertions)]
    {
        if let Ok(path) = std::env::var("SCREEN_CUTA_OPEN_IMAGE") {
            if !path.is_empty() {
                let auto_export = std::env::var("SCREEN_CUTA_AUTO_EXPORT")
                    .map(|v| v == "1")
                    .unwrap_or(false);
                let verify_ctx = std::env::var("SCREEN_CUTA_VERIFY_CTX")
                    .map(|v| v == "1")
                    .unwrap_or(false);
                return Ok(Some(serde_json::json!({ "kind": "image", "path": path, "autoExport": auto_export, "verifyCtx": verify_ctx })));
            }
        }
        if let Ok(path) = std::env::var("SCREEN_CUTA_OPEN_SCENE") {
            if !path.is_empty() {
                let auto_export = std::env::var("SCREEN_CUTA_AUTO_EXPORT")
                    .map(|v| v == "1")
                    .unwrap_or(false);
                return Ok(Some(serde_json::json!({ "kind": "scene", "path": path, "autoExport": auto_export })));
            }
        }
        if let Ok(path) = std::env::var("SCREEN_CUTA_OPEN_VIDEO") {
            if !path.is_empty() {
                return Ok(Some(serde_json::json!({ "kind": "video", "path": path })));
            }
        }
    }
    Ok(None)
}

#[tauri::command]
async fn get_settings(app: AppHandle, window: WebviewWindow) -> Result<Settings, String> {
    require_main(&window)?;
    let settings = tauri::async_runtime::spawn_blocking(move || settings::load(&app))
        .await
        .map_err(|e| e.to_string())?;
    if let Some(warning) = settings::take_load_warning() {
        // app handle 已移入 spawn_blocking，改用 window emit
        let _ = window.emit("app-error", warning);
    }
    Ok(settings)
}

#[tauri::command]
fn save_settings(
    app: AppHandle,
    window: WebviewWindow,
    mut settings: Settings,
) -> Result<Settings, String> {
    require_main(&window)?;
    settings.language = settings::normalize_language(&settings.language).into();
    settings.record_audio = audio::normalize_audio_mode(&settings.record_audio).into();
    settings.after_record = settings::normalize_after_record(&settings.after_record).into();
    settings.tab_strip_width = settings::clamp_tab_strip_width(settings.tab_strip_width);
    settings.sidebar_width = settings::clamp_sidebar_width(settings.sidebar_width);
    // 驗證：ffmpeg 路徑、fps、儲存目錄
    ffmpeg::validate_configured_ffmpeg(&settings.ffmpeg_path)?;
    if settings.record_fps == 0 || settings.record_fps > 60 {
        return Err("錄製 FPS 必須在 1 到 60 之間".into());
    }
    settings::validate_tool_defaults(&settings.tool_defaults)?;
    for dir in [&settings.screenshot_dir, &settings.video_dir] {
        if dir.trim().is_empty() {
            return Err("儲存目錄不可為空".into());
        }
        if Path::new(dir).is_file() {
            return Err(format!("儲存目錄路徑是檔案：{dir}"));
        }
    }
    // 先交易式註冊新快捷鍵（失敗保留舊綁定且不存檔），成功才持久化；
    // 存檔失敗則 rollback 回舊設定綁定。
    let previous = settings::load(&app);
    register_hotkeys(&app, &settings)?;
    if let Err(e) = settings::save(&app, &settings) {
        let _ = register_hotkeys(&app, &previous);
        return Err(e);
    }
    grant_asset_scope(&app, &settings);
    Ok(settings::load(&app))
}

#[tauri::command]
async fn list_monitors(window: WebviewWindow) -> Result<Vec<MonitorInfo>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(capture::list_monitors)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_windows(window: WebviewWindow) -> Result<Vec<WindowInfo>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(capture::list_windows)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_fullscreen(
    app: AppHandle,
    window: WebviewWindow,
    monitor_id: Option<u32>,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
    require_main(&window)?;
    validate_delay(delay_secs)?;
    tauri::async_runtime::spawn_blocking(move || do_fullscreen(&app, monitor_id, delay_secs))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_window(
    app: AppHandle,
    window: WebviewWindow,
    window_id: u32,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
    require_main(&window)?;
    validate_delay(delay_secs)?;
    tauri::async_runtime::spawn_blocking(move || {
        let dir = settings::load(&app).screenshot_dir;
        let result = capture_with_hidden_main(&app, delay_secs, || {
            capture::capture_window(window_id, 0, &dir)
        })?;
        maybe_copy_to_clipboard(&app, &result);
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn start_region_select(
    app: AppHandle,
    window: WebviewWindow,
    mode: String,
    delay_secs: u64,
) -> Result<(), String> {
    require_main(&window)?;
    validate_delay(delay_secs)?;
    tauri::async_runtime::spawn_blocking(move || start_region_select_inner(&app, &mode, delay_secs))
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_pending_region(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<Option<PendingRegionInfo>, String> {
    require_overlay(&window)?;
    Ok(lock(&state.pending_region).as_ref().map(|p| {
        PendingRegionInfo {
            image_path: p.image_path.clone(),
            mode: p.mode.clone(),
            monitor_width: p.image_width,
            monitor_height: p.image_height,
            scale_factor: p.scale_factor,
        }
    }))
}

#[derive(serde::Deserialize)]
struct RectInput {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[tauri::command]
async fn finish_region_select(
    app: AppHandle,
    window: WebviewWindow,
    rect: RectInput,
) -> Result<(), String> {
    require_overlay(&window)?;
    if !rect.x.is_finite() || !rect.y.is_finite() || !rect.width.is_finite() || !rect.height.is_finite() {
        show_main(&app);
        return Err("選取範圍無效".into());
    }
    let app_for_error = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let pending = lock(&app.state::<AppState>().pending_region)
            .take()
            .ok_or_else(|| "沒有進行中的區域選取".to_string())?;
        close_overlay(&app);

        let physical = util::logical_to_physical(
            util::LogicalRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
            pending.scale_factor,
            pending.image_width,
            pending.image_height,
        )
        .ok_or_else(|| "選取範圍無效".to_string())?;

        if pending.mode == "record" {
            // 框選完成進待命控制條（主視窗保持隱藏），按開始倒數後錄製。
            let monitor = capture::find_monitor(Some(pending.monitor_id))?;
            let geom = monitor_geom(&monitor);
            prepare_recording(
                &app,
                RecordTarget {
                    monitor_id: Some(pending.monitor_id),
                    region: Some(physical),
                    scale_factor: pending.scale_factor,
                    monitor_origin: (geom.x * geom.scale, geom.y * geom.scale),
                },
                geom,
                Some(LogicalRectSer {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                }),
            )?;
            Ok(())
        } else {
            let mut img = image::open(&pending.image_path)
                .map_err(|e| format!("讀取凍結畫面失敗：{e}"))?
                .to_rgba8();
            let cropped = image::imageops::crop(
                &mut img,
                physical.x,
                physical.y,
                physical.width,
                physical.height,
            )
            .to_image();
            let dir = settings::load(&app).screenshot_dir;
            let mut result = capture::save_image(&cropped, &dir, "region")?;
            result.kind = "region".into();
            emit_capture_done(&app, &result);
            Ok(())
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    if result.is_err() {
        close_overlay(&app_for_error);
        show_main(&app_for_error);
    }
    result
}

#[tauri::command]
fn cancel_region_select(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_overlay(&window)?;
    *lock(&app.state::<AppState>().pending_region) = None;
    close_overlay(&app);
    show_main(&app);
    // 通知前端清「編輯器截取開新分頁」旗標，Esc 取消回原分頁
    let _ = app.emit("capture-cancelled", ());
    Ok(())
}

/// 首頁「錄製全螢幕」：進待命控制條（隱藏主視窗），不立即錄。
#[tauri::command]
async fn start_recording(
    app: AppHandle,
    window: WebviewWindow,
    monitor_id: Option<u32>,
) -> Result<RecordSessionInfo, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || prepare_fullscreen(&app, monitor_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn pause_recording(window: WebviewWindow, state: State<AppState>) -> Result<RecordingStatus, String> {
    require_main_or_recbar(&window)?;
    let slot = lock(&state.recorder);
    match &*slot {
        RecorderSlot::Recording(handle) => {
            handle.set_paused(true)?;
            Ok(handle.status())
        }
        _ => Err("目前沒有在錄製".into()),
    }
}

#[tauri::command]
fn resume_recording(window: WebviewWindow, state: State<AppState>) -> Result<RecordingStatus, String> {
    require_main_or_recbar(&window)?;
    let slot = lock(&state.recorder);
    match &*slot {
        RecorderSlot::Recording(handle) => {
            handle.set_paused(false)?;
            Ok(handle.status())
        }
        _ => Err("目前沒有在錄製".into()),
    }
}

#[tauri::command]
async fn stop_recording(app: AppHandle, window: WebviewWindow) -> Result<String, String> {
    require_main_or_recbar(&window)?;
    tauri::async_runtime::spawn_blocking(move || finish_recording(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn recording_status(window: WebviewWindow, state: State<AppState>) -> Result<RecordingStatus, String> {
    require_main_or_recbar(&window)?;
    let slot = lock(&state.recorder);
    Ok(match &*slot {
        RecorderSlot::Recording(handle) => handle.status(),
        RecorderSlot::Starting => RecordingStatus {
            recording: true,
            paused: false,
            elapsed_secs: 0.0,
            output_path: None,
            audio_mode: "none".into(),
            audio_warning: None,
            audio_level: 0.0,
        },
        _ => RecordingStatus {
            recording: false,
            paused: false,
            elapsed_secs: 0.0,
            output_path: None,
            audio_mode: "none".into(),
            audio_warning: None,
            audio_level: 0.0,
        },
    })
}

#[tauri::command]
fn get_record_session(
    window: WebviewWindow,
    app: AppHandle,
) -> Result<Option<RecordSessionInfo>, String> {
    if !matches!(window.label(), "main" | "recbar") && !RECFRAME_LABELS.contains(&window.label()) {
        return Err("此操作只能由主視窗或錄製視窗執行".into());
    }
    Ok(session_info(&app))
}

#[tauri::command]
async fn record_session_begin(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<RecordSessionInfo, String> {
    require_main_or_recbar(&window)?;
    tauri::async_runtime::spawn_blocking(move || begin_recording(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn record_session_cancel(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_main_or_recbar(&window)?;
    let phase = lock(&app.state::<AppState>().record_session)
        .as_ref()
        .map(|s| s.phase.clone());
    if !can_cancel_session(phase.as_deref()) {
        return Err("錄製啟動中或錄製中不可取消，請先停止".into());
    }
    cancel_session(&app);
    Ok(())
}

/// 待命時快切音訊來源/FPS：同步持久化到 settings 並重啟音量監測。
#[tauri::command]
fn record_session_update(
    app: AppHandle,
    window: WebviewWindow,
    audio_mode: String,
    fps: u32,
) -> Result<RecordSessionInfo, String> {
    require_main_or_recbar(&window)?;
    if fps == 0 || fps > 60 {
        return Err("錄製 FPS 必須在 1 到 60 之間".into());
    }
    let mode = audio::normalize_audio_mode(&audio_mode).to_string();
    {
        let state = app.state::<AppState>();
        let mut guard = lock(&state.record_session);
        let session = guard.as_mut().ok_or("沒有進行中的錄製工作階段")?;
        if session.phase != "standby" {
            return Err("只能在待命時調整音訊與 FPS".into());
        }
        session.audio_mode = mode.clone();
        session.fps = fps;
        session.level_monitor = Some(audio::LevelMonitor::start(audio::AudioMode::parse(&mode)));
    }
    let mut s = settings::load(&app);
    s.record_audio = mode;
    s.record_fps = fps;
    let _ = settings::save(&app, &s);
    emit_session(&app);
    session_info(&app).ok_or_else(|| "錄製工作階段遺失".to_string())
}

fn preview_path(app: &AppHandle) -> Result<PathBuf, String> {
    lock(&app.state::<AppState>().record_session)
        .as_ref()
        .and_then(|s| s.preview_path.clone())
        .map(PathBuf::from)
        .ok_or_else(|| "沒有預覽中的錄影".to_string())
}

fn set_preview_path(app: &AppHandle, path: &Path) {
    if let Some(session) = lock(&app.state::<AppState>().record_session).as_mut() {
        session.preview_path = Some(path.to_string_lossy().into_owned());
    }
    emit_session(app);
}

#[tauri::command]
fn record_preview_rename(
    app: AppHandle,
    window: WebviewWindow,
    new_name: String,
) -> Result<String, String> {
    require_main_or_recbar(&window)?;
    let current = preview_path(&app)?;
    let stem = util::sanitize_file_name(new_name.trim().trim_end_matches(".mp4"));
    if stem.is_empty() || stem == "screencut" && new_name.trim().is_empty() {
        return Err("檔名不可為空".into());
    }
    let parent = current.parent().ok_or("錄影路徑無效")?;
    let dest = parent.join(format!("{stem}.mp4"));
    if dest == current {
        return Ok(current.to_string_lossy().into_owned());
    }
    if dest.exists() {
        return Err("同名檔案已存在".into());
    }
    std::fs::rename(&current, &dest).map_err(|e| format!("改名失敗：{e}"))?;
    set_preview_path(&app, &dest);
    Ok(dest.to_string_lossy().into_owned())
}

#[tauri::command]
fn record_preview_save_as(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<String, String> {
    require_main_or_recbar(&window)?;
    let current = preview_path(&app)?;
    let dest = PathBuf::from(path.trim());
    if !util::extension_allowed(&dest, &["mp4"]) {
        return Err("只能另存為 .mp4".into());
    }
    let parent = dest.parent().ok_or("另存路徑無效")?;
    if !parent.is_dir() {
        return Err("另存目錄不存在".into());
    }
    if dest == current {
        return Ok(current.to_string_lossy().into_owned());
    }
    // 存檔視窗已確認覆寫；跨磁碟 rename 失敗時 copy+delete
    if std::fs::rename(&current, &dest).is_err() {
        std::fs::copy(&current, &dest).map_err(|e| format!("另存失敗：{e}"))?;
        let _ = std::fs::remove_file(&current);
    }
    grant_asset_file(&app, &dest);
    set_preview_path(&app, &dest);
    Ok(dest.to_string_lossy().into_owned())
}

/// 複製錄影檔案到系統剪貼簿（Windows CF_HDROP，可貼到檔案總管）。
#[tauri::command]
fn record_preview_copy_file(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_main_or_recbar(&window)?;
    let path = preview_path(&app)?;
    copy_file_to_clipboard(&path)
}

#[cfg(windows)]
fn copy_file_to_clipboard(path: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    // DROPFILES 結構 + UTF-16 路徑（雙 null 結尾）
    #[repr(C)]
    struct DropFiles {
        p_files: u32,
        pt_x: i32,
        pt_y: i32,
        f_nc: i32,
        f_wide: i32,
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain([0, 0])
        .collect();
    let bytes = std::mem::size_of::<DropFiles>() + wide.len() * 2;
    unsafe {
        OpenClipboard(None::<HWND>).map_err(|e| format!("開啟剪貼簿失敗：{e}"))?;
        let result = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| e.to_string())?;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| e.to_string())?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err("剪貼簿記憶體配置失敗".into());
            }
            let header = DropFiles {
                p_files: std::mem::size_of::<DropFiles>() as u32,
                pt_x: 0,
                pt_y: 0,
                f_nc: 0,
                f_wide: 1,
            };
            std::ptr::copy_nonoverlapping(
                &header as *const DropFiles as *const u8,
                ptr,
                std::mem::size_of::<DropFiles>(),
            );
            std::ptr::copy_nonoverlapping(
                wide.as_ptr() as *const u8,
                ptr.add(std::mem::size_of::<DropFiles>()),
                wide.len() * 2,
            );
            let _ = GlobalUnlock(hmem);
            // CF_HDROP = 15；成功後記憶體所有權歸系統
            SetClipboardData(15, Some(HANDLE(hmem.0)))
                .map_err(|e| format!("寫入剪貼簿失敗：{e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
fn copy_file_to_clipboard(_path: &Path) -> Result<(), String> {
    Err("此平台尚不支援複製檔案到剪貼簿，請用另存".into())
}

#[tauri::command]
fn record_preview_open_trim(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_main_or_recbar(&window)?;
    let path = preview_path(&app)?;
    *lock(&app.state::<AppState>().record_session) = None;
    close_rec_windows(&app);
    show_main(&app);
    let _ = app.emit(
        "recording-done",
        serde_json::json!({ "path": path.to_string_lossy() }),
    );
    Ok(())
}

#[tauri::command]
fn record_preview_delete(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_main_or_recbar(&window)?;
    let path = preview_path(&app)?;
    std::fs::remove_file(&path).map_err(|e| format!("刪除失敗：{e}"))?;
    *lock(&app.state::<AppState>().record_session) = None;
    close_rec_windows(&app);
    show_main(&app);
    let _ = app.emit("history-refresh", ());
    Ok(())
}

#[tauri::command]
fn record_preview_close(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    require_main_or_recbar(&window)?;
    *lock(&app.state::<AppState>().record_session) = None;
    close_rec_windows(&app);
    show_main(&app);
    let _ = app.emit("history-refresh", ());
    Ok(())
}

#[tauri::command]
async fn ffmpeg_status(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<ffmpeg::FfmpegStatus, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        ffmpeg::status(&settings::load(&app).ffmpeg_path)
    })
    .await
    .map_err(|e| e.to_string())
}

/// 一鍵下載 ffmpeg：設定頁紅字 link 點擊後下載固定版本、SHA-256 驗證、
/// 安裝到 app 資料目錄 ffmpeg/，進度以 ffmpeg-download-progress 事件回報。
#[tauri::command]
async fn download_ffmpeg(app: AppHandle, window: WebviewWindow) -> Result<String, String> {
    require_main(&window)?;
    let dest = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("ffmpeg");
    ffmpeg::set_app_ffmpeg_dir(dest.clone());
    let emit_app = app.clone();
    let path = tauri::async_runtime::spawn_blocking(move || {
        ffmpeg::download_and_install(&dest, &|p| {
            let _ = emit_app.emit("ffmpeg-download-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(path.to_string_lossy().into_owned())
}

/// Whisper 自動字幕狀態（引擎/模型是否就緒、尚缺下載量、macOS brew 指引）。
#[tauri::command]
async fn whisper_status(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<whisper::WhisperStatus, String> {
    require_main(&window)?;
    let dest = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("whisper");
    whisper::set_app_whisper_dir(dest.clone());
    tauri::async_runtime::spawn_blocking(move || whisper::status(&dest))
        .await
        .map_err(|e| e.to_string())
}

/// 下載 Whisper 引擎+small 量化模型（使用者同意後前端才呼叫）：
/// 固定版本、SHA-256 驗證、安裝到 app 資料目錄 whisper/，
/// 進度以 whisper-download-progress 事件回報。已就緒部分跳過。
#[tauri::command]
async fn download_whisper(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<whisper::WhisperStatus, String> {
    require_main(&window)?;
    let dest = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("whisper");
    whisper::set_app_whisper_dir(dest.clone());
    let emit_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        whisper::download_and_install(&dest, &|p| {
            let _ = emit_app.emit("whisper-download-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whisper 自動字幕辨識：抽音軌 → whisper-cli（auto 語言）→ 段落。
/// 進度事件 whisper-transcribe-progress；cancel_whisper 可取消。
#[tauri::command]
async fn transcribe_video(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<whisper::TranscribeResult, String> {
    require_main(&window)?;
    let dest = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("whisper");
    whisper::set_app_whisper_dir(dest.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let emit_app = app.clone();
        whisper::transcribe(&dest, &ffmpeg_path, &input, info.has_audio, &|p| {
            let _ = emit_app.emit("whisper-transcribe-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_whisper(window: WebviewWindow) -> Result<(), String> {
    require_main(&window)?;
    whisper::request_cancel();
    Ok(())
}

/// SRT 字幕匯出到使用者存檔視窗選的路徑（只收 .srt、非敏感目錄、大小上限）。
#[tauri::command]
async fn save_srt_file(
    window: WebviewWindow,
    path: String,
    content: String,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if content.len() > 4 * 1024 * 1024 {
            return Err("SRT 內容太大（上限 4MB）".to_string());
        }
        let target = PathBuf::from(path.trim());
        let ext_ok = target
            .extension()
            .map(|e| e.to_string_lossy().eq_ignore_ascii_case("srt"))
            .unwrap_or(false);
        if !ext_ok {
            return Err("字幕匯出只支援 .srt".to_string());
        }
        if is_sensitive_path(&target) {
            return Err("不能匯出到系統敏感目錄".to_string());
        }
        let parent_ok = target
            .parent()
            .map(|p| p.as_os_str().is_empty() || p.is_dir())
            .unwrap_or(false);
        if !parent_ok {
            return Err("匯出目錄不存在".to_string());
        }
        std::fs::write(&target, content.as_bytes()).map_err(|e| e.to_string())?;
        Ok(target.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn require_ffmpeg(app: &AppHandle) -> Result<PathBuf, String> {
    ffmpeg::find_ffmpeg(&settings::load(app).ffmpeg_path)
        .ok_or_else(|| "找不到 ffmpeg，請到設定頁點「下載 ffmpeg」一鍵下載，或安裝系統 ffmpeg".to_string())
}

#[tauri::command]
async fn probe_video(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<ffmpeg::VideoInfo, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        grant_asset_file(&app, &input);
        let ffmpeg_path = require_ffmpeg(&app)?;
        ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn derived_output(input: &str, suffix: &str, ext: &str) -> PathBuf {
    let path = Path::new(input);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into());
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut candidate = dir.join(format!("{stem}-{suffix}.{ext}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem}-{suffix}-{n}.{ext}"));
        n += 1;
    }
    candidate
}


/// 標註燒錄 PNG 暫存：解碼驗證後寫入 temp 目錄，回傳路徑清單與目錄（用完清理）。
fn write_burn_images(payload: &util::BurnPayload) -> Result<(Vec<String>, PathBuf), String> {
    let dir = std::env::temp_dir().join(format!(
        "screencuta-burn-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立標註暫存目錄失敗：{e}"))?;
    let mut paths = Vec::new();
    for (i, img) in payload.images.iter().enumerate() {
        let bytes = decode_image_bytes(&img.png_base64)?;
        if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("標註圖片必須是 PNG".into());
        }
        let path = dir.join(format!("ann-{i}.png"));
        std::fs::write(&path, &bytes).map_err(|e| format!("寫入標註暫存失敗：{e}"))?;
        paths.push(path.to_string_lossy().into_owned());
    }
    Ok((paths, dir))
}


/// 標註燒錄匯出：靜態 PNG overlay 與遮罩 crop 同 graph 會互相干擾
/// （crop 分支變黑，實測），故遮罩與靜態圖分開 pass（先遮罩、後靜態圖）；
/// 項目多時再依 util::burn_batches 分批多 pass（總上限 1000，S2-9）。
#[allow(clippy::too_many_arguments)]
fn run_burn_export(
    ffmpeg_path: &PathBuf,
    input: &Path,
    output: &Path,
    segments: &[util::Segment],
    preset: &str,
    has_audio: bool,
    encoder: &str,
    src_w: u32,
    src_h: u32,
    payload: &util::BurnPayload,
    gif: Option<(u32, u32)>,
) -> Result<(), String> {
    let kept = util::segments_total_secs(segments);
    let run_pass = |input: &Path,
                    output: &Path,
                    segments: &[util::Segment],
                    preset: &str,
                    src_w: u32,
                    src_h: u32,
                    payload: &util::BurnPayload,
                    gif: Option<(u32, u32)>|
     -> Result<(), String> {
        let (image_paths, tmp_dir) = write_burn_images(payload)?;
        let result = match gif {
            Some((width, fps)) => util::gif_segments_annotated_args(
                &input.to_string_lossy(),
                &output.to_string_lossy(),
                segments,
                width,
                fps,
                src_w,
                src_h,
                &image_paths,
                payload,
            ),
            None => util::export_segments_annotated_args(
                &input.to_string_lossy(),
                &output.to_string_lossy(),
                segments,
                preset,
                has_audio,
                encoder,
                src_w,
                src_h,
                &image_paths,
                payload,
            ),
        }
        .and_then(|args| ffmpeg::run(ffmpeg_path, &args));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        result
    };
    // 總量上限 1000（與前端一致）；單 pass 上限 48 項/filter 長度，
    // 超過分批多 pass（遮罩批次先、靜態圖批次後，S2-9）。
    util::validate_burn(payload, kept)?;
    let batches = util::burn_batches(payload);
    if batches.len() <= 1 {
        return run_pass(input, output, segments, preset, src_w, src_h, payload, gif);
    }
    // 第一 pass：原段拼接 + preset 縮放；後續 pass：全長段、輸出尺寸、
    // 座標等比換算。GIF 轉換只在最後一 pass，中間檔一律 MP4。
    let max_height = util::preset_max_height(preset)?;
    let (out_w, out_h) = util::output_dims(src_w, src_h, max_height);
    let sx = if src_w > 0 { out_w as f64 / src_w as f64 } else { 1.0 };
    let sy = if src_h > 0 { out_h as f64 / src_h as f64 } else { 1.0 };
    let full = [util::Segment { start: 0.0, end: kept }];
    let mut current_input = input.to_path_buf();
    let total = batches.len();
    for (i, batch) in batches.into_iter().enumerate() {
        let is_last = i + 1 == total;
        let pass_output = if is_last {
            output.to_path_buf()
        } else {
            output.with_extension(format!("burn-tmp{i}.mp4"))
        };
        if !is_last {
            let _ = std::fs::remove_file(&pass_output);
        }
        let (pass_segments, pass_preset, pass_w, pass_h, pass_payload) = if i == 0 {
            (segments, preset, src_w, src_h, batch)
        } else {
            let mut scaled = batch;
            for img in &mut scaled.images {
                for point in &mut img.points {
                    point.x *= sx;
                    point.y *= sy;
                    point.width *= sx;
                    point.height *= sy;
                }
            }
            for mask in &mut scaled.masks {
                for point in &mut mask.points {
                    point.x *= sx;
                    point.y *= sy;
                    point.width *= sx;
                    point.height *= sy;
                }
            }
            (&full[..], "original", out_w, out_h, scaled)
        };
        let result = run_pass(
            &current_input,
            &pass_output,
            pass_segments,
            pass_preset,
            pass_w,
            pass_h,
            &pass_payload,
            if is_last { gif } else { None },
        );
        // 上一 pass 的中間檔用完即清（第一 pass 的輸入是使用者原檔，不動）
        if i > 0 {
            let _ = std::fs::remove_file(&current_input);
        }
        match result {
            Ok(()) => current_input = pass_output,
            Err(e) => {
                if !is_last {
                    let _ = std::fs::remove_file(&pass_output);
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

/// 剪輯一期匯出 MP4：保留段清單 + 預設（original/720p/480p）。
/// 單段原畫質自動 stream copy；刪段拼接/縮放 re-encode（filter_complex）。
#[tauri::command]
async fn export_segments(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    segments: Vec<util::Segment>,
    preset: String,
    annotations: Option<util::BurnPayload>,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let segments = util::validate_segments(&segments, info.duration_secs)?;
        let encoder = ffmpeg::encoder_for(&ffmpeg_path);
        let suffix = if segments.len() > 1 { "edited" } else { "trim" };
        let output = derived_output(&input.to_string_lossy(), suffix, "mp4");
        ffmpeg::ensure_output_differs(&input, &output)?;
        let payload = annotations.unwrap_or_default();
        if payload.is_empty() {
            let args = util::export_segments_args(
                &input.to_string_lossy(),
                &output.to_string_lossy(),
                &segments,
                &preset,
                info.has_audio,
                encoder,
            )?;
            ffmpeg::run(&ffmpeg_path, &args)?;
        } else {
            // 有標註一律 re-encode 燒錄
            run_burn_export(
                &ffmpeg_path,
                &input,
                &output,
                &segments,
                &preset,
                info.has_audio,
                encoder,
                info.width,
                info.height,
                &payload,
                None,
            )?;
        }
        grant_asset_file(&app, &output);
        Ok(output.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 剪輯一期匯出 GIF：保留段拼接後 palette 兩段式（總長上限 60 秒）。
#[tauri::command]
async fn export_gif_segments(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    segments: Vec<util::Segment>,
    width: u32,
    fps: u32,
    annotations: Option<util::BurnPayload>,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let segments = util::validate_segments(&segments, info.duration_secs)?;
        if util::segments_total_secs(&segments) > 60.0 {
            return Err("GIF 總長度超過上限 60 秒".into());
        }
        let encoder = ffmpeg::encoder_for(&ffmpeg_path);
        let output = derived_output(&input.to_string_lossy(), "clip", "gif");
        ffmpeg::ensure_output_differs(&input, &output)?;
        let payload = annotations.unwrap_or_default();
        if payload.is_empty() {
            let args = util::gif_segments_args(
                &input.to_string_lossy(),
                &output.to_string_lossy(),
                &segments,
                width,
                fps,
            );
            ffmpeg::run(&ffmpeg_path, &args)?;
        } else {
            run_burn_export(
                &ffmpeg_path,
                &input,
                &output,
                &segments,
                "original",
                info.has_audio,
                encoder,
                info.width,
                info.height,
                &payload,
                Some((width, fps)),
            )?;
        }
        grant_asset_file(&app, &output);
        Ok(output.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TimelineAssets {
    /// 縮圖軌檔案路徑（等間隔，依時間序）
    thumbs: Vec<String>,
    /// 音訊波形峰值 0..1（無音軌為空）
    peaks: Vec<f32>,
    has_audio: bool,
}

/// 時間軸素材：縮圖軌 + 音訊波形（背景 spawn_blocking 產生，
/// 快取於 app cache/timeline/<key>/，key=路徑+mtime+size+張數，
/// 同歷史縮圖快取機制：檔案變更自動失效）。快取命中直接回傳。
#[tauri::command]
async fn timeline_assets(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    thumb_count: u32,
) -> Result<TimelineAssets, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let count = util::clamp_thumb_count(thumb_count);
        let metadata = std::fs::metadata(&input).ok();
        let modified_ms = metadata
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
        let key = format!(
            "{}-{count}",
            thumb_cache_key(&input, modified_ms, size_bytes)
        );
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(|e| e.to_string())?
            .join("timeline")
            .join(&key);
        let peaks_file = dir.join("peaks.json");
        let cached_thumbs: Vec<PathBuf> = (1..=count)
            .map(|i| dir.join(format!("thumb-{i:03}.jpg")))
            .filter(|f| f.is_file())
            .collect();
        let cached_peaks: Option<Vec<f32>> = std::fs::read_to_string(&peaks_file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        let (thumbs, peaks) = if !cached_thumbs.is_empty() && cached_peaks.is_some() {
            (cached_thumbs, cached_peaks.unwrap())
        } else {
            let thumbs = ffmpeg::extract_timeline_thumbs(
                &ffmpeg_path,
                &input,
                &dir,
                count,
                info.duration_secs,
            )?;
            let peaks = if info.has_audio {
                ffmpeg::extract_waveform_peaks(&ffmpeg_path, &input, info.duration_secs, 800)
            } else {
                Vec::new()
            };
            if let Ok(text) = serde_json::to_string(&peaks) {
                let _ = std::fs::write(&peaks_file, text);
            }
            (thumbs, peaks)
        };
        for thumb in &thumbs {
            grant_asset_file(&app, thumb);
        }
        Ok(TimelineAssets {
            thumbs: thumbs
                .iter()
                .map(|t| t.to_string_lossy().into_owned())
                .collect(),
            peaks,
            has_audio: info.has_audio,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 人臉跟隨：分析標註區間內初始框最近的人臉軌道（進度事件 track-progress）。
#[tauri::command]
async fn track_face(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    start: f64,
    end: f64,
    initial: track::FaceBox,
) -> Result<track::FaceTrackResult, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let app_progress = app.clone();
        track::track_face(
            &ffmpeg_path,
            &input,
            start,
            end,
            initial,
            info.width,
            info.height,
            info.fps,
            &move |done, total| {
                let _ = app_progress.emit(
                    "track-progress",
                    track::TrackProgress { done, total },
                );
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_face_track(window: WebviewWindow) -> Result<(), String> {
    require_main(&window)?;
    track::request_cancel();
    Ok(())
}

/// 物件跟隨：模板比對 NCC 追蹤初始框內物件（進度事件 track-progress）。
#[tauri::command]
async fn track_object(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    start: f64,
    end: f64,
    initial: track::FaceBox,
) -> Result<track::FaceTrackResult, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let app_progress = app.clone();
        track::track_object(
            &ffmpeg_path, &input, start, end, initial, info.width, info.height, info.fps,
            &move |done, total| {
                let _ = app_progress.emit(
                    "track-progress",
                    track::TrackProgress { done, total },
                );
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 文字跟隨首幀 probe：框內 OCR 文字供使用者確認/修改（* ? 萬用）。
#[tauri::command]
async fn ocr_text_probe(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    at: f64,
    initial: track::FaceBox,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if !ocr::capability(&app).supported {
            return Err("此平台不支援文字跟隨（無內建 OCR）".to_string());
        }
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        track::probe_text(
            Some(&app), &ffmpeg_path, &input, at, initial, info.width, info.height,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 文字跟隨：確認樣式（可含 * ?）後固定 24fps 批次畫布 OCR 定位
/// （源 fps 較低不超過源 fps）；all_matches 時全畫面符合文字各一條
/// 軌道（Linux 無 OCR，前端隱藏入口）。
#[tauri::command]
async fn track_text(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    start: f64,
    end: f64,
    initial: track::FaceBox,
    pattern: Option<String>,
    all_matches: bool,
) -> Result<track::FaceTrackResult, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if !ocr::capability(&app).supported {
            return Err("此平台不支援文字跟隨（無內建 OCR）".to_string());
        }
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let app_progress = app.clone();
        track::track_text(
            Some(&app), &ffmpeg_path, &input, start, end, initial, info.width, info.height,
            pattern, all_matches, info.fps,
            &move |done, total| {
                let _ = app_progress.emit(
                    "track-progress",
                    track::TrackProgress { done, total },
                );
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn extract_frame(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    at_secs: f64,
) -> Result<CaptureResult, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        util::validate_time_point(at_secs, None)?;
        let input = ffmpeg::validate_input_file(&path, VIDEO_EXTS)?;
        let ffmpeg_path = require_ffmpeg(&app)?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        util::validate_time_point(at_secs, Some(info.duration_secs))?;
        let dir = settings::load(&app).screenshot_dir;
        let output = capture::output_path(&dir, "frame", "png")?;
        ffmpeg::ensure_output_differs(&input, &output)?;
        let args = vec![
            "-nostats".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-n".to_string(),
            "-ss".to_string(),
            format!("{at_secs:.3}"),
            "-i".to_string(),
            input.to_string_lossy().into_owned(),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-frames:v".to_string(),
            "1".to_string(),
            output.to_string_lossy().into_owned(),
        ];
        ffmpeg::run(&ffmpeg_path, &args)?;
        let img = image::open(&output)
            .map_err(|_| "擷取單格失敗，該時間點可能沒有畫面".to_string())?;
        grant_asset_file(&app, &output);
        Ok(CaptureResult {
            path: output.to_string_lossy().into_owned(),
            width: img.width(),
            height: img.height(),
            kind: "frame".into(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn unique_in_dir(dir: &str, file_name: &str) -> Result<PathBuf, String> {
    let dir_path = Path::new(dir);
    std::fs::create_dir_all(dir_path).map_err(|e| e.to_string())?;
    let stem = Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "screencut".into());
    let ext = Path::new(file_name)
        .extension()
        .map(|s| s.to_string_lossy().into_owned());
    let make = |suffix: &str| match &ext {
        Some(ext) => dir_path.join(format!("{stem}{suffix}.{ext}")),
        None => dir_path.join(format!("{stem}{suffix}")),
    };
    let mut candidate = make("");
    let mut n = 2;
    while candidate.exists() {
        candidate = make(&format!("-{n}"));
        n += 1;
    }
    Ok(candidate)
}

#[tauri::command]
async fn save_image_bytes(
    app: AppHandle,
    window: WebviewWindow,
    base64_data: String,
    suggested_name: String,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = decode_image_bytes(&base64_data)?;
        let dir = settings::load(&app).screenshot_dir;
        let name = util::sanitize_file_name(&suggested_name);
        if !util::extension_allowed(Path::new(&name), &["png", "jpg", "jpeg", "webp"]) {
            return Err("圖片檔名副檔名不支援（png/jpg/jpeg/webp）".into());
        }
        let path = unique_in_dir(&dir, &name)?;
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        grant_asset_file(&app, &path);
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 解碼前端傳來的圖片 base64 並驗證：大小上限、真的是圖片、像素上限。
fn decode_image_bytes(base64_data: &str) -> Result<Vec<u8>, String> {
    if base64_data.len() as u64 > MAX_IMAGE_BYTES * 4 / 3 + 1024 {
        return Err("圖片資料太大（上限 64MB）".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data)
        .map_err(|e| format!("圖片資料解碼失敗：{e}"))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("圖片資料太大（上限 64MB）".into());
    }
    let img = image::load_from_memory(&bytes)
        .map_err(|_| "圖片資料格式不正確".to_string())?;
    check_pixel_cap(img.width(), img.height())?;
    Ok(bytes)
}

/// 匯出圖檔：副檔名白名單（png/jpg/jpeg）且檔頭 magic 必須與副檔名一致，
/// 避免把 PNG bytes 寫進 .jpg 之類的不一致檔案。
fn export_image_format_ok(path: &Path, bytes: &[u8]) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpg" | "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        _ => false,
    }
}

/// 匯出圖檔到使用者在存檔視窗選的路徑（PNG/JPG，覆寫由系統存檔視窗確認）。
/// 路徑安全：只寫副檔名白名單、檔頭與副檔名一致、非敏感目錄、父目錄存在。
#[tauri::command]
async fn save_image_bytes_to(
    app: AppHandle,
    window: WebviewWindow,
    base64_data: String,
    path: String,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = decode_image_bytes(&base64_data)?;
        let target = PathBuf::from(path.trim());
        if !export_image_format_ok(&target, &bytes) {
            return Err("匯出圖檔只支援 PNG / JPG，且副檔名須與格式一致".into());
        }
        if is_sensitive_path(&target) {
            return Err("不能匯出到系統敏感目錄".into());
        }
        let parent_ok = target
            .parent()
            .map(|p| p.as_os_str().is_empty() || p.is_dir())
            .unwrap_or(false);
        if !parent_ok {
            return Err("匯出目錄不存在".into());
        }
        std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
        grant_asset_file(&app, &target);
        Ok(target.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 專案分頁自動存檔：寫回原 .screencut.json（無儲存按鈕）。
/// 路徑安全：既有檔案、檔名須 .screencut.json 結尾、非敏感目錄、
/// 內容須為 screencuta-project JSON，原子寫（同目錄 temp + rename）。
#[tauri::command]
async fn write_scene_project(
    window: WebviewWindow,
    path: String,
    content: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if content.len() as u64 > MAX_TEXT_BYTES {
            return Err("專案檔太大（上限 96MB）".into());
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&content).map_err(|_| "專案內容不是有效的 JSON".to_string())?;
        if parsed.get("format").and_then(|v| v.as_str()) != Some("screencuta-project") {
            return Err("不是 ScreenCutA 專案檔".into());
        }
        let canonical = std::fs::canonicalize(&path)
            .map_err(|_| format!("檔案不存在：{path}"))?;
        if !canonical.is_file()
            || !canonical
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase().ends_with(".screencut.json"))
                .unwrap_or(false)
        {
            return Err("只能自動儲存 .screencut.json 專案檔".into());
        }
        if is_sensitive_path(&canonical) {
            return Err("不能寫入系統敏感目錄".into());
        }
        let dir = canonical.parent().ok_or("專案檔目錄不存在")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp = dir.join(format!(
            ".screencut-project-{}-{}.tmp",
            std::process::id(),
            nanos
        ));
        std::fs::write(&temp, &content).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&temp, &canonical) {
            let _ = std::fs::remove_file(&temp);
            return Err(e.to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_file_base64(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let canonical = validate_read_path(&path, IMAGE_EXTS, MAX_IMAGE_BYTES)?;
        grant_asset_file(&app, &canonical);
        let bytes = std::fs::read(&canonical).map_err(|e| e.to_string())?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_text_file(window: WebviewWindow, path: String) -> Result<String, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let canonical = validate_read_path(&path, &["json"], MAX_TEXT_BYTES)?;
        let file_name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !file_name.ends_with(".screencut.json") {
            return Err("只能開啟 ScreenCutA 專案檔（.screencut.json）".into());
        }
        std::fs::read_to_string(&canonical).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn copy_image_file(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || copy_image_file_inner(&app, &path))
        .await
        .map_err(|e| e.to_string())?
}

/// 前端傳 base64 PNG 直接寫剪貼簿，不落檔。
#[tauri::command]
async fn copy_image_base64(
    app: AppHandle,
    window: WebviewWindow,
    data: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if data.len() as u64 > MAX_IMAGE_BYTES * 4 / 3 + 1024 {
            return Err("圖片資料太大（上限 64MB）".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&data)
            .map_err(|e| format!("圖片資料解碼失敗：{e}"))?;
        let img = image::load_from_memory(&bytes)
            .map_err(|_| "圖片資料格式不正確".to_string())?;
        write_rgba_to_clipboard(&app, img.to_rgba8())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardImage {
    data_url: String,
    width: u32,
    height: u32,
}

/// 讀剪貼簿圖片的 RGBA 像素。剪貼簿沒有圖片（或讀取失敗無法區分原因）回 Ok(None)，
/// 不把「無圖片」當錯誤。尺寸為 0 也視為無圖片；像素過大或資料不完整才 Err。
fn read_clipboard_rgba(app: &AppHandle) -> Result<Option<(Vec<u8>, u32, u32)>, String> {
    let image = match app.clipboard().read_image() {
        Ok(image) => image,
        Err(_) => return Ok(None),
    };
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Ok(None);
    }
    if width as u64 * height as u64 > MAX_PIXELS {
        return Err("剪貼簿圖片像素過大".into());
    }
    let rgba = image.rgba().to_vec();
    if rgba.len() as u64 != width as u64 * height as u64 * 4 {
        return Err("剪貼簿圖片資料不完整".into());
    }
    Ok(Some((rgba, width, height)))
}

fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut buf = Vec::new();
    image::codecs::png::PngEncoder::new(std::io::Cursor::new(&mut buf))
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG 編碼失敗：{e}"))?;
    Ok(buf)
}

/// 讀剪貼簿圖片回前端（PNG data URL，不落檔）；無圖片回 null。
#[tauri::command]
async fn read_clipboard_image(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<ClipboardImage>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some((rgba, width, height)) = read_clipboard_rgba(&app)? else {
            return Ok(None);
        };
        let png = encode_png(&rgba, width, height)?;
        Ok(Some(ClipboardImage {
            data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(png)
            ),
            width,
            height,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 剪貼簿圖片指紋（尺寸 + RGBA FNV-1a hash）：前端判斷系統剪貼簿
/// 是否已被外部內容取代，不必把整張圖傳回前端。無圖片回 null。
fn clipboard_fingerprint(width: u32, height: u32, rgba: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in width.to_le_bytes().iter().chain(height.to_le_bytes().iter()).chain(rgba.iter()) {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{width}x{height}:{hash:016x}")
}

#[tauri::command]
async fn clipboard_image_fingerprint(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<String>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some((rgba, width, height)) = read_clipboard_rgba(&app)? else {
            return Ok(None);
        };
        Ok(Some(clipboard_fingerprint(width, height, &rgba)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 把剪貼簿圖片存成 PNG 到截圖目錄；無圖片回 null。
#[tauri::command]
async fn paste_clipboard_image(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<CaptureResult>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some((rgba, width, height)) = read_clipboard_rgba(&app)? else {
            return Ok(None);
        };
        let png = encode_png(&rgba, width, height)?;
        let dir = settings::load(&app).screenshot_dir;
        let name = format!(
            "paste-{}.png",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let path = unique_in_dir(&dir, &name)?;
        std::fs::write(&path, png).map_err(|e| e.to_string())?;
        grant_asset_file(&app, &path);
        Ok(Some(CaptureResult {
            path: path.to_string_lossy().into_owned(),
            width,
            height,
            kind: "paste".into(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn thumb_cache_key(path: &Path, modified_ms: i64, size_bytes: u64) -> String {
    // FNV-1a：路徑+修改時間+大小，檔案變更後縮圖自動失效
    let mut hash: u64 = 0xcbf29ce484222325;
    let seed = format!("{}|{modified_ms}|{size_bytes}", path.to_string_lossy());
    for b in seed.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// 縮圖快取檔路徑（app cache/thumbs/<key>.jpg），不建立目錄。
/// key 由路徑字串+mtime+size 決定：呼叫端必須傳與 list_history 相同形式的
/// 路徑（儲存目錄字串 + 檔名），否則同一檔案會算出不同 key、快取永遠對不上。
fn thumb_cache_path(
    app: &AppHandle,
    path: &Path,
    modified_ms: i64,
    size_bytes: u64,
) -> Option<PathBuf> {
    let cache_dir = app.path().app_cache_dir().ok()?.join("thumbs");
    Some(cache_dir.join(format!(
        "{}.jpg",
        thumb_cache_key(path, modified_ms, size_bytes)
    )))
}

/// 只查既有縮圖快取、不產生（list 用，避免同步產生上萬張縮圖卡住清單）。
fn cached_thumbnail_path(
    app: &AppHandle,
    path: &Path,
    kind: &str,
    modified_ms: i64,
    size_bytes: u64,
) -> Option<String> {
    if kind == "scene" {
        return None;
    }
    let thumb = thumb_cache_path(app, path, modified_ms, size_bytes)?;
    thumb
        .is_file()
        .then(|| thumb.to_string_lossy().into_owned())
}

/// 產生/取得歷史縮圖（app cache/thumbs）。失敗回 None，前端 fallback 原圖。
fn ensure_thumbnail(
    app: &AppHandle,
    path: &Path,
    kind: &str,
    modified_ms: i64,
    size_bytes: u64,
    ffmpeg_configured: &str,
) -> Option<String> {
    let thumb = thumb_cache_path(app, path, modified_ms, size_bytes)?;
    if let Some(cache_dir) = thumb.parent() {
        std::fs::create_dir_all(cache_dir).ok()?;
    }
    if thumb.is_file() {
        return Some(thumb.to_string_lossy().into_owned());
    }
    let ok = match kind {
        "image" | "gif" => image::open(path)
            .map(|img| {
                img.thumbnail(320, 320)
                    .to_rgb8()
                    .save(&thumb)
                    .is_ok()
            })
            .unwrap_or(false),
        "video" => match ffmpeg::find_ffmpeg(ffmpeg_configured) {
            Some(ffmpeg_path) => {
                // 先試 0.5 秒，太短的影片 fallback 0 秒
                let mut done = false;
                for at in ["0.500", "0.000"] {
                let args = vec![
                    "-nostats".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-n".to_string(),
                    "-ss".to_string(),
                    at.to_string(),
                    "-i".to_string(),
                    path.to_string_lossy().into_owned(),
                    "-map".to_string(),
                    "0:v:0".to_string(),
                    "-frames:v".to_string(),
                    "1".to_string(),
                    "-vf".to_string(),
                    "scale=320:-2".to_string(),
                    thumb.to_string_lossy().into_owned(),
                ];
                if ffmpeg::run(&ffmpeg_path, &args).is_ok() && thumb.is_file() {
                    done = true;
                    break;
                }
                }
                done
            }
            None => false,
        },
        _ => false,
    };
    if ok {
        Some(thumb.to_string_lossy().into_owned())
    } else {
        let _ = std::fs::remove_file(&thumb);
        None
    }
}

/// get_thumbnail 的路徑守衛：canonical 後父目錄必須正好是某個儲存目錄
/// （擋目錄外、子目錄、../ 與 symlink 指向外面）、副檔名 image/gif/video
/// 白名單、非敏感路徑。回傳 (canonical 路徑, 命中的儲存目錄字串)；
/// 儲存目錄字串供呼叫端重組 list_history 形式的路徑算縮圖 key。
fn validate_history_path(path: &str, dirs: &[&str]) -> Result<(PathBuf, String), String> {
    if !util::ffmpeg_input_string_ok(path) {
        return Err("不接受 URL 或協定形式的路徑".into());
    }
    let canonical = util::strip_verbatim_prefix(
        std::fs::canonicalize(path).map_err(|_| format!("檔案不存在：{path}"))?,
    );
    if !canonical.is_file() {
        return Err("路徑不是檔案".into());
    }
    if is_sensitive_path(&canonical) {
        return Err("不允許讀取系統目錄內的檔案".into());
    }
    if !util::extension_allowed(&canonical, IMAGE_EXTS)
        && !util::extension_allowed(&canonical, VIDEO_EXTS)
    {
        return Err("此檔案類型沒有縮圖".into());
    }
    for dir in dirs {
        if let Ok(root) = std::fs::canonicalize(dir) {
            let root = util::strip_verbatim_prefix(root);
            if canonical.parent() == Some(root.as_path()) {
                return Ok((canonical, dir.to_string()));
            }
        }
    }
    Err("只能取得 ScreenCutA 儲存目錄內檔案的縮圖".into())
}

/// 依需求產生/取得單一歷史檔案的縮圖（list 不再同步產生，前端顯示時逐張要）。
/// 產生失敗回 null，前端 fallback 原圖/佔位圖。
#[tauri::command]
async fn get_thumbnail(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<Option<String>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let s = settings::load(&app);
        let (canonical, dir) =
            validate_history_path(&path, &[&s.screenshot_dir, &s.video_dir])?;
        let ext = canonical
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let kind = match ext.as_str() {
            "gif" => "gif",
            "mp4" | "mov" | "mkv" | "webm" => "video",
            _ => "image",
        };
        let metadata = std::fs::metadata(&canonical).ok();
        let modified_ms = metadata
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
        // 用 list_history 形式的路徑（儲存目錄字串 + 原檔名）算 key，
        // 之後 list 才能直接命中這次產生的快取。
        let file_name = Path::new(&path)
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        let list_path = Path::new(&dir).join(file_name);
        let thumb = ensure_thumbnail(
            &app,
            &list_path,
            kind,
            modified_ms,
            size_bytes,
            &s.ffmpeg_path,
        );
        if let Some(thumb) = &thumb {
            grant_asset_file(&app, Path::new(thumb));
        }
        Ok(thumb)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_history(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Vec<HistoryItem>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let s = settings::load(&app);
        grant_asset_scope(&app, &s);
        // 錄製中的檔案不進歷史清單
        let recording_path: Option<PathBuf> = {
            let state = app.state::<AppState>();
            let slot = lock(&state.recorder);
            match &*slot {
                RecorderSlot::Recording(h) => Some(h.output_path().clone()),
                _ => None,
            }
        };
        let mut items = Vec::new();
        for dir in [&s.screenshot_dir, &s.video_dir] {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                if recording_path.as_ref() == Some(&path) {
                    continue;
                }
                // sidecar 伴隨標註檔不列成 scene
                if path
                    .file_name()
                    .map(|n| is_sidecar_name(&n.to_string_lossy()))
                    .unwrap_or(false)
                {
                    continue;
                }
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let kind = match ext.as_str() {
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" => "image",
                    "gif" => "gif",
                    "mp4" | "mov" | "mkv" | "webm" => "video",
                    "json"
                        if path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_lowercase().ends_with(".screencut.json"))
                            .unwrap_or(false) =>
                    {
                        "scene"
                    }
                    _ => continue,
                };
                let metadata = entry.metadata().ok();
                let modified_ms = metadata
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
                let has_project = kind == "video" && sidecar_path_for(&path).is_file();
                items.push(HistoryItem {
                    path: path.to_string_lossy().into_owned(),
                    name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    kind: kind.to_string(),
                    size_bytes,
                    modified_ms,
                    thumb_path: None,
                    has_project,
                });
            }
        }
        items.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
        items.truncate(20000);
        // 不同步產生縮圖（上萬筆會卡住清單）：只填既有快取，
        // 缺的由前端顯示時逐張呼叫 get_thumbnail。
        for item in &mut items {
            item.thumb_path = cached_thumbnail_path(
                &app,
                Path::new(&item.path),
                &item.kind,
                item.modified_ms,
                item.size_bytes,
            );
        }
        items
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_file(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let s = settings::load(&app);
        // canonicalize 比對：擋 ../ 與 symlink 指向目錄外
        let target = std::fs::canonicalize(&path)
            .map_err(|_| format!("檔案不存在：{path}"))?;
        if !target.is_file() {
            return Err("只能刪除檔案".into());
        }
        if std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("不刪除符號連結".into());
        }
        if !util::extension_allowed(
            &target,
            &["png", "jpg", "jpeg", "webp", "bmp", "gif", "mp4", "mov", "mkv", "webm", "json"],
        ) || (target.extension().map(|e| e == "json").unwrap_or(false)
            && !target
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase().ends_with(".screencut.json"))
                .unwrap_or(false))
        {
            return Err("此檔案類型不允許刪除".into());
        }
        let matched_dir = [&s.screenshot_dir, &s.video_dir]
            .iter()
            .find(|dir| {
                std::fs::canonicalize(dir)
                    .map(|root| target.parent() == Some(root.as_path()))
                    .unwrap_or(false)
            })
            .map(|dir| dir.to_string());
        let Some(matched_dir) = matched_dir else {
            return Err("只能刪除 ScreenCutA 儲存目錄內的檔案".into());
        };
        // 刪前先算縮圖快取路徑（刪後就拿不到 mtime/size 了）；
        // key 用 list_history 形式的路徑（儲存目錄字串 + 原檔名）。
        let metadata = std::fs::metadata(&target).ok();
        let modified_ms = metadata
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
        let file_name = Path::new(&path)
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        let thumb = thumb_cache_path(
            &app,
            &Path::new(&matched_dir).join(file_name),
            modified_ms,
            size_bytes,
        );
        std::fs::remove_file(&target).map_err(|e| e.to_string())?;
        // 一併清掉縮圖快取（失敗不影響主刪除結果）
        if let Some(thumb) = thumb {
            let _ = std::fs::remove_file(&thumb);
        }
        // 圖片/影片刪除成功後一併清掉 sidecar（標註/剪輯專案，失敗不影響主刪除結果）
        if util::extension_allowed(&target, IMAGE_EXTS)
            || util::extension_allowed(&target, VIDEO_EXTS)
        {
            let sidecar = sidecar_path_for(&target);
            if sidecar.exists() {
                let _ = std::fs::remove_file(&sidecar);
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 截圖分頁清單：只掃 screenshot_dir 的圖片（modified 降冪、上限 100、
/// thumb_path 只填既有快取，缺的由前端呼叫 get_thumbnail）。
#[tauri::command]
async fn list_screenshot_tabs(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Vec<HistoryItem>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let s = settings::load(&app);
        grant_asset_scope(&app, &s);
        let mut items = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&s.screenshot_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let kind = match ext.as_str() {
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" => "image",
                    "gif" => "gif",
                    _ => continue,
                };
                let metadata = entry.metadata().ok();
                let modified_ms = metadata
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
                items.push(HistoryItem {
                    path: path.to_string_lossy().into_owned(),
                    name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    kind: kind.to_string(),
                    size_bytes,
                    modified_ms,
                    thumb_path: None,
                    has_project: false,
                });
            }
        }
        items.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
        items.truncate(100);
        // 同 list_history：只填既有縮圖快取，不同步產生
        for item in &mut items {
            item.thumb_path = cached_thumbnail_path(
                &app,
                Path::new(&item.path),
                &item.kind,
                item.modified_ms,
                item.size_bytes,
            );
        }
        items
    })
    .await
    .map_err(|e| e.to_string())
}

/// 讀圖片的 sidecar 伴隨標註檔；不存在回 Ok(None)。
#[tauri::command]
async fn read_sidecar(window: WebviewWindow, path: String) -> Result<Option<String>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let canonical_image = validate_read_path(&path, IMAGE_EXTS, MAX_IMAGE_BYTES)?;
        let sidecar = sidecar_path_for(&canonical_image);
        if !sidecar.exists() {
            return Ok(None);
        }
        let canonical_sidecar = util::strip_verbatim_prefix(
            std::fs::canonicalize(&sidecar).map_err(|e| e.to_string())?,
        );
        if !canonical_sidecar.is_file() {
            return Err("標註檔不是檔案".into());
        }
        // sidecar 必須與圖片同目錄（擋 symlink 指到別處）
        if canonical_sidecar.parent() != canonical_image.parent() {
            return Err("標註檔不在圖片所在目錄".into());
        }
        let expected_name = format!(
            "{}.screencut.json",
            canonical_image
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        if canonical_sidecar.file_name().map(|n| n.to_string_lossy().into_owned())
            != Some(expected_name)
        {
            return Err("標註檔檔名不正確".into());
        }
        let len = std::fs::metadata(&canonical_sidecar)
            .map(|m| m.len())
            .unwrap_or(0);
        if len > MAX_TEXT_BYTES {
            return Err("標註檔太大（上限 96MB）".into());
        }
        std::fs::read_to_string(&canonical_sidecar)
            .map(Some)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 覆寫 sidecar 前保護損壞的既有檔（S1-2）：既有檔不存在或內容為
/// 合法 ScreenCutA JSON（format 相符且 annotations 為陣列）→ 不備份；
/// 損壞/格式不符/過大 → 改名備份為 `<檔名>.bak`（已存在加時間戳），
/// 備份失敗回 Err 禁止覆寫，不靜默吞掉使用者的舊標註。
fn backup_corrupt_sidecar(sidecar: &Path, expected_format: &str) -> Result<Option<PathBuf>, String> {
    if !sidecar.exists() {
        return Ok(None);
    }
    let valid = std::fs::metadata(sidecar)
        .map(|m| m.len() <= MAX_TEXT_BYTES)
        .unwrap_or(false)
        && std::fs::read_to_string(sidecar)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .map(|v| {
                v.get("format").and_then(|f| f.as_str()) == Some(expected_format)
                    && v.get("annotations").map(|a| a.is_array()).unwrap_or(false)
            })
            .unwrap_or(false);
    if valid {
        return Ok(None);
    }
    let mut bak = sidecar.with_extension("json.bak");
    if bak.exists() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        bak = sidecar.with_extension(format!("json.{stamp}.bak"));
    }
    std::fs::rename(sidecar, &bak)
        .map_err(|e| format!("既有標註檔損壞且備份失敗，已取消覆寫：{e}"))?;
    Ok(Some(bak))
}

/// 寫圖片的 sidecar 伴隨標註檔；只允許截圖目錄內的圖片，原子寫入（temp + rename）。
#[tauri::command]
async fn write_sidecar(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    content: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if content.len() as u64 > MAX_TEXT_BYTES {
            return Err("標註檔太大（上限 96MB）".into());
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&content).map_err(|_| "標註內容不是有效的 JSON".to_string())?;
        if parsed.get("format").and_then(|v| v.as_str()) != Some("screencuta-sidecar") {
            return Err("不是 ScreenCutA 標註檔（sidecar）".into());
        }
        let canonical_image = std::fs::canonicalize(&path)
            .map_err(|_| format!("檔案不存在：{path}"))?;
        if !canonical_image.is_file() {
            return Err("路徑不是檔案".into());
        }
        if !util::extension_allowed(&canonical_image, IMAGE_EXTS) {
            return Err(format!(
                "不支援的檔案類型（允許：{}）",
                IMAGE_EXTS.join(", ")
            ));
        }
        let s = settings::load(&app);
        let screenshot_root = std::fs::canonicalize(&s.screenshot_dir)
            .map_err(|_| "只能為截圖目錄內的圖片儲存標註".to_string())?;
        if canonical_image.parent() != Some(screenshot_root.as_path()) {
            return Err("只能為截圖目錄內的圖片儲存標註".into());
        }
        let sidecar = sidecar_path_for(&canonical_image);
        backup_corrupt_sidecar(&sidecar, "screencuta-sidecar")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp = screenshot_root.join(format!(
            ".screencut-sidecar-{}-{}.tmp",
            std::process::id(),
            nanos
        ));
        std::fs::write(&temp, &content).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&temp, &sidecar) {
            let _ = std::fs::remove_file(&temp);
            return Err(e.to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 影片剪輯專案 sidecar 上限（段/標註/關鍵幀 JSON，16MB 綽綽有餘）。
const MAX_VIDEO_PROJECT_BYTES: u64 = 16 * 1024 * 1024;

/// 驗證影片路徑並回傳 (canonical 影片, sidecar 路徑)。
/// sidecar 固定為影片同目錄 `<影片檔名>.screencut.json`，不接受任意路徑。
fn video_project_paths(path: &str) -> Result<(PathBuf, PathBuf), String> {
    if std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err("不處理符號連結的影片專案".into());
    }
    let canonical = util::strip_verbatim_prefix(
        std::fs::canonicalize(path).map_err(|_| format!("影片不存在：{path}"))?,
    );
    if !canonical.is_file() {
        return Err("路徑不是檔案".into());
    }
    if !util::extension_allowed(&canonical, VIDEO_EXTS) {
        return Err(format!(
            "不支援的影片類型（允許：{}）",
            VIDEO_EXTS.join(", ")
        ));
    }
    let sidecar = sidecar_path_for(&canonical);
    Ok((canonical, sidecar))
}

/// 讀影片剪輯專案 sidecar；不存在回 Ok(None)，損壞由前端 parse 明示降級。
#[tauri::command]
async fn read_video_project(window: WebviewWindow, path: String) -> Result<Option<String>, String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (canonical, sidecar) = video_project_paths(&path)?;
        if !sidecar.exists() {
            return Ok(None);
        }
        let canonical_sidecar = util::strip_verbatim_prefix(
            std::fs::canonicalize(&sidecar).map_err(|e| e.to_string())?,
        );
        if !canonical_sidecar.is_file() || canonical_sidecar.parent() != canonical.parent() {
            return Err("剪輯專案檔不在影片所在目錄".into());
        }
        let len = std::fs::metadata(&canonical_sidecar).map(|m| m.len()).unwrap_or(0);
        if len > MAX_VIDEO_PROJECT_BYTES {
            return Err("剪輯專案檔太大（上限 16MB）".into());
        }
        std::fs::read_to_string(&canonical_sidecar)
            .map(Some)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 寫影片剪輯專案 sidecar（自動存檔）：格式驗證 + 原子寫入（temp + rename）。
#[tauri::command]
async fn write_video_project(
    window: WebviewWindow,
    path: String,
    content: String,
) -> Result<(), String> {
    require_main(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        if content.len() as u64 > MAX_VIDEO_PROJECT_BYTES {
            return Err("剪輯專案檔太大（上限 16MB）".into());
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&content).map_err(|_| "專案內容不是有效的 JSON".to_string())?;
        if parsed.get("format").and_then(|v| v.as_str()) != Some("screencuta-video-project") {
            return Err("不是 ScreenCutA 影片剪輯專案檔".into());
        }
        let (canonical, sidecar) = video_project_paths(&path)?;
        let dir = canonical
            .parent()
            .ok_or_else(|| "影片路徑沒有目錄".to_string())?
            .to_path_buf();
        backup_corrupt_sidecar(&sidecar, "screencuta-video-project")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp = dir.join(format!(
            ".screencut-video-project-{}-{}.tmp",
            std::process::id(),
            nanos
        ));
        std::fs::write(&temp, &content).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&temp, &sidecar) {
            let _ = std::fs::remove_file(&temp);
            return Err(e.to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // single-instance 必須最先註冊；第二個實例只喚醒既有視窗
        // （但若第二個實例是開機自動啟動觸發的，不跳視窗打擾使用者）
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !has_autostart_arg(args.iter()) {
                show_main(app);
            }
        }))
        // 開機自動啟動：Windows HKCU Run / macOS LaunchAgent / Linux XDG autostart，
        // 皆使用者層級；啟動命令附加 --autostart 供 setup 判定縮托盤
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_ARG]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(AppState::default())
        .setup(|app| {
            let handle = app.handle().clone();
            if let Ok(data_dir) = handle.path().app_data_dir() {
                ffmpeg::set_app_ffmpeg_dir(data_dir.join("ffmpeg"));
                whisper::set_app_whisper_dir(data_dir.join("whisper"));
            }
            let settings = settings::load(&handle);
            grant_asset_scope(&handle, &settings);
            match setup_tray(&handle) {
                Ok(()) => {
                    handle
                        .state::<AppState>()
                        .tray_ok
                        .store(true, Ordering::SeqCst);
                }
                Err(e) => {
                    eprintln!("[ScreenCutA] 系統托盤建立失敗：{e}");
                    emit_app_error(&handle, format!("系統托盤建立失敗：{e}"));
                }
            }
            if let Err(e) = register_hotkeys(&handle, &settings) {
                eprintln!("[ScreenCutA] 快捷鍵註冊失敗：{e}");
            }
            // 主視窗在 tauri.conf.json 設 visible:false，避免自動啟動先閃視窗；
            // 手動啟動在此顯示，自動啟動（--autostart）維持隱藏縮托盤。
            // 托盤建立失敗時沒有入口，自動啟動也顯示視窗，避免 app 消失。
            let autostart_launch = has_autostart_arg(std::env::args().skip(1));
            let tray_ok = handle.state::<AppState>().tray_ok.load(Ordering::SeqCst);
            if !autostart_launch || !tray_ok {
                show_main(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            match window.label() {
                "main" => {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        if app.state::<AppState>().tray_ok.load(Ordering::SeqCst) {
                            // 有托盤：縮到托盤（托盤選單可真正結束）
                            api.prevent_close();
                            let _ = window.hide();
                        } else {
                            // 無托盤：正常關閉，但先停止錄製收尾再結束
                            api.prevent_close();
                            quit_app(app);
                        }
                    }
                }
                "overlay" => {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        let state = app.state::<AppState>();
                        let suppress = state.overlay_suppress_cleanup.load(Ordering::SeqCst);
                        if suppress > 0 {
                            state
                                .overlay_suppress_cleanup
                                .store(suppress - 1, Ordering::SeqCst);
                        } else if lock(&state.pending_region).take().is_some() {
                            // overlay 被外部關閉（Alt+F4 等）：清理並恢復主視窗
                            show_main(app);
                        }
                    }
                }
                "recbar" => {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        // 控制條被外部關閉：待命/預覽清 session 恢復主視窗；
                        // 錄製中只關邊框不中斷（熱鍵/托盤仍可停止）
                        let phase = lock(&app.state::<AppState>().record_session)
                            .as_ref()
                            .map(|s| s.phase.clone());
                        if phase.as_deref() != Some("recording") {
                            *lock(&app.state::<AppState>().record_session) = None;
                            close_rec_frame_windows(app);
                            show_main(app);
                        }
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_launch_target,
            get_settings,
            save_settings,
            list_monitors,
            list_windows,
            capture_fullscreen,
            capture_window,
            start_region_select,
            get_pending_region,
            finish_region_select,
            cancel_region_select,
            start_recording,
            pause_recording,
            resume_recording,
            stop_recording,
            recording_status,
            get_record_session,
            record_session_begin,
            record_session_cancel,
            record_session_update,
            record_preview_rename,
            record_preview_save_as,
            record_preview_copy_file,
            record_preview_open_trim,
            record_preview_delete,
            record_preview_close,
            ffmpeg_status,
            download_ffmpeg,
            whisper_status,
            download_whisper,
            transcribe_video,
            cancel_whisper,
            save_srt_file,
            probe_video,
            export_segments,
            export_gif_segments,
            timeline_assets,
            extract_frame,
            save_image_bytes,
            save_image_bytes_to,
            write_scene_project,
            read_file_base64,
            read_text_file,
            copy_image_file,
            copy_image_base64,
            read_clipboard_image,
            clipboard_image_fingerprint,
            paste_clipboard_image,
            get_thumbnail,
            list_history,
            delete_file,
            list_screenshot_tabs,
            read_sidecar,
            write_sidecar,
            read_video_project,
            write_video_project,
            ocr::ocr_capability,
            ocr::ocr_recognize,
            track_face,
            track_object,
            track_text,
            ocr_text_probe,
            cancel_face_track,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ScreenCutA");
}

/// CLI 跟隨測試（debug only）：`--track-test <影片> <x> <y> <w> <h> [face|object|text]`，輸出 JSON。
/// text 模式需 SCREENCUTA_OCR_CACHE_DIR 指向已複製 OneOCR 三檔的目錄。
#[cfg(debug_assertions)]
pub fn cli_track_test(video: &str, x: f64, y: f64, w: f64, h: f64, mode: &str) -> i32 {
    let run = || -> Result<serde_json::Value, String> {
        let input = ffmpeg::validate_input_file(video, VIDEO_EXTS)?;
        let ffmpeg_path = ffmpeg::find_ffmpeg("")
            .ok_or_else(|| "找不到 ffmpeg".to_string())?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let initial = track::FaceBox { x, y, width: w, height: h };
        let progress = |done: usize, total: usize| eprintln!("progress {done}/{total}");
        let result = if mode == "text" || mode == "textall" {
            track::track_text(
                None, &ffmpeg_path, &input, 0.0, info.duration_secs,
                initial, info.width, info.height,
                if mode == "textall" { Some("目標*".to_string()) } else { None },
                mode == "textall", info.fps, &progress,
            )?
        } else if mode == "object" {
            track::track_object(
                &ffmpeg_path, &input, 0.0, info.duration_secs,
                initial, info.width, info.height, info.fps, &progress,
            )?
        } else {
            track::track_face(
                &ffmpeg_path, &input, 0.0, info.duration_secs,
                initial, info.width, info.height, info.fps, &progress,
            )?
        };
        serde_json::to_value(&result).map_err(|e| e.to_string())
    };
    match run() {
        Ok(v) => { println!("{v}"); 0 }
        Err(e) => { eprintln!("track-test failed: {e}"); 1 }
    }
}

/// CLI Whisper 測試（debug only）：`--whisper-test <whisper目錄> <影片>`
/// 先 download_and_install（已就緒跳過）再 transcribe，段落 JSON 輸出 stdout。
#[cfg(debug_assertions)]
pub fn cli_whisper_test(dir: &str, video: &str) -> i32 {
    let run = || -> Result<serde_json::Value, String> {
        let dest = PathBuf::from(dir);
        let status = whisper::download_and_install(&dest, &|p| {
            eprintln!("download {} {} {}% {}/{}", p.stage, p.part, p.percent, p.downloaded, p.total);
        })?;
        eprintln!("status: {}", serde_json::to_string(&status).unwrap_or_default());
        let input = ffmpeg::validate_input_file(video, VIDEO_EXTS)?;
        let ffmpeg_path = ffmpeg::find_ffmpeg("")
            .ok_or_else(|| "找不到 ffmpeg".to_string())?;
        let info = ffmpeg::probe(&ffmpeg_path, &input.to_string_lossy())?;
        let result = whisper::transcribe(&dest, &ffmpeg_path, &input, info.has_audio, &|p| {
            eprintln!("transcribe {} {}%", p.stage, p.percent);
        })?;
        serde_json::to_value(&result).map_err(|e| e.to_string())
    };
    match run() {
        Ok(v) => { println!("{v}"); 0 }
        Err(e) => { eprintln!("whisper-test failed: {e}"); 1 }
    }
}

/// CLI 自我測試（不開 GUI）：`screencuta --self-test <輸出目錄>`
/// 依序做全螢幕截圖、3 秒錄影、trim、GIF、擷取單格，輸出 JSON 結果。
/// 供開發驗證與未來 CI 使用；產出檔案由呼叫端自行清理。
#[cfg(debug_assertions)]
pub fn cli_self_test(out_dir: &str, record_secs: u64, pause_secs: u64) -> i32 {
    let run = || -> Result<serde_json::Value, String> {
        std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let shot = capture::capture_fullscreen(None, 0, out_dir)?;
        let ffmpeg_path = ffmpeg::find_ffmpeg("")
            .ok_or_else(|| "找不到 ffmpeg".to_string())?;
        let encoder = ffmpeg::encoder_for(&ffmpeg_path);

        // 驗證用：SCREENCUTA_SELFTEST_AUDIO=system|microphone|both|none
        let audio_mode = audio::AudioMode::parse(
            &std::env::var("SCREENCUTA_SELFTEST_AUDIO").unwrap_or_else(|_| "none".into()),
        );
        // 驗證用：SCREENCUTA_SELFTEST_MAGNIFIER=1 開放大鏡，游標繞畫面中心移動
        let magnifier = Arc::new(record::MagnifierShared::default());
        if std::env::var("SCREENCUTA_SELFTEST_MAGNIFIER").is_ok() {
            magnifier.enabled.store(true, Ordering::SeqCst);
            let mag = magnifier.clone();
            std::thread::spawn(move || {
                let start = std::time::Instant::now();
                while mag.enabled.load(Ordering::SeqCst) {
                    let t = start.elapsed().as_secs_f64();
                    *lock(&mag.cursor) = (
                        960.0 + 300.0 * (t * 1.5).cos(),
                        540.0 + 200.0 * (t * 1.5).sin(),
                    );
                    std::thread::sleep(Duration::from_millis(16));
                }
            });
        }
        let handle = record::start_recording(
            RecordTarget {
                monitor_id: None,
                region: None,
                scale_factor: 0.0,
                monitor_origin: (0.0, 0.0),
            },
            24,
            audio_mode,
            out_dir,
            "",
            magnifier.clone(),
            |_| {},
            |_, _| {},
            |_| {},
        )?;
        let wall_start = std::time::Instant::now();
        if pause_secs > 0 && record_secs >= 2 {
            // 真暫停驗證：錄一半、暫停、再錄一半，影片時長應約等於 record_secs
            std::thread::sleep(Duration::from_secs(record_secs / 2));
            handle.set_paused(true)?;
            std::thread::sleep(Duration::from_secs(pause_secs));
            handle.set_paused(false)?;
            std::thread::sleep(Duration::from_secs(record_secs - record_secs / 2));
        } else {
            std::thread::sleep(Duration::from_secs(record_secs));
        }
        let wall_secs = wall_start.elapsed().as_secs_f64();
        let audio_status = handle.status();
        let video_path = handle.stop()?.to_string_lossy().into_owned();
        magnifier.enabled.store(false, Ordering::SeqCst);
        let info = ffmpeg::probe(&ffmpeg_path, &video_path)?;

        let trim_out = derived_output(&video_path, "trim", "mp4");
        ffmpeg::run(
            &ffmpeg_path,
            &util::trim_args(&video_path, &trim_out.to_string_lossy(), 0.5, 2.0, false, encoder),
        )?;
        let trim_info = ffmpeg::probe(&ffmpeg_path, &trim_out.to_string_lossy())?;

        let gif_out = derived_output(&video_path, "clip", "gif");
        ffmpeg::run(
            &ffmpeg_path,
            &util::gif_args(&video_path, &gif_out.to_string_lossy(), 0.0, 2.0, 480, 10),
        )?;

        let frame_out = capture::output_path(out_dir, "frame", "png")?;
        ffmpeg::run(
            &ffmpeg_path,
            &vec![
                "-nostats".into(),
                "-loglevel".into(),
                "error".into(),
                "-n".into(),
                "-ss".into(),
                "1.000".into(),
                "-i".into(),
                video_path.clone(),
                "-map".into(),
                "0:v:0".into(),
                "-frames:v".into(),
                "1".into(),
                frame_out.to_string_lossy().into_owned(),
            ],
        )?;

        let size = |p: &str| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        Ok(serde_json::json!({
            "screenshot": { "path": shot.path, "width": shot.width, "height": shot.height, "sizeBytes": size(&shot.path) },
            "video": { "path": video_path, "durationSecs": info.duration_secs, "width": info.width, "height": info.height, "codec": info.codec, "sizeBytes": size(&video_path) },
            "trim": { "path": trim_out.to_string_lossy(), "durationSecs": trim_info.duration_secs, "sizeBytes": size(&trim_out.to_string_lossy()) },
            "gif": { "path": gif_out.to_string_lossy(), "sizeBytes": size(&gif_out.to_string_lossy()) },
            "frame": { "path": frame_out.to_string_lossy(), "sizeBytes": size(&frame_out.to_string_lossy()) },
            "encoder": encoder,
            "recordSecs": record_secs,
            "pauseSecs": pause_secs,
            "wallSecs": wall_secs,
            "audioMode": audio_status.audio_mode,
            "audioWarning": audio_status.audio_warning,
        }))
    };
    match run() {
        Ok(value) => {
            println!("{}", serde_json::to_string_pretty(&value).unwrap());
            0
        }
        Err(e) => {
            eprintln!("self-test failed: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_arg_detection() {
        assert!(has_autostart_arg(["--autostart"]));
        assert!(has_autostart_arg(["screencuta.exe", "--autostart"]));
        assert!(!has_autostart_arg(["screencuta.exe"]));
        assert!(!has_autostart_arg(["--autostartx"]));
        assert!(!has_autostart_arg([] as [&str; 0]));
    }

    #[test]
    fn clipboard_fingerprint_stable_and_sensitive() {
        let a = clipboard_fingerprint(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]);
        let b = clipboard_fingerprint(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]);
        let c = clipboard_fingerprint(2, 1, &[255, 0, 0, 255, 0, 254, 0, 255]);
        let d = clipboard_fingerprint(1, 2, &[255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert!(a.starts_with("2x1:"));
    }

    #[test]
    fn export_image_format_matches_extension() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0];
        assert!(export_image_format_ok(Path::new("a.png"), &png));
        assert!(export_image_format_ok(Path::new("a.JPG"), &jpg));
        assert!(export_image_format_ok(Path::new("a.jpeg"), &jpg));
        // 副檔名與檔頭不一致擋下
        assert!(!export_image_format_ok(Path::new("a.jpg"), &png));
        assert!(!export_image_format_ok(Path::new("a.png"), &jpg));
        // 白名單外副檔名擋下
        assert!(!export_image_format_ok(Path::new("a.gif"), &png));
        assert!(!export_image_format_ok(Path::new("a.exe"), &png));
        assert!(!export_image_format_ok(Path::new("noext"), &png));
    }

    #[test]
    fn sensitive_path_guard() {
        assert!(is_sensitive_path(Path::new("/etc/passwd.png")));
        assert!(is_sensitive_path(Path::new("C:\\Windows\\x.png")));
        assert!(is_sensitive_path(Path::new("/home/u/.ssh/id.png")));
        assert!(!is_sensitive_path(Path::new("/home/u/Pictures/a.png")));
    }

    #[test]
    fn validate_read_path_whitelist_and_size() {
        let dir = std::env::temp_dir().join(format!("screencuta-lib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("a.png");
        std::fs::write(&img, b"12345").unwrap();
        assert!(validate_read_path(&img.to_string_lossy(), IMAGE_EXTS, 1024).is_ok());
        assert!(validate_read_path(&img.to_string_lossy(), IMAGE_EXTS, 4).is_err());
        assert!(validate_read_path(&img.to_string_lossy(), &["json"], 1024).is_err());
        assert!(validate_read_path("https://example.com/a.png", IMAGE_EXTS, 1024).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delay_cap_and_pixel_cap() {
        assert!(validate_delay(60).is_ok());
        assert!(validate_delay(61).is_err());
        assert!(check_pixel_cap(8000, 8000).is_ok());
        assert!(check_pixel_cap(10000, 10000).is_err());
    }

    #[test]
    fn sidecar_name_and_path() {
        assert!(is_sidecar_name("shot.png.screencut.json"));
        assert!(is_sidecar_name("shot.JPG.screencut.json"));
        assert!(is_sidecar_name("a.b.webp.screencut.JSON"));
        assert!(is_sidecar_name("anim.gif.screencut.json"));
        assert!(!is_sidecar_name("scene.screencut.json"));
        assert!(!is_sidecar_name("shot.png"));
        assert!(is_sidecar_name("shot.mp4.screencut.json")); // 影片剪輯專案 sidecar
        assert!(!is_sidecar_name(".png.screencut.json"));
        assert!(!is_sidecar_name("shot.png.screencut.json.bak"));
        assert_eq!(
            sidecar_path_for(Path::new("/tmp/shots/shot.png")),
            PathBuf::from("/tmp/shots/shot.png.screencut.json")
        );
        assert_eq!(
            sidecar_path_for(Path::new("shot.JPG")),
            PathBuf::from("shot.JPG.screencut.json")
        );
    }

    #[test]
    fn thumb_cache_key_invalidates_on_change() {
        let path = Path::new("/tmp/shots/a.png");
        let key = thumb_cache_key(path, 1_700_000_000_000, 12345);
        // 同路徑+mtime+size 穩定
        assert_eq!(key, thumb_cache_key(path, 1_700_000_000_000, 12345));
        // mtime 或 size 改變 → key 不同（舊縮圖自動失效）
        assert_ne!(key, thumb_cache_key(path, 1_700_000_000_001, 12345));
        assert_ne!(key, thumb_cache_key(path, 1_700_000_000_000, 12346));
        // 不同路徑也不同
        assert_ne!(
            key,
            thumb_cache_key(Path::new("/tmp/shots/b.png"), 1_700_000_000_000, 12345)
        );
    }

    #[test]
    fn validate_history_path_guard() {
        let base = std::env::temp_dir().join(format!(
            "screencuta-history-{}",
            std::process::id()
        ));
        let shots = base.join("shots");
        let videos = base.join("videos");
        let sub = shots.join("sub");
        let outside = base.join("outside");
        for dir in [&shots, &videos, &sub, &outside] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let img = shots.join("a.png");
        let gif = shots.join("b.gif");
        let video = videos.join("c.mp4");
        let nested = sub.join("d.png");
        let external = outside.join("e.png");
        let scene = shots.join("f.screencut.json");
        for f in [&img, &gif, &video, &nested, &external, &scene] {
            std::fs::write(f, b"x").unwrap();
        }
        let dirs = [shots.to_string_lossy().into_owned(), videos.to_string_lossy().into_owned()];
        let dir_refs: Vec<&str> = dirs.iter().map(|d| d.as_str()).collect();

        // 目錄內 image/gif/video 通過，並回報命中的儲存目錄
        let (_, matched) = validate_history_path(&img.to_string_lossy(), &dir_refs).unwrap();
        assert_eq!(matched, dirs[0]);
        assert!(validate_history_path(&gif.to_string_lossy(), &dir_refs).is_ok());
        let (_, matched) = validate_history_path(&video.to_string_lossy(), &dir_refs).unwrap();
        assert_eq!(matched, dirs[1]);
        // 子目錄、目錄外、非白名單副檔名、不存在、URL 形式都拒絕
        assert!(validate_history_path(&nested.to_string_lossy(), &dir_refs).is_err());
        assert!(validate_history_path(&external.to_string_lossy(), &dir_refs).is_err());
        assert!(validate_history_path(&scene.to_string_lossy(), &dir_refs).is_err());
        assert!(validate_history_path(
            &shots.join("missing.png").to_string_lossy(),
            &dir_refs
        )
        .is_err());
        assert!(validate_history_path("https://example.com/a.png", &dir_refs).is_err());
        // ../ 形式指到目錄外也擋
        let traversal = shots.join("..").join("outside").join("e.png");
        assert!(validate_history_path(&traversal.to_string_lossy(), &dir_refs).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn session_cancel_and_finish_cleanup_phases() {
        // starting/recording 不可取消（防 begin/cancel 競態孤兒錄製）
        assert!(can_cancel_session(None));
        assert!(can_cancel_session(Some("standby")));
        assert!(can_cancel_session(Some("preview")));
        assert!(!can_cancel_session(Some("starting")));
        assert!(!can_cancel_session(Some("recording")));
        // finish 失敗：Idle 才收尾，Starting/Stopping 不殺 session
        assert!(finish_failure_should_cleanup(util::RecorderPhase::Idle));
        assert!(!finish_failure_should_cleanup(util::RecorderPhase::Starting));
        assert!(!finish_failure_should_cleanup(util::RecorderPhase::Stopping));
        assert!(!finish_failure_should_cleanup(util::RecorderPhase::Recording));
    }

    #[test]
    fn backup_corrupt_sidecar_only_when_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "screencuta-bak-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sidecar = dir.join("shot.png.screencut.json");
        // 不存在：不備份
        assert!(backup_corrupt_sidecar(&sidecar, "screencuta-sidecar").unwrap().is_none());
        // 合法：不備份、原檔不動
        std::fs::write(&sidecar, r#"{"format":"screencuta-sidecar","version":3,"annotations":[],"groups":[]}"#).unwrap();
        assert!(backup_corrupt_sidecar(&sidecar, "screencuta-sidecar").unwrap().is_none());
        assert!(sidecar.exists());
        // 損壞 JSON：備份為 .bak、原路徑清空供新檔寫入
        std::fs::write(&sidecar, "{oops").unwrap();
        let bak = backup_corrupt_sidecar(&sidecar, "screencuta-sidecar").unwrap().unwrap();
        assert!(bak.to_string_lossy().ends_with(".json.bak"), "{bak:?}");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "{oops");
        assert!(!sidecar.exists());
        // 格式不符（別的 format）：也備份，且不覆蓋既有 .bak（加時間戳）
        std::fs::write(&sidecar, r#"{"format":"other","annotations":[]}"#).unwrap();
        let bak2 = backup_corrupt_sidecar(&sidecar, "screencuta-sidecar").unwrap().unwrap();
        assert_ne!(bak, bak2);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "{oops");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recorder_slot_phases() {
        assert_eq!(RecorderSlot::Idle.phase(), util::RecorderPhase::Idle);
        assert_eq!(RecorderSlot::Starting.phase(), util::RecorderPhase::Starting);
        assert_eq!(RecorderSlot::Stopping.phase(), util::RecorderPhase::Stopping);
        assert!(!RecorderSlot::Starting.phase().can_start());
    }
}
