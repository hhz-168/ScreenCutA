import { test } from "node:test";
import assert from "node:assert/strict";
import {
  sanitizeScene,
  findBaseImage,
  snapshotBase,
  restoreBaseElement,
  rotatedAabb,
  computeExportCrop,
  isAllowedImageDataUrl,
  BASE_IMAGE_NAME,
} from "../src/lib/scene.ts";

const png = "data:image/png;base64,iVBORw0KGgo=";

test("sanitize: 移除 embeddable/iframe/magicframe", () => {
  const r = sanitizeScene({
    elements: [
      { id: "a", type: "embeddable", link: "https://evil.example" },
      { id: "b", type: "iframe", link: "https://evil.example" },
      { id: "c", type: "magicframe" },
      { id: "d", type: "rectangle" },
    ],
    files: {},
  });
  assert.deepEqual(r.elements.map((e) => e.id), ["d"]);
  assert.equal(r.removedEmbeddables, 3);
});

test("sanitize: 清除所有 link", () => {
  const r = sanitizeScene({
    elements: [
      { id: "a", type: "rectangle", link: "https://evil.example" },
      { id: "b", type: "text", link: "javascript:alert(1)" },
      { id: "c", type: "ellipse", link: null },
    ],
    files: {},
  });
  assert.ok(r.elements.every((e) => e.link === null));
  assert.equal(r.strippedLinks, 2);
});

test("sanitize: files 只准 data:image/* 點陣圖", () => {
  const r = sanitizeScene({
    elements: [
      { id: "i1", type: "image", fileId: "ok" },
      { id: "i2", type: "image", fileId: "https" },
      { id: "i3", type: "image", fileId: "svg" },
      { id: "i4", type: "image", fileId: "missing" },
    ],
    files: {
      ok: { id: "ok", mimeType: "text/html", dataURL: png },
      https: { id: "https", mimeType: "image/png", dataURL: "https://evil.example/x.png" },
      svg: { id: "svg", mimeType: "image/svg+xml", dataURL: "data:image/svg+xml;base64,PHN2Zz4=" },
      blob: { id: "blob", mimeType: "image/png", dataURL: "blob:http://localhost/1" },
      text: { id: "text", mimeType: "text/html", dataURL: "data:text/html;base64,PHNjcmlwdD4=" },
    },
  });
  assert.deepEqual(Object.keys(r.files), ["ok"]);
  assert.equal(r.files.ok.mimeType, "image/png"); // 以 dataURL 為準重寫
  assert.equal(r.removedFiles, 4);
  assert.deepEqual(r.elements.map((e) => e.id), ["i1"]);
  assert.equal(r.removedImages, 3);
});

test("sanitize: customData 只保留底圖標記、輸入不被修改", () => {
  const input = {
    elements: [
      { id: "a", type: "image", fileId: "f", customData: { screencutaBase: true, evil: 1 } },
      { id: "b", type: "rectangle", customData: { evil: 2 } },
    ],
    files: { f: { id: "f", mimeType: "image/png", dataURL: png } },
  };
  const r = sanitizeScene(input);
  assert.deepEqual(r.elements[0].customData, { screencutaBase: true });
  assert.equal(r.elements[1].customData, null);
  assert.equal(input.elements[0].customData.evil, 1);
});

test("sanitize: 壞輸入不 throw", () => {
  assert.deepEqual(sanitizeScene({}).elements, []);
  assert.deepEqual(sanitizeScene({ elements: "x", files: [] }).files, {});
  assert.equal(isAllowedImageDataUrl("data:image/png;base64,AAA"), true);
  assert.equal(isAllowedImageDataUrl("data:image/png,AAA"), false);
  assert.equal(isAllowedImageDataUrl(null), false);
});

test("findBaseImage: 標記優先於第一張圖", () => {
  const els = [
    { id: "other", type: "image" },
    { id: "base", type: "image", customData: { screencutaBase: true } },
  ];
  assert.equal(findBaseImage(els).id, "base");
  assert.equal(
    findBaseImage([
      { id: "other", type: "image" },
      { id: "named", type: "image", name: BASE_IMAGE_NAME },
    ]).id,
    "named",
  );
  assert.equal(findBaseImage([{ id: "x", type: "image", isDeleted: true }]), null);
  assert.equal(findBaseImage([{ id: "only", type: "image" }]).id, "only");
});

