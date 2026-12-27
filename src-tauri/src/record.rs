//! 螢幕錄製：xcap video_recorder 供幀（Win DXGI / mac ScreenCaptureKit /
//! Linux X11+PipeWire），raw RGBA 經 stdin 餵 ffmpeg 編碼 MP4。
//!
//! S1：ffmpeg 以 -nostats -loglevel error 啟動，stderr 由 drain 執行緒持續
//! 讀取（只保留尾段），不會因管線塞滿死結；stop 有 timeout，逾時 kill。
//! S2：先等第一幀，以其實際像素尺寸決定 ffmpeg 輸入尺寸（Retina /
//! fractional scale 正確）；後端若忽略區域回整螢幕幀，則裁切到選取區域。
//! 真暫停：暫停期間不寫幀，恢復後接續，影片時長與計時一致。
//! 靜態畫面時後端可能不供幀，寫入執行緒以固定 fps 重複最後一幀維持時長。

use serde::Serialize;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::{self, AudioCapture, AudioMode, LevelMeter};
use crate::capture;
use crate::ffmpeg;
use crate::util;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatus {
    pub recording: bool,
    pub paused: bool,
    pub elapsed_secs: f64,
    pub output_path: Option<String>,
    /// 實際生效的音訊模式（降級後）：none | system | microphone | both
    pub audio_mode: String,
    /// 音訊降級警告（無則 None）
    pub audio_warning: Option<String>,
    /// 即時音量 peak 0..1（音量表）
    pub audio_level: f32,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct RecorderHandle {
    stop_flag: Arc<AtomicBool>,
    pause_flag: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    started_at: Instant,
    paused_total: Arc<Mutex<Duration>>,
    pause_started: Arc<Mutex<Option<Instant>>>,
    output_path: PathBuf,
    audio_mode: AudioMode,
    audio_warning: Option<String>,
    level: LevelMeter,
    child: Arc<Mutex<Option<Child>>>,
    result_rx: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RecorderHandle {
    pub fn status(&self) -> RecordingStatus {
        let paused = self.pause_flag.load(Ordering::SeqCst);
        let mut paused_dur = *lock(&self.paused_total);
        if let Some(since) = *lock(&self.pause_started) {
            paused_dur += since.elapsed();
        }
        RecordingStatus {
            recording: !self.finished.load(Ordering::SeqCst),
            paused,
            elapsed_secs: util::active_elapsed_secs(
                self.started_at.elapsed().as_secs_f64(),
                paused_dur.as_secs_f64(),
                0.0,
            ),
            output_path: Some(self.output_path.to_string_lossy().into_owned()),
            audio_mode: self.audio_mode.as_str().to_string(),
            audio_warning: self.audio_warning.clone(),
            audio_level: audio::read_level(&self.level),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn output_path(&self) -> &PathBuf {
        &self.output_path
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), String> {
        if self.is_finished() {
            return Err(lock(&self.error)
                .clone()
                .unwrap_or_else(|| "錄製已結束".to_string()));
        }
        let was = self.pause_flag.swap(paused, Ordering::SeqCst);
        if paused && !was {
            *lock(&self.pause_started) = Some(Instant::now());
        } else if !paused && was {
            if let Some(since) = lock(&self.pause_started).take() {
                *lock(&self.paused_total) += since.elapsed();
            }
        }
        Ok(())
    }

    /// 停止並等 ffmpeg 封裝 MP4。寫入執行緒卡住時逾時 kill ffmpeg，
    /// 不會無限等待（S1/S5）。
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.stop_flag.store(true, Ordering::SeqCst);
        // 暫停中停止也要能收尾：解除暫停旗標讓寫入執行緒走完流程
        self.pause_flag.store(false, Ordering::SeqCst);
        let result = match self.result_rx.take() {
            Some(rx) => match rx.recv_timeout(Duration::from_secs(15)) {
                Ok(r) => r,
                Err(_) => {
                    // 執行緒卡住（例如 stdin write 阻塞）：kill ffmpeg 解開
                    if let Some(child) = lock(&self.child).as_mut() {
                        let _ = child.kill();
                    }
                    match rx.recv_timeout(Duration::from_secs(5)) {
                        Ok(r) => r,
                        Err(_) => Err("停止錄製逾時，ffmpeg 已強制結束，檔案可能不完整".into()),
                    }
                }
            },
            None => Ok(()),
        };
        if let Some(thread) = self.thread.take() {
            // 執行緒已送出結果就應該很快結束；卡住時 detach，不阻塞呼叫端
            if self.finished.load(Ordering::SeqCst) {
                let _ = thread.join();
            }
        }
        result?;
        Ok(self.output_path.clone())
    }
}

impl Drop for RecorderHandle {
    fn drop(&mut self) {
        // S5：handle 被丟棄（狀態機異常路徑）時通知執行緒收尾，不留孤兒錄製
        self.stop_flag.store(true, Ordering::SeqCst);
        self.pause_flag.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub struct RecordTarget {
    pub monitor_id: Option<u32>,
    /// 實體像素區域（相對該螢幕左上角）；None = 全螢幕
    pub region: Option<util::PhysicalRect>,
    /// 螢幕 scale factor（macOS 換算 CaptureRegion point 用）
    pub scale_factor: f64,
    /// 螢幕左上角全域實體座標（放大鏡游標換算用）
    pub monitor_origin: (f64, f64),
}

/// 放大鏡共享狀態（熱鍵切換、游標位置由 lib poller 更新）。
/// 錄製執行緒把鏡片合成進幀（取自擷取幀裁切放大，無回授遞迴）；
/// 預覽鏡片視窗 content_protected 不入鏡，內容由幀裁切餵送。
pub struct MagnifierShared {
    pub enabled: AtomicBool,
    pub zoom: Mutex<f64>,
    pub diameter: Mutex<u32>,
    /// 全域實體座標
    pub cursor: Mutex<(f64, f64)>,
}

impl Default for MagnifierShared {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            zoom: Mutex::new(2.0),
            diameter: Mutex::new(240),
            cursor: Mutex::new((0.0, 0.0)),
        }
    }
}

/// 把放大鏡合成進 RGBA 幀：游標周邊 diameter/zoom 區域放大為
/// 直徑 diameter 的圓形鏡片（白邊+深色外框+中心點），中心對齊游標。
/// 來源取自合成前幀，不會遞迴放大鏡片本身。
pub fn composite_magnifier(
    frame: &mut [u8],
    w: u32,
    h: u32,
    cx: f64,
    cy: f64,
    diameter: u32,
    zoom: f64,
) {
    if w == 0 || h == 0 || diameter < 40 || zoom <= 1.0 {
        return;
    }
    let src = frame.to_vec();
    let r = diameter as f64 / 2.0;
    let src_r = r / zoom;
    let x0 = (cx - r).floor() as i64;
    let y0 = (cy - r).floor() as i64;
    let x1 = (cx + r).ceil() as i64;
    let y1 = (cy + r).ceil() as i64;
    for dy in y0..=y1 {
        for dx in x0..=x1 {
            if dx < 0 || dy < 0 || dx >= w as i64 || dy >= h as i64 {
                continue;
            }
            let dist = ((dx as f64 - cx).powi(2) + (dy as f64 - cy).powi(2)).sqrt();
            if dist > r {
                continue;
            }
            let off = ((dy as usize) * (w as usize) + dx as usize) * 4;
            if off + 4 > frame.len() {
                continue;
            }
            if dist > r - 3.0 {
                // 外框深色
                frame[off..off + 4].copy_from_slice(&[24, 27, 34, 255]);
            } else if dist > r - 7.0 {
                // 白邊
                frame[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
            } else {
                // 放大取樣（bilinear 近似：nearest，教學畫面夠用且快）
                let sx = (cx + (dx as f64 - cx) / zoom).clamp(0.0, (w - 1) as f64);
                let sy = (cy + (dy as f64 - cy) / zoom).clamp(0.0, (h - 1) as f64);
                let soff = ((sy as usize) * (w as usize) + sx as usize) * 4;
                if soff + 4 <= src.len() {
                    frame[off..off + 4].copy_from_slice(&src[soff..soff + 4]);
                    frame[off + 3] = 255;
                }
            }
            // 中心點
            if dist < 3.0 {
                frame[off..off + 4].copy_from_slice(&[225, 29, 72, 255]);
            }
            let _ = src_r;
        }
    }
}

/// 裁切游標周邊區域編 PNG base64（預覽鏡片餵送）。
pub fn magnifier_crop_png_base64(
    frame: &[u8],
    w: u32,
    h: u32,
    cx: f64,
    cy: f64,
    diameter: u32,
    zoom: f64,
) -> Option<String> {
    use base64::Engine;
    let side = ((diameter as f64 / zoom).round() as u32).clamp(20, 800);
    let x0 = (cx - side as f64 / 2.0).clamp(0.0, w.saturating_sub(side) as f64) as u32;
    let y0 = (cy - side as f64 / 2.0).clamp(0.0, h.saturating_sub(side) as f64) as u32;
    let mut img = image::RgbaImage::new(side, side);
    for dy in 0..side {
        for dx in 0..side {
            let off = (((y0 + dy) as usize) * (w as usize) + (x0 + dx) as usize) * 4;
            if off + 4 <= frame.len() {
                img.put_pixel(dx, dy, image::Rgba([
                    frame[off], frame[off + 1], frame[off + 2], 255,
                ]));
            }
        }
    }
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        side,
        side,
        image::ExtendedColorType::Rgba8,
    )
    .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(png))
}

/// xcap `VideoRecorder` 的跨執行緒包裝。
///
/// macOS 上 xcap 內部持有 `Retained<SCStream>`（objc2 型別非 Send/Sync），
/// 整個 `VideoRecorder` 因此非 Send，無法 move 進寫入執行緒（CI macOS
/// cargo test 編譯失敗）；Windows/Linux 後端本身即 Send。
///
/// 安全理由：所有權只單向移交一次（呼叫端 → 寫入執行緒）。`start()` 在
/// 移交前於呼叫端執行，移交後只有寫入執行緒呼叫 `stop()` 並 drop，
/// 不存在跨執行緒同時存取（本包裝不 impl Sync，`&SendRecorder` 不能
/// 跨執行緒共享）。xcap macOS 後端的串流狀態本就放在 `Arc<Mutex<..>>`
/// 內，SCStream 的 start/stop 為 completion-handler API、可從任意
/// queue 呼叫，ObjC retain/release 亦為原子操作。
struct SendRecorder(xcap::VideoRecorder);

// SAFETY: 見上方型別說明——單向所有權移交、移交後單執行緒存取。
unsafe impl Send for SendRecorder {}

impl SendRecorder {
    fn stop(&self) -> xcap::XCapResult<()> {
        self.0.stop()
    }
}

/// 開始錄製。on_error 在 ffmpeg 中途死亡時呼叫一次（訊息字串）。
pub fn start_recording(
    target: RecordTarget,
    fps: u32,
    audio_mode: AudioMode,
    video_dir: &str,
    ffmpeg_configured: &str,
    magnifier: Arc<MagnifierShared>,
    on_magnifier_frame: impl Fn(String) + Send + 'static,
    on_tick: impl Fn(f64, bool) + Send + 'static,
    on_error: impl Fn(String) + Send + 'static,
) -> Result<RecorderHandle, String> {
    let fps = fps.clamp(1, 60);
    let ffmpeg_path = ffmpeg::find_ffmpeg(ffmpeg_configured)
        .ok_or_else(|| "找不到 ffmpeg，請到設定頁點「下載 ffmpeg」一鍵下載，或安裝系統 ffmpeg".to_string())?;
    let encoder = ffmpeg::encoder_for(&ffmpeg_path);
    let monitor = capture::find_monitor(target.monitor_id)?;
    let monitor_w = monitor.width().unwrap_or(0);
    let monitor_h = monitor.height().unwrap_or(0);
    let _scale = if target.scale_factor > 0.0 {
        target.scale_factor
    } else {
        monitor.scale_factor().unwrap_or(1.0) as f64
    };
    // 整螢幕實體像素估計：macOS monitor 尺寸為 point 需乘 scale；
    // Windows/Linux 為實體像素。
    #[cfg(target_os = "macos")]
    let (full_w, full_h) = (
        (monitor_w as f64 * _scale).round() as u32,
        (monitor_h as f64 * _scale).round() as u32,
    );
    #[cfg(not(target_os = "macos"))]
    let (full_w, full_h) = (monitor_w, monitor_h);

    if let Some(region) = target.region {
        if region.width < 16 || region.height < 16 {
            return Err("錄製區域太小".into());
        }
    }

    let mut options = xcap::VideoRecorderOptions::default()
        .fps(fps)
        .captures_cursor(true);
    if let Some(region) = target.region {
        // xcap CaptureRegion 單位：Windows/Linux 實體像素、macOS point
        #[cfg(target_os = "macos")]
        let xcap_region = xcap::CaptureRegion {
            x: (region.x as f64 / _scale).round() as u32,
            y: (region.y as f64 / _scale).round() as u32,
            width: ((region.width as f64 / _scale).round() as u32).max(2),
            height: ((region.height as f64 / _scale).round() as u32).max(2),
        };
        #[cfg(not(target_os = "macos"))]
        let xcap_region = xcap::CaptureRegion {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        };
        options = options.region(xcap_region);
    }
    // xcap 的 options 版（區域/fps/游標）只有 Windows/macOS；Linux 用 plain
    // 版供整螢幕幀，區域由下游裁切邏輯處理（first_frame 尺寸判定）。
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let (recorder, frames) = monitor
        .video_recorder_with_options(options)
        .map_err(|e| format!("無法建立錄製器：{e}"))?;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let (recorder, frames) = {
        let _ = options;
        monitor
            .video_recorder()
            .map_err(|e| format!("無法建立錄製器：{e}"))?
    };

    let output_path = capture::output_path(video_dir, "recording", "mp4")?;

    // 先啟動擷取並等第一幀，以實際像素尺寸決定編碼尺寸（S2）
    if let Err(e) = recorder.start() {
        let _ = std::fs::remove_file(&output_path);
        return Err(format!("無法開始錄製：{e}"));
    }
    let first_frame = match frames.recv_timeout(Duration::from_secs(5)) {
        Ok(frame) if frame.width > 0 && frame.height > 0 => frame,
        Ok(_) => {
            let _ = recorder.stop();
            let _ = std::fs::remove_file(&output_path);
            return Err("錄製器回傳無效畫面".into());
        }
        Err(e) => {
            let _ = recorder.stop();
            let _ = std::fs::remove_file(&output_path);
            return Err(format!("等待錄製畫面逾時：{e}"));
        }
    };
    let layout = util::decide_record_layout(
        first_frame.width,
        first_frame.height,
        target.region,
        full_w,
        full_h,
    );
    if layout.out_width < 16 || layout.out_height < 16 {
        let _ = recorder.stop();
        let _ = std::fs::remove_file(&output_path);
        return Err("錄製區域太小".into());
    }

    // 音訊擷取（失敗降級無聲並回報 warning，不中斷錄影）。
    // pause_flag 需與寫入執行緒共用，先建立。
    let stop_flag = Arc::new(AtomicBool::new(false));
    let pause_flag = Arc::new(AtomicBool::new(false));
    let wav_path = output_path.with_extension("audio-tmp.wav");
    let level = audio::new_level_meter();
    let (audio_capture, audio_warning) =
        AudioCapture::start(audio_mode, wav_path, pause_flag.clone(), level.clone());
    let effective_audio_mode = audio_capture
        .as_ref()
        .map(|c| c.effective_mode)
        .unwrap_or(AudioMode::None);
    // 有音訊時影像先寫暫存檔，停止後 mux 成最終檔
    let video_path = if audio_capture.is_some() {
        output_path.with_extension("video-tmp.mp4")
    } else {
        output_path.clone()
    };

    let args = util::record_args(
        layout.out_width,
        layout.out_height,
        fps,
        encoder,
        &video_path.to_string_lossy(),
    );
    let mut child: Child = match util::hidden_command(&ffmpeg_path)
        .args(util::with_ffmpeg_input_whitelists(&args))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = recorder.stop();
            let _ = std::fs::remove_file(&output_path);
            return Err(format!("無法啟動 ffmpeg：{e}"));
        }
    };
    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = recorder.stop();
            let _ = std::fs::remove_file(&output_path);
            return Err("ffmpeg stdin 不可用".into());
        }
    };
    // S1：stderr drain 執行緒，只保留尾段供錯誤訊息
    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = stderr_tail.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let mut guard = lock(&tail);
                guard.push_back(line);
                while guard.len() > 20 {
                    guard.pop_front();
                }
            }
        });
    }
    let child_shared: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(Some(child)));

    let finished = Arc::new(AtomicBool::new(false));
    let error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (result_tx, result_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let magnifier_thread = magnifier.clone();
    let target_thread = target.clone();
    let stop_thread = stop_flag.clone();
    let pause_thread = pause_flag.clone();
    let finished_thread = finished.clone();
    let error_thread = error_slot.clone();
    let child_thread = child_shared.clone();
    let output_path_thread = output_path.clone();
    let ffmpeg_path_thread = ffmpeg_path.clone();
    let started_at = Instant::now();
    // 移交給寫入執行緒（macOS VideoRecorder 非 Send，見 SendRecorder 說明）
    let recorder = SendRecorder(recorder);

    let thread = std::thread::spawn(move || {
        let tick = Duration::from_secs_f64(1.0 / fps as f64);
        let mut last_frame = fit_frame(
            &first_frame.raw,
            first_frame.width,
            first_frame.height,
            layout,
        );
        let mut frames_written: u64 = 0;
        let mut dropped: u64 = 0;
        let mut write_error: Option<String> = None;
        let mut next_tick = Instant::now();
        let mut last_tick_emit = Instant::now();
        let mut was_paused = false;

        while !stop_thread.load(Ordering::SeqCst) {
            // 取最新一幀（丟棄積壓的舊幀；暫停期間也持續更新，恢復時是當前畫面）
            loop {
                match frames.try_recv() {
                    Ok(frame) => {
                        if frame.width > 0 && frame.height > 0 {
                            last_frame = fit_frame(&frame.raw, frame.width, frame.height, layout);
                        }
                    }
                    Err(_) => break,
                }
            }

            let paused = pause_thread.load(Ordering::SeqCst);
            if paused {
                // 真暫停：不寫幀。恢復時重置排程，不補寫暫停期間的幀。
                was_paused = true;
                std::thread::sleep(Duration::from_millis(30));
                if last_tick_emit.elapsed() >= Duration::from_millis(500) {
                    last_tick_emit = Instant::now();
                    on_tick(frames_written as f64 / fps as f64, true);
                }
                continue;
            }
            if was_paused {
                was_paused = false;
                next_tick = Instant::now();
            }

            // 依排程寫幀；落後時補寫重複幀維持時長（上限 1 秒份），
            // 超過部分計為掉幀並記錄。
            let now = Instant::now();
            if now >= next_tick {
                let due = ((now - next_tick).as_secs_f64() / tick.as_secs_f64()) as u64 + 1;
                let write_count = due.min(fps as u64);
                if due > write_count {
                    dropped += due - write_count;
                }
                // 放大鏡：合成進幀（游標全域實體座標 -> 輸出幀座標）
                let write_frame: Vec<u8>;
                let frame_bytes: &[u8] = if magnifier_thread.enabled.load(Ordering::SeqCst) {
                    let (gx, gy) = *lock(&magnifier_thread.cursor);
                    let zoom = *lock(&magnifier_thread.zoom);
                    let diameter = *lock(&magnifier_thread.diameter);
                    let (rx, ry, rw, rh) = match target_thread.region {
                        Some(r) => (r.x as f64, r.y as f64, r.width as f64, r.height as f64),
                        None => (0.0, 0.0, full_w as f64, full_h as f64),
                    };
                    let cx = (gx - target_thread.monitor_origin.0 - rx)
                        * layout.out_width as f64 / rw.max(1.0);
                    let cy = (gy - target_thread.monitor_origin.1 - ry)
                        * layout.out_height as f64 / rh.max(1.0);
                    // 預覽鏡片餵送（每 3 幀一次，取合成前裁切）
                    if frames_written % 3 == 0 {
                        if let Some(b64) = magnifier_crop_png_base64(
                            &last_frame, layout.out_width, layout.out_height,
                            cx, cy, diameter, zoom,
                        ) {
                            on_magnifier_frame(b64);
                        }
                    }
                    let mut composed = last_frame.clone();
                    composite_magnifier(
                        &mut composed, layout.out_width, layout.out_height,
                        cx, cy, diameter, zoom,
                    );
                    write_frame = composed;
                    &write_frame
                } else {
                    &last_frame
                };
                for _ in 0..write_count {
                    if stdin.write_all(frame_bytes).is_err() {
                        write_error = Some("ffmpeg 已結束，錄製中斷".to_string());
                        break;
                    }
                    frames_written += 1;
                }
                if write_error.is_some() {
                    break;
                }
                if due > fps as u64 {
                    next_tick = Instant::now() + tick;
                } else {
                    next_tick += tick * (due as u32);
                }
            }

            if last_tick_emit.elapsed() >= Duration::from_millis(500) {
                last_tick_emit = Instant::now();
                on_tick(frames_written as f64 / fps as f64, false);
            }

            let now = Instant::now();
            if next_tick > now {
                std::thread::sleep((next_tick - now).min(Duration::from_millis(50)));
            }
        }

        let _ = recorder.stop();
        drop(stdin);

        // 等 ffmpeg 封裝；逾時 kill（S1）
        let mut status_ok = false;
        let mut status_text = String::new();
        {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let mut guard = lock(&child_thread);
                let Some(child) = guard.as_mut() else { break };
                match child.try_wait() {
                    Ok(Some(status)) => {
                        status_ok = status.success();
                        status_text = status.to_string();
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            if let Ok(status) = child.wait() {
                                status_text = status.to_string();
                            }
                            break;
                        }
                    }
                    Err(e) => {
                        status_text = e.to_string();
                        break;
                    }
                }
                drop(guard);
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        // 音訊 mux：WAV 補齊到影片時長，ffmpeg 合成 AAC 音軌。
        // mux 失敗降級保留無聲影片（改名為最終檔），不讓錄影白費。
        let mut mux_error: Option<String> = None;
        if let Some(capture) = audio_capture {
            let duration = frames_written as f64 / fps as f64;
            if status_ok && write_error.is_none() {
                match capture.finish(duration) {
                    Some(wav) => {
                        let mux = util::mux_audio_args(
                            &video_path.to_string_lossy(),
                            &wav.to_string_lossy(),
                            duration,
                            &output_path_thread.to_string_lossy(),
                        );
                        let mux_status = util::hidden_command(&ffmpeg_path_thread)
                            .args(util::with_ffmpeg_input_whitelists(&mux))
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                        match mux_status {
                            Ok(st) if st.success() && output_path_thread.exists() => {
                                let _ = std::fs::remove_file(&video_path);
                            }
                            Ok(st) => {
                                mux_error = Some(format!(
                                    "音訊合成失敗（{st}），已保留無聲影片"
                                ));
                                let _ = std::fs::rename(&video_path, &output_path_thread);
                            }
                            Err(e) => {
                                mux_error = Some(format!(
                                    "音訊合成失敗（{e}），已保留無聲影片"
                                ));
                                let _ = std::fs::rename(&video_path, &output_path_thread);
                            }
                        }
                        let _ = std::fs::remove_file(&wav);
                    }
                    None => {
                        mux_error = Some("音訊暫存檔遺失，已保留無聲影片".into());
                        let _ = std::fs::rename(&video_path, &output_path_thread);
                    }
                }
            } else {
                // 錄影本身失敗：清暫存
                let wav = capture.wav_path.clone();
                let _ = capture.finish(0.0);
                let _ = std::fs::remove_file(&wav);
                let _ = std::fs::remove_file(&video_path);
            }
        }
        if let Some(e) = &mux_error {
            eprintln!("[ScreenCutA] {e}");
            on_error(e.clone());
        }

        if dropped > 0 {
            eprintln!("[ScreenCutA] 錄製掉幀 {dropped} 幀（編碼跟不上）");
        }
        let result = if let Some(e) = write_error {
            Err(e)
        } else if status_ok {
            Ok(())
        } else {
            // 給 drain 執行緒一點時間收尾段
            std::thread::sleep(Duration::from_millis(100));
            let tail: Vec<String> = lock(&stderr_tail).iter().cloned().collect();
            Err(format!(
                "ffmpeg 編碼失敗（{status_text}）：{}",
                tail.join("\n")
            ))
        };
        if let Err(e) = &result {
            *lock(&error_thread) = Some(e.clone());
            // 非使用者主動停止的失敗（ffmpeg 中途死亡）通知 UI
            if !stop_thread.load(Ordering::SeqCst) {
                on_error(e.clone());
            }
        }
        finished_thread.store(true, Ordering::SeqCst);
        let _ = result_tx.send(result);
    });

    Ok(RecorderHandle {
        stop_flag,
        pause_flag,
        finished,
        error: error_slot,
        started_at,
        paused_total: Arc::new(Mutex::new(Duration::ZERO)),
        pause_started: Arc::new(Mutex::new(None)),
        output_path,
        audio_mode: effective_audio_mode,
        audio_warning,
        level,
        child: child_shared,
        result_rx: Some(result_rx),
        thread: Some(thread),
    })
}

