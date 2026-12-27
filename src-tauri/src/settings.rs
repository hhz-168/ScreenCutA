use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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
    /// 放大鏡切換快捷鍵（預設 Ctrl+Shift+M，舊設定缺欄位補預設）。
    #[serde(default = "default_hotkey_magnifier")]
    pub hotkey_magnifier: String,
    /// 放大鏡倍率（1.5–4，預設 2）與鏡片直徑 px（160–400，預設 240）。
    #[serde(default = "default_magnifier_zoom")]
    pub magnifier_zoom: f64,
    #[serde(default = "default_magnifier_diameter")]
    pub magnifier_diameter: u32,
    pub record_fps: u32,
    /// 錄製音訊來源：none | system | microphone | both（預設 system）。
    /// 舊設定缺欄位時補 system。
    #[serde(default = "default_record_audio")]
    pub record_audio: String,
    /// 錄製前 3-2-1 倒數（預設開，舊設定缺欄位補 true）。
    #[serde(default = "default_true")]
    pub record_countdown: bool,
    /// 錄製完成去向：preview（浮動預覽卡，預設）| trim（直接進剪輯）| none（只回主視窗）。
    #[serde(default = "default_after_record")]
    pub after_record: String,
    /// zh-TW | en
    pub language: String,
    /// 主題 id（參考 FileMgrA）：system | light | dark | midnight | forest |
    /// nord | sepia | sakura | ocean | lavender | amoled | sunset。
    /// 舊設定只有 system/light/dark，原樣對應。
    pub theme: String,
    /// 空字串 = 自動偵測（app 目錄 sidecar / PATH）
    pub ffmpeg_path: String,
    /// 編輯器各工具的預設值（前端定義結構，後端只驗證是 object 且大小上限）。
    /// 舊設定檔缺此欄位時補空 object（不可用 #[serde(default)]，
    /// 那會給 Value::Null 而非 {}）。
    #[serde(default = "default_tool_defaults")]
    pub tool_defaults: serde_json::Value,
    /// 左側歷史縮圖直列寬度 px（72–320，load 時 clamp）與折疊狀態。
    #[serde(default = "default_tab_strip_width")]
    pub tab_strip_width: u32,
    #[serde(default)]
    pub tab_strip_collapsed: bool,
    /// 最左側主選單欄寬度 px（148–360，load 時 clamp）與折疊狀態。
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: u32,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// 剪輯頁左側標註工具列折疊狀態（折疊=圖示窄條）。
    #[serde(default)]
    pub ann_rail_collapsed: bool,
    /// 匯出圖檔上次選擇（邊距 px 0/8/16/32、背景 transparent|white、格式 png|jpg），
    /// 按「匯出圖檔」時在對話框選，記住上次。舊設定缺欄位補預設。
    #[serde(default)]
    pub export_padding: u32,
    #[serde(default = "default_export_background")]
    pub export_background: String,
    #[serde(default = "default_export_format")]
    pub export_format: String,
    /// 上次使用的跟隨種類 face|text|object（浮窗按鈕選取態跟著它）。
    #[serde(default = "default_last_follow_kind")]
    pub last_follow_kind: String,
    /// 跟丟行為 stay（停留最後位置，預設）| hide（該段暫時消失）。
    #[serde(default = "default_lost_behavior")]
    pub lost_behavior: String,
    // v0.20.0：文字跟隨 fps 固定 24，textOcrFps 設定欄位移除；
    // 舊設定檔的 textOcrFps 由 serde 未知欄位預設忽略，不壞。
}

pub const TAB_STRIP_MIN_W: u32 = 72;
pub const TAB_STRIP_MAX_W: u32 = 320;
pub const TAB_STRIP_DEFAULT_W: u32 = 104;

fn default_tab_strip_width() -> u32 {
    TAB_STRIP_DEFAULT_W
}

pub fn clamp_tab_strip_width(w: u32) -> u32 {
    w.clamp(TAB_STRIP_MIN_W, TAB_STRIP_MAX_W)
}

