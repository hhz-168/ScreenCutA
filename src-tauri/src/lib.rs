mod capture;
mod ffmpeg;
mod record;
mod settings;
mod util;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl,
    WebviewWindowBuilder,
};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use capture::{CaptureResult, MonitorInfo, WindowInfo};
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

#[derive(Default)]
struct AppState {
    pending_region: Mutex<Option<PendingRegion>>,
    recorder: Mutex<Option<RecorderHandle>>,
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
        let _ = copy_image_file_inner(app, &result.path);
    }
}

fn copy_image_file_inner(app: &AppHandle, path: &str) -> Result<(), String> {
    let img = image::open(path).map_err(|e| format!("讀取圖片失敗：{e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let tauri_image = tauri::image::Image::new_owned(rgba.into_raw(), w, h);
    app.clipboard()
        .write_image(&tauri_image)
        .map_err(|e| format!("複製到剪貼簿失敗：{e}"))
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
    let dir = settings::load(app).screenshot_dir;
    let result = capture_with_hidden_main(app, delay_secs, || {
        capture::capture_fullscreen(monitor_id, 0, &dir)
    })?;
    maybe_copy_to_clipboard(app, &result);
    Ok(result)
}

fn start_region_select_inner(app: &AppHandle, mode: &str, delay_secs: u64) -> Result<(), String> {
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
    *app.state::<AppState>().pending_region.lock().unwrap() = Some(pending);

    if let Some(old) = app.get_webview_window("overlay") {
        let _ = old.close();
    }
    let overlay = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay".into()))
        .title("ScreenCutA Region")
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .position(logical_x, logical_y)
        .inner_size(logical_w, logical_h)
        .build()
        .map_err(|e| format!("無法建立選取視窗：{e}"))?;
    let _ = overlay.set_position(LogicalPosition::new(logical_x, logical_y));
    let _ = overlay.set_size(LogicalSize::new(logical_w, logical_h));
    let _ = overlay.set_focus();
    Ok(())
}

fn close_overlay(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.close();
    }
}

fn start_recording_inner(
    app: &AppHandle,
    target: RecordTarget,
) -> Result<RecordingStatus, String> {
    let state = app.state::<AppState>();
    {
        let guard = state.recorder.lock().unwrap();
        if guard.is_some() {
            return Err("已經在錄製中".into());
        }
    }
    let s = settings::load(app);
    let app_clone = app.clone();
    let handle = record::start_recording(
        target,
        s.record_fps,
        &s.video_dir,
        &s.ffmpeg_path,
        move |elapsed, paused| {
            let _ = app_clone.emit(
                "recording-tick",
                serde_json::json!({ "elapsedSecs": elapsed, "paused": paused }),
            );
        },
    )?;
    let status = handle.status();
    *state.recorder.lock().unwrap() = Some(handle);
    Ok(status)
}

fn stop_recording_inner(app: &AppHandle) -> Result<String, String> {
    let handle = app
        .state::<AppState>()
        .recorder
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| "目前沒有在錄製".to_string())?;
    let path = handle.stop()?;
    Ok(path.to_string_lossy().into_owned())
}

fn toggle_recording(app: &AppHandle) {
    let is_recording = app.state::<AppState>().recorder.lock().unwrap().is_some();
    if is_recording {
        match stop_recording_inner(app) {
            Ok(path) => {
                show_main(app);
                let _ = app.emit("recording-done", serde_json::json!({ "path": path }));
            }
            Err(e) => {
                let _ = app.emit("capture-error", e);
            }
        }
    } else {
        match start_recording_inner(
            app,
            RecordTarget {
                monitor_id: None,
                region: None,
            },
        ) {
            Ok(_) => show_main(app),
            Err(e) => {
                show_main(app);
                let _ = app.emit("capture-error", e);
            }
        }
    }
}

