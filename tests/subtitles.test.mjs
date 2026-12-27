import { test } from "node:test";
import assert from "node:assert/strict";
import {
  normalizeSubtitleSegments, wrapSubtitleText, segmentsToSubtitleAnns,
  formatSrtTime, buildSrt,
} from "../src/lib/subtitles.ts";
import { makeVideoAnn } from "../src/lib/video-annotations.ts";

test("段落正規化：排序、去空、夾長度、重疊收邊、短段補長", () => {
  const segs = normalizeSubtitleSegments([
    { start: 5, end: 5, text: " 第二句 " },
    { start: 0, end: 6, text: "第一句" },
    { start: 8, end: 9, text: "  " },
    { start: 20, end: 25, text: "超出" },
  ], 10);
  assert.equal(segs.length, 2);
  assert.equal(segs[0].text, "第一句");
  assert.equal(segs[0].end, 5); // 重疊收至後段 start
  assert.equal(segs[1].text, "第二句");
  assert.ok(Math.abs(segs[1].end - 5.4) < 1e-9);
});

test("折行：短句不折、長中文折 2 行、超長截斷加刪節號", () => {
  assert.equal(wrapSubtitleText("你好", 500, 48), "你好");
  const long = "這是一句很長很長的中文測試字幕用來驗證折行行為是否正確";
  const wrapped = wrapSubtitleText(long, 48 * 10, 48, 2);
  const lines = wrapped.split("\n");
  assert.ok(lines.length <= 2);
  assert.ok(wrapped.endsWith("…")); // 塞不下明示省略
  const en = wrapSubtitleText("hello world this is a long subtitle line", 200, 40, 2);
  assert.ok(en.split("\n").length <= 2);
  assert.ok(!en.split("\n")[0].endsWith(" "));
});

test("段落轉字幕標註：底部置中、auto、時間保留、fade 關", () => {
  const anns = segmentsToSubtitleAnns([
    { start: 1, end: 3.5, text: "大家好" },
    { start: 4, end: 6, text: "歡迎收看" },
  ], 1920, 1080, 60);
  assert.equal(anns.length, 2);
  const a = anns[0];
  assert.equal(a.kind, "subtitle");
  assert.equal(a.auto, true);
  assert.equal(a.fade, false);
  assert.equal(a.start, 1);
  assert.equal(a.end, 3.5);
  assert.equal(a.text, "大家好");
  assert.ok(Math.abs(a.x - 96) < 1e-9); // 5%W
  assert.ok(Math.abs(a.width - 1728) < 1e-9); // 90%W
  assert.ok(a.y + a.height < 1080); // 底部留邊
  assert.ok(a.y > 1080 * 0.8);
  assert.equal(a.keyframes.length, 1);
});

test("SRT 產生：只收字幕、排序、CRLF+BOM、時間格式", () => {
  assert.equal(formatSrtTime(0), "00:00:00,000");
  assert.equal(formatSrtTime(3661.25), "01:01:01,250");
  const sub2 = { ...makeVideoAnn("subtitle", 4, 60, { text: "第二句" }), end: 6 };
  const sub1 = { ...makeVideoAnn("subtitle", 1, 60, { text: "第一句" }), end: 3.5 };
  const rect = makeVideoAnn("rect", 0, 60, {});
  const srt = buildSrt([sub2, rect, sub1]);
  assert.ok(srt.startsWith("\uFEFF1\r\n00:00:01,000 --> 00:00:03,500\r\n第一句\r\n"));
  assert.ok(srt.includes("2\r\n00:00:04,000 --> 00:00:06,000\r\n第二句\r\n"));
  assert.equal(buildSrt([rect]), "\uFEFF");
});
