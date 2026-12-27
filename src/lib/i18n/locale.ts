// 介面語言正規化（純函式，可單元測試）：
// 後端 settings.language 只保證是字串（手改設定檔/舊版可能出現未知值），
// 前端套用前一律過這裡，未知值回 zh-TW，不讓 dicts[locale] 變 undefined。
export type Locale = "zh-TW" | "en";

export function normalizeLocale(value: unknown): Locale {
  return value === "en" ? "en" : "zh-TW";
}
