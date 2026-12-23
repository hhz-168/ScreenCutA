//! 螢幕錄製：xcap video_recorder 供幀（Win DXGI / mac ScreenCaptureKit /
//! Linux X11+PipeWire），raw RGBA 經 stdin 餵 ffmpeg 編碼 MP4。
//! 靜態畫面時後端可能不供幀，寫入執行緒以固定 fps 重複最後一幀維持時長；
//! 暫停同理（重複最後一幀），恢復後接續。

use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
}

pub struct RecorderHandle {
    stop_flag: Arc<AtomicBool>,
    pause_flag: Arc<AtomicBool>,
    started_at: Instant,
    paused_total: Arc<std::sync::Mutex<Duration>>,
    pause_started: Arc<std::sync::Mutex<Option<Instant>>>,
    output_path: PathBuf,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl RecorderHandle {
    pub fn status(&self) -> RecordingStatus {
        let paused = self.pause_flag.load(Ordering::SeqCst);
        let mut paused_dur = *self.paused_total.lock().unwrap();
        if let Some(since) = *self.pause_started.lock().unwrap() {
            paused_dur += since.elapsed();
        }
        RecordingStatus {
            recording: true,
            paused,
            elapsed_secs: (self.started_at.elapsed() - paused_dur).as_secs_f64(),
            output_path: Some(self.output_path.to_string_lossy().into_owned()),
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let was = self.pause_flag.swap(paused, Ordering::SeqCst);
        if paused && !was {
            *self.pause_started.lock().unwrap() = Some(Instant::now());
        } else if !paused && was {
            if let Some(since) = self.pause_started.lock().unwrap().take() {
                *self.paused_total.lock().unwrap() += since.elapsed();
            }
        }
    }

    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| "錄製執行緒異常結束".to_string())??;
        }
        Ok(self.output_path)
    }
}

pub struct RecordTarget {
    pub monitor_id: Option<u32>,
    /// 實體像素區域（相對該螢幕左上角）；None = 全螢幕
    pub region: Option<util::PhysicalRect>,
}

