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

/// 是否為 UNC/網路路徑（`\\server\share`、`//server/share`、verbatim `\\?\UNC\...`）。
/// 網路路徑會觸發 SMB 連線與憑證外洩風險，一律拒絕（本機磁碟機/絕對路徑不受影響）。
pub fn is_unc_path(s: &str) -> bool {
    let s = s.trim();
    // Windows canonicalize 回傳 verbatim 磁碟路徑 \\?\C:\... 不是 UNC，放行；
    // \\?\UNC\server\share 才是網路路徑。
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        let b = rest.as_bytes();
        let is_drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/');
        return !is_drive;
    }
    s.starts_with("\\\\") || s.starts_with("//")
}

/// ffmpeg 輸入路徑字串基本檢查：擋 URL/協定（http:、pipe:、lavfi: 等）、
/// UNC 網路路徑、控制字元與以 `-` 開頭（會被當成選項）。
/// Windows 磁碟機路徑 `C:\\...` 放行。
pub fn ffmpeg_input_string_ok(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.starts_with('-') || s.contains("://") || is_unc_path(s) {
        return false;
    }
    if s.chars().any(|c| c.is_control()) {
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

/// ffmpeg 輸入協定白名單：只允許本機檔案，擋 http/pipe/concat 等協定
/// （惡意影片的 playlist/參照也無法外連或讀任意檔）。
pub const FFMPEG_PROTOCOL_WHITELIST: &str = "file";
/// ffmpeg 輸入格式白名單：只允許本 app 實際處理的容器
/// （mp4/mov=mov 家族、mkv/webm=matroska、燒錄 PNG=image2/png_pipe、
/// 錄製 mux 的 wav）。擋 concat/lavfi 等可參照外部檔案的 demuxer。
pub const FFMPEG_FORMAT_WHITELIST: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,image2,png_pipe,wav,gif";

/// 在每個 `-i <檔案>` 前插入 protocol/format whitelist（input option，
/// 每個輸入都要各自帶）。stdin 輸入（`-i -`，錄製 rawvideo）不加，
/// 已帶 whitelist 的不重複加。
pub fn with_ffmpeg_input_whitelists(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(args.len() + 8);
    // 上一個 -i 之後是否已插入/已有 whitelist（每個輸入各自需要一份）
    let mut whitelist_for_next_input = false;
    for (i, arg) in args.iter().enumerate() {
        if arg == "-protocol_whitelist" {
            whitelist_for_next_input = true;
        }
        if arg == "-i" {
            let next = args.get(i + 1).map(|s| s.as_str());
            if next != Some("-") && next.is_some() && !whitelist_for_next_input {
                out.push("-protocol_whitelist".into());
                out.push(FFMPEG_PROTOCOL_WHITELIST.into());
                out.push("-format_whitelist".into());
                out.push(FFMPEG_FORMAT_WHITELIST.into());
            }
            whitelist_for_next_input = false;
        }
        out.push(arg.clone());
    }
    out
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

// ---------- 剪輯一期：保留段（segments）模型 ----------

/// 一段保留區間（秒）。二期標註燒錄預留：前端 Segment 帶 overlays 陣列，
/// 後端一期只讀 start/end（serde 忽略未知欄位），結構可擴充不破壞相容。
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub start: f64,
    pub end: f64,
}

pub const MAX_SEGMENTS: usize = 64;
/// 單段最短長度（秒）：太短的段 concat 容易產出無幀段。
pub const MIN_SEGMENT_SECS: f64 = 0.05;

/// 驗證保留段清單：非空、≤64、每段合法、依時間排序且不重疊
/// （相鄰段 end==下一段 start 允許，前端切割即產生這種相鄰段）。
/// duration>0 時夾 end 到 duration、start 超出 duration 報錯。
/// 回傳正規化後清單（夾過 duration、丟掉夾完太短的尾段）。
pub fn validate_segments(
    segments: &[Segment],
    duration: f64,
) -> Result<Vec<Segment>, String> {
    if segments.is_empty() {
        return Err("沒有可匯出的保留段".into());
    }
    if segments.len() > MAX_SEGMENTS {
        return Err(format!("保留段太多（上限 {MAX_SEGMENTS} 段）"));
    }
    let mut out: Vec<Segment> = Vec::new();
    for seg in segments {
        validate_time_range(seg.start, seg.end, None)?;
        if seg.end - seg.start < MIN_SEGMENT_SECS {
            return Err("有保留段太短（至少 0.05 秒）".into());
        }
        if let Some(prev) = out.last() {
            if seg.start < prev.end - 1e-9 {
                return Err("保留段必須依時間排序且不可重疊".into());
            }
        }
        let mut seg = *seg;
        if duration > 0.0 {
            if seg.start >= duration {
                return Err(format!(
                    "保留段起點 {:.1} 秒超出影片長度 {:.1} 秒",
                    seg.start, duration
                ));
            }
            seg.end = seg.end.min(duration);
            if seg.end - seg.start < MIN_SEGMENT_SECS {
                continue;
            }
        }
        out.push(seg);
    }
    if out.is_empty() {
        return Err("沒有可匯出的保留段".into());
    }
    Ok(out)
}

pub fn segments_total_secs(segments: &[Segment]) -> f64 {
    segments.iter().map(|s| (s.end - s.start).max(0.0)).sum()
}

/// 匯出預設 → 最大高度（None=原畫質不縮放，只修奇數邊）。
pub fn preset_max_height(preset: &str) -> Result<Option<u32>, String> {
    match preset {
        "original" => Ok(None),
        "720p" => Ok(Some(720)),
        "480p" => Ok(Some(480)),
        _ => Err(format!("未知的匯出預設：{preset}")),
    }
}

/// 單段 + 原畫質 → 可 stream copy（快速、切點對齊 keyframe）；
/// 刪段拼接或縮放一律 re-encode。UI 不暴露 copy 選項，自動決定。
pub fn segments_use_copy(segments: &[Segment], preset: &str) -> bool {
    segments.len() == 1 && preset == "original"
}

fn scale_filter(max_height: Option<u32>) -> String {
    match max_height {
        // 只縮不放大、寬高皆偶數（H.264 yuv420p 要求）；filtergraph 內逗號需跳脫
        Some(h) => format!(
            "scale=w='trunc(iw*min(1\\,{h}/ih)/2)*2':h='trunc(min({h}\\,ih)/2)*2':flags=lanczos"
        ),
        None => "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
    }
}

/// 多段拼接 filter_complex：每段 trim+setpts（VFR 時間戳正規化：
/// settb=AVTB 統一時基供 concat）、音訊 atrim+asetpts+aresample 同步，
/// concat=n:v=1:a=1（無音軌時 a=0 分支）。輸出標籤 [vout]/[aout]。
pub fn segments_filter(
    segments: &[Segment],
    has_audio: bool,
    max_height: Option<u32>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut concat_inputs = String::new();
    for (i, seg) in segments.iter().enumerate() {
        parts.push(format!(
            "[0:v:0]trim=start={}:end={},setpts=PTS-STARTPTS,settb=AVTB,{}[v{i}]",
            secs(seg.start),
            secs(seg.end),
            scale_filter(max_height)
        ));
        concat_inputs.push_str(&format!("[v{i}]"));
        if has_audio {
            parts.push(format!(
                "[0:a:0]atrim=start={}:end={},asetpts=PTS-STARTPTS,aresample=48000[a{i}]",
                secs(seg.start),
                secs(seg.end)
            ));
            concat_inputs.push_str(&format!("[a{i}]"));
        }
    }
    if has_audio {
        parts.push(format!(
            "{concat_inputs}concat=n={}:v=1:a=1[vout][aout]",
            segments.len()
        ));
    } else {
        parts.push(format!(
            "{concat_inputs}concat=n={}:v=1:a=0[vout]",
            segments.len()
        ));
    }
    parts.join(";")
}

/// 編碼器品質參數（可指定 libopenh264 位元率；預設版見 encoder_quality_args）。
pub fn encoder_quality_args_br(encoder: &str, crf: u32, bitrate: &str) -> Vec<String> {
    match encoder {
        "libopenh264" => vec!["-b:v".into(), bitrate.into()],
        _ => encoder_quality_args(encoder, crf),
    }
}

/// 保留段匯出 MP4 參數。copy 路徑沿用 trim_args（單段原畫質）；
/// 否則 filter_complex 拼接 re-encode（crf/位元率依預設）。
pub fn export_segments_args(
    input: &str,
    output: &str,
    segments: &[Segment],
    preset: &str,
    has_audio: bool,
    encoder: &str,
) -> Result<Vec<String>, String> {
    let max_height = preset_max_height(preset)?;
    if segments_use_copy(segments, preset) {
        return Ok(trim_args(
            input,
            output,
            segments[0].start,
            segments[0].end,
            false,
            encoder,
        ));
    }
    let (crf, bitrate) = match preset {
        "720p" => (20, "5M"),
        "480p" => (22, "2.5M"),
        _ => (18, "10M"),
    };
    let mut args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        input.into(),
        "-filter_complex".into(),
        segments_filter(segments, has_audio, max_height),
        "-map".into(),
        "[vout]".into(),
    ];
    if has_audio {
        args.extend(["-map".into(), "[aout]".into()]);
    }
    args.extend(["-c:v".into(), encoder.into()]);
    args.extend(encoder_quality_args_br(encoder, crf, bitrate));
    args.extend(["-pix_fmt".into(), "yuv420p".into()]);
    if has_audio {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "160k".into(),
            "-ar".into(),
            "48000".into(),
        ]);
    } else {
        args.push("-an".into());
    }
    args.extend(["-movflags".into(), "+faststart".into(), output.into()]);
    Ok(args)
}

