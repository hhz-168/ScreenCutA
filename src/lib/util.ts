// 純函式工具（無 DOM 依賴），node --test 可直接測（tests/util.test.mjs）。

/** 秒 → "m:ss.s"。先四捨五入到 0.1 秒再拆分，避免 59.97 → "0:60.0"。 */
export function fmtTime(s: number): string {
  if (!Number.isFinite(s) || s < 0) s = 0;
  const totalTenths = Math.round(s * 10);
  const m = Math.floor(totalTenths / 600);
  const secTenths = totalTenths - m * 600;
  const sec = Math.floor(secTenths / 10);
  const tenth = secTenths % 10;
  return `${m}:${String(sec).padStart(2, "0")}.${tenth}`;
}

export function clamp(v: number, min: number, max: number): number {
  if (!Number.isFinite(v)) return min;
  return Math.min(max, Math.max(min, v));
}

/** 可折疊側欄寬度（px）：可拖拉調整，持久化於 settings。異常值回預設。 */
export function clampPanelWidth(v: number, min: number, max: number, def: number): number {
  if (!Number.isFinite(v)) return def;
  return Math.round(clamp(v, min, max));
}

/** 左側歷史縮圖直列寬度。 */
export const TAB_STRIP_MIN_W = 72;
export const TAB_STRIP_MAX_W = 320;
export const TAB_STRIP_DEFAULT_W = 104;
export function clampTabStripWidth(v: number): number {
  return clampPanelWidth(v, TAB_STRIP_MIN_W, TAB_STRIP_MAX_W, TAB_STRIP_DEFAULT_W);
}

/** 最左側主選單欄寬度；折疊時固定圖示窄條寬。 */
export const SIDEBAR_MIN_W = 148;
export const SIDEBAR_MAX_W = 360;
export const SIDEBAR_DEFAULT_W = 216;
export const SIDEBAR_COLLAPSED_W = 64;
export function clampSidebarWidth(v: number): number {
  return clampPanelWidth(v, SIDEBAR_MIN_W, SIDEBAR_MAX_W, SIDEBAR_DEFAULT_W);
}

/** 編輯器「裁切」壓平新圖的檔名：capture-YYYYMMDD-HHMMSS.png（本地時間）。 */
export function captureFileName(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `capture-${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}`
    + `-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}.png`;
}

/** 延遲秒數上限 60（UI 與送後端前都夾一次）。 */
export const MAX_DELAY_SECS = 60;
export function clampDelaySecs(v: number): number {
  return Math.round(clamp(v, 0, MAX_DELAY_SECS));
}

export interface TrimParams {
  start: number;
  end: number;
  gifWidth: number;
  gifFps: number;
}

export interface TrimValidation {
  ok: boolean;
  /** i18n key 後綴：invalidRange / invalidGifWidth / invalidGifFps */
  errorKey: "invalidRange" | "invalidGifWidth" | "invalidGifFps" | null;
  value: TrimParams;
}

/**
 * VideoTrim 參數驗證：夾到合法範圍後檢查。
 * duration <= 0（未知）時只檢查 start<end 與非負，不以 duration 夾 end。
 */
export function validateTrimParams(
  input: TrimParams,
  duration: number,
): TrimValidation {
  const dur = Number.isFinite(duration) && duration > 0 ? duration : 0;
  const start = clamp(input.start, 0, dur > 0 ? dur : Number.MAX_SAFE_INTEGER);
  const end = clamp(input.end, 0, dur > 0 ? dur : Number.MAX_SAFE_INTEGER);
  const gifWidth = Math.round(clamp(input.gifWidth, 160, 1920));
  const gifFps = Math.round(clamp(input.gifFps, 1, 30));
  const value: TrimParams = { start, end, gifWidth, gifFps };
  if (!Number.isFinite(input.start) || !Number.isFinite(input.end) || end <= start) {
    return { ok: false, errorKey: "invalidRange", value };
  }
  if (!Number.isFinite(input.gifWidth) || gifWidth !== Math.round(input.gifWidth)) {
    // 超出範圍已被夾回；僅 NaN/Infinity 視為錯誤（上面 clamp 已處理，這裡保留語意）
    if (!Number.isFinite(input.gifWidth)) {
      return { ok: false, errorKey: "invalidGifWidth", value };
    }
  }
  if (!Number.isFinite(input.gifFps)) {
    return { ok: false, errorKey: "invalidGifFps", value };
  }
  return { ok: true, errorKey: null, value };
}

