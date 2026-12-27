// ScreenCutA 自寫標註編輯器的純物件模型（無界畫布，v0.5.0 起比照 MinorTool）。
// 文件 = 無界平面 + 物件清單：第一張截圖只是普通圖片物件，標註/貼圖可任意超出、座標可為負。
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
  | "mosaic"
  | "curve"
  | "elbow";

export interface Point { x: number; y: number }
export interface Bounds { x: number; y: number; width: number; height: number }

interface BaseAnnotation {
  id: string;
  color: string;
  strokeWidth: number;
  opacity: number;
  /** 圖層自訂名稱（選填；未設定時圖層面板以 annotationSummary 顯示）。 */
  name?: string;
  /** 是否顯示；隱藏的標註不匯出。舊專案檔缺此欄位時視為 true。 */
  visible: boolean;
  /** 是否鎖定（不可選取/移動，由 UI 強制）。舊專案檔缺此欄位時視為 false。 */
  locked: boolean;
  /** 所屬群組 id（單層群組，不巢狀）；未群組時缺省。群組實體見 Group。 */
  groupId?: string;
}

/**
 * 群組實體：把多個物件綁在一起整組移動/縮放/刪除/調圖層。
 * 注意與物件/群組的 locked（鎖定不可動）是兩回事：群組是綁定，locked 是禁止操作。
 * 成員在 annotations 陣列中保持連續區段（圖層面板以節點呈現）。
 */
export interface Group {
  id: string;
  name: string;
  /** 群組隱藏時全部成員不匯出（成員自身 visible 不變）。 */
  visible: boolean;
  /** 群組鎖定時全部成員不可動（成員自身 locked 不變）。 */
  locked: boolean;
}

export const MAX_GROUPS = 500;

