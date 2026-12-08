#!/usr/bin/env bash
# Production packaging fails closed; local development uses pnpm tauri build.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 scripts/verify-readiness.py "${READINESS_REPORT_PATH:-release/readiness.json}"
: "${APPLE_SIGNING_IDENTITY:?Set a Developer ID Application identity}"
[[ "$APPLE_SIGNING_IDENTITY" == "Developer ID Application:"* ]] || { echo "Production requires Developer ID Application signing" >&2; exit 1; }
if [[ -n "${APPLE_ID:-}" && -n "${APPLE_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
  :
elif [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_ISSUER:-}" && -n "${APPLE_API_KEY_PATH:-}" ]]; then
  :
else
  echo "Notarization credentials are required" >&2
  exit 1
fi
pnpm install --frozen-lockfile
build_args=(--target aarch64-apple-darwin --bundles dmg,app)
if python3 -c 'import json,sys; sys.exit(json.load(open("release/engine.json"))["engine"] != "whisperkit")'; then
  build_args+=(--features whisperkit)
fi
pnpm tauri build "${build_args[@]}"
app="target/aarch64-apple-darwin/release/bundle/macos/VoxFlow.app"
codesign --verify --deep --strict --verbose=2 "$app"
spctl --assess --type execute --verbose=2 "$app"
xcrun stapler validate "$app"
dmg_dir="target/aarch64-apple-darwin/release/bundle/dmg"
shopt -s nullglob
dmgs=("$dmg_dir"/VoxFlow_*.dmg)
(( ${#dmgs[@]} == 1 )) || { echo "Expected one versioned DMG" >&2; exit 1; }
xcrun stapler staple "${dmgs[0]}"
xcrun stapler validate "${dmgs[0]}"
cp "${dmgs[0]}" "$dmg_dir/VoxFlow-macos-arm64.dmg"
shasum -a 256 "$dmg_dir/VoxFlow-macos-arm64.dmg"