/// 保留段匯出 GIF 參數：先 trim+concat 拼接（無音訊），再 palette 兩段式。
pub fn gif_segments_args(
    input: &str,
    output: &str,
    segments: &[Segment],
    width: u32,
    fps: u32,
) -> Vec<String> {
    let width = even_down(width.clamp(80, 1920));
    let fps = fps.clamp(1, 30);
    let mut parts: Vec<String> = Vec::new();
    let mut concat_inputs = String::new();
    for (i, seg) in segments.iter().enumerate() {
        parts.push(format!(
            "[0:v:0]trim=start={}:end={},setpts=PTS-STARTPTS,settb=AVTB[v{i}]",
            secs(seg.start),
            secs(seg.end)
        ));
        concat_inputs.push_str(&format!("[v{i}]"));
    }
    parts.push(format!(
        "{concat_inputs}concat=n={}:v=1:a=0,fps={fps},scale={width}:-2:flags=lanczos,split[s0][s1]",
        segments.len()
    ));
    parts.push("[s0]palettegen[p]".into());
    parts.push("[s1][p]paletteuse[vout]".into());
    vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        input.into(),
        "-filter_complex".into(),
        parts.join(";"),
        "-map".into(),
        "[vout]".into(),
        "-loop".into(),
        "0".into(),
        output.into(),
    ]
}