/** overlay 拖曳點夾到視窗範圍內。 */
export function clampPoint(
  x: number,
  y: number,
  width: number,
  height: number,
): { x: number; y: number } {
  return { x: clamp(x, 0, Math.max(0, width)), y: clamp(y, 0, Math.max(0, height)) };
}

export function rectFromPoints(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
): { x: number; y: number; width: number; height: number } {
  return {
    x: Math.min(x1, x2),
    y: Math.min(y1, y2),
    width: Math.abs(x2 - x1),
    height: Math.abs(y2 - y1),
  };
}

/**
 * 事件去重（capture-done / recording-done 可能由 invoke 回傳與事件雙路徑觸發）：
 * 同 key 在 windowMs 內只放行第一次。回傳 true 表示應處理。
 */
export interface VirtualWindow {
  /** 第一列（含 overscan）的索引，0-based。 */
  startRow: number;
  /** 最後一列的下一個索引（exclusive，可直接 slice(startRow, endRow)）。 */
  endRow: number;
  /** startRow 的 y 偏移（px），供絕對定位/transform。 */
  offsetY: number;
  /** 全部列的總高度（px），供捲動容器撐高。 */
  totalHeight: number;
}

/**
 * 虛擬列表視窗計算：由捲動位置算出應渲染的列範圍。
 * 邊界 clamp：負/NaN scrollTop 視為 0、超底時夾到最後一個視窗、
 * totalRows <= 0 或 rowHeight <= 0 時全回 0；overscan 預設 5 列。
 */
export function virtualWindow(opts: {
  scrollTop: number;
  viewportHeight: number;
  rowHeight: number;
  totalRows: number;
  overscan?: number;
}): VirtualWindow {
  const totalRows = Number.isFinite(opts.totalRows)
    ? Math.max(0, Math.floor(opts.totalRows)) : 0;
  const rowHeight = Number.isFinite(opts.rowHeight) && opts.rowHeight > 0
    ? opts.rowHeight : 0;
  if (totalRows === 0 || rowHeight === 0) {
    return { startRow: 0, endRow: 0, offsetY: 0, totalHeight: 0 };
  }
  const totalHeight = totalRows * rowHeight;
  const viewportHeight = Number.isFinite(opts.viewportHeight)
    ? Math.max(0, opts.viewportHeight) : 0;
  const overscan = opts.overscan === undefined
    ? 5
    : Number.isFinite(opts.overscan) ? Math.max(0, Math.floor(opts.overscan)) : 0;
  const maxScroll = Math.max(0, totalHeight - viewportHeight);
  const scrollTop = Number.isFinite(opts.scrollTop)
    ? Math.min(maxScroll, Math.max(0, opts.scrollTop)) : 0;
  const firstVisible = Math.floor(scrollTop / rowHeight);
  const lastVisibleExclusive = Math.ceil((scrollTop + viewportHeight) / rowHeight);
  const startRow = Math.max(0, firstVisible - overscan);
  const endRow = Math.min(totalRows, Math.max(startRow, lastVisibleExclusive + overscan));
  return { startRow, endRow, offsetY: startRow * rowHeight, totalHeight };
}

export function shouldHandleEvent(
  seen: Map<string, number>,
  key: string,
  now: number,
  windowMs = 3000,
): boolean {
  const last = seen.get(key);
  if (last !== undefined && now - last < windowMs) return false;
  seen.set(key, now);
  // 順手清掉過期紀錄，避免 Map 無限長大
  for (const [k, t] of seen) {
    if (now - t >= windowMs) seen.delete(k);
  }
  return true;
}

// ---------- 剪輯一期：保留段（segments）模型 ----------

/**
 * 二期標註燒錄預留：每段可掛 overlay（文字/箭頭/馬賽克等，時間相對段起點）。
 * 一期不實作編輯與燒錄，僅保留結構讓二期不需改資料模型。
 */
export interface SegmentOverlay {
  id: string;
  kind: "text" | "arrow" | "rect" | "mosaic";
  /** 相對段起點的秒數 */
  atSecs: number;
  durationSecs: number;
  x: number;
  y: number;
  width: number;
  height: number;
  text?: string;
  color?: string;
}

/** 一段保留區間（秒）。segments 依時間排序、不重疊；空隙 = 已刪除部分。 */
export interface Segment {
  id: string;
  start: number;
  end: number;
  overlays: SegmentOverlay[];
}

