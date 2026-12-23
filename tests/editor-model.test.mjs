import { test } from "node:test";
import assert from "node:assert/strict";
import {
  boundsOf, translateAnnotation, resizeAnnotation, resizeBounds, simplifyPoints,
  nextStepValue, mosaicGrid, History, serializeProject, parseProject, buildExportSvg,
  moveLayerOrder, reorderAnnotations, visibleAnnotations, annotationSummary,
  tornPaperPath, wrapTextLines, serializeSidecar, parseSidecar,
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
