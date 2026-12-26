//! Windows OCR：OneOCR（Snipping Tool 引擎）為主、Windows.Media.Ocr 備援。
//!
//! OneOCR 三檔（oneocr.dll / oneocr.onemodel / onnxruntime.dll）為 Microsoft
//! 版權軟體，本專案不散布：執行時從使用者已安裝的 Snipping Tool 複製到
//! app cache 後載入（WindowsApps 目錄不能直接載 DLL）。C API 介面參考
//! 公開逆向專案（b1tg/win11-oneocr、AuroraWright/oneocr）與 Ken 的
//! OCR/oneocr_engine 封裝。

use std::ffi::{c_char, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager};

use super::{bbox_from_corners, OcrCapability, OcrEngine, OcrLine};

const ONEOCR_FILES: [&str; 3] = ["oneocr.dll", "oneocr.onemodel", "onnxruntime.dll"];
/// 模型解密金鑰（公開逆向專案取得，Snipping Tool 11.x）。
const MODEL_KEY: &[u8] = b"kj)TGtrK>f]b[Piow.gU+nC@s\"\"\"\"\"\"4";

// ---------------------------------------------------------------------------
// Snipping Tool 偵測與 cache 複製
// ---------------------------------------------------------------------------

fn cache_engine_dir(app: Option<&AppHandle>) -> Option<PathBuf> {
    if let Some(app) = app {
        return app.path().app_cache_dir().ok().map(|d| d.join("oneocr"));
    }
    // debug CLI（--track-test text）無 AppHandle：cache 目錄由 env 指定，
    // release 不讀 env，避免任意目錄 DLL 載入。
    #[cfg(debug_assertions)]
    {
        std::env::var_os("SCREENCUTA_OCR_CACHE_DIR").map(PathBuf::from)
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn files_present(dir: &Path) -> bool {
    ONEOCR_FILES.iter().all(|f| dir.join(f).is_file())
}

/// Get-AppxPackage 查 Snipping Tool 安裝目錄（子程序，隱藏視窗）。
fn find_snipping_tool_dir() -> Option<PathBuf> {
    let out = crate::util::hidden_command("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "(Get-AppxPackage -Name 'Microsoft.ScreenSketch').InstallLocation",
        ])
        .output()
        .ok()?;
    let loc = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if loc.is_empty() {
        return None;
    }
    let sub = PathBuf::from(loc).join("SnippingTool");
    if files_present(&sub) {
        Some(sub)
    } else {
        None
    }
}

/// 確保三檔已複製到 app cache（大小不同才重複製，暫存檔+rename 原子換入）。
fn ensure_cached(app: Option<&AppHandle>) -> Result<PathBuf, String> {
    let cache = cache_engine_dir(app).ok_or("無法取得 app cache 目錄")?;
    if files_present(&cache) {
        // 已有 cache：Snipping Tool 更新後大小改變才重複製（查不到來源就用 cache）。
        if let Some(src) = find_snipping_tool_dir() {
            let stale = ONEOCR_FILES.iter().any(|f| {
                let a = std::fs::metadata(src.join(f)).map(|m| m.len()).unwrap_or(0);
                let b = std::fs::metadata(cache.join(f)).map(|m| m.len()).unwrap_or(0);
                a != b
            });
            if !stale {
                return Ok(cache);
            }
        } else {
            return Ok(cache);
        }
    }
    let src = find_snipping_tool_dir()
        .ok_or("找不到 Snipping Tool 的 OneOCR 引擎（需要 Windows 11 已安裝 Snipping Tool）")?;
    std::fs::create_dir_all(&cache).map_err(|e| format!("建立 OCR cache 目錄失敗：{e}"))?;
    for f in ONEOCR_FILES {
        let tmp = cache.join(format!("{f}.tmp"));
        std::fs::copy(src.join(f), &tmp).map_err(|e| format!("複製 {f} 失敗：{e}"))?;
        let dst = cache.join(f);
        let _ = std::fs::remove_file(&dst);
        std::fs::rename(&tmp, &dst).map_err(|e| format!("寫入 {f} 失敗：{e}"))?;
    }
    Ok(cache)
}

/// 不觸發複製的能力偵測：cache 已有或 Snipping Tool 有三檔即視為 OneOCR 可用。
fn oneocr_available(app: &AppHandle) -> bool {
    if let Some(cache) = cache_engine_dir(Some(app)) {
        if files_present(&cache) {
            return true;
        }
    }
    find_snipping_tool_dir().is_some()
}

// ---------------------------------------------------------------------------
// OneOCR FFI
// ---------------------------------------------------------------------------

type Handle = i64;
type FnCreateInitOptions = unsafe extern "C" fn(*mut Handle) -> i64;
type FnSetUseModelDelayLoad = unsafe extern "C" fn(Handle, c_char) -> i64;
type FnCreatePipeline =
    unsafe extern "C" fn(*const c_char, *const c_char, Handle, *mut Handle) -> i64;
type FnCreateProcessOptions = unsafe extern "C" fn(*mut Handle) -> i64;
type FnSetMaxLineCount = unsafe extern "C" fn(Handle, i64) -> i64;
type FnRunPipeline =
    unsafe extern "C" fn(Handle, *const ImageStructure, Handle, *mut Handle) -> i64;
type FnGetCount = unsafe extern "C" fn(Handle, *mut i64) -> i64;
type FnGetLine = unsafe extern "C" fn(Handle, i64, *mut Handle) -> i64;
type FnGetWord = unsafe extern "C" fn(Handle, i64, *mut Handle) -> i64;
type FnGetContent = unsafe extern "C" fn(Handle, *mut *const c_char) -> i64;
type FnGetBBox = unsafe extern "C" fn(Handle, *mut *const BoundingBox) -> i64;
type FnGetConfidence = unsafe extern "C" fn(Handle, *mut f32) -> i64;
type FnRelease = unsafe extern "C" fn(Handle);

#[repr(C)]
struct ImageStructure {
    ty: i32,
    width: i32,
    height: i32,
    reserved: i32,
    step_size: i64,
    data_ptr: *const u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BoundingBox {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    x3: f32,
    y3: f32,
    x4: f32,
    y4: f32,
}

struct OneOcr {
    // 持有 Library 保證函數指標有效；先宣告在後面確保釋放順序（pipeline 先 release）。
    pipeline: Handle,
    init_options: Handle,
    process_options: Handle,
    run_pipeline: FnRunPipeline,
    get_line_count: FnGetCount,
    get_line: FnGetLine,
    get_line_content: FnGetContent,
    get_line_bbox: FnGetBBox,
    get_word_count: FnGetCount,
    get_word: FnGetWord,
    get_word_confidence: FnGetConfidence,
    release_result: FnRelease,
    release_pipeline: FnRelease,
    release_init_options: FnRelease,
    release_process_options: FnRelease,
    _onnx: libloading::Library,
    _lib: libloading::Library,
}

// SAFETY: OneOcr 只在全域 Mutex 內存取，同一時間只有一條執行緒呼叫 FFI。
unsafe impl Send for OneOcr {}

impl Drop for OneOcr {
    fn drop(&mut self) {
        unsafe {
            (self.release_process_options)(self.process_options);
            (self.release_pipeline)(self.pipeline);
            (self.release_init_options)(self.init_options);
        }
    }
}

impl OneOcr {
    fn load(dir: &Path) -> Result<Self, String> {
        unsafe {
            // 讓 oneocr.dll 找得到同目錄的 onnxruntime.dll：
            // 先預載 onnxruntime，再把目錄加入 DLL 搜尋路徑。
            let wide: Vec<u16> = dir
                .as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = windows::Win32::System::LibraryLoader::SetDllDirectoryW(
                windows::core::PCWSTR(wide.as_ptr()),
            );
            let onnx = libloading::Library::new(dir.join("onnxruntime.dll"))
                .map_err(|e| format!("載入 onnxruntime.dll 失敗：{e}"))?;
            let lib = libloading::Library::new(dir.join("oneocr.dll"))
                .map_err(|e| format!("載入 oneocr.dll 失敗：{e}"))?;

            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let s: libloading::Symbol<$ty> = lib
                        .get($name.as_bytes())
                        .map_err(|e| format!("oneocr.dll 缺少 {}：{e}", $name))?;
                    *s
                }};
            }
            let create_init: FnCreateInitOptions = sym!("CreateOcrInitOptions", FnCreateInitOptions);
            let set_delay: FnSetUseModelDelayLoad =
                sym!("OcrInitOptionsSetUseModelDelayLoad", FnSetUseModelDelayLoad);
            let create_pipeline: FnCreatePipeline = sym!("CreateOcrPipeline", FnCreatePipeline);
            let create_proc: FnCreateProcessOptions =
                sym!("CreateOcrProcessOptions", FnCreateProcessOptions);
            let set_max_lines: FnSetMaxLineCount =
                sym!("OcrProcessOptionsSetMaxRecognitionLineCount", FnSetMaxLineCount);

            let mut init_options: Handle = 0;
            if create_init(&mut init_options) != 0 || init_options == 0 {
                return Err("CreateOcrInitOptions 失敗".to_string());
            }
            set_delay(init_options, 0);
            let model_path = CString::new(dir.join("oneocr.onemodel").to_string_lossy().as_bytes())
                .map_err(|_| "模型路徑不合法".to_string())?;
            let key = CString::new(MODEL_KEY).unwrap();
            let mut pipeline: Handle = 0;
            let ret = create_pipeline(
                model_path.as_ptr(),
                key.as_ptr(),
                init_options,
                &mut pipeline,
            );
            if ret != 0 || pipeline == 0 {
                return Err(format!("CreateOcrPipeline 失敗，代碼：{ret}"));
            }
            let mut process_options: Handle = 0;
            if create_proc(&mut process_options) != 0 || process_options == 0 {
                return Err("CreateOcrProcessOptions 失敗".to_string());
            }
            set_max_lines(process_options, 1000);

            Ok(Self {
                pipeline,
                init_options,
                process_options,
                run_pipeline: sym!("RunOcrPipeline", FnRunPipeline),
                get_line_count: sym!("GetOcrLineCount", FnGetCount),
                get_line: sym!("GetOcrLine", FnGetLine),
                get_line_content: sym!("GetOcrLineContent", FnGetContent),
                get_line_bbox: sym!("GetOcrLineBoundingBox", FnGetBBox),
                get_word_count: sym!("GetOcrLineWordCount", FnGetCount),
                get_word: sym!("GetOcrWord", FnGetWord),
                get_word_confidence: sym!("GetOcrWordConfidence", FnGetConfidence),
                release_result: sym!("ReleaseOcrResult", FnRelease),
                release_pipeline: sym!("ReleaseOcrPipeline", FnRelease),
                release_init_options: sym!("ReleaseOcrInitOptions", FnRelease),
                release_process_options: sym!("ReleaseOcrProcessOptions", FnRelease),
                _onnx: onnx,
                _lib: lib,
            })
        }
    }
}

