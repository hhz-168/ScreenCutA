// 人臉自動跟隨（v0.13.0）：YuNet 人臉偵測（OpenCV Zoo，MIT，權重內嵌）
// + 自寫推論（模型只有 Conv/Relu/MaxPool/Resize/Add；tract 實測讓 exe
// 增加 17MB 超出約定，改自寫引擎，權重由 ONNX 轉出、略過 kps 頭）。
// ffmpeg pipe 抽幀 → 逐幀偵測 → 關聯初始框
// 最近的人臉 → 平滑軌道 + 跟丟區段。結果回前端走既有 applyTrack 關鍵幀。
// 只偵測不辨識；跟丟時保持最後位置（馬賽克寧可停住不可露臉）。

use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::util;

static WEIGHTS_BIN: &[u8] = include_bytes!("../assets/yunet-weights.bin");
/// YuNet 2023mar 模型固定輸入 640×640。
const INPUT: usize = 640;
const STRIDES: [usize; 3] = [8, 16, 32];
const SCORE_THRESHOLD: f32 = 0.7;
const NMS_IOU: f32 = 0.3;
/// 三種跟隨統一取樣率上限（v0.20.0）：固定 24fps，源 fps 較低時
/// 不超過源 fps（避免重複幀灌水軌道）。
pub const TRACK_FPS: f64 = 24.0;

pub fn effective_track_fps(source_fps: f64) -> f64 {
    if source_fps.is_finite() && source_fps > 0.0 {
        source_fps.min(TRACK_FPS)
    } else {
        TRACK_FPS
    }
}
/// 分析寬度上限（來源更寬時 ffmpeg 先縮到 640 再 letterbox 進 640×640）。
const ANALYSIS_WIDTH: u32 = 640;
const MAX_INTERVAL_SECS: f64 = 1800.0;

