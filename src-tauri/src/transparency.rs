//! 跨平台透明視窗補強（v0.10.0）。
//!
//! 背景：v0.9.1 修好 Windows 白畫面（transparent + background_color alpha 0
//! + no_redirection_bitmap + shadow(false)）。其他平台的同類風險：
//! - macOS：Tauri 2.13 透明不需 macOSPrivateApi（不啟用，保 App Store 資格）；
//!   三個透明視窗皆 shadow(false)。保險絲：視窗建立後以 objc2 直接設
//!   NSWindow opaque=false / backgroundColor=clearColor / hasShadow=false，
//!   防 WebKit 版本差異下透明區被填色。
//! - Linux：X11 無 compositor 時透明視窗會變黑底（ARGB visual 無人合成）。
//!   啟動（首次需要時）偵測 compositor：Wayland 視為有（compositor 即
//!   顯示伺服器）；X11 查 _NET_WM_CM_S0 selection owner（xprop）；
//!   偵測失敗/無工具 → 預設降級。降級模式：recframe 改四條不透明細邊框
//!   視窗、recbar 不透明底、overlay 維持（凍結畫面本就不透明）。
//! - Windows：行為不變（三件套）。
//!
//! 本模組的判斷/幾何為純函式有單元測試；macOS/Linux 實機未驗證。

/// Linux 是否有 compositor 的判斷（純函式）。
/// - Wayland（session_type=wayland 或有 WAYLAND_DISPLAY）→ 有。
/// - X11 → 以 _NET_WM_CM_S0 owner 是否存在為準；查不到（None）→ 無（降級）。
/// - 其他/未知 → 無（降級，寧可不透明也不要黑底蓋住畫面）。
pub fn decide_compositor(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_cm_owner_present: Option<bool>,
) -> bool {
    let session = session_type.unwrap_or("").trim().to_ascii_lowercase();
    if session == "wayland" {
        return true;
    }
    if wayland_display.map(|v| !v.trim().is_empty()).unwrap_or(false) {
        return true;
    }
    if session == "x11" {
        return x11_cm_owner_present.unwrap_or(false);
    }
    // session 未知但查得到 X11 CM owner 也算有；查不到就降級
    x11_cm_owner_present.unwrap_or(false)
}

/// 解析 `xprop -root _NET_WM_CM_S0` 輸出：
/// 有 owner 時形如 `_NET_WM_CM_S0: window id # 0x600001`；
/// 無 owner 時形如 `_NET_WM_CM_S0:  not found.`。無法判讀回 None。
pub fn parse_xprop_cm_owner(output: &str) -> Option<bool> {
    let line = output.lines().find(|l| l.contains("_NET_WM_CM_S0"))?;
    if line.contains("not found") {
        return Some(false);
    }
    if line.contains("window id") {
        // 0x0 表示無 owner
        let id_part = line.split('#').nth(1).unwrap_or("").trim();
        let id = id_part.split_whitespace().next().unwrap_or("");
        return Some(id != "0x0" && !id.is_empty());
    }
    None
}

/// 目前平台是否可用透明視窗（Linux 無 compositor 時 false → 降級）。
/// 結果快取（OnceLock）：compositor 中途開關不即時反映，下次啟動生效。
pub fn transparent_windows_ok() -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::sync::OnceLock;
        static OK: OnceLock<bool> = OnceLock::new();
        *OK.get_or_init(detect_linux_compositor)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_compositor() -> bool {
    let session = std::env::var("XDG_SESSION_TYPE").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    // Wayland 直接判定，不必查 X11
    if decide_compositor(session.as_deref(), wayland.as_deref(), None)
        && (session.as_deref() == Some("wayland")
            || wayland.as_deref().map(|v| !v.trim().is_empty()).unwrap_or(false))
    {
        return true;
    }
    // X11：xprop 查 _NET_WM_CM_S0 owner；工具不存在/失敗 → None → 降級
    let owner = crate::util::hidden_command("xprop")
        .args(["-root", "_NET_WM_CM_S0"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                parse_xprop_cm_owner(&String::from_utf8_lossy(&o.stdout))
            } else {
                None
            }
        });
    decide_compositor(session.as_deref(), wayland.as_deref(), owner)
}

/// 降級邊框的一條邊（邏輯座標，螢幕絕對位置）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub const EDGE_THICKNESS: f64 = 3.0;

