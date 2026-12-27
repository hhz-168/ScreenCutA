import { test } from "node:test";
import assert from "node:assert/strict";
import {
  boundsOf, translateAnnotation, resizeAnnotation, resizeBounds, simplifyPoints,
  nextStepValue, mosaicGrid, History, serializeProject, parseProject, buildExportSvg,
  moveLayerOrder, reorderAnnotations, visibleAnnotations, annotationSummary,
  tornPaperPath, wrapTextLines, serializeSidecar, parseSidecar,
  curvePath, elbowPoints, elbowPath, elbowAxisForOffset, nearAnnotationPath, lineArrowHead, arrowHeadPoints,
  DEFAULT_TOOL_DEFAULTS, sanitizeToolDefaults,
  visualBoundsOf, unionBounds, contentBounds, exportBounds, exportSizeOk,
  fitCamera, zoomCameraAt, buildCompositeSvg,
  scrollAxisGeometry, clampScrollPos, wheelDeltaPx,
  createGroup, ungroup, leaveGroup, normalizeGroups, expandSelectionToGroups, groupMembers,
  scaleAnnotations, moveSelectionLayer, cloneForPaste, isLocked, isVisible,
  selectedGroupIds, sanitizeStepValue, preparePastePackage, sanitizePastePackage,
} from "../src/lib/editor-model.ts";

const base = { id: "a", color: "#e11d48", strokeWidth: 4, opacity: 1 };
const png = "data:image/png;base64,iVBORw0KGgo=";

test("bounds/translate/resize: 矩形與箭頭", () => {
  const rect = { ...base, kind: "rect", x: 10, y: 20, width: 100, height: 50, filled: false };
  assert.deepEqual(boundsOf(rect), { x: 10, y: 20, width: 100, height: 50 });
  assert.equal(translateAnnotation(rect, 5, -5).x, 15);
  const resized = resizeAnnotation(rect, boundsOf(rect), { x: 10, y: 20, width: 200, height: 25 });
  assert.equal(resized.width, 200);
  assert.equal(resized.height, 25);
  const arrow = { ...base, kind: "arrow", x1: 0, y1: 0, x2: 100, y2: 50 };
  const moved = resizeAnnotation(arrow, boundsOf(arrow), { x: -8, y: -8, width: 232, height: 132 });
  assert.ok(Math.abs(moved.x2 - 208) < 0.001);
  assert.ok(Math.abs(moved.y2 - 108) < 0.001);
});

test("resizeBounds: 八向與最小尺寸", () => {
  const start = { x: 10, y: 10, width: 100, height: 80 };
  assert.deepEqual(resizeBounds(start, "se", 20, 10), { x: 10, y: 10, width: 120, height: 90 });
  assert.deepEqual(resizeBounds(start, "nw", 20, 10), { x: 30, y: 20, width: 80, height: 70 });
  assert.equal(resizeBounds(start, "w", 999, 0).width, 4);
  assert.equal(resizeBounds(start, "n", 0, 999).height, 4);
});

test("simplifyPoints/nextStepValue/mosaicGrid", () => {
  const pts = Array.from({ length: 101 }, (_, i) => ({ x: i, y: i % 2 ? 0.2 : 0 }));
  assert.ok(simplifyPoints(pts, 1.5).length <= 3);
  assert.equal(nextStepValue([{ ...base, kind: "step", x: 0, y: 0, radius: 18, value: 3, fontSize: 19 }]), 4);
  assert.deepEqual(mosaicGrid(120, 55, 12), { cols: 10, rows: 5 });
  assert.deepEqual(mosaicGrid(3, 3, 12), { cols: 1, rows: 1 });
});

test("History undo/redo", () => {
  const h = new History();
  const one = [{ ...base, kind: "rect", x: 0, y: 0, width: 10, height: 10, filled: true }];
  h.push([]);
  assert.equal(h.canUndo, true);
  assert.deepEqual(h.undo(one), []);
  assert.equal(h.canRedo, true);
  assert.deepEqual(h.redo([]), one);
});

test("專案檔 v3 往返（v2 相容）、v1 遷移與惡意輸入驗證", () => {
  const annotations = [
    { ...base, id: "img1", kind: "image", x: 0, y: 0, width: 800, height: 450, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    { ...base, id: "t1", kind: "text", x: 10, y: 10, width: 120, height: 40, text: "<script>標註</script>", fontSize: 28, style: "outline", paperColor: "#fef3c7", seed: 0, visible: true, locked: false },
    { ...base, id: "m1", kind: "mosaic", x: 50, y: 60, width: 100, height: 40, blockSize: 12, dataUrl: "https://evil.example/x.png", visible: true, locked: false },
    { kind: "embeddable", link: "https://evil.example" },
  ];
  const parsed = parseProject(serializeProject({ annotations }));
  assert.equal(parsed.version, 3);
  assert.equal(parsed.annotations.length, 3);
  assert.equal(parsed.annotations[2].dataUrl, ""); // mosaic 衍生快取不入檔
  assert.throws(() => parseProject("{}"), /不是 ScreenCutA/);
  assert.throws(() => parseProject(JSON.stringify({
    format: "screencuta-project", version: 4, annotations: [],
  })), /不是 ScreenCutA/);

  // v1 遷移：baseImage → (0,0) 圖片物件插最底層，baseTorn/baseSeed 轉移，標註座標不變
  const migrated = parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    baseTorn: true, baseSeed: 123,
    annotations: [{ ...base, id: "r1", kind: "rect", x: -30, y: 500, width: 10, height: 10, filled: true }],
  }));
  assert.equal(migrated.version, 3);
  assert.equal(migrated.annotations.length, 2);
  const first = migrated.annotations[0];
  assert.equal(first.kind, "image");
  assert.deepEqual([first.x, first.y, first.width, first.height], [0, 0, 800, 450]);
  assert.equal(first.dataUrl, png);
  assert.equal(first.torn, true);
  assert.equal(first.seed, 123);
  assert.deepEqual([migrated.annotations[1].x, migrated.annotations[1].y], [-30, 500]);
  assert.throws(() => parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 800, height: 450,
    baseImage: "https://evil.example/x.png", annotations: [],
  })), /底圖/);
  assert.throws(() => parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 99999, height: 10, baseImage: png, annotations: [],
  })), /尺寸/);
});

