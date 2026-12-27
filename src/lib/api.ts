import { invoke } from "@tauri-apps/api/core";
import type { ThemeId } from "$lib/theme";

export type { ThemeId };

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
  kind: "fullscreen" | "window" | "region" | "paste";
}

/** 編輯器單一工具的預設值（存在 Settings.toolDefaults，key 為工具名） */
export interface ToolDefault {
  color: string;
  strokeWidth: number;
  fontSize: number;
  opacity: number;
  paperColor: string;
  textStyle: "outline" | "torn";
  blockSize: number;
  arrowHead: boolean;
  tornSides: { top: boolean; right: boolean; bottom: boolean; left: boolean };
}

export interface Settings {
  screenshotDir: string;
  videoDir: string;
  afterCapture: "editor" | "clipboard" | "both" | "none";
  hotkeyRegion: string;
  hotkeyFullscreen: string;
  hotkeyRecord: string;
  hotkeyMagnifier: string;
  magnifierZoom: number;
  magnifierDiameter: number;
  recordFps: number;
  recordAudio: "none" | "system" | "microphone" | "both";
  recordCountdown: boolean;
  afterRecord: "preview" | "trim" | "none";
  language: "zh-TW" | "en";
  theme: ThemeId;
  ffmpegPath: string;
  toolDefaults: Record<string, ToolDefault>;
  /** 左側歷史縮圖直列寬度 px（72–320）與折疊狀態，跨重啟記住。 */
  tabStripWidth: number;
  tabStripCollapsed: boolean;
  /** 最左側主選單欄寬度 px（148–360）與折疊狀態，跨重啟記住。 */
  sidebarWidth: number;
  sidebarCollapsed: boolean;
  /** 剪輯頁左側標註工具列折疊狀態。 */
  annRailCollapsed: boolean;
  /** 上次使用的跟隨種類（人臉/文字/物件）：浮窗按鈕選取態跟著它。 */
  lastFollowKind: "face" | "text" | "object";
  /** 跟丟行為：停留最後位置（預設）或該段暫時消失。 */
  lostBehavior: "stay" | "hide";
  /** 匯出圖檔上次選擇：邊距/背景/格式（按匯出時對話框選，記住上次）。 */
  exportPadding: number;
  exportBackground: "transparent" | "white";
  exportFormat: "png" | "jpg";
}

export interface FfmpegDownloadProgress {
  stage: "download" | "verify" | "extract" | "install" | "done";
  percent: number;
  downloaded: number;
  total: number;
}
export interface WhisperStatus {
  engineReady: boolean;
  enginePath: string | null;
  /** 本平台可否一鍵下載引擎（macOS 為 false，需 brew install whisper-cpp） */
  engineDownloadable: boolean;
  modelReady: boolean;
  modelPath: string | null;
  /** 尚缺部分合計下載量 bytes（確認對話框顯示） */
  downloadBytes: number;
  hint: string | null;
}
export interface WhisperDownloadProgress {
  stage: "download" | "verify" | "extract" | "install" | "done";
  part: "engine" | "model" | "";
  percent: number;
  downloaded: number;
  total: number;
}
export interface TranscribeProgress {
  stage: "extract" | "transcribe" | "done";
  percent: number;
}
export interface TranscribeResult {
  segments: { start: number; end: number; text: string }[];
  language: string | null;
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
  audioMode: string;
  audioWarning: string | null;
  audioLevel: number;
}

export interface RecordSessionInfo {
  phase: "standby" | "starting" | "recording" | "preview";
  region: { x: number; y: number; width: number; height: number } | null;
  monitorWidth: number;
  monitorHeight: number;
  audioMode: string;
  fps: number;
  countdown: boolean;
  previewPath: string | null;
  audioLevel: number;
  elapsedSecs: number;
  paused: boolean;
  language: string;
}

export interface VideoInfo {
  durationSecs: number;
  width: number;
  height: number;
  codec: string | null;
  hasAudio: boolean;
  fps: number;
  bitrateBps: number;
  fileSizeBytes: number;
}

/** 剪輯保留段 */
export interface SegmentArg {
  start: number;
  end: number;
}

/** 標註燒錄軌跡點（輸出時間 + 來源解析度座標） */
export interface BurnPointArg {
  t: number; x: number; y: number; width: number; height: number;
}
export interface BurnImageArg {
  pngBase64: string; start: number; end: number;
  fadeIn: boolean; fadeOut: boolean;
  points: BurnPointArg[];
}
export interface BurnMaskArg {
  kind: "mosaic" | "blur"; start: number; end: number;
  fadeIn: boolean; fadeOut: boolean;
  points: BurnPointArg[];
}
export interface BurnPayloadArg {
  images: BurnImageArg[];
  masks: BurnMaskArg[];
}