static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn request_cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl FaceBox {
    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackSample {
    pub t: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostRange {
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceTrackResult {
    pub samples: Vec<TrackSample>,
    pub lost: Vec<LostRange>,
    /// 有偵測到跟隨人臉的取樣比例 0..1
    pub coverage: f64,
    pub total_frames: usize,
    pub detected_frames: usize,
    /// 文字跟隨辨識到的目標文字（人臉/物件跟隨為 null）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_text: Option<String>,
    /// 全畫面文字跟隨：每個符合文字一條軌道（單一跟隨為空，
    /// 主結果即第一條/唯一軌道）
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub tracks: Vec<TextTrackResult>,
    /// 本次跟隨實際 OCR 呼叫次數（批次畫布版：約每秒 2 次）。
    #[serde(default)]
    pub ocr_calls: usize,
}

/// 全畫面文字跟隨的單一目標軌道。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextTrackResult {
    pub samples: Vec<TrackSample>,
    pub lost: Vec<LostRange>,
    pub coverage: f64,
    pub total_frames: usize,
    pub detected_frames: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackProgress {
    pub done: usize,
    pub total: usize,
}

/// letterbox 變換：來源影格 (fw×fh) 等比縮放貼進 640×640，記錄縮放與偏移。
#[derive(Clone, Copy)]
struct Letterbox {
    scale: f64,
    pad_x: f64,
    pad_y: f64,
}

impl Letterbox {
    fn new(fw: u32, fh: u32) -> Self {
        let scale = (INPUT as f64 / fw as f64).min(INPUT as f64 / fh as f64);
        Self {
            scale,
            pad_x: (INPUT as f64 - fw as f64 * scale) / 2.0,
            pad_y: (INPUT as f64 - fh as f64 * scale) / 2.0,
        }
    }
    /// 模型座標 → 來源影格座標
    fn to_frame(&self, b: FaceBox) -> FaceBox {
        FaceBox {
            x: (b.x - self.pad_x) / self.scale,
            y: (b.y - self.pad_y) / self.scale,
            width: b.width / self.scale,
            height: b.height / self.scale,
        }
    }
}

#[derive(Clone)]
struct Tensor {
    c: usize,
    h: usize,
    w: usize,
    data: Vec<f32>,
}

enum Op {
    Conv { input: &'static str, output: &'static str, w: usize, b: usize, oc: usize, icg: usize, k: usize, stride: usize, group: usize },
    Relu { input: &'static str, output: &'static str },
    MaxPool { input: &'static str, output: &'static str },
    Resize2x { input: &'static str, output: &'static str },
    Add { a: &'static str, b: &'static str, output: &'static str },
}

/// YuNet 圖（略過 kps 頭），權重偏移對應 assets/yunet-weights.bin。
static OPS: &[Op] = &[
    Op::Conv { input: "input", output: "419", w: 0, b: 432, oc: 16, icg: 3, k: 3, stride: 2, group: 1 },
    Op::Relu { input: "419", output: "184" },
    Op::Conv { input: "184", output: "185", w: 448, b: 704, oc: 16, icg: 16, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "185", output: "422", w: 720, b: 864, oc: 16, icg: 1, k: 3, stride: 1, group: 16 },
    Op::Relu { input: "422", output: "188" },
    Op::MaxPool { input: "188", output: "189" },
    Op::Conv { input: "189", output: "190", w: 880, b: 1136, oc: 16, icg: 16, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "190", output: "425", w: 1152, b: 1296, oc: 16, icg: 1, k: 3, stride: 1, group: 16 },
    Op::Relu { input: "425", output: "193" },
    Op::Conv { input: "193", output: "194", w: 1312, b: 1824, oc: 32, icg: 16, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "194", output: "428", w: 1856, b: 2144, oc: 32, icg: 1, k: 3, stride: 1, group: 32 },
    Op::Relu { input: "428", output: "197" },
    Op::Conv { input: "197", output: "198", w: 2176, b: 3200, oc: 32, icg: 32, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "198", output: "431", w: 3232, b: 3520, oc: 32, icg: 1, k: 3, stride: 1, group: 32 },
    Op::Relu { input: "431", output: "201" },
    Op::Conv { input: "201", output: "202", w: 3552, b: 5600, oc: 64, icg: 32, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "202", output: "434", w: 5664, b: 6240, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "434", output: "205" },
    Op::MaxPool { input: "205", output: "206" },
    Op::Conv { input: "206", output: "207", w: 6304, b: 10400, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "207", output: "437", w: 10464, b: 11040, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "437", output: "210" },
    Op::Conv { input: "210", output: "211", w: 11104, b: 15200, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "211", output: "440", w: 15264, b: 15840, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "440", output: "214" },
    Op::MaxPool { input: "214", output: "215" },
    Op::Conv { input: "215", output: "216", w: 15904, b: 20000, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "216", output: "443", w: 20064, b: 20640, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "443", output: "219" },
    Op::Conv { input: "219", output: "220", w: 20704, b: 24800, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "220", output: "446", w: 24864, b: 25440, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "446", output: "223" },
    Op::MaxPool { input: "223", output: "224" },
    Op::Conv { input: "224", output: "225", w: 25504, b: 29600, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "225", output: "449", w: 29664, b: 30240, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "449", output: "228" },
    Op::Conv { input: "228", output: "229", w: 30304, b: 34400, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "229", output: "452", w: 34464, b: 35040, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "452", output: "232" },
    Op::Conv { input: "232", output: "233", w: 35104, b: 39200, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "233", output: "455", w: 39264, b: 39840, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "455", output: "236" },
    Op::Resize2x { input: "236", output: "241" },
    Op::Add { a: "223", b: "241", output: "242" },
    Op::Conv { input: "242", output: "243", w: 39904, b: 44000, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "243", output: "458", w: 44064, b: 44640, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "458", output: "246" },
    Op::Resize2x { input: "246", output: "251" },
    Op::Add { a: "214", b: "251", output: "252" },
    Op::Conv { input: "252", output: "253", w: 44704, b: 48800, oc: 64, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "253", output: "461", w: 48864, b: 49440, oc: 64, icg: 1, k: 3, stride: 1, group: 64 },
    Op::Relu { input: "461", output: "256" },
    Op::Conv { input: "256", output: "257", w: 49504, b: 49568, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "257", output: "258", w: 49569, b: 49578, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
    Op::Conv { input: "246", output: "259", w: 49579, b: 49643, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "259", output: "260", w: 49644, b: 49653, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
    Op::Conv { input: "236", output: "261", w: 49654, b: 49718, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "261", output: "262", w: 49719, b: 49728, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
    Op::Conv { input: "256", output: "263", w: 49729, b: 49985, oc: 4, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "263", output: "264", w: 49989, b: 50025, oc: 4, icg: 1, k: 3, stride: 1, group: 4 },
    Op::Conv { input: "246", output: "265", w: 50029, b: 50285, oc: 4, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "265", output: "266", w: 50289, b: 50325, oc: 4, icg: 1, k: 3, stride: 1, group: 4 },
    Op::Conv { input: "236", output: "267", w: 50329, b: 50585, oc: 4, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "267", output: "268", w: 50589, b: 50625, oc: 4, icg: 1, k: 3, stride: 1, group: 4 },
    Op::Conv { input: "256", output: "269", w: 50629, b: 50693, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "269", output: "270", w: 50694, b: 50703, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
    Op::Conv { input: "246", output: "271", w: 50704, b: 50768, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "271", output: "272", w: 50769, b: 50778, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
    Op::Conv { input: "236", output: "273", w: 50779, b: 50843, oc: 1, icg: 64, k: 1, stride: 1, group: 1 },
    Op::Conv { input: "273", output: "274", w: 50844, b: 50853, oc: 1, icg: 1, k: 3, stride: 1, group: 1 },
];

fn weights() -> &'static [f32] {
    use std::sync::OnceLock;
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        WEIGHTS_BIN
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    })
}

fn conv(input: &Tensor, w: &[f32], bias: &[f32], oc: usize, icg: usize, k: usize, stride: usize, group: usize) -> Tensor {
    let pad = if k == 3 { 1isize } else { 0 };
    let oh = (input.h + 2 * pad as usize - k) / stride + 1;
    let ow = (input.w + 2 * pad as usize - k) / stride + 1;
    let ocg = oc / group;
    let mut out = vec![0f32; oc * oh * ow];
    for o in 0..oc {
        let g = o / ocg;
        let out_base = o * oh * ow;
        for v in &mut out[out_base..out_base + oh * ow] {
            *v = bias[o];
        }
        for ic in 0..icg {
            let in_c = g * icg + ic;
            let in_base = in_c * input.h * input.w;
            for ky in 0..k {
                for kx in 0..k {
                    let wv = w[((o * icg + ic) * k + ky) * k + kx];
                    if wv == 0.0 {
                        continue;
                    }
                    for oy in 0..oh {
                        let iy = oy as isize * stride as isize + ky as isize - pad;
                        if iy < 0 || iy >= input.h as isize {
                            continue;
                        }
                        let in_row = in_base + iy as usize * input.w;
                        let out_row = out_base + oy * ow;
                        if stride == 1 && k == 1 {
                            // 1x1：整列連續乘加，利於向量化
                            let src = &input.data[in_row..in_row + ow];
                            for (dst, &sv) in out[out_row..out_row + ow].iter_mut().zip(src) {
                                *dst += wv * sv;
                            }
                        } else {
                            for ox in 0..ow {
                                let ix = ox as isize * stride as isize + kx as isize - pad;
                                if ix >= 0 && ix < input.w as isize {
                                    out[out_row + ox] += wv * input.data[in_row + ix as usize];
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Tensor { c: oc, h: oh, w: ow, data: out }
}

fn run_yunet(input: Tensor) -> std::collections::HashMap<&'static str, Tensor> {
    let w = weights();
    let mut tensors: std::collections::HashMap<&'static str, Tensor> =
        std::collections::HashMap::new();
    tensors.insert("input", input);
    for op in OPS {
        match *op {
            Op::Conv { input, output, w: wo, b: bo, oc, icg, k, stride, group } => {
                let inp = &tensors[input];
                let out = conv(inp, &w[wo..], &w[bo..bo + oc], oc, icg, k, stride, group);
                tensors.insert(output, out);
            }
            Op::Relu { input, output } => {
                let mut t = tensors[input].clone();
                for v in &mut t.data {
                    *v = v.max(0.0);
                }
                tensors.insert(output, t);
            }
            Op::MaxPool { input, output } => {
                let inp = &tensors[input];
                let (oh, ow) = (inp.h / 2, inp.w / 2);
                let mut data = vec![0f32; inp.c * oh * ow];
                for c in 0..inp.c {
                    for y in 0..oh {
                        for x in 0..ow {
                            let base = c * inp.h * inp.w + (2 * y) * inp.w + 2 * x;
                            data[c * oh * ow + y * ow + x] = inp.data[base]
                                .max(inp.data[base + 1])
                                .max(inp.data[base + inp.w])
                                .max(inp.data[base + inp.w + 1]);
                        }
                    }
                }
                tensors.insert(output, Tensor { c: inp.c, h: oh, w: ow, data });
            }
            Op::Resize2x { input, output } => {
                let inp = &tensors[input];
                let (oh, ow) = (inp.h * 2, inp.w * 2);
                let mut data = vec![0f32; inp.c * oh * ow];
                for c in 0..inp.c {
                    for y in 0..oh {
                        for x in 0..ow {
                            data[c * oh * ow + y * ow + x] =
                                inp.data[c * inp.h * inp.w + (y / 2) * inp.w + x / 2];
                        }
                    }
                }
                tensors.insert(output, Tensor { c: inp.c, h: oh, w: ow, data });
            }
            Op::Add { a, b, output } => {
                let (ta, tb) = (&tensors[a], &tensors[b]);
                let data = ta.data.iter().zip(&tb.data).map(|(x, y)| x + y).collect();
                tensors.insert(output, Tensor { c: ta.c, h: ta.h, w: ta.w, data });
            }
        }
    }
    tensors
}

/// RGB24 影格 → CHW tensor（letterbox 進 640×640，padding 填 0）。
fn frame_to_tensor(rgb: &[u8], fw: u32, fh: u32, lb: &Letterbox) -> Tensor {
    let (fw, fh) = (fw as usize, fh as usize);
    let mut data = vec![0f32; 3 * INPUT * INPUT];
    for y in 0..INPUT {
        let sy = ((y as f64 - lb.pad_y) / lb.scale).floor() as i64;
        if sy < 0 || sy >= fh as i64 {
            continue;
        }
        for x in 0..INPUT {
            let sx = ((x as f64 - lb.pad_x) / lb.scale).floor() as i64;
            if sx < 0 || sx >= fw as i64 {
                continue;
            }
            let src = (sy as usize * fw + sx as usize) * 3;
            for c in 0..3 {
                data[c * INPUT * INPUT + y * INPUT + x] = rgb[src + c] as f32;
            }
        }
    }
    Tensor { c: 3, h: INPUT, w: INPUT, data }
}

fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

fn detect(rgb: &[u8], fw: u32, fh: u32, lb: &Letterbox) -> Vec<FaceBox> {
    let tensors = run_yunet(frame_to_tensor(rgb, fw, fh, lb));
    // head 輸出（CHW）：cls 258/260/262、obj 270/272/274、bbox 264/266/268
    let names = [
        ["258", "260", "262"],
        ["270", "272", "274"],
        ["264", "266", "268"],
    ];
    let mut data: Vec<Vec<f32>> = Vec::new();
    let mut shapes: Vec<(usize, usize)> = Vec::new();
    for (group, group_names) in names.iter().enumerate() {
        for (i, name) in group_names.iter().enumerate() {
            let t = &tensors[name];
            if group == 0 {
                shapes.push((t.h, t.w));
            }
            // CHW → 每格一列（cls/obj 1 通道直接用；bbox 4 通道轉格優先）
            if t.c == 1 {
                data.push(t.data.iter().map(|&v| sigmoid(v)).collect());
            } else {
                let cells = t.h * t.w;
                let mut flat = vec![0f32; cells * t.c];
                for c in 0..t.c {
                    for cell in 0..cells {
                        flat[cell * t.c + c] = t.data[c * cells + cell];
                    }
                }
                data.push(flat);
            }
            let _ = i;
        }
    }
    decode_outputs(&data, &shapes)
        .into_iter()
        .map(|(b, _)| lb.to_frame(b))
        .collect()
}

fn iou(a: &FaceBox, b: &FaceBox) -> f64 {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.width).min(b.x + b.width);
    let y2 = (a.y + a.height).min(b.y + b.height);
    let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
    let union = a.width * a.height + b.width * b.height - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// YuNet 輸出解碼：12 個輸出依序 cls(8/16/32)、obj、bbox、kps（不用）。
/// score = sqrt(cls*obj)；bbox 中心=(格+偏移)*stride，尺寸=exp()*stride。
fn decode_outputs(outputs: &[Vec<f32>], shapes: &[(usize, usize)]) -> Vec<(FaceBox, f32)> {
    // outputs: [cls8,cls16,cls32,obj8,obj16,obj32,bbox8,bbox16,bbox32,...]
    let mut faces: Vec<(FaceBox, f32)> = Vec::new();
    for (i, &stride) in STRIDES.iter().enumerate() {
        let (rows, cols) = shapes[i];
        let cls = &outputs[i];
        let obj = &outputs[3 + i];
        let bbox = &outputs[6 + i];
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let score = (cls[idx] * obj[idx]).sqrt();
                if !(score >= SCORE_THRESHOLD) {
                    continue;
                }
                let cx = (c as f32 + bbox[idx * 4]) * stride as f32;
                let cy = (r as f32 + bbox[idx * 4 + 1]) * stride as f32;
                let w = (bbox[idx * 4 + 2].exp()) * stride as f32;
                let h = (bbox[idx * 4 + 3].exp()) * stride as f32;
                faces.push((
                    FaceBox {
                        x: (cx - w / 2.0) as f64,
                        y: (cy - h / 2.0) as f64,
                        width: w as f64,
                        height: h as f64,
                    },
                    score,
                ));
            }
        }
    }
    // NMS
    faces.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<(FaceBox, f32)> = Vec::new();
    for face in faces {
        if kept.iter().all(|k| iou(&k.0, &face.0) <= NMS_IOU as f64) {
            kept.push(face);
        }
    }
    kept
}

/// 關聯：逐幀在偵測中選離預測位置最近且在門檻內者；跟丟保持最後位置。
/// 回傳每幀 (box, 是否偵測到)。initial 為來源座標初始框（影格座標系）。
fn associate(
    detections: &[Vec<FaceBox>],
    initial: FaceBox,
) -> Vec<(FaceBox, bool)> {
    let mut out = Vec::with_capacity(detections.len());
    let mut last = initial;
    let mut velocity = (0.0f64, 0.0f64);
    let mut lost_streak = 0usize;
    for dets in detections {
        let (lx, ly) = last.center();
        let predicted = (lx + velocity.0, ly + velocity.1);
        // 門檻：框對角線的 1.5 倍（跟丟越久放寬，容忍重新出現位置偏移）
        let diag = (last.width.powi(2) + last.height.powi(2)).sqrt().max(40.0);
        let gate = diag * (1.5 + (lost_streak as f64 * 0.25).min(2.0));
        let best = dets
            .iter()
            .map(|d| {
                let (cx, cy) = d.center();
                let dist = ((cx - predicted.0).powi(2) + (cy - predicted.1).powi(2)).sqrt();
                (d, dist)
            })
            .filter(|(_, dist)| *dist <= gate)
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        match best {
            Some((d, _)) => {
                let (cx, cy) = d.center();
                if lost_streak == 0 {
                    velocity = (cx - lx, cy - ly);
                } else {
                    velocity = (0.0, 0.0);
                }
                last = *d;
                lost_streak = 0;
                out.push((*d, true));
            }
            None => {
                lost_streak += 1;
                velocity = (0.0, 0.0);
                out.push((last, false));
            }
        }
    }
    out
}

/// 中位數平滑（x/y/width/height，window 5；跟丟保持段不平滑進去）。
/// 不用置中移動平均：平均會把運動開始往前攤開（目標還沒動框就先動，
/// window 5 在 6fps 提前 2 個樣本≈333ms）。中位數對等速運動零相位、
/// 階梯/起步不提前，同時去除單點抖動尖峰。
fn smooth(samples: &mut [(FaceBox, bool)]) {
    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = v.len();
        if n % 2 == 1 {
            v[n / 2]
        } else {
            (v[n / 2 - 1] + v[n / 2]) / 2.0
        }
    }
    let src: Vec<FaceBox> = samples.iter().map(|s| s.0).collect();
    let n = src.len();
    for i in 0..n {
        if !samples[i].1 {
            continue;
        }
        let (mut xs, mut ys, mut ws, mut hs) = (vec![], vec![], vec![], vec![]);
        for j in i.saturating_sub(2)..=(i + 2).min(n - 1) {
            if samples[j].1 {
                xs.push(src[j].x);
                ys.push(src[j].y);
                ws.push(src[j].width);
                hs.push(src[j].height);
            }
        }
        if !xs.is_empty() {
            samples[i].0 = FaceBox {
                x: median(xs),
                y: median(ys),
                width: median(ws),
                height: median(hs),
            };
        }
    }
}

/// 偵測清單中離預測中心最近且在 gate 內的人臉（單臉最近預測關聯）。
fn nearest_face(dets: &[FaceBox], predicted: (f64, f64), gate: f64) -> Option<FaceBox> {
    dets.iter()
        .map(|d| {
            let (cx, cy) = d.center();
            (*d, (cx - predicted.0).hypot(cy - predicted.1))
        })
        .filter(|(_, dist)| *dist <= gate)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(d, _)| d)
}

/// 人臉裁切格邊長：臉最大邊的 3 倍（下限 96px），夾在影格內。
/// 裁切相對臉框比例固定，拼畫布 letterbox 後臉佔比遠大於整幀，
/// 小臉在模型輸入中被放大（整幀 640 寬時小臉可能只有十幾 px）。
fn face_tile_size(face: FaceBox, fw: u32, fh: u32) -> (u32, u32) {
    let side = (face.width.max(face.height) * 3.0).clamp(96.0, 4096.0);
    (
        (side.ceil() as u32).clamp(1, fw.max(1)),
        (side.ceil() as u32).clamp(1, fh.max(1)),
    )
}

/// 一張畫布拼幾格：依臉大小決定欄數，使 letterbox 後模型內的臉
/// 約 ≥56px（小臉少拼幾格換放大率、大臉多拼換速度），2–5 欄。
fn face_canvas_batch(face: FaceBox, tile_w: u32, tile_h: u32) -> usize {
    let face_size = face.width.max(face.height).max(1.0);
    let tile = tile_w.max(tile_h).max(1) as f64;
    let cols = (face_size * INPUT as f64 / (tile * 56.0)).floor() as i64;
    let cols = cols.clamp(2, 5) as usize;
    (cols * cols).min(24)
}

/// 以預測中心為中心的人臉裁切區，夾回影格內。
fn face_tile_region(center: (f64, f64), tile_w: u32, tile_h: u32, fw: u32, fh: u32) -> (u32, u32, u32, u32) {
    let x = (center.0 - tile_w as f64 / 2.0)
        .clamp(0.0, fw.saturating_sub(tile_w) as f64) as u32;
    let y = (center.1 - tile_h as f64 / 2.0)
        .clamp(0.0, fh.saturating_sub(tile_h) as f64) as u32;
    (x, y, tile_w.min(fw), tile_h.min(fh))
}

/// 把多格人臉裁切拼畫布批次 YuNet 偵測（格間黑留白防相鄰臉黏連），
/// 畫布平行分批跑；回傳每格映射回影格座標的偵測清單。
/// specs: (chunk 內幀索引, 裁切區)。
fn detect_face_canvas(
    chunk: &[Vec<u8>],
    specs: &[(usize, (u32, u32, u32, u32))],
    fw: u32,
    batch: usize,
    threads: usize,
) -> Vec<Vec<FaceBox>> {
    const GAP: u32 = 16;
    if specs.is_empty() {
        return Vec::new();
    }
    let groups: Vec<&[(usize, (u32, u32, u32, u32))]> =
        specs.chunks(batch.max(1)).collect();
    let run_group = |group: &[(usize, (u32, u32, u32, u32))]| -> Vec<Vec<FaceBox>> {
        let tile_w = group.iter().map(|g| g.1.2).max().unwrap_or(1);
        let tile_h = group.iter().map(|g| g.1.3).max().unwrap_or(1);
        let cols = (group.len() as f64).sqrt().ceil() as usize;
        let rows = group.len().div_ceil(cols);
        let cw = cols as u32 * tile_w + (cols as u32 - 1) * GAP;
        let ch = rows as u32 * tile_h + (rows as u32 - 1) * GAP;
        let mut canvas = vec![0u8; (cw * ch * 3) as usize];
        let mut tiles: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(group.len());
        for (k, &(fi, region)) in group.iter().enumerate() {
            let tx = (k % cols) as u32 * (tile_w + GAP);
            let ty = (k / cols) as u32 * (tile_h + GAP);
            tiles.push((tx, ty, region.2, region.3));
            let frame = &chunk[fi];
            for row in 0..region.3 {
                let src = (((region.1 + row) * fw + region.0) * 3) as usize;
                let dst = (((ty + row) * cw + tx) * 3) as usize;
                let len = (region.2 * 3) as usize;
                if let (Some(s), Some(d)) =
                    (frame.get(src..src + len), canvas.get_mut(dst..dst + len))
                {
                    d.copy_from_slice(s);
                }
            }
        }
        let lb = Letterbox::new(cw, ch);
        let dets = detect(&canvas, cw, ch, &lb);
        let mut out: Vec<Vec<FaceBox>> = vec![Vec::new(); group.len()];
        for d in dets {
            let (cx, cy) = d.center();
            if let Some(k) = tiles.iter().position(|&(tx, ty, tw, th)| {
                cx >= tx as f64 && cx < (tx + tw) as f64
                    && cy >= ty as f64 && cy < (ty + th) as f64
            }) {
                let region = group[k].1;
                let (tx, ty, _, _) = tiles[k];
                out[k].push(FaceBox {
                    x: d.x - tx as f64 + region.0 as f64,
                    y: d.y - ty as f64 + region.1 as f64,
                    width: d.width,
                    height: d.height,
                });
            }
        }
        out
    };
    if groups.len() <= 1 || threads <= 1 {
        return groups.into_iter().flat_map(run_group).collect();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = groups
            .iter()
            .map(|g| scope.spawn(move || run_group(g)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

/// 分析影片區間的人臉軌道（v0.20.0 批次畫布，比照文字跟隨）：
/// 24fps 取樣（源 fps 較低不超過源 fps）；每秒 1fps 整幀 YuNet
/// 錨點取 offset，中間幀按 offset 路徑裁臉部附近（臉最大邊 3 倍）
/// 拼畫布一次偵測拆回，依臉大小決定每批格數使模型內臉放大；
/// 單臉最近預測關聯；某秒畫布命中率過低（快速移動移出裁切/
/// 畫布失效）降級該秒逐幀整幀偵測取較佳者。
/// initial 為來源解析度座標的初始框；回傳 samples 同為來源座標。
#[allow(clippy::too_many_arguments)]
pub fn track_face(
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    source_fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    CANCEL.store(false, Ordering::SeqCst);
    let fps = effective_track_fps(source_fps);
    let per_sec = (fps.round() as usize).max(1);
    let (mut child, mut stdout, fw, fh, total, sx, sy) = spawn_frame_stream(
        ffmpeg, input, start, end, fps, ANALYSIS_WIDTH, video_w, video_h,
    )?;
    let frame_bytes = (fw * fh * 3) as usize;
    let init = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let lb = Letterbox::new(fw, fh);

    let run = |stdout: &mut std::process::ChildStdout| -> Result<FaceTrackResult, String> {
        let mut first = vec![0u8; frame_bytes];
        stdout
            .read_exact(&mut first)
            .map_err(|_| "抽不到影格，無法自動跟隨".to_string())?;
        // 首幀整幀錨點：初始框最近的人臉（使用者框可能比臉大）
        let diag0 = (init.width.powi(2) + init.height.powi(2)).sqrt().max(40.0);
        let mut anchor_hit = false;
        let mut anchor = match nearest_face(&detect(&first, fw, fh, &lb), init.center(), diag0 * 1.5) {
            Some(b) => {
                anchor_hit = true;
                b
            }
            None => init,
        };
        let mut offset = (0.0f64, 0.0f64); // 每秒位移
        let mut last = anchor;
        let mut tracked: Vec<(FaceBox, bool)> = Vec::new();
        let mut chunk: Vec<Vec<u8>> = vec![first];
        let mut prev_hash: Option<u64> = None;
        let mut prev_result: Option<(FaceBox, bool)> = None;

        macro_rules! process_chunk {
            ($next:expr) => {{
                if CANCEL.load(Ordering::SeqCst) {
                    return Err("已取消自動跟隨".into());
                }
                let next_frame: Option<&Vec<u8>> = $next;
                // 1fps 整幀錨點：下一秒首幀整幀偵測取 offset
                let mut anchor_next: Option<FaceBox> = None;
                if let Some(nf) = next_frame {
                    let (ax, ay) = anchor.center();
                    let diag = (anchor.width.powi(2) + anchor.height.powi(2)).sqrt().max(40.0);
                    let gate = diag * 1.5 + offset.0.hypot(offset.1) * 0.5;
                    anchor_next = nearest_face(
                        &detect(nf, fw, fh, &lb),
                        (ax + offset.0, ay + offset.1),
                        gate,
                    );
                }
                if let Some(b) = anchor_next {
                    let (ax, ay) = anchor.center();
                    let (bx, by) = b.center();
                    offset = (bx - ax, by - ay);
                }
                let (ax, ay) = anchor.center();
                let diag = (anchor.width.powi(2) + anchor.height.powi(2)).sqrt().max(40.0);
                let (tile_w, tile_h) = face_tile_size(anchor, fw, fh);
                let batch = face_canvas_batch(anchor, tile_w, tile_h);
                // 相同幀去重；chunk 首幀即錨點（已偵測）不進畫布
                let mut dup = vec![false; chunk.len()];
                let mut specs: Vec<(usize, (u32, u32, u32, u32))> = Vec::new();
                for i in 0..chunk.len() {
                    let h = frame_hash(&chunk[i]);
                    if prev_hash == Some(h) && prev_result.is_some() {
                        dup[i] = true;
                    } else if !(i == 0 && anchor_hit) {
                        let pred = (
                            ax + offset.0 * i as f64 / fps,
                            ay + offset.1 * i as f64 / fps,
                        );
                        specs.push((i, face_tile_region(pred, tile_w, tile_h, fw, fh)));
                    }
                    prev_hash = Some(h);
                }
                let canvas_dets = detect_face_canvas(&chunk, &specs, fw, batch, threads);
                let mut dets_of: std::collections::HashMap<usize, &Vec<FaceBox>> =
                    std::collections::HashMap::new();
                for (k, (fi, _)) in specs.iter().enumerate() {
                    if let Some(d) = canvas_dets.get(k) {
                        dets_of.insert(*fi, d);
                    }
                }
                let mut results: Vec<(FaceBox, bool)> = Vec::with_capacity(chunk.len());
                let mut chunk_last = last;
                for i in 0..chunk.len() {
                    let pred = (
                        ax + offset.0 * i as f64 / fps,
                        ay + offset.1 * i as f64 / fps,
                    );
                    let result = if dup[i] {
                        prev_result.unwrap_or((chunk_last, false))
                    } else if i == 0 && anchor_hit {
                        (anchor, true)
                    } else {
                        match dets_of
                            .get(&i)
                            .and_then(|d| nearest_face(d, pred, diag * 1.5))
                        {
                            Some(b) => (b, true),
                            None => (chunk_last, false),
                        }
                    };
                    if result.1 {
                        chunk_last = result.0;
                    }
                    prev_result = Some(result);
                    results.push(result);
                }
                // 降級：畫布命中率過低時該秒逐幀整幀偵測（平行），
                // 取命中較多者（臉移出裁切/畫布失效時保準確度）。
                let hits = results.iter().filter(|r| r.1).count();
                if chunk.len() >= 4 && hits * 2 < chunk.len() {
                    let chunk_ref = &chunk;
                    let per = chunk.len().div_ceil(threads);
                    let full_dets: Vec<Vec<FaceBox>> = std::thread::scope(|scope| {
                        let handles: Vec<_> = chunk_ref
                            .chunks(per)
                            .map(|frames| {
                                scope.spawn(move || {
                                    frames
                                        .iter()
                                        .map(|rgb| detect(rgb, fw, fh, &lb))
                                        .collect::<Vec<_>>()
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .flat_map(|h| h.join().unwrap_or_default())
                            .collect()
                    });
                    if full_dets.len() == chunk.len() {
                        let fallback = associate(&full_dets, anchor);
                        let fb_hits = fallback.iter().filter(|r| r.1).count();
                        if fb_hits > hits {
                            results = fallback;
                            if let Some(r) = results.iter().rev().find(|r| r.1) {
                                chunk_last = r.0;
                            }
                            prev_result = results.last().copied();
                        }
                    }
                }
                last = chunk_last;
                tracked.extend(results);
                match anchor_next {
                    Some(b) => {
                        anchor = b;
                        anchor_hit = true;
                    }
                    None => {
                        anchor = last;
                        anchor_hit = false;
                        offset = (offset.0 * 0.5, offset.1 * 0.5);
                    }
                }
                on_progress(tracked.len().min(total), total);
            }};
        }

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err("已取消自動跟隨".into());
            }
            let mut frame = vec![0u8; frame_bytes];
            if stdout.read_exact(&mut frame).is_err() {
                break;
            }
            if chunk.len() >= per_sec {
                process_chunk!(Some(&frame));
                chunk = vec![frame];
            } else {
                chunk.push(frame);
            }
        }
        if !chunk.is_empty() {
            process_chunk!(None);
        }
        let _ = (anchor, anchor_hit, offset, prev_result);
        Ok(build_result(tracked, start, end, fps, sx, sy, None))
    };
    let result = run(&mut stdout);
    let _ = child.kill();
    let _ = child.wait();
    let result = result?;
    on_progress(result.total_frames, result.total_frames);
    Ok(result)
}


// ---------------------------------------------------------------------------
// 物件跟隨（模板比對 NCC）與文字跟隨（逐幀 OCR 關聯），v0.14.0。
// 共用抽幀串流、平滑、跟丟停最後位置與結果組裝；取消共用 CANCEL。
// ---------------------------------------------------------------------------

/// 結果組裝：tracked 為分析影格座標，sx/sy 換回來源座標。
fn build_result(
    tracked: Vec<(FaceBox, bool)>,
    start: f64,
    end: f64,
    fps: f64,
    sx: f64,
    sy: f64,
    target_text: Option<String>,
) -> FaceTrackResult {
    build_result_inner(tracked, start, end, fps, sx, sy, target_text)
}

#[allow(clippy::too_many_arguments)]
fn build_result_inner(
    mut tracked: Vec<(FaceBox, bool)>,
    start: f64,
    end: f64,
    fps: f64,
    sx: f64,
    sy: f64,
    target_text: Option<String>,
) -> FaceTrackResult {
    let total_frames = tracked.len();
    let detected_frames = tracked.iter().filter(|(_, hit)| *hit).count();
    smooth(&mut tracked);
    let mut samples = Vec::with_capacity(total_frames);
    let mut lost: Vec<LostRange> = Vec::new();
    let mut lost_start: Option<f64> = None;
    for (i, (b, hit)) in tracked.iter().enumerate() {
        let t = start + i as f64 / fps;
        samples.push(TrackSample {
            t,
            x: b.x / sx,
            y: b.y / sy,
            width: b.width / sx,
            height: b.height / sy,
        });
        if !hit && lost_start.is_none() {
            lost_start = Some(t);
        }
        if *hit {
            if let Some(ls) = lost_start.take() {
                lost.push(LostRange { start: ls, end: t });
            }
        }
    }
    if let Some(ls) = lost_start {
        lost.push(LostRange { start: ls, end });
    }
    FaceTrackResult {
        samples,
        lost,
        coverage: if total_frames > 0 {
            detected_frames as f64 / total_frames as f64
        } else {
            0.0
        },
        total_frames,
        detected_frames,
        target_text,
        tracks: Vec::new(),
        ocr_calls: 0,
    }
}

/// 啟動 ffmpeg 抽幀串流（rgb24 pipe），回傳 (child, stdout, fw, fh, total, sx, sy)。
/// fps filter 用 round=up：預設 near 會取到未來幀（實測內容提前約半個
/// 取樣間隔），樣本時間賦值 start+i/fps 就會讓框比目標早動。
#[allow(clippy::too_many_arguments)]
fn spawn_frame_stream(
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    fps: f64,
    analysis_width: u32,
    video_w: u32,
    video_h: u32,
) -> Result<(std::process::Child, std::process::ChildStdout, u32, u32, usize, f64, f64), String> {
    if !(end > start) || end - start > MAX_INTERVAL_SECS {
        return Err("跟隨區間不合法（太長或起訖錯誤）".into());
    }
    if video_w == 0 || video_h == 0 {
        return Err("影片尺寸未知".into());
    }
    // analysis_width >= 原寬時用原尺寸（不縮放、高度也不取偶數，避免 OCR 小字糊掉）
    let (fw, fh) = if analysis_width >= video_w {
        (video_w, video_h)
    } else {
        let fw = analysis_width;
        let fh = (((video_h as f64 * fw as f64 / video_w as f64) / 2.0).round() * 2.0)
            .clamp(2.0, 4096.0) as u32;
        (fw, fh)
    };
    let total = (((end - start) * fps).ceil() as usize).max(1);
    let args: Vec<String> = [
        "-v", "error",
        "-ss", &format!("{start:.3}"),
        "-to", &format!("{end:.3}"),
        "-i", &input.to_string_lossy(),
        "-vf", &if fw == video_w && fh == video_h { format!("fps={fps}:round=up") } else { format!("fps={fps}:round=up,scale={fw}:{fh}") },
        "-f", "rawvideo",
        "-pix_fmt", "rgb24",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut child = util::hidden_command(ffmpeg)
        .args(util::with_ffmpeg_input_whitelists(&args))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("無法執行 ffmpeg：{e}"))?;
    let stdout = child.stdout.take().ok_or("ffmpeg stdout 不可用")?;
    Ok((child, stdout, fw, fh, total, fw as f64 / video_w as f64, fh as f64 / video_h as f64))
}

/// ffmpeg pipe 串流抽幀（rgb24），逐幀 callback；回傳 (fw, fh, 幀數, sx, sy)。
#[allow(clippy::too_many_arguments)]
fn stream_frames(
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    fps: f64,
    analysis_width: u32,
    video_w: u32,
    video_h: u32,
    on_progress: &(dyn Fn(usize, usize) + Sync),
    mut on_frame: impl FnMut(&[u8], u32, u32, usize) -> Result<(), String>,
) -> Result<(u32, u32, usize, f64, f64), String> {
    CANCEL.store(false, Ordering::SeqCst);
    let (mut child, mut stdout, fw, fh, total, sx, sy) =
        spawn_frame_stream(ffmpeg, input, start, end, fps, analysis_width, video_w, video_h)?;
    let frame_bytes = (fw * fh * 3) as usize;
    let mut idx = 0usize;
    let mut result: Result<(), String> = Ok(());
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            result = Err("已取消跟隨".into());
            break;
        }
        let mut buf = vec![0u8; frame_bytes];
        match stdout.read_exact(&mut buf) {
            Ok(()) => {}
            Err(_) => break,
        }
        if let Err(e) = on_frame(&buf, fw, fh, idx) {
            result = Err(e);
            break;
        }
        idx += 1;
        on_progress(idx.min(total), total);
    }
    let _ = child.kill();
    let _ = child.wait();
    result?;
    if idx == 0 {
        return Err("抽不到影格，無法跟隨".into());
    }
    on_progress(idx, idx);
    Ok((fw, fh, idx, sx, sy))
}

fn to_gray(rgb: &[u8], fw: u32, fh: u32) -> Vec<f32> {
    let mut g = Vec::with_capacity((fw * fh) as usize);
    for px in rgb.chunks_exact(3) {
        g.push(0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32);
    }
    g
}

/// 整數倍降採樣灰階（區塊平均）。
fn downsample(gray: &[f32], w: usize, h: usize, factor: usize) -> (Vec<f32>, usize, usize) {
    if factor <= 1 {
        return (gray.to_vec(), w, h);
    }
    let ow = w / factor;
    let oh = h / factor;
    let mut out = vec![0f32; ow * oh];
    for y in 0..oh {
        for x in 0..ow {
            let mut sum = 0f32;
            for dy in 0..factor {
                for dx in 0..factor {
                    sum += gray[(y * factor + dy) * w + x * factor + dx];
                }
            }
            out[y * ow + x] = sum / (factor * factor) as f32;
        }
    }
    (out, ow, oh)
}

/// 積分圖（sum 與 sum of squares），供 NCC 局部平均/變異 O(1) 查詢。
struct Integral {
    w: usize,
    sum: Vec<f64>,
    sq: Vec<f64>,
}

impl Integral {
    fn new(gray: &[f32], w: usize, h: usize) -> Self {
        let iw = w + 1;
        let mut sum = vec![0f64; iw * (h + 1)];
        let mut sq = vec![0f64; iw * (h + 1)];
        for y in 0..h {
            let mut row_sum = 0f64;
            let mut row_sq = 0f64;
            for x in 0..w {
                let v = gray[y * w + x] as f64;
                row_sum += v;
                row_sq += v * v;
                sum[(y + 1) * iw + x + 1] = sum[y * iw + x + 1] + row_sum;
                sq[(y + 1) * iw + x + 1] = sq[y * iw + x + 1] + row_sq;
            }
        }
        Self { w: iw, sum, sq }
    }
    fn rect(table: &[f64], iw: usize, x: usize, y: usize, w: usize, h: usize) -> f64 {
        table[(y + h) * iw + x + w] - table[y * iw + x + w]
            - table[(y + h) * iw + x] + table[y * iw + x]
    }
    fn sum_at(&self, x: usize, y: usize, w: usize, h: usize) -> f64 {
        Self::rect(&self.sum, self.w, x, y, w, h)
    }
    fn sq_at(&self, x: usize, y: usize, w: usize, h: usize) -> f64 {
        Self::rect(&self.sq, self.w, x, y, w, h)
    }
}

/// NCC 模板（已去平均 + 範數）。
struct Template {
    w: usize,
    h: usize,
    centered: Vec<f32>,
    norm: f64,
}

impl Template {
    fn new(pixels: Vec<f32>, w: usize, h: usize) -> Option<Self> {
        if w < 4 || h < 4 || pixels.len() != w * h {
            return None;
        }
        let mean = pixels.iter().sum::<f32>() as f64 / pixels.len() as f64;
        let centered: Vec<f32> = pixels.iter().map(|v| (*v as f64 - mean) as f32).collect();
        let norm = centered.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt();
        if norm < 1e-6 {
            return None; // 純色模板無特徵，NCC 無意義
        }
        Some(Self { w, h, centered, norm })
    }

    /// 在灰階影格 (x,y) 處的 NCC 分數 -1..1。
    fn ncc_at(&self, gray: &[f32], gw: usize, integral: &Integral, x: usize, y: usize) -> f64 {
        let n = (self.w * self.h) as f64;
        let local_sum = integral.sum_at(x, y, self.w, self.h);
        let local_sq = integral.sq_at(x, y, self.w, self.h);
        let local_var = (local_sq - local_sum * local_sum / n).max(0.0);
        if local_var < 1e-6 {
            return -1.0;
        }
        // sum(centered * patch) = sum(centered * (patch - local_mean))（centered 總和為 0）
        let mut cross = 0f64;
        for ty in 0..self.h {
            let row = (y + ty) * gw + x;
            let trow = ty * self.w;
            for tx in 0..self.w {
                cross += self.centered[trow + tx] as f64 * gray[row + tx] as f64;
            }
        }
        cross / (self.norm * local_var.sqrt())
    }

    /// 搜尋窗內最佳位置：粗搜 step 再細修 ±step。回傳 (x, y, score)。
    /// integral 由呼叫端共用（多尺度模板同幀不重建積分圖）。
    fn search_integral(
        &self,
        gray: &[f32],
        gw: usize,
        gh: usize,
        integral: &Integral,
        center: (i64, i64),
        radius: i64,
        step: i64,
    ) -> Option<(usize, usize, f64)> {
        if gw < self.w || gh < self.h {
            return None;
        }
        let max_x = (gw - self.w) as i64;
        let max_y = (gh - self.h) as i64;
        let integral = integral;
        let scan = |x0: i64, x1: i64, y0: i64, y1: i64, step: i64,
                    best: &mut Option<(usize, usize, f64)>| {
            let mut y = y0.max(0);
            while y <= y1.min(max_y) {
                let mut x = x0.max(0);
                while x <= x1.min(max_x) {
                    let s = self.ncc_at(gray, gw, &integral, x as usize, y as usize);
                    if best.map(|b| s > b.2).unwrap_or(true) {
                        *best = Some((x as usize, y as usize, s));
                    }
                    x += step;
                }
                y += step;
            }
        };
        let step = step.max(1);
        let mut best = None;
        scan(center.0 - radius, center.0 + radius, center.1 - radius, center.1 + radius, step, &mut best);
        if let Some((bx, by, _)) = best {
            scan(bx as i64 - step, bx as i64 + step, by as i64 - step, by as i64 + step, 1, &mut best);
        }
        best
    }

    #[cfg(test)]
    fn search(
        &self,
        gray: &[f32],
        gw: usize,
        gh: usize,
        center: (i64, i64),
        radius: i64,
    ) -> Option<(usize, usize, f64)> {
        let integral = Integral::new(gray, gw, gh);
        self.search_integral(gray, gw, gh, &integral, center, radius, 2)
    }
}

/// 灰階 patch 雙線性縮放（多尺度模板由初始 patch 重採樣，避免
/// 逐幀以當前幀重建模板造成漂移）。
fn resample_gray(pixels: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    let mut out = vec![0f32; nw * nh];
    for y in 0..nh {
        let sy = (y as f64 + 0.5) * h as f64 / nh as f64 - 0.5;
        let y0 = sy.floor().clamp(0.0, (h - 1) as f64) as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy = (sy - y0 as f64).clamp(0.0, 1.0) as f32;
        for x in 0..nw {
            let sx = (x as f64 + 0.5) * w as f64 / nw as f64 - 0.5;
            let x0 = sx.floor().clamp(0.0, (w - 1) as f64) as usize;
            let x1 = (x0 + 1).min(w - 1);
            let fx = (sx - x0 as f64).clamp(0.0, 1.0) as f32;
            let top = pixels[y0 * w + x0] * (1.0 - fx) + pixels[y0 * w + x1] * fx;
            let bot = pixels[y1 * w + x0] * (1.0 - fx) + pixels[y1 * w + x1] * fx;
            out[y * nw + x] = top * (1.0 - fy) + bot * fy;
        }
    }
    out
}

/// 物件搜尋半徑（降採樣座標）：正常跟隨小窗（24fps 位移小＋速度
/// 預測）；跟丟逐幀倍增擴大重找（遮擋恢復），上限涵蓋全幀。
fn object_search_radius(diag: f64, lost_streak: usize, sw: usize, sh: usize) -> i64 {
    let base = (diag * 0.6).clamp(14.0, 44.0) as i64;
    let full = sw.max(sh) as i64;
    if lost_streak == 0 {
        return base.min(full);
    }
    let grown = base.saturating_mul(1i64 << lost_streak.min(6));
    grown.min(full)
}

const OBJECT_WIDTH: u32 = 960;
const OBJECT_SCORE_THRESHOLD: f64 = 0.55;
/// 擴大搜尋重找（遮擋恢復）門檻較高，防全幀誤認相似紋理。
const OBJECT_RECOVERY_THRESHOLD: f64 = 0.62;
/// 多尺度模板相對檔位（v0.20.0）：每幀比對 0.9/1.0/1.1 三檔，
/// 框大小隨最佳尺度更新，累積尺度夾在 0.45–2.2。
const OBJECT_SCALES: [f64; 3] = [0.9, 1.0, 1.1];

/// 物件跟隨：初始框內影像為模板，NCC 逐幀追蹤。24fps（源 fps
/// 較低不超過源 fps）；多尺度模板跟縮放；跟丟擴大搜尋範圍
/// 逐步倍增至全幀重找（遮擋恢復），不追旋轉。
#[allow(clippy::too_many_arguments)]
pub fn track_object(
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    source_fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    let fps = effective_track_fps(source_fps);
    // 初始 patch（降採樣座標）與多尺度模板快取（key=尺度千分位）
    let mut base_patch: Option<(Vec<f32>, usize, usize)> = None;
    let mut templates: std::collections::HashMap<i64, Template> =
        std::collections::HashMap::new();
    let mut factor = 1usize;
    let mut scale = 1.0f64; // 相對初始框的累積尺度
    // 降採樣座標系的目前中心與速度（px/幀）
    let mut center: Option<(f64, f64)> = None;
    let mut velocity = (0.0f64, 0.0f64);
    let mut lost_streak = 0usize;
    let mut tracked: Vec<(FaceBox, bool)> = Vec::new();

    let (_, _, _, sx, sy) = stream_frames(
        ffmpeg, input, start, end, fps, OBJECT_WIDTH, video_w, video_h, on_progress,
        |rgb, fw, fh, idx| {
            let sx = fw as f64 / video_w as f64;
            let sy = fh as f64 / video_h as f64;
            let init = FaceBox {
                x: initial.x * sx,
                y: initial.y * sy,
                width: initial.width * sx,
                height: initial.height * sy,
            };
            let gray = to_gray(rgb, fw, fh);
            if idx == 0 {
                // 降採樣倍率：模板最大邊 ≤48（24fps×三尺度成本控制），
                // 最小邊盡量 ≥8
                let mut f = 1usize;
                while (init.width / (f * 2) as f64) >= 8.0
                    && (init.height / (f * 2) as f64) >= 8.0
                    && (init.width.max(init.height) / f as f64) > 48.0
                {
                    f *= 2;
                }
                factor = f;
                let (small, sw, _sh) = downsample(&gray, fw as usize, fh as usize, factor);
                let tx = ((init.x / factor as f64).round() as i64).clamp(0, sw as i64 - 4);
                let ty = ((init.y / factor as f64).round() as i64).clamp(0, (fh as usize / factor) as i64 - 4);
                let tw = ((init.width / factor as f64).round() as usize).clamp(4, sw - tx as usize);
                let th = ((init.height / factor as f64).round() as usize)
                    .clamp(4, (fh as usize / factor) - ty as usize);
                let mut pixels = Vec::with_capacity(tw * th);
                for y in 0..th {
                    for x in 0..tw {
                        pixels.push(small[(ty as usize + y) * sw + tx as usize + x]);
                    }
                }
                // 純色檢查（Template::new 拒絕無特徵 patch）
                Template::new(pixels.clone(), tw, th).ok_or(
                    "框內幾乎是純色，沒有可追蹤的特徵，請框住有紋理/邊緣的物件",
                )?;
                center = Some((tx as f64 + tw as f64 / 2.0, ty as f64 + th as f64 / 2.0));
                base_patch = Some((pixels, tw, th));
                tracked.push((init, true));
                return Ok(());
            }
            let (patch, pw, ph) = base_patch.as_ref().unwrap();
            let (small, sw, sh) = downsample(&gray, fw as usize, fh as usize, factor);
            let integral = Integral::new(&small, sw, sh);
            let (cx, cy) = center.unwrap();
            let predicted = (cx + velocity.0, cy + velocity.1);
            let diag = ((*pw * *pw + *ph * *ph) as f64).sqrt() * scale;
            let radius = object_search_radius(diag, lost_streak, sw, sh);
            // 大範圍重找粗搜步距放大，成本不隨面積爆炸；細修 ±step
            let step = if radius > 160 {
                6
            } else if radius > 80 {
                4
            } else {
                2
            };
            let threshold = if lost_streak >= 2 {
                OBJECT_RECOVERY_THRESHOLD
            } else {
                OBJECT_SCORE_THRESHOLD
            };
            // 三尺度比對（同尺度小幅加分防尺度抖動跳檔）
            let mut best: Option<(f64, f64, f64, f64)> = None; // (score, scale, cx, cy)
            let mut tried: Vec<i64> = Vec::new();
            for rel in OBJECT_SCALES {
                let cand = (scale * rel).clamp(0.45, 2.2);
                let key = (cand * 1000.0).round() as i64;
                if tried.contains(&key) {
                    continue;
                }
                tried.push(key);
                let tpl = templates.entry(key).or_insert_with(|| {
                    let nw = ((*pw as f64 * cand).round() as usize).max(4);
                    let nh = ((*ph as f64 * cand).round() as usize).max(4);
                    let pixels = if nw == *pw && nh == *ph {
                        patch.clone()
                    } else {
                        resample_gray(patch, *pw, *ph, nw, nh)
                    };
                    // base 已驗證有特徵，縮放後 norm 不會消失；保險用原尺寸
                    Template::new(pixels, nw, nh)
                        .unwrap_or_else(|| Template::new(patch.clone(), *pw, *ph).unwrap())
                });
                let tl = (
                    (predicted.0 - tpl.w as f64 / 2.0).round() as i64,
                    (predicted.1 - tpl.h as f64 / 2.0).round() as i64,
                );
                if let Some((bx, by, score)) =
                    tpl.search_integral(&small, sw, sh, &integral, tl, radius, step)
                {
                    let adj = score + if rel == 1.0 { 0.005 } else { 0.0 };
                    let ncx = bx as f64 + tpl.w as f64 / 2.0;
                    let ncy = by as f64 + tpl.h as f64 / 2.0;
                    if best.map(|b| adj > b.0).unwrap_or(true) {
                        best = Some((adj, cand, ncx, ncy));
                    }
                }
            }
            match best {
                Some((adj, cand, ncx, ncy)) if adj >= threshold => {
                    if lost_streak == 0 {
                        velocity = (ncx - cx, ncy - cy);
                    } else {
                        velocity = (0.0, 0.0);
                    }
                    center = Some((ncx, ncy));
                    scale = cand;
                    lost_streak = 0;
                    let w = init.width * scale;
                    let h = init.height * scale;
                    tracked.push((
                        FaceBox {
                            x: ncx * factor as f64 - w / 2.0,
                            y: ncy * factor as f64 - h / 2.0,
                            width: w,
                            height: h,
                        },
                        true,
                    ));
                }
                _ => {
                    lost_streak += 1;
                    velocity = (0.0, 0.0);
                    let last = tracked.last().map(|t| t.0).unwrap_or(init);
                    tracked.push((last, false));
                }
            }
            Ok(())
        },
    )?;
    Ok(build_result(tracked, start, end, fps, sx, sy, None))
}

/// 文字正規化：去空白/標點、小寫，供相似度比較。
fn normalize_text(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 比對樣式正規化：保留萬用字元 *（任意多字）與 ?（任意一字），
/// 其餘同 normalize_text（去空白/標點、小寫）。
fn normalize_pattern(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '*' || *c == '?')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 萬用比對：* 任意長度（含空）、? 恰一字，其餘逐字相同。
fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    // DP：dp[j] = pattern 前段是否匹配 text[..j]
    let mut dp = vec![false; text.len() + 1];
    dp[0] = true;
    for &pc in pattern {
        let mut next = vec![false; text.len() + 1];
        if pc == '*' {
            let mut acc = false;
            for j in 0..=text.len() {
                acc = acc || dp[j];
                next[j] = acc;
            }
        } else {
            for j in 1..=text.len() {
                next[j] = dp[j - 1] && (pc == '?' || pc == text[j - 1]);
            }
        }
        dp = next;
    }
    dp[text.len()]
}

/// 候選文字對比對樣式的相似度：含萬用字元時完全匹配給 1.0，
/// 未匹配退回與樣式字面部分的相似度（容忍 OCR 誤字）；
/// 無萬用字元即一般文字相似度。
fn pattern_similarity(candidate_norm: &str, pattern_norm: &str) -> f64 {
    if pattern_norm.contains('*') || pattern_norm.contains('?') {
        let p: Vec<char> = pattern_norm.chars().collect();
        let c: Vec<char> = candidate_norm.chars().collect();
        if wildcard_match(&p, &c) {
            return 1.0;
        }
        let literal: String = pattern_norm.chars().filter(|c| *c != '*' && *c != '?').collect();
        if literal.is_empty() {
            return 0.0;
        }
        return text_similarity(candidate_norm, &literal) * 0.9;
    }
    text_similarity(candidate_norm, pattern_norm)
}

/// Levenshtein 相似度 0..1（1=相同）。
fn text_similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    // 包含關係（OCR 把目標字與鄰字黏成一行/拆行）給高分，仍低於完全相同
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if short.len() >= 2 && long.windows(short.len()).any(|w| w == short.as_slice()) {
        return 0.7 + 0.3 * (short.len() as f64 / long.len() as f64);
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let dist = prev[b.len()] as f64;
    1.0 - dist / a.len().max(b.len()) as f64
}

/// 文字跟隨候選挑選：文字相似權重為主（最高分者勝），位置連續性僅作
/// 同分附近的 tie-break（最多影響 0.02 相似度），不讓位置壓過文字。
fn pick_text_candidate<'a>(
    candidates: &'a [(String, FaceBox)],
    target_norm: &str,
    predicted: (f64, f64),
    diag: f64,
) -> Option<(&'a FaceBox, f64)> {
    candidates
        .iter()
        .map(|(text, b)| {
            let sim = pattern_similarity(&normalize_text(text), target_norm);
            let (cx, cy) = b.center();
            let dist = ((cx - predicted.0).powi(2) + (cy - predicted.1).powi(2)).sqrt();
            let score = sim - (dist / diag.max(1.0)).min(2.0) * 0.01;
            (b, sim, score)
        })
        .filter(|(_, sim, _)| *sim >= TEXT_SIM_THRESHOLD)
        .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(b, sim, _)| (b, sim))
}

/// 文字跟隨取樣率固定 24fps（v0.20.0，Ken 定案拿掉 OCR fps
/// 設定/UI；源 fps 較低時不超過源 fps，見 effective_track_fps）。
const TEXT_SIM_THRESHOLD: f64 = 0.55;
/// 搜尋區裁切 OCR 的接受門檻：相似度夠高就用裁切結果，低於此（或找到的
/// 框貼著裁切邊緣、可能被截斷）整幀 OCR 再找一次保準確度。剖面實測
/// 0.9 門檻讓約 9% 幀白跑整幀 OCR（每幀多約 150ms），0.75 已足以
/// 確認是同一段文字。
const TEXT_CROP_ACCEPT_SIM: f64 = 0.75;
/// 一批影格的記憶體上限（原尺寸 rgb24；4K 一幀約 25MB）。
const TEXT_BATCH_BYTES: usize = 128 * 1024 * 1024;

/// 一批幀數：平行度與記憶體上限取平衡。
fn text_batch_size(frame_bytes: usize, threads: usize) -> usize {
    let by_mem = (TEXT_BATCH_BYTES / frame_bytes.max(1)).max(1);
    by_mem.min(threads * 2).max(1)
}

/// 影格內容 hash（u64 區塊 FNV 變體，快於 OCR 兩個數量級），
/// 相鄰相同幀（靜止畫面）跳過 OCR 直接沿用上一幀辨識結果。
fn frame_hash(rgb: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut chunks = rgb.chunks_exact(8);
    for c in &mut chunks {
        h ^= u64::from_le_bytes(c.try_into().unwrap());
        h = h.wrapping_mul(0x100000001b3);
    }
    for &b in chunks.remainder() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 搜尋區（原尺寸座標）：預測框周圍外擴，速度越快/批次越長擴越大，
/// clamp 在影格內。回傳 (x, y, w, h)。
/// 剖面（v0.14.4）：舊版左右各外擴至少 160px、寬框甚至外擴整個框寬，
/// 620px 字幕框搜尋區達約 1860×450（70 萬像素），OneOCR 每幀約 190ms；
/// 外擴改框寬 25%（48–192px）/框高 75%（32–96px）後面積約 1/3.4，
/// 每幀降至約 169ms（寬字幕）/75ms（小框）。預測已含速度外推，
/// 外擴只需吸收預測誤差；真的移出搜尋區時整幀 fallback 保準確度。
fn search_region(
    predicted_center: (f64, f64),
    init: FaceBox,
    velocity: (f64, f64),
    batch_len: usize,
    fw: u32,
    fh: u32,
) -> (u32, u32, u32, u32) {
    // 外擴固定上下左右各 +100px（Ken 2026-12-27 指定，取代比例外擴）：
    // 80x30 框 -> 280x230 裁切。velocity/batch_len 保留簽名相容，不再影響外擴。
    let _ = (velocity, batch_len);
    let pad_x = 100.0;
    let pad_y = 100.0;
    let x0 = (predicted_center.0 - init.width / 2.0 - pad_x).max(0.0);
    let y0 = (predicted_center.1 - init.height / 2.0 - pad_y).max(0.0);
    let x1 = (predicted_center.0 + init.width / 2.0 + pad_x).min(fw as f64);
    let y1 = (predicted_center.1 + init.height / 2.0 + pad_y).min(fh as f64);
    // 預測位置可遠在影格外（目標移出畫面）：x/y 必須夾回影格內，
    // 否則裁切 slice 越界 panic，平行 OCR join 只剩「執行緒異常」。
    let x = (x0 as u32).min(fw.saturating_sub(1));
    let y = (y0 as u32).min(fh.saturating_sub(1));
    let w = ((x1.ceil() as u32).saturating_sub(x)).clamp(1, fw - x);
    let h = ((y1.ceil() as u32).saturating_sub(y)).clamp(1, fh - y);
    (x, y, w, h)
}

/// 從 rgb24 影格裁切搜尋區轉 RGBA（只轉裁切區，不轉整幀）。
fn crop_rgb_rgba(rgb: &[u8], fw: u32, region: (u32, u32, u32, u32)) -> image::RgbaImage {
    // 防禦：region 可超出影格（預測移出畫面/初始框在界外）、影格資料
    // 可截短。全部夾回實際資料範圍，缺像素填黑，絕不 slice panic。
    let fw = fw.max(1);
    let fh = ((rgb.len() / 3) as u32 / fw).max(1);
    let x = region.0.min(fw - 1);
    let y = region.1.min(fh - 1);
    let w = region.2.clamp(1, fw - x);
    let h = region.3.clamp(1, fh - y);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h {
        let start = (((y + row) * fw + x) * 3) as usize;
        let end = start + (w * 3) as usize;
        match rgb.get(start..end) {
            Some(slice) => {
                for px in slice.chunks_exact(3) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            None => rgba.extend(std::iter::repeat_n([0u8, 0, 0, 255], w as usize).flatten()),
        }
    }
    image::RgbaImage::from_raw(w, h, rgba)
        .unwrap_or_else(|| image::RgbaImage::new(1, 1))
}

/// OCR 行 → 候選（每一行 + 連續 2~4 行組合聯集，OCR 拆行/多行目標文字）。
/// lines 座標須已是影格座標。
fn candidates_from_lines(lines: &[crate::ocr::OcrLine]) -> Vec<(String, FaceBox)> {
    let mut candidates: Vec<(String, FaceBox)> = lines
        .iter()
        .map(|l| {
            (
                l.text.clone(),
                FaceBox { x: l.x, y: l.y, width: l.width, height: l.height },
            )
        })
        .collect();
    for n in 2..=4usize.min(lines.len()) {
        for w in lines.windows(n) {
            let mut union: Option<FaceBox> = None;
            for l in w {
                let b = FaceBox { x: l.x, y: l.y, width: l.width, height: l.height };
                union = Some(match union {
                    None => b,
                    Some(u) => FaceBox {
                        x: u.x.min(b.x),
                        y: u.y.min(b.y),
                        width: (u.x + u.width).max(b.x + b.width) - u.x.min(b.x),
                        height: (u.y + u.height).max(b.y + b.height) - u.y.min(b.y),
                    },
                });
            }
            if let Some(u) = union {
                candidates.push((
                    w.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "),
                    u,
                ));
            }
        }
    }
    candidates
}

/// 在候選中挑目標文字並換算標註框（偏移/尺寸比沿用初始關係）。
/// 回傳 (標註框, 相似度)。
fn associate_text(
    lines: &[crate::ocr::OcrLine],
    target_norm: &str,
    predicted: (f64, f64),
    init: FaceBox,
    base: FaceBox,
) -> Option<(FaceBox, f64)> {
    let diag = (init.width.powi(2) + init.height.powi(2)).sqrt().max(40.0);
    let candidates = candidates_from_lines(lines);
    let (line, sim) = pick_text_candidate(&candidates, target_norm, predicted, diag)?;
    // v0.18.1（Ken）：只跟位置（相對 offset），框寬高保留使用者設定，
    // 不被 OCR 行框比例覆蓋——故意把框設大不會被自動縮小。
    Some((
        FaceBox {
            x: line.x + (init.x - base.x),
            y: line.y + (init.y - base.y),
            width: init.width,
            height: init.height,
        },
        sim,
    ))
}

fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(m) = payload.downcast_ref::<&str>() {
        m.to_string()
    } else if let Some(m) = payload.downcast_ref::<String>() {
        m.clone()
    } else {
        "未知內部錯誤".to_string()
    }
}

/// 平行 OCR 一批影格（每執行緒一個 OCR pool slot）。
/// jobs: (batch 內索引, 搜尋區)；回傳每幀影格座標的 OCR 行（None=未辨識）。
/// 相同幀去重在呼叫端先處理，這裡只跑 jobs 內的幀。
#[allow(clippy::too_many_arguments)]
fn ocr_frames_parallel(
    app: Option<&tauri::AppHandle>,
    frames: &[Vec<u8>],
    jobs: &[(usize, (u32, u32, u32, u32))],
    fw: u32,
    threads: usize,
    ocr_done: &AtomicUsize,
    total: usize,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Vec<(usize, Vec<crate::ocr::OcrLine>)>, String> {
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    let chunk = jobs.len().div_ceil(threads.max(1));
    let results: Vec<Result<Vec<(usize, Vec<crate::ocr::OcrLine>)>, String>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .chunks(chunk)
                .enumerate()
                .map(|(slot, chunk_jobs)| {
                    scope.spawn(move || {
                        let mut out = Vec::with_capacity(chunk_jobs.len());
                        for &(idx, region) in chunk_jobs {
                            if CANCEL.load(Ordering::SeqCst) {
                                return Err("已取消跟隨".to_string());
                            }
                            // 單幀 panic（引擎 FFI/裁切）轉明示錯誤，不讓
                            // join 只剩「OCR 執行緒異常」且毒化後續跟隨。
                            let job = std::panic::catch_unwind(
                                std::panic::AssertUnwindSafe(|| {
                                    let img = crop_rgb_rgba(&frames[idx], fw, region);
                                    crate::ocr::recognize_image_slot(app, &img, slot)
                                }),
                            );
                            let (_, mut lines) = match job {
                                Ok(r) => r?,
                                Err(payload) => {
                                    return Err(format!(
                                        "OCR 辨識異常（第 {} 幀）：{}",
                                        idx + 1,
                                        panic_message(&payload)
                                    ));
                                }
                            };
                            for l in &mut lines {
                                l.x += region.0 as f64;
                                l.y += region.1 as f64;
                            }
                            let d = ocr_done.fetch_add(1, Ordering::SeqCst) + 1;
                            on_progress(d.min(total), total);
                            out.push((idx, lines));
                        }
                        Ok(out)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|p| Err(format!("OCR 執行緒異常：{}", panic_message(&p)))))
                .collect()
        });
    let mut all = Vec::with_capacity(jobs.len());
    for r in results {
        all.extend(r?);
    }
    Ok(all)
}


/// 全畫面首幀挑目標：符合樣式的文字去重疊（包含比>0.5 視為同一處）、
/// 上限 20、離使用者框最近者排第一。回傳 (標註框, 文字行框) 清單，
/// 標註框大小保留使用者設定、位置移到該處文字（v0.18.1）。
fn choose_all_targets(
    lines: &[crate::ocr::OcrLine],
    init: FaceBox,
    base: FaceBox,
    target_norm: &str,
) -> Vec<(FaceBox, FaceBox)> {
    let mut cands: Vec<(f64, FaceBox)> = candidates_from_lines(lines)
        .into_iter()
        .map(|(t, b)| (pattern_similarity(&normalize_text(&t), target_norm), b))
        .filter(|(sim, _)| *sim >= TEXT_SIM_THRESHOLD)
        .collect();
    let (icx, icy) = init.center();
    // 同相似度優先小框（單行優於多行聯集）
    cands.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                (a.1.width * a.1.height)
                    .partial_cmp(&(b.1.width * b.1.height))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    let overlap_ratio = |a: &FaceBox, b: &FaceBox| -> f64 {
        let x0 = a.x.max(b.x);
        let y0 = a.y.max(b.y);
        let x1 = (a.x + a.width).min(b.x + b.width);
        let y1 = (a.y + a.height).min(b.y + b.height);
        if x1 <= x0 || y1 <= y0 { return 0.0; }
        let inter = (x1 - x0) * (y1 - y0);
        inter / (a.width * a.height).min(b.width * b.height).max(1.0)
    };
    let mut chosen: Vec<FaceBox> = Vec::new();
    for (_, b) in cands {
        if chosen.iter().all(|c| overlap_ratio(c, &b) <= 0.5) {
            chosen.push(b);
            if chosen.len() >= 20 { break; }
        }
    }
    chosen.sort_by(|a, b| {
        let da = (a.center().0 - icx).hypot(a.center().1 - icy);
        let db = (b.center().0 - icx).hypot(b.center().1 - icy);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });
    // v0.18.2（Ken 全畫面後 blur 框下移）：offset 必須以「主目標行」
    // （離使用者框最近者，排序後第一個）計算，不能用 base——base 是
    // 首幀裁切 OCR 多行聯集，y 比主目標行小，套到全畫面每個目標
    // 會整體下移。主目標框因此恰等於使用者框，其餘相對位移一致。
    let _ = base;
    let (ox, oy) = chosen
        .first()
        .map(|p| (init.x - p.x, init.y - p.y))
        .unwrap_or((0.0, 0.0));
    chosen
        .into_iter()
        .map(|line| {
            let box0 = FaceBox {
                x: line.x + ox,
                y: line.y + oy,
                width: init.width,
                height: init.height,
            };
            (box0, line)
        })
        .collect()
}

/// 全畫面文字跟隨：首幀整幀 OCR 找所有符合樣式的文字（去重疊、上限 20），
/// 之後逐幀整幀 OCR 一次、多目標共用辨識結果各自關聯。
#[allow(clippy::too_many_arguments)]
fn track_text_all(
    app: Option<&tauri::AppHandle>,
    stdout: &mut std::process::ChildStdout,
    first: Vec<u8>,
    init: FaceBox,
    base: FaceBox,
    target_norm: &str,
    text: String,
    start: f64,
    end: f64,
    fw: u32,
    fh: u32,
    sx: f64,
    sy: f64,
    frame_bytes: usize,
    batch_size: usize,
    threads: usize,
    total: usize,
    fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    struct Target {
        init: FaceBox,
        base: FaceBox,
        last: FaceBox,
        velocity: (f64, f64),
        tracked: Vec<(FaceBox, bool)>,
    }
    let full = crop_rgb_rgba(&first, fw, (0, 0, fw, fh));
    let (_, lines) = crate::ocr::recognize_image(app, &full)?;
    let chosen = choose_all_targets(&lines, init, base, target_norm);
    if chosen.is_empty() {
        return Err("全畫面找不到符合的文字，請確認比對文字".into());
    }
    let mut targets: Vec<Target> = chosen
        .into_iter()
        .map(|(box0, line)| Target {
            init: box0,
            base: line,
            last: box0,
            velocity: (0.0, 0.0),
            tracked: vec![(box0, true)],
        })
        .collect();
    let ocr_done = AtomicUsize::new(1);
    on_progress(1.min(total), total);
    let mut prev_hash = frame_hash(&first);
    let mut prev_lines: Option<Vec<crate::ocr::OcrLine>> = None;
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("已取消跟隨".into());
        }
        let mut frames: Vec<Vec<u8>> = Vec::new();
        while frames.len() < batch_size {
            let mut buf = vec![0u8; frame_bytes];
            match stdout.read_exact(&mut buf) {
                Ok(()) => frames.push(buf),
                Err(_) => break,
            }
        }
        if frames.is_empty() { break; }
        let batch_len = frames.len();
        let mut lines_per_frame: Vec<Option<Vec<crate::ocr::OcrLine>>> = vec![None; batch_len];
        let mut jobs: Vec<(usize, (u32, u32, u32, u32))> = Vec::new();
        let mut dedupe_from: Vec<Option<usize>> = vec![None; batch_len];
        for i in 0..batch_len {
            let h = frame_hash(&frames[i]);
            if h == prev_hash && (i > 0 || prev_lines.is_some()) {
                dedupe_from[i] = if i > 0 { Some(i - 1) } else { None };
                if i == 0 { lines_per_frame[i] = prev_lines.clone(); }
                let d = ocr_done.fetch_add(1, Ordering::SeqCst) + 1;
                on_progress(d.min(total), total);
            } else {
                jobs.push((i, (0, 0, fw, fh)));
            }
            prev_hash = h;
        }
        for (idx, lines) in ocr_frames_parallel(app, &frames, &jobs, fw, threads, &ocr_done, total, on_progress)? {
            lines_per_frame[idx] = Some(lines);
        }
        for i in 0..batch_len {
            if let Some(src) = dedupe_from[i] {
                lines_per_frame[i] = lines_per_frame[src].clone();
            }
        }
        for i in 0..batch_len {
            for tg in targets.iter_mut() {
                let (lx, ly) = tg.last.center();
                let pred = (lx + tg.velocity.0, ly + tg.velocity.1);
                let found = lines_per_frame[i]
                    .as_ref()
                    .and_then(|lines| associate_text(lines, target_norm, pred, tg.init, tg.base));
                match found {
                    Some((next, _)) => {
                        let (nx, ny) = next.center();
                        tg.velocity = (nx - lx, ny - ly);
                        tg.last = next;
                        tg.tracked.push((next, true));
                    }
                    None => {
                        tg.velocity = (0.0, 0.0);
                        tg.tracked.push((tg.last, false));
                    }
                }
            }
        }
        prev_lines = lines_per_frame.into_iter().last().flatten();
        if batch_len < batch_size { break; }
    }
    let mut tracks: Vec<TextTrackResult> = Vec::new();
    let mut primary: Option<FaceTrackResult> = None;
    for tg in targets {
        let r = build_result(tg.tracked, start, end, fps, sx, sy, Some(text.clone()));
        tracks.push(TextTrackResult {
            samples: r.samples.clone(),
            lost: r.lost.clone(),
            coverage: r.coverage,
            total_frames: r.total_frames,
            detected_frames: r.detected_frames,
        });
        if primary.is_none() { primary = Some(r); }
    }
    let mut result = primary.ok_or("全畫面找不到符合的文字")?;
    result.tracks = tracks;
    Ok(result)
}

/// 首幀 OCR 裁切區：框外擴 pad（夾回影格內）。
fn expanded_region(init: FaceBox, fw: u32, fh: u32, pad_x: f64, pad_y: f64) -> (u32, u32, u32, u32) {
    let cx = (init.x - pad_x).max(0.0) as u32;
    let cy = (init.y - pad_y).max(0.0) as u32;
    let cw = ((init.width + pad_x * 2.0).ceil() as u32)
        .min(fw.saturating_sub(cx))
        .max(1);
    let ch = ((init.height + pad_y * 2.0).ceil() as u32)
        .min(fh.saturating_sub(cy))
        .max(1);
    (cx, cy, cw, ch)
}

/// 從首幀 OCR 行（影格座標）挑屬於初始框的行：與框（外擴 15%+8px）
/// 重疊者全取；都沒重疊時取中心最近且在合理距離內的一行
/// （框與文字略偏移/整幀 OCR 時仍找得到，太遠的不誤認）。
fn select_first_lines(lines: &[crate::ocr::OcrLine], init: FaceBox) -> Vec<crate::ocr::OcrLine> {
    let pad_x = init.width * 0.15 + 8.0;
    let pad_y = init.height * 0.15 + 8.0;
    let (x0, y0) = (init.x - pad_x, init.y - pad_y);
    let (x1, y1) = (init.x + init.width + pad_x, init.y + init.height + pad_y);
    let overlapping: Vec<crate::ocr::OcrLine> = lines
        .iter()
        .filter(|l| {
            !l.text.trim().is_empty()
                && l.x < x1
                && l.x + l.width > x0
                && l.y < y1
                && l.y + l.height > y0
        })
        .cloned()
        .collect();
    if !overlapping.is_empty() {
        return overlapping;
    }
    let (icx, icy) = init.center();
    let diag = (init.width.powi(2) + init.height.powi(2)).sqrt();
    let max_dist = (diag * 1.5).max(160.0);
    lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .map(|l| {
            let d = (l.x + l.width / 2.0 - icx).hypot(l.y + l.height / 2.0 - icy);
            (d, l)
        })
        .filter(|(d, _)| *d <= max_dist)
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, l)| vec![l.clone()])
        .unwrap_or_default()
}

/// 首幀取目標文字（v0.16.1 修「框內辨識不到文字」）：舊版只裁框外擴
/// 20% 原尺寸 OCR 一次，框貼緊文字/字小/框略偏移時裁切太小或切到字，
/// OneOCR 直接回空。改多段嘗試：①外擴（至少 24×16px）②大外擴
/// （至少 64×40px）③整幀 OCR 找框附近行；裁切高 <72px 時放大到
/// 約 96px 高再 OCR（小字），行座標映射回影格座標。
/// 回傳 (文字, 選中行[影格座標])；全失敗回空文字由呼叫端決定。
fn ocr_first_frame_text(
    app: Option<&tauri::AppHandle>,
    frame: &[u8],
    fw: u32,
    fh: u32,
    init: FaceBox,
) -> Result<(String, Vec<crate::ocr::OcrLine>), String> {
    let regions = [
        expanded_region(
            init, fw, fh,
            (init.width * 0.2).max(24.0),
            (init.height * 0.2).max(16.0),
        ),
        expanded_region(
            init, fw, fh,
            (init.width * 0.6).max(64.0),
            (init.height * 0.8).max(40.0),
        ),
        (0, 0, fw, fh),
    ];
    let mut tried: Vec<(u32, u32, u32, u32)> = Vec::new();
    for region in regions {
        if tried.contains(&region) {
            continue;
        }
        tried.push(region);
        let (cx, cy, cw, ch) = region;
        let crop = crop_rgb_rgba(frame, fw, region);
        // 小裁切放大再 OCR：字高太小是 OneOCR 回空的主因之一
        let factor = if ch < 72 {
            ((96.0 / ch as f64).ceil() as u32).clamp(2, 4)
        } else {
            1
        };
        let img = if factor > 1 {
            image::imageops::resize(
                &crop,
                cw * factor,
                ch * factor,
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            crop
        };
        let (_, lines) = crate::ocr::recognize_image(app, &img)?;
        let global: Vec<crate::ocr::OcrLine> = lines
            .into_iter()
            .map(|l| crate::ocr::OcrLine {
                text: l.text,
                x: cx as f64 + l.x / factor as f64,
                y: cy as f64 + l.y / factor as f64,
                width: l.width / factor as f64,
                height: l.height / factor as f64,
                confidence: l.confidence,
            })
            .collect();
        let selected = select_first_lines(&global, init);
        let text = selected
            .iter()
            .map(|l| l.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !normalize_text(&text).is_empty() {
            return Ok((text, selected));
        }
    }
    Ok((String::new(), Vec::new()))
}

/// 文字跟隨首幀 probe：框內 OCR（多段擴張/放大/整幀，見
/// ocr_first_frame_text），回傳辨識文字供使用者確認/修改
/// （可加 * ? 萬用字元）後再正式跟隨。
#[allow(clippy::too_many_arguments)]
pub fn probe_text(
    app: Option<&tauri::AppHandle>,
    ffmpeg: &PathBuf,
    input: &PathBuf,
    at: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
) -> Result<String, String> {
    crate::ocr::prewarm(app, 1);
    let (mut child, mut stdout, fw, fh, _total, sx, sy) = spawn_frame_stream(
        ffmpeg, input, at, at + 1.0, 1.0, video_w, video_w, video_h,
    )?;
    let frame_bytes = (fw * fh * 3) as usize;
    let mut first = vec![0u8; frame_bytes];
    let read = stdout.read_exact(&mut first);
    let _ = child.kill();
    let _ = child.wait();
    read.map_err(|_| "抽不到影格，無法 OCR".to_string())?;
    let init = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };
    let (text, _) = ocr_first_frame_text(app, &first, fw, fh, init)?;
    if normalize_text(&text).is_empty() {
        return Err(
            "框內辨識不到文字：可放大框住整行文字再試，或直接手動輸入要跟隨的文字".into(),
        );
    }
    Ok(text)
}

/// 文字跟隨：首幀框內 OCR 取得目標文字，逐幀 OCR 找同文字位置。
/// 加速（v0.14.3）：批次平行 OCR（每執行緒獨立 pipeline）+ 預測位置
/// 周圍搜尋區原尺寸裁切（不掃整幀）；裁切找不到/相似度低時整幀 OCR
/// fallback 保準確度；相鄰相同幀跳過 OCR。6fps 原尺寸、相似權重
/// 最高、時間對齊（round=up）不變。
/// v0.14.4 剖面：瓶頸是 OneOCR 本體固定成本（搜尋區 70 萬像素約
/// 190ms/幀、16 萬像素約 123ms/幀，2 執行緒平行；4 執行緒因引擎
/// 內部已多緒幾乎無增益），抽幀/hash/裁切/關聯合計不到 6%。
/// 修復：搜尋區外擴縮小、fallback 門檻 0.9→0.75＋貼邊判斷、
/// pipeline 平行預載（載入不再串行化）。
/// OCR 不可用（Linux）由呼叫端先擋；此處引擎錯誤直接回報。
#[allow(clippy::too_many_arguments)]
fn track_text_ocr(
    app: Option<&tauri::AppHandle>,
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    pattern: Option<String>,
    all_matches: bool,
    fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    CANCEL.store(false, Ordering::SeqCst);
    // Ken 定案：OCR 單緒，不多緒跑多個 OCR。
    let threads = 1usize;
    // 平行預載 OCR pipeline（每 slot 約 1 秒模型載入），與 ffmpeg 抽幀重疊，
    // 不讓首幀/第一批等載入；pool 已載入時為 no-op。
    crate::ocr::prewarm(app, threads);
    let (mut child, mut stdout, fw, fh, total, sx, sy) = spawn_frame_stream(
        ffmpeg, input, start, end, fps, video_w, video_w, video_h,
    )?;
    let frame_bytes = (fw * fh * 3) as usize;
    let init = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };
    let batch_size = text_batch_size(frame_bytes, threads);
    let ocr_done = AtomicUsize::new(0);

    let run = |stdout: &mut std::process::ChildStdout| -> Result<FaceTrackResult, String> {
        // 首幀：框內擴 20% 裁切 OCR 取得目標文字與初始行 bbox
        let mut first = vec![0u8; frame_bytes];
        stdout
            .read_exact(&mut first)
            .map_err(|_| "抽不到影格，無法跟隨".to_string())?;
        let (ocr_text, lines) = ocr_first_frame_text(app, &first, fw, fh, init)?;
        // 使用者確認/修改過的比對樣式（可含 * ?）優先；未提供用首幀 OCR 文字
        let text = pattern
            .as_deref()
            .map(|p| p.trim().to_string())
            .filter(|p| !normalize_pattern(p).is_empty())
            .unwrap_or(ocr_text);
        if normalize_pattern(&text).is_empty()
            || normalize_pattern(&text).chars().all(|c| c == '*')
        {
            return Err("框內辨識不到文字：可放大框住整行文字再試，或直接手動輸入要跟隨的文字".into());
        }
        let mut union: Option<FaceBox> = None;
        for l in &lines {
            let b = FaceBox {
                x: l.x,
                y: l.y,
                width: l.width,
                height: l.height,
            };
            union = Some(match union {
                None => b,
                Some(u) => FaceBox {
                    x: u.x.min(b.x),
                    y: u.y.min(b.y),
                    width: (u.x + u.width).max(b.x + b.width) - u.x.min(b.x),
                    height: (u.y + u.height).max(b.y + b.height) - u.y.min(b.y),
                },
            });
        }
        let base = union.unwrap_or(init);
        let target_norm = normalize_pattern(&text);
        if all_matches {
            return track_text_all(
                app, stdout, first, init, base, &target_norm, text,
                start, end, fw, fh, sx, sy, frame_bytes, batch_size,
                threads, total, fps, on_progress,
            );
        }
        let mut tracked: Vec<(FaceBox, bool)> = vec![(init, true)];
        let mut last = init;
        let mut velocity = (0.0f64, 0.0f64);
        let mut prev_hash = frame_hash(&first);
        let mut prev_lines: Option<Vec<crate::ocr::OcrLine>> = None;
        ocr_done.store(1, Ordering::SeqCst);
        on_progress(1.min(total), total);

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err("已取消跟隨".into());
            }
            // 讀一批影格
            let mut frames: Vec<Vec<u8>> = Vec::new();
            while frames.len() < batch_size {
                let mut buf = vec![0u8; frame_bytes];
                match stdout.read_exact(&mut buf) {
                    Ok(()) => frames.push(buf),
                    Err(_) => break,
                }
            }
            if frames.is_empty() {
                break;
            }
            let batch_len = frames.len();
            // 每幀預測中心（批次前速度外推）與搜尋區
            let (lcx, lcy) = last.center();
            let predicted: Vec<(f64, f64)> = (0..batch_len)
                .map(|i| {
                    (
                        lcx + velocity.0 * (i + 1) as f64,
                        lcy + velocity.1 * (i + 1) as f64,
                    )
                })
                .collect();
            // 相同幀去重：與前一幀 hash 相同沿用辨識結果
            let mut lines_per_frame: Vec<Option<Vec<crate::ocr::OcrLine>>> =
                vec![None; batch_len];
            let mut jobs: Vec<(usize, (u32, u32, u32, u32))> = Vec::new();
            let mut dedupe_from: Vec<Option<usize>> = vec![None; batch_len];
            for i in 0..batch_len {
                let h = frame_hash(&frames[i]);
                if h == prev_hash && (i > 0 || prev_lines.is_some()) {
                    dedupe_from[i] = if i > 0 { Some(i - 1) } else { None };
                    if i == 0 {
                        lines_per_frame[i] = prev_lines.clone();
                    }
                    let d = ocr_done.fetch_add(1, Ordering::SeqCst) + 1;
                    on_progress(d.min(total), total);
                } else {
                    let region =
                        search_region(predicted[i], init, velocity, batch_len, fw, fh);
                    jobs.push((i, region));
                }
                prev_hash = h;
            }
            // 第一遍：搜尋區裁切平行 OCR
            let job_regions: std::collections::HashMap<usize, (u32, u32, u32, u32)> =
                jobs.iter().cloned().collect();
            for (idx, lines) in ocr_frames_parallel(
                app, &frames, &jobs, fw, threads, &ocr_done, total, on_progress,
            )? {
                lines_per_frame[idx] = Some(lines);
            }
            for i in 0..batch_len {
                if let Some(src) = dedupe_from[i] {
                    lines_per_frame[i] = lines_per_frame[src].clone();
                }
            }
            // 第二遍：裁切結果相似度低/找不到且裁切非整幀者，整幀 OCR fallback
            let mut fallback_jobs: Vec<(usize, (u32, u32, u32, u32))> = Vec::new();
            for i in 0..batch_len {
                if dedupe_from[i].is_some() || (i == 0 && lines_per_frame[i].is_some() && !job_regions.contains_key(&i)) {
                    continue;
                }
                let region = job_regions[&i];
                if region == (0, 0, fw, fh) {
                    continue;
                }
                let found = lines_per_frame[i].as_ref().and_then(|lines| {
                    associate_text(lines, &target_norm, predicted[i], init, base)
                });
                // 相似度低、找不到、或框貼著裁切邊緣（可能截斷）才整幀重跑
                let need_fallback = match &found {
                    None => true,
                    Some((b, sim)) => {
                        *sim < TEXT_CROP_ACCEPT_SIM
                            || (region.0 > 0 && b.x <= region.0 as f64 + 4.0)
                            || (region.1 > 0 && b.y <= region.1 as f64 + 4.0)
                            || (region.0 + region.2 < fw
                                && b.x + b.width >= (region.0 + region.2) as f64 - 4.0)
                            || (region.1 + region.3 < fh
                                && b.y + b.height >= (region.1 + region.3) as f64 - 4.0)
                    }
                };
                if need_fallback {
                    fallback_jobs.push((i, (0, 0, fw, fh)));
                }
            }
            if !fallback_jobs.is_empty() {
                // fallback 不重複計進度（該幀已計過）
                let dummy_done = AtomicUsize::new(0);
                for (idx, lines) in ocr_frames_parallel(
                    app, &frames, &fallback_jobs, fw, threads, &dummy_done, usize::MAX,
                    &|_, _| {},
                )? {
                    lines_per_frame[idx] = Some(lines);
                }
                // 去重幀沿用 fallback 後的結果
                for i in 0..batch_len {
                    if let Some(src) = dedupe_from[i] {
                        lines_per_frame[i] = lines_per_frame[src].clone();
                    }
                }
            }
            // 逐幀關聯（順序與舊版一致，速度/最後位置逐幀更新）
            for i in 0..batch_len {
                let (lx, ly) = last.center();
                let pred = (lx + velocity.0, ly + velocity.1);
                let found = lines_per_frame[i]
                    .as_ref()
                    .and_then(|lines| associate_text(lines, &target_norm, pred, init, base));
                match found {
                    Some((next, _)) => {
                        let (nx, ny) = next.center();
                        velocity = (nx - lx, ny - ly);
                        last = next;
                        tracked.push((next, true));
                    }
                    None => {
                        velocity = (0.0, 0.0);
                        tracked.push((last, false));
                    }
                }
            }
            prev_lines = lines_per_frame.into_iter().last().flatten();
            if batch_len < batch_size {
                break;
            }
        }
        Ok(build_result(tracked, start, end, fps, sx, sy, Some(text)))
    };
    let result = run(&mut stdout);
    let _ = child.kill();
    let _ = child.wait();
    let result = result?;
    on_progress(result.total_frames, result.total_frames);
    Ok(result)
}

/// 文字跟隨入口（v0.18.0 批次畫布 OCR，Ken 方法）：單一目標 =
/// 每秒 1fps 整幀 OCR 錨點取得前後 1 秒 offset → 按 offset 路徑
/// 內插該秒 24 格預測框、外擴裁切拼到同一張畫布（記每格
/// 位置/大小、格間留白防併行）→ 畫布一次送 OCR → 拆解各格結果
/// 映射回影格座標。OCR 單緒，不多緒跑多個 OCR。實際送 OCR 尺寸：
/// 錨點整幀原尺寸；畫布格為預測框外擴裁切原尺寸（框寬 +25% 兩側、
/// 框高 +75% 上下，有上下限；格高 <72px 放大 2 倍），畫布過大分批。
/// 全畫面符合 v0.18.1 起也走批次畫布（每目標每格一裁切拼畫布、
/// 固定 24fps）；批次路徑失敗降級逐幀 OCR。跟隨只跟位置、
/// 框大小保留使用者設定。Linux 無 OCR 入口維持隱藏（Ken 定案）。
#[allow(clippy::too_many_arguments)]
pub fn track_text(
    app: Option<&tauri::AppHandle>,
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    pattern: Option<String>,
    all_matches: bool,
    source_fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    let fps = effective_track_fps(source_fps);
    if all_matches {
        // v0.18.1：全畫面符合也走批次畫布（每目標路徑格拼畫布），
        // 失敗降級逐幀整幀 OCR。
        return match track_text_all_canvas(
            app, ffmpeg, input, start, end, initial, video_w, video_h,
            pattern.clone(), fps, on_progress,
        ) {
            Ok(r) => Ok(r),
            Err(e) if e == "已取消跟隨" => Err(e),
            Err(_) => track_text_ocr(
                app, ffmpeg, input, start, end, initial, video_w, video_h,
                pattern, all_matches, fps, on_progress,
            ),
        };
    }
    match track_text_canvas(
        app, ffmpeg, input, start, end, initial, video_w, video_h,
        pattern.clone(), fps, on_progress,
    ) {
        Ok(r) => Ok(r),
        Err(e) if e == "已取消跟隨" => Err(e),
        Err(_) => track_text_ocr(
            app, ffmpeg, input, start, end, initial, video_w, video_h,
            pattern, all_matches, fps, on_progress,
        ),
    }
}

/// 畫布格間留白（px）：防相鄰格文字被 OCR 併成一行。
const CANVAS_GAP: u32 = 32;
/// 畫布單邊上限與像素上限，超過分批送 OCR。
const CANVAS_MAX_SIDE: u32 = 4096;
const CANVAS_MAX_PIXELS: u64 = 12_000_000;

/// 畫布版面：count 格、每格 tile_w×tile_h、格間 gap。
/// 回傳 (cols, canvas_w, canvas_h)。
fn canvas_layout(count: usize, tile_w: u32, tile_h: u32, gap: u32) -> (usize, u32, u32) {
    let count = count.max(1);
    let by_side = ((CANVAS_MAX_SIDE + gap) / (tile_w + gap).max(1)).max(1) as usize;
    let cols = (count as f64).sqrt().ceil() as usize;
    let cols = cols.min(by_side).min(count).max(1);
    let rows = count.div_ceil(cols);
    (
        cols,
        cols as u32 * tile_w + (cols as u32 - 1) * gap,
        rows as u32 * tile_h + (rows as u32 - 1) * gap,
    )
}

/// 一批最多幾格（畫布像素/邊長上限內）。
fn canvas_batch_tiles(tile_w: u32, tile_h: u32) -> usize {
    let area = (tile_w as u64 * tile_h as u64).max(1);
    let by_pixels = (CANVAS_MAX_PIXELS / area).max(1) as usize;
    // 邊長：cols 上限由 canvas_layout 處理，這裡再以列數估保守值
    by_pixels.min(24)
}

/// OCR 行中心落在哪一格（格矩形清單 (x,y,w,h)），無則 None。
fn tile_index_at(cx: f64, cy: f64, tiles: &[(u32, u32, u32, u32)]) -> Option<usize> {
    tiles.iter().position(|&(x, y, w, h)| {
        cx >= x as f64 && cx < (x + w) as f64 && cy >= y as f64 && cy < (y + h) as f64
    })
}


/// 把多格裁切（frame_idx, region）拼畫布批次 OCR（過大分批、格間留白
/// 防併行、格高 <72px 放大 2 倍），回傳每格影格座標的 OCR 行。
/// ocr_calls 累計實際 OCR 呼叫次數。
fn ocr_tiles_canvas(
    app: Option<&tauri::AppHandle>,
    chunk: &[Vec<u8>],
    tiles_spec: &[(usize, (u32, u32, u32, u32))],
    fw: u32,
    ocr_calls: &mut usize,
) -> Result<Vec<Vec<crate::ocr::OcrLine>>, String> {
    let mut out: Vec<Vec<crate::ocr::OcrLine>> = vec![Vec::new(); tiles_spec.len()];
    if tiles_spec.is_empty() {
        return Ok(out);
    }
    let tile_w0 = tiles_spec.iter().map(|t| t.1.2).max().unwrap_or(1);
    let tile_h0 = tiles_spec.iter().map(|t| t.1.3).max().unwrap_or(1);
    let scale: u32 = if tile_h0 < 72 { 2 } else { 1 };
    let tile_w = tile_w0 * scale;
    let tile_h = tile_h0 * scale;
    let batch = canvas_batch_tiles(tile_w, tile_h);
    for (gi, group) in tiles_spec.chunks(batch).enumerate() {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("已取消跟隨".into());
        }
        let (cols, cw, ch) = canvas_layout(group.len(), tile_w, tile_h, CANVAS_GAP);
        let mut canvas =
            image::RgbaImage::from_pixel(cw, ch, image::Rgba([255, 255, 255, 255]));
        let mut tiles: Vec<(u32, u32, u32, u32)> = Vec::new();
        for (k, &(fi, region)) in group.iter().enumerate() {
            let tx = (k % cols) as u32 * (tile_w + CANVAS_GAP);
            let ty = (k / cols) as u32 * (tile_h + CANVAS_GAP);
            tiles.push((tx, ty, tile_w, tile_h));
            let crop = crop_rgb_rgba(&chunk[fi], fw, region);
            let crop = if scale > 1 {
                image::imageops::resize(
                    &crop,
                    crop.width() * scale,
                    crop.height() * scale,
                    image::imageops::FilterType::Triangle,
                )
            } else {
                crop
            };
            image::imageops::overlay(&mut canvas, &crop, tx as i64, ty as i64);
        }
        *ocr_calls += 1;
        let (_, lines) = crate::ocr::recognize_image(app, &canvas)?;
        for l in lines {
            let (cx, cy) = (l.x + l.width / 2.0, l.y + l.height / 2.0);
            if let Some(k) = tile_index_at(cx, cy, &tiles) {
                let region = group[k].1;
                let (tx, ty, _, _) = tiles[k];
                out[gi * batch + k].push(crate::ocr::OcrLine {
                    text: l.text,
                    x: (l.x - tx as f64) / scale as f64 + region.0 as f64,
                    y: (l.y - ty as f64) / scale as f64 + region.1 as f64,
                    width: l.width / scale as f64,
                    height: l.height / scale as f64,
                    confidence: l.confidence,
                });
            }
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn track_text_canvas(
    app: Option<&tauri::AppHandle>,
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    pattern: Option<String>,
    fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    CANCEL.store(false, Ordering::SeqCst);
    let per_sec = (fps.round() as usize).max(1);
    crate::ocr::prewarm(app, 1);
    let (mut child, mut stdout, fw, fh, total, sx, sy) = spawn_frame_stream(
        ffmpeg, input, start, end, fps, video_w, video_w, video_h,
    )?;
    let frame_bytes = (fw * fh * 3) as usize;
    let init = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };
    let mut ocr_calls = 0usize;
    let run = |stdout: &mut std::process::ChildStdout,
               ocr_calls: &mut usize|
     -> Result<FaceTrackResult, String> {
        // 首幀取目標文字與行 bbox（身分來源，含多段擴張/放大/整幀找行）
        let mut first = vec![0u8; frame_bytes];
        stdout
            .read_exact(&mut first)
            .map_err(|_| "抽不到影格，無法跟隨".to_string())?;
        let (ocr_text, lines) = ocr_first_frame_text(app, &first, fw, fh, init)?;
        *ocr_calls += 1;
        let text = pattern
            .as_deref()
            .map(|p| p.trim().to_string())
            .filter(|p| !normalize_pattern(p).is_empty())
            .unwrap_or(ocr_text);
        if normalize_pattern(&text).is_empty()
            || normalize_pattern(&text).chars().all(|c| c == '*')
        {
            return Err("框內辨識不到文字：可放大框住整行文字再試，或直接手動輸入要跟隨的文字".into());
        }
        let mut union: Option<FaceBox> = None;
        for l in &lines {
            let b = FaceBox { x: l.x, y: l.y, width: l.width, height: l.height };
            union = Some(match union {
                None => b,
                Some(u) => FaceBox {
                    x: u.x.min(b.x),
                    y: u.y.min(b.y),
                    width: (u.x + u.width).max(b.x + b.width) - u.x.min(b.x),
                    height: (u.y + u.height).max(b.y + b.height) - u.y.min(b.y),
                },
            });
        }
        let base = union.unwrap_or(init);
        let target_norm = normalize_pattern(&text);
        let mut tracked: Vec<(FaceBox, bool)> = Vec::new();
        let mut last = init;
        let mut anchor = init;
        let mut offset = (0.0f64, 0.0f64); // 每秒位移
        let mut chunk: Vec<Vec<u8>> = vec![first];
        let mut prev_hash: Option<u64> = None;
        let mut prev_result: Option<(FaceBox, bool)> = None;

        // 處理一秒 chunk：next 為下一秒首幀（錨點），None=最後一秒。
        macro_rules! process_chunk {
            ($next:expr) => {{
                if CANCEL.load(Ordering::SeqCst) {
                    return Err("已取消跟隨".into());
                }
                let next_frame: Option<&Vec<u8>> = $next;
                // 1fps 整幀錨點：下一秒首幀整張送 OCR，取 offset
                let mut anchor_next: Option<FaceBox> = None;
                if let Some(nf) = next_frame {
                    let img = crop_rgb_rgba(nf, fw, (0, 0, fw, fh));
                    *ocr_calls += 1;
                    if let Ok((_, lines)) = crate::ocr::recognize_image(app, &img) {
                        let (ax, ay) = anchor.center();
                        let pred = (ax + offset.0, ay + offset.1);
                        if let Some((b, _)) =
                            associate_text(&lines, &target_norm, pred, init, base)
                        {
                            anchor_next = Some(b);
                        }
                    }
                }
                if let Some(b) = anchor_next {
                    let (ax, ay) = anchor.center();
                    let (bx, by) = b.center();
                    offset = (bx - ax, by - ay);
                }
                // 每格預測框外擴裁切區域（offset 路徑內插）
                let (ax, ay) = anchor.center();
                let vel_frame = (offset.0 / fps, offset.1 / fps);
                let regions: Vec<(u32, u32, u32, u32)> = (0..chunk.len())
                    .map(|i| {
                        let pred = (ax + offset.0 * i as f64 / fps, ay + offset.1 * i as f64 / fps);
                        search_region(pred, init, vel_frame, 1, fw, fh)
                    })
                    .collect();
                // 相同幀去重：不進畫布，沿用上一格結果
                let mut tile_of: Vec<Option<usize>> = vec![None; chunk.len()];
                let mut tile_frames: Vec<usize> = Vec::new();
                for i in 0..chunk.len() {
                    let h = frame_hash(&chunk[i]);
                    if prev_hash == Some(h) && prev_result.is_some() {
                        tile_of[i] = None;
                    } else {
                        tile_of[i] = Some(tile_frames.len());
                        tile_frames.push(i);
                    }
                    prev_hash = Some(h);
                }
                // 拼畫布（分批）→ 單次 OCR → 拆解
                let mut lines_of: Vec<Vec<crate::ocr::OcrLine>> =
                    vec![Vec::new(); chunk.len()];
                if !tile_frames.is_empty() {
                    let tile_w0 = tile_frames.iter().map(|&i| regions[i].2).max().unwrap_or(1);
                    let tile_h0 = tile_frames.iter().map(|&i| regions[i].3).max().unwrap_or(1);
                    let scale: u32 = if tile_h0 < 72 { 2 } else { 1 };
                    let tile_w = tile_w0 * scale;
                    let tile_h = tile_h0 * scale;
                    let batch = canvas_batch_tiles(tile_w, tile_h);
                    for group in tile_frames.chunks(batch) {
                        if CANCEL.load(Ordering::SeqCst) {
                            return Err("已取消跟隨".into());
                        }
                        let (cols, cw, ch) = canvas_layout(group.len(), tile_w, tile_h, CANVAS_GAP);
                        let mut canvas = image::RgbaImage::from_pixel(
                            cw, ch, image::Rgba([255, 255, 255, 255]),
                        );
                        let mut tiles: Vec<(u32, u32, u32, u32)> = Vec::new();
                        for (k, &fi) in group.iter().enumerate() {
                            let tx = (k % cols) as u32 * (tile_w + CANVAS_GAP);
                            let ty = (k / cols) as u32 * (tile_h + CANVAS_GAP);
                            tiles.push((tx, ty, tile_w, tile_h));
                            let crop = crop_rgb_rgba(&chunk[fi], fw, regions[fi]);
                            let crop = if scale > 1 {
                                image::imageops::resize(
                                    &crop,
                                    crop.width() * scale,
                                    crop.height() * scale,
                                    image::imageops::FilterType::Triangle,
                                )
                            } else {
                                crop
                            };
                            image::imageops::overlay(&mut canvas, &crop, tx as i64, ty as i64);
                        }
                        *ocr_calls += 1;
                        let (_, lines) = crate::ocr::recognize_image(app, &canvas)?;
                        for l in lines {
                            let (cx, cy) = (l.x + l.width / 2.0, l.y + l.height / 2.0);
                            if let Some(k) = tile_index_at(cx, cy, &tiles) {
                                let fi = group[k];
                                let (tx, ty, _, _) = tiles[k];
                                lines_of[fi].push(crate::ocr::OcrLine {
                                    text: l.text,
                                    x: (l.x - tx as f64) / scale as f64 + regions[fi].0 as f64,
                                    y: (l.y - ty as f64) / scale as f64 + regions[fi].1 as f64,
                                    width: l.width / scale as f64,
                                    height: l.height / scale as f64,
                                    confidence: l.confidence,
                                });
                            }
                        }
                    }
                }
                // 逐格關聯
                for i in 0..chunk.len() {
                    let pred = (ax + offset.0 * i as f64 / fps, ay + offset.1 * i as f64 / fps);
                    let result = if tile_of[i].is_none() {
                        prev_result.unwrap_or((last, false))
                    } else if tracked.is_empty() && i == 0 {
                        // 首格即初始框（使用者框定），不依賴畫布結果
                        (init, true)
                    } else {
                        match associate_text(&lines_of[i], &target_norm, pred, init, base) {
                            Some((b, _)) => (b, true),
                            None => (last, false),
                        }
                    };
                    if result.1 {
                        last = result.0;
                    }
                    prev_result = Some(result);
                    tracked.push(result);
                }
                anchor = anchor_next.unwrap_or(last);
                on_progress(tracked.len().min(total), total);
            }};
        }

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err("已取消跟隨".into());
            }
            let mut frame = vec![0u8; frame_bytes];
            if stdout.read_exact(&mut frame).is_err() {
                break;
            }
            if chunk.len() >= per_sec {
                process_chunk!(Some(&frame));
                chunk = vec![frame];
            } else {
                chunk.push(frame);
            }
        }
        if !chunk.is_empty() {
            process_chunk!(None);
        }
        let mut result = build_result(tracked, start, end, fps, sx, sy, Some(text));
        result.ocr_calls = *ocr_calls;
        Ok(result)
    };
    let result = run(&mut stdout, &mut ocr_calls);
    let _ = child.kill();
    let _ = child.wait();
    let result = result?;
    on_progress(result.total_frames, result.total_frames);
    Ok(result)
}

/// 全畫面符合批次畫布版（v0.18.1）：首幀整幀 OCR 挑所有目標，
/// 之後每秒 1fps 整幀錨點取各目標 offset、按路徑內插每秒 24 格，
/// 每目標每格外擴裁切全拼畫布一次 OCR 拆解。框大小保留使用者設定。
#[allow(clippy::too_many_arguments)]
fn track_text_all_canvas(
    app: Option<&tauri::AppHandle>,
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    pattern: Option<String>,
    fps: f64,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    struct Target {
        init: FaceBox,
        base: FaceBox,
        anchor: FaceBox,
        offset: (f64, f64),
        last: FaceBox,
        tracked: Vec<(FaceBox, bool)>,
    }
    CANCEL.store(false, Ordering::SeqCst);
    let per_sec = (fps.round() as usize).max(1);
    crate::ocr::prewarm(app, 1);
    let (mut child, mut stdout, fw, fh, total, sx, sy) = spawn_frame_stream(
        ffmpeg, input, start, end, fps, video_w, video_w, video_h,
    )?;
    let frame_bytes = (fw * fh * 3) as usize;
    let init = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };
    let mut ocr_calls = 0usize;
    let run = |stdout: &mut std::process::ChildStdout,
               ocr_calls: &mut usize|
     -> Result<FaceTrackResult, String> {
        let mut first = vec![0u8; frame_bytes];
        stdout
            .read_exact(&mut first)
            .map_err(|_| "抽不到影格，無法跟隨".to_string())?;
        let (ocr_text, lines) = ocr_first_frame_text(app, &first, fw, fh, init)?;
        *ocr_calls += 1;
        let text = pattern
            .as_deref()
            .map(|p| p.trim().to_string())
            .filter(|p| !normalize_pattern(p).is_empty())
            .unwrap_or(ocr_text);
        if normalize_pattern(&text).is_empty()
            || normalize_pattern(&text).chars().all(|c| c == '*')
        {
            return Err("框內辨識不到文字：可放大框住整行文字再試，或直接手動輸入要跟隨的文字".into());
        }
        let mut union: Option<FaceBox> = None;
        for l in &lines {
            let b = FaceBox { x: l.x, y: l.y, width: l.width, height: l.height };
            union = Some(match union {
                None => b,
                Some(u) => FaceBox {
                    x: u.x.min(b.x),
                    y: u.y.min(b.y),
                    width: (u.x + u.width).max(b.x + b.width) - u.x.min(b.x),
                    height: (u.y + u.height).max(b.y + b.height) - u.y.min(b.y),
                },
            });
        }
        let base = union.unwrap_or(init);
        let target_norm = normalize_pattern(&text);
        // 首幀整幀 OCR 挑所有目標
        let full = crop_rgb_rgba(&first, fw, (0, 0, fw, fh));
        *ocr_calls += 1;
        let (_, full_lines) = crate::ocr::recognize_image(app, &full)?;
        let chosen = choose_all_targets(&full_lines, init, base, &target_norm);
        if chosen.is_empty() {
            return Err("全畫面找不到符合的文字，請確認比對文字".into());
        }
        let mut targets: Vec<Target> = chosen
            .into_iter()
            .map(|(box0, line)| Target {
                init: box0,
                base: line,
                anchor: box0,
                offset: (0.0, 0.0),
                last: box0,
                tracked: Vec::new(),
            })
            .collect();
        let mut chunk: Vec<Vec<u8>> = vec![first];
        let mut prev_hash: Option<u64> = None;
        let mut prev_results: Option<Vec<(FaceBox, bool)>> = None;
        let mut done_frames = 0usize;

        macro_rules! process_chunk {
            ($next:expr) => {{
                if CANCEL.load(Ordering::SeqCst) {
                    return Err("已取消跟隨".into());
                }
                let next_frame: Option<&Vec<u8>> = $next;
                // 1fps 整幀錨點：各目標取 offset
                let mut anchor_next: Vec<Option<FaceBox>> = vec![None; targets.len()];
                if let Some(nf) = next_frame {
                    let img = crop_rgb_rgba(nf, fw, (0, 0, fw, fh));
                    *ocr_calls += 1;
                    if let Ok((_, lines)) = crate::ocr::recognize_image(app, &img) {
                        for (ti, tg) in targets.iter().enumerate() {
                            let (ax, ay) = tg.anchor.center();
                            let pred = (ax + tg.offset.0, ay + tg.offset.1);
                            if let Some((b, _)) =
                                associate_text(&lines, &target_norm, pred, tg.init, tg.base)
                            {
                                anchor_next[ti] = Some(b);
                            }
                        }
                    }
                }
                for (ti, tg) in targets.iter_mut().enumerate() {
                    if let Some(b) = anchor_next[ti] {
                        let (ax, ay) = tg.anchor.center();
                        let (bx, by) = b.center();
                        tg.offset = (bx - ax, by - ay);
                    }
                }
                // 相同幀去重：不進畫布，沿用上一幀各目標結果
                let mut dup: Vec<bool> = vec![false; chunk.len()];
                for i in 0..chunk.len() {
                    let h = frame_hash(&chunk[i]);
                    if prev_hash == Some(h) && prev_results.is_some() {
                        dup[i] = true;
                    }
                    prev_hash = Some(h);
                }
                // 每目標每格預測框外擴裁切 → 拼畫布批次 OCR
                let mut tiles_spec: Vec<(usize, (u32, u32, u32, u32))> = Vec::new();
                let mut tile_key: Vec<(usize, usize)> = Vec::new(); // (frame, target)
                for i in 0..chunk.len() {
                    if dup[i] {
                        continue;
                    }
                    for (ti, tg) in targets.iter().enumerate() {
                        let (ax, ay) = tg.anchor.center();
                        let pred = (
                            ax + tg.offset.0 * i as f64 / fps,
                            ay + tg.offset.1 * i as f64 / fps,
                        );
                        let vel = (tg.offset.0 / fps, tg.offset.1 / fps);
                        let region = search_region(pred, tg.init, vel, 1, fw, fh);
                        tiles_spec.push((i, region));
                        tile_key.push((i, ti));
                    }
                }
                let lines_of = ocr_tiles_canvas(app, &chunk, &tiles_spec, fw, ocr_calls)?;
                let mut tile_lines: std::collections::HashMap<(usize, usize), &Vec<crate::ocr::OcrLine>> =
                    std::collections::HashMap::new();
                for (k, key) in tile_key.iter().enumerate() {
                    tile_lines.insert(*key, &lines_of[k]);
                }
                for i in 0..chunk.len() {
                    let mut frame_results: Vec<(FaceBox, bool)> = Vec::with_capacity(targets.len());
                    for (ti, tg) in targets.iter_mut().enumerate() {
                        let result = if dup[i] {
                            prev_results.as_ref().map(|r| r[ti]).unwrap_or((tg.last, false))
                        } else if done_frames == 0 && i == 0 {
                            (tg.init, true)
                        } else {
                            let (ax, ay) = tg.anchor.center();
                            let pred = (
                                ax + tg.offset.0 * i as f64 / fps,
                                ay + tg.offset.1 * i as f64 / fps,
                            );
                            match tile_lines
                                .get(&(i, ti))
                                .and_then(|lines| {
                                    associate_text(lines, &target_norm, pred, tg.init, tg.base)
                                }) {
                                Some((b, _)) => (b, true),
                                None => (tg.last, false),
                            }
                        };
                        if result.1 {
                            tg.last = result.0;
                        }
                        tg.tracked.push(result);
                        frame_results.push(result);
                    }
                    prev_results = Some(frame_results);
                    done_frames += 1;
                }
                for (ti, tg) in targets.iter_mut().enumerate() {
                    tg.anchor = anchor_next[ti].unwrap_or(tg.last);
                }
                on_progress(done_frames.min(total), total);
            }};
        }

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err("已取消跟隨".into());
            }
            let mut frame = vec![0u8; frame_bytes];
            if stdout.read_exact(&mut frame).is_err() {
                break;
            }
            if chunk.len() >= per_sec {
                process_chunk!(Some(&frame));
                chunk = vec![frame];
            } else {
                chunk.push(frame);
            }
        }
        if !chunk.is_empty() {
            process_chunk!(None);
        }
        let mut tracks: Vec<TextTrackResult> = Vec::new();
        let mut primary: Option<FaceTrackResult> = None;
        for tg in targets {
            let r = build_result(tg.tracked, start, end, fps, sx, sy, Some(text.clone()));
            tracks.push(TextTrackResult {
                samples: r.samples.clone(),
                lost: r.lost.clone(),
                coverage: r.coverage,
                total_frames: r.total_frames,
                detected_frames: r.detected_frames,
            });
            if primary.is_none() {
                primary = Some(r);
            }
        }
        let mut result = primary.ok_or("全畫面找不到符合的文字")?;
        result.tracks = tracks;
        result.ocr_calls = *ocr_calls;
        Ok(result)
    };
    let result = run(&mut stdout, &mut ocr_calls);
    let _ = child.kill();
    let _ = child.wait();
    let result = result?;
    on_progress(result.total_frames, result.total_frames);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(x: f64, y: f64) -> FaceBox {
        FaceBox { x, y, width: 50.0, height: 50.0 }
    }

    #[test]
    fn associate_follows_nearest_and_holds_when_lost() {
        let dets = vec![
            vec![bx(100.0, 100.0), bx(500.0, 100.0)],
            vec![bx(110.0, 100.0), bx(500.0, 100.0)],
            vec![],
            vec![bx(130.0, 100.0)],
        ];
        let out = associate(&dets, bx(95.0, 100.0));
        assert_eq!(out[0].0.x, 100.0);
        assert_eq!(out[1].0.x, 110.0);
        assert!(!out[2].1);
        assert_eq!(out[2].0.x, 110.0, "跟丟保持最後位置");
        assert_eq!(out[3].0.x, 130.0);
    }

    #[test]
    fn smooth_does_not_move_before_target() {
        // 6fps：前 12 樣本靜止 x=100，之後每樣本 +25（150px/s）。
        // 置中平均會在起步前 2 樣本就開始動（v0.14.2 修），中位數不會。
        let mut samples: Vec<(FaceBox, bool)> = (0..24)
            .map(|i| {
                let x = if i < 12 { 100.0 } else { 100.0 + 25.0 * (i - 11) as f64 };
                (bx(x, 100.0), true)
            })
            .collect();
        smooth(&mut samples);
        for (i, s) in samples.iter().enumerate().take(12) {
            assert_eq!(s.0.x, 100.0, "樣本 {i} 起步前不應移動");
        }
        // 等速段零相位
        assert_eq!(samples[16].0.x, 225.0);
    }

    #[test]
    fn associate_rejects_far_jump() {
        let dets = vec![vec![bx(900.0, 500.0)]];
        let out = associate(&dets, bx(100.0, 100.0));
        assert!(!out[0].1, "太遠的臉不應誤跟");
    }

    #[test]
    fn letterbox_round_trip() {
        let lb = Letterbox::new(640, 360);
        let b = lb.to_frame(FaceBox { x: 320.0, y: 320.0, width: 64.0, height: 64.0 });
        assert!((b.x - 320.0).abs() < 0.01);
        assert!((b.y - 180.0).abs() < 0.01);
        assert!((b.width - 64.0).abs() < 0.01);
    }

    #[test]
    fn decode_finds_synthetic_face() {
        // stride 32 格 (10,10) 高分，其餘低分
        let mut outputs: Vec<Vec<f32>> = Vec::new();
        for &stride in &STRIDES {
            let side = INPUT / stride;
            outputs.push(vec![0.1; side * side]); // cls
        }
        for &stride in &STRIDES {
            let side = INPUT / stride;
            outputs.push(vec![0.1; side * side]); // obj
        }
        for &stride in &STRIDES {
            let side = INPUT / stride;
            outputs.push(vec![0.0; side * side * 4]); // bbox
        }
        let side32 = INPUT / 32;
        let idx = 10 * side32 + 10;
        outputs[2][idx] = 0.95;
        outputs[5][idx] = 0.95;
        outputs[8][idx * 4] = 0.5;
        outputs[8][idx * 4 + 1] = 0.5;
        outputs[8][idx * 4 + 2] = (2.0f32).ln();
        outputs[8][idx * 4 + 3] = (2.0f32).ln();
        let shapes: Vec<(usize, usize)> =
            STRIDES.iter().map(|s| (INPUT / s, INPUT / s)).collect();
        let faces = decode_outputs(&outputs, &shapes);
        assert_eq!(faces.len(), 1);
        let (b, score) = faces[0];
        assert!(score > 0.9);
        // 中心 (10.5*32, 10.5*32)=(336,336)，尺寸 64×64
        assert!((b.x - 304.0).abs() < 0.1);
        assert!((b.y - 304.0).abs() < 0.1);
        assert!((b.width - 64.0).abs() < 0.1);
    }


    #[test]
    fn ncc_template_finds_shifted_object() {
        // 64x48 灰階，隨機紋理物件 16x12 從 (8,10) 移到 (30,22)
        let (w, h) = (64usize, 48usize);
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            ((seed >> 16) % 200) as f32 + 30.0
        };
        let patch: Vec<f32> = (0..16 * 12).map(|_| rnd()).collect();
        let make = |ox: usize, oy: usize| {
            let mut g = vec![20f32; w * h];
            for y in 0..12 {
                for x in 0..16 {
                    g[(oy + y) * w + ox + x] = patch[y * 16 + x];
                }
            }
            g
        };
        let tpl = Template::new(patch.clone(), 16, 12).unwrap();
        let frame = make(30, 22);
        let (bx, by, score) = tpl.search(&frame, w, h, (8, 10), 40).unwrap();
        assert_eq!((bx, by), (30, 22));
        assert!(score > 0.99, "score={score}");
        // 物件消失（全平）分數低
        let blank = vec![20f32; w * h];
        let (_, _, s2) = tpl.search(&blank, w, h, (30, 22), 10).unwrap();
        assert!(s2 < OBJECT_SCORE_THRESHOLD);
        // 純色模板拒絕
        assert!(Template::new(vec![100f32; 64], 8, 8).is_none());
    }

    #[test]
    fn text_similarity_and_normalize() {
        assert_eq!(normalize_text(" Hello, 世界！123 "), "hello世界123");
        assert_eq!(text_similarity("hello", "hello"), 1.0);
        assert!(text_similarity("screencuta", "screencutb") > 0.85);
        assert!(text_similarity("abc", "xyz") < 0.2);
        assert_eq!(text_similarity("", "abc"), 0.0);
        // 包含關係高分但低於完全相同
        let contain = text_similarity("hello", "helloworld");
        assert!(contain > 0.8 && contain < 1.0, "contain={contain}");
    }

    #[test]
    fn pick_text_candidate_similarity_beats_distance() {
        // 近處錯字 vs 遠處正確文字：相似權重為主，選正確文字
        let cands = vec![
            ("完全不同".to_string(), bx(100.0, 100.0)),
            ("目標文字".to_string(), bx(800.0, 400.0)),
        ];
        let (b, sim) = pick_text_candidate(&cands, "目標文字", (125.0, 125.0), 100.0).unwrap();
        assert_eq!(b.x, 800.0);
        assert_eq!(sim, 1.0);
        // 同文字兩處：位置 tie-break 選近的
        let cands2 = vec![
            ("目標文字".to_string(), bx(800.0, 400.0)),
            ("目標文字".to_string(), bx(120.0, 110.0)),
        ];
        let (b2, _) = pick_text_candidate(&cands2, "目標文字", (125.0, 125.0), 100.0).unwrap();
        assert_eq!(b2.x, 120.0);
        // 全部低於門檻回 None（跟丟）
        let cands3 = vec![("毫不相干".to_string(), bx(100.0, 100.0))];
        assert!(pick_text_candidate(&cands3, "目標文字", (125.0, 125.0), 100.0).is_none());
    }

    #[test]
    fn model_loads_and_detects_blank() {
        let rgb = vec![0u8; 640 * 360 * 3];
        let lb = Letterbox::new(640, 360);
        let dets = detect(&rgb, 640, 360, &lb);
        assert!(dets.is_empty(), "全黑影格不應偵測到臉: {dets:?}");
    }

    #[test]
    fn search_region_clamps_and_expands_with_velocity() {
        let init = FaceBox { x: 100.0, y: 100.0, width: 200.0, height: 50.0 };
        // 靜止：搜尋區含預測框且不超影格
        let (x, y, w, h) = search_region((200.0, 125.0), init, (0.0, 0.0), 8, 2560, 1440);
        assert!(x <= 100 && y <= 100 && x + w >= 300 && y + h >= 150);
        assert!(x + w <= 2560 && y + h <= 1440);
        // 外擴固定各 +100：200x50 框 -> 400x250
        assert_eq!((w, h), (400, 250), "固定外擴 +100");
        // 貼邊 clamp
        let (x, y, w, h) = search_region((30.0, 20.0), init, (0.0, 0.0), 8, 556, 864);
        assert_eq!((x, y), (0, 0));
        assert!(x + w <= 556 && y + h <= 864);
        // 固定外擴不隨速度變
        let slow = search_region((1000.0, 700.0), init, (10.0, 0.0), 8, 2560, 1440);
        let fast = search_region((1000.0, 700.0), init, (200.0, 0.0), 8, 2560, 1440);
        assert_eq!(slow, fast);
    }

    #[test]
    fn crop_and_hash_and_batch_size() {
        // 4x2 rgb24，裁 (1,0,2,2)
        let mut rgb = Vec::new();
        for i in 0..8u8 {
            rgb.extend_from_slice(&[i * 10, i * 10 + 1, i * 10 + 2]);
        }
        let img = crop_rgb_rgba(&rgb, 4, (1, 0, 2, 2));
        assert_eq!(img.dimensions(), (2, 2));
        assert_eq!(img.get_pixel(0, 0).0, [10, 11, 12, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [60, 61, 62, 255]);
        assert_eq!(frame_hash(&rgb), frame_hash(&rgb.clone()));
        let mut other = rgb.clone();
        other[0] = 99;
        assert_ne!(frame_hash(&rgb), frame_hash(&other));
        // 批次記憶體上限：4K 幀 25MB -> 至多 5 幀；小幀 -> threads*2
        assert_eq!(text_batch_size(3840 * 2160 * 3, 4), 5);
        assert_eq!(text_batch_size(556 * 864 * 3, 4), 8);
        assert_eq!(text_batch_size(2560 * 1440 * 3, 4), 8);
        // 預測移出影格外：搜尋區與裁切不得 panic（OCR 執行緒異常根因）
        let init = FaceBox { x: 100.0, y: 100.0, width: 200.0, height: 50.0 };
        let (x, y, w, h) = search_region((99999.0, 99999.0), init, (500.0, 500.0), 8, 556, 864);
        assert!(x + w <= 556 && y + h <= 864, "搜尋區超界: {x},{y},{w},{h}");
        let img = crop_rgb_rgba(&rgb, 4, (999, 999, 50, 50));
        assert_eq!(img.dimensions(), (1, 1));
        let img = crop_rgb_rgba(&rgb[..5], 4, (0, 0, 4, 2));
        assert!(img.width() >= 1 && img.height() >= 1);
    }

    #[test]
    fn first_frame_region_and_line_selection() {
        // 小框外擴至少 24x16（v0.16.1：舊 20% 對小框裁切太小 OCR 回空）
        let init = FaceBox { x: 100.0, y: 100.0, width: 80.0, height: 24.0 };
        let (x, y, w, h) = expanded_region(init, 1920, 1080, 24.0, 16.0);
        assert_eq!((x, y, w, h), (76, 84, 128, 56));
        // 貼邊夾回影格
        let edge = FaceBox { x: 0.0, y: 1070.0, width: 100.0, height: 20.0 };
        let (x, y, w, h) = expanded_region(edge, 1920, 1080, 64.0, 40.0);
        assert!(x + w <= 1920 && y + h <= 1080);
        let line = |text: &str, x: f64, y: f64| crate::ocr::OcrLine {
            text: text.into(), x, y, width: 80.0, height: 24.0, confidence: None,
        };
        // 重疊行全取、鄰行不混入
        let lines = vec![line("目標文字", 100.0, 100.0), line("鄰行", 100.0, 200.0)];
        let sel = select_first_lines(&lines, init);
        assert_eq!(sel.len(), 1);
        assert_eq!(sel[0].text, "目標文字");
        // 框略偏移無重疊：取最近行；太遠不誤認
        let lines = vec![line("偏移行", 100.0, 140.0), line("遠行", 1500.0, 900.0)];
        let sel = select_first_lines(&lines, init);
        assert_eq!(sel.len(), 1);
        assert_eq!(sel[0].text, "偏移行");
        let lines = vec![line("遠行", 1500.0, 900.0)];
        assert!(select_first_lines(&lines, init).is_empty());
    }

    /// 手動 demo：SCA_DEMO_VIDEO/FFMPEG 環境變數指向移動文字影片，
    /// 對比混合版與逐幀 OCR 版覆蓋率/耗時（cargo test -- --ignored）。
    #[test]
    #[ignore]
    fn canvas_vs_ocr_demo() {
        let video = std::env::var("SCA_DEMO_VIDEO").unwrap();
        let ffmpeg = PathBuf::from(std::env::var("SCA_FFMPEG").unwrap());
        let input = PathBuf::from(&video);
        let init = FaceBox { x: 190.0, y: 470.0, width: 580.0, height: 80.0 };
        let t0 = std::time::Instant::now();
        let det = track_text(None, &ffmpeg, &input, 0.0, 10.0, init, 1920, 1080,
            Some("繁體中文跟隨測試字幕".into()), false, 30.0, &|_, _| {}).unwrap();
        let det_ms = t0.elapsed().as_millis();
        let t0 = std::time::Instant::now();
        let ocr = track_text_ocr(None, &ffmpeg, &input, 0.0, 10.0, init, 1920, 1080,
            Some("繁體中文跟隨測試字幕".into()), false, 24.0, &|_, _| {}).unwrap();
        let ocr_ms = t0.elapsed().as_millis();
        println!("CANVAS ocr_calls={} coverage={:.2} frames={}/{} {}ms first_x={:.0} last_x={:.0}",
            det.ocr_calls, det.coverage, det.detected_frames, det.total_frames, det_ms,
            det.samples.first().map(|s| s.x).unwrap_or(0.0),
            det.samples.last().map(|s| s.x).unwrap_or(0.0));
        println!("OCR coverage={:.2} frames={}/{} {}ms first_x={:.0} last_x={:.0}",
            ocr.coverage, ocr.detected_frames, ocr.total_frames, ocr_ms,
            ocr.samples.first().map(|s| s.x).unwrap_or(0.0),
            ocr.samples.last().map(|s| s.x).unwrap_or(0.0));
        assert!(det.coverage > 0.8, "畫布覆蓋率過低");
    }

    /// 手動 demo（v0.16.1）：小字緊框首幀 probe 辨識成功＋跟隨。
    /// SCA_DEMO_VIDEO 指向 1280x720、28px 繁中文字在 (100,300) 右移影片。
    #[test]
    #[ignore]
    fn probe_small_tight_box_demo() {
        let video = std::env::var("SCA_DEMO_VIDEO").unwrap();
        let ffmpeg = PathBuf::from(std::env::var("SCA_FFMPEG").unwrap());
        let input = PathBuf::from(&video);
        // 緊貼文字的小框（舊版外擴 20% 裁切約 269x34 易回空）
        let init = FaceBox { x: 100.0, y: 300.0, width: 224.0, height: 28.0 };
        let text = probe_text(None, &ffmpeg, &input, 0.0, init, 1280, 720).unwrap();
        println!("PROBE text={text}");
        assert!(text.contains('繁') || text.contains('跟') || text.contains('測'),
            "probe 辨識異常: {text}");
        let r = track_text(None, &ffmpeg, &input, 0.0, 3.0, init, 1280, 720,
            Some(text), false, 30.0, &|_, _| {}).unwrap();
        println!("TRACK coverage={:.2} frames={}/{}", r.coverage, r.detected_frames, r.total_frames);
        assert!(r.coverage > 0.5, "跟隨覆蓋率過低");
    }

    #[test]
    fn canvas_layout_and_tile_assign() {
        // 6 格 400x100：3 欄 2 列，畫布含格間留白
        let (cols, cw, ch) = canvas_layout(6, 400, 100, CANVAS_GAP);
        assert_eq!(cols, 3);
        assert_eq!(cw, 3 * 400 + 2 * CANVAS_GAP);
        assert_eq!(ch, 2 * 100 + CANVAS_GAP);
        // 24 格寬格受邊長上限限制欄數
        let (cols24, cw24, _) = canvas_layout(24, 1000, 200, CANVAS_GAP);
        assert!(cw24 <= CANVAS_MAX_SIDE, "cw24={cw24} cols={cols24}");
        // 行中心落格判定（留白區不歸任何格）
        let tiles = vec![(0, 0, 400, 100), (432, 0, 400, 100)];
        assert_eq!(tile_index_at(200.0, 50.0, &tiles), Some(0));
        assert_eq!(tile_index_at(600.0, 50.0, &tiles), Some(1));
        assert_eq!(tile_index_at(416.0, 50.0, &tiles), None);
        // 跟隨 fps 固定 24、源 fps 低不超過源 fps
        assert_eq!(effective_track_fps(30.0), 24.0);
        assert_eq!(effective_track_fps(12.0), 12.0);
        assert_eq!(effective_track_fps(23.976), 23.976);
        assert_eq!(effective_track_fps(0.0), 24.0);
        assert_eq!(effective_track_fps(f64::NAN), 24.0);
    }


    #[test]
    fn associate_text_preserves_user_box_size() {
        // 使用者故意把框設大：跟隨只跟位置，寬高不被 OCR 行框縮小（v0.18.1）
        let init = FaceBox { x: 100.0, y: 100.0, width: 600.0, height: 160.0 };
        let base = FaceBox { x: 150.0, y: 140.0, width: 300.0, height: 40.0 };
        let lines = vec![crate::ocr::OcrLine {
            text: "目標文字".into(), x: 450.0, y: 240.0,
            width: 280.0, height: 36.0, confidence: None,
        }];
        let (b, _) = associate_text(&lines, &normalize_pattern("目標文字"), (400.0, 180.0), init, base)
            .unwrap();
        assert_eq!(b.width, 600.0);
        assert_eq!(b.height, 160.0);
        // 位置 = 行位置 + 初始相對 offset
        assert_eq!(b.x, 400.0);
        assert_eq!(b.y, 200.0);
        // 全畫面挑目標同樣保留使用者框大小
        let chosen = choose_all_targets(&lines, init, base, &normalize_pattern("目標文字"));
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].0.width, 600.0);
        assert_eq!(chosen[0].0.height, 160.0);
    }

    #[test]
    fn choose_all_targets_no_down_shift() {
        // base 為多行聯集（y=80，比主目標行 y=140 小 60）：
        // 舊版 offset=init-base 使主框下移 60px（Ken v0.18.1 回報）。
        let init = FaceBox { x: 100.0, y: 100.0, width: 600.0, height: 160.0 };
        let base = FaceBox { x: 150.0, y: 80.0, width: 300.0, height: 100.0 };
        let mk = |y: f64| crate::ocr::OcrLine {
            text: "目標文字".into(), x: 150.0, y, width: 300.0, height: 40.0, confidence: None,
        };
        let chosen = choose_all_targets(&[mk(140.0), mk(500.0)], init, base, &normalize_pattern("目標文字"));
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].0.y, 100.0, "主目標框不得下移");
        assert_eq!(chosen[0].0.x, 100.0);
        assert_eq!(chosen[1].0.y, 460.0, "第二目標相對位移一致");
    }

    /// 手動 demo（v0.18.1）：全畫面雙目標批次畫布＋大框大小不變。
    /// SCA_DEMO_VIDEO_ALL 指向 1920x1080、兩處相同繁中文字移動影片，
    /// 主框故意設大（700x160）。
    #[test]
    #[ignore]
    fn all_canvas_demo() {
        let video = std::env::var("SCA_DEMO_VIDEO_ALL").unwrap();
        let ffmpeg = PathBuf::from(std::env::var("SCA_FFMPEG").unwrap());
        let input = PathBuf::from(&video);
        let init = FaceBox { x: 140.0, y: 180.0, width: 700.0, height: 160.0 };
        let t0 = std::time::Instant::now();
        let r = track_text(None, &ffmpeg, &input, 0.0, 6.0, init, 1920, 1080,
            Some("目標文字跟隨".into()), true, 30.0, &|_, _| {}).unwrap();
        println!("ALL-CANVAS tracks={} ocr_calls={} coverage={:.2} {}ms",
            r.tracks.len(), r.ocr_calls, r.coverage, t0.elapsed().as_millis());
        for (i, tr) in r.tracks.iter().enumerate() {
            let first = tr.samples.first().unwrap();
            let last = tr.samples.last().unwrap();
            println!(" track{i} coverage={:.2} first=({:.0},{:.0},{:.0}x{:.0}) last=({:.0},{:.0},{:.0}x{:.0})",
                tr.coverage, first.x, first.y, first.width, first.height,
                last.x, last.y, last.width, last.height);
            assert_eq!(first.width, 700.0, "框寬被改");
            assert_eq!(last.height, 160.0, "框高被改");
        }
        assert!(r.tracks.len() >= 2, "雙目標未都跟到");
        assert!(r.coverage > 0.8, "覆蓋率過低");
    }

    /// 手動 demo（v0.20.0）：SCA_DEMO_FACE/SCA_DEMO_OBJECT 指向
    /// 1280x720 移動小臉/縮放+遮擋物件影片，印覆蓋率與耗時
    /// （cargo test --release -- --ignored track_demo）。
    #[test]
    #[ignore]
    fn track_demo() {
        let ffmpeg = PathBuf::from(std::env::var("SCA_FFMPEG").unwrap());
        if let Ok(video) = std::env::var("SCA_DEMO_FACE") {
            let init = FaceBox { x: 135.0, y: 271.0, width: 119.0, height: 157.0 };
            let t0 = std::time::Instant::now();
            let r = track_face(&ffmpeg, &PathBuf::from(video), 0.0, 6.0, init,
                1280, 720, 30.0, &|_, _| {}).unwrap();
            println!("FACE coverage={:.3} frames={}/{} lost={} {}ms first_x={:.0} last_x={:.0}",
                r.coverage, r.detected_frames, r.total_frames, r.lost.len(),
                t0.elapsed().as_millis(),
                r.samples.first().map(|s| s.x).unwrap_or(0.0),
                r.samples.last().map(|s| s.x).unwrap_or(0.0));
            assert!(r.coverage > 0.9);
        }
        if let Ok(video) = std::env::var("SCA_DEMO_OBJECT") {
            let init = FaceBox { x: 150.0, y: 280.0, width: 160.0, height: 120.0 };
            let t0 = std::time::Instant::now();
            let r = track_object(&ffmpeg, &PathBuf::from(video), 0.0, 6.0, init,
                1280, 720, 30.0, &|_, _| {}).unwrap();
            let last = r.samples.last().unwrap();
            println!("OBJECT coverage={:.3} frames={}/{} lost={} {}ms last=({:.0},{:.0},{:.0}x{:.0})",
                r.coverage, r.detected_frames, r.total_frames, r.lost.len(),
                t0.elapsed().as_millis(), last.x, last.y, last.width, last.height);
            // 遮擋 1 秒跟丟、之後擴大搜尋找回；框隨縮放變大
            assert!(r.coverage > 0.75 && r.coverage < 0.95);
            assert!(last.width > 190.0, "框未隨縮放變大: {}", last.width);
        }
    }

    #[test]
    fn face_canvas_tile_and_batch_by_face_size() {
        // 小臉 20px：裁切下限 96，少拼格換放大（2 欄=4 格/批），
        // letterbox 後模型內臉 = 20*640/(2*96+16) ≈ 61px >> 整幀 20px
        let small = FaceBox { x: 0.0, y: 0.0, width: 20.0, height: 20.0 };
        let (tw, th) = face_tile_size(small, 640, 360);
        assert_eq!((tw, th), (96, 96));
        assert_eq!(face_canvas_batch(small, tw, th), 4);
        // 中臉 60px：裁切 180，3 欄=9 格/批
        let mid = FaceBox { x: 0.0, y: 0.0, width: 60.0, height: 60.0 };
        let (tw, th) = face_tile_size(mid, 640, 360);
        assert_eq!((tw, th), (180, 180));
        assert_eq!(face_canvas_batch(mid, tw, th), 9);
        // 裁切區夾回影格
        let r = face_tile_region((10.0, 350.0), 180, 180, 640, 360);
        assert_eq!(r, (0, 180, 180, 180));
        // 最近預測關聯 + gate
        let dets = vec![bx(100.0, 100.0), bx(500.0, 100.0)];
        assert_eq!(nearest_face(&dets, (130.0, 125.0), 100.0).unwrap().x, 100.0);
        assert!(nearest_face(&dets, (300.0, 125.0), 50.0).is_none());
    }

    #[test]
    fn object_multiscale_and_recovery_radius() {
        // 物件放大 1.21 倍（兩檔 1.1）：三尺度中 1.1 模板分數最高
        let (w, h) = (96usize, 72usize);
        let mut seed = 777u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            ((seed >> 16) % 200) as f32 + 30.0
        };
        let patch: Vec<f32> = (0..20 * 16).map(|_| rnd()).collect();
        // 放大版貼到影格 (40,30)，尺寸 24x19（約 1.2 倍）
        let big = resample_gray(&patch, 20, 16, 24, 19);
        let mut frame = vec![20f32; w * h];
        for y in 0..19 {
            for x in 0..24 {
                frame[(30 + y) * w + 40 + x] = big[y * 24 + x];
            }
        }
        let integral = Integral::new(&frame, w, h);
        let mut scores = Vec::new();
        for rel in OBJECT_SCALES {
            let nw = (20.0 * rel).round() as usize;
            let nh = (16.0 * rel).round() as usize;
            let tpl = Template::new(resample_gray(&patch, 20, 16, nw, nh), nw, nh).unwrap();
            let (_, _, s) = tpl
                .search_integral(&frame, w, h, &integral, (42, 32), 10, 2)
                .unwrap();
            scores.push(s);
        }
        assert!(scores[2] > scores[1], "1.1 檔應勝 1.0：{scores:?}");
        assert!(scores[2] > OBJECT_SCORE_THRESHOLD);
        // 搜尋半徑：正常小窗、跟丟倍增至全幀
        assert_eq!(object_search_radius(30.0, 0, 480, 270), 18);
        assert_eq!(object_search_radius(30.0, 1, 480, 270), 36);
        assert_eq!(object_search_radius(30.0, 3, 480, 270), 144);
        assert_eq!(object_search_radius(30.0, 9, 480, 270), 480);
    }

    #[test]
    fn wildcard_pattern_matching() {
        let m = |pat: &str, txt: &str| {
            wildcard_match(
                &normalize_pattern(pat).chars().collect::<Vec<_>>(),
                &normalize_text(txt).chars().collect::<Vec<_>>(),
            )
        };
        assert!(m("目標*", "目標文字123"));
        assert!(m("*文字", "目標文字"));
        assert!(m("目?文字", "目標文字"));
        assert!(m("*", "任何文字"));
        assert!(m("Hello*", "hello world"));
        assert!(!m("目?文字", "目文字"));
        assert!(!m("目標*", "目錄文字"));
        assert!(!m("????", "目標文字123"));
        // 相似度：萬用完全匹配 1.0，未匹配退回字面相似
        assert_eq!(pattern_similarity("目標文字123", &normalize_pattern("目標*")), 1.0);
        assert!(pattern_similarity("目標文子", &normalize_pattern("目標文字")) > 0.7);
        // 候選挑選支援萬用樣式
        let cands = vec![
            ("其他內容".to_string(), bx(100.0, 100.0)),
            ("字幕第3集".to_string(), bx(800.0, 400.0)),
        ];
        let (b, sim) =
            pick_text_candidate(&cands, &normalize_pattern("字幕第?集"), (125.0, 125.0), 100.0)
                .unwrap();
        assert_eq!(b.x, 800.0);
        assert_eq!(sim, 1.0);
    }

}