test("buildExportSvg: 聯集邊界、文字跳脫、馬賽克 image、透明底", () => {
  const items = [
    { ...base, id: "img1", kind: "image", x: 0, y: 0, width: 800, height: 450, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    { ...base, id: "r1", kind: "rect", x: 10, y: 10, width: 100, height: 50, filled: true, visible: true, locked: false },
    { ...base, id: "t1", kind: "text", x: 20, y: 80, width: 200, height: 40, text: "<b>&", fontSize: 28, style: "outline", paperColor: "#fef3c7", seed: 0, visible: true, locked: false },
    { ...base, id: "m1", kind: "mosaic", x: 200, y: 100, width: 120, height: 60, blockSize: 12, dataUrl: png, visible: true, locked: false },
    { ...base, id: "s1", kind: "step", x: 300, y: 120, radius: 18, value: 2, fontSize: 19, visible: true, locked: false },
  ];
  const result = buildExportSvg(items);
  assert.deepEqual(result.bounds, { x: 0, y: 0, width: 800, height: 450 });
  assert.match(result.svg, /width="800" height="450" viewBox="0 0 800 450"/);
  assert.match(result.svg, /<text x="24" y="80"/);
  assert.match(result.svg, /&lt;b&gt;&amp;/);
  assert.doesNotMatch(result.svg, /<b>/);
  assert.equal((result.svg.match(/<image /g) || []).length, 2);
  assert.doesNotMatch(result.svg, /fill="#ffffff"\/>/); // 預設透明底
  const white = buildExportSvg(items, { background: "white" });
  assert.match(white.svg, /<rect x="0" y="0" width="800" height="450" fill="#ffffff"\/>/);
});

test("無界匯出: 超出第一張圖與負座標不裁切、padding/scope/空內容", () => {
  const items = [
    { ...base, id: "img1", kind: "image", x: 0, y: 0, width: 400, height: 300, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    { ...base, id: "img2", kind: "image", x: 350, y: 250, width: 400, height: 300, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    { ...base, id: "neg", kind: "rect", x: -120, y: -80, width: 50, height: 40, filled: true, visible: true, locked: false },
  ];
  // rect 描邊溢出 strokeWidth/2=2：聯集 x=-122..750, y=-82..550
  assert.deepEqual(exportBounds(items), { x: -122, y: -82, width: 872, height: 632 });
  assert.deepEqual(exportBounds(items, { padding: 8 }), { x: -130, y: -90, width: 888, height: 648 });
  assert.deepEqual(exportBounds(items, { scope: "firstImage" }), { x: 0, y: 0, width: 400, height: 300 });
  const result = buildExportSvg(items);
  assert.match(result.svg, /viewBox="-122 -82 872 632"/);
  assert.equal(buildExportSvg([]), null);
  assert.equal(buildExportSvg([{ ...items[0], visible: false }]), null);
  assert.equal(exportSizeOk({ x: 0, y: 0, width: 20001, height: 10 }), false);
  assert.equal(exportSizeOk({ x: -5, y: -5, width: 100, height: 100 }), true);
});

test("visualBoundsOf/unionBounds/contentBounds: 陰影與描邊溢出", () => {
  const tornImg = { ...base, kind: "image", x: 10, y: 10, width: 100, height: 50, dataUrl: png, torn: true, seed: 1, visible: true, locked: false };
  assert.deepEqual(visualBoundsOf(tornImg), { x: 10, y: 10, width: 103, height: 54 });
  const rect = { ...base, kind: "rect", x: 0, y: 0, width: 100, height: 50, filled: false, visible: true, locked: false };
  assert.deepEqual(visualBoundsOf(rect), { x: -2, y: -2, width: 104, height: 54 });
  assert.deepEqual(unionBounds([{ x: -10, y: 5, width: 20, height: 20 }, { x: 30, y: -5, width: 10, height: 10 }]),
    { x: -10, y: -5, width: 50, height: 30 });
  assert.equal(unionBounds([]), null);
  assert.equal(contentBounds([{ ...rect, visible: false }]), null);
});

test("相機 fit/zoom 數學", () => {
  const cam = fitCamera({ x: -100, y: -50, width: 400, height: 300 }, 832, 632);
  assert.equal(cam.scale, 2); // (832-32)/400=2, (632-32)/300=2
  assert.deepEqual(cam.pan, { x: 216, y: 116 }); // 置中：(832-800)/2+100*2, (632-600)/2+50*2
  assert.deepEqual(fitCamera(null, 800, 600), { scale: 1, pan: { x: 400, y: 300 } });
  const zoomed = zoomCameraAt({ scale: 1, pan: { x: 0, y: 0 } }, 100, 50, 2);
  assert.equal(zoomed.scale, 2);
  assert.deepEqual(zoomed.pan, { x: -100, y: -50 }); // 游標下文件點 (100,50) 不動
});

test("捲軸幾何：fit 隱藏、thumb 位置/大小、平移超出延伸", () => {
  // 內容 400 高、視野 600、margin 16：全部可見置中 → 隱藏（fit 後狀態）
  assert.equal(scrollAxisGeometry(0, 400, 600, -100, 16).visible, false);
  // 內容恰等於視野扣 margin（fit 邊界）：隱藏
  assert.equal(scrollAxisGeometry(0, 568, 600, -16, 16).visible, false);
  // 長內容 2000、視野 600、margin 16：在頂端 thumb 貼上、大小=600/(1432+600)
  const top = scrollAxisGeometry(0, 2000, 600, -16, 16);
  assert.equal(top.visible, true);
  assert.equal(top.thumbStart, 0);
  assert.ok(Math.abs(top.thumbSize - 600 / 2032) < 1e-9);
  assert.equal(top.min, -16);
  assert.equal(top.max, 1416);
  // 捲到底 thumb 貼下緣
  const bottom = scrollAxisGeometry(0, 2000, 600, 1416, 16);
  assert.ok(Math.abs(bottom.thumbStart + bottom.thumbSize - 1) < 1e-9);
  // 中間位置 thumb 比例正確
  const mid = scrollAxisGeometry(0, 2000, 600, 700, 16);
  assert.ok(Math.abs(mid.thumbStart - 716 / 2032) < 1e-9);
  // 負座標內容
  const neg = scrollAxisGeometry(-500, 2000, 600, -516, 16);
  assert.equal(neg.thumbStart, 0);
  assert.equal(neg.max, 916);
  // 內容可見但平移超出置中區間：捲軸出現、thumb 貼邊、範圍延伸含目前位置
  const panned = scrollAxisGeometry(0, 400, 600, 300, 16);
  assert.equal(panned.visible, true);
  assert.equal(panned.max, 300);
  assert.ok(Math.abs(panned.thumbStart + panned.thumbSize - 1) < 1e-9);
  // 空內容/零視野不顯示
  assert.equal(scrollAxisGeometry(0, 0, 600, 0, 16).visible, false);
  assert.equal(scrollAxisGeometry(0, 400, 0, 0, 16).visible, false);
});

test("捲動 clamp：邊界停、範圍外不跳回、全部可見不動", () => {
  // 長內容：捲出上下界 clamp 在 margin 邊界
  assert.equal(clampScrollPos(99999, 0, 0, 2000, 600, 16), 1416);
  assert.equal(clampScrollPos(-99999, 0, 0, 2000, 600, 16), -16);
  assert.equal(clampScrollPos(700, 0, 0, 2000, 600, 16), 700);
  // 已平移超出下界（3000）：往回捲逐步、不瞬間跳到 1416；再往外不動
  assert.equal(clampScrollPos(2900, 3000, 0, 2000, 600, 16), 2900);
  assert.equal(clampScrollPos(3100, 3000, 0, 2000, 600, 16), 3000);
  // 全部可見置中：不動
  assert.equal(clampScrollPos(500, -100, 0, 400, 600, 16), -100);
  // 全部可見但平移在外：可捲回置中區間邊界
  assert.equal(clampScrollPos(-500, 300, 0, 400, 600, 16), -184);
});

test("wheelDeltaPx：像素/行/頁", () => {
  assert.equal(wheelDeltaPx(120, 0, 600), 120);
  assert.equal(wheelDeltaPx(3, 1, 600), 99);
  assert.equal(wheelDeltaPx(-1, 2, 600), -540);
});

test("buildCompositeSvg: 馬賽克取樣邊界（跨圖）", () => {
  const items = [
    { ...base, id: "a", kind: "image", x: 0, y: 0, width: 100, height: 100, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    { ...base, id: "b", kind: "image", x: 80, y: 0, width: 100, height: 100, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
  ];
  const svg = buildCompositeSvg(items, { x: 60, y: 20, width: 60, height: 40 });
  assert.match(svg, /viewBox="60 20 60 40"/);
  assert.equal((svg.match(/<image /g) || []).length, 2);
});

const layer = (id) => ({ ...base, id, kind: "rect", x: 0, y: 0, width: 10, height: 10, filled: true });
const ids = (items) => items.map((a) => a.id);

test("moveLayerOrder: 四方向與找不到 id", () => {
  const items = [layer("a"), layer("b"), layer("c"), layer("d")];
  assert.deepEqual(ids(moveLayerOrder(items, "b", "up")), ["a", "c", "b", "d"]);
  assert.deepEqual(ids(moveLayerOrder(items, "c", "down")), ["a", "c", "b", "d"]);
  assert.deepEqual(ids(moveLayerOrder(items, "a", "front")), ["b", "c", "d", "a"]);
  assert.deepEqual(ids(moveLayerOrder(items, "d", "back")), ["d", "a", "b", "c"]);
  // 已在最上/最下層時不動
  assert.deepEqual(ids(moveLayerOrder(items, "d", "up")), ["a", "b", "c", "d"]);
  assert.deepEqual(ids(moveLayerOrder(items, "a", "down")), ["a", "b", "c", "d"]);
  const missing = moveLayerOrder(items, "zzz", "front");
  assert.deepEqual(ids(missing), ["a", "b", "c", "d"]);
  assert.notEqual(missing, items);
  assert.deepEqual(ids(items), ["a", "b", "c", "d"]); // 不 mutate 輸入
});

test("reorderAnnotations: 拖曳到目標之前/之後", () => {
  const items = [layer("a"), layer("b"), layer("c"), layer("d")];
  assert.deepEqual(ids(reorderAnnotations(items, "a", "c", false)), ["b", "a", "c", "d"]);
  assert.deepEqual(ids(reorderAnnotations(items, "a", "c", true)), ["b", "c", "a", "d"]);
  assert.deepEqual(ids(reorderAnnotations(items, "d", "a", false)), ["d", "a", "b", "c"]);
  assert.deepEqual(ids(reorderAnnotations(items, "d", "b", true)), ["a", "b", "d", "c"]);
  assert.deepEqual(ids(reorderAnnotations(items, "b", "b", true)), ["a", "b", "c", "d"]);
  assert.deepEqual(ids(reorderAnnotations(items, "zzz", "b", true)), ["a", "b", "c", "d"]);
  assert.deepEqual(ids(reorderAnnotations(items, "b", "zzz", false)), ["a", "b", "c", "d"]);
  assert.deepEqual(ids(items), ["a", "b", "c", "d"]);
});

test("visibleAnnotations/annotationSummary", () => {
  const items = [
    { ...layer("a") },
    { ...layer("b"), visible: false },
    { ...layer("c"), visible: true },
  ];
  assert.deepEqual(ids(visibleAnnotations(items)), ["a", "c"]);
  assert.equal(annotationSummary({ ...base, kind: "text", x: 0, y: 0, width: 10, height: 10, text: "第一行文字\n第二行", fontSize: 20 }), "第一行文字");
  assert.equal(annotationSummary({ ...base, kind: "text", x: 0, y: 0, width: 10, height: 10, text: "字".repeat(30), fontSize: 20 }).length, 24);
  assert.equal(annotationSummary({ ...base, kind: "step", x: 0, y: 0, radius: 18, value: 7, fontSize: 19 }), "#7");
  assert.equal(annotationSummary(layer("a")), "rect");
});

test("buildExportSvg: 隱藏標註不匯出也不計邊界、手撕紙渲染", () => {
  const result = buildExportSvg([
    { ...base, id: "shown", color: "#112233", kind: "rect", x: 10, y: 10, width: 50, height: 50, filled: true, visible: true, locked: false },
    { ...base, id: "hidden", color: "#aabbcc", kind: "rect", x: 5000, y: 5000, width: 50, height: 50, filled: true, visible: false, locked: false },
    { ...base, id: "torn", color: "#334155", kind: "text", x: 20, y: 100, width: 200, height: 90, text: "手撕紙文字測試換行內容", fontSize: 24, style: "torn", paperColor: "#fef3c7", seed: 42, visible: true, locked: false },
  ]);
  assert.match(result.svg, /#112233/);
  assert.doesNotMatch(result.svg, /#aabbcc/);
  assert.match(result.svg, /fill="rgba\(0,0,0,0\.25\)"/);
  assert.match(result.svg, /fill="#fef3c7"/);
  assert.match(result.svg, /<text x="34" y="100"/);
  assert.doesNotMatch(result.svg, /paint-order/);
  assert.ok(result.bounds.width < 300, "隱藏物件不撐大匯出邊界");
});

test("tornPaperPath: deterministic、不同 seed 不同、點在 bounds 內", () => {
  const d1 = tornPaperPath(10, 20, 200, 100, 42);
  assert.equal(d1, tornPaperPath(10, 20, 200, 100, 42));
  assert.notEqual(d1, tornPaperPath(10, 20, 200, 100, 43));
  assert.match(d1, /^M/);
  assert.match(d1, / Z$/);
  const coords = [...d1.matchAll(/[ML](-?[\d.]+) (-?[\d.]+)/g)]
    .map((m) => [Number(m[1]), Number(m[2])]);
  assert.ok(coords.length >= 8);
  for (const [px, py] of coords) {
    assert.ok(px >= 10 && px <= 210, `x=${px} 超出 bounds`);
    assert.ok(py >= 20 && py <= 120, `y=${py} 超出 bounds`);
  }
  // 小尺寸也不超出 bounds
  const small = tornPaperPath(0, 0, 30, 20, 7);
  for (const m of small.matchAll(/[ML](-?[\d.]+) (-?[\d.]+)/g)) {
    assert.ok(Number(m[1]) >= 0 && Number(m[1]) <= 30);
    assert.ok(Number(m[2]) >= 0 && Number(m[2]) <= 20);
  }
});

test("wrapTextLines: CJK 換行、顯式換行、超長單字硬切、空字串", () => {
  // fontSize 20、CJK 每字 20px、maxWidth 100 → 每行 5 字
  assert.deepEqual(wrapTextLines("一二三四五六七", 20, 100), ["一二三四五", "六七"]);
  assert.deepEqual(wrapTextLines("第一行\n第二行比較長一點", 20, 100), ["第一行", "第二行比較", "長一點"]);
  assert.deepEqual(wrapTextLines("", 20, 100), [""]);
  assert.deepEqual(wrapTextLines("a\n\nb", 20, 100), ["a", "", "b"]);
  // 英文優先在空白斷行；超長單字硬切（每字 11.6px、maxWidth 60 → 5 字）
  assert.deepEqual(wrapTextLines("hello world", 20, 80), ["hello", "world"]);
  assert.deepEqual(wrapTextLines("abcdefghijklm", 20, 60), ["abcde", "fghij", "klm"]);
});

test("sidecar v3 往返（v2 相容）、v1 遷移與惡意輸入", () => {
  const text = serializeSidecar({
    annotations: [
      { ...base, id: "img1", kind: "image", x: -20, y: 30, width: 800, height: 450, dataUrl: png, torn: true, seed: 7, fileRef: true, visible: true, locked: false },
      { ...base, id: "r1", kind: "rect", x: 1, y: 2, width: 30, height: 40, filled: false, name: "重點框", visible: false, locked: true },
      { ...base, id: "t1", kind: "text", x: 5, y: 6, width: 200, height: 80, text: "紙片", fontSize: 24, style: "torn", paperColor: "#fde68a", seed: 99, visible: true, locked: false },
    ],
  });
  assert.doesNotMatch(text, /iVBORw0KGgo/); // fileRef 不內嵌截圖
  const parsed = parseSidecar(text);
  assert.equal(parsed.format, "screencuta-sidecar");
  assert.equal(parsed.version, 3);
  assert.equal(parsed.annotations[0].fileRef, true);
  assert.equal(parsed.annotations[0].dataUrl, "");
  assert.deepEqual([parsed.annotations[0].x, parsed.annotations[0].y], [-20, 30]);
  assert.equal(parsed.annotations[0].torn, true);
  assert.equal(parsed.annotations[1].name, "重點框");
  assert.equal(parsed.annotations[1].visible, false);
  assert.equal(parsed.annotations[2].style, "torn");
  assert.equal(parsed.annotations[2].seed, 99);

  // v1 遷移：底圖 → fileRef 圖片物件 (0,0)，baseTorn/baseSeed 轉移，舊欄位給預設
  const legacy = parseSidecar(JSON.stringify({
    format: "screencuta-sidecar", version: 1, width: 640, height: 480,
    baseTorn: true, baseSeed: 77,
    annotations: [
      { id: "old-r", color: "#e11d48", strokeWidth: 4, opacity: 1, kind: "rect", x: -5, y: 0, width: 10, height: 10, filled: true },
      { id: "old-t", color: "#e11d48", strokeWidth: 4, opacity: 1, kind: "text", x: 0, y: 0, width: 100, height: 40, text: "舊文字", fontSize: 28 },
    ],
  }));
  assert.equal(legacy.version, 3);
  assert.equal(legacy.annotations.length, 3);
  assert.equal(legacy.annotations[0].kind, "image");
  assert.equal(legacy.annotations[0].fileRef, true);
  assert.deepEqual([legacy.annotations[0].width, legacy.annotations[0].height], [640, 480]);
  assert.equal(legacy.annotations[0].torn, true);
  assert.equal(legacy.annotations[0].seed, 77);
  assert.equal(legacy.annotations[1].visible, true);
  assert.equal(legacy.annotations[1].x, -5);
  assert.equal(legacy.annotations[2].style, "outline");
  assert.equal(legacy.annotations[2].paperColor, "#fef3c7");

  // 惡意/不合法輸入
  assert.throws(() => parseSidecar("{}"), /不是 ScreenCutA 標註檔/);
  assert.throws(() => parseSidecar("not json"), /JSON/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 4, annotations: [] })), /不是 ScreenCutA 標註檔/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 1, width: 99999, height: 10, annotations: [] })), /尺寸/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 2, annotations: "x" })), /數量/);
  const sanitized = parseSidecar(JSON.stringify({
    format: "screencuta-sidecar", version: 2,
    annotations: [{
      id: "x", color: "#e11d48", strokeWidth: 4, opacity: 1, kind: "text",
      x: 0, y: 0, width: 100, height: 40, text: "hi", fontSize: 20,
      style: "evil", paperColor: "red", seed: -5, name: "n".repeat(200),
    }],
  }));
  assert.equal(sanitized.annotations[0].style, "outline");
  assert.equal(sanitized.annotations[0].paperColor, "#fef3c7");
  assert.equal(sanitized.annotations[0].seed, 0);
  assert.equal(sanitized.annotations[0].name.length, 80);
});

