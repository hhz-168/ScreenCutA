import { test } from "node:test";
import assert from "node:assert/strict";
import {
  makeVideoAnn, geometryAt, upsertKeyframe, deleteKeyframe, copyPrevKeyframe,
  annAlphaAt, annDisplayAlpha, annVisibleAt, remapAnnotations, groupStaticPieces, hasMotion, assignLanes,
  buildVideoAnnSvg, keyframeAdded, clipAnnInterval, subtractRanges, duplicateVideoAnn,
} from "../src/lib/video-annotations.ts";

const seg = (start, end) => ({ id: `s${start}`, start, end, overlays: [] });

test("預設區間播放頭+3秒、建立即有關鍵幀", () => {
  const a = makeVideoAnn("rect", 2, 20, { x: 10, y: 10, width: 100, height: 50 });
  assert.equal(a.start, 2);
  assert.equal(a.end, 5);
  assert.equal(a.keyframes.length, 1);
  assert.equal(makeVideoAnn("rect", 19, 20).end, 20);
});

test("關鍵幀插值：位置線性跟隨、端點外夾住", () => {
  let a = { ...makeVideoAnn("mosaic", 0, 10, { x: 0, y: 0, width: 100, height: 100 }), end: 10 };
  a = upsertKeyframe(a, 4, { x: 400, y: 200, width: 200, height: 100 });
  assert.deepEqual(geometryAt(a, 2), { x: 200, y: 100, width: 150, height: 100 });
  assert.equal(geometryAt(a, 9).x, 400);
  assert.equal(hasMotion(a), true);
});

test("同時間拖曳更新關鍵幀不新增；刪除保留至少一個；複製前一幀", () => {
  let a = { ...makeVideoAnn("mosaic", 0, 10, { x: 0, y: 0, width: 50, height: 50 }), end: 10 };
  a = upsertKeyframe(a, 2, { x: 100, y: 0, width: 50, height: 50 });
  a = upsertKeyframe(a, 2.01, { x: 120, y: 0, width: 50, height: 50 });
  assert.equal(a.keyframes.length, 2);
  assert.equal(geometryAt(a, 2).x, 120);
  a = copyPrevKeyframe(a, 5);
  assert.equal(geometryAt(a, 5).x, 120);
  a = deleteKeyframe(a, 5);
  assert.equal(a.keyframes.length, 2);
  a = deleteKeyframe(a, 2);
  a = deleteKeyframe(a, 0);
  assert.equal(a.keyframes.length, 1);
});

test("淡入淡出 alpha", () => {
  const a = makeVideoAnn("text", 1, 4, { text: "hi" });
  assert.equal(annAlphaAt(a, 1), 0);
  assert.equal(annAlphaAt(a, 2), 1);
  assert.ok(Math.abs(annAlphaAt(a, 3.85) - 0.5) < 0.01);
  assert.equal(annAlphaAt({ ...a, fade: false }, 1), 1);
});

test("編輯模式標註全不透明（新增當下看見）、預覽照淡入", () => {
  const a = makeVideoAnn("rect", 1, 4, {});
  assert.equal(annDisplayAlpha(a, 1, false), 1);
  assert.equal(annDisplayAlpha(a, 3.9, false), 1);
  assert.equal(annDisplayAlpha(a, 1, true), 0);
  assert.equal(annDisplayAlpha(a, 2, true), 1);
});

test("刪段重映射：交集映射輸出時間、完全刪除 dropped、部分 clipped", () => {
  const segments = [seg(0, 4), seg(6, 10)]; // 刪 4-6，輸出長 8
  const a = { ...makeVideoAnn("arrow", 3, 20, {}), end: 7 }; // 跨刪除段
  const b = { ...makeVideoAnn("text", 4.5, 20, {}), end: 5.5 }; // 全在刪除段
  const c = { ...makeVideoAnn("rect", 7, 20, {}), end: 9 };
  const r = remapAnnotations([a, b, c], segments);
  assert.deepEqual(r.dropped.map((x) => x.id), [b.id]);
  assert.deepEqual(r.clipped.map((x) => x.id), [a.id]);
  const aPieces = r.pieces.filter((p) => p.ann.id === a.id);
  assert.equal(aPieces.length, 2);
  assert.deepEqual([aPieces[0].outStart, aPieces[0].outEnd], [3, 4]);
  assert.deepEqual([aPieces[1].outStart, aPieces[1].outEnd], [4, 5]);
  const cPiece = r.pieces.find((p) => p.ann.id === c.id);
  assert.deepEqual([cPiece.outStart, cPiece.outEnd], [5, 7]);
});

