#!/usr/bin/env bash
# Stamp Cargo.toml version (YYYY.M.D+HHMM in TZ or machine local time) and edition (latest supported year).
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -n "${TZ:-}" ]; then
  now=$(date -u +%s)
  version=$(TZ="$TZ" date -d "@$now" +%Y.%-m.%-d+%H%M)
  cur_year=$(TZ="$TZ" date -d "@$now" +%Y)
else
  version=$(date +%Y.%-m.%-d+%H%M)
  cur_year=$(date +%Y)
fi

detect_edition() {
  if [ -n "${CARGO_EDITION:-}" ]; then
    printf '%s\n' "$CARGO_EDITION"
    return 0
  fi

  if command -v rustc >/dev/null 2>&1; then
    local y
    for ((y = cur_year; y >= 2015; y--)); do
      if printf '' | rustc --edition "$y" - --crate-type lib -o /dev/null >/dev/null 2>&1; then
        printf '%s\n' "$y"
        return 0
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
