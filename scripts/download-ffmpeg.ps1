# 下載 ffmpeg（Windows x64）到專案的 ffmpeg\ 目錄，ScreenCutA 會自動偵測。
# 來源：BtbN FFmpeg-Builds（https://github.com/BtbN/FFmpeg-Builds），LGPL 變體。
# 注意授權：ffmpeg 本身為 LGPL/GPL 授權，ScreenCutA 不打包、不散布 ffmpeg，
# 本腳本只是協助使用者自行下載；LGPL build 不含 libx264，ScreenCutA 會自動
# 改用其內含的 libopenh264 編碼。若你自行換用 GPL build（libx264），
# 散布時請遵守 GPL 條款。
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"  # PS 5.1 進度列會讓下載慢很多
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "ffmpeg"
$url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-lgpl.zip"
$zip = Join-Path $env:TEMP "ffmpeg-win64-lgpl.zip"

Write-Host "下載 $url ..."
Invoke-WebRequest -Uri $url -OutFile $zip
$extract = Join-Path $env:TEMP "ffmpeg-extract"
if (Test-Path $extract) { Remove-Item $extract -Recurse -Force }
Expand-Archive -Path $zip -DestinationPath $extract
$bin = Get-ChildItem -Path $extract -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
if (-not $bin) { throw "下載內容中找不到 ffmpeg.exe" }
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item (Join-Path $bin.DirectoryName "ffmpeg.exe") $dest -Force
Copy-Item (Join-Path $bin.DirectoryName "ffprobe.exe") $dest -Force
& (Join-Path $dest "ffmpeg.exe") -version | Select-Object -First 1
Write-Host "完成：${dest}"