test("parseProject 舊檔相容：缺 visible/locked/style 給預設", () => {
  const parsed = parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    annotations: [
      { ...base, kind: "rect", x: 0, y: 0, width: 10, height: 10, filled: true },
      { ...base, kind: "text", x: 0, y: 20, width: 120, height: 40, text: "舊專案文字", fontSize: 28 },
    ],
  }));
  assert.equal(parsed.annotations[0].kind, "image"); // v1 底圖遷移成圖片物件
  assert.equal(parsed.annotations[1].visible, true);
  assert.equal(parsed.annotations[1].locked, false);
  assert.equal(parsed.annotations[2].style, "outline");
  assert.equal(parsed.annotations[2].paperColor, "#fef3c7");
  assert.equal(parsed.annotations[2].seed, 0);
});

test("curvePath: 平滑曲線與退化處理", () => {
  assert.equal(curvePath([]), "");
  assert.equal(curvePath([{ x: 10, y: 20 }]), "M10 20");
  assert.equal(curvePath([{ x: 0, y: 0 }, { x: 100, y: 50 }]), "M0 0 L100 50");
  const d = curvePath([
    { x: 0, y: 0 }, { x: 50, y: 80 }, { x: 100, y: 0 }, { x: 150, y: 80 },
  ]);
  assert.match(d, /^M0 0 C/);
  assert.equal((d.match(/ C/g) || []).length, 3); // 4 點 → 3 段 cubic
  assert.match(d, /150 80$/); // 結尾恰為最後一點
  assert.doesNotMatch(d, / L/);
  // 控制點由鄰點推算（非折線）：第一段 c1 = (0,0) + ((50,80)-(0,0))/6
  assert.match(d, /^M0 0 C8\.33 13\.33 /);
});

test("elbowPoints/elbowPath: 直角轉折與 midRatio clamp", () => {
  const pts = elbowPoints({ x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0.25 });
  assert.deepEqual(pts, [
    { x: 0, y: 0 }, { x: 50, y: 0 }, { x: 50, y: 100 }, { x: 200, y: 100 },
  ]);
  for (let i = 1; i < pts.length; i++) {
    const horizontal = pts[i].y === pts[i - 1].y;
    const vertical = pts[i].x === pts[i - 1].x;
    assert.ok(horizontal !== vertical, `第 ${i} 段應為水平或垂直`);
  }
  assert.equal(
    elbowPath({ x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0.25 }),
    "M0 0 L50 0 L50 100 L200 100",
  );
  // midRatio 超出 0.05..0.95 時 clamp
  assert.equal(elbowPoints({ x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 2 })[1].x, 190);
  assert.equal(elbowPoints({ x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0 })[1].x, 10);
  assert.equal(elbowPoints({ x1: 0, y1: 0, x2: 200, y2: 100, midRatio: NaN })[1].x, 100);
});