export const MIN_SEGMENT_SECS = 0.05;
export const MAX_SEGMENTS = 64;

let segmentSeq = 0;
export function newSegmentId(): string {
  segmentSeq += 1;
  return `seg-${Date.now().toString(36)}-${segmentSeq}`;
}

export function makeSegment(start: number, end: number): Segment {
  return { id: newSegmentId(), start, end, overlays: [] };
}

/** 保留段總長（匯出後時長）。 */
export function keptDuration(segments: Segment[]): number {
  return segments.reduce((sum, s) => sum + Math.max(0, s.end - s.start), 0);
}

/** 時間點落在哪一段（start<=t<end；t==最後段 end 算最後段）。不在保留段回 null。 */
export function segmentAt(segments: Segment[], t: number): Segment | null {
  for (const s of segments) {
    if (t >= s.start && t < s.end) return s;
  }
  const last = segments[segments.length - 1];
  if (last && Math.abs(t - last.end) < 1e-9) return last;
  return null;
}

/**
 * 播放跳段：t 在保留段內回 t；在刪除空隙回下一段起點；
 * 超過最後段 end 回 null（播放結束/循環由呼叫端決定）。
 */
export function nextKeptTime(segments: Segment[], t: number): number | null {
  for (const s of segments) {
    if (t < s.start) return s.start;
    if (t < s.end) return t;
  }
  return null;
}

/**
 * 在時間點 t 切割：t 嚴格落在某段內部（距兩端 > MIN）才切成兩段，
 * 回傳新清單；切不了（在空隙/太靠近邊界/段數上限）回 null。
 */
export function splitSegmentAt(segments: Segment[], t: number): Segment[] | null {
  if (segments.length >= MAX_SEGMENTS) return null;
  const idx = segments.findIndex(
    (s) => t - s.start > MIN_SEGMENT_SECS && s.end - t > MIN_SEGMENT_SECS,
  );
  if (idx < 0) return null;
  const seg = segments[idx];
  const left: Segment = { ...seg, end: t };
  const right: Segment = { ...makeSegment(t, seg.end), overlays: [] };
  return [...segments.slice(0, idx), left, right, ...segments.slice(idx + 1)];
}

/** 刪除一段（至少保留一段，刪到剩一段回 null）。 */
export function deleteSegment(segments: Segment[], id: string): Segment[] | null {
  if (segments.length <= 1) return null;
  const next = segments.filter((s) => s.id !== id);
  return next.length === segments.length ? null : next;
}

/**
 * 調整選區起訖（雙把手/I/O）：in 點移動第一段起點、out 點移動最後段終點，
 * 夾在 [0,duration] 且不吃掉整段（保留 MIN_SEGMENT_SECS）。
 */
export function setSelectionIn(segments: Segment[], t: number, duration: number): Segment[] {
  if (segments.length === 0) return segments;
  const first = segments[0];
  const start = clamp(t, 0, first.end - MIN_SEGMENT_SECS);
  const capped = duration > 0 ? Math.min(start, duration) : start;
  return [{ ...first, start: capped }, ...segments.slice(1)];
}

export function setSelectionOut(segments: Segment[], t: number, duration: number): Segment[] {
  if (segments.length === 0) return segments;
  const last = segments[segments.length - 1];
  const max = duration > 0 ? duration : Number.MAX_SAFE_INTEGER;
  const end = clamp(t, last.start + MIN_SEGMENT_SECS, max);
  return [...segments.slice(0, -1), { ...last, end }];
}

/** 匯出預設。 */
export type ExportPreset = "original" | "720p" | "480p";
export const EXPORT_PRESETS: ExportPreset[] = ["original", "720p", "480p"];

export interface GifPreset {
  id: string;
  width: number;
  fps: number;
}
export const GIF_PRESETS: GifPreset[] = [
  { id: "gif-large", width: 640, fps: 12 },
  { id: "gif-medium", width: 480, fps: 10 },
  { id: "gif-small", width: 320, fps: 8 },
];

/**
 * 匯出大小估計（bytes，粗估供 UI 顯示）：
 * - original 單段 copy / 多段 re-encode：以來源位元率（或檔案大小/時長）× 保留時長，
 *   re-encode 打 0.85 折（crf18 通常略小於來源）。
 * - 720p/480p：依像素量估目標位元率（720p≈5Mbps、480p≈2.5Mbps，含音訊 160k），
 *   不超過來源位元率。
 * - 來源位元率未知時以解析度估（1080p≈10Mbps 線性縮放）。
 */
