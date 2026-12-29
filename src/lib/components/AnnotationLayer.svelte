<script lang="ts">
  // 剪輯標註層：疊在影片預覽上，座標 = 影片原始解析度（SVG viewBox 縮放）。
  // 拖曳畫標註、選取移動/縮放（在播放頭時間自動打關鍵幀）、
  // 手動拖移錄軌（recording 時拖著標註跟目標移動，父層取樣成軌道）。
  import {
    makeVideoAnn, geometryAt, upsertKeyframe, annVisibleAt, annDisplayAlpha,
    type VideoAnnotation, type VideoAnnKind, type LostRange, type LostBehavior,
  } from "$lib/video-annotations";
  import { arrowHeadPoints, type Bounds } from "$lib/editor-model";
  import { t } from "$lib/i18n";

  export type AnnTool = "select" | VideoAnnKind;

  let {
    annotations,
    lostRanges = {},
    lostBehavior = "stay",
    current,
    duration,
    videoW,
    videoH,
    tool,
    color,
    strokeWidth,
    fontSize,
    selectedId,
    recording = false,
    previewMode = false,
    viewZoom = 1,
    videoEl = undefined,
    onChange,
    onSelect,
    onTrackDrag,
    onCorrectDrag,
    onEmptyDoubleClick,
    onToolDone,
    onContextMenu,
  }: {
    annotations: VideoAnnotation[];
    /** 跟丟段（annId → 區間）與跟丟行為（stay 停留最後位置/hide 消失） */
    lostRanges?: Record<string, LostRange[]>;
    lostBehavior?: LostBehavior;
    current: number;
    duration: number;
    videoW: number;
    videoH: number;
    tool: AnnTool;
    color: string;
    strokeWidth: number;
    fontSize: number;
    selectedId: string | null;
    recording?: boolean;
    /** 預覽模式：照匯出淡入淡出、無選取框/把手、不攔截指標 */
    previewMode?: boolean;
    /** 影片區縮放倍率：把手維持恆定螢幕大小 */
    viewZoom?: number;
    /** 影片元素：馬賽克即時 pixelize 取樣來源（預覽＝匯出效果） */
    videoEl?: HTMLVideoElement;
    onChange: (anns: VideoAnnotation[], checkpoint: boolean) => void;
    onSelect: (id: string | null) => void;
    /** 錄軌拖移中：即時幾何（父層依播放時間取樣）；null = 放開 */
    onTrackDrag?: (geom: Bounds | null) => void;
    /** 播放中手動拖曳修正結束：修正區間（父層更新跟丟紅段/回饋） */
    onCorrectDrag?: (span: { annId: string; from: number; to: number }) => void;
    /** 空白處雙擊（覆蓋影片點擊播放的替代入口） */
    onEmptyDoubleClick?: () => void;
    /** 新增標註完成（父層切回選取工具；shift=true 連續畫不切） */
    onToolDone?: (shift: boolean) => void;
    /** 右鍵：命中標註 id（空白處 null），父層開 app 選單 */
    onContextMenu?: (e: MouseEvent, annId: string | null) => void;
  } = $props();

  let svgEl = $state<SVGSVGElement | undefined>(undefined);
  let wrapW = $state(0);
  // 馬賽克 canvas 即時取樣：rAF 把影片該區域縮小繪入，CSS pixelated 放大
  // （匯出 pixelize block=16 來源像素，預覽同參數；只繪製不讀像素，無 CORS 問題）
  $effect(() => {
    void videoEl;
    if (!annotations.some((a) => a.kind === "mosaic")) return;
    let raf = 0;
    const draw = () => {
      raf = requestAnimationFrame(draw);
      if (!videoEl || videoEl.readyState < 2) return;
      for (const canvas of document.querySelectorAll<HTMLCanvasElement>("canvas[data-mosaic]")) {
        const ann = annotations.find((a) => a.id === canvas.dataset.mosaic);
        if (!ann) continue;
        const b = boundsOf(ann);
        if (b.width < 2 || b.height < 2) continue;
        const ctx = canvas.getContext("2d");
        if (!ctx) continue;
        ctx.imageSmoothingEnabled = true;
        try {
          ctx.drawImage(videoEl, b.x, b.y, b.width, b.height, 0, 0, canvas.width, canvas.height);
        } catch { /* 影片未就緒 */ }
      }
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  });
  let editingId = $state<string | null>(null);
  let editText = $state("");
  let composing = false;
  // 錄軌/拖曳即時預覽幾何覆寫
  let liveGeom = $state<{ id: string; geom: Bounds } | null>(null);

  // 把手恆定螢幕大小：半徑約 7px、命中半徑約 14px，不隨影片縮放/解析度變大變小。
  // wrapW = SVG 未 transform 的顯示寬；實際螢幕縮放再乘 viewZoom。
  const displayScale = $derived(wrapW > 0 && videoW > 0 ? (wrapW / videoW) * viewZoom : 1);
  const handleR = $derived(7 / Math.max(displayScale, 0.01));
  const handleHitR = $derived(14 / Math.max(displayScale, 0.01));

  function toVideo(e: PointerEvent): { x: number; y: number } {
    const rect = svgEl!.getBoundingClientRect();
    return {
      x: ((e.clientX - rect.left) / rect.width) * videoW,
      y: ((e.clientY - rect.top) / rect.height) * videoH,
    };
  }

  function geomOf(ann: VideoAnnotation): Bounds {
    if (liveGeom && liveGeom.id === ann.id) return liveGeom.geom;
    return geometryAt(ann, current, lostRanges[ann.id], lostBehavior);
  }

  function boundsOf(ann: VideoAnnotation): Bounds {
    const g = geomOf(ann);
    return {
      x: Math.min(g.x, g.x + g.width),
      y: Math.min(g.y, g.y + g.height),
      width: Math.abs(g.width),
      height: Math.abs(g.height),
    };
  }

  function replace(ann: VideoAnnotation, checkpoint = false) {
    onChange(annotations.map((a) => (a.id === ann.id ? ann : a)), checkpoint);
  }

  /** 移動/縮放套用：區間內在播放頭時間打關鍵幀；區間外整體平移。 */
  function applyGeom(ann: VideoAnnotation, geom: Bounds): VideoAnnotation {
    if (current >= ann.start && current <= ann.end) {
      return upsertKeyframe(ann, current, geom);
    }
    const cur = geometryAt(ann, current);
    const dx = geom.x - cur.x;
    const dy = geom.y - cur.y;
    return {
      ...ann,
      x: ann.x + dx, y: ann.y + dy,
      width: geom.width, height: geom.height,
      x2: ann.x2 + dx, y2: ann.y2 + dy,
      points: ann.points.map((p) => ({ x: p.x + dx, y: p.y + dy })),
      keyframes: ann.keyframes.map((k) => ({
        ...k, x: k.x + dx, y: k.y + dy, width: geom.width, height: geom.height,
      })),
    };
  }

  type Drag =
    | { mode: "draw"; ann: VideoAnnotation; startX: number; startY: number; shift: boolean }
    | { mode: "move"; ann: VideoAnnotation; startX: number; startY: number; orig: Bounds; checkpointed: boolean; playing: boolean; fromT: number; lastT: number; lastGeom: Bounds | null }
    | { mode: "resize"; ann: VideoAnnotation; corner: string; orig: Bounds; checkpointed: boolean; playing: boolean; fromT: number; lastT: number; lastGeom: Bounds | null }
    | { mode: "track"; ann: VideoAnnotation; startX: number; startY: number; orig: Bounds };
  let drag = $state.raw<Drag | null>(null);
  /** 畫布游標依工具/拖曳：繪圖類十字、文字/字幕 I-beam、拖移 grabbing、縮放對應方向。 */
  const layerCursor = $derived(
    drag?.mode === "resize"
      ? (drag.corner === "nw" || drag.corner === "se" ? "nwse-resize"
        : drag.corner === "ne" || drag.corner === "sw" ? "nesw-resize"
        : drag.corner === "n" || drag.corner === "s" ? "ns-resize" : "ew-resize")
    : drag?.mode === "move" || drag?.mode === "track" ? "grabbing"
    : tool === "text" || tool === "subtitle" ? "text"
    : tool !== "select" || recording ? "crosshair"
    : "default",
  );

  function nextStepValue(): number {
    const values = annotations.filter((a) => a.kind === "step").map((a) => a.value);
    return values.length ? Math.max(...values) + 1 : 1;
  }

  function startEdit(ann: VideoAnnotation) {
    editingId = ann.id;
    editText = ann.text;
  }

  function commitEdit() {
    if (!editingId) return;
    const ann = annotations.find((a) => a.id === editingId);
    editingId = null;
    if (!ann) return;
    if (!editText.trim()) {
      onChange(annotations.filter((a) => a.id !== ann.id), true);
      onSelect(null);
    } else if (editText !== ann.text) {
      replace({ ...ann, text: editText }, true);
    }
  }

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0) return; // 右鍵交給 contextmenu 選單，不拖曳/繪製
    if (!svgEl || videoW <= 0 || editingId || previewMode) return;
    // 擋預設 focus 行為：否則剛建立並 focus 的文字 textarea 會被 blur，
    // 空字 commit 把新文字/字幕物件立刻刪掉（同截圖編輯器 v0.6.1 修復）
    e.preventDefault();
    const p = toVideo(e);
    const target = e.target as Element;
    const handle = target.closest<HTMLElement>("[data-handle]")?.dataset.handle;
    const hitId = target.closest<HTMLElement>("[data-ann]")?.dataset.ann;
    svgEl.setPointerCapture(e.pointerId);

    if (recording) {
      const ann = annotations.find((a) => a.id === selectedId);
      if (!ann) return;
      drag = { mode: "track", ann, startX: p.x, startY: p.y, orig: geometryAt(ann, current) };
      onTrackDrag?.(drag.orig);
      return;
    }

    if (tool !== "select") {
      const base = { color, strokeWidth, fontSize };
      let ann: VideoAnnotation;
      if (tool === "text") {
        ann = makeVideoAnn("text", current, duration, {
          ...base, x: p.x, y: p.y, width: videoW * 0.4, height: fontSize * 1.6,
          text: $t.trim.annDefaultText,
        });
        onChange([...annotations, ann], true);
        onSelect(ann.id);
        startEdit(ann);
        onToolDone?.(e.shiftKey);
        return;
      }
      if (tool === "subtitle") {
        const h = fontSize * 1.9;
        ann = makeVideoAnn("subtitle", current, duration, {
          ...base, x: videoW * 0.05, y: videoH - h - videoH * 0.04,
          width: videoW * 0.9, height: h, text: $t.trim.annDefaultSubtitle,
        });
        onChange([...annotations, ann], true);
        onSelect(ann.id);
        startEdit(ann);
        onToolDone?.(e.shiftKey);
        return;
      }
      if (tool === "step") {
        const r = Math.max(18, fontSize * 0.75);
        ann = makeVideoAnn("step", current, duration, {
          ...base, x: p.x - r, y: p.y - r, width: r * 2, height: r * 2,
          value: nextStepValue(),
        });
        onChange([...annotations, ann], true);
        onSelect(ann.id);
        onToolDone?.(e.shiftKey);
        return;
      }
      ann = makeVideoAnn(tool, current, duration, {
        ...base, x: p.x, y: p.y, width: 0, height: 0, x2: p.x, y2: p.y,
        points: tool === "pen" ? [{ x: p.x, y: p.y }] : [],
      });
      drag = { mode: "draw", ann, startX: p.x, startY: p.y, shift: e.shiftKey };
      onChange([...annotations, ann], true);
      onSelect(ann.id);
      return;
    }

    // select 工具拖曳：暫停時打固定時間關鍵幀；播放中（尤其 0.1x）邊播邊修——
    // 不暫停，拖曳取樣打幀覆蓋跟隨軌道（跟丟段手動修正）。
    const playingNow = !!videoEl && !videoEl.paused;
    const nowT = videoEl?.currentTime ?? current;
    if (handle && selectedId) {
      const ann = annotations.find((a) => a.id === selectedId);
      if (ann) {
        drag = { mode: "resize", ann, corner: handle, orig: geometryAt(ann, nowT), checkpointed: false, playing: playingNow, fromT: nowT, lastT: -1, lastGeom: null };
        return;
      }
    }
    if (hitId) {
      const ann = annotations.find((a) => a.id === hitId);
      if (ann) {
        onSelect(ann.id);
        drag = { mode: "move", ann, startX: p.x, startY: p.y, orig: geometryAt(ann, nowT), checkpointed: false, playing: playingNow, fromT: nowT, lastT: -1, lastGeom: null };
        return;
      }
    }
    onSelect(null);
  }

  /** 播放中拖曳修正：標註跟手（liveGeom），依影片時間取樣打幀覆蓋軌道。 */
  function applyPlayingGeom(ann: VideoAnnotation, geom: Bounds) {
    if (!drag || (drag.mode !== "move" && drag.mode !== "resize")) return;
    drag.lastGeom = geom;
    liveGeom = { id: ann.id, geom };
    const t = videoEl?.currentTime ?? current;
    if (Math.abs(t - drag.lastT) >= 0.04) {
      drag.lastT = t;
      replace(upsertKeyframe(ann, t, geom));
    }
  }

  function onPointerMove(e: PointerEvent) {
    if (!drag || !svgEl) return;
    const p = toVideo(e);
    const ann = annotations.find((a) => a.id === drag!.ann.id) ?? drag.ann;
    if (drag.mode === "draw") {
      const dx = p.x - drag.startX;
      const dy = p.y - drag.startY;
      let next: VideoAnnotation;
      if (ann.kind === "pen") {
        const points = [...ann.points, { x: p.x, y: p.y }];
        const xs = points.map((q) => q.x);
        const ys = points.map((q) => q.y);
        next = {
          ...ann, points,
          x: Math.min(...xs), y: Math.min(...ys),
          width: Math.max(...xs) - Math.min(...xs),
          height: Math.max(...ys) - Math.min(...ys),
        };
        next.keyframes = [{ t: next.start, x: next.x, y: next.y, width: next.width, height: next.height }];
      } else if (ann.kind === "arrow") {
        next = { ...ann, width: dx, height: dy, x2: p.x, y2: p.y };
        next.keyframes = [{ t: next.start, x: next.x, y: next.y, width: dx, height: dy }];
      } else {
        next = {
          ...ann,
          x: Math.min(drag.startX, p.x), y: Math.min(drag.startY, p.y),
          width: Math.abs(dx), height: Math.abs(dy),
        };
        next.keyframes = [{ t: next.start, x: next.x, y: next.y, width: next.width, height: next.height }];
      }
      replace(next);
    } else if (drag.mode === "move") {
      if (!drag.checkpointed) {
        onChange(annotations, true);
        drag.checkpointed = true;
      }
      const geom = {
        ...drag.orig,
        x: drag.orig.x + (p.x - drag.startX),
        y: drag.orig.y + (p.y - drag.startY),
      };
      if (drag.playing) applyPlayingGeom(ann, geom);
      else replace(applyGeom(ann, geom));
    } else if (drag.mode === "resize") {
      if (!drag.checkpointed) {
        onChange(annotations, true);
        drag.checkpointed = true;
      }
      const o = drag.orig;
      const x1 = Math.min(o.x, o.x + o.width);
      const y1 = Math.min(o.y, o.y + o.height);
      const x2 = Math.max(o.x, o.x + o.width);
      const y2 = Math.max(o.y, o.y + o.height);
      let nx1 = x1, ny1 = y1, nx2 = x2, ny2 = y2;
      if (drag.corner.includes("w")) nx1 = Math.min(p.x, x2 - 4);
      if (drag.corner.includes("e")) nx2 = Math.max(p.x, x1 + 4);
      if (drag.corner.includes("n")) ny1 = Math.min(p.y, y2 - 4);
      if (drag.corner.includes("s")) ny2 = Math.max(p.y, y1 + 4);
      // arrow 保留方向：原點在起點側
      const geom: Bounds = ann.kind === "arrow"
        ? {
            x: o.width >= 0 ? nx1 : nx2, y: o.height >= 0 ? ny1 : ny2,
            width: (o.width >= 0 ? 1 : -1) * (nx2 - nx1),
            height: (o.height >= 0 ? 1 : -1) * (ny2 - ny1),
          }
        : { x: nx1, y: ny1, width: nx2 - nx1, height: ny2 - ny1 };
      if (drag.playing) applyPlayingGeom(ann, geom);
      else replace(applyGeom(ann, geom));
    } else if (drag.mode === "track") {
      const geom = {
        ...drag.orig,
        x: drag.orig.x + (p.x - drag.startX),
        y: drag.orig.y + (p.y - drag.startY),
      };
      liveGeom = { id: ann.id, geom };
      onTrackDrag?.(geom);
    }
  }

  function onPointerUp() {
    if (!drag) return;
    if (drag.mode === "draw") {
      const ann = annotations.find((a) => a.id === drag!.ann.id);
      // 太小的框視為誤點，移除
      if (ann && ann.kind !== "pen" && Math.abs(ann.width) < 6 && Math.abs(ann.height) < 6) {
        onChange(annotations.filter((a) => a.id !== ann.id), false);
        onSelect(null);
      } else if (ann) {
        onToolDone?.(drag.shift);
      }
    }
    if (drag.mode === "track") {
      liveGeom = null;
      onTrackDrag?.(null);
    }
    if ((drag.mode === "move" || drag.mode === "resize") && drag.playing && drag.lastGeom) {
      const ann = annotations.find((a) => a.id === drag!.ann.id) ?? drag.ann;
      const t = videoEl?.currentTime ?? current;
      replace(upsertKeyframe(ann, t, drag.lastGeom));
      liveGeom = null;
      onCorrectDrag?.({ annId: ann.id, from: drag.fromT, to: t });
    }
    drag = null;
  }

  function onDblClick(e: MouseEvent) {
    if (previewMode) return;
    e.preventDefault();
    const hitId = (e.target as Element).closest<HTMLElement>("[data-ann]")?.dataset.ann;
    const ann = annotations.find((a) => a.id === hitId);
    if (ann && (ann.kind === "text" || ann.kind === "subtitle")) {
      onSelect(ann.id);
      startEdit(ann);
    } else if (!ann) {
      onEmptyDoubleClick?.();
    }
  }

  // 標註只在區間內且非跟丟段顯示（播放/暫停/選取皆然，無殘影）；
  // 跟丟段直接消失，軌道留缺口，使用者自己再加標註補。
  const visible = $derived(
    annotations.filter((a) => annVisibleAt(a, current, lostRanges[a.id], lostBehavior)),
  );
  const editingAnn = $derived(annotations.find((a) => a.id === editingId) ?? null);
