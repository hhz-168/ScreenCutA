<script lang="ts">
  import { onMount, onDestroy, tick } from "svelte";
  import { t, fmt } from "$lib/i18n";
  import { api } from "$lib/api";
  import {
    History, boundsOf, buildExportSvg, cloneAnnotations, estimateTextSize, mosaicGrid,
    newId, nextStepValue, parseProject, resizeAnnotation, resizeBounds, serializeProject,
    simplifyPoints, translateAnnotation, arrowHeadPoints,
    type Annotation, type Bounds, type Handle, type Point, type ProjectFile, type Tool,
  } from "$lib/editor-model";
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    Download, ClipboardCopy, Save, ImagePlus, FolderOpen, MousePointer2, Square,
    PaintBucket, Circle, Type, ArrowUpRight, ListOrdered, Pencil, Grid2x2,
    Undo2, Redo2, Copy, BringToFront, SendToBack, Maximize,
  } from "@lucide/svelte";

  // imagePath：要標註的截圖；scenePath：.screencut.json 專案檔（二擇一，父層切 key 重掛載）
  // active：keep-alive 下是否顯示中；onDirtyChange：未存標註回報父層
  let {
    imagePath = null,
    scenePath = null,
    active = true,
    onToast,
    onOpenImage,
    onOpenScene,
    onDirtyChange,
  }: {
    imagePath?: string | null;
    scenePath?: string | null;
    theme?: "light" | "dark";
    active?: boolean;
    onToast: (msg: string, isError?: boolean) => void;
    onOpenImage?: (path: string) => void;
    onOpenScene?: (path: string) => void;
    onDirtyChange?: (dirty: boolean) => void;
  } = $props();

  const COLORS = ["#e11d48", "#f59e0b", "#16a34a", "#2563eb", "#7c3aed", "#000000", "#ffffff", "#6b7280"];
  const HANDLES: Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

  let viewport: HTMLDivElement | undefined = $state();
  let loaded = $state(false);
  let loadError = $state("");
  let busy = $state(false);
  let baseName = "screencut";
  let baseDataUrl = $state("");
  let imgW = $state(0);
  let imgH = $state(0);
  let baseImageEl: HTMLImageElement | null = null;

  let annotations = $state<Annotation[]>([]);
  let selectedId = $state<string | null>(null);
  let tool = $state<Tool>("rect");
  let scale = $state(1);
  let pan = $state<Point>({ x: 0, y: 0 });
  let fitMode = true;

  // 工具預設（屬性列修改時同步記住）
  let defColor = $state("#e11d48");
  let defStroke = $state(4);
  let defFontSize = $state(28);
  let defOpacity = $state(1);

  const history = new History();
  let canUndo = $state(false);
  let canRedo = $state(false);
  let baselineSig = "[]";
  let dirty = false;
  let cancelled = false;
  let timers: ReturnType<typeof setTimeout>[] = [];
  let clipboard: Annotation | null = null;
  let spaceDown = false;
  let editing = $state<{ id: string; value: string; original: string } | null>(null);
  let propEditCaptured = false;

  type Drag =
    | { type: "draw"; id: string; start: Point; tool: Tool }
    | { type: "move"; id: string; start: Point; orig: Annotation; pushed: boolean }
    | { type: "resize"; id: string; handle: Handle; start: Point; orig: Annotation; origBounds: Bounds; pushed: boolean }
    | { type: "pan"; startClient: Point; origPan: Point };
  let drag: Drag | null = null;

  const selected = $derived(annotations.find((a) => a.id === selectedId) ?? null);
  const selectedBounds = $derived(selected ? boundsOf(selected) : null);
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
  function refreshDirty() { setDirty(JSON.stringify(annotations) !== baselineSig); }
  function markSaved() { baselineSig = JSON.stringify(annotations); setDirty(false); }
  function replaceAnnotation(next: Annotation) {
    annotations = annotations.map((a) => (a.id === next.id ? next : a));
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
        baseDataUrl = project.baseImage;
        imgW = project.width; imgH = project.height;
        annotations = project.annotations;
      } else if (imagePath) {
        baseName = fileNameOf(imagePath);
        const base64 = await api.readFileBase64(imagePath);
        if (cancelled) return;
        baseDataUrl = `data:${mimeOf(imagePath)};base64,${base64}`;
        const img = await loadHtmlImage(baseDataUrl);
        if (cancelled) return;
        imgW = img.naturalWidth; imgH = img.naturalHeight;
        annotations = [];
      }
      baseImageEl = await loadHtmlImage(baseDataUrl);
      if (cancelled) return;
      // 馬賽克缺 dataUrl（舊/外部專案）時依底圖重生
      annotations = annotations.map((a) => a.kind === "mosaic" && !a.dataUrl ? { ...a, dataUrl: makeMosaic(a) } : a);
      baselineSig = JSON.stringify(annotations);
      loaded = true;
      await tick();
      fit();
      const launch = await api.getLaunchTarget().catch(() => null);
      if (!cancelled && (launch as any)?.autoExport) later(() => doExportPng(), 600);
    } catch (e) {
      if (cancelled) return;
      loadError = String(e);
      onToast(String(e), true);
    }
  }

  function fit() {
    if (!viewport || !imgW || !imgH) return;
    const w = viewport.clientWidth;
    const h = viewport.clientHeight;
    if (w < 10 || h < 10) return;
    scale = Math.min((w - 32) / imgW, (h - 32) / imgH, 2);
    pan = { x: (w - imgW * scale) / 2, y: (h - imgH * scale) / 2 };
    fitMode = true;
  }
  function zoom100() {
    if (!viewport) return;
    scale = 1;
    pan = { x: (viewport.clientWidth - imgW) / 2, y: (viewport.clientHeight - imgH) / 2 };
    fitMode = false;
  }
  function zoomAt(clientX: number, clientY: number, factor: number) {
    if (!viewport) return;
    const rect = viewport.getBoundingClientRect();
    const cx = clientX - rect.left;
    const cy = clientY - rect.top;
    const next = Math.min(8, Math.max(0.05, scale * factor));
    pan = {
      x: cx - ((cx - pan.x) / scale) * next,
      y: cy - ((cy - pan.y) / scale) * next,
    };
    scale = next;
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
      else if (mod && key === "c" && selected) { e.preventDefault(); clipboard = cloneAnnotations([selected])[0]; }
      else if (mod && key === "v" && clipboard) { e.preventDefault(); pasteClipboard(); }
      else if (mod && key === "d" && selected) { e.preventDefault(); duplicateSelected(); }
      else if ((e.key === "Delete" || e.key === "Backspace") && selected) { e.preventDefault(); deleteSelected(); }
      else if (e.key.startsWith("Arrow") && selected) {
        e.preventDefault();
        const step = e.shiftKey ? 10 : 1;
        const dx = e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
        const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
        pushHistory();
        replaceAnnotation(translateAnnotation(selected, dx, dy));
        refreshDirty();
      } else if (!mod) {
        const map: Record<string, Tool> = { v: "select", r: e.shiftKey ? "rectFill" : "rect", o: e.shiftKey ? "ellipseFill" : "ellipse", t: "text", a: "arrow", s: "step", p: "pen", m: "mosaic" };
        if (map[key]) tool = map[key];
        if (e.key === "Escape") { selectedId = null; tool = "select"; }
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
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("wheel", onWheel, { passive: false });
    const ro = new ResizeObserver(() => { if (active && loaded && fitMode) fit(); });
    if (viewport) ro.observe(viewport);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("wheel", onWheel);
      ro.disconnect();
    };
  });
  onDestroy(() => {
    cancelled = true;
    for (const id of timers) clearTimeout(id);
    setDirty(false);
  });

  function toImagePoint(e: PointerEvent): Point {
    const rect = viewport!.getBoundingClientRect();
    return {
      x: (e.clientX - rect.left - pan.x) / scale,
      y: (e.clientY - rect.top - pan.y) / scale,
    };
  }
  function clampToImage(p: Point): Point {
    return { x: Math.min(imgW, Math.max(0, p.x)), y: Math.min(imgH, Math.max(0, p.y)) };
  }

  function makeMosaic(a: { x: number; y: number; width: number; height: number; blockSize: number }): string {
    if (!baseImageEl || a.width < 1 || a.height < 1) return "";
    const { cols, rows } = mosaicGrid(a.width, a.height, a.blockSize);
    const small = document.createElement("canvas");
    small.width = cols; small.height = rows;
    const sctx = small.getContext("2d")!;
    sctx.drawImage(baseImageEl, a.x, a.y, a.width, a.height, 0, 0, cols, rows);
    const out = document.createElement("canvas");
    out.width = Math.max(1, Math.round(a.width));
    out.height = Math.max(1, Math.round(a.height));
    const octx = out.getContext("2d")!;
    octx.imageSmoothingEnabled = false;
    octx.drawImage(small, 0, 0, out.width, out.height);
    return out.toDataURL("image/png");
  }
  function refreshMosaic(a: Annotation): Annotation {
    return a.kind === "mosaic" ? { ...a, dataUrl: makeMosaic(a) } : a;
  }

  function createAnnotation(at: Point): Annotation {
    const base = { id: newId(), color: defColor, strokeWidth: defStroke, opacity: defOpacity };
    switch (tool) {
      case "rect": return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: false };
      case "rectFill": return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: true };
      case "ellipse": return { ...base, kind: "ellipse", x: at.x, y: at.y, width: 1, height: 1, filled: false };
      case "ellipseFill": return { ...base, kind: "ellipse", x: at.x, y: at.y, width: 1, height: 1, filled: true };
      case "arrow": return { ...base, kind: "arrow", x1: at.x, y1: at.y, x2: at.x, y2: at.y };
      case "pen": return { ...base, kind: "pen", points: [at] };
      case "mosaic": return { ...base, kind: "mosaic", x: at.x, y: at.y, width: 1, height: 1, blockSize: 12, dataUrl: "" };
      case "text": {
        const size = estimateTextSize("文字", defFontSize);
        return { ...base, kind: "text", x: at.x, y: at.y, width: size.width, height: size.height, text: "", fontSize: defFontSize };
      }
      case "step": {
        const radius = Math.max(14, defFontSize * 0.65);
        return { ...base, kind: "step", x: at.x, y: at.y, radius, value: nextStepValue(annotations), fontSize: radius * 1.05 };
      }
      default: return { ...base, kind: "rect", x: at.x, y: at.y, width: 1, height: 1, filled: false };
    }
  }

  function onPointerDown(e: PointerEvent) {
    if (!loaded || busy) return;
    if (editing) commitText();
    viewport?.setPointerCapture(e.pointerId);
    if (e.button === 1 || spaceDown) {
      drag = { type: "pan", startClient: { x: e.clientX, y: e.clientY }, origPan: { ...pan } };
      return;
    }
    if (e.button !== 0) return;
    const target = e.target as Element;
    const handleEl = target.closest?.("[data-handle]") as HTMLElement | null;
    const point = clampToImage(toImagePoint(e));
    if (handleEl && selected) {
      drag = {
        type: "resize", id: selected.id, handle: handleEl.dataset.handle as Handle,
        start: point, orig: cloneAnnotations([selected])[0], origBounds: boundsOf(selected), pushed: false,
      };
      return;
    }
    if (tool === "select") {
      const hitEl = target.closest?.("[data-annotation-id]") as HTMLElement | null;
      const hit = hitEl ? annotations.find((a) => a.id === hitEl.dataset.annotationId) : null;
      if (hit) {
        selectedId = hit.id;
        drag = { type: "move", id: hit.id, start: point, orig: cloneAnnotations([hit])[0], pushed: false };
      } else {
        selectedId = null;
        drag = { type: "pan", startClient: { x: e.clientX, y: e.clientY }, origPan: { ...pan } };
      }
      return;
    }
    // 繪圖工具：拖曳就畫
    pushHistory();
    const created = createAnnotation(point);
    annotations = [...annotations, created];
    selectedId = created.id;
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
    const point = clampToImage(toImagePoint(e));
    const current = annotations.find((a) => a.id === (drag as any).id);
    if (!current) return;
    if (drag.type === "draw") {
      const s = drag.start;
      let next: Annotation = current;
      if (current.kind === "rect" || current.kind === "ellipse" || current.kind === "mosaic") {
        next = { ...current, x: Math.min(s.x, point.x), y: Math.min(s.y, point.y),
          width: Math.max(1, Math.abs(point.x - s.x)), height: Math.max(1, Math.abs(point.y - s.y)) };
      } else if (current.kind === "arrow") {
        next = { ...current, x2: point.x, y2: point.y };
      } else if (current.kind === "pen") {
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
      if (drag.pushed) replaceAnnotation(translateAnnotation(drag.orig, dx, dy));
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
    const current = annotations.find((a) => a.id === finished.id);
    if (!current) return;
    if (finished.type === "draw") {
      const b = boundsOf(current);
      const tooSmall =
        ((current.kind === "rect" || current.kind === "ellipse" || current.kind === "mosaic") && (b.width < 5 || b.height < 5)) ||
        (current.kind === "arrow" && Math.hypot(current.x2 - current.x1, current.y2 - current.y1) < 8) ||
        (current.kind === "pen" && current.points.length < 2);
      if (tooSmall) {
        annotations = annotations.filter((a) => a.id !== current.id);
        selectedId = null;
      } else {
        let next = current;
        if (next.kind === "pen") next = { ...next, points: simplifyPoints(next.points) };
        next = refreshMosaic(next);
        replaceAnnotation(next);
        selectedId = next.id;
        tool = "select";
      }
    } else if (finished.pushed) {
      replaceAnnotation(refreshMosaic(current));
    }
    refreshDirty();
  }

  function onDblClick(e: MouseEvent) {
    const hitEl = (e.target as Element).closest?.("[data-annotation-id]") as HTMLElement | null;
    const hit = hitEl ? annotations.find((a) => a.id === hitEl.dataset.annotationId) : null;
    if (hit?.kind === "text") {
      selectedId = hit.id;
      editing = { id: hit.id, value: hit.text, original: hit.text };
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
      if (selectedId === id) selectedId = null;
    } else {
      const size = estimateTextSize(value, current.fontSize);
      replaceAnnotation({ ...current, text: value, width: size.width, height: size.height });
    }
    refreshDirty();
  }
  function cancelText() {
    if (!editing) return;
    const { id, original } = editing;
    editing = null;
    if (!original.trim()) {
      annotations = annotations.filter((a) => a.id !== id);
      if (selectedId === id) selectedId = null;
      refreshDirty();
    }
  }

  function undo() {
    const prev = history.undo(annotations);
    if (!prev) return;
    annotations = prev;
    if (selectedId && !annotations.some((a) => a.id === selectedId)) selectedId = null;
    syncHistoryFlags();
    refreshDirty();
  }
  function redo() {
    const next = history.redo(annotations);
    if (!next) return;
    annotations = next;
    if (selectedId && !annotations.some((a) => a.id === selectedId)) selectedId = null;
    syncHistoryFlags();
    refreshDirty();
  }
  function deleteSelected() {
    if (!selected) return;
    pushHistory();
    annotations = annotations.filter((a) => a.id !== selected.id);
    selectedId = null;
    refreshDirty();
  }
  function duplicateSelected() {
    if (!selected) return;
    pushHistory();
    const copy = translateAnnotation(cloneAnnotations([selected])[0], 16, 16);
    copy.id = newId();
    annotations = [...annotations, refreshMosaic(copy)];
    selectedId = copy.id;
    refreshDirty();
  }
  function pasteClipboard() {
    if (!clipboard) return;
    pushHistory();
    const copy = translateAnnotation(cloneAnnotations([clipboard])[0], 16, 16);
    copy.id = newId();
    annotations = [...annotations, refreshMosaic(copy)];
    selectedId = copy.id;
    tool = "select";
    refreshDirty();
  }
  function moveLayer(toFront: boolean) {
    if (!selected) return;
    pushHistory();
    const rest = annotations.filter((a) => a.id !== selected.id);
    annotations = toFront ? [...rest, selected] : [selected, ...rest];
    refreshDirty();
  }

  function beginPropEdit() {
    if (selected && !propEditCaptured) { pushHistory(); propEditCaptured = true; }
  }
  function endPropEdit() { propEditCaptured = false; refreshDirty(); }
  function applyProp(patch: Partial<Annotation>) {
    if (patch.color) defColor = patch.color as string;
    if (patch.strokeWidth) defStroke = patch.strokeWidth as number;
    if (patch.opacity !== undefined) defOpacity = patch.opacity as number;
    if ((patch as any).fontSize) defFontSize = (patch as any).fontSize;
    if (!selected) return;
    let next = { ...selected, ...patch } as Annotation;
    if (next.kind === "text" && (patch as any).fontSize) {
      const size = estimateTextSize(next.text || "文字", next.fontSize);
      next = { ...next, width: size.width, height: size.height };
    }
    if (next.kind === "step" && (patch as any).fontSize) {
      next = { ...next, radius: Math.max(12, next.fontSize / 1.05) };
    }
    replaceAnnotation(next);
  }
  function pickColor(color: string) {
    defColor = color;
    if (selected) { pushHistory(); replaceAnnotation({ ...selected, color } as Annotation); refreshDirty(); }
  }

  function currentProject(): ProjectFile {
    return { format: "screencuta-project", version: 1, width: imgW, height: imgH, baseImage: baseDataUrl, annotations: cloneAnnotations(annotations) };
  }
  async function exportPngBlob(): Promise<Blob> {
    if (!loaded || !imgW) throw new Error($t.editor.notReady);
    const svg = buildExportSvg(currentProject());
    const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml;charset=utf-8" }));
    try {
      const img = await loadHtmlImage(url);
      const canvas = document.createElement("canvas");
      canvas.width = imgW; canvas.height = imgH;
      const ctx = canvas.getContext("2d")!;
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, imgW, imgH);
      ctx.drawImage(img, 0, 0, imgW, imgH);
      return await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"));
    } finally {
      URL.revokeObjectURL(url);
    }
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
      const path = await api.saveTextFile(serializeProject(currentProject()), `${baseName}.screencut.json`);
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
</script>

<div class="editor-wrap">
  <div class="toolbar">
    <button onclick={pickImage} aria-label={$t.editor.openImage}><ImagePlus size={16} />{$t.editor.openImage}</button>
    <button onclick={pickScene} aria-label={$t.editor.openScene}><FolderOpen size={16} />{$t.editor.openScene}</button>
    <button class="icon" disabled={!canUndo} onclick={undo} title={$t.editor.undo} aria-label={$t.editor.undo}><Undo2 size={16} /></button>
    <button class="icon" disabled={!canRedo} onclick={redo} title={$t.editor.redo} aria-label={$t.editor.redo}><Redo2 size={16} /></button>
    <button class="icon" disabled={!loaded} onclick={fit} title={$t.editor.zoomFit} aria-label={$t.editor.zoomFit}><Maximize size={16} /></button>
    <button disabled={!loaded} onclick={zoom100}>{$t.editor.zoom100}</button>
    <span class="muted small">{Math.round(scale * 100)}%</span>
    <span class="spacer"></span>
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
      <p>{$t.editor.empty}</p>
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
        bind:this={viewport}
        role="application"
        aria-label={$t.nav.editor}
        onpointerdown={onPointerDown}
        onpointermove={onPointerMove}
        onpointerup={onPointerUp}
        onpointercancel={onPointerUp}
        ondblclick={onDblClick}
      >
        {#if loaded}
          <div
            class="stage"
            style="width:{imgW}px;height:{imgH}px;transform:translate({pan.x}px,{pan.y}px) scale({scale});"
          >
            <svg width={imgW} height={imgH} viewBox="0 0 {imgW} {imgH}" aria-hidden="true">
              <image x="0" y="0" width={imgW} height={imgH} preserveAspectRatio="none" href={baseDataUrl} />
              {#each annotations as a (a.id)}
                <g data-annotation-id={a.id} opacity={a.opacity} style="pointer-events:{tool === 'select' ? 'auto' : 'none'};cursor:move">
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
              {#if selectedBounds && !editing}
                <rect x={selectedBounds.x} y={selectedBounds.y} width={selectedBounds.width} height={selectedBounds.height}
                  fill="none" stroke="#2563eb" stroke-width={1.5 / scale} stroke-dasharray="{6 / scale} {4 / scale}"
                  style="pointer-events:none" />
                {#each HANDLES as handle (handle)}
                  {const pos = $derived(handlePos(selectedBounds, handle))}
                  <rect data-handle={handle} x={pos.x - 5 / scale} y={pos.y - 5 / scale}
                    width={10 / scale} height={10 / scale} fill="#ffffff" stroke="#2563eb" stroke-width={1.5 / scale}
                    style="cursor:{handleCursor[handle]}" />
                {/each}
              {/if}
            </svg>
          </div>
          {#if editing}
            {const target = $derived(annotations.find((a) => a.id === editing?.id))}
            {#if target?.kind === "text"}
              <!-- svelte-ignore a11y_autofocus -->
              <textarea
                class="text-editor"
                autofocus
                placeholder={$t.editor.textPlaceholder}
                bind:value={editing.value}
                style="left:{pan.x + target.x * scale}px;top:{pan.y + target.y * scale}px;width:{Math.max(160, target.width * scale)}px;font-size:{target.fontSize * scale}px;color:{target.color}"
                onkeydown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); commitText(); }
                  if (e.key === "Escape") { e.preventDefault(); cancelText(); }
                  e.stopPropagation();
                }}
                onblur={commitText}
                onpointerdown={(e) => e.stopPropagation()}
              ></textarea>
            {/if}
          {/if}
        {/if}
      </div>
    </div>

    <div class="prop-bar">
      <span class="muted small">{$t.editor.color}</span>
      {#each COLORS as color (color)}
        <button class={["swatch", (selected?.color ?? defColor) === color && "active"]}
          style="background:{color}" title={color} aria-label={color} onclick={() => pickColor(color)}></button>
      {/each}
      <input type="color" value={selected?.color ?? defColor} aria-label={$t.editor.color}
        onfocus={beginPropEdit} oninput={(e) => applyProp({ color: e.currentTarget.value })} onchange={endPropEdit} />
      <label>{$t.editor.strokeWidth}
        <input type="range" min="1" max="24" step="1" value={selected?.strokeWidth ?? defStroke}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ strokeWidth: Number(e.currentTarget.value) })} onchange={endPropEdit} />
        <span class="num">{selected?.strokeWidth ?? defStroke}</span>
      </label>
      <label>{$t.editor.fontSize}
        <input type="range" min="12" max="96" step="1"
          value={(selected?.kind === "text" || selected?.kind === "step") ? selected.fontSize : defFontSize}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ fontSize: Number(e.currentTarget.value) } as Partial<Annotation>)} onchange={endPropEdit} />
        <span class="num">{Math.round((selected?.kind === "text" || selected?.kind === "step") ? selected.fontSize : defFontSize)}</span>
      </label>
      <label>{$t.editor.opacity}
        <input type="range" min="0.1" max="1" step="0.05" value={selected?.opacity ?? defOpacity}
          onfocus={beginPropEdit} onpointerdown={beginPropEdit}
          oninput={(e) => applyProp({ opacity: Number(e.currentTarget.value) })} onchange={endPropEdit} />
      </label>
      <span class="spacer"></span>
      <button class="icon" disabled={!selected} onclick={duplicateSelected} title={$t.editor.duplicate} aria-label={$t.editor.duplicate}><Copy size={16} /></button>
      <button class="icon" disabled={!selected} onclick={() => moveLayer(true)} title={$t.editor.bringFront} aria-label={$t.editor.bringFront}><BringToFront size={16} /></button>
      <button class="icon" disabled={!selected} onclick={() => moveLayer(false)} title={$t.editor.sendBack} aria-label={$t.editor.sendBack}><SendToBack size={16} /></button>
      <button class="icon danger-ghost" disabled={!selected} onclick={deleteSelected} title={$t.editor.delete} aria-label={$t.editor.delete}>✕</button>
    </div>
    <p class="muted small hint">{$t.editor.hint}</p>
  {/if}
