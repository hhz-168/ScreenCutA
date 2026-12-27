<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { isImeComposing } from "$lib/ime";
  import { api, type VideoInfo, type BurnPayloadArg, type WhisperStatus, type WhisperDownloadProgress, type TranscribeProgress } from "$lib/api";
  import { segmentsToSubtitleAnns, buildSrt } from "$lib/subtitles";
  import { createSerialQueue, shouldSaveVideoProject } from "$lib/autosave";
  import AnnotationLayer, { type AnnTool } from "$lib/components/AnnotationLayer.svelte";
  import {
    remapAnnotations, groupStaticPieces, buildVideoAnnSvg, assignLanes,
    deleteKeyframe, applyTrack, clearKeyframes, keyframeAdded,
    clipAnnInterval, subtractRanges, duplicateVideoAnn,
    MAX_VIDEO_ANNS, MAX_BURN_ITEMS, burnItemCountOk,
    type VideoAnnotation, type TrackSample, type LostBehavior,
  } from "$lib/video-annotations";
  import {
    buildVideoProject, serializeVideoProject, parseVideoProject,
    type VideoProject,
  } from "$lib/video-project";
  import {
    fmtTime, clamp, makeSegment, keptDuration, segmentAt, nextKeptTime,
    splitSegmentAt, deleteSegment, setSelectionIn, setSelectionOut,
    estimateExportBytes, estimateGifBytes, fmtBytes,
    GIF_PRESETS, PLAYBACK_RATES, stepPlaybackRate, frameStepTime, clampTimelineZoom,
    maxTimelineZoom, zoomAnchorScrollLeft, rulerStepSecs,
    type Segment, type ExportPreset,
  } from "$lib/util";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { open, save } from "@tauri-apps/plugin-dialog";
  import {
    Scissors, ImageDown, FolderOpen, Play, Pause, Trash2, Undo2, Repeat,
    MousePointer2, Square, ArrowUpRight, Type, ListOrdered, Pencil,
    Flashlight, Captions, Grid2x2, Droplets, Eye, ScanFace, ScanText, BoxSelect,
    ChevronsLeft, ChevronsRight, ZoomIn, ZoomOut, X, Maximize, Speech, FileDown,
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
  // 匯出 MP4/GIF 分 tab，版面不亂
  let exportTab = $state<"mp4" | "gif">("mp4");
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
  let undoStack: { segments: Segment[]; anns: VideoAnnotation[] }[] = [];
  // 標註（v0.11.0）
  let anns = $state<VideoAnnotation[]>([]);
  let annTool = $state<AnnTool>("select");
  // 編輯/預覽模式：預覽隱藏編輯輔助、標註照匯出淡入淡出
  let trimMode = $state<"edit" | "preview">("edit");
  let annColor = $state("#e11d48");
  let annStroke = $state(6);
  let annFont = $state(48);
  let selectedAnnId = $state<string | null>(null);
  let selectedKf = $state<{ annId: string; t: number } | null>(null);
  let videoBoxW = $state(0);
  let videoBoxH = $state(0);
  let previewDown: { x: number; y: number } | null = null;
  // 跟隨（人臉/文字/物件）：進度、跟丟段、上次使用的跟隨種類（重新跟隨沿用）
  let followProgress = $state<{ done: number; total: number } | null>(null);
  let lostRanges = $state<Record<string, { start: number; end: number }[]>>({});
  let lastFollowKind = $state<"face" | "text" | "object">("face");
  let lostBehavior = $state<LostBehavior>("stay");
  // 文字跟隨確認框：先 OCR 一張，確認/修改文字（* ? 萬用）與全畫面開關後才跟隨
  let textConfirm = $state<{
    annId: string; from: number; fromCurrent: boolean;
    initial: { x: number; y: number; width: number; height: number };
    pattern: string; all: boolean;
  } | null>(null);
  let textProbing = $state(false);
  // Whisper 自動字幕：下載確認對話框 / 下載進度 / 辨識進度（同時只跑一個）
  let whisperConfirm = $state<WhisperStatus | null>(null);
  let whisperDownload = $state<WhisperDownloadProgress | null>(null);
  let whisperRun = $state<TranscribeProgress | null>(null);
  const whisperBusy = $derived(!!whisperDownload || !!whisperRun);
  let whisperToolPrompted = false; // 拉字幕元件只提示一次，取消後不反覆跳（自動字幕按鈕仍會提示）
  // 文字跟隨需平台 OCR；Linux 無內建 OCR，入口完全不出現
  let ocrSupported = $state(false);
  // 剪輯專案自動存檔（sidecar，比照圖片編輯；無 load/儲存 button）
  let projectReady = $state(false);
  let savedProjectSig = $state("");
  // 磁碟上已有專案檔（載入時存在或本次存過）：改回未編輯也要存回，不讓舊專案復活
  let hasSavedProject = $state(false);
  let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveRetryTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveFailedSig = "";
  let autosaveRetriedSig = "";
  // autosave 序列化佇列：慢寫入不蓋新編輯（S1-4）
  const autosaveQueue = createSerialQueue();
  // 左側標註工具列折疊（settings 持久化）
  let annRailCollapsed = $state(false);
  // 時間軸縮放：內層寬度 = zoom×可視寬，水平捲動；縮圖/波形/標註軌同座標
  let tlZoom = $state(1);
  let tlScrollEl = $state<HTMLDivElement | undefined>(undefined);
  // 影片區縮放/平移：stage（影片+標註層）一起 transform，標註座標不變
  let viewZoom = $state(1);
  let viewPan = $state({ x: 0, y: 0 });
  let videoWrapEl = $state<HTMLDivElement | undefined>(undefined);
  let panDrag: { startX: number; startY: number; panX: number; panY: number } | null = null;
  let spaceHeld = false;
  let spacePanned = false;
  const selectedAnn = $derived(anns.find((a) => a.id === selectedAnnId) ?? null);
  const canFollow = $derived(
    !!selectedAnn && ["mosaic", "blur", "spotlight", "rect"].includes(selectedAnn.kind),
  );
  // 跟隨種類記在每個標註自己身上：選哪個標註，selected 就顯示它用的種類；
  // 沒跟隨過的新標註（或舊專案無欄位）才用上次種類當預設。
  const selectedFollowKind = $derived(selectedAnn?.followKind ?? "none");
  // 點軌道跟丟缺口浮出的「從缺口重新跟隨」入口
  let gapPrompt = $state<{ annId: string; start: number; end: number; x: number; y: number } | null>(null);

  // 出現/消失輸入即時生效，編輯中的文字不被格式化覆寫
  let intervalEdit = $state<{ id: string; field: "start" | "end"; text: string } | null>(null);
  const annTools: { id: AnnTool; icon: typeof MousePointer2; labelKey: "annSelect" | "annRect" | "annArrow" | "annText" | "annStep" | "annPen" | "annSpotlight" | "annSubtitle" | "annMosaic" | "annBlur" }[] = [
    { id: "select", icon: MousePointer2, labelKey: "annSelect" },
    { id: "rect", icon: Square, labelKey: "annRect" },
    { id: "arrow", icon: ArrowUpRight, labelKey: "annArrow" },
    { id: "text", icon: Type, labelKey: "annText" },
    { id: "step", icon: ListOrdered, labelKey: "annStep" },
    { id: "pen", icon: Pencil, labelKey: "annPen" },
    { id: "spotlight", icon: Flashlight, labelKey: "annSpotlight" },
    { id: "subtitle", icon: Captions, labelKey: "annSubtitle" },
    { id: "mosaic", icon: Grid2x2, labelKey: "annMosaic" },
    { id: "blur", icon: Droplets, labelKey: "annBlur" },
  ];
  const annLanes = $derived(assignLanes(anns));
  const annLaneCount = $derived(
    anns.length ? Math.max(...annLanes.values()) + 1 : 0,
  );
  function clampPan() {
    if (viewZoom <= 1) { viewPan = { x: 0, y: 0 }; return; }
    const w = videoBoxW || 1, h = videoBoxH || 1;
    viewPan = {
      x: clamp(viewPan.x, w - w * viewZoom - 80, 80),
      y: clamp(viewPan.y, h - h * viewZoom - 80, 80),
    };
  }
  function setViewZoom(next: number, cx?: number, cy?: number) {
    const z = clamp(next, 1, 8);
    if (cx !== undefined && cy !== undefined && viewZoom > 0) {
      viewPan = {
        x: cx - ((cx - viewPan.x) * z) / viewZoom,
        y: cy - ((cy - viewPan.y) * z) / viewZoom,
      };
    }
    viewZoom = z;
    clampPan();
  }
  function resetView() { viewZoom = 1; viewPan = { x: 0, y: 0 }; }
  function onVideoWheel(e: WheelEvent) {
    if (!e.ctrlKey && !e.metaKey) return;
    e.preventDefault();
    const rect = videoWrapEl?.getBoundingClientRect();
    if (!rect) return;
    const factor = e.deltaY < 0 ? 1.2 : 1 / 1.2;
    setViewZoom(viewZoom * factor, e.clientX - rect.left, e.clientY - rect.top);
  }
  function onVideoPointerDownCapture(e: PointerEvent) {
    // 平移：中鍵 / Alt+左鍵 / 空白鍵+左鍵（不與畫標註、拖標註衝突）
    if (!(e.button === 1 || (e.button === 0 && (e.altKey || spaceHeld || (trimMode === "preview" && viewZoom > 1))))) return;
    e.preventDefault();
    e.stopPropagation();
    panDrag = { startX: e.clientX, startY: e.clientY, panX: viewPan.x, panY: viewPan.y };
    if (spaceHeld) spacePanned = true;
    // window 監聽：拖過屬性浮窗等覆蓋區也不斷（pointer capture 不可靠）
    window.addEventListener("pointermove", onVideoPointerMove);
    window.addEventListener("pointerup", onVideoPointerUp, { once: true });
  }
  function onVideoPointerMove(e: PointerEvent) {
    if (!panDrag) return;
    viewPan = {
      x: panDrag.panX + (e.clientX - panDrag.startX),
      y: panDrag.panY + (e.clientY - panDrag.startY),
    };
    clampPan();
  }
  function onVideoPointerUp(e: PointerEvent) {
    if (panDrag && trimMode === "preview" && viewZoom > 1 && e.button === 0 && !spaceHeld && !e.altKey) {
      const moved = Math.hypot(e.clientX - panDrag.startX, e.clientY - panDrag.startY);
      if (moved <= 6) togglePlay();
    }
    panDrag = null;
    window.removeEventListener("pointermove", onVideoPointerMove);
  }
  function onVideoDblClickCapture(e: MouseEvent) {
    if (viewZoom <= 1) return;
    e.preventDefault();
    e.stopPropagation();
    resetView();
  }

  // 影片內容矩形（letterbox 內實際畫面，標註層對齊用）
  const contentRect = $derived.by(() => {
    if (!info || info.width <= 0 || videoBoxW <= 0 || videoBoxH <= 0) return null;
    const aspect = info.width / info.height;
    let w = videoBoxW;
    let h = w / aspect;
    if (h > videoBoxH) { h = videoBoxH; w = h * aspect; }
    return { left: (videoBoxW - w) / 2, top: (videoBoxH - h) / 2, width: w, height: h };
  });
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
  let frameFlash = $state("");
  let frameFlashTimer: ReturnType<typeof setTimeout> | undefined;
  function stepFrames(frames: number) {
    videoEl?.pause();
    seek(frameStepTime(current, info?.fps ?? 30, frames));
    frameFlash = `${frames > 0 ? "+" : ""}${frames} ${Math.abs(frames) === 1 ? $t.trim.frameUnit : $t.trim.frameUnitPlural}`;
    clearTimeout(frameFlashTimer);
    frameFlashTimer = setTimeout(() => (frameFlash = ""), 900);
  }
  const isEdited = $derived(
    anns.length > 0 ||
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
    const step = rulerStepSecs(duration / tlZoom);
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

  const editSig = $derived(
    JSON.stringify(segments.map((s) => [s.start, s.end])) +
      JSON.stringify(anns) + JSON.stringify(lostRanges) +
      exportTab + preset + gifPresetId + gifWidth + gifFps,
  );
  // dirty = 目前 sig 與已存 sig 不同且需要存檔（S1-3：改回未編輯也算，
  // 存回未編輯狀態才不會讓舊專案復活；從未編輯且無專案不建檔也不 dirty）
  const dirty = $derived(
    !!videoPath && projectReady &&
      shouldSaveVideoProject({
        sig: editSig, savedSig: savedProjectSig, isEdited, hasSavedProject,
      }),
  );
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
    // 文字跟隨入口只在有平台 OCR 時出現（Linux 完全隱藏）
    api.ocrCapability().then((c) => (ocrSupported = c.supported)).catch(() => {});
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    // 右鍵選單：點選單外/Esc 關閉
    const onWinPointerDown = (e: PointerEvent) => {
      if (ctxMenu && !(e.target as Element).closest?.(".ctx-menu")) ctxMenu = null;
    };
    const onWinKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && ctxMenu && !isImeComposing(e)) ctxMenu = null;
    };
    window.addEventListener("pointerdown", onWinPointerDown, true);
    window.addEventListener("keydown", onWinKeyDown);
    const unlistenProgress = listen<{ done: number; total: number }>(
      "track-progress",
      (e) => { if (followProgress) followProgress = e.payload; },
    );
    const unlistenWhisperDownload = listen<WhisperDownloadProgress>(
      "whisper-download-progress",
      (e) => { if (whisperDownload) whisperDownload = e.payload; },
    );
    const unlistenWhisperRun = listen<TranscribeProgress>(
      "whisper-transcribe-progress",
      (e) => { if (whisperRun) whisperRun = e.payload; },
    );
    api.getSettings()
      .then((st) => {
        annRailCollapsed = st.annRailCollapsed ?? false;
        if (st.lastFollowKind) lastFollowKind = st.lastFollowKind;
        if (st.lostBehavior) lostBehavior = st.lostBehavior;
      })
      .catch(() => {});
    // 載入剪輯專案 sidecar（歷史剪刀圖示點擊即還原；無專案開新剪輯）
    if (videoPath) {
      const path = videoPath;
      api.readVideoProject(path)
        .then((text) => {
          if (cancelled) return;
          if (text) {
            // 專案檔存在（損壞也算）：之後 sig 不同就存回，損壞檔由後端備份 .bak
            hasSavedProject = true;
            try {
              applyVideoProject(parseVideoProject(text, duration));
              onToast($t.trim.projectLoaded);
            } catch {
              // 專案損壞明示降級：開新剪輯，不立即覆寫，等使用者編輯才存
              onToast($t.trim.projectCorrupt, true);
            }
          }
          savedProjectSig = editSig;
          projectReady = true;
        })
        .catch((e) => {
          if (cancelled) return;
          hasSavedProject = true; // 讀取失敗也可能有專案檔，sig 不同就嘗試存回
          onToast(fmt($t.trim.projectSaveFailed, { error: String(e) }), true);
          savedProjectSig = editSig;
          projectReady = true;
        });
    } else {
      projectReady = true;
    }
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
    return () => {
      window.removeEventListener("keydown", onKey);
    window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("pointerdown", onWinPointerDown, true);
      window.removeEventListener("keydown", onWinKeyDown);
      void unlistenProgress.then((u) => u());
      void unlistenWhisperDownload.then((u) => u());
      void unlistenWhisperRun.then((u) => u());
    };
  });

  onDestroy(() => {
    // 離開前 flush 未存的專案編輯（fire-and-forget，排在 in-flight autosave 之後）
    if (autosaveTimer) clearTimeout(autosaveTimer);
    if (autosaveRetryTimer) clearTimeout(autosaveRetryTimer);
    if (projectReady && videoPath && dirty) {
      void saveProjectNow();
    }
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

  /** 還原剪輯專案：段/標註/跟丟段/匯出設定/播放頭。 */
  function applyVideoProject(proj: VideoProject) {
    if (proj.segments.length > 0) {
      segments = proj.segments.map((sg) => makeSegment(sg.start, sg.end));
      selectedId = segments[0].id;
    }
    anns = proj.annotations;
    lostRanges = proj.lostRanges;
    exportTab = proj.export.tab;
    preset = proj.export.preset;
    gifPresetId = proj.export.gifPresetId;
    gifWidth = proj.export.gifWidth;
    gifFps = proj.export.gifFps;
    selectedAnnId = null;
    selectedKf = null;
    if (proj.playhead > 0) seek(proj.playhead);
  }

  function projectContent(): string {
    return serializeVideoProject(buildVideoProject({
      duration,
      segments: segments.map((sg) => ({ start: sg.start, end: sg.end })),
      annotations: anns,
      lostRanges,
      export: { tab: exportTab, preset, gifPresetId, gifWidth, gifFps },
      playhead: current,
      savedAt: new Date().toISOString(),
    }));
  }

  /**
   * 自動存檔（序列化，S1-4）：排隊依序寫，內容在實際執行當下才組，
   * 舊的慢寫入不會蓋掉新編輯；成功只認本次寫入的 sig，寫入期間
   * 又有編輯則 dirty 保留、effect 會再排一次。失敗 toast（同 sig 去重）、
   * 保留 dirty、5 秒後自動重試一次。
   */
  function saveProjectNow(): Promise<void> {
    return autosaveQueue.run(async () => {
      if (!projectReady || !videoPath) return;
      const sig = editSig;
      if (!shouldSaveVideoProject({
        sig, savedSig: savedProjectSig, isEdited, hasSavedProject,
      })) return;
      try {
        await api.writeVideoProject(videoPath, projectContent());
        savedProjectSig = sig;
        hasSavedProject = true;
        autosaveFailedSig = "";
        autosaveRetriedSig = "";
      } catch (e) {
        if (!cancelled && autosaveFailedSig !== sig) {
          autosaveFailedSig = sig;
          onToast(fmt($t.trim.projectSaveFailed, { error: String(e) }), true);
        }
        if (!cancelled && autosaveRetriedSig !== sig) {
          autosaveRetriedSig = sig;
          if (autosaveRetryTimer) clearTimeout(autosaveRetryTimer);
          autosaveRetryTimer = setTimeout(() => {
            autosaveRetryTimer = null;
            void saveProjectNow();
          }, 5000);
        }
      }
    });
  }

  // 自動存檔：sig 變更後 debounce 800ms 寫 sidecar（條件見 shouldSaveVideoProject）
  $effect(() => {
    const sig = editSig;
    if (!projectReady || !videoPath) return;
    if (!shouldSaveVideoProject({
      sig, savedSig: savedProjectSig, isEdited, hasSavedProject,
    })) return;
    if (autosaveTimer) clearTimeout(autosaveTimer);
    autosaveTimer = setTimeout(() => {
      autosaveTimer = null;
      void saveProjectNow();
    }, 800);
  });

  /** 選標註工具：非選取工具先暫停，播放頭不漂移、新增時間準。 */
  function pickAnnTool(toolId: AnnTool) {
    annTool = toolId;
    if (toolId !== "select") videoEl?.pause();
    // 拉字幕元件時先檢查 Whisper 元件：未下載就提示同意下載（不擋手動字幕條）
    if (toolId === "subtitle") void maybePromptWhisperDownload();
  }

  // ---- Whisper 自動字幕 ----
  /** 字幕工具被選取時：元件未就緒且可下載 → 跳確認對話框（同意才下載，下載完不自動辨識）。 */
  async function maybePromptWhisperDownload() {
    if (whisperBusy || whisperConfirm || whisperToolPrompted) return;
    whisperToolPrompted = true;
    try {
      const st = await api.whisperStatus();
      if ((!st.engineReady || !st.modelReady) && st.downloadBytes > 0) {
        whisperConfirm = st;
      }
    } catch { /* 狀態查詢失敗不擋手動字幕 */ }
  }

  /** 自動字幕入口：就緒直接辨識；未就緒跳下載確認（同意→下載→自動辨識）。 */
  async function startAutoSubtitle() {
    if (!videoPath || whisperBusy) return;
    if (info && !info.hasAudio) {
      onToast($t.trim.autoSubtitleNoAudio, true);
      return;
    }
    try {
      const st = await api.whisperStatus();
      if (st.engineReady && st.modelReady) {
        await runTranscribe();
      } else if (st.downloadBytes > 0) {
        whisperConfirm = st;
      } else if (st.hint) {
        onToast(st.hint, true);
      }
    } catch (e) {
      onToast(fmt($t.trim.autoSubtitleFailed, { error: String(e) }), true);
    }
  }

  /** 確認對話框同意後：下載（進度條+取消）→ 引擎就緒才自動辨識。 */
  async function confirmWhisperDownload() {
    whisperConfirm = null;
    if (whisperBusy) return;
    whisperDownload = { stage: "download", part: "", percent: 0, downloaded: 0, total: 0 };
    try {
      const st = await api.downloadWhisper();
      whisperDownload = null;
      if (st.engineReady && st.modelReady) {
        await runTranscribe();
      } else if (st.hint) {
        // macOS 等：模型下載好了但引擎需 brew 安裝，明示不假裝
        onToast(st.hint, true);
      }
    } catch (e) {
      whisperDownload = null;
      onToast(fmt($t.trim.autoSubtitleFailed, { error: String(e) }), true);
    }
  }

  async function runTranscribe() {
    if (!videoPath || !info || whisperBusy) return;
    videoEl?.pause();
    whisperRun = { stage: "extract", percent: 0 };
    try {
      const result = await api.transcribeVideo(videoPath);
      const fresh = segmentsToSubtitleAnns(
        result.segments, info.width, info.height, duration || info.durationSecs,
      );
      if (fresh.length === 0) {
        onToast(fmt($t.trim.autoSubtitleFailed, { error: "未辨識到語音" }), true);
        return;
      }
      // 取代舊的自動字幕（手動字幕條保留），避免重複疊字幕
      const oldAuto = anns.filter((a) => a.auto).length;
      const keptAnns = anns.filter((a) => !a.auto);
      if (keptAnns.length + fresh.length > MAX_VIDEO_ANNS) {
        onToast(`標註上限 ${MAX_VIDEO_ANNS} 個`, true);
        return;
      }
      pushUndo();
      anns = [...keptAnns, ...fresh];
      selectedAnnId = fresh[0].id;
      seek(fresh[0].start);
      onToast(oldAuto > 0
        ? fmt($t.trim.autoSubtitleReplaced, { old: oldAuto, count: fresh.length })
        : fmt($t.trim.autoSubtitleDone, { count: fresh.length }));
    } catch (e) {
      onToast(fmt($t.trim.autoSubtitleFailed, { error: String(e) }), true);
    } finally {
      whisperRun = null;
    }
  }

  /** 字幕條匯出 .srt（存檔對話框選位置，後端驗證寫檔）。 */
  async function exportSrt() {
    const subs = anns.filter((a) => a.kind === "subtitle" && a.text.trim());
    if (subs.length === 0) {
      onToast($t.trim.exportSrtNone, true);
      return;
    }
    const base = (videoPath?.split(/[\\/]/).pop() ?? "subtitles").replace(/\.[^.]+$/, "");
    try {
      const chosen = await save({
        defaultPath: `${base}.srt`,
        filters: [{ name: "SRT", extensions: ["srt"] }],
      });
      if (!chosen) return;
      const path = chosen.toLowerCase().endsWith(".srt") ? chosen : `${chosen}.srt`;
      const saved = await api.saveSrtFile(path, buildSrt(anns));
      onToast(fmt($t.trim.exportSrtDone, { path: saved }));
    } catch (e) {
      onToast(String(e), true);
    }
  }

  /** 左側標註工具列折疊切換，持久化 settings（只改這一欄）。 */
  function toggleAnnRail() {
    annRailCollapsed = !annRailCollapsed;
    const next = annRailCollapsed;
    api.getSettings()
      .then((st) => api.saveSettings({ ...st, annRailCollapsed: next }))
      .catch(() => {});
  }

  /** 時間軸縮放：保持游標（或畫面中心）下的時間點不動。 */
  function setTlZoom(next: number, cursorX?: number) {
    const z = clampTimelineZoom(next, duration);
    const el = tlScrollEl;
    const cx = cursorX ?? (el ? el.clientWidth / 2 : 0);
    const sl = el
      ? zoomAnchorScrollLeft({ scrollLeft: el.scrollLeft, cursorX: cx, oldZoom: tlZoom, newZoom: z })
      : 0;
    tlZoom = z;
    requestAnimationFrame(() => {
      if (tlScrollEl) tlScrollEl.scrollLeft = z <= 1 ? 0 : sl;
    });
  }

  function onTlWheel(e: WheelEvent) {
    if (!(e.ctrlKey || e.metaKey)) return; // 一般滾輪照常捲頁/橫捲
    e.preventDefault();
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setTlZoom(tlZoom * (e.deltaY < 0 ? 1.25 : 1 / 1.25), e.clientX - rect.left);
  }

  // 播放跟隨：縮放時播放頭跑出可視範圍就捲過去
  $effect(() => {
    const t = current;
    if (!playing || tlZoom <= 1 || !tlScrollEl || duration <= 0) return;
    const el = tlScrollEl;
    const innerW = el.clientWidth * tlZoom;
    const x = (t / duration) * innerW;
    if (x < el.scrollLeft + 40 || x > el.scrollLeft + el.clientWidth - 40) {
      el.scrollLeft = Math.max(0, x - el.clientWidth * 0.2);
    }
  });

  /** 編輯/預覽切換：進預覽從播放頭播（跳刪除段）；回編輯暫停方便改。 */
  function setTrimMode(mode: "edit" | "preview") {
    if (trimMode === mode) return;
    trimMode = mode;
    if (mode === "preview") {
      annTool = "select";
      // 預覽＝匯出效果：倍速回 1x、從播放頭播（跳刪除段）
      rate = 1;
      if (videoEl) videoEl.playbackRate = 1;
      if (videoEl?.paused) togglePlay();
    } else {
      videoEl?.pause();
    }
  }

  function pushUndo() {
    undoStack.push({
      segments: segments.map((s) => ({ ...s, overlays: [...s.overlays] })),
      anns: JSON.parse(JSON.stringify(anns)) as VideoAnnotation[],
    });
    if (undoStack.length > 50) undoStack.shift();
  }

  function undo() {
    const prev = undoStack.pop();
    if (!prev) return;
    segments = prev.segments;
    anns = prev.anns;
    if (!segments.some((s) => s.id === selectedId)) selectedId = segments[0]?.id ?? null;
    if (!anns.some((a) => a.id === selectedAnnId)) selectedAnnId = null;
  }

  function onAnnsChange(next: VideoAnnotation[], checkpoint: boolean) {
    if (next.length > MAX_VIDEO_ANNS) {
      onToast(`標註上限 ${MAX_VIDEO_ANNS} 個`, true);
      return;
    }
    if (checkpoint) pushUndo();
    // 拖曳在新時間打關鍵幀時即時回饋，讓使用者確認第二幀真的打上了
    const added = playing ? null : keyframeAdded(anns, next);
    anns = next;
    if (added) {
      onToast(fmt($t.trim.annKeyframeAdded, {
        time: current.toFixed(1), count: added.count,
      }));
    }
  }

  function updateAnn(ann: VideoAnnotation, checkpoint = false) {
    if (checkpoint) pushUndo();
    anns = anns.map((a) => (a.id === ann.id ? ann : a));
  }

  function deleteSelectedAnn() {
    if (!selectedAnnId) return;
    pushUndo();
    anns = anns.filter((a) => a.id !== selectedAnnId);
    selectedAnnId = null;
    selectedKf = null;
  }

  function deleteAnnById(id: string) {
    pushUndo();
    anns = anns.filter((a) => a.id !== id);
    if (selectedAnnId === id) selectedAnnId = null;
    if (selectedKf?.annId === id) selectedKf = null;
  }

  function duplicateAnn(ann: VideoAnnotation) {
    if (anns.length >= MAX_VIDEO_ANNS) {
      onToast(`標註上限 ${MAX_VIDEO_ANNS} 個`, true);
      return;
    }
    pushUndo();
    const copy = duplicateVideoAnn(ann);
    anns = [...anns, copy];
    selectedAnnId = copy.id;
    selectedKf = null;
  }

  // ---- 右鍵 app 選單（標註/影片空白/標註軌；瀏覽器選單由全域擋下） ----
  type CtxItem =
    | "sep"
    | {
        label: string;
        action?: () => void;
        disabled?: boolean;
        danger?: boolean;
        shortcut?: string;
        checked?: boolean;
        children?: CtxItem[];
      };
  let ctxMenu = $state<{ x: number; y: number; items: CtxItem[] } | null>(null);

  function openCtx(e: MouseEvent, items: CtxItem[]) {
    e.preventDefault();
    e.stopPropagation();
    const menuW = 232;
    const menuH = items.length * 36 + 16;
    ctxMenu = {
      x: clamp(e.clientX, 4, Math.max(4, window.innerWidth - menuW - 4)),
      y: clamp(e.clientY, 4, Math.max(4, window.innerHeight - menuH - 4)),
      items,
    };
  }

  function annCtxItems(ann: VideoAnnotation): CtxItem[] {
    const followable = ["mosaic", "blur", "spotlight", "rect"].includes(ann.kind);
    const items: CtxItem[] = [];
    if (followable && trimMode === "edit") {
      items.push(
        {
          label: $t.trim.annNoFollow,
          checked: (ann.followKind ?? "none") === "none",
          disabled: !!followProgress,
          action: () => { selectedAnnId = ann.id; void stopFollow(); },
        },
        {
          label: $t.trim.annFaceFollow,
          disabled: !!followProgress,
          action: () => { selectedAnnId = ann.id; void startFollow("face", false); },
        },
        ...(ocrSupported ? [{
          label: $t.trim.annTextFollow,
          disabled: !!followProgress,
          action: () => { selectedAnnId = ann.id; void startFollow("text", false); },
        }] : []),
        {
          label: $t.trim.annObjectFollow,
          disabled: !!followProgress,
          action: () => { selectedAnnId = ann.id; void startFollow("object", false); },
        },
      );
    }
    items.push(
      { label: $t.trim.ctxDuplicate, action: () => duplicateAnn(ann) },
      { label: $t.trim.ctxJumpToStart, action: () => seek(ann.start) },
      "sep",
      {
        label: $t.trim.annFade,
        checked: ann.fade,
        action: () => updateAnn({ ...ann, fade: !ann.fade }),
      },
      {
        label: $t.trim.annClearTrack,
        disabled: ann.keyframes.length <= 1,
        action: () => {
          pushUndo();
          updateAnn(clearKeyframes(ann, current));
          onToast($t.trim.annTrackCleared);
        },
      },
      "sep",
      {
        label: $t.trim.annDelete,
        danger: true,
        shortcut: "Delete",
        action: () => deleteAnnById(ann.id),
      },
    );
    return items;
  }

  function onAnnContextMenu(e: MouseEvent, annId: string | null) {
    if (annId) {
      const ann = anns.find((a) => a.id === annId);
      if (ann) {
        selectedAnnId = ann.id;
        selectedKf = null;
        openCtx(e, annCtxItems(ann));
        return;
      }
    }
    onVideoContextMenu(e);
  }

  function onVideoContextMenu(e: MouseEvent) {
    openCtx(e, [
      {
        label: playing ? $t.trim.pause : $t.trim.play,
        shortcut: "Space",
        action: togglePlay,
      },
      {
        label: $t.trim.rate,
        children: PLAYBACK_RATES.map((r) => ({
          label: `${r}x`,
          checked: rate === r,
          action: () => {
            rate = r;
            if (videoEl) videoEl.playbackRate = r;
          },
        })),
      },
      { label: $t.trim.loop, checked: loop, action: () => (loop = !loop) },
      "sep",
      {
        label: trimMode === "edit" ? $t.trim.ctxSwitchToPreview : $t.trim.ctxSwitchToEdit,
        action: () => setTrimMode(trimMode === "edit" ? "preview" : "edit"),
      },
      {
        label: `${$t.trim.grabFrame} (${fmtTime(current)})`,
        disabled: busy,
        action: () => void grabFrame(),
      },
    ]);
  }

  function onAnnBlockContextMenu(e: MouseEvent, ann: VideoAnnotation) {
    selectedAnnId = ann.id;
    selectedKf = null;
    openCtx(e, annCtxItems(ann));
  }

  /** 調整標註出現/消失時間；起點關鍵幀跟著移。notify 時夾值有 toast 回饋。 */
  function setAnnInterval(ann: VideoAnnotation, start: number, end: number, notify = false) {
    const s = clamp(start, 0, Math.max(0, duration - 0.1));
    const e = clamp(end, s + 0.1, Math.max(s + 0.1, duration));
    if (notify && (Math.abs(s - start) > 0.05 || Math.abs(e - end) > 0.05)) {
      onToast(fmt($t.trim.annIntervalClamped, {
        start: s.toFixed(1), end: e.toFixed(1),
      }), true);
    }
    updateAnn(clipAnnInterval(ann, s, e, duration));
    if (lostRanges[ann.id]?.length) {
      lostRanges = { ...lostRanges, [ann.id]: subtractRanges(
        lostRanges[ann.id].map((r) => ({
          start: clamp(r.start, s, e), end: clamp(r.end, s, e),
        })), -1, -0.5) };
    }
  }

  /** 出現/消失秒數輸入：打字即時生效，離開欄位時夾值提示。 */
  function onIntervalInput(ann: VideoAnnotation, field: "start" | "end", text: string) {
    intervalEdit = { id: ann.id, field, text };
    const v = Number(text);
    if (!Number.isFinite(v) || text.trim() === "") return;
    if (field === "start") setAnnInterval(ann, v, ann.end);
    else setAnnInterval(ann, ann.start, v);
  }
  function onIntervalBlur(ann: VideoAnnotation, field: "start" | "end", text: string) {
    intervalEdit = null;
    const v = Number(text);
    if (!Number.isFinite(v) || text.trim() === "") return;
    if (field === "start") setAnnInterval(ann, v, ann.end, true);
    else setAnnInterval(ann, ann.start, v, true);
  }


  /** 不自動跟隨：清軌道，標註固定在目前播放頭位置。 */
  async function stopFollow() {
    const ann = selectedAnn;
    if (!ann || followProgress) return;
    const { geometryAt } = await import("$lib/video-annotations");
    const g = geometryAt(ann, current);
    pushUndo();
    anns = anns.map((a) => a.id === ann.id
      ? { ...a, followKind: "none" as const, x: g.x, y: g.y, width: g.width, height: g.height, keyframes: [] }
      : a);
    const lr = { ...lostRanges }; delete lr[ann.id]; lostRanges = lr;
    onToast($t.trim.annNoFollowDone);
  }

  /** 跟隨：框住目標後分析區間，結果產生關鍵幀軌道。fromCurrent=從播放頭重新跟隨。 */
  async function startFollow(
    kind: "face" | "text" | "object",
    fromCurrent = false,
    textOpts?: { pattern: string; all: boolean },
    fromTime?: number,
  ) {
    const ann = selectedAnn;
    if (!ann || !videoPath || followProgress || textProbing) return;
    const { geometryAt } = await import("$lib/video-annotations");
    const from = fromTime !== undefined
      ? Math.max(ann.start, Math.min(fromTime, ann.end - 0.1))
      : fromCurrent ? Math.max(ann.start, Math.min(current, ann.end - 0.1)) : ann.start;
    const initial = geometryAt(ann, from);
    videoEl?.pause();
    lastFollowKind = kind;
    // 選取態跟著實際使用的跟隨種類，跨標註/重開浮窗/重啟都記住
    api.getSettings()
      .then((st) => api.saveSettings({ ...st, lastFollowKind: kind }))
      .catch(() => {});
    // 文字跟隨先 OCR 一張讓使用者確認/修改（取消不動作）
    if (kind === "text" && !textOpts) {
      textProbing = true;
      try {
        const text = await api.ocrTextProbe(videoPath, from, initial);
        textConfirm = { annId: ann.id, from, fromCurrent, initial, pattern: text, all: false };
      } catch (e) {
        // 首幀 OCR 辨識不到：開確認框讓使用者手動輸入要跟隨的文字
        // （或取消後放大框再試），不只跳錯誤卡住
        onToast(String(e), true);
        textConfirm = { annId: ann.id, from, fromCurrent, initial, pattern: "", all: false };
      } finally {
        textProbing = false;
      }
      return;
    }
    // 種類記在這個標註身上（文字連確認過的 pattern/全畫面一起記，缺口重跟沿用）。
    // 後續 applyTrack/clone 必須用 annWithKind，否則舊 ann 覆寫會把 followKind 洗掉（v0.15.9 修）。
    const annWithKind: VideoAnnotation = {
      ...ann,
      followKind: kind,
      ...(kind === "text" && textOpts
        ? { followPattern: textOpts.pattern, followAll: textOpts.all }
        : {}),
    };
    anns = anns.map((a) => a.id === ann.id ? annWithKind : a);
    followProgress = { done: 0, total: 1 };
    try {
      const result = kind === "face"
        ? await api.trackFace(videoPath, from, ann.end, initial)
        : kind === "text"
          ? await api.trackText(videoPath, from, ann.end, initial, textOpts?.pattern, textOpts?.all ?? false)
          : await api.trackObject(videoPath, from, ann.end, initial);
      if (result.coverage <= 0 || result.samples.length === 0) {
        onToast(kind === "object" ? $t.trim.annObjectFollowNone : $t.trim.annFaceFollowNone, true);
        return;
      }
      pushUndo();
      // 人臉跟隨馬賽克/模糊擴 15% 防露臉；文字/物件框即目標本身不擴
      const expand = kind === "face" && (ann.kind === "mosaic" || ann.kind === "blur") ? 0.15 : 0;
      const samples = result.samples.map((sm) => {
        const dw = sm.width * expand;
        const dh = sm.height * expand;
        return {
          t: sm.t,
          x: sm.x - dw / 2, y: sm.y - dh / 2,
          width: sm.width + dw, height: sm.height + dh,
        };
      });
      if (kind === "text" && textOpts?.all && result.tracks && result.tracks.length > 0) {
        // 全畫面：第一條套原標註，其餘各複製一份標註套軌道
        const clones = result.tracks.slice(1).map((tr) => {
          const clone = duplicateVideoAnn(annWithKind, 0);
          return { ann: applyTrack(clone, tr.samples), lost: tr.lost };
        });
        const next = applyTrack(annWithKind, result.tracks[0].samples);
        anns = [...anns.map((a) => (a.id === ann.id ? next : a)), ...clones.map((c) => c.ann)];
        const lr = { ...lostRanges, [ann.id]: result.tracks[0].lost };
        for (const c of clones) lr[c.ann.id] = c.lost;
        lostRanges = lr;
        onToast(fmt($t.trim.annTextFollowAllDone, {
          text: result.targetText ?? textOpts.pattern,
          count: result.tracks.length,
        }));
        seek(ann.start);
        return;
      }
      const next = applyTrack(annWithKind, samples);
      anns = anns.map((a) => (a.id === ann.id ? next : a));
      lostRanges = { ...lostRanges, [ann.id]: result.lost };
      if (kind === "text" && result.targetText) {
        onToast(fmt($t.trim.annTextFollowDone, {
          text: result.targetText,
          coverage: Math.round(result.coverage * 100),
          lost: result.lost.length,
        }));
      } else {
        onToast(fmt($t.trim.annFollowDone, {
          coverage: Math.round(result.coverage * 100),
          lost: result.lost.length,
        }));
      }
      seek(ann.start);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      followProgress = null;
    }
  }

  /** 從跟丟缺口重新跟隨：用該標註自己的種類從缺口起點重跑補軌道。 */
  function refollowGap() {
    const gp = gapPrompt;
    gapPrompt = null;
    if (!gp) return;
    const ann = anns.find((a) => a.id === gp.annId);
    if (!ann) return;
    selectedAnnId = ann.id;
    selectedKf = null;
    seek(gp.start);
    const kind = ann.followKind && ann.followKind !== "none" ? ann.followKind : lastFollowKind;
    if (kind === "text" && ann.followPattern) {
      // 沿用確認過的文字/萬用，不再跳確認框
      void startFollow("text", true, { pattern: ann.followPattern, all: ann.followAll ?? false }, gp.start);
    } else {
      void startFollow(kind, true, undefined, gp.start);
    }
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
    } else if (key === " ") {
      // 空白鍵：按住+拖曳平移影片；放開且沒平移才播放/暫停
      e.preventDefault();
      if (!e.repeat) { spaceHeld = true; spacePanned = false; }
    } else if (key.toLowerCase() === "k") {
      e.preventDefault();
      togglePlay();
    } else if (key.toLowerCase() === "j" && e.shiftKey) {
      rate = stepPlaybackRate(rate, -1);
      if (videoEl) videoEl.playbackRate = rate;
    } else if (key.toLowerCase() === "l" && e.shiftKey) {
      rate = stepPlaybackRate(rate, 1);
      if (videoEl) videoEl.playbackRate = rate;
    } else if (key.toLowerCase() === "j") {
      seek(current - 5);
    } else if (key.toLowerCase() === "l") {
      seek(current + 5);
    } else if (key === "ArrowLeft") {
      e.preventDefault();
      stepFrames(e.shiftKey ? -10 : -1);
    } else if (key === "ArrowRight") {
      e.preventDefault();
      stepFrames(e.shiftKey ? 10 : 1);
    } else if (key.toLowerCase() === "i") {
      pushUndo();
      segments = setSelectionIn(segments, current, duration);
    } else if (key.toLowerCase() === "o") {
      pushUndo();
      segments = setSelectionOut(segments, current, duration);
    } else if (key.toLowerCase() === "s") {
      doSplit();
    } else if (key === "Delete" || key === "Backspace") {
      if (selectedKf) {
        const ann = anns.find((a) => a.id === selectedKf!.annId);
        if (ann) {
          pushUndo();
          updateAnn(deleteKeyframe(ann, selectedKf.t));
        }
        selectedKf = null;
      } else if (selectedAnnId) {
        deleteSelectedAnn();
      } else {
        doDelete();
      }
    } else if (key === "Home") {
      seek(segments[0]?.start ?? 0);
    } else if (key === "End") {
      seek(segments[segments.length - 1]?.end ?? duration);
    }
  }

  function onKeyUp(e: KeyboardEvent) {
    if (e.key !== " " || !spaceHeld) return;
    spaceHeld = false;
    if (!spacePanned && active && videoPath) togglePlay();
    spacePanned = false;
  }

  // 時間軸拖曳：播放頭 scrub / 雙把手選區。
  // scrub 時影片畫面同步跟手：播放先暫停（避免 playLoop 搶 current），
  // current 立即更新（播放頭/標註同步），video seek 以 rAF 節流跟上，放開恢復播放。
  let dragMode: "scrub" | "in" | "out" | null = null;
  let scrubWasPlaying = false;
  let scrubRaf = 0;
  let scrubPending: number | null = null;
  function seekScrub(t: number) {
    const target = clamp(t, 0, duration > 0 ? duration : Number.MAX_SAFE_INTEGER);
    current = target;
    scrubPending = target;
    if (scrubRaf) return;
    scrubRaf = requestAnimationFrame(() => {
      scrubRaf = 0;
      if (scrubPending !== null && videoEl) videoEl.currentTime = scrubPending;
      scrubPending = null;
    });
  }
  function beginScrub() {
    scrubWasPlaying = !!videoEl && !videoEl.paused;
    if (scrubWasPlaying) videoEl?.pause();
    gapPrompt = null;
  }
  function endScrub() {
    if (scrubRaf) cancelAnimationFrame(scrubRaf);
    scrubRaf = 0;
    scrubPending = null;
    if (videoEl) videoEl.currentTime = current;
    if (scrubWasPlaying) {
      scrubWasPlaying = false;
      videoEl?.play().then(() => playLoop()).catch(() => {});
    }
  }
  function timeFromEvent(e: PointerEvent, el: HTMLElement): number {
    const rect = el.getBoundingClientRect();
    const ratio = rect.width > 0 ? (e.clientX - rect.left) / rect.width : 0;
    return clamp(ratio, 0, 1) * duration;
  }
  function onTimelineDown(e: PointerEvent) {
    if (e.button !== 0 || duration <= 0) return;
    const el = e.currentTarget as HTMLElement;
    const handle = (e.target as HTMLElement).closest<HTMLElement>("[data-handle]")?.dataset.handle;
    dragMode = handle === "in" || handle === "out" ? handle : "scrub";
    if (dragMode !== "scrub") pushUndo();
    else beginScrub();
    el.setPointerCapture(e.pointerId);
    onTimelineMove(e);
  }
  function onTimelineMove(e: PointerEvent) {
    if (!dragMode) return;
    const t = timeFromEvent(e, e.currentTarget as HTMLElement);
    if (dragMode === "scrub") {
      seekScrub(t);
      const seg = segmentAt(segments, t);
      if (seg) selectedId = seg.id;
    } else if (dragMode === "in") {
      segments = setSelectionIn(segments, t, duration);
    } else {
      segments = setSelectionOut(segments, t, duration);
    }
  }
  function onTimelineUp() {
    if (dragMode === "scrub") endScrub();
    dragMode = null;
  }

  // 標註軌空白處同樣可 scrub（按住拖移，影片/播放頭/標註同步）
  function onAnnTrackDown(e: PointerEvent) {
    if (e.button !== 0 || duration <= 0) return;
    if ((e.target as HTMLElement).closest(".ann-block")) return;
    const el = e.currentTarget as HTMLElement;
    dragMode = "scrub";
    beginScrub();
    el.setPointerCapture(e.pointerId);
    seekScrub(timeFromEvent(e, el));
    const seg = segmentAt(segments, current);
    if (seg) selectedId = seg.id;
  }
  function onAnnTrackMove(e: PointerEvent) {
    if (dragMode !== "scrub") return;
    seekScrub(timeFromEvent(e, e.currentTarget as HTMLElement));
    const seg = segmentAt(segments, current);
    if (seg) selectedId = seg.id;
  }


  // 標註軌色塊：拖身移區間、拖邊 clip 長度、點選（未拖）跳播放頭
  let annDragTip = $state<{ x: number; y: number; text: string } | null>(null);
  function onAnnBlockDown(e: PointerEvent, ann: VideoAnnotation) {
    if (e.button !== 0) return; // 右鍵開選單，不拖曳
    e.stopPropagation();
    gapPrompt = null;
    const el = e.currentTarget as HTMLElement;
    const track = el.parentElement as HTMLElement;
    const rect = el.getBoundingClientRect();
    const edgeAttr = (e.target as HTMLElement).closest<HTMLElement>("[data-edge]")?.dataset.edge;
    const edge = edgeAttr === "start" || edgeAttr === "end" ? edgeAttr
      : e.clientX - rect.left < 12 ? "start"
      : rect.right - e.clientX < 12 ? "end" : "move";
    selectedAnnId = ann.id;
    selectedKf = null;
    pushUndo();
    const startX = e.clientX;
    const orig = { start: ann.start, end: ann.end };
    const trackW = track.getBoundingClientRect().width;
    const move = (ev: PointerEvent) => {
      const dt = trackW > 0 ? ((ev.clientX - startX) / trackW) * duration : 0;
      const cur = anns.find((a) => a.id === ann.id);
      if (!cur) return;
      if (edge === "move") {
        const len = orig.end - orig.start;
        const ns = clamp(orig.start + dt, 0, Math.max(0, duration - len));
        const shift = ns - orig.start;
        anns = anns.map((a) => a.id === ann.id ? {
          ...a, start: ns, end: ns + len,
          keyframes: a.keyframes.map((k) => ({ ...k, t: k.t + shift })),
        } : a);
      } else if (edge === "start") {
        setAnnInterval(cur, orig.start + dt, orig.end);
      } else {
        setAnnInterval(cur, orig.start, orig.end + dt);
      }
      const now = anns.find((a) => a.id === ann.id);
      if (now) {
        // 拖標註色塊時影片同步到該位置（拖身看起點、拖邊看該邊）
        seekScrub(edge === "end" ? now.end : now.start);
        annDragTip = {
          x: ev.clientX, y: ev.clientY,
          text: `${now.start.toFixed(1)}s – ${now.end.toFixed(1)}s（${(now.end - now.start).toFixed(1)}s）`,
        };
      }
    };
    const up = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      annDragTip = null;
      if (videoEl) videoEl.currentTime = current;
      // 沒拖動 = 點選：跳到區間起點（拖邊 clip 不跳，播放頭不被搶）
      if (Math.abs(ev.clientX - startX) < 3) seek(ann.start);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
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
    // 縮放時內層很寬，backing 寬度封頂避免超 canvas 上限，座標等比縮
    canvas.width = Math.min(8192, Math.round(w * dpr));
    canvas.height = Math.round(h * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.scale(canvas.width / w, dpr);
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
      onToast(fmt($t.trim.exported, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  const segmentArgs = () => segments.map((s) => ({ start: s.start, end: s.end }));
  async function svgToPngBase64(svg: string, w: number, h: number): Promise<string> {
    const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml;charset=utf-8" }));
    try {
      const img = await new Promise<HTMLImageElement>((resolve, reject) => {
        const i = new Image();
        i.onload = () => resolve(i);
        i.onerror = () => reject(new Error("標註渲染失敗"));
        i.src = url;
      });
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(w));
      canvas.height = Math.max(1, Math.round(h));
      canvas.getContext("2d")!.drawImage(img, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("標註渲染失敗"))), "image/png"));
      const buf = new Uint8Array(await blob.arrayBuffer());
      let bin = "";
      for (let i = 0; i < buf.length; i += 0x8000) {
        bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
      }
      return btoa(bin);
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  /** 組燒錄 payload：刪段重映射、靜態標註預渲染 PNG、遮罩軌跡。null=使用者取消。 */
  async function buildBurnPayload(): Promise<BurnPayloadArg | null> {
    if (anns.length === 0 || !info) return { images: [], masks: [] };
    const { pieces, dropped } = remapAnnotations(anns, segments, lostRanges, lostBehavior, duration);
    if (dropped.length > 0) {
      const msg = fmt($t.trim.annDroppedConfirm, { count: dropped.length });
      let proceed = true;
      try { proceed = window.confirm(msg); } catch { onToast(msg, true); }
      if (!proceed) return null;
    }
    const groups = groupStaticPieces(pieces, info.width, info.height);
    const maskPieces = pieces.filter(
      (piece) => piece.ann.kind === "mosaic" || piece.ann.kind === "blur");
    // 燒錄預檢（S2-9）：payload 項目數超上限先擋，不白渲染上千張 PNG 才被後端拒
    if (!burnItemCountOk(groups.length, maskPieces.length)) {
      onToast(fmt($t.trim.burnTooMany, {
        count: groups.length + maskPieces.length, max: MAX_BURN_ITEMS,
      }), true);
      return null;
    }
    const images: BurnPayloadArg["images"] = [];
    for (const group of groups) {
      if (!group.points || !group.bounds) {
        const svg = buildVideoAnnSvg(group.anns, group.anns[0].start, info.width, info.height);
        images.push({
          pngBase64: await svgToPngBase64(svg, info.width, info.height),
          start: group.outStart, end: group.outEnd,
          fadeIn: group.fadeIn, fadeOut: group.fadeOut, points: [],
        });
      } else {
        // 移動標註：PNG 以第一軌跡點幾何繪製，overlay 位置隨軌跡
        const ann = group.anns[0];
        const first = group.first!;
        const dx = first.x - ann.x - group.bounds.x;
        const dy = first.y - ann.y - group.bounds.y;
        const shifted: VideoAnnotation = {
          ...ann,
          x: first.x - group.bounds.x, y: first.y - group.bounds.y,
          width: first.width, height: first.height,
          x2: ann.x2 + dx, y2: ann.y2 + dy,
          points: ann.points.map((q) => ({ x: q.x + dx, y: q.y + dy })),
          keyframes: [{
            t: ann.start,
            x: first.x - group.bounds.x, y: first.y - group.bounds.y,
            width: first.width, height: first.height,
          }],
        };
        const svg = buildVideoAnnSvg(
          [shifted], shifted.start, group.bounds.width, group.bounds.height);
        images.push({
          pngBase64: await svgToPngBase64(svg, group.bounds.width, group.bounds.height),
          start: group.outStart, end: group.outEnd,
          fadeIn: group.fadeIn, fadeOut: group.fadeOut,
          points: group.points,
        });
      }
    }
    const masks: BurnPayloadArg["masks"] = maskPieces
      .map((piece) => ({
        kind: piece.ann.kind as "mosaic" | "blur",
        start: piece.outStart, end: piece.outEnd,
        fadeIn: piece.fadeIn, fadeOut: piece.fadeOut,
        points: piece.points,
      }));
    return { images, masks };
  }

  async function exportWithAnns(kind: "mp4" | "gif") {
    const payload = await buildBurnPayload();
    if (payload === null) return;
    const hasAnns = payload.images.length + payload.masks.length > 0;
    if (kind === "mp4") {
      await runExport(() =>
        api.exportSegments(videoPath!, segmentArgs(), preset, hasAnns ? payload : null));
    } else {
      await runExport(() =>
        api.exportGifSegments(
          videoPath!, segmentArgs(),
          Math.round(clamp(gifWidth, 160, 1920)),
          Math.round(clamp(gifFps, 1, 30)),
          hasAnns ? payload : null,
        ));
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
      <div class={["stage-row", trimMode === "edit" && annRailCollapsed && "rail-collapsed"]}>
      {#if trimMode === "edit"}
        <!-- 左側標註工具列（緊湊 2 欄格狀）：可折疊成圖示窄條，預覽模式隱藏；屬性浮窗貼左欄右側 -->
        <div class={["ann-rail card", annRailCollapsed && "collapsed"]}>
          <button
            class="small rail-toggle"
            onclick={toggleAnnRail}
            title={annRailCollapsed ? $t.trim.annRailExpand : $t.trim.annRailCollapse}
            aria-label={annRailCollapsed ? $t.trim.annRailExpand : $t.trim.annRailCollapse}
            aria-expanded={!annRailCollapsed}
          >{#if annRailCollapsed}<ChevronsRight size={16} />{:else}<ChevronsLeft size={16} />{/if}</button>
          <div class="rail-tools">
          {#each annTools as { id: toolId, icon: Icon, labelKey } (toolId)}
            {@const label = $t.trim[labelKey]}
            <button
              class={["small tool-btn rail-tool", annTool === toolId && "active-toggle"]}
              onclick={() => pickAnnTool(toolId as AnnTool)}
              aria-pressed={annTool === toolId}
              aria-label={label}
              title="{label} — {$t.trim.annHint}"
            ><Icon size={15} />{#if !annRailCollapsed}<span>{label}</span>{/if}</button>
          {/each}
          </div>
          <div class="rail-style">
            <label class="inline small muted" title={$t.trim.annColor}>
              {#if !annRailCollapsed}{$t.trim.annColor}{/if}
              <input type="color" bind:value={annColor} aria-label={$t.trim.annColor} />
            </label>
            {#if !annRailCollapsed}
              <label class="rail-slider small muted">{$t.trim.annStroke}
                <input type="range" min="2" max="24" step="1" bind:value={annStroke} aria-label={$t.trim.annStroke} />
              </label>
              <label class="rail-slider small muted">{$t.trim.annFont}
                <input type="range" min="20" max="120" step="2" bind:value={annFont} aria-label={$t.trim.annFont} />
              </label>
            {/if}
          </div>
          <div class="rail-whisper">
            <button
              class="small tool-btn rail-tool rail-whisper-btn"
              onclick={() => void startAutoSubtitle()}
              disabled={whisperBusy}
              aria-label={$t.trim.autoSubtitle}
              title={$t.trim.autoSubtitleHint}
            ><Speech size={15} />{#if !annRailCollapsed}<span>{$t.trim.autoSubtitle}</span>{/if}</button>
            <button
              class="small tool-btn rail-tool rail-whisper-btn"
              onclick={() => void exportSrt()}
              aria-label={$t.trim.exportSrt}
              title={$t.trim.exportSrtHint}
            ><FileDown size={15} />{#if !annRailCollapsed}<span>{$t.trim.exportSrt}</span>{/if}</button>
            {#if whisperDownload}
              <span class="small whisper-progress" role="status">
                {#if whisperDownload.stage === "verify"}{$t.trim.autoSubtitleVerifying}
                {:else if whisperDownload.stage === "extract" || whisperDownload.stage === "install"}{$t.trim.autoSubtitleInstalling}
                {:else if whisperDownload.part === "engine"}{fmt($t.trim.autoSubtitleDownloadingEngine, { percent: whisperDownload.percent, downloaded: fmtBytes(whisperDownload.downloaded), total: fmtBytes(whisperDownload.total) })}
                {:else if whisperDownload.part === "model"}{fmt($t.trim.autoSubtitleDownloadingModel, { percent: whisperDownload.percent, downloaded: fmtBytes(whisperDownload.downloaded), total: fmtBytes(whisperDownload.total) })}
                {:else}{fmt($t.trim.autoSubtitleDownloading, { percent: whisperDownload.percent, downloaded: fmtBytes(whisperDownload.downloaded), total: fmtBytes(whisperDownload.total) })}{/if}
              </span>
              <progress value={whisperDownload.percent} max="100"></progress>
              <button class="small" onclick={() => api.cancelWhisper()}>{$t.trim.autoSubtitleCancel}</button>
            {:else if whisperRun}
              <span class="small whisper-progress" role="status">
                {#if whisperRun.stage === "extract"}{$t.trim.autoSubtitleExtractingAudio}
                {:else}{fmt($t.trim.autoSubtitleRunning, { percent: whisperRun.percent })}{/if}
              </span>
              <progress value={whisperRun.percent} max="100"></progress>
              <button class="small" onclick={() => api.cancelWhisper()}>{$t.trim.autoSubtitleCancel}</button>
            {/if}
          </div>
        </div>
        {#if selectedAnn}
        <!-- 標註屬性浮窗：緊貼左欄右側浮出（absolute，不推擠影片），取消選取/✕ 收起 -->
        <div class="ann-props card">
          <div class="ann-props-head">
            <span class="small muted ann-props-title">{$t.trim.annPropsTitle}</span>
            <button class="small props-close" onclick={() => (selectedAnnId = null)}
              title={$t.trim.annPropsClose} aria-label={$t.trim.annPropsClose}><X size={14} /></button>
          </div>

          <div class="row wrap">
            {#if canFollow}
              {#if followProgress}
                <span class="small follow-progress" role="status">
                  {fmt($t.trim.annFollowRunning, { done: followProgress.done, total: followProgress.total })}
                </span>
                <progress value={followProgress.done} max={Math.max(1, followProgress.total)}></progress>
                <button class="small" onclick={() => api.cancelFaceTrack()}>{$t.trim.annFollowCancel}</button>
              {:else}
                <span class="small muted">{$t.trim.annFollowMode}</span>
                <button class={["small", selectedFollowKind === "none" && "active-toggle"]}
                  onclick={() => stopFollow()}
                  aria-pressed={selectedFollowKind === "none"}
                  title={$t.trim.annNoFollowHint} aria-label={$t.trim.annNoFollow}>
                  {$t.trim.annNoFollow}
                </button>
                <button class={["small", selectedFollowKind === "face" && "active-toggle"]}
                  onclick={() => startFollow("face", false)}
                  aria-pressed={selectedFollowKind === "face"}
                  title={$t.trim.annFaceFollowHint} aria-label={$t.trim.annFaceFollow}>
                  <ScanFace size={15} />{$t.trim.annFaceFollow}
                </button>
                {#if ocrSupported}
                  <button class={["small", selectedFollowKind === "text" && "active-toggle"]}
                    onclick={() => startFollow("text", false)}
                    aria-pressed={selectedFollowKind === "text"}
                    title={$t.trim.annTextFollowHint} aria-label={$t.trim.annTextFollow}>
                    <ScanText size={15} />{$t.trim.annTextFollow}
                  </button>
                {/if}
                <button class={["small", selectedFollowKind === "object" && "active-toggle"]}
                  onclick={() => startFollow("object", false)}
                  aria-pressed={selectedFollowKind === "object"}
                  title={$t.trim.annObjectFollowHint} aria-label={$t.trim.annObjectFollow}>
                  <BoxSelect size={15} />{$t.trim.annObjectFollow}
                </button>
                {#if selectedFollowKind !== "none"}<label class="inline small muted">{$t.trim.annLostBehavior}
                  <select value={lostBehavior} aria-label={$t.trim.annLostBehavior}
                    onchange={(e) => {
                      lostBehavior = e.currentTarget.value as LostBehavior;
                      const next = lostBehavior;
                      api.getSettings().then((st) => api.saveSettings({ ...st, lostBehavior: next })).catch(() => {});
                    }}>
                    <option value="stay">{$t.trim.annLostStay}</option>
                    <option value="hide">{$t.trim.annLostHide}</option>
                  </select>
                </label>
                {/if}
                {#if (lostRanges[selectedAnn.id]?.length ?? 0) > 0}
                  <span class="lost-hint small" role="status">{$t.trim.annLostHint}</span>
                {/if}
              {/if}
            {/if}
          </div>
          <div class="row wrap">
            <label class="inline small muted">{$t.trim.annStart}
              <input type="number" min="0" step="0.1" style="width:72px"
                value={intervalEdit?.id === selectedAnn.id && intervalEdit.field === "start" ? intervalEdit.text : selectedAnn.start.toFixed(1)}
                oninput={(e) => onIntervalInput(selectedAnn!, "start", e.currentTarget.value)}
                onblur={(e) => onIntervalBlur(selectedAnn!, "start", e.currentTarget.value)}
                aria-label={$t.trim.annStart} />
              {$t.trim.annSeconds}
            </label>
            <label class="inline small muted">{$t.trim.annEnd}
              <input type="number" min="0" step="0.1" style="width:72px"
                value={intervalEdit?.id === selectedAnn.id && intervalEdit.field === "end" ? intervalEdit.text : selectedAnn.end.toFixed(1)}
                oninput={(e) => onIntervalInput(selectedAnn!, "end", e.currentTarget.value)}
                onblur={(e) => onIntervalBlur(selectedAnn!, "end", e.currentTarget.value)}
                aria-label={$t.trim.annEnd} />
              {$t.trim.annSeconds}
            </label>
            {#if selectedAnn.kind === "text" || selectedAnn.kind === "subtitle"}
              <input type="text" style="min-width:180px" value={selectedAnn.text}
                onchange={(e) => updateAnn({ ...selectedAnn!, text: e.currentTarget.value }, true)}
                aria-label={$t.trim.annText} />
            {/if}
            {#if selectedAnn.kind === "step"}
              <input type="number" min="0" max="9999" style="width:64px" value={selectedAnn.value}
                onchange={(e) => updateAnn({ ...selectedAnn!, value: Math.round(Number(e.currentTarget.value) || 1) }, true)}
                aria-label={$t.trim.annStep} />
            {/if}
            <label class="inline small muted" title={$t.trim.annFadeHint}>
              <input type="checkbox" checked={selectedAnn.fade}
                onchange={(e) => updateAnn({ ...selectedAnn!, fade: e.currentTarget.checked })} />
              {$t.trim.annFade}
            </label>
            <button class="small" onclick={deleteSelectedAnn} aria-label={$t.trim.annDelete}>
              <Trash2 size={14} />{$t.trim.annDelete}
            </button>
          </div>
        </div>
        {/if}
      {/if}
      {#if textConfirm}
        <div class="text-confirm-backdrop" role="presentation"
          onclick={(e) => { if (e.target === e.currentTarget) textConfirm = null; }}>
          <div class="text-confirm" role="dialog" aria-modal="true" aria-label={$t.trim.annTextConfirmTitle}>
            <h3>{$t.trim.annTextConfirmTitle}</h3>
            <input
              class="text-confirm-input"
              bind:value={textConfirm.pattern}
              aria-label={$t.trim.annTextConfirmTitle}
              onkeydown={(e) => {
                if (isImeComposing(e)) return;
                if (e.key === "Enter") {
                  const tc = textConfirm; textConfirm = null;
                  if (tc && tc.pattern.trim()) void startFollow("text", tc.fromCurrent, { pattern: tc.pattern.trim(), all: tc.all });
                } else if (e.key === "Escape") textConfirm = null;
              }}
            />
            <p class="muted small">{$t.trim.annTextConfirmHint}</p>
            <label class="text-confirm-all" title={$t.trim.annTextConfirmAllHint}>
              <input type="checkbox" bind:checked={textConfirm.all} />
              {$t.trim.annTextConfirmAll}
            </label>
            <div class="row text-confirm-actions">
              <button onclick={() => (textConfirm = null)}>{$t.trim.annTextConfirmCancel}</button>
              <button class="primary" disabled={!textConfirm.pattern.trim()}
                onclick={() => {
                  const tc = textConfirm; textConfirm = null;
                  if (tc) void startFollow("text", tc.fromCurrent, { pattern: tc.pattern.trim(), all: tc.all });
                }}>{$t.trim.annTextConfirmStart}</button>
            </div>
          </div>
        </div>
      {/if}
      {#if whisperConfirm}
        <div class="text-confirm-backdrop" role="presentation"
          onclick={(e) => { if (e.target === e.currentTarget) whisperConfirm = null; }}>
          <div class="text-confirm" role="dialog" aria-modal="true" aria-label={$t.trim.autoSubtitleDownloadTitle}>
            <h3>{$t.trim.autoSubtitleDownloadTitle}</h3>
            <p class="muted small">{fmt($t.trim.autoSubtitleDownloadBody, { size: fmtBytes(whisperConfirm.downloadBytes) })}</p>
            {#if whisperConfirm.hint}<p class="muted small">{whisperConfirm.hint}</p>{/if}
            <div class="row text-confirm-actions">
              <button onclick={() => (whisperConfirm = null)}>{$t.trim.autoSubtitleDownloadCancel}</button>
              <button class="primary" onclick={() => void confirmWhisperDownload()}>{$t.trim.autoSubtitleDownloadStart}</button>
            </div>
          </div>
        </div>
      {/if}
      <div class="video-wrap" bind:this={videoWrapEl}
        onwheel={onVideoWheel}
        onpointerdowncapture={onVideoPointerDownCapture}
        ondblclickcapture={onVideoDblClickCapture}
        role="presentation"
      >
      <div class="video-stage" style="transform: translate({viewPan.x}px, {viewPan.y}px) scale({viewZoom})">
      <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
      <video
        bind:this={videoEl}
        bind:clientWidth={videoBoxW}
        bind:clientHeight={videoBoxH}
        {src}
        preload="metadata"
        aria-label={$t.trim.openVideo}
        onclick={togglePlay}
        oncontextmenu={onVideoContextMenu}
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
      {#if info && contentRect}
        <div
          class="ann-overlay"
          style="left:{contentRect.left}px;top:{contentRect.top}px;width:{contentRect.width}px;height:{contentRect.height}px"
          oncontextmenu={onVideoContextMenu}
          onpointerdown={(e) => { previewDown = e.button === 0 && trimMode === "preview" ? { x: e.clientX, y: e.clientY } : null; }}
          onpointerup={(e) => {
            if (trimMode !== "preview" || !previewDown) return;
            const moved = Math.hypot(e.clientX - previewDown.x, e.clientY - previewDown.y);
            previewDown = null;
            // 預覽拖曳編輯無反應要明講；單擊維持播放/暫停
            if (moved > 6) onToast($t.trim.annPreviewNoEdit, true);
            else togglePlay();
          }}
        >
          <AnnotationLayer
            annotations={anns}
            {lostRanges}
            {lostBehavior}
            {current}
            {duration}
            videoW={info.width}
            videoH={info.height}
            tool={annTool}
            color={annColor}
            strokeWidth={annStroke}
            fontSize={annFont}
            selectedId={selectedAnnId}
            previewMode={trimMode === "preview"}
            {viewZoom}
            videoEl={videoEl}
            onChange={onAnnsChange}
            onSelect={(id) => { selectedAnnId = id; selectedKf = null; }}
            onCorrectDrag={(span) => {
              if (lostRanges[span.annId]?.length) {
                lostRanges = { ...lostRanges,
                  [span.annId]: subtractRanges(lostRanges[span.annId], span.from, span.to) };
              }
              onToast(fmt($t.trim.annCorrected, {
                from: Math.min(span.from, span.to).toFixed(1),
                to: Math.max(span.from, span.to).toFixed(1),
              }));
            }}
            onEmptyDoubleClick={togglePlay}
            onToolDone={(shift) => { if (!shift) annTool = "select"; }}
            onContextMenu={onAnnContextMenu}
          />
        </div>
      {/if}
      </div>
      <div class="view-zoom-bar" role="group" aria-label={$t.trim.videoZoom}>
        <button class="small" onclick={() => setViewZoom(viewZoom / 1.25)} disabled={viewZoom <= 1}
          title={$t.trim.videoZoomHint} aria-label="{$t.trim.videoZoom} -"><ZoomOut size={14} /></button>
        <span class="small time">{Math.round(viewZoom * 100)}%</span>
        <button class="small" onclick={() => setViewZoom(viewZoom * 1.25)} disabled={viewZoom >= 8}
          title={$t.trim.videoZoomHint} aria-label="{$t.trim.videoZoom} +"><ZoomIn size={14} /></button>
        <button class="small" onclick={resetView} disabled={viewZoom <= 1}
          title={$t.trim.videoZoomFit} aria-label={$t.trim.videoZoomFit}><Maximize size={14} /></button>
      </div>
      </div>

      </div>

    {/if}

    <div class="card controls">
      <!-- 時間軸縮放：Ctrl+滾輪（游標中心）/ 滑桿 / 全覽 -->
      <div class="row tl-zoom-row">
        <span class="muted small">{$t.trim.timelineZoom}</span>
        <button class="small" onclick={() => setTlZoom(tlZoom / 1.5)} disabled={tlZoom <= 1}
          aria-label="{$t.trim.timelineZoom} -"><ZoomOut size={14} /></button>
        <input
          type="range" min="1" max={maxTimelineZoom(duration)} step="0.1" value={tlZoom}
          oninput={(e) => setTlZoom(Number(e.currentTarget.value))}
          style="width:140px" aria-label={$t.trim.timelineZoom}
        />
        <button class="small" onclick={() => setTlZoom(tlZoom * 1.5)}
          disabled={tlZoom >= maxTimelineZoom(duration)}
          aria-label="{$t.trim.timelineZoom} +"><ZoomIn size={14} /></button>
        <span class="muted small time">{tlZoom.toFixed(1)}x</span>
        <button class="small" onclick={() => setTlZoom(1)} disabled={tlZoom <= 1}>{$t.trim.timelineZoomFit}</button>
      </div>
      <!-- 時間軸：刻度 + 縮圖軌 + 波形 + 段/把手/播放頭；縮放時內層變寬水平捲動 -->
      <div class="tl-scroll" bind:this={tlScrollEl} onwheel={onTlWheel}>
      <div class="tl-inner" style="width:{tlZoom * 100}%">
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

      <!-- 標註軌：色塊拖移時間/拖邊改長度、關鍵幀點（預覽模式隱藏） -->
      {#if anns.length > 0 && trimMode === "edit"}
        <div class="ann-track" style="height:{annLaneCount * 24 + 4}px"
          onpointerdown={onAnnTrackDown}
          onpointermove={onAnnTrackMove}
          onpointerup={onTimelineUp}
          onpointercancel={onTimelineUp}
          role="slider" aria-label={$t.trim.duration} aria-valuemin="0" aria-valuemax={duration} aria-valuenow={current} tabindex="-1">
          {#each anns as ann (ann.id)}
            {@const lane = annLanes.get(ann.id) ?? 0}
            <div
              class={["ann-block", ann.id === selectedAnnId && "selected"]}
              style="left:{pct(ann.start)}%;width:{Math.max(1.5, pct(ann.end) - pct(ann.start))}%;top:{lane * 24 + 2}px;background:{ann.color}"
              role="button"
              tabindex="0"
              aria-label="{ann.kind} {fmtTime(ann.start)}-{fmtTime(ann.end)}"
              onpointerdown={(e) => onAnnBlockDown(e, ann)}
              oncontextmenu={(e) => onAnnBlockContextMenu(e, ann)}
            >
              <span class="ann-edge left" data-edge="start" title={$t.trim.annClipHint}></span>
              <span class="ann-edge right" data-edge="end" title={$t.trim.annClipHint}></span>
              <span class="ann-block-label">{ann.kind === "text" || ann.kind === "subtitle" ? ann.text || ann.kind : ann.kind}</span>
              {#each lostRanges[ann.id] ?? [] as lost (lost.start)}
                <span
                  class="lost-seg"
                  style="left:{ann.end > ann.start ? ((lost.start - ann.start) / (ann.end - ann.start)) * 100 : 0}%;width:{ann.end > ann.start ? ((lost.end - lost.start) / (ann.end - ann.start)) * 100 : 0}%"
                  role="button"
                  tabindex="-1"
                  aria-label="lost {fmtTime(lost.start)}"
                  title={$t.trim.annLostHint}
                  onpointerdown={(e) => {
                    e.stopPropagation();
                    selectedAnnId = ann.id;
                    selectedKf = null;
                    seek(lost.start);
                    gapPrompt = { annId: ann.id, start: lost.start, end: lost.end, x: e.clientX, y: e.clientY };
                  }}
                ></span>
              {/each}
              {#each ann.keyframes as kf (kf.t)}
                <span
                  class={["kf-dot", selectedKf?.annId === ann.id && Math.abs(selectedKf.t - kf.t) < 0.02 && "selected"]}
                  style="left:{ann.end > ann.start ? ((kf.t - ann.start) / (ann.end - ann.start)) * 100 : 0}%"
                  role="button"
                  tabindex="-1"
                  aria-label="keyframe {fmtTime(kf.t)}"
                  onpointerdown={(e) => {
                    e.stopPropagation();
                    selectedAnnId = ann.id;
                    selectedKf = { annId: ann.id, t: kf.t };
                    seek(kf.t);
                  }}
                ></span>
              {/each}
            </div>
          {/each}
          <div class="playhead" style="left:{pct(current)}%"></div>
        </div>
      {/if}

      </div>
      </div>

      {#if gapPrompt}
        <div class="gap-prompt" style="left:{gapPrompt.x}px;top:{gapPrompt.y - 44}px" role="dialog" aria-label={$t.trim.annFollowRefollowGap}>
          <button class="small primary" onclick={refollowGap}>{$t.trim.annFollowRefollowGap}</button>
          <button class="small" onclick={() => (gapPrompt = null)} aria-label={$t.trim.annPropsClose}><X size={13} /></button>
        </div>
      {/if}
      {#if annDragTip}
        <div class="ann-drag-tip" style="left:{annDragTip.x + 12}px;top:{annDragTip.y - 28}px">{annDragTip.text}</div>
      {/if}

      <!-- 播放控制 -->
      <div class="row wrap">
        <button onclick={togglePlay} disabled={previewUnsupportedExt} aria-label={playing ? $t.trim.pause : $t.trim.play}>
          {#if playing}<Pause size={16} />{$t.trim.pause}{:else}<Play size={16} />{$t.trim.play}{/if}
        </button>
        <!-- 編輯/預覽切換：放播放鈕旁、樣式明顯；預覽效果＝匯出 MP4 -->
        <div class="mode-seg" role="group" aria-label="{$t.trim.modeEdit}/{$t.trim.modePreview}">
          <button
            class={trimMode === "edit" ? "mode-on" : ""}
            onclick={() => setTrimMode("edit")}
            aria-pressed={trimMode === "edit"}
          ><Pencil size={15} />{$t.trim.modeEdit}</button>
          <button
            class={trimMode === "preview" ? "mode-on" : ""}
            onclick={() => setTrimMode("preview")}
            aria-pressed={trimMode === "preview"}
            title={$t.trim.previewEqualsExport}
          ><Eye size={15} />{$t.trim.modePreview}</button>
        </div>
        {#if trimMode === "preview"}
          <span class="muted small">{$t.trim.previewEqualsExport}</span>
        {/if}
        <span class="time muted">{fmtTime(current)} / {fmtTime(duration)}{#if frameFlash} <strong>{frameFlash}</strong>{/if}</span>
        <span class="muted small">
          {$t.trim.keptDuration} {fmtTime(kept)} · {fmt($t.trim.segmentCount, { count: segments.length })}
        </span>
        <button class="small" onclick={doSplit} aria-label={$t.trim.split}><Scissors size={14} />{$t.trim.split}</button>
        <button class="small" onclick={doDelete} disabled={segments.length <= 1} aria-label={$t.trim.deleteSegment}>
          <Trash2 size={14} />{$t.trim.deleteSegment}
        </button>
        <button class="small" onclick={undo} aria-label={$t.trim.undo}><Undo2 size={14} />{$t.trim.undo}</button>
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
            {#each PLAYBACK_RATES as r (r)}
              <option value={r}>{r}x</option>
            {/each}
          </select>
        </label>
        <button class={["small", loop && "active-toggle"]} onclick={() => (loop = !loop)} aria-pressed={loop} aria-label={$t.trim.loop}>
          <Repeat size={14} />{$t.trim.loop}
        </button>
      </div>
      <div class="muted small">{$t.trim.shortcutsHint}</div>

      <!-- 匯出：MP4 / GIF 分 tab，各自預設與大小估計，版面不亂 -->
      <div class="export-tabs">
        <div class="row wrap">
          <div class="mode-seg" role="tablist" aria-label="{$t.trim.exportTabMp4}/{$t.trim.exportTabGif}">
            <button
              role="tab"
              aria-selected={exportTab === "mp4"}
              class={exportTab === "mp4" ? "mode-on" : ""}
              onclick={() => (exportTab = "mp4")}
            >{$t.trim.exportTabMp4}</button>
            <button
              role="tab"
              aria-selected={exportTab === "gif"}
              class={exportTab === "gif" ? "mode-on" : ""}
              onclick={() => (exportTab = "gif")}
            >{$t.trim.exportTabGif}</button>
          </div>
          <span class="spacer"></span>
          <button disabled={busy} onclick={grabFrame} aria-label={$t.trim.grabFrame}>
            <ImageDown size={16} />{$t.trim.grabFrame} ({fmtTime(current)})
          </button>
        </div>
        {#if exportTab === "mp4"}
          <div class="row wrap export-row" role="tabpanel">
            <div class="preset-group" role="group" aria-label={$t.trim.exportMp4}>
              <button class={preset === "original" ? "active-toggle" : ""} onclick={() => (preset = "original")}>{$t.trim.presetOriginal}</button>
              <button class={preset === "720p" ? "active-toggle" : ""} onclick={() => (preset = "720p")}>{$t.trim.preset720}</button>
              <button class={preset === "480p" ? "active-toggle" : ""} onclick={() => (preset = "480p")}>{$t.trim.preset480}</button>
            </div>
            <button
              class="primary"
              disabled={busy || segments.length === 0}
              onclick={() => exportWithAnns("mp4")}
              aria-label={$t.trim.exportMp4}
            >
              <Scissors size={16} />{$t.trim.exportMp4}
            </button>
            <span class="muted small">
              {fmt($t.trim.estimatedSize, { size: fmtBytes(mp4Estimate) })}
              · {anns.length > 0 ? $t.trim.annBurnHint : segments.length <= 1 && preset === "original" ? $t.trim.fastCopyHint : $t.trim.reencodeHint}
            </span>
          </div>
        {:else}
          <div class="row wrap export-row" role="tabpanel">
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
              class="primary"
              disabled={busy || segments.length === 0}
              onclick={() => exportWithAnns("gif")}
              aria-label={$t.trim.gif}
            >
              {$t.trim.gif}
            </button>
            <span class="muted small">{fmt($t.trim.estimatedSize, { size: fmtBytes(gifEstimate) })}</span>
          </div>
        {/if}
      </div>
    </div>
  {/if}

  {#if ctxMenu}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="ctx-menu"
      role="menu"
      tabindex="-1"
      style="left:{ctxMenu.x}px;top:{ctxMenu.y}px"
      onpointerdown={(e) => e.stopPropagation()}
      oncontextmenu={(e) => e.preventDefault()}
      onkeydown={(e) => {
        // 鍵盤基本可達：上下移動焦點、Esc 關閉（Enter 由 button 原生觸發）
        const items = [...(e.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>(
          ":scope > .ctx-item:not(:disabled), :scope > .ctx-sub > .ctx-item:not(:disabled)")];
        const idx = items.indexOf(document.activeElement as HTMLButtonElement);
        if (e.key === "ArrowDown") {
          e.preventDefault();
          items[(idx + 1) % items.length]?.focus();
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          items[(idx - 1 + items.length) % items.length]?.focus();
        } else if (e.key === "Escape") {
          ctxMenu = null;
        }
      }}
      {@attach (node) => {
        node.querySelector<HTMLButtonElement>(".ctx-item:not(:disabled)")?.focus();
      }}
    >
      {#each ctxMenu.items as item, i (i)}
        {#if item === "sep"}
          <div class="ctx-sep"></div>
        {:else if item.children}
          <div class="ctx-sub">
            <button class="ctx-item" role="menuitem" aria-haspopup="menu">
              <span>{item.label}</span><span class="ctx-arrow">›</span>
            </button>
            <div class="ctx-submenu" role="menu">
              {#each item.children as child, j (j)}
                {#if child !== "sep"}
                  <button
                    class={["ctx-item", child.danger && "danger"]}
                    role="menuitem"
                    disabled={child.disabled}
                    onclick={() => { ctxMenu = null; child.action?.(); }}
                  >
                    <span class="ctx-check">{child.checked ? "✓" : ""}</span>
                    <span>{child.label}</span>
                  </button>
                {/if}
              {/each}
            </div>
          </div>
        {:else}
          <button
            class={["ctx-item", item.danger && "danger"]}
            role="menuitem"
            disabled={item.disabled}
            onclick={() => { ctxMenu = null; item.action?.(); }}
          >
            <span class="ctx-check">{item.checked ? "✓" : ""}</span>
            <span>{item.label}</span>
            {#if item.shortcut}<kbd>{item.shortcut}</kbd>{/if}
          </button>
        {/if}
      {/each}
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
  /* 選取/啟用態：淡填色 + 2px accent 邊框 + 底指示條；
     與 primary 動作按鈕（實心 accent 白字）明確區隔。
     一般按鈕：描邊 + 底色（全域 button），未選取工具也有邊框。 */
  .active-toggle {
    background: var(--accent-soft);
    color: var(--text);
    border: 2px solid var(--accent);
    box-shadow: inset 0 -3px 0 var(--accent);
    font-weight: 700;
  }
  /* 選取標註的屬性浮窗：緊貼左欄右側浮出（absolute overlay，不推擠影片），
     選取出現、取消選取/✕ 收起；小視窗 max-height 內捲不溢出 */
  .ann-props {
    position: absolute; top: 0; z-index: 30;
    left: calc(var(--rail-w, 168px) + 20px);
    width: 224px; max-width: calc(100% - var(--rail-w, 168px) - 28px);
    max-height: calc(100vh - 24px); overflow-y: auto;
    display: flex; flex-direction: column; gap: 8px;
    padding: 10px; box-shadow: 0 8px 28px rgba(0, 0, 0, 0.35);
  }
  .ann-props-head { display: flex; align-items: center; justify-content: space-between; }
  .ann-props-title { font-weight: 700; }
  .props-close { padding: 2px 5px; }
  .ann-props .row { flex-direction: column; align-items: stretch; gap: 6px; }
  .ann-props .row button { justify-content: flex-start; }
  .ann-props input[type="number"], .ann-props input[type="text"] { width: 100% !important; min-width: 0 !important; box-sizing: border-box; }
  .ann-props progress { width: 100%; }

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
    box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.5), inset 0 -3px 0 var(--accent);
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

  .stage-row { display: flex; gap: 12px; align-items: stretch; position: relative; --rail-w: 168px; }
  .stage-row.rail-collapsed { --rail-w: 54px; }
  .video-wrap { position: relative; flex: 1; min-width: 0; overflow: hidden; border-radius: var(--radius); }
  .video-stage { transform-origin: 0 0; }
  .view-zoom-bar {
    position: absolute; top: 8px; right: 8px; z-index: 5;
    display: flex; align-items: center; gap: 4px;
    background: rgba(0,0,0,0.55); border-radius: 8px; padding: 3px 6px;
  }
  .view-zoom-bar .time { color: #fff; min-width: 40px; text-align: center; }
  /* 左側標註工具列（緊湊）：工具 2 欄格狀圖示+小標籤，折疊成圖示窄條 */
  .ann-rail {
    width: 168px; flex: none; display: flex; flex-direction: column; gap: 6px;
    padding: 8px; align-self: flex-start;
    position: sticky; top: 0; max-height: calc(100vh - 24px); overflow-y: auto;
  }
  .ann-rail.collapsed { width: 54px; }
  .ann-rail .rail-toggle { align-self: flex-end; padding: 4px 6px; }
  .ann-rail.collapsed .rail-toggle { align-self: center; }
  .rail-tools { display: grid; grid-template-columns: 1fr 1fr; gap: 5px; }
  .ann-rail.collapsed .rail-tools { grid-template-columns: 1fr; }
  .rail-tool {
    justify-content: flex-start; width: 100%; min-width: 0;
    padding: 6px 7px; font-size: 12px; gap: 5px; white-space: nowrap;
  }
  .rail-tool span { overflow: hidden; text-overflow: ellipsis; }
  .ann-rail.collapsed .rail-tool { justify-content: center; padding: 7px 0; }
  /* 顏色/線寬/字級緊湊同行：標籤與控制同列 */
  .rail-style {
    display: flex; flex-direction: column; gap: 6px;
    border-top: 1px solid var(--border); padding-top: 8px; margin-top: 2px;
  }
  .rail-style .inline { justify-content: space-between; }
  .rail-slider { display: flex; align-items: center; gap: 6px; white-space: nowrap; }
  .rail-slider input { flex: 1; min-width: 0; }
  .rail-whisper {
    display: flex; flex-direction: column; gap: 5px;
    border-top: 1px solid var(--border); padding-top: 8px; margin-top: 2px;
  }
  .rail-whisper-btn { justify-content: flex-start; }
  .ann-rail.collapsed .rail-whisper-btn { justify-content: center; padding: 7px 0; }
  .whisper-progress { overflow-wrap: anywhere; }
  .rail-whisper progress { width: 100%; }
  /* 時間軸縮放捲動區 */
  .tl-scroll { overflow-x: auto; overflow-y: hidden; }
  .tl-inner { min-width: 100%; display: flex; flex-direction: column; gap: 6px; }
  .tl-zoom-row { gap: 8px; }
  .ann-overlay { position: absolute; }
  .ann-track {
    position: relative;
    border: 1px solid var(--border, rgba(128, 128, 128, 0.35));
    border-radius: var(--radius);
    background: rgba(128, 128, 128, 0.08);
    overflow: hidden;
  }
  .ann-block {
    position: absolute; height: 20px; border-radius: 4px;
    cursor: grab; opacity: 0.85; min-width: 14px;
    display: flex; align-items: center; overflow: visible;
  }
  .ann-block.selected {
    opacity: 1; outline: 2px solid var(--accent); outline-offset: -2px;
    box-shadow: inset 0 -3px 0 var(--accent);
  }
  .ann-block-label {
    font-size: 10px; color: #fff; padding: 0 6px; white-space: nowrap;
    overflow: hidden; text-overflow: ellipsis; pointer-events: none;
    text-shadow: 0 1px 2px rgba(0,0,0,0.6);
  }
  .ann-edge {
    position: absolute; top: 0; bottom: 0; width: 14px; z-index: 3;
    cursor: ew-resize; touch-action: none;
  }
  .ann-edge.left { left: 0; border-radius: 4px 0 0 4px; }
  .ann-edge.right { right: 0; border-radius: 0 4px 4px 0; }
  .ann-edge::after {
    content: ""; position: absolute; top: 4px; bottom: 4px; width: 3px;
    border-radius: 2px; background: rgba(255,255,255,0.9);
    box-shadow: 0 0 2px rgba(0,0,0,0.6);
  }
  .ann-edge.left::after { left: 3px; }
  .ann-edge.right::after { right: 3px; }
  .ann-block:hover .ann-edge, .ann-block.selected .ann-edge {
    background: rgba(0,0,0,0.25);
  }
  .ann-drag-tip {
    position: fixed; z-index: 50; pointer-events: none;
    background: rgba(0,0,0,0.85); color: #fff; font-size: 12px;
    padding: 3px 8px; border-radius: 4px; font-variant-numeric: tabular-nums;
  }
  .gap-prompt {
    position: fixed; z-index: 60; transform: translateX(-50%);
    display: flex; gap: 4px; align-items: center;
    background: var(--surface, #222); border: 1px solid var(--border);
    border-radius: 8px; padding: 4px; box-shadow: 0 4px 16px rgba(0,0,0,0.35);
  }
  .lost-hint { color: #dc2626; font-weight: 600; }
  .follow-progress { font-variant-numeric: tabular-nums; font-weight: 600; }
  .text-confirm-backdrop {
    position: fixed; inset: 0; z-index: 60; display: grid; place-items: center;
    background: rgba(0, 0, 0, 0.45);
  }
  .text-confirm {
    width: min(420px, calc(100vw - 32px)); padding: 16px; border-radius: 12px;
    background: var(--surface, #1f2430); color: var(--text, #eee);
    border: 1px solid var(--border, #444); box-shadow: 0 12px 40px rgba(0,0,0,0.5);
    display: flex; flex-direction: column; gap: 10px;
  }
  .text-confirm h3 { margin: 0; font-size: 15px; }
  .text-confirm-input { width: 100%; font-size: 16px; padding: 8px 10px; box-sizing: border-box; }
  .text-confirm-all { display: flex; align-items: center; gap: 8px; cursor: pointer; }
  .text-confirm-actions { justify-content: flex-end; gap: 8px; }
  /* 跟丟缺口：深底紅斜紋＋紅框，一眼看出這段標註消失、要自己補 */
  .lost-seg {
    position: absolute; top: 0; bottom: 0; min-width: 3px;
    background: repeating-linear-gradient(45deg, rgba(220,38,38,0.95) 0 4px, rgba(0,0,0,0.72) 4px 8px);
    box-shadow: inset 0 0 0 1.5px #dc2626;
    cursor: pointer; z-index: 1;
  }
  .kf-dot {
    position: absolute; top: 50%; width: 13px; height: 13px;
    margin: -6.5px 0 0 -6.5px; background: #fff;
    transform: rotate(45deg); cursor: pointer; z-index: 2;
    border: 1px solid rgba(0,0,0,0.5);
  }
  .kf-dot.selected { background: var(--accent); border: 2px solid #fff; }
  /* 編輯/預覽 segmented：大顆、選中實心 accent 白字，未選描邊，一眼分清 */
  .mode-seg {
    display: flex; gap: 0; border: 2px solid var(--accent);
    border-radius: var(--radius); overflow: hidden;
  }
  .mode-seg button {
    border: none; border-radius: 0; padding: 7px 16px;
    font-size: 14px; font-weight: 600; background: var(--surface, transparent);
  }
  .mode-seg button + button { border-left: 2px solid var(--accent); }
  .mode-seg button.mode-on {
    background: var(--accent); color: #fff; font-weight: 800;
    box-shadow: none;
  }
  .export-tabs { display: flex; flex-direction: column; gap: 10px; }
  /* 右鍵 app 選單：同編輯器 ctx-menu 視覺，fixed 定位跟游標 */
  .ctx-menu {
    position: fixed; z-index: 80; width: 224px; padding: 5px;
    background: var(--surface); border: 1px solid var(--border); border-radius: 10px;
    box-shadow: 0 10px 32px rgba(0,0,0,0.22);
    display: flex; flex-direction: column; gap: 1px;
  }
  .ctx-item {
    border: none; background: transparent; justify-content: flex-start;
    padding: 7px 10px; border-radius: 7px; font-size: 13.5px; text-align: left;
    width: 100%;
  }
  .ctx-item:hover:not(:disabled), .ctx-item:focus-visible { background: var(--accent-soft); }
  .ctx-item.danger { color: var(--danger); }
  .ctx-item kbd { color: var(--muted); font-size: 11px; font-family: inherit; margin-left: auto; }
  .ctx-check { width: 16px; flex: none; color: var(--accent); font-weight: 800; }
  .ctx-arrow { margin-left: auto; color: var(--muted); }
  .ctx-sep { height: 1px; background: var(--border); margin: 4px 6px; }
  .ctx-sub { position: relative; }
  .ctx-submenu {
    display: none; position: absolute; left: calc(100% + 2px); top: -5px;
    width: 140px; padding: 5px;
    background: var(--surface); border: 1px solid var(--border); border-radius: 10px;
    box-shadow: 0 10px 32px rgba(0,0,0,0.22);
    flex-direction: column; gap: 1px;
  }
  .ctx-sub:hover .ctx-submenu, .ctx-sub:focus-within .ctx-submenu { display: flex; }
</style>
