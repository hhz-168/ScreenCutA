<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { t, fmt, locale } from "$lib/i18n";
  import { api } from "$lib/api";
  import { open } from "@tauri-apps/plugin-dialog";
  import { Download, ClipboardCopy, Save, ImagePlus, FolderOpen } from "@lucide/svelte";

  // imagePath：要標註的截圖；scenePath：.excalidraw 場景檔（二擇一，由父層切換 key 重掛載）
  let {
    imagePath = null,
    scenePath = null,
    theme = "light",
    onToast,
    onOpenImage,
    onOpenScene,
  }: {
    imagePath?: string | null;
    scenePath?: string | null;
    theme?: "light" | "dark";
    onToast: (msg: string, isError?: boolean) => void;
    onOpenImage?: (path: string) => void;
    onOpenScene?: (path: string) => void;
  } = $props();

  let container: HTMLDivElement;
  let root: any = null;
  let excalidrawApi: any = null;
  let loaded = $state(false);
  let loadError = $state("");
  // 底圖在場景中的範圍（匯出裁切用）
  let baseRect: { x: number; y: number; width: number; height: number } | null = null;
  let baseName = "screencut";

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

  async function mount() {
    if (!imagePath && !scenePath) return;
    try {
      const React = await import("react");
      const { createRoot } = await import("react-dom/client");
      const excalidraw = await import("@excalidraw/excalidraw");
      await import("@excalidraw/excalidraw/index.css");
      const { Excalidraw, convertToExcalidrawElements, loadFromBlob } = excalidraw as any;

      let initialData: any;
      if (scenePath) {
        baseName = fileNameOf(scenePath);
        const text = await api.readTextFile(scenePath);
        const scene = await loadFromBlob(new Blob([text], { type: "application/json" }), null, null);
        initialData = {
          elements: scene.elements,
          appState: { ...scene.appState, viewBackgroundColor: "#ffffff" },
          files: scene.files,
          scrollToContent: true,
        };
        const img = (scene.elements as any[]).find((e) => e.type === "image" && !e.isDeleted);
        if (img) baseRect = { x: img.x, y: img.y, width: img.width, height: img.height };
      } else if (imagePath) {
        baseName = fileNameOf(imagePath);
        const { dataUrl, width, height } = await loadImageDataUrl(imagePath);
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
        baseRect = { x: 0, y: 0, width, height };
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

      root = createRoot(container);
      root.render(
        React.createElement(Excalidraw, {
          initialData,
          langCode: $locale === "zh-TW" ? "zh-TW" : "en",
          theme,
          excalidrawAPI: (apiRef: any) => {
            excalidrawApi = apiRef;
            // 底圖自動縮放至符合編輯區
            setTimeout(() => {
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
      loaded = true;
      // 驗證用：SCREEN_CUTA_AUTO_EXPORT=1 時載入後自動匯出 PNG
      const launch = await api.getLaunchTarget().catch(() => null);
      if ((launch as any)?.autoExport) {
        setTimeout(() => doExportPng(), 1600);
      }
    } catch (e) {
      loadError = String(e);
      onToast(String(e), true);
    }
  }

  onMount(mount);
  onDestroy(() => {
    try {
      root?.unmount();
    } catch {
      /* ignore */
    }
  });

  /** 匯出 PNG Blob，裁切到截圖（底圖）範圍；無底圖時匯出整個場景。 */
  async function exportPngBlob(): Promise<Blob> {
    if (!excalidrawApi) throw new Error("editor not ready");
    const { exportToCanvas } = (await import("@excalidraw/excalidraw")) as any;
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
    if (!baseRect) {
      return await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png"),
      );
    }
    // canvas 對應所有元素的共同邊界（padding 0、scale 1），算出底圖在其中的偏移
    let minX = Infinity;
    let minY = Infinity;
    for (const el of elements as any[]) {
      if (el.isDeleted) continue;
      minX = Math.min(minX, el.x);
      minY = Math.min(minY, el.y);
    }
    const crop = document.createElement("canvas");
    crop.width = Math.round(baseRect.width);
    crop.height = Math.round(baseRect.height);
    const ctx = crop.getContext("2d")!;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, crop.width, crop.height);
    ctx.drawImage(
      canvas,
      Math.round(baseRect.x - minX),
      Math.round(baseRect.y - minY),
      crop.width,
      crop.height,
      0,
      0,
      crop.width,
      crop.height,
    );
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

  let busy = $state(false);

  async function doExportPng() {
    busy = true;
    try {
      const blob = await exportPngBlob();
      const path = await api.saveImageBytes(await blobToBase64(blob), `${baseName}-annotated.png`);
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
      const path = await api.saveImageBytes(await blobToBase64(blob), `${baseName}-annotated.png`);
      await api.copyImageFile(path);
      onToast($t.editor.copied);
    } catch (e) {
      onToast(String(e), true);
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
      onToast(fmt($t.editor.sceneSaved, { path }));
    } catch (e) {
      onToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function pickImage() {
    const selected = await open({
      multiple: false,
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"] }],
    });
    if (typeof selected === "string") onOpenImage?.(selected);
  }

  async function pickScene() {
    const selected = await open({
      multiple: false,
      filters: [{ name: "Excalidraw", extensions: ["excalidraw"] }],
    });
    if (typeof selected === "string") onOpenScene?.(selected);
  }
</script>

<div class="editor-wrap">
  <div class="toolbar">
    <button onclick={pickImage}><ImagePlus size={16} />{$t.editor.openImage}</button>
    <button onclick={pickScene}><FolderOpen size={16} />{$t.editor.openScene}</button>
    <span class="spacer"></span>
    <button class="primary" disabled={!loaded || busy} onclick={doExportPng}>
      <Download size={16} />{$t.editor.exportPng}
    </button>
    <button disabled={!loaded || busy} onclick={doCopyPng}>
      <ClipboardCopy size={16} />{$t.editor.copyPng}
    </button>
    <button disabled={!loaded || busy} onclick={doSaveScene}>
      <Save size={16} />{$t.editor.saveScene}
    </button>
  </div>
  {#if !imagePath && !scenePath}
    <div class="empty card">
      <p>{$t.editor.empty}</p>
      <p class="muted small">{$t.editor.hint}</p>
    </div>
  {:else if loadError}
    <div class="banner warn">{loadError}</div>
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
