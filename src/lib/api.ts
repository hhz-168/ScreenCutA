import { invoke } from "@tauri-apps/api/core";

export interface MonitorInfo {
  id: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scaleFactor: number;
  isPrimary: boolean;
}

export interface WindowInfo {
  id: number;
  title: string;
  appName: string;
  width: number;
  height: number;
}

export interface CaptureResult {
  path: string;
  width: number;
  height: number;
  kind: "fullscreen" | "window" | "region";
}

export interface Settings {
  screenshotDir: string;
  videoDir: string;
  afterCapture: "editor" | "clipboard" | "both" | "none";
  hotkeyRegion: string;
  hotkeyFullscreen: string;
  hotkeyRecord: string;
  recordFps: number;
  language: "zh-TW" | "en";
  theme: "system" | "light" | "dark";
  ffmpegPath: string;
}

export interface FfmpegStatus {
  found: boolean;
  path: string | null;
  version: string | null;
  encoder: string | null;
}

export interface RecordingStatus {
  recording: boolean;
  paused: boolean;
  elapsedSecs: number;
  outputPath: string | null;
}

export interface VideoInfo {
  durationSecs: number;
  width: number;
  height: number;
  codec: string | null;
}

export interface HistoryItem {
  path: string;
  name: string;
  kind: "image" | "video" | "gif" | "scene";
  sizeBytes: number;
  modifiedMs: number;
  /** 後端產生的縮圖路徑（可為 null，前端 fallback 原圖/佔位圖） */
  thumbPath?: string | null;
  /** 若後端未做 camelCase rename 時的欄位名（前端兩者都讀） */
  thumb_path?: string | null;
}

export interface PendingRegion {
  imagePath: string;
  mode: "capture" | "record";
  monitorWidth: number;
  monitorHeight: number;
  scaleFactor: number;
}

export const api = {
  getLaunchTarget: () => invoke<{ kind: string; path: string } | null>("get_launch_target"),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  listMonitors: () => invoke<MonitorInfo[]>("list_monitors"),
  listWindows: () => invoke<WindowInfo[]>("list_windows"),
  captureFullscreen: (monitorId: number | null, delaySecs: number) =>
    invoke<CaptureResult>("capture_fullscreen", { monitorId, delaySecs }),
  captureWindow: (windowId: number, delaySecs: number) =>
    invoke<CaptureResult>("capture_window", { windowId, delaySecs }),
  startRegionSelect: (mode: "capture" | "record", delaySecs: number) =>
    invoke<void>("start_region_select", { mode, delaySecs }),
  getPendingRegion: () => invoke<PendingRegion | null>("get_pending_region"),
  finishRegionSelect: (rect: { x: number; y: number; width: number; height: number }) =>
    invoke<void>("finish_region_select", { rect }),
  cancelRegionSelect: () => invoke<void>("cancel_region_select"),
  startRecording: (monitorId: number | null) =>
    invoke<RecordingStatus>("start_recording", { monitorId }),
  pauseRecording: () => invoke<RecordingStatus>("pause_recording"),
  resumeRecording: () => invoke<RecordingStatus>("resume_recording"),
  stopRecording: () => invoke<string>("stop_recording"),
  recordingStatus: () => invoke<RecordingStatus>("recording_status"),
  ffmpegStatus: () => invoke<FfmpegStatus>("ffmpeg_status"),
  probeVideo: (path: string) => invoke<VideoInfo>("probe_video", { path }),
  trimVideo: (path: string, startSecs: number, endSecs: number, reencode: boolean) =>
    invoke<string>("trim_video", { path, startSecs, endSecs, reencode }),
  exportGif: (path: string, startSecs: number, endSecs: number, width: number, fps: number) =>
    invoke<string>("export_gif", { path, startSecs, endSecs, width, fps }),
  extractFrame: (path: string, atSecs: number) =>
    invoke<CaptureResult>("extract_frame", { path, atSecs }),
  saveImageBytes: (base64: string, suggestedName: string) =>
    invoke<string>("save_image_bytes", { base64Data: base64, suggestedName }),
  saveTextFile: (content: string, suggestedName: string) =>
    invoke<string>("save_text_file", { content, suggestedName }),
  readFileBase64: (path: string) => invoke<string>("read_file_base64", { path }),
  readTextFile: (path: string) => invoke<string>("read_text_file", { path }),
  /** 直接以 base64 PNG 複製到剪貼簿，不落檔 */
  copyImageBase64: (data: string) => invoke<void>("copy_image_base64", { data }),
  listHistory: () => invoke<HistoryItem[]>("list_history"),
  deleteFile: (path: string) => invoke<void>("delete_file", { path }),
  listScreenshotTabs: () => invoke<HistoryItem[]>("list_screenshot_tabs"),
  readSidecar: (path: string) => invoke<string | null>("read_sidecar", { path }),
  writeSidecar: (path: string, content: string) => invoke<void>("write_sidecar", { path, content }),
};