/** 手撕邊四邊獨立開關（比照 MinorTool TornTop/Right/Bottom/Left）。 */
export interface TornSides {
  top: boolean;
  right: boolean;
  bottom: boolean;
  left: boolean;
}
export const ALL_TORN_SIDES: TornSides = { top: true, right: true, bottom: true, left: true };
export const NO_TORN_SIDES: TornSides = { top: false, right: false, bottom: false, left: false };
export function anyTornSide(sides: TornSides): boolean {
  return sides.top || sides.right || sides.bottom || sides.left;
}
/** 驗證 tornSides；缺省/不合法時以 fallbackAll 決定四邊全開或全關（舊檔 torn boolean 遷移）。 */
export function sanitizeTornSides(raw: unknown, fallbackAll: boolean): TornSides {
  if (raw && typeof raw === "object") {
    const r = raw as Record<string, unknown>;
    return {
      top: r.top === true, right: r.right === true,
      bottom: r.bottom === true, left: r.left === true,
    };
  }
  return fallbackAll ? { ...ALL_TORN_SIDES } : { ...NO_TORN_SIDES };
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
  /** outline = 白色描邊文字；torn = 手撕紙片底。舊專案檔缺此欄位時視為 outline。 */
  style: "outline" | "torn";
  /** 手撕紙片顏色（#rrggbb）。 */
  paperColor: string;
  /** 手撕紙鋸齒種子（deterministic，同 seed 同形狀）。 */
  seed: number;
  /** 手撕邊四邊開關（style=torn 時生效；舊檔缺此欄位 = 四邊全開）。 */
  tornSides: TornSides;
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
/** 拖曳自由點的平滑曲線（Catmull-Rom，見 curvePath）；arrowHead 為末端箭頭。 */
export interface CurveAnnotation extends BaseAnnotation {
  kind: "curve";
  points: Point[];
  arrowHead: boolean;
}
/**
 * 流程圖直角轉折線：路徑 start → (midX, y1) → (midX, y2) → end，
 * midX = x1 + (x2 - x1) * midRatio，midRatio 範圍 0.05..0.95。
 */
export interface ElbowAnnotation extends BaseAnnotation {
  kind: "elbow";
  x1: number; y1: number; x2: number; y2: number;
  midRatio: number;
  arrowHead: boolean;
  /** 末段方向：h=水平末段（箭頭左右，預設/舊檔）、v=垂直末段（箭頭上下）。 */
  axis?: "h" | "v";
}
/**
 * 圖片物件（第一張截圖與貼上圖片同等地位）；tornSides = 手撕邊四邊開關（clip + 陰影），
 * torn = 任一邊啟用（與 tornSides 同步，保留供舊版讀取），seed 為撕邊 deterministic 種子。
 */
export interface ImageAnnotation extends BaseAnnotation {
  kind: "image";
  x: number; y: number; width: number; height: number;
  dataUrl: string;
  torn: boolean;
  tornSides: TornSides;
  seed: number;
  /**
   * true = 此物件就是 sidecar 對應的截圖檔本身：sidecar 存檔時不內嵌 dataUrl，
   * 載入時由 Editor 以截圖檔內容填回。專案檔（.screencut.json）一律內嵌、不帶此旗標。
   */
  fileRef?: boolean;
}

export type Annotation =
  | BoxAnnotation
  | ArrowAnnotation
  | PenAnnotation
  | TextAnnotation
  | StepAnnotation
  | MosaicAnnotation
  | CurveAnnotation
  | ElbowAnnotation
  | ImageAnnotation;

/**
 * 專案檔 v3（無界畫布＋群組）：物件清單＋群組清單，圖片物件內嵌 dataUrl。
 * parseProject 仍接受 v2（無 groups，物件無 groupId）與
 * v1（width/height/baseImage/baseTorn/baseSeed，遷移時 baseImage 變成
 * (0,0) 的圖片物件插在最底層、原標註座標不變）。
 */
export interface ProjectFile {
  format: "screencuta-project";
  version: 3;
  annotations: Annotation[];
  groups: Group[];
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
    case "image":
      return { x: a.x, y: a.y, width: a.width, height: a.height };
    case "arrow":
    case "elbow": {
      const pts = a.kind === "elbow" ? elbowPoints(a) : [{ x: a.x1, y: a.y1 }, { x: a.x2, y: a.y2 }];
      const pad = Math.max(8, a.strokeWidth * 2);
      const xs = pts.map((p) => p.x);
      const ys = pts.map((p) => p.y);
      return {
        x: Math.min(...xs) - pad,
        y: Math.min(...ys) - pad,
        width: Math.max(...xs) - Math.min(...xs) + pad * 2,
        height: Math.max(...ys) - Math.min(...ys) + pad * 2,
      };
    }
    case "pen":
    case "curve": {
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

/**
 * 視覺邊界：boundsOf 再含描邊/陰影溢出（匯出與 fit 用，避免裁掉陰影與粗描邊）。
 * torn 圖片/文字陰影偏移 (+3,+4)；描邊以 strokeWidth/2 向外；文字描邊約 fontSize/8。
 */
export function visualBoundsOf(a: Annotation): Bounds {
  const b = boundsOf(a);
  let left = 0, top = 0, right = 0, bottom = 0;
  switch (a.kind) {
    case "rect": case "ellipse": {
      const half = a.strokeWidth / 2;
      left = top = right = bottom = half;
      break;
    }
    case "image":
      if (a.torn) { right = 3; bottom = 4; }
      break;
    case "text":
      if (a.style === "torn") { right = 3; bottom = 4; }
      else { const half = Math.max(2, a.fontSize / 8) / 2; left = top = right = bottom = half; }
      break;
    case "step": {
      const half = Math.max(2, a.radius / 7) / 2;
      left = top = right = bottom = half;
      break;
    }
    default:
      break; // arrow/elbow/pen/curve 的 boundsOf 已含 pad；mosaic 無溢出
  }
  return {
    x: b.x - left, y: b.y - top,
    width: b.width + left + right, height: b.height + top + bottom,
  };
}

/** 多個 bounds 的聯集；空陣列回 null。座標可為負，不做任何 clamp。 */
export function unionBounds(list: readonly Bounds[]): Bounds | null {
  if (!list.length) return null;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const b of list) {
    minX = Math.min(minX, b.x);
    minY = Math.min(minY, b.y);
    maxX = Math.max(maxX, b.x + b.width);
    maxY = Math.max(maxY, b.y + b.height);
  }
  return { x: minX, y: minY, width: maxX - minX, height: maxY - minY };
}

/** 可見物件的視覺聯集邊界；無可見物件回 null。 */
export function contentBounds(
  items: readonly Annotation[],
  groups: readonly Group[] = [],
): Bounds | null {
  return unionBounds(visibleAnnotations(items, groups).map(visualBoundsOf));
}

export interface ExportOptions {
  /** 匯出邊界四周額外邊距（px）。 */
  padding?: number;
  /** all = 全部可見內容聯集；firstImage = 僅最底層可見圖片物件的視覺邊界。 */
  scope?: "all" | "firstImage";
  /** transparent = 透明底；white = 白底。 */
  background?: "transparent" | "white";
}

/**
 * 匯出邊界（整數化：x/y 向下取整、右/下向上取整，負座標原樣保留供正規化）。
 * 無可匯出內容回 null。
 */
export function exportBounds(
  items: readonly Annotation[],
  opts: ExportOptions = {},
  groups: readonly Group[] = [],
): Bounds | null {
  const visible = visibleAnnotations(items, groups);
  let bounds: Bounds | null = null;
  if (opts.scope === "firstImage") {
    const first = visible.find((a) => a.kind === "image");
    bounds = first ? visualBoundsOf(first) : contentBounds(items, groups);
  } else {
    bounds = contentBounds(items, groups);
  }
  if (!bounds) return null;
  const padding = Math.max(0, Math.min(512, opts.padding ?? 0));
  const x = Math.floor(bounds.x - padding);
  const y = Math.floor(bounds.y - padding);
  const right = Math.ceil(bounds.x + bounds.width + padding);
  const bottom = Math.ceil(bounds.y + bounds.height + padding);
  return { x, y, width: Math.max(1, right - x), height: Math.max(1, bottom - y) };
}

/** 匯出圖檔格式（存檔視窗副檔名決定）。 */
export type ExportImageFormat = "png" | "jpg";

/**
 * 由使用者在存檔視窗選的路徑決定匯出格式並正規化副檔名：
 * .png → PNG、.jpg/.jpeg → JPG（副檔名保留使用者寫法）；
 * 無副檔名或不支援的副檔名 → 補 .png。回傳最終路徑與格式，
 * 保證副檔名與實際編碼一致。
 */
export function resolveExportImagePath(
  chosenPath: string,
): { path: string; format: ExportImageFormat } {
  const name = chosenPath.split(/[\\/]/).pop() ?? "";
  const ext = name.includes(".") ? name.split(".").pop()?.toLowerCase() : undefined;
  if (ext === "png") return { path: chosenPath, format: "png" };
  if (ext === "jpg" || ext === "jpeg") return { path: chosenPath, format: "jpg" };
  return { path: `${chosenPath}.png`, format: "png" };
}

export interface GroupLabelPos {
  /** 標籤左上角螢幕座標（px，相對 viewport）。 */
  x: number;
  y: number;
  /** 群組框與視野有交集才顯示；完全在視野外隱藏，不貼邊亂飄。 */
  visible: boolean;
  /** 標籤是否被 clamp 進視野（框 top/left 在視野外時貼齊上/左緣）。 */
  clamped: boolean;
}

/**
 * 群組左上標籤位置：平常貼在群組框左上外側（框 top 上方）。
 * 框 top 在視野上方（文件座標為負或捲動後框頂出界）時標籤會被
 * viewport 裁掉看不到也拖不到——改 clamp 貼齊視野上緣、落在框內側；
 * left 出界同理貼齊左緣。框完全在視野外回 visible=false。
 */
export function groupLabelPosition(
  bounds: Bounds,
  pan: Point,
  scale: number,
  viewportWidth: number,
  viewportHeight: number,
  labelWidth = 120,
  labelHeight = 24,
): GroupLabelPos {
  const fx = pan.x + bounds.x * scale;
  const fy = pan.y + bounds.y * scale;
  const fw = bounds.width * scale;
  const fh = bounds.height * scale;
  if (viewportWidth <= 0 || viewportHeight <= 0
    || fx + fw < 0 || fx > viewportWidth || fy + fh < 0 || fy > viewportHeight) {
    return { x: 0, y: 0, visible: false, clamped: false };
  }
  const margin = 4;
  const maxX = Math.max(margin, viewportWidth - Math.min(labelWidth, 240) - margin);
  const x = Math.min(Math.max(fx, margin), maxX);
  // 預設在框 top 外側上方；上方放不下（top 負數/出界）翻到框內側貼上緣
  let y = fy - labelHeight;
  let clamped = x !== fx;
  if (y < margin) {
    y = Math.min(Math.max(fy, margin), Math.max(margin, viewportHeight - labelHeight - margin));
    clamped = true;
  }
  return { x, y, visible: true, clamped };
}

/** 匯出尺寸是否在安全上限內（避免超大聯集邊界爆記憶體）。 */
export function exportSizeOk(bounds: Bounds): boolean {
  return bounds.width >= 1 && bounds.height >= 1
    && bounds.width <= MAX_IMAGE_DIMENSION && bounds.height <= MAX_IMAGE_DIMENSION
    && bounds.width * bounds.height <= MAX_IMAGE_PIXELS;
}

/** 檢視相機：文件座標 → 螢幕座標 = pan + doc * scale。 */
export interface Camera { scale: number; pan: Point }

/** fit 內容邊界到 viewport（四周留 margin，scale 上限 maxScale）；空內容回預設視野。 */
export function fitCamera(
  bounds: Bounds | null,
  viewportWidth: number,
  viewportHeight: number,
  margin = 32,
  maxScale = 2,
): Camera {
  if (!bounds || bounds.width < 1 || bounds.height < 1 || viewportWidth < 10 || viewportHeight < 10) {
    return { scale: 1, pan: { x: viewportWidth / 2, y: viewportHeight / 2 } };
  }
  const scale = Math.min(
    (viewportWidth - margin) / bounds.width,
    (viewportHeight - margin) / bounds.height,
    maxScale,
  );
  const clamped = Math.min(8, Math.max(0.02, scale));
  return {
    scale: clamped,
    pan: {
      x: (viewportWidth - bounds.width * clamped) / 2 - bounds.x * clamped,
      y: (viewportHeight - bounds.height * clamped) / 2 - bounds.y * clamped,
    },
  };
}

/** 以 viewport 內游標位置 (cx, cy) 為中心縮放（該文件點不動）。 */
export function zoomCameraAt(camera: Camera, cx: number, cy: number, factor: number): Camera {
  const next = Math.min(8, Math.max(0.02, camera.scale * factor));
  return {
    scale: next,
    pan: {
      x: cx - ((cx - camera.pan.x) / camera.scale) * next,
      y: cy - ((cy - camera.pan.y) / camera.scale) * next,
    },
  };
}

/** viewport 內螢幕座標 → 文件座標（相機 pan/zoom 逆換算）。 */
export function documentPoint(camera: Camera, sx: number, sy: number): Point {
  return {
    x: (sx - camera.pan.x) / camera.scale,
    y: (sy - camera.pan.y) / camera.scale,
  };
}

/**
 * 編輯器捲軸（單軸）幾何。無界畫布沒有文件尺寸，捲動範圍定義為
 * 內容 bounds 兩端各加 margin（文件單位）：
 * scrollPos = 視野左/上緣的文件座標（= -pan / scale），
 * 可捲範圍 [contentStart - margin, contentEnd + margin - viewSize]。
 * 內容全部可見（範圍反轉）且視野在置中區間內時捲軸隱藏；
 * 使用者拖曳平移超出範圍時，範圍延伸包含目前位置（thumb 貼邊），
 * 捲軸出現且可捲回。thumb 以「總長 = 範圍跨度 + viewSize」換算，
 * 捲動中範圍不隨位置改變，thumb 大小/位置穩定。
 */
export interface ScrollAxis {
  visible: boolean;
  /** thumb 起點佔 track 比例 0..1。 */
  thumbStart: number;
  /** thumb 長度佔 track 比例 0..1（最小長度由 UI 層處理）。 */
  thumbSize: number;
  /** 延伸後的可捲範圍（含目前位置），拖 thumb 換算用。 */
  min: number;
  max: number;
}

export function scrollAxisGeometry(
  contentStart: number,
  contentSize: number,
  viewSize: number,
  scrollPos: number,
  margin: number,
): ScrollAxis {
  const lo = contentStart - margin;
  const hi = contentStart + contentSize + margin - viewSize;
  if (!(viewSize > 0) || !(contentSize > 0)) {
    return { visible: false, thumbStart: 0, thumbSize: 1, min: lo, max: hi };
  }
  const fits = hi <= lo + 0.5;
  if (fits && scrollPos >= hi - 0.5 && scrollPos <= lo + 0.5) {
    return { visible: false, thumbStart: 0, thumbSize: 1, min: lo, max: hi };
  }
  const min = Math.min(lo, hi, scrollPos);
  const max = Math.max(lo, hi, scrollPos);
  const total = max - min + viewSize;
  return {
    visible: true,
    thumbStart: (scrollPos - min) / total,
    thumbSize: Math.min(1, viewSize / total),
    min,
    max,
  };
}

/**
 * 捲動目標位置 clamp：不捲出內容範圍（含 margin）之外；
 * 目前已在範圍外（拖曳平移造成）時不瞬間跳回，只允許往回捲、不再往外。
 * 內容全部可見且視野在置中區間內時不動（回傳目前位置）。
 */
export function clampScrollPos(
  target: number,
  current: number,
  contentStart: number,
  contentSize: number,
  viewSize: number,
  margin: number,
): number {
  const lo = contentStart - margin;
  const hi = contentStart + contentSize + margin - viewSize;
  if (!(viewSize > 0) || !(contentSize > 0)) return current;
  if (hi <= lo + 0.5 && current >= hi - 0.5 && current <= lo + 0.5) return current;
  const min = Math.min(lo, hi, current);
  const max = Math.max(lo, hi, current);
  return Math.min(max, Math.max(min, target));
}

/** 滾輪 delta 正規化為螢幕像素：deltaMode 0=像素、1=行（約 33px）、2=頁。 */
export function wheelDeltaPx(delta: number, deltaMode: number, pageSize: number): number {
  if (deltaMode === 1) return delta * 33;
  if (deltaMode === 2) return delta * Math.max(1, pageSize) * 0.9;
  return delta;
}

/**
 * cut 框選邊界：起訖文件座標正規化（任意拖曳方向）並整數化
 * （左/上向下取整、右/下向上取整，同匯出邊界慣例），
 * 擷取圖尺寸恰為此 bounds 的寬高（1:1 文件像素，與 zoom 無關）。
 */
export function cutSelectionBounds(start: Point, current: Point): Bounds {
  const x = Math.floor(Math.min(start.x, current.x));
  const y = Math.floor(Math.min(start.y, current.y));
  const right = Math.ceil(Math.max(start.x, current.x));
  const bottom = Math.ceil(Math.max(start.y, current.y));
  return { x, y, width: Math.max(0, right - x), height: Math.max(0, bottom - y) };
}

/** cut 框選太小（誤點）：任一邊 < 5 文件像素視為取消，不開新分頁。 */
export function isCutSelectionTooSmall(bounds: Bounds): boolean {
  return bounds.width < 5 || bounds.height < 5;
}

export function translateAnnotation(a: Annotation, dx: number, dy: number): Annotation {
  const c = cloneAnnotations([a])[0];
  switch (c.kind) {
    case "rect": case "ellipse": case "text": case "mosaic": case "step": case "image":
      c.x += dx; c.y += dy; break;
    case "arrow": case "elbow":
      c.x1 += dx; c.y1 += dy; c.x2 += dx; c.y2 += dy; break;
    case "pen": case "curve":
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
    case "rect": case "ellipse": case "mosaic": case "image":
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
    case "arrow": case "elbow":
      // elbow 只映射兩端點，midRatio 不變（轉折點隨端點等比移動）
      c.x1 = mapX(c.x1); c.y1 = mapY(c.y1); c.x2 = mapX(c.x2); c.y2 = mapY(c.y2);
      break;
    case "pen": case "curve":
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

/** 步驟號碼合法範圍 0..9999 整數（可重複編號）；不合法退回 fallback。 */
export function sanitizeStepValue(v: unknown, fallback = 1): number {
  return typeof v === "number" && Number.isFinite(v)
    ? Math.min(9999, Math.max(0, Math.round(v)))
    : fallback;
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

/**
 * 圖層排序：陣列尾端 = 最上層。
 * up = 往上層移一位、down = 往下層移一位、front = 移到尾端、back = 移到開頭。
 * 找不到 id 時回原陣列副本（不 mutate 輸入）。
 */
export function moveLayerOrder(
  items: readonly Annotation[],
  id: string,
  dir: "front" | "back" | "up" | "down",
): Annotation[] {
  const result = [...items];
  const index = result.findIndex((a) => a.id === id);
  if (index < 0) return result;
  const [item] = result.splice(index, 1);
  switch (dir) {
    case "front":
      result.push(item);
      break;
    case "back":
      result.unshift(item);
      break;
    case "up":
      result.splice(Math.min(index + 1, result.length), 0, item);
      break;
    case "down":
      result.splice(Math.max(index - 1, 0), 0, item);
      break;
  }
  return result;
}

/**
 * 圖層面板拖曳排序：把 fromId 移到 toId 的陣列位置之前（placeAfter=false）
 * 或之後（placeAfter=true）。找不到任一 id 或兩者相同時回原陣列副本。
 */
export function reorderAnnotations(
  items: readonly Annotation[],
  fromId: string,
  toId: string,
  placeAfter: boolean,
): Annotation[] {
  const result = [...items];
  if (fromId === toId) return result;
  const fromIndex = result.findIndex((a) => a.id === fromId);
  if (fromIndex < 0 || !result.some((a) => a.id === toId)) return result;
  const [item] = result.splice(fromIndex, 1);
  const toIndex = result.findIndex((a) => a.id === toId);
  result.splice(placeAfter ? toIndex + 1 : toIndex, 0, item);
  return result;
}


// ---- 群組（單層，不巢狀）----

/** 某群組的全部成員（陣列順序＝圖層順序）。 */
export function groupMembers(items: readonly Annotation[], groupId: string): Annotation[] {
  return items.filter((a) => a.groupId === groupId);
}

/**
 * 把選取 id 展開為整組：任一成員被選到就包含全組。
 * enteredGroupId 模式下不展開（群組內單獨編輯成員）。
 */
export function expandSelectionToGroups(
  items: readonly Annotation[],
  ids: readonly string[],
  enteredGroupId: string | null = null,
): string[] {
  if (enteredGroupId) return [...ids];
  const byId = new Map(items.map((a) => [a.id, a]));
  const result = new Set(ids);
  for (const id of ids) {
    const gid = byId.get(id)?.groupId;
    if (gid) for (const m of items) if (m.groupId === gid) result.add(m.id);
  }
  return items.filter((a) => result.has(a.id)).map((a) => a.id);
}

/**
 * 整理群組完整性：成員 <2 的群組自動解散、引用不存在群組的 groupId 移除、
 * 群組 id 去重、成員重排為連續區段（保持相對順序，區段位置取原最上層成員處）。
 * 回傳全新陣列，不 mutate 輸入。
 */
export function normalizeGroups(
  items: readonly Annotation[],
  groups: readonly Group[],
): { annotations: Annotation[]; groups: Group[] } {
  const seen = new Set<string>();
  const validGroups: Group[] = [];
  for (const g of groups) {
    if (!g || typeof g.id !== "string" || !g.id || g.id.length > 80 || seen.has(g.id)) continue;
    seen.add(g.id);
    validGroups.push({
      id: g.id,
      name: typeof g.name === "string" ? g.name.slice(0, 80) : "",
      visible: g.visible !== false,
      locked: g.locked === true,
    });
    if (validGroups.length >= MAX_GROUPS) break;
  }
  const counts = new Map<string, number>();
  for (const a of items) {
    if (a.groupId && seen.has(a.groupId)) counts.set(a.groupId, (counts.get(a.groupId) ?? 0) + 1);
  }
  const kept = validGroups.filter((g) => (counts.get(g.id) ?? 0) >= 2);
  const keptIds = new Set(kept.map((g) => g.id));
  let annotations = items.map((a) => {
    if (a.groupId && !keptIds.has(a.groupId)) {
      const { groupId: _drop, ...rest } = a;
      // 群組不存在/自動解散：成員預設鎖定隨群組消失，恢復未鎖定
      return { ...rest, locked: false } as Annotation;
    }
    return a;
  });
  // 連續化：逐群組把成員收攏到最上層成員的位置
  for (const g of kept) {
    const members = annotations.filter((a) => a.groupId === g.id);
    if (members.length < 2) continue;
    const lastIndex = annotations.reduce(
      (acc, a, i) => (a.groupId === g.id ? i : acc), -1);
    const rest = annotations.filter((a) => a.groupId !== g.id);
    // 插入點：原 lastIndex 之前非成員的數量
    const insertAt = annotations.slice(0, lastIndex + 1)
      .filter((a) => a.groupId !== g.id).length;
    annotations = [...rest.slice(0, insertAt), ...members, ...rest.slice(insertAt)];
  }
  return { annotations, groups: kept };
}

export interface GroupResult {
  annotations: Annotation[];
  groups: Group[];
  groupId: string | null;
}

/**
 * 把選取物件群組化：選取含既有群組成員時整組併入（舊群組解散，維持單層）。
 * 成員收攏為連續區段（位置取選取中最上層者），且預設 locked=true
 * （鎖定=位置鎖定：單獨不可位移，但樣式可改；整組移動/縮放仍帶著相對位移）。
 * 選取 <2 回 groupId null 不變更。
 */
export function createGroup(
  items: readonly Annotation[],
  groups: readonly Group[],
  ids: readonly string[],
  name = "",
): GroupResult {
  const expanded = expandSelectionToGroups(items, ids);
  if (expanded.length < 2) {
    return { annotations: [...items], groups: [...groups], groupId: null };
  }
  const groupId = newId();
  const idSet = new Set(expanded);
  const absorbed = new Set(
    items.filter((a) => idSet.has(a.id) && a.groupId).map((a) => a.groupId as string),
  );
  const members = items
    .filter((a) => idSet.has(a.id))
    // 群組化後成員預設鎖定：單獨不可拖拉/編輯，整組移動仍相對位移
    .map((a) => ({ ...a, groupId, locked: true }));
  const rest = items.filter((a) => !idSet.has(a.id));
  const lastIndex = items.reduce((acc, a, i) => (idSet.has(a.id) ? i : acc), -1);
  const insertAt = items.slice(0, lastIndex + 1).filter((a) => !idSet.has(a.id)).length;
  const annotations = [...rest.slice(0, insertAt), ...members, ...rest.slice(insertAt)];
  const nextGroups = [
    ...groups.filter((g) => !absorbed.has(g.id)),
    { id: groupId, name: name.slice(0, 80), visible: true, locked: false },
  ];
  return { annotations, groups: nextGroups, groupId };
}

/** 解散指定群組（成員 groupId 移除、順序不變，預設鎖定一併解除）。 */
export function ungroup(
  items: readonly Annotation[],
  groups: readonly Group[],
  groupIds: readonly string[],
): { annotations: Annotation[]; groups: Group[] } {
  const drop = new Set(groupIds);
  return {
    annotations: items.map((a) => {
      if (a.groupId && drop.has(a.groupId)) {
        const { groupId: _drop, ...rest } = a;
        return { ...rest, locked: false } as Annotation;
      }
      return a;
    }),
    groups: groups.filter((g) => !drop.has(g.id)),
  };
}

/**
 * 單一成員離開群組（子元件右鍵「離開群組」，不是解除整個群組）：
 * 該元件變獨立、自動解鎖，圖層移到群組區段外相鄰處（區段上緣外側）。
 * 離開後群組只剩 1 成員時自動解除群組（該成員一併解鎖、群組實體移除）。
 * 物件不存在或不在群組內時原樣回傳。
 */
export function leaveGroup(
  items: readonly Annotation[],
  groups: readonly Group[],
  id: string,
): { annotations: Annotation[]; groups: Group[] } {
  const leaving = items.find((a) => a.id === id);
  if (!leaving?.groupId) {
    return { annotations: [...items], groups: [...groups] };
  }
  const gid = leaving.groupId;
  const { groupId: _drop, ...rest } = leaving;
  const freed = { ...rest, locked: false } as Annotation;
  const remaining = items.filter((a) => a.id !== id);
  const remainingMemberIds = new Set(
    remaining.filter((a) => a.groupId === gid).map((a) => a.id),
  );
  let nextGroups = [...groups];
  let next = remaining;
  if (remainingMemberIds.size < 2) {
    // 剩 1 成員（或 0）：群組自動解除，剩餘成員解鎖
    next = remaining.map((a) => {
      if (a.groupId !== gid) return a;
      const { groupId: _d, ...r } = a;
      return { ...r, locked: false } as Annotation;
    });
    nextGroups = groups.filter((g) => g.id !== gid);
  }
  // 插入點：群組區段（或解散後剩餘成員）最上層的外側相鄰處
  const segmentIdx = next
    .map((a, i) => (remainingMemberIds.has(a.id) ? i : -1))
    .filter((i) => i >= 0);
  const insertAt = segmentIdx.length
    ? Math.max(...segmentIdx) + 1
    : Math.min(items.findIndex((a) => a.id === id), next.length);
  const annotations = [...next.slice(0, insertAt), freed, ...next.slice(insertAt)];
  return { annotations, groups: nextGroups };
}

/**
 * 群組圖層外框邊界：成員視覺邊界聯集（含描邊溢出），外加 padding。
 * 群組是圖層容器：外框/標籤拖移移整組，成員本身仍可單獨點選拖移。
 * 無成員回 null。
 */
export function groupBounds(
  items: readonly Annotation[],
  groupId: string,
  padding = 0,
): Bounds | null {
  const members = groupMembers(items, groupId);
  if (!members.length) return null;
  let result: Bounds | null = null;
  for (const a of members) {
    const b = visualBoundsOf(a);
    result = result
      ? {
          x: Math.min(result.x, b.x), y: Math.min(result.y, b.y),
          width: Math.max(result.x + result.width, b.x + b.width) - Math.min(result.x, b.x),
          height: Math.max(result.y + result.height, b.y + b.height) - Math.min(result.y, b.y),
        }
      : b;
  }
  if (!result) return null;
  return {
    x: result.x - padding, y: result.y - padding,
    width: result.width + padding * 2, height: result.height + padding * 2,
  };
}

/**
 * 群組右鍵選單動作組裝：解除群組只有左上群組 tab 右鍵才有；
 * 外框/圖層面板群組列右鍵只有複製/刪除。右鍵選單一律無「複製一份」
 * （再製只留 Ctrl+D 快捷鍵）。
 */
export function groupContextActions(fromTab: boolean): Array<"ungroup" | "copy" | "delete"> {
  return fromTab ? ["ungroup", "copy", "delete"] : ["copy", "delete"];
}

/**
 * 物件右鍵選單的群組動作：子元件是「離開群組」（只退出自己），
 * 非群組成員無解除群組項目（解除整個群組只在群組 tab 右鍵）。
 */
export function objectContextGroupAction(inGroup: boolean): "leaveGroup" | null {
  return inGroup ? "leaveGroup" : null;
}

/** 選取是否恰好等於某群組的全部成員（選群組圖層 vs 選單一成員的區別）。 */
export function isWholeGroupSelected(
  items: readonly Annotation[],
  ids: readonly string[],
  groupId: string,
): boolean {
  const members = groupMembers(items, groupId);
  if (members.length < 2 || ids.length !== members.length) return false;
  const idSet = new Set(ids);
  return members.every((m) => idSet.has(m.id));
}

/** 選取中涉及的群組 id 清單。 */
export function selectedGroupIds(
  items: readonly Annotation[],
  ids: readonly string[],
): string[] {
  const idSet = new Set(ids);
  return [...new Set(
    items.filter((a) => idSet.has(a.id) && a.groupId).map((a) => a.groupId as string),
  )];
}

/**
 * 整組/多選縮放：把 ids 物件由 oldBounds 映射到 newBounds（相對位置等比）。
 * 每成員以自身 bounds 映射後 resizeAnnotation；線寬/馬賽克格以平均縮放比調整
 * （字級由 resizeAnnotation 依 sy 調整、step 半徑依新尺寸）。
 */
export function scaleAnnotations(
  items: readonly Annotation[],
  ids: readonly string[],
  oldBounds: Bounds,
  newBounds: Bounds,
): Annotation[] {
  const idSet = new Set(ids);
  const sx = oldBounds.width === 0 ? 1 : newBounds.width / oldBounds.width;
  const sy = oldBounds.height === 0 ? 1 : newBounds.height / oldBounds.height;
  const strokeScale = Math.sqrt(Math.abs(sx * sy)) || 1;
  return items.map((a) => {
    if (!idSet.has(a.id)) return a;
    const b = boundsOf(a);
    const mapped: Bounds = {
      x: newBounds.x + (b.x - oldBounds.x) * sx,
      y: newBounds.y + (b.y - oldBounds.y) * sy,
      width: Math.max(1, b.width * Math.abs(sx)),
      height: Math.max(1, b.height * Math.abs(sy)),
    };
    let next = resizeAnnotation(a, b, mapped);
    next = {
      ...next,
      strokeWidth: clampNumber(next.strokeWidth * strokeScale, 1, 64, next.strokeWidth),
    } as Annotation;
    if (next.kind === "mosaic") {
      next = { ...next, blockSize: clampNumber(next.blockSize * strokeScale, 2, 128, next.blockSize) };
    }
    return next;
  });
}

/**
 * 圖層單位移動：把選取（應已展開整組）視為連續單位整體移 front/back/up/down。
 * up/down 與相鄰單位（整組或單物件）交換，不拆散任何群組。
 */
export function moveSelectionLayer(
  items: readonly Annotation[],
  ids: readonly string[],
  dir: "front" | "back" | "up" | "down",
): Annotation[] {
  const idSet = new Set(ids);
  // 只選到群組的部分成員：圖層移動限制在群組區段內（成員相對排序），
  // 不把成員拉出群組圖層；整組移動要選群組圖層（全成員）才成立。
  const partialGroupIds = selectedGroupIds(items, ids).filter(
    (gid) => !groupMembers(items, gid).every((m) => idSet.has(m.id)),
  );
  if (partialGroupIds.length === 1 && ids.length === 1) {
    const gid = partialGroupIds[0];
    const memberIdx = items.map((a, i) => (a.groupId === gid ? i : -1)).filter((i) => i >= 0);
    const from = items.findIndex((a) => a.id === ids[0]);
    const lo = Math.min(...memberIdx);
    const hi = Math.max(...memberIdx);
    const to = dir === "front" ? hi : dir === "back" ? lo
      : dir === "up" ? Math.min(hi, from + 1) : Math.max(lo, from - 1);
    if (to === from) return [...items];
    const result = [...items];
    const [item] = result.splice(from, 1);
    result.splice(to, 0, item);
    return result;
  }
  const selected = items.filter((a) => idSet.has(a.id));
  if (!selected.length) return [...items];
  const rest = items.filter((a) => !idSet.has(a.id));
  if (dir === "front") return [...rest, ...selected];
  if (dir === "back") return [...selected, ...rest];
  // up/down：找選取區段邊界外的相鄰單位（同群組連續段或單物件）
  const indices = items.map((a, i) => (idSet.has(a.id) ? i : -1)).filter((i) => i >= 0);
  const minI = Math.min(...indices);
  const maxI = Math.max(...indices);
  if (dir === "up") {
    if (maxI >= items.length - 1) return [...items];
    const neighbor = items[maxI + 1];
    const unitIds = neighbor.groupId
      ? new Set(items.filter((a) => a.groupId === neighbor.groupId).map((a) => a.id))
      : new Set([neighbor.id]);
    const unit = items.filter((a) => unitIds.has(a.id));
    const others = items.filter((a) => !idSet.has(a.id) && !unitIds.has(a.id));
    const insertAt = items.slice(0, minI).filter((a) => !idSet.has(a.id) && !unitIds.has(a.id)).length;
    return [...others.slice(0, insertAt), ...unit, ...selected, ...others.slice(insertAt)];
  }
  if (minI <= 0) return [...items];
  const neighbor = items[minI - 1];
  const unitIds = neighbor.groupId
    ? new Set(items.filter((a) => a.groupId === neighbor.groupId).map((a) => a.id))
    : new Set([neighbor.id]);
  const unit = items.filter((a) => unitIds.has(a.id));
  const others = items.filter((a) => !idSet.has(a.id) && !unitIds.has(a.id));
  const insertAt = items.slice(0, minI).filter((a) => !idSet.has(a.id) && !unitIds.has(a.id)).length;
  return [...others.slice(0, insertAt), ...selected, ...unit, ...others.slice(insertAt)];
}

/**
 * 複製物件（貼上/再製）：新 id、位移 offset；完整包含的群組給新 groupId
 * 並回傳新群組實體（名稱沿用），只複製部分成員則不帶群組。
 */
export function cloneForPaste(
  copied: readonly Annotation[],
  sourceGroups: readonly Group[],
  allItems: readonly Annotation[],
  offset = 16,
): { annotations: Annotation[]; groups: Group[] } {
  const copiedIds = new Set(copied.map((a) => a.id));
  const remap = new Map<string, string>();
  const newGroups: Group[] = [];
  for (const g of sourceGroups) {
    const members = allItems.filter((a) => a.groupId === g.id);
    if (members.length >= 2 && members.every((m) => copiedIds.has(m.id))) {
      const nid = newId();
      remap.set(g.id, nid);
      newGroups.push({ ...g, id: nid });
    }
  }
  const annotations = copied.map((a) => {
    const copy = translateAnnotation(cloneAnnotations([a])[0], offset, offset);
    copy.id = newId();
    if (copy.groupId && remap.has(copy.groupId)) {
      copy.groupId = remap.get(copy.groupId);
      copy.locked = true; // 貼上/再製成群組：成員預設鎖定（同群組化）
    } else {
      delete copy.groupId;
      copy.locked = false;
    }
    return copy;
  });
  return { annotations, groups: newGroups };
}

/** 只保留可見標註（visible 缺省視為可見）。 */
export function visibleAnnotations(
  items: readonly Annotation[],
  groups: readonly Group[] = [],
): Annotation[] {
  const hiddenGroups = new Set(groups.filter((g) => g.visible === false).map((g) => g.id));
  return items.filter((a) => a.visible !== false && !(a.groupId && hiddenGroups.has(a.groupId)));
}

/**
 * 物件有效鎖定（位置鎖定）：自身 locked 或所屬群組 locked。
 * 鎖定只擋單獨位移（拖拉/方向鍵/縮放把手）與單獨刪除；
 * 顏色/線寬/字級/透明度/手撕邊等樣式、文字內容編輯照樣可改。
 * 整組操作不看成員 locked（鎖定成員隨群組相對位移）。
 */
export function isLocked(a: Annotation, groups: readonly Group[] = []): boolean {
  if (a.locked) return true;
  return !!a.groupId && groups.some((g) => g.id === a.groupId && g.locked);
}

/** 物件有效可見：自身 visible 且所屬群組未隱藏。 */
export function isVisible(a: Annotation, groups: readonly Group[] = []): boolean {
  if (a.visible === false) return false;
  return !(a.groupId && groups.some((g) => g.id === a.groupId && g.visible === false));
}

/** 圖層面板的預設顯示名稱：text 取首行前 24 字、step 為 `#value`、其他為 kind。 */
export function annotationSummary(a: Annotation): string {
  switch (a.kind) {
    case "text":
      return a.text.split("\n")[0].slice(0, 24);
    case "step":
      return `#${a.value}`;
    case "curve":
    case "elbow":
    case "image":
      return a.kind;
    default:
      return a.kind;
  }
}

/** mulberry32 PRNG：同 seed 同序列，供手撕紙鋸齒 deterministic 產生。 */
function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * 手撕紙片的鋸齒閉合路徑（SVG path d）。
 * 種子固定 deterministic（同 seed 同結果）；所有點都在 bounds 內，
 * 鋸齒深度約 min(9, min(w,h)*0.08)。
 * sides 決定哪幾邊撕：啟用邊鋸齒內縮，未啟用邊為直線（貼齊 bounds）。
 * 角落點：相鄰兩邊只要有一邊撕，該軸就內縮，避免撕邊與直邊交界突出。
 */
export function tornPaperPath(
  x: number,
  y: number,
  width: number,
  height: number,
  seed: number,
  sides: TornSides = ALL_TORN_SIDES,
): string {
  const w = Math.max(0, width);
  const h = Math.max(0, height);
  const depth = Math.min(9, Math.min(w, h) * 0.08);
  const rand = mulberry32(Math.round(seed) || 0);
  const inset = () => depth * (0.25 + rand() * 0.75);
  const segmentsX = Math.max(2, Math.min(32, Math.round(w / 22)));
  const segmentsY = Math.max(2, Math.min(32, Math.round(h / 22)));
  const points: Point[] = [];
  const push = (px: number, py: number) => {
    const last = points[points.length - 1];
    if (!last || Math.abs(last.x - px) > 0.001 || Math.abs(last.y - py) > 0.001) {
      points.push({ x: px, y: py });
    }
  };
  // 上邊：左 → 右
  if (sides.top) {
    for (let i = 0; i <= segmentsX; i++) {
      const px = i === 0
        ? x + (sides.left ? inset() : 0)
        : i === segmentsX ? x + w - (sides.right ? inset() : 0) : x + (w * i) / segmentsX;
      push(px, y + inset());
    }
  } else {
    push(x + (sides.left ? inset() : 0), y);
    push(x + w - (sides.right ? inset() : 0), y);
  }
  // 右邊：上 → 下
  if (sides.right) {
    for (let i = 1; i <= segmentsY; i++) {
      const py = i === segmentsY ? y + h - (sides.bottom ? inset() : 0) : y + (h * i) / segmentsY;
      push(x + w - inset(), py);
    }
  } else {
    push(x + w, y + (sides.top ? inset() : 0));
    push(x + w, y + h - (sides.bottom ? inset() : 0));
  }
  // 下邊：右 → 左
  if (sides.bottom) {
    for (let i = 1; i <= segmentsX; i++) {
      const px = i === segmentsX ? x + (sides.left ? inset() : 0) : x + w - (w * i) / segmentsX;
      push(px, y + h - inset());
    }
  } else {
    push(x + w - (sides.right ? inset() : 0), y + h);
    push(x + (sides.left ? inset() : 0), y + h);
  }
  // 左邊：下 → 上（不重複左下角與左上角）
  if (sides.left) {
    for (let i = 1; i < segmentsY; i++) {
      push(x + inset(), y + h - (h * i) / segmentsY);
    }
  } else {
    // 左下角（下邊撕時內縮）；左上角即起點，不重複
    push(x, y + h - (sides.bottom ? inset() : 0));
  }
  const d = points
    .map((p, i) => `${i === 0 ? "M" : "L"}${num(p.x)} ${num(p.y)}`)
    .join(" ");
  return `${d} Z`;
}

/**
 * 依 estimateTextSize 相同的字寬估計換行（CJK = fontSize、其他 = 0.58*fontSize）。
 * 保留顯式換行；優先在空白處斷行，超長單字硬切；空字串回 [""]。
 */
export function wrapTextLines(text: string, fontSize: number, maxWidth: number): string[] {
  if (text === "") return [""];
  const limit = Math.max(1, maxWidth);
  const charWidth = (ch: string) => (ch.charCodeAt(0) > 255 ? fontSize : fontSize * 0.58);
  const lines: string[] = [];
  for (const segment of text.split("\n")) {
    if (segment === "") {
      lines.push("");
      continue;
    }
    let rest = [...segment];
    while (rest.length > 0) {
      // 能放進 maxWidth 的最長前綴（至少 1 字，超長單字由此硬切）
      let fit = 0;
      let width = 0;
      while (fit < rest.length && (fit === 0 || width + charWidth(rest[fit]) <= limit)) {
        width += charWidth(rest[fit]);
        fit += 1;
      }
      if (fit >= rest.length) {
        lines.push(rest.join(""));
        break;
      }
      if (rest[fit] === " ") {
        lines.push(rest.slice(0, fit).join(""));
        rest = rest.slice(fit + 1);
        continue;
      }
      const lastSpace = rest.slice(0, fit).lastIndexOf(" ");
      if (lastSpace > 0) {
        lines.push(rest.slice(0, lastSpace).join(""));
        rest = rest.slice(lastSpace + 1);
        while (rest[0] === " ") rest = rest.slice(1);
      } else {
        lines.push(rest.slice(0, fit).join(""));
        rest = rest.slice(fit);
      }
    }
  }
  return lines.length ? lines : [""];
}

/** 馬賽克縮小後尺寸：每 blockSize px 一格，至少 1 格。 */
export function mosaicGrid(width: number, height: number, blockSize: number): { cols: number; rows: number } {
  const block = Math.max(2, Math.round(blockSize) || 12);
  return {
    cols: Math.max(1, Math.round(Math.max(1, width) / block)),
    rows: Math.max(1, Math.round(Math.max(1, height) / block)),
  };
}

/**
 * 自由點平滑曲線的 SVG path d（Catmull-Rom 轉 cubic bezier，張力 1/6）。
 * 退化處理：0 點回 ""、1 點回 "M x y"、2 點回直線 "M … L …"。
 */
export function curvePath(points: readonly Point[]): string {
  if (points.length === 0) return "";
  const [first] = points;
  if (points.length === 1) return `M${num(first.x)} ${num(first.y)}`;
  if (points.length === 2) {
    return `M${num(first.x)} ${num(first.y)} L${num(points[1].x)} ${num(points[1].y)}`;
  }
  let d = `M${num(first.x)} ${num(first.y)}`;
  for (let i = 0; i < points.length - 1; i++) {
    const p0 = points[i - 1] ?? points[i];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[i + 2] ?? p2;
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = p1.y + (p2.y - p0.y) / 6;
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = p2.y - (p3.y - p1.y) / 6;
    d += ` C${num(c1x)} ${num(c1y)} ${num(c2x)} ${num(c2y)} ${num(p2.x)} ${num(p2.y)}`;
  }
  return d;
}

/** elbow 四點路徑：start → (midX, y1) → (midX, y2) → end（相鄰段必為水平/垂直）。 */
export function elbowPoints(
  a: Pick<ElbowAnnotation, "x1" | "y1" | "x2" | "y2" | "midRatio" | "axis">,
): Point[] {
  const ratio = clampNumber(a.midRatio, 0.05, 0.95, 0.5);
  if (a.axis === "v") {
    const midY = a.y1 + (a.y2 - a.y1) * ratio;
    return [
      { x: a.x1, y: a.y1 },
      { x: a.x1, y: midY },
      { x: a.x2, y: midY },
      { x: a.x2, y: a.y2 },
    ];
  }
  const midX = a.x1 + (a.x2 - a.x1) * ratio;
  return [
    { x: a.x1, y: a.y1 },
    { x: midX, y: a.y1 },
    { x: midX, y: a.y2 },
    { x: a.x2, y: a.y2 },
  ];
}

/** 依滑鼠 offset 判斷 elbow 末段方向：垂直位移較大 → v（箭頭上下），否則 h（左右）。 */
export function elbowAxisForOffset(dx: number, dy: number): "h" | "v" {
  return Math.abs(dy) > Math.abs(dx) ? "v" : "h";
}

function distToSeg(p: Point, a: Point, b: Point): number {
  const dx = b.x - a.x, dy = b.y - a.y;
  const lenSq = dx * dx + dy * dy;
  const t = lenSq === 0 ? 0 : Math.min(1, Math.max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / lenSq));
  return Math.hypot(p.x - (a.x + dx * t), p.y - (a.y + dy * t));
}

/**
 * 點是否落在線類元件（arrow/elbow/curve/pen）本體附近。
 * 選取後邊控制點常壓在箭身命中區上，拖本體應移動而非縮放（判定用）。
 */
export function nearAnnotationPath(a: Annotation, point: Point, tol: number): boolean {
  let pts: Point[] = [];
  if (a.kind === "arrow") pts = [{ x: a.x1, y: a.y1 }, { x: a.x2, y: a.y2 }];
  else if (a.kind === "elbow") pts = elbowPoints(a);
  else if (a.kind === "curve" || a.kind === "pen") pts = a.points;
  else return false;
  for (let i = 0; i + 1 < pts.length; i++) {
    if (distToSeg(point, pts[i], pts[i + 1]) <= tol) return true;
  }
  return pts.length === 1 && Math.hypot(point.x - pts[0].x, point.y - pts[0].y) <= tol;
}

/** elbow 的 SVG path d（polyline 形式）。 */
export function elbowPath(
  a: Pick<ElbowAnnotation, "x1" | "y1" | "x2" | "y2" | "midRatio" | "axis">,
): string {
  return elbowPoints(a)
    .map((p, i) => `${i === 0 ? "M" : "L"}${num(p.x)} ${num(p.y)}`)
    .join(" ");
}

/**
 * 通用箭頭頭三角形三點：tip 為尖端，from 決定方向（from → tip）。
 * 長度 max(14, strokeWidth * 4.5)、半張角 π/7（與既有 arrow 相同）。
 */
export function lineArrowHead(tip: Point, from: Point, strokeWidth: number): Point[] {
  const angle = Math.atan2(tip.y - from.y, tip.x - from.x);
  const len = Math.max(14, strokeWidth * 4.5);
  const spread = Math.PI / 7;
  return [
    { x: tip.x, y: tip.y },
    { x: tip.x - len * Math.cos(angle - spread), y: tip.y - len * Math.sin(angle - spread) },
    { x: tip.x - len * Math.cos(angle + spread), y: tip.y - len * Math.sin(angle + spread) },
  ];
}

export class History<T = Annotation[]> {
  private undoStack: T[] = [];
  private redoStack: T[] = [];
  private limit: number;
  constructor(limit = 100) { this.limit = limit; }
  private clone(v: T): T { return JSON.parse(JSON.stringify(v)) as T; }
  /** 變更前呼叫，保存目前狀態。 */
  push(current: T): void {
    this.undoStack.push(this.clone(current));
    if (this.undoStack.length > this.limit) this.undoStack.shift();
    this.redoStack = [];
  }
  undo(current: T): T | null {
    const prev = this.undoStack.pop();
    if (prev === undefined) return null;
    this.redoStack.push(this.clone(current));
    return prev;
  }
  redo(current: T): T | null {
    const next = this.redoStack.pop();
    if (next === undefined) return null;
    this.undoStack.push(this.clone(current));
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
function validColor(v: unknown, fallback = "#e11d48"): string {
  return typeof v === "string" && /^#[0-9a-fA-F]{6}$/.test(v) ? v : fallback;
}
const IMAGE_DATA_URL = /^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/=]+$/;
/** 撕邊種子：整數 clamp 0..2^31，非數字/缺省為 0。 */
function sanitizeSeed(v: unknown): number {
  return Math.round(clampNumber(v, 0, 2 ** 31, 0));
}

function sanitizeAnnotation(raw: unknown, pointBudget: { left: number }): Annotation | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const base: BaseAnnotation = {
    id: typeof r.id === "string" && r.id.length <= 80 ? r.id : newId(),
    color: validColor(r.color),
    strokeWidth: clampNumber(r.strokeWidth, 1, 64, 4),
    opacity: clampNumber(r.opacity, 0.05, 1, 1),
    name: typeof r.name === "string" ? r.name.slice(0, 80) : undefined,
    visible: r.visible !== false,
    locked: r.locked === true,
    ...(typeof r.groupId === "string" && r.groupId.length <= 80 ? { groupId: r.groupId } : {}),
  };
  switch (r.kind) {
    case "rect": case "ellipse":
      return { ...base, kind: r.kind, x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 1, MAX_IMAGE_DIMENSION, 1),
        height: clampNumber(r.height, 1, MAX_IMAGE_DIMENSION, 1), filled: r.filled === true };
    case "arrow":
      return { ...base, kind: "arrow", x1: finite(r.x1), y1: finite(r.y1), x2: finite(r.x2), y2: finite(r.y2) };
    case "pen":
    case "curve": {
      if (!Array.isArray(r.points)) return null;
      const points: Point[] = [];
      for (const p of r.points.slice(0, Math.max(0, pointBudget.left))) {
        if (p && typeof p === "object") {
          const q = p as Record<string, unknown>;
          points.push({ x: finite(q.x), y: finite(q.y) });
        }
      }
      pointBudget.left -= points.length;
      if (!points.length) return null;
      return r.kind === "pen"
        ? { ...base, kind: "pen", points }
        : { ...base, kind: "curve", points, arrowHead: r.arrowHead === true };
    }
    case "elbow":
      return { ...base, kind: "elbow", x1: finite(r.x1), y1: finite(r.y1),
        x2: finite(r.x2), y2: finite(r.y2),
        midRatio: clampNumber(r.midRatio, 0.05, 0.95, 0.5),
        arrowHead: r.arrowHead === true,
        axis: r.axis === "v" ? "v" : "h" };
    case "image": {
      // fileRef 物件（sidecar 的截圖本身）允許空 dataUrl，載入時由 Editor 填回；
      // 其他圖片沒有合法 dataUrl 就沒有內容，整筆拒絕（不像 mosaic 留灰框）
      const fileRef = r.fileRef === true;
      const dataUrl = typeof r.dataUrl === "string" ? r.dataUrl : "";
      if (!fileRef && (dataUrl.length > 32_000_000 || !IMAGE_DATA_URL.test(dataUrl))) return null;
      if (fileRef && dataUrl && (dataUrl.length > 32_000_000 || !IMAGE_DATA_URL.test(dataUrl))) return null;
      return { ...base, kind: "image", x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 1, MAX_IMAGE_DIMENSION, 1),
        height: clampNumber(r.height, 1, MAX_IMAGE_DIMENSION, 1),
        dataUrl,
        torn: anyTornSide(sanitizeTornSides(r.tornSides, r.torn === true)),
        tornSides: sanitizeTornSides(r.tornSides, r.torn === true),
        seed: sanitizeSeed(r.seed), ...(fileRef ? { fileRef: true } : {}) };
    }
    case "text": {
      const text = typeof r.text === "string" ? r.text.slice(0, 2000) : "";
      if (!text.trim()) return null;
      const fontSize = clampNumber(r.fontSize, 8, 512, 28);
      const size = estimateTextSize(text, fontSize);
      return { ...base, kind: "text", x: finite(r.x), y: finite(r.y),
        width: clampNumber(r.width, 10, MAX_IMAGE_DIMENSION, size.width),
        height: clampNumber(r.height, 10, MAX_IMAGE_DIMENSION, size.height), text, fontSize,
        style: r.style === "torn" ? "torn" : "outline",
        paperColor: validColor(r.paperColor, "#fef3c7"),
        seed: sanitizeSeed(r.seed),
        tornSides: sanitizeTornSides(r.tornSides, true) };
    }
    case "step": {
      const radius = clampNumber(r.radius, 8, 512, 18);
      return { ...base, kind: "step", x: finite(r.x), y: finite(r.y), radius,
        value: sanitizeStepValue(r.value, 1),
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

/**
 * 存檔前清理：mosaic 的 dataUrl 是衍生快取（由下方合成畫面即時產生），不入檔；
 * sidecar 的 fileRef 圖片不內嵌 dataUrl（就是截圖檔本身）。
 */
function stripForSave(items: readonly Annotation[], stripFileRef: boolean): Annotation[] {
  return cloneAnnotations(items).map((a) => {
    if (a.kind === "mosaic") return { ...a, dataUrl: "" };
    if (a.kind === "image" && stripFileRef && a.fileRef) return { ...a, dataUrl: "" };
    if (a.kind === "image" && !stripFileRef) {
      const { fileRef: _drop, ...rest } = a;
      return rest as Annotation;
    }
    return a;
  });
}

function sanitizeAnnotations(raw: unknown, errMsg: string): Annotation[] {
  if (!Array.isArray(raw) || raw.length > MAX_ANNOTATIONS) throw new Error(errMsg);
  const budget = { left: MAX_TOTAL_POINTS };
  return raw
    .map((a) => sanitizeAnnotation(a, budget))
    .filter((a): a is Annotation => a !== null);
}

/** v1 底圖 → 普通圖片物件（遷移用，插在最底層）。 */
function migratedBaseImage(
  dataUrl: string, width: number, height: number,
  torn: unknown, seed: unknown, fileRef: boolean,
): ImageAnnotation {
  return {
    id: newId(), kind: "image", x: 0, y: 0, width, height,
    dataUrl, torn: torn === true,
    tornSides: sanitizeTornSides(undefined, torn === true),
    seed: sanitizeSeed(seed),
    color: "#e11d48", strokeWidth: 4, opacity: 1, visible: true, locked: false,
    ...(fileRef ? { fileRef: true } : {}),
  };
}

export function serializeProject(p: {
  annotations: readonly Annotation[];
  groups?: readonly Group[];
}): string {
  const normalized = normalizeGroups(p.annotations, p.groups ?? []);
  return JSON.stringify({
    format: "screencuta-project",
    version: 3,
    annotations: stripForSave(normalized.annotations, false),
    groups: normalized.groups,
  });
}

function sanitizeGroups(raw: unknown): Group[] {
  if (!Array.isArray(raw)) return [];
  return raw.slice(0, MAX_GROUPS).flatMap((g) => {
    if (!g || typeof g !== "object") return [];
    const r = g as Record<string, unknown>;
    if (typeof r.id !== "string" || !r.id || r.id.length > 80) return [];
    return [{
      id: r.id,
      name: typeof r.name === "string" ? r.name.slice(0, 80) : "",
      visible: r.visible !== false,
      locked: r.locked === true,
    }];
  });
}

export function parseProject(text: string): ProjectFile {
  if (text.length > 96_000_000) throw new Error("專案檔太大");
  let raw: unknown;
  try { raw = JSON.parse(text); } catch { throw new Error("專案檔不是有效的 JSON"); }
  if (!raw || typeof raw !== "object") throw new Error("專案檔格式不正確");
  const r = raw as Record<string, unknown>;
  if (r.format !== "screencuta-project" || (r.version !== 1 && r.version !== 2 && r.version !== 3)) {
    throw new Error("不是 ScreenCutA 專案檔（.screencut.json）");
  }
  const annotations = sanitizeAnnotations(r.annotations, "專案標註數量不合法");
  if (r.version === 2 || r.version === 3) {
    const normalized = normalizeGroups(annotations, sanitizeGroups(r.groups));
    return { format: "screencuta-project", version: 3, ...normalized };
  }
  // v1 遷移：baseImage 變 (0,0) 圖片物件，baseTorn/baseSeed 轉到該物件，標註座標不變
  const width = typeof r.width === "number" ? Math.round(r.width) : 0;
  const height = typeof r.height === "number" ? Math.round(r.height) : 0;
  if (width < 1 || height < 1 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION || width * height > MAX_IMAGE_PIXELS) throw new Error("專案圖片尺寸不合法");
  if (typeof r.baseImage !== "string" || r.baseImage.length > 90_000_000 || !IMAGE_DATA_URL.test(r.baseImage)) {
    throw new Error("專案底圖不合法");
  }
  const base = migratedBaseImage(r.baseImage, width, height, r.baseTorn, r.baseSeed, false);
  const normalized = normalizeGroups([base, ...annotations], []);
  return { format: "screencuta-project", version: 3, ...normalized };
}

/**
 * Sidecar 標註檔 v3（v2 無 groups）：與截圖同目錄的伴隨檔（shot.png.screencut.json），
 * 存全部物件；截圖本身是 fileRef 圖片物件（不內嵌 dataUrl，載入時填回）。
 * parseSidecar 仍接受 v1（width/height/annotations/baseTorn/baseSeed）並遷移。
 */
export interface SidecarFile {
  format: "screencuta-sidecar";
  version: 3;
  annotations: Annotation[];
  groups: Group[];
}

export function serializeSidecar(s: {
  annotations: readonly Annotation[];
  groups?: readonly Group[];
}): string {
  const normalized = normalizeGroups(s.annotations, s.groups ?? []);
  return JSON.stringify({
    format: "screencuta-sidecar",
    version: 3,
    annotations: stripForSave(normalized.annotations, true),
    groups: normalized.groups,
  });
}

export function parseSidecar(text: string): SidecarFile {
  if (text.length > 96_000_000) throw new Error("標註檔太大");
  let raw: unknown;
  try { raw = JSON.parse(text); } catch { throw new Error("標註檔不是有效的 JSON"); }
  if (!raw || typeof raw !== "object") throw new Error("標註檔格式不正確");
  const r = raw as Record<string, unknown>;
  if (r.format !== "screencuta-sidecar" || (r.version !== 1 && r.version !== 2 && r.version !== 3)) {
    throw new Error("不是 ScreenCutA 標註檔（sidecar）");
  }
  const annotations = sanitizeAnnotations(r.annotations, "標註檔標註數量不合法");
  if (r.version === 2 || r.version === 3) {
    const normalized = normalizeGroups(annotations, sanitizeGroups(r.groups));
    return { format: "screencuta-sidecar", version: 3, ...normalized };
  }
  // v1 遷移：底圖尺寸/baseTorn/baseSeed → fileRef 圖片物件 (0,0)，標註座標不變
  const width = typeof r.width === "number" ? Math.round(r.width) : 0;
  const height = typeof r.height === "number" ? Math.round(r.height) : 0;
  if (width < 1 || height < 1 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION || width * height > MAX_IMAGE_PIXELS) throw new Error("標註檔圖片尺寸不合法");
  const base = migratedBaseImage("", width, height, r.baseTorn, r.baseSeed, true);
  const normalized = normalizeGroups([base, ...annotations], []);
  return { format: "screencuta-sidecar", version: 3, ...normalized };
}

/** 每工具的預設樣式（切換工具時套用；由 UI 持久化，讀回時走 sanitizeToolDefaults）。 */
export interface ToolDefault {
  color: string;
  strokeWidth: number;
  fontSize: number;
  opacity: number;
  paperColor: string;
  textStyle: "outline" | "torn";
  blockSize: number;
  arrowHead: boolean;
  /** 手撕邊四邊預設（文字便條/圖片）。 */
  tornSides: TornSides;
}

function baseToolDefault(): ToolDefault {
  return {
    color: "#e11d48",
    strokeWidth: 4,
    fontSize: 28,
    opacity: 1,
    paperColor: "#fef3c7",
    textStyle: "outline",
    blockSize: 12,
    arrowHead: true,
    tornSides: { ...ALL_TORN_SIDES },
  };
}

/**
 * 各工具預設值（沿用既有 defColor/stroke/font/opacity/paper/block）。
 * 每工具一份獨立物件，改一工具不影響其他工具；mosaic 的 color 不重要但保留同值。
 */
export const DEFAULT_TOOL_DEFAULTS: Record<string, ToolDefault> = {
  rect: baseToolDefault(),
  rectFill: baseToolDefault(),
  ellipse: baseToolDefault(),
  ellipseFill: baseToolDefault(),
  text: baseToolDefault(),
  arrow: baseToolDefault(),
  step: baseToolDefault(),
  pen: baseToolDefault(),
  mosaic: baseToolDefault(),
  curve: baseToolDefault(),
  elbow: baseToolDefault(),
  image: baseToolDefault(),
};

/**
 * 驗證持久化的工具預設值：以 DEFAULT_TOOL_DEFAULTS 為底逐工具合併，
 * 逐欄驗證 clamp（color/paperColor 為 #rrggbb、strokeWidth 1..64、
 * fontSize 8..512、opacity 0.05..1、blockSize 2..128、textStyle outline|torn、
 * arrowHead boolean）；不合法欄位退回預設、未知工具忽略、缺工具補預設。
 * 回傳全新物件，不與 DEFAULT_TOOL_DEFAULTS 共用參照。
 */
export function sanitizeToolDefaults(raw: unknown): Record<string, ToolDefault> {
  const result: Record<string, ToolDefault> = {};
  const source = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const numField = (v: unknown, min: number, max: number, fallback: number): number =>
    typeof v === "number" && Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : fallback;
  for (const [tool, def] of Object.entries(DEFAULT_TOOL_DEFAULTS)) {
    const entry = source[tool];
    const r = entry && typeof entry === "object" ? (entry as Record<string, unknown>) : {};
    result[tool] = {
      color: validColor(r.color, def.color),
      strokeWidth: numField(r.strokeWidth, 1, 64, def.strokeWidth),
      fontSize: numField(r.fontSize, 8, 512, def.fontSize),
      opacity: numField(r.opacity, 0.05, 1, def.opacity),
      paperColor: validColor(r.paperColor, def.paperColor),
      textStyle: r.textStyle === "torn" || r.textStyle === "outline" ? r.textStyle : def.textStyle,
      blockSize: numField(r.blockSize, 2, 128, def.blockSize),
      arrowHead: typeof r.arrowHead === "boolean" ? r.arrowHead : def.arrowHead,
      tornSides: sanitizeTornSides(r.tornSides, true),
      // 舊版 toolDefaults.stepStart（全域起始值）已廢棄：號碼改每分頁獨立，讀入時忽略。
    };
  }
  return result;
}

function esc(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;").replace(/'/g, "&apos;");
}
function num(n: number): string { return String(Math.round(n * 100) / 100); }

export function arrowHeadPoints(a: ArrowAnnotation): Point[] {
  return lineArrowHead({ x: a.x2, y: a.y2 }, { x: a.x1, y: a.y1 }, a.strokeWidth);
}

/** 路徑末端箭頭頭 polygon：方向取最後一段（往回找第一個與 tip 不同的點）。 */
function pathArrowHeadSvg(points: readonly Point[], color: string, strokeWidth: number): string {
  if (points.length < 2) return "";
  const tip = points[points.length - 1];
  let from: Point | undefined;
  for (let i = points.length - 2; i >= 0; i--) {
    if (points[i].x !== tip.x || points[i].y !== tip.y) { from = points[i]; break; }
  }
  if (!from) return "";
  const head = lineArrowHead(tip, from, strokeWidth)
    .map((p) => `${num(p.x)},${num(p.y)}`).join(" ");
  return `<polygon points="${head}" fill="${color}"/>`;
}

function validImageDataUrl(v: unknown): v is string {
  return typeof v === "string" && v.length <= 32_000_000 && IMAGE_DATA_URL.test(v);
}

/** 單一物件 SVG 片段（剪輯標註層複用，座標為呼叫端文件座標）。 */
export function annotationSvgFragment(a: Annotation, index = 0): string {
  return annotationSvg(a, index);
}

function annotationSvg(a: Annotation, index = 0): string {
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
      if (a.style === "torn") {
        const paperColor = validColor(a.paperColor, "#fef3c7");
        const seed = Number.isFinite(a.seed) ? a.seed : 0;
        const sides = sanitizeTornSides(a.tornSides, true);
        const shadow = tornPaperPath(a.x + 3, a.y + 4, a.width, a.height, seed, sides);
        const paper = tornPaperPath(a.x, a.y, a.width, a.height, seed, sides);
        const lines = wrapTextLines(a.text, a.fontSize, Math.max(10, a.width - 28));
        const tspans = lines.map((line, i) =>
          `<tspan x="${num(a.x + 14)}" dy="${i === 0 ? num(a.fontSize + 10) : num(a.fontSize * 1.25)}">${esc(line) || " "}</tspan>`).join("");
        return `<g ${common}><path d="${shadow}" fill="rgba(0,0,0,0.25)"/><path d="${paper}" fill="${paperColor}"/><text x="${num(a.x + 14)}" y="${num(a.y)}" font-family="'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif" font-size="${num(a.fontSize)}" font-weight="700" fill="${a.color}">${tspans}</text></g>`;
      }
      const lines = a.text.split("\n");
      const tspans = lines.map((line, i) =>
        `<tspan x="${num(a.x + 4)}" dy="${i === 0 ? num(a.fontSize) : num(a.fontSize * 1.25)}">${esc(line) || " "}</tspan>`).join("");
      return `<text x="${num(a.x + 4)}" y="${num(a.y)}" font-family="'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif" font-size="${num(a.fontSize)}" font-weight="700" fill="${a.color}" stroke="#ffffff" stroke-width="${num(Math.max(2, a.fontSize / 8))}" paint-order="stroke" stroke-linejoin="round" ${common}>${tspans}</text>`;
    }
    case "step":
      return `<g ${common}><circle cx="${num(a.x)}" cy="${num(a.y)}" r="${num(a.radius)}" fill="${a.color}" stroke="#ffffff" stroke-width="${num(Math.max(2, a.radius / 7))}"/><text x="${num(a.x)}" y="${num(a.y)}" text-anchor="middle" dominant-baseline="central" font-family="'Segoe UI',sans-serif" font-size="${num(a.fontSize)}" font-weight="800" fill="#ffffff">${a.value}</text></g>`;
    case "mosaic":
      return validImageDataUrl(a.dataUrl)
        ? `<image x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" preserveAspectRatio="none" href="${a.dataUrl}" ${common}/>`
        : `<rect x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" fill="#6b7280" ${common}/>`;
    case "curve": {
      const path = `<path d="${curvePath(a.points)}" fill="none" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" stroke-linecap="round" stroke-linejoin="round"/>`;
      const head = a.arrowHead ? pathArrowHeadSvg(a.points, a.color, a.strokeWidth) : "";
      return `<g ${common}>${path}${head}</g>`;
    }
    case "elbow": {
      const pts = elbowPoints(a);
      const line = `<polyline points="${pts.map((p) => `${num(p.x)},${num(p.y)}`).join(" ")}" fill="none" stroke="${a.color}" stroke-width="${num(a.strokeWidth)}" stroke-linecap="round" stroke-linejoin="round"/>`;
      const head = a.arrowHead ? pathArrowHeadSvg(pts, a.color, a.strokeWidth) : "";
      return `<g ${common}>${line}${head}</g>`;
    }
    case "image": {
      if (!validImageDataUrl(a.dataUrl)) {
        return `<rect x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" fill="#6b7280" ${common}/>`;
      }
      const img = (extra: string) =>
        `<image x="${num(a.x)}" y="${num(a.y)}" width="${num(a.width)}" height="${num(a.height)}" preserveAspectRatio="none" href="${a.dataUrl}"${extra}/>`;
      if (!a.torn) return img(` ${common}`);
      // clip id：index 保證匯出內唯一，id 淨化後附上方便辨識
      const clipId = `torn-img-${index}-${a.id.replace(/[^a-zA-Z0-9_-]/g, "-").slice(0, 40)}`;
      const seed = Number.isFinite(a.seed) ? a.seed : 0;
      const sides = sanitizeTornSides(a.tornSides, a.torn);
      const shadow = tornPaperPath(a.x + 3, a.y + 4, a.width, a.height, seed, sides);
      const clip = tornPaperPath(a.x, a.y, a.width, a.height, seed, sides);
      return `<g ${common}><path d="${shadow}" fill="rgba(0,0,0,0.25)"/><clipPath id="${clipId}"><path d="${clip}"/></clipPath>${img(` clip-path="url(#${clipId})"`)}</g>`;
    }
  }
}

/**
 * 合成 SVG：把可見物件渲染在指定文件邊界內（viewBox 可含負座標）。
 * 匯出與馬賽克取樣（下方合成畫面）共用。background 省略 = 透明底。
 */
export function buildCompositeSvg(
  items: readonly Annotation[],
  bounds: Bounds,
  background?: "transparent" | "white",
  groups: readonly Group[] = [],
): string {
  const body = visibleAnnotations(items, groups)
    .map((a, i) => annotationSvg(a, i)).join("");
  const bg = background === "white"
    ? `<rect x="${num(bounds.x)}" y="${num(bounds.y)}" width="${num(bounds.width)}" height="${num(bounds.height)}" fill="#ffffff"/>`
    : "";
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${num(bounds.width)}" height="${num(bounds.height)}" viewBox="${num(bounds.x)} ${num(bounds.y)} ${num(bounds.width)} ${num(bounds.height)}">${bg}${body}</svg>`;
}

export interface ExportResult {
  svg: string;
  /** 整數化後的匯出邊界（文件座標，可含負值）。 */
  bounds: Bounds;
  width: number;
  height: number;
}

/**
 * 匯出 SVG（無界畫布）：預設全部可見內容聯集邊界、透明底、1:1 像素，
 * 超出第一張圖或負座標的物件不裁切。無可匯出內容回 null。
 */
export function buildExportSvg(
  items: readonly Annotation[],
  opts: ExportOptions = {},
  groups: readonly Group[] = [],
): ExportResult | null {
  const bounds = exportBounds(items, opts, groups);
  if (!bounds) return null;
  return {
    svg: buildCompositeSvg(items, bounds, opts.background ?? "transparent", groups),
    bounds,
    width: bounds.width,
    height: bounds.height,
  };
}

/**
 * cut 框選擷取 SVG：只渲染框選文件邊界內的編輯器內容（框外裁掉、
 * 框內空白透明、隱藏物件不含；群組框/tab/選取輔助本來就不在物件
 * 渲染內）。邊界可超出內容（超出部分透明）、可含負座標。
 */
export function buildCutSvg(
  items: readonly Annotation[],
  bounds: Bounds,
  groups: readonly Group[] = [],
): ExportResult {
  return {
    svg: buildCompositeSvg(items, bounds, "transparent", groups),
    bounds,
    width: bounds.width,
    height: bounds.height,
  };
}

/**
 * 貼上整包準備：複製的物件貼到（另一個）編輯器時，
 * 多物件自動成為一個群組（已是單一完整群組則保持該群組、新 groupId）；
 * 單一物件維持單一。圖片 fileRef 轉可攜（去掉旗標、保留 dataUrl），
 * 馬賽克衍生 dataUrl 清空（貼上後依目標下層合成重算）。
 */
export function preparePastePackage(
  copied: readonly Annotation[],
  sourceGroups: readonly Group[],
  groupName = "",
): { annotations: Annotation[]; groups: Group[] } {
  const portable = copied.map((a) => {
    if (a.kind === "image" && a.fileRef) {
      const { fileRef: _drop, ...rest } = a;
      return rest as Annotation;
    }
    if (a.kind === "mosaic") return { ...a, dataUrl: "" };
    return a;
  });
  const { annotations, groups } = cloneForPaste(portable, sourceGroups, copied, 0);
  if (annotations.length < 2) return { annotations, groups };
  const covering = groups.length === 1
    && annotations.every((a) => a.groupId === groups[0].id);
  if (covering) return { annotations, groups };
  const groupId = newId();
  return {
    annotations: annotations.map((a) => ({ ...a, groupId, locked: true })),
    groups: [{ id: groupId, name: groupName.slice(0, 80), visible: true, locked: false }],
  };
}

/**
 * 內部剪貼簿 payload 防護：物件數/總點數/圖片 dataUrl 總量上限，
 * 逐物件 sanitize（同專案檔），群組完整性 normalize。
 * 不合法回 null（呼叫端改走系統剪貼簿圖片）。
 */
export function sanitizePastePackage(
  rawAnnotations: unknown,
  rawGroups: unknown,
): { annotations: Annotation[]; groups: Group[] } | null {
  try {
    if (!Array.isArray(rawAnnotations) || rawAnnotations.length === 0
      || rawAnnotations.length > MAX_ANNOTATIONS) return null;
    let dataUrlBytes = 0;
    for (const a of rawAnnotations) {
      const d = (a as Record<string, unknown>)?.dataUrl;
      if (typeof d === "string") dataUrlBytes += d.length;
      if (dataUrlBytes > 64_000_000) return null;
    }
    const annotations = sanitizeAnnotations(rawAnnotations, "貼上物件數量不合法");
    if (!annotations.length) return null;
    return normalizeGroups(annotations, sanitizeGroups(rawGroups));
  } catch {
    return null;
  }
}

/** OCR 單行結果（後端回傳，bbox 為辨識圖像素座標）。 */
export interface OcrLineResult {
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
  confidence: number | null;
}

/**
 * 把 OCR 行 bbox 從辨識圖座標平移到文件座標：
 * origin 為辨識圖左上在文件中的位置（全部內容聯集邊界或框選區域左上）。
 */
export function offsetOcrLines(
  lines: readonly OcrLineResult[],
  origin: Point,
): OcrLineResult[] {
  return lines.map((l) => ({ ...l, x: l.x + origin.x, y: l.y + origin.y }));
}
