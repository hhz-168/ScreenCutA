// ScreenCutA 自寫標註編輯器的純物件模型。
// SVG 負責物件呈現/選取/縮放；canvas 只在 Editor.svelte 用於馬賽克像素處理與匯出光柵化。
// 本檔不依賴 DOM / Tauri，可由 node --test 直接驗證幾何、undo、專案檔與匯出 SVG。

export type Tool =
  | "select"
  | "rect"
  | "rectFill"
  | "ellipse"
  | "ellipseFill"
  | "text"
  | "arrow"
  | "step"
  | "pen"
  | "mosaic";

export interface Point { x: number; y: number }
export interface Bounds { x: number; y: number; width: number; height: number }

interface BaseAnnotation {
  id: string;
  color: string;
  strokeWidth: number;
  opacity: number;
}

export interface BoxAnnotation extends BaseAnnotation {
  kind: "rect" | "ellipse";
  x: number; y: number; width: number; height: number;
  filled: boolean;
}
export interface ArrowAnnotation extends BaseAnnotation {
  kind: "arrow";
  x1: number; y1: number; x2: number; y2: number;
}
export interface PenAnnotation extends BaseAnnotation {
  kind: "pen";
  points: Point[];
}
export interface TextAnnotation extends BaseAnnotation {
  kind: "text";
  x: number; y: number; width: number; height: number;
  text: string;
  fontSize: number;
}
export interface StepAnnotation extends BaseAnnotation {
  kind: "step";
  x: number; y: number; radius: number;
  value: number;
  fontSize: number;
}
export interface MosaicAnnotation extends BaseAnnotation {
  kind: "mosaic";
  x: number; y: number; width: number; height: number;
  blockSize: number;
  /** 由底圖區域 pixelate 產生的 PNG data URL；匯出/專案檔直接使用。 */
  dataUrl: string;
}

export type Annotation =
  | BoxAnnotation
  | ArrowAnnotation
  | PenAnnotation
  | TextAnnotation
  | StepAnnotation
  | MosaicAnnotation;

export interface ProjectFile {
  format: "screencuta-project";
  version: 1;
  width: number;
  height: number;
  baseImage: string;
  annotations: Annotation[];
}

export const PROJECT_EXTENSION = ".screencut.json";
export const MAX_ANNOTATIONS = 2000;
export const MAX_TOTAL_POINTS = 20000;
export const MAX_IMAGE_DIMENSION = 20000;
export const MAX_IMAGE_PIXELS = 100_000_000;