test("lineArrowHead/arrowHeadPoints: 方向與相容", () => {
  const head = lineArrowHead({ x: 100, y: 0 }, { x: 0, y: 0 }, 4);
  assert.deepEqual(head[0], { x: 100, y: 0 });
  assert.ok(head[1].x < 100 && head[2].x < 100); // 往回張開
  assert.ok(Math.abs(head[1].y + head[2].y) < 1e-9); // 對稱於方向軸
  assert.ok(Math.abs(Math.hypot(head[1].x - 100, head[1].y) - 18) < 1e-9); // max(14, 4*4.5)
  const down = lineArrowHead({ x: 0, y: 100 }, { x: 0, y: 0 }, 2);
  assert.ok(down[1].y < 100 && down[2].y < 100);
  assert.ok(Math.abs(Math.hypot(down[1].x, down[1].y - 100) - 14) < 1e-9); // 最短 14
  assert.deepEqual(
    arrowHeadPoints({ ...base, kind: "arrow", x1: 0, y1: 0, x2: 100, y2: 0 }),
    head,
  );
});

test("bounds/translate/resize/summary: curve、elbow、image", () => {
  const curve = { ...base, kind: "curve", points: [{ x: 10, y: 20 }, { x: 110, y: 70 }], arrowHead: true };
  assert.deepEqual(boundsOf(curve), { x: 6, y: 16, width: 108, height: 58 }); // pad max(4, stroke)
  assert.deepEqual(translateAnnotation(curve, 5, -5).points, [{ x: 15, y: 15 }, { x: 115, y: 65 }]);
  const curveResized = resizeAnnotation(curve, boundsOf(curve), { x: 6, y: 16, width: 216, height: 116 });
  assert.deepEqual(curveResized.points, [{ x: 14, y: 24 }, { x: 214, y: 124 }]);
  assert.equal(annotationSummary(curve), "curve");

  const elbow = { ...base, kind: "elbow", x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0.25, arrowHead: true };
  assert.deepEqual(boundsOf(elbow), { x: -8, y: -8, width: 216, height: 116 }); // pad max(8, stroke*2)
  const elbowMoved = translateAnnotation(elbow, 10, 20);
  assert.deepEqual([elbowMoved.x1, elbowMoved.y1, elbowMoved.x2, elbowMoved.y2], [10, 20, 210, 120]);
  const elbowResized = resizeAnnotation(elbow, boundsOf(elbow), { x: -8, y: -8, width: 432, height: 232 });
  assert.deepEqual([elbowResized.x1, elbowResized.y1, elbowResized.x2, elbowResized.y2], [8, 8, 408, 208]);
  assert.equal(elbowResized.midRatio, 0.25);
  assert.equal(annotationSummary(elbow), "elbow");

  const image = { ...base, kind: "image", x: 10, y: 20, width: 100, height: 50, dataUrl: png, torn: true, seed: 7 };
  assert.deepEqual(boundsOf(image), { x: 10, y: 20, width: 100, height: 50 });
  assert.equal(translateAnnotation(image, 5, 5).x, 15);
  const imageResized = resizeAnnotation(image, boundsOf(image), { x: 0, y: 0, width: 200, height: 25 });
  assert.deepEqual([imageResized.x, imageResized.y, imageResized.width, imageResized.height], [0, 0, 200, 25]);
  assert.equal(annotationSummary(image), "image");
});

