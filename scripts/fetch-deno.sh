#!/usr/bin/env bash
# Downloads the pinned Deno runtime for Windows and checks it against the official SHA-256 digest.
# Usage: scripts/fetch-deno.sh <output-dir>
set -euo pipefail
outdir="${1:?output dir}"
root="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck disable=SC1091
source "$root/third_party/deno.pins"
mkdir -p "$outdir"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

curl --fail --location --silent --show-error \
  "https://github.com/denoland/deno/releases/download/${DENO_VERSION}/deno-x86_64-pc-windows-msvc.zip" -o "$tmp/deno.zip"
got="$(sha256sum "$tmp/deno.zip" | cut -d' ' -f1)"
if [ "$got" != "$SHA256_WINDOWS_X64" ]; then
  echo "SHA-256 mismatch for Deno ${DENO_VERSION}: expected $SHA256_WINDOWS_X64, got $got" >&2
  echo "Verify the official denoland/deno release asset before updating third_party/deno.pins." >&2
  exit 1
fi

# GitHub's Windows runner uses Git Bash but does not guarantee that unzip is installed.
# Prefer unzip where available; otherwise use the inbox PowerShell Expand-Archive command.
if command -v unzip >/dev/null 2>&1; then
  unzip -q -o "$tmp/deno.zip" deno.exe -d "$outdir"
elif command -v powershell.exe >/dev/null 2>&1 && command -v cygpath >/dev/null 2>&1; then
  mkdir -p "$tmp/unpacked"
  zip_win="$(cygpath -w "$tmp/deno.zip")"
  extract_win="$(cygpath -w "$tmp/unpacked")"
  powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \
    "Expand-Archive -LiteralPath '$zip_win' -DestinationPath '$extract_win' -Force"
  test -s "$tmp/unpacked/deno.exe" || { echo "deno.exe was not found in the verified archive" >&2; exit 1; }
  cp "$tmp/unpacked/deno.exe" "$outdir/deno.exe"
else
  echo "Neither unzip nor the Windows PowerShell archive tools are available." >&2
  exit 1
fi

test -s "$outdir/deno.exe"
echo "Deno ${DENO_VERSION} for Windows verified ($got)"
echo "Deno (MIT license) from https://github.com/denoland/deno" > "$outdir/Deno-NOTICE.txt"
