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
| [YuNet face detection model](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) (weights converted to `yunet-weights.bin`, embedded; inference engine written for ScreenCutA) | MIT | Copyright (c) 2020 Shiqi Yu; license text in `src-tauri/assets/YUNET-LICENSE.txt` |
| Other Rust crates and npm packages | Mostly MIT / Apache-2.0 / ISC / BSD | Full dependency list: `src-tauri/Cargo.lock`, `pnpm-lock.yaml`; each package's license text ships in its crate/package |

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
