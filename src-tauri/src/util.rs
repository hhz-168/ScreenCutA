//! 純邏輯工具：座標換算、檔名、ffmpeg 參數組裝。皆有單元測試。

/// 建立不跳主控台視窗的子程序命令。主程式是 GUI subsystem，
/// Windows 上 spawn console 程式（ffmpeg/ffprobe/powershell）若不加
/// CREATE_NO_WINDOW，每個子程序都會開一個黑 DOS 窗（錄製時還會入鏡）。
/// 其他平台 no-op。不影響 stdin/stdout/stderr 管線。
pub fn hidden_command<S: AsRef<std::ffi::OsStr>>(program: S) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// 邏輯座標（CSS px）矩形，來自 overlay 拖曳選取。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 實體像素矩形（已 clamp 到螢幕範圍內）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// 把 overlay 的邏輯座標矩形換算成截圖影像的實體像素矩形，
/// 並 clamp 到影像範圍。scale 為螢幕 scale factor（如 1.25 / 1.5 / 2.0）。
pub fn logical_to_physical(
    rect: LogicalRect,
    scale: f64,
    image_width: u32,
    image_height: u32,
) -> Option<PhysicalRect> {
    if scale <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let x0 = (rect.x * scale).round() as i64;
    let y0 = (rect.y * scale).round() as i64;
    let x1 = ((rect.x + rect.width) * scale).round() as i64;
    let y1 = ((rect.y + rect.height) * scale).round() as i64;
    let cx0 = x0.clamp(0, image_width as i64);
    let cy0 = y0.clamp(0, image_height as i64);
    let cx1 = x1.clamp(0, image_width as i64);
    let cy1 = y1.clamp(0, image_height as i64);
    if cx1 <= cx0 || cy1 <= cy0 {
        return None;
    }
    Some(PhysicalRect {
        x: cx0 as u32,
        y: cy0 as u32,
        width: (cx1 - cx0) as u32,
        height: (cy1 - cy0) as u32,
    })
}

/// H.264 yuv420p 需要偶數寬高；把矩形縮到偶數（至少 2）。
#[allow(dead_code)] // 保留給區域錄影偶數尺寸校正，測試覆蓋
pub fn even_rect(mut rect: PhysicalRect) -> PhysicalRect {
    rect.width = (rect.width / 2 * 2).max(2);
    rect.height = (rect.height / 2 * 2).max(2);
    rect
}

/// 清理使用者提供的檔名：去掉路徑分隔與非法字元，避免寫出目標目錄。
pub fn sanitize_file_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("screencut")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\0') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        return "screencut".to_string();
    }
    // Windows 保留裝置名（不分大小寫，含副檔名形式如 CON.txt）
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem[3..].chars().all(|c| ('1'..='9').contains(&c)));
    let cleaned = if reserved { format!("_{cleaned}") } else { cleaned };
    // 超長檔名截斷（保留副檔名），上限 200 字元
    if cleaned.chars().count() > 200 {
        let (stem_part, ext_part) = match cleaned.rfind('.') {
            Some(i) if i > 0 && cleaned.len() - i <= 16 => (&cleaned[..i], &cleaned[i..]),
            _ => (cleaned.as_str(), ""),
        };
        let keep = 200usize.saturating_sub(ext_part.chars().count());
        let truncated: String = stem_part.chars().take(keep).collect();
        format!("{truncated}{ext_part}").trim_matches(['.', ' ']).to_string()
    } else {
        cleaned
    }
}

/// 副檔名（小寫、不含點）是否在白名單內。
pub fn extension_allowed(path: &std::path::Path, allowed: &[&str]) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .map(|e| allowed.contains(&e.as_str()))
        .unwrap_or(false)
}

/// ffmpeg 輸入路徑字串基本檢查：擋 URL/協定（http:、pipe:、lavfi: 等）
/// 與以 `-` 開頭（會被當成選項）。Windows 磁碟機路徑 `C:\\...` 放行。
pub fn ffmpeg_input_string_ok(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.starts_with('-') || s.contains("://") {
        return false;
    }
    if let Some(colon) = s.find(':') {
        let is_drive = colon == 1
            && s.as_bytes()[0].is_ascii_alphabetic()
            && s[2..].starts_with(['\\', '/']);
        if !is_drive {
            return false;
        }
    }
    true
}