/// PCM f32le 位元組 → 波形峰值桶（每桶 max |sample|，0..1）。
/// 尾端不足 4 bytes 的殘段忽略；空輸入回空。
pub fn peaks_from_pcm_f32le(bytes: &[u8], buckets: usize) -> Vec<f32> {
    let samples = bytes.len() / 4;
    if samples == 0 || buckets == 0 {
        return Vec::new();
    }
    let mut peaks = vec![0.0f32; buckets];
    for i in 0..samples {
        let v = f32::from_le_bytes([
            bytes[i * 4],
            bytes[i * 4 + 1],
            bytes[i * 4 + 2],
            bytes[i * 4 + 3],
        ]);
        if !v.is_finite() {
            continue;
        }
        let b = (i * buckets / samples).min(buckets - 1);
        let a = v.abs().min(1.0);
        if a > peaks[b] {
            peaks[b] = a;
        }
    }
    peaks
}

/// 波形抽樣率：總樣本數封頂約 200 萬（長影片降採樣，峰值仍可辨），
/// 上限 8000Hz、下限 100Hz。duration 未知（≤0）用 8000。
pub fn waveform_sample_rate(duration_secs: f64) -> u32 {
    if !(duration_secs > 0.0) || !duration_secs.is_finite() {
        return 8000;
    }
    let rate = (2_000_000.0 / duration_secs).floor();
    rate.clamp(100.0, 8000.0) as u32
}

/// 時間軸縮圖張數夾制（前端依寬度給，後端再夾一次）。
pub fn clamp_thumb_count(n: u32) -> u32 {
    n.clamp(8, 60)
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


// ---------- 剪輯標註燒錄（v0.11.0） ----------

/// 燒錄軌跡點（輸出時間 + 來源解析度座標）。
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnPoint {
    pub t: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 靜態標註 PNG（前端預渲染透明圖）。points 空 = 全畫面圖；
/// 有 points = 移動標註，overlay 位置/尺寸隨軌跡插值。
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnImage {
    pub png_base64: String,
    pub start: f64,
    pub end: f64,
    /// 只在標註真正的出現/消失端淡入/淡出（跟丟/刪段切口不淡）
    #[serde(default = "default_true")]
    pub fade_in: bool,
    #[serde(default = "default_true")]
    pub fade_out: bool,
    #[serde(default)]
    pub points: Vec<BurnPoint>,
}

/// 馬賽克/模糊遮罩（固定或關鍵幀跟隨，crop 座標隨時間表達式）。
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskRegion {
    pub kind: String,
    pub start: f64,
    pub end: f64,
    #[serde(default = "default_true")]
    pub fade_in: bool,
    #[serde(default = "default_true")]
    pub fade_out: bool,
    pub points: Vec<BurnPoint>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnPayload {
    #[serde(default)]
    pub images: Vec<BurnImage>,
    #[serde(default)]
    pub masks: Vec<MaskRegion>,
}

impl BurnPayload {
    pub fn is_empty(&self) -> bool {
        self.images.is_empty() && self.masks.is_empty()
    }
}

/// 燒錄 payload 總上限（靜態 PNG 群組 + 遮罩），與前端 MAX_BURN_ITEMS /
/// MAX_VIDEO_ANNS 一致：1000 條自動字幕也要能燒（S2-9）。
pub const MAX_BURN_ITEMS: usize = 1000;
/// 單 pass 上限：每項 filter 約 200 字元（靜態圖）+ 每軌跡點約 170 字元
/// （4 條 lerp 表達式），48 項靜態圖 filter 約 10k 字元、輸入路徑參數
/// 約 4k，遠低於 Windows 命令列 32767 上限；超過由 burn_batches 分批
/// 多 pass 燒錄（每 pass 重新編碼，遮罩先、靜態圖後，與既有兩 pass 順序一致）。
pub const MAX_BURN_ITEMS_PER_PASS: usize = 48;
/// 單 pass filter 估計長度上限（字元）：移動標註軌跡點多時提前分批。
pub const MAX_BURN_FILTER_CHARS_PER_PASS: usize = 12_000;
pub const MAX_BURN_POINTS: usize = 650;

/// 估計單一燒錄項產生的 filter 字元數（分批用，非精確值）。
fn burn_item_filter_chars(points: usize) -> usize {
    220 + points * 170
}

/// 把 payload 切成多個 pass：遮罩批次在前、靜態圖批次在後
/// （維持既有「先遮罩、後靜態圖」順序），每批 ≤48 項且估計
/// filter 長度 ≤12000 字元（至少 1 項，單項超長也獨立成批）。
pub fn burn_batches(payload: &BurnPayload) -> Vec<BurnPayload> {
    fn chunk<T: Clone>(
        items: &[T],
        points_of: impl Fn(&T) -> usize,
        make: impl Fn(Vec<T>) -> BurnPayload,
        out: &mut Vec<BurnPayload>,
    ) {
        let mut batch: Vec<T> = Vec::new();
        let mut chars = 0usize;
        for item in items {
            let cost = burn_item_filter_chars(points_of(item));
            if !batch.is_empty()
                && (batch.len() >= MAX_BURN_ITEMS_PER_PASS
                    || chars + cost > MAX_BURN_FILTER_CHARS_PER_PASS)
            {
                out.push(make(std::mem::take(&mut batch)));
                chars = 0;
            }
            chars += cost;
            batch.push(item.clone());
        }
        if !batch.is_empty() {
            out.push(make(batch));
        }
    }
    let mut out = Vec::new();
    chunk(
        &payload.masks,
        |m| m.points.len(),
        |masks| BurnPayload { images: Vec::new(), masks },
        &mut out,
    );
    chunk(
        &payload.images,
        |i| i.points.len(),
        |images| BurnPayload { images, masks: Vec::new() },
        &mut out,
    );
    out
}

/// 單 pass 驗證：總量驗證之外，單批不得超過 per-pass 上限
/// （防繞過分批直接組出超長命令列）。
pub fn validate_burn_pass(payload: &BurnPayload, kept_secs: f64) -> Result<(), String> {
    validate_burn(payload, kept_secs)?;
    if payload.images.len() + payload.masks.len() > MAX_BURN_ITEMS_PER_PASS {
        return Err(format!(
            "單批燒錄標註太多（上限 {MAX_BURN_ITEMS_PER_PASS} 個，需分批）"
        ));
    }
    Ok(())
}

fn validate_burn_interval(start: f64, end: f64, kept: f64) -> Result<(), String> {
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
        return Err("標註時間區間不合法".into());
    }
    if kept > 0.0 && end > kept + 0.5 {
        return Err("標註時間超出匯出長度".into());
    }
    Ok(())
}

fn validate_burn_points(points: &[BurnPoint]) -> Result<(), String> {
    if points.len() > MAX_BURN_POINTS {
        return Err("標註關鍵幀太多".into());
    }
    let mut prev_t = f64::NEG_INFINITY;
    for p in points {
        if ![p.t, p.x, p.y, p.width, p.height].iter().all(|v| v.is_finite()) {
            return Err("標註座標不合法".into());
        }
        if p.t < prev_t - 1e-9 {
            return Err("標註關鍵幀時間未排序".into());
        }
        prev_t = p.t;
    }
    Ok(())
}

pub fn validate_burn(payload: &BurnPayload, kept_secs: f64) -> Result<(), String> {
    if payload.images.len() + payload.masks.len() > MAX_BURN_ITEMS {
        return Err(format!("標註太多（上限 {MAX_BURN_ITEMS} 個）"));
    }
    for img in &payload.images {
        validate_burn_interval(img.start, img.end, kept_secs)?;
        validate_burn_points(&img.points)?;
    }
    for mask in &payload.masks {
        if mask.kind != "mosaic" && mask.kind != "blur" {
            return Err(format!("未知的遮罩種類：{}", mask.kind));
        }
        if mask.points.is_empty() {
            return Err("遮罩缺少位置".into());
        }
        validate_burn_interval(mask.start, mask.end, kept_secs)?;
        validate_burn_points(&mask.points)?;
    }
    Ok(())
}

/// 預設縮放後輸出尺寸（與 scale_filter 同邏輯：只縮不放大、偶數邊）。
pub fn output_dims(src_w: u32, src_h: u32, max_height: Option<u32>) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (src_w, src_h);
    }
    let factor = match max_height {
        Some(h) => (h as f64 / src_h as f64).min(1.0),
        None => 1.0,
    };
    let w = ((src_w as f64 * factor / 2.0).trunc() as u32 * 2).max(2);
    let h = ((src_h as f64 * factor / 2.0).trunc() as u32 * 2).max(2);
    (w, h)
}

