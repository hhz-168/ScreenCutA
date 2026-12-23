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