pub const SIDEBAR_MIN_W: u32 = 148;
pub const SIDEBAR_MAX_W: u32 = 360;
pub const SIDEBAR_DEFAULT_W: u32 = 216;

fn default_sidebar_width() -> u32 {
    SIDEBAR_DEFAULT_W
}

pub fn clamp_sidebar_width(w: u32) -> u32 {
    w.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W)
}

fn default_hotkey_magnifier() -> String {
    "Ctrl+Shift+M".into()
}

fn default_magnifier_zoom() -> f64 {
    2.0
}

fn default_magnifier_diameter() -> u32 {
    240
}

fn default_true() -> bool {
    true
}

fn default_after_record() -> String {
    "trim".into() // 預設：錄製完成直接進剪輯
}

/// after_record 未知值回 preview。
pub fn normalize_after_record(s: &str) -> &'static str {
    match s {
        "trim" => "trim",
        "none" => "none",
        _ => "preview",
    }
}

fn default_export_background() -> String {
    "transparent".into()
}

fn default_export_format() -> String {
    "png".into()
}

fn default_last_follow_kind() -> String {
    "face".into()
}

/// 跟隨種類正規化：face|text|object，未知值回 face。
pub fn normalize_last_follow_kind(s: &str) -> &'static str {
    match s {
        "text" => "text",
        "object" => "object",
        _ => "face",
    }
}

fn default_lost_behavior() -> String {
    "stay".into()
}

/// lost_behavior 未知值回 stay（停留最後位置）。
pub fn normalize_lost_behavior(s: &str) -> &'static str {
    match s {
        "hide" => "hide",
        _ => "stay",
    }
}

/// 匯出選項正規化：邊距只接受 0/8/16/32、背景 transparent|white、格式 png|jpg。
pub fn normalize_export_padding(v: u32) -> u32 {
    if [0, 8, 16, 32].contains(&v) { v } else { 0 }
}
pub fn normalize_export_background(s: &str) -> &'static str {
    if s == "white" { "white" } else { "transparent" }
}
pub fn normalize_export_format(s: &str) -> &'static str {
    if s == "jpg" { "jpg" } else { "png" }
}

fn default_record_audio() -> String {
    "system".into()
}

fn default_tool_defaults() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

/// tool_defaults 上限（序列化後 bytes）。
pub const MAX_TOOL_DEFAULTS_BYTES: usize = 64 * 1024;

pub fn validate_tool_defaults(value: &serde_json::Value) -> Result<(), String> {
    if !value.is_object() {
        return Err("toolDefaults 必須是 object".into());
    }
    let len = serde_json::to_string(value).map(|s| s.len()).unwrap_or(usize::MAX);
    if len > MAX_TOOL_DEFAULTS_BYTES {
        return Err("toolDefaults 太大（上限 64KB）".into());
    }
    Ok(())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            screenshot_dir: String::new(),
            video_dir: String::new(),
            after_capture: "both".into(), // 預設：複製並開啟編輯器
            hotkey_region: "Ctrl+Shift+A".into(),
            hotkey_fullscreen: "Ctrl+Shift+F".into(),
            hotkey_record: "Ctrl+Shift+R".into(),
            hotkey_magnifier: default_hotkey_magnifier(),
            magnifier_zoom: default_magnifier_zoom(),
            magnifier_diameter: default_magnifier_diameter(),
            record_fps: 24,
            record_audio: default_record_audio(),
            record_countdown: true,
            after_record: default_after_record(),
            language: "zh-TW".into(),
            theme: "system".into(),
            ffmpeg_path: String::new(),
            tool_defaults: default_tool_defaults(),
            tab_strip_width: TAB_STRIP_DEFAULT_W,
            tab_strip_collapsed: false,
            sidebar_width: SIDEBAR_DEFAULT_W,
            sidebar_collapsed: false,
            ann_rail_collapsed: false,
            export_padding: 0,
            export_background: default_export_background(),
            export_format: default_export_format(),
            last_follow_kind: default_last_follow_kind(),
            lost_behavior: default_lost_behavior(),
        }
    }
}

