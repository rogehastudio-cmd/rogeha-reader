#!/bin/sh
# Generates a macOS .icns app icon from package/store-logos/RogehaReader-2160.png using sips and iconutil.
#
#   tools/make-mac-icon.sh <output.icns>
set -eu
cd "$(dirname "$0")/.."

out="${1:?usage: tools/make-mac-icon.sh <output.icns>}"
src="package/store-logos/RogehaReader-2160.png"
if [ ! -f "$src" ]; then
    echo "error: icon source not found: $src" >&2
    exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
iconset="$tmp/AppIcon.iconset"
mkdir -p "$iconset"

make_size() { # pixels, filename
    sips -z "$1" "$1" "$src" --out "$iconset/$2" >/dev/null
}

make_size 16   icon_16x16.png
make_size 32   icon_16x16@2x.png
make_size 32   icon_32x32.png
make_size 64   icon_32x32@2x.png
make_size 128  icon_128x128.png
make_size 256  icon_128x128@2x.png
make_size 256  icon_256x256.png
make_size 512  icon_256x256@2x.png
make_size 512  icon_512x512.png
make_size 1024 icon_512x512@2x.png

mkdir -p "$(dirname "$out")"
iconutil -c icns "$iconset" -o "$out"
