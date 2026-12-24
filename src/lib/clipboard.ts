// App 內部剪貼簿（跨編輯器分頁共享）：複製物件整包 payload。
// 同時把渲染 PNG 寫入系統剪貼簿供外部 app 貼圖，並記下系統剪貼簿
// 圖片指紋（後端 RGBA hash）；貼上時指紋不同 = 外部內容已取代，
// 改貼系統剪貼簿圖片，避免貼到舊物件。限制：外部複製與原圖像素
// 完全相同的圖片無法區分（結果等價）；外部複製純文字時 read_image
// 為空，仍會貼內部物件（編輯器不處理文字貼上）。
import type { Annotation, Group } from "$lib/editor-model";

export interface InternalClipboard {
  annotations: Annotation[];
  groups: Group[];
  /** 複製當下系統剪貼簿圖片指紋；寫入失敗時 null。 */
  imageFingerprint: string | null;
  copiedAt: number;
}

let current: InternalClipboard | null = null;

export function setInternalClipboard(payload: InternalClipboard): void {
  current = payload;
}
export function getInternalClipboard(): InternalClipboard | null {
  return current;
}
export function clearInternalClipboard(): void {
  current = null;
}

export type PasteDecision = "package" | "image";
export type CopyDecision = "package" | "image";

/**
 * 統一複製準則（Ctrl+C/工具列「複製」按鈕/右鍵共用，單一按鈕）：
 * - 有選取物件 → 複製物件整包（內部剪貼簿＋渲染 PNG 進系統剪貼簿）；
 * - 沒選取 → 複製整張畫面圖到系統剪貼簿（清內部整包，貼上貼該圖）。
 */
export function decideCopy(selectedCount: number): CopyDecision {
  return selectedCount > 0 ? "package" : "image";
}

/**
 * 統一貼上準則（快捷鍵/按鈕/右鍵/主畫面共用）：
 * - 內部整包存在且系統剪貼簿圖片指紋未被外部內容取代 → 貼物件整包；
 * - 指紋不同（外部複製了新圖）或沒有內部整包 → 貼系統剪貼簿圖片。
 * fingerprint 為 null（系統無圖或讀取失敗）時視為未取代；內部指紋為
 * null（複製的 PNG 寫入/指紋記錄尚未完成或失敗）時也貼整包——使用者
 * 剛在 app 內複製物件，快速 Ctrl+C→Ctrl+V 不能貼到舊系統圖片。
 */
export function decidePaste(
  internal: InternalClipboard | null,
  fingerprint: string | null,
): PasteDecision {
  if (!internal) return "image";
  if (fingerprint !== null && internal.imageFingerprint !== null
    && fingerprint !== internal.imageFingerprint) return "image";
  return "package";
}
