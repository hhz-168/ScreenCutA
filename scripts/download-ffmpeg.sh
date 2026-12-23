#!/usr/bin/env bash
# 下載 ffmpeg 到專案的 ffmpeg/ 目錄（Linux x64 / macOS）。
# ScreenCutA 不打包 ffmpeg（LGPL/GPL 授權，見 README）；本腳本協助使用者自行取得。
# Linux 亦可直接用套件管理器：sudo apt install ffmpeg（.deb 已宣告相依）。
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p ffmpeg

case "$(uname -s)" in
  Linux)
    url="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-lgpl.tar.xz"
    echo "下載 $url ..."
    curl -L "$url" -o /tmp/ffmpeg.tar.xz
    tar -xJf /tmp/ffmpeg.tar.xz -C /tmp
    cp /tmp/ffmpeg-master-latest-linux64-lgpl/bin/ffmpeg ffmpeg/
    cp /tmp/ffmpeg-master-latest-linux64-lgpl/bin/ffprobe ffmpeg/
    ;;
  Darwin)
    echo "macOS 建議用 Homebrew：brew install ffmpeg"
    echo "或到 https://evermeet.cx/ffmpeg/ 下載靜態 build 放到 ffmpeg/ 目錄。"
    exit 1
    ;;
  *)
    echo "不支援的平台，請手動安裝 ffmpeg 並確認在 PATH 中。"
    exit 1
    ;;
esac

./ffmpeg/ffmpeg -version | head -1
echo "完成：$(pwd)/ffmpeg"