fn register_hotkeys(app: &AppHandle) {
    let s = settings::load(app);
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let bindings: Vec<(String, &'static str)> = vec![
        (s.hotkey_region.clone(), "region"),
        (s.hotkey_fullscreen.clone(), "fullscreen"),
        (s.hotkey_record.clone(), "record"),
    ];
    for (text, action) in bindings {
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let shortcut = match Shortcut::from_str(&text) {
            Ok(sc) => sc,
            Err(e) => {
                eprintln!("[ScreenCutA] 快捷鍵格式錯誤 {text}: {e}");
                continue;
            }
        };
        let app_clone = app.clone();
        let result = gs.on_shortcut(shortcut, move |_app, _shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let app = app_clone.clone();
            std::thread::spawn(move || match action {
                "region" => {
                    if let Err(e) = start_region_select_inner(&app, "capture", 0) {
                        show_main(&app);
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
                _ => {}
            });
        });
        if let Err(e) = result {
            eprintln!("[ScreenCutA] 註冊快捷鍵失敗 {text}: {e}");
        }
    }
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
                "tray-quit" => app.exit(0),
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
fn get_launch_target() -> Option<serde_json::Value> {
    if let Ok(path) = std::env::var("SCREEN_CUTA_OPEN_IMAGE") {
        if !path.is_empty() {
            let auto_export = std::env::var("SCREEN_CUTA_AUTO_EXPORT").map(|v| v == "1").unwrap_or(false);
            return Some(serde_json::json!({ "kind": "image", "path": path, "autoExport": auto_export }));
        }
    }
    if let Ok(path) = std::env::var("SCREEN_CUTA_OPEN_VIDEO") {
        if !path.is_empty() {
            return Some(serde_json::json!({ "kind": "video", "path": path }));
        }
    }
    None
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    settings::load(&app)
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    // 先驗證快捷鍵格式，避免存入無法註冊的值
    for text in [
        &settings.hotkey_region,
        &settings.hotkey_fullscreen,
        &settings.hotkey_record,
    ] {
        let text = text.trim();
        if !text.is_empty() {
            Shortcut::from_str(text).map_err(|e| format!("快捷鍵格式錯誤「{text}」：{e}"))?;
        }
    }
    settings::save(&app, &settings)?;
    register_hotkeys(&app);
    Ok(settings::load(&app))
}

#[tauri::command]
fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    capture::list_monitors()
}

#[tauri::command]
fn list_windows() -> Result<Vec<WindowInfo>, String> {
    capture::list_windows()
}

#[tauri::command]
async fn capture_fullscreen(
    app: AppHandle,
    monitor_id: Option<u32>,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
    tauri::async_runtime::spawn_blocking(move || do_fullscreen(&app, monitor_id, delay_secs))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_window(
    app: AppHandle,
    window_id: u32,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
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
async fn start_region_select(app: AppHandle, mode: String, delay_secs: u64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = start_region_select_inner(&app, &mode, delay_secs);
        if result.is_err() {
            show_main(&app);
        }
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_pending_region(state: State<AppState>) -> Option<PendingRegionInfo> {
    state.pending_region.lock().unwrap().as_ref().map(|p| {
        PendingRegionInfo {
            image_path: p.image_path.clone(),
            mode: p.mode.clone(),
            monitor_width: p.image_width,
            monitor_height: p.image_height,
            scale_factor: p.scale_factor,
        }
    })
}

#[derive(serde::Deserialize)]
struct RectInput {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[tauri::command]
async fn finish_region_select(app: AppHandle, rect: RectInput) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pending = app
            .state::<AppState>()
            .pending_region
            .lock()
            .unwrap()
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
            // xcap CaptureRegion 單位：Windows 實體像素、macOS point、Linux 像素
            #[cfg(target_os = "macos")]
            let region = util::PhysicalRect {
                x: rect.x.max(0.0) as u32,
                y: rect.y.max(0.0) as u32,
                width: rect.width as u32,
                height: rect.height as u32,
            };
            #[cfg(not(target_os = "macos"))]
            let region = physical;
            show_main(&app);
            let status = start_recording_inner(
                &app,
                RecordTarget {
                    monitor_id: Some(pending.monitor_id),
                    region: Some(region),
                },
            )?;
            let _ = app.emit(
                "recording-tick",
                serde_json::json!({ "elapsedSecs": status.elapsed_secs, "paused": false }),
            );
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
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_region_select(app: AppHandle) {
    *app.state::<AppState>().pending_region.lock().unwrap() = None;
    close_overlay(&app);
    show_main(&app);
}

#[tauri::command]
async fn start_recording(
    app: AppHandle,
    monitor_id: Option<u32>,
) -> Result<RecordingStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        start_recording_inner(
            &app,
            RecordTarget {
                monitor_id,
                region: None,
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn pause_recording(state: State<AppState>) -> Result<RecordingStatus, String> {
    let guard = state.recorder.lock().unwrap();
    let handle = guard.as_ref().ok_or("目前沒有在錄製")?;
    handle.set_paused(true);
    Ok(handle.status())
}

#[tauri::command]
fn resume_recording(state: State<AppState>) -> Result<RecordingStatus, String> {
    let guard = state.recorder.lock().unwrap();
    let handle = guard.as_ref().ok_or("目前沒有在錄製")?;
    handle.set_paused(false);
    Ok(handle.status())
}

#[tauri::command]
async fn stop_recording(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || stop_recording_inner(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn recording_status(state: State<AppState>) -> RecordingStatus {
    match state.recorder.lock().unwrap().as_ref() {
        Some(handle) => handle.status(),
        None => RecordingStatus {
            recording: false,
            paused: false,
            elapsed_secs: 0.0,
            output_path: None,
        },
    }
}

#[tauri::command]
fn ffmpeg_status(app: AppHandle) -> ffmpeg::FfmpegStatus {
    ffmpeg::status(&settings::load(&app).ffmpeg_path)
}

fn require_ffmpeg(app: &AppHandle) -> Result<PathBuf, String> {
    ffmpeg::find_ffmpeg(&settings::load(app).ffmpeg_path)
        .ok_or_else(|| "找不到 ffmpeg，請先執行 scripts/download-ffmpeg.ps1 或安裝系統 ffmpeg（見 README）".to_string())
}

#[tauri::command]
async fn probe_video(app: AppHandle, path: String) -> Result<ffmpeg::VideoInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ffmpeg_path = require_ffmpeg(&app)?;
        ffmpeg::probe(&ffmpeg_path, &path)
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

#[tauri::command]
async fn trim_video(
    app: AppHandle,
    path: String,
    start_secs: f64,
    end_secs: f64,
    reencode: bool,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if end_secs <= start_secs {
            return Err("終點必須大於起點".into());
        }
        let ffmpeg_path = require_ffmpeg(&app)?;
        let encoder = ffmpeg::encoder_for(&ffmpeg_path);
        let output = derived_output(&path, "trim", "mp4");
        let args = util::trim_args(
            &path,
            &output.to_string_lossy(),
            start_secs,
            end_secs,
            reencode,
            encoder,
        );
        ffmpeg::run(&ffmpeg_path, &args)?;
        Ok(output.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_gif(
    app: AppHandle,
    path: String,
    start_secs: f64,
    end_secs: f64,
    width: u32,
    fps: u32,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if end_secs <= start_secs {
            return Err("終點必須大於起點".into());
        }
        let ffmpeg_path = require_ffmpeg(&app)?;
        let output = derived_output(&path, "clip", "gif");
        let args = util::gif_args(
            &path,
            &output.to_string_lossy(),
            start_secs,
            end_secs,
            width,
            fps,
        );
        ffmpeg::run(&ffmpeg_path, &args)?;
        Ok(output.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn extract_frame(
    app: AppHandle,
    path: String,
    at_secs: f64,
) -> Result<CaptureResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ffmpeg_path = require_ffmpeg(&app)?;
        let dir = settings::load(&app).screenshot_dir;
        let output = capture::output_path(&dir, "frame", "png")?;
        let args = vec![
            "-y".to_string(),
            "-ss".to_string(),
            format!("{:.3}", at_secs.max(0.0)),
            "-i".to_string(),
            path,
            "-frames:v".to_string(),
            "1".to_string(),
            output.to_string_lossy().into_owned(),
        ];
        ffmpeg::run(&ffmpeg_path, &args)?;
        let img = image::open(&output).map_err(|e| e.to_string())?;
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
fn save_image_bytes(app: AppHandle, base64_data: String, suggested_name: String) -> Result<String, String> {
    // 前端參數名為 base64（JS 物件 key），Tauri 會轉 camelCase 對應
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&base64_data)
        .map_err(|e| format!("圖片資料解碼失敗：{e}"))?;
    let dir = settings::load(&app).screenshot_dir;
    let name = util::sanitize_file_name(&suggested_name);
    let path = unique_in_dir(&dir, &name)?;
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn save_text_file(app: AppHandle, content: String, suggested_name: String) -> Result<String, String> {
    let dir = settings::load(&app).screenshot_dir;
    let name = util::sanitize_file_name(&suggested_name);
    let path = unique_in_dir(&dir, &name)?;
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn read_file_base64(path: String) -> Result<String, String> {
    let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if metadata.len() > 64 * 1024 * 1024 {
        return Err("檔案太大（上限 64MB）".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    std::fs::read_to_string(&path).map_err(|e| e.to_string())
}

#[tauri::command]
fn copy_image_file(app: AppHandle, path: String) -> Result<(), String> {
    copy_image_file_inner(&app, &path)
}

#[tauri::command]
fn list_history(app: AppHandle) -> Vec<HistoryItem> {
    let s = settings::load(&app);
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
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let kind = match ext.as_str() {
                "png" | "jpg" | "jpeg" | "webp" | "bmp" => "image",
                "gif" => "gif",
                "mp4" | "mov" | "mkv" | "webm" => "video",
                "excalidraw" => "scene",
                _ => continue,
            };
            let metadata = entry.metadata().ok();
            let modified_ms = metadata
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            items.push(HistoryItem {
                path: path.to_string_lossy().into_owned(),
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                kind: kind.to_string(),
                size_bytes: metadata.map(|m| m.len()).unwrap_or(0),
                modified_ms,
            });
        }
    }
    items.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
    items.truncate(120);
    items
}

#[tauri::command]
fn delete_file(app: AppHandle, path: String) -> Result<(), String> {
    // 只允許刪除截圖/錄影目錄內的檔案，避免誤刪系統檔
    let s = settings::load(&app);
    let target = Path::new(&path);
    let allowed = [&s.screenshot_dir, &s.video_dir].iter().any(|dir| {
        target
            .parent()
            .map(|p| p == Path::new(dir.as_str()))
            .unwrap_or(false)
    });
    if !allowed {
        return Err("只能刪除 ScreenCutA 儲存目錄內的檔案".into());
    }
    std::fs::remove_file(target).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(AppState::default())
        .setup(|app| {
            let handle = app.handle().clone();
            if let Err(e) = setup_tray(&handle) {
                eprintln!("[ScreenCutA] 系統托盤建立失敗：{e}");
            }
            register_hotkeys(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            // 主視窗關閉時縮到托盤（托盤選單可真正結束）
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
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
            ffmpeg_status,
            probe_video,
            trim_video,
            export_gif,
            extract_frame,
            save_image_bytes,
            save_text_file,
            read_file_base64,
            read_text_file,
            copy_image_file,
            list_history,
            delete_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ScreenCutA");
}

/// CLI 自我測試（不開 GUI）：`screencuta --self-test <輸出目錄>`
/// 依序做全螢幕截圖、3 秒錄影、trim、GIF、擷取單格，輸出 JSON 結果。
/// 供開發驗證與未來 CI 使用；產出檔案由呼叫端自行清理。
pub fn cli_self_test(out_dir: &str) -> i32 {
    let run = || -> Result<serde_json::Value, String> {
        std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let shot = capture::capture_fullscreen(None, 0, out_dir)?;
        let ffmpeg_path = ffmpeg::find_ffmpeg("")
            .ok_or_else(|| "找不到 ffmpeg".to_string())?;
        let encoder = ffmpeg::encoder_for(&ffmpeg_path);

        let handle = record::start_recording(
            RecordTarget { monitor_id: None, region: None },
            24,
            out_dir,
            "",
            |_, _| {},
        )?;
        std::thread::sleep(Duration::from_secs(3));
        let video_path = handle.stop()?.to_string_lossy().into_owned();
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
                "-y".into(),
                "-ss".into(),
                "1.000".into(),
                "-i".into(),
                video_path.clone(),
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
