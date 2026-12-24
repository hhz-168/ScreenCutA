<script lang="ts">
  import { onMount, onDestroy, tick } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { api } from "$lib/api";
  import {
    History, boundsOf, buildCompositeSvg, buildExportSvg, cloneAnnotations, contentBounds,
    estimateTextSize, exportSizeOk, fitCamera, mosaicGrid,
    newId, nextStepValue, parseProject, parseSidecar, resizeAnnotation, resizeBounds,
    serializeProject, serializeSidecar, simplifyPoints, tornPaperPath, translateAnnotation,
    arrowHeadPoints, annotationSummary, reorderAnnotations, wrapTextLines,
    curvePath, elbowPath, elbowPoints, lineArrowHead, zoomCameraAt,
    sanitizeToolDefaults, DEFAULT_TOOL_DEFAULTS,
    type Annotation, type Bounds, type ExportOptions, type Handle, type Point, type Tool,
    type TextAnnotation, type ToolDefault,
  } from "$lib/editor-model";

  type CurveAnnotation = Extract<Annotation, { kind: "curve" }>;
  type ElbowAnnotation = Extract<Annotation, { kind: "elbow" }>;
  type ImageAnnotation = Extract<Annotation, { kind: "image" }>;
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    Download, ClipboardCopy, Save, ImagePlus, FolderOpen, MousePointer2, Square,
    PaintBucket, Circle, Type, ArrowUpRight, ListOrdered, Pencil, Grid2x2,
    Undo2, Redo2, Copy, BringToFront, SendToBack, Maximize, Layers, Eye, EyeOff,
    Lock, LockOpen, GripVertical, Trash2, StickyNote,
    Spline, Waypoints, ClipboardPaste, Bookmark, RotateCcw,
  } from "@lucide/svelte";

  // imagePath：截圖分頁（標註自動存 sidecar）；scenePath：.screencut.json 專案檔。
  // active：keep-alive/分頁下是否顯示中；onDirtyChange：未存狀態回報父層。
  let {
    imagePath = null,
    scenePath = null,
    active = true,
    onToast,
    onOpenImage,
    onOpenScene,
    onDirtyChange,
    toolDefaults: toolDefaultsProp = null,
    onToolDefaultsChange,
  }: {
    imagePath?: string | null;
    scenePath?: string | null;
    theme?: "light" | "dark";
    active?: boolean;
    onToast: (msg: string, isError?: boolean) => void;
    onOpenImage?: (path: string) => void;
    onOpenScene?: (path: string) => void;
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
  // 匯出選項：範圍（全部內容/僅第一張圖）、邊距、背景（透明/白）
  let exportScope = $state<NonNullable<ExportOptions["scope"]>>("all");
  let exportPadding = $state(0);
  let exportBackground = $state<NonNullable<ExportOptions["background"]>>("transparent");
  // clipPath id 需跨 keep-alive 多個 Editor 實例唯一
  const clipUid = `sc-${Math.random().toString(36).slice(2, 9)}`;
  function clipIdFor(id: string): string {
    return `${clipUid}-${id.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
  }

  let annotations = $state<Annotation[]>([]);
  let selectedIds = $state<string[]>([]);
  let tool = $state<Tool>("rect");
  let scale = $state(1);
  let pan = $state<Point>({ x: 0, y: 0 });
  let fitMode = true;
  let layersOpen = $state(true);
  let dragLayerId: string | null = null;

  // per-tool 預設值：屬性列修改自動記住（debounce 回報父層持久化到 settings）。
  // 選取物件時屬性列顯示物件值，修改同時套物件＋同步該物件工具的預設。
  const FALLBACK_DEFAULT: ToolDefault = {
    color: "#e11d48", strokeWidth: 4, fontSize: 28, opacity: 1,
    paperColor: "#fef3c7", textStyle: "outline", blockSize: 12, arrowHead: true,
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
    if (typeof patch.blockSize === "number") defPatch.blockSize = patch.blockSize;
    if (typeof patch.arrowHead === "boolean") defPatch.arrowHead = patch.arrowHead;
    if (!Object.keys(defPatch).length) return;
    // 專屬欄位只同步到相關 kind 的工具（例如選著矩形調字級是改文字工具預設）。
    const relevant = selectedList.filter((a) => {
      if ("fontSize" in patch) return a.kind === "text" || a.kind === "step";
      if ("blockSize" in patch) return a.kind === "mosaic";
      if ("paperColor" in patch || "style" in patch) return a.kind === "text";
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
    if (a.kind === "text") { patch.paperColor = a.paperColor; patch.textStyle = a.style; }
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

  const history = new History();
  let canUndo = $state(false);
  let canRedo = $state(false);
  const EMPTY_SIG = "[]";
  let baselineSig = EMPTY_SIG;
  let sidecarSig = EMPTY_SIG;
  let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveDisabled = false;
  let dirty = false;
  let cancelled = false;
  let timers: ReturnType<typeof setTimeout>[] = [];
  let clipboard: Annotation[] = [];
  // 剛 copySelected 時 Ctrl+V 優先貼物件；貼過一次後改貼系統剪貼簿圖片。
  let clipboardFresh = false;
  let spaceDown = false;
  let editing = $state<{ id: string; value: string; original: string } | null>(null);
  let propEditCaptured = false;
  let ctxMenu = $state<{ x: number; y: number; targetId: string | null } | null>(null);

  type Drag =
    | { type: "draw"; id: string; start: Point; tool: Tool }
    | { type: "move"; ids: string[]; start: Point; origs: Annotation[]; pushed: boolean }
    | { type: "resize"; id: string; handle: Handle; start: Point; orig: Annotation; origBounds: Bounds; pushed: boolean }
    | { type: "elbowMid"; id: string; orig: ElbowAnnotation; pushed: boolean }
    | { type: "pan"; startClient: Point; origPan: Point };
  let drag: Drag | null = null;

  const selectedList = $derived(annotations.filter((a) => selectedIds.includes(a.id)));
  const selected = $derived(
    annotations.find((a) => a.id === selectedIds[selectedIds.length - 1]) ?? null,
  );
  const selectedBounds = $derived(
    selectedIds.length === 1 && selected ? boundsOf(selected) : null,
  );
  const layerRows = $derived([...annotations].reverse());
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
  function pushHistory() { history.push(annotations); syncHistoryFlags(); }
  function setDirty(next: boolean) {
    if (dirty === next) return;
    dirty = next;
    onDirtyChange?.(next);
  }
  function currentSig(): string {
    // mosaic dataUrl 是衍生快取，不計入 dirty/autosave 簽名（避免刷新迴圈）
    return JSON.stringify(annotations.map((a) =>
      a.kind === "mosaic" ? { ...a, dataUrl: "" } : a));
  }
  function refreshDirty() {
    const sig = currentSig();
    if (imagePath && !scenePath) {
      setDirty(sig !== sidecarSig);
      scheduleAutosave(sig);
    } else {
      setDirty(sig !== baselineSig);
    }
  }
  function markSaved() {
    baselineSig = currentSig();
    if (!imagePath || scenePath) setDirty(false);
    else refreshDirty();
  }
  function scheduleAutosave(sig: string) {
    if (!imagePath || scenePath || !loaded || autosaveDisabled) return;
    if (sig === sidecarSig) return;
    if (autosaveTimer) clearTimeout(autosaveTimer);
    autosaveTimer = setTimeout(() => { void saveSidecarNow(); }, 1000);
  }
  async function saveSidecarNow() {
    if (!imagePath || scenePath || autosaveDisabled) return;
    const sig = currentSig();
    if (sig === sidecarSig) return;
    try {
      await api.writeSidecar(imagePath, serializeSidecar({
        annotations: cloneAnnotations(annotations),
      }));
      sidecarSig = sig;
      setDirty(currentSig() !== sidecarSig);
    } catch {
      // 截圖目錄外的圖片（dialog 開啟）不自動存，之後不再嘗試
      autosaveDisabled = true;
    }
  }
  function replaceAnnotation(next: Annotation) {
    annotations = annotations.map((a) => (a.id === next.id ? next : a));
  }
  function setSelection(ids: string[]) {
    selectedIds = ids.filter((id) => annotations.some((a) => a.id === id));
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
          dataUrl, torn: false, seed: 0, fileRef: true,
          color: "#e11d48", strokeWidth: 4, opacity: 1, visible: true, locked: false,
        };
        annotations = [firstImage];
        // MinorTool 作法：開啟分頁自動還原 sidecar 物件狀態（v1 自動遷移）
        try {
          const sidecarText = await api.readSidecar(imagePath);
          if (!cancelled && sidecarText) {
            const sidecar = parseSidecar(sidecarText);
            annotations = sidecar.annotations.map((a) =>
              a.kind === "image" && a.fileRef ? { ...a, dataUrl } : a);
          }
        } catch { /* sidecar 損壞不擋開啟圖片 */ }
      }
      if (cancelled) return;
      baselineSig = currentSig();
      sidecarSig = baselineSig;
      loaded = true;
      await tick();
      fit();
      void refreshMosaics();
      const launch = await api.getLaunchTarget().catch(() => null);
      if (!cancelled && (launch as any)?.autoExport) later(() => doExportPng(), 600);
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
    const camera = fitCamera(contentBounds(annotations), viewportW, viewportH);
    scale = camera.scale;
    pan = camera.pan;
    fitMode = true;
  }
  function zoom100() {
    if (!viewport) return;
    syncViewportSize();
    const bounds = contentBounds(annotations);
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
    const onKeyDown = (e: KeyboardEvent) => {
      if (!active || !loaded) return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) return;
      if (e.code === "Space") { spaceDown = true; }
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();
      if (mod && key === "z" && !e.shiftKey) { e.preventDefault(); undo(); }
      else if (mod && (key === "y" || (key === "z" && e.shiftKey))) { e.preventDefault(); redo(); }
      else if (mod && key === "a") { e.preventDefault(); setSelection(annotations.map((a) => a.id)); }
      else if (mod && key === "c" && selectedList.length) { e.preventDefault(); copySelected(); }
      else if (mod && key === "v") { e.preventDefault(); void pasteAny(); }
      else if (mod && key === "d" && selectedList.length) { e.preventDefault(); duplicateSelected(); }
      else if ((e.key === "Delete" || e.key === "Backspace") && selectedList.length) { e.preventDefault(); deleteSelected(); }
      else if (e.key.startsWith("Arrow") && selectedList.length) {
        e.preventDefault();
        const step = e.shiftKey ? 10 : 1;
        const dx = e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
        const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
        const movable = selectedList.filter((a) => !a.locked);
        if (!movable.length) return;
        pushHistory();
        const ids = new Set(movable.map((a) => a.id));
        annotations = annotations.map((a) => ids.has(a.id) ? translateAnnotation(a, dx, dy) : a);
        refreshDirty();
      } else if (!mod) {
        const map: Record<string, Tool> = { v: "select", r: e.shiftKey ? "rectFill" : "rect", o: e.shiftKey ? "ellipseFill" : "ellipse", t: "text", a: "arrow", s: "step", p: "pen", c: "curve", l: "elbow", m: "mosaic" };
        if (map[key]) tool = map[key];
        if (e.key === "Escape") { ctxMenu = null; setSelection([]); tool = "select"; }
      }
    };
    const onKeyUp = (e: KeyboardEvent) => { if (e.code === "Space") spaceDown = false; };
    const onWheel = (e: WheelEvent) => {
      if (!active || !loaded || !viewport?.contains(e.target as Node)) return;
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        zoomAt(e.clientX, e.clientY, e.deltaY < 0 ? 1.12 : 1 / 1.12);
      }
    };
    const onWindowPointerDown = (e: PointerEvent) => {
      if (ctxMenu && !(e.target as Element).closest?.(".ctx-menu")) ctxMenu = null;
    };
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
    if (autosaveTimer) {
      clearTimeout(autosaveTimer);
      void saveSidecarNow();
    }
    setDirty(false);
  });

  function toImagePoint(e: PointerEvent): Point {
    const rect = viewport!.getBoundingClientRect();
    return {
      x: (e.clientX - rect.left - pan.x) / scale,
      y: (e.clientY - rect.top - pan.y) / scale,
    };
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
        if (a.kind !== "mosaic" || a.visible === false || a.width < 1 || a.height < 1) continue;
        const sig = mosaicSignature(i);
        if (mosaicCache.get(a.id) === sig && a.dataUrl) continue;
        const below = annotations.slice(0, i);
        const svg = buildCompositeSvg(below, { x: a.x, y: a.y, width: a.width, height: a.height });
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
      case "elbow": return { ...base, kind: "elbow", x1: at.x, y1: at.y, x2: at.x, y2: at.y, midRatio: 0.5, arrowHead: def.arrowHead };
      case "mosaic": return { ...base, kind: "mosaic", x: at.x, y: at.y, width: 1, height: 1, blockSize: def.blockSize, dataUrl: "" };
      case "text": {
        const draft: TextAnnotation = {
          ...base, kind: "text", x: at.x, y: at.y, width: 240, height: 64,
          text: "", fontSize: def.fontSize, style: def.textStyle,
          paperColor: def.paperColor, seed: Math.floor(Math.random() * 2 ** 31),
        };
        const size = textSizeFor(draft, "文字");
        return { ...draft, width: size.width, height: size.height };
      }
      case "step": {
        const radius = Math.max(14, def.fontSize * 0.65);
        return { ...base, kind: "step", x: at.x, y: at.y, radius, value: nextStepValue(annotations), fontSize: radius * 1.05 };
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
    if (e.button === 2) return; // 右鍵交給 contextmenu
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
    if (handleEl && selected && selectedIds.length === 1 && !selected.locked) {
      drag = {
        type: "resize", id: selected.id, handle: handleEl.dataset.handle as Handle,
        start: point, orig: cloneAnnotations([selected])[0], origBounds: boundsOf(selected), pushed: false,
      };
      return;
    }
    if (tool === "select") {
      const hit = hitAnnotation(e);
      // elbow 中段拖曳調整 midRatio：優先已選取的 elbow，其次點到的 elbow。
      const elbowTarget =
        (selected?.kind === "elbow" && !selected.locked && nearElbowMid(selected, point) ? selected : null)
        ?? (hit?.kind === "elbow" && !hit.locked && nearElbowMid(hit, point) ? hit : null);
      if (elbowTarget && !e.shiftKey) {
        setSelection([elbowTarget.id]);
        drag = {
          type: "elbowMid", id: elbowTarget.id,
          orig: cloneAnnotations([elbowTarget])[0] as ElbowAnnotation, pushed: false,
        };
        return;
      }
      if (hit) {
        if (e.shiftKey) {
          setSelection(selectedIds.includes(hit.id)
            ? selectedIds.filter((id) => id !== hit.id)
            : [...selectedIds, hit.id]);
          drag = null;
          return;
        }
        if (!selectedIds.includes(hit.id)) setSelection([hit.id]);
        const movable = annotations.filter((a) => selectedIds.includes(a.id) && !a.locked);
        // setSelection 剛更新時 selectedIds 仍是舊值，用 hit 判斷
        const group = selectedIds.includes(hit.id) ? movable : (hit.locked ? [] : [hit]);
        drag = group.length
          ? { type: "move", ids: group.map((a) => a.id), start: point, origs: cloneAnnotations(group), pushed: false }
          : null;
      } else {
        setSelection([]);
        drag = { type: "pan", startClient: { x: e.clientX, y: e.clientY }, origPan: { ...pan } };
      }
      return;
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
      refreshDirty();
    } else {
      drag = { type: "draw", id: created.id, start: point, tool };
    }
  }

  function onPointerMove(e: PointerEvent) {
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
      } else if (current.kind === "arrow" || current.kind === "elbow") {
        next = { ...current, x2: point.x, y2: point.y };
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
        replaceAnnotation(resizeAnnotation(drag.orig, drag.origBounds, resizeBounds(drag.origBounds, drag.handle, dx, dy)));
      }
    }
  }

  function onPointerUp() {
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
    if (hit.locked) return;
    pushHistory();
    setSelection([hit.id]);
    tool = "select";
    editing = { id: hit.id, value: hit.text, original: hit.text };
  }
  function onDblClick(e: MouseEvent) {
    if (!loaded || !viewport) return;
    // 手動 hit-test：由上層往下找 bounds 含點的 text，不受 tool/pointer-events 影響。
    const rect = viewport.getBoundingClientRect();
    const point = {
      x: (e.clientX - rect.left - pan.x) / scale,
      y: (e.clientY - rect.top - pan.y) / scale,
    };
    for (let i = annotations.length - 1; i >= 0; i--) {
      const a = annotations[i];
      if (a.kind !== "text" || a.visible === false || a.locked) continue;
      const b = boundsOf(a);
      if (point.x >= b.x && point.x <= b.x + b.width && point.y >= b.y && point.y <= b.y + b.height) {
        beginTextEdit(a);
        return;
      }
    }
  }
  function focusTextEditor(node: HTMLTextAreaElement) {
    node.focus();
    node.select();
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
    const prev = history.undo(annotations);
    if (!prev) return;
    annotations = prev;
    setSelection(selectedIds);
    syncHistoryFlags();
    refreshDirty();
  }
  function redo() {
    const next = history.redo(annotations);
    if (!next) return;
    annotations = next;
    setSelection(selectedIds);
    syncHistoryFlags();
    refreshDirty();
  }
  function deleteSelected() {
    const deletable = selectedList.filter((a) => !a.locked);
    if (!deletable.length) return;
    pushHistory();
    const ids = new Set(deletable.map((a) => a.id));
    annotations = annotations.filter((a) => !ids.has(a.id));
    setSelection(selectedIds.filter((id) => !ids.has(id)));
    refreshDirty();
  }
  function copySelected() {
    if (selectedList.length) {
      clipboard = cloneAnnotations(selectedList);
      clipboardFresh = true;
    }
  }
  function pasteClipboard() {
    if (!clipboard.length) return;
    clipboardFresh = false;
    pushHistory();
    const copies = clipboard.map((a) => {
      const copy = translateAnnotation(cloneAnnotations([a])[0], 16, 16);
      copy.id = newId();
      copy.locked = false;
      return copy;
    });
    annotations = [...annotations, ...copies];
    setSelection(copies.map((a) => a.id));
    tool = "select";
    refreshDirty();
  }
  function duplicateSelected() {
    if (!selectedList.length) return;
    clipboard = cloneAnnotations(selectedList);
    clipboardFresh = false;
    pasteClipboard();
  }
  /** Ctrl+V/貼上按鈕：剛複製物件時優先貼物件，否則貼系統剪貼簿圖片成 image 物件。 */
  async function pasteAny() {
    if (clipboardFresh && clipboard.length) {
      pasteClipboard();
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
        dataUrl: img.dataUrl, torn: false,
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
    const targets = selectedList.filter(
      (a): a is CurveAnnotation | ElbowAnnotation =>
        (a.kind === "curve" || a.kind === "elbow") && !a.locked,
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
    if (a.locked) return;
    pushHistory();
    replaceAnnotation({ ...a, torn: !a.torn, seed: a.seed || Math.floor(Math.random() * 2 ** 31) });
    refreshDirty();
  }
  function moveLayerDir(dir: "front" | "back" | "up" | "down") {
    if (!selectedList.length) return;
    pushHistory();
    const sel = new Set(selectedIds);
    if (dir === "front") {
      annotations = [...annotations.filter((a) => !sel.has(a.id)), ...annotations.filter((a) => sel.has(a.id))];
    } else if (dir === "back") {
      annotations = [...annotations.filter((a) => sel.has(a.id)), ...annotations.filter((a) => !sel.has(a.id))];
    } else if (dir === "up") {
      const arr = [...annotations];
      for (let i = arr.length - 2; i >= 0; i--) {
        if (sel.has(arr[i].id) && !sel.has(arr[i + 1].id)) [arr[i], arr[i + 1]] = [arr[i + 1], arr[i]];
      }
      annotations = arr;
    } else {
      const arr = [...annotations];
      for (let i = 1; i < arr.length; i++) {
        if (sel.has(arr[i].id) && !sel.has(arr[i - 1].id)) [arr[i], arr[i - 1]] = [arr[i - 1], arr[i]];
      }
      annotations = arr;
    }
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
    if (!selectedList.length) return;
    pushHistory();
    const target = flag === "visible"
      ? selectedList.some((a) => a.visible === false)
      : selectedList.some((a) => !a.locked);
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
    const ids = new Set(selectedList.filter((a) => !a.locked).map((a) => a.id));
    if (!ids.size) return;
    annotations = annotations.map((a) => {
      if (!ids.has(a.id)) return a;
      // 專屬欄位不寫進不相關的 kind，避免專案檔多出雜欄位。
      const filtered: Record<string, unknown> = { ...(patch as Record<string, unknown>) };
      if (a.kind !== "text" && a.kind !== "step") delete filtered.fontSize;
      if (a.kind !== "mosaic") delete filtered.blockSize;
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
    const ids = new Set(selectedList.filter((a) => !a.locked).map((a) => a.id));
    if (ids.size) {
      pushHistory();
      annotations = annotations.map((a) => ids.has(a.id) ? ({ ...a, color } as Annotation) : a);
      refreshDirty();
    }
  }
  function applyTextStyle(style: "outline" | "torn") {
    syncDefaultsFromPatch({ style });
    const texts = selectedList.filter((a): a is TextAnnotation => a.kind === "text" && !a.locked);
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
    const ids = new Set(selectedList.filter((a) => a.kind === "text" && !a.locked).map((a) => a.id));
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
    if (editing) commitText();
    const hit = hitAnnotation(e);
    if (hit && !selectedIds.includes(hit.id)) setSelection([hit.id]);
    const wrapRect = wrapEl?.getBoundingClientRect();
    const x = wrapRect ? e.clientX - wrapRect.left : e.clientX;
    const y = wrapRect ? e.clientY - wrapRect.top : e.clientY;
    ctxMenu = {
      x: Math.max(0, Math.min(x, (wrapRect?.width ?? 800) - 230)),
      y: Math.max(0, Math.min(y, (wrapRect?.height ?? 600) - 380)),
      targetId: hit?.id ?? null,
    };
  }
  function ctxItems(): Array<CtxItem | "sep"> {
    const target = ctxMenu?.targetId
      ? annotations.find((a) => a.id === ctxMenu!.targetId) ?? null
      : null;
    const hasSel = selectedList.length > 0;
    const anyUnlocked = selectedList.some((a) => !a.locked);
    const allLocked = hasSel && selectedList.every((a) => a.locked);
    const anyHidden = selectedList.some((a) => a.visible === false);
    const close = (fn: () => void) => () => { ctxMenu = null; fn(); };
    if (!target) {
      return [
        { label: $t.editor.pasteFromClipboard, shortcut: "Ctrl+V", action: close(() => void pasteAny()) },
        { label: $t.editor.pasteObject, disabled: !clipboard.length, action: close(pasteClipboard) },
        { label: $t.editor.selectAll, shortcut: "Ctrl+A", disabled: !annotations.length, action: close(() => setSelection(annotations.map((a) => a.id))) },
        "sep",
        { label: $t.editor.undo, shortcut: "Ctrl+Z", disabled: !canUndo, action: close(undo) },
        { label: $t.editor.redo, shortcut: "Ctrl+Y", disabled: !canRedo, action: close(redo) },
        "sep",
        { label: $t.editor.exportPng, disabled: busy, action: close(() => void doExportPng()) },
        { label: $t.editor.copyPng, disabled: busy, action: close(() => void doCopyPng()) },
        { label: $t.editor.saveScene, disabled: busy, action: close(() => void doSaveScene()) },
      ];
    }
    const items: Array<CtxItem | "sep"> = [];
    if (target.kind === "text") {
      items.push({ label: $t.editor.editText, disabled: target.locked, action: close(() => beginTextEdit(target)) });
      items.push("sep");
    }
    if (target.kind === "image") {
      items.push({ label: $t.editor.tornImage, disabled: target.locked, action: close(() => toggleTornImage(target)) });
      items.push("sep");
    }
    if (target.kind === "curve" || target.kind === "elbow") {
      items.push({ label: $t.editor.arrowHead, disabled: target.locked, action: close(toggleArrowHead) });
      items.push("sep");
    }
    items.push(
      { label: $t.editor.copyObject, shortcut: "Ctrl+C", disabled: !hasSel, action: close(copySelected) },
      { label: $t.editor.pasteObject, shortcut: "Ctrl+V", disabled: !clipboard.length, action: close(pasteClipboard) },
      { label: $t.editor.duplicate, shortcut: "Ctrl+D", disabled: !hasSel, action: close(duplicateSelected) },
      "sep",
      { label: $t.editor.bringFront, disabled: !hasSel, action: close(() => moveLayerDir("front")) },
      { label: $t.editor.moveUp, disabled: !hasSel, action: close(() => moveLayerDir("up")) },
      { label: $t.editor.moveDown, disabled: !hasSel, action: close(() => moveLayerDir("down")) },
      { label: $t.editor.sendBack, disabled: !hasSel, action: close(() => moveLayerDir("back")) },
      "sep",
      { label: allLocked ? $t.editor.unlockLayer : $t.editor.lockLayer, disabled: !hasSel, action: close(() => toggleSelectedFlag("locked")) },
      { label: anyHidden ? $t.editor.showLayer : $t.editor.hideLayer, disabled: !hasSel, action: close(() => toggleSelectedFlag("visible")) },
      "sep",
      { label: $t.editor.delete, shortcut: "Delete", disabled: !anyUnlocked, danger: true, action: close(deleteSelected) },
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
  function onLayerDrop(e: DragEvent, target: Annotation) {
    e.preventDefault();
    if (!dragLayerId || dragLayerId === target.id) return;
    const row = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const upperHalf = e.clientY - row.top < row.height / 2;
    pushHistory();
    // 面板由上而下＝前到後：放到列上半＝目標之前（陣列之後），下半＝陣列之前
    annotations = reorderAnnotations(annotations, dragLayerId, target.id, upperHalf);
    dragLayerId = null;
    refreshDirty();
  }

  async function exportPngBlob(): Promise<Blob> {
    if (!loaded) throw new Error($t.editor.notReady);
    const current = await refreshMosaics();
    const result = buildExportSvg(current, {
      scope: exportScope, padding: exportPadding, background: exportBackground,
    });
    if (!result) throw new Error($t.editor.exportEmpty);
    if (!exportSizeOk(result.bounds)) {
      throw new Error(fmt($t.editor.exportTooLarge, {
        width: result.width, height: result.height,
      }));
    }
    const canvas = await svgToCanvas(result.svg, result.width, result.height);
    return await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"));
  }
  async function blobToBase64(blob: Blob): Promise<string> {
    const buf = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    for (let i = 0; i < buf.length; i += 0x8000) {
      binary += String.fromCharCode(...buf.subarray(i, i + 0x8000));
    }
    return btoa(binary);
  }
  async function doExportPng() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      const path = await api.saveImageBytes(await blobToBase64(blob), `${baseName}-annotated.png`);
      markSaved();
      onToast(fmt($t.editor.exported, { path }));
    } catch (e) { onToast(String(e), true); } finally { busy = false; }
  }
  async function doCopyPng() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      await api.copyImageBase64(await blobToBase64(blob));
      markSaved();
      onToast($t.editor.copied);
    } catch (e) { onToast(fmt($t.editor.copyFailed, { error: String(e) }), true); } finally { busy = false; }
  }
  async function doSaveScene() {
    busy = true;
    try {
      const path = await api.saveTextFile(serializeProject({ annotations }), `${baseName}.screencut.json`);
      markSaved();
      onToast(fmt($t.editor.sceneSaved, { path }));
    } catch (e) { onToast(String(e), true); } finally { busy = false; }
  }
  async function pickImage() {
    try {
      const selectedPath = await open({ multiple: false, filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"] }] });
      if (typeof selectedPath === "string") onOpenImage?.(selectedPath);
    } catch (e) { onToast(String(e), true); }
  }
  async function pickScene() {
    try {
      const selectedPath = await open({ multiple: false, filters: [{ name: "ScreenCutA project", extensions: ["json"] }] });
      if (typeof selectedPath === "string") onOpenScene?.(selectedPath);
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
  const showBlockSize = $derived(
    tool === "mosaic" || selectedList.some((a) => a.kind === "mosaic"),
  );
  const currentBlockSize = $derived(
    selected?.kind === "mosaic" ? selected.blockSize : defaultForKey("mosaic").blockSize,
  );
  const selectedImage = $derived(selected?.kind === "image" ? selected : null);
</script>

<div class="editor-wrap" bind:this={wrapEl}>
  <div class="toolbar">
    <button onclick={pickImage} aria-label={$t.editor.openImage}><ImagePlus size={16} />{$t.editor.openImage}</button>
    <button onclick={pickScene} aria-label={$t.editor.openScene}><FolderOpen size={16} />{$t.editor.openScene}</button>
    <button class="icon" disabled={!canUndo} onclick={undo} title={$t.editor.undo} aria-label={$t.editor.undo}><Undo2 size={16} /></button>
    <button class="icon" disabled={!canRedo} onclick={redo} title={$t.editor.redo} aria-label={$t.editor.redo}><Redo2 size={16} /></button>
    <button class="icon" disabled={!loaded} onclick={fit} title={$t.editor.zoomFit} aria-label={$t.editor.zoomFit}><Maximize size={16} /></button>
    <button disabled={!loaded} onclick={zoom100}>{$t.editor.zoom100}</button>
    <span class="muted small">{Math.round(scale * 100)}%</span>
    <button disabled={!loaded} onclick={() => void pasteAny()} title={$t.editor.pasteFromClipboard} aria-label={$t.editor.pasteFromClipboard}>
      <ClipboardPaste size={16} />{$t.editor.pasteImage}
    </button>
    <button class={["icon", layersOpen && "active-toggle"]} onclick={() => (layersOpen = !layersOpen)}
      title={$t.editor.layers} aria-label={$t.editor.layers} aria-pressed={layersOpen}><Layers size={16} /></button>
    <span class="spacer"></span>
    <label class="export-opt">{$t.editor.exportScope}
      <select bind:value={exportScope} aria-label={$t.editor.exportScope}>
        <option value="all">{$t.editor.exportScopeAll}</option>
        <option value="firstImage">{$t.editor.exportScopeFirst}</option>
      </select>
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
    <button class="primary" disabled={!loaded || busy} onclick={doExportPng} aria-label={$t.editor.exportPng}>
      <Download size={16} />{$t.editor.exportPng}
    </button>
    <button disabled={!loaded || busy} onclick={doCopyPng} aria-label={$t.editor.copyPng}>
      <ClipboardCopy size={16} />{$t.editor.copyPng}
    </button>
    <button disabled={!loaded || busy} onclick={doSaveScene} aria-label={$t.editor.saveScene}>
      <Save size={16} />{$t.editor.saveScene}
    </button>
  </div>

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
        class="viewport"
        style="background-position:{pan.x}px {pan.y}px;background-size:{24 * scale}px {24 * scale}px"
        bind:this={viewport}
        role="application"
        aria-label={$t.nav.editor}
        onpointerdown={onPointerDown}
        onpointermove={onPointerMove}
        onpointerup={onPointerUp}
        onpointercancel={onPointerUp}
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
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed)} />
                  </clipPath>
                {/if}
              {/each}
            </defs>
              {#each annotations as a (a.id)}
                <g data-annotation-id={a.id}
                  opacity={a.visible === false ? a.opacity * 0.18 : a.opacity}
                  style="pointer-events:{tool === 'select' && a.visible !== false ? 'auto' : 'none'};cursor:{a.locked ? 'not-allowed' : 'move'}">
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
                      <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed)}
                        transform="translate(3 4)" fill="rgba(0,0,0,0.25)" />
                      <image x={a.x} y={a.y} width={a.width} height={a.height} preserveAspectRatio="none"
                        href={a.dataUrl} clip-path="url(#{clipIdFor(a.id)})" />
                    {:else}
                      <image x={a.x} y={a.y} width={a.width} height={a.height} preserveAspectRatio="none" href={a.dataUrl} />
                    {/if}
                  {:else if a.kind === "text" && a.style === "torn"}
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed)}
                      transform="translate(3 4)" fill="rgba(0,0,0,0.25)" />
                    <path d={tornPaperPath(a.x, a.y, a.width, a.height, a.seed)} fill={a.paperColor} />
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
              {#each selectedList as a (a.id)}
                {const b = $derived(boundsOf(a))}
                <rect x={b.x} y={b.y} width={b.width} height={b.height}
                  fill="none" stroke="#2563eb" stroke-width={1.5 / scale} stroke-dasharray="{6 / scale} {4 / scale}"
                  style="pointer-events:none" />
              {/each}
              {#if selectedBounds && selected && !selected.locked && !editing}
                {#each HANDLES as handle (handle)}
                  {const pos = $derived(handlePos(selectedBounds, handle))}
                  <rect data-handle={handle} x={pos.x - 5 / scale} y={pos.y - 5 / scale}
                    width={10 / scale} height={10 / scale} fill="#ffffff" stroke="#2563eb" stroke-width={1.5 / scale}
                    style="cursor:{handleCursor[handle]}" />
                {/each}
              {/if}
          </svg>
          {#if editing}
            {const target = $derived(annotations.find((a) => a.id === editing?.id))}
            {#if target?.kind === "text"}
              <textarea
                class="text-editor"
                {@attach focusTextEditor}
                placeholder={$t.editor.textPlaceholder}
                value={editing.value}
                style="left:{pan.x + target.x * scale}px;top:{pan.y + target.y * scale}px;width:{Math.max(180, target.width * scale)}px;font-size:{target.fontSize * scale}px;color:{target.color}"
                oninput={(e) => syncEditingText(e.currentTarget.value)}
                onkeydown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); commitText(); }
                  if (e.key === "Escape") { e.preventDefault(); cancelText(); }
                  e.stopPropagation();
                }}
                onblur={commitText}
                onpointerdown={(e) => e.stopPropagation()}
                ondblclick={(e) => e.stopPropagation()}
                oncontextmenu={(e) => e.stopPropagation()}
              ></textarea>
            {/if}
          {/if}
        {/if}
      </div>

      {#if layersOpen}
        <div class="layer-panel" aria-label={$t.editor.layers}>
          <div class="layer-head"><Layers size={14} />{$t.editor.layers}</div>
          <div class="layer-list">
            {#each layerRows as a (a.id)}
              <div
                class={["layer-row", selectedIds.includes(a.id) && "selected", a.visible === false && "hidden-layer"]}
                role="button"
                tabindex="0"
                draggable="true"
                title={layerLabel(a)}
                onclick={(e) => {
                  if (e.ctrlKey || e.metaKey || e.shiftKey) {
                    setSelection(selectedIds.includes(a.id)
                      ? selectedIds.filter((id) => id !== a.id)
                      : [...selectedIds, a.id]);
                  } else setSelection([a.id]);
                  tool = "select";
                }}
                ondblclick={() => { if (a.kind === "text") beginTextEdit(a); }}
                onkeydown={(e) => { if (e.key === "Enter") setSelection([a.id]); }}
                ondragstart={(e) => { dragLayerId = a.id; e.dataTransfer?.setData("text/plain", a.id); }}
                ondragover={(e) => e.preventDefault()}
                ondrop={(e) => onLayerDrop(e, a)}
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
            {/each}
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
      {#if selectedImage}
        <button class={["prop-toggle", selectedImage.torn && "active"]} aria-pressed={selectedImage.torn}
          disabled={selectedImage.locked} onclick={() => toggleTornImage(selectedImage)}>{$t.editor.tornImage}</button>
      {/if}
      {#if showBlockSize}
        <label>{$t.editor.blockSize}
          <input type="range" min="4" max="64" step="2" value={currentBlockSize}
            onfocus={beginPropEdit} onpointerdown={beginPropEdit}
            oninput={(e) => applyProp({ blockSize: Number(e.currentTarget.value) } as Partial<Annotation>)} onchange={endPropEdit} />
          <span class="num">{currentBlockSize}</span>
        </label>
      {/if}
      <button disabled={!selected} onclick={setSelectedAsDefault} title={$t.editor.setDefault} aria-label={$t.editor.setDefault}>
        <Bookmark size={14} />{$t.editor.setDefault}
      </button>
      <button onclick={resetToolDefaults} title={$t.editor.resetDefaults} aria-label={$t.editor.resetDefaults}>
        <RotateCcw size={14} />{$t.editor.resetDefaults}
      </button>
      <span class="spacer"></span>
      <button class="icon" disabled={!selectedList.length} onclick={duplicateSelected} title={$t.editor.duplicate} aria-label={$t.editor.duplicate}><Copy size={16} /></button>
      <button class="icon" disabled={!selectedList.length} onclick={() => moveLayerDir("front")} title={$t.editor.bringFront} aria-label={$t.editor.bringFront}><BringToFront size={16} /></button>
      <button class="icon" disabled={!selectedList.length} onclick={() => moveLayerDir("back")} title={$t.editor.sendBack} aria-label={$t.editor.sendBack}><SendToBack size={16} /></button>
      <button class="icon danger-ghost" disabled={!selectedList.some((a) => !a.locked)} onclick={deleteSelected} title={$t.editor.delete} aria-label={$t.editor.delete}><Trash2 size={16} /></button>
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
  .toolbar .icon, .prop-bar .icon { padding: 7px 9px; }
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
      repeating-conic-gradient(#e5e7eb 0% 25%, #f9fafb 0% 50%);
    touch-action: none; user-select: none;
  }
  :global(:root[data-theme="dark"]) .viewport {
    background: repeating-conic-gradient(#23262e 0% 25%, #1a1d23 0% 50%);
  }
  .stage-svg { position: absolute; left: 0; top: 0; display: block; }
  .export-opt { display: inline-flex; gap: 5px; align-items: center; color: var(--muted); font-size: 12px; }
  .export-opt select { padding: 5px 6px; font-size: 12.5px; }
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
  .layer-row {
    display: flex; gap: 4px; align-items: center; padding: 5px 6px;
    border-radius: 7px; cursor: pointer; font-size: 12.5px; user-select: none;
  }
  .layer-row:hover { background: var(--surface-2); }
  .layer-row.selected { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .layer-row.hidden-layer .layer-name { opacity: 0.45; }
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
  .swatch { width: 22px; height: 22px; padding: 0; border-radius: 50%; border: 2px solid var(--border); }
  .swatch.paper { border-radius: 5px; }
  .swatch.active { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
  .segmented { display: inline-flex; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
  .segmented button { border: none; border-radius: 0; padding: 6px 10px; font-size: 12.5px; background: transparent; }
  .segmented button.active { background: var(--accent); color: #fff; }
  .danger-ghost { color: var(--danger); }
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
