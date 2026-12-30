#!/usr/bin/env bash
# Download the TinyASR English model into frontend/src-tauri/models/tinyasr.
#
# Models come from a fixed revision of github.com/dkaraush/tinyasr (Apache-2.0),
# the one vendor/tinyasr was copied from, and are checked against known hashes.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/frontend/src-tauri/models/tinyasr"
BASE="https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models"

fetch() { # name, sha256 of the .gz
  [ -s "$OUT/$1" ] && return 0
  curl -fL --retry 3 -o "$OUT/$1.gz" "$BASE/$1.gz"
  echo "$2 *$OUT/$1.gz" | sha256sum -c - >/dev/null || { rm -f "$OUT/$1.gz"; echo "bad checksum: $1.gz" >&2; exit 1; }
  gzip -dc "$OUT/$1.gz" > "$OUT/$1.part"
  mv "$OUT/$1.part" "$OUT/$1"
  rm -f "$OUT/$1.gz"
}

mkdir -p "$OUT"
fetch en-ru-uk.tzf    5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53
fetch silero_vad.onnx 4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13
echo "TinyASR model ready: $OUT"