fn fnum(v: f64) -> String {
    format!("{:.2}", v)
}

/// 分段線性插值 ffmpeg 表達式（t 為輸出時間）。
fn lerp_expr(points: &[(f64, f64)]) -> String {
    if points.is_empty() {
        return "0".into();
    }
    if points.len() == 1 {
        return fnum(points[0].1);
    }
    // 由後往前組巢狀 if(lt(t,ti), 線段, 其餘)
    let mut expr = fnum(points[points.len() - 1].1);
    for i in (0..points.len() - 1).rev() {
        let (t0, v0) = points[i];
        let (t1, v1) = points[i + 1];
        let seg = if (t1 - t0).abs() < 1e-9 {
            fnum(v1)
        } else {
            format!(
                "({}+({})*(t-{})/{})",
                fnum(v0),
                fnum(v1 - v0),
                fnum(t0),
                fnum(t1 - t0)
            )
        };
        expr = format!("if(lt(t,{}),{},{})", fnum(t1), seg, expr);
    }
    expr
}

fn default_true() -> bool {
    true
}

fn fade_filters(start: f64, end: f64, fade_in: bool, fade_out: bool) -> String {
    if !fade_in && !fade_out {
        return String::new();
    }
    let d = 0.3_f64.min((end - start) / 2.0);
    if d <= 0.01 {
        return String::new();
    }
    let mut out = String::new();
    if fade_in {
        out += &format!(",fade=t=in:st={}:d={}:alpha=1", secs(start), secs(d));
    }
    if fade_out {
        out += &format!(
            ",fade=t=out:st={}:d={}:alpha=1",
            secs((end - d).max(start)),
            secs(d)
        );
    }
    out
}

