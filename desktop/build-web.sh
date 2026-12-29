#!/usr/bin/env bash
# Builds the web app into apps/web/dist from a clean checkout: dependencies, the wasm engines,
# then Vite. The desktop app serves that folder.
#
#   desktop/build-web.sh            everything
#   desktop/build-web.sh --ui       only the Vite build (the engines are already built)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tools="$root/.tools"
web="$root/apps/web"
core="$web/src/lib/core"
export PATH="$tools/bin:$tools/node_modules/.bin:$PATH"

if ! command -v bun >/dev/null; then
  npm install --prefix "$tools" bun@1.3.5
fi
cd "$root"
bun install --ignore-scripts

if [[ "${1:-}" != "--ui" ]]; then
  if ! command -v wasm-pack >/dev/null; then
    cargo install wasm-pack --root "$tools" --locked
  fi

  # engine <crate folder> <output folder> <name> [simd] [wasm-pack options...]
  engine() {
    local crate="$1" out="$2" name="$3" simd="$4"
    shift 4
    local flags=""
    [[ "$simd" == simd ]] && flags="-C target-feature=+simd128"
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="$flags" \
      wasm-pack build "$root/crates/$crate" --target web --out-dir "$out" ${name:+--out-name "$name"} "$@"
  }

  engine databases/database_sql/database_sql_wasm "$core/database-sql/wasm" database_sql - --release
  engine types/primitives/natural_time "$core/natural-time/wasm" "" - --release
  engine passwords/import/password_import_wasm "$core/password-import/wasm" "" - --release
  engine engines/pptx/pptx_engine_wasm "$core/pptx-engine/wasm" pptx_engine simd --release
  engine engines/docx/docx_engine_wasm "$core/docx-engine/wasm" docx_engine simd --release
  engine engines/fig/fig_engine_wasm "$core/fig-engine/wasm" fig_engine simd --profile fig-engine-wasm
  engine engines/psd/psd_engine_wasm "$core/psd-engine/wasm" psd_engine simd --profile psd-engine-wasm
  engine engines/illustrator/ai_engine_wasm "$core/ai-engine/wasm" ai_engine simd --profile ai-engine-wasm
fi

cd "$web"
rm -rf dist
NODE_OPTIONS="--max-old-space-size=8192" MODE=production NODE_ENV=production \
  bunx --bun vite build -c vite.config.ts
# Source maps are for upstream's error reporting; they would triple the app.
find dist -name '*.map' -delete
echo "web build: $web/dist ($(du -sh dist | cut -f1))"