/// 把來源幀調整到輸出尺寸：有 crop 先裁切，尺寸不同時 nearest-neighbor
/// 縮放（不再左上裁切大幀，S2）。
fn fit_frame(raw: &[u8], src_w: u32, src_h: u32, layout: util::RecordLayout) -> Vec<u8> {
    let (crop_x, crop_y, crop_w, crop_h) = match layout.crop {
        Some(c) => (
            c.x.min(src_w.saturating_sub(1)),
            c.y.min(src_h.saturating_sub(1)),
            c.width.min(src_w.saturating_sub(c.x.min(src_w.saturating_sub(1)))),
            c.height.min(src_h.saturating_sub(c.y.min(src_h.saturating_sub(1)))),
        ),
        None => (0, 0, src_w, src_h),
    };
    let dst_w = layout.out_width;
    let dst_h = layout.out_height;
    // 快路徑：尺寸完全相同直接複製（全螢幕錄製常見情況）
    if layout.crop.is_none() && src_w == dst_w && src_h == dst_h {
        let need = (dst_w as usize) * (dst_h as usize) * 4;
        if raw.len() >= need {
            return raw[..need].to_vec();
        }
    }
    if crop_w == dst_w && crop_h == dst_h {
        let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
        for row in 0..dst_h {
            let src_off = (((crop_y + row) as usize) * (src_w as usize) + crop_x as usize) * 4;
            let dst_off = (row as usize) * (dst_w as usize) * 4;
            let len = (dst_w as usize) * 4;
            if src_off + len <= raw.len() {
                out[dst_off..dst_off + len].copy_from_slice(&raw[src_off..src_off + len]);
            }
        }
        return out;
    }
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    if crop_w == 0 || crop_h == 0 {
        return out;
    }
    for dy in 0..dst_h {
        let sy = crop_y + (dy as u64 * crop_h as u64 / dst_h as u64) as u32;
        for dx in 0..dst_w {
            let sx = crop_x + (dx as u64 * crop_w as u64 / dst_w as u64) as u32;
            let src_off = ((sy as usize) * (src_w as usize) + sx as usize) * 4;
            let dst_off = ((dy as usize) * (dst_w as usize) + dx as usize) * 4;
            if src_off + 4 <= raw.len() {
                out[dst_off..dst_off + 4].copy_from_slice(&raw[src_off..src_off + 4]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(w: u32, h: u32, crop: Option<util::PhysicalRect>) -> util::RecordLayout {
        util::RecordLayout { out_width: w, out_height: h, crop }
    }

    #[test]
    fn fit_frame_scales_down_not_crop() {
        // 2x2 -> 1x1：縮放取樣（左上像素），不是裁切掉其餘內容的尺寸錯誤
        let raw: Vec<u8> = (0..16).collect();
        assert_eq!(fit_frame(&raw, 2, 2, layout(1, 1, None)), vec![0, 1, 2, 3]);
        // 1x1 -> 2x1：放大複製，不補黑邊
        let raw = vec![9, 9, 9, 255];
        assert_eq!(
            fit_frame(&raw, 1, 1, layout(2, 1, None)),
            vec![9, 9, 9, 255, 9, 9, 9, 255]
        );
    }

    #[test]
    fn magnifier_composite_magnifies_and_borders() {
        // 200x200 全黑，中心右側 10px 處一個白點；2x 放大後白點應出現在中心右 20px
        let (w, h) = (200u32, 200u32);
        let mut frame = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize { frame[i * 4 + 3] = 255; }
        let white_off = ((100usize) * 200 + 110) * 4;
        frame[white_off..white_off + 4].copy_from_slice(&[255, 255, 255, 255]);
        composite_magnifier(&mut frame, w, h, 100.0, 100.0, 120, 2.0);
        let px = |x: usize, y: usize| frame[(y * 200 + x) * 4];
        assert_eq!(px(120, 100), 255, "放大後白點在中心右 20px");
        assert_eq!(px(100, 100), 225, "中心紅點");
        // 鏡片邊框（r=60：x=159 距中心 59 深色外框，x=155 距 55 白邊）
        assert_eq!(px(159, 100), 24);
        assert_eq!(px(155, 100), 255);
        // 鏡片外不受影響
        assert_eq!(px(10, 10), 0);
    }

    #[test]
    fn fit_frame_crops_region_from_full() {
        // 4x1 全幀，裁 x=2,w=2
        let raw: Vec<u8> = (0..16).collect();
        let crop = util::PhysicalRect { x: 2, y: 0, width: 2, height: 1 };
        assert_eq!(
            fit_frame(&raw, 4, 1, layout(2, 1, Some(crop))),
            vec![8, 9, 10, 11, 12, 13, 14, 15]
        );
    }
}