impl OcrEngine for OneOcr {
    fn name(&self) -> &'static str {
        "oneocr"
    }

    fn recognize(&mut self, img: &image::RgbaImage) -> Result<Vec<OcrLine>, String> {
        let (w, h) = (img.width(), img.height());
        // RGBA -> BGRA
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for p in img.pixels() {
            bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        let structure = ImageStructure {
            ty: 3,
            width: w as i32,
            height: h as i32,
            reserved: 0,
            step_size: (w * 4) as i64,
            data_ptr: bgra.as_ptr(),
        };
        unsafe {
            let mut result: Handle = 0;
            let ret = (self.run_pipeline)(
                self.pipeline,
                &structure,
                self.process_options,
                &mut result,
            );
            if ret != 0 || result == 0 {
                return Err(format!("RunOcrPipeline 失敗，代碼：{ret}"));
            }
            let lines = self.parse(result);
            (self.release_result)(result);
            lines
        }
    }
}

impl OneOcr {
    unsafe fn parse(&self, result: Handle) -> Result<Vec<OcrLine>, String> {
        let mut count: i64 = 0;
        if (self.get_line_count)(result, &mut count) != 0 {
            return Err("GetOcrLineCount 失敗".to_string());
        }
        let mut lines = Vec::new();
        for i in 0..count {
            let mut line: Handle = 0;
            if (self.get_line)(result, i, &mut line) != 0 || line == 0 {
                continue;
            }
            let mut content: *const c_char = std::ptr::null();
            (self.get_line_content)(line, &mut content);
            let text = if content.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(content)
                    .to_string_lossy()
                    .into_owned()
            };
            let mut bbox_ptr: *const BoundingBox = std::ptr::null();
            (self.get_line_bbox)(line, &mut bbox_ptr);
            let (x, y, width, height) = if bbox_ptr.is_null() {
                (0.0, 0.0, 0.0, 0.0)
            } else {
                let b = *bbox_ptr;
                bbox_from_corners([b.x1, b.x2, b.x3, b.x4], [b.y1, b.y2, b.y3, b.y4])
            };
            // 行信心 = 詞信心平均（拿不到就 null）
            let mut word_count: i64 = 0;
            let mut confidence = None;
            if (self.get_word_count)(line, &mut word_count) == 0 && word_count > 0 {
                let (mut sum, mut n) = (0f32, 0u32);
                for j in 0..word_count {
                    let mut word: Handle = 0;
                    if (self.get_word)(line, j, &mut word) != 0 || word == 0 {
                        continue;
                    }
                    let mut conf: f32 = 0.0;
                    if (self.get_word_confidence)(word, &mut conf) == 0 {
                        sum += conf;
                        n += 1;
                    }
                }
                if n > 0 {
                    confidence = Some((sum / n as f32) as f64);
                }
            }
            if !text.trim().is_empty() {
                lines.push(OcrLine { text, x, y, width, height, confidence });
            }
        }
        Ok(lines)
    }
}

