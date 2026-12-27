// ScreenCutA 剪輯標註模型（v0.11.0）：標註掛在影片絕對時間上，
// 座標為影片原始解析度像素；匯出時依保留段重映射到輸出時間軸燒錄。
// 位置關鍵幀：keyframes [{t,x,y,width,height}]，幀間線性插值，
// 讓馬賽克/模糊（及一般標註）跟隨移動物體。無關鍵幀 = 固定位置。
// 本檔不依賴 DOM / Tauri，可由 node --test 驗證。

import {
  annotationSvgFragment, newId,
  type Annotation, type Bounds, type Point,
} from "./editor-model.ts";
import type { Segment } from "./util.ts";

export type VideoAnnKind =
  | "rect" | "arrow" | "text" | "step" | "pen"
  | "spotlight" | "subtitle" | "mosaic" | "blur";

/** 跟隨種類（記在每個標註自己身上，不是全域上次）。 */
export type FollowKind = "none" | "face" | "text" | "object";

export interface AnnKeyframe {
  /** 影片絕對時間（秒） */
  t: number;
  x: number; y: number; width: number; height: number;
}

export interface VideoAnnotation {
  id: string;
  kind: VideoAnnKind;
  /** 出現/消失（影片絕對時間，秒） */
  start: number;
  end: number;
  /** 淡入淡出 0.3 秒 */
  fade: boolean;
  color: string;
  strokeWidth: number;
  opacity: number;
  /** 基準幾何（無關鍵幀時的固定位置；有關鍵幀時為建立當下幾何） */
  x: number; y: number; width: number; height: number;
  /** arrow 終點 */
  x2: number; y2: number;
  /** pen 點列（基準座標，關鍵幀只平移） */
  points: Point[];
  text: string;
  fontSize: number;
  /** step 號碼 */
  value: number;
  keyframes: AnnKeyframe[];
  /** 此標註用的跟隨種類（選取時按鈕 selected 顯示這個；舊專案無此欄位時推斷上次種類） */
  followKind?: FollowKind;
  /** 文字跟隨確認過的文字/萬用 pattern（缺口重新跟隨沿用，不再跳確認框） */
  followPattern?: string;
  /** 文字跟隨全畫面開關（缺口重新跟隨沿用） */
  followAll?: boolean;
  /** Whisper 自動字幕產生（重新辨識時取代舊的自動字幕；手動字幕無此欄） */
  auto?: boolean;
}

export const DEFAULT_ANN_SECS = 3;
export const ANN_FADE_SECS = 0.3;
// 自動字幕段落可達數百，64 上限會擋下整批字幕；提高至 1000（燒錄 PNG 數隨之增加）
export const MAX_VIDEO_ANNS = 1000;
// 燒錄 payload 上限（靜態 PNG 群組 + 遮罩合計），與後端 util::MAX_BURN_ITEMS 一致；
// 後端分批多 pass 燒錄，單 pass 上限見 util::MAX_BURN_ITEMS_PER_PASS。
export const MAX_BURN_ITEMS = 1000;

/** 燒錄前預檢：payload 項目數是否在上限內（超限前端先擋，不白渲染 PNG）。 */
export function burnItemCountOk(imageCount: number, maskCount: number): boolean {
  return imageCount + maskCount <= MAX_BURN_ITEMS;
}
export const MAX_KEYFRAMES = 600;
export const MIN_ANN_SECS = 0.1;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export function makeVideoAnn(
  kind: VideoAnnKind,
  start: number,
  duration: number,
  geom: Partial<VideoAnnotation> = {},
): VideoAnnotation {
  const s = clamp(start, 0, Math.max(0, duration - MIN_ANN_SECS));
  const ann: VideoAnnotation = {
    id: newId(),
    kind,
    start: s,
    end: clamp(s + DEFAULT_ANN_SECS, s + MIN_ANN_SECS, Math.max(s + MIN_ANN_SECS, duration)),
    fade: true,
    color: "#e11d48",
    strokeWidth: 6,
    opacity: 1,
    x: 0, y: 0, width: 200, height: 120,
    x2: 200, y2: 120,
    points: [],
    text: "",
    fontSize: 48,
    value: 1,
    keyframes: [],
    ...geom,
  };
  // 建立即在起點打第一個關鍵幀，之後拖曳調整自然累積
  if (ann.keyframes.length === 0) {
    ann.keyframes = [{ t: ann.start, x: ann.x, y: ann.y, width: ann.width, height: ann.height }];
  }
  return ann;
}

