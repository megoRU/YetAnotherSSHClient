#!/usr/bin/env bash
set -euo pipefail
version=${1:?version}
out=$PWD/release
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$out"
root=$work/root
install -Dm755 src-gpui/target/release/yassh-client "$root/usr/bin/yassh-client"
install -Dm644 installer/com.yash.client.desktop "$root/usr/share/applications/com.yash.client.desktop"
for size in 32 128; do
  install -Dm644 "src-gpui/icons/${size}x${size}.png" "$root/usr/share/icons/hicolor/${size}x${size}/apps/yassh-client.png"
done
install -Dm644 src-gpui/icons/128x128@2x.png "$root/usr/share/icons/hicolor/256x256/apps/yassh-client.png"
mkdir -p "$root/usr/share/yassh-client"
echo deb > "$root/usr/share/yassh-client/package"
cp -a "$root" "$work/deb"
mkdir "$work/deb/DEBIAN"
cat > "$work/deb/DEBIAN/control" <<EOF
Package: yassh-client
Version: $version
Architecture: amd64
Maintainer: YetAnotherSSHClient Team <support@megoru.ru>
Depends: libxkbcommon0, libxkbcommon-x11-0, libvulkan1, libx11-6, libxcb1, libwayland-client0, libfontconfig1, libssl3
Description: YASSH Client - SSH and SFTP client
EOF
dpkg-deb --root-owner-group --build "$work/deb" "$out/YASSH-Client-linux-amd64.deb"
echo rpm > "$root/usr/share/yassh-client/package"
cat > "$work/yassh.spec" <<EOF
Name: yassh-client
Version: $version
Release: 1
Summary: YASSH Client - SSH and SFTP client
License: GPL-3.0-only
Requires: vulkan-loader, libxkbcommon-x11, fontconfig
%description
YASSH Client - SSH and SFTP client
%install
mkdir -p "%{buildroot}"
cp -a "$root/usr" "%{buildroot}/"
%files
/usr/bin/yassh-client
/usr/share/yassh-client
/usr/share/applications/com.yash.client.desktop
/usr/share/icons/hicolor/*/apps/yassh-client.png
EOF
rpmbuild -bb --define "_topdir $work/rpmbuild" --define 'debug_package %{nil}' "$work/yassh.spec"
cp "$work/rpmbuild/RPMS/x86_64/yassh-client-$version-1.x86_64.rpm" "$out/YASSH-Client-linux-x86_64.rpm"

app=$work/YASSH.AppDir
mkdir "$app"
cp -R "$root/usr" "$app/"
install -Dm644 installer/com.yash.client.appdata.xml "$app/usr/share/metainfo/com.yash.client.appdata.xml"
cp installer/com.yash.client.desktop "$app/"
cp src-gpui/icons/128x128@2x.png "$app/yassh-client.png"
ln -s usr/bin/yassh-client "$app/AppRun"
# Use the release metadata and check the downloaded tool before packaging.
api=https://api.github.com/repos/AppImage/appimagetool/releases/tags/continuous
curl -fsSL "$api" > "$work/tool"
read -r url digest < <(jq -r '.assets[] | select(.name == "appimagetool-x86_64.AppImage") | [.browser_download_url,.digest] | @tsv' "$work/tool")
curl -fsSL "$url" -o "$work/appimagetool"
echo "${digest#sha256:}  $work/appimagetool" | sha256sum --check
chmod +x "$work/appimagetool"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$work/appimagetool" "$app" "$out/YASSH-Client-linux-amd64.AppImage"