test("專案 v2 往返: curve/elbow/image 與惡意 dataUrl 拒絕", () => {
  const annotations = [
    { ...base, id: "c1", kind: "curve", points: [{ x: 0, y: 0 }, { x: 50, y: 50 }, { x: 100, y: 0 }], arrowHead: true, visible: true, locked: false },
    { ...base, id: "e1", kind: "elbow", x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0.3, arrowHead: false, visible: true, locked: false },
    { ...base, id: "i1", kind: "image", x: 10, y: 20, width: 100, height: 50, dataUrl: png, torn: true, seed: 42, visible: true, locked: false },
    { ...base, id: "bad1", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "https://evil.example/x.png", torn: false, seed: 0 },
    { ...base, id: "bad2", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=", torn: false, seed: 0 },
    { ...base, id: "bad3", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "data:text/html;base64,PHNjcmlwdD4=", torn: false, seed: 0 },
  ];
  const parsed = parseProject(serializeProject({ annotations }));
  assert.deepEqual(parsed.annotations.map((a) => a.id), ["c1", "e1", "i1"]);
  assert.equal(parsed.annotations[0].arrowHead, true);
  assert.equal(parsed.annotations[1].midRatio, 0.3);
  assert.equal(parsed.annotations[2].torn, true);
  assert.equal(parsed.annotations[2].dataUrl, png);

  const clamped = parseProject(JSON.stringify({
    format: "screencuta-project", version: 2,
    annotations: [
      { ...base, id: "e", kind: "elbow", x1: 0, y1: 0, x2: 10, y2: 10, midRatio: 5, arrowHead: "yes" },
      { ...base, id: "e2", kind: "elbow", x1: 0, y1: 0, x2: 10, y2: 10 },
      { ...base, id: "i", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: png, torn: 1, seed: 2 ** 40 },
    ],
  }));
  assert.equal(clamped.annotations[0].midRatio, 0.95);
  assert.equal(clamped.annotations[0].arrowHead, false);
  assert.equal(clamped.annotations[1].midRatio, 0.5);
  assert.equal(clamped.annotations[2].torn, false);
  assert.equal(clamped.annotations[2].seed, 2 ** 31);

  const many = parseProject(JSON.stringify({
    format: "screencuta-project", version: 2,
    annotations: [{
      ...base, id: "big", kind: "curve", arrowHead: false,
      points: Array.from({ length: 20005 }, (_, i) => ({ x: i, y: 0 })),
    }],
  }));
  assert.equal(many.annotations[0].points.length, 20000);
});

test("buildExportSvg: curve/elbow 箭頭方向、image torn clip", () => {
  const result = buildExportSvg([
    { ...base, id: "c1", kind: "curve", points: [{ x: 0, y: 100 }, { x: 50, y: 150 }, { x: 100, y: 100 }], arrowHead: true, visible: true, locked: false },
    { ...base, id: "c2", color: "#112233", kind: "curve", points: [{ x: 0, y: 200 }, { x: 50, y: 250 }, { x: 100, y: 200 }], arrowHead: false, visible: true, locked: false },
    { ...base, id: "e1", kind: "elbow", x1: 200, y1: 0, x2: 400, y2: 100, midRatio: 0.5, arrowHead: true, visible: true, locked: false },
    { ...base, id: "img/a", kind: "image", x: 500, y: 10, width: 100, height: 80, dataUrl: png, torn: true, seed: 9, visible: true, locked: false },
    { ...base, id: "img-a", kind: "image", x: 500, y: 110, width: 100, height: 80, dataUrl: png, torn: true, seed: 9, visible: true, locked: false },
    { ...base, id: "plain", kind: "image", x: 500, y: 210, width: 100, height: 80, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
  ]);
  const svg = result.svg;
  assert.match(svg, /fill="rgba\(0,0,0,0\.25\)"/);
  assert.match(svg, /<path d="M0 100 C/);
  assert.match(svg, /<polygon points="100,100 /);
  assert.equal((svg.match(/<polygon /g) || []).length, 2);
  assert.match(svg, /<polyline points="200,0 300,0 300,100 400,100"/);
  const elbowHead = svg.match(/<polygon points="400,100 ([\d.]+),([\d.]+) ([\d.]+),([\d.]+)"/);
  assert.ok(elbowHead, "elbow 箭頭頭存在");
  assert.ok(Number(elbowHead[1]) < 400 && Number(elbowHead[3]) < 400);
  const clipIds = [...svg.matchAll(/<clipPath id="([^"]+)"/g)].map((m) => m[1]);
  assert.equal(clipIds.length, 2);
  assert.equal(new Set(clipIds).size, 2);
  assert.equal((svg.match(/<image /g) || []).length, 3);
  // torn 陰影溢出計入邊界：右界 500+100+3=603
  assert.equal(result.bounds.x + result.bounds.width, 603);
});

test("sanitizeToolDefaults: 合併、clamp、未知忽略、缺工具補預設", () => {
  const tools = ["rect", "rectFill", "ellipse", "ellipseFill", "text", "arrow",
    "step", "pen", "mosaic", "curve", "elbow", "image"];
  assert.deepEqual(Object.keys(DEFAULT_TOOL_DEFAULTS).sort(), [...tools].sort());
  assert.deepEqual(DEFAULT_TOOL_DEFAULTS.rect, {
    color: "#e11d48", strokeWidth: 4, fontSize: 28, opacity: 1,
    paperColor: "#fef3c7", textStyle: "outline", blockSize: 12, arrowHead: true,
    tornSides: { top: true, right: true, bottom: true, left: true },
  });
  // 各工具預設為獨立物件
  assert.notEqual(DEFAULT_TOOL_DEFAULTS.rect, DEFAULT_TOOL_DEFAULTS.pen);

  for (const raw of [undefined, null, "x", 42, []]) {
    assert.deepEqual(sanitizeToolDefaults(raw), DEFAULT_TOOL_DEFAULTS);
  }
  const merged = sanitizeToolDefaults({
    rect: { color: "#00ff00", strokeWidth: 999, opacity: 0, unknownField: 1 },
    text: { fontSize: 1, textStyle: "torn", paperColor: "red", arrowHead: false,
      tornSides: { top: false, right: true, bottom: true, left: false } },
    mosaic: { blockSize: 9999 },
    curve: { strokeWidth: "8", opacity: NaN },
    evilTool: { color: "#000000" },
  });
  assert.equal(merged.rect.color, "#00ff00");
  assert.equal(merged.rect.strokeWidth, 64);
  assert.equal(merged.rect.opacity, 0.05);
  assert.equal(merged.rect.fontSize, 28); // 未提供欄位保留預設
  assert.equal("unknownField" in merged.rect, false);
  assert.equal(merged.text.fontSize, 8);
  assert.equal(merged.text.textStyle, "torn");
  assert.equal(merged.text.paperColor, "#fef3c7"); // 不合法顏色退回預設
  assert.equal(merged.text.arrowHead, false);
  assert.deepEqual(merged.text.tornSides,
    { top: false, right: true, bottom: true, left: false });
  assert.equal(merged.mosaic.blockSize, 128);
  assert.equal(merged.curve.strokeWidth, 4); // 非數字退回預設
  assert.equal(merged.curve.opacity, 1);
  assert.equal("evilTool" in merged, false);
  assert.deepEqual(merged.elbow, DEFAULT_TOOL_DEFAULTS.elbow); // 缺工具補預設
  // 回傳值不與 DEFAULT 共用參照
  merged.rect.color = "#123456";
  assert.equal(DEFAULT_TOOL_DEFAULTS.rect.color, "#e11d48");
  assert.notEqual(sanitizeToolDefaults(null).rect, DEFAULT_TOOL_DEFAULTS.rect);
});

test("群組: 群組化連續化、展開選取、解散、併入既有群組", () => {
  const mk = (id, x) => ({ ...base, id, kind: "rect", x, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false });
  const items = [mk("a", 0), mk("b", 20), mk("c", 40), mk("d", 60)];
  const r = createGroup(items, [], ["a", "c"], "我的群組");
  assert.ok(r.groupId);
  assert.equal(r.groups.length, 1);
  assert.equal(r.groups[0].name, "我的群組");
  // 成員連續、區段在最上層成員（c）位置：b, a, c, d
  assert.deepEqual(r.annotations.map((a) => a.id), ["b", "a", "c", "d"]);
  assert.deepEqual(groupMembers(r.annotations, r.groupId).map((a) => a.id), ["a", "c"]);
  // 點任一成員展開整組；entered 模式不展開
  assert.deepEqual(expandSelectionToGroups(r.annotations, ["a"]), ["a", "c"]);
  assert.deepEqual(expandSelectionToGroups(r.annotations, ["a"], r.groupId), ["a"]);
  assert.deepEqual(selectedGroupIds(r.annotations, ["a", "b"]), [r.groupId]);
  // 選取含群組成員＋新物件 → 併成新群組，舊群組解散（單層）
  const r2 = createGroup(r.annotations, r.groups, ["a", "d"]);
  assert.equal(r2.groups.length, 1);
  assert.notEqual(r2.groupId, r.groupId);
  assert.deepEqual(groupMembers(r2.annotations, r2.groupId).map((a) => a.id), ["a", "c", "d"]);
  // 解散
  const u = ungroup(r2.annotations, r2.groups, [r2.groupId]);
  assert.equal(u.groups.length, 0);
  assert.ok(u.annotations.every((a) => !a.groupId));
  // 選取 <2 不群組化
  assert.equal(createGroup(items, [], ["a"]).groupId, null);
});

test("群組: 成員預設鎖定、解散解鎖、貼上成群組鎖定、整組位移含鎖定成員", async () => {
  const { preparePastePackage } = await import("../src/lib/editor-model.ts");
  const mk = (id, x) => ({ ...base, id, kind: "rect", x, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false });
  const items = [mk("a", 0), mk("b", 20), mk("c", 40)];
  // 群組化後成員預設鎖定，非成員不動；群組本身未鎖定
  const g = createGroup(items, [], ["a", "b"]);
  assert.ok(groupMembers(g.annotations, g.groupId).every((a) => a.locked === true));
  assert.equal(g.annotations.find((a) => a.id === "c").locked, false);
  assert.equal(g.groups[0].locked, false);
  // 鎖定成員整組位移/縮放照走（相對位置不變）
  const moved = g.annotations.map((a) =>
    a.groupId === g.groupId ? translateAnnotation(a, 30, 15) : a);
  assert.deepEqual(
    groupMembers(moved, g.groupId).map((a) => [a.x, a.y]), [[30, 15], [50, 15]]);
  const scaled = scaleAnnotations(g.annotations, ["a", "b"],
    { x: 0, y: 0, width: 30, height: 10 }, { x: 0, y: 0, width: 60, height: 20 });
  assert.equal(scaled.find((a) => a.id === "b").x, 40);
  // 解散恢復未鎖定
  const u = ungroup(g.annotations, g.groups, [g.groupId]);
  assert.ok(u.annotations.every((a) => !a.groupId && a.locked === false));
  // normalize 自動解散（單成員）也解鎖
  const lone = [{ ...mk("x", 0), groupId: "g1", locked: true }];
  const n = normalizeGroups(lone, [{ id: "g1", name: "G", visible: true, locked: false }]);
  assert.equal(n.groups.length, 0);
  assert.equal(n.annotations[0].locked, false);
  // 貼上多物件自動成群組 → 成員鎖定；複製整組 → 成員鎖定；單一貼上不鎖
  const pkg = preparePastePackage([mk("p", 0), mk("q", 20)], [], "貼上群組");
  assert.ok(pkg.annotations.every((a) => a.locked === true));
  const cloned = cloneForPaste(groupMembers(g.annotations, g.groupId), g.groups, g.annotations);
  assert.ok(cloned.annotations.every((a) => a.locked === true));
  const single = preparePastePackage([mk("s", 0)], [], "貼上群組");
  assert.equal(single.annotations[0].locked, false);
  // 既有已存群組載入不強制改鎖定（成員 locked:false 保持）
  const saved = parseProject(serializeProject({
    annotations: [{ ...mk("a", 0), groupId: "g1" }, { ...mk("b", 20), groupId: "g1" }],
    groups: [{ id: "g1", name: "舊群組", visible: true, locked: false }],
  }));
  assert.ok(saved.annotations.every((a) => a.locked === false));
});

test("群組: normalize 修壞引用/單成員/交錯連續化", () => {
  const mk = (id, groupId) => ({ ...base, id, kind: "rect", x: 0, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false, ...(groupId ? { groupId } : {}) });
  const items = [mk("a", "g1"), mk("b"), mk("c", "g1"), mk("d", "ghost"), mk("e", "g2")];
  const groups = [
    { id: "g1", name: "G1", visible: true, locked: false },
    { id: "g2", name: "單成員", visible: true, locked: false },
    { id: "g1", name: "重複", visible: false, locked: true },
  ];
  const n = normalizeGroups(items, groups);
  assert.deepEqual(n.groups.map((g) => g.id), ["g1"]);
  assert.deepEqual(n.annotations.map((a) => a.id), ["b", "a", "c", "d", "e"]);
  assert.ok(!n.annotations.find((a) => a.id === "d").groupId);
  assert.ok(!n.annotations.find((a) => a.id === "e").groupId);
});

test("群組: 整組縮放相對位置/線寬/字級、圖層單位移動、複製 remap", () => {
  const img = { ...base, id: "img", kind: "image", x: 0, y: 0, width: 200, height: 100, dataUrl: png, torn: false, seed: 0, visible: true, locked: false };
  const arrow = { ...base, id: "ar", kind: "arrow", x1: 10, y1: 10, x2: 110, y2: 60, visible: true, locked: false };
  const text = { ...base, id: "tx", kind: "text", x: 20, y: 70, width: 100, height: 30, text: "說明", fontSize: 28, style: "outline", paperColor: "#fef3c7", seed: 0, visible: true, locked: false };
  const other = { ...base, id: "o", kind: "rect", x: 300, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false };
  const g = createGroup([img, arrow, text, other], [], ["img", "ar", "tx"]);
  const ids = ["img", "ar", "tx"];
  const oldB = { x: 0, y: 0, width: 200, height: 100 };
  const scaled = scaleAnnotations(g.annotations, ids, oldB, { x: 100, y: 50, width: 400, height: 200 });
  const sImg = scaled.find((a) => a.id === "img");
  const sArrow = scaled.find((a) => a.id === "ar");
  const sText = scaled.find((a) => a.id === "tx");
  assert.deepEqual([sImg.x, sImg.y, sImg.width, sImg.height], [100, 50, 400, 200]);
  assert.ok(Math.abs(sArrow.x1 - 120) < 1 && Math.abs(sArrow.y2 - 170) < 2);
  assert.equal(sText.fontSize, 56);
  assert.ok(sArrow.strokeWidth > arrow.strokeWidth);
  assert.equal(scaled.find((a) => a.id === "o").x, 300);
  // 圖層單位：整組 up 與 other 交換、down 回來、front/back
  const up = moveSelectionLayer(g.annotations, ids, "up");
  assert.deepEqual(up.map((a) => a.id), ["o", "img", "ar", "tx"]);
  const down = moveSelectionLayer(up, ids, "down");
  assert.deepEqual(down.map((a) => a.id), ["img", "ar", "tx", "o"]);
  assert.deepEqual(moveSelectionLayer(g.annotations, ["o"], "down").map((a) => a.id), ["o", "img", "ar", "tx"]);
  // 複製整組 → 新 groupId；只複製部分成員 → 無群組
  const members = groupMembers(g.annotations, g.groupId);
  const pasted = cloneForPaste(members, g.groups, g.annotations);
  assert.equal(pasted.groups.length, 1);
  assert.notEqual(pasted.groups[0].id, g.groupId);
  assert.ok(pasted.annotations.every((a) => a.groupId === pasted.groups[0].id));
  assert.ok(pasted.annotations.every((a) => !ids.includes(a.id)));
  const partial = cloneForPaste([members[0]], g.groups, g.annotations);
  assert.equal(partial.groups.length, 0);
  assert.ok(!partial.annotations[0].groupId);
});

test("群組: 序列化往返/舊檔相容/群組隱藏鎖定匯出排除", () => {
  const mk = (id, x, groupId) => ({ ...base, id, kind: "rect", x, y: 0, width: 10, height: 10, filled: true, visible: true, locked: false, ...(groupId ? { groupId } : {}) });
  const items = [mk("a", 0, "g1"), mk("b", 20, "g1"), mk("c", 100)];
  const groups = [{ id: "g1", name: "群組一", visible: true, locked: false }];
  const parsed = parseProject(serializeProject({ annotations: items, groups }));
  assert.equal(parsed.version, 3);
  assert.deepEqual(parsed.groups, groups);
  assert.deepEqual(parsed.annotations.map((a) => a.groupId ?? null), ["g1", "g1", null]);
  const side = parseSidecar(serializeSidecar({ annotations: items, groups }));
  assert.deepEqual(side.groups, groups);
  // 舊 v2 檔（無 groups、物件無 groupId）相容
  const legacy = parseProject(JSON.stringify({
    format: "screencuta-project", version: 2, annotations: [mk("x", 0)],
  }));
  assert.deepEqual(legacy.groups, []);
  // 壞 groupId 引用在載入時清除
  const bad = parseProject(JSON.stringify({
    format: "screencuta-project", version: 3,
    annotations: [mk("a", 0, "nope"), mk("b", 20, "nope")], groups: [],
  }));
  assert.ok(bad.annotations.every((a) => !a.groupId));
  // 群組隱藏 → 成員不匯出；群組鎖定 → isLocked
  const hidden = [{ ...groups[0], visible: false, locked: true }];
  assert.deepEqual(visibleAnnotations(items, hidden).map((a) => a.id), ["c"]);
  assert.equal(isVisible(items[0], hidden), false);
  assert.equal(isLocked(items[0], hidden), true);
  assert.equal(isLocked(items[2], hidden), false);
  const exported = buildExportSvg(items, {}, hidden);
  assert.equal(exported.width, 14); // 只剩 c（10 + 描邊溢出 2*2）
});

test("貼上整包: 多物件自動群組/原群組保持/單一維持/fileRef 可攜", async () => {
  const { preparePastePackage, sanitizePastePackage } = await import("../src/lib/editor-model.ts");
  const mk = (id, x, groupId) => ({ ...base, id, kind: "rect", x, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false, ...(groupId ? { groupId } : {}) });
  const img = { ...base, id: "img", kind: "image", x: 0, y: 0, width: 100, height: 50, dataUrl: png, torn: true, seed: 7, fileRef: true, visible: true, locked: false };
  const arrow = { ...base, id: "ar", kind: "arrow", x1: 0, y1: 0, x2: 50, y2: 20, visible: true, locked: false };
  const text = { ...base, id: "tx", kind: "text", x: 10, y: 60, width: 80, height: 30, text: "說明", fontSize: 28, style: "outline", paperColor: "#fef3c7", seed: 0, visible: true, locked: false };
  // 未群組多物件 → 自動成一群組，fileRef 去掉、dataUrl 保留、相對位置不變
  const pkg = preparePastePackage([img, arrow, text], [], "貼上群組");
  assert.equal(pkg.groups.length, 1);
  assert.ok(pkg.annotations.every((a) => a.groupId === pkg.groups[0].id));
  const pImg = pkg.annotations.find((a) => a.kind === "image");
  assert.equal(pImg.fileRef, undefined);
  assert.equal(pImg.dataUrl, png);
  assert.equal(pImg.torn, true);
  assert.equal(pkg.annotations.find((a) => a.kind === "text").x, 10);
  // 原本就是單一完整群組 → 保持群組（新 id）
  const grouped = [mk("a", 0, "g1"), mk("b", 20, "g1")];
  const g1 = [{ id: "g1", name: "原群組", visible: true, locked: false }];
  const pkg2 = preparePastePackage(grouped, g1);
  assert.equal(pkg2.groups.length, 1);
  assert.equal(pkg2.groups[0].name, "原群組");
  assert.notEqual(pkg2.groups[0].id, "g1");
  // 單一物件維持單一
  const pkg3 = preparePastePackage([mk("a", 0)], []);
  assert.equal(pkg3.groups.length, 0);
  assert.ok(!pkg3.annotations[0].groupId);
  // payload 防護
  assert.equal(sanitizePastePackage("x", []), null);
  assert.equal(sanitizePastePackage([], []), null);
  assert.equal(sanitizePastePackage([{ ...mk("a", 0), dataUrl: "x".repeat(65_000_000) }], []), null);
  const ok = sanitizePastePackage(grouped, g1);
  assert.equal(ok.groups.length, 1);
});

test("tornPaperPath 四邊獨立: 只撕下邊時上/左/右為直線、下邊鋸齒", () => {
  const parse = (d) => [...d.matchAll(/[ML](-?[\d.]+) (-?[\d.]+)/g)]
    .map((m) => ({ x: Number(m[1]), y: Number(m[2]) }));
  const bottomOnly = { top: false, right: false, bottom: true, left: false };
  const pts = parse(tornPaperPath(0, 0, 200, 100, 42, bottomOnly));
  // 上邊直線：有 y=0 的點且上緣點全在 y=0
  assert.ok(pts.some((p) => p.y === 0));
  assert.ok(pts.filter((p) => p.y < 50).every((p) => p.y === 0 || p.x === 0 || p.x === 200));
  // 左/右直線：x=0 與 x=200 的點存在
  assert.ok(pts.some((p) => p.x === 0));
  assert.ok(pts.some((p) => p.x === 200));
  // 下邊鋸齒：底部多個不同 y（內縮），且不貼齊 y=100
  const bottomYs = new Set(pts.filter((p) => p.y > 50).map((p) => p.y));
  assert.ok(bottomYs.size > 2);
  assert.ok(pts.every((p) => p.y < 100));
  // 四邊全關 = 矩形四角
  const none = parse(tornPaperPath(10, 20, 200, 100, 42,
    { top: false, right: false, bottom: false, left: false }));
  assert.deepEqual(none, [
    { x: 10, y: 20 }, { x: 210, y: 20 }, { x: 210, y: 120 }, { x: 10, y: 120 },
  ]);
  // 只撕上邊：下邊貼齊 y=100
  const topPts = parse(tornPaperPath(0, 0, 200, 100, 42,
    { top: true, right: false, bottom: false, left: false }));
  assert.ok(topPts.some((p) => p.y === 100));
  assert.ok(topPts.filter((p) => p.y < 50).every((p) => p.y > 0 || p.x === 0 || p.x === 200));
});

test("tornSides 序列化往返與舊檔遷移（torn boolean → 四邊）", () => {
  const img = { ...base, id: "i", kind: "image", x: 0, y: 0, width: 100, height: 50,
    dataUrl: png, torn: true, seed: 7,
    tornSides: { top: false, right: true, bottom: true, left: false },
    visible: true, locked: false };
  const txt = { ...base, id: "t", kind: "text", x: 0, y: 60, width: 120, height: 40,
    text: "便條", fontSize: 28, style: "torn", paperColor: "#fef3c7", seed: 3,
    tornSides: { top: true, right: false, bottom: false, left: false },
    visible: true, locked: false };
  const parsed = parseProject(serializeProject({ annotations: [img, txt] }));
  assert.deepEqual(parsed.annotations[0].tornSides, img.tornSides);
  assert.equal(parsed.annotations[0].torn, true);
  assert.deepEqual(parsed.annotations[1].tornSides, txt.tornSides);
  // 舊檔：image 只有 torn=true → 四邊全開；torn=false → 全關；text 缺 tornSides → 全開
  const legacy = parseProject(JSON.stringify({
    format: "screencuta-project", version: 3, groups: [],
    annotations: [
      { ...img, tornSides: undefined },
      { ...img, id: "i2", torn: false, tornSides: undefined },
      { ...txt, tornSides: undefined },
    ],
  }));
  assert.deepEqual(legacy.annotations[0].tornSides,
    { top: true, right: true, bottom: true, left: true });
  assert.deepEqual(legacy.annotations[1].tornSides,
    { top: false, right: false, bottom: false, left: false });
  assert.equal(legacy.annotations[1].torn, false);
  assert.deepEqual(legacy.annotations[2].tornSides,
    { top: true, right: true, bottom: true, left: true });
  // 匯出 SVG 使用分邊路徑（只撕下邊的 clip 不含上緣鋸齒點 y>0 的上邊段）
  const svg = buildExportSvg([img], {}).svg;
  assert.ok(svg.includes("clipPath"));
});

test("文字物件建立/編輯模型: 序列化往返保留內容與樣式、空字拒絕", () => {
  const txt = { ...base, id: "t", kind: "text", x: 10, y: 10, width: 160, height: 40,
    text: "中文測試 ABC", fontSize: 32, style: "outline", paperColor: "#fef3c7",
    seed: 0, tornSides: { top: true, right: true, bottom: true, left: true },
    visible: true, locked: false };
  const parsed = parseProject(serializeProject({ annotations: [txt] }));
  assert.equal(parsed.annotations[0].text, "中文測試 ABC");
  assert.equal(parsed.annotations[0].fontSize, 32);
  const svg = buildExportSvg([txt], {}).svg;
  assert.ok(svg.includes("中文測試 ABC"));
  // 空字文字在載入時被拒（編輯 commit 空字刪除的模型依據）
  const empty = parseProject(JSON.stringify({
    format: "screencuta-project", version: 3, groups: [],
    annotations: [{ ...txt, text: "  " }],
  }));
  assert.equal(empty.annotations.length, 0);
});

test("群組圖層: 外框邊界、整組選取判定、成員圖層移動限區段內", async () => {
  const { groupBounds, isWholeGroupSelected } = await import("../src/lib/editor-model.ts");
  const mk = (id, x, y, groupId) => ({ ...base, id, kind: "rect", x, y,
    width: 100, height: 50, filled: true, visible: true, locked: false,
    ...(groupId ? { groupId } : {}) });
  const items = [mk("bg", 0, 0), mk("m1", 10, 10, "g1"), mk("m2", 200, 80, "g1"), mk("top", 0, 300)];
  // 外框 = 成員聯集 + padding（filled rect 描邊溢出 strokeWidth/2=2）
  const b = groupBounds(items, "g1", 8);
  assert.equal(b.x, 10 - 2 - 8);
  assert.equal(b.y, 10 - 2 - 8);
  assert.equal(b.width, 300 - 10 + 4 + 16);
  assert.equal(b.height, 130 - 10 + 4 + 16);
  assert.equal(groupBounds(items, "nope"), null);
  // 整組選取判定：全成員才算選群組圖層，單成員不算
  assert.equal(isWholeGroupSelected(items, ["m1", "m2"], "g1"), true);
  assert.equal(isWholeGroupSelected(items, ["m1"], "g1"), false);
  assert.equal(isWholeGroupSelected(items, ["m1", "m2", "top"], "g1"), false);
  // 成員單獨圖層移動只在群組區段內換位，不拉出群組、不跨 bg/top
  assert.deepEqual(moveSelectionLayer(items, ["m1"], "front").map((a) => a.id),
    ["bg", "m2", "m1", "top"]);
  assert.deepEqual(moveSelectionLayer(items, ["m2"], "back").map((a) => a.id),
    ["bg", "m2", "m1", "top"]);
  assert.deepEqual(moveSelectionLayer(items, ["m2"], "up").map((a) => a.id),
    ["bg", "m1", "m2", "top"]); // 已在區段頂，不動
  // 選群組圖層（全成員）整段移動跨過相鄰單位
  assert.deepEqual(moveSelectionLayer(items, ["m1", "m2"], "front").map((a) => a.id),
    ["bg", "top", "m1", "m2"]);
});

test("複製貼上準則統一: decidePaste 整包 vs 外部圖片", async () => {
  const { decidePaste } = await import("../src/lib/clipboard.ts");
  const internal = { annotations: [], groups: [], imageFingerprint: "fp1", copiedAt: 1 };
  assert.equal(decidePaste(null, "fp1"), "image"); // 沒複製過物件 → 外部圖
  assert.equal(decidePaste(null, null), "image");
  assert.equal(decidePaste(internal, "fp1"), "package"); // 指紋未變 → 整包
  assert.equal(decidePaste(internal, null), "package"); // 系統無圖 → 整包
  assert.equal(decidePaste(internal, "fp2"), "image"); // 外部新圖取代 → 外部圖
  // 複製指紋尚未記錄（快速 Ctrl+C→Ctrl+V）仍貼整包，不貼舊系統圖
  assert.equal(decidePaste({ ...internal, imageFingerprint: null }, "fp1"), "package");
});

test("離開群組: 單一成員退出解鎖移到區段外，剩一成員自動解除", () => {
  const mk = (id, x) => ({ ...base, id, kind: "rect", x, y: 0, width: 10, height: 10, filled: false, visible: true, locked: false });
  const items = [mk("bg", -50), mk("a", 0), mk("b", 20), mk("c", 40), mk("top", 90)];
  const g = createGroup(items, [], ["a", "b", "c"], "G");
  assert.deepEqual(g.annotations.map((a) => a.id), ["bg", "a", "b", "c", "top"]);
  // b 離開：獨立+解鎖，移到群組區段外相鄰處（c 之後、top 之前），群組還在
  const left = leaveGroup(g.annotations, g.groups, "b");
  assert.deepEqual(left.annotations.map((a) => a.id), ["bg", "a", "c", "b", "top"]);
  const b = left.annotations.find((a) => a.id === "b");
  assert.equal(b.groupId, undefined);
  assert.equal(b.locked, false);
  assert.equal(left.groups.length, 1);
  assert.deepEqual(groupMembers(left.annotations, g.groupId).map((a) => a.id), ["a", "c"]);
  assert.ok(groupMembers(left.annotations, g.groupId).every((a) => a.locked === true));
  // a 再離開：群組只剩 c → 自動解除，c 解鎖且無 groupId
  const left2 = leaveGroup(left.annotations, left.groups, "a");
  assert.equal(left2.groups.length, 0);
  assert.ok(left2.annotations.every((a) => !a.groupId && a.locked === false));
  assert.deepEqual(left2.annotations.map((a) => a.id), ["bg", "c", "a", "b", "top"]);
  // 非成員/不存在：原樣回傳
  const noop = leaveGroup(left2.annotations, left2.groups, "a");
  assert.deepEqual(noop.annotations.map((a) => a.id), left2.annotations.map((a) => a.id));
  assert.equal(leaveGroup(left2.annotations, left2.groups, "nope").groups.length, 0);
});

test("複製按鈕合一: decideCopy 有選取整包、沒選取整圖", async () => {
  const { decideCopy } = await import("../src/lib/clipboard.ts");
  assert.equal(decideCopy(1), "package");
  assert.equal(decideCopy(5), "package");
  assert.equal(decideCopy(0), "image");
});

import { groupContextActions, objectContextGroupAction } from "../src/lib/editor-model.ts";

test("右鍵選單組裝: 解除群組只有群組 tab 右鍵, 無複製一份", () => {
  // tab 右鍵: 解除群組/複製/刪除
  assert.deepEqual(groupContextActions(true), ["ungroup", "copy", "delete"]);
  // 外框/圖層面板群組列右鍵: 只有複製/刪除, 無解除群組
  assert.deepEqual(groupContextActions(false), ["copy", "delete"]);
  assert.ok(!groupContextActions(true).includes("duplicate"));
  assert.ok(!groupContextActions(false).includes("duplicate"));
  // 子元件右鍵是離開群組; 非群組成員無解除群組項目
  assert.equal(objectContextGroupAction(true), "leaveGroup");
  assert.equal(objectContextGroupAction(false), null);
});

import { documentPoint, cutSelectionBounds, isCutSelectionTooSmall, buildCutSvg } from "../src/lib/editor-model.ts";

test("cut 框選: 螢幕座標→文件座標含 pan/zoom, 任意方向拖曳 bounds 整數化", () => {
  // zoom 200%、pan (100,50): 螢幕 (300,250) → 文件 (100,100)
  assert.deepEqual(documentPoint({ scale: 2, pan: { x: 100, y: 50 } }, 300, 250), { x: 100, y: 100 });
  // zoom 50%、pan (-40,20): 螢幕 (60,70) → 文件 (200,100)
  assert.deepEqual(documentPoint({ scale: 0.5, pan: { x: -40, y: 20 } }, 60, 70), { x: 200, y: 100 });
  // 反向拖曳 (右下→左上) 正規化; 小數座標左上 floor、右下 ceil
  assert.deepEqual(
    cutSelectionBounds({ x: 150.2, y: 120.8 }, { x: 50.6, y: 20.1 }),
    { x: 50, y: 20, width: 101, height: 101 });
  // 負座標框選原樣保留
  assert.deepEqual(
    cutSelectionBounds({ x: -30, y: -10 }, { x: 70, y: 40 }),
    { x: -30, y: -10, width: 100, height: 50 });
});

test("cut 框選: 太小判定 (誤點取消)", () => {
  assert.equal(isCutSelectionTooSmall({ x: 0, y: 0, width: 4, height: 100 }), true);
  assert.equal(isCutSelectionTooSmall({ x: 0, y: 0, width: 100, height: 4 }), true);
  assert.equal(isCutSelectionTooSmall({ x: 0, y: 0, width: 0, height: 0 }), true);
  assert.equal(isCutSelectionTooSmall({ x: 0, y: 0, width: 5, height: 5 }), false);
  assert.equal(isCutSelectionTooSmall(cutSelectionBounds({ x: 10, y: 10 }, { x: 11, y: 60 })), true);
});

test("cut 擷取 SVG: 尺寸=框選邊界, 框外裁切 viewBox, 隱藏物件不含, 無群組框", () => {
  const items = [
    { ...base, kind: "rect", id: "in", x: 0, y: 0, width: 400, height: 300, filled: true, groupId: "g1" },
    { ...base, kind: "rect", id: "hid", x: 10, y: 10, width: 50, height: 50, filled: true, visible: false, color: "#ff00ff" },
  ];
  const groups = [{ id: "g1", name: "群組 1", visible: true, locked: false }];
  const result = buildCutSvg(items, { x: 50, y: 40, width: 200, height: 120 }, groups);
  assert.equal(result.width, 200);
  assert.equal(result.height, 120);
  assert.ok(result.svg.includes('viewBox="50 40 200 120"'));
  assert.ok(!result.svg.includes("#ff00ff")); // 隱藏物件不擷取
  assert.ok(!result.svg.includes("stroke-dasharray")); // 無群組框/選取輔助
  // 框選超出內容: 尺寸照框選, 超出部分透明 (無背景 rect)
  const beyond = buildCutSvg(items, { x: -20, y: -20, width: 500, height: 400 }, groups);
  assert.equal(beyond.width, 500);
  assert.ok(!beyond.svg.includes('fill="#ffffff"'));
});

import { groupLabelPosition, resolveExportImagePath } from "../src/lib/editor-model.ts";

test("群組標籤: 框在視野內貼左上外側, top 負數 clamp 貼上緣框內側", () => {
  const pan = { x: 0, y: 0 };
  // 框 top=100: 標籤在框上方 (y=100-24), 不 clamp
  assert.deepEqual(
    groupLabelPosition({ x: 50, y: 100, width: 200, height: 150 }, pan, 1, 800, 600),
    { x: 50, y: 76, visible: true, clamped: false });
  // 框 top=-80 (負數): 標籤翻到框內側貼視野上緣, 仍可見可拖
  const neg = groupLabelPosition({ x: 50, y: -80, width: 200, height: 300 }, pan, 1, 800, 600);
  assert.equal(neg.visible, true);
  assert.equal(neg.clamped, true);
  assert.equal(neg.y, 4);
  assert.equal(neg.x, 50);
  // left 出界: 貼左緣
  const left = groupLabelPosition({ x: -120, y: 100, width: 300, height: 150 }, pan, 1, 800, 600);
  assert.equal(left.visible, true);
  assert.equal(left.x, 4);
  // 捲動後框頂剛出界 (pan 把框推到 y=-10): 標籤貼上緣不被裁
  const scrolled = groupLabelPosition(
    { x: 50, y: 100, width: 200, height: 400 }, { x: 0, y: -110 }, 1, 800, 600);
  assert.equal(scrolled.visible, true);
  assert.equal(scrolled.y, 4);
  // 框完全在視野外: 隱藏不亂飄
  assert.equal(
    groupLabelPosition({ x: 50, y: -500, width: 200, height: 200 }, pan, 1, 800, 600).visible,
    false);
  assert.equal(
    groupLabelPosition({ x: 900, y: 100, width: 200, height: 200 }, pan, 1, 800, 600).visible,
    false);
  // 縮放後座標換算: scale 2, 框 (10,-30) 螢幕 top=-60 → clamp
  const zoomed = groupLabelPosition({ x: 10, y: -30, width: 100, height: 200 }, pan, 2, 800, 600);
  assert.equal(zoomed.visible, true);
  assert.equal(zoomed.y, 4);
  assert.equal(zoomed.x, 20);
});

test("匯出圖檔路徑: 副檔名決定 PNG/JPG, 無/不支援副檔名補 .png", () => {
  assert.deepEqual(resolveExportImagePath("C:\\out\\a.png"),
    { path: "C:\\out\\a.png", format: "png" });
  assert.deepEqual(resolveExportImagePath("/tmp/a.JPG"),
    { path: "/tmp/a.JPG", format: "jpg" });
  assert.deepEqual(resolveExportImagePath("/tmp/a.jpeg"),
    { path: "/tmp/a.jpeg", format: "jpg" });
  assert.deepEqual(resolveExportImagePath("/tmp/a"),
    { path: "/tmp/a.png", format: "png" });
  assert.deepEqual(resolveExportImagePath("/tmp/a.gif"),
    { path: "/tmp/a.gif.png", format: "png" });
  assert.deepEqual(resolveExportImagePath("/tmp/dir.with.dot/a"),
    { path: "/tmp/dir.with.dot/a.png", format: "png" });
});

test("步驟號碼: sanitizeStepValue 範圍、舊全域 stepStart 忽略", () => {
  assert.equal(sanitizeStepValue(0), 0);
  assert.equal(sanitizeStepValue(1), 1);
  assert.equal(sanitizeStepValue(-5), 0);
  assert.equal(sanitizeStepValue(10000), 9999);
  assert.equal(sanitizeStepValue(2.6), 3);
  assert.equal(sanitizeStepValue("3", 7), 7);
  assert.equal(sanitizeStepValue(NaN, 7), 7);
  // 號碼改每分頁獨立：舊設定 toolDefaults.stepStart 讀入忽略，不再出現在預設物件
  const merged = sanitizeToolDefaults({ step: { stepStart: 8 } });
  assert.equal("stepStart" in merged.step, false);
  assert.equal("stepStart" in DEFAULT_TOOL_DEFAULTS.step, false);
  // 重複編號允許：nextStepValue 只作開分頁預設推導
  const dup = [1, 2, 3, 1].map((v, i) => ({ ...base, id: `s${i}`, kind: "step", x: i, y: 0, radius: 18, value: v, fontSize: 19 }));
  assert.equal(nextStepValue(dup), 4);
});

test("複製貼上群組: 步驟數字原值保留（含重複與 0）不重新編號", () => {
  const mkStep = (id, v, x) => ({ ...base, id, kind: "step", x, y: 0, radius: 18, value: v, fontSize: 19, visible: true, locked: false });
  const rect = { ...base, id: "r", kind: "rect", x: 0, y: 40, width: 10, height: 10, filled: false, visible: true, locked: false };
  const members = [mkStep("a", 1, 0), mkStep("b", 2, 40), mkStep("c", 1, 80), mkStep("d", 0, 120), rect];
  const g = createGroup(members, [], members.map((m) => m.id), "步驟群組");
  const pkg = preparePastePackage(g.annotations, g.groups, "貼上群組");
  assert.deepEqual(pkg.annotations.filter((a) => a.kind === "step").map((a) => a.value), [1, 2, 1, 0]);
  const sanitized = sanitizePastePackage(g.annotations, g.groups);
  assert.deepEqual(sanitized.annotations.filter((a) => a.kind === "step").map((a) => a.value), [1, 2, 1, 0]);
  const cloned = cloneForPaste(g.annotations, g.groups, g.annotations);
  assert.deepEqual(cloned.annotations.filter((a) => a.kind === "step").map((a) => a.value), [1, 2, 1, 0]);
  // 專案檔往返也不改號
  const round = parseProject(serializeProject({ annotations: g.annotations, groups: g.groups }));
  assert.deepEqual(round.annotations.filter((a) => a.kind === "step").map((a) => a.value), [1, 2, 1, 0]);
});

test("offsetOcrLines: bbox 平移到文件座標", async () => {
  const { offsetOcrLines } = await import("../src/lib/editor-model.ts");
  const lines = [
    { text: "第一行", x: 10, y: 20, width: 100, height: 24, confidence: 0.98 },
    { text: "第二行", x: 10, y: 60, width: 80, height: 24, confidence: null },
  ];
  const out = offsetOcrLines(lines, { x: -50, y: 300 });
  assert.deepEqual(out.map((l) => [l.x, l.y]), [[-40, 320], [-40, 360]]);
  assert.equal(out[0].text, "第一行");
  assert.equal(lines[0].x, 10); // 原陣列不變
});

test("elbow axis v: 垂直末段箭頭上下＋offset 判斷＋舊檔預設 h", () => {
  const pts = elbowPoints({ x1: 0, y1: 0, x2: 100, y2: 200, midRatio: 0.5, axis: "v" });
  assert.deepEqual(pts, [{x:0,y:0},{x:0,y:100},{x:100,y:100},{x:100,y:200}]);
  assert.equal(elbowAxisForOffset(30, 120), "v");
  assert.equal(elbowAxisForOffset(-120, 30), "h");
  assert.equal(elbowAxisForOffset(0, -50), "v");
});
test("nearAnnotationPath: 箭身命中判定（拖本體移動非縮放）", () => {
  const arrow = { kind: "arrow", x1: 0, y1: 0, x2: 200, y2: 0, strokeWidth: 3 };
  assert.equal(nearAnnotationPath(arrow, { x: 100, y: 4 }, 7), true);
  assert.equal(nearAnnotationPath(arrow, { x: 100, y: 30 }, 7), false);
  const elbow = { kind: "elbow", x1: 0, y1: 0, x2: 100, y2: 200, midRatio: 0.5, axis: "v", strokeWidth: 3 };
  assert.equal(nearAnnotationPath(elbow, { x: 100, y: 180 }, 7), true);
  assert.equal(nearAnnotationPath({ kind: "rect" }, { x: 0, y: 0 }, 7), false);
});