/** 複製標註：新 id、位置微偏移讓使用者看得出是新的一份，區間/關鍵幀/樣式全保留。 */
export function duplicateVideoAnn(ann: VideoAnnotation, offset = 24): VideoAnnotation {
  return {
    ...ann,
    auto: undefined, // 複製出來的是手動標註，重新辨識不取代它
    id: newId(),
    x: ann.x + offset,
    y: ann.y + offset,
    x2: ann.x2 + offset,
    y2: ann.y2 + offset,
    points: ann.points.map((p) => ({ x: p.x + offset, y: p.y + offset })),
    keyframes: ann.keyframes.map((k) => ({ ...k, x: k.x + offset, y: k.y + offset })),
  };
}

/** 跟丟區間（跟隨不到的段；軌道留紅斜紋缺口標示）。 */
export interface LostRange { start: number; end: number }

/** 跟丟行為：stay=停留最後跟隨位置（預設），hide=該段暫時消失。 */
export type LostBehavior = "stay" | "hide";

export function isLostAt(
  ranges: readonly LostRange[] | undefined,
  t: number,
): boolean {
  return !!ranges?.some((r) => t >= r.start && t < r.end);
}

/** 是否顯示：hide 模式跟丟段消失；stay 模式跟丟段停留最後位置照常顯示。 */
export function annVisibleAt(
  ann: VideoAnnotation,
  t: number,
  lost?: readonly LostRange[],
  behavior: LostBehavior = "stay",
): boolean {
  if (t < ann.start || t > ann.end) return false; // 結尾幀含入：區間=全片長時最後一幀也要顯示
  return behavior === "stay" || !isLostAt(lost, t);
}

/** [start,end] 扣掉跟丟段後的子區間（匯出切段用）。 */
export function visibleSubRanges(
  start: number,
  end: number,
  lost?: readonly LostRange[],
): LostRange[] {
  let ranges: LostRange[] = [{ start, end }];
  for (const r of lost ?? []) ranges = subtractRanges(ranges, r.start, r.end);
  return ranges.filter((r) => r.end - r.start >= 0.01);
}

/** 預覽淡入淡出 alpha（0..1）；fade 關閉恆 1。 */
export function annAlphaAt(ann: VideoAnnotation, t: number, duration?: number): number {
  if (!ann.fade) return 1;
  const d = Math.min(ANN_FADE_SECS, (ann.end - ann.start) / 2);
  if (d <= 0) return 1;
  // 貼齊影片開頭/結尾的端不淡：區間=全片長時首尾幀也要全效（馬賽克不能失效）
  if (ann.start > 0.01 && t < ann.start + d) return clamp((t - ann.start) / d, 0, 1);
  const atVideoEnd = duration !== undefined && duration > 0 && ann.end >= duration - 0.01;
  if (!atVideoEnd && t > ann.end - d) return clamp((ann.end - t) / d, 0, 1);
  return 1;
}

/**
 * 預覽顯示 alpha：編輯模式區間內一律全不透明（新增當下立即看見，
 * 不被淡入起點 alpha=0 吃掉）；預覽模式照匯出效果淡入淡出。
 */
export function annDisplayAlpha(ann: VideoAnnotation, t: number, preview: boolean, duration?: number): number {
  return preview ? annAlphaAt(ann, t, duration) : 1;
}

const sortedKfs = (ann: VideoAnnotation): AnnKeyframe[] =>
  [...ann.keyframes].sort((a, b) => a.t - b.t);

/**
 * 時間 t 的幾何（關鍵幀線性插值；無關鍵幀回基準幾何）。
 * stay 模式且 t 在跟丟段：凍結在跟丟起點（最後跟隨位置），
 * 重新跟到（段外）才跳到正確位置，不在跟丟段內滑動。
 */