/// 時間區間驗證：有限、非負、end > start、可選時長上限。
pub fn validate_time_range(start: f64, end: f64, max_dur: Option<f64>) -> Result<(), String> {
    if !start.is_finite() || !end.is_finite() {
        return Err("時間必須是有效數字".into());
    }
    if start < 0.0 || end < 0.0 {
        return Err("時間不能為負數".into());
    }
    if end <= start {
        return Err("終點必須大於起點".into());
    }
    if let Some(max) = max_dur {
        if end - start > max {
            return Err(format!("長度超過上限 {max:.0} 秒"));
        }
    }
    Ok(())
}

/// 單一時間點驗證（extract_frame 用）。
pub fn validate_time_point(at: f64, duration: Option<f64>) -> Result<(), String> {
    if !at.is_finite() {
        return Err("時間必須是有效數字".into());
    }
    if at < 0.0 {
        return Err("時間不能為負數".into());
    }
    if let Some(d) = duration {
        if d > 0.0 && at >= d {
            return Err(format!("擷取時間 {at:.1} 秒超出影片長度 {d:.1} 秒"));
        }
    }
    Ok(())
}

/// 編碼器專屬品質參數：libx264 用 preset/crf；libopenh264 無 crf/preset，
/// 用 -b:v；mpeg4 用 -q:v。未知編碼器不加品質參數。
pub fn encoder_quality_args(encoder: &str, crf: u32) -> Vec<String> {
    match encoder {
        "libx264" => vec![
            "-preset".into(),
            "veryfast".into(),
            "-crf".into(),
            crf.to_string(),
        ],
        "libopenh264" => vec!["-b:v".into(), "8M".into()],
        "mpeg4" => vec!["-q:v".into(), "3".into()],
        _ => Vec::new(),
    }
}

/// 錄製版面決定（S2）：以第一幀實際像素尺寸為準。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordLayout {
    pub out_width: u32,
    pub out_height: u32,
    /// 後端回傳整螢幕幀而非區域幀時，需要裁切的實體像素矩形。
    pub crop: Option<PhysicalRect>,
}

fn even_down(v: u32) -> u32 {
    (v / 2 * 2).max(2)
}

/// frame = 第一幀實際像素；region = 使用者選的實體像素區域（None=全螢幕）；
/// full = 整螢幕實體像素尺寸（估計值，用來判斷後端是否忽略了區域）。
pub fn decide_record_layout(
    frame_w: u32,
    frame_h: u32,
    region: Option<PhysicalRect>,
    full_w: u32,
    full_h: u32,
) -> RecordLayout {
    let Some(region) = region else {
        return RecordLayout {
            out_width: even_down(frame_w),
            out_height: even_down(frame_h),
            crop: None,
        };
    };
    // 幀尺寸接近整螢幕、且明顯大於區域 => 後端忽略區域，需裁切。
    let looks_full = full_w > 0
        && full_h > 0
        && frame_w.abs_diff(full_w) <= full_w / 20 + 2
        && frame_h.abs_diff(full_h) <= full_h / 20 + 2
        && (frame_w > region.width + region.width / 10
            || frame_h > region.height + region.height / 10);
    if looks_full {
        // 區域座標依幀/整螢幕比例換算到幀的實體像素座標
        let sx = frame_w as f64 / full_w as f64;
        let sy = frame_h as f64 / full_h as f64;
        let x = ((region.x as f64 * sx).round() as u32).min(frame_w.saturating_sub(2));
        let y = ((region.y as f64 * sy).round() as u32).min(frame_h.saturating_sub(2));
        let w = even_down(((region.width as f64 * sx).round() as u32).min(frame_w - x));
        let h = even_down(((region.height as f64 * sy).round() as u32).min(frame_h - y));
        RecordLayout {
            out_width: w,
            out_height: h,
            crop: Some(PhysicalRect { x, y, width: w, height: h }),
        }
    } else {
        // 幀即區域內容（可能已依 Retina/fractional scale 放大或縮小）：
        // 直接以幀實際尺寸錄製，不左上裁切。
        RecordLayout {
            out_width: even_down(frame_w),
            out_height: even_down(frame_h),
            crop: None,
        }
    }
}

/// 去掉 Windows canonicalize 的 verbatim 前綴（\\?\C:\... -> C:\...），
/// 避免 ffmpeg/前端拿到 \\?\ 路徑出問題。非 Windows 路徑原樣回傳。
pub fn strip_verbatim_prefix(path: std::path::PathBuf) -> std::path::PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        std::path::PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        std::path::PathBuf::from(rest)
    } else {
        path
    }
}

/// 暫停計時純函式：有效錄製秒數 = 牆鐘 - 已暫停總和 - 目前暫停中時長。
pub fn active_elapsed_secs(wall_secs: f64, paused_total_secs: f64, pause_ongoing_secs: f64) -> f64 {
    (wall_secs - paused_total_secs - pause_ongoing_secs).max(0.0)
}

