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
