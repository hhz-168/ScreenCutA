<script lang="ts">
  import { onMount, onDestroy, tick, untrack } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { isImeComposing } from "$lib/ime";
  import { api } from "$lib/api";
  import { captureFileName } from "$lib/util";
  import { createSerialQueue, isOutsideScreenshotDirError } from "$lib/autosave";
  import {
    History, boundsOf, buildCompositeSvg, buildExportSvg, cloneAnnotations, contentBounds,
    estimateTextSize, exportSizeOk, fitCamera, mosaicGrid,
    newId, nextStepValue, parseProject, parseSidecar, resizeAnnotation, resizeBounds,
    serializeProject, serializeSidecar, simplifyPoints, tornPaperPath, translateAnnotation,
    arrowHeadPoints, annotationSummary, reorderAnnotations, wrapTextLines,
    curvePath, elbowPath, elbowPoints, elbowAxisForOffset, nearAnnotationPath, lineArrowHead, zoomCameraAt,
    documentPoint, cutSelectionBounds, isCutSelectionTooSmall, buildCutSvg,
    scrollAxisGeometry, clampScrollPos, wheelDeltaPx, type ScrollAxis,
    groupLabelPosition, resolveExportImagePath, offsetOcrLines, type OcrLineResult,
    sanitizeToolDefaults, DEFAULT_TOOL_DEFAULTS, sanitizeStepValue,
    ALL_TORN_SIDES, NO_TORN_SIDES, anyTornSide, sanitizeTornSides,
    createGroup, ungroup, leaveGroup, normalizeGroups, groupMembers, groupBounds, isWholeGroupSelected,
    groupContextActions, objectContextGroupAction,
    scaleAnnotations, moveSelectionLayer, cloneForPaste, isLocked, isVisible,
    selectedGroupIds, preparePastePackage, sanitizePastePackage,
    type Annotation, type Bounds, type ExportOptions, type Group, type Handle,
    type Point, type Tool, type TextAnnotation, type ToolDefault, type TornSides,
  } from "$lib/editor-model";

  type CurveAnnotation = Extract<Annotation, { kind: "curve" }>;
  type ElbowAnnotation = Extract<Annotation, { kind: "elbow" }>;
  type ImageAnnotation = Extract<Annotation, { kind: "image" }>;
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import {
    setInternalClipboard, getInternalClipboard, clearInternalClipboard, decidePaste, decideCopy,
  } from "$lib/clipboard";
  import {
    Download, ImagePlus, MousePointer2, Square,
    PaintBucket, Circle, Type, ArrowUpRight, ListOrdered, Pencil, Grid2x2,
    Undo2, Redo2, Copy, CopyPlus, Maximize, Layers, Eye, EyeOff,
    Lock, LockOpen, GripVertical, StickyNote,
    Spline, Waypoints, ClipboardPaste, Bookmark, RotateCcw, Group as GroupIcon,
    ChevronRight, ChevronDown, Crop, ScanText, ScanSearch, X,
  } from "@lucide/svelte";

  // imagePath：截圖分頁（標註自動存 sidecar）；scenePath：.screencut.json 專案檔（自動寫回原檔，無開啟/儲存按鈕）。
  // active：keep-alive/分頁下是否顯示中；onDirtyChange：未存狀態回報父層。
  let {
    imagePath = null,
    scenePath = null,
    active = true,
    onToast,
    onOpenImage,
    onDirtyChange,
    toolDefaults: toolDefaultsProp = null,
    onToolDefaultsChange,
    layersOpen = false,
    onLayersOpenChange,
    onCaptureEditor,
  }: {
    imagePath?: string | null;
    scenePath?: string | null;
    active?: boolean;
    /** 圖層面板開關（父層持有，session 內跨分頁記住；預設關閉不 selected）。 */
    layersOpen?: boolean;
    onLayersOpenChange?: (open: boolean) => void;
    /** 工具列「裁切」框選完成：框選區域壓平成新圖存檔，父層開新分頁。 */
    onCaptureEditor?: (path: string) => void;
    onToast: (msg: string, isError?: boolean) => void;
    onOpenImage?: (path: string) => void;
    onDirtyChange?: (dirty: boolean) => void;
    /** 父層持久化的 per-tool 預設值（settings.toolDefaults）；變更以 onToolDefaultsChange 回報。 */
    toolDefaults?: Record<string, ToolDefault> | null;
    onToolDefaultsChange?: (defaults: Record<string, ToolDefault>) => void;
  } = $props();

  const COLORS = ["#e11d48", "#f59e0b", "#16a34a", "#2563eb", "#7c3aed", "#000000", "#ffffff", "#6b7280"];
  const PAPER_COLORS = ["#fef3c7", "#ffffff", "#fce7f3", "#dbeafe", "#dcfce7", "#ffedd5"];
  const HANDLES: Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

  let viewport: HTMLDivElement | undefined = $state();
  let wrapEl: HTMLDivElement | undefined = $state();
  let loaded = $state(false);
  let loadError = $state("");
  let busy = $state(false);
  let baseName = "screencut";
  // 無界畫布：第一張截圖只是普通圖片物件，沒有底圖狀態。
  let viewportW = $state(0);
  let viewportH = $state(0);
  // 匯出選項：範圍一律全部內容；邊距/背景/格式是匯出專用參數，
  // 不放工具列，按「匯出圖檔」跳對話框選，記住上次（settings 持久化）。
  let exportPadding = $state(0);
  let exportBackground = $state<NonNullable<ExportOptions["background"]>>("transparent");
  let exportFormat = $state<"png" | "jpg">("png");
  let exportDialogOpen = $state(false);
  // clipPath id 需跨 keep-alive 多個 Editor 實例唯一
  const clipUid = `sc-${Math.random().toString(36).slice(2, 9)}`;
  function clipIdFor(id: string): string {
    return `${clipUid}-${id.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
  }

  let annotations = $state<Annotation[]>([]);
  let groups = $state<Group[]>([]);
  /**
   * 群組圖層選取：非 null 表示選的是群組圖層本身（selectedIds＝全成員），
   * 整組移動/縮放/刪除/圖層順序成立；點成員則 selectedGroupId=null、
   * 只選該成員，可單獨拖拉/調屬性。成員在群組圖層下相對運動、彼此獨立。
   */
  let selectedGroupId = $state<string | null>(null);
  let collapsedGroupIds = $state<string[]>([]);
  let renamingGroupId = $state<string | null>(null);
  let renameGroupValue = $state("");
  let selectedIds = $state<string[]>([]);
  // Ken 要求：截完圖進編輯器預設選取工具（新分頁新 Editor 實例即選取；切既有分頁保留該分頁工具）
  let tool = $state<Tool>("select");
  /**
   * cut 框選模式（工具列「裁切」）：畫布拖拉框選編輯器內區域，框選期間
   * 群組範圍框/tab 與選取輔助隱藏；放開完成擷取開新分頁，Esc/右鍵取消。
   */
  let cutMode = $state(false);
  /** 框選用途：capture=裁切開新分頁；ocr=框選辨識文字（複用同一框選模式）。 */
  let cutPurpose = $state<"capture" | "ocr">("capture");
  let cutDrag = $state<{ start: Point; current: Point } | null>(null);
  // OCR：平台能力（Windows 才支援，mac 二期/Linux 隱藏入口）、結果面板（右側，與圖層同側切換）
  let ocrSupported = $state(false);
  let ocrPanelOpen = $state(false);
  let ocrBusy = $state(false);
  let ocrError = $state("");
  let ocrEngine = $state("");
  let ocrLines = $state<OcrLineResult[]>([]);
  let ocrHighlight = $state<number | null>(null);
  const cutBounds = $derived(
    cutDrag ? cutSelectionBounds(cutDrag.start, cutDrag.current) : null);
  let scale = $state(1);
  let pan = $state<Point>({ x: 0, y: 0 });
  let fitMode = true;
  // 捲軸：範圍=內容 bounds＋16 螢幕 px 邊距（fit 後內容恰全部可見，捲軸隱藏）；
  // 與平移/縮放共用 camera（pan/scale），thumb 隨內容/縮放/位置即時更新。
  const SCROLL_MARGIN_PX = 16;
  const scrollBounds = $derived(loaded ? contentBounds(annotations, groups) : null);
  const scrollAxisX = $derived<ScrollAxis>(scrollBounds && viewportW > 0
    ? scrollAxisGeometry(scrollBounds.x, scrollBounds.width, viewportW / scale,
        -pan.x / scale, SCROLL_MARGIN_PX / scale)
    : { visible: false, thumbStart: 0, thumbSize: 1, min: 0, max: 0 });
  const scrollAxisY = $derived<ScrollAxis>(scrollBounds && viewportH > 0
    ? scrollAxisGeometry(scrollBounds.y, scrollBounds.height, viewportH / scale,
        -pan.y / scale, SCROLL_MARGIN_PX / scale)
    : { visible: false, thumbStart: 0, thumbSize: 1, min: 0, max: 0 });
  const scrollTrackW = $derived(Math.max(0, viewportW - (scrollAxisY.visible ? 12 : 0)));
  const scrollTrackH = $derived(Math.max(0, viewportH - (scrollAxisX.visible ? 12 : 0)));
  const scrollThumbW = $derived(Math.min(scrollTrackW,
    Math.max(28, scrollAxisX.thumbSize * scrollTrackW)));
  const scrollThumbH = $derived(Math.min(scrollTrackH,
    Math.max(28, scrollAxisY.thumbSize * scrollTrackH)));
  let scrollDrag: {
    axis: "x" | "y"; startClient: number; startPos: number;
    min: number; max: number; travelPx: number;
  } | null = null;

  /** 依螢幕像素捲動（正值往右/下看），clamp 在內容範圍邊界。 */
  function applyScroll(dxPx: number, dyPx: number) {
    if (!scrollBounds || scale <= 0) return;
    const margin = SCROLL_MARGIN_PX / scale;
    const curX = -pan.x / scale;
    const curY = -pan.y / scale;
    const nextX = dxPx
      ? clampScrollPos(curX + dxPx / scale, curX,
          scrollBounds.x, scrollBounds.width, viewportW / scale, margin)
      : curX;
    const nextY = dyPx
      ? clampScrollPos(curY + dyPx / scale, curY,
          scrollBounds.y, scrollBounds.height, viewportH / scale, margin)
      : curY;
    if (nextX === curX && nextY === curY) return;
    pan = { x: -nextX * scale, y: -nextY * scale };
    fitMode = false;
  }
  /** 捲到單軸指定位置（Home/End 用，目標先 clamp 在內容範圍）。 */
  function scrollAxisTo(axis: "x" | "y", pos: number) {
    if (!scrollBounds || scale <= 0) return;
    const margin = SCROLL_MARGIN_PX / scale;
    const start = axis === "x" ? scrollBounds.x : scrollBounds.y;
    const size = axis === "x" ? scrollBounds.width : scrollBounds.height;
    const view = (axis === "x" ? viewportW : viewportH) / scale;
    const clamped = clampScrollPos(pos, pos, start, size, view, margin);
    pan = axis === "x"
      ? { x: -clamped * scale, y: pan.y }
      : { x: pan.x, y: -clamped * scale };
    fitMode = false;
  }
  function onScrollThumbDown(e: PointerEvent, axis: "x" | "y") {
    e.preventDefault();
    e.stopPropagation();
    const geo = axis === "x" ? scrollAxisX : scrollAxisY;
    const trackPx = axis === "x" ? scrollTrackW : scrollTrackH;
    const thumbPx = axis === "x" ? scrollThumbW : scrollThumbH;
    scrollDrag = {
      axis,
      startClient: axis === "x" ? e.clientX : e.clientY,
      startPos: axis === "x" ? -pan.x / scale : -pan.y / scale,
      min: geo.min, max: geo.max,
      travelPx: Math.max(1, trackPx - thumbPx),
    };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onScrollThumbMove(e: PointerEvent) {
    if (!scrollDrag) return;
    const d = scrollDrag;
    const delta = (d.axis === "x" ? e.clientX : e.clientY) - d.startClient;
    const pos = Math.min(d.max, Math.max(d.min,
      d.startPos + (delta / d.travelPx) * (d.max - d.min)));
    pan = d.axis === "x"
      ? { x: -pos * scale, y: pan.y }
      : { x: pan.x, y: -pos * scale };
    fitMode = false;
  }
  function onScrollThumbUp() {
    scrollDrag = null;
  }
  /** 點 track（thumb 外）跳一頁。 */
  function onScrollTrackDown(e: PointerEvent, axis: "x" | "y") {
    e.preventDefault();
    e.stopPropagation();
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const click = axis === "x" ? e.clientX - rect.left : e.clientY - rect.top;
    const geo = axis === "x" ? scrollAxisX : scrollAxisY;
    const trackPx = axis === "x" ? scrollTrackW : scrollTrackH;
    const thumbPx = axis === "x" ? scrollThumbW : scrollThumbH;
    const thumbStartPx = geo.thumbStart * Math.max(0, trackPx - thumbPx);
    const dir = click < thumbStartPx ? -1 : 1;
    if (axis === "x") applyScroll(dir * viewportW * 0.9, 0);
    else applyScroll(0, dir * viewportH * 0.9);
  }
  let dragLayer: { type: "group" | "member"; id: string } | null = null;

  // per-tool 預設值：屬性列修改自動記住（debounce 回報父層持久化到 settings）。
  // 選取物件時屬性列顯示物件值，修改同時套物件＋同步該物件工具的預設。
  const FALLBACK_DEFAULT: ToolDefault = {
    color: "#e11d48", strokeWidth: 4, fontSize: 28, opacity: 1,
    paperColor: "#fef3c7", textStyle: "outline", blockSize: 12, arrowHead: true,
    tornSides: { ...ALL_TORN_SIDES },
  };
  // svelte-ignore state_referenced_locally -- 初始值即可，後續 prop 變更由下方 $effect 同步
  let toolDefaultsState = $state<Record<string, ToolDefault>>(
    sanitizeToolDefaults(toolDefaultsProp ?? DEFAULT_TOOL_DEFAULTS),
  );
  let defaultsEmitTimer: ReturnType<typeof setTimeout> | null = null;
  let lastEmittedJson = "";
  // svelte-ignore state_referenced_locally -- 同上，只需初始 prop 快照
  let lastPropJson = JSON.stringify(toolDefaultsProp ?? null);

  function defaultForKey(key: string): ToolDefault {
    return toolDefaultsState[key]
      ?? (DEFAULT_TOOL_DEFAULTS as Record<string, ToolDefault>)[key]
      ?? FALLBACK_DEFAULT;
  }
  function defaultKeyForAnnotation(a: Annotation): string {
    switch (a.kind) {
      case "rect": return a.filled ? "rectFill" : "rect";
      case "ellipse": return a.filled ? "ellipseFill" : "ellipse";
      default: return a.kind; // text/arrow/step/pen/mosaic/curve/elbow/image
    }
  }
  const curDefault = $derived(defaultForKey(tool));
  function emitDefaults() {
    const clone = JSON.parse(JSON.stringify(toolDefaultsState)) as Record<string, ToolDefault>;
    lastEmittedJson = JSON.stringify(clone);
    onToolDefaultsChange?.(clone);
  }
  function scheduleDefaultsEmit() {
    if (defaultsEmitTimer) clearTimeout(defaultsEmitTimer);
    defaultsEmitTimer = setTimeout(() => { defaultsEmitTimer = null; emitDefaults(); }, 400);
  }
  function updateToolDefault(key: string, patch: Partial<ToolDefault>) {
    toolDefaultsState = {
      ...toolDefaultsState,
      [key]: { ...defaultForKey(key), ...patch },
    };
    scheduleDefaultsEmit();
  }
  /** 屬性 patch → 同步到相關工具預設（有選取用選取物件的工具，否則目前工具）。 */
  function syncDefaultsFromPatch(patch: Partial<Annotation> & Record<string, unknown>) {
    const defPatch: Partial<ToolDefault> = {};
    if (typeof patch.color === "string") defPatch.color = patch.color;
    if (typeof patch.strokeWidth === "number") defPatch.strokeWidth = patch.strokeWidth;
    if (typeof patch.opacity === "number") defPatch.opacity = patch.opacity;
    if (typeof patch.fontSize === "number") defPatch.fontSize = patch.fontSize;
    if (typeof patch.paperColor === "string") defPatch.paperColor = patch.paperColor;
    if (patch.style === "outline" || patch.style === "torn") defPatch.textStyle = patch.style;
    if (patch.tornSides && typeof patch.tornSides === "object") {
      defPatch.tornSides = sanitizeTornSides(patch.tornSides, true);
    }
    if (typeof patch.blockSize === "number") defPatch.blockSize = patch.blockSize;
    if (typeof patch.arrowHead === "boolean") defPatch.arrowHead = patch.arrowHead;
    if (!Object.keys(defPatch).length) return;
    // 專屬欄位只同步到相關 kind 的工具（例如選著矩形調字級是改文字工具預設）。
    const relevant = selectedList.filter((a) => {
      if ("fontSize" in patch) return a.kind === "text" || a.kind === "step";
      if ("blockSize" in patch) return a.kind === "mosaic";
      if ("paperColor" in patch || "style" in patch) return a.kind === "text";
      if ("tornSides" in patch) return a.kind === "text" || a.kind === "image";
      if ("arrowHead" in patch) return a.kind === "curve" || a.kind === "elbow";
      return true;
    });
    const keys = relevant.length
      ? [...new Set(relevant.map(defaultKeyForAnnotation))]
      : [tool];
    for (const key of keys) updateToolDefault(key, defPatch);
  }
  function setSelectedAsDefault() {
    if (!selected) return;
    const a = selected;
    const patch: Partial<ToolDefault> = {
      color: a.color, strokeWidth: a.strokeWidth, opacity: a.opacity,
    };
    if (a.kind === "text" || a.kind === "step") patch.fontSize = a.fontSize;
    if (a.kind === "text") { patch.paperColor = a.paperColor; patch.textStyle = a.style; patch.tornSides = { ...a.tornSides }; }
    if (a.kind === "image") patch.tornSides = { ...a.tornSides };
    if (a.kind === "mosaic") patch.blockSize = a.blockSize;
    if (a.kind === "curve" || a.kind === "elbow") patch.arrowHead = a.arrowHead;
    updateToolDefault(defaultKeyForAnnotation(a), patch);
  }
  function resetToolDefaults() {
    if (!confirm($t.editor.resetDefaultsConfirm)) return;
    toolDefaultsState = sanitizeToolDefaults(DEFAULT_TOOL_DEFAULTS);
    if (defaultsEmitTimer) { clearTimeout(defaultsEmitTimer); defaultsEmitTimer = null; }
    emitDefaults();
  }
  // 其他分頁/設定改了預設值時同步進來；自己剛 emit 的、或本地有更新的待送變更不覆蓋。
  $effect(() => {
    const incomingJson = JSON.stringify(toolDefaultsProp ?? null);
    if (incomingJson === lastPropJson) return;
    lastPropJson = incomingJson;
    if (incomingJson === lastEmittedJson || defaultsEmitTimer) return;
    toolDefaultsState = sanitizeToolDefaults(toolDefaultsProp ?? DEFAULT_TOOL_DEFAULTS);
  });

  // 步驟「號碼」單一參數，每分頁獨立（本 Editor 實例即一個分頁）：
  // 步驟工具時 = 下一個放置號碼（放完 +1、手動改即改下一號、可重複）；
  // 選取既有步驟時改它 = 改該元件號碼。不讀寫全域工具預設，切分頁不污染。
  // null = 本分頁尚未手動設定/放置，初始以既有步驟最大+1 為準（無步驟 = 1）。
  let stepNext = $state<number | null>(null);
  const effectiveStepNext = $derived(
    stepNext ?? (annotations.some((a) => a.kind === "step")
      ? nextStepValue(annotations)
      : 1),
  );
  function setStepNext(v: number) {
    stepNext = sanitizeStepValue(v, effectiveStepNext);
  }

  const history = new History<{ annotations: Annotation[]; groups: Group[] }>();
  let canUndo = $state(false);
  let canRedo = $state(false);
  const EMPTY_SIG = "[]";
  let baselineSig = EMPTY_SIG;
  let sidecarSig = EMPTY_SIG;
  let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveRetryTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveDisabled = false;
  // autosave 序列化佇列：慢寫入不蓋新編輯（S1-4）；失敗 sig 供 toast 去重/重試一次
  const autosaveQueue = createSerialQueue();
  let autosaveFailedSig = "";
  let autosaveRetriedSig = "";
  let dirty = false;
  let cancelled = false;
  let timers: ReturnType<typeof setTimeout>[] = [];
  let spaceDown = $state(false);
  let editing = $state<{ id: string; value: string; original: string } | null>(null);
  let propEditCaptured = false;
  let ctxMenu = $state<{ x: number; y: number; targetId: string | null; groupId?: string | null; fromTab?: boolean } | null>(null);

  type Drag =
    | { type: "draw"; id: string; start: Point; tool: Tool }
    | { type: "move"; ids: string[]; start: Point; origs: Annotation[]; pushed: boolean }
    | { type: "resize"; ids: string[]; handle: Handle; start: Point; origs: Annotation[]; origBounds: Bounds; pushed: boolean }
    | { type: "elbowMid"; id: string; orig: ElbowAnnotation; pushed: boolean }
    | { type: "pan"; startClient: Point; origPan: Point };
  let drag = $state.raw<Drag | null>(null);

  const selectedList = $derived(annotations.filter((a) => selectedIds.includes(a.id)));
  const selected = $derived(
    annotations.find((a) => a.id === selectedIds[selectedIds.length - 1]) ?? null,
  );
  const selectedBounds = $derived.by(() => {
    if (!selectedList.length) return null;
    let result: Bounds | null = null;
    for (const a of selectedList) {
      const b = boundsOf(a);
      result = result
        ? {
            x: Math.min(result.x, b.x), y: Math.min(result.y, b.y),
            width: Math.max(result.x + result.width, b.x + b.width) - Math.min(result.x, b.x),
            height: Math.max(result.y + result.height, b.y + b.height) - Math.min(result.y, b.y),
          }
        : b;
    }
    return result;
  });
  const selectionGroupIds = $derived(selectedGroupIds(annotations, selectedIds));
  const canGroup = $derived(selectedIds.length >= 2 && !selectedGroupId);
  const canUngroup = $derived(selectionGroupIds.length > 0);
  const tools: Array<{ id: Tool; icon: any; label: () => string }> = [
    { id: "select", icon: MousePointer2, label: () => $t.editor.toolSelect },
    { id: "rect", icon: Square, label: () => $t.editor.toolRect },
    { id: "rectFill", icon: PaintBucket, label: () => $t.editor.toolRectFill },
    { id: "ellipse", icon: Circle, label: () => $t.editor.toolEllipse },
    { id: "ellipseFill", icon: Circle, label: () => $t.editor.toolEllipseFill },
    { id: "text", icon: Type, label: () => $t.editor.toolText },
    { id: "arrow", icon: ArrowUpRight, label: () => $t.editor.toolArrow },
    { id: "step", icon: ListOrdered, label: () => $t.editor.toolStep },
    { id: "pen", icon: Pencil, label: () => $t.editor.toolPen },
    { id: "curve", icon: Spline, label: () => $t.editor.toolCurve },
    { id: "elbow", icon: Waypoints, label: () => $t.editor.toolElbow },
    { id: "mosaic", icon: Grid2x2, label: () => $t.editor.toolMosaic },
  ];

  function later(fn: () => void, ms: number) {
    const id = setTimeout(() => { if (!cancelled) fn(); }, ms);
    timers.push(id);
  }
  function syncHistoryFlags() { canUndo = history.canUndo; canRedo = history.canRedo; }
  function pushHistory() { history.push({ annotations, groups }); syncHistoryFlags(); }
  function setDirty(next: boolean) {
    if (dirty === next) return;
    dirty = next;
    onDirtyChange?.(next);
  }
  function currentSig(): string {
    // mosaic dataUrl 是衍生快取，不計入 dirty/autosave 簽名（避免刷新迴圈）
    return JSON.stringify({
      annotations: annotations.map((a) => a.kind === "mosaic" ? { ...a, dataUrl: "" } : a),
      groups,
    });
  }
  function refreshDirty() {
    const sig = currentSig();
    if (imagePath || scenePath) {
      setDirty(sig !== sidecarSig);
      scheduleAutosave(sig);
    } else {
      setDirty(sig !== baselineSig);
    }
  }
  function markSaved() {
    baselineSig = currentSig();
    if (!imagePath && !scenePath) setDirty(false);
    else refreshDirty();
  }
  function scheduleAutosave(sig: string) {
    if ((!imagePath && !scenePath) || !loaded || autosaveDisabled) return;
    if (sig === sidecarSig) return;
    if (autosaveTimer) clearTimeout(autosaveTimer);
    if (autosaveRetryTimer) { clearTimeout(autosaveRetryTimer); autosaveRetryTimer = null; }
    autosaveTimer = setTimeout(() => {
      autosaveTimer = null;
      void saveSidecarNow();
    }, 1000);
  }
  /**
   * 自動存檔（序列化）：排隊依序寫，內容在實際執行當下才組，
   * 排隊期間的新編輯不會被舊內容覆蓋；成功只認本次寫入的 sig，
   * 寫入期間又有編輯則保留 dirty 並再排一次（S1-4）。
   * 錯誤分類（S1-1）：只有截圖目錄外才停用並明示；其餘 toast、
   * 保留 dirty、5 秒後自動重試一次，之後等下一次編輯再試。
   */
  function saveSidecarNow(): Promise<void> {
    return autosaveQueue.run(async () => {
      if ((!imagePath && !scenePath) || autosaveDisabled) return;
      const sig = currentSig();
      if (sig === sidecarSig) return;
      try {
        if (scenePath) {
          // 專案分頁自動寫回原專案檔（無儲存按鈕也不丟編輯）
          await api.writeSceneProject(scenePath, serializeProject({
            annotations: cloneAnnotations(annotations), groups,
          }));
        } else {
          await api.writeSidecar(imagePath!, serializeSidecar({
            annotations: cloneAnnotations(annotations), groups,
          }));
        }
        sidecarSig = sig;
        autosaveFailedSig = "";
        autosaveRetriedSig = "";
        const nowSig = currentSig();
        setDirty(nowSig !== sidecarSig);
        if (nowSig !== sidecarSig) scheduleAutosave(nowSig);
      } catch (e) {
        setDirty(currentSig() !== sidecarSig);
        if (isOutsideScreenshotDirError(e)) {
          // 截圖目錄外的圖片（dialog 開啟）不自動存，之後不再嘗試（明示一次）
          autosaveDisabled = true;
          if (!cancelled) onToast($t.editor.autosaveOutsideDir, true);
          return;
        }
        if (!cancelled && autosaveFailedSig !== sig) {
          autosaveFailedSig = sig;
          onToast(fmt($t.editor.autosaveFailed, { error: String(e) }), true);
        }
        if (!cancelled && autosaveRetriedSig !== sig) {
          autosaveRetriedSig = sig;
          if (autosaveRetryTimer) clearTimeout(autosaveRetryTimer);
          autosaveRetryTimer = setTimeout(() => {
            autosaveRetryTimer = null;
            void saveSidecarNow();
          }, 5000);
        }
      }
    });
  }
  function replaceAnnotation(next: Annotation) {
    annotations = annotations.map((a) => (a.id === next.id ? next : a));
  }
  /** 選物件（成員就是成員，不自動展開整組）。 */
  function setSelection(ids: string[]) {
    selectedIds = ids.filter((id) => annotations.some((a) => a.id === id));
    if (selectedGroupId && !isWholeGroupSelected(annotations, selectedIds, selectedGroupId)) {
      selectedGroupId = null;
    }
  }
  /** 選群組圖層：selectedIds＝全成員，整組操作成立。 */
  function selectGroup(groupId: string) {
    selectedGroupId = groupId;
    selectedIds = groupMembers(annotations, groupId).map((a) => a.id);
  }
  /**
   * 畫布群組範圍框常態顯示：每個群組虛線外框＋左上 tab 一直顯示，
   * 未選取時淡、成員被選中、群組被選時加深；群組隱藏時更淡（仍可
   * 從 tab 右鍵解除群組）。拖外框/tab 移整組；匯出不含外框/tab。
   */
  const groupFrames = $derived.by(() => {
    const frames: Array<{
      group: Group; bounds: Bounds; active: boolean; memberSelected: boolean; hidden: boolean;
    }> = [];
    for (const group of groups) {
      const memberSelected = annotations.some(
        (a) => a.groupId === group.id && selectedIds.includes(a.id));
      const bounds = groupBounds(annotations, group.id, 8 / scale);
      if (bounds) frames.push({
        group, bounds,
        active: selectedGroupId === group.id,
        memberSelected,
        hidden: group.visible === false,
      });
    }
    return frames;
  });
  function lockedOf(a: Annotation): boolean { return isLocked(a, groups); }
  function groupIsLocked(groupId: string): boolean {
    return groups.some((g) => g.id === groupId && g.locked);
  }
  /**
   * 整組移動/縮放的可動成員：成員 locked（群組化預設）不擋，相對位移照走；
   * 只有群組本身 locked 才擋整組。
   */
  function groupMovable(groupId: string): Annotation[] {
    return groupIsLocked(groupId) ? [] : groupMembers(annotations, groupId);
  }
  /**
   * 目前選取可位移（拖拉/方向鍵/縮放把手）的物件：選群組圖層時全成員
   * （含鎖定成員，隨整組相對位移），一般選取時只有未鎖定者。
   * 鎖定=位置鎖定，只擋單獨位移與單獨刪除。
   */
  function selectionMovable(): Annotation[] {
    if (selectedGroupId) return groupMovable(selectedGroupId);
    return selectedList.filter((a) => !lockedOf(a));
  }
  /**
   * 目前選取可改樣式（顏色/線寬/字級/透明度/手撕邊/箭頭頭/文字內容）的物件：
   * 鎖定不擋樣式，鎖定成員照樣可改；選群組圖層時全成員。
   */
  function selectionStyleable(): Annotation[] {
    if (selectedGroupId) return groupMembers(annotations, selectedGroupId);
    return selectedList;
  }
  function visibleOf(a: Annotation): boolean { return isVisible(a, groups); }
  /** 操作後整理群組完整性（刪到剩 1 成員自動解散等），並清掉失效的 entered。 */
  function normalizeDoc() {
    const n = normalizeGroups(annotations, groups);
    annotations = n.annotations;
    groups = n.groups;
    if (selectedGroupId && !groups.some((g) => g.id === selectedGroupId)) selectedGroupId = null;
  }
  function fileNameOf(path: string): string {
    const name = path.split(/[\\/]/).pop() ?? "screencut";
    return name.replace(/\.screencut\.json$/i, "").replace(/\.[^.]+$/, "");
  }
  function mimeOf(path: string): string {
    const ext = path.split(".").pop()?.toLowerCase();
    if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
    if (ext === "webp") return "image/webp";
    if (ext === "gif") return "image/gif";
    if (ext === "bmp") return "image/bmp";
    return "image/png";
  }
  function loadHtmlImage(src: string): Promise<HTMLImageElement> {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("圖片載入失敗"));
      img.src = src;
    });
  }

  async function mount() {
    if (!imagePath && !scenePath) return;
    try {
      if (scenePath) {
        baseName = fileNameOf(scenePath);
        const project = parseProject(await api.readTextFile(scenePath));
        if (cancelled) return;
        annotations = project.annotations;
        groups = project.groups;
      } else if (imagePath) {
        baseName = fileNameOf(imagePath);
        const base64 = await api.readFileBase64(imagePath);
        if (cancelled) return;
        const dataUrl = `data:${mimeOf(imagePath)};base64,${base64}`;
        const img = await loadHtmlImage(dataUrl);
        if (cancelled) return;
        // 第一張截圖 = 普通圖片物件（fileRef，sidecar 不內嵌）
        const firstImage: ImageAnnotation = {
          id: newId(), kind: "image", x: 0, y: 0,
          width: img.naturalWidth, height: img.naturalHeight,
          dataUrl, torn: false, tornSides: { ...NO_TORN_SIDES }, seed: 0, fileRef: true,
          color: "#e11d48", strokeWidth: 4, opacity: 1, visible: true, locked: false,
        };
        annotations = [firstImage];
        // MinorTool 作法：開啟分頁自動還原 sidecar 物件狀態（v1 自動遷移）。
        // 區分三種情況（S1-2）：不存在（null）靜默開新；內容損壞明示警告、
        // 開新標註，之後存檔時後端先把損壞檔備份為 .bak 才覆寫；
        // 讀取本身失敗（權限/symlink/過大）明示並停用 autosave，避免覆寫未知檔案。
        let sidecarText: string | null = null;
        try {
          sidecarText = await api.readSidecar(imagePath);
        } catch (e) {
          if (!cancelled) {
            autosaveDisabled = true;
            onToast(fmt($t.editor.sidecarReadFailed, { error: String(e) }), true);
          }
        }
        if (!cancelled && sidecarText) {
          try {
            const sidecar = parseSidecar(sidecarText);
            annotations = sidecar.annotations.map((a) =>
              a.kind === "image" && a.fileRef ? { ...a, dataUrl } : a);
            groups = sidecar.groups;
          } catch {
            if (!cancelled) onToast($t.editor.sidecarCorrupt, true);
          }
        }
      }
      if (cancelled) return;
      baselineSig = currentSig();
      sidecarSig = baselineSig;
      loaded = true;
      await tick();
      fit();
      void refreshMosaics();
      const launch = await api.getLaunchTarget().catch(() => null);
      if (!cancelled && (launch as any)?.autoExport) later(() => doAutoExport(), 600);
      if (!cancelled && (launch as any)?.verifyCtx) {
        // debug 驗證勾子：開啟文字物件的右鍵選單供截圖檢查
        const target = annotations.find((a) => a.kind === "text") ?? annotations[0];
        if (target) {
          setSelection([target.id]);
          ctxMenu = { x: 430, y: 210, targetId: target.id };
        }
      }
    } catch (e) {
      if (cancelled) return;
      loadError = String(e);
      onToast(String(e), true);
    }
  }

  function syncViewportSize() {
    if (!viewport) return;
    viewportW = viewport.clientWidth;
    viewportH = viewport.clientHeight;
  }
  function fit() {
    if (!viewport) return;
    syncViewportSize();
    if (viewportW < 10 || viewportH < 10) return;
    const camera = fitCamera(contentBounds(annotations, groups), viewportW, viewportH);
    scale = camera.scale;
    pan = camera.pan;
    fitMode = true;
  }
  function zoom100() {
    if (!viewport) return;
    syncViewportSize();
    const bounds = contentBounds(annotations, groups);
    const cx = bounds ? bounds.x + bounds.width / 2 : 0;
    const cy = bounds ? bounds.y + bounds.height / 2 : 0;
    scale = 1;
    pan = { x: viewportW / 2 - cx, y: viewportH / 2 - cy };
    fitMode = false;
  }
  function zoomAt(clientX: number, clientY: number, factor: number) {
    if (!viewport) return;
    const rect = viewport.getBoundingClientRect();
    const camera = zoomCameraAt(
      { scale, pan }, clientX - rect.left, clientY - rect.top, factor);
    scale = camera.scale;
    pan = camera.pan;
    fitMode = false;
  }

  $effect(() => {
    if (active && loaded && fitMode) later(fit, 30);
  });

  onMount(() => {
    mount();
    void api.getSettings()
      .then((st) => {
        if ([0, 8, 16, 32].includes(st.exportPadding)) exportPadding = st.exportPadding;
        if (st.exportBackground === "white" || st.exportBackground === "transparent") {
          exportBackground = st.exportBackground;
        }
        if (st.exportFormat === "jpg" || st.exportFormat === "png") exportFormat = st.exportFormat;
      })
      .catch(() => {});
    void api.ocrCapability()
      .then((c) => { ocrSupported = c.supported; })
      .catch(() => { ocrSupported = false; });
    const onKeyDown = (e: KeyboardEvent) => {
      if (!active || !loaded) return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) return;
      if (cutMode) {
        // cut 框選期間只認 Esc 取消，其餘快捷鍵不作用（避免誤刪/切工具）
        if (e.key === "Escape") { e.preventDefault(); cancelCutMode(); }
        return;
      }
      if (e.code === "Space") { spaceDown = true; }
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();
      if (mod && key === "z" && !e.shiftKey) { e.preventDefault(); undo(); }
      else if (mod && (key === "y" || (key === "z" && e.shiftKey))) { e.preventDefault(); redo(); }
      else if (mod && key === "g" && e.shiftKey) { e.preventDefault(); ungroupSelected(); }
      else if (mod && key === "g") { e.preventDefault(); groupSelected(); }
      else if (mod && key === "a") {
        e.preventDefault();
        selectedGroupId = null;
        setSelection(annotations.map((a) => a.id));
      }
      else if (mod && key === "c") { e.preventDefault(); void copyUnified(); }
      else if (mod && key === "v") { e.preventDefault(); void pasteAny(); }
      else if (mod && key === "d" && selectedList.length) { e.preventDefault(); duplicateSelected(); }
      else if ((e.key === "Delete" || e.key === "Backspace") && selectedList.length) { e.preventDefault(); deleteSelected(); }
      else if (e.key === "PageDown" || e.key === "PageUp") {
        // 捲動一頁（Shift 橫捲）；與方向鍵物件微移不衝突
        e.preventDefault();
        const dir = e.key === "PageDown" ? 1 : -1;
        if (e.shiftKey) applyScroll(dir * viewportW * 0.9, 0);
        else applyScroll(0, dir * viewportH * 0.9);
      }
      else if (e.key === "Home" || e.key === "End") {
        e.preventDefault();
        if (scrollBounds) {
          scrollAxisTo("y", e.key === "Home"
            ? scrollBounds.y - SCROLL_MARGIN_PX / scale
            : scrollBounds.y + scrollBounds.height + SCROLL_MARGIN_PX / scale);
        }
      }
      else if (e.key.startsWith("Arrow") && selectedList.length) {
        e.preventDefault();
        const step = e.shiftKey ? 10 : 1;
        const dx = e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
        const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
        const movable = selectionMovable();
        if (!movable.length) return;
        pushHistory();
        const ids = new Set(movable.map((a) => a.id));
        annotations = annotations.map((a) => ids.has(a.id) ? translateAnnotation(a, dx, dy) : a);
        refreshDirty();
      } else if (!mod) {
        const map: Record<string, Tool> = { v: "select", r: e.shiftKey ? "rectFill" : "rect", o: e.shiftKey ? "ellipseFill" : "ellipse", t: "text", a: "arrow", s: "step", p: "pen", c: "curve", l: "elbow", m: "mosaic" };
        if (map[key]) tool = map[key];
        if (e.key === "Escape") {
          ctxMenu = null;
          selectedGroupId = null;
          setSelection([]);
          tool = "select";
        }
      }
    };
    const onKeyUp = (e: KeyboardEvent) => { if (e.code === "Space") spaceDown = false; };
    const onWheel = (e: WheelEvent) => {
      if (!active || !loaded || !viewport?.contains(e.target as Node)) return;
      // 文字編輯中讓 textarea 自己捲，不捲畫布
      if ((e.target as HTMLElement)?.closest?.(".text-editor")) return;
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        zoomAt(e.clientX, e.clientY, e.deltaY < 0 ? 1.12 : 1 / 1.12);
        return;
      }
      // 裁切框選拖曳中不捲（座標不跳）；未拖曳時可捲動找區域
      if (cutMode && cutDrag) return;
      e.preventDefault();
      const dx = wheelDeltaPx(e.deltaX, e.deltaMode, viewportW);
      const dy = wheelDeltaPx(e.deltaY, e.deltaMode, viewportH);
      // Shift+滾輪橫捲（部分瀏覽器已把 deltaY 轉 deltaX，兩者都認）
      if (e.shiftKey) applyScroll(dx || dy, 0);
      else applyScroll(dx, dy);
    };
    const onWindowPointerDown = (e: PointerEvent) => {
      if (ctxMenu && !(e.target as Element).closest?.(".ctx-menu")) ctxMenu = null;
    };
    const onPasteAny = () => { if (active && loaded) void pasteAny(); };
    window.addEventListener("screencut:paste-any", onPasteAny);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("wheel", onWheel, { passive: false });
    window.addEventListener("pointerdown", onWindowPointerDown, true);
    const ro = new ResizeObserver(() => {
      syncViewportSize();
      if (active && loaded && fitMode) fit();
    });
    if (viewport) ro.observe(viewport);
    return () => {
      window.removeEventListener("screencut:paste-any", onPasteAny);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("wheel", onWheel);
      window.removeEventListener("pointerdown", onWindowPointerDown, true);
      ro.disconnect();
    };
  });
  onDestroy(() => {
    cancelled = true;
    if (defaultsEmitTimer) {
      clearTimeout(defaultsEmitTimer);
      defaultsEmitTimer = null;
      emitDefaults();
    }
    for (const id of timers) clearTimeout(id);
    if (autosaveTimer) clearTimeout(autosaveTimer);
    if (autosaveRetryTimer) clearTimeout(autosaveRetryTimer);
    // 離開前 flush 未存編輯（排在 in-flight autosave 之後序列化執行）
    if (loaded && dirty && (imagePath || scenePath)) void saveSidecarNow();
    setDirty(false);
  });

  function toImagePoint(e: PointerEvent): Point {
    const rect = viewport!.getBoundingClientRect();
    return documentPoint({ scale, pan }, e.clientX - rect.left, e.clientY - rect.top);
  }
  /** 無界畫布：座標不 clamp 在任何圖片內，只防極端值。 */
  function clampPoint(p: Point): Point {
    return { x: Math.min(100000, Math.max(-100000, p.x)), y: Math.min(100000, Math.max(-100000, p.y)) };
  }

  // ---- 馬賽克：對其下方合成畫面取樣 pixelate（無界模型，蓋跨任何物件都成立）----
  const mosaicCache = new Map<string, string>();
  let mosaicRefreshing = false;
  let mosaicQueued = false;

  function mosaicSignature(index: number): string {
    const a = annotations[index];
    if (a.kind !== "mosaic") return "";
    const below = annotations.slice(0, index).map((b) =>
      b.kind === "mosaic" ? { ...b, dataUrl: "" } : b);
    return JSON.stringify({ r: [a.x, a.y, a.width, a.height, a.blockSize], below });
  }

  async function svgToCanvas(svg: string, width: number, height: number): Promise<HTMLCanvasElement> {
    const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml;charset=utf-8" }));
    try {
      const img = await loadHtmlImage(url);
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(width));
      canvas.height = Math.max(1, Math.round(height));
      canvas.getContext("2d")!.drawImage(img, 0, 0, canvas.width, canvas.height);
      return canvas;
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  /** 重算所有簽名已變的馬賽克（下方物件/位置/格大小變更）；回傳最新 annotations。 */
  async function refreshMosaics(): Promise<Annotation[]> {
    if (mosaicRefreshing) {
      mosaicQueued = true;
      return annotations;
    }
    mosaicRefreshing = true;
    try {
      for (let i = 0; i < annotations.length; i++) {
        const a = annotations[i];
        if (a.kind !== "mosaic" || !visibleOf(a) || a.width < 1 || a.height < 1) continue;
        const sig = mosaicSignature(i);
        if (mosaicCache.get(a.id) === sig && a.dataUrl) continue;
        const below = annotations.slice(0, i);
        const svg = buildCompositeSvg(below, { x: a.x, y: a.y, width: a.width, height: a.height }, undefined, groups);
        const { cols, rows } = mosaicGrid(a.width, a.height, a.blockSize);
        const full = await svgToCanvas(svg, a.width, a.height);
        const small = document.createElement("canvas");
        small.width = cols; small.height = rows;
        small.getContext("2d")!.drawImage(full, 0, 0, cols, rows);
        const out = document.createElement("canvas");
        out.width = Math.max(1, Math.round(a.width));
        out.height = Math.max(1, Math.round(a.height));
        const octx = out.getContext("2d")!;
        octx.imageSmoothingEnabled = false;
        octx.drawImage(small, 0, 0, out.width, out.height);
        const dataUrl = out.toDataURL("image/png");
        mosaicCache.set(a.id, sig);
        // 期間物件可能被移動/刪除：只在簽名仍一致時套用
        const nowIndex = annotations.findIndex((b) => b.id === a.id);
        if (nowIndex >= 0 && mosaicSignature(nowIndex) === sig) {
          replaceAnnotation({ ...(annotations[nowIndex] as typeof a), dataUrl });
        }
      }
    } catch {
      // 馬賽克取樣失敗保留舊 dataUrl，不擋編輯
    } finally {
      mosaicRefreshing = false;
      if (mosaicQueued) {
        mosaicQueued = false;
        void refreshMosaics();
      }
    }
    return annotations;
  }

  // 物件任何變更（拖曳中也算）debounce 重算馬賽克；簽名不含 mosaic dataUrl，不會迴圈
  let mosaicTimer: ReturnType<typeof setTimeout> | null = null;
  $effect(() => {
    void annotations;
    if (!loaded) return;
    if (mosaicTimer) clearTimeout(mosaicTimer);
    mosaicTimer = setTimeout(() => { void refreshMosaics(); }, 150);
  });

  function textSizeFor(a: TextAnnotation, value: string): { width: number; height: number } {
    if (a.style === "torn") {
      const est = estimateTextSize(value || "文字", a.fontSize);
      const width = Math.min(560, Math.max(200, a.width, est.width + 36));
      const lines = wrapTextLines(value || " ", a.fontSize, width - 28);
      return { width, height: Math.max(56, lines.length * a.fontSize * 1.3 + 28) };
    }
    return estimateTextSize(value || "文字", a.fontSize);
  }

  function createAnnotation(at: Point): Annotation {
    const def = defaultForKey(tool);
    const base = {
      id: newId(), color: def.color, strokeWidth: def.strokeWidth, opacity: def.opacity,
      visible: true, locked: false,
    };
    switch (tool) {
      case "rect": return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: false };
      case "rectFill": return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: true };
      case "ellipse": return { ...base, kind: "ellipse", x: at.x, y: at.y, width: 1, height: 1, filled: false };
      case "ellipseFill": return { ...base, kind: "ellipse", x: at.x, y: at.y, width: 1, height: 1, filled: true };
      case "arrow": return { ...base, kind: "arrow", x1: at.x, y1: at.y, x2: at.x, y2: at.y };
      case "pen": return { ...base, kind: "pen", points: [at] };
      case "curve": return { ...base, kind: "curve", points: [at], arrowHead: def.arrowHead };
      case "elbow": return { ...base, kind: "elbow", x1: at.x, y1: at.y, x2: at.x, y2: at.y, midRatio: 0.5, arrowHead: def.arrowHead, axis: "h" };
      case "mosaic": return { ...base, kind: "mosaic", x: at.x, y: at.y, width: 1, height: 1, blockSize: def.blockSize, dataUrl: "" };
      case "text": {
        const draft: TextAnnotation = {
          ...base, kind: "text", x: at.x, y: at.y, width: 240, height: 64,
          text: "", fontSize: def.fontSize, style: def.textStyle,
          paperColor: def.paperColor, seed: Math.floor(Math.random() * 2 ** 31),
          tornSides: sanitizeTornSides(def.tornSides, true),
        };
        const size = textSizeFor(draft, "文字");
        return { ...draft, width: size.width, height: size.height };
      }
      case "step": {
        const radius = Math.max(14, def.fontSize * 0.65);
        return { ...base, kind: "step", x: at.x, y: at.y, radius, value: effectiveStepNext, fontSize: radius * 1.05 };
      }
      default: return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: false };
    }
  }

  function hitAnnotation(e: { target: EventTarget | null }): Annotation | null {
    const hitEl = (e.target as Element)?.closest?.("[data-annotation-id]") as HTMLElement | null;
    return hitEl ? annotations.find((a) => a.id === hitEl.dataset.annotationId) ?? null : null;
  }

  function distToSegment(p: Point, a: Point, b: Point): number {
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const lenSq = dx * dx + dy * dy;
    const t = lenSq === 0 ? 0 : Math.min(1, Math.max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / lenSq));
    return Math.hypot(p.x - (a.x + dx * t), p.y - (a.y + dy * t));
  }
  /** 點是否落在 elbow 中段（垂直段）附近，容忍 10/scale。 */
  function nearElbowMid(a: ElbowAnnotation, point: Point): boolean {
    const pts = elbowPoints(a);
    if (pts.length < 3) return false;
    return distToSegment(point, pts[1], pts[2]) < 10 / scale;
  }

  function onPointerDown(e: PointerEvent) {
    if (!loaded || busy) return;
    if (e.button === 2) return; // 右鍵交給 contextmenu（cut 模式右鍵取消）
    if (cutMode) {
      if (e.button !== 0) return;
      e.preventDefault();
      viewport?.setPointerCapture(e.pointerId);
      const point = clampPoint(toImagePoint(e));
      cutDrag = { start: point, current: point };
      return;
    }
    // 文字工具：擋掉 pointerdown 預設 focus 行為，否則剛 mount 並 focus 的
    // textarea 會被預設行為 blur，空字 commit 把新文字物件立刻刪掉（文字工具失效根因）。
    if (tool === "text" && e.button === 0) e.preventDefault();
    if (editing) commitText();
    viewport?.setPointerCapture(e.pointerId);
    if (e.button === 1 || spaceDown) {
      drag = { type: "pan", startClient: { x: e.clientX, y: e.clientY }, origPan: { ...pan } };
      return;
    }
    if (e.button !== 0) return;
    const target = e.target as Element;
    const handleEl = target.closest?.("[data-handle]") as HTMLElement | null;
    const point = clampPoint(toImagePoint(e));
    // 線類元件選取後邊控制點壓在箭身命中區上：拖本體移動，不要誤判縮放
    // （第一次拖曳是繪製、之後拖本體變縮放的根因）；角控制點仍縮放。
    const soleSelected = selectedList.length === 1 ? selectedList[0] : null;
    const bodyDrag = tool === "select" && handleEl && soleSelected
      && !["nw", "ne", "se", "sw"].includes(handleEl.dataset.handle ?? "")
      && nearAnnotationPath(soleSelected, point, Math.max(7, soleSelected.strokeWidth * 1.5) / scale)
      ? soleSelected : null;
    if (handleEl && !bodyDrag && selectedBounds && selectionMovable().length) {
      const targets = selectionMovable();
      drag = {
        type: "resize", ids: targets.map((a) => a.id),
        handle: handleEl.dataset.handle as Handle,
        start: point, origs: cloneAnnotations(targets), origBounds: selectedBounds, pushed: false,
      };
      return;
    }
    if (tool === "select") {
      // 拖群組外框：選群組圖層，整組相對位置不變一起移動
      const frameEl = target.closest?.("[data-group-frame]") as HTMLElement | null;
      if (frameEl?.dataset.groupFrame) {
        selectGroup(frameEl.dataset.groupFrame);
        const movable = groupMovable(frameEl.dataset.groupFrame);
        drag = movable.length
          ? { type: "move", ids: movable.map((a) => a.id), start: point, origs: cloneAnnotations(movable), pushed: false }
          : null;
        return;
      }
      const hit = hitAnnotation(e) ?? bodyDrag;
      // elbow 中段拖曳調整 midRatio
      const elbowTarget =
        (selected?.kind === "elbow" && !lockedOf(selected) && nearElbowMid(selected, point) ? selected : null)
        ?? (hit?.kind === "elbow" && !lockedOf(hit) && nearElbowMid(hit, point) ? hit : null);
      if (elbowTarget && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
        setSelection([elbowTarget.id]);
        drag = {
          type: "elbowMid", id: elbowTarget.id,
          orig: cloneAnnotations([elbowTarget])[0] as ElbowAnnotation, pushed: false,
        };
        return;
      }
      if (hit) {
        // 點成員選成員（群組圖層下的元件彼此獨立）；Shift/Ctrl 複選單一物件
        if (e.shiftKey || e.ctrlKey || e.metaKey) {
          setSelection(selectedIds.includes(hit.id)
            ? selectedIds.filter((id) => id !== hit.id)
            : [...selectedIds, hit.id]);
          drag = null;
          return;
        }
        const wasSelected = selectedIds.includes(hit.id) && !selectedGroupId;
        if (!wasSelected) setSelection([hit.id]);
        const effectiveIds = wasSelected ? selectedIds : [hit.id];
        const movable = annotations.filter((a) => effectiveIds.includes(a.id) && !lockedOf(a));
        drag = movable.length
          ? { type: "move", ids: movable.map((a) => a.id), start: point, origs: cloneAnnotations(movable), pushed: false }
          : null;
      } else {
        selectedGroupId = null;
        setSelection([]);
        drag = { type: "pan", startClient: { x: e.clientX, y: e.clientY }, origPan: { ...pan } };
      }
      return;
    }
    if (tool === "step") {
      // 步驟工具點到既有步驟數字：改拖曳該元件，不疊新號碼、不遞增，
      // 放開後工具仍停在步驟數字，可繼續點空白放下一個。
      // 命中判定與選取工具一致（DOM 最上層物件）；鎖定=位置鎖，
      // 命中鎖定步驟不拖也不建立新號碼。
      const hit = hitAnnotation(e);
      if (hit?.kind === "step") {
        setSelection([hit.id]);
        drag = lockedOf(hit)
          ? null
          : { type: "move", ids: [hit.id], start: point, origs: cloneAnnotations([hit]), pushed: false };
        return;
      }
    }
    // 繪圖工具：拖曳就畫
    pushHistory();
    const created = createAnnotation(point);
    annotations = [...annotations, created];
    setSelection([created.id]);
    if (created.kind === "text") {
      editing = { id: created.id, value: "", original: "" };
      tool = "select";
      drag = null;
    } else if (created.kind === "step") {
      drag = null; // 留在步驟工具，連點 1、2、3…
      setStepNext(created.value + 1); // 號碼自動 +1 顯示下一號（上限 9999）
      refreshDirty();
    } else {
      drag = { type: "draw", id: created.id, start: point, tool };
    }
  }

  function onPointerMove(e: PointerEvent) {
    if (cutMode) {
      if (cutDrag) cutDrag = { ...cutDrag, current: clampPoint(toImagePoint(e)) };
      return;
    }
    if (!drag) return;
    if (drag.type === "pan") {
      pan = {
        x: drag.origPan.x + (e.clientX - drag.startClient.x),
        y: drag.origPan.y + (e.clientY - drag.startClient.y),
      };
      fitMode = false;
      return;
    }
    const point = clampPoint(toImagePoint(e));
    if (drag.type === "draw") {
      const current = annotations.find((a) => a.id === (drag as any).id);
      if (!current) return;
      const s = drag.start;
      let next: Annotation = current;
      if (current.kind === "rect" || current.kind === "ellipse" || current.kind === "mosaic") {
        next = { ...current, x: Math.min(s.x, point.x), y: Math.min(s.y, point.y),
          width: Math.max(1, Math.abs(point.x - s.x)), height: Math.max(1, Math.abs(point.y - s.y)) };
      } else if (current.kind === "arrow") {
        next = { ...current, x2: point.x, y2: point.y };
      } else if (current.kind === "elbow") {
        // 滑鼠 offset 決定末段方向：垂直位移大 → 箭頭上下，水平大 → 左右
        next = { ...current, x2: point.x, y2: point.y,
          axis: elbowAxisForOffset(point.x - s.x, point.y - s.y) };
      } else if (current.kind === "pen" || current.kind === "curve") {
        const last = current.points[current.points.length - 1];
        if (!last || Math.hypot(point.x - last.x, point.y - last.y) >= 1.5) {
          next = { ...current, points: [...current.points, point] };
        }
      }
      replaceAnnotation(next);
    } else if (drag.type === "move") {
      const dx = point.x - drag.start.x;
      const dy = point.y - drag.start.y;
      if (!drag.pushed && Math.hypot(dx, dy) > 0.5) { pushHistory(); drag.pushed = true; }
      if (drag.pushed) {
        const origById = new Map(drag.origs.map((a) => [a.id, a]));
        annotations = annotations.map((a) => {
          const orig = origById.get(a.id);
          return orig ? translateAnnotation(orig, dx, dy) : a;
        });
      }
    } else if (drag.type === "elbowMid") {
      const orig = drag.orig;
      const pts = elbowPoints(orig);
      const vertical = pts.length >= 3 && Math.abs(pts[2].x - pts[1].x) <= Math.abs(pts[2].y - pts[1].y);
      const ratio = vertical
        ? (Math.abs(orig.x2 - orig.x1) < 1 ? orig.midRatio : (point.x - orig.x1) / (orig.x2 - orig.x1))
        : (Math.abs(orig.y2 - orig.y1) < 1 ? orig.midRatio : (point.y - orig.y1) / (orig.y2 - orig.y1));
      const midRatio = Math.min(0.95, Math.max(0.05, ratio));
      if (!drag.pushed && Math.abs(midRatio - orig.midRatio) > 0.001) { pushHistory(); drag.pushed = true; }
      if (drag.pushed) replaceAnnotation({ ...orig, midRatio });
    } else if (drag.type === "resize") {
      const dx = point.x - drag.start.x;
      const dy = point.y - drag.start.y;
      if (!drag.pushed && Math.hypot(dx, dy) > 0.5) { pushHistory(); drag.pushed = true; }
      if (drag.pushed) {
        const newBounds = resizeBounds(drag.origBounds, drag.handle, dx, dy);
        const scaled = scaleAnnotations(drag.origs, drag.ids, drag.origBounds, newBounds);
        const byId = new Map(scaled.map((a) => [a.id, a]));
        annotations = annotations.map((a) => byId.get(a.id) ?? a);
      }
    }
  }

  function onPointerUp(e: PointerEvent) {
    if (cutMode) {
      if (!cutDrag) return;
      const bounds = cutSelectionBounds(
        cutDrag.start, clampPoint(toImagePoint(e)));
      cutDrag = null;
      // 框選太小（誤點）：取消這次框選、不開分頁，留在 cut 模式可重框，Esc 離開
      if (isCutSelectionTooSmall(bounds)) return;
      cutMode = false;
      if (cutPurpose === "ocr") void ocrRegion(bounds);
      else void captureCutRegion(bounds);
      return;
    }
    if (!drag) return;
    const finished = drag;
    drag = null;
    if (finished.type === "pan") return;
    if (finished.type === "draw") {
      const current = annotations.find((a) => a.id === finished.id);
      if (!current) return;
      const b = boundsOf(current);
      const tooSmall =
        ((current.kind === "rect" || current.kind === "ellipse" || current.kind === "mosaic") && (b.width < 5 || b.height < 5)) ||
        ((current.kind === "arrow" || current.kind === "elbow") && Math.hypot(current.x2 - current.x1, current.y2 - current.y1) < 8) ||
        (current.kind === "pen" && current.points.length < 2) ||
        (current.kind === "curve" && (current.points.length < 2 || Math.max(b.width, b.height) < 8));
      if (tooSmall) {
        annotations = annotations.filter((a) => a.id !== current.id);
        setSelection([]);
      } else {
        let next = current;
        if (next.kind === "pen" || next.kind === "curve") next = { ...next, points: simplifyPoints(next.points) };
        replaceAnnotation(next);
        setSelection([next.id]);
        tool = "select";
      }
    }
    // move/resize/draw 結束後馬賽克由 $effect debounce 重算
    refreshDirty();
  }

  function beginTextEdit(hit: TextAnnotation) {
    // 鎖定=位置鎖定，文字內容編輯照樣開放
    pushHistory();
    setSelection([hit.id]);
    tool = "select";
    editing = { id: hit.id, value: hit.text, original: hit.text };
  }
  function onPointerCancel() {
    if (cutMode) { cutDrag = null; return; }
    drag = null;
  }
  function onDblClick(e: MouseEvent) {
    if (!loaded || !viewport || cutMode) return;
    e.preventDefault();
    const rect = viewport.getBoundingClientRect();
    const point = {
      x: (e.clientX - rect.left - pan.x) / scale,
      y: (e.clientY - rect.top - pan.y) / scale,
    };
    for (let i = annotations.length - 1; i >= 0; i--) {
      const a = annotations[i];
      if (!visibleOf(a)) continue;
      const b = boundsOf(a);
      if (point.x < b.x || point.x > b.x + b.width || point.y < b.y || point.y > b.y + b.height) continue;
      if (a.kind === "text") { beginTextEdit(a); return; }
      // 雙擊成員：單獨選取該成員（群組圖層下彼此獨立）
      setSelection([a.id]);
      tool = "select";
      return;
    }
  }
  let textComposing = false;
  function focusTextEditor(node: HTMLTextAreaElement) {
    // 非受控＋untrack：attachment 只在 mount 跑一次。舊寫法讀 editing.value，
    // 每次輸入 editing 被換新物件 → attachment 重跑 → node.select() 全選，
    // 下一個字就覆蓋前一個字（文字一直呈現選取狀態根因）。
    // 不全選：游標放尾端，新建/編輯舊文字都一樣，要全選自己 Ctrl+A。
    node.value = untrack(() => editing?.value ?? "");
    requestAnimationFrame(() => {
      if (!node.isConnected) return;
      node.focus();
      const end = node.value.length;
      node.setSelectionRange(end, end);
    });
  }
  function syncEditingText(value: string) {
    if (!editing) return;
    editing = { ...editing, value };
    const current = annotations.find((a) => a.id === editing!.id);
    if (current?.kind === "text") {
      const size = textSizeFor(current, value);
      replaceAnnotation({ ...current, text: value, width: size.width, height: size.height });
    }
  }
  function commitText() {
    if (!editing) return;
    const { id, value } = editing;
    editing = null;
    const current = annotations.find((a) => a.id === id);
    if (!current || current.kind !== "text") return;
    if (!value.trim()) {
      annotations = annotations.filter((a) => a.id !== id);
      setSelection(selectedIds.filter((s) => s !== id));
    } else {
      const size = textSizeFor(current, value);
      replaceAnnotation({ ...current, text: value, width: size.width, height: size.height });
    }
    refreshDirty();
  }
  function cancelText() {
    if (!editing) return;
    const { id, original } = editing;
    editing = null;
    const current = annotations.find((a) => a.id === id);
    if (!original.trim()) {
      annotations = annotations.filter((a) => a.id !== id);
      setSelection(selectedIds.filter((s) => s !== id));
    } else if (current?.kind === "text") {
      const size = textSizeFor(current, original);
      replaceAnnotation({ ...current, text: original, width: size.width, height: size.height });
    }
    refreshDirty();
  }

  function undo() {
    const prev = history.undo({ annotations, groups });
    if (!prev) return;
    annotations = prev.annotations;
    groups = prev.groups;
    if (selectedGroupId && !groups.some((g) => g.id === selectedGroupId)) selectedGroupId = null;
    setSelection(selectedIds);
    syncHistoryFlags();
    refreshDirty();
  }
  function redo() {
    const next = history.redo({ annotations, groups });
    if (!next) return;
    annotations = next.annotations;
    groups = next.groups;
    if (selectedGroupId && !groups.some((g) => g.id === selectedGroupId)) selectedGroupId = null;
    setSelection(selectedIds);
    syncHistoryFlags();
    refreshDirty();
  }
  function groupSelected() {
    if (!canGroup) return;
    pushHistory();
    const name = `${$t.editor.group} ${groups.length + 1}`;
    const result = createGroup(annotations, groups, selectedIds, name);
    if (!result.groupId) return;
    annotations = result.annotations;
    groups = result.groups;
    selectGroup(result.groupId);
    refreshDirty();
  }
  function ungroupSelected() {
    if (!canUngroup) return;
    pushHistory();
    const memberIds = [...selectedIds];
    const result = ungroup(annotations, groups, selectionGroupIds);
    annotations = result.annotations;
    groups = result.groups;
    selectedGroupId = null;
    setSelection(memberIds);
    refreshDirty();
  }
  /** 子元件離開群組（右鍵選單）：該元件獨立+解鎖，群組剩 1 成員自動解除。 */
  function leaveGroupMember(id: string) {
    const target = annotations.find((a) => a.id === id);
    if (!target?.groupId) return;
    pushHistory();
    const result = leaveGroup(annotations, groups, id);
    annotations = result.annotations;
    groups = result.groups;
    selectedGroupId = null;
    setSelection([id]);
    refreshDirty();
  }
  function toggleGroupFlag(groupId: string, flag: "visible" | "locked") {
    pushHistory();
    groups = groups.map((g) => g.id === groupId ? { ...g, [flag]: !g[flag] } : g);
    refreshDirty();
  }
  function renameGroup(groupId: string, name: string) {
    pushHistory();
    groups = groups.map((g) => g.id === groupId ? { ...g, name: name.slice(0, 80) } : g);
    renamingGroupId = null;
    refreshDirty();
  }
  function deleteSelected() {
    // 選群組圖層刪整組：成員鎖定不擋；一般選取只刪未鎖定者
    const deletable = selectedGroupId
      ? groupMembers(annotations, selectedGroupId)
      : selectedList.filter((a) => !lockedOf(a));
    if (!deletable.length) return;
    pushHistory();
    const ids = new Set(deletable.map((a) => a.id));
    annotations = annotations.filter((a) => !ids.has(a.id));
    normalizeDoc();
    setSelection(selectedIds.filter((id) => !ids.has(id)));
    refreshDirty();
  }
  /**
   * 統一複製（Ctrl+C/工具列「複製」按鈕/右鍵同一入口，單一按鈕）：
   * 有選取物件複製物件整包，沒選取複製整張畫面圖（準則見 clipboard.ts decideCopy）。
   */
  async function copyUnified() {
    if (!loaded || busy) return;
    if (decideCopy(selectedList.length) === "package") {
      await copySelected();
    } else {
      await copyWholeImage();
    }
  }
  /**
   * 複製選取整包：內部剪貼簿存可編輯物件 payload（跨分頁共享），
   * 同時渲染 PNG 寫系統剪貼簿供外部 app 貼圖，並記系統圖片指紋。
   */
  async function copySelected() {
    await copyPackage(selectedList, {});
  }
  /**
   * 全部複製：全部物件整包（含隱藏物件與群組），跨分頁貼上是可編輯物件，
   * 與複製選取同一套內部剪貼簿＋系統 PNG＋指紋邏輯；空編輯器停用。
   */
  async function copyAll() {
    if (!loaded || busy || annotations.length === 0) return;
    await copyPackage(annotations, {
      padding: exportPadding, background: exportBackground,
    });
    onToast($t.editor.copied);
  }
  async function copyPackage(items: Annotation[], exportOpts: ExportOptions) {
    if (!items.length) return;
    const ids = new Set(items.map((a) => a.id));
    const payload = {
      annotations: cloneAnnotations(items),
      groups: JSON.parse(JSON.stringify(groups)) as Group[],
    };
    setInternalClipboard({ ...payload, imageFingerprint: null, copiedAt: Date.now() });
    try {
      const current = await refreshMosaics();
      const itemsNow = current.filter((a) => ids.has(a.id));
      const result = buildExportSvg(itemsNow, exportOpts, groups);
      if (result && exportSizeOk(result.bounds)) {
        const canvas = await svgToCanvas(result.svg, result.width, result.height);
        const blob = await new Promise<Blob>((resolve, reject) =>
          canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"));
        await api.copyImageBase64(await blobToBase64(blob));
        const fingerprint = await api.clipboardImageFingerprint().catch(() => null);
        const internal = getInternalClipboard();
        if (internal && internal.annotations === payload.annotations) {
          setInternalClipboard({ ...internal, imageFingerprint: fingerprint });
        }
      }
    } catch {
      // 系統剪貼簿寫入失敗不影響內部整包複製
    }
  }
  /** 貼上內部整包：多物件自動群組，置於目前視野中央，自動選取整組。 */
  function pastePackage(): boolean {
    const internal = getInternalClipboard();
    if (!internal) return false;
    const sanitized = sanitizePastePackage(internal.annotations, internal.groups);
    if (!sanitized) return false;
    const pkg = preparePastePackage(
      sanitized.annotations, sanitized.groups, $t.editor.pasteGroup);
    if (!pkg.annotations.length) return false;
    pushHistory();
    syncViewportSize();
    const bounds = contentBounds(pkg.annotations, pkg.groups);
    const centerX = ((viewportW || 960) / 2 - pan.x) / scale;
    const centerY = ((viewportH || 640) / 2 - pan.y) / scale;
    const dx = bounds ? centerX - (bounds.x + bounds.width / 2) : 0;
    const dy = bounds ? centerY - (bounds.y + bounds.height / 2) : 0;
    const placed = pkg.annotations.map((a) => translateAnnotation(a, dx, dy));
    annotations = [...annotations, ...placed];
    groups = [...groups, ...pkg.groups];
    if (pkg.groups.length === 1
      && placed.every((a) => a.groupId === pkg.groups[0].id)) {
      selectGroup(pkg.groups[0].id);
    } else {
      selectedGroupId = null;
      setSelection(placed.map((a) => a.id));
    }
    tool = "select";
    refreshDirty();
    return true;
  }
  function duplicateSelected() {
    if (!selectedList.length) return;
    pushHistory();
    const { annotations: copies, groups: newGroups } = cloneForPaste(
      selectedList, groups, annotations);
    annotations = [...annotations, ...copies];
    groups = [...groups, ...newGroups];
    if (newGroups.length === 1
      && copies.every((a) => a.groupId === newGroups[0].id)) {
      selectGroup(newGroups[0].id);
    } else {
      selectedGroupId = null;
      setSelection(copies.map((a) => a.id));
    }
    tool = "select";
    refreshDirty();
  }
  /**
   * 統一貼上（Ctrl+V/工具列/右鍵/主畫面事件同一入口）：decidePaste 判斷
   * 內部物件整包 vs 系統剪貼簿外部圖片，準則見 clipboard.ts。
   */
  async function pasteAny() {
    if (!loaded) return;
    const internal = getInternalClipboard();
    const fingerprint = internal
      ? await api.clipboardImageFingerprint().catch(() => null)
      : null;
    if (decidePaste(internal, fingerprint) === "package") {
      if (pastePackage()) return;
      onToast($t.editor.noClipboardImage);
      return;
    }
    await pasteImageFromClipboard();
  }
  async function pasteImageFromClipboard() {
    if (!loaded) return;
    try {
      const img = await api.readClipboardImage();
      if (!img) {
        onToast($t.editor.noClipboardImage);
        return;
      }
      const def = defaultForKey("image");
      // 貼在目前視野中央（文件座標），大小不超過視野 80%
      syncViewportSize();
      const viewW = (viewportW || 960) / scale;
      const viewH = (viewportH || 640) / scale;
      const fit = Math.min(1, (viewW * 0.8) / Math.max(1, img.width), (viewH * 0.8) / Math.max(1, img.height));
      const width = Math.max(1, img.width * fit);
      const height = Math.max(1, img.height * fit);
      const centerX = ((viewportW || 960) / 2 - pan.x) / scale;
      const centerY = ((viewportH || 640) / 2 - pan.y) / scale;
      const created: ImageAnnotation = {
        id: newId(), kind: "image",
        x: centerX - width / 2, y: centerY - height / 2, width, height,
        dataUrl: img.dataUrl, torn: false, tornSides: { ...NO_TORN_SIDES },
        seed: Math.floor(Math.random() * 2 ** 31),
        color: def.color, strokeWidth: def.strokeWidth, opacity: def.opacity,
        visible: true, locked: false,
      };
      pushHistory();
      annotations = [...annotations, created];
      setSelection([created.id]);
      tool = "select";
      refreshDirty();
    } catch (e) {
      onToast(String(e), true);
    }
  }
  function toggleArrowHead() {
    const targets = selectionStyleable().filter(
      (a): a is CurveAnnotation | ElbowAnnotation =>
        a.kind === "curve" || a.kind === "elbow",
    );
    if (targets.length) {
      const next = !targets[0].arrowHead;
      pushHistory();
      const ids = new Set(targets.map((a) => a.id));
      annotations = annotations.map((a) =>
        ids.has(a.id) && (a.kind === "curve" || a.kind === "elbow") ? { ...a, arrowHead: next } : a);
      for (const key of new Set(targets.map(defaultKeyForAnnotation))) {
        updateToolDefault(key, { arrowHead: next });
      }
      refreshDirty();
    } else if (tool === "curve" || tool === "elbow") {
      updateToolDefault(tool, { arrowHead: !curDefault.arrowHead });
    }
  }
  function toggleTornImage(a: ImageAnnotation) {
    // 手撕邊是樣式，鎖定不擋
    pushHistory();
    const sides = a.torn ? { ...NO_TORN_SIDES } : { ...ALL_TORN_SIDES };
    replaceAnnotation({
      ...a, torn: anyTornSide(sides), tornSides: sides,
      seed: a.seed || Math.floor(Math.random() * 2 ** 31),
    });
    refreshDirty();
  }
  /** 手撕邊單邊切換：套用到選取的圖片/手撕文字，並同步工具預設。 */
  function toggleTornSide(side: keyof TornSides) {
    const targets = selectionStyleable().filter(
      (a) => a.kind === "image" || (a.kind === "text" && a.style === "torn"),
    );
    if (targets.length) {
      pushHistory();
      const ids = new Set(targets.map((a) => a.id));
      annotations = annotations.map((a) => {
        if (!ids.has(a.id)) return a;
        if (a.kind === "image") {
          const sides = { ...sanitizeTornSides(a.tornSides, a.torn), [side]: !sanitizeTornSides(a.tornSides, a.torn)[side] };
          return { ...a, tornSides: sides, torn: anyTornSide(sides),
            seed: a.seed || Math.floor(Math.random() * 2 ** 31) };
        }
        if (a.kind === "text") {
          const sides = { ...sanitizeTornSides(a.tornSides, true), [side]: !sanitizeTornSides(a.tornSides, true)[side] };
          return { ...a, tornSides: sides };
        }
        return a;
      });
      const first = targets[0];
      const firstSides = first.kind === "image"
        ? sanitizeTornSides(first.tornSides, first.torn)
        : sanitizeTornSides((first as TextAnnotation).tornSides, true);
      const nextSides = { ...firstSides, [side]: !firstSides[side] };
      for (const key of new Set(targets.map(defaultKeyForAnnotation))) {
        updateToolDefault(key, { tornSides: nextSides });
      }
      refreshDirty();
    } else if (tool === "text") {
      const cur = sanitizeTornSides(defaultForKey("text").tornSides, true);
      updateToolDefault("text", { tornSides: { ...cur, [side]: !cur[side] } });
    }
  }
  function moveLayerDir(dir: "front" | "back" | "up" | "down") {
    if (!selectedList.length) return;
    pushHistory();
    annotations = moveSelectionLayer(annotations, selectedIds, dir);
    refreshDirty();
  }
  function toggleVisible(a: Annotation) {
    pushHistory();
    replaceAnnotation({ ...a, visible: a.visible === false ? true : false } as Annotation);
    refreshDirty();
  }
  function toggleLocked(a: Annotation) {
    pushHistory();
    replaceAnnotation({ ...a, locked: !a.locked } as Annotation);
    refreshDirty();
  }
  function toggleSelectedFlag(flag: "visible" | "locked") {
    if (selectedGroupId) { toggleGroupFlag(selectedGroupId, flag); return; }
    if (!selectedList.length) return;
    pushHistory();
    const target = flag === "visible"
      ? selectedList.some((a) => !visibleOf(a))
      : selectedList.some((a) => !lockedOf(a));
    const ids = new Set(selectedIds);
    annotations = annotations.map((a) =>
      ids.has(a.id) ? ({ ...a, [flag]: target } as Annotation) : a);
    refreshDirty();
  }

  function beginPropEdit() {
    if (selectedList.length && !propEditCaptured) { pushHistory(); propEditCaptured = true; }
  }
  function endPropEdit() { propEditCaptured = false; refreshDirty(); }
  function applyProp(patch: Partial<Annotation>) {
    syncDefaultsFromPatch(patch as Partial<Annotation> & Record<string, unknown>);
    const ids = new Set(selectionStyleable().map((a) => a.id));
    if (!ids.size) return;
    annotations = annotations.map((a) => {
      if (!ids.has(a.id)) return a;
      // 專屬欄位不寫進不相關的 kind，避免專案檔多出雜欄位。
      const filtered: Record<string, unknown> = { ...(patch as Record<string, unknown>) };
      if (a.kind !== "text" && a.kind !== "step") delete filtered.fontSize;
      if (a.kind !== "mosaic") delete filtered.blockSize;
      if (a.kind !== "step") delete filtered.value;
      if (a.kind !== "text") { delete filtered.paperColor; delete filtered.style; }
      if (a.kind !== "curve" && a.kind !== "elbow") delete filtered.arrowHead;
      let next = { ...a, ...filtered } as Annotation;
      if (next.kind === "text" && (patch as any).fontSize) {
        const size = textSizeFor(next, next.text || "文字");
        next = { ...next, width: size.width, height: size.height };
      }
      if (next.kind === "step" && (patch as any).fontSize) {
        next = { ...next, radius: Math.max(12, next.fontSize / 1.05) };
      }
      if (next.kind === "mosaic" && (patch as any).blockSize) {
      }
      return next;
    });
  }
  function pickColor(color: string) {
    syncDefaultsFromPatch({ color });
    const ids = new Set(selectionStyleable().map((a) => a.id));
    if (ids.size) {
      pushHistory();
      annotations = annotations.map((a) => ids.has(a.id) ? ({ ...a, color } as Annotation) : a);
      refreshDirty();
    }
  }
  function applyTextStyle(style: "outline" | "torn") {
    syncDefaultsFromPatch({ style });
    const texts = selectionStyleable().filter((a): a is TextAnnotation => a.kind === "text");
    if (!texts.length) return;
    pushHistory();
    const ids = new Set(texts.map((a) => a.id));
    annotations = annotations.map((a) => {
      if (!ids.has(a.id) || a.kind !== "text") return a;
      const next = { ...a, style, paperColor: a.paperColor || defaultForKey("text").paperColor };
      const size = textSizeFor(next, next.text || "文字");
      return { ...next, width: size.width, height: size.height };
    });
    refreshDirty();
  }
  function pickPaperColor(color: string) {
    syncDefaultsFromPatch({ paperColor: color });
    const ids = new Set(selectionStyleable().filter((a) => a.kind === "text").map((a) => a.id));
    if (!ids.size) return;
    pushHistory();
    annotations = annotations.map((a) =>
      ids.has(a.id) && a.kind === "text" ? { ...a, paperColor: color } : a);
    refreshDirty();
  }

  // ---- 右鍵選單 ----
  interface CtxItem { label: string; shortcut?: string; disabled?: boolean; danger?: boolean; action: () => void }
  function onContextMenu(e: MouseEvent) {
    if (!loaded) return;
    e.preventDefault();
    if (cutMode) { cancelCutMode(); return; }
    if (editing) commitText();
    const wrapRect = wrapEl?.getBoundingClientRect();
    const x = wrapRect ? e.clientX - wrapRect.left : e.clientX;
    const y = wrapRect ? e.clientY - wrapRect.top : e.clientY;
    const pos = {
      x: Math.max(0, Math.min(x, (wrapRect?.width ?? 800) - 230)),
      y: Math.max(0, Math.min(y, (wrapRect?.height ?? 600) - 380)),
    };
    // 右鍵點群組外框＝群組選單（複製/刪除；解除群組只有左上 tab 右鍵）
    const frameEl = (e.target as Element)?.closest?.("[data-group-frame]") as HTMLElement | null;
    if (frameEl?.dataset.groupFrame) {
      selectGroup(frameEl.dataset.groupFrame);
      ctxMenu = { ...pos, targetId: null, groupId: frameEl.dataset.groupFrame };
      return;
    }
    const hit = hitAnnotation(e);
    if (hit && !selectedIds.includes(hit.id)) setSelection([hit.id]);
    ctxMenu = { ...pos, targetId: hit?.id ?? null, groupId: null };
  }
  /** 群組 tab 右鍵：選群組圖層並開群組選單（解除群組唯一入口，另含複製/刪除）。 */
  function onGroupLabelContextMenu(e: MouseEvent, groupId: string) {
    e.preventDefault();
    e.stopPropagation();
    if (!loaded) return;
    if (editing) commitText();
    selectGroup(groupId);
    const wrapRect = wrapEl?.getBoundingClientRect();
    const x = wrapRect ? e.clientX - wrapRect.left : e.clientX;
    const y = wrapRect ? e.clientY - wrapRect.top : e.clientY;
    ctxMenu = {
      x: Math.max(0, Math.min(x, (wrapRect?.width ?? 800) - 230)),
      y: Math.max(0, Math.min(y, (wrapRect?.height ?? 600) - 380)),
      targetId: null,
      groupId,
      fromTab: true,
    };
  }
  function ctxItems(): Array<CtxItem | "sep"> {
    const target = ctxMenu?.targetId
      ? annotations.find((a) => a.id === ctxMenu!.targetId) ?? null
      : null;
    const hasSel = selectedList.length > 0;
    const anyUnlocked = selectedList.some((a) => !lockedOf(a));
    const allLocked = hasSel && selectedList.every((a) => lockedOf(a));
    const anyHidden = selectedList.some((a) => !visibleOf(a));
    const close = (fn: () => void) => () => { ctxMenu = null; fn(); };
    if (ctxMenu?.groupId) {
      // 解除群組只有左上群組 tab 右鍵；外框/圖層面板群組列右鍵只有複製/刪除
      const actions = groupContextActions(!!ctxMenu.fromTab);
      const items: Array<CtxItem | "sep"> = [];
      if (actions.includes("ungroup")) {
        items.push({ label: $t.editor.ungroup, shortcut: "Ctrl+Shift+G", action: close(ungroupSelected) });
      }
      items.push(
        { label: $t.editor.copy, shortcut: "Ctrl+C", action: close(() => void copyUnified()) },
        "sep",
        { label: $t.editor.delete, shortcut: "Delete", danger: true, action: close(deleteSelected) },
      );
      return items;
    }
    if (!target) {
      return [
        { label: $t.editor.paste, shortcut: "Ctrl+V", action: close(() => void pasteAny()) },
        { label: $t.editor.selectAll, shortcut: "Ctrl+A", disabled: !annotations.length, action: close(() => { selectedGroupId = null; setSelection(annotations.map((a) => a.id)); }) },
        "sep",
        { label: $t.editor.undo, shortcut: "Ctrl+Z", disabled: !canUndo, action: close(undo) },
        { label: $t.editor.redo, shortcut: "Ctrl+Y", disabled: !canRedo, action: close(redo) },
        "sep",
        { label: $t.editor.exportImage, disabled: busy, action: close(() => openExportDialog()) },
        { label: $t.editor.copy, shortcut: "Ctrl+C", disabled: busy, action: close(() => void copyUnified()) },
        { label: $t.editor.copyAll, disabled: busy || !annotations.length, action: close(() => void copyAll()) },
      ];
    }
    const items: Array<CtxItem | "sep"> = [];
    // 鎖定=位置鎖定：編輯文字/手撕邊/箭頭頭等樣式項目不因鎖定 disable
    if (target.kind === "text") {
      items.push({ label: $t.editor.editText, action: close(() => beginTextEdit(target)) });
      items.push("sep");
    }
    if (target.kind === "image") {
      items.push({ label: $t.editor.tornImage, action: close(() => toggleTornImage(target)) });
      items.push("sep");
    }
    if (target.kind === "curve" || target.kind === "elbow") {
      items.push({ label: $t.editor.arrowHead, action: close(toggleArrowHead) });
      items.push("sep");
    }
    items.push(
      { label: $t.editor.mergeGroup, shortcut: "Ctrl+G", disabled: !canGroup, action: close(groupSelected) },
    );
    // 子元件右鍵是「離開群組」（只退出自己）；解除整個群組只有群組 tab 右鍵
    if (objectContextGroupAction(!!target.groupId) === "leaveGroup") {
      items.push({ label: $t.editor.leaveGroup, action: close(() => leaveGroupMember(target.id)) });
    }
    items.push(
      "sep",
      { label: $t.editor.copy, shortcut: "Ctrl+C", disabled: !hasSel, action: close(() => void copyUnified()) },
      { label: $t.editor.paste, shortcut: "Ctrl+V", action: close(() => void pasteAny()) },
      "sep",
      { label: $t.editor.bringFront, disabled: !hasSel, action: close(() => moveLayerDir("front")) },
      { label: $t.editor.moveUp, disabled: !hasSel, action: close(() => moveLayerDir("up")) },
      { label: $t.editor.moveDown, disabled: !hasSel, action: close(() => moveLayerDir("down")) },
      { label: $t.editor.sendBack, disabled: !hasSel, action: close(() => moveLayerDir("back")) },
      "sep",
      { label: allLocked ? $t.editor.unlockLayer : $t.editor.lockLayer, disabled: !hasSel, action: close(() => toggleSelectedFlag("locked")) },
      { label: anyHidden ? $t.editor.showLayer : $t.editor.hideLayer, disabled: !hasSel, action: close(() => toggleSelectedFlag("visible")) },
      "sep",
      { label: $t.editor.delete, shortcut: "Delete", disabled: !anyUnlocked && !selectedGroupId, danger: true, action: close(deleteSelected) },
    );
    return items;
  }

  // ---- 圖層面板 ----
  function layerLabel(a: Annotation): string {
    if (a.name) return a.name;
    const kindLabel = {
      rect: $t.editor.kindRect, ellipse: $t.editor.kindEllipse, arrow: $t.editor.kindArrow,
      pen: $t.editor.kindPen, curve: $t.editor.kindCurve, elbow: $t.editor.kindElbow,
      image: $t.editor.kindImage, text: $t.editor.kindText, step: $t.editor.kindStep,
      mosaic: $t.editor.kindMosaic,
    }[a.kind];
    const summary = annotationSummary(a);
    return summary && summary !== a.kind ? `${kindLabel} · ${summary}` : kindLabel;
  }
  type LayerRow =
    | { type: "group"; group: Group; members: Annotation[] }
    | { type: "member"; annotation: Annotation; inGroup: boolean };
  const layerPanelRows = $derived.by((): LayerRow[] => {
    const rows: LayerRow[] = [];
    const seenGroups = new Set<string>();
    for (let i = annotations.length - 1; i >= 0; i--) {
      const a = annotations[i];
      if (a.groupId) {
        if (seenGroups.has(a.groupId)) continue;
        seenGroups.add(a.groupId);
        const group = groups.find((g) => g.id === a.groupId);
        if (!group) { rows.push({ type: "member", annotation: a, inGroup: false }); continue; }
        const members = groupMembers(annotations, group.id).reverse();
        rows.push({ type: "group", group, members });
        if (!collapsedGroupIds.includes(group.id)) {
          for (const m of members) rows.push({ type: "member", annotation: m, inGroup: true });
        }
      } else {
        rows.push({ type: "member", annotation: a, inGroup: false });
      }
    }
    return rows;
  });
  function toggleGroupCollapsed(groupId: string) {
    collapsedGroupIds = collapsedGroupIds.includes(groupId)
      ? collapsedGroupIds.filter((id) => id !== groupId)
      : [...collapsedGroupIds, groupId];
  }
  function onGroupRowClick(e: MouseEvent, group: Group) {
    const memberIds = groupMembers(annotations, group.id).map((a) => a.id);
    if (e.ctrlKey || e.metaKey || e.shiftKey) {
      const allIn = memberIds.every((id) => selectedIds.includes(id));
      setSelection(allIn
        ? selectedIds.filter((id) => !memberIds.includes(id))
        : [...selectedIds, ...memberIds]);
    } else {
      selectGroup(group.id);
    }
    tool = "select";
  }
  function onMemberRowClick(e: MouseEvent, a: Annotation) {
    // 點成員列只選成員；Shift/Ctrl 複選單一物件（群組圖層下彼此獨立）
    if (e.ctrlKey || e.metaKey || e.shiftKey) {
      setSelection(selectedIds.includes(a.id)
        ? selectedIds.filter((id) => id !== a.id)
        : [...selectedIds, a.id]);
    } else {
      setSelection([a.id]);
    }
    tool = "select";
  }
  /** 圖層面板右鍵：成員列開物件選單（含離開群組），群組列開群組選單（複製/刪除，無解除群組）。 */
  function onLayerRowContextMenu(e: MouseEvent, row: LayerRow) {
    e.preventDefault();
    e.stopPropagation();
    if (!loaded) return;
    if (editing) commitText();
    const wrapRect = wrapEl?.getBoundingClientRect();
    const x = wrapRect ? e.clientX - wrapRect.left : e.clientX;
    const y = wrapRect ? e.clientY - wrapRect.top : e.clientY;
    const pos = {
      x: Math.max(0, Math.min(x, (wrapRect?.width ?? 800) - 230)),
      y: Math.max(0, Math.min(y, (wrapRect?.height ?? 600) - 380)),
    };
    if (row.type === "group") {
      selectGroup(row.group.id);
      ctxMenu = { ...pos, targetId: null, groupId: row.group.id };
    } else {
      if (!selectedIds.includes(row.annotation.id)) setSelection([row.annotation.id]);
      ctxMenu = { ...pos, targetId: row.annotation.id, groupId: null };
    }
    tool = "select";
  }
  /** 拖群組名標籤：選群組圖層並整組移動（與拖外框相同）。 */
  function onGroupLabelPointerDown(e: PointerEvent, groupId: string) {
    if (e.button !== 0 || tool !== "select") return;
    e.preventDefault();
    e.stopPropagation();
    if (editing) commitText();
    selectGroup(groupId);
    viewport?.setPointerCapture(e.pointerId);
    const movable = groupMovable(groupId);
    drag = movable.length
      ? { type: "move", ids: movable.map((a) => a.id), start: clampPoint(toImagePoint(e)), origs: cloneAnnotations(movable), pushed: false }
      : null;
  }
  /**
   * 圖層拖曳放下：target 為群組列或成員列，upperHalf=面板上半（較前層）。
   * - 拖群組：整組移到目標單位前/後。
   * - 拖成員到群組列：加入該群組（移到群組區段邊緣）。
   * - 拖成員到成員列：同群組內排序；目標在群組內＝加入該群組該位置；
   *   目標未群組＝移出群組放到該位置。
   */
  function onLayerDrop(e: DragEvent, target: LayerRow) {
    e.preventDefault();
    if (!dragLayer) return;
    const row = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const upperHalf = e.clientY - row.top < row.height / 2;
    const drag = dragLayer;
    dragLayer = null;
    pushHistory();
    if (drag.type === "group") {
      const memberIds = groupMembers(annotations, drag.id).map((a) => a.id);
      const targetId = target.type === "group"
        ? groupMembers(annotations, target.group.id).at(-1)?.id
        : target.annotation.id;
      if (!targetId || memberIds.includes(targetId)) { refreshDirty(); return; }
      const rest = annotations.filter((a) => !memberIds.includes(a.id));
      const members = annotations.filter((a) => memberIds.includes(a.id));
      let insertAt = rest.findIndex((a) => a.id === targetId);
      if (upperHalf) insertAt += 1;
      // 目標是群組時整段跨過該群組
      if (target.type === "group" && !upperHalf) {
        insertAt = rest.findIndex((a) => a.groupId === target.group.id);
      }
      annotations = [...rest.slice(0, insertAt), ...members, ...rest.slice(insertAt)];
    } else {
      const moving = annotations.find((a) => a.id === drag.id);
      if (!moving) { refreshDirty(); return; }
      if (target.type === "group") {
        if (moving.groupId === target.group.id) { refreshDirty(); return; }
        const rest = annotations.filter((a) => a.id !== moving.id);
        const joined = { ...moving, groupId: target.group.id, locked: true };
        const groupIdx = rest.map((a, i) => (a.groupId === target.group.id ? i : -1)).filter((i) => i >= 0);
        const insertAt = upperHalf ? Math.max(...groupIdx) + 1 : Math.min(...groupIdx);
        annotations = [...rest.slice(0, insertAt), joined, ...rest.slice(insertAt)];
      } else {
        const targetAnn = target.annotation;
        if (targetAnn.id === moving.id) { refreshDirty(); return; }
        const rest = annotations.filter((a) => a.id !== moving.id);
        let moved: Annotation = { ...moving };
        if (targetAnn.groupId) {
          // 加入（或同群組內排序）：新加入者預設鎖定，同群組排序保持原鎖定狀態
          moved = { ...moved, groupId: targetAnn.groupId,
            locked: moving.groupId === targetAnn.groupId ? moving.locked : true };
        } else {
          // 移出群組：預設鎖定隨群組消失
          delete moved.groupId;
          moved = { ...moved, locked: false };
        }
        let insertAt = rest.findIndex((a) => a.id === targetAnn.id);
        if (upperHalf) insertAt += 1;
        annotations = [...rest.slice(0, insertAt), moved, ...rest.slice(insertAt)];
      }
      normalizeDoc();
    }
    refreshDirty();
  }

  /** 匯出畫布：範圍一律全部可見內容聯集邊界（Ken 要求，不再有範圍選擇）。 */
  async function exportCanvas(): Promise<HTMLCanvasElement> {
    if (!loaded) throw new Error($t.editor.notReady);
    const current = await refreshMosaics();
    const result = buildExportSvg(current, {
      scope: "all", padding: exportPadding, background: exportBackground,
    }, groups);
    if (!result) throw new Error($t.editor.exportEmpty);
    if (!exportSizeOk(result.bounds)) {
      throw new Error(fmt($t.editor.exportTooLarge, {
        width: result.width, height: result.height,
      }));
    }
    return svgToCanvas(result.svg, result.width, result.height);
  }
  function canvasToBlob(canvas: HTMLCanvasElement, type: string, quality?: number): Promise<Blob> {
    return new Promise<Blob>((resolve, reject) =>
      canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), type, quality));
  }
  async function exportPngBlob(): Promise<Blob> {
    return canvasToBlob(await exportCanvas(), "image/png");
  }
  async function blobToBase64(blob: Blob): Promise<string> {
    const buf = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    for (let i = 0; i < buf.length; i += 0x8000) {
      binary += String.fromCharCode(...buf.subarray(i, i + 0x8000));
    }
    return btoa(binary);
  }
  /** debug 驗證勾子（autoExport）：免存檔視窗直接匯出 PNG 到截圖目錄。 */
  async function doAutoExport() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      const path = await api.saveImageBytes(await blobToBase64(blob), `${baseName}-annotated.png`);
      markSaved();
      onToast(fmt($t.editor.exported, { path }));
    } catch (e) { onToast(String(e), true); } finally { busy = false; }
  }
  /**
   * 匯出圖檔：原生存檔視窗選位置/檔名，格式由副檔名決定 PNG/JPG。
   * JPG 無透明：背景選透明時透明處填白（選白色本來就是白底）。
   * 取消存檔不報錯、不標記已存。
   */
  /** 按「匯出圖檔」先跳選項對話框（邊距/背景/格式），確認後才開存檔視窗。 */
  function openExportDialog() {
    if (!loaded || busy) return;
    exportDialogOpen = true;
  }
  async function confirmExportDialog() {
    exportDialogOpen = false;
    // 記住上次選擇（失敗不擋匯出）
    void api.getSettings()
      .then((st) => api.saveSettings({
        ...st, exportPadding, exportBackground, exportFormat,
      }))
      .catch(() => {});
    await doExportImage();
  }
  async function doExportImage() {
    if (!loaded || busy) return;
    busy = true;
    try {
      const canvas = await exportCanvas();
      const chosen = await save({
        defaultPath: `${baseName}-annotated.${exportFormat}`,
        filters: exportFormat === "jpg"
          ? [
              { name: "JPG", extensions: ["jpg", "jpeg"] },
              { name: "PNG", extensions: ["png"] },
            ]
          : [
              { name: "PNG", extensions: ["png"] },
              { name: "JPG", extensions: ["jpg", "jpeg"] },
            ],
      });
      if (!chosen) return; // 使用者取消
      const { path, format } = resolveExportImagePath(chosen);
      let blob: Blob;
      if (format === "jpg") {
        const flat = document.createElement("canvas");
        flat.width = canvas.width;
        flat.height = canvas.height;
        const ctx = flat.getContext("2d")!;
        ctx.fillStyle = "#ffffff";
        ctx.fillRect(0, 0, flat.width, flat.height);
        ctx.drawImage(canvas, 0, 0);
        blob = await canvasToBlob(flat, "image/jpeg", 0.92);
      } else {
        blob = await canvasToBlob(canvas, "image/png");
      }
      const saved = await api.saveImageBytesTo(await blobToBase64(blob), path);
      markSaved();
      onToast(fmt($t.editor.exported, { path: saved }));
    } catch (e) { onToast(String(e), true); } finally { busy = false; }
  }
  /**
   * 工具列「裁切」框選（Ken 定義）：按了進入框選模式，在編輯器
   * 畫面內拖拉框選，只對編輯器內的圖有效；框選期間群組框/tab 與選取輔助
   * 隱藏。放開完成把框選區域內容壓平成新圖存截圖目錄、父層開新分頁，
   * 原分頁保留；Esc/右鍵/再按一次按鈕取消。
   */
  function toggleCutMode() {
    if (!loaded || busy || annotations.length === 0) return;
    if (cutMode && cutPurpose === "capture") { cancelCutMode(); return; }
    cutPurpose = "capture";
    if (editing) commitText();
    ctxMenu = null;
    drag = null;
    cutDrag = null;
    cutMode = true;
  }
  function cancelCutMode() {
    cutMode = false;
    cutDrag = null;
  }
  async function captureCutRegion(bounds: Bounds) {
    busy = true;
    try {
      if (!exportSizeOk(bounds)) {
        throw new Error(fmt($t.editor.exportTooLarge, {
          width: bounds.width, height: bounds.height,
        }));
      }
      const current = await refreshMosaics();
      const result = buildCutSvg(current, bounds, groups);
      const canvas = await svgToCanvas(result.svg, result.width, result.height);
      const blob = await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"));
      const path = await api.saveImageBytes(
        await blobToBase64(blob), captureFileName(new Date()));
      onToast(fmt($t.editor.capturedNewTab, { path }));
      onCaptureEditor?.(path);
    } catch (e) { onToast(String(e), true); } finally { busy = false; }
  }
  /**
   * OCR：辨識全部內容或框選區域，結果開右側面板（與圖層同側切換）。
   * 辨識圖一律白底壓平；行 bbox 平移回文件座標供畫布高亮。
   * 不自動覆蓋剪貼簿（面板按鈕手動複製）。
   */
  function openOcrPanel() {
    ocrPanelOpen = true;
    if (layersOpen) onLayersOpenChange?.(false);
  }
  async function runOcr(canvas: HTMLCanvasElement, origin: Point) {
    openOcrPanel();
    ocrBusy = true;
    ocrError = "";
    ocrLines = [];
    ocrHighlight = null;
    try {
      const blob = await canvasToBlob(canvas, "image/png");
      const result = await api.ocrRecognize(await blobToBase64(blob));
      ocrEngine = result.engine;
      ocrLines = offsetOcrLines(result.lines, origin);
    } catch (e) {
      ocrError = String(e);
    } finally {
      ocrBusy = false;
    }
  }
  async function ocrAll() {
    if (!loaded || busy || ocrBusy || annotations.length === 0) return;
    if (editing) commitText();
    busy = true;
    try {
      const current = await refreshMosaics();
      const result = buildExportSvg(current, {
        scope: "all", padding: 0, background: "white",
      }, groups);
      if (!result) throw new Error($t.editor.exportEmpty);
      if (!exportSizeOk(result.bounds)) {
        throw new Error(fmt($t.editor.exportTooLarge, {
          width: result.width, height: result.height,
        }));
      }
      const canvas = await svgToCanvas(result.svg, result.width, result.height);
      busy = false;
      await runOcr(canvas, { x: result.bounds.x, y: result.bounds.y });
    } catch (e) {
      openOcrPanel();
      ocrError = String(e);
    } finally {
      busy = false;
    }
  }
  function toggleOcrRegion() {
    if (!loaded || busy || ocrBusy || annotations.length === 0) return;
    if (cutMode && cutPurpose === "ocr") { cancelCutMode(); return; }
    if (editing) commitText();
    ctxMenu = null;
    drag = null;
    cutDrag = null;
    cutPurpose = "ocr";
    cutMode = true;
  }
  async function ocrRegion(bounds: Bounds) {
    if (!exportSizeOk(bounds)) {
      openOcrPanel();
      ocrError = fmt($t.editor.exportTooLarge, {
        width: bounds.width, height: bounds.height,
      });
      return;
    }
    busy = true;
    try {
      const current = await refreshMosaics();
      const result = buildCutSvg(current, bounds, groups);
      const raw = await svgToCanvas(result.svg, result.width, result.height);
      // 框選圖透明底 -> 白底合成再辨識
      const canvas = document.createElement("canvas");
      canvas.width = raw.width;
      canvas.height = raw.height;
      const ctx = canvas.getContext("2d")!;
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(raw, 0, 0);
      busy = false;
      await runOcr(canvas, { x: bounds.x, y: bounds.y });
    } catch (e) {
      openOcrPanel();
      ocrError = String(e);
    } finally {
      busy = false;
    }
  }
  /** 點 OCR 結果任一行：高亮該行 bbox 並立刻複製該行文字到剪貼簿。 */
  async function copyOcrLine(i: number) {
    const line = ocrLines[i];
    if (!line) return;
    ocrHighlight = i;
    try {
      await writeText(line.text);
      onToast($t.editor.ocrLineCopied);
    } catch (e) {
      onToast(fmt($t.editor.copyFailed, { error: String(e) }), true);
    }
  }
  async function copyOcrText() {
    if (!ocrLines.length) return;
    try {
      await writeText(ocrLines.map((l) => l.text).join("\n"));
      onToast($t.editor.ocrCopied);
    } catch (e) {
      onToast(fmt($t.editor.copyFailed, { error: String(e) }), true);
    }
  }
  /** OCR 全文貼上為文字物件（放在內容左上，選取可拖移調整）。 */
  function pasteOcrAsText() {
    if (!ocrLines.length) return;
    const text = ocrLines.map((l) => l.text).join("\n");
    const def = defaultForKey("text");
    const bounds = contentBounds(annotations, groups);
    const at = bounds ? { x: bounds.x, y: bounds.y } : { x: 0, y: 0 };
    const size = estimateTextSize(text, def.fontSize);
    const ann: TextAnnotation = {
      id: newId(), color: def.color, strokeWidth: def.strokeWidth, opacity: def.opacity,
      visible: true, locked: false,
      kind: "text", x: at.x, y: at.y,
      width: Math.min(Math.max(size.width, 240), 1200), height: size.height,
      text, fontSize: def.fontSize, style: "outline",
      paperColor: def.paperColor, seed: Math.floor(Math.random() * 2 ** 31),
      tornSides: sanitizeTornSides(def.tornSides, true),
    };
    pushHistory();
    annotations = [...annotations, ann];
    selectedGroupId = null;
    setSelection([ann.id]);
    tool = "select";
    refreshDirty();
  }

  /** 複製整張畫面圖到系統剪貼簿（無選取時的統一複製；清內部整包）。 */
  async function copyWholeImage() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      await api.copyImageBase64(await blobToBase64(blob));
      // 整圖複製是新的剪貼簿內容：清內部整包，之後貼上貼這張圖（準則統一）
      clearInternalClipboard();
      markSaved();
      onToast($t.editor.copied);
    } catch (e) { onToast(fmt($t.editor.copyFailed, { error: String(e) }), true); } finally { busy = false; }
  }
  async function pickImage() {
    try {
      const selectedPath = await open({ multiple: false, filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"] }] });
      if (typeof selectedPath === "string") onOpenImage?.(selectedPath);
    } catch (e) { onToast(String(e), true); }
  }

  function handlePos(b: Bounds, handle: Handle): Point {
    const cx = b.x + b.width / 2;
    const cy = b.y + b.height / 2;
    const map: Record<Handle, Point> = {
      nw: { x: b.x, y: b.y }, n: { x: cx, y: b.y }, ne: { x: b.x + b.width, y: b.y },
      e: { x: b.x + b.width, y: cy }, se: { x: b.x + b.width, y: b.y + b.height },
      s: { x: cx, y: b.y + b.height }, sw: { x: b.x, y: b.y + b.height }, w: { x: b.x, y: cy },
    };
    return map[handle];
  }
  const handleCursor: Record<Handle, string> = {
    nw: "nwse-resize", se: "nwse-resize", ne: "nesw-resize", sw: "nesw-resize",
    n: "ns-resize", s: "ns-resize", e: "ew-resize", w: "ew-resize",
  };
  /** 畫布游標依工具/拖曳狀態：繪圖類十字、文字 I-beam、選取預設、拖移/平移 grabbing、縮放對應方向。 */
  const viewportCursor = $derived(
    cutMode ? "crosshair"
    : drag?.type === "resize" ? handleCursor[drag.handle]
    : drag?.type === "elbowMid" ? "ew-resize"
    : drag ? (drag.type === "draw" ? (drag.tool === "text" ? "text" : "crosshair") : "grabbing")
    : spaceDown ? "grab"
    : tool === "text" ? "text"
    : tool === "select" ? "default"
    : "crosshair",
  );
  const showTextStyle = $derived(
    tool === "text" || selectedList.some((a) => a.kind === "text"),
  );
  const currentTextStyle = $derived(
    selected?.kind === "text" ? selected.style : defaultForKey("text").textStyle,
  );
  const showArrowHead = $derived(
    tool === "curve" || tool === "elbow"
      || selectedList.some((a) => a.kind === "curve" || a.kind === "elbow"),
  );
  const currentArrowHead = $derived(
    selected?.kind === "curve" || selected?.kind === "elbow"
      ? selected.arrowHead
      : curDefault.arrowHead,
  );
  const selectedSteps = $derived(selectedList.filter((a) => a.kind === "step"));
  const showStepNumber = $derived(tool === "step" || selectedSteps.length > 0);
  const showBlockSize = $derived(
    tool === "mosaic" || selectedList.some((a) => a.kind === "mosaic"),
  );
  const currentBlockSize = $derived(
    selected?.kind === "mosaic" ? selected.blockSize : defaultForKey("mosaic").blockSize,
  );
  const currentTornSides = $derived.by((): TornSides => {
    const img = selectedList.find((a) => a.kind === "image");
    if (img?.kind === "image") return sanitizeTornSides(img.tornSides, img.torn);
    const txt = selectedList.find((a) => a.kind === "text" && a.style === "torn");
    if (txt?.kind === "text") return sanitizeTornSides(txt.tornSides, true);
    return sanitizeTornSides(defaultForKey("text").tornSides, true);
  });
  const showTornSides = $derived(
    selectedList.some((a) => a.kind === "image" || (a.kind === "text" && a.style === "torn"))
      || (tool === "text" && currentTextStyle === "torn"),
  );
</script>

<div class="editor-wrap" bind:this={wrapEl}>
  <div class="toolbar">
    <button class={[cutMode && "active-toggle"]} disabled={!loaded || busy || annotations.length === 0}
      onclick={toggleCutMode} title={$t.editor.captureHint} aria-label={$t.editor.capture}
      aria-pressed={cutMode}>
      <Crop size={16} />{$t.editor.capture}
    </button>
    {#if ocrSupported}
      <button disabled={!loaded || busy || ocrBusy || annotations.length === 0}
        onclick={() => void ocrAll()} title={$t.editor.ocrHint} aria-label={$t.editor.ocr}>
        <ScanText size={16} />{$t.editor.ocr}
      </button>
      <button class={[cutMode && cutPurpose === "ocr" && "active-toggle"]}
        disabled={!loaded || busy || ocrBusy || annotations.length === 0}
        onclick={toggleOcrRegion} title={$t.editor.ocrRegionHint} aria-label={$t.editor.ocrRegion}
        aria-pressed={cutMode && cutPurpose === "ocr"}>
        <ScanSearch size={16} />{$t.editor.ocrRegion}
      </button>
    {/if}
    <button onclick={pickImage} aria-label={$t.editor.openImage}><ImagePlus size={16} />{$t.editor.openImage}</button>
    <button class="icon" disabled={!canUndo} onclick={undo} title={$t.editor.undo} aria-label={$t.editor.undo}><Undo2 size={16} /></button>
    <button class="icon" disabled={!canRedo} onclick={redo} title={$t.editor.redo} aria-label={$t.editor.redo}><Redo2 size={16} /></button>
    <button class="icon" disabled={!loaded} onclick={fit} title={$t.editor.zoomFit} aria-label={$t.editor.zoomFit}><Maximize size={16} /></button>
    <button disabled={!loaded} onclick={zoom100}>{$t.editor.zoom100}</button>
    <span class="muted small">{Math.round(scale * 100)}%</span>
    <button disabled={!loaded || busy} onclick={() => void copyUnified()}
      title="{$t.editor.copyHint} (Ctrl+C)" aria-label={$t.editor.copy}>
      <Copy size={16} />{$t.editor.copy}
    </button>
    <button disabled={!loaded || busy || annotations.length === 0} onclick={() => void copyAll()}
      title={$t.editor.copyAllHint} aria-label={$t.editor.copyAll}>
      <CopyPlus size={16} />{$t.editor.copyAll}
    </button>
    <button disabled={!loaded} onclick={() => void pasteAny()} title="{$t.editor.paste} (Ctrl+V)" aria-label={$t.editor.paste}>
      <ClipboardPaste size={16} />{$t.editor.paste}
    </button>
    <button class={["icon", layersOpen && "active-toggle"]} onclick={() => { ocrPanelOpen = false; onLayersOpenChange?.(!layersOpen); }}
      title={$t.editor.layers} aria-label={$t.editor.layers} aria-pressed={layersOpen}><Layers size={16} /></button>
    <span class="spacer"></span>
    <button class="primary" disabled={!loaded || busy} onclick={openExportDialog} aria-label={$t.editor.exportImage}>
      <Download size={16} />{$t.editor.exportImage}
    </button>
  </div>

  {#if exportDialogOpen}
    <!-- 匯出選項對話框：邊距/背景/格式在此選（記住上次），確認後開存檔視窗 -->
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="export-dialog-backdrop" onclick={() => (exportDialogOpen = false)}>
      <div class="export-dialog card" role="dialog" aria-modal="true" tabindex="-1" aria-label={$t.editor.exportImage}
        onclick={(e) => e.stopPropagation()}
        onkeydown={(e) => { if (e.key === "Escape") exportDialogOpen = false; }}>
        <div class="export-dialog-title">{$t.editor.exportImage}</div>
        <label class="export-opt">{$t.editor.exportFormat}
          <span class="segmented">
            <button class={[exportFormat === "png" && "active"]} aria-pressed={exportFormat === "png"}
              onclick={() => (exportFormat = "png")}>PNG</button>
            <button class={[exportFormat === "jpg" && "active"]} aria-pressed={exportFormat === "jpg"}
              onclick={() => (exportFormat = "jpg")}>JPG</button>
          </span>
        </label>
        <label class="export-opt">{$t.editor.exportPadding}
          <select bind:value={exportPadding} aria-label={$t.editor.exportPadding}>
            <option value={0}>0</option>
            <option value={8}>8</option>
            <option value={16}>16</option>
            <option value={32}>32</option>
          </select>
        </label>
        <label class="export-opt">{$t.editor.exportBackground}
          <select bind:value={exportBackground} aria-label={$t.editor.exportBackground}>
            <option value="transparent">{$t.editor.exportTransparent}</option>
            <option value="white">{$t.editor.exportWhite}</option>
          </select>
        </label>
        {#if exportFormat === "jpg" && exportBackground === "transparent"}
          <div class="muted small">{$t.editor.exportJpgWhiteNote}</div>
        {/if}
        <div class="export-dialog-actions">
          <button onclick={() => (exportDialogOpen = false)}>{$t.editor.exportCancel}</button>
          <button class="primary" onclick={() => void confirmExportDialog()}>{$t.editor.exportConfirm}</button>
        </div>
      </div>
    </div>
  {/if}

  {#if !imagePath && !scenePath}
    <div class="empty card">
      <p>{$t.editor.tabsEmpty}</p>
      <p class="muted small">{$t.editor.hint}</p>
    </div>
  {:else if loadError}
    <div class="banner warn" role="alert">{loadError}</div>
  {:else}
    <div class="editor-body">
      <div class="tool-rail" role="toolbar" aria-label="tools">
        {#each tools as item (item.id)}
          {const Icon = $derived(item.icon)}
          <button
            class={["tool", tool === item.id && "active"]}
            title={item.label()}
            aria-label={item.label()}
            aria-pressed={tool === item.id}
            onclick={() => (tool = item.id)}
          >
            <Icon size={19} />
            {#if item.id === "ellipseFill"}<span class="fill-dot"></span>{/if}
          </button>
        {/each}
      </div>

      <div
        class={["viewport", cutMode && "cut-mode", (drag?.type === "move" || drag?.type === "pan") && "dragging"]}
        style="background-position:{pan.x}px {pan.y}px;background-size:{24 * scale}px {24 * scale}px;cursor:{viewportCursor}"
        bind:this={viewport}
        id="{clipUid}-viewport"
        role="application"
        aria-label={$t.nav.editor}
        onpointerdown={onPointerDown}
        onpointermove={onPointerMove}
        onpointerup={onPointerUp}
        onpointercancel={onPointerCancel}
        ondblclick={onDblClick}
        oncontextmenu={onContextMenu}
      >
        {#if loaded}
          <svg class="stage-svg" width={viewportW} height={viewportH}
            viewBox="{-pan.x / scale} {-pan.y / scale} {viewportW / scale} {viewportH / scale}"
            preserveAspectRatio="none" aria-hidden="true">
            <defs>
              {#each annotations as a (a.id)}
                {#if a.kind === "image" && a.torn}
                  <clipPath id={clipIdFor(a.id)}>
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed, sanitizeTornSides(a.tornSides, a.torn))} />
                  </clipPath>
                {/if}
              {/each}
            </defs>
              {#each annotations as a (a.id)}
                <g data-annotation-id={a.id}
                  opacity={!visibleOf(a) ? a.opacity * 0.18 : a.opacity}
                  style="pointer-events:{!cutMode && (tool === 'select' || tool === 'step') && visibleOf(a) ? 'auto' : 'none'};cursor:{cutMode ? 'crosshair' : tool === 'step' ? (a.kind === 'step' ? (lockedOf(a) ? 'default' : 'move') : 'default') : lockedOf(a) ? 'default' : 'move'}">
                  {#if a.kind === "rect"}
                    <rect x={a.x} y={a.y} width={a.width} height={a.height}
                      fill={a.filled ? a.color : "transparent"} stroke={a.color} stroke-width={a.strokeWidth} />
                  {:else if a.kind === "ellipse"}
                    <ellipse cx={a.x + a.width / 2} cy={a.y + a.height / 2} rx={a.width / 2} ry={a.height / 2}
                      fill={a.filled ? a.color : "transparent"} stroke={a.color} stroke-width={a.strokeWidth} />
                  {:else if a.kind === "arrow"}
                    <line x1={a.x1} y1={a.y1} x2={a.x2} y2={a.y2} stroke="transparent" stroke-width={Math.max(14, a.strokeWidth * 3)} />
                    <line x1={a.x1} y1={a.y1} x2={a.x2} y2={a.y2} stroke={a.color} stroke-width={a.strokeWidth} stroke-linecap="round" />
                    <polygon points={arrowHeadPoints(a).map((p) => `${p.x},${p.y}`).join(" ")} fill={a.color} />
                  {:else if a.kind === "pen"}
                    <path d={a.points.map((p, i) => `${i === 0 ? "M" : "L"}${p.x} ${p.y}`).join(" ")}
                      fill="none" stroke="transparent" stroke-width={Math.max(14, a.strokeWidth * 3)} stroke-linecap="round" stroke-linejoin="round" />
                    <path d={a.points.map((p, i) => `${i === 0 ? "M" : "L"}${p.x} ${p.y}`).join(" ")}
                      fill="none" stroke={a.color} stroke-width={a.strokeWidth} stroke-linecap="round" stroke-linejoin="round" />
                  {:else if a.kind === "curve"}
                    <path d={curvePath(a.points)}
                      fill="none" stroke="transparent" stroke-width={Math.max(14, a.strokeWidth * 3)} stroke-linecap="round" stroke-linejoin="round" />
                    <path d={curvePath(a.points)}
                      fill="none" stroke={a.color} stroke-width={a.strokeWidth} stroke-linecap="round" stroke-linejoin="round" />
                    {#if a.arrowHead && a.points.length >= 2}
                      <polygon points={lineArrowHead(a.points[a.points.length - 1], a.points[a.points.length - 2], a.strokeWidth).map((p) => `${p.x},${p.y}`).join(" ")} fill={a.color} />
                    {/if}
                  {:else if a.kind === "elbow"}
                    <path d={elbowPath(a)}
                      fill="none" stroke="transparent" stroke-width={Math.max(14, a.strokeWidth * 3)} stroke-linecap="round" stroke-linejoin="round" />
                    <path d={elbowPath(a)}
                      fill="none" stroke={a.color} stroke-width={a.strokeWidth} stroke-linecap="round" stroke-linejoin="round" />
                    {#if a.arrowHead}
                      {const pts = $derived(elbowPoints(a))}
                      <polygon points={lineArrowHead({ x: a.x2, y: a.y2 }, pts[pts.length - 2] ?? { x: a.x1, y: a.y1 }, a.strokeWidth).map((p) => `${p.x},${p.y}`).join(" ")} fill={a.color} />
                    {/if}
                  {:else if a.kind === "image"}
                    {#if a.torn}
                      <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed, sanitizeTornSides(a.tornSides, a.torn))}
                        transform="translate(3 4)" fill="rgba(0,0,0,0.25)" />
                      <image x={a.x} y={a.y} width={a.width} height={a.height} preserveAspectRatio="none"
                        href={a.dataUrl} clip-path="url(#{clipIdFor(a.id)})" />
                    {:else}
                      <image x={a.x} y={a.y} width={a.width} height={a.height} preserveAspectRatio="none" href={a.dataUrl} />
                    {/if}
                  {:else if a.kind === "text" && a.style === "torn"}
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed, sanitizeTornSides(a.tornSides, true))}
                      transform="translate(3 4)" fill="rgba(0,0,0,0.25)" />
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed, sanitizeTornSides(a.tornSides, true))} fill={a.paperColor} />
                    <text x={a.x + 14} y={a.y + 10} font-size={a.fontSize} font-weight="700" fill={a.color}
                      style="font-family:'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif">
                      {#each wrapTextLines(a.text, a.fontSize, a.width - 28) as line, i}
                        <tspan x={a.x + 14} dy={i === 0 ? a.fontSize : a.fontSize * 1.3}>{line || " "}</tspan>
                      {/each}
                    </text>
                  {:else if a.kind === "text"}
                    <rect x={a.x} y={a.y} width={a.width} height={a.height} fill="transparent" />
                    <text x={a.x + 4} y={a.y} font-size={a.fontSize} font-weight="700" fill={a.color} stroke="#ffffff"
                      stroke-width={Math.max(2, a.fontSize / 8)} paint-order="stroke" stroke-linejoin="round"
                      style="font-family:'Segoe UI','Microsoft JhengHei','PingFang TC','Noto Sans TC',sans-serif">
                      {#each a.text.split("\n") as line, i}
                        <tspan x={a.x + 4} dy={i === 0 ? a.fontSize : a.fontSize * 1.25}>{line || " "}</tspan>
                      {/each}
                    </text>
                  {:else if a.kind === "step"}
                    <circle cx={a.x} cy={a.y} r={a.radius} fill={a.color} stroke="#ffffff" stroke-width={Math.max(2, a.radius / 7)} />
                    <text x={a.x} y={a.y} text-anchor="middle" dominant-baseline="central"
                      font-size={a.fontSize} font-weight="800" fill="#ffffff">{a.value}</text>
                  {:else if a.kind === "mosaic"}
                    {#if a.dataUrl}
                      <image x={a.x} y={a.y} width={a.width} height={a.height} preserveAspectRatio="none" href={a.dataUrl} />
                    {:else}
                      <rect x={a.x} y={a.y} width={a.width} height={a.height} fill="#6b7280" />
                    {/if}
                  {/if}
                </g>
              {/each}
              {#each cutMode ? [] : groupFrames as frame (frame.group.id)}
                <rect data-group-frame={frame.group.id}
                  x={frame.bounds.x} y={frame.bounds.y}
                  width={frame.bounds.width} height={frame.bounds.height}
                  fill="none"
                  stroke={frame.active ? "#7c3aed" : frame.memberSelected ? "#a78bfa" : "#c4b5fd"}
                  stroke-width={(frame.active ? 2 : frame.memberSelected ? 1.5 : 1.25) / scale}
                  stroke-dasharray="{8 / scale} {5 / scale}"
                  opacity={frame.hidden ? 0.3 : frame.active || frame.memberSelected ? 1 : 0.65}
                  style="pointer-events:stroke;cursor:move" />
              {/each}
              {#each cutMode ? [] : selectedList as a (a.id)}
                {const b = $derived(boundsOf(a))}
                <rect x={b.x} y={b.y} width={b.width} height={b.height}
                  fill="none" stroke="#2563eb" stroke-width={1.5 / scale} stroke-dasharray="{6 / scale} {4 / scale}"
                  style="pointer-events:none" />
              {/each}
              {#if selectedBounds && selectionMovable().length && !editing && !cutMode}
                {#each HANDLES as handle (handle)}
                  {const pos = $derived(handlePos(selectedBounds, handle))}
                  <rect data-handle={handle} x={pos.x - 5 / scale} y={pos.y - 5 / scale}
                    width={10 / scale} height={10 / scale} fill="#ffffff" stroke="#2563eb" stroke-width={1.5 / scale}
                    style="cursor:{handleCursor[handle]}" />
                {/each}
              {/if}
            {#if ocrPanelOpen && ocrHighlight !== null && ocrLines[ocrHighlight]}
              {const hl = $derived(ocrLines[ocrHighlight])}
              <rect class="ocr-highlight" x={hl.x} y={hl.y} width={hl.width} height={hl.height}
                fill="rgba(37,99,235,0.18)" stroke="#2563eb" stroke-width={2 / scale}
                pointer-events="none" />
            {/if}
          </svg>
          {#if cutMode}
            {#if cutBounds && cutBounds.width > 0 && cutBounds.height > 0}
              {const sx = $derived(pan.x + cutBounds.x * scale)}
              {const sy = $derived(pan.y + cutBounds.y * scale)}
              {const sw = $derived(cutBounds.width * scale)}
              {const sh = $derived(cutBounds.height * scale)}
              <div class="cut-mask" style="left:0;top:0;width:100%;height:{Math.max(0, sy)}px"></div>
              <div class="cut-mask" style="left:0;top:{sy + sh}px;width:100%;bottom:0"></div>
              <div class="cut-mask" style="left:0;top:{sy}px;width:{Math.max(0, sx)}px;height:{sh}px"></div>
              <div class="cut-mask" style="left:{sx + sw}px;top:{sy}px;right:0;height:{sh}px"></div>
              <div class="cut-rect" style="left:{sx}px;top:{sy}px;width:{sw}px;height:{sh}px"></div>
              <div class="cut-size" style="left:{sx}px;top:{sy}px">{cutBounds.width} × {cutBounds.height}</div>
            {:else}
              <div class="cut-mask" style="inset:0"></div>
              <div class="cut-hint">{cutPurpose === "ocr" ? $t.editor.ocrCutHint : $t.editor.cutHint}</div>
            {/if}
          {/if}
          {#each cutMode ? [] : groupFrames as frame (frame.group.id)}
            {const labelPos = $derived(groupLabelPosition(
              frame.bounds, pan, scale, viewportW, viewportH,
              Math.min(240, 44 + (frame.group.name || $t.editor.group).length * 12)))}
            {#if labelPos.visible}
            <button class={["group-label", frame.active && "active", frame.hidden && "hidden-group", !frame.active && !frame.memberSelected && "idle", labelPos.clamped && "clamped"]}
              style="left:{labelPos.x}px;top:{labelPos.y}px"
              title={$t.editor.dragGroup}
              onpointerdown={(e) => onGroupLabelPointerDown(e, frame.group.id)}
              oncontextmenu={(e) => onGroupLabelContextMenu(e, frame.group.id)}>
              <GroupIcon size={12} />{frame.group.name || $t.editor.group}
            </button>
            {/if}
          {/each}
          {#if editing}
            {const target = $derived(annotations.find((a) => a.id === editing?.id))}
            {#if target?.kind === "text"}
              <textarea
                class="text-editor"
                {@attach focusTextEditor}
                placeholder={$t.editor.textPlaceholder}
                style="left:{pan.x + target.x * scale}px;top:{pan.y + target.y * scale}px;width:{Math.max(180, target.width * scale)}px;font-size:{target.fontSize * scale}px;color:{target.color}"
                oncompositionstart={() => (textComposing = true)}
                oncompositionend={(e) => { textComposing = false; syncEditingText(e.currentTarget.value); }}
                oninput={(e) => { if (!textComposing) syncEditingText(e.currentTarget.value); }}
                onkeydown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); commitText(); }
                  if (e.key === "Escape" && !e.isComposing) { e.preventDefault(); cancelText(); }
                  e.stopPropagation();
                }}
                onblur={() => { if (!textComposing) commitText(); }}
                onpointerdown={(e) => e.stopPropagation()}
                ondblclick={(e) => e.stopPropagation()}
                oncontextmenu={(e) => e.stopPropagation()}
              ></textarea>
            {/if}
          {/if}
          {#if scrollAxisY.visible}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="scrollbar scrollbar-y" role="scrollbar" aria-orientation="vertical"
              aria-label={$t.editor.scrollVertical}
              aria-valuemin="0" aria-valuemax="100" tabindex="-1" aria-controls="{clipUid}-viewport"
              aria-valuenow={Math.round(scrollAxisY.thumbStart * 100)}
              style="bottom:{scrollAxisX.visible ? 12 : 0}px"
              onpointerdown={(e) => onScrollTrackDown(e, "y")}
              oncontextmenu={(e) => { e.preventDefault(); e.stopPropagation(); }}>
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="scroll-thumb"
                style="top:{scrollAxisY.thumbStart * Math.max(0, scrollTrackH - scrollThumbH)}px;height:{scrollThumbH}px"
                onpointerdown={(e) => onScrollThumbDown(e, "y")}
                onpointermove={onScrollThumbMove}
                onpointerup={onScrollThumbUp}
                onpointercancel={onScrollThumbUp}></div>
            </div>
          {/if}
          {#if scrollAxisX.visible}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="scrollbar scrollbar-x" role="scrollbar" aria-orientation="horizontal"
              aria-label={$t.editor.scrollHorizontal}
              aria-valuemin="0" aria-valuemax="100" tabindex="-1" aria-controls="{clipUid}-viewport"
              aria-valuenow={Math.round(scrollAxisX.thumbStart * 100)}
              style="right:{scrollAxisY.visible ? 12 : 0}px"
              onpointerdown={(e) => onScrollTrackDown(e, "x")}
              oncontextmenu={(e) => { e.preventDefault(); e.stopPropagation(); }}>
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="scroll-thumb"
                style="left:{scrollAxisX.thumbStart * Math.max(0, scrollTrackW - scrollThumbW)}px;width:{scrollThumbW}px"
                onpointerdown={(e) => onScrollThumbDown(e, "x")}
                onpointermove={onScrollThumbMove}
                onpointerup={onScrollThumbUp}
                onpointercancel={onScrollThumbUp}></div>
            </div>
          {/if}
        {/if}
      </div>

      {#if layersOpen}
        <div class="layer-panel" aria-label={$t.editor.layers}>
          <div class="layer-head"><Layers size={14} />{$t.editor.layers}</div>
          <div class="layer-list">
            {#each layerPanelRows as row (row.type === "group" ? `g:${row.group.id}` : row.annotation.id)}
              {#if row.type === "group"}
                {const group = $derived(row.group)}
                {const memberIds = $derived(row.members.map((m) => m.id))}
                <div
                  class={["layer-row", "group-row",
                    selectedGroupId === group.id && "selected",
                    !group.visible && "hidden-layer"]}
                  role="button" tabindex="0" draggable="true"
                  title={group.name || $t.editor.group}
                  onclick={(e) => onGroupRowClick(e, group)}
                  oncontextmenu={(e) => onLayerRowContextMenu(e, row)}
                  ondblclick={() => { renamingGroupId = group.id; renameGroupValue = group.name; }}
                  onkeydown={(e) => { if (e.key === "Enter") onGroupRowClick(e as unknown as MouseEvent, group); }}
                  ondragstart={(e) => { dragLayer = { type: "group", id: group.id }; e.dataTransfer?.setData("text/plain", group.id); }}
                  ondragover={(e) => e.preventDefault()}
                  ondrop={(e) => onLayerDrop(e, row)}
                >
                  <button class="layer-btn" title={collapsedGroupIds.includes(group.id) ? $t.editor.expandGroup : $t.editor.collapseGroup}
                    aria-label={collapsedGroupIds.includes(group.id) ? $t.editor.expandGroup : $t.editor.collapseGroup}
                    onclick={(e) => { e.stopPropagation(); toggleGroupCollapsed(group.id); }}>
                    {#if collapsedGroupIds.includes(group.id)}<ChevronRight size={14} />{:else}<ChevronDown size={14} />{/if}
                  </button>
                  <GroupIcon size={14} />
                  {#if renamingGroupId === group.id}
                    <input class="rename-input" bind:value={renameGroupValue}
                      onclick={(e) => e.stopPropagation()}
                      onkeydown={(e) => {
                        e.stopPropagation();
                        // IME 組字中的 Enter/Esc 是選字/取消組字，不是改名/取消改名
                        if (isImeComposing(e)) return;
                        if (e.key === "Enter") renameGroup(group.id, renameGroupValue);
                        if (e.key === "Escape") renamingGroupId = null;
                      }}
                      onblur={() => renameGroup(group.id, renameGroupValue)} />
                  {:else}
                    <button class="layer-name rename-btn"
                      title={$t.editor.renameGroup}
                      ondblclick={(e) => { e.stopPropagation(); renamingGroupId = group.id; renameGroupValue = group.name; }}>
                      {group.name || $t.editor.group} ({row.members.length})
                    </button>
                  {/if}
                  <button class="layer-btn" title={group.visible ? $t.editor.hideLayer : $t.editor.showLayer}
                    aria-label={group.visible ? $t.editor.hideLayer : $t.editor.showLayer}
                    onclick={(e) => { e.stopPropagation(); toggleGroupFlag(group.id, "visible"); }}>
                    {#if group.visible}<Eye size={14} />{:else}<EyeOff size={14} />{/if}
                  </button>
                  <button class="layer-btn" title={group.locked ? $t.editor.unlockLayer : $t.editor.lockLayer}
                    aria-label={group.locked ? $t.editor.unlockLayer : $t.editor.lockLayer}
                    onclick={(e) => { e.stopPropagation(); toggleGroupFlag(group.id, "locked"); }}>
                    {#if group.locked}<Lock size={14} />{:else}<LockOpen size={14} />{/if}
                  </button>
                </div>
              {:else}
                {const a = $derived(row.annotation)}
                <div
                  class={["layer-row", row.inGroup && "in-group",
                    selectedIds.includes(a.id) && "selected", !visibleOf(a) && "hidden-layer"]}
                  role="button" tabindex="0" draggable="true"
                  title={layerLabel(a)}
                  onclick={(e) => onMemberRowClick(e, a)}
                  oncontextmenu={(e) => onLayerRowContextMenu(e, row)}
                  ondblclick={() => { if (a.kind === "text") beginTextEdit(a); }}
                  onkeydown={(e) => { if (e.key === "Enter") onMemberRowClick(e as unknown as MouseEvent, a); }}
                  ondragstart={(e) => { dragLayer = { type: "member", id: a.id }; e.dataTransfer?.setData("text/plain", a.id); }}
                  ondragover={(e) => e.preventDefault()}
                  ondrop={(e) => onLayerDrop(e, row)}
                >
                  <GripVertical size={13} class="grip" />
                  <span class="layer-name">{layerLabel(a)}</span>
                  <button class="layer-btn" title={a.visible === false ? $t.editor.showLayer : $t.editor.hideLayer}
                    aria-label={a.visible === false ? $t.editor.showLayer : $t.editor.hideLayer}
                    onclick={(e) => { e.stopPropagation(); toggleVisible(a); }}>
                    {#if a.visible === false}<EyeOff size={14} />{:else}<Eye size={14} />{/if}
                  </button>
                  <button class="layer-btn" title={a.locked ? $t.editor.unlockLayer : $t.editor.lockLayer}
                    aria-label={a.locked ? $t.editor.unlockLayer : $t.editor.lockLayer}
                    onclick={(e) => { e.stopPropagation(); toggleLocked(a); }}>
                    {#if a.locked}<Lock size={14} />{:else}<LockOpen size={14} />{/if}
                  </button>
                </div>
              {/if}
            {/each}
          </div>
        </div>
      {/if}
      {#if ocrPanelOpen}
        <div class="layer-panel ocr-panel" aria-label={$t.editor.ocrPanel}>
          <div class="layer-head">
            <ScanText size={14} />{$t.editor.ocrPanel}
            {#if ocrEngine}<span class="muted small">{fmt($t.editor.ocrEngine, { engine: ocrEngine })}</span>{/if}
            <span class="spacer"></span>
            <button class="layer-btn" title={$t.editor.ocrClose} aria-label={$t.editor.ocrClose}
              onclick={() => { ocrPanelOpen = false; ocrHighlight = null; }}>
              <X size={14} />
            </button>
          </div>
          <div class="ocr-body">
            {#if ocrBusy}
              <p class="muted small">{$t.editor.ocrRunning}</p>
            {:else if ocrError}
              <p class="ocr-error" role="alert">{ocrError}</p>
            {:else if ocrLines.length === 0}
              <p class="muted small">{$t.editor.ocrEmpty}</p>
            {:else}
              {#each ocrLines as line, i (i)}
                <button class={["ocr-line", ocrHighlight === i && "active"]}
                  title={$t.editor.ocrLineCopyHint}
                  onclick={() => void copyOcrLine(i)}
                  onmouseenter={() => (ocrHighlight = i)}>
                  {line.text}
                </button>
              {/each}
            {/if}
          </div>
          <div class="ocr-foot">
            <button disabled={!ocrLines.length || ocrBusy} onclick={() => void copyOcrText()}>
              <Copy size={14} />{$t.editor.ocrCopyAll}
            </button>
            <button disabled={!ocrLines.length || ocrBusy} onclick={pasteOcrAsText}>
              <Type size={14} />{$t.editor.ocrPasteText}
            </button>
          </div>
        </div>
      {/if}
    </div>

    <div class="prop-bar">
      <span class="muted small">{$t.editor.color}</span>
      {#each COLORS as color (color)}
        <button class={["swatch", (selected?.color ?? curDefault.color) === color && "active"]}
          style="background:{color}" title={color} aria-label={color} onclick={() => pickColor(color)}></button>
      {/each}
      <input type="color" value={selected?.color ?? curDefault.color} aria-label={$t.editor.color}
        onfocus={beginPropEdit} oninput={(e) => applyProp({ color: e.currentTarget.value })} onchange={endPropEdit} />
      <label>{$t.editor.strokeWidth}
        <input type="range" min="1" max="24" step="1" value={selected?.strokeWidth ?? curDefault.strokeWidth}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ strokeWidth: Number(e.currentTarget.value) })} onchange={endPropEdit} />
        <span class="num">{selected?.strokeWidth ?? curDefault.strokeWidth}</span>
      </label>
      <label>{$t.editor.fontSize}
        <input type="range" min="12" max="96" step="1"
          value={(selected?.kind === "text" || selected?.kind === "step") ? selected.fontSize : curDefault.fontSize}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ fontSize: Number(e.currentTarget.value) } as Partial<Annotation>)} onchange={endPropEdit} />
        <span class="num">{Math.round((selected?.kind === "text" || selected?.kind === "step") ? selected.fontSize : curDefault.fontSize)}</span>
      </label>
      <label>{$t.editor.opacity}
        <input type="range" min="0.1" max="1" step="0.05" value={selected?.opacity ?? curDefault.opacity}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ opacity: Number(e.currentTarget.value) })} onchange={endPropEdit} />
      </label>
      {#if showTextStyle}
        <span class="segmented" role="group" aria-label={$t.editor.textStyle}>
          <button class={[currentTextStyle === "outline" && "active"]} onclick={() => applyTextStyle("outline")}>
            <Type size={14} />{$t.editor.styleOutline}
          </button>
          <button class={[currentTextStyle === "torn" && "active"]} onclick={() => applyTextStyle("torn")}>
            <StickyNote size={14} />{$t.editor.styleTorn}
          </button>
        </span>
        {#if currentTextStyle === "torn"}
          <span class="muted small">{$t.editor.paperColor}</span>
          {#each PAPER_COLORS as color (color)}
            <button class={["swatch paper", (selected?.kind === "text" ? selected.paperColor : defaultForKey('text').paperColor) === color && "active"]}
              style="background:{color}" title={color} aria-label={color} onclick={() => pickPaperColor(color)}></button>
          {/each}
        {/if}
      {/if}
      {#if showArrowHead}
        <button class={["prop-toggle", currentArrowHead && "active"]} aria-pressed={currentArrowHead}
          onclick={toggleArrowHead}>{$t.editor.arrowHead}</button>
      {/if}
      {#if showTornSides}
        <span class="muted small">{$t.editor.tornImage}</span>
        <span class="segmented" role="group" aria-label={$t.editor.tornImage}>
          <button class={[currentTornSides.top && "active"]} aria-pressed={currentTornSides.top}
            title={$t.editor.tornTop} onclick={() => toggleTornSide("top")}>{$t.editor.tornTop}</button>
          <button class={[currentTornSides.bottom && "active"]} aria-pressed={currentTornSides.bottom}
            title={$t.editor.tornBottom} onclick={() => toggleTornSide("bottom")}>{$t.editor.tornBottom}</button>
          <button class={[currentTornSides.left && "active"]} aria-pressed={currentTornSides.left}
            title={$t.editor.tornLeft} onclick={() => toggleTornSide("left")}>{$t.editor.tornLeft}</button>
          <button class={[currentTornSides.right && "active"]} aria-pressed={currentTornSides.right}
            title={$t.editor.tornRight} onclick={() => toggleTornSide("right")}>{$t.editor.tornRight}</button>
        </span>
      {/if}
      {#if showBlockSize}
        <label>{$t.editor.blockSize}
          <input type="range" min="4" max="64" step="2" value={currentBlockSize}
            onfocus={beginPropEdit} onpointerdown={beginPropEdit}
            oninput={(e) => applyProp({ blockSize: Number(e.currentTarget.value) } as Partial<Annotation>)} onchange={endPropEdit} />
          <span class="num">{currentBlockSize}</span>
        </label>
      {/if}
      {#if showStepNumber}
        <label>{$t.editor.stepValue}
          <input class="step-num" type="number" min="0" max="9999" step="1"
            value={tool === "step" ? effectiveStepNext : selectedSteps[0].value}
            aria-label={$t.editor.stepValue}
            onfocus={() => { if (tool !== "step") beginPropEdit(); }}
            onchange={(e) => {
              const cur = tool === "step" ? effectiveStepNext : selectedSteps[0].value;
              const v = Number(e.currentTarget.value);
              if (e.currentTarget.value.trim() === "" || !Number.isInteger(v)) {
                e.currentTarget.value = String(cur);
                endPropEdit();
                return;
              }
              if (tool === "step") {
                // 步驟工具：改號碼 = 改下一個放置號碼（本分頁獨立）
                setStepNext(v);
                e.currentTarget.value = String(effectiveStepNext);
              } else {
                // 選取既有步驟：改號碼 = 改該元件（多選一併、鎖定可改）
                applyProp({ value: sanitizeStepValue(v, cur) } as Partial<Annotation>);
              }
              endPropEdit();
            }} />
        </label>
      {/if}
      <button disabled={!selected} onclick={setSelectedAsDefault} title={$t.editor.setDefault} aria-label={$t.editor.setDefault}>
        <Bookmark size={14} />{$t.editor.setDefault}
      </button>
      <button onclick={resetToolDefaults} title={$t.editor.resetDefaults} aria-label={$t.editor.resetDefaults}>
        <RotateCcw size={14} />{$t.editor.resetDefaults}
      </button>
    </div>
    <p class="muted small hint">{$t.editor.hint}</p>
  {/if}

  {#if ctxMenu}
    <div class="ctx-menu" role="menu" tabindex="-1" style="left:{ctxMenu.x}px;top:{ctxMenu.y}px"
      onpointerdown={(e) => e.stopPropagation()} oncontextmenu={(e) => e.preventDefault()}>
      {#each ctxItems() as item, i (i)}
        {#if item === "sep"}
          <div class="ctx-sep"></div>
        {:else}
          <button class={["ctx-item", item.danger && "danger"]} role="menuitem"
            disabled={item.disabled} onclick={item.action}>
            <span>{item.label}</span>
            {#if item.shortcut}<kbd>{item.shortcut}</kbd>{/if}
          </button>
        {/if}
      {/each}
    </div>
  {/if}
</div>

<style>
  .editor-wrap { position: relative; display: flex; flex-direction: column; gap: 10px; height: 100%; min-height: 0; }
  .toolbar { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .toolbar .icon { padding: 7px 9px; }
  .toolbar .active-toggle { background: var(--accent-soft); color: var(--accent); border-color: var(--accent); }
  .spacer { flex: 1; }
  .editor-body { display: flex; gap: 10px; flex: 1; min-height: 420px; }
  .tool-rail {
    display: flex; flex-direction: column; gap: 4px; padding: 6px;
    background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
    align-self: flex-start;
  }
  .tool-rail .tool { position: relative; width: 38px; height: 38px; padding: 0; justify-content: center; border-color: transparent; }
  .tool-rail .tool.active { background: var(--accent); color: #fff; }
  .fill-dot { position: absolute; right: 5px; bottom: 5px; width: 8px; height: 8px; border-radius: 50%; background: currentColor; }
  .viewport {
    position: relative; flex: 1; min-width: 0; overflow: hidden;
    border: 1px solid var(--border); border-radius: var(--radius);
    background:
      repeating-conic-gradient(var(--checker-a) 0% 25%, var(--checker-b) 0% 50%);
    touch-action: none; user-select: none;
  }
  .stage-svg { position: absolute; left: 0; top: 0; display: block; }
  .viewport.cut-mode, .viewport.cut-mode * { cursor: crosshair !important; }
  .viewport.dragging, .viewport.dragging * { cursor: grabbing !important; }
  .scrollbar {
    position: absolute; z-index: 9; background: color-mix(in srgb, var(--surface-2) 55%, transparent);
    touch-action: none; user-select: none;
  }
  .scrollbar-y { right: 0; top: 0; width: 12px; }
  .scrollbar-x { left: 0; bottom: 0; height: 12px; }
  .scroll-thumb {
    position: absolute; border-radius: 999px; background: var(--muted); opacity: 0.55;
    cursor: default;
  }
  .scrollbar-y .scroll-thumb { left: 2px; right: 2px; }
  .scrollbar-x .scroll-thumb { top: 2px; bottom: 2px; }
  .scrollbar:hover .scroll-thumb { opacity: 0.8; }
  .scroll-thumb:active { opacity: 1; background: var(--accent); }
  .viewport .scrollbar, .viewport .scrollbar * { cursor: default !important; }
  .cut-mask {
    position: absolute; z-index: 6; background: rgba(0,0,0,0.45);
    pointer-events: none;
  }
  .cut-rect {
    position: absolute; z-index: 7; border: 1.5px solid #fff;
    outline: 1px solid rgba(0,0,0,0.55); pointer-events: none;
    box-sizing: border-box;
  }
  .cut-size {
    position: absolute; z-index: 8; transform: translateY(-100%);
    padding: 2px 8px; font-size: 12px; line-height: 1.5; white-space: nowrap;
    color: #fff; background: rgba(0,0,0,0.72); border-radius: 6px 6px 6px 0;
    pointer-events: none;
  }
  .cut-hint {
    position: absolute; z-index: 8; left: 50%; top: 14px; transform: translateX(-50%);
    padding: 5px 14px; font-size: 13px; white-space: nowrap;
    color: #fff; background: rgba(0,0,0,0.72); border-radius: 999px;
    pointer-events: none;
  }
  .export-opt { display: inline-flex; gap: 5px; align-items: center; color: var(--muted); font-size: 12px; }
  .export-opt select { padding: 5px 6px; font-size: 12.5px; }
  /* 匯出選項對話框（邊距/背景/格式按匯出時才選） */
  .export-dialog-backdrop {
    position: fixed; inset: 0; z-index: 60; display: flex;
    align-items: center; justify-content: center;
    background: rgba(0, 0, 0, 0.45);
  }
  .export-dialog {
    display: flex; flex-direction: column; gap: 12px;
    min-width: 280px; padding: 16px;
    box-shadow: 0 12px 36px rgba(0, 0, 0, 0.4);
  }
  .export-dialog-title { font-weight: 700; }
  .export-dialog .export-opt { justify-content: space-between; font-size: 13px; }
  .export-dialog-actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 4px; }
  .text-editor {
    position: absolute; z-index: 5; min-height: 1.4em; resize: both;
    font-weight: 700; line-height: 1.25; background: rgba(255,255,255,0.88);
    border: 2px solid #2563eb; border-radius: 6px; padding: 2px 6px;
    font-family: "Segoe UI", "Microsoft JhengHei", "PingFang TC", "Noto Sans TC", sans-serif;
  }
  .layer-panel {
    width: 208px; flex-shrink: 0; display: flex; flex-direction: column;
    background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
    overflow: hidden; align-self: stretch; max-height: 100%;
  }
  .layer-head {
    display: flex; gap: 6px; align-items: center; padding: 9px 12px;
    font-weight: 650; font-size: 13px; border-bottom: 1px solid var(--border);
  }
  .layer-list { overflow-y: auto; padding: 4px; display: flex; flex-direction: column; gap: 2px; }
  .ocr-panel { width: 260px; }
  .ocr-body { overflow-y: auto; padding: 6px; display: flex; flex-direction: column; gap: 2px; flex: 1; min-height: 0; }
  .ocr-line {
    border: none; background: transparent; text-align: left; padding: 5px 7px;
    border-radius: 7px; font-size: 13px; line-height: 1.45; color: var(--text);
    white-space: pre-wrap; word-break: break-word; cursor: pointer;
  }
  .ocr-line:hover { background: var(--surface-2); }
  .ocr-line.active { background: var(--accent-soft); color: var(--accent); }
  .ocr-error { color: var(--danger); font-size: 12.5px; line-height: 1.55; margin: 4px; white-space: pre-wrap; }
  .ocr-foot {
    display: flex; gap: 6px; padding: 8px; border-top: 1px solid var(--border);
    flex-wrap: wrap;
  }
  .layer-row {
    display: flex; gap: 4px; align-items: center; padding: 5px 6px;
    border-radius: 7px; cursor: pointer; font-size: 12.5px; user-select: none;
  }
  .layer-row:hover { background: var(--surface-2); }
  .layer-row.selected { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .layer-row.hidden-layer .layer-name { opacity: 0.45; }
  .layer-row.group-row { font-weight: 650; background: var(--surface-2); }
  .layer-row.group-row.selected { background: var(--accent-soft); }
  .layer-row.in-group { margin-left: 18px; }
  .rename-input { flex: 1; min-width: 0; padding: 2px 6px; font-size: 12.5px; }
  .rename-btn { border: none; background: transparent; padding: 0; text-align: left; color: inherit; font: inherit; }
  .group-label {
    position: absolute; z-index: 4;
    display: inline-flex; gap: 4px; align-items: center;
    padding: 2px 8px; font-size: 11.5px; line-height: 1.5;
    color: #7c3aed; background: var(--surface);
    border: 1.5px dashed #a78bfa; border-bottom: none;
    border-radius: 7px 7px 0 0; cursor: move; user-select: none;
    max-width: 240px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  }
  .group-label.active { color: #fff; background: #7c3aed; border-style: solid; border-color: #7c3aed; }
  .group-label.idle { opacity: 0.75; }
  .group-label.hidden-group { opacity: 0.4; }
  /* 標籤被 clamp 貼視野上/左緣（框 top 負數）時落在框內側，四角圓角 */
  .group-label.clamped { border-radius: 7px; border-bottom: 1.5px dashed #a78bfa; }
  .group-label.clamped.active { border-bottom-style: solid; border-bottom-color: #7c3aed; }
  .layer-name { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .layer-btn {
    border: none; background: transparent; padding: 3px; border-radius: 5px;
    color: inherit; display: inline-flex;
  }
  .layer-btn:hover { background: var(--surface-2); }
  .prop-bar .prop-toggle.active { background: var(--accent); color: #fff; border-color: var(--accent); }
  :global(.grip) { color: var(--muted); flex-shrink: 0; cursor: grab; }
  :global(.grip.invisible) { visibility: hidden; }
  .prop-bar {
    display: flex; gap: 10px; align-items: center; flex-wrap: wrap;
    background: var(--surface); border: 1px solid var(--border);
    border-radius: var(--radius); padding: 8px 12px;
  }
  .prop-bar label { display: inline-flex; gap: 6px; align-items: center; color: var(--muted); font-size: 12px; }
  .prop-bar input[type="range"] { width: 90px; padding: 0; }
  .prop-bar input[type="color"] { width: 34px; height: 30px; padding: 2px; }
  .prop-bar .num { min-width: 22px; color: var(--text); }
  .prop-bar .step-num { width: 64px; }
  .swatch { width: 22px; height: 22px; padding: 0; border-radius: 50%; border: 2px solid var(--border); }
  .swatch.paper { border-radius: 5px; }
  .swatch.active { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
  .segmented { display: inline-flex; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
  .segmented button { border: none; border-radius: 0; padding: 6px 10px; font-size: 12.5px; background: transparent; }
  .segmented button.active { background: var(--accent); color: #fff; }
  .empty { text-align: center; padding: 48px 24px; }
  .hint { margin: 0; }
  .ctx-menu {
    position: absolute; z-index: 60; width: 224px; padding: 5px;
    background: var(--surface); border: 1px solid var(--border); border-radius: 10px;
    box-shadow: 0 10px 32px rgba(0,0,0,0.22);
    display: flex; flex-direction: column; gap: 1px;
  }
  .ctx-item {
    border: none; background: transparent; justify-content: space-between;
    padding: 7px 10px; border-radius: 7px; font-size: 13.5px; text-align: left;
  }
  .ctx-item:hover:not(:disabled) { background: var(--accent-soft); }
  .ctx-item.danger { color: var(--danger); }
  .ctx-item kbd { color: var(--muted); font-size: 11px; font-family: inherit; }
  .ctx-sep { height: 1px; background: var(--border); margin: 4px 6px; }
</style>