export function estimateExportBytes(opts: {
  keptSecs: number;
  preset: ExportPreset;
  segmentCount: number;
  sourceBitrateBps: number;
  width: number;
  height: number;
  hasAudio: boolean;
}): number {
  const secs = Math.max(0, opts.keptSecs);
  if (secs === 0) return 0;
  const pixels = Math.max(0, opts.width) * Math.max(0, opts.height);
  const fallbackBps = pixels > 0 ? (pixels / (1920 * 1080)) * 10_000_000 : 5_000_000;
  const sourceBps = opts.sourceBitrateBps > 0 ? opts.sourceBitrateBps : fallbackBps;
  const audioBps = opts.hasAudio ? 160_000 : 0;
  let bps: number;
  if (opts.preset === "original") {
    bps = opts.segmentCount <= 1 ? sourceBps : sourceBps * 0.85;
  } else {
    const target = (opts.preset === "720p" ? 5_000_000 : 2_500_000) + audioBps;
    bps = Math.min(target, sourceBps);
  }
  return Math.round((bps * secs) / 8);
}

/** GIF 大小粗估：像素×幀數×每像素約 0.35 bytes（palette GIF 經驗值，僅供參考）。 */
export function estimateGifBytes(opts: {
  keptSecs: number;
  width: number;
  fps: number;
  sourceWidth: number;
  sourceHeight: number;
}): number {
  const secs = Math.max(0, opts.keptSecs);
  if (secs === 0 || opts.sourceWidth <= 0) return 0;
  const w = Math.min(opts.width, opts.sourceWidth);
  const h = Math.round((w * opts.sourceHeight) / opts.sourceWidth);
  return Math.round(w * h * opts.fps * secs * 0.35);
}

export function fmtBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** 剪輯播放倍速檔位（下限 0.1 倍慢速看細節/打關鍵幀）。 */
export const PLAYBACK_RATES = [0.1, 0.25, 0.5, 0.75, 1, 1.25, 1.5, 2] as const;

/** 倍速步進一檔（dir +1 快 / -1 慢），到端點停住不循環。 */
export function stepPlaybackRate(rate: number, dir: 1 | -1): number {
  const i = PLAYBACK_RATES.findIndex((r) => Math.abs(r - rate) < 1e-9);
  const cur = i >= 0 ? i : PLAYBACK_RATES.indexOf(1);
  const next = Math.min(PLAYBACK_RATES.length - 1, Math.max(0, cur + dir));
  return PLAYBACK_RATES[next];
}

/** 逐幀步進：依影片實際 fps 吸附幀格（24fps 一幀=1/24），frames 可負。 */
export function frameStepTime(current: number, fps: number, frames: number): number {
  const f = fps > 0 && Number.isFinite(fps) ? fps : 30;
  return Math.max(0, (Math.round(current * f) + frames) / f);
}

/** 時間軸縮放上限（全覽 1x 到逐秒細節）。 */
export const TL_ZOOM_MAX = 20;

/** 依影片長度算最大縮放：可視窗至少約 2 秒，短影片不硬拉。 */
export function maxTimelineZoom(duration: number): number {
  if (!(duration > 0)) return 1;
  return Math.min(TL_ZOOM_MAX, Math.max(1, duration / 2));
}

export function clampTimelineZoom(zoom: number, duration: number): number {
  if (!Number.isFinite(zoom)) return 1;
  return Math.min(maxTimelineZoom(duration), Math.max(1, zoom));
}

/**
 * Ctrl+滾輪縮放時保持游標下的時間點不動：
 * 新 scrollLeft = (舊 scrollLeft + 游標 x) × 倍率比 − 游標 x。
 */
export function zoomAnchorScrollLeft(opts: {
  scrollLeft: number;
  cursorX: number;
  oldZoom: number;
  newZoom: number;
}): number {
  if (opts.oldZoom <= 0) return Math.max(0, opts.scrollLeft);
  return Math.max(
    0,
    (opts.scrollLeft + opts.cursorX) * (opts.newZoom / opts.oldZoom) - opts.cursorX,
  );
}

/** 刻度間隔：依可視秒數挑，畫面約 ≤12 個刻度。 */
export function rulerStepSecs(visibleSecs: number): number {
  const steps = [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600];
  return steps.find((s) => visibleSecs / s <= 12) ?? 600;
}
