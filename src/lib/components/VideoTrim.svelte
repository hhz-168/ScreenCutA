<script lang="ts">
  import { onMount } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { api, type VideoInfo } from "$lib/api";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import { Scissors, ImageDown, FolderOpen, Play } from "@lucide/svelte";

  let {
    videoPath = null,
    onToast,
    onOpenVideo,
    onGrabFrame,
  }: {
    videoPath?: string | null;
    onToast: (msg: string, isError?: boolean) => void;
    onOpenVideo?: (path: string) => void;
    onGrabFrame?: (imagePath: string) => void;
  } = $props();

  let videoEl: HTMLVideoElement;
  let info = $state<VideoInfo | null>(null);
  let duration = $state(0);
  let current = $state(0);
  let start = $state(0);
  let end = $state(0);
  let gifWidth = $state(640);
  let gifFps = $state(12);
  let busy = $state(false);
  let previewUntil: number | null = null;

  const src = $derived(videoPath ? convertFileSrc(videoPath) : "");

  function fmtTime(s: number): string {
    if (!isFinite(s) || s < 0) s = 0;
    const m = Math.floor(s / 60);
    const sec = s - m * 60;
    return `${m}:${sec.toFixed(1).padStart(4, "0")}`;
  }

  onMount(async () => {
    if (videoPath) {
      try {
        info = await api.probeVideo(videoPath);
        duration = info.durationSecs;
        end = duration;
      } catch {
        /* metadata from <video> will fill in */
      }
    }
  });

  function onLoadedMetadata() {
    if (videoEl && isFinite(videoEl.duration)) {
      duration = videoEl.duration;
      if (end === 0 || end > duration) end = duration;
    }
  }

  function onTimeUpdate() {
    current = videoEl?.currentTime ?? 0;
    if (previewUntil !== null && current >= previewUntil) {
      videoEl.pause();
      previewUntil = null;
    }
  }

  function seek(v: number) {
    if (videoEl) videoEl.currentTime = v;
  }

  function previewSegment() {
    if (!videoEl) return;
    videoEl.currentTime = start;
    previewUntil = end;
    videoEl.play();
  }

  async function run(fn: () => Promise<string>) {
    busy = true;
    try {
      const path = await fn();
      onToast(fmt($t.trim.exported, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function pickVideo() {
    const selected = await open({
      multiple: false,
      filters: [{ name: "Videos", extensions: ["mp4", "mov", "mkv", "webm"] }],
    });
    if (typeof selected === "string") onOpenVideo?.(selected);
  }

  async function grabFrame() {
    if (!videoPath) return;
    busy = true;
    try {
      const result = await api.extractFrame(videoPath, current);
      onGrabFrame?.(result.path);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }
</script>

<div class="trim-wrap">
  <div class="toolbar">
    <button onclick={pickVideo}><FolderOpen size={16} />{$t.trim.openVideo}</button>
    {#if videoPath}
      <span class="muted small path">{videoPath}</span>
      {#if info}
        <span class="muted small">{info.width}×{info.height} · {fmtTime(info.durationSecs)}{info.codec ? ` · ${info.codec}` : ""}</span>
      {/if}
    {/if}
  </div>

  {#if !videoPath}
    <div class="empty card"><p>{$t.trim.empty}</p></div>
  {:else}
    <video
      bind:this={videoEl}
      {src}
      controls
      onloadedmetadata={onLoadedMetadata}
      ontimeupdate={onTimeUpdate}
    ></video>

    <div class="card controls">
      <div class="row">
        <label>
          {$t.trim.start}
          <input type="number" min="0" max={duration} step="0.1" bind:value={start} onchange={() => seek(start)} />
          <span class="muted small">{fmtTime(start)}</span>
        </label>
        <input class="range" type="range" min="0" max={duration || 0} step="0.05" bind:value={start} oninput={() => seek(start)} />
        <button class="ghost small" onclick={() => (start = current)}>{$t.trim.setStart}</button>
      </div>
      <div class="row">
        <label>
          {$t.trim.end}
          <input type="number" min="0" max={duration} step="0.1" bind:value={end} onchange={() => seek(end)} />
          <span class="muted small">{fmtTime(end)}</span>
        </label>
        <input class="range" type="range" min="0" max={duration || 0} step="0.05" bind:value={end} oninput={() => seek(end)} />
        <button class="ghost small" onclick={() => (end = current)}>{$t.trim.setEnd}</button>
      </div>
      <div class="row muted small">
        {$t.trim.duration}: {fmtTime(Math.max(0, end - start))} / {fmtTime(duration)}
        <span class="spacer"></span>
        <button onclick={previewSegment}><Play size={15} />{$t.trim.playSegment}</button>
      </div>
      <div class="row wrap">
        <button class="primary" disabled={busy || end <= start} onclick={() => run(() => api.trimVideo(videoPath!, start, end, false))}>
          <Scissors size={16} />{$t.trim.trimCopy}
        </button>
        <button disabled={busy || end <= start} onclick={() => run(() => api.trimVideo(videoPath!, start, end, true))}>
          <Scissors size={16} />{$t.trim.trimReencode}
        </button>
        <label class="inline">
          {$t.trim.gifWidth}
          <input type="number" min="160" max="1920" step="20" bind:value={gifWidth} style="width:80px" />
        </label>
        <label class="inline">
          {$t.trim.gifFps}
          <input type="number" min="1" max="30" step="1" bind:value={gifFps} style="width:64px" />
        </label>
        <button disabled={busy || end <= start} onclick={() => run(() => api.exportGif(videoPath!, start, end, gifWidth, gifFps))}>
          {$t.trim.gif}
        </button>
        <span class="spacer"></span>
        <button disabled={busy} onclick={grabFrame}>
          <ImageDown size={16} />{$t.trim.grabFrame} ({fmtTime(current)})
        </button>
      </div>
    </div>
  {/if}
</div>

<style>
  .trim-wrap { display: flex; flex-direction: column; gap: 12px; }
  .toolbar { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .path { word-break: break-all; }
  video {
    width: 100%;
    max-height: 52vh;
    background: #000;
    border-radius: var(--radius);
  }
  .empty { text-align: center; padding: 48px 24px; }
  .controls { display: flex; flex-direction: column; gap: 12px; }
  .row { display: flex; gap: 12px; align-items: center; }
  .row.wrap { flex-wrap: wrap; }
  .row label { display: flex; gap: 8px; align-items: center; white-space: nowrap; }
  .row label input[type="number"] { width: 84px; }
  .range { flex: 1; accent-color: var(--accent); }
  .spacer { flex: 1; }
  .inline { display: flex; gap: 6px; align-items: center; }
</style>