test("重映射 points 含關鍵幀且時間換算、端點插值", () => {
  let a = makeVideoAnn("mosaic", 0, 20, { x: 0, y: 0, width: 100, height: 100 });
  a = { ...a, end: 10 };
  a = upsertKeyframe(a, 8, { x: 800, y: 0, width: 100, height: 100 });
  const r = remapAnnotations([a], [seg(2, 6), seg(6, 10)]);
  // 第一段 2-6：points t=0(x=200),4(x=600)
  assert.equal(r.pieces[0].points[0].t, 0);
  assert.equal(r.pieces[0].points[0].x, 200);
  assert.equal(r.pieces[0].points.at(-1).x, 600);
  // 第二段含關鍵幀 8 -> 輸出 6
  assert.ok(r.pieces[1].points.some((p) => p.t === 6 && p.x === 800));
});

test("靜態分組：同區間合併、移動獨立、馬賽克不進 PNG", () => {
  const a = makeVideoAnn("rect", 1, 20, { x: 0, y: 0, width: 10, height: 10 });
  const b = makeVideoAnn("text", 1, 20, { text: "x" });
  let m = makeVideoAnn("arrow", 1, 20, { x: 0, y: 0, width: 100, height: 50, x2: 100, y2: 50 });
  m = upsertKeyframe(m, 3, { x: 300, y: 0, width: 100, height: 50 });
  const mos = makeVideoAnn("mosaic", 1, 20, {});
  const r = remapAnnotations([a, b, m, mos], [seg(0, 20)]);
  const groups = groupStaticPieces(r.pieces);
  assert.equal(groups.length, 2);
  assert.equal(groups[0].anns.length, 2);
  assert.equal(groups[1].points.at(-1).x, 300 - groups[1].pad);
});

test("lane 分配重疊分行", () => {
  const a = makeVideoAnn("rect", 0, 20, {});
  const b = makeVideoAnn("rect", 1, 20, {});
  const c = makeVideoAnn("rect", 5, 20, {});
  const lanes = assignLanes([a, b, c]);
  assert.equal(lanes.get(a.id), 0);
  assert.equal(lanes.get(b.id), 1);
  assert.equal(lanes.get(c.id), 0);
});

test("SVG：聚光燈挖洞、字幕條、文字跳脫", () => {
  const spot = makeVideoAnn("spotlight", 0, 10, { x: 100, y: 100, width: 200, height: 100 });
  const sub = makeVideoAnn("subtitle", 0, 10, { x: 0, y: 900, width: 1920, height: 120, text: "<b>字幕</b>" });
  const svg = buildVideoAnnSvg([spot, sub], 1, 1920, 1080);
  assert.match(svg, /fill-rule="evenodd"/);
  assert.match(svg, /&lt;b&gt;字幕&lt;\/b&gt;/);
});

import { trackToKeyframes, applyTrack, clearKeyframes } from "../src/lib/video-annotations.ts";

test("錄軌：取樣平滑抽稀成關鍵幀、跟隨軌跡", () => {
  // 模擬拖著馬賽克跟移動色塊：x 從 0 線性到 900（0-3s，60fps 取樣+抖動）
  const samples = [];
  for (let i = 0; i <= 180; i++) {
    const t = i / 60;
    samples.push({ t, x: t * 300 + (i % 2 ? 3 : -3), y: 100, width: 120, height: 120 });
  }
  const kfs = trackToKeyframes(samples);
  assert.ok(kfs.length >= 10 && kfs.length <= 40, `kfs=${kfs.length}`);
  assert.equal(kfs[0].t, 0);
  assert.equal(kfs.at(-1).t, 3);
  // 平滑後中段接近真值
  const mid = kfs.reduce((a, b) => Math.abs(b.t - 1.5) < Math.abs(a.t - 1.5) ? b : a);
  assert.ok(Math.abs(mid.x - 450) < 15, `mid.x=${mid.x}`);
});

