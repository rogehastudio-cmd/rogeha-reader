#!/bin/sh
# Builds "Rogeha Reader.app" into artifacts/ for macOS, with AppIcon.icns, Info.plist document types,
# and bundled rogeha-agent.
#
#   tools/bundle-mac.sh                     # ad-hoc signed bundle for local testing
#   tools/bundle-mac.sh --sandbox           # apply App Sandbox entitlements
#   tools/bundle-mac.sh --dmg               # also create artifacts/Rogeha-Reader-<ver>.dmg
#   SIGN_IDENTITY="Developer ID Application: ..." tools/bundle-mac.sh --dmg
#                                           # hardened-runtime signing for notarization & distribution
set -eu
cd "$(dirname "$0")/.."

sandbox=0
make_dmg=0
sign_id="${SIGN_IDENTITY:--}"
while [ $# -gt 0 ]; do
    case "$1" in
        --sandbox) sandbox=1 ;;
        --dmg) make_dmg=1 ;;
        --sign) shift; sign_id="${1:?--sign requires an identity}" ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

name="Rogeha Reader"
exe="rogeha-reader"
bundle_id="com.rogehastudio.reader"
version="$(sed -n 's/^version = "\([0-9]*\.[0-9]*\)\..*"/\1/p' Cargo.toml | head -1)"
build=${BUILD_NUMBER:-$(git rev-list --count HEAD 2>/dev/null || echo 0)}
full_version="$version.$build"

cargo build --release
app="artifacts/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/release/$exe" "$app/Contents/MacOS/$exe"
# The assistant's helper is started from next to the reader (agent_host.rs).
cp target/release/rogeha-agent "$app/Contents/MacOS/rogeha-agent"

# Generate AppIcon.icns from the high-res Rogeha Reader logo.
sh tools/make-mac-icon.sh "$app/Contents/Resources/AppIcon.icns"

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
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
    <key>CFBundleShortVersionString</key><string>$full_version</string>
    <key>CFBundleVersion</key><string>$build</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
    <key>NSHumanReadableCopyright</key><string>© 2026 Rogeha Studio. AGPL-3.0-or-later.</string>
    <key>CFBundleDocumentTypes</key>
    <array>
$types
    </array>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null

# Sign the helper first, then the app bundle (hardened runtime + timestamp when using a real identity).
sign_flags="--force --sign"
runtime_flags=""
if [ "$sign_id" != "-" ]; then
    runtime_flags="--options runtime --timestamp"
fi

if [ "$sandbox" -eq 1 ]; then
    plutil -lint package/macos/RogehaAgent.entitlements >/dev/null
    plutil -lint package/macos/RogehaReader.entitlements >/dev/null
    # shellcheck disable=SC2086
    codesign $sign_flags "$sign_id" $runtime_flags --identifier "$bundle_id.agent" \
        --entitlements package/macos/RogehaAgent.entitlements "$app/Contents/MacOS/rogeha-agent"
    # shellcheck disable=SC2086
    codesign $sign_flags "$sign_id" $runtime_flags --identifier "$bundle_id" \
        --entitlements package/macos/RogehaReader.entitlements "$app"
else
    # shellcheck disable=SC2086
    codesign $sign_flags "$sign_id" $runtime_flags --identifier "$bundle_id.agent" "$app/Contents/MacOS/rogeha-agent"
    # shellcheck disable=SC2086
    codesign $sign_flags "$sign_id" $runtime_flags --identifier "$bundle_id" "$app"
fi

codesign --verify --deep --strict "$app"
# Tell Launch Services about it, so Finder offers it under Open With at once.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app" || true
echo "$app: $(du -sh "$app" | cut -f1)"

if [ "$make_dmg" -eq 1 ]; then
    dmg="artifacts/Rogeha-Reader-$full_version.dmg"
    rm -f "$dmg"
    stage="$(mktemp -d)"
    trap 'rm -rf "$stage"' EXIT
    cp -R "$app" "$stage/$name.app"
    ln -s /Applications "$stage/Applications"
    hdiutil create -volname "$name" -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null
    echo "$dmg: $(du -sh "$dmg" | cut -f1)"
fi