/// 標註燒錄 filter_complex：保留段拼接為底，依序疊靜態 PNG、
/// 最後疊馬賽克/模糊（隱私優先，遮罩在最上層）。
/// 回傳 (filter, 視訊輸出標籤)。image_paths 與 payload.images 一一對應
/// （輸入索引 1..=n，0 為來源影片）。
pub fn burn_filter(
    segments: &[Segment],
    has_audio: bool,
    max_height: Option<u32>,
    src_w: u32,
    src_h: u32,
    payload: &BurnPayload,
) -> (String, String) {
    let (out_w, out_h) = output_dims(src_w, src_h, max_height);
    let sx = if src_w > 0 { out_w as f64 / src_w as f64 } else { 1.0 };
    let sy = if src_h > 0 { out_h as f64 / src_h as f64 } else { 1.0 };
    let base = segments_filter(segments, has_audio, max_height)
        .replace("[vout]", "[vbase0]");
    let mut parts = vec![base];
    let mut cur = 0usize;
    for (i, img) in payload.images.iter().enumerate() {
        let input = i + 1;
        let fade = fade_filters(img.start, img.end, img.fade_in, img.fade_out);
        if img.points.is_empty() {
            // 全畫面 PNG：scale2ref 對齊底圖尺寸（720p/480p 自動等比）
            parts.push(format!("[{input}:v]format=rgba{fade}[ov{i}]"));
            parts.push(format!(
                "[ov{i}][vbase{cur}]scale2ref[ovs{i}][vbaser{cur}]"
            ));
            parts.push(format!(
                "[vbaser{cur}][ovs{i}]overlay=0:0:enable='between(t,{},{})'[vbase{}]",
                secs(img.start),
                secs(img.end),
                cur + 1
            ));
        } else {
            let xs: Vec<(f64, f64)> = img.points.iter().map(|p| (p.t, p.x * sx)).collect();
            let ys: Vec<(f64, f64)> = img.points.iter().map(|p| (p.t, p.y * sy)).collect();
            let ws: Vec<(f64, f64)> = img
                .points
                .iter()
                .map(|p| (p.t, (p.width * sx).max(2.0)))
                .collect();
            let hs: Vec<(f64, f64)> = img
                .points
                .iter()
                .map(|p| (p.t, (p.height * sy).max(2.0)))
                .collect();
            parts.push(format!(
                "[{input}:v]format=rgba{fade},scale=w='{}':h='{}':eval=frame[ov{i}]",
                lerp_expr(&ws),
                lerp_expr(&hs)
            ));
            parts.push(format!(
                "[vbase{cur}][ov{i}]overlay=x='{}':y='{}':enable='between(t,{},{})'[vbase{}]",
                lerp_expr(&xs),
                lerp_expr(&ys),
                secs(img.start),
                secs(img.end),
                cur + 1
            ));
        }
        cur += 1;
    }
    for (i, mask) in payload.masks.iter().enumerate() {
        // 座標夾進輸出畫面，插值不超出
        let clamp_pts: Vec<BurnPoint> = mask
            .points
            .iter()
            .map(|p| {
                let x = (p.x * sx).clamp(0.0, (out_w.saturating_sub(2)) as f64);
                let y = (p.y * sy).clamp(0.0, (out_h.saturating_sub(2)) as f64);
                BurnPoint {
                    t: p.t,
                    x,
                    y,
                    width: (p.width * sx).clamp(2.0, (out_w as f64 - x).max(2.0)),
                    height: (p.height * sy).clamp(2.0, (out_h as f64 - y).max(2.0)),
                }
            })
            .collect();
        let xs: Vec<(f64, f64)> = clamp_pts.iter().map(|p| (p.t, p.x)).collect();
        let ys: Vec<(f64, f64)> = clamp_pts.iter().map(|p| (p.t, p.y)).collect();
        let ws: Vec<(f64, f64)> = clamp_pts.iter().map(|p| (p.t, p.width)).collect();
        let hs: Vec<(f64, f64)> = clamp_pts.iter().map(|p| (p.t, p.height)).collect();
        let effect = if mask.kind == "mosaic" {
            let block = ((16.0 * sx).round() as u32).clamp(4, 64);
            format!("pixelize={block}:{block}")
        } else {
            let sigma = (20.0 * sx).clamp(5.0, 60.0);
            format!("gblur=sigma={}", fnum(sigma))
        };
        let fade = fade_filters(mask.start, mask.end, mask.fade_in, mask.fade_out);
        // crop w/h 表達式在 init 求值（t 未知會壞），改固定最大值裁切，
        // x/y 表達式逐幀跟隨，尺寸變化再 scale 表達式拉伸
        let crop_w = clamp_pts.iter().map(|p| p.width).fold(2.0_f64, f64::max).ceil();
        let crop_h = clamp_pts.iter().map(|p| p.height).fold(2.0_f64, f64::max).ceil();
        parts.push(format!("[vbase{cur}]split=2[mb{i}][mc{i}]"));
        parts.push(format!(
            "[mc{i}]crop=w={}:h={}:x='({})-({}-({}))/2':y='({})-({}-({}))/2',{effect},scale=w='{}':h='{}':eval=frame,format=rgba{fade}[mm{i}]",
            fnum(crop_w),
            fnum(crop_h),
            lerp_expr(&xs),
            fnum(crop_w),
            lerp_expr(&ws),
            lerp_expr(&ys),
            fnum(crop_h),
            lerp_expr(&hs),
            lerp_expr(&ws),
            lerp_expr(&hs)
        ));
        parts.push(format!(
            "[mb{i}][mm{i}]overlay=x='{}':y='{}':enable='between(t,{},{})'[vbase{}]",
            lerp_expr(&xs),
            lerp_expr(&ys),
            secs(mask.start),
            secs(mask.end),
            cur + 1
        ));
        cur += 1;
    }
    (parts.join(";"), format!("vbase{cur}"))
}

fn burn_image_inputs(image_paths: &[String], kept_secs: f64) -> Vec<String> {
    let mut args = Vec::new();
    for path in image_paths {
        args.extend([
            "-loop".into(),
            "1".into(),
            "-framerate".into(),
            "30".into(),
            "-t".into(),
            secs(kept_secs.max(0.1)),
            "-i".into(),
            path.clone(),
        ]);
    }
    args
}

