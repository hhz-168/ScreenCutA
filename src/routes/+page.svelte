<script lang="ts">
  import { onMount, tick } from "svelte";
  import { t, locale, fmt } from "$lib/i18n";
  import {
    api,
    type Settings,
    type MonitorInfo,
    type WindowInfo,
    type HistoryItem,
    type FfmpegStatus,
    type FfmpegDownloadProgress,
    type CaptureResult,
  } from "$lib/api";
  import { listen } from "@tauri-apps/api/event";
  import { getVersion } from "@tauri-apps/api/app";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { openPath, openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
  import {
    enable as enableAutostart,
    disable as disableAutostart,
    isEnabled as isAutostartEnabled,
  } from "@tauri-apps/plugin-autostart";
  import {
    clampDelaySecs, shouldHandleEvent, virtualWindow,
    clampTabStripWidth, TAB_STRIP_DEFAULT_W,
    clampSidebarWidth, SIDEBAR_DEFAULT_W, SIDEBAR_COLLAPSED_W,
  } from "$lib/util";
  import type { ToolDefault } from "$lib/editor-model";
  import {
    getInternalClipboard, clearInternalClipboard, decidePaste,
  } from "$lib/clipboard";
  import Editor from "$lib/components/Editor.svelte";
  import {
    THEME_SWATCHES, resolveTheme, sanitizeTheme, type ThemeId,
  } from "$lib/theme";
  import LazyThumb from "$lib/components/LazyThumb.svelte";
  // 品牌 logo：與 app icon 同源（src-tauri/icons/icon-source.png 母圖的 256 版）
  import logoUrl from "$lib/assets/logo.png";
  import VideoTrim from "$lib/components/VideoTrim.svelte";
  import {
    Camera,
    Crop,
    Monitor,
    AppWindow,
    Video,
    Square,
    Pause,
    Play,
    History as HistoryIcon,
    Settings as SettingsIcon,
    PenLine,
    Scissors,
    FolderOpen,
    Trash2,
    ClipboardCopy,
    RefreshCw,
    CircleAlert,
    Timer,
    X,
    Images,
    ClipboardPaste,
    PanelLeftClose,
    PanelLeftOpen,
  } from "@lucide/svelte";

  type View = "home" | "editor" | "trim" | "history" | "settings";
  let view = $state<View>("home");
  let settings = $state<Settings | null>(null);
  let monitors = $state<MonitorInfo[]>([]);
  let selectedMonitor = $state<number | null>(null);
  let delaySecs = $state(0);
  let busy = $state(false);
  let ffmpeg = $state<FfmpegStatus | null>(null);
  let windows = $state<WindowInfo[] | null>(null);
  let history = $state<HistoryItem[]>([]);
  // 歷史 filter：全部/影片（含 GIF）/圖片（含專案檔）；session 內記住選擇
  let historyFilter = $state<"all" | "videos" | "images">("all");
  const historyFiltered = $derived(
    historyFilter === "all"
      ? history
      : history.filter((i) =>
          historyFilter === "videos"
            ? i.kind === "video" || i.kind === "gif"
            : i.kind === "image" || i.kind === "scene"),
  );
  const historyVideoCount = $derived(
    history.filter((i) => i.kind === "video" || i.kind === "gif").length,
  );
  const historyImageCount = $derived(history.length - historyVideoCount);
  let version = $state("");
  let toast = $state<{ msg: string; error: boolean } | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  // MinorTool 分頁作法：截圖縮圖分頁（新截圖插最前）、每分頁獨立編輯狀態
  let tabs = $state<HistoryItem[]>([]);
  let activeTabPath = $state<string | null>(null);
  let openedTabs = $state<string[]>([]);
  let editorScene = $state<string | null>(null);
  let sceneKey = $state(0);
  let trimVideo = $state<string | null>(null);
  let trimKey = $state(0);

  // keep-alive 未存狀態（Editor/VideoTrim 回報）與完成事件排隊
  let editorDirty = $state(false);
  let trimDirty = $state(false);
  let pendingOpen = $state<{ kind: "editor" | "scene" | "trim"; path: string; message: string } | null>(null);
  const seenEvents = new Map<string, number>();
  // 開機自動啟動：狀態以系統實際值為準（isEnabled），不存 settings，避免與系統啟動設定不一致
  let autostart = $state<boolean | null>(null);
  let autostartBusy = $state(false);
  // 圖層面板預設關閉（button 不 selected）；session 內記住使用者開關，跨分頁一致
  let layersOpen = $state(false);
  // 左側歷史直列：可折疊、可拖拉寬度（72–320），寬度/折疊持久化 settings
  let tabStripWidth = $state(TAB_STRIP_DEFAULT_W);
  let tabStripCollapsed = $state(false);
  // 最左側主選單欄：可折疊（圖示窄條）、可拖拉寬度（148–360），持久化 settings
  let sidebarWidth = $state(SIDEBAR_DEFAULT_W);
  let sidebarCollapsed = $state(false);
  let lastSavedSettings: Settings | null = null;
  let tabStripEl = $state<HTMLDivElement | undefined>(undefined);
  let settingsSaveSeq = 0;
  let modalEl = $state<HTMLDivElement | undefined>(undefined);

  // 歷史虛擬列表：固定列高，只渲染可見列 ± overscan（3000 筆 DOM 有界）。
  const HISTORY_ROW_H = 216;
  const HISTORY_GAP = 14;
  const HISTORY_CARD_W = 244;
  let historyScrollEl = $state<HTMLDivElement | undefined>(undefined);
  let historyScrollTop = $state(0);
  let historyViewportW = $state(0);
  let historyViewportH = $state(0);
  const historyCols = $derived(
    Math.max(1, Math.floor((historyViewportW + HISTORY_GAP) / (HISTORY_CARD_W + HISTORY_GAP))),
  );
  const historyTotalRows = $derived(Math.ceil(historyFiltered.length / historyCols));
  const historyWindow = $derived(
    virtualWindow({
      scrollTop: historyScrollTop,
      viewportHeight: historyViewportH || 600,
      rowHeight: HISTORY_ROW_H,
      totalRows: historyTotalRows,
      overscan: 2,
    }),
  );
  // virtualWindow 的 endRow 為 exclusive。
  const historyVisibleItems = $derived(
    historyFiltered.slice(historyWindow.startRow * historyCols, historyWindow.endRow * historyCols),
  );
  const historyBottomSpacer = $derived(
    Math.max(
      0,
      historyWindow.totalHeight
        - historyWindow.offsetY
        - Math.ceil(historyVisibleItems.length / historyCols) * HISTORY_ROW_H,
    ),
  );
  $effect(() => {
    const el = historyScrollEl;
    if (!el) return;
    const update = () => {
      historyViewportW = el.clientWidth;
      historyViewportH = el.clientHeight;
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  });
  // 分頁列上限 100；作用中分頁若在 100 之外，替換最後一個顯示。
  const visibleTabs = $derived.by(() => {
    const head = tabs.slice(0, 100);
    if (activeTabPath && !head.some((tab) => tab.path === activeTabPath)) {
      const active = tabs.find((tab) => tab.path === activeTabPath);
      if (active) return [...head.slice(0, 99), active];
    }
    return head;
  });

  let recording = $state(false);
  let paused = $state(false);
  let elapsed = $state(0);

  function themeLabel(id: ThemeId): string {
    const labels: Record<ThemeId, string> = {
      system: $t.settings.themeSystem, light: $t.settings.themeLight,
      dark: $t.settings.themeDark, midnight: $t.settings.themeMidnight,
      forest: $t.settings.themeForest, nord: $t.settings.themeNord,
      sepia: $t.settings.themeSepia, sakura: $t.settings.themeSakura,
      ocean: $t.settings.themeOcean, lavender: $t.settings.themeLavender,
      amoled: $t.settings.themeAmoled, sunset: $t.settings.themeSunset,
    };
    return labels[id];
  }

  /** 主題套用（FileMgrA 作法）：system 解析成 light/dark 寫入 data-theme。 */
  function applyThemeToDocument(theme: ThemeId) {
    const resolved = resolveTheme(
      theme,
      window.matchMedia("(prefers-color-scheme: dark)").matches,
    );
    document.documentElement.dataset.theme = resolved;
  }

  function showToast(msg: string, error = false) {
    toast = { msg, error };
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = null), 4500);
  }

  function applySettings(s: Settings) {
    // 舊設定 theme 只有 system/light/dark，原樣對應；未知值淨化回 system
    s = { ...s, theme: sanitizeTheme(s.theme) };
    settings = s;
    lastSavedSettings = s;
    tabStripWidth = clampTabStripWidth(s.tabStripWidth ?? TAB_STRIP_DEFAULT_W);
    tabStripCollapsed = s.tabStripCollapsed ?? false;
    sidebarWidth = clampSidebarWidth(s.sidebarWidth ?? SIDEBAR_DEFAULT_W);
    sidebarCollapsed = s.sidebarCollapsed ?? false;
    locale.set(s.language);
    document.documentElement.lang = s.language;
    applyThemeToDocument(s.theme);
  }

  /** 設定頁點主題卡：立即套用並記住（FileMgrA 作法），不覆蓋其他未存編輯。 */
  async function setTheme(id: ThemeId) {
    if (!settings) return;
    settings = { ...settings, theme: id };
    applyThemeToDocument(id);
    const base = lastSavedSettings ?? settings;
    try {
      const saved = await api.saveSettings({ ...base, theme: id });
      lastSavedSettings = { ...saved, theme: sanitizeTheme(saved.theme) };
    } catch (e) {
      showToast(fmt($t.settings.saveFailed, { error: String(e) }), true);
    }
  }

  /** 兩側欄（主選單＋歷史直列）寬度/折疊持久化：一次存四欄，
      比照 setTheme 只改版面欄位，不覆蓋其他未存編輯，兩欄也不互相回退。 */
  async function saveLayoutPrefs() {
    if (!settings) return;
    tabStripWidth = clampTabStripWidth(tabStripWidth);
    sidebarWidth = clampSidebarWidth(sidebarWidth);
    const layout = {
      tabStripWidth, tabStripCollapsed, sidebarWidth, sidebarCollapsed,
    };
    settings = { ...settings, ...layout };
    // toolDefaults 以目前 settings 為準，避免 lastSaved 較舊時被回退
    const base = { ...(lastSavedSettings ?? settings), toolDefaults: settings.toolDefaults };
    try {
      const saved = await api.saveSettings({ ...base, ...layout });
      lastSavedSettings = { ...saved, theme: sanitizeTheme(saved.theme) };
    } catch (e) {
      showToast(fmt($t.settings.saveFailed, { error: String(e) }), true);
    }
  }

  function toggleTabStrip() {
    tabStripCollapsed = !tabStripCollapsed;
    void saveLayoutPrefs();
  }

  function toggleSidebar() {
    sidebarCollapsed = !sidebarCollapsed;
    void saveLayoutPrefs();
  }

  /** 側欄右邊界拖拉改寬度（主選單/歷史直列共用）；放開才持久化。
      把手是獨立元素，拖拉不觸發 nav/分頁點擊。 */
  function startPanelResize(
    e: PointerEvent,
    opts: {
      collapsed: boolean;
      width: number;
      clamp: (v: number) => number;
      set: (w: number) => void;
    },
  ) {
    if (opts.collapsed) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = opts.width;
    const onMove = (ev: PointerEvent) => {
      opts.set(opts.clamp(startW + (ev.clientX - startX)));
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      document.body.style.cursor = "";
      void saveLayoutPrefs();
    };
    document.body.style.cursor = "ew-resize";
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function startTabStripResize(e: PointerEvent) {
    startPanelResize(e, {
      collapsed: tabStripCollapsed, width: tabStripWidth,
      clamp: clampTabStripWidth, set: (w) => (tabStripWidth = w),
    });
  }

  function startSidebarResize(e: PointerEvent) {
    startPanelResize(e, {
      collapsed: sidebarCollapsed, width: sidebarWidth,
      clamp: clampSidebarWidth, set: (w) => (sidebarWidth = w),
    });
  }

  function resetTabStripWidth() {
    tabStripWidth = TAB_STRIP_DEFAULT_W;
    void saveLayoutPrefs();
  }

  function resetSidebarWidth() {
    sidebarWidth = SIDEBAR_DEFAULT_W;
    void saveLayoutPrefs();
  }

  type OpenOpts = { force?: boolean; fromCompletion?: boolean; completionMessage?: string; select?: boolean };

  function tabItemFor(path: string): HistoryItem {
    return {
      path,
      name: path.split(/[\\/]/).pop() ?? path,
      kind: "image",
      sizeBytes: 0,
      modifiedMs: Date.now(),
      thumbPath: null,
    };
  }

  /** MinorTool AddTab：同檔去重移到最前，新分頁插最前。 */
  function upsertTab(path: string, item?: HistoryItem) {
    const existing = tabs.find((t) => t.path === path);
    tabs = [item ?? existing ?? tabItemFor(path), ...tabs.filter((t) => t.path !== path)];
  }

  function selectTab(path: string) {
    editorScene = null;
    activeTabPath = path;
    if (!openedTabs.includes(path)) {
      openedTabs = [...openedTabs, path];
      // 開過的分頁保留編輯狀態；超過 10 個卸載最舊的非作用中分頁（標註已 autosave sidecar）
      while (openedTabs.length > 10) {
        const drop = openedTabs.find((p) => p !== path);
        if (!drop) break;
        openedTabs = openedTabs.filter((p) => p !== drop);
      }
    }
    view = "editor";
  }

  async function loadTabs() {
    try {
      const fresh = await api.listScreenshotTabs();
      const freshPaths = new Set(fresh.map((t) => t.path));
      // 合併：新檔插最前、既有順序保留、已刪檔移除（開啟中的外部圖片保留）
      const kept = tabs.filter(
        (t) => freshPaths.has(t.path) || openedTabs.includes(t.path) || t.path === activeTabPath,
      );
      const keptPaths = new Set(kept.map((t) => t.path));
      const added = fresh.filter((t) => !keptPaths.has(t.path));
      const freshByPath = new Map(fresh.map((t) => [t.path, t]));
      tabs = [...added, ...kept.map((t) => freshByPath.get(t.path) ?? t)];
      if (!activeTabPath && tabs.length) activeTabPath = tabs[0].path;
    } catch {
      /* 分頁載入失敗不擋其他功能 */
    }
  }

  function removeTabLocal(path: string) {
    tabs = tabs.filter((t) => t.path !== path);
    openedTabs = openedTabs.filter((p) => p !== path);
    if (activeTabPath === path) {
      activeTabPath = tabs[0]?.path ?? null;
      if (activeTabPath && view === "editor" && !editorScene) selectTab(activeTabPath);
    }
  }

  async function deleteTab(item: HistoryItem) {
    // Ken 要求：點刪除直接刪，不跳確認框
    try {
      await api.deleteFile(item.path); // 後端一併刪 sidecar 標註
      removeTabLocal(item.path);
      await refreshHistory();
    } catch (e) {
      showToast(String(e), true);
    }
  }

  /**
   * 開啟新內容前的未存保護：分頁標註 autosave 不遺失；
   * 完成事件在剪輯未存時排隊，專案檔未存時手動開啟先 confirm。
   */
  function guardOpen(kind: "editor" | "scene" | "trim", path: string, opts: OpenOpts): boolean {
    if (opts.force) return true;
    if (opts.fromCompletion && view === "trim" && trimDirty) {
      pendingOpen = { kind, path, message: opts.completionMessage ?? $t.home.pendingCapture };
      showToast(opts.completionMessage ?? $t.home.pendingCapture);
      return false;
    }
    if (kind === "scene" && editorScene && editorDirty) {
      return confirm($t.editor.discardConfirm);
    }
    if (kind === "trim" && trimDirty && trimVideo !== path) {
      if (opts.fromCompletion) return true;
      return confirm($t.trim.discardConfirm);
    }
    return true;
  }

  function openInEditor(path: string, opts: OpenOpts = {}): boolean {
    if (!guardOpen("editor", path, opts)) {
      upsertTab(path); // 不切換也先建分頁，之後可從分頁列開啟
      return false;
    }
    upsertTab(path);
    if (opts.select !== false) selectTab(path);
    return true;
  }

  function openSceneInEditor(path: string, opts: OpenOpts = {}): boolean {
    if (!guardOpen("scene", path, opts)) return false;
    editorScene = path;
    sceneKey++;
    view = "editor";
    return true;
  }

  function openInTrim(path: string, opts: OpenOpts = {}): boolean {
    if (!guardOpen("trim", path, opts)) return false;
    trimVideo = path;
    trimKey++;
    view = "trim";
    return true;
  }

  function openPending() {
    if (!pendingOpen) return;
    const { kind, path } = pendingOpen;
    pendingOpen = null;
    if (kind === "editor") openInEditor(path, { force: true });
    else if (kind === "scene") openSceneInEditor(path, { force: true });
    else openInTrim(path, { force: true });
  }

  function handleCaptureDone(result: CaptureResult) {
    // invoke 回傳與 capture-done 事件可能雙路徑觸發，同一路徑去重
    if (!shouldHandleEvent(seenEvents, `capture:${result.path}`, Date.now())) return;
    const action = settings?.afterCapture ?? "editor";
    if (action === "editor" || action === "both") {
      openInEditor(result.path, {
        fromCompletion: true,
        completionMessage: $t.home.pendingCapture,
      });
    } else {
      // 新截圖仍建分頁插最前，但不切換打斷目前工作
      upsertTab(result.path);
      showToast(result.path);
    }
    refreshHistory();
    void loadTabs();
  }

  function handleRecordingDone(path: string) {
    if (!shouldHandleEvent(seenEvents, `recording:${path}`, Date.now())) return;
    recording = false;
    paused = false;
    elapsed = 0;
    openInTrim(path, {
      fromCompletion: true,
      completionMessage: $t.home.pendingRecording,
    });
    refreshHistory();
  }

  async function refreshHistory() {
    try {
      history = await api.listHistory();
    } catch {
      history = [];
    }
  }

  async function refreshFfmpeg() {
    try {
      ffmpeg = await api.ffmpegStatus();
    } catch {
      ffmpeg = null;
    }
  }

  // 一鍵下載 ffmpeg：設定頁紅字 link，進度條（下載/驗證/解壓/安裝）
  let ffmpegDownloading = $state(false);
  let ffmpegProgress = $state<FfmpegDownloadProgress | null>(null);
  let ffmpegFieldEl = $state<HTMLLabelElement | undefined>(undefined);
  let ffmpegHighlight = $state(false);
  async function downloadFfmpeg() {
    if (ffmpegDownloading) return;
    ffmpegDownloading = true;
    ffmpegProgress = { stage: "download", percent: 0, downloaded: 0, total: 0 };
    const unlisten = await listen<FfmpegDownloadProgress>(
      "ffmpeg-download-progress",
      (e) => { ffmpegProgress = e.payload; },
    ).catch(() => null);
    try {
      const path = await api.downloadFfmpeg();
      if (settings) settings.ffmpegPath = path; // 自動填路徑（autosave 存檔）
      await refreshFfmpeg();
      showToast(fmt($t.settings.ffmpegDownloadDone, { path }));
    } catch (e) {
      showToast(fmt($t.settings.ffmpegDownloadFailed, { error: String(e) }), true);
    } finally {
      unlisten?.();
      ffmpegDownloading = false;
      ffmpegProgress = null;
    }
  }
  function ffmpegStageLabel(stage: string): string {
    switch (stage) {
      case "verify": return $t.settings.ffmpegStageVerify;
      case "extract": return $t.settings.ffmpegStageExtract;
      case "install": case "done": return $t.settings.ffmpegStageInstall;
      default: return $t.settings.ffmpegStageDownload;
    }
  }
  /** 錄製前檢查：缺 ffmpeg 提示並導到設定頁 ffmpeg 欄位（捲動+高亮）。 */
  async function ensureFfmpegForRecord(): Promise<boolean> {
    await refreshFfmpeg();
    if (ffmpeg?.found) return true;
    showToast($t.home.ffmpegMissing, true);
    view = "settings";
    await tick();
    ffmpegFieldEl?.scrollIntoView({ behavior: "smooth", block: "center" });
    ffmpegHighlight = true;
    setTimeout(() => (ffmpegHighlight = false), 2600);
    return false;
  }

  // 版本檢查（參考 FileMgrA）：全部前端、不用 updater plugin、不自動下載。
  // 版號單一來源 tauri.conf（getVersion）；GitHub 尚未開源時查無 release
  // 優雅顯示檢查失敗，不假裝有新版。
  const RELEASES_URL = "https://github.com/hhz-168/ScreenCutA/releases";
  const LATEST_RELEASE_API =
    "https://api.github.com/repos/hhz-168/ScreenCutA/releases/latest";
  type UpdateStatus =
    | { kind: "idle" }
    | { kind: "checking" }
    | { kind: "upToDate" }
    | { kind: "available"; version: string; url: string }
    | { kind: "error" };
  let updateStatus = $state<UpdateStatus>({ kind: "idle" });
  function compareVersions(a: string, b: string): number {
    const pa = a.replace(/^v/i, "").split(".").map((n) => Number.parseInt(n, 10) || 0);
    const pb = b.replace(/^v/i, "").split(".").map((n) => Number.parseInt(n, 10) || 0);
    const len = Math.max(pa.length, pb.length);
    for (let i = 0; i < len; i++) {
      const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
      if (diff !== 0) return diff;
    }
    return 0;
  }
  function openExternal(url: string) {
    void openUrl(url).catch(() => {
      window.open(url, "_blank", "noopener,noreferrer");
    });
  }
  async function checkForUpdate() {
    updateStatus = { kind: "checking" };
    try {
      const res = await fetch(LATEST_RELEASE_API, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) {
        updateStatus = { kind: "error" };
        return;
      }
      const data = (await res.json()) as { tag_name?: string; html_url?: string };
      const tag = data.tag_name?.trim();
      if (!tag) {
        updateStatus = { kind: "error" };
        return;
      }
      if (compareVersions(tag, version) > 0) {
        updateStatus = { kind: "available", version: tag, url: data.html_url || RELEASES_URL };
      } else {
        updateStatus = { kind: "upToDate" };
      }
    } catch {
      updateStatus = { kind: "error" };
    }
  }

  onMount(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (view !== "home" && view !== "history") return;
      if (!(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== "v") return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) return;
      e.preventDefault();
      void pasteClipboardToEditor();
    };
    window.addEventListener("keydown", onKeyDown);
    const systemThemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const onSystemThemeChange = () => {
      if (settings?.theme === "system") applyThemeToDocument("system");
    };
    systemThemeQuery.addEventListener("change", onSystemThemeChange);
    let cleanup: (() => void) | undefined;
    let disposed = false;
    (async () => {
    try {
      applySettings(await api.getSettings());
    } catch (e) {
      showToast(String(e), true);
    }
    version = await getVersion().catch(() => "");
    try {
      monitors = await api.listMonitors();
      selectedMonitor = monitors.find((m) => m.isPrimary)?.id ?? monitors[0]?.id ?? null;
    } catch {
      monitors = [];
    }
    await refreshAutostart();
    await refreshFfmpeg();
    await refreshHistory();
    await loadTabs();
    const launch = await api.getLaunchTarget().catch(() => null);
    if (launch?.kind === "image") openInEditor(launch.path);
    else if (launch?.kind === "scene") openSceneInEditor(launch.path);
    else if (launch?.kind === "video") openInTrim(launch.path);
    const status = await api.recordingStatus().catch(() => null);
    if (status) {
      recording = status.recording;
      paused = status.paused;
      elapsed = status.elapsedSecs;
    }

    const unlisteners = await Promise.all([
      listen<CaptureResult>("capture-done", (e) => handleCaptureDone(e.payload)),
      listen<{ path: string }>("recording-done", (e) => handleRecordingDone(e.payload.path)),
      listen<{ path: string }>("recording-saved", (e) => {
        recording = false;
        paused = false;
        elapsed = 0;
        showToast(e.payload.path);
        refreshHistory();
      }),
      listen("history-refresh", () => refreshHistory()),
      listen<{ elapsedSecs: number; paused: boolean }>("recording-tick", (e) => {
        recording = true;
        elapsed = e.payload.elapsedSecs;
        paused = e.payload.paused;
      }),
      listen<string>("capture-error", (e) => showToast(e.payload, true)),
      // 後端一般錯誤（快捷鍵/托盤/錄製失敗等）統一 toast 顯示，不再靜默
      listen<string>("app-error", (e) => showToast(String(e.payload), true)),
    ]);
    if (disposed) {
      // 元件已銷毀才註冊完成：立即解除，避免監聽洩漏
      unlisteners.forEach((u) => u());
      return;
    }
    cleanup = () => unlisteners.forEach((u) => u());
    })();
    return () => {
      disposed = true;
      cleanup?.();
      window.removeEventListener("keydown", onKeyDown);
      systemThemeQuery.removeEventListener("change", onSystemThemeChange);
      if (toastTimer) clearTimeout(toastTimer);
      if (toolDefaultsTimer) clearTimeout(toolDefaultsTimer);
    };
  });

  async function doFullscreen() {
    busy = true;
    try {
      const result = await api.captureFullscreen(selectedMonitor, clampDelaySecs(delaySecs));
      handleCaptureDone(result);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doRegion() {
    busy = true;
    try {
      await api.startRegionSelect("capture", clampDelaySecs(delaySecs));
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  /**
   * 編輯器工具列「裁切」框選：Editor 已把框選區域壓平成新圖存檔，
   * 開新分頁（新 Editor 工具預設選取）並插到左側歷史直列最前，原分頁保留。
   */
  function openCapturedEditor(path: string) {
    openInEditor(path, { force: true });
    refreshHistory();
    void loadTabs();
  }

  async function showWindows() {
    busy = true;
    try {
      windows = await api.listWindows();
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doWindowCapture(w: WindowInfo) {
    windows = null;
    busy = true;
    try {
      const result = await api.captureWindow(w.id, clampDelaySecs(delaySecs));
      handleCaptureDone(result);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doRecordFullscreen() {
    if (!(await ensureFfmpegForRecord())) return;
    busy = true;
    try {
      // 進待命浮動控制條（主視窗由後端隱藏），按開始倒數後錄製
      await api.startRecording(selectedMonitor);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doRecordRegion() {
    if (!(await ensureFfmpegForRecord())) return;
    busy = true;
    try {
      await api.startRegionSelect("record", 0);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  let togglingPause = false;
  async function togglePause() {
    if (togglingPause) return;
    togglingPause = true;
    try {
      const status = paused ? await api.resumeRecording() : await api.pauseRecording();
      paused = status.paused;
    } catch (e) {
      showToast(String(e), true);
    } finally {
      togglingPause = false;
    }
  }

  async function stopRecording() {
    busy = true;
    try {
      // 收尾去向由後端依設定處理（預覽卡/進剪輯/回主視窗）並 emit 事件
      recording = false;
      paused = false;
      elapsed = 0;
      await api.stopRecording();
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

    function audioLabel(mode: string | undefined): string {
    switch (mode) {
      case "none": return $t.home.audioNone;
      case "microphone": return $t.home.audioMicrophone;
      case "both": return $t.home.audioBoth;
      default: return $t.home.audioSystem;
    }
  }
function fmtElapsed(s: number): string {
    const m = Math.floor(s / 60);
    const sec = Math.floor(s % 60);
    return `${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
  }

  function fmtSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }

  async function refreshAutostart() {
    try {
      autostart = await isAutostartEnabled();
    } catch {
      autostart = null;
    }
  }

  async function toggleAutostart(next: boolean) {
    if (autostartBusy) return;
    autostartBusy = true;
    try {
      if (next) await enableAutostart();
      else await disableAutostart();
      // 以系統實際值回讀確認，不假裝成功
      autostart = await isAutostartEnabled();
      if (autostart !== next) {
        showToast(fmt($t.settings.autostartFailed, { error: "system state mismatch" }), true);
      }
    } catch (e) {
      showToast(fmt($t.settings.autostartFailed, { error: String(e) }), true);
      await refreshAutostart();
    } finally {
      autostartBusy = false;
    }
  }

  // 設定自動儲存：所有欄位（目錄/熱鍵/音訊/倒數/放大鏡/語言/ffmpeg 等）
  // 變更 debounce 1s 自動存，無儲存按鈕；主題/版面/工具預設/自動啟動本就即時存。
  // 語言與主題變更即時套用，不等存檔回應；存檔失敗 toast 明示（同內容不重複跳）。
  let settingsAutosaveTimer: ReturnType<typeof setTimeout> | null = null;
  let lastAutosaveErrorSnapshot = "";
  $effect(() => {
    if (!settings || !lastSavedSettings) return;
    const snapshot = JSON.stringify(settings);
    if (settings.language) {
      locale.set(settings.language);
      document.documentElement.lang = settings.language;
    }
    applyThemeToDocument(sanitizeTheme(settings.theme));
    if (snapshot === JSON.stringify(lastSavedSettings)) return;
    if (settingsAutosaveTimer) clearTimeout(settingsAutosaveTimer);
    settingsAutosaveTimer = setTimeout(() => {
      settingsAutosaveTimer = null;
      void autosaveSettings(snapshot);
    }, 1000);
  });
  async function autosaveSettings(snapshot: string) {
    const seq = ++settingsSaveSeq;
    const prev = lastSavedSettings;
    try {
      // save_settings 失敗回 Err（例如快捷鍵衝突），必須顯示給使用者
      const saved = await api.saveSettings(JSON.parse(snapshot) as Settings);
      if (seq !== settingsSaveSeq) return; // 已有更新的儲存，舊回應丟棄
      lastSavedSettings = { ...saved, theme: sanitizeTheme(saved.theme) };
      lastAutosaveErrorSnapshot = "";
      // 目錄/ffmpeg 路徑變更後刷新相依狀態（不覆蓋使用者正在編輯的欄位）
      if (prev && (prev.ffmpegPath !== saved.ffmpegPath
        || prev.screenshotDir !== saved.screenshotDir
        || prev.videoDir !== saved.videoDir)) {
        await refreshFfmpeg();
        void refreshHistory();
        void loadTabs();
      }
      // 存檔期間又有新變更：effect 會再排一次自動存，不需使用者動作
    } catch (e) {
      if (seq === settingsSaveSeq && snapshot !== lastAutosaveErrorSnapshot) {
        lastAutosaveErrorSnapshot = snapshot;
        showToast(fmt($t.settings.saveFailed, { error: String(e) }), true);
      }
    }
  }

  async function browseDir(field: "screenshotDir" | "videoDir") {
    try {
      const selected = await openDialog({ directory: true, multiple: false });
      if (typeof selected === "string" && settings) settings[field] = selected;
    } catch (e) {
      showToast(String(e), true);
    }
  }

  async function copyHistoryImage(item: HistoryItem) {
    try {
      // 以 base64 複製，不產生新檔案；這是新的剪貼簿內容，清內部整包
      const data = await api.readFileBase64(item.path);
      await api.copyImageBase64(data);
      clearInternalClipboard();
      showToast($t.editor.copied);
    } catch (e) {
      showToast(fmt($t.history.copyFailed, { error: String(e) }), true);
    }
  }

  async function deleteHistoryItem(item: HistoryItem) {
    // Ken 要求：點刪除直接刪，不跳確認框
    try {
      await api.deleteFile(item.path);
      removeTabLocal(item.path);
      await refreshHistory();
    } catch (e) {
      showToast(String(e), true);
    }
  }

  /**
   * 主畫面/歷史頁貼上（按鈕與 Ctrl+V 同準則，decidePaste）：
   * 複製過編輯器物件且未被外部圖片取代 → 切到編輯器貼物件整包；
   * 外部圖片 → 落檔開新分頁。沒有編輯器分頁時整包無處貼，退回貼系統圖。
   */
  async function pasteClipboardToEditor() {
    try {
      const internal = getInternalClipboard();
      const fingerprint = internal
        ? await api.clipboardImageFingerprint().catch(() => null)
        : null;
      if (decidePaste(internal, fingerprint) === "package"
        && (activeTabPath || editorScene)) {
        view = "editor";
        await tick();
        window.dispatchEvent(new CustomEvent("screencut:paste-any"));
        return;
      }
      const result = await api.pasteClipboardImage();
      if (!result) {
        showToast($t.editor.noClipboardImage);
        return;
      }
      openInEditor(result.path);
      void refreshHistory();
      void loadTabs();
    } catch (e) {
      showToast(String(e), true);
    }
  }

  // Editor 工具預設值：debounce 800ms 合併進目前 settings（只換 toolDefaults，
  // 不覆蓋設定頁未存編輯的畫面狀態）後儲存；失敗 toast。
  let toolDefaultsTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingToolDefaults: Record<string, ToolDefault> | null = null;
  function handleToolDefaultsChange(next: Record<string, ToolDefault>) {
    pendingToolDefaults = next;
    if (toolDefaultsTimer) clearTimeout(toolDefaultsTimer);
    toolDefaultsTimer = setTimeout(() => {
      toolDefaultsTimer = null;
      void saveToolDefaults();
    }, 800);
  }
  async function saveToolDefaults() {
    const next = pendingToolDefaults;
    pendingToolDefaults = null;
    if (!next || !settings) return;
    const snapshot: Settings = { ...settings, toolDefaults: next };
    settings = snapshot;
    try {
      const saved = await api.saveSettings(snapshot);
      // 儲存期間若又改了預設值，不以舊回應覆蓋。
      if (settings && JSON.stringify(settings.toolDefaults) === JSON.stringify(next)) {
        settings = { ...settings, toolDefaults: saved.toolDefaults ?? next };
      }
    } catch (e) {
      showToast(fmt($t.settings.saveFailed, { error: String(e) }), true);
    }
  }

  // 左側直列：作用中分頁捲入可見範圍（新截圖插最前時回到頂端）
  $effect(() => {
    const path = activeTabPath;
    if (!path || view !== "editor") return;
    void tick().then(() => {
      tabStripEl
        ?.querySelector(`[data-tab-path="${CSS.escape(path)}"]`)
        ?.scrollIntoView({ block: "nearest" });
    });
  });

  // 視窗挑選 modal 開啟時聚焦，Esc 關閉才有效
  $effect(() => {
    if (windows !== null && modalEl) modalEl.focus();
  });

  const navItems: { id: View; icon: any; label: () => string }[] = [
    { id: "home", icon: Camera, label: () => $t.nav.home },
    { id: "editor", icon: PenLine, label: () => $t.nav.editor },
    { id: "trim", icon: Scissors, label: () => $t.nav.trim },
    { id: "history", icon: HistoryIcon, label: () => $t.nav.history },
    { id: "settings", icon: SettingsIcon, label: () => $t.nav.settings },
  ];
</script>

<div class="shell">
  <aside
    class={["sidebar", sidebarCollapsed && "collapsed"]}
    style="width:{sidebarCollapsed ? SIDEBAR_COLLAPSED_W : sidebarWidth}px"
  >
    <div class="brand">
      <img class="brand-icon" src={logoUrl} alt={$t.appName} title="{$t.appName} — {$t.tagline}" />
      {#if !sidebarCollapsed}
        <div class="brand-text">
          <div class="brand-name">{$t.appName}</div>
          <div class="muted small brand-tagline">{$t.tagline}</div>
        </div>
      {/if}
      <button
        class="sidebar-toggle"
        onclick={toggleSidebar}
        title={sidebarCollapsed ? $t.nav.expand : $t.nav.collapse}
        aria-label={sidebarCollapsed ? $t.nav.expand : $t.nav.collapse}
        aria-expanded={!sidebarCollapsed}
      >
        {#if sidebarCollapsed}<PanelLeftOpen size={16} />{:else}<PanelLeftClose size={16} />{/if}
      </button>
    </div>
    <nav>
      {#each navItems as item}
        <button
          class={["nav-item", view === item.id && "active"]}
          title={item.label()}
          aria-label={item.label()}
          aria-current={view === item.id ? "page" : undefined}
          onclick={() => {
            view = item.id;
            if (item.id === "history") { refreshHistory(); void loadTabs(); }
            if (item.id === "settings") void refreshAutostart();
            if (item.id === "editor") {
              void loadTabs();
              if (!editorScene && activeTabPath) selectTab(activeTabPath);
              else if (!editorScene && tabs.length) selectTab(tabs[0].path);
            }
          }}
        >
          <item.icon size={18} />
          <span class="nav-label">{item.label()}</span>
        </button>
      {/each}
    </nav>
    <div class="sidebar-foot muted small">
      {#if sidebarCollapsed}
        {#if ffmpeg}
          <span
            class={ffmpeg.found ? "ok" : ""}
            title={ffmpeg.found ? $t.home.ffmpegOk : $t.home.ffmpegNotReady}
          >●</span>
        {/if}
        {#if version}<div title="v{version}">v</div>{/if}
      {:else}
        {#if ffmpeg}
          <span class={["foot-line", ffmpeg.found && "ok"]}>{ffmpeg.found ? `● ${$t.home.ffmpegOk}` : `● ${$t.home.ffmpegNotReady}`}</span>
        {/if}
        {#if version}<div>v{version}</div>{/if}
      {/if}
    </div>
    {#if !sidebarCollapsed}
      <div
        class="panel-resizer"
        role="separator"
        aria-orientation="vertical"
        aria-label={$t.nav.resize}
        title={$t.nav.resize}
        onpointerdown={startSidebarResize}
        ondblclick={resetSidebarWidth}
      ></div>
    {/if}
  </aside>

  <main class="content">
    {#if recording}
      <div class="rec-bar">
        <span class={["rec-dot", paused && "paused"]}></span>
        <strong>{paused ? $t.home.paused : $t.home.recording}</strong>
        <span class="rec-time">{fmtElapsed(elapsed)}</span>
        <span class="spacer"></span>
        <button onclick={togglePause}>
          {#if paused}<Play size={15} />{$t.home.resume}{:else}<Pause size={15} />{$t.home.pause}{/if}
        </button>
        <button class="danger" disabled={busy} onclick={stopRecording}>
          <Square size={15} />{$t.home.stop}
        </button>
      </div>
    {/if}

    {#if pendingOpen}
      <div class="banner warn pending-bar" role="status">
        <CircleAlert size={18} />
        <span>{pendingOpen.message}</span>
        <span class="spacer"></span>
        <button class="primary" onclick={openPending}>{$t.home.openNow}</button>
        <button onclick={() => (pendingOpen = null)}>{$t.home.keepCurrent}</button>
      </div>
    {/if}

    {#if view === "home"}
      <h1>{$t.home.captureTitle}</h1>
      <div class="action-grid">
        <button class="action-card primary-card" disabled={busy} onclick={doRegion}>
          <Crop size={30} />
          <span class="action-title">{$t.home.region}</span>
          <span class="muted small">{$t.home.regionDesc}</span>
          {#if settings?.hotkeyRegion}<kbd>{settings.hotkeyRegion}</kbd>{/if}
        </button>
        <button class="action-card" disabled={busy} onclick={doFullscreen}>
          <Monitor size={30} />
          <span class="action-title">{$t.home.fullscreen}</span>
          <span class="muted small">{$t.home.fullscreenDesc}</span>
          {#if settings?.hotkeyFullscreen}<kbd>{settings.hotkeyFullscreen}</kbd>{/if}
        </button>
        <button class="action-card" disabled={busy} onclick={showWindows}>
          <AppWindow size={30} />
          <span class="action-title">{$t.home.window}</span>
          <span class="muted small">{$t.home.windowDesc}</span>
        </button>
      </div>

      <div class="options-row card">
        <button onclick={() => void pasteClipboardToEditor()} aria-label={$t.editor.paste}>
          <ClipboardPaste size={15} />{$t.editor.paste}
        </button>
        <label>
          <Timer size={15} />
          {$t.home.delay}
          <select bind:value={delaySecs}>
            <option value={0}>{$t.home.delayNone}</option>
            <option value={3}>3 {$t.home.seconds}</option>
            <option value={5}>5 {$t.home.seconds}</option>
            <option value={10}>10 {$t.home.seconds}</option>
            <option value={30}>30 {$t.home.seconds}</option>
            <option value={60}>60 {$t.home.seconds}</option>
          </select>
        </label>
        {#if monitors.length > 1}
          <label>
            {$t.home.monitor}
            <select bind:value={selectedMonitor}>
              {#each monitors as m}
                <option value={m.id}>
                  {m.name || `#${m.id}`} ({m.width}×{m.height}){m.isPrimary ? ` · ${$t.home.primary}` : ""}
                </option>
              {/each}
            </select>
          </label>
        {/if}
      </div>

      <h1 style="margin-top:28px">{$t.home.recordTitle}</h1>
      {#if ffmpeg && !ffmpeg.found}
        <div class="banner warn" style="margin-bottom:14px">
          <CircleAlert size={18} />
          <span>{$t.home.ffmpegMissing}</span>
          <button class="small" onclick={() => void ensureFfmpegForRecord()}>{$t.home.ffmpegGoSettings}</button>
        </div>
      {/if}
      <div class="action-grid">
        <button class="action-card" disabled={busy || recording} onclick={doRecordFullscreen}>
          <Video size={30} />
          <span class="action-title">{$t.home.recordFullscreen}</span>
          <span class="muted small">{$t.home.recordDesc}（{audioLabel(settings?.recordAudio)}）· {settings?.recordFps ?? 24} FPS</span>
          {#if settings?.hotkeyRecord}<kbd>{settings.hotkeyRecord}</kbd>{/if}
        </button>
        <button class="action-card" disabled={busy || recording} onclick={doRecordRegion}>
          <Crop size={30} />
          <span class="action-title">{$t.home.recordRegion}</span>
          <span class="muted small">{$t.home.recordDesc}（{audioLabel(settings?.recordAudio)}）· {settings?.recordFps ?? 24} FPS</span>
        </button>
      </div>
      {#if settings?.hotkeyMagnifier}
        <p class="muted small" style="margin-top:10px">
          {$t.home.magnifierHint} <kbd>{settings.hotkeyMagnifier}</kbd>
        </p>
      {/if}
    {/if}

    <!-- MinorTool 分頁：左側直列歷史縮圖＋每分頁獨立 Editor（開啟過的保留狀態） -->
    <div class={["keepalive editor-keepalive", view !== "editor" && "hidden"]} aria-hidden={view !== "editor"}>
      <div class={["tab-strip", tabStripCollapsed && "collapsed"]}
        style="width:{tabStripCollapsed ? 34 : tabStripWidth}px">
        <div class="tab-strip-head">
          <button class="tab-strip-toggle" onclick={toggleTabStrip}
            title={tabStripCollapsed ? $t.editor.tabStripExpand : $t.editor.tabStripCollapse}
            aria-label={tabStripCollapsed ? $t.editor.tabStripExpand : $t.editor.tabStripCollapse}
            aria-expanded={!tabStripCollapsed}>
            {#if tabStripCollapsed}<PanelLeftOpen size={16} />{:else}<PanelLeftClose size={16} />{/if}
          </button>
        </div>
        {#if !tabStripCollapsed}
        <div class="tab-strip-list" role="tablist" aria-orientation="vertical"
          aria-label={$t.history.screenshots} bind:this={tabStripEl}>
        {#each visibleTabs as item (item.path)}
          <div
            class={["tab-item", !editorScene && activeTabPath === item.path && "active"]}
            role="tab"
            tabindex="0"
            aria-selected={!editorScene && activeTabPath === item.path}
            title="{item.name} · {new Date(item.modifiedMs).toLocaleString()}"
            data-tab-path={item.path}
            onclick={() => selectTab(item.path)}
            onkeydown={(e) => { if (e.key === "Enter") selectTab(item.path); }}
          >
            <LazyThumb {item} alt={item.name} class="tab-thumb" />
            <button
              class="tab-close"
              title={$t.editor.tabDelete}
              aria-label={$t.editor.tabDelete}
              onclick={(e) => { e.stopPropagation(); void deleteTab(item); }}
            ><X size={13} /></button>
          </div>
        {/each}
        {#if tabs.length === 0}
          <span class="muted small tab-empty">{$t.editor.tabsEmpty}</span>
        {/if}
        </div>
        <!-- 右邊界拖拉把手：自由調整寬度，雙擊恢復預設 -->
        <div class="panel-resizer" role="separator" aria-orientation="vertical"
          aria-label={$t.editor.tabStripResize} title={$t.editor.tabStripResize}
          onpointerdown={startTabStripResize} ondblclick={resetTabStripWidth}></div>
        {/if}
      </div>
      <div class="editor-main">
      {#if editorScene}
        <div class="tab-editor">
          {#key sceneKey}
            <Editor
              scenePath={editorScene}
              toolDefaults={settings?.toolDefaults ?? null}
              {layersOpen}
              onLayersOpenChange={(open) => (layersOpen = open)}
              onCaptureEditor={openCapturedEditor}
              onToolDefaultsChange={handleToolDefaultsChange}
              active={view === "editor"}
              onToast={showToast}
              onOpenImage={(path) => openInEditor(path)}
              onDirtyChange={(d) => (editorDirty = d)}
            />
          {/key}
        </div>
      {:else if activeTabPath}
        {#each openedTabs as path (path)}
          <div class={["tab-editor", path !== activeTabPath && "hidden"]}>
            <Editor
              imagePath={path}
              toolDefaults={settings?.toolDefaults ?? null}
              {layersOpen}
              onLayersOpenChange={(open) => (layersOpen = open)}
              onCaptureEditor={openCapturedEditor}
              onToolDefaultsChange={handleToolDefaultsChange}
              active={view === "editor" && path === activeTabPath}
              onToast={showToast}
              onOpenImage={(p) => openInEditor(p)}
              onDirtyChange={() => {}}
            />
          </div>
        {/each}
      {:else}
        <div class="tab-editor">
          <Editor
            toolDefaults={settings?.toolDefaults ?? null}
            {layersOpen}
            onLayersOpenChange={(open) => (layersOpen = open)}
            onCaptureEditor={openCapturedEditor}
            onToolDefaultsChange={handleToolDefaultsChange}
            active={view === "editor"}
            onToast={showToast}
            onOpenImage={(p) => openInEditor(p)}
            onDirtyChange={() => {}}
          />
        </div>
      {/if}
      </div>
    </div>
    <div class={["keepalive trim-keepalive", view !== "trim" && "hidden"]} aria-hidden={view !== "trim"}>
      {#key trimKey}
        <VideoTrim
          videoPath={trimVideo}
          active={view === "trim"}
          onToast={showToast}
          onOpenVideo={(path) => openInTrim(path)}
          onGrabFrame={(path) => openInEditor(path)}
          onDirtyChange={(d) => (trimDirty = d)}
        />
      {/key}
    </div>

    {#if view === "history"}
      <div class="page-head">
        <h1>{$t.nav.history}</h1>
        <span class="spacer"></span>
        <button onclick={() => void pasteClipboardToEditor()} aria-label={$t.editor.paste}>
          <ClipboardPaste size={15} />{$t.editor.paste}
        </button>
        <button onclick={() => { refreshHistory(); void loadTabs(); }} aria-label={$t.home.refresh}><RefreshCw size={15} />{$t.home.refresh}</button>
        {#if settings}
          <button
            aria-label={$t.history.openFolder}
            onclick={() => openPath(settings!.screenshotDir).catch((e) => showToast(String(e), true))}
          >
            <FolderOpen size={15} />{$t.history.openFolder}
          </button>
        {/if}
      </div>

      <div class="page-head" style="margin-top:18px">
        <div class="mode-seg" role="group" aria-label={$t.history.allItems}>
          <button class={historyFilter === "all" ? "mode-on" : ""} aria-pressed={historyFilter === "all"}
            onclick={() => { historyFilter = "all"; historyScrollTop = 0; historyScrollEl?.scrollTo({ top: 0 }); }}>
            {$t.history.filterAll} ({history.length})
          </button>
          <button class={historyFilter === "videos" ? "mode-on" : ""} aria-pressed={historyFilter === "videos"}
            onclick={() => { historyFilter = "videos"; historyScrollTop = 0; historyScrollEl?.scrollTo({ top: 0 }); }}>
            {$t.history.filterVideos} ({historyVideoCount})
          </button>
          <button class={historyFilter === "images" ? "mode-on" : ""} aria-pressed={historyFilter === "images"}
            onclick={() => { historyFilter = "images"; historyScrollTop = 0; historyScrollEl?.scrollTo({ top: 0 }); }}>
            {$t.history.filterImages} ({historyImageCount})
          </button>
        </div>
        <span class="spacer"></span>
        <button class="primary" onclick={() => { view = "editor"; if (tabs.length) selectTab(activeTabPath ?? tabs[0].path); }}>
          <Images size={15} />{$t.history.openTabs}
        </button>
      </div>
      {#if history.length === 0}
        <div class="empty card"><p class="muted">{$t.history.empty}</p></div>
      {:else if historyFiltered.length === 0}
        <div class="empty card"><p class="muted">{$t.history.filterEmpty}</p></div>
      {:else}
        <div
          class="history-scroll"
          bind:this={historyScrollEl}
          onscroll={(e) => (historyScrollTop = e.currentTarget.scrollTop)}
        >
          <div style="height:{historyWindow.offsetY}px"></div>
          <div
            class="history-grid"
            style="grid-template-columns:repeat({historyCols},minmax(0,1fr))"
          >
            {#each historyVisibleItems as item (item.path)}
              <div class="history-item card">
                <LazyThumb {item} alt={item.name} class="history-thumb" />
                <div class="history-meta">
                  <div class="history-name" title={item.path}>{item.name}</div>
                  <div class="muted small history-sub">
                    {new Date(item.modifiedMs).toLocaleString()} · {fmtSize(item.sizeBytes)}
                  </div>
                </div>
                <div class="history-actions">
                  {#if item.kind === "image" || item.kind === "gif"}
                    <button class="ghost" title={$t.history.edit} aria-label={$t.history.edit} onclick={() => openInEditor(item.path)}>
                      <PenLine size={16} />
                    </button>
                    <button class="ghost" title={$t.history.copy} aria-label={$t.history.copy} onclick={() => copyHistoryImage(item)}>
                      <ClipboardCopy size={16} />
                    </button>
                  {:else if item.kind === "video"}
                    <button
                      class={["ghost", item.hasProject && "has-project"]}
                      title={item.hasProject ? $t.history.trimProject : $t.history.trim}
                      aria-label={item.hasProject ? $t.history.trimProject : $t.history.trim}
                      onclick={() => openInTrim(item.path)}
                    >
                      <Scissors size={16} />
                    </button>
                  {:else}
                    <button class="ghost" title={$t.history.edit} aria-label={$t.history.edit} onclick={() => openSceneInEditor(item.path)}>
                      <PenLine size={16} />
                    </button>
                  {/if}
                  <button class="ghost" title={$t.history.reveal} aria-label={$t.history.reveal}
                    onclick={() => revealItemInDir(item.path).catch((e) => showToast(String(e), true))}>
                    <FolderOpen size={16} />
                  </button>
                  <button class="ghost" title={$t.history.delete} aria-label={$t.history.delete} onclick={() => deleteHistoryItem(item)}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>
            {/each}
          </div>
          <div style="height:{historyBottomSpacer}px"></div>
        </div>
      {/if}
    {:else if view === "settings" && settings}
      <h1>{$t.settings.title}</h1>
      <div class="card settings-form">
        <label class="field">
          <span>{$t.settings.screenshotDir}</span>
          <span class="field-row">
            <input bind:value={settings.screenshotDir} />
            <button onclick={() => browseDir("screenshotDir")}>{$t.settings.browse}</button>
          </span>
        </label>
        <label class="field">
          <span>{$t.settings.videoDir}</span>
          <span class="field-row">
            <input bind:value={settings.videoDir} />
            <button onclick={() => browseDir("videoDir")}>{$t.settings.browse}</button>
          </span>
        </label>
        <label class="field">
          <span>{$t.settings.afterCapture}</span>
          <select bind:value={settings.afterCapture}>
            <option value="editor">{$t.settings.afterEditor}</option>
            <option value="clipboard">{$t.settings.afterClipboard}</option>
            <option value="both">{$t.settings.afterBoth}</option>
            <option value="none">{$t.settings.afterNone}</option>
          </select>
        </label>
        <div class="field">
          <span>{$t.settings.autostart}</span>
          <label class="autostart-row">
            <input
              type="checkbox"
              role="switch"
              aria-label={$t.settings.autostart}
              checked={autostart === true}
              disabled={autostart === null || autostartBusy}
              onchange={(e) => void toggleAutostart(e.currentTarget.checked)}
            />
            <span class="muted small">{$t.settings.autostartHint}</span>
          </label>
        </div>
        <label class="field">
          <span>{$t.settings.hotkeyRegion}</span>
          <input bind:value={settings.hotkeyRegion} placeholder="Ctrl+Shift+A" />
        </label>
        <label class="field">
          <span>{$t.settings.hotkeyFullscreen}</span>
          <input bind:value={settings.hotkeyFullscreen} placeholder="Ctrl+Shift+F" />
        </label>
        <label class="field">
          <span>{$t.settings.hotkeyRecord}</span>
          <input bind:value={settings.hotkeyRecord} placeholder="Ctrl+Shift+R" />
        </label>
        <label class="field">
          <span>{$t.settings.hotkeyMagnifier}</span>
          <input bind:value={settings.hotkeyMagnifier} placeholder="Ctrl+Shift+M" />
        </label>
        <p class="muted small" style="margin:0">{$t.settings.hotkeyHint}</p>
        <label class="field">
          <span>{$t.settings.magnifierZoom}</span>
          <select bind:value={settings.magnifierZoom}>
            <option value={1.5}>1.5x</option>
            <option value={2}>2x</option>
            <option value={2.5}>2.5x</option>
            <option value={3}>3x</option>
            <option value={4}>4x</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.magnifierDiameter}</span>
          <select bind:value={settings.magnifierDiameter}>
            <option value={180}>180px</option>
            <option value={240}>240px</option>
            <option value={320}>320px</option>
            <option value={400}>400px</option>
          </select>
        </label>
        <p class="muted small" style="margin:0">{$t.settings.magnifierHint}</p>
        <label class="field">
          <span>{$t.settings.recordFps}</span>
          <select bind:value={settings.recordFps}>
            <option value={12}>12</option>
            <option value={15}>15</option>
            <option value={24}>24</option>
            <option value={30}>30</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.recordAudio}</span>
          <select bind:value={settings.recordAudio}>
            <option value="system">{$t.home.audioSystem}</option>
            <option value="microphone">{$t.home.audioMicrophone}</option>
            <option value="both">{$t.home.audioBoth}</option>
            <option value="none">{$t.home.audioNone}</option>
          </select>
        </label>
        <p class="muted small" style="margin:0">{$t.settings.recordAudioHint}</p>
        <div class="field">
          <span>{$t.settings.recordCountdown}</span>
          <label class="autostart-row">
            <input type="checkbox" role="switch" bind:checked={settings.recordCountdown} />
          </label>
        </div>
        <label class="field">
          <span>{$t.settings.afterRecord}</span>
          <select bind:value={settings.afterRecord}>
            <option value="preview">{$t.settings.afterRecordPreview}</option>
            <option value="trim">{$t.settings.afterRecordTrim}</option>
            <option value="none">{$t.settings.afterRecordNone}</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.lostBehavior}</span>
          <select bind:value={settings.lostBehavior}>
            <option value="stay">{$t.settings.lostBehaviorStay}</option>
            <option value="hide">{$t.settings.lostBehaviorHide}</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.textOcrFps}</span>
          <input type="number" min="1" max="24" step="1" bind:value={settings.textOcrFps} />
        </label>
        <label class="field">
          <span>{$t.settings.language}</span>
          <select bind:value={settings.language}>
            <option value="zh-TW">繁體中文</option>
            <option value="en">English</option>
          </select>
        </label>
        <div class="field">
          <span>{$t.settings.theme}</span>
          <p class="muted small" style="margin:0">{$t.settings.themeHint}</p>
          <div class="theme-grid" role="radiogroup" aria-label={$t.settings.theme}>
            {#each THEME_SWATCHES as swatch (swatch.id)}
              <button
                type="button"
                class={["theme-card", settings.theme === swatch.id && "active"]}
                role="radio"
                aria-checked={settings.theme === swatch.id}
                title={themeLabel(swatch.id)}
                onclick={() => void setTheme(swatch.id)}
              >
                <span class="theme-preview" style="background:{swatch.bg}">
                  <span class="theme-preview-panel" style="background:{swatch.panel};border-color:{swatch.border}">
                    <span class="theme-preview-line" style="background:{swatch.text}"></span>
                    <span class="theme-preview-line short" style="background:{swatch.text}"></span>
                    <span class="theme-preview-accent" style="background:{swatch.accent}"></span>
                  </span>
                </span>
                <span class="theme-name">{themeLabel(swatch.id)}</span>
              </button>
            {/each}
          </div>
        </div>
        <label class={["field", ffmpegHighlight && "ffmpeg-highlight"]} bind:this={ffmpegFieldEl}>
          <span>{$t.settings.ffmpegPath}</span>
          <input bind:value={settings.ffmpegPath} placeholder="ffmpeg" />
        </label>
        {#if ffmpeg}
          <p class="muted small" style="margin:0">
            ffmpeg: {ffmpeg.found ? `${ffmpeg.path} (${ffmpeg.version ?? ""})` : "✕"}
          </p>
        {/if}
        {#if ffmpeg && !ffmpeg.found && !ffmpegDownloading}
          <p style="margin:0">
            <button type="button" class="ffmpeg-download-link" onclick={() => void downloadFfmpeg()}
              aria-label={$t.settings.ffmpegDownload}>{$t.settings.ffmpegDownload}</button>
            <span class="muted small"> {$t.settings.ffmpegDownloadHint}</span>
          </p>
        {/if}
        {#if ffmpegDownloading && ffmpegProgress}
          <div class="ffmpeg-progress" role="status" aria-label={$t.settings.ffmpegDownload}>
            <span class="small">{ffmpegStageLabel(ffmpegProgress.stage)} {ffmpegProgress.percent}%</span>
            <progress value={ffmpegProgress.percent} max="100"></progress>
          </div>
        {/if}
        <p class="muted small" style="margin:0">{$t.settings.autosaveHint}</p>
      </div>
      <div class="card" style="margin-top:16px">
        <p style="margin:0 0 6px"><img class="about-logo" src={logoUrl} alt="" /><strong>ScreenCutA</strong> · {$t.settings.version} {version}
          <button type="button" class="small" disabled={updateStatus.kind === "checking"}
            onclick={() => void checkForUpdate()} aria-label={$t.settings.checkUpdate}>
            {updateStatus.kind === "checking" ? $t.settings.checkingUpdate : $t.settings.checkUpdate}
          </button>
        </p>
        {#if updateStatus.kind === "upToDate"}
          <p class="muted small" style="margin:0 0 6px" role="status">{$t.settings.upToDate}</p>
        {:else if updateStatus.kind === "available"}
          <p class="small" style="margin:0 0 6px" role="status">
            {fmt($t.settings.updateAvailable, { version: updateStatus.version })}
            <button type="button" class="ffmpeg-download-link" onclick={() => openExternal(updateStatus.kind === "available" ? updateStatus.url : RELEASES_URL)}>
              {$t.settings.openReleases} ↗
            </button>
          </p>
        {:else if updateStatus.kind === "error"}
          <p class="muted small" style="margin:0 0 6px" role="status">
            {$t.settings.checkUpdateFailed}
            <button type="button" class="ffmpeg-download-link" onclick={() => openExternal(RELEASES_URL)}>
              {$t.settings.openReleases} ↗
            </button>
          </p>
        {/if}
        <p class="muted small" style="margin:0;line-height:1.6">{$t.settings.about}</p>
      </div>
    {/if}
  </main>
</div>

{#if windows !== null}
  <div
    class="modal-backdrop"
    role="presentation"
    onclick={() => (windows = null)}
    onkeydown={(e) => {
      if (e.key === "Escape") windows = null;
    }}
  >
    <div
      class="modal card"
      role="dialog"
      aria-modal="true"
      aria-label={$t.home.pickWindow}
      tabindex="-1"
      bind:this={modalEl}
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") windows = null;
      }}
    >
      <h2>{$t.home.pickWindow}</h2>
      {#if windows.length === 0}
        <p class="muted">{$t.home.noWindows}</p>
      {:else}
        <div class="window-list">
          {#each windows as w (w.id)}
            <button class="window-item" onclick={() => doWindowCapture(w)}>
              <AppWindow size={18} />
              <span class="window-title">{w.title}</span>
              <span class="muted small">{w.appName} · {w.width}×{w.height}</span>
            </button>
          {/each}
        </div>
      {/if}
      <div style="text-align:right;margin-top:14px">
        <button onclick={() => (windows = null)} aria-label={$t.home.close}>{$t.home.close}</button>
      </div>
    </div>
  </div>
{/if}

{#if toast}
  <div
    class={["toast", toast.error && "error"]}
    role={toast.error ? "alert" : "status"}
    aria-live={toast.error ? "assertive" : "polite"}
  >
    {toast.msg}
  </div>
{/if}

<style>
  .shell { display: flex; height: 100vh; }
  /* 最左側主選單欄：可折疊（圖示窄條）、可拖拉寬度 148–360，狀態持久化 */
  .sidebar {
    position: relative;
    flex-shrink: 0;
    box-sizing: border-box;
    overflow: hidden;
    background: var(--surface);
    border-right: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    padding: 18px 14px;
    gap: 20px;
  }
  .sidebar.collapsed { padding: 18px 10px; align-items: center; }
  .brand { display: flex; gap: 11px; align-items: center; padding: 2px 6px; min-width: 0; }
  .sidebar.collapsed .brand { flex-direction: column; gap: 10px; padding: 0; }
  .brand-icon {
    width: 38px; height: 38px; flex-shrink: 0;
    border-radius: 10px;
    display: block;
  }
  .about-logo { width: 28px; height: 28px; border-radius: 7px; vertical-align: -8px; margin-right: 8px; }
  .brand-text { flex: 1; min-width: 0; }
  .brand-name, .brand-tagline {
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .brand-name { font-weight: 700; font-size: 17px; letter-spacing: 0.2px; }
  .sidebar-toggle {
    border: none; background: transparent; padding: 4px; border-radius: 6px;
    color: var(--muted); display: inline-flex; cursor: pointer; flex-shrink: 0;
  }
  .sidebar-toggle:hover { background: var(--surface-2); color: var(--text); }
  nav { display: flex; flex-direction: column; gap: 4px; width: 100%; }
  .nav-item {
    border: none;
    background: transparent;
    justify-content: flex-start;
    padding: 10px 12px;
    border-radius: 9px;
    font-size: 14.5px;
    min-width: 0;
  }
  .nav-item :global(svg) { flex-shrink: 0; }
  .nav-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sidebar.collapsed .nav-item { justify-content: center; padding: 10px; }
  .sidebar.collapsed .nav-label { display: none; }
  .nav-item:hover { background: var(--surface-2); }
  .nav-item.active { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .sidebar-foot { margin-top: auto; display: flex; flex-direction: column; gap: 4px; padding: 0 6px; min-width: 0; }
  .sidebar.collapsed .sidebar-foot { align-items: center; padding: 0; }
  .sidebar-foot .ok { color: var(--ok); }
  .foot-line { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* 側欄右邊界拖拉把手（主選單/歷史直列共用） */
  .panel-resizer {
    position: absolute; top: 0; right: -5px; width: 10px; height: 100%;
    cursor: ew-resize; z-index: 5; touch-action: none;
  }
  .panel-resizer:hover { background: var(--accent-soft); }
  /* 主選單 overflow:hidden 會裁掉伸出欄外的半邊把手，改完整落在欄內 */
  .sidebar .panel-resizer { right: 0; }
  .content { flex: 1; overflow-y: auto; padding: 14px 14px; min-width: 0; }
  .keepalive { height: calc(100vh - 28px); min-height: 0; }
  .keepalive.trim-keepalive { height: auto; }
  .keepalive.hidden { display: none; }
  .editor-keepalive { display: flex; flex-direction: row; gap: 8px; }
  .editor-keepalive.hidden { display: none; }
  /* 左側直列歷史縮圖（Ken 要求）：可折疊、可拖拉寬度、只顯示圖片、檔名 tooltip */
  .tab-strip {
    position: relative; display: flex; flex-direction: column; flex-shrink: 0;
    padding: 6px; box-sizing: border-box;
    background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
  }
  .tab-strip.collapsed { padding: 6px 4px; align-items: center; }
  .tab-strip-head { display: flex; justify-content: flex-end; padding-bottom: 4px; }
  .tab-strip.collapsed .tab-strip-head { justify-content: center; padding-bottom: 0; }
  .tab-strip-toggle {
    border: none; background: transparent; padding: 4px; border-radius: 6px;
    color: var(--muted); display: inline-flex; cursor: pointer;
  }
  .tab-strip-toggle:hover { background: var(--surface-2); color: var(--text); }
  .tab-strip-list {
    display: flex; flex-direction: column; gap: 6px; flex: 1; min-height: 0;
    overflow-y: auto; overflow-x: hidden; scrollbar-width: thin;
  }
  .tab-item {
    position: relative; flex-shrink: 0;
    padding: 4px; border-radius: 9px; cursor: pointer;
    border: 1px solid transparent; user-select: none;
    content-visibility: auto; contain-intrinsic-size: auto 62px;
  }
  .tab-item:hover { background: var(--surface-2); }
  .tab-item.active { background: var(--accent-soft); border-color: var(--accent); }
  .tab-item :global(.tab-thumb) {
    width: 100%; aspect-ratio: 16 / 10; height: auto; border-radius: 6px; display: block;
  }
  .tab-close {
    position: absolute; top: 6px; right: 6px;
    border: none; background: var(--surface); padding: 3px; border-radius: 5px;
    color: var(--muted); display: inline-flex; opacity: 0.85;
  }
  .tab-close:hover { background: var(--surface-2); color: var(--danger); opacity: 1; }
  .tab-empty { padding: 8px 6px; line-height: 1.6; }
  .editor-main { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .tab-editor { flex: 1; min-height: 0; }
  .tab-editor.hidden { display: none; }
  .pending-bar { align-items: center; margin-bottom: 18px; }
  h1 { font-size: 20px; margin: 0 0 16px; }
  h2 { font-size: 16px; margin: 0 0 12px; }
  .action-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
    gap: 14px;
  }
  .action-card {
    flex-direction: column;
    align-items: flex-start;
    gap: 7px;
    padding: 22px 20px;
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow);
    text-align: left;
  }
  .action-card:hover:not(:disabled) { border-color: var(--accent); background: var(--surface); }
  .action-card :global(svg) { color: var(--accent); }
  .primary-card { border-color: var(--accent); background: var(--accent-soft); }
  .action-title { font-size: 16px; font-weight: 650; }
  .options-row {
    margin-top: 14px;
    display: flex;
    gap: 26px;
    align-items: center;
    flex-wrap: wrap;
    padding: 14px 18px;
  }
  .options-row label { display: flex; gap: 9px; align-items: center; }
  .rec-bar {
    display: flex;
    align-items: center;
    gap: 12px;
    background: var(--surface);
    border: 1px solid var(--danger);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 12px 16px;
    margin-bottom: 18px;
  }
  .rec-dot {
    width: 12px; height: 12px; border-radius: 50%;
    background: var(--danger);
    animation: pulse 1.2s infinite;
  }
  .rec-dot.paused { animation: none; background: var(--muted); }
  @keyframes pulse { 50% { opacity: 0.35; } }
  .rec-time { font-variant-numeric: tabular-nums; font-weight: 700; font-size: 16px; }
  .spacer { flex: 1; }
  .page-head { display: flex; align-items: center; gap: 10px; }
  .page-head h1 { margin: 0; }
  .empty { text-align: center; padding: 48px 24px; margin-top: 16px; }
  /* 歷史 filter segmented：選中實心 accent 白字，未選描邊 */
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
    background: var(--accent); color: #fff; font-weight: 800; box-shadow: none;
  }
  .ffmpeg-download-link {
    background: none; border: none; padding: 0; cursor: pointer;
    color: #dc2626; font-weight: 700; text-decoration: underline; font-size: 14px;
  }
  .ffmpeg-progress { display: flex; align-items: center; gap: 10px; }
  .ffmpeg-progress progress { flex: 1; height: 14px; }
  .ffmpeg-highlight { outline: 2px solid #dc2626; outline-offset: 4px; border-radius: var(--radius); }
  .history-scroll {
    margin-top: 14px;
    height: calc(100dvh - 250px);
    min-height: 260px;
    overflow-y: auto;
    padding-right: 4px;
    scrollbar-width: thin;
  }
  .history-grid {
    display: grid;
    gap: 14px;
  }
  /* 列高固定 216（卡片 202 + gap 14），與 HISTORY_ROW_H 對齊供虛擬列表計算。 */
  .history-item {
    padding: 8px; display: flex; flex-direction: column; gap: 6px;
    height: 202px; box-sizing: border-box; overflow: hidden;
  }
  .history-item :global(.history-thumb) {
    width: 100%; height: 100px; border-radius: 8px;
  }
  .history-sub { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .history-name { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .history-actions { display: flex; gap: 2px; }
  .history-actions button.has-project { color: var(--accent); box-shadow: inset 0 -3px 0 var(--accent); }
  .settings-form { display: flex; flex-direction: column; gap: 14px; max-width: 640px; }
  .field { display: flex; flex-direction: column; gap: 6px; }
  .field > span:first-child { font-weight: 600; }
  .field-row { display: flex; gap: 8px; }
  .field-row input { flex: 1; }
  .autostart-row { display: flex; gap: 10px; align-items: flex-start; cursor: pointer; }
  .autostart-row input[type="checkbox"] { width: 18px; height: 18px; margin-top: 2px; flex: none; accent-color: var(--accent); cursor: pointer; }
  .modal-backdrop {
    position: fixed; inset: 0;
    background: rgba(10, 12, 18, 0.45);
    display: flex; align-items: center; justify-content: center;
    z-index: 100;
  }
  .modal { width: min(560px, 92vw); max-height: 80vh; overflow-y: auto; }
  .window-list { display: flex; flex-direction: column; gap: 6px; }
  .window-item { justify-content: flex-start; padding: 11px 13px; }
  .window-title { flex: 1; text-align: left; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  /* 主題卡（FileMgrA SettingsDialog 作法） */
  .theme-grid {
    display: grid; grid-template-columns: repeat(auto-fill, minmax(96px, 1fr)); gap: 8px;
  }
  .theme-card {
    flex-direction: column; align-items: stretch; gap: 6px; padding: 8px;
    border-radius: 10px; text-align: center;
  }
  .theme-card.active { border-color: var(--accent); background: var(--accent-soft); }
  .theme-preview {
    display: block; height: 44px; border-radius: 7px; padding: 7px;
    border: 1px solid var(--border);
  }
  .theme-preview-panel {
    display: flex; flex-direction: column; gap: 4px; height: 100%;
    border: 1px solid; border-radius: 5px; padding: 5px 6px;
  }
  .theme-preview-line { display: block; height: 4px; border-radius: 2px; opacity: 0.75; }
  .theme-preview-line.short { width: 62%; }
  .theme-preview-accent { display: block; width: 34%; height: 7px; border-radius: 3px; margin-top: auto; }
  .theme-name { font-size: 12.5px; }
  .theme-card.active .theme-name { color: var(--accent); font-weight: 650; }
</style>
