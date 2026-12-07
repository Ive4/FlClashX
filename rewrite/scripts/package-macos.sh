#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != Darwin || $# != 1 ]]; then
  echo 'Usage on macOS: bash rewrite/scripts/package-macos.sh OUTPUT_DIRECTORY' >&2
  exit 2
fi
case "$(uname -m)" in
  arm64) arch=arm64; target=aarch64-apple-darwin ;;
  x86_64) arch=x86_64; target=x86_64-apple-darwin ;;
  *) echo 'Unsupported macOS architecture' >&2; exit 2 ;;
esac

if [[ -e "$1" ]]; then
  echo "Choose a new output directory: $1" >&2
  exit 2
fi
output_parent="$(cd "$(dirname "$1")" && pwd -P)"
output="$output_parent/$(basename "$1")"
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
if [[ "$CARGO_TARGET_DIR" != /* ]]; then
  export CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"
fi
export APPLE_SIGNING_IDENTITY="${APPLE_SIGNING_IDENTITY:--}"
work="$(mktemp -d "${TMPDIR:-/tmp}/flclashx-dmg.XXXXXXXX")"
mount="$work/image"
attached=false
cleanup() {
  if "$attached" && ! hdiutil detach "$mount"; then
    return
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

CI=true npm exec -- tauri build --ci --target "$target" --bundles dmg \
  --config src-tauri/tauri.core.conf.json -- --locked

shopt -s nullglob
images=("$CARGO_TARGET_DIR/$target/release/bundle/dmg/"*.dmg)
if [[ "${#images[@]}" != 1 ]]; then
  echo "Expected one DMG for $target" >&2
  exit 1
fi
image="${images[0]}"
hdiutil verify "$image"
mkdir "$mount"
hdiutil attach "$image" -readonly -nobrowse -mountpoint "$mount" > /dev/null
attached=true

app="$mount/FlClashX.app"
plist="$app/Contents/Info.plist"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist")" = com.follow.clash.rewrite
executable="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$plist")"
lipo -verify_arch "$arch" "$app/Contents/MacOS/$executable"
lipo -verify_arch "$arch" "$app/Contents/MacOS/FlClashCore"
codesign --verify --deep --strict "$app"
hdiutil detach "$mount"
attached=false

mkdir "$output"
cp "$image" "$output/"
(
  cd "$output"
  shasum -a 256 -- "$(basename "$image")" > SHA256SUMS.txt
)
