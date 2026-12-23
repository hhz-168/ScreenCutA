<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { t, fmt, locale } from "$lib/i18n";
  import { api } from "$lib/api";
  import {
    sanitizeScene,
    findBaseImage,
    snapshotBase,
    restoreBaseElement,
    computeExportCrop,
    BASE_IMAGE_NAME,
    BASE_CUSTOM_KEY,
    type BaseSnapshot,
    type SceneElementLike,
  } from "$lib/scene";
  import { open } from "@tauri-apps/plugin-dialog";
  import { Download, ClipboardCopy, Save, ImagePlus, FolderOpen } from "@lucide/svelte";

  // imagePath：要標註的截圖；scenePath：.excalidraw 場景檔（二擇一，由父層切換 key 重掛載）
  // active：keep-alive 下是否為目前顯示的 view（顯示時 refresh Excalidraw）
  // onDirtyChange：未存標註狀態回報父層（完成事件不強制打斷、開啟新檔前確認用）
  let {
    imagePath = null,
    scenePath = null,
    theme = "light",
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

  let container: HTMLDivElement | undefined = $state();
  let root: any = null;
  let excalidrawApi: any = null;
  let reactRef: any = null;
  let excalidrawRef: any = null;
  let initialDataRef: any = null;
  let loaded = $state(false);
  let loadError = $state("");
  let busy = $state(false);
  let baseName = "screencut";
  // 底圖（S4）：記錄 id + 快照，匯出時重讀當下 x/y/w/h/angle；
  // onChange 發現底圖被移動/縮放/旋轉/刪除/解鎖就還原（擇一：onChange 還原，
  // 匯出再以重讀值校正裁切，雙保險）。場景以 name/customData 標記辨認底圖。
  let baseId: string | null = null;
  let baseSnapshot: BaseSnapshot | null = null;
  let baseElementSnapshot: SceneElementLike | null = null;
  let restoringBase = false;

  // async mount 取消：元件銷毀（切換 key）後，遲到的 await 不得再 render/toast
  let cancelled = false;
  let timers: ReturnType<typeof setTimeout>[] = [];
  function later(fn: () => void, ms: number) {
    const id = setTimeout(() => {
      if (!cancelled) fn();
    }, ms);
    timers.push(id);
  }

  // 未存標註偵測：元素 id:version 簽名與基準比較（選取等 appState 變化不算 dirty）
  let baselineSig: string | null = null;
  let dirty = false;
  function elementsSig(elements: readonly any[]): string {
    // 底圖不計入（還原底圖的 updateScene 不應標成未存標註）
    return elements
      .filter((e) => e.id !== baseId)
      .map((e) => `${e.id}:${e.version ?? 0}:${e.isDeleted ? 1 : 0}`)
      .join("|");
  }
  function setDirty(next: boolean) {
    if (dirty === next) return;
    dirty = next;
    onDirtyChange?.(next);
  }
  function markSaved() {
    if (excalidrawApi) {
      baselineSig = elementsSig(excalidrawApi.getSceneElementsIncludingDeleted());
    }
    setDirty(false);
  }

  function fileNameOf(path: string): string {
    const name = path.split(/[\\/]/).pop() ?? "screencut";
    return name.replace(/\.[^.]+$/, "");
  }

  function mimeOf(path: string): string {
    const ext = path.split(".").pop()?.toLowerCase();
    if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
    if (ext === "webp") return "image/webp";
    if (ext === "gif") return "image/gif";
    if (ext === "bmp") return "image/bmp";
    return "image/png";
  }

  async function loadImageDataUrl(path: string): Promise<{ dataUrl: string; width: number; height: number }> {
    const base64 = await api.readFileBase64(path);
    const dataUrl = `data:${mimeOf(path)};base64,${base64}`;
    const size = await new Promise<{ width: number; height: number }>((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve({ width: img.naturalWidth, height: img.naturalHeight });
      img.onerror = reject;
      img.src = dataUrl;
    });
    return { dataUrl, ...size };
  }

  function markBase(el: SceneElementLike) {
    el.name = BASE_IMAGE_NAME;
    el.customData = { [BASE_CUSTOM_KEY]: true };
    el.locked = true;
    baseId = typeof el.id === "string" ? el.id : null;
    baseSnapshot = snapshotBase(el);
    baseElementSnapshot = { ...el };
  }

  function onSceneChange(elements: readonly any[]) {
    if (cancelled) return;
    // 底圖防移動/刪除：還原後 updateScene 會再觸發 onChange，
    // restoringBase 旗標 + restoreBaseElement 回 null（無漂移）避免迴圈。
    if (baseSnapshot && excalidrawApi && !restoringBase) {
      const restored = restoreBaseElement(
        elements as SceneElementLike[],
        baseSnapshot,
        baseElementSnapshot,
      );
      if (restored) {
        restoringBase = true;
        try {
          excalidrawApi.updateScene({
            elements: restored,
            captureUpdate: excalidrawRef?.CaptureUpdateAction?.NEVER,
          });
        } catch {
          /* ignore */
        } finally {
          restoringBase = false;
        }
        return;
      }
    }
    const sig = elementsSig(elements);
    if (baselineSig === null) {
      baselineSig = sig;
      return;
    }
    setDirty(sig !== baselineSig);
  }

  function renderExcalidraw() {
    if (!root || !reactRef || !excalidrawRef || cancelled) return;
    const { Excalidraw } = excalidrawRef;
    root.render(
      reactRef.createElement(Excalidraw, {
        initialData: initialDataRef,
        langCode: $locale === "zh-TW" ? "zh-TW" : "en",
        theme,
        // S3：禁止 embeddable 嵌入與連結開啟（場景已淨化，這是第二道防線）
        validateEmbeddable: false,
        onLinkOpen: (_element: any, event: any) => event?.preventDefault?.(),
        onChange: onSceneChange,
        excalidrawAPI: (apiRef: any) => {
          excalidrawApi = apiRef;
          later(() => {
            try {
              apiRef.scrollToContent(apiRef.getSceneElements(), {
                fitToContent: true,
                animate: false,
              });
            } catch {
              /* ignore */
            }
          }, 350);
        },
        UIOptions: {
          canvasActions: {
            loadScene: false,
            saveToActiveFile: false,
            export: false,
            toggleTheme: false,
          },
        },
      }),
    );
  }

  // keep-alive 重新顯示時 refresh（隱藏期間尺寸為 0，Excalidraw 需重算）
  $effect(() => {
    if (active && excalidrawApi) {
      later(() => {
        try {
          excalidrawApi.refresh();
        } catch {
          /* ignore */
        }
      }, 50);
    }
  });

  // 主題/語言變更時重 render（initialData 不變，Excalidraw 忽略後續 initialData）
  let firstThemeEffect = true;
  $effect(() => {
    void theme;
    void $locale;
    if (firstThemeEffect) {
      firstThemeEffect = false;
      return;
    }
    if (loaded) renderExcalidraw();
  });

  async function mount() {
    if (!imagePath && !scenePath) return;
    try {
      const React = await import("react");
      if (cancelled) return;
      const { createRoot } = await import("react-dom/client");
      if (cancelled) return;
      const excalidraw = await import("@excalidraw/excalidraw");
      if (cancelled) return;
      await import("@excalidraw/excalidraw/index.css");
      if (cancelled || !container) return;
      const { convertToExcalidrawElements, loadFromBlob } = excalidraw as any;
      reactRef = React;
      excalidrawRef = excalidraw;

      let initialData: any;
      if (scenePath) {
        baseName = fileNameOf(scenePath);
        const text = await api.readTextFile(scenePath);
        if (cancelled) return;
        // S3 淨化：先淨化原始 JSON 再交 loadFromBlob restore，restore 後再淨化一次。
        // appState 只取背景色，不信任外部場景的 collaborators 等狀態。
        const raw = JSON.parse(text);
        const pre = sanitizeScene(raw);
        const scene = await loadFromBlob(
          new Blob(
            [JSON.stringify({ ...raw, elements: pre.elements, files: pre.files })],
            { type: "application/json" },
          ),
          null,
          null,
        );
        if (cancelled) return;
        const clean = sanitizeScene(scene);
        const removedEmbeddables = pre.removedEmbeddables + clean.removedEmbeddables;
        const strippedLinks = pre.strippedLinks + clean.strippedLinks;
        const removedFiles = pre.removedFiles + clean.removedFiles + clean.removedImages;
        if (removedEmbeddables + strippedLinks + removedFiles > 0) {
          onToast(
            fmt($t.editor.sanitized, {
              embeddables: removedEmbeddables,
              links: strippedLinks,
              files: removedFiles,
            }),
          );
        }
        const base = findBaseImage(clean.elements);
        if (base) markBase(base);
        initialData = {
          elements: clean.elements,
          appState: { viewBackgroundColor: "#ffffff" },
          files: clean.files,
          scrollToContent: true,
        };
      } else if (imagePath) {
        baseName = fileNameOf(imagePath);
        const { dataUrl, width, height } = await loadImageDataUrl(imagePath);
        if (cancelled) return;
        const fileId = `screencuta-${Date.now()}`;
        const elements = convertToExcalidrawElements([
          {
            type: "image",
            x: 0,
            y: 0,
            width,
            height,
            fileId,
            locked: true,
            status: "saved",
          },
        ]);
        if (elements[0]) markBase(elements[0]);
        initialData = {
          elements,
          appState: { viewBackgroundColor: "#ffffff" },
          files: {
            [fileId]: {
              id: fileId,
              mimeType: mimeOf(imagePath),
              dataURL: dataUrl,
              created: Date.now(),
            },
          },
          scrollToContent: true,
        };
      }
      if (cancelled || !container) return;
      initialDataRef = initialData;
      root = createRoot(container);
      renderExcalidraw();
      loaded = true;
      // 驗證用：SCREEN_CUTA_AUTO_EXPORT=1 時載入後自動匯出 PNG
      const launch = await api.getLaunchTarget().catch(() => null);
      if (cancelled) return;
      if ((launch as any)?.autoExport) {
        later(() => doExportPng(), 1600);
      }
    } catch (e) {
      if (cancelled) return;
      loadError = String(e);
      onToast(String(e), true);
    }
  }

  onMount(mount);
  onDestroy(() => {
    cancelled = true;
    for (const id of timers) clearTimeout(id);
    timers = [];
    excalidrawApi = null;
    try {
      root?.unmount();
    } catch {
      /* ignore */
    }
    root = null;
    setDirty(false);
  });

  /**
   * 匯出 PNG Blob，裁切到底圖範圍（S4）；無底圖時匯出整個場景。
   * 底圖 x/y/w/h/angle 匯出當下重讀，原點以 getCommonBounds 對應計算
   * （處理旋轉/粗筆觸/標註伸出底圖，見 computeExportCrop）。
   */
  async function exportPngBlob(): Promise<Blob> {
    if (!excalidrawApi) throw new Error($t.editor.notReady);
    const { exportToCanvas, getCommonBounds } = (await import("@excalidraw/excalidraw")) as any;
    const elements = excalidrawApi.getSceneElements();
    const appState = excalidrawApi.getAppState();
    const files = excalidrawApi.getFiles();
    const canvas: HTMLCanvasElement = await exportToCanvas({
      elements,
      appState: { ...appState, exportBackground: true, exportWithDarkMode: false },
      files,
      exportPadding: 0,
      getDimensions: (w: number, h: number) => ({ width: w, height: h, scale: 1 }),
    });
    const all = excalidrawApi.getSceneElementsIncludingDeleted() as SceneElementLike[];
    const base =
      (baseId ? all.find((e) => e.id === baseId && !e.isDeleted) : null) ??
      findBaseImage(all);
    if (!base || !elements.length) {
      return await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"),
      );
    }
    const [minX, minY, maxX, maxY] = getCommonBounds(elements) as number[];
    const plan = computeExportCrop({
      base: {
        x: base.x ?? 0,
        y: base.y ?? 0,
        width: base.width ?? 0,
        height: base.height ?? 0,
        angle: base.angle ?? 0,
      },
      commonBounds: { minX, minY, maxX, maxY },
      canvasWidth: canvas.width,
      canvasHeight: canvas.height,
    });
    const crop = document.createElement("canvas");
    crop.width = plan.outWidth;
    crop.height = plan.outHeight;
    const ctx = crop.getContext("2d")!;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, crop.width, crop.height);
    if (plan.sw > 0 && plan.sh > 0) {
      ctx.drawImage(canvas, plan.sx, plan.sy, plan.sw, plan.sh, plan.dx, plan.dy, plan.dw, plan.dh);
    }
    return await new Promise<Blob>((resolve, reject) =>
      crop.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"),
    );
  }

  async function blobToBase64(blob: Blob): Promise<string> {
    const buf = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    const chunk = 0x8000;
    for (let i = 0; i < buf.length; i += chunk) {
      binary += String.fromCharCode(...buf.subarray(i, i + chunk));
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
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doCopyPng() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      // 直接以 base64 複製，不落檔
      await api.copyImageBase64(await blobToBase64(blob));
      markSaved();
      onToast($t.editor.copied);
    } catch (e) {
      onToast(fmt($t.editor.copyFailed, { error: String(e) }), true);
    } finally {
      busy = false;
    }
  }

  async function doSaveScene() {
    if (!excalidrawApi) return;
    busy = true;
    try {
      const { serializeAsJSON } = (await import("@excalidraw/excalidraw")) as any;
      const json = serializeAsJSON(
        excalidrawApi.getSceneElements(),
        excalidrawApi.getAppState(),
        excalidrawApi.getFiles(),
        "local",
      );
      const path = await api.saveTextFile(json, `${baseName}.excalidraw`);
      markSaved();
      onToast(fmt($t.editor.sceneSaved, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function pickImage() {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"] }],
      });
      if (typeof selected === "string") onOpenImage?.(selected);
    } catch (e) {
      onToast(String(e), true);
    }
  }

  async function pickScene() {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "Excalidraw", extensions: ["excalidraw"] }],
      });
      if (typeof selected === "string") onOpenScene?.(selected);
    } catch (e) {
      onToast(String(e), true);
    }
  }
</script>

<div class="editor-wrap">
  <div class="toolbar">
    <button onclick={pickImage} aria-label={$t.editor.openImage}><ImagePlus size={16} />{$t.editor.openImage}</button>
    <button onclick={pickScene} aria-label={$t.editor.openScene}><FolderOpen size={16} />{$t.editor.openScene}</button>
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
    <div class="canvas-host" bind:this={container}></div>
    <p class="muted small hint">{$t.editor.hint}</p>
  {/if}
</div>

<style>
  .editor-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
    height: 100%;
    min-height: 0;
  }
  .toolbar {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .spacer { flex: 1; }
  .canvas-host {
    flex: 1;
    min-height: 420px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
    background: #fff;
  }
  .empty { text-align: center; padding: 48px 24px; }
  .hint { margin: 0; }
</style>