test("跟隨起步不提前：靜止後移動，框不比目標早動", () => {
  // 6fps 取樣：t<2 靜止 x=100，之後 150px/s 等速（v0.14.2 修提前移動）
  const samples = [];
  for (let i = 0; i <= 30; i++) {
    const t = i / 6;
    samples.push({ t, x: t < 2 ? 100 : 100 + 150 * (t - 2), y: 100, width: 120, height: 90 });
  }
  const kfs = trackToKeyframes(samples, { minInterval: 0.1, minMove: 1 });
  // 起步前所有關鍵幀都在靜止位置（置中平均會在 t=1.667 就開始動）
  for (const k of kfs.filter((k) => k.t < 2)) assert.equal(k.x, 100, `t=${k.t} x=${k.x}`);
  // 靜止錨點保留：移動前最後靜止樣本在關鍵幀中，插值不提前蠕動
  assert.ok(kfs.some((k) => k.t === 2 && k.x === 100));
  // 等速段零相位：關鍵幀位置貼真值
  for (const k of kfs.filter((k) => k.t >= 2.5 && k.t <= 4.5)) {
    assert.ok(Math.abs(k.x - (100 + 150 * (k.t - 2))) < 1, `t=${k.t} x=${k.x}`);
  }
});

test("錄軌套用取代區間內關鍵幀、清除回固定", () => {
  let a = { ...makeVideoAnn("mosaic", 0, 20, { x: 0, y: 0, width: 100, height: 100 }), end: 10 };
  a = upsertKeyframe(a, 9, { x: 900, y: 0, width: 100, height: 100 });
  const samples = [
    { t: 1, x: 100, y: 50, width: 100, height: 100 },
    { t: 2, x: 300, y: 50, width: 100, height: 100 },
    { t: 3, x: 500, y: 50, width: 100, height: 100 },
  ];
  const tracked = applyTrack(a, samples);
  assert.equal(geometryAt(tracked, 2).x, 300);
  assert.equal(geometryAt(tracked, 9).x, 900); // 區間外關鍵幀保留
  const cleared = clearKeyframes(tracked, 2);
  assert.equal(cleared.keyframes.length, 1);
  assert.equal(geometryAt(cleared, 8).x, 300);
});

test("移動聚光燈：超大畫布 bounds、overlay 只平移不縮放", () => {
  let spot = makeVideoAnn("spotlight", 0, 20, { x: 100, y: 100, width: 200, height: 100 });
  spot = { ...spot, end: 4 };
  spot = upsertKeyframe(spot, 4, { x: 900, y: 500, width: 200, height: 100 });
  const r = remapAnnotations([spot], [seg(0, 20)]);
  const groups = groupStaticPieces(r.pieces, 1280, 720);
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0].bounds, { x: -1180, y: -620, width: 2760, height: 1540 });
  assert.equal(groups[0].points[0].x, -1180);
  assert.equal(groups[0].points.at(-1).x, -380);
  assert.ok(groups[0].points.every((p) => p.width === 2760 && p.height === 1540));
  assert.equal(groups[0].first.x, 100);
});

test("標註只在區間內顯示（起訖含、區間外無殘影）", () => {
  const a = makeVideoAnn("rect", 2, 20); // 2..5
  assert.equal(annVisibleAt(a, 1.99), false);
  assert.equal(annVisibleAt(a, 2), true);
  assert.equal(annVisibleAt(a, 4.99), true);
  assert.equal(annVisibleAt(a, 5), true); // 結尾幀含入，全片區間最後一幀不失效
  assert.equal(annVisibleAt(a, 5.01), false);
  assert.equal(annVisibleAt(a, 8), false);
});