/// 已知主題 id 清單（與前端 src/lib/theme.ts THEME_IDS 一致）。
pub const THEME_IDS: [&str; 12] = [
    "system", "light", "dark", "midnight", "forest", "nord", "sepia",
    "sakura", "ocean", "lavender", "amoled", "sunset",
];

/// 介面語言正規化：只接受 zh-TW / en，未知值（手改設定檔/舊版）回 zh-TW，
/// 不讓前端字典查到 undefined。前端 normalizeLocale 為第二道防線。
pub fn normalize_language(language: &str) -> &'static str {
    match language {
        "en" => "en",
        _ => "zh-TW",
    }
}

/// 未知主題值（舊版/手改設定檔）回 system，不讓 UI 套到不存在的主題。
pub fn normalize_theme(theme: &str) -> &str {
    if THEME_IDS.contains(&theme) {
        theme
    } else {
        "system"
    }
}

fn settings_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

/// 設定檔損壞時的警告（備份 .bak 後記錄，由 get_settings 取出並 emit app-error）。
static LOAD_WARNING: Mutex<Option<String>> = Mutex::new(None);

pub fn take_load_warning() -> Option<String> {
    LOAD_WARNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

fn set_load_warning(msg: String) {
    *LOAD_WARNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
}

/// 從指定檔案讀設定（純檔案邏輯，可測）。檔案不存在回預設值無警告；
/// 內容損壞時把原檔備份為 `<name>.bak`（已存在則加時間戳）並回警告，
/// 不靜默重置遺失使用者設定。不建立任何目錄。
pub fn load_from_path(path: &Path) -> (Settings, Option<String>) {
    let Ok(content) = std::fs::read_to_string(path) else {
        return (Settings::default(), None);
    };
    match serde_json::from_str::<Settings>(&content) {
        Ok(mut settings) => {
            settings.language = normalize_language(&settings.language).into();
            (settings, None)
        }
        Err(e) => {
            let bak = backup_corrupt(path);
            let warning = match bak {
                Some(bak_path) => format!(
                    "設定檔損壞（{e}），已備份至 {} 並改用預設設定",
                    bak_path.display()
                ),
                None => format!("設定檔損壞（{e}），改用預設設定"),
            };
            (Settings::default(), Some(warning))
        }
    }
}

fn backup_corrupt(path: &Path) -> Option<PathBuf> {
    let mut bak = path.with_extension("json.bak");
    if bak.exists() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        bak = path.with_extension(format!("json.{stamp}.bak"));
    }
    std::fs::rename(path, &bak).ok().map(|_| bak)
}

/// 讀設定；目錄欄位為空時填入預設（Pictures/ScreenCutA、Videos/ScreenCutA）。
/// 無建目錄副作用：目錄在實際儲存/授權 asset scope 時才建立。
pub fn load(app: &AppHandle) -> Settings {
    let mut settings = match settings_file(app) {
        Ok(path) => {
            let (settings, warning) = load_from_path(&path);
            if let Some(w) = warning {
                set_load_warning(w);
            }
            settings
        }
        Err(_) => Settings::default(),
    };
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
    if settings.record_fps == 0 || settings.record_fps > 60 {
        settings.record_fps = 24;
    }
    settings.language = normalize_language(&settings.language).into();
    settings.theme = normalize_theme(&settings.theme).into();
    settings.record_audio = crate::audio::normalize_audio_mode(&settings.record_audio).into();
    settings.after_record = normalize_after_record(&settings.after_record).into();
    settings.tab_strip_width = clamp_tab_strip_width(settings.tab_strip_width);
    settings.sidebar_width = clamp_sidebar_width(settings.sidebar_width);
    settings.export_padding = normalize_export_padding(settings.export_padding);
    settings.export_background = normalize_export_background(&settings.export_background).into();
    settings.export_format = normalize_export_format(&settings.export_format).into();
    settings.last_follow_kind = normalize_last_follow_kind(&settings.last_follow_kind).into();
    settings.lost_behavior = normalize_lost_behavior(&settings.lost_behavior).into();
    if !settings.magnifier_zoom.is_finite() {
        settings.magnifier_zoom = default_magnifier_zoom();
    }
    settings.magnifier_zoom = settings.magnifier_zoom.clamp(1.5, 4.0);
    settings.magnifier_diameter = settings.magnifier_diameter.clamp(160, 400);
    if !settings.tool_defaults.is_object() {
        settings.tool_defaults = default_tool_defaults();
    }
    settings
}

