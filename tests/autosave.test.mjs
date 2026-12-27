import { test } from "node:test";
import assert from "node:assert/strict";
import {
  createSerialQueue, isOutsideScreenshotDirError, shouldSaveVideoProject,
} from "../src/lib/autosave.ts";
import { normalizeLocale } from "../src/lib/i18n/locale.ts";
import { MAX_BURN_ITEMS, MAX_VIDEO_ANNS, burnItemCountOk } from "../src/lib/video-annotations.ts";

const delay = (ms) => new Promise((r) => setTimeout(r, ms));

test("序列化佇列：慢的舊寫入不蓋新寫入，依序執行", async () => {
  const queue = createSerialQueue();
  const writes = [];
  // 舊寫入慢（30ms）、新寫入快（0ms）：無序列化時新會先完成、舊後蓋掉
  const first = queue.run(async () => { await delay(30); writes.push("old"); });
  const second = queue.run(async () => { writes.push("new"); });
  await Promise.all([first, second]);
  assert.deepEqual(writes, ["old", "new"]);
});

test("序列化佇列：前一個失敗不擋後一個，錯誤回傳呼叫端", async () => {
  const queue = createSerialQueue();
  const writes = [];
  const first = queue.run(async () => { throw new Error("disk full"); });
  const second = queue.run(async () => { writes.push("retry"); return 42; });
  await assert.rejects(first, /disk full/);
  assert.equal(await second, 42);
  assert.deepEqual(writes, ["retry"]);
});

test("錯誤分類：只有截圖目錄外才算永久停用", () => {
  assert.equal(isOutsideScreenshotDirError("只能為截圖目錄內的圖片儲存標註"), true);
  assert.equal(isOutsideScreenshotDirError(new Error("只能為截圖目錄內的圖片儲存標註")), true);
  assert.equal(isOutsideScreenshotDirError("Permission denied (os error 13)"), false);
  assert.equal(isOutsideScreenshotDirError("標註檔太大（上限 96MB）"), false);
  assert.equal(isOutsideScreenshotDirError(""), false);
});

test("影片專案存檔條件：改回未編輯也要存，舊專案不復活", () => {
  // 已存過編輯版（saved=edited），改回未編輯（sig=unedited）→ 必須存回
  assert.equal(shouldSaveVideoProject({
    sig: "unedited", savedSig: "edited", isEdited: false, hasSavedProject: true,
  }), true);
  // 載入既有專案後刪光編輯 → 存回未編輯狀態
  assert.equal(shouldSaveVideoProject({
    sig: "unedited", savedSig: "loaded", isEdited: false, hasSavedProject: true,
  }), true);
});

test("影片專案存檔條件：未編輯不建檔、sig 相同不存、有編輯要存", () => {
  // 從未編輯且無專案：初始化 sig 漂移也不建檔
  assert.equal(shouldSaveVideoProject({
    sig: "init-drift", savedSig: "empty", isEdited: false, hasSavedProject: false,
  }), false);
  // sig 與已存相同：不重複存
  assert.equal(shouldSaveVideoProject({
    sig: "same", savedSig: "same", isEdited: true, hasSavedProject: true,
  }), false);
  // 有編輯且 sig 不同：存（首次建檔）
  assert.equal(shouldSaveVideoProject({
    sig: "edited", savedSig: "unedited", isEdited: true, hasSavedProject: false,
  }), true);
});

test("normalizeLocale：未知語言回 zh-TW", () => {
  assert.equal(normalizeLocale("en"), "en");
  assert.equal(normalizeLocale("zh-TW"), "zh-TW");
  assert.equal(normalizeLocale("ja"), "zh-TW");
  assert.equal(normalizeLocale("EN"), "zh-TW");
  assert.equal(normalizeLocale(""), "zh-TW");
  assert.equal(normalizeLocale(null), "zh-TW");
  assert.equal(normalizeLocale(undefined), "zh-TW");
  assert.equal(normalizeLocale(42), "zh-TW");
});

test("燒錄預檢：上限與標註上限一致，1000 條字幕可燒、超限擋下", () => {
  assert.equal(MAX_BURN_ITEMS, MAX_VIDEO_ANNS);
  assert.equal(burnItemCountOk(1000, 0), true); // 1000 條自動字幕
  assert.equal(burnItemCountOk(999, 1), true);
  assert.equal(burnItemCountOk(1000, 1), false);
  assert.equal(burnItemCountOk(0, 0), true);
});