test("keyframeAdded：既有標註打新幀才回報，新建不誤報", () => {
  const a = makeVideoAnn("mosaic", 1, 20, { x: 0, y: 0, width: 100, height: 100 });
  assert.equal(keyframeAdded([], [a]), null);
  assert.equal(keyframeAdded([a], [a]), null);
  const b = upsertKeyframe(a, 3, { x: 400, y: 0, width: 100, height: 100 });
  assert.deepEqual(keyframeAdded([a], [b]), { annId: a.id, count: 2 });
  // 同時間拖曳只更新既有幀，不算新增
  const c = upsertKeyframe(b, 3.01, { x: 420, y: 0, width: 100, height: 100 });
  assert.equal(keyframeAdded([b], [c]), null);
  // 兩幀之間插值滑動（Ken 流程：1s 起點、3s 新位置、2s 在中間）
  assert.equal(geometryAt(b, 2).x, 200);
});

test("clipAnnInterval：拖邊 clip 區間，邊界補插值幀、區間外幀移除、靜態不增幀", () => {
  let a = { ...makeVideoAnn("mosaic", 0, 20, { x: 0, y: 0, width: 100, height: 100 }), end: 10 };
  a = upsertKeyframe(a, 10, { x: 1000, y: 0, width: 100, height: 100 });
  const c = clipAnnInterval(a, 2, 6, 20);
  assert.equal(c.start, 2);
  assert.equal(c.end, 6);
  assert.equal(geometryAt(c, 2).x, 200);
  assert.equal(geometryAt(c, 6).x, 600);
  assert.ok(c.keyframes.every((k) => k.t >= 2 && k.t <= 6));
  // 連續 clip 不爆幀
  const c2 = clipAnnInterval(c, 3, 5, 20);
  assert.ok(c2.keyframes.length <= 4);
  assert.equal(geometryAt(c2, 4).x, 400);
  // 超出影片夾住、最小長度
  const c3 = clipAnnInterval(a, -5, 99, 20);
  assert.equal(c3.start, 0);
  assert.equal(c3.end, 20);
  const st = clipAnnInterval(makeVideoAnn("rect", 2, 20), 3, 4, 20);
  assert.equal(st.keyframes.length, 1);
  assert.equal(hasMotion(st), false);
});

test("subtractRanges：手動修正區間從跟丟紅段扣除", () => {
  assert.deepEqual(subtractRanges([{ start: 2, end: 8 }], 4, 6),
    [{ start: 2, end: 4 }, { start: 6, end: 8 }]);
  assert.deepEqual(subtractRanges([{ start: 2, end: 8 }], 1, 9), []);
  assert.deepEqual(subtractRanges([{ start: 2, end: 8 }], 9, 10), [{ start: 2, end: 8 }]);
});

test("duplicateVideoAnn：新 id、位置微偏移、區間與關鍵幀保留", () => {
  let a = { ...makeVideoAnn("mosaic", 1, 20, { x: 100, y: 50, width: 80, height: 80 }), end: 9 };
  a = upsertKeyframe(a, 5, { x: 300, y: 150, width: 80, height: 80 });
  const d = duplicateVideoAnn(a);
  assert.notEqual(d.id, a.id);
  assert.equal(d.start, 1);
  assert.equal(d.end, 9);
  assert.equal(d.x, 124);
  assert.equal(d.keyframes.length, 2);
  assert.equal(geometryAt(d, 5).x, 324);
  // 原標註不受影響
  assert.equal(a.x, 100);
  assert.equal(geometryAt(a, 5).x, 300);
});