let idCounter = 0;
export function newId(): string {
  idCounter += 1;
  return `a-${Date.now().toString(36)}-${idCounter.toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export function cloneAnnotations(items: readonly Annotation[]): Annotation[] {
  return JSON.parse(JSON.stringify(items)) as Annotation[];
}

export function boundsOf(a: Annotation): Bounds {
  switch (a.kind) {
    case "rect":
    case "ellipse":
    case "text":
    case "mosaic":
      return { x: a.x, y: a.y, width: a.width, height: a.height };
    case "arrow": {
      const pad = Math.max(8, a.strokeWidth * 2);
      return {
        x: Math.min(a.x1, a.x2) - pad,
        y: Math.min(a.y1, a.y2) - pad,
        width: Math.abs(a.x2 - a.x1) + pad * 2,
        height: Math.abs(a.y2 - a.y1) + pad * 2,
      };
    }
    case "pen": {
      if (a.points.length === 0) return { x: 0, y: 0, width: 0, height: 0 };
      const xs = a.points.map((p) => p.x);
      const ys = a.points.map((p) => p.y);
      const pad = Math.max(4, a.strokeWidth);
      const x = Math.min(...xs) - pad;
      const y = Math.min(...ys) - pad;
      return { x, y, width: Math.max(...xs) - x + pad, height: Math.max(...ys) - y + pad };
    }
    case "step":
      return { x: a.x - a.radius, y: a.y - a.radius, width: a.radius * 2, height: a.radius * 2 };
  }
}

export function translateAnnotation(a: Annotation, dx: number, dy: number): Annotation {
  const c = cloneAnnotations([a])[0];
  switch (c.kind) {
    case "rect": case "ellipse": case "text": case "mosaic": case "step":
      c.x += dx; c.y += dy; break;
    case "arrow":
      c.x1 += dx; c.y1 += dy; c.x2 += dx; c.y2 += dy; break;
    case "pen":
      c.points = c.points.map((p) => ({ x: p.x + dx, y: p.y + dy })); break;
  }
  return c;
}

/** 把物件由 oldBounds 等比映射到 newBounds（8 向縮放共用）。 */
export function resizeAnnotation(a: Annotation, oldBounds: Bounds, newBounds: Bounds): Annotation {
  const c = cloneAnnotations([a])[0];
  const sx = oldBounds.width === 0 ? 1 : newBounds.width / oldBounds.width;
  const sy = oldBounds.height === 0 ? 1 : newBounds.height / oldBounds.height;
  const mapX = (x: number) => newBounds.x + (x - oldBounds.x) * sx;
  const mapY = (y: number) => newBounds.y + (y - oldBounds.y) * sy;
  switch (c.kind) {
    case "rect": case "ellipse": case "mosaic":
      c.x = newBounds.x; c.y = newBounds.y;
      c.width = Math.max(1, newBounds.width); c.height = Math.max(1, newBounds.height);
      break;
    case "text": {
      const ratio = Math.max(0.1, Math.abs(sy));
      c.x = newBounds.x; c.y = newBounds.y;
      c.width = Math.max(10, newBounds.width); c.height = Math.max(10, newBounds.height);
      c.fontSize = clampNumber(c.fontSize * ratio, 8, 512);
      break;
    }
    case "arrow":
      c.x1 = mapX(c.x1); c.y1 = mapY(c.y1); c.x2 = mapX(c.x2); c.y2 = mapY(c.y2);
      break;
    case "pen":
      c.points = c.points.map((p) => ({ x: mapX(p.x), y: mapY(p.y) }));
      break;
    case "step": {
      const r = Math.max(8, Math.min(newBounds.width, newBounds.height) / 2);
      c.x = newBounds.x + newBounds.width / 2;
      c.y = newBounds.y + newBounds.height / 2;
      c.radius = r;
      c.fontSize = Math.max(10, r * 1.05);
      break;
    }
  }
  return c;
}

export type Handle = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";

/** 拖曳把手後的新 bounds；最小尺寸 4px，不翻轉。 */
export function resizeBounds(start: Bounds, handle: Handle, dx: number, dy: number): Bounds {
  let { x, y, width, height } = start;
  const right = x + width;
  const bottom = y + height;
  if (handle.includes("w")) { x = Math.min(x + dx, right - 4); width = right - x; }
  if (handle.includes("e")) { width = Math.max(4, width + dx); }
  if (handle.includes("n")) { y = Math.min(y + dy, bottom - 4); height = bottom - y; }
  if (handle.includes("s")) { height = Math.max(4, height + dy); }
  return { x, y, width, height };
}

/** Ramer–Douglas–Peucker 點簡化，避免畫筆點數爆炸。 */
export function simplifyPoints(points: readonly Point[], epsilon = 1.5): Point[] {
  if (points.length <= 2) return points.map((p) => ({ ...p }));
  const keep = new Array<boolean>(points.length).fill(false);
  keep[0] = keep[points.length - 1] = true;
  const stack: Array<[number, number]> = [[0, points.length - 1]];
  while (stack.length) {
    const [first, last] = stack.pop()!;
    const a = points[first];
    const b = points[last];
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const len = Math.hypot(dx, dy) || 1;
    let maxDist = 0;
    let index = -1;
    for (let i = first + 1; i < last; i++) {
      const dist = Math.abs(dy * points[i].x - dx * points[i].y + b.x * a.y - b.y * a.x) / len;
      if (dist > maxDist) { maxDist = dist; index = i; }
    }
    if (index > 0 && maxDist > epsilon) {
      keep[index] = true;
      stack.push([first, index], [index, last]);
    }
  }
  return points.filter((_, i) => keep[i]).map((p) => ({ ...p }));
}

export function nextStepValue(items: readonly Annotation[]): number {
  let max = 0;
  for (const a of items) if (a.kind === "step") max = Math.max(max, a.value);
  return max + 1;
}

export function estimateTextSize(text: string, fontSize: number): { width: number; height: number } {
  const lines = (text || " ").split("\n");
  const width = Math.max(20, ...lines.map((line) => {
    let w = 0;
    for (const ch of line) w += ch.charCodeAt(0) > 255 ? fontSize : fontSize * 0.58;
    return w;
  }));
  return { width: Math.ceil(width + 8), height: Math.ceil(lines.length * fontSize * 1.25 + 6) };
}

/** 馬賽克縮小後尺寸：每 blockSize px 一格，至少 1 格。 */
export function mosaicGrid(width: number, height: number, blockSize: number): { cols: number; rows: number } {
  const block = Math.max(2, Math.round(blockSize) || 12);
  return {
    cols: Math.max(1, Math.round(Math.max(1, width) / block)),
    rows: Math.max(1, Math.round(Math.max(1, height) / block)),
  };
}

export class History {
  private undoStack: Annotation[][] = [];
  private redoStack: Annotation[][] = [];
  private limit: number;
  constructor(limit = 100) { this.limit = limit; }
  /** 變更前呼叫，保存目前狀態。 */
  push(current: readonly Annotation[]): void {
    this.undoStack.push(cloneAnnotations(current));
    if (this.undoStack.length > this.limit) this.undoStack.shift();
    this.redoStack = [];
  }
  undo(current: readonly Annotation[]): Annotation[] | null {
    const prev = this.undoStack.pop();
    if (!prev) return null;
    this.redoStack.push(cloneAnnotations(current));
    return prev;
  }
  redo(current: readonly Annotation[]): Annotation[] | null {
    const next = this.redoStack.pop();
    if (!next) return null;
    this.undoStack.push(cloneAnnotations(current));
    return next;
  }
  get canUndo(): boolean { return this.undoStack.length > 0; }
  get canRedo(): boolean { return this.redoStack.length > 0; }
}

function clampNumber(v: unknown, min: number, max: number, fallback = min): number {
  const n = typeof v === "number" ? v : Number(v);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}
function finite(v: unknown, fallback = 0): number {
  const n = typeof v === "number" ? v : Number(v);
  return Number.isFinite(n) ? clampNumber(n, -100000, 100000, fallback) : fallback;
}
function validColor(v: unknown): string {
  return typeof v === "string" && /^#[0-9a-fA-F]{6}$/.test(v) ? v : "#e11d48";
}
const IMAGE_DATA_URL = /^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/=]+$/;

function sanitizeAnnotation(raw: unknown, pointBudget: { left: number }): Annotation | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const base: BaseAnnotation = {
    id: typeof r.id === "string" && r.id.length <= 80 ? r.id : newId(),
    color: validColor(r.color),
    strokeWidth: clampNumber(r.strokeWidth, 1, 64, 4),
    opacity: clampNumber(r.opacity, 0.05, 1, 1),
  };
  switch (r.kind) {
    case "rect": case "ellipse":
      return { ...base, kind: r.kind, x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 1, MAX_IMAGE_DIMENSION, 1),
        height: clampNumber(r.height, 1, MAX_IMAGE_DIMENSION, 1), filled: r.filled === true };
    case "arrow":
      return { ...base, kind: "arrow", x1: finite(r.x1), y1: finite(r.y1), x2: finite(r.x2), y2: finite(r.y2) };
    case "pen": {
      if (!Array.isArray(r.points)) return null;
      const points: Point[] = [];
      for (const p of r.points.slice(0, Math.max(0, pointBudget.left))) {
        if (p && typeof p === "object") {
          const q = p as Record<string, unknown>;
          points.push({ x: finite(q.x), y: finite(q.y) });
        }
      }
      pointBudget.left -= points.length;
      return points.length ? { ...base, kind: "pen", points } : null;
    }
    case "text": {
      const text = typeof r.text === "string" ? r.text.slice(0, 2000) : "";
      if (!text.trim()) return null;
      const fontSize = clampNumber(r.fontSize, 8, 512, 28);
      const size = estimateTextSize(text, fontSize);
      return { ...base, kind: "text", x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 10, MAX_IMAGE_DIMENSION, size.width),
        height: clampNumber(r.height, 10, MAX_IMAGE_DIMENSION, size.height), text, fontSize };
    }
    case "step": {
      const radius = clampNumber(r.radius, 8, 512, 18);
      return { ...base, kind: "step", x: finite(r.x), y: finite(r.y), radius,
        value: Math.round(clampNumber(r.value, 1, 9999, 1)),
        fontSize: clampNumber(r.fontSize, 10, 512, radius * 1.05) };
    }
    case "mosaic": {
      const dataUrl = typeof r.dataUrl === "string" && r.dataUrl.length <= 32_000_000 && IMAGE_DATA_URL.test(r.dataUrl)
        ? r.dataUrl : "";
      return { ...base, kind: "mosaic", x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 1, MAX_IMAGE_DIMENSION, 1),
        height: clampNumber(r.height, 1, MAX_IMAGE_DIMENSION, 1),
        blockSize: clampNumber(r.blockSize, 2, 128, 12), dataUrl };
    }
    default:
      return null;
  }
}

export function serializeProject(p: ProjectFile): string {
  return JSON.stringify(p);
}

export function parseProject(text: string): ProjectFile {
  if (text.length > 96_000_000) throw new Error("專案檔太大");
  let raw: unknown;
  try { raw = JSON.parse(text); } catch { throw new Error("專案檔不是有效的 JSON"); }
  if (!raw || typeof raw !== "object") throw new Error("專案檔格式不正確");
  const r = raw as Record<string, unknown>;
  if (r.format !== "screencuta-project" || r.version !== 1) {
    throw new Error("不是 ScreenCutA 專案檔（.screencut.json）");
  }
  const width = typeof r.width === "number" ? Math.round(r.width) : 0;
  const height = typeof r.height === "number" ? Math.round(r.height) : 0;
  if (width < 1 || height < 1 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION || width * height > MAX_IMAGE_PIXELS) throw new Error("專案圖片尺寸不合法");
  if (typeof r.baseImage !== "string" || r.baseImage.length > 90_000_000 || !IMAGE_DATA_URL.test(r.baseImage)) {
    throw new Error("專案底圖不合法");
  }
  if (!Array.isArray(r.annotations) || r.annotations.length > MAX_ANNOTATIONS) {
    throw new Error("專案標註數量不合法");
  }
  const budget = { left: MAX_TOTAL_POINTS };
  const annotations = r.annotations
    .map((a) => sanitizeAnnotation(a, budget))
    .filter((a): a is Annotation => a !== null);
  return { format: "screencuta-project", version: 1, width, height, baseImage: r.baseImage, annotations };
}

function esc(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;").replace(/'/g, "&apos;");
}
function num(n: number): string { return String(Math.round(n * 100) / 100); }

export function arrowHeadPoints(a: ArrowAnnotation): Point[] {
  const angle = Math.atan2(a.y2 - a.y1, a.x2 - a.x1);
  const len = Math.max(14, a.strokeWidth * 4.5);
  const spread = Math.PI / 7;
  return [
    { x: a.x2, y: a.y2 },
    { x: a.x2 - len * Math.cos(angle - spread), y: a.y2 - len * Math.sin(angle - spread) },
    { x: a.x2 - len * Math.cos(angle + spread), y: a.y2 - len * Math.sin(angle + spread) },
  ];
}

function annotationSvg(a: Annotation): string {
  const common = `opacity="${num(a.opacity)}"`;
  switch (a.kind) {
    case "rect":
      return `<rect x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" fill="${a.filled ? a.color : "none"}" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" ${common}/>`;
    case "ellipse":
      return `<ellipse cx="${num(a.x + a.width / 2)}" cy="${num(a.y + a.height / 2)}" rx="${num(a.width / 2)}" ry="${num(a.height / 2)}" fill="${a.filled ? a.color : "none"}" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" ${common}/>`;
    case "arrow": {
      const head = arrowHeadPoints(a).map((p) => `${num(p.x)},${num(p.y)}`).join(" ");
      return `<g ${common}><line x1="${num(a.x1)}" y1="${num(a.y1)}" x2="${num(a.x2)}" y2="${num(a.y2)}" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" stroke-linecap="round"/><polygon points="${head}" fill="${a.color}"/></g>`;
    }
    case "pen": {
      const d = a.points.map((p, i) => `${i === 0 ? "M" : "L"}${num(p.x)} ${num(p.y)}`).join(" ");
      return `<path d="${d}" fill="none" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" stroke-linecap="round" stroke-linejoin="round" ${common}/>`;
    }
    case "text": {
      const lines = a.text.split("\n");
      const tspans = lines.map((line, i) =>
        `<tspan x="${num(a.x + 4)}" dy="${i === 0 ? num(a.fontSize) : num(a.fontSize * 1.25)}">${esc(line) || " "}</tspan>`).join("");
      return `<text x="${num(a.x + 4)}" y="${num(a.y)}" font-family="'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif" font-size="${num(a.fontSize)}" font-weight="700" fill="${a.color}" stroke="#ffffff" stroke-width="${num(Math.max(2, a.fontSize / 8))}" paint-order="stroke" stroke-linejoin="round" ${common}>${tspans}</text>`;
    }
    case "step":
      return `<g ${common}><circle cx="${num(a.x)}" cy="${num(a.y)}" r="${num(a.radius)}" fill="${a.color}" stroke="#ffffff" stroke-width="${num(Math.max(2, a.radius / 7))}"/><text x="${num(a.x)}" y="${num(a.y)}" text-anchor="middle" dominant-baseline="central" font-family="'Segoe UI',sans-serif" font-size="${num(a.fontSize)}" font-weight="800" fill="#ffffff">${a.value}</text></g>`;
    case "mosaic":
      return a.dataUrl
        ? `<image x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" preserveAspectRatio="none" href="${a.dataUrl}" ${common}/>`
        : `<rect x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" fill="#6b7280" ${common}/>`;
  }
}

/** 匯出用完整 SVG：viewBox 恰為截圖像素，超出底圖的標註由 viewport 裁切。 */
export function buildExportSvg(p: ProjectFile): string {
  const body = p.annotations.map(annotationSvg).join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${p.width}" height="${p.height}" viewBox="0 0 ${p.width} ${p.height}"><rect width="${p.width}" height="${p.height}" fill="#ffffff"/><image x="0" y="0" width="${p.width}" height="${p.height}" preserveAspectRatio="none" href="${p.baseImage}"/>${body}</svg>`;
}
