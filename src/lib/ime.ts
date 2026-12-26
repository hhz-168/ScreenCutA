// IME 組字判斷：中文輸入法組字中的 Enter/Esc 是選字/取消組字，不是送出/取消。
// keyCode 229 是部分瀏覽器/輸入法在組字期間送出的相容值，一併擋下。
export function isImeComposing(e: { isComposing?: boolean; keyCode?: number }): boolean {
  return e.isComposing === true || e.keyCode === 229;
}