/// 原子寫入：先寫同目錄 temp 檔再 rename，避免中途斷電留下半截 JSON。
pub fn save_to_path(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e.to_string())
        }
    }
}

pub fn save(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    save_to_path(&settings_file(app)?, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "screencuta-settings-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn corrupt_settings_backed_up() {
        let dir = temp_dir("corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        let (settings, warning) = load_from_path(&path);
        assert_eq!(settings.record_fps, 24);
        assert!(warning.is_some());
        assert!(!path.exists(), "損壞檔應被移走");
        assert!(dir.join("settings.json.bak").exists(), "應有 .bak 備份");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_settings_default_no_warning_no_side_effect() {
        let dir = temp_dir("missing");
        let path = dir.join("sub").join("settings.json");
        let (_, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert!(!dir.join("sub").exists(), "load 不應建立目錄");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_roundtrip() {
        let dir = temp_dir("save");
        let path = dir.join("settings.json");
        let mut settings = Settings::default();
        settings.record_fps = 30;
        save_to_path(&path, &settings).unwrap();
        // 再存一次（覆寫既有檔，Windows rename 語意）
        settings.record_fps = 60;
        save_to_path(&path, &settings).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.record_fps, 60);
        // 不應留下 temp 檔
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_normalize_known_and_unknown() {
        for id in THEME_IDS {
            assert_eq!(normalize_theme(id), id);
        }
        // 舊設定三值原樣保留
        assert_eq!(normalize_theme("light"), "light");
        assert_eq!(normalize_theme("dark"), "dark");
        assert_eq!(normalize_theme("system"), "system");
        assert_eq!(normalize_theme("bogus"), "system");
        assert_eq!(normalize_theme(""), "system");
    }

    #[test]
    fn language_normalize_known_and_unknown() {
        assert_eq!(normalize_language("en"), "en");
        assert_eq!(normalize_language("zh-TW"), "zh-TW");
        assert_eq!(normalize_language("ja"), "zh-TW");
        assert_eq!(normalize_language("EN"), "zh-TW");
        assert_eq!(normalize_language(""), "zh-TW");
        // 手改設定檔的未知語言載入時正規化，不原樣傳給前端
        let dir = temp_dir("language");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"language":"fr"}"#).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.language, "zh-TW");
        std::fs::write(&path, r#"{"language":"en"}"#).unwrap();
        let (loaded, _) = load_from_path(&path);
        assert_eq!(loaded.language, "en");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_defaults_roundtrip() {
        let dir = temp_dir("tool-defaults");
        let path = dir.join("settings.json");
        let mut settings = Settings::default();
        assert_eq!(settings.tool_defaults, serde_json::json!({}));
        settings.tool_defaults = serde_json::json!({
            "rect": { "color": "#ff0000", "strokeWidth": 4, "arrowHead": true },
            "text": { "fontSize": 28, "textStyle": "torn" }
        });
        save_to_path(&path, &settings).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.tool_defaults, settings.tool_defaults);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_without_tool_defaults() {
        let dir = temp_dir("old-settings");
        let path = dir.join("settings.json");
        // v0.3 以前的設定檔：沒有 toolDefaults 欄位
        std::fs::write(
            &path,
            r#"{"screenshotDir":"/tmp/shots","videoDir":"/tmp/videos","recordFps":30}"#,
        )
        .unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.record_fps, 30);
        assert_eq!(loaded.tool_defaults, serde_json::json!({}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_text_ocr_fps_ignored() {
        // v0.20.0 移除 textOcrFps：舊設定含此欄位照常載入、存檔後消失
        let dir = temp_dir("old-ocr-fps");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"recordFps":30,"textOcrFps":6}"#).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.record_fps, 30);
        save_to_path(&path, &loaded).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("textOcrFps"), "存檔不應再寫 textOcrFps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_defaults_validation() {
        assert!(validate_tool_defaults(&serde_json::json!({})).is_ok());
        assert!(validate_tool_defaults(&serde_json::json!({"rect": {"color": "#000"}})).is_ok());
        assert!(validate_tool_defaults(&serde_json::Value::Null).is_err());
        assert!(validate_tool_defaults(&serde_json::json!([])).is_err());
        assert!(validate_tool_defaults(&serde_json::json!("x")).is_err());
        let big = serde_json::json!({ "blob": "x".repeat(MAX_TOOL_DEFAULTS_BYTES) });
        assert!(validate_tool_defaults(&big).is_err());
    }
    #[test]
    fn export_prefs_roundtrip_and_normalize() {
        let dir = temp_dir("export-prefs");
        let path = dir.join("settings.json");
        let mut settings = Settings::default();
        assert_eq!(settings.export_padding, 0);
        assert_eq!(settings.export_background, "transparent");
        assert_eq!(settings.export_format, "png");
        settings.export_padding = 16;
        settings.export_background = "white".into();
        settings.export_format = "jpg".into();
        save_to_path(&path, &settings).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.export_padding, 16);
        assert_eq!(loaded.export_background, "white");
        assert_eq!(loaded.export_format, "jpg");
        // 舊設定缺欄位補預設；未知值正規化
        std::fs::write(&path, r#"{"recordFps":24}"#).unwrap();
        let (loaded, _) = load_from_path(&path);
        assert_eq!(loaded.export_padding, 0);
        assert_eq!(loaded.export_background, "transparent");
        assert_eq!(loaded.export_format, "png");
        assert_eq!(normalize_export_padding(7), 0);
        assert_eq!(normalize_export_padding(32), 32);
        assert_eq!(normalize_export_background("bogus"), "transparent");
        assert_eq!(normalize_export_format("gif"), "png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_strip_prefs_roundtrip_and_clamp() {
        let dir = temp_dir("tab-strip");
        let path = dir.join("settings.json");
        let mut settings = Settings::default();
        assert_eq!(settings.tab_strip_width, TAB_STRIP_DEFAULT_W);
        assert!(!settings.tab_strip_collapsed);
        settings.tab_strip_width = 200;
        settings.tab_strip_collapsed = true;
        save_to_path(&path, &settings).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.tab_strip_width, 200);
        assert!(loaded.tab_strip_collapsed);
        // 主選單欄：預設 216/未折疊，往返與 clamp
        assert_eq!(settings.sidebar_width, SIDEBAR_DEFAULT_W);
        assert!(!settings.sidebar_collapsed);
        settings.sidebar_width = 280;
        settings.sidebar_collapsed = true;
        save_to_path(&path, &settings).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.sidebar_width, 280);
        assert!(loaded.sidebar_collapsed);
        assert_eq!(clamp_sidebar_width(10), SIDEBAR_MIN_W);
        assert_eq!(clamp_sidebar_width(9999), SIDEBAR_MAX_W);
        assert_eq!(clamp_sidebar_width(216), 216);
        assert_eq!(clamp_tab_strip_width(10), TAB_STRIP_MIN_W);
        assert_eq!(clamp_tab_strip_width(9999), TAB_STRIP_MAX_W);
        assert_eq!(clamp_tab_strip_width(104), 104);
        // 舊設定檔缺欄位：預設寬度、未折疊
        std::fs::write(&path, r#"{"recordFps":24}"#).unwrap();
        let (loaded, warning) = load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.tab_strip_width, TAB_STRIP_DEFAULT_W);
        assert!(!loaded.tab_strip_collapsed);
        assert_eq!(loaded.sidebar_width, SIDEBAR_DEFAULT_W);
        assert!(!loaded.sidebar_collapsed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
