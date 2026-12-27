// 文字偵測（v0.16.0）：PP-OCRv5 mobile det（DBNet+MobileNetV3，
// Apache-2.0，模型內嵌）+ ort（ONNX Runtime 靜態連結，MIT）。
// 只偵測「哪裡有文字」不辨識內容；身分確認仍靠 OCR 錨點（track.rs）。
// 偵測失敗（模型載入/推論錯誤）回 Err，呼叫端降級回逐幀 OCR 版。

use std::sync::{Mutex, OnceLock};

use crate::track::FaceBox;

static MODEL: &[u8] = include_bytes!("../assets/ppocrv5-det.onnx");
/// 輸入長邊上限 640：搜尋區裁切後再降解析度（demo 實測長邊 960
/// 時偵測版與 OCR 版同速，640 時 10 秒影片 1.88s vs 2.22s、覆蓋率
/// 同為 100%；spike 搜尋區 640×352 約 30ms，OneOCR 單幀 120–190ms）。
const MAX_SIDE: u32 = 640;
const PROB_THRESHOLD: f32 = 0.3;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

fn session() -> Result<&'static Mutex<ort::session::Session>, String> {
    static SESSION: OnceLock<Result<Mutex<ort::session::Session>, String>> = OnceLock::new();
    SESSION
        .get_or_init(|| {
            let s = ort::session::Session::builder()
                .map_err(|e| format!("文字偵測初始化失敗：{e}"))?
                .with_intra_threads(4)
                .map_err(|e| format!("文字偵測初始化失敗：{e}"))?
                .commit_from_memory(MODEL)
                .map_err(|e| format!("文字偵測模型載入失敗：{e}"))?;
            Ok(Mutex::new(s))
        })
        .as_ref()
        .map_err(|e| e.clone())
}

/// 偵測是否可用（模型能載入）。供降級判斷，不假裝。
pub fn available() -> bool {
    session().is_ok()
}

/// 在 rgb24 影格的 region（x,y,w,h，影格座標）內偵測文字框，
/// 回傳影格座標的框（已 unclip 擴張補 DB 收縮）。
pub fn detect_boxes(
    rgb: &[u8],
    fw: u32,
    fh: u32,
    region: (u32, u32, u32, u32),
) -> Result<Vec<FaceBox>, String> {
    let (rx, ry, rw, rh) = (
        region.0.min(fw.saturating_sub(1)),
        region.1.min(fh.saturating_sub(1)),
        region.2.clamp(1, fw.saturating_sub(region.0.min(fw.saturating_sub(1))).max(1)),
        region.3.clamp(1, fh.saturating_sub(region.1.min(fh.saturating_sub(1))).max(1)),
    );
    // 輸入尺寸：長邊 ≤960、兩邊 32 倍數（DBNet stride 要求），不放大
    let scale = (MAX_SIDE as f64 / rw.max(rh) as f64).min(1.0);
    let iw = (((rw as f64 * scale) as u32).max(32) + 31) / 32 * 32;
    let ih = (((rh as f64 * scale) as u32).max(32) + 31) / 32 * 32;
    // 最近鄰縮放 + ImageNet 正規化，CHW
    let mut input = vec![0f32; 3 * (iw * ih) as usize];
    for y in 0..ih {
        let sy = ry + ((y as f64 + 0.5) * rh as f64 / ih as f64) as u32;
        let sy = sy.min(fh - 1);
        for x in 0..iw {
            let sx = rx + ((x as f64 + 0.5) * rw as f64 / iw as f64) as u32;
            let sx = sx.min(fw - 1);
            let p = ((sy * fw + sx) * 3) as usize;
            for c in 0..3 {
                let v = rgb.get(p + c).copied().unwrap_or(0) as f32 / 255.0;
                input[c * (iw * ih) as usize + (y * iw + x) as usize] = (v - MEAN[c]) / STD[c];
            }
        }
    }
    let tensor = ort::value::Tensor::from_array(([1usize, 3, ih as usize, iw as usize], input))
        .map_err(|e| format!("文字偵測輸入失敗：{e}"))?;
    let mut guard = session()?
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let outputs = guard
        .run(ort::inputs![tensor])
        .map_err(|e| format!("文字偵測推論失敗：{e}"))?;
    let (shape, prob) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("文字偵測輸出失敗：{e}"))?;
    // shape [1,1,H,W]
    if shape.len() != 4 {
        return Err("文字偵測輸出形狀異常".into());
    }
    let (oh, ow) = (shape[2] as usize, shape[3] as usize);
    if prob.len() < ow * oh {
        return Err("文字偵測輸出長度異常".into());
    }
    Ok(boxes_from_prob(prob, ow, oh, rx, ry, rw, rh))
}

