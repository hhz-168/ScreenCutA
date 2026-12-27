// 自動存檔共用邏輯（純函式，可單元測試）：
// - 序列化佇列：autosave 一次只跑一個，舊的慢寫入不會蓋掉新的（S1-4）。
// - 錯誤分類：只有「截圖目錄外」才永久停用，其餘保留 dirty 重試（S1-1）。
// - 影片專案存檔條件：以 sig 是否不同為準，改回未編輯也要存回，
//   舊專案不會復活；但從未存過且未編輯不建檔（S1-3）。

/** 後端 write_sidecar 對截圖目錄外圖片的固定錯誤訊息（lib.rs）。 */
export const OUTSIDE_SCREENSHOT_DIR_ERROR = "只能為截圖目錄內的圖片儲存標註";

/** 是否為「目錄外不自動存」的永久性錯誤（重試也不會成功）。 */
export function isOutsideScreenshotDirError(error: unknown): boolean {
  return String(error).includes(OUTSIDE_SCREENSHOT_DIR_ERROR);
}

export interface SerialQueue {
  /** 把工作排進佇列依序執行；前一個失敗不擋後一個。回傳該工作的結果。 */
  run<T>(task: () => Promise<T>): Promise<T>;
}

/**
 * Promise chain 序列化：同時多次呼叫 run，task 依呼叫順序逐一執行，
 * 不會並行寫檔。task 應在執行當下讀最新狀態組內容（而非呼叫當下快照），
 * 這樣排隊期間的新編輯會被後面的 task 一併寫入，不會被舊內容覆蓋。
 */
export function createSerialQueue(): SerialQueue {
  let chain: Promise<unknown> = Promise.resolve();
  return {
    run<T>(task: () => Promise<T>): Promise<T> {
      const result = chain.then(task, task);
      // chain 本身吞掉錯誤，避免未處理 rejection 且不擋後續工作；
      // 錯誤仍由 result 回傳給呼叫端處理。
      chain = result.then(
        () => undefined,
        () => undefined,
      );
      return result;
    },
  };
}

export interface VideoProjectSaveState {
  /** 目前編輯狀態簽名。 */
  sig: string;
  /** 最後一次成功存檔（或載入時）的簽名。 */
  savedSig: string;
  /** 目前是否有實質編輯（段切割/標註）。 */
  isEdited: boolean;
  /** 磁碟上已有專案檔（載入時存在，或本次已成功存過一次）。 */
  hasSavedProject: boolean;
}

/**
 * 影片專案是否需要自動存檔（同時即 dirty 判定）：
 * sig 與已存不同，且（有編輯或已有專案檔）才存。
 * - 改回未編輯：hasSavedProject=true、sig 不同 → 存回未編輯狀態，舊專案不復活。
 * - 從未編輯、無專案：不建檔（初始化 duration/段造成的 sig 漂移也不存）。
 */
export function shouldSaveVideoProject(state: VideoProjectSaveState): boolean {
  if (state.sig === state.savedSig) return false;
  return state.isEdited || state.hasSavedProject;
}
