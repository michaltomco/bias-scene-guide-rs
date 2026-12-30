#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

OUT_DIR="$REPO_ROOT/dist/usb-stage"
BIAS_INSTALLER="${MAPLE_BIAS_INSTALLER:-$HOME/Downloads/BIAS_FX_2_Windows64bit_v2_7_0_6600.exe}"
LOOPMIDI_INSTALLER=""
SLUG="pneuma"
BANK_UUID="6683CD2A-39D9-EEC0-6510-369203A24FFE"
MAX_MB=1950

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]
  --out <dir>                 Staging directory (default: dist/usb-stage)
  --bias-installer <path>     Path to local BIAS FX 2 Windows installer
  --no-bias-installer         Skip bundling BIAS FX 2 installer
  --loopmidi-installer <path> Optional path to local loopMIDI installer
  --slug <slug>               Song slug to bundle (default: pneuma)
EOF
}

INCLUDE_BIAS=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT_DIR="$2"
      shift 2
      ;;
    --bias-installer)
      BIAS_INSTALLER="$2"
      INCLUDE_BIAS=1
      shift 2
      ;;
    --no-bias-installer)
      INCLUDE_BIAS=0
      shift
      ;;
    --loopmidi-installer)
      LOOPMIDI_INSTALLER="$2"
      shift 2
      ;;
    --slug)
      SLUG="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

command -v jq >/dev/null 2>&1 || { echo "error: jq is required" >&2; exit 1; }

SONG_SRC="$HOME/Documents/BIAS-FX2/songs/$SLUG"
SONGS_JSON_SRC="$REPO_ROOT/data/songs.json"
MIDI_JSON_SRC="$REPO_ROOT/data/midi.json"
BIAS_GP_SRC="$HOME/Games/bias-fx2/drive_c/users/steamuser/Documents/PositiveGrid/BIAS_FX2/GlobalPresets"
BANK_SRC="$BIAS_GP_SRC/$BANK_UUID"

[[ -d "$SONG_SRC" ]] || { echo "error: song directory missing: $SONG_SRC" >&2; exit 1; }
[[ -f "$SONGS_JSON_SRC" ]] || { echo "error: songs.json missing: $SONGS_JSON_SRC" >&2; exit 1; }
[[ -f "$MIDI_JSON_SRC" ]] || { echo "error: midi.json missing: $MIDI_JSON_SRC" >&2; exit 1; }
[[ -d "$BANK_SRC" ]] || { echo "error: AI Bass bank missing: $BANK_SRC" >&2; exit 1; }

echo "==> Staging private Windows USB bundle in $OUT_DIR..."
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/songs/$SLUG" "$OUT_DIR/pneuma-presets/$BANK_UUID" "$OUT_DIR/installers"

