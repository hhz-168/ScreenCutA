import { test } from "node:test";
import assert from "node:assert/strict";
import {
  THEME_IDS, THEME_SWATCHES, sanitizeTheme, resolveTheme, isDarkTheme,
} from "../src/lib/theme.ts";

test("主題清單：FileMgrA 12 個選項，swatch 一一對應", () => {
  assert.deepEqual(THEME_IDS, [
    "system", "light", "dark", "midnight", "forest", "nord", "sepia",
    "sakura", "ocean", "lavender", "amoled", "sunset",
  ]);
  assert.deepEqual(THEME_SWATCHES.map((s) => s.id), THEME_IDS);
});

test("sanitizeTheme：舊設定三值保留，未知回 system", () => {
  assert.equal(sanitizeTheme("system"), "system");
  assert.equal(sanitizeTheme("light"), "light");
  assert.equal(sanitizeTheme("dark"), "dark");
  assert.equal(sanitizeTheme("midnight"), "midnight");
  assert.equal(sanitizeTheme("bogus"), "system");
  assert.equal(sanitizeTheme(""), "system");
  assert.equal(sanitizeTheme(null), "system");
  assert.equal(sanitizeTheme(undefined), "system");
  assert.equal(sanitizeTheme(42), "system");
});

test("resolveTheme：system 跟隨系統，其餘原樣", () => {
  assert.equal(resolveTheme("system", true), "dark");
  assert.equal(resolveTheme("system", false), "light");
  assert.equal(resolveTheme("sakura", true), "sakura");
  assert.equal(resolveTheme("amoled", false), "amoled");
});

test("isDarkTheme：深淺判定與 FileMgrA 一致", () => {
  for (const id of ["dark", "midnight", "forest", "ocean", "amoled", "sunset"]) {
    assert.equal(isDarkTheme(id), true, id);
  }
  for (const id of ["light", "nord", "sepia", "sakura", "lavender"]) {
    assert.equal(isDarkTheme(id), false, id);
  }
});