export function geometryAt(
  ann: VideoAnnotation,
  t: number,
  lost?: readonly LostRange[],
  behavior: LostBehavior = "stay",
): Bounds {
  if (behavior === "stay" && lost) {
    const r = lost.find((x) => t >= x.start && t < x.end);
    if (r) return geometryAt(ann, Math.max(ann.start, r.start));
  }
  const kfs = sortedKfs(ann);
  if (kfs.length === 0) return { x: ann.x, y: ann.y, width: ann.width, height: ann.height };
  const pick = (k: AnnKeyframe): Bounds =>
    ({ x: k.x, y: k.y, width: k.width, height: k.height });
  if (t <= kfs[0].t) return pick(kfs[0]);
  const last = kfs[kfs.length - 1];
  if (t >= last.t) return pick(last);
  for (let i = 0; i + 1 < kfs.length; i++) {
    const a = kfs[i];
    const b = kfs[i + 1];
    if (t >= a.t && t <= b.t) {
      const r = b.t > a.t ? (t - a.t) / (b.t - a.t) : 0;
      return {
        x: a.x + (b.x - a.x) * r,
        y: a.y + (b.y - a.y) * r,
        width: a.width + (b.width - a.width) * r,
        height: a.height + (b.height - a.height) * r,
      };
    }
  }
  return pick(last);
}

/**
 * 在時間 t 設定幾何：該時間已有關鍵幀（±0.02s）就更新，否則新增。
 * 拖曳調整位置/大小時呼叫——播放頭在哪，關鍵幀就打在哪。
 */
export function upsertKeyframe(
  ann: VideoAnnotation,
  t: number,
  geom: Bounds,
): VideoAnnotation {
  const tt = clamp(t, ann.start, ann.end);
  const kfs = sortedKfs(ann);
  const idx = kfs.findIndex((k) => Math.abs(k.t - tt) <= 0.02);
  const kf: AnnKeyframe = { t: idx >= 0 ? kfs[idx].t : tt, ...geom };
  if (idx >= 0) kfs[idx] = kf;
  else if (kfs.length < MAX_KEYFRAMES) kfs.push(kf);
  else return ann;
  return { ...ann, keyframes: kfs.sort((a, b) => a.t - b.t) };
}

/**
 * Clip 標註區間（拖標註軌邊緣/改出現消失時間）：區間外關鍵幀移除，
 * 新邊界以原軌道插值幾何補一幀，clip 後位置不跳。
 */
export function clipAnnInterval(
  ann: VideoAnnotation,
  start: number,
  end: number,
  duration: number,
): VideoAnnotation {
  const s = clamp(start, 0, Math.max(0, duration - MIN_ANN_SECS));
  const e = clamp(end, s + MIN_ANN_SECS, Math.max(s + MIN_ANN_SECS, duration));
  const inside = sortedKfs(ann).filter((k) => k.t > s + 0.02 && k.t < e - 0.02);
  const keyframes = [
    { t: s, ...geometryAt(ann, s) },
    ...inside,
    ...(e - s > 0.04 ? [{ t: e, ...geometryAt(ann, e) }] : []),
  ];
  // 靜態標註（單幀）clip 後仍只留起點一幀，避免誤判有 motion
  const dedup = ann.keyframes.length <= 1 ? [keyframes[0]] : keyframes;
  return { ...ann, start: s, end: e, keyframes: dedup };
}

/** 從跟丟紅段扣除已手動修正的區間，回傳剩餘紅段。 */
export function subtractRanges(
  ranges: readonly { start: number; end: number }[],
  from: number,
  to: number,
): { start: number; end: number }[] {
  const lo = Math.min(from, to);
  const hi = Math.max(from, to);
  const out: { start: number; end: number }[] = [];
  for (const r of ranges) {
    if (hi <= r.start || lo >= r.end) { out.push({ ...r }); continue; }
    if (lo > r.start) out.push({ start: r.start, end: lo });
    if (hi < r.end) out.push({ start: hi, end: r.end });
  }
  return out.filter((r) => r.end - r.start > 0.02);
}

/** 刪除關鍵幀（至少保留一個，刪到剩一個回原物件）。 */
export function deleteKeyframe(ann: VideoAnnotation, t: number): VideoAnnotation {
  if (ann.keyframes.length <= 1) return ann;
  const kfs = ann.keyframes.filter((k) => Math.abs(k.t - t) > 0.02);
  if (kfs.length === ann.keyframes.length || kfs.length === 0) return ann;
  return { ...ann, keyframes: kfs };
}

