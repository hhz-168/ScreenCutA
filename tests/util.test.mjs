import { test } from "node:test";
import assert from "node:assert/strict";
import {
  fmtTime,
  clampDelaySecs,
  validateTrimParams,
  clampPoint,
  rectFromPoints,
  shouldHandleEvent,
  virtualWindow,
  clampTabStripWidth,
  TAB_STRIP_MIN_W,
  TAB_STRIP_MAX_W,
  TAB_STRIP_DEFAULT_W,
  captureFileName,
  clampSidebarWidth,
  SIDEBAR_MIN_W,
  SIDEBAR_MAX_W,
  SIDEBAR_DEFAULT_W,
  makeSegment,
  keptDuration,
  segmentAt,
  nextKeptTime,
  splitSegmentAt,
  deleteSegment,
  setSelectionIn,
  setSelectionOut,
  estimateExportBytes,
  estimateGifBytes,
  fmtBytes,
  PLAYBACK_RATES,
  stepPlaybackRate,
  frameStepTime,
  maxTimelineZoom,
  clampTimelineZoom,
  zoomAnchorScrollLeft,
  rulerStepSecs,
} from "../src/lib/util.ts";

test("fmtTime: 不出現 0:60", () => {
  assert.equal(fmtTime(59.97), "1:00.0");
  assert.equal(fmtTime(59.94), "0:59.9");
  assert.equal(fmtTime(0), "0:00.0");
  assert.equal(fmtTime(61.25), "1:01.3");
  assert.equal(fmtTime(-5), "0:00.0");
  assert.equal(fmtTime(NaN), "0:00.0");
  assert.equal(fmtTime(600), "10:00.0");
});

test("clampDelaySecs: 上限 60", () => {
  assert.equal(clampDelaySecs(0), 0);
  assert.equal(clampDelaySecs(10), 10);
  assert.equal(clampDelaySecs(999), 60);
  assert.equal(clampDelaySecs(-3), 0);
  assert.equal(clampDelaySecs(NaN), 0);
});

test("validateTrimParams: 範圍與夾值", () => {
  assert.equal(validateTrimParams({ start: 1, end: 5, gifWidth: 640, gifFps: 12 }, 10).ok, true);
  const bad = validateTrimParams({ start: 5, end: 5, gifWidth: 640, gifFps: 12 }, 10);
  assert.equal(bad.ok, false);
  assert.equal(bad.errorKey, "invalidRange");
  const clamped = validateTrimParams({ start: -2, end: 999, gifWidth: 9999, gifFps: 99 }, 10);
  assert.deepEqual(clamped.value, { start: 0, end: 10, gifWidth: 1920, gifFps: 30 });
  assert.equal(clamped.ok, true);
  assert.equal(
    validateTrimParams({ start: NaN, end: 5, gifWidth: 640, gifFps: 12 }, 10).ok,
    false,
  );
  // duration 未知時不夾 end
  assert.equal(validateTrimParams({ start: 0, end: 100, gifWidth: 640, gifFps: 12 }, 0).value.end, 100);
});

test("clampPoint / rectFromPoints", () => {
  assert.deepEqual(clampPoint(-10, 9999, 800, 600), { x: 0, y: 600 });
  assert.deepEqual(rectFromPoints(100, 80, 20, 30), { x: 20, y: 30, width: 80, height: 50 });
});

test("shouldHandleEvent: 同 key 視窗內去重、過期放行", () => {
  const seen = new Map();
  assert.equal(shouldHandleEvent(seen, "capture:/a.png", 1000), true);
  assert.equal(shouldHandleEvent(seen, "capture:/a.png", 1500), false);
  assert.equal(shouldHandleEvent(seen, "capture:/b.png", 1500), true);
  assert.equal(shouldHandleEvent(seen, "capture:/a.png", 1000 + 3001), true);
});

test("virtualWindow: 基本視窗與 overscan", () => {
  // rowHeight 32、viewport 640（20 列）、scrollTop 3200（第 100 列）、overscan 預設 5
  assert.deepEqual(
    virtualWindow({ scrollTop: 3200, viewportHeight: 640, rowHeight: 32, totalRows: 3000 }),
    { startRow: 95, endRow: 125, offsetY: 95 * 32, totalHeight: 3000 * 32 },
  );
  assert.deepEqual(
    virtualWindow({ scrollTop: 3200, viewportHeight: 640, rowHeight: 32, totalRows: 3000, overscan: 0 }),
    { startRow: 100, endRow: 120, offsetY: 3200, totalHeight: 96000 },
  );
  // scrollTop 非列高整數倍時含部分可見列
  const partial = virtualWindow({ scrollTop: 3210, viewportHeight: 640, rowHeight: 32, totalRows: 3000, overscan: 0 });
  assert.equal(partial.startRow, 100);
  assert.equal(partial.endRow, 121);
});

