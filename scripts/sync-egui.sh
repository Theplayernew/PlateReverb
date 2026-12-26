#!/usr/bin/env bash
# Lock our egui to the version nice-plug-egui uses. Only Cargo.lock changes.
set -euo pipefail
cd "$(dirname "$0")/.."
egui_of() { cargo tree -p "$1" --depth 1 --prefix none -e normal | tr -d '\r' | sed -n 's/^egui v\([^ ]*\).*/\1/p'; }
want=$(egui_of nice-plug-egui)
have=$(egui_of plate_reverb)
[ -n "$want" ] && [ -n "$have" ] || { echo "egui version not found" >&2; exit 1; }
[ "$want" = "$have" ] || cargo update -p "egui@$have" --precise "$want"
