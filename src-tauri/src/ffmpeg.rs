//! ffmpeg 偵測與呼叫。ScreenCutA 不打包 ffmpeg（授權見 README）：
//! 依序找 設定指定路徑 → 執行檔旁的 ffmpeg/ 子目錄或同目錄 → 系統 PATH。

use serde::Serialize;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::util;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegStatus {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub encoder: Option<String>,
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn candidates(configured: &str) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if !configured.trim().is_empty() {
        list.push(PathBuf::from(configured.trim()));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            list.push(dir.join("ffmpeg").join(exe_name("ffmpeg")));
            list.push(dir.join(exe_name("ffmpeg")));
        }
    }
    // 開發模式：專案根目錄的 ffmpeg/（scripts/download-ffmpeg.* 的落點）
    if let Ok(cwd) = std::env::current_dir() {
        list.push(cwd.join("ffmpeg").join(exe_name("ffmpeg")));
    }
    list.push(PathBuf::from(exe_name("ffmpeg")));
    list
}

/// 找到可執行的 ffmpeg 路徑（以 `-version` 能跑為準）。
pub fn find_ffmpeg(configured: &str) -> Option<PathBuf> {
    for cand in candidates(configured) {
        let is_path = cand.components().count() > 1;
        if is_path && !cand.exists() {
            continue;
        }
        let ok = Command::new(&cand)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Some(cand);
        }
    }
    None
}

pub fn status(configured: &str) -> FfmpegStatus {
    match find_ffmpeg(configured) {
        Some(path) => {
            let version = Command::new(&path)
                .arg("-version")
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(|l| l.trim().to_string())
                });
            let encoder = encoder_for(&path).to_string();
            FfmpegStatus {
                found: true,
                path: Some(path.to_string_lossy().into_owned()),
                version,
                encoder: Some(encoder),
            }
        }
        None => FfmpegStatus {
            found: false,
            path: None,
            version: None,
            encoder: None,
        },
    }
}

pub fn encoder_for(ffmpeg: &PathBuf) -> &'static str {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    util::pick_encoder(&out)
}

/// ffprobe 路徑：與 ffmpeg 同目錄優先，否則 PATH。
pub fn find_ffprobe(ffmpeg: &PathBuf) -> PathBuf {
    if let Some(dir) = ffmpeg.parent() {
        let sibling = dir.join(exe_name("ffprobe"));
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(exe_name("ffprobe"))
}

pub fn run(ffmpeg: &PathBuf, args: &[String]) -> Result<(), String> {
    let output = Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("無法執行 ffmpeg：{e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = stderr.lines().rev().take(6).collect();
        Err(format!(
            "ffmpeg 失敗（{}）：{}",
            output.status,
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub codec: Option<String>,
}

pub fn probe(ffmpeg: &PathBuf, path: &str) -> Result<VideoInfo, String> {
    let ffprobe = find_ffprobe(ffmpeg);
    let output = Command::new(&ffprobe)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            path,
        ])
        .output()
        .map_err(|e| format!("無法執行 ffprobe：{e}"))?;
    if !output.status.success() {
        return Err("ffprobe 讀取影片失敗".into());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let duration = json["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let stream = json["streams"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|s| s["codec_type"].as_str() == Some("video"))
        })
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    Ok(VideoInfo {
        duration_secs: duration,
        width: stream["width"].as_u64().unwrap_or(0) as u32,
        height: stream["height"].as_u64().unwrap_or(0) as u32,
        codec: stream["codec_name"].as_str().map(|s| s.to_string()),
    })
}
