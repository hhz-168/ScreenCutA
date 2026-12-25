<script lang="ts">
  import { onMount } from "svelte";
  import { api, type RecordSessionInfo } from "$lib/api";
  import { listen } from "@tauri-apps/api/event";

  let session = $state<RecordSessionInfo | null>(null);
  // Linux 無 compositor 降級：本頁被載入四條不透明細邊框視窗（寬或高 ≤6px），
  // 整面塗紅即邊框，不畫 session 矩形。
  let isStrip = $state(false);

  onMount(() => {
    isStrip = window.innerWidth <= 6 || window.innerHeight <= 6;
    let cleanup: (() => void) | undefined;
    api.getRecordSession().then((s) => (session = s)).catch(() => {});
    listen<RecordSessionInfo>("record-session", (e) => (session = e.payload)).then(
      (un) => (cleanup = un),
    );
    return () => cleanup?.();
  });

  // 邊框畫在錄製區域外側 3px，配合 content_protected 不入鏡；
  // 全螢幕則貼螢幕內緣細框。
  const rect = $derived.by(() => {
    if (!session) return null;
    if (session.region) {
      const r = session.region;
      return {
        left: Math.max(0, r.x - 3),
        top: Math.max(0, r.y - 3),
        width: r.width + 6,
        height: r.height + 6,
      };
    }
    return {
      left: 2,
      top: 2,
      width: Math.max(0, session.monitorWidth - 4),
      height: Math.max(0, session.monitorHeight - 4),
    };
  });
</script>

{#if isStrip}
  <div class="strip"></div>
{:else if rect && session}
  <div
    class={["frame", session.phase]}
    style="left:{rect.left}px;top:{rect.top}px;width:{rect.width}px;height:{rect.height}px"
  ></div>
{/if}

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent !important;
    overflow: hidden;
  }
  .strip {
    position: fixed;
    inset: 0;
    background: #e53935;
  }
  .frame {
    position: fixed;
    border: 2px dashed rgba(229, 57, 53, 0.95);
    border-radius: 4px;
    pointer-events: none;
    box-sizing: border-box;
  }
  .frame.recording {
    border-style: solid;
    animation: pulse 1.6s ease-in-out infinite;
  }
  @keyframes pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.45;
    }
  }
</style>
