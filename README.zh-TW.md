# ScreenCutA

[English](README.md)

開源的螢幕截取、標註與錄製工具，支援 **Windows / macOS / Linux**，以 **Tauri 2 + Rust + Svelte 5** 開發。

<!-- TODO: 截圖 -->

## 功能

- **截圖**：區域截圖（凍結畫面 overlay 拖曳選取、Esc 取消、即時顯示尺寸）、全螢幕、指定視窗、3/5/10 秒延遲、多螢幕（區域選取開在游標所在螢幕）。
- **標註編輯**：使用 [Excalidraw](https://github.com/excalidraw/excalidraw)（MIT），以 React island 離線內嵌於 Svelte。截圖為鎖定底圖，可用方塊、箭頭、畫筆、文字標註；敏感資訊可用實心方塊遮蔽。匯出 PNG 自動裁切到截圖範圍、可複製到剪貼簿、可儲存 `.excalidraw` 場景檔之後重開編輯。
- **螢幕錄製**：全螢幕或區域、暫停/繼續、錄製指示與計時、輸出 MP4（v0.1 無聲）。擷取用 [xcap](https://github.com/nashaofu/xcap)（DXGI / ScreenCaptureKit / X11+PipeWire），編碼用 ffmpeg。
- **簡單剪輯**：預覽、起訖點裁切匯出 MP4（快速 stream copy 或精確重編碼）、匯出 GIF（可調寬度/FPS）、擷取單格畫面送去標註。
- **系統整合**：系統托盤、全域快捷鍵（預設 `Ctrl+Shift+A` 區域、`Ctrl+Shift+F` 全螢幕、`Ctrl+Shift+R` 錄製切換，可在設定修改）、截圖後動作（開編輯器/複製剪貼簿/兩者/僅存檔）、儲存目錄設定、歷史紀錄縮圖列表。
- **介面**：繁體中文 + English、深淺色主題、Lucide 圖示。

## 為什麼用 Excalidraw（不用 draw.io）？

draw.io 的 embed 需要自架整套 draw.io 網頁應用且偏流程圖；Excalidraw 是 MIT 授權的 npm React 元件（`@excalidraw/excalidraw`），可完全離線打包（字型於安裝時複製到本地，不連 CDN），其方塊/箭頭/畫筆正是截圖標註需要的工具。

## ffmpeg 需求（授權說明）

錄製與剪輯使用 **ffmpeg**，ScreenCutA **不打包** ffmpeg。ffmpeg 依 build 不同為 LGPL/GPL 授權；為保持 MIT 散布乾淨，由使用者自行安裝：

- **Windows**：執行 `scripts/download-ffmpeg.ps1`，從 [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) 下載 LGPL build 到專案/app 旁的 `ffmpeg/` 目錄。ScreenCutA 會依序偵測執行檔旁的 `ffmpeg/` 與系統 `PATH`。LGPL build 無 libx264，會自動改用內含的 libopenh264；若你的 ffmpeg 有 libx264 會優先使用。
- **Linux**：`sudo apt install ffmpeg`（.deb 已宣告相依），或 `scripts/download-ffmpeg.sh`。
- **macOS**：`brew install ffmpeg`。

截圖與標註不需 ffmpeg。

## 開發

需求：Node.js 22+、pnpm 10、Rust stable。Linux 另需 Tauri + xcap 系統函式庫（見 `.github/workflows/release.yml`）。

```powershell
pnpm install
pnpm tauri dev        # 開發模式
pnpm check            # svelte-check
pnpm tauri build      # 目前作業系統的 release 打包
cd src-tauri; cargo test
```

版號同步於 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`；設定頁顯示的版號由 Tauri runtime 讀取，不寫死。

### 平台注意事項

- **macOS**：首次擷取需授權「螢幕錄製」權限（系統設定 → 隱私權與安全性）。區域座標以 point 計，Retina scale 已處理。
- **Linux**：X11 下截圖/視窗擷取可用；Wayland 依 xcap/portal 支援程度而定，可能受限。
- **Windows**：擷取使用 DXGI；HDR 螢幕以 SDR 擷取。

## 授權

MIT，見 [LICENSE](LICENSE)。第三方：Excalidraw（MIT）、xcap（Apache-2.0）、Tauri（MIT/Apache-2.0）、Lucide（ISC）。ffmpeg 為使用者自行安裝的獨立程式，依其 LGPL/GPL 授權。
