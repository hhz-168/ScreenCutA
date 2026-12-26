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
pub const SAMPLE_FPS: f64 = 6.0;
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

/// 移動平均平滑（x/y/width/height，window 5；跟丟保持段不平滑進去）。
fn smooth(samples: &mut [(FaceBox, bool)]) {
    let src: Vec<FaceBox> = samples.iter().map(|s| s.0).collect();
    let n = src.len();
    for i in 0..n {
        if !samples[i].1 {
            continue;
        }
        let (mut x, mut y, mut w, mut h, mut cnt) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for j in i.saturating_sub(2)..=(i + 2).min(n - 1) {
            if samples[j].1 {
                x += src[j].x;
                y += src[j].y;
                w += src[j].width;
                h += src[j].height;
                cnt += 1.0;
            }
        }
        if cnt > 0.0 {
            samples[i].0 = FaceBox {
                x: x / cnt,
                y: y / cnt,
                width: w / cnt,
                height: h / cnt,
            };
        }
    }
}

/// 分析影片區間的人臉軌道。initial 為來源解析度座標的初始框
/// （使用者框住目標的位置）；回傳 samples 同為來源座標。
/// on_progress(done, total) 供 UI 進度；取消經 request_cancel。
#[allow(clippy::too_many_arguments)]
pub fn track_face(
    ffmpeg: &PathBuf,
    input: &PathBuf,
    start: f64,
    end: f64,
    initial: FaceBox,
    video_w: u32,
    video_h: u32,
    on_progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<FaceTrackResult, String> {
    if !(end > start) || end - start > MAX_INTERVAL_SECS {
        return Err("跟隨區間不合法（太長或起訖錯誤）".into());
    }
    if video_w == 0 || video_h == 0 {
        return Err("影片尺寸未知".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    // 分析影格尺寸：寬縮到 640（不放大），高依比例取偶數
    let fw = ANALYSIS_WIDTH.min(video_w);
    let fh = (((video_h as f64 * fw as f64 / video_w as f64) / 2.0).round() * 2.0)
        .clamp(2.0, 4096.0) as u32;
    let total = (((end - start) * SAMPLE_FPS).ceil() as usize).max(1);
    let args: Vec<String> = [
        "-v", "error",
        "-ss", &format!("{start:.3}"),
        "-to", &format!("{end:.3}"),
        "-i", &input.to_string_lossy(),
        "-vf", &format!("fps={SAMPLE_FPS},scale={fw}:{fh}"),
        "-f", "rawvideo",
        "-pix_fmt", "rgb24",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut child = util::hidden_command(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("無法執行 ffmpeg：{e}"))?;
    let mut stdout = child.stdout.take().ok_or("ffmpeg stdout 不可用")?;
    let frame_bytes = (fw * fh * 3) as usize;
    let lb = Letterbox::new(fw, fh);
    // 初始框換到分析影格座標
    let sx = fw as f64 / video_w as f64;
    let sy = fh as f64 / video_h as f64;
    let initial_frame = FaceBox {
        x: initial.x * sx,
        y: initial.y * sy,
        width: initial.width * sx,
        height: initial.height * sy,
    };

    // 串流讀幀、分批平行偵測（每執行緒一份模型），避免整段影格進記憶體
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let done = AtomicUsize::new(0);
    let mut detections: Vec<Vec<FaceBox>> = Vec::new();
    let batch_size = threads * 6;
    let mut frame_index = 0usize;
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("已取消自動跟隨".into());
        }
        let mut batch: Vec<Vec<u8>> = Vec::new();
        while batch.len() < batch_size {
            let mut buf = vec![0u8; frame_bytes];
            match stdout.read_exact(&mut buf) {
                Ok(()) => batch.push(buf),
                Err(_) => break,
            }
        }
        if batch.is_empty() {
            break;
        }
        let batch_len = batch.len();
        let chunk = batch_len.div_ceil(threads);
        let results: Vec<Vec<Vec<FaceBox>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .chunks(chunk)
                .map(|frames| {
                    let done = &done;
                    scope.spawn(move || {
                        frames
                            .iter()
                            .map(|rgb| {
                                let dets = detect(rgb, fw, fh, &lb);
                                let d = done.fetch_add(1, Ordering::SeqCst) + 1;
                                on_progress(d.min(total), total);
                                dets
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for part in results {
            detections.extend(part);
        }
        frame_index += batch_len;
        if batch_len < batch_size {
            break;
        }
        let _ = frame_index;
    }
    let _ = child.wait();
    if detections.is_empty() {
        return Err("抽不到影格，無法自動跟隨".into());
    }
    let total_frames = detections.len();
    let mut tracked = associate(&detections, initial_frame);
    let detected_frames = tracked.iter().filter(|(_, hit)| *hit).count();
    smooth(&mut tracked);
    // 回來源座標 + 跟丟區段
    let mut samples = Vec::with_capacity(total_frames);
    let mut lost: Vec<LostRange> = Vec::new();
    let mut lost_start: Option<f64> = None;
    for (i, (b, hit)) in tracked.iter().enumerate() {
        let t = start + i as f64 / SAMPLE_FPS;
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
    on_progress(total_frames, total_frames);
    Ok(FaceTrackResult {
        samples,
        lost,
        coverage: detected_frames as f64 / total_frames as f64,
        total_frames,
        detected_frames,
    })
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
    fn model_loads_and_detects_blank() {
        let rgb = vec![0u8; 640 * 360 * 3];
        let lb = Letterbox::new(640, 360);
        let dets = detect(&rgb, 640, 360, &lb);
        assert!(dets.is_empty(), "全黑影格不應偵測到臉: {dets:?}");
    }
}
