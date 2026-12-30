#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

MAPLE_DIST="$REPO_ROOT/dist/maple-win64"
STAGE_DIR="$REPO_ROOT/dist/usb-stage"
OUT_EXE="$REPO_ROOT/dist/Maple-Setup.exe"

[[ -f "$MAPLE_DIST/maple.exe" ]] || {
  echo "error: $MAPLE_DIST/maple.exe not found (download the maple-win64 artifact first)" >&2
  exit 1
}
[[ -d "$STAGE_DIR" ]] || {
  echo "error: $STAGE_DIR not found (run scripts/windows/stage-bundle.sh first)" >&2
  exit 1
}

echo "==> Building single-file Maple-Setup.exe via Docker (amake/innosetup)..."
docker run --rm \
  -v "$REPO_ROOT:/work" \
  -w /work \
  amake/innosetup \
  '/DMAPLE_DIST=dist\maple-win64' \
  '/DSTAGE_DIR=dist\usb-stage' \
  '/DOUT_DIR=dist' \
  scripts/windows/maple.iss

[[ -f "$OUT_EXE" ]] || {
  echo "error: expected output not created: $OUT_EXE" >&2
  exit 1
}
ls -lh "$OUT_EXE"
echo "==> Done! Copy $OUT_EXE to your USB drive."
