use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;


#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub kind: String,
}

pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    let monitors = xcap::Monitor::all().map_err(|e| e.to_string())?;
    Ok(monitors
        .iter()
        .map(|m| MonitorInfo {
            id: m.id().unwrap_or(0),
            name: m
                .friendly_name()
                .or_else(|_| m.name())
                .unwrap_or_default(),
            x: m.x().unwrap_or(0),
            y: m.y().unwrap_or(0),
            width: m.width().unwrap_or(0),
            height: m.height().unwrap_or(0),
            scale_factor: m.scale_factor().unwrap_or(1.0) as f64,
            is_primary: m.is_primary().unwrap_or(false),
        })
        .collect())
}

pub fn find_monitor(id: Option<u32>) -> Result<xcap::Monitor, String> {
    let monitors = xcap::Monitor::all().map_err(|e| e.to_string())?;
    if let Some(id) = id {
        // 指定 id 找不到就回錯誤，不默默 fallback 到主螢幕拍錯畫面
        return monitors
            .iter()
            .find(|m| m.id().unwrap_or(u32::MAX) == id)
            .cloned()
            .ok_or_else(|| format!("找不到指定的螢幕（id={id}），請重新整理清單"));
    }
    monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .cloned()
        .or_else(|| monitors.into_iter().next())
        .ok_or_else(|| "找不到螢幕".to_string())
}

/// 螢幕範圍換算成實體像素座標：macOS xcap 給 point（需乘 scale），
/// Windows/Linux 給實體像素。游標座標（Tauri cursor_position）為實體像素，
/// 兩邊單位一致才能正確判斷游標在哪個螢幕（Retina 修正）。
pub fn monitor_bounds_physical(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
    is_macos: bool,
) -> (i32, i32, i32, i32) {
    if is_macos && scale > 0.0 {
        (
            (x as f64 * scale).round() as i32,
            (y as f64 * scale).round() as i32,
            (width as f64 * scale).round() as i32,
            (height as f64 * scale).round() as i32,
        )
    } else {
        (x, y, width as i32, height as i32)
    }
}

pub fn point_in_bounds(px: i32, py: i32, bounds: (i32, i32, i32, i32)) -> bool {
    let (x, y, w, h) = bounds;
    px >= x && px < x + w && py >= y && py < y + h
}

/// 游標所在的螢幕（x, y 為實體像素座標）；不在任何螢幕範圍內回錯誤，
/// 由呼叫端決定 fallback。
pub fn monitor_at_physical_point(x: i32, y: i32) -> Result<xcap::Monitor, String> {
    let monitors = xcap::Monitor::all().map_err(|e| e.to_string())?;
    for m in &monitors {
        let bounds = monitor_bounds_physical(
            m.x().unwrap_or(0),
            m.y().unwrap_or(0),
            m.width().unwrap_or(0),
            m.height().unwrap_or(0),
            m.scale_factor().unwrap_or(1.0) as f64,
            cfg!(target_os = "macos"),
        );
        if point_in_bounds(x, y, bounds) {
            return Ok(m.clone());
        }
    }
    Err("游標不在任何螢幕範圍內".into())
}

pub fn list_windows() -> Result<Vec<WindowInfo>, String> {
    let windows = xcap::Window::all().map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for w in &windows {
        if w.is_minimized().unwrap_or(false) {
            continue;
        }
        let title = w.title().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let width = w.width().unwrap_or(0);
        let height = w.height().unwrap_or(0);
        if width < 50 || height < 50 {
            continue;
        }
        result.push(WindowInfo {
            id: w.id().unwrap_or(0),
            title,
            app_name: w.app_name().unwrap_or_default(),
            width,
            height,
        });
    }
    Ok(result)
}

/// 產生不重複的輸出檔路徑：<dir>/<prefix>-YYYYMMDD-HHMMSS.<ext>
pub fn output_path(dir: &str, prefix: &str, ext: &str) -> Result<PathBuf, String> {
    let dir_path = Path::new(dir);
    std::fs::create_dir_all(dir_path).map_err(|e| format!("無法建立目錄 {dir}：{e}"))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut candidate = dir_path.join(format!("{prefix}-{stamp}.{ext}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir_path.join(format!("{prefix}-{stamp}-{n}.{ext}"));
        n += 1;
    }
    Ok(candidate)
}

pub fn save_image(image: &image::RgbaImage, dir: &str, prefix: &str) -> Result<CaptureResult, String> {
    let path = output_path(dir, prefix, "png")?;
    image
        .save(&path)
        .map_err(|e| format!("儲存截圖失敗：{e}"))?;
    Ok(CaptureResult {
        path: path.to_string_lossy().into_owned(),
        width: image.width(),
        height: image.height(),
        kind: prefix.to_string(),
    })
}

pub fn capture_fullscreen(
    monitor_id: Option<u32>,
    delay_secs: u64,
    dir: &str,
) -> Result<CaptureResult, String> {
    if delay_secs > 0 {
        std::thread::sleep(Duration::from_secs(delay_secs));
    }
    let monitor = find_monitor(monitor_id)?;
    let image = monitor
        .capture_image()
        .map_err(|e| format!("擷取螢幕失敗：{e}"))?;
    let mut result = save_image(&image, dir, "screenshot")?;
    result.kind = "fullscreen".into();
    Ok(result)
}

pub fn capture_window(window_id: u32, delay_secs: u64, dir: &str) -> Result<CaptureResult, String> {
    if delay_secs > 0 {
        std::thread::sleep(Duration::from_secs(delay_secs));
    }
    let windows = xcap::Window::all().map_err(|e| e.to_string())?;
    let window = windows
        .iter()
        .find(|w| w.id().unwrap_or(u32::MAX) == window_id)
        .ok_or_else(|| "視窗已不存在，請重新整理清單".to_string())?;
    let image = window
        .capture_image()
        .map_err(|e| format!("擷取視窗失敗：{e}"))?;
    let mut result = save_image(&image, dir, "window")?;
    result.kind = "window".into();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retina_bounds_conversion() {
        // mac Retina：point 1512x982 @2x => 實體 3024x1964
        let b = monitor_bounds_physical(0, 0, 1512, 982, 2.0, true);
        assert_eq!(b, (0, 0, 3024, 1964));
        assert!(point_in_bounds(3000, 1900, b));
        assert!(!point_in_bounds(3100, 100, b));
        // Windows 150% DPI：xcap 已給實體像素，不再乘 scale
        let b = monitor_bounds_physical(1920, 0, 2560, 1440, 1.5, false);
        assert_eq!(b, (1920, 0, 2560, 1440));
        assert!(point_in_bounds(2000, 100, b));
    }
}