/// 錄製狀態機階段（S5 純邏輯）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderPhase {
    Idle,
    Starting,
    Recording,
    Stopping,
}

impl RecorderPhase {
    pub fn can_start(self) -> bool {
        matches!(self, RecorderPhase::Idle)
    }
    #[allow(dead_code)] // 狀態機查詢，測試覆蓋
    pub fn is_busy(self) -> bool {
        !matches!(self, RecorderPhase::Idle)
    }
}

fn secs(v: f64) -> String {
    format!("{:.3}", v.max(0.0))
}

/// ffmpeg trim 參數。copy=true 用 stream copy（快、切點對齊 keyframe），
/// 否則重新編碼（精確）。
pub fn trim_args(
    input: &str,
    output: &str,
    start: f64,
    end: f64,
    reencode: bool,
    encoder: &str,
) -> Vec<String> {
    let dur = (end - start).max(0.01);
    // -n：輸出已存在就失敗，避免覆寫（含輸出被換成輸入的競態）。
    // 音訊策略：有音軌就保留（0:a?），重新編碼轉 AAC、copy 模式直接複製。
    let mut args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-ss".into(),
        secs(start),
        "-i".into(),
        input.into(),
        "-t".into(),
        secs(dur),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a?".into(),
    ];
    if reencode {
        args.extend([
            "-vf".into(),
            "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
            "-c:v".into(),
            encoder.into(),
        ]);
        args.extend(encoder_quality_args(encoder, 20));
        args.extend([
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
        ]);
    } else {
        args.extend(["-c".into(), "copy".into()]);
    }
    args.extend(["-movflags".into(), "+faststart".into(), output.into()]);
    args
}

/// ffmpeg GIF 匯出參數（palettegen/paletteuse 兩段式濾鏡，品質較好）。
pub fn gif_args(
    input: &str,
    output: &str,
    start: f64,
    end: f64,
    width: u32,
    fps: u32,
) -> Vec<String> {
    let dur = (end - start).max(0.01);
    let width = even_down(width.clamp(80, 1920));
    let fps = fps.clamp(1, 30);
    // scale 高度 -2 保證偶數
    let filter = format!(
        "[0:v:0]fps={fps},scale={width}:-2:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"
    );
    vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-ss".into(),
        secs(start),
        "-i".into(),
        input.into(),
        "-t".into(),
        secs(dur),
        "-filter_complex".into(),
        filter,
        "-loop".into(),
        "0".into(),
        output.into(),
    ]
}

/// 錄製編碼參數：raw RGBA 從 stdin 餵入。
pub fn record_args(width: u32, height: u32, fps: u32, encoder: &str, output: &str) -> Vec<String> {
    // S1：-nostats -loglevel error，避免 stderr 大量輸出塞滿管線造成死結。
    let mut args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "-s".into(),
        format!("{width}x{height}"),
        "-r".into(),
        fps.to_string(),
        "-i".into(),
        "-".into(),
        "-map".into(),
        "0:v:0".into(),
        "-an".into(),
        "-c:v".into(),
        encoder.into(),
    ];
    args.extend(encoder_quality_args(encoder, 21));
    args.extend([
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.into(),
    ]);
    args
}

/// 錄製音訊 mux 參數：無聲影像（stream copy）+ WAV 轉 AAC 音軌，
/// 時長以影像為準（-t），faststart 方便播放器串流。
pub fn mux_audio_args(video: &str, wav: &str, duration_secs: f64, output: &str) -> Vec<String> {
    vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        video.into(),
        "-i".into(),
        wav.into(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "1:a:0".into(),
        "-c:v".into(),
        "copy".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "160k".into(),
        "-t".into(),
        secs(duration_secs),
        "-movflags".into(),
        "+faststart".into(),
        output.into(),
    ]
}

