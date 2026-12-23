import { test } from "node:test";
import assert from "node:assert/strict";
import {
  boundsOf, translateAnnotation, resizeAnnotation, resizeBounds, simplifyPoints,
  nextStepValue, mosaicGrid, History, serializeProject, parseProject, buildExportSvg,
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
