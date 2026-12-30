#!/usr/bin/env bash
# Assemble the self-contained MyMeeting folder from a release build.
#
#   scripts/package-portable.sh [output-dir]
#
# Expects (from the repo root):
#   target/release/mymeeting.exe       npx pnpm@10 tauri build --no-bundle   (in frontend/)
#   target/release/llama-helper.exe    cargo build -p llama-helper --release
# The output folder runs from anywhere: all data goes to <folder>\data.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/dist/MyMeeting}"
REL="$ROOT/target/release"
TAURI="$ROOT/frontend/src-tauri"
VS_ROOTS=("/c/Program Files (x86)/Microsoft Visual Studio" "/c/Program Files/Microsoft Visual Studio")

bash "$ROOT/scripts/fetch-tinyasr.sh"

for f in "$REL/mymeeting.exe" "$REL/llama-helper.exe" "$TAURI/binaries/ffmpeg-x86_64-pc-windows-msvc.exe"; do
  [ -s "$f" ] || { echo "missing build output: $f" >&2; exit 1; }
done

mkdir -p "$OUT/data" "$OUT/templates"
cp "$REL/mymeeting.exe" "$OUT/system-broker.exe"
cp "$REL/llama-helper.exe" "$OUT/llama-helper.exe"
cp "$TAURI/binaries/ffmpeg-x86_64-pc-windows-msvc.exe" "$OUT/ffmpeg.exe"
cp "$TAURI"/binaries/onnxruntime/*.dll "$TAURI"/binaries/onnxruntime/*LICENSE* "$OUT/"
cp "$TAURI"/templates/*.json "$OUT/templates/"
# TinyASR speech model, next to the exe so first start needs no download.
mkdir -p "$OUT/models/tinyasr"
cp "$TAURI"/models/tinyasr/{en-ru-uk.tzf,silero_vad.onnx} "$OUT/models/tinyasr/"
cp "$ROOT/vendor/tinyasr/LICENSE" "$OUT/models/tinyasr/LICENSE.txt"
cp "$ROOT/LICENSE.md" "$OUT/LICENSE.md"

# Microsoft C++ runtime, app-local, so no Visual C++ Redistributable install is needed.
crt_dir=$(find "${VS_ROOTS[@]}" -maxdepth 8 -type d -path "*/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT" 2>/dev/null | sort | tail -1 || true)
if [ -n "$crt_dir" ]; then
  cp "$crt_dir"/*.dll "$OUT/"
else
  echo "warning: Visual C++ runtime DLLs not found; target PCs will need the VC++ Redistributable" >&2
fi

# The marker makes MyMeeting keep everything in .\data (even if data is emptied).
printf 'MyMeeting portable: all data is stored in the data folder next to this file.\n' > "$OUT/portable.txt"

cat > "$OUT/README.txt" <<'EOF'
MyMeeting (portable)

Run system-broker.exe. Nothing is installed: meetings, recordings, summaries,
settings, API keys and downloaded AI models are all stored in the "data"
folder here. Offline English transcription (TinyASR) is included in "models".
To move MyMeeting, copy this whole folder. To remove it, delete the folder.

Needs Windows 10 or 11 (64-bit) with the Microsoft Edge WebView2 runtime,
which Windows 11 already includes.
EOF

echo "Portable folder ready: $OUT"
du -sh "$OUT" 2>/dev/null || true