</script>

<div class="ann-layer-wrap" bind:clientWidth={wrapW}>
  <!-- 馬賽克/模糊真效果層（在 SVG 下、影片上；預覽＝匯出） -->
  {#each visible.filter((a) => a.kind === "mosaic" || a.kind === "blur") as ann (ann.id)}
    {@const b = boundsOf(ann)}
    {@const alpha = annDisplayAlpha(ann, current, previewMode, duration)}
    {#if ann.kind === "blur"}
      <div
        class="mask-fx"
        style="left:{(b.x / videoW) * 100}%;top:{(b.y / videoH) * 100}%;width:{(b.width / videoW) * 100}%;height:{(b.height / videoH) * 100}%;opacity:{ann.opacity * alpha};backdrop-filter:blur({Math.max(2, 20 * (wrapW / Math.max(1, videoW)))}px);-webkit-backdrop-filter:blur({Math.max(2, 20 * (wrapW / Math.max(1, videoW)))}px)"
      ></div>
    {:else}
      <canvas
        class="mask-fx mosaic-fx"
        data-mosaic={ann.id}
        width={Math.max(1, Math.round(b.width / 16))}
        height={Math.max(1, Math.round(b.height / 16))}
        style="left:{(b.x / videoW) * 100}%;top:{(b.y / videoH) * 100}%;width:{(b.width / videoW) * 100}%;height:{(b.height / videoH) * 100}%;opacity:{ann.opacity * alpha}"
      ></canvas>
    {/if}
  {/each}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <svg
    bind:this={svgEl}
    bind:clientWidth={wrapW}
    class="ann-layer"
    style="cursor:{layerCursor}"
    class:drawing={tool !== "select" || recording}
    class:preview={previewMode}
    class:selecting={tool === "select" && !previewMode}
    class:dragging={drag?.mode === "move" || drag?.mode === "track"}
    viewBox="0 0 {videoW} {videoH}"
    preserveAspectRatio="none"
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={onPointerUp}
    onpointercancel={onPointerUp}
    ondblclick={onDblClick}
    oncontextmenu={(e) => {
      e.preventDefault();
      e.stopPropagation();
      const hitId = (e.target as Element).closest<HTMLElement>("[data-ann]")?.dataset.ann;
      onContextMenu?.(e, hitId ?? null);
    }}
  >
    {#each visible as ann (ann.id)}
      {@const g = geomOf(ann)}
      {@const b = boundsOf(ann)}
      {@const alpha = annDisplayAlpha(ann, current, previewMode, duration)}
      <g opacity={ann.opacity * alpha} data-ann={ann.id}>
        {#if ann.kind === "rect"}
          <rect x={b.x} y={b.y} width={b.width} height={b.height} fill="none"
            stroke={ann.color} stroke-width={ann.strokeWidth} />
        {:else if ann.kind === "arrow"}
          {@const sx = ann.width !== 0 ? g.width / ann.width : 1}
          {@const sy = ann.height !== 0 ? g.height / ann.height : 1}
          {@const ex = g.x + (ann.x2 - ann.x) * sx}
          {@const ey = g.y + (ann.y2 - ann.y) * sy}
          {@const head = arrowHeadPoints({
            id: ann.id, kind: "arrow", color: ann.color, strokeWidth: ann.strokeWidth,
            opacity: 1, visible: true, locked: false, x1: g.x, y1: g.y, x2: ex, y2: ey,
          })}
          <line x1={g.x} y1={g.y} x2={ex} y2={ey} stroke={ann.color}
            stroke-width={ann.strokeWidth} stroke-linecap="round" />
          <polygon points={head.map((q) => `${q.x},${q.y}`).join(" ")} fill={ann.color} />
        {:else if ann.kind === "pen"}
          {@const dx = g.x - ann.x}
          {@const dy = g.y - ann.y}
          <polyline
            points={ann.points.map((q) => `${q.x + dx},${q.y + dy}`).join(" ")}
            fill="none" stroke={ann.color} stroke-width={ann.strokeWidth}
            stroke-linecap="round" stroke-linejoin="round" />
        {:else if ann.kind === "text"}
          {#each ann.text.split("\n") as line, i (i)}
            <text x={g.x + 4} y={g.y + ann.fontSize + i * ann.fontSize * 1.25}
              font-size={ann.fontSize} font-weight="700" fill={ann.color}
              stroke="#ffffff" stroke-width={Math.max(2, ann.fontSize / 8)}
              paint-order="stroke" stroke-linejoin="round">{line}</text>
          {/each}
        {:else if ann.kind === "step"}
          <circle cx={g.x + g.width / 2} cy={g.y + g.height / 2}
            r={Math.max(8, Math.min(Math.abs(g.width), Math.abs(g.height)) / 2)}
            fill={ann.color} stroke="#ffffff" stroke-width={Math.max(2, handleR / 2)} />
          <text x={g.x + g.width / 2} y={g.y + g.height / 2} text-anchor="middle"
            dominant-baseline="central" font-size={ann.fontSize} font-weight="800"
            fill="#ffffff">{ann.value}</text>
        {:else if ann.kind === "spotlight"}
          <path
            d="M0 0H{videoW}V{videoH}H0Z M{b.x} {b.y}h{b.width}v{b.height}h{-b.width}Z"
            fill="rgba(0,0,0,0.55)" fill-rule="evenodd" />
          <rect x={b.x} y={b.y} width={b.width} height={b.height} fill="none"
            stroke={ann.color} stroke-width={ann.strokeWidth} />
        {:else if ann.kind === "subtitle"}
          <rect x={b.x} y={b.y} width={b.width} height={b.height}
            rx={Math.min(16, b.height / 4)} fill="rgba(0,0,0,0.65)" />
          {#each ann.text.split("\n") as line, i (i)}
            <text x={b.x + b.width / 2}
              y={b.y + b.height / 2 + (i - (ann.text.split("\n").length - 1) / 2) * ann.fontSize * 1.3}
              text-anchor="middle" dominant-baseline="central"
              font-size={ann.fontSize} font-weight="700" fill="#ffffff">{line}</text>
          {/each}
        {:else if ann.kind === "mosaic" || ann.kind === "blur"}
          <!-- 真效果在 HTML 層（canvas pixelize / backdrop blur）；SVG 只留編輯輔助 -->
          {#if !previewMode}
            <rect x={b.x} y={b.y} width={b.width} height={b.height} fill="none"
              stroke={ann.color} stroke-width={Math.max(2, ann.strokeWidth / 2)}
              stroke-dasharray="10 6" />
            <text x={b.x + b.width / 2} y={b.y + b.height / 2} text-anchor="middle"
              dominant-baseline="central"
              font-size={Math.max(14, Math.min(32, b.height / 3))}
              font-weight="700" fill="#ffffff"
              stroke="rgba(0,0,0,0.55)" stroke-width="3" paint-order="stroke"
            >{ann.kind === "mosaic" ? "MOSAIC" : "BLUR"}</text>
          {/if}
        {/if}
        <!-- hit area -->
        <rect x={b.x} y={b.y} width={Math.max(b.width, 8)} height={Math.max(b.height, 8)}
          fill="transparent" stroke="none" />
      </g>
      {#if ann.id === selectedId && !previewMode}
        <g class="selection">
          <rect x={b.x} y={b.y} width={b.width} height={b.height} fill="none"
            stroke="#ffffff" stroke-width={Math.max(1.5, handleR / 4)} stroke-dasharray="8 5" />
          {#each [
            ["nw", b.x, b.y], ["n", b.x + b.width / 2, b.y], ["ne", b.x + b.width, b.y],
            ["e", b.x + b.width, b.y + b.height / 2], ["se", b.x + b.width, b.y + b.height],
            ["s", b.x + b.width / 2, b.y + b.height], ["sw", b.x, b.y + b.height],
            ["w", b.x, b.y + b.height / 2],
          ] as [corner, hx, hy] (corner)}
            <circle cx={hx} cy={hy} r={handleHitR} fill="transparent" stroke="none"
              data-handle={corner} class="handle-hit handle-{corner}" />
            <circle cx={hx} cy={hy} r={handleR} fill="#ffffff" stroke="#333"
              stroke-width={Math.max(1, handleR / 6)} data-handle={corner}
              class="handle handle-{corner}" pointer-events="none" />
          {/each}
        </g>
      {/if}
    {/each}
  </svg>
  {#if editingAnn}
    {@const b = boundsOf(editingAnn)}
    <textarea
      class="ann-text-edit"
      style="left:{(b.x / videoW) * 100}%;top:{(b.y / videoH) * 100}%;width:{Math.max(20, (b.width / videoW) * 100)}%;font-size:{Math.max(14, (editingAnn.fontSize / videoH) * 400)}px"
      bind:value={editText}
      rows="2"
      placeholder={$t.trim.annTextPlaceholder}
      onblur={commitEdit}
      oncompositionstart={() => (composing = true)}
      oncompositionend={() => (composing = false)}
      onkeydown={(e) => {
        // IME 組字中的 Enter 是選字，不是送出
        if (e.key === "Enter" && !e.shiftKey && !e.isComposing && !composing) {
          e.preventDefault(); commitEdit();
        }
        if (e.key === "Escape" && !e.isComposing && !composing) { editingId = null; }
        e.stopPropagation();
      }}
      {@attach (node) => {
        node.focus();
        const end = node.value.length;
        node.setSelectionRange(end, end);
      }}
    ></textarea>
  {/if}
</div>

<style>
  .ann-layer-wrap { position: absolute; inset: 0; }
  .mask-fx { position: absolute; pointer-events: none; }
  .mosaic-fx { image-rendering: pixelated; }
  .ann-layer {
    position: absolute; inset: 0; width: 100%; height: 100%;
    touch-action: none;
  }
  .ann-layer.drawing { cursor: crosshair; }
  .ann-layer.preview { pointer-events: none; }
  .ann-layer.selecting [data-ann] { cursor: move; }
  .ann-layer.dragging, .ann-layer.dragging * { cursor: grabbing !important; }
  .ann-layer .handle-hit { pointer-events: all; }
  .ann-layer .handle-nw, .ann-layer .handle-se { cursor: nwse-resize; }
  .ann-layer .handle-ne, .ann-layer .handle-sw { cursor: nesw-resize; }
  .ann-layer .handle-n, .ann-layer .handle-s { cursor: ns-resize; }
  .ann-layer .handle-e, .ann-layer .handle-w { cursor: ew-resize; }
  .ann-text-edit {
    position: absolute; z-index: 5; resize: none;
    background: rgba(0, 0, 0, 0.7); color: #fff;
    border: 1px solid var(--accent); border-radius: 6px; padding: 4px 8px;
  }
</style>
