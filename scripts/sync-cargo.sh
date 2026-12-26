#!/usr/bin/env bash
# Stamp Cargo.toml version (YYYY.M.D+HHMM in TZ or machine local time) and edition (latest supported year).
set -euo pipefail
cd "$(dirname "$0")/.."

format_time() {
  local fmt="$1"
  if [ -n "${TZ:-}" ]; then
    local now
    now=$(date -u +%s)
    if date -u -d "@$now" +"$fmt" >/dev/null 2>&1; then
      TZ="$TZ" date -d "@$now" +"$fmt"
    else
      TZ="$TZ" date -r "$now" +"$fmt"
    fi
  else
    date +"$fmt"
  fi
}

version=$(format_time '%Y.%-m.%-d+%H%M')
cur_year=$(format_time '%Y')

detect_edition() {
  if [ -n "${CARGO_EDITION:-}" ]; then
    printf '%s\n' "$CARGO_EDITION"
    return 0
  fi

  local tmp_dir
  tmp_dir=$(mktemp -d)
  trap 'rm -rf "$tmp_dir"' RETURN

  if command -v rustc >/dev/null 2>&1; then
    local y
    for ((y = cur_year; y >= 2015; y--)); do
      if printf 'pub fn _probe() {}\n' | rustc --edition "$y" --crate-type lib -o "$tmp_dir/probe.rlib" - >/dev/null 2>&1; then
        cat >"$tmp_dir/Cargo.toml" <<EOF
[package]
name = "edition_probe"
version = "0.0.0"
edition = "$y"
EOF
        mkdir -p "$tmp_dir/src"
        : >"$tmp_dir/src/lib.rs"
        if cargo metadata --manifest-path "$tmp_dir/Cargo.toml" --format-version 1 --no-deps >/dev/null 2>&1; then
          printf '%s\n' "$y"
          return 0
        fi
      fi
    done
  fi

  printf '%s\n' "$cur_year"
}

edition=$(detect_edition)

VERSION="$version" EDITION="$edition" perl -pi -e '
  s/^version = .*/version = "$ENV{VERSION}"/;
  s/^edition = .*/edition = "$ENV{EDITION}"/;
' Cargo.toml