export interface TimelineAssets {
  thumbs: string[];
  peaks: number[];
  hasAudio: boolean;
}

export interface HistoryItem {
  path: string;
  name: string;
  kind: "image" | "video" | "gif" | "scene";
  sizeBytes: number;
  modifiedMs: number;
  /** 既有縮圖快取路徑（list 不同步產生；null 時前端呼叫 getThumbnail 逐張取得） */
  thumbPath?: string | null;
  /** 若後端未做 camelCase rename 時的欄位名（前端兩者都讀） */
  thumb_path?: string | null;
  /** 影片有剪輯專案 sidecar（剪刀圖示載入還原） */
  hasProject?: boolean;
}

export interface PendingRegion {
  imagePath: string;
  mode: "capture" | "record";
  monitorWidth: number;
  monitorHeight: number;
  scaleFactor: number;
}

export interface OcrLine {
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
  confidence: number | null;
}

export interface OcrResult {
  engine: string;
  lines: OcrLine[];
  text: string;
}

export interface OcrCapability {
  supported: boolean;
  engine: string | null;
  message: string | null;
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
  /** 錄製全螢幕進待命控制條（不立即錄） */
  startRecording: (monitorId: number | null) =>
    invoke<RecordSessionInfo>("start_recording", { monitorId }),
  getRecordSession: () => invoke<RecordSessionInfo | null>("get_record_session"),
  recordSessionBegin: () => invoke<RecordSessionInfo>("record_session_begin"),
  recordSessionCancel: () => invoke<void>("record_session_cancel"),
  recordSessionUpdate: (audioMode: string, fps: number) =>
    invoke<RecordSessionInfo>("record_session_update", { audioMode, fps }),
  recordPreviewRename: (newName: string) =>
    invoke<string>("record_preview_rename", { newName }),
  recordPreviewSaveAs: (path: string) =>
    invoke<string>("record_preview_save_as", { path }),
  recordPreviewCopyFile: () => invoke<void>("record_preview_copy_file"),
  recordPreviewOpenTrim: () => invoke<void>("record_preview_open_trim"),
  recordPreviewDelete: () => invoke<void>("record_preview_delete"),
  recordPreviewClose: () => invoke<void>("record_preview_close"),
  pauseRecording: () => invoke<RecordingStatus>("pause_recording"),
  resumeRecording: () => invoke<RecordingStatus>("resume_recording"),
  stopRecording: () => invoke<string>("stop_recording"),
  recordingStatus: () => invoke<RecordingStatus>("recording_status"),
  ffmpegStatus: () => invoke<FfmpegStatus>("ffmpeg_status"),
  /** 一鍵下載 ffmpeg（進度事件 ffmpeg-download-progress），回傳安裝路徑 */
  downloadFfmpeg: () => invoke<string>("download_ffmpeg"),
  probeVideo: (path: string) => invoke<VideoInfo>("probe_video", { path }),
  /** 保留段匯出 MP4（preset: original/720p/480p；單段原畫質後端自動快速 copy） */
  exportSegments: (
    path: string, segments: SegmentArg[], preset: string,
    annotations?: BurnPayloadArg | null,
  ) => invoke<string>("export_segments", { path, segments, preset, annotations: annotations ?? null }),
  exportGifSegments: (
    path: string, segments: SegmentArg[], width: number, fps: number,
    annotations?: BurnPayloadArg | null,
  ) => invoke<string>("export_gif_segments", { path, segments, width, fps, annotations: annotations ?? null }),
  /** 時間軸素材：縮圖軌 + 音訊波形峰值（後端快取） */
  timelineAssets: (path: string, thumbCount: number) =>
    invoke<TimelineAssets>("timeline_assets", { path, thumbCount }),
  extractFrame: (path: string, atSecs: number) =>
    invoke<CaptureResult>("extract_frame", { path, atSecs }),
  saveImageBytes: (base64: string, suggestedName: string) =>
    invoke<string>("save_image_bytes", { base64Data: base64, suggestedName }),
  /** 匯出圖檔到使用者存檔視窗選的路徑（PNG/JPG，後端驗副檔名與檔頭一致） */
  saveImageBytesTo: (base64: string, path: string) =>
    invoke<string>("save_image_bytes_to", { base64Data: base64, path }),
  /** 專案分頁自動存檔：寫回原 .screencut.json（後端驗格式/路徑，原子寫） */
  writeSceneProject: (path: string, content: string) =>
    invoke<void>("write_scene_project", { path, content }),
  readFileBase64: (path: string) => invoke<string>("read_file_base64", { path }),
  readTextFile: (path: string) => invoke<string>("read_text_file", { path }),
  /** 直接以 base64 PNG 複製到剪貼簿，不落檔 */
  copyImageBase64: (data: string) => invoke<void>("copy_image_base64", { data }),
  /** 讀剪貼簿圖片（PNG data URL，不落檔）；無圖片回 null */
  readClipboardImage: () =>
    invoke<{ dataUrl: string; width: number; height: number } | null>("read_clipboard_image"),
  /** 把剪貼簿圖片存成 PNG 到截圖目錄；無圖片回 null */
  pasteClipboardImage: () => invoke<CaptureResult | null>("paste_clipboard_image"),
  /** 系統剪貼簿圖片指紋（判斷是否被外部內容取代）；無圖片回 null */
  clipboardImageFingerprint: () =>
    invoke<string | null>("clipboard_image_fingerprint"),
  /** 依需求產生/取得單一歷史檔案的縮圖路徑；失敗回 null */
  getThumbnail: (path: string) => invoke<string | null>("get_thumbnail", { path }),
  listHistory: () => invoke<HistoryItem[]>("list_history"),
  deleteFile: (path: string) => invoke<void>("delete_file", { path }),
  listScreenshotTabs: () => invoke<HistoryItem[]>("list_screenshot_tabs"),
  readSidecar: (path: string) => invoke<string | null>("read_sidecar", { path }),
  writeSidecar: (path: string, content: string) => invoke<void>("write_sidecar", { path, content }),
  /** 影片剪輯專案 sidecar（自動存檔；不存在回 null） */
  readVideoProject: (path: string) => invoke<string | null>("read_video_project", { path }),
  writeVideoProject: (path: string, content: string) =>
    invoke<void>("write_video_project", { path, content }),
  /** OCR 平台能力（Windows OneOCR/Media.Ocr；mac 二期、Linux 不支援） */
  ocrCapability: () => invoke<OcrCapability>("ocr_capability"),
  /** OCR 辨識 PNG base64，回傳行文字與 bbox（圖像素座標） */
  ocrRecognize: (base64: string) => invoke<OcrResult>("ocr_recognize", { base64Data: base64 }),
  /** 人臉跟隨：分析區間內初始框最近的人臉軌道（進度事件 track-progress） */
  trackFace: (path: string, start: number, end: number, initial: FaceBoxArg) =>
    invoke<FaceTrackResult>("track_face", { path, start, end, initial }),
  /** 物件跟隨：模板比對 NCC 追蹤初始框內物件 */
  trackObject: (path: string, start: number, end: number, initial: FaceBoxArg) =>
    invoke<FaceTrackResult>("track_object", { path, start, end, initial }),
  /** 文字跟隨首幀 probe：框內 OCR 文字供確認/修改（* ? 萬用） */
  ocrTextProbe: (path: string, at: number, initial: FaceBoxArg) =>
    invoke<string>("ocr_text_probe", { path, at, initial }),
  /** 文字跟隨：批次畫布 OCR（固定 24fps，源 fps 低不超過；1fps 整幀錨點＋每秒 24 格拼畫布單次 OCR；Linux 無 OCR，入口隱藏） */
  trackText: (path: string, start: number, end: number, initial: FaceBoxArg,
    pattern?: string, allMatches = false) =>
    invoke<FaceTrackResult>("track_text", { path, start, end, initial, pattern: pattern ?? null, allMatches }),
  cancelFaceTrack: () => invoke<void>("cancel_face_track"),
  /** Whisper 自動字幕狀態（引擎/模型就緒、尚缺下載量） */
  whisperStatus: () => invoke<WhisperStatus>("whisper_status"),
  /** 下載 Whisper 引擎+small 量化模型（進度事件 whisper-download-progress） */
  downloadWhisper: () => invoke<WhisperStatus>("download_whisper"),
  /** Whisper 辨識影片音軌（進度事件 whisper-transcribe-progress） */
  transcribeVideo: (path: string) =>
    invoke<TranscribeResult>("transcribe_video", { path }),
  cancelWhisper: () => invoke<void>("cancel_whisper"),
  /** SRT 匯出到存檔視窗選的路徑 */
  saveSrtFile: (path: string, content: string) =>
    invoke<string>("save_srt_file", { path, content }),
};

export interface FaceBoxArg { x: number; y: number; width: number; height: number }
export interface FaceTrackResult {
  samples: { t: number; x: number; y: number; width: number; height: number }[];
  lost: { start: number; end: number }[];
  coverage: number;
  totalFrames: number;
  detectedFrames: number;
  ocrCalls?: number;
  /** 文字跟隨辨識到的目標文字 */
  targetText?: string;
  /** 全畫面文字跟隨：每處符合文字一條軌道 */
  tracks?: {
    samples: { t: number; x: number; y: number; width: number; height: number }[];
    lost: { start: number; end: number }[];
    coverage: number;
    totalFrames: number;
    detectedFrames: number;
  }[];
}