/// OneOCR pipeline pool：每個 slot 一份獨立 pipeline（模型各載一份），
/// 文字跟隨多執行緒平行辨識不同幀時各用一個 slot，不搶同一把鎖。
/// 一般 OCR 用 slot 0。slot 上限 8，控制模型記憶體。
static ONEOCR_POOL: Mutex<Vec<Arc<Mutex<Option<OneOcr>>>>> = Mutex::new(Vec::new());
/// pipeline 初始化串行化（ensure_cached 複製/查 Snipping Tool 不可並行跑）。
static ONEOCR_INIT: Mutex<()> = Mutex::new(());
/// 已解析的引擎目錄（ensure_cached 每次查 Get-AppxPackage 很慢，只解析一次）。
static ONEOCR_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

fn pool_slot(slot: usize) -> Arc<Mutex<Option<OneOcr>>> {
    let slot = slot.min(7);
    let mut pool = ONEOCR_POOL.lock().unwrap_or_else(|e| e.into_inner());
    while pool.len() <= slot {
        pool.push(Arc::new(Mutex::new(None)));
    }
    pool[slot].clone()
}

/// 解析引擎目錄（ensure_cached 可能複製檔案/查 Snipping Tool，串行化；
/// 只解析一次，之後各 slot 的模型載入可平行，v0.14.4 剖面：每份
/// pipeline 載入約 1 秒，舊版在 INIT 鎖內載入讓多 slot 串行等待）。
fn engine_dir(app: Option<&AppHandle>) -> Result<PathBuf, String> {
    let _init = ONEOCR_INIT.lock().unwrap_or_else(|e| e.into_inner());
    let mut cached = ONEOCR_DIR.lock().unwrap_or_else(|e| e.into_inner());
    if cached.is_none() {
        *cached = Some(ensure_cached(app)?);
    }
    Ok(cached.clone().unwrap())
}