/** 複製前一關鍵幀到時間 t（沒有前一幀時用插值幾何）。 */
export function copyPrevKeyframe(ann: VideoAnnotation, t: number): VideoAnnotation {
  const kfs = sortedKfs(ann);
  const prev = [...kfs].reverse().find((k) => k.t < t - 0.02);
  const geom = prev
    ? { x: prev.x, y: prev.y, width: prev.width, height: prev.height }
    : geometryAt(ann, t);
  return upsertKeyframe(ann, t, geom);
}

/** 標註在時間 t 的實際繪製幾何（arrow/pen/step 依關鍵幀平移/縮放基準形狀）。 */
export function annBoundsAt(ann: VideoAnnotation, t: number): Bounds {
  return geometryAt(ann, t);
}

/**
 * 把標註轉成編輯器 Annotation（時間 t 的幾何），供 SVG 預覽/燒錄 PNG 複用
 * annotationSvgFragment。mosaic/blur/spotlight/subtitle 回 null（另行渲染）。
 */
export function toEditorAnnotation(ann: VideoAnnotation, t: number): Annotation | null {
  const g = geometryAt(ann, t);
  const base = {
    id: ann.id, color: ann.color, strokeWidth: ann.strokeWidth,
    opacity: ann.opacity, visible: true, locked: false,
  };
  switch (ann.kind) {
    case "rect":
      return { ...base, kind: "rect", ...g, filled: false };
    case "arrow": {
      // 基準向量 (x2-x, y2-y) 依關鍵幀寬高縮放
      const sx = ann.width !== 0 ? g.width / ann.width : 1;
      const sy = ann.height !== 0 ? g.height / ann.height : 1;
      return {
        ...base, kind: "arrow",
        x1: g.x, y1: g.y,
        x2: g.x + (ann.x2 - ann.x) * sx,
        y2: g.y + (ann.y2 - ann.y) * sy,
      };
    }
    case "pen": {
      const dx = g.x - ann.x;
      const dy = g.y - ann.y;
      return {
        ...base, kind: "pen",
        points: ann.points.map((p) => ({ x: p.x + dx, y: p.y + dy })),
      };
    }
    case "text":
      return {
        ...base, kind: "text", ...g, text: ann.text, fontSize: ann.fontSize,
        style: "outline", paperColor: "#fef3c7", seed: 0,
        tornSides: { top: true, right: true, bottom: true, left: true },
      };
    case "step":
      return {
        ...base, kind: "step",
        x: g.x + g.width / 2, y: g.y + g.height / 2,
        radius: Math.max(8, Math.min(g.width, g.height) / 2),
        value: ann.value, fontSize: ann.fontSize,
      };
    default:
      return null;
  }
}

const esc = (s: string) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;").replace(/'/g, "&apos;");
const num = (n: number) => String(Math.round(n * 100) / 100);

