#!/bin/sh
# Builds "Rogeha Reader.app" into artifacts/ for this Mac, signed ad hoc for testing on this Mac, so it can be
# opened from Finder: double-click a PDF with Open With, or drop one on the Dock icon. As in Rogeha Capture.
#
#   tools/bundle-mac.sh
#
# Not yet: the app icon, the App Store sandbox, and signing for distribution (those come with the Mac App
# Store package, and need the owner's go-ahead). The bundle identifier is the one Rogeha Capture's pattern
# gives; it is registered nowhere until then.
set -eu
cd "$(dirname "$0")/.."

name="Rogeha Reader"
exe="rogeha-reader"
bundle_id="com.rogehastudio.reader"
version="$(sed -n 's/^version = "\([0-9]*\.[0-9]*\)\..*"/\1/p' Cargo.toml | head -1)"
build=${BUILD_NUMBER:-$(git rev-list --count HEAD 2>/dev/null || echo 0)}

cargo build --release
app="artifacts/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/release/$exe" "$app/Contents/MacOS/$exe"
# The assistant's helper is started from next to the reader (agent_host.rs).
cp target/release/rogeha-agent "$app/Contents/MacOS/rogeha-agent"

# One document type per kind of file the reader opens (mac/mod.rs, EXTENSIONS); PDF and EPUB by their
# system types too, so Finder lists the reader under Open With for them.
doc_type() { # name, role rank, extensions..., [uti]
    printf '        <dict>\n            <key>CFBundleTypeName</key><string>%s</string>\n' "$1"
    printf '            <key>CFBundleTypeRole</key><string>Viewer</string>\n            <key>LSHandlerRank</key><string>%s</string>\n' "$2"
    printf '            <key>CFBundleTypeExtensions</key><array>'
    shift 2
    uti=""
    for e in "$@"; do
        case "$e" in *.*) uti="$e" ;; *) printf '<string>%s</string>' "$e" ;; esac
    done
    printf '</array>\n'
    [ -n "$uti" ] && printf '            <key>LSItemContentTypes</key><array><string>%s</string></array>\n' "$uti"
    printf '        </dict>\n'
}
types="$(doc_type "PDF document" Alternate pdf com.adobe.pdf
doc_type "EPUB book" Alternate epub org.idpf.epub-container
doc_type "XPS document" Alternate xps oxps
doc_type "Comic book" Alternate cbz
doc_type "FictionBook" Alternate fb2
doc_type "MOBI book" Alternate mobi
doc_type "SVG picture" None svg
doc_type "Plain text" None txt)"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$name</string>
    <key>CFBundleDisplayName</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>$bundle_id</string>
    <key>CFBundleExecutable</key><string>$exe</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
    <key>CFBundleShortVersionString</key><string>$version.$build</string>
    <key>CFBundleVersion</key><string>$build</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>© 2026 Rogeha Studio. AGPL-3.0-or-later.</string>
    <key>CFBundleDocumentTypes</key>
    <array>
$types
    </array>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null

codesign --force --sign - --identifier "$bundle_id" "$app/Contents/MacOS/rogeha-agent"
codesign --force --sign - --identifier "$bundle_id" "$app"
# Tell Launch Services about it, so Finder offers it under Open With at once.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app" || true
echo "$app: $(du -sh "$app" | cut -f1)"
