# 下載 ffmpeg（Windows x64）到專案的 ffmpeg\ 目錄，ScreenCutA 會自動偵測。
# 來源：BtbN FFmpeg-Builds（https://github.com/BtbN/FFmpeg-Builds），LGPL 變體，
# pin 固定月底 autobuild tag（每日 autobuild 只保留短時間），下載後以
# pin 住的 SHA-256 驗證（對照該 release 的 checksums.sha256），通過才安裝。
# 更新版本時 tag/版本/checksum 一起改，並重新查證。
# 注意授權：ffmpeg 本身為 LGPL/GPL 授權，ScreenCutA 不打包、不散布 ffmpeg，
# 本腳本只是協助使用者自行下載；LGPL build 不含 libx264，ScreenCutA 會自動
# 改用其內含的 libopenh264 編碼。若你自行換用 GPL build（libx264），
# 散布時請遵守 GPL 條款。
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"  # PS 5.1 進度列會讓下載慢很多
# PS 5.1 預設 TLS 可能太舊，GitHub 需要 TLS 1.2+
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

if ($env:PROCESSOR_ARCHITECTURE -ne "AMD64") {
    throw "本腳本只支援 Windows x64（目前架構：$env:PROCESSOR_ARCHITECTURE）。ARM64 請自行安裝 ffmpeg 並在 ScreenCutA 設定指定路徑。"
}

$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "ffmpeg"
$tag = "autobuild-2026-11-30-12-45"
$asset = "ffmpeg-n8.1.3-1018-g945159fc5b-win64-lgpl-8.1.zip"
$expectedSha256 = "a38f0e8a61686838186ac51e7b81afe3e23a5950b5e9346b38114689da8e02bc"
$url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$asset"

$tmp = Join-Path $env:TEMP ("screencuta-ffmpeg-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $zip = Join-Path $tmp $asset
    Write-Host "下載 $url ..."
    Invoke-WebRequest -Uri $url -OutFile $zip

    $actualSha256 = (Get-FileHash -Path $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualSha256 -ne $expectedSha256) {
        throw "SHA-256 不符，拒絕安裝。預期：$expectedSha256 實際：$actualSha256（檔案可能損毀或上游已更換，請勿手動略過）"
    }
    Write-Host "SHA-256 驗證通過：$actualSha256"

    $extract = Join-Path $tmp "extract"
    Expand-Archive -Path $zip -DestinationPath $extract
    $bin = Get-ChildItem -Path $extract -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
    if (-not $bin) { throw "下載內容中找不到 ffmpeg.exe" }
    $probe = Join-Path $bin.DirectoryName "ffprobe.exe"
    if (-not (Test-Path $probe)) { throw "下載內容中找不到 ffprobe.exe" }

    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    Copy-Item $bin.FullName $dest -Force
    Copy-Item $probe $dest -Force
}
finally {
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}

# checksum 通過並安裝後才執行驗證
& (Join-Path $dest "ffmpeg.exe") -version | Select-Object -First 1
& (Join-Path $dest "ffprobe.exe") -version | Select-Object -First 1
Write-Host "完成：$dest"
