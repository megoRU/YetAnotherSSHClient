#!/usr/bin/env bash
set -euo pipefail
version=${1:?version}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
app="$work/YASSH Client.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" release
install -m755 src-gpui/target/release/yassh-client "$app/Contents/MacOS/yassh-client"
cp src-gpui/icons/icon.icns "$app/Contents/Resources/"
cp installer/Info.plist "$app/Contents/"
for field in CFBundleVersion CFBundleShortVersionString; do
  plutil -insert "$field" -string "$version" "$app/Contents/Info.plist"
done
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"
COPYFILE_DISABLE=1 tar -czf release/YASSH-Client-macos-arm64.app.tar.gz -C "$work" "YASSH Client.app"
ln -s /Applications "$work/Applications"
hdiutil create -volname "YASSH Client" -srcfolder "$work" -format UDZO release/YASSH-Client-macos-arm64.dmg
