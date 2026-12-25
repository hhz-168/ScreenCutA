<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { api, type VideoInfo } from "$lib/api";
  import {
    fmtTime, clamp, makeSegment, keptDuration, segmentAt, nextKeptTime,
    splitSegmentAt, deleteSegment, setSelectionIn, setSelectionOut,
    estimateExportBytes, estimateGifBytes, fmtBytes,
    GIF_PRESETS, type Segment, type ExportPreset,
  } from "$lib/util";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    Scissors, ImageDown, FolderOpen, Play, Pause, Trash2, Undo2, Repeat,
  } from "@lucide/svelte";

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
  let playing = $state(false);
  let rate = $state(1);
  let loop = $state(false);
  let segments = $state<Segment[]>([]);
  let selectedId = $state<string | null>(null);
  let preset = $state<ExportPreset>("original");
  let gifPresetId = $state("gif-large");
  let gifWidth = $state(640);
  let gifFps = $state(12);
  let busy = $state(false);
  let previewError = $state(false);
  let thumbs = $state<string[]>([]);
  let peaks = $state<number[]>([]);
  let timelineLoading = $state(false);
  let tlWidth = $state(0);
  let waveCanvas = $state<HTMLCanvasElement | undefined>(undefined);
  let undoStack: Segment[][] = [];
  let cancelled = false;
  let rafId = 0;
  // duration 競寫：probe（ffprobe）與 <video> metadata 兩來源，以 probe 為準
  let probeDuration = 0;
  let metadataDuration = 0;
  let segmentsInitFor = 0;

  const ext = $derived(videoPath?.split(".").pop()?.toLowerCase() ?? "");
  const previewUnsupportedExt = $derived(["mkv", "avi", "wmv", "flv"].includes(ext));
  const src = $derived(videoPath && !previewUnsupportedExt ? convertFileSrc(videoPath) : "");
  const kept = $derived(keptDuration(segments));
  const selIn = $derived(segments[0]?.start ?? 0);
  const selOut = $derived(segments[segments.length - 1]?.end ?? duration);
  const frameStep = $derived(info && info.fps > 0 ? 1 / info.fps : 1 / 30);
  const isEdited = $derived(
    segments.length > 1 ||
      (segments.length === 1 &&
        (segments[0].start > 0.001 || (duration > 0 && segments[0].end < duration - 0.001))),
  );
  const mp4Estimate = $derived(
    estimateExportBytes({
      keptSecs: kept,
      preset,
      segmentCount: segments.length,
      sourceBitrateBps: info?.bitrateBps ?? 0,
      width: info?.width ?? 0,
      height: info?.height ?? 0,
      hasAudio: info?.hasAudio ?? false,
    }),
  );
  const gifEstimate = $derived(
    estimateGifBytes({
      keptSecs: kept,
      width: gifWidth,
      fps: gifFps,
      sourceWidth: info?.width ?? 0,
      sourceHeight: info?.height ?? 0,
    }),
  );
  const rulerTicks = $derived.by(() => {
    if (duration <= 0) return [] as { t: number; pct: number }[];
    const steps = [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600];
    const step = steps.find((s) => duration / s <= 12) ?? 600;
    const ticks: { t: number; pct: number }[] = [];
    for (let t = 0; t <= duration + 1e-9; t += step) {
      ticks.push({ t, pct: (t / duration) * 100 });
    }
    return ticks;
  });
  // 刪除空隙（段與段之間 + 選區外）供時間軸遮罩
  const gaps = $derived.by(() => {
    if (duration <= 0 || segments.length === 0) return [] as { start: number; end: number }[];
    const out: { start: number; end: number }[] = [];
    if (segments[0].start > 0) out.push({ start: 0, end: segments[0].start });
    for (let i = 0; i + 1 < segments.length; i++) {
      if (segments[i + 1].start > segments[i].end) {
        out.push({ start: segments[i].end, end: segments[i + 1].start });
      }
    }
    const last = segments[segments.length - 1];
    if (last.end < duration) out.push({ start: last.end, end: duration });
    return out;
  });

  let exportedSig = $state("");
  const editSig = $derived(
    JSON.stringify(segments.map((s) => [s.start, s.end])) + preset + gifWidth + gifFps,
  );
  const dirty = $derived(!!videoPath && isEdited && editSig !== exportedSig);
  $effect(() => {
    onDirtyChange?.(dirty);
  });

  // keep-alive 切走時暫停
  $effect(() => {
    if (!active) videoEl?.pause();
  });

  function pct(t: number): number {
    return duration > 0 ? clamp((t / duration) * 100, 0, 100) : 0;
  }

  function applyDuration() {
    const next = probeDuration > 0 ? probeDuration : metadataDuration;
    if (!(next > 0) || !Number.isFinite(next)) return;
    const prev = duration;
    duration = next;
    if (segments.length === 0) {
      segments = [makeSegment(0, next)];
      selectedId = segments[0].id;
      segmentsInitFor = next;
    } else if (
      segments.length === 1 &&
      segments[0].start === 0 &&
      Math.abs(segments[0].end - segmentsInitFor) < 0.01 &&
      prev !== next
    ) {
      // 未編輯的整段跟著 duration 修正（probe 後到）
      segments = [{ ...segments[0], end: next }];
      segmentsInitFor = next;
    }
  }

  onMount(() => {
    window.addEventListener("keydown", onKey);
    if (videoPath) {
      void (async () => {
        try {
          const probed = await api.probeVideo(videoPath);
          if (cancelled) return;
          info = probed;
          probeDuration = probed.durationSecs;
          applyDuration();
        } catch {
          /* metadata 補 */
        }
      })();
      // 時間軸素材背景產生（縮圖軌+波形，後端快取）；失敗不擋剪輯
      timelineLoading = true;
      api
        .timelineAssets(videoPath, 40)
        .then((assets) => {
          if (cancelled) return;
          thumbs = assets.thumbs;
          peaks = assets.peaks;
        })
        .catch(() => {})
        .finally(() => {
          if (!cancelled) timelineLoading = false;
        });
    }
    return () => window.removeEventListener("keydown", onKey);
  });

  onDestroy(() => {
    cancelled = true;
    cancelAnimationFrame(rafId);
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
    if (videoEl) videoEl.playbackRate = rate;
  }

  function seek(v: number) {
    const target = clamp(v, 0, duration > 0 ? duration : Number.MAX_SAFE_INTEGER);
    current = target;
    if (videoEl) videoEl.currentTime = target;
  }

  // 播放引擎：rAF 追蹤播放頭，跳過刪除空隙、選區結尾循環或停止
  function playLoop() {
    cancelAnimationFrame(rafId);
    const tick = () => {
      if (!videoEl || videoEl.paused) return;
      current = videoEl.currentTime;
      const next = nextKeptTime(segments, current);
      if (next === null) {
        if (loop && segments.length > 0) {
          seek(segments[0].start);
        } else {
          videoEl.pause();
          if (segments.length > 0) seek(segments[segments.length - 1].end);
          return;
        }
      } else if (next > current + 0.04) {
        seek(next);
      }
      rafId = requestAnimationFrame(tick);
    };
    rafId = requestAnimationFrame(tick);
  }

  function togglePlay() {
    if (!videoEl || previewUnsupportedExt) return;
    if (videoEl.paused) {
      // 播放頭在空隙/選區外：從下一個保留點開始
      const next = nextKeptTime(segments, current);
      if (next === null) seek(segments[0]?.start ?? 0);
      else if (next > current + 0.04) seek(next);
      videoEl.playbackRate = rate;
      videoEl.play().catch(() => onToast($t.trim.previewUnsupported, true));
    } else {
      videoEl.pause();
    }
  }

  function pushUndo() {
    undoStack.push(segments.map((s) => ({ ...s, overlays: [...s.overlays] })));
    if (undoStack.length > 50) undoStack.shift();
  }

  function undo() {
    const prev = undoStack.pop();
    if (!prev) return;
    segments = prev;
    if (!segments.some((s) => s.id === selectedId)) selectedId = segments[0]?.id ?? null;
  }

  function doSplit() {
    const next = splitSegmentAt(segments, current);
    if (!next) {
      onToast($t.trim.splitFailed, true);
      return;
    }
    pushUndo();
    segments = next;
    selectedId = segmentAt(segments, current)?.id ?? selectedId;
  }

  function doDelete() {
    if (!selectedId) return;
    const next = deleteSegment(segments, selectedId);
    if (!next) {
      onToast($t.trim.deleteFailed, true);
      return;
    }
    pushUndo();
    segments = next;
    selectedId = segments[0]?.id ?? null;
  }

  function onKey(e: KeyboardEvent) {
    if (!active || !videoPath) return;
    const target = e.target as HTMLElement | null;
    const tag = target?.tagName;
    if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA" || target?.isContentEditable) {
      return;
    }
    const key = e.key;
    if ((e.ctrlKey || e.metaKey) && key.toLowerCase() === "z") {
      e.preventDefault();
      undo();
    } else if (key === " " || key.toLowerCase() === "k") {
      e.preventDefault();
      togglePlay();
    } else if (key.toLowerCase() === "j") {
      seek(current - 5);
    } else if (key.toLowerCase() === "l") {
      seek(current + 5);
    } else if (key === "ArrowLeft") {
      e.preventDefault();
      videoEl?.pause();
      seek(current - (e.shiftKey ? 1 : frameStep));
    } else if (key === "ArrowRight") {
      e.preventDefault();
      videoEl?.pause();
      seek(current + (e.shiftKey ? 1 : frameStep));
    } else if (key.toLowerCase() === "i") {
      pushUndo();
      segments = setSelectionIn(segments, current, duration);
    } else if (key.toLowerCase() === "o") {
      pushUndo();
      segments = setSelectionOut(segments, current, duration);
    } else if (key.toLowerCase() === "s") {
      doSplit();
    } else if (key === "Delete" || key === "Backspace") {
      doDelete();
    } else if (key === "Home") {
      seek(segments[0]?.start ?? 0);
    } else if (key === "End") {
      seek(segments[segments.length - 1]?.end ?? duration);
    }
  }

  // 時間軸拖曳：播放頭 scrub / 雙把手選區
  let dragMode: "scrub" | "in" | "out" | null = null;
  function timeFromEvent(e: PointerEvent, el: HTMLElement): number {
    const rect = el.getBoundingClientRect();
    const ratio = rect.width > 0 ? (e.clientX - rect.left) / rect.width : 0;
    return clamp(ratio, 0, 1) * duration;
  }
  function onTimelineDown(e: PointerEvent) {
    if (duration <= 0) return;
    const el = e.currentTarget as HTMLElement;
    const handle = (e.target as HTMLElement).closest<HTMLElement>("[data-handle]")?.dataset.handle;
    dragMode = handle === "in" || handle === "out" ? handle : "scrub";
    if (dragMode !== "scrub") pushUndo();
    el.setPointerCapture(e.pointerId);
    onTimelineMove(e);
  }
  function onTimelineMove(e: PointerEvent) {
    if (!dragMode) return;
    const t = timeFromEvent(e, e.currentTarget as HTMLElement);
    if (dragMode === "scrub") {
      seek(t);
      const seg = segmentAt(segments, t);
      if (seg) selectedId = seg.id;
    } else if (dragMode === "in") {
      segments = setSelectionIn(segments, t, duration);
    } else {
      segments = setSelectionOut(segments, t, duration);
    }
  }
  function onTimelineUp() {
    dragMode = null;
  }

  // 波形繪製（峰值 + 刪除空隙遮罩）
  $effect(() => {
    const canvas = waveCanvas;
    const w = tlWidth;
    void peaks;
    void gaps;
    if (!canvas || w <= 0) return;
    const dpr = window.devicePixelRatio || 1;
    const h = 44;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, w, h);
    if (peaks.length > 0) {
      ctx.fillStyle = "rgba(120, 160, 220, 0.9)";
      const barW = w / peaks.length;
      for (let i = 0; i < peaks.length; i++) {
        const amp = Math.max(0.02, peaks[i]) * (h / 2 - 2);
        ctx.fillRect(i * barW, h / 2 - amp, Math.max(1, barW - 0.5), amp * 2);
      }
    } else {
      ctx.fillStyle = "rgba(140, 140, 140, 0.35)";
      ctx.fillRect(0, h / 2 - 0.5, w, 1);
    }
    if (duration > 0) {
      ctx.fillStyle = "rgba(0, 0, 0, 0.45)";
      for (const g of gaps) {
        const x = (g.start / duration) * w;
        ctx.fillRect(x, 0, ((g.end - g.start) / duration) * w, h);
      }
    }
  });

  function applyGifPreset(id: string) {
    gifPresetId = id;
    const p = GIF_PRESETS.find((g) => g.id === id);
    if (p) {
      gifWidth = p.width;
      gifFps = p.fps;
    }
  }

  async function runExport(fn: () => Promise<string>) {
    if (segments.length === 0) {
      onToast($t.trim.invalidRange, true);
      return;
    }
    busy = true;
    try {
      const path = await fn();
      exportedSig = editSig;
      onToast(fmt($t.trim.exported, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  const segmentArgs = () => segments.map((s) => ({ start: s.start, end: s.end }));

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
        <span class="muted small">
          {info.width}×{info.height} · {fmtTime(info.durationSecs)}{info.codec ? ` · ${info.codec}` : ""}
          {#if info.fps > 0}· {Math.round(info.fps)}fps{/if}
          · {info.hasAudio ? "AAC" : $t.trim.noAudio}
          {#if info.fileSizeBytes > 0}· {fmtBytes(info.fileSizeBytes)}{/if}
        </span>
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
      <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
      <video
        bind:this={videoEl}
        {src}
        preload="metadata"
        aria-label={$t.trim.openVideo}
        onclick={togglePlay}
        onloadedmetadata={onLoadedMetadata}
        onplay={() => {
          playing = true;
          playLoop();
        }}
        onpause={() => (playing = false)}
        onended={() => {
          playing = false;
          if (loop && segments.length > 0) {
            seek(segments[0].start);
            videoEl?.play().catch(() => {});
          }
        }}
        onerror={() => (previewError = true)}
      >
        <track kind="captions" />
      </video>
    {/if}

    <div class="card controls">
      <!-- 時間軸：刻度 + 縮圖軌 + 波形 + 段/把手/播放頭 -->
      <div
        class="timeline"
        bind:clientWidth={tlWidth}
        onpointerdown={onTimelineDown}
        onpointermove={onTimelineMove}
        onpointerup={onTimelineUp}
        onpointercancel={onTimelineUp}
        role="slider"
        aria-label={$t.trim.duration}
        aria-valuemin="0"
        aria-valuemax={duration}
        aria-valuenow={current}
        tabindex="0"
      >
        <div class="ruler">
          {#each rulerTicks as tick (tick.t)}
            <span class="tick" style="left:{tick.pct}%">{fmtTime(tick.t)}</span>
          {/each}
        </div>
        <div class="thumbs">
          {#if thumbs.length > 0}
            {#each thumbs as thumb (thumb)}
              <img src={convertFileSrc(thumb)} alt="" draggable="false" />
            {/each}
          {:else}
            <div class="thumbs-empty muted small">
              {timelineLoading ? $t.trim.loadingTimeline : ""}
            </div>
          {/if}
        </div>
        <canvas bind:this={waveCanvas} class="wave" style="height:44px"></canvas>
        {#each gaps as g (g.start)}
          <div class="gap" style="left:{pct(g.start)}%;width:{pct(g.end) - pct(g.start)}%"></div>
        {/each}
        {#each segments as seg (seg.id)}
          <div
            class={["segment", seg.id === selectedId && "selected"]}
            style="left:{pct(seg.start)}%;width:{pct(seg.end) - pct(seg.start)}%"
          ></div>
        {/each}
        <div class="handle in" data-handle="in" style="left:{pct(selIn)}%" title={$t.trim.start}></div>
        <div class="handle out" data-handle="out" style="left:{pct(selOut)}%" title={$t.trim.end}></div>
        <div class="playhead" style="left:{pct(current)}%"></div>
      </div>

      <!-- 播放控制 -->
      <div class="row wrap">
        <button onclick={togglePlay} disabled={previewUnsupportedExt} aria-label={playing ? $t.trim.pause : $t.trim.play}>
          {#if playing}<Pause size={16} />{$t.trim.pause}{:else}<Play size={16} />{$t.trim.play}{/if}
        </button>
        <span class="time muted">{fmtTime(current)} / {fmtTime(duration)}</span>
        <span class="muted small">
          {$t.trim.keptDuration} {fmtTime(kept)} · {fmt($t.trim.segmentCount, { count: segments.length })}
        </span>
        <button class="ghost small" onclick={doSplit} aria-label={$t.trim.split}><Scissors size={14} />{$t.trim.split}</button>
        <button class="ghost small" onclick={doDelete} disabled={segments.length <= 1} aria-label={$t.trim.deleteSegment}>
          <Trash2 size={14} />{$t.trim.deleteSegment}
        </button>
        <button class="ghost small" onclick={undo} aria-label={$t.trim.undo}><Undo2 size={14} />{$t.trim.undo}</button>
        <span class="spacer"></span>
        <label class="inline small muted">
          {$t.trim.rate}
          <select
            bind:value={rate}
            onchange={() => {
              if (videoEl) videoEl.playbackRate = rate;
            }}
            aria-label={$t.trim.rate}
          >
            {#each [0.5, 0.75, 1, 1.25, 1.5, 2] as r (r)}
              <option value={r}>{r}x</option>
            {/each}
          </select>
        </label>
        <button class={["ghost small", loop && "active-toggle"]} onclick={() => (loop = !loop)} aria-pressed={loop} aria-label={$t.trim.loop}>
          <Repeat size={14} />{$t.trim.loop}
        </button>
      </div>
      <div class="muted small">{$t.trim.shortcutsHint}</div>

      <!-- 匯出 -->
      <div class="row wrap export-row">
        <div class="preset-group" role="group" aria-label={$t.trim.exportMp4}>
          <button class={preset === "original" ? "active-toggle" : ""} onclick={() => (preset = "original")}>{$t.trim.presetOriginal}</button>
          <button class={preset === "720p" ? "active-toggle" : ""} onclick={() => (preset = "720p")}>{$t.trim.preset720}</button>
          <button class={preset === "480p" ? "active-toggle" : ""} onclick={() => (preset = "480p")}>{$t.trim.preset480}</button>
        </div>
        <button
          class="primary"
          disabled={busy || segments.length === 0}
          onclick={() => runExport(() => api.exportSegments(videoPath!, segmentArgs(), preset))}
          aria-label={$t.trim.exportMp4}
        >
          <Scissors size={16} />{$t.trim.exportMp4}
        </button>
        <span class="muted small">
          {fmt($t.trim.estimatedSize, { size: fmtBytes(mp4Estimate) })}
          · {segments.length <= 1 && preset === "original" ? $t.trim.fastCopyHint : $t.trim.reencodeHint}
        </span>
      </div>
      <div class="row wrap">
        <div class="preset-group" role="group" aria-label={$t.trim.gif}>
          {#each GIF_PRESETS as p (p.id)}
            <button class={gifPresetId === p.id ? "active-toggle" : ""} onclick={() => applyGifPreset(p.id)}>
              {p.width}px/{p.fps}fps
            </button>
          {/each}
        </div>
        <label class="inline">
          {$t.trim.gifWidth}
          <input type="number" min="160" max="1920" step="20" bind:value={gifWidth} style="width:80px" aria-label={$t.trim.gifWidth} />
        </label>
        <label class="inline">
          {$t.trim.gifFps}
          <input type="number" min="1" max="30" step="1" bind:value={gifFps} style="width:64px" aria-label={$t.trim.gifFps} />
        </label>
        <button
          disabled={busy || segments.length === 0}
          onclick={() =>
            runExport(() =>
              api.exportGifSegments(
                videoPath!,
                segmentArgs(),
                Math.round(clamp(gifWidth, 160, 1920)),
                Math.round(clamp(gifFps, 1, 30)),
              ),
            )}
          aria-label={$t.trim.gif}
        >
          {$t.trim.gif}
        </button>
        <span class="muted small">{fmt($t.trim.estimatedSize, { size: fmtBytes(gifEstimate) })}</span>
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
    max-height: 46vh;
    background: #000;
    border-radius: var(--radius);
    cursor: pointer;
  }
  .empty { text-align: center; padding: 48px 24px; }
  .controls { display: flex; flex-direction: column; gap: 10px; }
  .row { display: flex; gap: 10px; align-items: center; }
  .row.wrap { flex-wrap: wrap; }
  .spacer { flex: 1; }
  .inline { display: flex; gap: 6px; align-items: center; }
  .time { font-variant-numeric: tabular-nums; font-weight: 600; }
  .preset-group { display: flex; gap: 4px; }
  .active-toggle {
    background: var(--accent);
    color: #fff;
    border-color: var(--accent);
  }

  .timeline {
    position: relative;
    user-select: none;
    touch-action: none;
    cursor: crosshair;
    border: 1px solid var(--border, rgba(128, 128, 128, 0.35));
    border-radius: var(--radius);
    overflow: hidden;
    background: rgba(128, 128, 128, 0.08);
  }
  .ruler { position: relative; height: 18px; }
  .tick {
    position: absolute;
    top: 2px;
    transform: translateX(2px);
    font-size: 10px;
    opacity: 0.65;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .thumbs { display: flex; height: 48px; overflow: hidden; }
  .thumbs img {
    flex: 1 1 0;
    min-width: 0;
    height: 48px;
    object-fit: cover;
    pointer-events: none;
  }
  .thumbs-empty {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    height: 48px;
  }
  .wave { display: block; width: 100%; }
  .gap {
    position: absolute;
    top: 18px;
    bottom: 0;
    background: repeating-linear-gradient(
      45deg,
      rgba(0, 0, 0, 0.45) 0 6px,
      rgba(0, 0, 0, 0.6) 6px 12px
    );
    pointer-events: none;
  }
  .segment {
    position: absolute;
    top: 18px;
    bottom: 0;
    border: 1px solid rgba(255, 255, 255, 0.25);
    box-sizing: border-box;
    pointer-events: none;
  }
  .segment.selected {
    border: 2px solid var(--accent);
    box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.5);
  }
  .handle {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 12px;
    margin-left: -6px;
    cursor: ew-resize;
    z-index: 3;
  }
  .handle::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 4px;
    width: 4px;
    background: var(--accent);
    border-radius: 2px;
  }
  .playhead {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: #ff3b30;
    z-index: 4;
    pointer-events: none;
  }
  .playhead::before {
    content: "";
    position: absolute;
    top: 0;
    left: -5px;
    border: 6px solid transparent;
    border-top: 8px solid #ff3b30;
  }
</style>
