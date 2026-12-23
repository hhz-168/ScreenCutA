// 純函式：.excalidraw 場景淨化（S3）與匯出裁切計算（S4）。
// 不依賴 DOM / Tauri / Excalidraw，可用 node --test 直接測（tests/scene.test.mjs）。

export interface SceneElementLike {
  id?: string;
  type?: string;
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  angle?: number;
  isDeleted?: boolean;
  locked?: boolean;
  link?: string | null;
  fileId?: string | null;
  name?: string | null;
  customData?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface SceneFileLike {
  id?: string;
  mimeType?: string;
  dataURL?: string;
  [key: string]: unknown;
}

/** 底圖辨認標記：元素 name 與 customData 雙標記，存檔後重開仍可辨認。 */
export const BASE_IMAGE_NAME = "screencuta-base-image";
export const BASE_CUSTOM_KEY = "screencutaBase";

// 只准點陣圖 data URL。刻意不收 image/svg+xml（可夾帶 script / 外部參照）。
const ALLOWED_IMAGE_DATA_URL =
  /^data:image\/(png|jpeg|jpg|gif|webp|bmp|x-icon|vnd\.microsoft\.icon);base64,[A-Za-z0-9+/=\s]+$/i;

export function isAllowedImageDataUrl(value: unknown): value is string {
  return typeof value === "string" && ALLOWED_IMAGE_DATA_URL.test(value.trim());
}

export interface SanitizeResult {
  elements: SceneElementLike[];
  files: Record<string, SceneFileLike>;
  removedEmbeddables: number;
  strippedLinks: number;
  removedFiles: number;
  removedImages: number;
}

/**
 * 淨化外部載入的場景（S3）：
 * - 移除 embeddable / iframe / magicframe 元素（可載入任意網址內容）
 * - 清除所有元素的 link（點擊跳外部網址）
 * - files 只保留 data:image/*（點陣圖）base64，https:/blob:/data:text 等一律丟棄，
 *   mimeType 以 dataURL 實際內容為準重寫
 * - fileId 指向已被丟棄檔案的 image 元素一併移除（避免破圖/外部載入嘗試）
 * - customData 只保留底圖標記，其餘丟棄（不信任外部場景夾帶資料）
 * 輸入不被修改（回傳新物件）。
 */
export function sanitizeScene(input: {
  elements?: unknown;
  files?: unknown;
}): SanitizeResult {
  const rawElements: SceneElementLike[] = Array.isArray(input?.elements)
    ? (input.elements as SceneElementLike[])
    : [];
  const rawFiles: Record<string, SceneFileLike> =
    input?.files && typeof input.files === "object" && !Array.isArray(input.files)
      ? (input.files as Record<string, SceneFileLike>)
      : {};

  const files: Record<string, SceneFileLike> = {};
  let removedFiles = 0;
  for (const [key, file] of Object.entries(rawFiles)) {
    if (!file || typeof file !== "object" || !isAllowedImageDataUrl(file.dataURL)) {
      removedFiles++;
      continue;
    }
    const mime = /^data:([^;,]+)/i.exec((file.dataURL as string).trim())?.[1].toLowerCase();
    files[key] = { ...file, id: typeof file.id === "string" ? file.id : key, mimeType: mime };
  }

  let removedEmbeddables = 0;
  let strippedLinks = 0;
  let removedImages = 0;
  const elements: SceneElementLike[] = [];
  for (const el of rawElements) {
    if (!el || typeof el !== "object") continue;
    const type = typeof el.type === "string" ? el.type : "";
    if (type === "embeddable" || type === "iframe" || type === "magicframe") {
      removedEmbeddables++;
      continue;
    }
    if (type === "image") {
      const fid = typeof el.fileId === "string" ? el.fileId : null;
      if (!fid || !(fid in files)) {
        removedImages++;
        continue;
      }
    }
    const copy: SceneElementLike = { ...el };
    if (copy.link != null && copy.link !== "") strippedLinks++;
    copy.link = null;
    const isBase =
      copy.customData != null &&
      typeof copy.customData === "object" &&
      copy.customData[BASE_CUSTOM_KEY] === true;
    copy.customData = isBase ? { [BASE_CUSTOM_KEY]: true } : null;
    elements.push(copy);
  }

  return { elements, files, removedEmbeddables, strippedLinks, removedFiles, removedImages };
}

/** 辨認底圖：優先 customData 標記，其次 name 標記，最後第一張未刪除的 image。 */
export function findBaseImage(
  elements: readonly SceneElementLike[],
): SceneElementLike | null {
  const images = elements.filter((e) => e && e.type === "image" && !e.isDeleted);
  return (
    images.find((e) => e.customData?.[BASE_CUSTOM_KEY] === true) ??
    images.find((e) => e.name === BASE_IMAGE_NAME) ??
    images[0] ??
    null
  );
}

export interface BaseSnapshot {
  id: string;
  x: number;
  y: number;
  width: number;
  height: number;
  angle: number;
}

export function snapshotBase(el: SceneElementLike): BaseSnapshot | null {
  if (!el || typeof el.id !== "string") return null;
  return {
    id: el.id,
    x: num(el.x),
    y: num(el.y),
    width: num(el.width),
    height: num(el.height),
    angle: num(el.angle),
  };
}

function num(v: unknown): number {
  return typeof v === "number" && Number.isFinite(v) ? v : 0;
}

/**
 * 底圖防移動/刪除/縮放/旋轉（S4）：onChange 時呼叫。
 * 若底圖被改動或刪除，回傳還原後的 elements 陣列；無改動回傳 null（避免 updateScene 迴圈）。
 * 底圖元素整個消失（被硬刪）時以 snapshotElement 重新插入最底層（index 0）。
 */
export function restoreBaseElement(
  elements: readonly SceneElementLike[],
  snapshot: BaseSnapshot,
  snapshotElement?: SceneElementLike | null,
): SceneElementLike[] | null {
  const idx = elements.findIndex((e) => e && e.id === snapshot.id);
  if (idx === -1) {
    if (!snapshotElement) return null;
    const restored: SceneElementLike = {
      ...snapshotElement,
      x: snapshot.x,
      y: snapshot.y,
      width: snapshot.width,
      height: snapshot.height,
      angle: snapshot.angle,
      isDeleted: false,
      locked: true,
    };
    return [restored, ...elements];
  }
  const el = elements[idx];
  const drifted =
    el.isDeleted === true ||
    el.locked !== true ||
    num(el.x) !== snapshot.x ||
    num(el.y) !== snapshot.y ||
    num(el.width) !== snapshot.width ||
    num(el.height) !== snapshot.height ||
    num(el.angle) !== snapshot.angle;
  if (!drifted) return null;
  const next = elements.slice();
  next[idx] = {
    ...el,
    x: snapshot.x,
    y: snapshot.y,
    width: snapshot.width,
    height: snapshot.height,
    angle: snapshot.angle,
    isDeleted: false,
    locked: true,
  };
  return next;
}

export interface BoundsLike {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

/** 元素（含旋轉）的軸對齊邊界盒。angle 為弧度，繞元素中心旋轉（Excalidraw 慣例）。 */
export function rotatedAabb(el: {
  x: number;
  y: number;
  width: number;
  height: number;
  angle?: number;
}): BoundsLike {
  const { x, y, width: w, height: h } = el;
  const angle = el.angle ?? 0;
  if (!angle) return { minX: x, minY: y, maxX: x + w, maxY: y + h };
  const cx = x + w / 2;
  const cy = y + h / 2;
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  const corners: Array<[number, number]> = [
    [x, y],
    [x + w, y],
    [x, y + h],
    [x + w, y + h],
  ];
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const [px, py] of corners) {
    const dx = px - cx;
    const dy = py - cy;
    const rx = cx + dx * cos - dy * sin;
    const ry = cy + dx * sin + dy * cos;
    minX = Math.min(minX, rx);
    minY = Math.min(minY, ry);
    maxX = Math.max(maxX, rx);
    maxY = Math.max(maxY, ry);
  }
  return { minX, minY, maxX, maxY };
}

export interface CropPlan {
  /** 輸出 canvas 尺寸（底圖 AABB，四捨五入、至少 1） */
  outWidth: number;
  outHeight: number;
  /** drawImage 來源矩形（export canvas 像素座標，已 clip 到 canvas 範圍） */
  sx: number;
  sy: number;
  sw: number;
  sh: number;
  /** drawImage 目的矩形（輸出 canvas 座標） */
  dx: number;
  dy: number;
  dw: number;
  dh: number;
}

/**
 * 匯出裁切計算（S4）。
 * 前提：exportToCanvas({ exportPadding: 0, getDimensions: (w,h)=>({width:w,height:h,scale:1}) })
 * 產出的 canvas，像素 (0,0) 對應場景座標 commonBounds.min（getCommonBounds，含粗筆觸/
 * 旋轉/箭頭的實際邊界），1 場景單位 = 1 像素。
 * 底圖在匯出當下重讀 x/y/w/h/angle（呼叫端負責），裁切範圍 = 底圖旋轉後 AABB：
 * 標註伸出底圖的部分被裁掉，底圖內遮蔽框位置與像素對齊（原點用 commonBounds 對應，
 * 不再用 min(el.x) 的錯誤算法——粗筆觸/旋轉/負向箭頭時 min(el.x) ≠ 實際邊界）。
 * 來源矩形 clip 到 canvas 內，目的座標同步偏移（canvas 比預期小時不拉伸變形）。
 */
export function computeExportCrop(input: {
  base: { x: number; y: number; width: number; height: number; angle?: number };
  commonBounds: BoundsLike;
  canvasWidth: number;
  canvasHeight: number;
}): CropPlan {
  const aabb = rotatedAabb(input.base);
  const outWidth = Math.max(1, Math.round(aabb.maxX - aabb.minX));
  const outHeight = Math.max(1, Math.round(aabb.maxY - aabb.minY));
  // 底圖 AABB 左上在 export canvas 中的像素位置
  const originX = Math.round(aabb.minX - input.commonBounds.minX);
  const originY = Math.round(aabb.minY - input.commonBounds.minY);

  const sx = Math.max(0, originX);
  const sy = Math.max(0, originY);
  const sw = Math.max(0, Math.min(originX + outWidth, input.canvasWidth) - sx);
  const sh = Math.max(0, Math.min(originY + outHeight, input.canvasHeight) - sy);
  return {
    outWidth,
    outHeight,
    sx,
    sy,
    sw,
    sh,
    dx: sx - originX,
    dy: sy - originY,
    dw: sw,
    dh: sh,
  };
}