/// prob map → 連通域框 + unclip 擴張，換算回影格座標。
fn boxes_from_prob(
    prob: &[f32],
    ow: usize,
    oh: usize,
    rx: u32,
    ry: u32,
    rw: u32,
    rh: u32,
) -> Vec<FaceBox> {
    let mut seen = vec![false; ow * oh];
    let mut out = Vec::new();
    for start in 0..ow * oh {
        if seen[start] || prob[start] <= PROB_THRESHOLD {
            continue;
        }
        // BFS 連通域
        let mut stack = vec![start];
        seen[start] = true;
        let (mut x0, mut y0, mut x1, mut y1) = (ow, oh, 0usize, 0usize);
        let mut area = 0usize;
        let mut sum = 0f32;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % ow, i / ow);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            area += 1;
            sum += prob[i];
            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx < ow && ny < oh {
                    let ni = ny * ow + nx;
                    if !seen[ni] && prob[ni] > PROB_THRESHOLD {
                        seen[ni] = true;
                        stack.push(ni);
                    }
                }
            }
        }
        if area < 24 || sum / area as f32 <= 0.45 {
            continue;
        }
        // DB 收縮補償（unclip）：擴張量 ≈ 面積/周長 × 1.5
        let bw = (x1 - x0 + 1) as f64;
        let bh = (y1 - y0 + 1) as f64;
        let expand = (area as f64 / (2.0 * (bw + bh)) * 1.5).clamp(1.0, 24.0);
        let sx = rw as f64 / ow as f64;
        let sy = rh as f64 / oh as f64;
        out.push(FaceBox {
            x: rx as f64 + (x0 as f64 - expand) * sx,
            y: ry as f64 + (y0 as f64 - expand) * sy,
            width: (bw + expand * 2.0) * sx,
            height: (bh + expand * 2.0) * sy,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_from_prob_unclips_and_maps() {
        // 100x50 prob，矩形 (20,10)-(59,19) 高機率
        let (ow, oh) = (100usize, 50usize);
        let mut prob = vec![0f32; ow * oh];
        for y in 10..20 {
            for x in 20..60 {
                prob[y * ow + x] = 0.9;
            }
        }
        let boxes = boxes_from_prob(&prob, ow, oh, 100, 200, 200, 100);
        assert_eq!(boxes.len(), 1);
        let b = boxes[0];
        // 影格座標：x 約 100+(20-expand)*2，寬 > 原始 80（unclip）
        assert!(b.x < 140.0 && b.x > 110.0, "x={}", b.x);
        assert!(b.width > 80.0, "w={}", b.width);
        assert!(b.y > 200.0 && b.height > 20.0);
        // 全零無框
        assert!(boxes_from_prob(&vec![0f32; ow * oh], ow, oh, 0, 0, 100, 50).is_empty());
    }

    #[test]
    fn model_loads_and_blank_has_no_boxes() {
        let rgb = vec![30u8; 640 * 360 * 3];
        let boxes = detect_boxes(&rgb, 640, 360, (0, 0, 640, 360)).expect("偵測應可用");
        assert!(boxes.is_empty(), "純色影格不應有文字框: {boxes:?}");
    }
}
