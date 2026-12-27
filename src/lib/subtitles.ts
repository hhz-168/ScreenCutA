// ScreenCutA 自動字幕（v0.21.0）：Whisper 段落 → 字幕標註、SRT 產生。
// 本檔不依賴 DOM / Tauri，可由 node --test 驗證。

import {
  makeVideoAnn, type VideoAnnotation,
} from "./video-annotations.ts";

/** Whisper 辨識段落（後端 transcribe_video 回傳）。 */
export interface SubtitleSegment {
  start: number;
  end: number;
  text: string;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** 段落正規化：去空白/空段、排序、夾進影片長度、end<=start 補 0.4s、重疊收邊。 */
export function normalizeSubtitleSegments(
  segs: readonly SubtitleSegment[],
  duration: number,
): SubtitleSegment[] {
  const dur = duration > 0 ? duration : Number.MAX_SAFE_INTEGER;
  const out = segs
    .map((s) => ({
      start: clamp(Number.isFinite(s.start) ? s.start : 0, 0, dur),
      end: clamp(Number.isFinite(s.end) ? s.end : 0, 0, dur),
      text: (s.text ?? "").trim(),
    }))
    .filter((s) => s.text.length > 0 && s.start < dur)
    .sort((a, b) => a.start - b.start);
  for (const s of out) {
    if (s.end <= s.start) s.end = Math.min(dur, s.start + 0.4);
  }
  for (let i = 0; i + 1 < out.length; i++) {
    if (out[i].end > out[i + 1].start) {
      out[i].end = Math.max(out[i].start + 0.1, out[i + 1].start);
    }
  }
  return out.filter((s) => s.end > s.start);
}

/** 字元寬度估計（px）：CJK/全形 ≈ 1em，其餘 ≈ 0.55em，空白 0.3em。 */
export function charWidthPx(ch: string, fontSize: number): number {
  const cp = ch.codePointAt(0) ?? 0;
  if (ch === " " || ch === "\t") return fontSize * 0.3;
  const wide =
    (cp >= 0x1100 && cp <= 0x115f) || // Hangul Jamo
    (cp >= 0x2e80 && cp <= 0xa4cf) || // CJK 部首/漢字/假名/諺文音節前段
    (cp >= 0xac00 && cp <= 0xd7a3) || // Hangul 音節
    (cp >= 0xf900 && cp <= 0xfaff) || // CJK 相容表意
    (cp >= 0xfe30 && cp <= 0xfe4f) || // CJK 相容形式
    (cp >= 0xff00 && cp <= 0xff60) || // 全形 ASCII/標點
    (cp >= 0x20000 && cp <= 0x3fffd); // CJK 擴展
  return fontSize * (wide ? 1 : 0.55);
}

export function textWidthPx(text: string, fontSize: number): number {
  let w = 0;
  for (const ch of text) w += charWidthPx(ch, fontSize);
  return w;
}

/**
 * 字幕文字折行：依估計寬度貪婪折行（英文盡量在空白處斷，中文逐字可斷），
 * 最多 maxLines 行；超過時最後一行截斷加 …（原文仍在標註 text 欄可編輯，
 * 折行只影響顯示文字——注意：回傳的是顯示用文字，呼叫端存入標註）。
 */
export function wrapSubtitleText(
  text: string,
  maxWidthPx: number,
  fontSize: number,
  maxLines = 2,
): string {
  const clean = text.replace(/\s+/g, " ").trim();
  if (!clean || maxWidthPx <= 0) return clean;
  if (textWidthPx(clean, fontSize) <= maxWidthPx) return clean;
  const lines: string[] = [];
  let rest = clean;
  while (rest && lines.length < maxLines) {
    if (textWidthPx(rest, fontSize) <= maxWidthPx) {
      lines.push(rest);
      rest = "";
      break;
    }
    // 找能塞進一行的最長前綴
    let w = 0;
    let cut = 0;
    for (const ch of rest) {
      const cw = charWidthPx(ch, fontSize);
      if (w + cw > maxWidthPx && cut > 0) break;
      w += cw;
      cut += ch.length;
    }
    let line = rest.slice(0, cut);
    let next = rest.slice(cut);
    // 英文在空白處斷行較自然：前綴內有空白且不致太短就退到空白
    const sp = line.lastIndexOf(" ");
    if (sp > line.length * 0.5 && next && !next.startsWith(" ")) {
      next = line.slice(sp + 1) + next;
      line = line.slice(0, sp);
    }
    lines.push(line.trim());
    rest = next.trim();
  }
  if (rest && lines.length > 0) {
    // 塞不下：最後一行截斷加刪節號，明示有省略
    let last = lines[lines.length - 1];
    while (last && textWidthPx(last + "…", fontSize) > maxWidthPx) {
      last = last.slice(0, -1);
    }
    lines[lines.length - 1] = last.trimEnd() + "…";
  }
  return lines.join("\n");
}

/**
 * Whisper 段落 → 字幕標註（底部置中，樣式比照手動字幕條：
 * x=5%W、width=90%W、底部留 4%H；高度依折行行數；auto=true 供重新辨識取代）。
 * fontSize 依影片高縮放（1080p ≈ 48），夾 20–72；fade 關（短段淡入淡出會閃）。
 */
export function segmentsToSubtitleAnns(
  segs: readonly SubtitleSegment[],
  videoW: number,
  videoH: number,
  duration: number,
): VideoAnnotation[] {
  const fontSize = Math.round(clamp(videoH * 0.045, 20, 72)) || 48;
  const width = videoW * 0.9;
  const x = videoW * 0.05;
  return normalizeSubtitleSegments(segs, duration).map((s) => {
    const text = wrapSubtitleText(s.text, width - fontSize * 0.8, fontSize, 2);
    const lines = text.split("\n").length;
    const height = lines * fontSize * 1.3 + fontSize * 0.6;
    return makeVideoAnn("subtitle", s.start, duration, {
      end: s.end,
      fade: false,
      auto: true,
      x,
      y: Math.max(0, videoH - height - videoH * 0.04),
      width,
      height,
      text,
      fontSize,
    });
  });
}

/** SRT 時間格式 HH:MM:SS,mmm */
export function formatSrtTime(secs: number): string {
  const ms = Math.max(0, Math.round(secs * 1000));
  const h = Math.floor(ms / 3_600_000);
  const m = Math.floor((ms % 3_600_000) / 60_000);
  const s = Math.floor((ms % 60_000) / 1000);
  const r = ms % 1000;
  const pad = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${pad(h)}:${pad(m)}:${pad(s)},${pad(r, 3)}`;
}

/**
 * 字幕標註 → SRT 內容（只收 kind=subtitle、文字非空；依 start 排序；
 * CRLF + BOM，Windows 播放器/記事本中文不亂碼）。
 */
export function buildSrt(anns: readonly VideoAnnotation[]): string {
  const subs = anns
    .filter((a) => a.kind === "subtitle" && a.text.trim().length > 0)
    .sort((a, b) => a.start - b.start);
  const blocks = subs.map((a, i) =>
    `${i + 1}\r\n${formatSrtTime(a.start)} --> ${formatSrtTime(Math.max(a.end, a.start + 0.1))}\r\n${a.text.trim()}\r\n`,
  );
  return "\uFEFF" + blocks.join("\r\n");
}
