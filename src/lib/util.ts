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
