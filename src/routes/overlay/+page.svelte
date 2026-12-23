<script lang="ts">
  import { onMount } from "svelte";
  import { api, type PendingRegion } from "$lib/api";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { t } from "$lib/i18n";

  let pending = $state<PendingRegion | null>(null);
  let dragging = $state(false);
  let startX = $state(0);
  let startY = $state(0);
  let curX = $state(0);
  let curY = $state(0);

  const rect = $derived({
    x: Math.min(startX, curX),
    y: Math.min(startY, curY),
    width: Math.abs(curX - startX),
    height: Math.abs(curY - startY),
  });

  onMount(() => {
    api.getPendingRegion().then((p) => (pending = p));
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") api.cancelRegionSelect();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  function onPointerDown(e: PointerEvent) {
    dragging = true;
    startX = curX = e.clientX;
    startY = curY = e.clientY;
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
  }

  function onPointerMove(e: PointerEvent) {
    if (!dragging) return;
    curX = e.clientX;
    curY = e.clientY;
  }

  async function onPointerUp() {
    if (!dragging) return;
    dragging = false;
    if (rect.width < 4 || rect.height < 4) {
      await api.cancelRegionSelect();
      return;
    }
    await api.finishRegionSelect({ ...rect });
  }
</script>

<div
  class="overlay"
  role="presentation"
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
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
  <div class="hint">{$t.overlay.hint}</div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    cursor: crosshair;
    user-select: none;
    overflow: hidden;
    background: transparent;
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