</div>

<style>
  .editor-wrap { display: flex; flex-direction: column; gap: 10px; height: 100%; min-height: 0; }
  .toolbar { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .toolbar .icon, .prop-bar .icon { padding: 7px 9px; }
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
      repeating-conic-gradient(#e5e7eb 0% 25%, #f9fafb 0% 50%) 0 0 / 24px 24px;
    touch-action: none; user-select: none;
  }
  :global(:root[data-theme="dark"]) .viewport {
    background: repeating-conic-gradient(#23262e 0% 25%, #1a1d23 0% 50%) 0 0 / 24px 24px;
  }
  .stage { position: absolute; left: 0; top: 0; transform-origin: 0 0; box-shadow: 0 4px 24px rgba(0,0,0,0.18); }
  .stage svg { display: block; background: #fff; }
  .text-editor {
    position: absolute; z-index: 5; min-height: 1.4em; resize: both;
    font-weight: 700; line-height: 1.25; background: rgba(255,255,255,0.85);
    border: 2px solid #2563eb; border-radius: 6px; padding: 2px 6px;
    font-family: "Segoe UI", "Microsoft JhengHei", "PingFang TC", "Noto Sans TC", sans-serif;
  }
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
  .swatch.active { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
  .danger-ghost { color: var(--danger); }
  .empty { text-align: center; padding: 48px 24px; }
  .hint { margin: 0; }
</style>
