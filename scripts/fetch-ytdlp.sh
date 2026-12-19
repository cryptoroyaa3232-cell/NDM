#!/usr/bin/env bash
# Downloads the pinned yt-dlp build for a platform and verifies its SHA-256.
# Usage: scripts/fetch-ytdlp.sh <windows-x64|windows-arm64|linux-x64> <output-dir>
set -euo pipefail
platform="${1:?platform}"; outdir="${2:?output dir}"
root="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck disable=SC1091
source "$root/third_party/yt-dlp.pins"
case "$platform" in
  windows-x64)   asset="yt-dlp.exe";        want="$SHA256_WINDOWS_X64";   out="yt-dlp.exe" ;;
  windows-arm64) asset="yt-dlp_arm64.exe";  want="$SHA256_WINDOWS_ARM64"; out="yt-dlp.exe" ;;
  linux-x64)     asset="yt-dlp_linux";      want="$SHA256_LINUX_X64";     out="yt-dlp" ;;
  *) echo "unknown platform: $platform" >&2; exit 2 ;;
esac
mkdir -p "$outdir"
curl --fail --location --silent --show-error \
  "https://github.com/yt-dlp/yt-dlp/releases/download/${VERSION}/${asset}" -o "$outdir/$out"
got="$(sha256sum "$outdir/$out" | cut -d' ' -f1)"
if [ "$got" != "$want" ]; then
  echo "SHA-256 mismatch for $asset: expected $want, got $got" >&2
  rm -f "$outdir/$out"
  exit 1
fi
chmod +x "$outdir/$out" || true
echo "$asset ${VERSION} verified ($got)"
