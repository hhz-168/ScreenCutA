<script lang="ts">
  import { onMount } from "svelte";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { api, type HistoryItem } from "$lib/api";
  import { Image as ImageIcon, PenLine, Video } from "@lucide/svelte";

  // 歷史/分頁縮圖：IntersectionObserver 進入可見範圍（rootMargin 200px，
  // 橫向分頁列與縱向虛擬列表都適用）才載入，避免 3000 筆同時解碼。
  // 順序：既有快取 thumbPath → api.getThumbnail 產生 → 原圖（image/gif）→ 佔位。
  // scene 不呼叫縮圖 API，直接佔位。已載入後離開視窗不卸載（虛擬列表卸載 DOM 即釋放）。
  let {
    item,
    alt,
    class: className = "",
  }: {
    item: HistoryItem;
    alt?: string;
    class?: string;
  } = $props();

  type Stage = "idle" | "thumb" | "generated" | "original" | "placeholder";
  let rootEl: HTMLDivElement | undefined = $state();
  let src = $state<string | null>(null);
  let stage: Stage = "idle";
  let visible = false;
  let loadedForPath = "";

  const altText = $derived(alt ?? item.name);

  function toSrc(value: string): string {
    // getThumbnail 契約回傳路徑；若後端改回 data URL 也能直接用。
    return value.startsWith("data:") ? value : convertFileSrc(value);
  }

  function fallbackToOriginalOrPlaceholder() {
    if (item.kind === "image" || item.kind === "gif") {
      stage = "original";
      src = convertFileSrc(item.path);
    } else {
      stage = "placeholder";
      src = null;
    }
  }

  async function loadGenerated() {
    stage = "generated";
    try {
      const generated = await api.getThumbnail(item.path);
      if (loadedForPath !== item.path) return; // 元件已被重用給別的 item
      if (generated) {
        src = toSrc(generated);
      } else {
        fallbackToOriginalOrPlaceholder();
      }
    } catch {
      if (loadedForPath === item.path) fallbackToOriginalOrPlaceholder();
    }
  }

  function startLoad() {
    if (stage !== "idle") return;
    loadedForPath = item.path;
    if (item.kind === "scene") {
      stage = "placeholder";
      return;
    }
    const cached = item.thumbPath ?? item.thumb_path;
    if (cached) {
      stage = "thumb";
      src = convertFileSrc(cached);
    } else {
      void loadGenerated();
    }
  }

  function onImgError() {
    // 快取縮圖壞掉先試重新產生；產生的縮圖壞掉再 fallback 原圖/佔位。
    if (stage === "thumb") {
      src = null;
      void loadGenerated();
    } else if (stage === "generated") {
      fallbackToOriginalOrPlaceholder();
    } else {
      stage = "placeholder";
      src = null;
    }
  }

  // 虛擬列表 keyed each 下通常不重用；若 item 換了就重置並（已可見時）重載。
  $effect(() => {
    const path = item.path;
    if (loadedForPath && loadedForPath !== path) {
      stage = "idle";
      src = null;
      loadedForPath = "";
      if (visible) startLoad();
    }
  });

  onMount(() => {
    if (!rootEl || typeof IntersectionObserver === "undefined") {
      visible = true;
      startLoad();
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          visible = true;
          startLoad();
          observer.disconnect();
        }
      },
      { rootMargin: "200px" },
    );
    observer.observe(rootEl);
    return () => observer.disconnect();
  });
</script>

<div class={["lazy-thumb", className]} bind:this={rootEl}>
  {#if src}
    <img {src} alt={altText} loading="lazy" draggable="false" onerror={onImgError} />
  {:else}
    <div class="lazy-thumb-placeholder" aria-hidden="true">
      {#if item.kind === "video"}
        <Video size={30} />
      {:else if item.kind === "scene"}
        <PenLine size={30} />
      {:else}
        <ImageIcon size={30} />
      {/if}
    </div>
  {/if}
</div>

<style>
  .lazy-thumb {
    overflow: hidden;
    background: var(--surface-2);
    flex-shrink: 0;
  }
  .lazy-thumb img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .lazy-thumb-placeholder {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--muted);
    background: var(--surface-2);
  }
</style>
