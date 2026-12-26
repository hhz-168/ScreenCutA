import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildVideoProject, serializeVideoProject, parseVideoProject,
} from "../src/lib/video-project.ts";
import { makeVideoAnn } from "../src/lib/video-annotations.ts";

test("video project: 往返保留段/標註/跟丟/匯出設定", () => {
  const ann = makeVideoAnn("mosaic", 2, 33, { x: 10, y: 20, width: 100, height: 80 });
  ann.keyframes.push({ t: 5, x: 60, y: 20, width: 100, height: 80 });
  const p = buildVideoProject({
    duration: 33,
    segments: [{ start: 0, end: 10 }, { start: 15, end: 33 }],
    annotations: [ann],
    lostRanges: { [ann.id]: [{ start: 3, end: 4 }] },
    export: { tab: "gif", preset: "720p", gifPresetId: "gif-medium", gifWidth: 480, gifFps: 10 },
    playhead: 7.5,
    savedAt: "2026-12-26T20:30:00.000Z",
  });
  const back = parseVideoProject(serializeVideoProject(p), 33);
  assert.equal(back.segments.length, 2);
  assert.equal(back.annotations[0].kind, "mosaic");
  assert.equal(back.annotations[0].keyframes.length, 2);
  assert.deepEqual(back.lostRanges[ann.id], [{ start: 3, end: 4 }]);
  assert.equal(back.export.tab, "gif");
  assert.equal(back.playhead, 7.5);
});

test("video project: 損壞/格式不符 throw，壞項淨化夾值", () => {
  assert.throws(() => parseVideoProject("{oops", 33));
  assert.throws(() => parseVideoProject(JSON.stringify({ format: "x", version: 1 }), 33));
  const back = parseVideoProject(JSON.stringify({
    format: "screencuta-video-project", version: 1, duration: 33,
    segments: [{ start: -5, end: 99 }, { start: 20, end: 10 }, "junk"],
    annotations: [
      { id: "a1", kind: "mosaic", start: 1, end: 999, color: "red", keyframes: [{ t: 2, x: 0, y: 0, width: 0, height: 0 }] },
      { id: "a2", kind: "nope", start: 0, end: 1 },
    ],
    lostRanges: { a1: [{ start: 1, end: 2 }], ghost: [{ start: 0, end: 1 }] },
    export: { tab: "avi", preset: "4k", gifWidth: 99999, gifFps: 0 },
    playhead: 999,
  }), 33);
  assert.deepEqual(back.segments, [{ start: 0, end: 33 }]);
  assert.equal(back.annotations.length, 1);
  assert.equal(back.annotations[0].end, 33);
  assert.equal(back.annotations[0].color, "#e11d48");
  assert.equal(back.annotations[0].keyframes[0].width, 1);
  assert.deepEqual(Object.keys(back.lostRanges), ["a1"]);
  assert.equal(back.export.tab, "mp4");
  assert.equal(back.export.preset, "original");
  assert.equal(back.export.gifWidth, 1920);
  assert.equal(back.playhead, 33);
});

test("video project: followKind/followPattern 記在標註、舊檔相容、壞值淨化", () => {
  const mk = (extra) => JSON.stringify({
    format: "screencuta-video-project", version: 1, duration: 33,
    segments: [{ start: 0, end: 33 }],
    annotations: [{ id: "a1", kind: "blur", start: 1, end: 9, keyframes: [], ...extra }],
    lostRanges: {}, export: {}, playhead: 0,
  });
  const back = parseVideoProject(mk({ followKind: "text", followPattern: "目標*", followAll: true }), 33);
  assert.equal(back.annotations[0].followKind, "text");
  assert.equal(back.annotations[0].followPattern, "目標*");
  assert.equal(back.annotations[0].followAll, true);
  const old = parseVideoProject(mk({}), 33);
  assert.equal(old.annotations[0].followKind, undefined);
  const bad = parseVideoProject(mk({ followKind: "nope", followPattern: 42, followAll: "yes" }), 33);
  assert.equal(bad.annotations[0].followKind, undefined);
  assert.equal(bad.annotations[0].followPattern, undefined);
  assert.equal(bad.annotations[0].followAll, undefined);
});
