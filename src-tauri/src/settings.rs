use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub screenshot_dir: String,
    pub video_dir: String,
    /// editor | clipboard | both | none
    pub after_capture: String,
    pub hotkey_region: String,
    pub hotkey_fullscreen: String,
    pub hotkey_record: String,
    pub record_fps: u32,
    /// zh-TW | en
    pub language: String,
    /// system | light | dark
    pub theme: String,
    /// 空字串 = 自動偵測（app 目錄 sidecar / PATH）
    pub ffmpeg_path: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            screenshot_dir: String::new(),
            video_dir: String::new(),
            after_capture: "editor".into(),
            hotkey_region: "Ctrl+Shift+A".into(),
            hotkey_fullscreen: "Ctrl+Shift+F".into(),
            hotkey_record: "Ctrl+Shift+R".into(),
            record_fps: 24,
            language: "zh-TW".into(),
            theme: "system".into(),
            ffmpeg_path: String::new(),
        }
    }
}

fn settings_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

/// 讀設定；目錄欄位為空時填入預設（Pictures/ScreenCutA、Videos/ScreenCutA）。
pub fn load(app: &AppHandle) -> Settings {
    let mut settings = settings_file(app)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .unwrap_or_default();
    if settings.screenshot_dir.trim().is_empty() {
        if let Ok(pics) = app.path().picture_dir() {
            settings.screenshot_dir = pics.join("ScreenCutA").to_string_lossy().into_owned();
        }
    }
    if settings.video_dir.trim().is_empty() {
        if let Ok(videos) = app.path().video_dir() {
            settings.video_dir = videos.join("ScreenCutA").to_string_lossy().into_owned();
        }
    }
    for dir in [&settings.screenshot_dir, &settings.video_dir] {
        if !dir.trim().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    if settings.record_fps == 0 || settings.record_fps > 60 {
        settings.record_fps = 24;
    }
    settings
}

pub fn save(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let path = settings_file(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())
}
