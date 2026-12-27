// ScreenCutA 影片剪輯專案（v0.13.3）：比照圖片編輯 sidecar 自動存檔，
// 伴隨檔 `<影片檔名>.screencut.json`，歷史頁剪刀圖示點擊載入還原。
// 本檔不依賴 DOM / Tauri，可由 node --test 驗證。

import {
  MAX_KEYFRAMES, MAX_VIDEO_ANNS,
  type VideoAnnKind, type VideoAnnotation,
} from "./video-annotations.ts";
import { MAX_SEGMENTS, type ExportPreset } from "./util.ts";

export interface VideoProjectSegment { start: number; end: number }
export interface VideoProjectExport {
  tab: "mp4" | "gif";
  preset: ExportPreset;
  gifPresetId: string;
  gifWidth: number;
  gifFps: number;
}
export interface VideoProject {
  format: "screencuta-video-project";
  version: 1;
  /** 存檔當下影片長度（還原時夾值參考） */
  duration: number;
  segments: VideoProjectSegment[];
  annotations: VideoAnnotation[];
  lostRanges: Record<string, { start: number; end: number }[]>;
  export: VideoProjectExport;
  playhead: number;
  savedAt: string;
}

const KINDS: VideoAnnKind[] = [
  "rect", "arrow", "text", "step", "pen", "spotlight", "subtitle", "mosaic", "blur",
];
const num = (v: unknown, fallback = 0): number =>
  typeof v === "number" && Number.isFinite(v) ? v : fallback;
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

function sanitizeAnn(raw: unknown, duration: number): VideoAnnotation | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (!KINDS.includes(r.kind as VideoAnnKind)) return null;
  const dur = duration > 0 ? duration : Number.MAX_SAFE_INTEGER;
  const start = clamp(num(r.start), 0, dur);
  const end = clamp(num(r.end, start + 0.1), start + 0.01, Math.max(start + 0.01, dur));
  const points = Array.isArray(r.points)
    ? r.points.slice(0, 5000).flatMap((p) => {
        if (!p || typeof p !== "object") return [];
        const q = p as Record<string, unknown>;
        return [{ x: num(q.x), y: num(q.y) }];
      })
    : [];
  const keyframes = Array.isArray(r.keyframes)
    ? r.keyframes.slice(0, MAX_KEYFRAMES).flatMap((k) => {
        if (!k || typeof k !== "object") return [];
        const q = k as Record<string, unknown>;
        return [{
          t: clamp(num(q.t), 0, dur),
          x: num(q.x), y: num(q.y),
          width: Math.max(1, num(q.width, 1)), height: Math.max(1, num(q.height, 1)),
        }];
      }).sort((a, b) => a.t - b.t)
    : [];
  return {
    id: typeof r.id === "string" && r.id ? r.id.slice(0, 64) : `ann-${Math.random().toString(36).slice(2, 10)}`,
    kind: r.kind as VideoAnnKind,
    start, end,
    fade: r.fade !== false,
    color: typeof r.color === "string" && /^#[0-9a-fA-F]{6}$/.test(r.color) ? r.color : "#e11d48",
    strokeWidth: clamp(num(r.strokeWidth, 6), 1, 64),
    opacity: clamp(num(r.opacity, 1), 0, 1),
    x: num(r.x), y: num(r.y),
    width: Math.max(1, num(r.width, 200)), height: Math.max(1, num(r.height, 120)),
    x2: num(r.x2), y2: num(r.y2),
    points,
    text: typeof r.text === "string" ? r.text.slice(0, 2000) : "",
    fontSize: clamp(num(r.fontSize, 48), 8, 400),
    value: Math.round(clamp(num(r.value, 1), 0, 9999)),
    ...(r.followKind === "none" || r.followKind === "face" || r.followKind === "text" || r.followKind === "object"
      ? { followKind: r.followKind }
      : {}),
    ...(typeof r.followPattern === "string" && r.followPattern
      ? { followPattern: r.followPattern.slice(0, 500) }
      : {}),
    ...(r.followAll === true ? { followAll: true } : {}),
    ...(r.auto === true ? { auto: true } : {}),
    keyframes,
  };
}

