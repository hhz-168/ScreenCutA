//! OCR（文字辨識）：平台內建引擎抽象。
//!
//! - Windows：OneOCR 為主（執行時從使用者已安裝的 Snipping Tool 複製
//!   oneocr.dll / oneocr.onemodel / onnxruntime.dll 到 app cache 後載入；
//!   三檔為 Microsoft 版權軟體，本專案不散布、不進 repo），
//!   找不到時退 Windows.Media.Ocr 公開 API。
//! - macOS：二期接 Vision framework，本期回報不支援、前端隱藏入口。
//! - Linux：無系統內建 OCR，不做，前端隱藏入口。

#[cfg(windows)]
mod windows;

use base64::Engine;
use serde::Serialize;
use tauri::AppHandle;

/// 單行辨識結果。bbox 為輸入圖像素座標（左上原點）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// 0..1；引擎不提供時為 null。
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    /// "oneocr" | "media-ocr"
    pub engine: String,
    pub lines: Vec<OcrLine>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrCapability {
    pub supported: bool,
    /// 目前會使用的引擎（"oneocr" | "media-ocr"）；不支援時 null。
    pub engine: Option<String>,
    /// 給使用者看的說明（例如缺語言包的引導）；正常時 null。
    pub message: Option<String>,
}

/// 平台 OCR 引擎。輸入已解碼、白底合成的 RGBA 圖。
pub trait OcrEngine: Send {
    fn name(&self) -> &'static str;
    fn recognize(&mut self, img: &image::RgbaImage) -> Result<Vec<OcrLine>, String>;
}

/// 輸入上限：與匯出上限對齊，避免超大圖把引擎/UI 卡死。
const MAX_IMAGE_PIXELS: u64 = 100_000_000;
const MAX_IMAGE_SIDE: u32 = 20_000;
/// base64 字串長度上限（約 36MB 原始資料）。
const MAX_BASE64_LEN: usize = 48 * 1024 * 1024;

/// 解碼前端送來的 PNG base64，白底合成（透明處填白，OCR 對透明底不友善）。
fn decode_for_ocr(base64_data: &str) -> Result<image::RgbaImage, String> {
    if base64_data.len() > MAX_BASE64_LEN {
        return Err("OCR 圖片過大".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data.trim())
        .map_err(|e| format!("圖片解碼失敗：{e}"))?;
    let img = image::load_from_memory(&bytes).map_err(|e| format!("圖片解碼失敗：{e}"))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE
        || (w as u64) * (h as u64) > MAX_IMAGE_PIXELS
    {
        return Err(format!("OCR 圖片尺寸 {w}×{h} 超過上限"));
    }
    let rgba = img.to_rgba8();
    let mut out = image::RgbaImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
        let a = src[3] as u32;
        let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        *dst = image::Rgba([blend(src[0]), blend(src[1]), blend(src[2]), 255]);
    }
    Ok(out)
}

/// 由四角點算軸對齊 bbox（OneOCR 回傳四角座標）。
pub(crate) fn bbox_from_corners(xs: [f32; 4], ys: [f32; 4]) -> (f64, f64, f64, f64) {
    let min_x = xs.iter().cloned().fold(f32::INFINITY, f32::min);
    let max_x = xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let min_y = ys.iter().cloned().fold(f32::INFINITY, f32::min);
    let max_y = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    (
        min_x as f64,
        min_y as f64,
        (max_x - min_x).max(0.0) as f64,
        (max_y - min_y).max(0.0) as f64,
    )
}

fn join_lines(lines: &[OcrLine]) -> String {
    lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(windows)]
fn capability(app: &AppHandle) -> OcrCapability {
    windows::capability(app)
}

#[cfg(not(windows))]
fn capability(_app: &AppHandle) -> OcrCapability {
    OcrCapability {
        supported: false,
        engine: None,
        message: Some("此平台尚不支援 OCR".to_string()),
    }
}

#[tauri::command]
pub async fn ocr_capability(app: AppHandle) -> OcrCapability {
    // Windows 偵測要跑 Get-AppxPackage（子程序），放 blocking 執行緒不卡 UI。
    tauri::async_runtime::spawn_blocking(move || capability(&app))
        .await
        .unwrap_or(OcrCapability {
            supported: false,
            engine: None,
            message: Some("OCR 能力偵測失敗".to_string()),
        })
}

#[tauri::command]
pub async fn ocr_recognize(app: AppHandle, base64_data: String) -> Result<OcrResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let img = decode_for_ocr(&base64_data)?;
        #[cfg(windows)]
        {
            let (engine, lines) = windows::recognize(&app, &img)?;
            Ok(OcrResult {
                engine: engine.to_string(),
                text: join_lines(&lines),
                lines,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (&app, &img);
            Err("此平台尚不支援 OCR".to_string())
        }
    })
    .await
    .map_err(|e| format!("OCR 執行失敗：{e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbox_from_corners_axis_aligned() {
        let (x, y, w, h) = bbox_from_corners([10.0, 110.0, 105.0, 5.0], [20.0, 25.0, 60.0, 55.0]);
        assert_eq!((x, y, w, h), (5.0, 20.0, 105.0, 40.0));
    }

    #[test]
    fn decode_for_ocr_white_composite_and_limits() {
        // 2x1：半透明紅 + 全透明 -> 白底合成
        let mut img = image::RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 128]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 0, 0]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let out = decode_for_ocr(&b64).unwrap();
        assert_eq!(out.get_pixel(1, 0).0, [255, 255, 255, 255]);
        assert!(out.get_pixel(0, 0)[0] > 250 && out.get_pixel(0, 0)[1] > 120);
        assert!(decode_for_ocr("not-base64!!").is_err());
        assert!(decode_for_ocr(&"A".repeat(MAX_BASE64_LEN + 1)).is_err());
    }

    #[test]
    fn join_lines_newline() {
        let lines = vec![
            OcrLine { text: "第一行".into(), x: 0.0, y: 0.0, width: 1.0, height: 1.0, confidence: None },
            OcrLine { text: "第二行".into(), x: 0.0, y: 2.0, width: 1.0, height: 1.0, confidence: Some(0.9) },
        ];
        assert_eq!(join_lines(&lines), "第一行\n第二行");
    }
}
