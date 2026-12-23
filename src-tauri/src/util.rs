//! 純邏輯工具：座標換算、檔名、ffmpeg 參數組裝。皆有單元測試。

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
        "screencut".to_string()
    } else {
        cleaned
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
    let mut args = vec![
        "-y".into(),
        "-ss".into(),
        secs(start),
        "-i".into(),
        input.into(),
        "-t".into(),
        secs(dur),
    ];
    if reencode {
        args.extend([
            "-c:v".into(),
            encoder.into(),
            "-preset".into(),
            "veryfast".into(),
            "-crf".into(),
            "20".into(),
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
    let width = width.clamp(80, 1920);
    let fps = fps.clamp(1, 30);
    let filter = format!(
        "fps={fps},scale={width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"
    );
    vec![
        "-y".into(),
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
    vec![
        "-y".into(),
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
        "-an".into(),
        "-c:v".into(),
        encoder.into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        "21".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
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
        assert!(filter.contains("scale=1920:-1"));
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
}