/// 從 `ffmpeg -encoders` 輸出挑可用的 H.264 編碼器：
/// libx264（GPL build）> libopenh264（LGPL build 內含）> mpeg4（內建）。
pub fn pick_encoder(encoders_output: &str) -> &'static str {
    for candidate in ["libx264", "libopenh264"] {
        if encoders_output
            .lines()
            .any(|l| l.split_whitespace().nth(1) == Some(candidate))
        {
            return candidate;
        }
    }
    "mpeg4"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_to_physical_scale_1() {
        let r = logical_to_physical(
            LogicalRect { x: 10.0, y: 20.0, width: 100.0, height: 50.0 },
            1.0,
            1920,
            1080,
        )
        .unwrap();
        assert_eq!(r, PhysicalRect { x: 10, y: 20, width: 100, height: 50 });
    }

    #[test]
    fn logical_to_physical_scale_150() {
        // 150% DPI：邏輯 100x50 -> 實體 150x75
        let r = logical_to_physical(
            LogicalRect { x: 100.0, y: 100.0, width: 100.0, height: 50.0 },
            1.5,
            2880,
            1620,
        )
        .unwrap();
        assert_eq!(r, PhysicalRect { x: 150, y: 150, width: 150, height: 75 });
    }

    #[test]
    fn logical_to_physical_clamps_to_image() {
        let r = logical_to_physical(
            LogicalRect { x: -20.0, y: 1000.0, width: 200.0, height: 200.0 },
            1.0,
            1920,
            1080,
        )
        .unwrap();
        assert_eq!(r, PhysicalRect { x: 0, y: 1000, width: 180, height: 80 });
    }

    #[test]
    fn logical_to_physical_rejects_empty() {
        assert!(logical_to_physical(
            LogicalRect { x: 0.0, y: 0.0, width: 0.0, height: 10.0 },
            1.0,
            100,
            100
        )
        .is_none());
        assert!(logical_to_physical(
            LogicalRect { x: 500.0, y: 0.0, width: 10.0, height: 10.0 },
            1.0,
            100,
            100
        )
        .is_none());
    }

    #[test]
    fn even_rect_makes_even() {
        let r = even_rect(PhysicalRect { x: 0, y: 0, width: 101, height: 51 });
        assert_eq!((r.width, r.height), (100, 50));
        let r = even_rect(PhysicalRect { x: 0, y: 0, width: 1, height: 1 });
        assert_eq!((r.width, r.height), (2, 2));
    }

    #[test]
    fn sanitize_file_name_strips_path_and_illegal() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("a<b>c:d.png"), "a_b_c_d.png");
        assert_eq!(sanitize_file_name(""), "screencut");
        assert_eq!(sanitize_file_name("截圖 1.png"), "截圖 1.png");
    }

    #[test]
    fn trim_args_copy_vs_reencode() {
        let copy = trim_args("in.mp4", "out.mp4", 1.5, 4.0, false, "libx264");
        assert!(copy.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(copy.windows(2).any(|w| w == ["-t", "2.500"]));
        let re = trim_args("in.mp4", "out.mp4", 1.5, 4.0, true, "libopenh264");
        assert!(re.windows(2).any(|w| w == ["-c:v", "libopenh264"]));
        assert_eq!(re.last().unwrap(), "out.mp4");
    }

    #[test]
    fn gif_args_clamps() {
        let args = gif_args("in.mp4", "out.gif", 0.0, 2.0, 9999, 99);
        let filter = args.iter().find(|a| a.contains("palettegen")).unwrap();
        assert!(filter.contains("fps=30"));
        assert!(filter.contains("scale=1920:-2"));
    }

    #[test]
    fn record_args_shape() {
        let args = record_args(1920, 1080, 24, "libx264", "out.mp4");
        assert!(args.windows(2).any(|w| w == ["-s", "1920x1080"]));
        assert!(args.windows(2).any(|w| w == ["-r", "24"]));
        assert_eq!(args.last().unwrap(), "out.mp4");
    }

    #[test]
    fn pick_encoder_prefers_x264() {
        let out = " V..... libopenh264          OpenH264\n V..... libx264              libx264 H.264\n";
        assert_eq!(pick_encoder(out), "libx264");
        let out2 = " V..... libopenh264          OpenH264\n";
        assert_eq!(pick_encoder(out2), "libopenh264");
        assert_eq!(pick_encoder(""), "mpeg4");
    }

    #[test]
    fn mux_audio_args_shape() {
        let a = mux_audio_args("v.mp4", "a.wav", 3.5, "out.mp4");
        assert!(a.windows(2).any(|w| w == ["-map", "1:a:0"]));
        assert!(a.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(a.windows(2).any(|w| w == ["-t", "3.500"]));
        assert_eq!(a.last().unwrap(), "out.mp4");
    }

    #[test]
    fn record_args_no_stats_and_encoder_specific() {
        let a = record_args(1920, 1080, 24, "libopenh264", "out.mp4");
        assert!(a.windows(2).any(|w| w == ["-loglevel", "error"]));
        assert!(a.contains(&"-nostats".to_string()));
        assert!(a.windows(2).any(|w| w == ["-b:v", "8M"]));
        assert!(!a.contains(&"-crf".to_string()));
        assert!(!a.contains(&"-preset".to_string()));
        let m = record_args(640, 480, 24, "mpeg4", "out.mp4");
        assert!(m.windows(2).any(|w| w == ["-q:v", "3"]));
        let x = record_args(640, 480, 24, "libx264", "out.mp4");
        assert!(x.windows(2).any(|w| w == ["-crf", "21"]));
    }

    #[test]
    fn trim_args_map_and_even_scale() {
        let re = trim_args("in.mp4", "out.mp4", 0.0, 1.0, true, "libopenh264");
        assert!(re.windows(2).any(|w| w == ["-map", "0:v:0"]));
        assert!(re.iter().any(|a| a.contains("trunc(iw/2)*2")));
        assert!(!re.contains(&"-crf".to_string()));
    }

    #[test]
    fn decide_layout_retina_fullscreen() {
        // mac Retina：monitor point 1512x982，幀實際 3024x1964
        let l = decide_record_layout(3024, 1964, None, 3024, 1964);
        assert_eq!((l.out_width, l.out_height), (3024, 1964));
        assert!(l.crop.is_none());
    }

    #[test]
    fn decide_layout_region_frame_is_region() {
        // 區域實體 800x600，Retina 幀 1600x1200（區域內容放大）=> 以幀為準
        let r = PhysicalRect { x: 200, y: 100, width: 800, height: 600 };
        let l = decide_record_layout(1600, 1200, Some(r), 3024, 1964);
        assert_eq!((l.out_width, l.out_height), (1600, 1200));
        assert!(l.crop.is_none());
    }

    #[test]
    fn decide_layout_region_backend_gave_full_frame() {
        let r = PhysicalRect { x: 200, y: 100, width: 800, height: 600 };
        let l = decide_record_layout(3024, 1964, Some(r), 3024, 1964);
        assert_eq!(l.crop, Some(r));
        assert_eq!((l.out_width, l.out_height), (800, 600));
    }

    #[test]
    fn sanitize_reserved_and_long() {
        assert_eq!(sanitize_file_name("CON.png"), "_CON.png");
        assert_eq!(sanitize_file_name("com1"), "_com1");
        assert_eq!(sanitize_file_name("LPT9.txt"), "_LPT9.txt");
        assert_eq!(sanitize_file_name("console.png"), "console.png");
        let long = format!("{}.png", "a".repeat(300));
        assert_eq!(sanitize_file_name(&long).chars().count(), 200);
        assert!(sanitize_file_name(&long).ends_with(".png"));
    }

    #[test]
    fn time_validation() {
        assert!(validate_time_range(f64::NAN, 1.0, None).is_err());
        assert!(validate_time_range(-1.0, 1.0, None).is_err());
        assert!(validate_time_range(2.0, 2.0, None).is_err());
        assert!(validate_time_range(0.0, 61.0, Some(60.0)).is_err());
        assert!(validate_time_range(0.0, 60.0, Some(60.0)).is_ok());
        assert!(validate_time_point(10.0, Some(5.0)).is_err());
        assert!(validate_time_point(f64::INFINITY, None).is_err());
    }

    #[test]
    fn ffmpeg_input_string_guard() {
        assert!(ffmpeg_input_string_ok("C:\\videos\\a.mp4"));
        assert!(ffmpeg_input_string_ok("/home/u/a.mp4"));
        assert!(!ffmpeg_input_string_ok("https://example.com/a.mp4"));
        assert!(!ffmpeg_input_string_ok("pipe:0"));
        assert!(!ffmpeg_input_string_ok("-i"));
        assert!(!ffmpeg_input_string_ok("lavfi:testsrc"));
    }

    #[test]
    fn extension_whitelist() {
        use std::path::Path;
        assert!(extension_allowed(Path::new("a.PNG"), &["png"]));
        assert!(!extension_allowed(Path::new("a.exe"), &["png"]));
        assert!(!extension_allowed(Path::new("noext"), &["png"]));
    }

    #[test]
    fn strip_verbatim() {
        use std::path::PathBuf;
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\videos\a.mp4")),
            PathBuf::from(r"C:\videos\a.mp4")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from("/home/u/a.mp4")),
            PathBuf::from("/home/u/a.mp4")
        );
    }

    #[test]
    fn pause_and_phase_logic() {
        assert_eq!(active_elapsed_secs(100.0, 30.0, 10.0), 60.0);
        assert_eq!(active_elapsed_secs(10.0, 30.0, 0.0), 0.0);
        assert!(RecorderPhase::Idle.can_start());
        assert!(!RecorderPhase::Starting.can_start());
        assert!(RecorderPhase::Stopping.is_busy());
    }
}
