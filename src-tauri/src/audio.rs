//! 錄製音訊擷取：系統音訊（Windows WASAPI loopback）與麥克風，
//! 經 cpal 擷取、重採樣 48kHz 立體聲混音，寫入暫存 WAV，
//! 錄製停止時由 record.rs 以 ffmpeg mux 成 AAC 音軌。
//!
//! 平台能力（誠實降級，不假裝可用）：
//! - Windows：系統音訊 = 預設輸出裝置 loopback；麥克風 = 預設輸入裝置。
//! - macOS：系統音訊需 ScreenCaptureKit（本版未實作）→ 明示降級；
//!   麥克風走 cpal（首次使用系統跳 TCC 權限詢問）。
//! - Linux：嘗試輸出裝置 loopback（PulseAudio/PipeWire monitor 視
//!   ALSA 設定而定），失敗明示降級；麥克風走 cpal。
//! 任一來源失敗只降級該來源並回報 warning，不中斷錄影。
//!
//! 同步：混音執行緒以「扣除暫停的主動時長」為時鐘寫 WAV，
//! 來源無資料（系統靜音時 loopback 不供幀）以靜音補齊，
//! 暫停期間 callback 丟棄資料、時鐘停走，與影像真暫停一致。

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub const SAMPLE_RATE: u32 = 48_000;

/// 音量表 peak（f32 bits 存 AtomicU32）：callback 更新、UI 輪詢讀取。
pub type LevelMeter = Arc<AtomicU32>;

pub fn new_level_meter() -> LevelMeter {
    Arc::new(AtomicU32::new(0))
}

pub fn read_level(meter: &LevelMeter) -> f32 {
    f32::from_bits(meter.load(Ordering::Relaxed)).clamp(0.0, 1.0)
}

