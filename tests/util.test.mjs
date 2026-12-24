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
