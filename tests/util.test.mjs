import { test } from "node:test";
import assert from "node:assert/strict";
import {
  fmtTime,
  clampDelaySecs,
  validateTrimParams,
  clampPoint,
  rectFromPoints,
  shouldHandleEvent,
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