/// 有標註的 MP4 匯出（一律 re-encode）。image_paths 為暫存 PNG 路徑。
#[allow(clippy::too_many_arguments)]
pub fn export_segments_annotated_args(
    input: &str,
    output: &str,
    segments: &[Segment],
    preset: &str,
    has_audio: bool,
    encoder: &str,
    src_w: u32,
    src_h: u32,
    image_paths: &[String],
    payload: &BurnPayload,
) -> Result<Vec<String>, String> {
    let max_height = preset_max_height(preset)?;
    let kept = segments_total_secs(segments);
    validate_burn_pass(payload, kept)?;
    if image_paths.len() != payload.images.len() {
        return Err("標註圖片數量不一致".into());
    }
    let (filter, vlabel) = burn_filter(segments, has_audio, max_height, src_w, src_h, payload);
    let (crf, bitrate) = match preset {
        "720p" => (20, "5M"),
        "480p" => (22, "2.5M"),
        _ => (18, "10M"),
    };
    let mut args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        input.into(),
    ];
    args.extend(burn_image_inputs(image_paths, kept));
    args.extend(["-filter_complex".into(), filter, "-map".into(), format!("[{vlabel}]")]);
    if has_audio {
        args.extend(["-map".into(), "[aout]".into()]);
    }
    args.extend(["-c:v".into(), encoder.into()]);
    args.extend(encoder_quality_args_br(encoder, crf, bitrate));
    args.extend(["-pix_fmt".into(), "yuv420p".into()]);
    if has_audio {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "160k".into(),
            "-ar".into(),
            "48000".into(),
        ]);
    } else {
        args.push("-an".into());
    }
    args.extend(["-movflags".into(), "+faststart".into(), output.into()]);
    Ok(args)
}

