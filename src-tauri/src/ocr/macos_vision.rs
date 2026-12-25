//! macOS OCR：Vision framework `VNRecognizeTextRequest`（系統內建、離線）。
//!
//! accurate 模式，語言繁中優先（supportedRecognitionLanguages 查詢後
//! 只設定系統支援的語言）。bbox 為 normalized 座標、原點左下，
//! 轉換為輸入圖像素座標（左上原點）見 `super::normalized_bbox_to_pixels`。

use objc2::rc::autoreleasepool;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use super::{normalized_bbox_to_pixels, pick_recognition_languages, OcrCapability, OcrLine};

fn supported_languages(request: &VNRecognizeTextRequest) -> Result<Vec<String>, String> {
    let langs = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
        .map_err(|e| format!("Vision 語言查詢失敗：{}", e.localizedDescription()))?;
    Ok(langs.iter().map(|s| s.to_string()).collect())
}

pub fn capability() -> OcrCapability {
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        match supported_languages(&request) {
            Ok(supported) => {
                let picked = pick_recognition_languages(&supported);
                if picked.is_empty() {
                    OcrCapability {
                        supported: false,
                        engine: None,
                        message: Some(
                            "此 macOS 版本的 Vision 不支援繁中/英文辨識，請更新 macOS".to_string(),
                        ),
                    }
                } else {
                    OcrCapability {
                        supported: true,
                        engine: Some("vision".to_string()),
                        message: None,
                    }
                }
            }
            Err(e) => OcrCapability {
                supported: false,
                engine: None,
                message: Some(e),
            },
        }
    })
}

pub fn recognize(img: &image::RgbaImage) -> Result<Vec<OcrLine>, String> {
    let (img_w, img_h) = (img.width(), img.height());
    // Vision handler 吃圖片 data；輸入已白底合成，編成 PNG 餵入。
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("OCR 圖片編碼失敗：{e}"))?;

    autoreleasepool(|_| {
        let data = NSData::with_bytes(&png);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &NSDictionary::new(),
        );

        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        let supported = supported_languages(&request)?;
        let picked = pick_recognition_languages(&supported);
        if picked.is_empty() {
            return Err("此 macOS 版本的 Vision 不支援繁中/英文辨識，請更新 macOS".to_string());
        }
        let lang_strings: Vec<objc2::rc::Retained<NSString>> =
            picked.iter().map(|l| NSString::from_str(l)).collect();
        let lang_refs: Vec<&NSString> = lang_strings.iter().map(|s| s.as_ref()).collect();
        request.setRecognitionLanguages(&NSArray::from_slice(&lang_refs));

        let req_ref: &VNRequest = request.as_ref();
        handler
            .performRequests_error(&NSArray::from_slice(&[req_ref]))
            .map_err(|e| format!("Vision 辨識失敗：{}", e.localizedDescription()))?;

        let mut lines = Vec::new();
        if let Some(results) = request.results() {
            for obs in results.iter() {
                let Some(best) = obs.topCandidates(1).iter().next() else {
                    continue;
                };
                let text = best.string().to_string();
                if text.trim().is_empty() {
                    continue;
                }
                let bb = unsafe { obs.boundingBox() };
                let (x, y, width, height) = normalized_bbox_to_pixels(
                    bb.origin.x,
                    bb.origin.y,
                    bb.size.width,
                    bb.size.height,
                    img_w,
                    img_h,
                );
                lines.push(OcrLine {
                    text,
                    x,
                    y,
                    width,
                    height,
                    confidence: Some(best.confidence() as f64),
                });
            }
        }
        // Vision 回傳大致閱讀順序；再依上→下、左→右穩定排序供面板顯示。
        lines.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        Ok(lines)
    })
}
