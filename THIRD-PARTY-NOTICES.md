# Third-Party Notices

ScreenCutA itself is MIT-licensed (see [LICENSE](LICENSE)). The distributed
app bundles the third-party components below; each keeps its own license.
This file must ship with every installer/bundle (see README, maintainer
section).

## Bundled components

| Component | License | Notes |
| --- | --- | --- |
| [Svelte](https://github.com/sveltejs/svelte) 5 | MIT | Copyright (c) 2016–present Svelte contributors |
| [Lucide](https://github.com/lucide-icons/lucide) (`@lucide/svelte`) | ISC | Copyright (c) Lucide Icons and Contributors |
| [Tauri](https://github.com/tauri-apps/tauri) 2 | MIT OR Apache-2.0 | Copyright (c) 2019–present Tauri contributors |
| [xcap](https://github.com/nashaofu/xcap) 0.10.2 | Apache-2.0 | Screen/window capture |
| [YuNet face detection model](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) (weights converted to `yunet-weights.bin`, embedded; inference engine written for ScreenCutA) | MIT | Copyright (c) 2020 Shiqi Yu; full license text in `src-tauri/assets/YUNET-LICENSE.txt`, shipped in every bundle via `bundle.resources` in `src-tauri/tauri.conf.json` |
| [option-ext](https://github.com/soc/option-ext) 0.2 (transitive Rust dependency via `dirs`) | MPL-2.0 | Mozilla Public License 2.0; source: <https://github.com/soc/option-ext> |
| [cssparser](https://github.com/servo/rust-cssparser) 0.38 / [selectors](https://github.com/servo/servo/tree/main/components/selectors) 0.41 (transitive Rust dependencies via Tauri/wry) | MPL-2.0 | Mozilla Public License 2.0; source: <https://github.com/servo/rust-cssparser>, <https://github.com/servo/servo> |
| Other Rust crates and npm packages | Mostly MIT / Apache-2.0 / ISC / BSD | Full dependency list: `src-tauri/Cargo.lock`, `pnpm-lock.yaml`; each package's license text ships in its crate/package |

The MPL-2.0 components above are used unmodified as libraries; their
source code is available at the links given, as required by the
Mozilla Public License 2.0 (<https://www.mozilla.org/MPL/2.0/>).

MIT / ISC / Apache-2.0 full texts are the standard SPDX texts
(<https://spdx.org/licenses/>); the copyright lines above must be retained
in redistributions.

## ffmpeg (NOT bundled)

Recording/trimming shells out to a user-installed **ffmpeg**/**ffprobe**.
ScreenCutA does not bundle, link, or redistribute ffmpeg. Depending on the
build the user installs, ffmpeg is LGPL-2.1-or-later / LGPL-3.0-or-later
(BtbN LGPL builds fetched by `scripts/download-ffmpeg.*`, Homebrew, distro
packages) or GPL-3.0-or-later (e.g. evermeet.cx macOS builds, BtbN GPL
builds). The user's ffmpeg copy is governed by its own license:
<https://ffmpeg.org/legal.html>. If you redistribute ScreenCutA together
with an ffmpeg binary, you must comply with that build's license yourself.


## whisper.cpp + Whisper model (NOT bundled)

Auto subtitles shell out to **whisper.cpp** (`whisper-cli`, MIT License,
Copyright (c) 2023-2026 The ggml authors, <https://github.com/ggml-org/whisper.cpp>)
with the **ggml-small-q5_1** quantized model (MIT License; OpenAI Whisper
small weights converted/quantized by the whisper.cpp project, distributed via
<https://huggingface.co/ggerganov/whisper.cpp>). ScreenCutA does not bundle,
link, or redistribute either: on first use, after the user consents, it
downloads pinned versions (engine release b5907; model SHA-256 pinned) into
the app data directory, or on macOS uses a user-installed Homebrew
`whisper-cli`. The downloaded copies are governed by the MIT License.

## Microsoft OneOCR (NOT bundled, Windows only)

On Windows, OCR prefers the **OneOCR** engine from the user's own
installed Microsoft Snipping Tool: at runtime ScreenCutA copies
`oneocr.dll`, `oneocr.onemodel` and `onnxruntime.dll` from the
Snipping Tool installation into its app cache and loads them from
there. These files are Microsoft copyrighted software: ScreenCutA
does **not** bundle, redistribute, or commit them to the repository
(they are listed in `.gitignore`), and no Microsoft code is included
in ScreenCutA itself. If the Snipping Tool engine is unavailable,
ScreenCutA falls back to the public Windows.Media.Ocr API. Use of
the copied files is governed by the user's Microsoft Windows /
Snipping Tool license terms.