# 1. Copy the song's Audio Mixes (.flac) and Guitar Pro tab (exclude playalong/ takes).
shopt -s nullglob
flac_files=("$SONG_SRC"/*.flac)
if [[ ${#flac_files[@]} -eq 0 ]]; then
  echo "error: no FLAC Audio Mixes found in $SONG_SRC" >&2
  exit 1
fi
cp -a "${flac_files[@]}" "$OUT_DIR/songs/$SLUG/"

tab_files=("$SONG_SRC"/tab.*)
if [[ ${#tab_files[@]} -eq 0 ]]; then
  echo "error: no tab.* file found in $SONG_SRC" >&2
  exit 1
fi
cp -a "${tab_files[@]}" "$OUT_DIR/songs/$SLUG/"

# 2. Write filtered songs.json containing only this song and its preset_links.
jq --arg slug "$SLUG" '{
  preset_links: ((.preset_links // {}) | with_entries(select(.value == $slug))),
  preset_tab_parts: ((.preset_tab_parts // {}) | with_entries(select(.key as $k | ((.value) != null)))),
  songs: [(.songs // [])[] | select(.slug == $slug)]
}' "$SONGS_JSON_SRC" > "$OUT_DIR/songs/songs.json"

song_count="$(jq '.songs | length' "$OUT_DIR/songs/songs.json")"
if [[ "$song_count" -ne 1 ]]; then
  echo "error: expected 1 song entry for '$SLUG' in songs.json, found $song_count" >&2
  exit 1
fi

# 3. Stage AI Bass bank metadata + Pneuma custom presets + midi.json.
if [[ -f "$BIAS_GP_SRC/bank.json" ]]; then
  jq --arg id "$BANK_UUID" '{
    LiveBanks: [(.LiveBanks // [])[] | select(.bank_folder == $id)]
  }' "$BIAS_GP_SRC/bank.json" > "$OUT_DIR/pneuma-presets/banks.json"
else
  jq -n --arg id "$BANK_UUID" '{
    LiveBanks: [{ bank_folder: $id, bank_name: "AI Bass", is_factory: false }]
  }' > "$OUT_DIR/pneuma-presets/banks.json"
fi

mapfile -t PRESET_UUIDS < <(
  jq -r --arg slug "$SLUG" '
    (.LivePresets // [])[]
    | select((.preset_name // "" | ascii_downcase) | contains($slug))
    | .preset_uuid
  ' "$BANK_SRC/preset.json"
)
if [[ ${#PRESET_UUIDS[@]} -eq 0 ]]; then
  echo "error: no presets matching '$SLUG' found in $BANK_SRC/preset.json" >&2
  exit 1
fi

for uuid in "${PRESET_UUIDS[@]}"; do
  if [[ ! -d "$BANK_SRC/$uuid" ]]; then
    echo "error: preset folder missing for UUID $uuid under $BANK_SRC" >&2
    exit 1
  fi
  cp -a "$BANK_SRC/$uuid" "$OUT_DIR/pneuma-presets/$BANK_UUID/"
done

jq --arg slug "$SLUG" '{
  LivePresets: [
    (.LivePresets // [])[]
    | select((.preset_name // "" | ascii_downcase) | contains($slug))
  ]
}' "$BANK_SRC/preset.json" > "$OUT_DIR/pneuma-presets/$BANK_UUID/preset.json"

cp -a "$MIDI_JSON_SRC" "$OUT_DIR/pneuma-presets/midi.json"

# Validate staged JSON files.
for jf in \
  "$OUT_DIR/songs/songs.json" \
  "$OUT_DIR/pneuma-presets/banks.json" \
  "$OUT_DIR/pneuma-presets/$BANK_UUID/preset.json" \
  "$OUT_DIR/pneuma-presets/midi.json"; do
  jq empty "$jf"
done

# 4. Copy optional local proprietary installers (never committed to git).
if [[ "$INCLUDE_BIAS" -eq 1 && -f "$BIAS_INSTALLER" ]]; then
  cp -a "$BIAS_INSTALLER" "$OUT_DIR/installers/BIAS_FX_2_Setup.exe"
  echo "    Staged BIAS FX 2 installer: $BIAS_INSTALLER"
elif [[ "$INCLUDE_BIAS" -eq 1 ]]; then
  echo "warning: BIAS FX 2 installer not found at $BIAS_INSTALLER; skipping." >&2
fi

if [[ -n "$LOOPMIDI_INSTALLER" ]]; then
  [[ -f "$LOOPMIDI_INSTALLER" ]] || { echo "error: loopMIDI installer not found: $LOOPMIDI_INSTALLER" >&2; exit 1; }
  cp -a "$LOOPMIDI_INSTALLER" "$OUT_DIR/installers/loopMIDI_Setup.exe"
  echo "    Staged loopMIDI installer: $LOOPMIDI_INSTALLER"
fi

# 5. Enforce Inno Setup single-file size ceiling.
TOTAL_MB="$(du -sm "$OUT_DIR" | awk '{print $1}')"
echo "==> Staged $OUT_DIR:"
echo "    FLAC mixes: ${#flac_files[@]}"
echo "    Presets:    ${#PRESET_UUIDS[@]} (${PRESET_UUIDS[*]})"
echo "    Total size: ${TOTAL_MB} MB (limit: ${MAX_MB} MB)"

if (( TOTAL_MB > MAX_MB )); then
  echo "error: staged bundle (${TOTAL_MB} MB) exceeds single-file Inno Setup limit (${MAX_MB} MB)" >&2
  exit 1
fi
