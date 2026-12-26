# ScreenCutA

[繁體中文](README.zh-TW.md)

Open-source screenshot, annotation and screen-recording tool for **Windows, macOS and Linux**, built with **Tauri 2 + Rust + Svelte 5**.

<!-- TODO: screenshots -->

## Features

- **Screenshot**: region (drag-select overlay with frozen frame, Esc to cancel, live size label), fullscreen, specific window, 3/5/10 s delay, multi-monitor aware (region overlay opens on the monitor under the cursor).
- **Annotation editor**: built-in SVG object editor written for ScreenCutA (no third-party editor). MinorTool-style left tool rail — select, rectangle / filled rectangle (cover), ellipse / filled ellipse, text (outlined or torn-paper sticky-note style, double-click / right-click to edit live), arrow, step numbers (with the step tool active, clicking an existing step number drags it instead of stacking a new one, and the tool stays active; a single Number parameter in the property bar sets the next number to place (independent per tab, never carried across tabs), duplicate numbers are allowed, and editing the same parameter with a step selected renumbers it, and copied/pasted groups keep their original numbers), pen, mosaic, smooth curve, and flowchart-style elbow connector (drag the middle segment to adjust the bend; arrowheads toggleable). Pick a tool and drag to draw; shapes are auto-selected for move/resize, with a bottom property bar (color/stroke/font size/opacity; every tool remembers its own defaults across restarts, with set-as-default and reset), undo/redo, copy/paste/duplicate, multi-select, right-click context menu, zoom/pan, and scrollbars with mouse-wheel scrolling (Shift+wheel horizontal, Ctrl+wheel zoom, PageUp/PageDown/Home/End; scrollbars hide when everything fits). Ctrl/Shift multi-select then right-click **Merge into group** (Ctrl+G; the Ctrl+Shift+G ungroup shortcut remains): creating a group layer whose frame and top-left tab are always shown (faint when unselected): members move relative to the group layer and are locked by default once grouped (lock only blocks individual moving — colors, stroke, other styles and text content stay editable; locked members still move with the group, and ungrouping unlocks them); right-click a member to leave the group on its own (unlocking it; a group left with one member dissolves); drag the group frame or its top-left name label (or select the group row in the layers panel) to move/resize/delete/reorder the whole group, only the top-left tab's right-click menu can ungroup (copy/delete are there too; frame and layers-panel group-row menus offer copy/delete only), context menus have no Duplicate item (Ctrl+D still duplicates), shown as an expandable node in the layers panel. **Cross-tab package copy/paste**: copy objects in one editor tab (single/multi/group/select-all) and pasting in another tab (Ctrl+V / toolbar / context menu / home button — same rule) pastes the editable object package — multi-object pastes become a group centered in view — not a flattened image; a rendered PNG is also written to the system clipboard for external apps, and if external content replaces it, paste automatically uses that image instead (fingerprint check). A **layers panel** (right side) lists every object front-to-back with drag reorder, show/hide and lock toggles; hidden objects are excluded from export. The canvas is **unbounded** (MinorTool model): the first screenshot is just a regular image object — annotations and pasted images can extend beyond it in any direction, including negative coordinates, and export renders the union bounds of all visible objects (scope is always everything, transparent background by default; padding/background options in the toolbar), and **Export image** opens a save dialog to pick the location and PNG or JPG format (JPG fills transparency with white). Paste an image from the clipboard (Ctrl+V) as a movable layer object; any image object can take a torn-paper edge effect with shadow, with each side (top/bottom/left/right) toggleable independently. Mosaic pixelates the composite beneath it, so it works across overlapping images. A single Copy button (same rule for Ctrl+C): copies the selection as editable objects, or the whole image to the clipboard when nothing is selected; a separate **Copy all** button copies every object as a package. When a group frame's top is outside the viewport (negative top), its top-left label clamps to the viewport edge instead of being clipped. Or save a `.screencut.json` project (v3 objects + groups; v1/v2 projects/sidecars migrate automatically) to re-open later.
- **Screen recording**: fullscreen or region, true pause/resume (paused time is not recorded and does not count into the timer), recording flow: after picking an area a floating control bar stands by (main window auto-hides, recording frame indicator, quick audio/FPS switch with level meter), a 3-2-1 countdown (can be disabled in Settings) starts recording, and the bar/frame stay out of the capture (content protection on Windows/macOS; on Linux the frame sits outside the region, and without a compositor (X11) it degrades to opaque edge bars with an opaque control bar instead of a black overlay); stopping shows a floating preview card (play, rename, save as, copy file, open editor, delete; destination configurable in Settings), MP4 output. **Recording audio** source is selectable in Settings: system audio (default) / microphone / system + microphone mix / none, encoded as an AAC track; audio pauses with video, trimming keeps the audio track, GIFs have no audio. Platform limits: Windows system audio uses WASAPI loopback; macOS system audio needs ScreenCaptureKit and is not supported yet (degrades automatically with a notice; microphone works, grant microphone permission on first use); Linux system audio depends on PulseAudio/PipeWire monitor setup. Unavailable sources degrade with a notice instead of interrupting recording. Capture via **Magnifier**: press Ctrl+Shift+M (configurable) while recording; a round lens follows the mouse and is composited into the video (zoom/diameter configurable), the preview lens itself is capture-excluded and fed from captured frames (no feedback loop); also usable as a preview when not recording. Capture uses [xcap](https://github.com/nashaofu/xcap) (DXGI / ScreenCaptureKit / X11+PipeWire), encoding via ffmpeg.
- **Video editing**: timeline with thumbnail strip and audio waveform, playhead scrubbing, in/out handles, split at playhead (S) and delete segments (kept segments are concatenated on export), keyboard controls (Space/K, J/L, frame step with arrow keys, I/O, loop selection, 0.1–2x speed), export presets MP4 original/720p/480p and GIF presets with size estimates (a single uncut segment exports fast without re-encoding; cut/scaled exports re-encode), grab a frame into the annotation editor. **Clip annotations**: draw boxes/arrows/text/steps/pen/spotlight/subtitle bars/mosaic/blur directly on the video, each with an in/out interval (3s default, fade, draggable annotation track; hidden completely outside its interval — click its track block to jump the playhead back to it); position keyframes (move the playhead, drag the annotation to set a keyframe, linear interpolation) and manual track recording (drag the mosaic to follow the target while playing; the track is smoothed into keyframes, clearable/re-recordable, fine-tunable via dots) so mosaics follow moving objects; burned into MP4/GIF export (remapped across deleted segments, with a warning for annotations inside deleted parts).
- **Screenshot tabs (history)**: MinorTool-style thumbnail tabs in a vertical column on the left of the editor (images only, filename in the tooltip; the history column collapses and its right edge drags to resize 72–320px, double-click resets, width/collapsed state persist across restarts; the main menu sidebar on the far left likewise collapses to an icon strip (labels in tooltips), drags to resize 148–360px, double-click resets to 216px, and persists across restarts) — every new capture opens as a tab at the front with the select tool active, the last 100 screenshots in the save folder load as tabs on startup, each tab keeps its own annotation state, and annotations auto-save to a sidecar file next to the image (`<image>.png.screencut.json`) so they are restored when you come back. Deleting a tab deletes the image and its sidecar. The History view lists everything in a virtualized grid (only visible rows are in the DOM, so thousands of entries stay smooth) with thumbnails cached on disk and lazy-loaded as they scroll into view; Ctrl+V there pastes a clipboard image as a new tab.
- **UI**: Traditional Chinese + English, Lucide icons; 12 themes borrowed from FileMgrA (Match system / Light / Dark / Midnight / Forest / Nord / Sepia / Sakura / Ocean / Lavender / AMOLED Black / Sunset), picked from theme cards in Settings and applied instantly. The editor toolbar Crop button enters cut-selection mode inside the editor: drag to select a region of the editor canvas (group frames/tabs and selection aids hide while selecting, Esc/right-click cancels), and the selected region is flattened at 1:1 document pixels into a new image saved to the screenshot folder and opened in a new tab, keeping the original tab; the layers panel starts closed.

- **System integration**: system tray, global hotkeys (default `Ctrl+Shift+A` region, `Ctrl+Shift+F` fullscreen, `Ctrl+Shift+R` recording toggle; editable in Settings), after-capture actions, save-folder settings, and **launch at login** (Settings switch, off by default; when on, the app starts at login minimized to the tray with hotkeys ready. All channels are per-user and need no admin rights: Windows writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, macOS uses a `~/Library/LaunchAgents` LaunchAgent, Linux uses `~/.config/autostart/` XDG autostart. To turn it off, flip the Settings switch, or disable it in the system startup settings — Windows Settings → Apps → Startup, macOS System Settings → General → Login Items, or your Linux desktop's autostart settings).

## Download & install

Grab the installer for your platform from GitHub Releases.

- **Windows** (`.msi` / NSIS `.exe`): builds are currently **unsigned**, so SmartScreen may show "Windows protected your PC". Click **More info → Run anyway** if you trust the download source. Recording/trimming also needs ffmpeg (see below).
- **macOS** (universal `.dmg`, Apple Silicon + Intel, macOS 12.3+): if the build is not signed/notarized, Gatekeeper may refuse to open it ("damaged" or "unidentified developer"). Right-click the app → **Open**, or go to System Settings → Privacy & Security → **Open Anyway**. On first capture, grant **Screen Recording** permission (System Settings → Privacy & Security → Screen Recording), then restart the app.
- **Linux** (`.deb` / `.AppImage`): built on Ubuntu 22.04, so it needs **glibc ≥ 2.35** (Ubuntu 22.04+, Debian 12+, Fedora 36+ or similar) and WebKitGTK 4.1. The `.deb` declares its dependencies (including ffmpeg); the AppImage still needs system WebKitGTK/GTK libraries and, on some distros, FUSE 2 (`libfuse2`) to run.

Screenshot + annotation work without ffmpeg; recording and trimming need it.

## ffmpeg requirement (licensing)

Recording and trimming use **ffmpeg**, which is **not bundled** with ScreenCutA. ffmpeg is LGPL/GPL-licensed depending on the build; to keep ScreenCutA's MIT distribution clean, users install ffmpeg themselves (see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)):

- **Windows**: run `scripts/download-ffmpeg.ps1` — downloads a pinned LGPL build from [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) into `ffmpeg/` next to the project/app, verified against a pinned SHA-256. ScreenCutA auto-detects `ffmpeg/` beside the executable (or in an ancestor directory, e.g. the project root when running from `src-tauri/target/release/`), then system `PATH`. LGPL builds lack libx264, so ScreenCutA automatically falls back to libopenh264; if your ffmpeg has libx264 it will be preferred.
- **Linux**: `sudo apt install ffmpeg` (the `.deb` declares it as a dependency), or `scripts/download-ffmpeg.sh` (pinned BtbN LGPL build for x86_64/arm64, SHA-256 verified).
- **macOS**: `brew install ffmpeg` (native Apple Silicon build). Note: GUI apps don't inherit your shell `PATH`, so if ScreenCutA doesn't find it automatically, set the ffmpeg path in ScreenCutA Settings to `/opt/homebrew/bin/ffmpeg` (Apple Silicon) or `/usr/local/bin/ffmpeg` (Intel). Alternatively `scripts/download-ffmpeg.sh` fetches a pinned static build from evermeet.cx into `ffmpeg/` (x86_64 only, runs via Rosetta 2 on Apple Silicon, and is a GPL build — see the script header).

## OCR (text recognition)

The editor toolbar **OCR** button recognizes all text; **Region OCR** recognizes only the selected area. Results open in a right-side panel: copy all text, paste as a text object, or click a line to highlight it on the canvas. The clipboard is never overwritten automatically.

| Platform | Engine | Notes |
| --- | --- | --- |
| Windows | OneOCR primary, Windows.Media.Ocr fallback | See below |
| macOS | Vision framework (`VNRecognizeTextRequest`, accurate) | Built-in, offline; Traditional Chinese preferred when supported |
| Linux | Not supported | No built-in system OCR; entry hidden |

**Windows pipeline & licensing**: ScreenCutA prefers the OneOCR engine used by Windows 11 Snipping Tool's Text Actions. The three files `oneocr.dll` / `oneocr.onemodel` / `onnxruntime.dll` are **Microsoft copyrighted software and are not bundled or redistributed** (neither in this repo nor in installers). At runtime ScreenCutA detects the user's own installed Snipping Tool and copies the three files into the app cache (`oneocr/` subfolder, ~109 MB) before loading them, because DLLs cannot be loaded directly from the WindowsApps directory. To clear: quit ScreenCutA and delete the `oneocr/` folder in the app cache; it will be re-copied on next OCR use. If Snipping Tool is unavailable (Windows 10 or not installed), it falls back to the public **Windows.Media.Ocr** API; if no language pack is available, install the OCR optional feature for your language under Settings → Time & language → Language & region.

## Why a built-in SVG editor?

Annotation is an object model (select / move / resize / restyle / undo), which maps naturally onto SVG DOM elements — the same model as the Resizable* objects in MinorTool, whose tool layout and operation style this editor follows. Canvas is used only where pixels are required: mosaic pixelation and final PNG rasterization. Writing the editor in-house keeps the app small, fully offline, and free of a heavy third-party editor bundle.

## Platform notes & limitations

- **macOS**: grant Screen Recording permission on first capture (see above); without it captures come out blank/black. Region coordinates use points; Retina scale is handled, and exported PNGs are at full Retina resolution. Global hotkeys may need Accessibility/Input Monitoring permission depending on macOS version.
- **Windows**: capture uses DXGI; HDR displays are captured in SDR.
- **Linux / Wayland**: X11 is the fully supported path. On Wayland, support depends on your compositor and xcap/portal availability:
  - *Screenshot/window capture*: may go through the xdg-desktop-portal (you may get a permission prompt / picker), or fail on compositors without the needed protocols.
  - *Region overlay*: the frozen-frame drag-select overlay may not position/cover correctly on some compositors.
  - *Global hotkeys*: Wayland has no general global-hotkey API; hotkeys may simply not fire. Use the tray menu or bind your compositor's shortcut to launch capture actions instead.
  - *Tray icon*: needs a StatusNotifier/AppIndicator host; stock GNOME needs an extension.
  - *Recording*: depends on PipeWire/portal support in xcap; expect limitations.

## Development

Prerequisites: Node.js 22+, pnpm 10 (see `packageManager` in `package.json`), Rust stable. Linux also needs the Tauri + xcap system libraries (see `.github/workflows/ci.yml`).

```bash
pnpm install
pnpm tauri dev        # development
pnpm check            # svelte-check
pnpm build            # frontend only
pnpm tauri build      # release bundles for the current OS
cd src-tauri && cargo test
```

Version is kept in sync across `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`; the settings page reads the runtime version from Tauri. CI (`.github/workflows/ci.yml`) runs type-check, frontend build, `cargo test --locked` and a no-bundle Tauri build on Windows/macOS/Linux for every push and PR.

### Releasing (maintainers)

1. Bump the version in all three files above, commit, then tag `vX.Y.Z` (must equal the version) and push the tag — or run the Release workflow manually (`workflow_dispatch`), which uses the current version as the tag name.
2. The workflow verifies tag/version consistency, builds all three platforms, and creates a **draft** release. Nothing is public yet. If only some Apple signing secrets are set, the macOS job fails on purpose (all six or none; none = unsigned dmg).
3. Wait for all three platform jobs, check the draft has the full asset set (`.dmg`, `.msi`, NSIS `.exe`, `.deb`, `.AppImage`), smoke-test if possible, then **Publish release** manually on GitHub.
4. Installers must include `THIRD-PARTY-NOTICES.md` (bundle it via `bundle.resources` in `tauri.conf.json`).

## License

MIT — see [LICENSE](LICENSE). Bundled third-party components (Svelte, Lucide, Tauri, xcap) and the ffmpeg situation are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