/** 組專案物件（存檔前呼叫；savedAt 由呼叫端給 ISO 字串方便測試）。 */
export function buildVideoProject(opts: {
  duration: number;
  segments: VideoProjectSegment[];
  annotations: VideoAnnotation[];
  lostRanges: Record<string, { start: number; end: number }[]>;
  export: VideoProjectExport;
  playhead: number;
  savedAt: string;
}): VideoProject {
  return {
    format: "screencuta-video-project",
    version: 1,
    duration: opts.duration,
    segments: opts.segments.map((s) => ({ start: s.start, end: s.end })),
    annotations: opts.annotations,
    lostRanges: opts.lostRanges,
    export: opts.export,
    playhead: opts.playhead,
    savedAt: opts.savedAt,
  };
}

export function serializeVideoProject(p: VideoProject): string {
  return JSON.stringify(p);
}

/**
 * 解析專案檔；格式不符 throw（呼叫端明示降級開新剪輯，不默默丟）。
 * 內容逐項淨化：壞段/壞標註剔除、數值夾回影片範圍。
 */
export function parseVideoProject(text: string, duration: number): VideoProject {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new Error("剪輯專案檔不是有效的 JSON");
  }
  if (!raw || typeof raw !== "object") throw new Error("剪輯專案檔格式不正確");
  const r = raw as Record<string, unknown>;
  if (r.format !== "screencuta-video-project" || r.version !== 1) {
    throw new Error("不是 ScreenCutA 影片剪輯專案檔");
  }
  const dur = duration > 0 ? duration : num(r.duration);
  const segments = (Array.isArray(r.segments) ? r.segments : [])
    .slice(0, MAX_SEGMENTS)
    .flatMap((s) => {
      if (!s || typeof s !== "object") return [];
      const q = s as Record<string, unknown>;
      const start = clamp(num(q.start), 0, Math.max(0, dur));
      const end = clamp(num(q.end), 0, Math.max(0, dur));
      return end > start + 0.01 ? [{ start, end }] : [];
    })
    .sort((a, b) => a.start - b.start);
  const annotations = (Array.isArray(r.annotations) ? r.annotations : [])
    .slice(0, MAX_VIDEO_ANNS)
    .flatMap((a) => {
      const ann = sanitizeAnn(a, dur);
      return ann ? [ann] : [];
    });
  const annIds = new Set(annotations.map((a) => a.id));
  const lostRanges: VideoProject["lostRanges"] = {};
  if (r.lostRanges && typeof r.lostRanges === "object") {
    for (const [id, ranges] of Object.entries(r.lostRanges as Record<string, unknown>)) {
      if (!annIds.has(id) || !Array.isArray(ranges)) continue;
      const clean = ranges.slice(0, 200).flatMap((x) => {
        if (!x || typeof x !== "object") return [];
        const q = x as Record<string, unknown>;
        const start = clamp(num(q.start), 0, Math.max(0, dur));
        const end = clamp(num(q.end), 0, Math.max(0, dur));
        return end > start ? [{ start, end }] : [];
      });
      if (clean.length) lostRanges[id] = clean;
    }
  }
  const ex = (r.export && typeof r.export === "object" ? r.export : {}) as Record<string, unknown>;
  const preset: ExportPreset =
    ex.preset === "720p" || ex.preset === "480p" ? ex.preset : "original";
  return {
    format: "screencuta-video-project",
    version: 1,
    duration: dur,
    segments,
    annotations,
    lostRanges,
    export: {
      tab: ex.tab === "gif" ? "gif" : "mp4",
      preset,
      gifPresetId: typeof ex.gifPresetId === "string" ? ex.gifPresetId.slice(0, 32) : "gif-large",
      gifWidth: Math.round(clamp(num(ex.gifWidth, 640), 160, 1920)),
      gifFps: Math.round(clamp(num(ex.gifFps, 12), 1, 30)),
    },
    playhead: clamp(num(r.playhead), 0, Math.max(0, dur)),
    savedAt: typeof r.savedAt === "string" ? r.savedAt : "",
  };
}
