#!/usr/bin/env bash
# macOS linker driver: clang, linking with mold when it is installed. `ld64.mold`,
# the name clang looks for on macOS, exists only since mold 3.1 added Mach-O support.
set -euo pipefail

CC_BIN=/opt/homebrew/opt/llvm/bin/clang
[[ -x "${CC_BIN}" ]] || CC_BIN=clang

if command -v ld64.mold >/dev/null 2>&1; then
  exec "${CC_BIN}" -fuse-ld=mold "$@"
fi
exec "${CC_BIN}" "$@"
