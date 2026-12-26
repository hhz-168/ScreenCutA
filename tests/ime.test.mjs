import { test } from "node:test";
import assert from "node:assert/strict";
import { isImeComposing } from "../src/lib/ime.ts";

test("isImeComposing: 組字中 Enter/Esc 不送出", () => {
  assert.equal(isImeComposing({ isComposing: true, keyCode: 13 }), true);
  assert.equal(isImeComposing({ isComposing: false, keyCode: 229 }), true);
  assert.equal(isImeComposing({ keyCode: 229 }), true);
});

test("isImeComposing: 組字結束後正常送出", () => {
  assert.equal(isImeComposing({ isComposing: false, keyCode: 13 }), false);
  assert.equal(isImeComposing({ isComposing: false, keyCode: 27 }), false);
  assert.equal(isImeComposing({}), false);
});