/** 單一標註在時間 t 的 SVG 片段（全畫面座標）。 */
export function videoAnnSvgFragment(
  ann: VideoAnnotation,
  t: number,
  videoW: number,
  videoH: number,
): string {
  const g = geometryAt(ann, t);
  const opacity = num(ann.opacity);
  switch (ann.kind) {
    case "spotlight": {
      // 壓暗全畫面、挖洞亮出框選區（evenodd）+ 邊框
      const d = `M0 0H${num(videoW)}V${num(videoH)}H0Z ` +
        `M${num(g.x)} ${num(g.y)}h${num(g.width)}v${num(g.height)}h${num(-g.width)}Z`;
      return `<g opacity="${opacity}"><path d="${d}" fill="rgba(0,0,0,0.55)" fill-rule="evenodd"/>` +
        `<rect x="${num(g.x)}" y="${num(g.y)}" width="${num(g.width)}" height="${num(g.height)}" fill="none" stroke="${ann.color}" stroke-width="${num(ann.strokeWidth)}"/></g>`;
    }
    case "subtitle": {
      const lines = ann.text.split("\n");
      const tspans = lines.map((line, i) =>
        `<tspan x="${num(g.x + g.width / 2)}" dy="${i === 0 ? num(ann.fontSize) : num(ann.fontSize * 1.3)}">${esc(line) || " "}</tspan>`).join("");
      return `<g opacity="${opacity}">` +
        `<rect x="${num(g.x)}" y="${num(g.y)}" width="${num(g.width)}" height="${num(g.height)}" rx="${num(Math.min(16, g.height / 4))}" fill="rgba(0,0,0,0.65)"/>` +
        `<text x="${num(g.x + g.width / 2)}" y="${num(g.y + Math.max(0, (g.height - lines.length * ann.fontSize * 1.3) / 2))}" text-anchor="middle" font-family="'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif" font-size="${num(ann.fontSize)}" font-weight="700" fill="#ffffff">${tspans}</text></g>`;
    }
    case "mosaic":
    case "blur": {
      // 預覽示意（燒錄走 ffmpeg filter，不進 PNG）
      const label = ann.kind === "mosaic" ? "MOSAIC" : "BLUR";
      return `<g opacity="${opacity}">` +
        `<rect x="${num(g.x)}" y="${num(g.y)}" width="${num(g.width)}" height="${num(g.height)}" fill="rgba(107,114,128,0.85)"/>` +
        `<rect x="${num(g.x)}" y="${num(g.y)}" width="${num(g.width)}" height="${num(g.height)}" fill="none" stroke="${ann.color}" stroke-width="${num(Math.max(2, ann.strokeWidth / 2))}" stroke-dasharray="10 6"/>` +
        `<text x="${num(g.x + g.width / 2)}" y="${num(g.y + g.height / 2)}" text-anchor="middle" dominant-baseline="central" font-family="'Segoe UI',sans-serif" font-size="${num(Math.max(14, Math.min(32, g.height / 3)))}" font-weight="700" fill="#ffffff">${label}</text></g>`;
    }
    default: {
      const ed = toEditorAnnotation(ann, t);
      return ed ? annotationSvgFragment(ed) : "";
    }
  }
}

/** 一組標註在時間 t 的全畫面透明 SVG（燒錄 PNG 來源）。 */
export function buildVideoAnnSvg(
  anns: readonly VideoAnnotation[],
  t: number,
  videoW: number,
  videoH: number,
): string {
  const body = anns.map((a) => videoAnnSvgFragment(a, t, videoW, videoH)).join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${num(videoW)}" height="${num(videoH)}" viewBox="0 0 ${num(videoW)} ${num(videoH)}">${body}</svg>`;
}

// ---------- 刪段重映射（絕對時間 → 輸出時間） ----------

export interface BurnPoint { t: number; x: number; y: number; width: number; height: number }

/** 一個標註在輸出時間軸上的一段（可能被刪段切成多段）。 */
export interface BurnPiece {
  ann: VideoAnnotation;
  outStart: number;
  outEnd: number;
  /** 只在標註真正的出現/消失端淡入/淡出；跟丟/刪段切口不淡（與預覽一致） */
  fadeIn: boolean;
  fadeOut: boolean;
  /** 關鍵幀軌跡（輸出時間 + 來源解析度座標），供 ffmpeg 表達式 */
  points: BurnPoint[];
}

export interface RemapResult {
  pieces: BurnPiece[];
  /** 完全落在刪除段、匯出不會出現的標註 */
  dropped: VideoAnnotation[];
  /** 部分被刪段裁掉的標註 */
  clipped: VideoAnnotation[];
}

/**
 * 標註絕對時間與保留段取交集，映射到輸出時間。
 * points 含交集端點插值幾何 + 區間內關鍵幀，時間軸換算為輸出時間。
 */
