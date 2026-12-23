import { test } from "node:test";
import assert from "node:assert/strict";
import {
  boundsOf, translateAnnotation, resizeAnnotation, resizeBounds, simplifyPoints,
  nextStepValue, mosaicGrid, History, serializeProject, parseProject, buildExportSvg,
  moveLayerOrder, reorderAnnotations, visibleAnnotations, annotationSummary,
  tornPaperPath, wrapTextLines, serializeSidecar, parseSidecar,
  curvePath, elbowPoints, elbowPath, lineArrowHead, arrowHeadPoints,
  DEFAULT_TOOL_DEFAULTS, sanitizeToolDefaults,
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

test("專案檔往返與惡意輸入驗證", () => {
  const project = {
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    annotations: [
      { ...base, kind: "text", x: 10, y: 10, width: 120, height: 40, text: "<script>標註</script>", fontSize: 28 },
      { ...base, kind: "mosaic", x: 50, y: 60, width: 100, height: 40, blockSize: 12, dataUrl: "https://evil.example/x.png" },
      { kind: "embeddable", link: "https://evil.example" },
    ],
  };
  const parsed = parseProject(serializeProject(project));
  assert.equal(parsed.annotations.length, 2);
  assert.equal(parsed.annotations[1].dataUrl, "");
  assert.throws(() => parseProject("{}"), /不是 ScreenCutA/);
  assert.throws(() => parseProject(JSON.stringify({ ...project, baseImage: "https://evil.example/x.png" })), /底圖/);
  assert.throws(() => parseProject(JSON.stringify({ ...project, width: 99999 })), /尺寸/);
});

test("buildExportSvg: 尺寸恰底圖、文字跳脫、馬賽克 image", () => {
  const svg = buildExportSvg({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    annotations: [
      { ...base, kind: "rect", x: 10, y: 10, width: 100, height: 50, filled: true },
      { ...base, kind: "text", x: 20, y: 80, width: 200, height: 40, text: "<b>&", fontSize: 28 },
      { ...base, kind: "mosaic", x: 200, y: 100, width: 120, height: 60, blockSize: 12, dataUrl: png },
      { ...base, kind: "step", x: 300, y: 120, radius: 18, value: 2, fontSize: 19 },
    ],
  });
  assert.match(svg, /width="800" height="450" viewBox="0 0 800 450"/);
  assert.match(svg, /<text x="24" y="80"/);
  assert.match(svg, /&lt;b&gt;&amp;/);
  assert.doesNotMatch(svg, /<b>/);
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

test("buildExportSvg: 隱藏標註不匯出、手撕紙渲染", () => {
  const svg = buildExportSvg({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    annotations: [
      { ...base, id: "shown", color: "#112233", kind: "rect", x: 10, y: 10, width: 50, height: 50, filled: true, visible: true, locked: false },
      { ...base, id: "hidden", color: "#aabbcc", kind: "rect", x: 100, y: 10, width: 50, height: 50, filled: true, visible: false, locked: false },
      { ...base, id: "torn", color: "#334155", kind: "text", x: 20, y: 100, width: 200, height: 90, text: "手撕紙文字測試換行內容", fontSize: 24, style: "torn", paperColor: "#fef3c7", seed: 42, visible: true, locked: false },
    ],
  });
  assert.match(svg, /#112233/);
  assert.doesNotMatch(svg, /#aabbcc/);
  assert.match(svg, /fill="rgba\(0,0,0,0\.25\)"/);
  assert.match(svg, /fill="#fef3c7"/);
  assert.match(svg, /<text x="34" y="100"/);
  assert.doesNotMatch(svg, /paint-order/); // torn 文字無描邊（此圖無 outline 文字）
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

test("sidecar 往返、舊格式相容與惡意輸入", () => {
  const text = serializeSidecar({
    width: 800, height: 450,
    annotations: [
      { ...base, id: "r1", kind: "rect", x: 1, y: 2, width: 30, height: 40, filled: false, name: "重點框", visible: false, locked: true },
      { ...base, id: "t1", kind: "text", x: 5, y: 6, width: 200, height: 80, text: "紙片", fontSize: 24, style: "torn", paperColor: "#fde68a", seed: 99, visible: true, locked: false },
    ],
  });
  const parsed = parseSidecar(text);
  assert.equal(parsed.format, "screencuta-sidecar");
  assert.equal(parsed.version, 1);
  assert.equal(parsed.width, 800);
  assert.equal(parsed.annotations[0].name, "重點框");
  assert.equal(parsed.annotations[0].visible, false);
  assert.equal(parsed.annotations[0].locked, true);
  assert.equal(parsed.annotations[1].style, "torn");
  assert.equal(parsed.annotations[1].paperColor, "#fde68a");
  assert.equal(parsed.annotations[1].seed, 99);

  // 舊格式：annotations 缺 visible/locked/name/style/paperColor/seed → 給預設
  const legacy = parseSidecar(JSON.stringify({
    format: "screencuta-sidecar", version: 1, width: 640, height: 480,
    annotations: [
      { id: "old-r", color: "#e11d48", strokeWidth: 4, opacity: 1, kind: "rect", x: 0, y: 0, width: 10, height: 10, filled: true },
      { id: "old-t", color: "#e11d48", strokeWidth: 4, opacity: 1, kind: "text", x: 0, y: 0, width: 100, height: 40, text: "舊文字", fontSize: 28 },
    ],
  }));
  assert.equal(legacy.annotations[0].visible, true);
  assert.equal(legacy.annotations[0].locked, false);
  assert.equal(legacy.annotations[0].name, undefined);
  assert.equal(legacy.annotations[1].style, "outline");
  assert.equal(legacy.annotations[1].paperColor, "#fef3c7");
  assert.equal(legacy.annotations[1].seed, 0);

  // 惡意/不合法輸入
  assert.throws(() => parseSidecar("{}"), /不是 ScreenCutA 標註檔/);
  assert.throws(() => parseSidecar("not json"), /JSON/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 2, width: 10, height: 10, annotations: [] })), /不是 ScreenCutA 標註檔/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 1, width: 99999, height: 10, annotations: [] })), /尺寸/);
  assert.throws(() => parseSidecar(JSON.stringify({ format: "screencuta-sidecar", version: 1, width: 10, height: 10, annotations: "x" })), /數量/);
  // 不合法欄位被 sanitize：style 只收 torn、paperColor 預設、seed clamp、name 截 80
  const sanitized = parseSidecar(JSON.stringify({
    format: "screencuta-sidecar", version: 1, width: 100, height: 100,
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
  assert.equal(parsed.annotations[0].visible, true);
  assert.equal(parsed.annotations[0].locked, false);
  assert.equal(parsed.annotations[1].style, "outline");
  assert.equal(parsed.annotations[1].paperColor, "#fef3c7");
  assert.equal(parsed.annotations[1].seed, 0);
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

test("專案往返: curve/elbow/image、baseTorn 與惡意 dataUrl 拒絕", () => {
  const project = {
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    baseTorn: true, baseSeed: 123,
    annotations: [
      { ...base, id: "c1", kind: "curve", points: [{ x: 0, y: 0 }, { x: 50, y: 50 }, { x: 100, y: 0 }], arrowHead: true, visible: true, locked: false },
      { ...base, id: "e1", kind: "elbow", x1: 0, y1: 0, x2: 200, y2: 100, midRatio: 0.3, arrowHead: false, visible: true, locked: false },
      { ...base, id: "i1", kind: "image", x: 10, y: 20, width: 100, height: 50, dataUrl: png, torn: true, seed: 42, visible: true, locked: false },
      { ...base, id: "bad1", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "https://evil.example/x.png", torn: false, seed: 0 },
      { ...base, id: "bad2", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=", torn: false, seed: 0 },
      { ...base, id: "bad3", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: "data:text/html;base64,PHNjcmlwdD4=", torn: false, seed: 0 },
    ],
  };
  const parsed = parseProject(serializeProject(project));
  assert.deepEqual(parsed.annotations.map((a) => a.id), ["c1", "e1", "i1"]);
  assert.equal(parsed.annotations[0].arrowHead, true);
  assert.equal(parsed.annotations[1].midRatio, 0.3);
  assert.equal(parsed.annotations[1].arrowHead, false);
  assert.equal(parsed.annotations[2].torn, true);
  assert.equal(parsed.annotations[2].seed, 42);
  assert.equal(parsed.annotations[2].dataUrl, png);
  assert.equal(parsed.baseTorn, true);
  assert.equal(parsed.baseSeed, 123);

  // sanitize clamp: midRatio、seed、torn/arrowHead 非 boolean
  const clamped = parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 100, height: 100, baseImage: png,
    baseTorn: "yes", baseSeed: -9,
    annotations: [
      { ...base, id: "e", kind: "elbow", x1: 0, y1: 0, x2: 10, y2: 10, midRatio: 5, arrowHead: "yes" },
      { ...base, id: "e2", kind: "elbow", x1: 0, y1: 0, x2: 10, y2: 10 },
      { ...base, id: "i", kind: "image", x: 0, y: 0, width: 10, height: 10, dataUrl: png, torn: 1, seed: 2 ** 40 },
    ],
  }));
  assert.equal(clamped.baseTorn, false);
  assert.equal(clamped.baseSeed, 0);
  assert.equal(clamped.annotations[0].midRatio, 0.95);
  assert.equal(clamped.annotations[0].arrowHead, false);
  assert.equal(clamped.annotations[1].midRatio, 0.5);
  assert.equal(clamped.annotations[2].torn, false);
  assert.equal(clamped.annotations[2].seed, 2 ** 31);

  // curve points 走 pointBudget 上限（MAX_TOTAL_POINTS = 20000）
  const many = parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 100, height: 100, baseImage: png,
    annotations: [{
      ...base, id: "big", kind: "curve", arrowHead: false,
      points: Array.from({ length: 20005 }, (_, i) => ({ x: i, y: 0 })),
    }],
  }));
  assert.equal(many.annotations[0].points.length, 20000);
});

test("sidecar baseTorn 往返與舊格式預設", () => {
  const parsed = parseSidecar(serializeSidecar({
    width: 800, height: 450, annotations: [], baseTorn: true, baseSeed: 77,
  }));
  assert.equal(parsed.baseTorn, true);
  assert.equal(parsed.baseSeed, 77);
  const legacy = parseSidecar(JSON.stringify({
    format: "screencuta-sidecar", version: 1, width: 800, height: 450, annotations: [],
  }));
  assert.equal(legacy.baseTorn, false);
  assert.equal(legacy.baseSeed, 0);
  const legacyProject = parseProject(JSON.stringify({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png, annotations: [],
  }));
  assert.equal(legacyProject.baseTorn, false);
  assert.equal(legacyProject.baseSeed, 0);
});

test("buildExportSvg: curve/elbow 箭頭方向、image torn clip、baseTorn", () => {
  const svg = buildExportSvg({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png,
    baseTorn: true, baseSeed: 5,
    annotations: [
      { ...base, id: "c1", kind: "curve", points: [{ x: 0, y: 100 }, { x: 50, y: 150 }, { x: 100, y: 100 }], arrowHead: true, visible: true, locked: false },
      { ...base, id: "c2", color: "#112233", kind: "curve", points: [{ x: 0, y: 200 }, { x: 50, y: 250 }, { x: 100, y: 200 }], arrowHead: false, visible: true, locked: false },
      { ...base, id: "e1", kind: "elbow", x1: 200, y1: 0, x2: 400, y2: 100, midRatio: 0.5, arrowHead: true, visible: true, locked: false },
      { ...base, id: "img/a", kind: "image", x: 500, y: 10, width: 100, height: 80, dataUrl: png, torn: true, seed: 9, visible: true, locked: false },
      { ...base, id: "img-a", kind: "image", x: 500, y: 110, width: 100, height: 80, dataUrl: png, torn: true, seed: 9, visible: true, locked: false },
      { ...base, id: "plain", kind: "image", x: 500, y: 210, width: 100, height: 80, dataUrl: png, torn: false, seed: 0, visible: true, locked: false },
    ],
  });
  // 底圖撕邊: 白底 rect 保留、clipPath + 陰影、底圖帶 clip-path
  assert.match(svg, /<rect width="800" height="450" fill="#ffffff"\/>/);
  assert.match(svg, /<clipPath id="torn-base">/);
  assert.match(svg, /clip-path="url\(#torn-base\)"/);
  assert.match(svg, /fill="rgba\(0,0,0,0\.25\)"/);
  // curve 平滑 path + 箭頭頭（tip = 最後一點 100,100；arrowHead:false 的不畫 polygon）
  assert.match(svg, /<path d="M0 100 C/);
  assert.match(svg, /<polygon points="100,100 /);
  assert.equal((svg.match(/<polygon /g) || []).length, 2); // curve c1 + elbow e1
  // elbow polyline 四點 + 箭頭頭 tip = end（400,100），方向為最後一段水平向右
  assert.match(svg, /<polyline points="200,0 300,0 300,100 400,100"/);
  const elbowHead = svg.match(/<polygon points="400,100 ([\d.]+),([\d.]+) ([\d.]+),([\d.]+)"/);
  assert.ok(elbowHead, "elbow 箭頭頭存在");
  assert.ok(Number(elbowHead[1]) < 400 && Number(elbowHead[3]) < 400);
  // image torn: 兩張淨化後 id 相同仍靠 index 唯一；非 torn 直接 image 無 clip
  const clipIds = [...svg.matchAll(/<clipPath id="([^"]+)"/g)].map((m) => m[1]);
  assert.equal(clipIds.length, 3); // torn-base + 兩張 torn image
  assert.equal(new Set(clipIds).size, 3);
  assert.equal((svg.match(/clip-path=/g) || []).length, 3);
  assert.equal((svg.match(/<image /g) || []).length, 4); // 底圖 + 3 張 image
  // 未撕底圖不產生 torn-base
  const plain = buildExportSvg({
    format: "screencuta-project", version: 1, width: 800, height: 450, baseImage: png, annotations: [],
  });
  assert.doesNotMatch(plain, /clipPath/);
});

test("sanitizeToolDefaults: 合併、clamp、未知忽略、缺工具補預設", () => {
  const tools = ["rect", "rectFill", "ellipse", "ellipseFill", "text", "arrow",
    "step", "pen", "mosaic", "curve", "elbow", "image"];
  assert.deepEqual(Object.keys(DEFAULT_TOOL_DEFAULTS).sort(), [...tools].sort());
  assert.deepEqual(DEFAULT_TOOL_DEFAULTS.rect, {
    color: "#e11d48", strokeWidth: 4, fontSize: 28, opacity: 1,
    paperColor: "#fef3c7", textStyle: "outline", blockSize: 12, arrowHead: true,
  });
  // 各工具預設為獨立物件
  assert.notEqual(DEFAULT_TOOL_DEFAULTS.rect, DEFAULT_TOOL_DEFAULTS.pen);

  for (const raw of [undefined, null, "x", 42, []]) {
    assert.deepEqual(sanitizeToolDefaults(raw), DEFAULT_TOOL_DEFAULTS);
  }
  const merged = sanitizeToolDefaults({
    rect: { color: "#00ff00", strokeWidth: 999, opacity: 0, unknownField: 1 },
    text: { fontSize: 1, textStyle: "torn", paperColor: "red", arrowHead: false },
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
