<script lang="ts">
  import { onMount } from "svelte";
  import { api, type PendingRegion } from "$lib/api";
  import { clampPoint, rectFromPoints } from "$lib/util";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { t } from "$lib/i18n";

  let pending = $state<PendingRegion | null>(null);
  let dragging = $state(false);
  let startX = $state(0);
  let startY = $state(0);
  let curX = $state(0);
  let curY = $state(0);
  // 競態防護：Esc 取消 / 已送出 finish 後，放開滑鼠不得再送 finish；
  // 同一時間只送一次 cancel/finish 給後端。
  let settled = false;
  let activePointerId: number | null = null;

  const rect = $derived(rectFromPoints(startX, startY, curX, curY));

  function clamped(e: PointerEvent): { x: number; y: number } {
    return clampPoint(e.clientX, e.clientY, window.innerWidth, window.innerHeight);
  }

  async function cancelOnce() {
    if (settled) return;
    settled = true;
    dragging = false;
    activePointerId = null;
    try {
      await api.cancelRegionSelect();
    } catch {
      /* 後端可能已關閉 overlay，忽略 */
    }
  }

  onMount(() => {
    api
      .getPendingRegion()
      .then((p) => (pending = p))
      .catch(() => {
        /* 取不到凍結畫面仍可選取（透明底），finish 由後端判斷 */
      });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void cancelOnce();
    };
    const onBlur = () => {
      // 視窗失焦（Alt+Tab 等）視同取消，避免拖曳狀態卡住
      if (dragging) void cancelOnce();
    };
    const onFocus = () => {
      // 後端若重用 overlay 視窗（hide/show 不重載頁面），重新顯示時 reset 並重抓凍結畫面
      if (settled && !dragging) {
        settled = false;
        api
          .getPendingRegion()
          .then((p) => (pending = p))
          .catch(() => {});
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", onBlur);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("focus", onFocus);
    };
  });

  function onPointerDown(e: PointerEvent) {
    if (settled || dragging) return;
    if (e.button !== 0) return; // 右鍵/中鍵不選取
    const p = clamped(e);
    dragging = true;
    activePointerId = e.pointerId;
    startX = curX = p.x;
    startY = curY = p.y;
    try {
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  }

  function onPointerMove(e: PointerEvent) {
    if (!dragging || settled || e.pointerId !== activePointerId) return;
    const p = clamped(e);
    curX = p.x;
    curY = p.y;
  }

  async function onPointerUp(e: PointerEvent) {
    if (!dragging || settled || e.pointerId !== activePointerId) return;
    const p = clamped(e);
    curX = p.x;
    curY = p.y;
    dragging = false;
    activePointerId = null;
    const finalRect = rectFromPoints(startX, startY, curX, curY);
    if (finalRect.width < 4 || finalRect.height < 4) {
      await cancelOnce();
      return;
    }
    settled = true;
    try {
      await api.finishRegionSelect({ ...finalRect });
    } catch {
      // finish 失敗：嘗試取消，讓後端恢復主視窗，不卡在 overlay
      settled = false;
      await cancelOnce();
    }
  }

  function onPointerCancel(e: PointerEvent) {
    if (e.pointerId !== activePointerId) return;
    void cancelOnce();
  }

  function onContextMenu(e: Event) {
    e.preventDefault();
  }
</script>

<div
  class="overlay"
  role="presentation"
  aria-label={$t.overlay.hint}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
  onpointercancel={onPointerCancel}
  oncontextmenu={onContextMenu}
>
  {#if pending}
    <img class="frozen" src={convertFileSrc(pending.imagePath)} alt="" draggable="false" />
  {/if}
  {#if !dragging}<div class="dim"></div>{/if}
  {#if dragging || rect.width > 0}
    <div
      class="selection"
      style="left:{rect.x}px;top:{rect.y}px;width:{rect.width}px;height:{rect.height}px"
    >
      <span class="size-label">
        {Math.round(rect.width * (pending?.scaleFactor ?? 1))} × {Math.round(
          rect.height * (pending?.scaleFactor ?? 1),
        )}
      </span>
    </div>
  {/if}
  <div class="hint" role="status">{$t.overlay.hint}</div>
</div>

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent !important;
    overflow: hidden;
  }
  .overlay {
    position: fixed;
    inset: 0;
    cursor: crosshair;
    user-select: none;
    overflow: hidden;
    background: transparent;
    touch-action: none;
  }
  .frozen {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: fill;
    pointer-events: none;
  }
  .dim {
    position: absolute;
    inset: 0;
    background: rgba(0, 0, 0, 0.35);
    pointer-events: none;
  }
  .selection {
    position: absolute;
    border: 2px solid #818cf8;
    box-shadow: 0 0 0 9999px rgba(0, 0, 0, 0.35);
    background: transparent;
    pointer-events: none;
  }
  .size-label {
    position: absolute;
    top: -26px;
    left: 0;
    background: #1c1e24;
    color: #fff;
    font-size: 12px;
    padding: 2px 8px;
    border-radius: 6px;
    white-space: nowrap;
  }
  .hint {
    position: absolute;
    bottom: 24px;
    left: 50%;
    transform: translateX(-50%);
    background: rgba(28, 30, 36, 0.85);
    color: #fff;
    padding: 8px 16px;
    border-radius: 999px;
    font-size: 13px;
    pointer-events: none;
  }
</style>