export function remapAnnotations(
  anns: readonly VideoAnnotation[],
  segments: readonly Segment[],
  lostRanges?: Record<string, readonly LostRange[]>,
  behavior: LostBehavior = "stay",
  duration?: number,
): RemapResult {
  const pieces: BurnPiece[] = [];
  const dropped: VideoAnnotation[] = [];
  const clipped: VideoAnnotation[] = [];
  // 每段在輸出時間軸的起點
  const offsets: number[] = [];
  let acc = 0;
  for (const seg of segments) {
    offsets.push(acc);
    acc += Math.max(0, seg.end - seg.start);
  }
  for (const ann of anns) {
    let kept = 0;
    // hide：跟丟段不燒錄，先扣掉跟丟子區間；stay：整段燒錄，跟丟段幾何凍結
    const lost = lostRanges?.[ann.id];
    const visible = behavior === "hide"
      ? visibleSubRanges(ann.start, ann.end, lost)
      : [{ start: ann.start, end: ann.end }];
    segments.forEach((seg, i) => {
      for (const vis of visible) {
        const s = Math.max(vis.start, seg.start);
        const e = Math.min(vis.end, seg.end);
        if (e - s < 0.01) continue;
        kept += e - s;
        const toOut = (t: number) => offsets[i] + (t - seg.start);
        const holdTimes = behavior === "stay"
          ? (lost ?? []).flatMap((r) => [r.start, Math.max(r.start, r.end - 0.001)])
          : [];
        const times = [...new Set([s, ...sortedKfs(ann).map((k) => k.t), ...holdTimes]
          .filter((t) => t >= s && t <= e).concat(e))].sort((a, b) => a - b);
        const points = times.map((t) => ({ t: toOut(t), ...geometryAt(ann, t, lost, behavior) }));
        pieces.push({
          ann, outStart: toOut(s), outEnd: toOut(e),
          // 貼齊影片開頭/結尾不淡，首尾幀全效（與預覽 annAlphaAt 一致）
          fadeIn: ann.fade && ann.start > 0.01 && Math.abs(s - ann.start) < 0.01,
          fadeOut: ann.fade && !(duration !== undefined && duration > 0 && ann.end >= duration - 0.01)
            && Math.abs(e - ann.end) < 0.01,
          points,
        });
      }
    });
    if (kept < 0.01) dropped.push(ann);
    else if (kept < ann.end - ann.start - 0.01) clipped.push(ann);
  }
  return { pieces, dropped, clipped };
}

/** 標註是否有移動關鍵幀（多於一個且幾何有變化）。 */
export function hasMotion(ann: VideoAnnotation): boolean {
  const kfs = sortedKfs(ann);
  if (kfs.length < 2) return false;
  const first = kfs[0];
  return kfs.some((k) =>
    Math.abs(k.x - first.x) > 0.5 || Math.abs(k.y - first.y) > 0.5 ||
    Math.abs(k.width - first.width) > 0.5 || Math.abs(k.height - first.height) > 0.5);
}

/**
 * 靜態標註燒錄分組：同輸出區間、同 fade、無移動的一般標註合併成一張 PNG；
 * 有移動的各自一張（overlay 位置隨時間表達式）；mosaic/blur 不進 PNG。
 */
export interface StaticBurnGroup {
  anns: VideoAnnotation[];
  outStart: number;
  outEnd: number;
  fadeIn: boolean;
  fadeOut: boolean;
  /** 有移動時的位置軌跡（單一標註）；無移動為 null（全畫面 PNG） */
  points: BurnPoint[] | null;
  /** 有移動時的 PNG 邊界（來源座標，含描邊 padding） */
  bounds: Bounds | null;
  pad: number;
  /** 有移動時第一個軌跡點幾何（PNG 繪製基準） */
  first: BurnPoint | null;
}