/// 降級模式四條細邊框幾何：區域錄製畫在區域外側（不入鏡、clamp 在螢幕內）；
/// 全螢幕（region=None）貼螢幕內緣。回傳 [上, 下, 左, 右]。
/// monitor/region 皆為邏輯座標；region 相對於螢幕左上角。
pub fn frame_edges(
    monitor_x: f64,
    monitor_y: f64,
    monitor_w: f64,
    monitor_h: f64,
    region: Option<(f64, f64, f64, f64)>,
) -> [EdgeRect; 4] {
    let t = EDGE_THICKNESS;
    match region {
        Some((rx, ry, rw, rh)) => {
            // 區域絕對座標
            let (ax, ay) = (monitor_x + rx, monitor_y + ry);
            let clamp_x = |v: f64| v.clamp(monitor_x, monitor_x + monitor_w);
            let clamp_y = |v: f64| v.clamp(monitor_y, monitor_y + monitor_h);
            // 上/下邊：x 範圍含左右邊厚度，clamp 後寬度重算
            let x0 = clamp_x(ax - t);
            let x1 = clamp_x(ax + rw + t);
            let top_y = clamp_y(ay - t);
            let bottom_y = clamp_y(ay + rh);
            let left_x = clamp_x(ax - t);
            let right_x = clamp_x(ax + rw);
            [
                EdgeRect { x: x0, y: top_y, width: (x1 - x0).max(t), height: t },
                EdgeRect { x: x0, y: bottom_y, width: (x1 - x0).max(t), height: t },
                EdgeRect { x: left_x, y: clamp_y(ay), width: t, height: rh.max(t) },
                EdgeRect { x: right_x, y: clamp_y(ay), width: t, height: rh.max(t) },
            ]
        }
        None => [
            EdgeRect { x: monitor_x, y: monitor_y, width: monitor_w, height: t },
            EdgeRect {
                x: monitor_x,
                y: monitor_y + monitor_h - t,
                width: monitor_w,
                height: t,
            },
            EdgeRect { x: monitor_x, y: monitor_y, width: t, height: monitor_h },
            EdgeRect {
                x: monitor_x + monitor_w - t,
                y: monitor_y,
                width: t,
                height: monitor_h,
            },
        ],
    }
}

/// macOS 保險絲：視窗建立後直接設 NSWindow opaque=false、
/// backgroundColor=clearColor、hasShadow=false。
/// 不啟用 macOSPrivateApi（保 App Store 資格）；失敗靜默（Tauri 透明仍在）。
#[cfg(target_os = "macos")]
pub fn apply_macos_clear_window(window: &tauri::WebviewWindow) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let Ok(ns_window) = window.ns_window() else {
        return;
    };
    if ns_window.is_null() {
        return;
    }
    unsafe {
        let win = ns_window as *mut AnyObject;
        let _: () = msg_send![win, setOpaque: false];
        let _: () = msg_send![win, setHasShadow: false];
        if let Some(color_cls) = AnyClass::get(c"NSColor") {
            let clear: *mut AnyObject = msg_send![color_cls, clearColor];
            if !clear.is_null() {
                let _: () = msg_send![win, setBackgroundColor: clear];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn apply_macos_clear_window(_window: &tauri::WebviewWindow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_decision() {
        // Wayland 一律有
        assert!(decide_compositor(Some("wayland"), None, None));
        assert!(decide_compositor(None, Some("wayland-1"), None));
        assert!(decide_compositor(Some("x11"), Some("wayland-1"), Some(false)));
        // X11 看 owner
        assert!(decide_compositor(Some("x11"), None, Some(true)));
        assert!(!decide_compositor(Some("x11"), None, Some(false)));
        // 偵測失敗預設降級
        assert!(!decide_compositor(Some("x11"), None, None));
        assert!(!decide_compositor(None, None, None));
        assert!(!decide_compositor(Some("tty"), None, None));
        assert!(decide_compositor(None, None, Some(true)));
    }

    #[test]
    fn xprop_parse() {
        assert_eq!(
            parse_xprop_cm_owner("_NET_WM_CM_S0: window id # 0x600001\n"),
            Some(true)
        );
        assert_eq!(
            parse_xprop_cm_owner("_NET_WM_CM_S0:  not found.\n"),
            Some(false)
        );
        assert_eq!(
            parse_xprop_cm_owner("_NET_WM_CM_S0: window id # 0x0\n"),
            Some(false)
        );
        assert_eq!(parse_xprop_cm_owner("garbage"), None);
        assert_eq!(parse_xprop_cm_owner(""), None);
    }

    #[test]
    fn frame_edges_region_and_fullscreen() {
        // 區域 (100,50,800,600) 在螢幕 (0,0,1920,1080)：邊框在區域外側 3px
        let e = frame_edges(0.0, 0.0, 1920.0, 1080.0, Some((100.0, 50.0, 800.0, 600.0)));
        assert_eq!(e[0], EdgeRect { x: 97.0, y: 47.0, width: 806.0, height: 3.0 });
        assert_eq!(e[1].y, 650.0);
        assert_eq!(e[2], EdgeRect { x: 97.0, y: 50.0, width: 3.0, height: 600.0 });
        assert_eq!(e[3].x, 900.0);
        // 區域貼螢幕左上：clamp 不出螢幕
        let e = frame_edges(0.0, 0.0, 1920.0, 1080.0, Some((0.0, 0.0, 800.0, 600.0)));
        assert_eq!(e[0].x, 0.0);
        assert_eq!(e[0].y, 0.0);
        assert_eq!(e[2].x, 0.0);
        // 全螢幕：貼內緣，含螢幕偏移（第二螢幕）
        let e = frame_edges(1920.0, 0.0, 1920.0, 1080.0, None);
        assert_eq!(e[0], EdgeRect { x: 1920.0, y: 0.0, width: 1920.0, height: 3.0 });
        assert_eq!(e[1].y, 1077.0);
        assert_eq!(e[3].x, 3837.0);
    }
}
