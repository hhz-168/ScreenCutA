<script lang="ts">
  import { onMount } from "svelte";
  import { t, locale, fmt } from "$lib/i18n";
  import {
    api,
    type Settings,
    type MonitorInfo,
    type WindowInfo,
    type HistoryItem,
    type FfmpegStatus,
    type CaptureResult,
  } from "$lib/api";
  import { listen } from "@tauri-apps/api/event";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { getVersion } from "@tauri-apps/api/app";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
  import Editor from "$lib/components/Editor.svelte";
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
  let version = $state("");
  let toast = $state<{ msg: string; error: boolean } | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  let editorImage = $state<string | null>(null);
  let editorScene = $state<string | null>(null);
  let editorKey = $state(0);
  let trimVideo = $state<string | null>(null);
  let trimKey = $state(0);

  let recording = $state(false);
  let paused = $state(false);
  let elapsed = $state(0);

  const effectiveTheme = $derived.by(() => {
    const th = settings?.theme ?? "system";
    if (th !== "system") return th;
    return typeof window !== "undefined" && window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light";
  });

  function showToast(msg: string, error = false) {
    toast = { msg, error };
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = null), 4500);
  }

  function applySettings(s: Settings) {
    settings = s;
    locale.set(s.language);
    const th =
      s.theme === "system"
        ? window.matchMedia("(prefers-color-scheme: dark)").matches
          ? "dark"
          : "light"
        : s.theme;
    document.documentElement.dataset.theme = th;
  }

  function openInEditor(path: string) {
    editorImage = path;
    editorScene = null;
    editorKey++;
    view = "editor";
  }

  function openSceneInEditor(path: string) {
    editorScene = path;
    editorImage = null;
    editorKey++;
    view = "editor";
  }

  function openInTrim(path: string) {
    trimVideo = path;
    trimKey++;
    view = "trim";
  }

  function handleCaptureDone(result: CaptureResult) {
    const action = settings?.afterCapture ?? "editor";
    if (action === "editor" || action === "both") {
      openInEditor(result.path);
    } else {
      showToast(result.path);
      view = "home";
    }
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

  onMount(() => {
    let cleanup: (() => void) | undefined;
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
    await refreshFfmpeg();
    await refreshHistory();
    const launch = await api.getLaunchTarget().catch(() => null);
    if (launch?.kind === "image") openInEditor(launch.path);
    else if (launch?.kind === "video") openInTrim(launch.path);
    const status = await api.recordingStatus().catch(() => null);
    if (status) {
      recording = status.recording;
      paused = status.paused;
      elapsed = status.elapsedSecs;
    }

    const unlisteners = await Promise.all([
      listen<CaptureResult>("capture-done", (e) => handleCaptureDone(e.payload)),
      listen<{ path: string }>("recording-done", (e) => {
        recording = false;
        paused = false;
        elapsed = 0;
        openInTrim(e.payload.path);
        refreshHistory();
      }),
      listen<{ elapsedSecs: number; paused: boolean }>("recording-tick", (e) => {
        recording = true;
        elapsed = e.payload.elapsedSecs;
        paused = e.payload.paused;
      }),
      listen<string>("capture-error", (e) => showToast(e.payload, true)),
    ]);
    cleanup = () => unlisteners.forEach((u) => u());
    })();
    return () => cleanup?.();
  });

  async function doFullscreen() {
    busy = true;
    try {
      const result = await api.captureFullscreen(selectedMonitor, delaySecs);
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
      await api.startRegionSelect("capture", delaySecs);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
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
      const result = await api.captureWindow(w.id, delaySecs);
      handleCaptureDone(result);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doRecordFullscreen() {
    busy = true;
    try {
      const status = await api.startRecording(selectedMonitor);
      recording = status.recording;
      paused = status.paused;
      elapsed = 0;
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function doRecordRegion() {
    busy = true;
    try {
      await api.startRegionSelect("record", 0);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function togglePause() {
    try {
      const status = paused ? await api.resumeRecording() : await api.pauseRecording();
      paused = status.paused;
    } catch (e) {
      showToast(String(e), true);
    }
  }

  async function stopRecording() {
    busy = true;
    try {
      const path = await api.stopRecording();
      recording = false;
      paused = false;
      elapsed = 0;
      openInTrim(path);
      refreshHistory();
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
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

  async function saveSettings() {
    if (!settings) return;
    busy = true;
    try {
      const saved = await api.saveSettings(settings);
      applySettings(saved);
      await refreshFfmpeg();
      showToast($t.settings.saved);
    } catch (e) {
      showToast(String(e), true);
    } finally {
      busy = false;
    }
  }

  async function browseDir(field: "screenshotDir" | "videoDir") {
    const selected = await openDialog({ directory: true, multiple: false });
    if (typeof selected === "string" && settings) settings[field] = selected;
  }

  async function deleteHistoryItem(item: HistoryItem) {
    if (!confirm(fmt($t.history.confirmDelete, { name: item.name }))) return;
    try {
      await api.deleteFile(item.path);
      await refreshHistory();
    } catch (e) {
      showToast(String(e), true);
    }
  }

  const navItems: { id: View; icon: any; label: () => string }[] = [
    { id: "home", icon: Camera, label: () => $t.nav.home },
    { id: "editor", icon: PenLine, label: () => $t.nav.editor },
    { id: "trim", icon: Scissors, label: () => $t.nav.trim },
    { id: "history", icon: HistoryIcon, label: () => $t.nav.history },
    { id: "settings", icon: SettingsIcon, label: () => $t.nav.settings },
  ];
</script>

<div class="shell">
  <aside class="sidebar">
    <div class="brand">
      <div class="brand-icon"><Crop size={20} /></div>
      <div>
        <div class="brand-name">{$t.appName}</div>
        <div class="muted small">{$t.tagline}</div>
      </div>
    </div>
    <nav>
      {#each navItems as item}
        <button
          class={["nav-item", view === item.id && "active"]}
          onclick={() => {
            view = item.id;
            if (item.id === "history") refreshHistory();
          }}
        >
          <item.icon size={18} />
          {item.label()}
        </button>
      {/each}
    </nav>
    <div class="sidebar-foot muted small">
      {#if ffmpeg}
        <span class={ffmpeg.found ? "ok" : ""}>{ffmpeg.found ? `● ${$t.home.ffmpegOk}` : "● ffmpeg ✕"}</span>
      {/if}
      {#if version}<div>v{version}</div>{/if}
    </div>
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
        <label>
          <Timer size={15} />
          {$t.home.delay}
          <select bind:value={delaySecs}>
            <option value={0}>{$t.home.delayNone}</option>
            <option value={3}>3 {$t.home.seconds}</option>
            <option value={5}>5 {$t.home.seconds}</option>
            <option value={10}>10 {$t.home.seconds}</option>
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
        </div>
      {/if}
      <div class="action-grid">
        <button class="action-card" disabled={busy || recording} onclick={doRecordFullscreen}>
          <Video size={30} />
          <span class="action-title">{$t.home.recordFullscreen}</span>
          <span class="muted small">{$t.home.recordDesc} · {settings?.recordFps ?? 24} FPS</span>
          {#if settings?.hotkeyRecord}<kbd>{settings.hotkeyRecord}</kbd>{/if}
        </button>
        <button class="action-card" disabled={busy || recording} onclick={doRecordRegion}>
          <Crop size={30} />
          <span class="action-title">{$t.home.recordRegion}</span>
          <span class="muted small">{$t.home.recordDesc} · {settings?.recordFps ?? 24} FPS</span>
        </button>
      </div>
    {:else if view === "editor"}
      {#key editorKey}
        <Editor
          imagePath={editorImage}
          scenePath={editorScene}
          theme={effectiveTheme}
          onToast={showToast}
          onOpenImage={openInEditor}
          onOpenScene={openSceneInEditor}
        />
      {/key}
    {:else if view === "trim"}
      {#key trimKey}
        <VideoTrim
          videoPath={trimVideo}
          onToast={showToast}
          onOpenVideo={openInTrim}
          onGrabFrame={openInEditor}
        />
      {/key}
    {:else if view === "history"}
      <div class="page-head">
        <h1>{$t.nav.history}</h1>
        <span class="spacer"></span>
        <button onclick={refreshHistory}><RefreshCw size={15} />{$t.home.refresh}</button>
        {#if settings}
          <button onclick={() => openPath(settings!.screenshotDir)}>
            <FolderOpen size={15} />{$t.history.openFolder}
          </button>
        {/if}
      </div>
      {#if history.length === 0}
        <div class="empty card"><p class="muted">{$t.history.empty}</p></div>
      {:else}
        <div class="history-grid">
          {#each history as item (item.path)}
            <div class="history-item card">
              {#if item.kind === "image" || item.kind === "gif"}
                <img src={convertFileSrc(item.path)} alt={item.name} loading="lazy" />
              {:else if item.kind === "video"}
                <div class="thumb-placeholder"><Video size={36} /></div>
              {:else}
                <div class="thumb-placeholder"><PenLine size={36} /></div>
              {/if}
              <div class="history-meta">
                <div class="history-name" title={item.path}>{item.name}</div>
                <div class="muted small">
                  {new Date(item.modifiedMs).toLocaleString()} · {fmtSize(item.sizeBytes)}
                </div>
              </div>
              <div class="history-actions">
                {#if item.kind === "image" || item.kind === "gif"}
                  <button class="ghost" title={$t.history.edit} onclick={() => openInEditor(item.path)}>
                    <PenLine size={16} />
                  </button>
                  <button
                    class="ghost"
                    title={$t.history.copy}
                    onclick={async () => {
                      try {
                        await api.copyImageFile(item.path);
                        showToast($t.editor.copied);
                      } catch (e) {
                        showToast(String(e), true);
                      }
                    }}
                  >
                    <ClipboardCopy size={16} />
                  </button>
                {:else if item.kind === "video"}
                  <button class="ghost" title={$t.history.trim} onclick={() => openInTrim(item.path)}>
                    <Scissors size={16} />
                  </button>
                {:else}
                  <button class="ghost" title={$t.history.edit} onclick={() => openSceneInEditor(item.path)}>
                    <PenLine size={16} />
                  </button>
                {/if}
                <button class="ghost" title={$t.history.reveal} onclick={() => revealItemInDir(item.path)}>
                  <FolderOpen size={16} />
                </button>
                <button class="ghost" title={$t.history.delete} onclick={() => deleteHistoryItem(item)}>
                  <Trash2 size={16} />
                </button>
              </div>
            </div>
          {/each}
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
        <p class="muted small" style="margin:0">{$t.settings.hotkeyHint}</p>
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
          <span>{$t.settings.language}</span>
          <select bind:value={settings.language}>
            <option value="zh-TW">繁體中文</option>
            <option value="en">English</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.theme}</span>
          <select bind:value={settings.theme}>
            <option value="system">{$t.settings.themeSystem}</option>
            <option value="light">{$t.settings.themeLight}</option>
            <option value="dark">{$t.settings.themeDark}</option>
          </select>
        </label>
        <label class="field">
          <span>{$t.settings.ffmpegPath}</span>
          <input bind:value={settings.ffmpegPath} placeholder="ffmpeg" />
        </label>
        {#if ffmpeg}
          <p class="muted small" style="margin:0">
            ffmpeg: {ffmpeg.found ? `${ffmpeg.path} (${ffmpeg.version ?? ""})` : "✕"}
          </p>
        {/if}
        <div>
          <button class="primary" disabled={busy} onclick={saveSettings}>{$t.settings.save}</button>
        </div>
      </div>
      <div class="card" style="margin-top:16px">
        <p style="margin:0 0 6px"><strong>ScreenCutA</strong> · {$t.settings.version} {version}</p>
        <p class="muted small" style="margin:0;line-height:1.6">{$t.settings.about}</p>
      </div>
    {/if}
  </main>
</div>

{#if windows !== null}
  <div class="modal-backdrop" role="presentation" onclick={() => (windows = null)}>
    <div class="modal card" role="dialog" aria-modal="true" onclick={(e) => e.stopPropagation()}>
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
        <button onclick={() => (windows = null)}>{$t.home.close}</button>
      </div>
    </div>
  </div>
{/if}

{#if toast}
  <div class={["toast", toast.error && "error"]}>{toast.msg}</div>
{/if}

<style>
  .shell { display: flex; height: 100vh; }
  .sidebar {
    width: 216px;
    flex-shrink: 0;
    background: var(--surface);
    border-right: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    padding: 18px 14px;
    gap: 20px;
  }
  .brand { display: flex; gap: 11px; align-items: center; padding: 2px 6px; }
  .brand-icon {
    width: 38px; height: 38px;
    border-radius: 10px;
    background: var(--accent);
    color: #fff;
    display: flex; align-items: center; justify-content: center;
  }
  .brand-name { font-weight: 700; font-size: 17px; letter-spacing: 0.2px; }
  nav { display: flex; flex-direction: column; gap: 4px; }
  .nav-item {
    border: none;
    background: transparent;
    justify-content: flex-start;
    padding: 10px 12px;
    border-radius: 9px;
    font-size: 14.5px;
  }
  .nav-item:hover { background: var(--surface-2); }
  .nav-item.active { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .sidebar-foot { margin-top: auto; display: flex; flex-direction: column; gap: 4px; padding: 0 6px; }
  .sidebar-foot .ok { color: var(--ok); }
  .content { flex: 1; overflow-y: auto; padding: 26px 30px; min-width: 0; }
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
    background: #fef2f2;
    border: 1px solid #fecaca;
    color: #991b1b;
    border-radius: var(--radius);
    padding: 12px 16px;
    margin-bottom: 18px;
  }
  :root[data-theme="dark"] .rec-bar { background: #3a1a1a; border-color: #5b2626; color: #fca5a5; }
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
  .history-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(230px, 1fr));
    gap: 14px;
    margin-top: 16px;
  }
  .history-item { padding: 10px; display: flex; flex-direction: column; gap: 8px; }
  .history-item img {
    width: 100%; height: 130px; object-fit: cover;
    border-radius: 8px; background: var(--surface-2);
  }
  .thumb-placeholder {
    height: 130px; border-radius: 8px;
    background: var(--surface-2); color: var(--muted);
    display: flex; align-items: center; justify-content: center;
  }
  .history-name { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .history-actions { display: flex; gap: 2px; }
  .settings-form { display: flex; flex-direction: column; gap: 14px; max-width: 640px; }
  .field { display: flex; flex-direction: column; gap: 6px; }
  .field > span:first-child { font-weight: 600; }
  .field-row { display: flex; gap: 8px; }
  .field-row input { flex: 1; }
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
</style>