/// 有標註的 GIF 匯出：燒錄後 fps/scale/palette。
#[allow(clippy::too_many_arguments)]
pub fn gif_segments_annotated_args(
    input: &str,
    output: &str,
    segments: &[Segment],
    width: u32,
    fps: u32,
    src_w: u32,
    src_h: u32,
    image_paths: &[String],
    payload: &BurnPayload,
) -> Result<Vec<String>, String> {
    let kept = segments_total_secs(segments);
    validate_burn_pass(payload, kept)?;
    if image_paths.len() != payload.images.len() {
        return Err("標註圖片數量不一致".into());
    }
    let width = even_down(width.clamp(80, 1920));
    let fps = fps.clamp(1, 30);
    let (filter, vlabel) = burn_filter(segments, false, None, src_w, src_h, payload);
    let filter = format!(
        "{filter};[{vlabel}]fps={fps},scale={width}:-2:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse[vout]"
    );
    let mut args = vec![
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        input.into(),
    ];
    args.extend(burn_image_inputs(image_paths, kept));
    args.extend([
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[vout]".into(),
        "-loop".into(),
        "0".into(),
        output.into(),
    ]);
    Ok(args)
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
        // UNC 網路路徑一律拒（SMB/憑證外洩風險）
        assert!(!ffmpeg_input_string_ok(r"\\server\share\a.mp4"));
        assert!(!ffmpeg_input_string_ok("//server/share/a.mp4"));
        assert!(!ffmpeg_input_string_ok(r"\\?\UNC\server\share\a.mp4"));
        assert!(is_unc_path(r"\\server\share"));
        assert!(!is_unc_path(r"C:\videos\a.mp4"));
        assert!(!is_unc_path("/home/u/a.mp4"));
        // 控制字元拒絕
        assert!(!ffmpeg_input_string_ok("/home/u/a\n.mp4"));
    }

    #[test]
    fn ffmpeg_whitelist_injection() {
        let args: Vec<String> = ["-n", "-i", "in.mp4", "-loop", "1", "-i", "ann.png", "out.mp4"]
            .iter().map(|s| s.to_string()).collect();
        let out = with_ffmpeg_input_whitelists(&args);
        // 每個檔案輸入前各一份 whitelist
        assert_eq!(out.iter().filter(|a| *a == "-protocol_whitelist").count(), 2);
        assert_eq!(out.iter().filter(|a| *a == "-format_whitelist").count(), 2);
        let first_i = out.iter().position(|a| a == "-i").unwrap();
        assert_eq!(out[first_i - 1], FFMPEG_FORMAT_WHITELIST);
        // stdin 輸入（錄製 rawvideo）不加
        let rec = record_args(64, 64, 24, "libx264", "out.mp4");
        assert_eq!(with_ffmpeg_input_whitelists(&rec), rec);
        // 已帶 whitelist 不重複
        let once = with_ffmpeg_input_whitelists(&args);
        assert_eq!(with_ffmpeg_input_whitelists(&once), once);
    }

    #[test]
    fn burn_batches_split_and_limits() {
        let img = |start: f64| BurnImage {
            png_base64: String::new(), start, end: start + 1.0,
            fade_in: false, fade_out: false, points: vec![],
        };
        // 1000 條字幕（靜態圖）可通過總量驗證，分批每批 ≤48
        let payload = BurnPayload {
            images: (0..1000).map(|i| img(i as f64)).collect(),
            masks: vec![],
        };
        assert!(validate_burn(&payload, 2000.0).is_ok());
        assert!(validate_burn_pass(&payload, 2000.0).is_err(), "單批超限應擋");
        let batches = burn_batches(&payload);
        assert_eq!(batches.iter().map(|b| b.images.len()).sum::<usize>(), 1000);
        assert!(batches.iter().all(|b| b.images.len() <= MAX_BURN_ITEMS_PER_PASS));
        assert!(batches.iter().all(|b| validate_burn_pass(b, 2000.0).is_ok()));
        // 超過總上限 1000 擋下
        let too_many = BurnPayload {
            images: (0..1001).map(|i| img(i as f64)).collect(),
            masks: vec![],
        };
        assert!(validate_burn(&too_many, 2000.0).is_err());
        // 遮罩批次在靜態圖之前；軌跡點多時依 filter 長度提前分批
        let mask = |n: usize| MaskRegion {
            kind: "mosaic".into(), start: 0.0, end: 10.0,
            fade_in: false, fade_out: false,
            points: (0..n).map(|i| BurnPoint {
                t: i as f64 * 0.1, x: 0.0, y: 0.0, width: 10.0, height: 10.0,
            }).collect(),
        };
        let mixed = BurnPayload {
            images: vec![img(0.0)],
            masks: vec![mask(100), mask(100)],
        };
        let batches = burn_batches(&mixed);
        assert!(!batches[0].masks.is_empty(), "遮罩批次應在前");
        assert!(!batches[batches.len() - 1].images.is_empty(), "靜態圖批次應在後");
        // 每個 100 點遮罩估計 17220 字元 > 12000，各自成批
        assert_eq!(batches.iter().filter(|b| !b.masks.is_empty()).count(), 2);
        // 空 payload 無批次
        assert!(burn_batches(&BurnPayload::default()).is_empty());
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
    #[test]
    fn segments_validation() {
        let ok = validate_segments(
            &[Segment { start: 0.0, end: 2.0 }, Segment { start: 4.0, end: 6.0 }],
            10.0,
        )
        .unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(segments_total_secs(&ok), 4.0);
        // 相鄰段（切割產生）允許
        assert!(validate_segments(
            &[Segment { start: 0.0, end: 3.0 }, Segment { start: 3.0, end: 6.0 }],
            10.0
        )
        .is_ok());
        // 重疊/亂序/空/太短擋下
        assert!(validate_segments(
            &[Segment { start: 0.0, end: 4.0 }, Segment { start: 3.0, end: 6.0 }],
            10.0
        )
        .is_err());
        assert!(validate_segments(&[], 10.0).is_err());
        assert!(validate_segments(&[Segment { start: 1.0, end: 1.01 }], 10.0).is_err());
        // end 超出 duration 夾回；start 超出報錯
        let clamped = validate_segments(&[Segment { start: 8.0, end: 99.0 }], 10.0).unwrap();
        assert_eq!(clamped[0].end, 10.0);
        assert!(validate_segments(&[Segment { start: 11.0, end: 12.0 }], 10.0).is_err());
    }

    #[test]
    fn segments_filter_audio_and_silent() {
        let segs = [
            Segment { start: 0.0, end: 2.0 },
            Segment { start: 4.0, end: 6.5 },
        ];
        let f = segments_filter(&segs, true, Some(720));
        assert!(f.contains("trim=start=0.000:end=2.000"));
        assert!(f.contains("atrim=start=4.000:end=6.500"));
        assert!(f.contains("asetpts=PTS-STARTPTS"));
        assert!(f.contains("concat=n=2:v=1:a=1[vout][aout]"));
        assert!(f.contains("min(720\\,ih)"));
        let silent = segments_filter(&segs, false, None);
        assert!(!silent.contains("atrim"));
        assert!(silent.contains("concat=n=2:v=1:a=0[vout]"));
    }

    #[test]
    fn export_segments_copy_only_single_original() {
        let one = [Segment { start: 1.0, end: 4.0 }];
        assert!(segments_use_copy(&one, "original"));
        assert!(!segments_use_copy(&one, "720p"));
        let copy = export_segments_args("in.mp4", "out.mp4", &one, "original", true, "libx264")
            .unwrap();
        assert!(copy.windows(2).any(|w| w == ["-c", "copy"]));
        let scaled =
            export_segments_args("in.mp4", "out.mp4", &one, "720p", false, "libx264").unwrap();
        assert!(scaled.iter().any(|a| a.contains("concat=n=1:v=1:a=0")));
        assert!(scaled.contains(&"-an".to_string()));
        assert!(export_segments_args("in.mp4", "out.mp4", &one, "4k", true, "libx264").is_err());
    }

    #[test]
    fn gif_segments_and_peaks() {
        let segs = [Segment { start: 0.0, end: 2.0 }, Segment { start: 3.0, end: 4.0 }];
        let args = gif_segments_args("in.mp4", "out.gif", &segs, 640, 12);
        let filter = args.iter().find(|a| a.contains("palettegen")).unwrap();
        assert!(filter.contains("concat=n=2:v=1:a=0"));
        assert!(filter.contains("fps=12,scale=640:-2"));
        // PCM 峰值：4 樣本 2 桶
        let mut bytes = Vec::new();
        for v in [0.1f32, -0.9, 0.3, 0.2] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(peaks_from_pcm_f32le(&bytes, 2), vec![0.9, 0.3]);
        assert!(peaks_from_pcm_f32le(&[], 10).is_empty());
        assert_eq!(waveform_sample_rate(10.0), 8000);
        assert_eq!(waveform_sample_rate(3600.0), 555);
        assert_eq!(clamp_thumb_count(1000), 60);
        assert_eq!(clamp_thumb_count(1), 8);
    }

    #[test]
    fn burn_filter_mosaic_keyframes_and_scale() {
        let segs = [Segment { start: 0.0, end: 6.0 }];
        let payload = BurnPayload {
            images: vec![BurnImage {
                png_base64: String::new(), start: 1.0, end: 4.0, fade_in: true, fade_out: true, points: vec![],
            }],
            masks: vec![MaskRegion {
                kind: "mosaic".into(), start: 0.0, end: 6.0, fade_in: false, fade_out: false,
                points: vec![
                    BurnPoint { t: 0.0, x: 0.0, y: 100.0, width: 200.0, height: 200.0 },
                    BurnPoint { t: 3.0, x: 900.0, y: 100.0, width: 200.0, height: 200.0 },
                ],
            }],
        };
        // 720p：1920x1080 -> 1280x720，座標 x900 -> 600
        let args = export_segments_annotated_args(
            "in.mp4", "out.mp4", &segs, "720p", true, "libx264",
            1920, 1080, &["ann.png".into()], &payload,
        ).unwrap();
        let filter = args.iter().find(|a| a.contains("pixelize")).unwrap();
        assert!(filter.contains("scale2ref"), "{filter}");
        assert!(filter.contains("fade=t=in:st=1.000:d=0.300:alpha=1"), "{filter}");
        assert!(filter.contains("between(t,1.000,4.000)"), "{filter}");
        assert!(filter.contains("600.00"), "mosaic x 應縮放至 600: {filter}");
        assert!(filter.contains("if(lt(t,3.00)"), "{filter}");
        assert!(!args.windows(2).any(|w| w == ["-c", "copy"]));
        assert_eq!(output_dims(1920, 1080, Some(720)), (1280, 720));
        assert_eq!(output_dims(1280, 720, Some(720)), (1280, 720));
        assert_eq!(output_dims(854, 480, None), (854, 480));
    }

    #[test]
    fn burn_validation_and_lerp() {
        assert_eq!(lerp_expr(&[(0.0, 5.0)]), "5.00");
        let e = lerp_expr(&[(0.0, 0.0), (2.0, 100.0), (4.0, 100.0)]);
        assert!(e.contains("if(lt(t,2.00)"), "{e}");
        let bad = BurnPayload {
            images: vec![],
            masks: vec![MaskRegion {
                kind: "mosaic".into(), start: 5.0, end: 4.0, fade_in: false, fade_out: false,
                points: vec![BurnPoint { t: 0.0, x: 0.0, y: 0.0, width: 10.0, height: 10.0 }],
            }],
        };
        assert!(validate_burn(&bad, 10.0).is_err());
        let bad_kind = BurnPayload {
            images: vec![],
            masks: vec![MaskRegion {
                kind: "sparkle".into(), start: 0.0, end: 1.0, fade_in: false, fade_out: false,
                points: vec![BurnPoint { t: 0.0, x: 0.0, y: 0.0, width: 10.0, height: 10.0 }],
            }],
        };
        assert!(validate_burn(&bad_kind, 10.0).is_err());
    }

    /// 整合驗證（env gated）：SCREENCUTA_BURN_DEMO=ffmpeg|input|output|pngdir
    /// demo 影片為移動白方塊，馬賽克關鍵幀跟隨 + 靜態標註 PNG 燒錄。
    #[test]
    fn burn_demo_export_env() {
        let Ok(spec) = std::env::var("SCREENCUTA_BURN_DEMO") else { return };
        let parts: Vec<&str> = spec.split('|').collect();
        assert_eq!(parts.len(), 4);
        let (ffmpeg, input, output, pngdir) = (parts[0], parts[1], parts[2], parts[3]);
        let segs = [Segment { start: 0.0, end: 6.0 }];
        let payload = BurnPayload {
            images: vec![
                BurnImage {
                    png_base64: String::new(), start: 0.5, end: 3.5, fade_in: true, fade_out: true, points: vec![],
                },
                BurnImage {
                    png_base64: String::new(), start: 1.0, end: 4.0, fade_in: false, fade_out: false,
                    points: vec![
                        BurnPoint { t: 1.0, x: 50.0, y: 400.0, width: 220.0, height: 80.0 },
                        BurnPoint { t: 4.0, x: 650.0, y: 400.0, width: 220.0, height: 80.0 },
                    ],
                },
            ],
            masks: vec![MaskRegion {
                kind: "mosaic".into(), start: 0.0, end: 6.0, fade_in: false, fade_out: false,
                points: vec![
                    BurnPoint { t: 0.0, x: 80.0, y: 80.0, width: 160.0, height: 160.0 },
                    BurnPoint { t: 3.0, x: 680.0, y: 80.0, width: 160.0, height: 160.0 },
                    BurnPoint { t: 6.0, x: 80.0, y: 80.0, width: 160.0, height: 160.0 },
                ],
            }],
        };
        // 與 lib.rs run_burn_export 相同兩 pass：先遮罩、後靜態圖
        let intermediate = format!("{pngdir}/intermediate.mp4");
        let _ = std::fs::remove_file(&intermediate);
        let mask_payload = BurnPayload { images: vec![], masks: payload.masks.clone() };
        let args = export_segments_annotated_args(
            input, &intermediate, &segs, "original", true, "libopenh264",
            1280, 720, &[], &mask_payload,
        ).unwrap();
        let status = std::process::Command::new(ffmpeg).args(&args).status().unwrap();
        assert!(status.success(), "ffmpeg mask pass failed: {args:?}");
        let image_payload = BurnPayload { images: payload.images.clone(), masks: vec![] };
        let image_paths = vec![
            format!("{pngdir}/static.png"),
            format!("{pngdir}/moving.png"),
        ];
        let args = export_segments_annotated_args(
            &intermediate, output, &segs, "original", true, "libopenh264",
            1280, 720, &image_paths, &image_payload,
        ).unwrap();
        let status = std::process::Command::new(ffmpeg).args(&args).status().unwrap();
        assert!(status.success(), "ffmpeg image pass failed: {args:?}");
    }

}
