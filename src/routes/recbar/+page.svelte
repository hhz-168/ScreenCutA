<script lang="ts">
  import { onMount } from "svelte";
  import { api, type RecordSessionInfo } from "$lib/api";
  import { listen } from "@tauri-apps/api/event";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { save as saveDialog } from "@tauri-apps/plugin-dialog";
  import { t, locale, fmt, normalizeLocale } from "$lib/i18n";
  import {
    Circle, Square, Pause, Play, X, Mic, Volume2, VolumeX,
    ClipboardCopy, Scissors, Trash2, FolderInput, Check,
  } from "@lucide/svelte";

  let session = $state<RecordSessionInfo | null>(null);
  let countdown = $state(0);
  let busy = $state(false);
  let message = $state("");
  let error = $state("");
  let renameText = $state("");
  let lastPreviewPath = "";

  const levelPct = $derived(Math.round(Math.min(1, session?.audioLevel ?? 0) * 100));
  const elapsedText = $derived.by(() => {
    const s = Math.floor(session?.elapsedSecs ?? 0);
    return `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
  });
  const fileName = $derived(
    (session?.previewPath ?? "").split(/[\\/]/).pop() ?? "",
  );

  function applySession(s: RecordSessionInfo | null) {
    session = s;
    if (s) {
      locale.set(normalizeLocale(s.language));
      if (s.phase === "preview" && s.previewPath && s.previewPath !== lastPreviewPath) {
        lastPreviewPath = s.previewPath;
        renameText = fileName.replace(/\.mp4$/i, "");
      }
    }
  }

  onMount(() => {
    let disposed = false;
    const unlisteners: (() => void)[] = [];
    api.getRecordSession().then(applySession).catch(() => {});
    // 輪詢音量表與計時（120ms），事件負責狀態切換
    const poll = setInterval(() => {
      api.getRecordSession().then((s) => {
        if (!disposed && s) applySession(s);
      }).catch(() => {});
    }, 120);
    listen<RecordSessionInfo>("record-session", (e) => applySession(e.payload))
      .then((un) => unlisteners.push(un));
    listen("record-begin-request", () => void startFlow())
      .then((un) => unlisteners.push(un));
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && session?.phase === "standby") void cancel();
      if (e.key === "Enter" && session?.phase === "standby" && countdown === 0) {
        const tag = (e.target as HTMLElement | null)?.tagName;
        if (tag !== "INPUT" && tag !== "SELECT") void startFlow();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      disposed = true;
      clearInterval(poll);
      unlisteners.forEach((u) => u());
      window.removeEventListener("keydown", onKey);
    };
  });

  async function startFlow() {
    if (!session || session.phase !== "standby" || busy || countdown > 0) return;
    error = "";
    if (session.countdown) {
      for (let n = 3; n >= 1; n--) {
        countdown = n;
        await new Promise((r) => setTimeout(r, 800));
        if (!session || session.phase !== "standby") {
          countdown = 0;
          return;
        }
      }
      countdown = 0;
    }
    busy = true;
    try {
      applySession(await api.recordSessionBegin());
    } catch (e) {
      error = fmt($t.recbar.failed, { error: String(e) });
    } finally {
      busy = false;
    }
  }

  async function cancel() {
    countdown = 0;
    try {
      await api.recordSessionCancel();
    } catch (e) {
      error = String(e);
    }
  }

  async function togglePause() {
    if (!session) return;
    busy = true;
    try {
      if (session.paused) await api.resumeRecording();
      else await api.pauseRecording();
      applySession(await api.getRecordSession());
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function stop() {
    busy = true;
    error = "";
    try {
      await api.stopRecording();
      applySession(await api.getRecordSession());
    } catch (e) {
      error = fmt($t.recbar.failed, { error: String(e) });
    } finally {
      busy = false;
    }
  }

  async function updateAudio(mode: string) {
    if (!session) return;
    try {
      applySession(await api.recordSessionUpdate(mode, session.fps));
    } catch (e) {
      error = String(e);
    }
  }

  async function updateFps(fps: number) {
    if (!session) return;
    try {
      applySession(await api.recordSessionUpdate(session.audioMode, fps));
    } catch (e) {
      error = String(e);
    }
  }

  async function rename() {
    busy = true;
    error = "";
    try {
      const path = await api.recordPreviewRename(renameText);
      message = fmt($t.recbar.savedTo, { path });
      applySession(await api.getRecordSession());
    } catch (e) {
      error = fmt($t.recbar.failed, { error: String(e) });
    } finally {
      busy = false;
    }
  }

  async function saveAs() {
    busy = true;
    error = "";
    try {
      const dest = await saveDialog({
        defaultPath: fileName,
        filters: [{ name: "MP4", extensions: ["mp4"] }],
      });
      if (!dest) return;
      const path = await api.recordPreviewSaveAs(dest);
      message = fmt($t.recbar.savedTo, { path });
      applySession(await api.getRecordSession());
    } catch (e) {
      error = fmt($t.recbar.failed, { error: String(e) });
    } finally {
      busy = false;
    }
  }

  async function copyFile() {
    error = "";
    try {
      await api.recordPreviewCopyFile();
      message = $t.recbar.copied;
    } catch (e) {
      error = fmt($t.recbar.failed, { error: String(e) });
    }
  }
</script>

{#if session}
  <div class="bar" data-tauri-drag-region>
    {#if session.phase === "preview"}
      <div class="preview">
        <div class="preview-head" data-tauri-drag-region>
          <strong>{$t.recbar.previewTitle}</strong>
          <span class="file" title={session.previewPath ?? ""}>{fileName}</span>
          <span class="spacer"></span>
          <button class="icon" title={$t.recbar.close} onclick={() => void api.recordPreviewClose()}>
            <X size={16} />
          </button>
        </div>
        {#if session.previewPath}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={convertFileSrc(session.previewPath)} controls playsinline></video>
        {/if}
        <div class="rename-row">
          <input bind:value={renameText} aria-label={$t.recbar.rename} />
          <span class="ext">.mp4</span>
          <button disabled={busy} onclick={rename}><Check size={15} />{$t.recbar.rename}</button>
        </div>
        <div class="actions">
          <button disabled={busy} onclick={saveAs}><FolderInput size={15} />{$t.recbar.saveAs}</button>
          <button disabled={busy} onclick={copyFile}><ClipboardCopy size={15} />{$t.recbar.copyFile}</button>
          <button class="primary" disabled={busy} onclick={() => void api.recordPreviewOpenTrim()}>
            <Scissors size={15} />{$t.recbar.openTrim}
          </button>
          <button class="danger" disabled={busy} onclick={() => void api.recordPreviewDelete()}>
            <Trash2 size={15} />{$t.recbar.delete}
          </button>
        </div>
        {#if message}<div class="msg">{message}</div>{/if}
        {#if error}<div class="msg err">{error}</div>{/if}
      </div>
    {:else}
      <div class="row">
        {#if countdown > 0}
          <span class="countdown">{countdown}</span>
        {:else if session.phase === "recording" || session.phase === "starting"}
          <span class={["rec-dot", session.paused && "paused"]}></span>
          <strong>{session.paused ? $t.recbar.paused : $t.recbar.recording}</strong>
          <span class="time">{elapsedText}</span>
        {:else}
          <strong>{$t.recbar.standby}</strong>
          <span class="muted">{session.region ? $t.recbar.region : $t.recbar.fullscreen}</span>
        {/if}

        {#if session.phase === "standby"}
          <label class="field" title={$t.recbar.audio}>
            {#if session.audioMode === "none"}<VolumeX size={15} />
            {:else if session.audioMode === "microphone"}<Mic size={15} />
            {:else}<Volume2 size={15} />{/if}
            <select
              value={session.audioMode}
              onchange={(e) => void updateAudio(e.currentTarget.value)}
            >
              <option value="system">{$t.home.audioSystem}</option>
              <option value="microphone">{$t.home.audioMicrophone}</option>
              <option value="both">{$t.home.audioBoth}</option>
              <option value="none">{$t.home.audioNone}</option>
            </select>
          </label>
          <select
            class="fps"
            value={session.fps}
            aria-label="FPS"
            onchange={(e) => void updateFps(Number(e.currentTarget.value))}
          >
            <option value={12}>12 FPS</option>
            <option value={15}>15 FPS</option>
            <option value={24}>24 FPS</option>
            <option value={30}>30 FPS</option>
            <option value={60}>60 FPS</option>
          </select>
        {/if}

        <div class="meter" title={$t.recbar.level} aria-label={$t.recbar.level}>
          <div class="meter-fill" style="width:{levelPct}%"></div>
        </div>

        <span class="spacer"></span>

        {#if session.phase === "standby"}
          <button class="primary" disabled={busy || countdown > 0} onclick={startFlow}>
            <Circle size={15} />{$t.recbar.start}
          </button>
          <button disabled={busy} onclick={cancel}><X size={15} />{$t.recbar.cancel}</button>
        {:else}
          <button disabled={busy} onclick={togglePause}>
            {#if session.paused}<Play size={15} />{$t.recbar.resume}
            {:else}<Pause size={15} />{$t.recbar.pause}{/if}
          </button>
          <button class="danger" disabled={busy} onclick={stop}>
            <Square size={15} />{$t.recbar.stop}
          </button>
        {/if}
      </div>
      {#if error}<div class="msg err">{error}</div>{/if}
    {/if}
  </div>
{/if}

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent !important;
    overflow: hidden;
    font-family: "Segoe UI", "Microsoft JhengHei", system-ui, sans-serif;
  }
  .bar {
    margin: 4px;
    background: rgba(24, 27, 34, 0.94);
    color: #eef1f6;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 16px;
    box-shadow: 0 10px 32px rgba(0, 0, 0, 0.45);
    padding: 10px 14px;
    box-sizing: border-box;
    user-select: none;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 40px;
  }
  .spacer {
    flex: 1;
  }
  .muted {
    color: #9aa5b5;
    font-size: 13px;
  }
  .time {
    font-variant-numeric: tabular-nums;
    font-weight: 700;
    font-size: 17px;
  }
  .countdown {
    font-size: 30px;
    font-weight: 800;
    color: #ff6b64;
    min-width: 36px;
    text-align: center;
  }
  .rec-dot {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #e53935;
    animation: blink 1.2s ease-in-out infinite;
  }
  .rec-dot.paused {
    animation: none;
    background: #9aa5b5;
  }
  @keyframes blink {
    50% {
      opacity: 0.35;
    }
  }
  .field {
    display: flex;
    align-items: center;
    gap: 5px;
    color: #c6cedb;
  }
  select,
  input {
    background: #262b35;
    color: #eef1f6;
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 8px;
    padding: 5px 7px;
    font-size: 13px;
  }
  .meter {
    width: 74px;
    height: 8px;
    background: #262b35;
    border-radius: 99px;
    overflow: hidden;
  }
  .meter-fill {
    height: 100%;
    background: linear-gradient(90deg, #37c978, #f5c542 75%, #e53935);
    transition: width 90ms linear;
  }
  button {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    background: #2c323e;
    color: #eef1f6;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 9px;
    padding: 7px 12px;
    font-size: 13px;
    cursor: pointer;
    white-space: nowrap;
  }
  button:hover:not(:disabled) {
    background: #39404e;
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  button.primary {
    background: #d13b3b;
    border-color: #d13b3b;
    font-weight: 700;
  }
  button.primary:hover:not(:disabled) {
    background: #e04a4a;
  }
  button.danger {
    background: #d13b3b;
    border-color: #d13b3b;
    font-weight: 700;
  }
  button.icon {
    padding: 5px;
  }
  .preview {
    display: flex;
    flex-direction: column;
    gap: 9px;
  }
  .preview-head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .file {
    color: #9aa5b5;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 330px;
  }
  video {
    width: 100%;
    height: 248px;
    background: #000;
    border-radius: 10px;
    object-fit: contain;
  }
  .rename-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .rename-row input {
    flex: 1;
  }
  .ext {
    color: #9aa5b5;
    font-size: 13px;
  }
  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .msg {
    font-size: 12px;
    color: #8fd6a8;
    word-break: break-all;
  }
  .msg.err {
    color: #ff9d97;
  }
</style>