fn ensure_slot_loaded(
    app: Option<&AppHandle>,
    slot: usize,
) -> Result<Arc<Mutex<Option<OneOcr>>>, String> {
    let slot_arc = pool_slot(slot);
    {
        let mut guard = slot_arc.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            let dir = engine_dir(app)?;
            // 模型載入在 slot 鎖內、INIT 鎖外：不同 slot 可平行載入，
            // 同 slot 只載入一次。
            *guard = Some(OneOcr::load(&dir)?);
        }
    }
    Ok(slot_arc)
}

/// 平行預載前 `slots` 份 pipeline（背景執行緒，失敗忽略，正式辨識時
/// 會再試並回報錯誤）。已載入的 slot 直接跳過。
pub fn prewarm(app: Option<&AppHandle>, slots: usize) {
    for slot in 0..slots.min(8) {
        let app = app.cloned();
        std::thread::spawn(move || {
            let _ = ensure_slot_loaded(app.as_ref(), slot);
        });
    }
}

fn recognize_oneocr(
    app: Option<&AppHandle>,
    img: &image::RgbaImage,
    slot: usize,
) -> Result<Vec<OcrLine>, String> {
    let slot_arc = ensure_slot_loaded(app, slot)?;
    let mut guard = slot_arc.lock().unwrap_or_else(|e| e.into_inner());
    let engine = guard
        .as_mut()
        .ok_or_else(|| "OCR 引擎未載入".to_string())?;
    // FFI panic 不毒化 slot：捕捉後丟棄該 pipeline，下次辨識重新載入。
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.recognize(img))) {
        Ok(r) => r,
        Err(payload) => {
            *guard = None;
            let msg = if let Some(m) = payload.downcast_ref::<&str>() {
                m.to_string()
            } else if let Some(m) = payload.downcast_ref::<String>() {
                m.clone()
            } else {
                "未知內部錯誤".to_string()
            };
            Err(format!("OneOCR 辨識異常：{msg}"))
        }
    }
}

