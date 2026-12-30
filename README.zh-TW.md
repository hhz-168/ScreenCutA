# ScreenCutA

<img src="docs/logo.png" alt="ScreenCutA logo" width="128">

[English](README.md)

開源的螢幕截取、標註與錄製工具，支援 **Windows / macOS / Linux**，以 **Tauri 2 + Rust + Svelte 5** 開發。

## 畫面截圖

![標註編輯](docs/screenshots/editor-zh-TW.png)

| ![截圖 / 錄製主畫面](docs/screenshots/home-zh-TW.png) | ![影片剪輯](docs/screenshots/trim-zh-TW.png) |
| --- | --- |
| 截圖 / 錄製主畫面 | 影片剪輯（標註軌） |
| ![歷史紀錄](docs/screenshots/history-zh-TW.png) | ![設定](docs/screenshots/settings-zh-TW.png) |
| 歷史紀錄 | 設定 |

## 功能

- **截圖**：區域截圖（凍結畫面 overlay 拖曳選取、Esc 取消、即時顯示尺寸）、全螢幕、指定視窗、3/5/10 秒延遲、多螢幕（區域選取開在游標所在螢幕）。
- **標註編輯**：ScreenCutA 自寫的 SVG 物件編輯器（無第三方編輯器）。MinorTool 操作方式的左側工具列——選取、矩形框／實心矩形（遮蔽）、橢圓框／實心橢圓、文字（描邊字或手撕紙便條樣式，雙擊／右鍵即時編輯）、箭頭、步驟數字（步驟工具使用中點到既有步驟數字改為拖曳該元件、不疊新號碼，工具維持使用中；屬性列單一「號碼」參數決定下一個放置號碼（每分頁獨立、切分頁不延續）、可重複編號，選取既有步驟改同一參數即改其號碼，複製貼上群組不改原號碼）、畫筆、馬賽克、平滑曲線、流程圖式直角轉折線（拖曳方向決定箭頭朝左右或上下，拖中段調整轉折，箭頭頭可開關）。選工具拖曳就畫，畫完自動選取可拖移縮放；底部屬性列（顏色／線寬／字級／透明度；每種工具各自記住預設值、重開 app 還在，可設為預設／恢復預設）、undo/redo、複製貼上、多選、右鍵選單、縮放平移、捲軸與滾輪捲動（Shift+滾輪橫捲、Ctrl+滾輪縮放、PageUp/PageDown/Home/End；內容全部可見時捲軸隱藏）。Ctrl/Shift 複選後右鍵「**合併成群組**」（Ctrl+G；Ctrl+Shift+G 解除群組快捷鍵保留）：生成群組圖層，群組範圍框與左上 tab 常態顯示（未選取時淡顯）：成員在群組圖層下相對運動，群組化後成員預設鎖定（鎖定只是不能單獨位移，顏色/線寬等樣式與文字內容照樣可改；鎖定成員仍隨整組相對位移，解除群組時恢復未鎖定），子元件右鍵可「離開群組」（只退出自己並解鎖，群組剩一成員自動解除），拖群組外框或左上角名稱標籤（或在圖層面板選群組列）整組移動/縮放/刪除/調圖層，只有左上 tab 右鍵可解除群組（複製/刪除也在 tab 右鍵；外框與圖層面板群組列右鍵只有複製/刪除），右鍵選單無「複製一份」（再製只留 Ctrl+D），圖層面板以可展開節點呈現。**跨分頁整包複製貼上**：在一個分頁複製物件（單一/複選/群組/全選），到另一個分頁貼上（Ctrl+V/工具列/右鍵/主畫面按鈕同一準則）的是可編輯物件整包（多物件自動成群組、置於視野中央），不是壓平圖片；同時渲染 PNG 寫入系統剪貼簿供外部 app 貼圖，外部複製了新圖時貼上自動改貼該圖片（指紋判斷）。右側**圖層面板**由前到後列出每個物件，可拖曳排序、顯示/隱藏、鎖定；隱藏的物件不匯出。畫布是**無界**的（MinorTool 模型）：第一張截圖只是普通圖片物件，標註與貼上的圖片可任意超出其範圍（含負座標），匯出渲染全部可見物件的聯集邊界（範圍一律全部、預設透明底），「匯出圖檔」先跳對話框選邊距/背景/格式（記住上次）再選儲存位置跳存檔視窗選位置，可存 PNG 或 JPG（JPG 透明處填白）。Ctrl+V 可把剪貼簿圖片貼成可拖移的圖層物件；任何圖片物件都能開手撕紙邊效果（鋸齒撕邊＋陰影，上/下/左/右四邊可獨立開關）。馬賽克對其下方合成畫面取樣，跨多張重疊圖片也成立。工具列單一「複製」按鈕（Ctrl+C 同準則）：有選取複製物件整包，沒選取複製整張畫面圖到剪貼簿；另有「全部複製」按鈕複製全部物件整包。群組框頂在視野外（top 負數）時左上標籤自動貼齊視野上緣，不被遮住。標註自動存檔、不用開啟/儲存專案檔按鈕：截圖存 sidecar、`.screencut.json` 專案檔（v3 物件＋群組清單；v1/v2 自動遷移）從歷史紀錄開啟後編輯自動寫回原檔。
- **螢幕錄製**：全螢幕或區域、真暫停/繼續（暫停期間不錄製、計時也不累計）、錄製流程：選範圍後浮動控制條待命（主視窗自動隱藏、錄製邊框指示、音訊來源/FPS 快切與音量表），按開始 3-2-1 倒數（設定可關）後錄製，控制條與邊框不入鏡（Windows/macOS 內容保護，Linux 靠邊框在區域外側，無 compositor（X11）時自動降級為不透明細邊框＋不透明控制條，不會黑底蓋畫面）；停止後浮動預覽卡（播放、改名、另存、複製檔案、進剪輯、刪除，設定可改完成去向），輸出 MP4。**錄製音訊**可在設定選擇來源：系統音訊（預設）／麥克風／系統＋麥克風混音／無聲，音軌為 AAC；暫停時音訊同步暫停，剪輯保留音軌、GIF 無音軌。平台限制：Windows 系統音訊走 WASAPI loopback；macOS 系統音訊需 ScreenCaptureKit，本版未支援會自動降級並提示（麥克風可用，首次使用需授權麥克風權限）；Linux 系統音訊視 PulseAudio/PipeWire monitor 設定，來源不可用時自動降級並提示，不中斷錄影。**放大鏡**：錄製中按 Ctrl+Shift+M（設定可改）切換，圓形鏡片跟隨滑鼠並合成錄進影片（倍率/直徑設定可調），預覽鏡片不入鏡、內容取自擷取幀無回授；未錄製時也可開預覽。擷取用 [xcap](https://github.com/nashaofu/xcap)（DXGI / ScreenCaptureKit / X11+PipeWire），編碼用 ffmpeg。
- **影片剪輯**：時間軸（縮圖軌＋音訊波形，Ctrl+滾輪/滑桿縮放、水平捲動、播放跟隨）、左側緊湊標註工具列（工具 2 欄格狀、可折疊成圖示窄條、狀態跨重啟記住，Shift+點工具連續畫在 hover tooltip）、影片區 Ctrl+滾輪縮放（游標中心，標註選取把手維持恆定螢幕大小）、中鍵/Alt/空白鍵+拖曳平移、雙擊或按鈕還原全覽（標註座標不變，預覽模式亦可）；播放頭拖曳 scrub、雙把手選區、播放頭切割（S）與刪段（保留段拼接匯出）、鍵盤操作（空白/K、J/L、←/→ 逐幀（Shift 10 幀，依影片 fps 落幀）、I/O、循環選區、0.1–2x 倍速）、匯出分 MP4/GIF tab（MP4 原畫質/720p/480p 預設、GIF 預設組，各含大小估計；單段未切割快速匯出不重編碼，刪段拼接/縮放才重編碼）、擷取單格畫面送去標註。**剪輯標註**：在影片上直接畫框/箭頭/文字/步驟/畫筆/聚光燈/字幕條/馬賽克/模糊，每個標註有出現區間（預設 3 秒、淡入淡出、標註軌拖身移區間、拖邊把手 clip 長度（拖曳顯示時間）；區間外完全不顯示，點標註軌色塊跳播放頭找回；畫完自動切回選取工具，Shift+點工具可連續畫，編輯模式標註全不透明立即看見，編輯/預覽切換在播放鈕旁，預覽效果＝匯出 MP4（淡入淡出、馬賽克/模糊即時真效果、隱藏編輯輔助、從播放頭 1x 播放））；**跟隨**（馬賽克/模糊/聚光燈/框框住目標後三選一：「人臉跟隨」YuNet 人臉偵測離線分析、只偵測不辨識，標註自己跟著人臉移動（批次畫布：每秒整幀錨點取 offset、中間幀裁臉部附近拼畫布一次偵測拆回，24fps 軌道更滑順；裁切依臉大小放大偵測，小臉更準；某秒命中率過低降級逐幀整幀偵測）；「文字跟隨」先 OCR 一張讓使用者確認/修改文字（支援 * 任意多字、? 任意一字萬用比對，可選全畫面符合文字都跟隨、每處各生成一個標註）、之後批次畫布 OCR 追蹤：每秒 1fps 整幀 OCR 錨點取得 offset、按路徑內插每秒 24 格（fps 固定 24、源 fps 較低不超過源 fps，無設定欄位）外擴裁切拼同一張畫布一次送 OCR 再拆解映射（OCR 單緒；送 OCR 尺寸：錨點整幀原尺寸、畫布格預測框上下左右固定外擴 100px 裁切原尺寸、格高 <72px 放大 2 倍、畫布過大分批；全畫面符合也走批次畫布（每目標路徑格拼畫布）；跟隨只跟位置、框大小保留使用者設定（故意設大不會被縮小）；批次失敗自動降級逐幀 OCR；需平台內建 OCR，Linux 版不出現此入口）；「物件跟隨」以框內影像模板比對（NCC）24fps 追蹤一般物件，多尺度模板（0.9/1.0/1.1 三檔）跟縮放、框大小隨尺度更新，跟丟擴大搜尋範圍逐步至全幀重找（遮擋恢復），不追旋轉。跟隨四選一（不自動跟隨/人臉/文字/物件，選不自動跟隨清軌道固定位置），種類記在每個標註自己身上（選哪個標註就亮它用的種類）；三種跟隨統一 24fps（源 fps 較低不超過源 fps）；跟丟行為可選（設定/屬性浮窗，持久化）：預設停留最後跟隨位置、重新跟到再跳正確位置，或該段暫時消失（編輯/預覽/匯出一致），標註軌留紅斜紋缺口，點缺口浮出「從缺口重新跟隨」（用該標註種類、文字沿用確認過的 pattern）或自己再加標註補上；時間軸/標註軌按住拖移 scrub 時影片畫面同步跟手；軌道中位數平滑不提前、靜止錨點保留，框不比目標早動）；位置關鍵幀（移動播放頭後拖曳標註即打幀並 toast 回饋、暫停拖曳打固定時間幀、播放中（尤其 0.1x）邊播邊拖修正跟丟段（取樣打幀覆蓋跟隨軌道、紅段隨修正更新）、幀間插值滑動）；匯出燒錄進 MP4/GIF（刪段自動重映射、落在刪除段的標註會提示）；選取標註的屬性是緊貼左欄右側的浮窗（選取浮出、不推擠影片，取消選取/✕ 收起）；剪輯專案自動存檔（比照圖片編輯 sidecar `<影片>.screencut.json`，段/標註/關鍵幀/跟丟段/匯出設定 debounce 自動存，無 load/儲存 button；歷史頁錄影剪刀圖示有專案時 accent 標示、點擊載入還原，專案損壞明示開新剪輯）；**自動字幕（Whisper）**：左欄「自動字幕（Whisper）」按鈕（拉字幕條元件時也會提示）以 whisper.cpp + small 量化模型（ggml-small-q5_1，語言自動偵測）在本機辨識音軌，生成可編輯的字幕條進標註軌（底部置中，預覽＝匯出燒錄；重新辨識取代舊的自動字幕、手動字幕條保留）。引擎與模型**不打包**：首次使用先跳確認對話框，同意才下載（合計約 200MB，pin 版本、SHA-256 驗證、落點 app 資料目錄 `whisper/`；進度條可取消，之後全程離線）。Windows/Linux 下載官方 whisper.cpp CLI；macOS 上游無 CLI 資產，請用 `brew install whisper-cpp` 安裝引擎（模型仍由 app 內下載）。「匯出 SRT」把字幕條存成 `.srt` 檔。剪輯頁右鍵是 app 功能選單（標註上：人臉/文字/物件跟隨/複製/跳到出現時間/淡入淡出/清除軌道/刪除；影片空白處：播放暫停/倍速/循環/編輯預覽切換/擷取單格；標註軌色塊同標註選單），不跳瀏覽器選單。
- **截圖分頁（歷史紀錄）**：MinorTool 作法的縮圖分頁（編輯器左側直列，只顯示圖片、檔名在 tooltip；左欄可折疊、右邊界拖拉調整寬度 72–320px、雙擊恢復預設，寬度與折疊狀態跨重啟記住；最左側主選單欄同樣可折疊成圖示窄條（名稱在 tooltip）、拖拉調整寬度 148–360px、雙擊恢復預設 216px，狀態跨重啟記住）——每次新截圖開新分頁插最前、進編輯器預設選取工具，啟動載入儲存目錄最近 100 張截圖成分頁，每分頁獨立標註狀態，標註自動存到圖片旁的 sidecar 檔（`<圖片>.png.screencut.json`），下次打開自動還原；刪除分頁一併刪圖與 sidecar。歷史紀錄頁有全部/影片（含 GIF）/圖片（含專案檔）filter（附數量），以虛擬列表列出紀錄（只渲染可見列，幾千筆也不佔 DOM），縮圖快取在磁碟、捲到可見才 lazy load，下次進來直接讀快取；歷史頁 Ctrl+V 貼上剪貼簿圖片開新分頁。
- **系統整合**：系統托盤、全域快捷鍵（預設 `Ctrl+Shift+A` 區域、`Ctrl+Shift+F` 全螢幕、`Ctrl+Shift+R` 錄製切換，可在設定修改）、截圖後動作（開編輯器/複製剪貼簿/兩者/僅存檔）、儲存目錄設定、**開機自動啟動**（設定頁開關，預設關；開啟後登入系統時自動啟動並縮到托盤，快捷鍵立即可用。管道皆為使用者層級、不需管理員權限：Windows 寫入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`、macOS 使用 `~/Library/LaunchAgents` LaunchAgent、Linux 使用 `~/.config/autostart/` XDG autostart。關閉方式：設定頁關掉開關，或到系統啟動設定停用——Windows「設定 → 應用程式 → 啟動」、macOS「系統設定 → 一般 → 登入項目」、Linux 桌面環境的自動啟動設定）。
- **介面**：繁體中文 + English、Lucide 圖示；主題參考 FileMgrA 共 12 個選項（跟隨系統／明亮／深色／午夜藍／墨林綠／北歐灰／暖紙米／櫻花粉／深海青／薰衣草／純黑霓虹／夕陽橘），設定頁點主題卡立即套用並記住。編輯器上方工具列有「裁切」按鈕，按了進入框選模式，在編輯器畫面內拖拉框選區域（框選期間群組框/tab 與選取輔助隱藏，Esc/右鍵取消），框選區域內容以 1:1 文件像素壓平成一張新圖存到截圖目錄並開新分頁，原分頁保留；圖層面板預設關閉。

## 下載與安裝

到 GitHub Releases 下載對應平台的安裝包。

- **Windows**（`.msi` / NSIS `.exe`）：目前 build **未簽章**，SmartScreen 可能跳「Windows 已保護您的電腦」。確認下載來源可信後，點 **其他資訊 → 仍要執行**。錄製/剪輯另需 ffmpeg（見下）。
- **macOS**（universal `.dmg`，Apple Silicon + Intel，macOS 12.3+）：若 build 未簽章/未公證，Gatekeeper 可能拒絕開啟（顯示「已損毀」或「未識別的開發者」）。在 app 上按右鍵 → **打開**，或到系統設定 → 隱私權與安全性 → **仍要打開**。首次擷取需授權**螢幕錄製**權限（系統設定 → 隱私權與安全性 → 螢幕錄製），授權後重開 app。
- **Linux**（`.deb` / `.AppImage`）：在 Ubuntu 24.04 上建置，需要 **glibc ≥ 2.39**（Ubuntu 24.04+、Debian 13+、Fedora 40+ 或同級）與 WebKitGTK 4.1。`.deb` 已宣告相依套件（含 ffmpeg）；AppImage 仍需系統的 WebKitGTK/GTK 函式庫，某些發行版還需 FUSE 2（`libfuse2`）才能執行。

截圖與標註不需 ffmpeg；錄製與剪輯需要。

## ffmpeg 需求（授權說明）

錄製與剪輯使用 **ffmpeg**，ScreenCutA **不打包** ffmpeg。找不到時設定頁會出現紅字「下載 ffmpeg」link，點擊下載適用平台的 pin 版本（進度條顯示下載/驗證/解壓/安裝，SHA-256 驗證通過才安裝到 app 資料目錄並自動填路徑）；按錄製時缺 ffmpeg 也會提示並導到設定頁該欄位。ffmpeg 依 build 不同為 LGPL/GPL 授權；為保持 MIT 散布乾淨，由使用者自行安裝（見 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)）：

- **Windows**：執行 `scripts/download-ffmpeg.ps1`，從 [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) 下載 pin 住版本的 LGPL build 到專案/app 旁的 `ffmpeg/` 目錄，並以 pin 住的 SHA-256 驗證。ScreenCutA 會依序偵測執行檔旁（或上層目錄，如從 `src-tauri/target/release/` 執行時的專案根目錄）的 `ffmpeg/` 與系統 `PATH`。LGPL build 無 libx264，會自動改用內含的 libopenh264；若你的 ffmpeg 有 libx264 會優先使用。
- **Linux**：`sudo apt install ffmpeg`（.deb 已宣告相依），或 `scripts/download-ffmpeg.sh`（pin 住的 BtbN LGPL build，支援 x86_64/arm64，SHA-256 驗證）。
- **macOS**：`brew install ffmpeg`（原生 Apple Silicon build）。注意：GUI app 不繼承 shell 的 `PATH`，若 ScreenCutA 沒自動找到，請在 ScreenCutA 設定把 ffmpeg 路徑指到 `/opt/homebrew/bin/ffmpeg`（Apple Silicon）或 `/usr/local/bin/ffmpeg`（Intel）。或者執行 `scripts/download-ffmpeg.sh`，從 evermeet.cx 下載 pin 住的靜態 build 到 `ffmpeg/`（只有 x86_64，Apple Silicon 上以 Rosetta 2 執行，且為 GPL build，見腳本開頭說明）。

## 自動字幕（Whisper）需求

自動字幕使用 **whisper.cpp**（MIT）與 **small 量化模型** `ggml-small-q5_1.bin`（MIT，官方 Hugging Face repo）。兩者皆不打包：首次使用先徵求同意，才下載 pin 住的版本（引擎 b5907、模型約 190MB）並以 SHA-256 驗證，安裝到 app 資料目錄 `whisper/`——與 ffmpeg 同一機制。辨識全程在本機離線進行，音訊不離開裝置。macOS：上游沒有 CLI 下載包，請自行 `brew install whisper-cpp` 安裝引擎（ScreenCutA 會偵測 Homebrew/PATH 的 `whisper-cli`，模型仍在 app 內下載）。清除方式：關閉 ScreenCutA 後刪除 app 資料目錄下的 `whisper/` 資料夾。

## OCR（文字辨識）

編輯器工具列「OCR」辨識全部內容文字、「框選 OCR」只辨識框選區域；結果開右側面板，可複製全文、貼上為文字物件、點行在畫布上高亮對應位置。不會自動覆蓋剪貼簿。

| 平台 | 引擎 | 說明 |
| --- | --- | --- |
| Windows | OneOCR 為主、Windows.Media.Ocr 備援 | 見下 |
| macOS | Vision framework（`VNRecognizeTextRequest`，accurate） | 系統內建、離線；支援時繁中優先 |
| Linux | 不支援 | 無系統內建 OCR，隱藏 OCR 入口 |

**Windows 管道與授權**：優先使用 Windows 11 Snipping Tool「文字動作」同款 OneOCR 引擎。`oneocr.dll` / `oneocr.onemodel` / `onnxruntime.dll` 三檔為 **Microsoft 版權軟體，ScreenCutA 不打包、不散布**（repo 與安裝包皆不含）；執行時偵測使用者自己已安裝的 Snipping Tool，將三檔複製到 app cache 目錄（`oneocr/` 子目錄，約 109MB）後載入——因為 WindowsApps 目錄不能直接載 DLL。清除方式：關閉 ScreenCutA 後刪除 app cache 下的 `oneocr/` 目錄即可，下次 OCR 會重新複製。找不到 Snipping Tool（Windows 10 或未安裝）時自動退公開的 **Windows.Media.Ocr** API；若無可用語言包，請到「設定 → 時間與語言 → 語言與地區」為繁體中文安裝 OCR（文字辨識）選用功能。

## 為什麼自寫 SVG 編輯器？

標註是物件模型（選取／移動／縮放／改屬性／undo），天然對應 SVG DOM 元素——與 MinorTool 的 Resizable* 物件同模型，本編輯器參考其工具配置與操作方法。canvas 只用在需要像素的地方：馬賽克處理與最終 PNG 光柵化。自寫讓 app 保持小巧、完全離線，不背第三方編輯器的大 bundle。

## 平台注意事項與限制

- **macOS**（12.3+）：首次擷取需授權螢幕錄製權限（見上）；未授權時截圖會是空白/黑畫面。區域座標以 point 計，Retina scale 已處理，匯出 PNG 為完整 Retina 解析度。全域快捷鍵依 macOS 版本可能另需輔助使用/輸入監控權限。錄製選麥克風音訊來源時另需麥克風權限（系統設定 → 隱私權與安全性 → 麥克風），首次使用會跳授權框。
- **Windows**：擷取使用 DXGI；HDR 螢幕以 SDR 擷取。
- **Linux / Wayland**：X11 是完整支援路徑。Wayland 下依 compositor 與 xcap/portal 支援程度而定：
  - *截圖/視窗擷取*：可能走 xdg-desktop-portal（會跳授權/選擇視窗），或在缺少所需協定的 compositor 上失敗。
  - *區域 overlay*：凍結畫面拖曳選取在某些 compositor 上位置/覆蓋可能不正確。
  - *全域快捷鍵*：Wayland 沒有通用的全域快捷鍵 API，快捷鍵可能完全不觸發；請改用托盤選單，或用 compositor 自己的快捷鍵綁定。
  - *托盤圖示*：需要 StatusNotifier/AppIndicator host；原版 GNOME 需要擴充套件。
  - *錄製*：依 xcap 的 PipeWire/portal 支援程度，預期有功能限制。

## 開發

需求：Node.js 22+、pnpm 10（見 `package.json` 的 `packageManager`）、Rust stable。Linux 另需 Tauri + xcap 系統函式庫（見 `.github/workflows/ci.yml`）。

```powershell
pnpm install
pnpm tauri dev        # 開發模式
pnpm check            # svelte-check
pnpm build            # 只建置前端
pnpm tauri build      # 目前作業系統的 release 打包
cd src-tauri; cargo test
```

版號同步於 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 與 `src-tauri/Cargo.lock` 的 `screencuta` 條目；設定頁顯示的版號由 Tauri runtime 讀取，不寫死。CI（`.github/workflows/ci.yml`）在每次 push/PR 於 Windows/macOS/Linux 跑前端單元測試（`pnpm test`）、type-check、前端 build、`cargo test --locked` 與不打包的 Tauri build。

### 發版流程（維護者）

1. 四處版號一起 bump、commit，打 `vX.Y.Z` tag（必須等於版號）並 push；或手動執行 Release workflow（`workflow_dispatch`，以目前版號為 tag 名）。
2. Workflow 會驗證 tag/版號一致、三平台建置，並建立 **draft** release，此時尚未公開。Apple 簽章 secrets 只設一部分時 macOS job 會故意失敗（6 個全設或全不設；全不設 = 未簽章 dmg）。
3. 等三平台 job 都完成，確認 draft 資產齊全（`.dmg`、`.msi`、NSIS `.exe`、`.deb`、`.AppImage`），能實測就先測，再到 GitHub 手動 **Publish release**。


## 授權

MIT，見 [LICENSE](LICENSE)。打包的第三方元件（Svelte、Lucide、Tauri、xcap）與 ffmpeg 說明見 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

- v0.15.2：修復文字跟隨「OCR 執行緒異常」（搜尋區/裁切超界 panic 與引擎鎖毒化防護）。
- v0.21.2：OCR 結果點任一行立刻複製該行文字到剪貼簿（附 toast 提示）；標註編輯畫布游標依工具變化（繪圖十字、文字 I-beam、拖曳 grabbing、縮放方向游標）。
- v0.21.1：自動存檔強化（序列化寫入、錯誤 toast＋重試、損壞 sidecar/專案備份為 `.bak` 不靜默覆寫、改回未編輯會存回不讓舊專案復活）、錄製停止/開始競態修復、字幕燒錄分批多 pass（上限 1000 個標註）、ffmpeg protocol/format whitelist 與拒 UNC 路徑、macOS 麥克風權限（Info.plist＋entitlements）、language 正規化、CI 前端測試與 Dependabot。
