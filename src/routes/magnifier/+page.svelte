<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";

  let src = $state("");

  onMount(() => {
    let cleanup: (() => void) | undefined;
    listen<string>("magnifier-frame", (e) => {
      src = `data:image/png;base64,${e.payload}`;
    }).then((un) => (cleanup = un));
    return () => cleanup?.();
  });
</script>

<div class="lens">
  {#if src}
    <img {src} alt="" draggable="false" />
  {/if}
  <div class="center-dot"></div>
</div>

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent !important;
    overflow: hidden;
  }
  .lens {
    position: fixed;
    inset: 0;
    border-radius: 50%;
    overflow: hidden;
    border: 4px solid #ffffff;
    outline: 3px solid rgba(24, 27, 34, 0.9);
    box-sizing: border-box;
    background: rgba(24, 27, 34, 0.85);
  }
  .lens img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    image-rendering: auto;
  }
  .center-dot {
    position: absolute;
    left: 50%;
    top: 50%;
    width: 6px;
    height: 6px;
    margin: -3px 0 0 -3px;
    border-radius: 50%;
    background: #e11d48;
  }
</style>