test("virtualWindow: 邊界 clamp（負 scroll、超底、0 列、3000 筆有界）", () => {
  const top = virtualWindow({ scrollTop: -500, viewportHeight: 640, rowHeight: 32, totalRows: 3000 });
  assert.equal(top.startRow, 0);
  assert.equal(top.offsetY, 0);
  const bottom = virtualWindow({ scrollTop: 10 ** 9, viewportHeight: 640, rowHeight: 32, totalRows: 3000 });
  assert.equal(bottom.endRow, 3000);
  assert.equal(bottom.startRow, 3000 - 20 - 5); // 夾到最後一個視窗
  assert.equal(bottom.offsetY, bottom.startRow * 32);
  assert.deepEqual(
    virtualWindow({ scrollTop: 100, viewportHeight: 640, rowHeight: 32, totalRows: 0 }),
    { startRow: 0, endRow: 0, offsetY: 0, totalHeight: 0 },
  );
  assert.deepEqual(
    virtualWindow({ scrollTop: NaN, viewportHeight: 640, rowHeight: 0, totalRows: 3000 }),
    { startRow: 0, endRow: 0, offsetY: 0, totalHeight: 0 },
  );
  // viewport 比全部內容高：全顯示
  assert.deepEqual(
    virtualWindow({ scrollTop: 999, viewportHeight: 10000, rowHeight: 32, totalRows: 10 }),
    { startRow: 0, endRow: 10, offsetY: 0, totalHeight: 320 },
  );
  // 3000 筆任意捲動位置：渲染列數有界（可見 20 + 部分列 1 + overscan 10）
  for (const scrollTop of [0, 1, 12345, 48000, 95360, 96000, 10 ** 7]) {
    const w = virtualWindow({ scrollTop, viewportHeight: 640, rowHeight: 32, totalRows: 3000 });
    assert.ok(w.startRow >= 0 && w.endRow <= 3000, `scrollTop=${scrollTop}`);
    assert.ok(w.endRow - w.startRow <= 31, `scrollTop=${scrollTop} 列數=${w.endRow - w.startRow}`);
    assert.equal(w.offsetY, w.startRow * 32);
    assert.equal(w.totalHeight, 96000);
  }
});

test("clampTabStripWidth: 左欄寬度夾 72–320、異常回預設", () => {
  assert.equal(clampTabStripWidth(104), 104);
  assert.equal(clampTabStripWidth(200.6), 201);
  assert.equal(clampTabStripWidth(10), TAB_STRIP_MIN_W);
  assert.equal(clampTabStripWidth(9999), TAB_STRIP_MAX_W);
  assert.equal(clampTabStripWidth(NaN), TAB_STRIP_DEFAULT_W);
  assert.equal(clampTabStripWidth(Infinity), TAB_STRIP_DEFAULT_W);
});

test("clampSidebarWidth: 主選單寬度夾 148–360、異常回預設 216", () => {
  assert.equal(clampSidebarWidth(216), 216);
  assert.equal(clampSidebarWidth(260.4), 260);
  assert.equal(clampSidebarWidth(10), SIDEBAR_MIN_W);
  assert.equal(clampSidebarWidth(9999), SIDEBAR_MAX_W);
  assert.equal(clampSidebarWidth(NaN), SIDEBAR_DEFAULT_W);
  assert.equal(clampSidebarWidth(Infinity), SIDEBAR_DEFAULT_W);
});

test("captureFileName: capture-YYYYMMDD-HHMMSS.png 補零", () => {
  assert.equal(
    captureFileName(new Date(2026, 11, 25, 3, 6, 9)),
    "capture-20261225-030609.png",
  );
  assert.equal(
    captureFileName(new Date(2027, 0, 2, 23, 59, 58)),
    "capture-20270102-235958.png",
  );
});

test("segments: 切割/刪段/保留長度", () => {
  const segs = [makeSegment(0, 10)];
  const cut = splitSegmentAt(segs, 4);
  assert.equal(cut.length, 2);
  assert.deepEqual(cut.map((s) => [s.start, s.end]), [[0, 4], [4, 10]]);
  assert.equal(splitSegmentAt(segs, 0.01), null); // 太靠邊界
  assert.equal(splitSegmentAt(segs, 20), null); // 段外
  const cut2 = splitSegmentAt(cut, 7);
  assert.equal(cut2.length, 3);
  const afterDelete = deleteSegment(cut2, cut2[1].id);
  assert.deepEqual(afterDelete.map((s) => [s.start, s.end]), [[0, 4], [7, 10]]);
  assert.equal(keptDuration(afterDelete), 7);
  assert.equal(deleteSegment(segs, segs[0].id), null); // 至少留一段
});