test("跟丟 hide 模式：標註消失、匯出切段、fade 只在真端點", () => {
  const a = { ...makeVideoAnn("blur", 0, 20, { x: 0, y: 0, width: 50, height: 50 }), end: 10 };
  const lost = { [a.id]: [{ start: 3, end: 6 }] };
  assert.equal(annVisibleAt(a, 2, lost[a.id]), true);
  assert.equal(annVisibleAt(a, 4, lost[a.id], "hide"), false);
  assert.equal(annVisibleAt(a, 6, lost[a.id]), true);
  const r = remapAnnotations([a], [seg(0, 20)], lost, "hide");
  assert.equal(r.pieces.length, 2);
  assert.deepEqual([r.pieces[0].outStart, r.pieces[0].outEnd], [0, 3]);
  assert.deepEqual([r.pieces[1].outStart, r.pieces[1].outEnd], [6, 10]);
  // 跟丟切口不淡入淡出，只有標註真出現/消失端淡
  assert.deepEqual([r.pieces[0].fadeIn, r.pieces[0].fadeOut], [false, false]); // start=0 貼開頭不淡入
  assert.deepEqual([r.pieces[1].fadeIn, r.pieces[1].fadeOut], [false, true]);
  // 全段跟丟 = dropped
  const r2 = remapAnnotations([a], [seg(0, 20)], { [a.id]: [{ start: 0, end: 10 }] }, "hide");
  assert.equal(r2.pieces.length, 0);
  assert.deepEqual(r2.dropped.map((x) => x.id), [a.id]);
});

test("跟丟 stay 模式（預設）：停留最後位置、重新跟到跳正確位置、匯出整段", () => {
  let a = { ...makeVideoAnn("blur", 0, 20, { x: 0, y: 0, width: 50, height: 50 }), end: 10 };
  a = upsertKeyframe(a, 3, { x: 300, y: 0, width: 50, height: 50 });
  a = upsertKeyframe(a, 6, { x: 600, y: 0, width: 50, height: 50 });
  const lost = { [a.id]: [{ start: 3, end: 6 }] };
  assert.equal(annVisibleAt(a, 4.5, lost[a.id]), true);
  assert.equal(geometryAt(a, 4.5, lost[a.id]).x, 300);
  assert.equal(geometryAt(a, 6, lost[a.id]).x, 600);
  const r = remapAnnotations([a], [seg(0, 20)], lost);
  assert.equal(r.pieces.length, 1);
  const mid = r.pieces[0].points.filter((pt) => pt.t > 3 && pt.t < 6);
  assert.ok(mid.length > 0 && mid.every((pt) => pt.x === 300));
});

test("區間=全片長：首尾幀全效不淡、結尾幀可見、匯出不淡（v0.15.9）", () => {
  const a = { ...makeVideoAnn("mosaic", 0, 10, { x: 0, y: 0, width: 50, height: 50 }), end: 10 };
  assert.equal(annAlphaAt(a, 0, 10), 1);
  assert.equal(annAlphaAt(a, 9.99, 10), 1);
  assert.equal(annAlphaAt(a, 10, 10), 1);
  assert.equal(annVisibleAt(a, 0), true);
  assert.equal(annVisibleAt(a, 10), true);
  const r = remapAnnotations([a], [seg(0, 10)], undefined, "stay", 10);
  assert.deepEqual([r.pieces[0].fadeIn, r.pieces[0].fadeOut], [false, false]);
  // 不貼邊的端仍淡
  const b = { ...makeVideoAnn("mosaic", 2, 10, {}), end: 8 };
  const rb = remapAnnotations([b], [seg(0, 10)], undefined, "stay", 10);
  assert.deepEqual([rb.pieces[0].fadeIn, rb.pieces[0].fadeOut], [true, true]);
});

test("followKind 記在標註：applyTrack/複製不洗掉（v0.15.9）", () => {
  const a = { ...makeVideoAnn("blur", 0, 10, { x: 0, y: 0, width: 50, height: 50 }),
    end: 10, followKind: "text", followPattern: "目標*", followAll: true };
  const tracked = applyTrack(a, [
    { t: 0, x: 0, y: 0, width: 50, height: 50 },
    { t: 5, x: 100, y: 0, width: 50, height: 50 },
  ]);
  assert.equal(tracked.followKind, "text");
  assert.equal(tracked.followPattern, "目標*");
  const clone = duplicateVideoAnn(a, 0);
  assert.equal(clone.followKind, "text");
  assert.equal(clone.followAll, true);
});