fn update_level(meter: &LevelMeter, peak: f32) {
    // 快速上升、緩慢衰減，避免音量表閃爍歸零
    let prev = read_level(meter);
    let next = peak.max(prev * 0.72).clamp(0.0, 1.0);
    meter.store(next.to_bits(), Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioMode {
    None,
    System,
    Microphone,
    Both,
}

impl AudioMode {
    pub fn parse(s: &str) -> AudioMode {
        match s {
            "none" => AudioMode::None,
            "microphone" => AudioMode::Microphone,
            "both" => AudioMode::Both,
            // 未知值（含舊設定缺欄位補的預設）一律系統音訊
            _ => AudioMode::System,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AudioMode::None => "none",
            AudioMode::System => "system",
            AudioMode::Microphone => "microphone",
            AudioMode::Both => "both",
        }
    }

    fn wants_system(&self) -> bool {
        matches!(self, AudioMode::System | AudioMode::Both)
    }

    fn wants_mic(&self) -> bool {
        matches!(self, AudioMode::Microphone | AudioMode::Both)
    }
}

pub fn normalize_audio_mode(s: &str) -> &'static str {
    match s {
        "none" | "system" | "microphone" | "both" => match s {
            "none" => "none",
            "microphone" => "microphone",
            "both" => "both",
            _ => "system",
        },
        _ => "system",
    }
}

/// 線性重採樣器（立體聲 f32 frames → 48kHz），跨 chunk 保留相位。
struct Resampler {
    ratio: f64, // 輸入幀 / 輸出幀
    pos: f64,   // 在目前輸入緩衝中的讀取位置
    prev: [f32; 2],
    have_prev: bool,
}

impl Resampler {
    fn new(in_rate: u32) -> Self {
        Self {
            ratio: in_rate as f64 / SAMPLE_RATE as f64,
            pos: 0.0,
            prev: [0.0, 0.0],
            have_prev: false,
        }
    }

    fn process(&mut self, frames: &[[f32; 2]], out: &mut Vec<f32>) {
        if frames.is_empty() {
            return;
        }
        if (self.ratio - 1.0).abs() < 1e-9 {
            for f in frames {
                out.push(f[0]);
                out.push(f[1]);
            }
            self.prev = *frames.last().unwrap();
            self.have_prev = true;
            return;
        }
        // 把 prev 當作 index -1 的幀，pos 以目前緩衝 index 計
        let get = |i: i64| -> [f32; 2] {
            if i < 0 {
                if self.have_prev {
                    self.prev
                } else {
                    frames[0]
                }
            } else if (i as usize) < frames.len() {
                frames[i as usize]
            } else {
                *frames.last().unwrap()
            }
        };
        while self.pos < frames.len() as f64 {
            let i = self.pos.floor() as i64;
            let frac = (self.pos - i as f64) as f32;
            let a = get(i);
            let b = get(i + 1);
            out.push(a[0] + (b[0] - a[0]) * frac);
            out.push(a[1] + (b[1] - a[1]) * frac);
            self.pos += self.ratio;
        }
        self.pos -= frames.len() as f64;
        self.prev = *frames.last().unwrap();
        self.have_prev = true;
    }
}

/// 多聲道交錯取樣 → 立體聲 frames。
fn to_stereo_frames<T: cpal::Sample>(data: &[T], channels: usize) -> Vec<[f32; 2]>
where
    f32: cpal::FromSample<T>,
{
    let channels = channels.max(1);
    data.chunks_exact(channels)
        .map(|frame| {
            let l = frame[0].to_sample::<f32>();
            let r = if channels > 1 {
                frame[1].to_sample::<f32>()
            } else {
                l
            };
            [l, r]
        })
        .collect()
}

fn build_source_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    source_idx: usize,
    tx: std::sync::mpsc::Sender<(usize, Vec<f32>)>,
    pause_flag: Arc<AtomicBool>,
    level: LevelMeter,
) -> Result<cpal::Stream, String> {
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let channels = config.channels as usize;
    let in_rate = config.sample_rate.0;
    let err_fn = |e| eprintln!("[ScreenCutA] 音訊擷取錯誤：{e}");

    macro_rules! build {
        ($t:ty) => {{
            let tx = tx.clone();
            let pause = pause_flag.clone();
            let level = level.clone();
            let mut resampler = Resampler::new(in_rate);
            device
                .build_input_stream(
                    &config,
                    move |data: &[$t], _| {
                        if pause.load(Ordering::SeqCst) {
                            return;
                        }
                        let frames = to_stereo_frames::<$t>(data, channels);
                        let peak = frames
                            .iter()
                            .fold(0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
                        update_level(&level, peak);
                        let mut out = Vec::with_capacity(frames.len() * 2);
                        resampler.process(&frames, &mut out);
                        if !out.is_empty() {
                            let _ = tx.send((source_idx, out));
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| e.to_string())?
        }};
    }

    let stream = match sample_format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::U16 => build!(u16),
        other => return Err(format!("不支援的取樣格式 {other:?}")),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

pub struct AudioCapture {
    /// 持有 cpal Stream 的專屬執行緒（Stream 非 Send，不能跨執行緒移動）：
    /// 送出停止訊號後該執行緒 drop streams 並結束。
    owner_stop: Option<std::sync::mpsc::Sender<()>>,
    owner_thread: Option<std::thread::JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
    final_frames: Arc<Mutex<Option<u64>>>,
    mixer: Option<std::thread::JoinHandle<()>>,
    pub wav_path: PathBuf,
    pub level: LevelMeter,
    /// 實際生效模式（降級後）
    pub effective_mode: AudioMode,
    pub warning: Option<String>,
}

impl AudioCapture {
    /// 依模式啟動擷取。回傳 None 表示無任何來源可用（warning 說明原因），
    /// 呼叫端應降級為無聲錄影而非失敗。
    pub fn start(
        mode: AudioMode,
        wav_path: PathBuf,
        pause_flag: Arc<AtomicBool>,
        level: LevelMeter,
    ) -> (Option<AudioCapture>, Option<String>) {
        if mode == AudioMode::None {
            return (None, None);
        }
        let (tx, rx) = std::sync::mpsc::channel::<(usize, Vec<f32>)>();
        // cpal Stream 非 Send：裝置啟動與持有都在專屬 owner 執行緒，
        // 啟動結果經 channel 回報，停止訊號到達後 drop streams 結束。
        let (report_tx, report_rx) =
            std::sync::mpsc::channel::<(bool, bool, usize, Vec<String>)>();
        let (owner_stop_tx, owner_stop_rx) = std::sync::mpsc::channel::<()>();
        let owner_thread = {
            let tx = tx.clone();
            let pause_flag = pause_flag.clone();
            let level = level.clone();
            std::thread::spawn(move || {
                let host = cpal::default_host();
                let mut streams: Vec<cpal::Stream> = Vec::new();
                let mut warnings: Vec<String> = Vec::new();
                let mut got_system = false;
                let mut got_mic = false;
                let mut source_count = 0usize;

                if mode.wants_system() {
                    #[cfg(target_os = "macos")]
                    {
                        warnings.push(
                            "macOS 系統音訊需 ScreenCaptureKit，本版未支援，已降級（僅麥克風/無聲）"
                                .to_string(),
                        );
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        match host.default_output_device() {
                            Some(device) => match device.default_output_config() {
                                Ok(supported) => match build_source_stream(
                                    &device,
                                    supported,
                                    source_count,
                                    tx.clone(),
                                    pause_flag.clone(),
                                    level.clone(),
                                ) {
                                    Ok(stream) => {
                                        streams.push(stream);
                                        got_system = true;
                                        source_count += 1;
                                    }
                                    Err(e) => warnings
                                        .push(format!("系統音訊擷取失敗，已降級：{e}")),
                                },
                                Err(e) => warnings
                                    .push(format!("系統音訊裝置不可用，已降級：{e}")),
                            },
                            None => {
                                warnings.push("找不到系統音訊輸出裝置，已降級".to_string())
                            }
                        }
                    }
                }

                if mode.wants_mic() {
                    match host.default_input_device() {
                        Some(device) => match device.default_input_config() {
                            Ok(supported) => match build_source_stream(
                                &device,
                                supported,
                                source_count,
                                tx.clone(),
                                pause_flag.clone(),
                                level.clone(),
                            ) {
                                Ok(stream) => {
                                    streams.push(stream);
                                    got_mic = true;
                                    source_count += 1;
                                }
                                Err(e) => warnings
                                    .push(format!("麥克風擷取失敗，已降級：{e}")),
                            },
                            Err(e) => {
                                warnings.push(format!("麥克風不可用，已降級：{e}"))
                            }
                        },
                        None => warnings.push("找不到麥克風裝置，已降級".to_string()),
                    }
                }

                let _ = report_tx.send((got_system, got_mic, source_count, warnings));
                if !streams.is_empty() {
                    let _ = owner_stop_rx.recv();
                }
                drop(streams);
            })
        };

        let (got_system, got_mic, source_count, warnings) =
            report_rx.recv().unwrap_or((false, false, 0, vec!["音訊擷取啟動失敗，已降級".into()]));
        let warning = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("；"))
        };
        if source_count == 0 {
            let _ = owner_thread.join();
            return (None, warning);
        }

        let effective_mode = match (got_system, got_mic) {
            (true, true) => AudioMode::Both,
            (true, false) => AudioMode::System,
            (false, true) => AudioMode::Microphone,
            (false, false) => AudioMode::None,
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let final_frames: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let mixer = {
            let stop = stop_flag.clone();
            let final_frames = final_frames.clone();
            let pause = pause_flag.clone();
            let path = wav_path.clone();
            std::thread::spawn(move || {
                mixer_thread(rx, source_count, path, pause, stop, final_frames);
            })
        };

        (
            Some(AudioCapture {
                owner_stop: Some(owner_stop_tx),
                owner_thread: Some(owner_thread),
                stop_flag,
                final_frames,
                mixer: Some(mixer),
                wav_path,
                level,
                effective_mode,
                warning: warning.clone(),
            }),
            warning,
        )
    }

    /// 停止擷取並把 WAV 補齊/裁切到 duration_secs，回傳 WAV 路徑。
    pub fn finish(mut self, duration_secs: f64) -> Option<PathBuf> {
        let frames = (duration_secs.max(0.0) * SAMPLE_RATE as f64).round() as u64;
        *self
            .final_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(frames);
        self.stop_flag.store(true, Ordering::SeqCst);
        // 通知持有 stream 的執行緒停止擷取，再等混音執行緒收尾
        if let Some(tx) = self.owner_stop.take() {
            let _ = tx.send(());
        }
        if let Some(owner) = self.owner_thread.take() {
            let _ = owner.join();
        }
        if let Some(mixer) = self.mixer.take() {
            let _ = mixer.join();
        }
        if self.wav_path.exists() {
            Some(self.wav_path.clone())
        } else {
            None
        }
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

/// 待命音量監測：錄前確認麥克風/系統音訊有沒有聲音。
/// 只更新 level，不寫檔；drop 即停止串流。
pub struct LevelMonitor {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub level: LevelMeter,
}

impl LevelMonitor {
    pub fn start(mode: AudioMode) -> LevelMonitor {
        let level = new_level_meter();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let thread = {
            let level = level.clone();
            std::thread::spawn(move || {
                if mode == AudioMode::None {
                    let _ = stop_rx.recv();
                    return;
                }
                let (tx, _rx) = std::sync::mpsc::channel::<(usize, Vec<f32>)>();
                let pause = Arc::new(AtomicBool::new(false));
                let host = cpal::default_host();
                let mut streams: Vec<cpal::Stream> = Vec::new();
                if mode.wants_system() {
                    #[cfg(not(target_os = "macos"))]
                    if let Some(device) = host.default_output_device() {
                        if let Ok(supported) = device.default_output_config() {
                            if let Ok(stream) = build_source_stream(
                                &device, supported, 0, tx.clone(), pause.clone(), level.clone(),
                            ) {
                                streams.push(stream);
                            }
                        }
                    }
                }
                if mode.wants_mic() {
                    if let Some(device) = host.default_input_device() {
                        if let Ok(supported) = device.default_input_config() {
                            if let Ok(stream) = build_source_stream(
                                &device, supported, 1, tx.clone(), pause.clone(), level.clone(),
                            ) {
                                streams.push(stream);
                            }
                        }
                    }
                }
                let _ = stop_rx.recv();
                drop(streams);
            })
        };
        LevelMonitor { stop: Some(stop_tx), thread: Some(thread), level }
    }
}

impl Drop for LevelMonitor {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// 混音 + WAV 寫入：以扣除暫停的主動時長為時鐘，缺資料補靜音。
fn mixer_thread(
    rx: std::sync::mpsc::Receiver<(usize, Vec<f32>)>,
    source_count: usize,
    wav_path: PathBuf,
    pause_flag: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    final_frames: Arc<Mutex<Option<u64>>>,
) {
    let mut file = match std::fs::File::create(&wav_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[ScreenCutA] 無法建立音訊暫存檔：{e}");
            return;
        }
    };
    // WAV header 佔位（44 bytes），收尾回填
    if file.write_all(&[0u8; 44]).is_err() {
        return;
    }

    let mut buffers: Vec<VecDeque<f32>> = (0..source_count).map(|_| VecDeque::new()).collect();
    let started = Instant::now();
    let mut paused_total = Duration::ZERO;
    let mut pause_started: Option<Instant> = None;
    let mut written_frames: u64 = 0;
    let mut channel_open = true;

    loop {
        // 收資料（短等，避免忙迴圈）
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok((idx, samples)) => {
                if idx < buffers.len() {
                    buffers[idx].extend(samples);
                }
                while let Ok((idx, samples)) = rx.try_recv() {
                    if idx < buffers.len() {
                        buffers[idx].extend(samples);
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                channel_open = false;
            }
        }

        // 主動時鐘（扣除暫停）
        let paused = pause_flag.load(Ordering::SeqCst);
        match (paused, pause_started) {
            (true, None) => pause_started = Some(Instant::now()),
            (false, Some(since)) => {
                paused_total += since.elapsed();
                pause_started = None;
            }
            _ => {}
        }
        let mut paused_dur = paused_total;
        if let Some(since) = pause_started {
            paused_dur += since.elapsed();
        }
        let active_secs = (started.elapsed().saturating_sub(paused_dur)).as_secs_f64();

        let stopping = stop_flag.load(Ordering::SeqCst);
        let final_target = *final_frames.lock().unwrap_or_else(|e| e.into_inner());
        let target_frames = if stopping {
            final_target.unwrap_or(written_frames)
        } else {
            (active_secs * SAMPLE_RATE as f64) as u64
        };

        if target_frames > written_frames {
            let mut chunk: Vec<u8> = Vec::with_capacity(8192);
            while written_frames < target_frames {
                let mut l = 0f32;
                let mut r = 0f32;
                for buf in buffers.iter_mut() {
                    if let Some(v) = buf.pop_front() {
                        l += v;
                    }
                    if let Some(v) = buf.pop_front() {
                        r += v;
                    }
                }
                // 混音防削波：tanh 軟限幅
                let li = (l.tanh().clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                let ri = (r.tanh().clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                chunk.extend_from_slice(&li.to_le_bytes());
                chunk.extend_from_slice(&ri.to_le_bytes());
                written_frames += 1;
                if chunk.len() >= 64 * 1024 {
                    if file.write_all(&chunk).is_err() {
                        return;
                    }
                    chunk.clear();
                }
            }
            if !chunk.is_empty() && file.write_all(&chunk).is_err() {
                return;
            }
        }

        if stopping && !channel_open {
            break;
        }
        if stopping && final_target.is_some() && written_frames >= target_frames {
            // 已寫到最終長度；等 channel 斷開或直接收尾（stream 已停）
            break;
        }
    }

    // 回填 WAV header
    use std::io::{Seek, SeekFrom};
    let data_bytes = (written_frames * 4) as u32;
    let header = wav_header(data_bytes);
    if file.seek(SeekFrom::Start(0)).is_ok() {
        let _ = file.write_all(&header);
    }
    let _ = file.flush();
}

fn wav_header(data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&2u16.to_le_bytes()); // stereo
    h[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(SAMPLE_RATE * 4).to_le_bytes());
    h[32..34].copy_from_slice(&4u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_mode_parse_and_normalize() {
        assert_eq!(AudioMode::parse("none"), AudioMode::None);
        assert_eq!(AudioMode::parse("system"), AudioMode::System);
        assert_eq!(AudioMode::parse("microphone"), AudioMode::Microphone);
        assert_eq!(AudioMode::parse("both"), AudioMode::Both);
        assert_eq!(AudioMode::parse("bogus"), AudioMode::System);
        assert_eq!(normalize_audio_mode("both"), "both");
        assert_eq!(normalize_audio_mode(""), "system");
    }

    #[test]
    fn resampler_44100_to_48000_frame_count() {
        let mut r = Resampler::new(44_100);
        let frames: Vec<[f32; 2]> = (0..44_100).map(|_| [0.5, -0.5]).collect();
        let mut out = Vec::new();
        r.process(&frames, &mut out);
        let out_frames = out.len() / 2;
        assert!((out_frames as i64 - 48_000).abs() <= 2, "out_frames={out_frames}");
        assert!(out.iter().all(|v| v.abs() <= 0.5001));
    }

    #[test]
    fn resampler_same_rate_passthrough() {
        let mut r = Resampler::new(48_000);
        let frames = vec![[0.1, 0.2], [0.3, 0.4]];
        let mut out = Vec::new();
        r.process(&frames, &mut out);
        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn wav_header_shape() {
        let h = wav_header(48000 * 4);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(&h[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(h[24..28].try_into().unwrap()), 48_000);
        assert_eq!(
            u32::from_le_bytes(h[40..44].try_into().unwrap()),
            48_000 * 4
        );
    }
}