test("segments: 播放跳段與選區把手", () => {
  const segs = [makeSegment(1, 4), makeSegment(7, 10)];
  assert.equal(segmentAt(segs, 2).start, 1);
  assert.equal(segmentAt(segs, 5), null);
  assert.equal(nextKeptTime(segs, 0), 1);
  assert.equal(nextKeptTime(segs, 2), 2);
  assert.equal(nextKeptTime(segs, 5), 7); // 空隙跳下一段
  assert.equal(nextKeptTime(segs, 10), null); // 超出結尾
  const inMoved = setSelectionIn(segs, 2, 10);
  assert.equal(inMoved[0].start, 2);
  assert.equal(setSelectionIn(segs, 99, 10)[0].start, 4 - 0.05);
  const outMoved = setSelectionOut(segs, 8, 10);
  assert.equal(outMoved[1].end, 8);
  assert.equal(setSelectionOut(segs, 99, 10)[1].end, 10);
});

test("estimate: 匯出大小估計與 fmtBytes", () => {
  const base = { keptSecs: 10, segmentCount: 1, sourceBitrateBps: 8_000_000, width: 1920, height: 1080, hasAudio: true };
  assert.equal(estimateExportBytes({ ...base, preset: "original" }), 10_000_000);
  // 多段 re-encode 打折
  assert.ok(estimateExportBytes({ ...base, preset: "original", segmentCount: 3 }) < 10_000_000);
  // 720p 目標位元率低於來源
  const p720 = estimateExportBytes({ ...base, preset: "720p" });
  assert.ok(p720 < 10_000_000 && p720 > 0);
  // 來源位元率低時不放大估計
  const low = estimateExportBytes({ ...base, preset: "720p", sourceBitrateBps: 1_000_000 });
  assert.equal(low, 1_250_000);
  assert.equal(estimateExportBytes({ ...base, preset: "480p", keptSecs: 0 }), 0);
  assert.ok(estimateGifBytes({ keptSecs: 2, width: 640, fps: 12, sourceWidth: 1920, sourceHeight: 1080 }) > 0);
  assert.equal(fmtBytes(512), "512 B");
  assert.equal(fmtBytes(1536), "1.5 KB");
  assert.equal(fmtBytes(10 * 1024 * 1024), "10.0 MB");
});

test("播放倍速檔位含 0.1 下限，步進到端點停住", () => {
  assert.deepEqual([...PLAYBACK_RATES], [0.1, 0.25, 0.5, 0.75, 1, 1.25, 1.5, 2]);
  assert.equal(stepPlaybackRate(1, -1), 0.75);
  assert.equal(stepPlaybackRate(0.25, -1), 0.1);
  assert.equal(stepPlaybackRate(0.1, -1), 0.1);
  assert.equal(stepPlaybackRate(1.5, 1), 2);
  assert.equal(stepPlaybackRate(2, 1), 2);
});

test("timeline zoom: 上限依長度、clamp、游標錨點、刻度", () => {
  assert.equal(maxTimelineZoom(0), 1);
  assert.equal(maxTimelineZoom(3), 1.5);
  assert.equal(maxTimelineZoom(33), 16.5);
  assert.equal(maxTimelineZoom(600), 20);
  assert.equal(clampTimelineZoom(0.5, 33), 1);
  assert.equal(clampTimelineZoom(99, 33), 16.5);
  assert.equal(clampTimelineZoom(Number.NaN, 33), 1);
  // 游標下時間點不動：(100+200)*2-200=400
  assert.equal(zoomAnchorScrollLeft({ scrollLeft: 100, cursorX: 200, oldZoom: 1, newZoom: 2 }), 400);
  assert.equal(zoomAnchorScrollLeft({ scrollLeft: 400, cursorX: 200, oldZoom: 2, newZoom: 1 }), 100);
  assert.equal(rulerStepSecs(33), 5);
  assert.equal(rulerStepSecs(3.3), 0.5);
  assert.equal(rulerStepSecs(600), 60);
});

test("frameStepTime 逐幀吸附幀格（24fps 一幀 1/24）", () => {
  assert.ok(Math.abs(frameStepTime(1, 24, 1) - (1 + 1 / 24)) < 1e-9);
  assert.ok(Math.abs(frameStepTime(1, 24, -10) - (1 - 10 / 24)) < 1e-9);
  assert.equal(frameStepTime(0.01, 24, -1), 0);
  assert.ok(Math.abs(frameStepTime(1.02, 24, 1) - 25 / 24) < 1e-9);
});