// ---------------------------------------------------------------------------
// Windows.Media.Ocr 備援
// ---------------------------------------------------------------------------

fn media_engine() -> Result<windows::Media::Ocr::OcrEngine, String> {
    use windows::Globalization::Language;
    use windows::Media::Ocr::OcrEngine;
    // 語言優先 zh-Hant，其次使用者設定檔語言。
    for tag in ["zh-Hant", "zh-TW"] {
        if let Ok(lang) = Language::CreateLanguage(&windows::core::HSTRING::from(tag)) {
            if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    return Ok(engine);
                }
            }
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        "Windows.Media.Ocr 無可用語言包：請到「設定 → 時間與語言 → 語言與地區」\
         為繁體中文安裝 OCR（文字辨識）選用功能後再試"
            .to_string()
    })
}

fn recognize_media(img: &image::RgbaImage) -> Result<Vec<OcrLine>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Security::Cryptography::CryptographicBuffer;

    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }
    let (w, h) = (img.width(), img.height());
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for p in img.pixels() {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let buffer = CryptographicBuffer::CreateFromByteArray(&bgra)
        .map_err(|e| format!("建立影像緩衝失敗：{e}"))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
    )
    .map_err(|e| format!("建立 SoftwareBitmap 失敗：{e}"))?;
    let engine = media_engine()?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .and_then(|op| op.get())
        .map_err(|e| format!("Windows.Media.Ocr 辨識失敗：{e}"))?;
    let mut lines = Vec::new();
    if let Ok(ocr_lines) = result.Lines() {
        for line in ocr_lines {
            let text = line.Text().map(|t| t.to_string()).unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            // 行 bbox = 詞 bbox 聯集
            let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
            let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
            if let Ok(words) = line.Words() {
                for word in words {
                    if let Ok(r) = word.BoundingRect() {
                        min_x = min_x.min(r.X);
                        min_y = min_y.min(r.Y);
                        max_x = max_x.max(r.X + r.Width);
                        max_y = max_y.max(r.Y + r.Height);
                    }
                }
            }
            let (x, y, width, height) = if min_x.is_finite() {
                (
                    min_x as f64,
                    min_y as f64,
                    (max_x - min_x).max(0.0) as f64,
                    (max_y - min_y).max(0.0) as f64,
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            lines.push(OcrLine { text, x, y, width, height, confidence: None });
        }
    }
    Ok(lines)
}

// ---------------------------------------------------------------------------
// 對外
// ---------------------------------------------------------------------------

pub fn capability(app: &AppHandle) -> OcrCapability {
    if oneocr_available(app) {
        OcrCapability { supported: true, engine: Some("oneocr".into()), message: None }
    } else if media_engine().is_ok() {
        OcrCapability {
            supported: true,
            engine: Some("media-ocr".into()),
            message: Some("未偵測到 Snipping Tool OneOCR，使用 Windows.Media.Ocr".into()),
        }
    } else {
        OcrCapability {
            supported: true,
            engine: None,
            message: Some(
                "找不到可用 OCR 引擎：請安裝 Snipping Tool（Windows 11），或到\
                 「設定 → 時間與語言 → 語言與地區」為繁體中文安裝 OCR 選用功能"
                    .into(),
            ),
        }
    }
}

/// OneOCR 為主；載入/辨識失敗時退 Media.Ocr，錯誤訊息合併說明。
pub fn recognize(
    app: Option<&AppHandle>,
    img: &image::RgbaImage,
    slot: usize,
) -> Result<(&'static str, Vec<OcrLine>), String> {
    match recognize_oneocr(app, img, slot) {
        Ok(lines) => Ok(("oneocr", lines)),
        Err(one_err) => {
            eprintln!("[ocr] OneOCR failed, falling back to Media.Ocr: {one_err}");
            match recognize_media(img) {
            Ok(lines) => Ok(("media-ocr", lines)),
                Err(media_err) => Err(format!("OneOCR：{one_err}；Windows.Media.Ocr：{media_err}")),
            }
        }
    }
}
