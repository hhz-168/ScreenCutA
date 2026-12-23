#!/usr/bin/env bash
# 下載 ffmpeg + ffprobe 到專案的 ffmpeg/ 目錄（Linux x86_64/arm64、macOS）。
# ScreenCutA 不打包 ffmpeg（LGPL/GPL 授權，見 README 與 THIRD-PARTY-NOTICES.md）；
# 本腳本協助使用者自行取得固定版本，並以 pin 住的 SHA-256 驗證後才安裝。
#
# 版本 pin 說明（更新時 tag/版本/checksum 一起改，並重新查證）：
# - Linux：BtbN/FFmpeg-Builds 的月底 autobuild tag（每日 autobuild 只保留
#   短時間，月底 tag 保留較久）。SHA-256 對照該 release 的 checksums.sha256。
#   https://github.com/BtbN/FFmpeg-Builds/releases
# - macOS：evermeet.cx 靜態 build（ffmpeg.org 官方連結的 macOS 來源）。
#   evermeet 不提供 checksum 檔，下面的 SHA-256 是實測後 pin 住的值；
#   該 build 為 x86_64 + GPL（含 libx264），Apple Silicon 上以 Rosetta 2 執行。
#   想要原生 arm64，請改用 Homebrew：brew install ffmpeg，
#   並在 ScreenCutA 設定把 ffmpeg 路徑指到 /opt/homebrew/bin/ffmpeg
#   （Intel Mac 為 /usr/local/bin/ffmpeg），見 README。
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p ffmpeg

BTBN_TAG="autobuild-2026-11-30-12-45"
BTBN_VERSION="n8.1.3-1018-g945159fc5b"
EVERMEET_VERSION="9.0"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/screencuta-ffmpeg.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

# download <url> <expected-sha256> <outfile>
download() {
  echo "下載 $1 ..."
  curl --fail --location --retry 3 --output "$3" "$1"
  actual="$(sha256_of "$3")"
  if [ "$actual" != "$2" ]; then
    echo "錯誤：SHA-256 不符，拒絕安裝。" >&2
    echo "  預期：$2" >&2
    echo "  實際：$actual" >&2
    echo "檔案可能損毀或上游已更換；請勿手動略過，先確認來源。" >&2
    exit 1
  fi
  echo "SHA-256 驗證通過：$actual"
}

case "$(uname -s)" in
  Linux)
    case "$(uname -m)" in
      x86_64)
        asset="ffmpeg-${BTBN_VERSION}-linux64-lgpl-8.1.tar.xz"
        sha="254dbd9798cfd2248168239121a3385f06c6d41919051ebe11a5317c2ac2af5e"
        ;;
      aarch64|arm64)
        asset="ffmpeg-${BTBN_VERSION}-linuxarm64-lgpl-8.1.tar.xz"
        sha="7bb6b61d7b6883f65ad77a674872e2884cbac6de4537bea9d7c99c99642c207c"
        ;;
      *)
        echo "不支援的 Linux 架構：$(uname -m)。請用套件管理器安裝：sudo apt install ffmpeg" >&2
        exit 1
        ;;
    esac
    url="https://github.com/BtbN/FFmpeg-Builds/releases/download/${BTBN_TAG}/${asset}"
    download "$url" "$sha" "$tmp/ffmpeg.tar.xz"
    tar -xJf "$tmp/ffmpeg.tar.xz" -C "$tmp"
    bindir="$(dirname "$(find "$tmp" -type f -name ffmpeg -path '*/bin/*' | head -1)")"
    if [ -z "$bindir" ] || [ "$bindir" = "." ] || [ ! -f "$bindir/ffprobe" ]; then
      echo "錯誤：下載內容中找不到 bin/ffmpeg 與 bin/ffprobe" >&2
      exit 1
    fi
    install -m 755 "$bindir/ffmpeg" ffmpeg/ffmpeg
    install -m 755 "$bindir/ffprobe" ffmpeg/ffprobe
    ;;
  Darwin)
    case "$(uname -m)" in
      x86_64) ;;
      arm64)
        echo "注意：evermeet.cx 只有 x86_64 build，Apple Silicon 上以 Rosetta 2 執行；"
        echo "想要原生 arm64 建議改用：brew install ffmpeg（見 README 設定路徑說明）。"
        ;;
      *)
        echo "不支援的 macOS 架構：$(uname -m)" >&2
        exit 1
        ;;
    esac
    echo "注意：evermeet build 為 GPL（含 libx264），與 Linux/Windows 的 LGPL build 不同；"
    echo "自行使用沒問題，散布時請遵守 GPL。ScreenCutA 本身不散布 ffmpeg。"
    download "https://evermeet.cx/ffmpeg/ffmpeg-${EVERMEET_VERSION}.zip" \
      "b1bd0cbaa0c889a08589dc1d14e4a08eebf425b8726c31a7e270e08552d0f271" \
      "$tmp/ffmpeg.zip"
    download "https://evermeet.cx/ffmpeg/ffprobe-${EVERMEET_VERSION}.zip" \
      "66a5102de63ce1c6a203d05a463ac836100eba9403d16968674366de17452da6" \
      "$tmp/ffprobe.zip"
    unzip -o -q "$tmp/ffmpeg.zip" -d "$tmp/ffmpeg-out"
    unzip -o -q "$tmp/ffprobe.zip" -d "$tmp/ffprobe-out"
    install -m 755 "$tmp/ffmpeg-out/ffmpeg" ffmpeg/ffmpeg
    install -m 755 "$tmp/ffprobe-out/ffprobe" ffmpeg/ffprobe
    ;;
  *)
    echo "不支援的平台：$(uname -s)。請手動安裝 ffmpeg 並確認在 PATH 中。" >&2
    exit 1
    ;;
esac

# checksum 通過並安裝後才執行驗證
./ffmpeg/ffmpeg -version | head -1
./ffmpeg/ffprobe -version | head -1
echo "完成：$(pwd)/ffmpeg"