export function groupStaticPieces(
  pieces: readonly BurnPiece[],
  videoW = 0,
  videoH = 0,
): StaticBurnGroup[] {
  const groups: StaticBurnGroup[] = [];
  const byKey = new Map<string, StaticBurnGroup>();
  for (const piece of pieces) {
    const { ann } = piece;
    if (ann.kind === "mosaic" || ann.kind === "blur") continue;
    if (hasMotion(ann)) {
      const first = piece.points[0];
      if (ann.kind === "spotlight" && videoW > 0 && videoH > 0) {
        // 移動聚光燈：PNG 做成超大畫布（四周各多一整個畫面壓暗），
        // overlay 只平移不縮放，洞跟著走且壓暗永遠蓋滿畫面。
        // 洞大小以第一點為準（移動中改大小不反映，位置正確優先）。
        const bounds = {
          x: first.x - videoW,
          y: first.y - videoH,
          width: videoW * 2 + Math.abs(first.width),
          height: videoH * 2 + Math.abs(first.height),
        };
        groups.push({
          anns: [ann],
          outStart: piece.outStart,
          outEnd: piece.outEnd,
          fadeIn: piece.fadeIn, fadeOut: piece.fadeOut,
          points: piece.points.map((p) => ({
            t: p.t,
            x: p.x - videoW,
            y: p.y - videoH,
            width: bounds.width,
            height: bounds.height,
          })),
          bounds,
          pad: 0,
          first,
        });
        continue;
      }
      // PNG 只畫標註本身（邊界聯集 + padding），overlay 位置跟著關鍵幀走
      const pad = Math.max(ann.strokeWidth * 2, 16);
      // PNG 以第一個軌跡點幾何繪製（原點移到 pad,pad）；overlay 位置/尺寸
      // 隨軌跡點插值，尺寸變化以 scale 表達式拉伸 PNG 近似
      groups.push({
        anns: [ann],
        outStart: piece.outStart,
        outEnd: piece.outEnd,
        fadeIn: piece.fadeIn, fadeOut: piece.fadeOut,
        points: piece.points.map((p) => ({
          t: p.t,
          x: Math.min(p.x, p.x + p.width) - pad,
          y: Math.min(p.y, p.y + p.height) - pad,
          width: Math.abs(p.width) + pad * 2,
          height: Math.abs(p.height) + pad * 2,
        })),
        bounds: {
          x: Math.min(first.x, first.x + first.width) - pad,
          y: Math.min(first.y, first.y + first.height) - pad,
          width: Math.abs(first.width) + pad * 2,
          height: Math.abs(first.height) + pad * 2,
        },
        pad,
        first,
      });
      continue;
    }
    const key = `${piece.outStart.toFixed(3)}|${piece.outEnd.toFixed(3)}|${piece.fadeIn}|${piece.fadeOut}`;
    const existing = byKey.get(key);
    if (existing) existing.anns.push(ann);
    else {
      const group: StaticBurnGroup = {
        anns: [ann], outStart: piece.outStart, outEnd: piece.outEnd,
        fadeIn: piece.fadeIn, fadeOut: piece.fadeOut, points: null, bounds: null, pad: 0, first: null,
      };
      byKey.set(key, group);
      groups.push(group);
    }
  }
  return groups;
}

/** 時間軸標註軌 lane 分配（重疊標註分行），回傳 annId → lane。 */
export function assignLanes(anns: readonly VideoAnnotation[]): Map<string, number> {
  const lanes = new Map<string, number>();
  const laneEnds: number[] = [];
  for (const ann of [...anns].sort((a, b) => a.start - b.start)) {
    let lane = laneEnds.findIndex((end) => end <= ann.start + 0.001);
    if (lane < 0) {
      lane = laneEnds.length;
      laneEnds.push(ann.end);
    } else {
      laneEnds[lane] = ann.end;
    }
    lanes.set(ann.id, lane);
  }
  return lanes;
}

// ---------- 手動拖移錄軌（track recording） ----------

/** 錄軌取樣點（播放同時拖移，依時間記錄幾何）。 */
export interface TrackSample { t: number; x: number; y: number; width: number; height: number }

/**
 * 錄軌取樣轉關鍵幀：依時間排序、去重（同時間保留最後）、
 * 中位數平滑（window 奇數，端點保留；不用置中平均，避免運動開始
 * 被往前攤開、框比目標早動），再以最小間隔/位移抽稀
 * （預設每 0.1 秒或位移 >2px 才留一幀），避免關鍵幀爆炸。
 * 軌道本質就是密集關鍵幀，之後可切回關鍵幀編輯微調。
 */
