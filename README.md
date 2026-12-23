# ScreenCutA

[繁體中文](README.zh-TW.md)

Open-source screenshot, annotation and screen-recording tool for **Windows, macOS and Linux**, built with **Tauri 2 + Rust + Svelte 5**.

<!-- TODO: screenshots -->

## Features

- **Screenshot**: region (drag-select overlay with frozen frame, Esc to cancel, live size label), fullscreen, specific window, 3/5/10 s delay, multi-monitor aware (region overlay opens on the monitor under the cursor).
- **Annotation editor**: powered by [Excalidraw](https://github.com/excalidraw/excalidraw) (MIT), embedded offline as a React island inside Svelte. The screenshot is a locked background image; annotate with rectangles, arrows, pen, text, etc. Cover sensitive info with a solid rectangle. Export PNG cropped to the screenshot, copy to clipboard, or save a `.excalidraw` scene file to re-open later.
- **Screen recording**: fullscreen or region, pause/resume, recording indicator + timer, MP4 output (no audio in v0.1). Capture via [xcap](https://github.com/nashaofu/xcap) (DXGI / ScreenCaptureKit / X11+PipeWire), encoding via ffmpeg.
- **Simple trimming**: preview, start/end points, trim to MP4 (fast stream-copy or precise re-encode), export GIF (width/FPS adjustable), grab a frame into the annotation editor.
- **System integration**: tray icon, global hotkeys (default `Ctrl+Shift+A` region, `Ctrl+Shift+F` fullscreen, `Ctrl+Shift+R` record toggle; configurable), after-capture action (editor / clipboard / both / save only), configurable save folders, history with thumbnails.
- **UI**: Traditional Chinese + English, light/dark theme, Lucide icons.

## Why Excalidraw (not draw.io)?

draw.io's embed mode requires self-hosting the whole draw.io web app and is diagram-oriented. Excalidraw ships as an MIT-licensed npm React component (`@excalidraw/excalidraw`) that bundles fully offline (fonts are copied locally at install time, no CDN), and its hand-drawn boxes/arrows/pen are exactly what screenshot annotation needs.

## ffmpeg requirement (licensing)

Recording and trimming use **ffmpeg**, which is **not bundled** with ScreenCutA. ffmpeg is LGPL/GPL-licensed depending on the build; to keep ScreenCutA's MIT distribution clean, users install ffmpeg themselves:

- **Windows**: run `scripts/download-ffmpeg.ps1` — downloads an LGPL build from [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) into `ffmpeg/` next to the project/app. ScreenCutA auto-detects `ffmpeg/` beside the executable, then system `PATH`. LGPL builds lack libx264, so ScreenCutA automatically falls back to libopenh264; if your ffmpeg has libx264 it will be preferred.
- **Linux**: `sudo apt install ffmpeg` (the `.deb` declares it as a dependency), or `scripts/download-ffmpeg.sh`.
- **macOS**: `brew install ffmpeg`.

Screenshot + annotation work without ffmpeg.

## Development

Prerequisites: Node.js 22+, pnpm 10, Rust stable. Linux also needs the Tauri + xcap system libraries (see `.github/workflows/release.yml`).

```bash
pnpm install
pnpm tauri dev        # development
pnpm check            # svelte-check
pnpm build            # frontend only
pnpm tauri build      # release bundles for the current OS
cd src-tauri && cargo test
```

Version is kept in sync across `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`; the settings page reads the runtime version from Tauri.

### Platform notes

- **macOS**: grant Screen Recording permission (System Settings → Privacy & Security) on first capture. Region coordinates use points; Retina scale is handled.
- **Linux**: screenshot/window capture works on X11; Wayland support depends on xcap/portal availability and may be limited.
- **Windows**: capture uses DXGI; HDR displays are captured in SDR.

## License

MIT — see [LICENSE](LICENSE). Third-party: Excalidraw (MIT), xcap (Apache-2.0), Tauri (MIT/Apache-2.0), Lucide (ISC). ffmpeg is a separate user-installed program under its own LGPL/GPL license.