test("restoreBaseElement: 移動/刪除/解鎖還原、無改動回 null、消失重插入", () => {
  const base = { id: "b", type: "image", x: 0, y: 0, width: 100, height: 50, angle: 0, locked: true };
  const snap = snapshotBase(base);
  assert.equal(restoreBaseElement([base], snap), null);
  const moved = restoreBaseElement([{ ...base, x: 30, isDeleted: true, locked: false }], snap);
  assert.equal(moved[0].x, 0);
  assert.equal(moved[0].isDeleted, false);
  assert.equal(moved[0].locked, true);
  const reinserted = restoreBaseElement([{ id: "r", type: "rectangle" }], snap, base);
  assert.equal(reinserted[0].id, "b");
  assert.equal(reinserted.length, 2);
  assert.equal(restoreBaseElement([], snap), null);
});

test("rotatedAabb: 0 度與 90 度", () => {
  assert.deepEqual(rotatedAabb({ x: 10, y: 20, width: 100, height: 50, angle: 0 }), {
    minX: 10, minY: 20, maxX: 110, maxY: 70,
  });
  const r = rotatedAabb({ x: 0, y: 0, width: 100, height: 50, angle: Math.PI / 2 });
  assert.ok(Math.abs(r.maxX - r.minX - 50) < 1e-9);
  assert.ok(Math.abs(r.maxY - r.minY - 100) < 1e-9);
});

test("crop: 無標註伸出時原點 0、尺寸=底圖", () => {
  const plan = computeExportCrop({
    base: { x: 0, y: 0, width: 1280, height: 720 },
    commonBounds: { minX: 0, minY: 0, maxX: 1280, maxY: 720 },
    canvasWidth: 1280,
    canvasHeight: 720,
  });
  assert.deepEqual(plan, {
    outWidth: 1280, outHeight: 720, sx: 0, sy: 0, sw: 1280, sh: 720, dx: 0, dy: 0, dw: 1280, dh: 720,
  });
});

test("crop: 標註伸出左上（含粗筆觸邊界）時原點用 commonBounds 對應", () => {
  // 粗筆觸使 commonBounds.min 比任何 el.x 都小 2.5px；舊算法 min(el.x) 會錯位
  const plan = computeExportCrop({
    base: { x: 0, y: 0, width: 100, height: 50 },
    commonBounds: { minX: -22.5, minY: -12.5, maxX: 130, maxY: 80 },
    canvasWidth: 153,
    canvasHeight: 93,
  });
  assert.equal(plan.sx, 23); // round(22.5)
  assert.equal(plan.sy, 13);
  assert.equal(plan.outWidth, 100);
  assert.equal(plan.outHeight, 50);
  assert.equal(plan.dx, 0);
});

test("crop: 底圖被移動後（重讀 x/y）裁切跟著走", () => {
  const plan = computeExportCrop({
    base: { x: 40, y: 30, width: 100, height: 50 },
    commonBounds: { minX: 0, minY: 0, maxX: 200, maxY: 120 },
    canvasWidth: 200,
    canvasHeight: 120,
  });
  assert.equal(plan.sx, 40);
  assert.equal(plan.sy, 30);
});

test("crop: 底圖旋轉 90 度輸出為 AABB 尺寸", () => {
  const base = { x: 0, y: 0, width: 100, height: 50, angle: Math.PI / 2 };
  const aabb = rotatedAabb(base);
  const plan = computeExportCrop({
    base,
    commonBounds: aabb,
    canvasWidth: 50,
    canvasHeight: 100,
  });
  assert.equal(plan.outWidth, 50);
  assert.equal(plan.outHeight, 100);
  assert.equal(plan.sx, 0);
  assert.equal(plan.sy, 0);
});

test("crop: canvas 比預期小 clip 且目的偏移、不拉伸", () => {
  const plan = computeExportCrop({
    base: { x: 90, y: 0, width: 100, height: 50 },
    commonBounds: { minX: 0, minY: 0, maxX: 200, maxY: 50 },
    canvasWidth: 150, // 實際 canvas 被截短
    canvasHeight: 50,
  });
  assert.equal(plan.sx, 90);
  assert.equal(plan.sw, 60);
  assert.equal(plan.dw, 60);
  assert.equal(plan.outWidth, 100);
});