/// 開始錄製。region 單位：xcap CaptureRegion 在 Windows 為實體像素、
/// macOS 為 point；呼叫端已依平台換算（見 lib.rs finish_region_select）。
pub fn start_recording(
    target: RecordTarget,
    fps: u32,
    video_dir: &str,
    ffmpeg_configured: &str,
    on_tick: impl Fn(f64, bool) + Send + 'static,
) -> Result<RecorderHandle, String> {
    let ffmpeg_path = ffmpeg::find_ffmpeg(ffmpeg_configured)
        .ok_or_else(|| "找不到 ffmpeg，請先執行 scripts/download-ffmpeg.ps1 或安裝系統 ffmpeg（見 README）".to_string())?;
    let encoder = ffmpeg::encoder_for(&ffmpeg_path);
    let monitor = capture::find_monitor(target.monitor_id)?;
    let monitor_w = monitor.width().unwrap_or(0);
    let monitor_h = monitor.height().unwrap_or(0);

    let region = target
        .region
        .map(util::even_rect)
        .unwrap_or(util::PhysicalRect {
            x: 0,
            y: 0,
            width: monitor_w / 2 * 2,
            height: monitor_h / 2 * 2,
        });
    if region.width < 16 || region.height < 16 {
        return Err("錄製區域太小".into());
    }

    let mut options = xcap::VideoRecorderOptions::default()
        .fps(fps)
        .captures_cursor(true);
    if target.region.is_some() {
        options = options.region(xcap::CaptureRegion {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        });
    }
    let (recorder, frames) = monitor
        .video_recorder_with_options(options)
        .map_err(|e| format!("無法建立錄製器：{e}"))?;

    let output_path = capture::output_path(video_dir, "recording", "mp4")?;
    let args = util::record_args(
        region.width,
        region.height,
        fps,
        encoder,
        &output_path.to_string_lossy(),
    );
    let mut child: Child = Command::new(&ffmpeg_path)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法啟動 ffmpeg：{e}"))?;
    let mut stdin = child.stdin.take().ok_or("ffmpeg stdin 不可用")?;

    recorder
        .start()
        .map_err(|e| format!("無法開始錄製：{e}"))?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let pause_flag = Arc::new(AtomicBool::new(false));
    let stop_thread = stop_flag.clone();
    let pause_thread = pause_flag.clone();
    let started_at = Instant::now();
    let frame_bytes = (region.width as usize) * (region.height as usize) * 4;

    let thread = std::thread::spawn(move || -> Result<(), String> {
        let tick = Duration::from_secs_f64(1.0 / fps as f64);
        let mut next_tick = Instant::now() + tick;
        let mut last_frame: Vec<u8> = vec![0u8; frame_bytes];
        let mut have_frame = false;
        let mut last_tick_emit = Instant::now();
        let mut paused_accum = Duration::ZERO;
        let mut pause_since: Option<Instant> = None;

        while !stop_thread.load(Ordering::SeqCst) {
            // 取最新一幀（丟棄積壓的舊幀）
            loop {
                match frames.try_recv() {
                    Ok(frame) => {
                        if frame.raw.len() == frame_bytes {
                            last_frame = frame.raw;
                            have_frame = true;
                        } else if frame.width > 0 && frame.height > 0 {
                            // 後端給的尺寸與預期不同（例如 macOS Retina）：
                            // 裁切/補齊到目標尺寸的左上區域
                            last_frame = fit_frame(
                                &frame.raw,
                                frame.width,
                                frame.height,
                                region.width,
                                region.height,
                            );
                            have_frame = true;
                        }
                    }
                    Err(_) => break,
                }
            }

            let paused = pause_thread.load(Ordering::SeqCst);
            match (paused, pause_since) {
                (true, None) => pause_since = Some(Instant::now()),
                (false, Some(since)) => {
                    paused_accum += since.elapsed();
                    pause_since = None;
                }
                _ => {}
            }

            if have_frame {
                if stdin.write_all(&last_frame).is_err() {
                    break;
                }
            }

            if last_tick_emit.elapsed() >= Duration::from_millis(500) {
                last_tick_emit = Instant::now();
                let mut paused_dur = paused_accum;
                if let Some(since) = pause_since {
                    paused_dur += since.elapsed();
                }
                on_tick((started_at.elapsed() - paused_dur).as_secs_f64(), paused);
            }

            let now = Instant::now();
            if next_tick > now {
                std::thread::sleep(next_tick - now);
            }
            next_tick += tick;
            if next_tick < Instant::now() - tick {
                next_tick = Instant::now() + tick;
            }
        }

        let _ = recorder.stop();
        drop(stdin);
        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 ffmpeg 結束失敗：{e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let tail: Vec<&str> = stderr.lines().rev().take(6).collect();
            Err(format!(
                "ffmpeg 編碼失敗（{}）：{}",
                output.status,
                tail.into_iter().rev().collect::<Vec<_>>().join("\n")
            ))
        }
    });

    Ok(RecorderHandle {
        stop_flag,
        pause_flag,
        started_at,
        paused_total: Arc::new(std::sync::Mutex::new(Duration::ZERO)),
        pause_started: Arc::new(std::sync::Mutex::new(None)),
        output_path,
        thread: Some(thread),
    })
}

/// 把來源幀裁切/補齊到目標尺寸（左上對齊）。
fn fit_frame(raw: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let copy_w = src_w.min(dst_w) as usize;
    let copy_h = src_h.min(dst_h) as usize;
    for row in 0..copy_h {
        let src_off = row * (src_w as usize) * 4;
        let dst_off = row * (dst_w as usize) * 4;
        let len = copy_w * 4;
        if src_off + len <= raw.len() {
            out[dst_off..dst_off + len].copy_from_slice(&raw[src_off..src_off + len]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_frame_crops_and_pads() {
        // 2x2 -> 1x1
        let raw: Vec<u8> = (0..16).collect();
        assert_eq!(fit_frame(&raw, 2, 2, 1, 1), vec![0, 1, 2, 3]);
        // 1x1 -> 2x1 補零
        let raw = vec![9, 9, 9, 255];
        assert_eq!(fit_frame(&raw, 1, 1, 2, 1), vec![9, 9, 9, 255, 0, 0, 0, 0]);
    }
}