export function trackToKeyframes(
  samples: readonly TrackSample[],
  opts: { minInterval?: number; minMove?: number; smoothWindow?: number } = {},
): AnnKeyframe[] {
  const minInterval = opts.minInterval ?? 0.1;
  const minMove = opts.minMove ?? 2;
  const win = Math.max(1, opts.smoothWindow ?? 5);
  const sorted = [...samples]
    .filter((s) => [s.t, s.x, s.y, s.width, s.height].every(Number.isFinite))
    .sort((a, b) => a.t - b.t);
  if (sorted.length === 0) return [];
  // 同時間去重保留最後
  const dedup: TrackSample[] = [];
  for (const s of sorted) {
    if (dedup.length && Math.abs(dedup[dedup.length - 1].t - s.t) < 1e-6) {
      dedup[dedup.length - 1] = s;
    } else dedup.push(s);
  }
  // 中位數平滑（x/y；寬高不平滑，保留使用者調整）。
  // 等速運動零相位、起步/階梯不提前，單點抖動尖峰被去除。
  const half = Math.floor(win / 2);
  const median = (v: number[]) => {
    const a = [...v].sort((p, q) => p - q);
    const m = Math.floor(a.length / 2);
    return a.length % 2 ? a[m] : (a[m - 1] + a[m]) / 2;
  };
  const smoothed = dedup.map((s, i) => {
    if (win <= 1 || i === 0 || i === dedup.length - 1) return s;
    const xs: number[] = []; const ys: number[] = [];
    for (let j = Math.max(0, i - half); j <= Math.min(dedup.length - 1, i + half); j++) {
      xs.push(dedup[j].x); ys.push(dedup[j].y);
    }
    return { ...s, x: median(xs), y: median(ys) };
  });
  // 抽稀：首尾必留，中間間隔與位移都達門檻才留。
  // 靜止錨點：長時間靜止後開始移動時，保留移動前最後一個靜止樣本，
  // 否則插值會從很早的關鍵幀一路蠕動到移動點，框比目標早動。
  const out: AnnKeyframe[] = [];
  const pushWithAnchor = (i: number) => {
    const s = smoothed[i];
    const prev = out[out.length - 1];
    if (prev && i > 0) {
      const p = smoothed[i - 1];
      const anchorStationary = Math.hypot(p.x - prev.x, p.y - prev.y) <= minMove;
      const startsMoving = Math.hypot(s.x - p.x, s.y - p.y) > minMove;
      if (p.t > prev.t + minInterval && anchorStationary && startsMoving) {
        out.push({ ...p });
      }
    }
    out.push({ ...s });
  };
  for (let i = 0; i < smoothed.length; i++) {
    const s = smoothed[i];
    if (i === 0) {
      out.push({ ...s });
      continue;
    }
    if (i === smoothed.length - 1) {
      pushWithAnchor(i);
      continue;
    }
    const prev = out[out.length - 1];
    const moved = Math.hypot(s.x - prev.x, s.y - prev.y);
    const resized = Math.abs(s.width - prev.width) > 1 || Math.abs(s.height - prev.height) > 1;
    if ((s.t - prev.t >= minInterval && moved >= minMove) || resized) {
      pushWithAnchor(i);
    }
  }
  return out.slice(0, MAX_KEYFRAMES);
}

/** 把錄軌結果套到標註：取代區間內關鍵幀（區間外保留），回傳新標註。 */
export function applyTrack(
  ann: VideoAnnotation,
  samples: readonly TrackSample[],
): VideoAnnotation {
  const span = samples.length > 1 ? samples[samples.length - 1].t - samples[0].t : 0;
  const trackKfs = trackToKeyframes(samples, {
    // 自適應抽稀：長區間自動拉大間隔，關鍵幀數不爆上限、匯出表達式不爆長
    minInterval: Math.max(0.1, span / 500),
    minMove: 1,
  })
    .filter((k) => k.t >= ann.start - 0.001 && k.t <= ann.end + 0.001)
    .map((k) => ({ ...k, t: clamp(k.t, ann.start, ann.end) }));
  if (trackKfs.length === 0) return ann;
  const outside = ann.keyframes.filter(
    (k) => k.t < trackKfs[0].t - 0.02 || k.t > trackKfs[trackKfs.length - 1].t + 0.02,
  );
  return {
    ...ann,
    keyframes: [...outside, ...trackKfs].sort((a, b) => a.t - b.t),
  };
}

/**
 * 偵測既有標註關鍵幀數增加（拖曳在新時間打幀），供 UI 回饋。
 * 新建標註（prev 無此 id）不算，避免新增當下誤報。
 */
export function keyframeAdded(
  prev: readonly VideoAnnotation[],
  next: readonly VideoAnnotation[],
): { annId: string; count: number } | null {
  for (const ann of next) {
    const before = prev.find((a) => a.id === ann.id);
    if (before && ann.keyframes.length > before.keyframes.length) {
      return { annId: ann.id, count: ann.keyframes.length };
    }
  }
  return null;
}

/** 清除軌道/關鍵幀，回到固定位置（保留目前幾何一幀）。 */
export function clearKeyframes(ann: VideoAnnotation, atTime: number): VideoAnnotation {
  const g = geometryAt(ann, atTime);
  return {
    ...ann, ...g,
    keyframes: [{ t: ann.start, ...g }],
  };
}
