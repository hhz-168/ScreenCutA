<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { api, type VideoInfo } from "$lib/api";
  import { fmtTime, clamp, validateTrimParams } from "$lib/util";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import { Scissors, ImageDown, FolderOpen, Play } from "@lucide/svelte";

  let {
    videoPath = null,
    active = true,
    onToast,
    onOpenVideo,
    onGrabFrame,
    onDirtyChange,
  }: {
    videoPath?: string | null;
    active?: boolean;
    onToast: (msg: string, isError?: boolean) => void;
    onOpenVideo?: (path: string) => void;
    onGrabFrame?: (imagePath: string) => void;
    onDirtyChange?: (dirty: boolean) => void;
  } = $props();

  let videoEl = $state<HTMLVideoElement | undefined>(undefined);
  let info = $state<VideoInfo | null>(null);
  let duration = $state(0);
  let current = $state(0);
  let start = $state(0);
  let end = $state(0);
  let gifWidth = $state(640);
  let gifFps = $state(12);
  let busy = $state(false);
  let previewError = $state(false);
  let previewUntil: number | null = null;
  let endTouched = false;
  let cancelled = false;
  // duration 競寫：probe（ffprobe）與 <video> metadata 兩來源，
  // 以 probe 為準（webm 等 metadata 可能 Infinity），metadata 只補 probe 缺失時。
  let probeDuration = 0;
  let metadataDuration = 0;

  const ext = $derived(videoPath?.split(".").pop()?.toLowerCase() ?? "");
  // 瀏覽器/WebView 無法預覽的容器：不餵 src，顯示提示，裁切/GIF/擷取照常可用
  const previewUnsupportedExt = $derived(["mkv", "avi", "wmv", "flv"].includes(ext));
  const src = $derived(
    videoPath && !previewUnsupportedExt ? convertFileSrc(videoPath) : "",
  );

  // 未匯出剪輯點 = dirty（完成事件不強制打斷、開啟新影片前確認用）
  let exportedSig = $state("");
  const trimSig = $derived(`${start}|${end}|${gifWidth}|${gifFps}`);
  const dirty = $derived(
    !!videoPath &&
      trimSig !== exportedSig &&
      (start > 0.001 ||
        (duration > 0 && end > 0 && end < duration - 0.001) ||
        gifWidth !== 640 ||
        gifFps !== 12),
  );
  $effect(() => {
    onDirtyChange?.(dirty);
  });

  // keep-alive 切走時暫停播放（不遺失剪輯點，但不背景續播）
  $effect(() => {
    if (!active) {
      previewUntil = null;
      videoEl?.pause();
    }
  });

  function applyDuration() {
    const next = probeDuration > 0 ? probeDuration : metadataDuration;
    if (!(next > 0) || !Number.isFinite(next)) return;
    const wasAutoEnd = !endTouched && (end === 0 || end === duration);
    duration = next;
    if (wasAutoEnd) end = next;
    else if (end > next) end = next;
    if (start > next) start = next;
  }

  onMount(async () => {
    if (videoPath) {
      try {
        const probed = await api.probeVideo(videoPath);
        if (cancelled) return;
        info = probed;
        probeDuration = probed.durationSecs;
        applyDuration();
      } catch {
        /* metadata from <video> will fill in */
      }
    }
  });

  onDestroy(() => {
    cancelled = true;
    previewUntil = null;
    try {
      videoEl?.pause();
    } catch {
      /* ignore */
    }
    onDirtyChange?.(false);
  });

  function onLoadedMetadata() {
    if (videoEl && Number.isFinite(videoEl.duration) && videoEl.duration > 0) {
      metadataDuration = videoEl.duration;
      applyDuration();
    }
  }

  function onTimeUpdate() {
    current = videoEl?.currentTime ?? 0;
    if (previewUntil !== null && current >= previewUntil) {
      previewUntil = null;
      videoEl?.pause();
    }
  }

  function clearPreview() {
    previewUntil = null;
  }

  function seek(v: number) {
    clearPreview();
    if (videoEl) videoEl.currentTime = clamp(v, 0, duration > 0 ? duration : Number.MAX_SAFE_INTEGER);
  }

  function previewSegment() {
    if (!videoEl) return;
    const check = validateTrimParams({ start, end, gifWidth, gifFps }, duration);
    if (!check.ok) {
      onToast($t.trim.invalidRange, true);
      return;
    }
    videoEl.currentTime = check.value.start;
    previewUntil = check.value.end;
    videoEl.play().catch(() => {
      previewUntil = null;
      onToast($t.trim.previewUnsupported, true);
    });
  }

  async function run(fn: (v: { start: number; end: number; gifWidth: number; gifFps: number }) => Promise<string>) {
    const check = validateTrimParams({ start, end, gifWidth, gifFps }, duration);
    if (!check.ok) {
      onToast($t.trim[check.errorKey ?? "invalidRange"], true);
      return;
    }
    // 夾回合法值顯示給使用者（例如 GIF 寬度超上限）
    start = check.value.start;
    end = check.value.end;
    endTouched = true;
    gifWidth = check.value.gifWidth;
    gifFps = check.value.gifFps;
    busy = true;
    try {
      const path = await fn(check.value);
      exportedSig = trimSig;
      onToast(fmt($t.trim.exported, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function pickVideo() {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "Videos", extensions: ["mp4", "mov", "mkv", "webm"] }],
      });
      if (typeof selected === "string") onOpenVideo?.(selected);
    } catch (e) {
      onToast(String(e), true);
    }
  }

  async function grabFrame() {
    if (!videoPath) return;
    busy = true;
    try {
      const at = clamp(current, 0, duration > 0 ? duration : Number.MAX_SAFE_INTEGER);
      const result = await api.extractFrame(videoPath, at);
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
    <button onclick={pickVideo} aria-label={$t.trim.openVideo}><FolderOpen size={16} />{$t.trim.openVideo}</button>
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
    {#if previewUnsupportedExt}
      <div class="banner warn" role="status">{$t.trim.mkvUnsupported}</div>
    {:else if previewError}
      <div class="banner warn" role="status">{$t.trim.previewUnsupported}</div>
    {/if}
    {#if !previewUnsupportedExt}
      <video
        bind:this={videoEl}
        {src}
        controls
        aria-label={$t.trim.openVideo}
        onloadedmetadata={onLoadedMetadata}
        ontimeupdate={onTimeUpdate}
        onpause={clearPreview}
        onended={clearPreview}
        onerror={() => (previewError = true)}
      >
        <track kind="captions" />
      </video>
    {/if}

    <div class="card controls">
      <div class="row">
        <label>
          {$t.trim.start}
          <input type="number" min="0" max={duration} step="0.1" bind:value={start} onchange={() => seek(start)} aria-label={$t.trim.start} />
          <span class="muted small">{fmtTime(start)}</span>
        </label>
        <input class="range" type="range" min="0" max={duration || 0} step="0.05" bind:value={start} oninput={() => seek(start)} aria-label={$t.trim.start} />
        <button class="ghost small" onclick={() => (start = current)} aria-label={$t.trim.setStart}>{$t.trim.setStart}</button>
      </div>
      <div class="row">
        <label>
          {$t.trim.end}
          <input
            type="number"
            min="0"
            max={duration}
            step="0.1"
            bind:value={end}
            onchange={() => {
              endTouched = true;
              seek(end);
            }}
            aria-label={$t.trim.end}
          />
          <span class="muted small">{fmtTime(end)}</span>
        </label>
        <input
          class="range"
          type="range"
          min="0"
          max={duration || 0}
          step="0.05"
          bind:value={end}
          oninput={() => {
            endTouched = true;
            seek(end);
          }}
          aria-label={$t.trim.end}
        />
        <button
          class="ghost small"
          onclick={() => {
            end = current;
            endTouched = true;
          }}
          aria-label={$t.trim.setEnd}>{$t.trim.setEnd}</button
        >
      </div>
      <div class="row muted small">
        {$t.trim.duration}: {fmtTime(Math.max(0, end - start))} / {fmtTime(duration)}
        <span class="spacer"></span>
        <button onclick={previewSegment} disabled={previewUnsupportedExt} aria-label={$t.trim.playSegment}><Play size={15} />{$t.trim.playSegment}</button>
      </div>
      <div class="row wrap">
        <button class="primary" disabled={busy} onclick={() => run((v) => api.trimVideo(videoPath!, v.start, v.end, false))} aria-label={$t.trim.trimCopy}>
          <Scissors size={16} />{$t.trim.trimCopy}
        </button>
        <button disabled={busy} onclick={() => run((v) => api.trimVideo(videoPath!, v.start, v.end, true))} aria-label={$t.trim.trimReencode}>
          <Scissors size={16} />{$t.trim.trimReencode}
        </button>
        <label class="inline">
          {$t.trim.gifWidth}
          <input type="number" min="160" max="1920" step="20" bind:value={gifWidth} style="width:80px" aria-label={$t.trim.gifWidth} />
        </label>
        <label class="inline">
          {$t.trim.gifFps}
          <input type="number" min="1" max="30" step="1" bind:value={gifFps} style="width:64px" aria-label={$t.trim.gifFps} />
        </label>
        <button disabled={busy} onclick={() => run((v) => api.exportGif(videoPath!, v.start, v.end, v.gifWidth, v.gifFps))} aria-label={$t.trim.gif}>
          {$t.trim.gif}
        </button>
        <span class="spacer"></span>
        <button disabled={busy} onclick={grabFrame} aria-label={$t.trim.grabFrame}>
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
