#!/bin/bash
# Builds Lumen for Linux and packs it for Debian and Ubuntu (.deb), for Fedora (.rpm) and for Arch Linux (.pkg.tar.zst),
# into target/packages.
#
# A program runs where the C library is at least as new as where it was built, so releases are built on Ubuntu 24.04.
# Needs dpkg-deb, dpkg-shlibdeps, rpmbuild and makepkg, which does not run as root. With --no-build it packs what was
# built before.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/desktop/app/Cargo.toml" | head -n 1)"
id=dev.lumen.desktop
name=lumen-desktop

if [ "${1:-}" != --no-build ]; then
  (cd "$root" && cargo build --locked --release -p lumen-desktop)
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
out="$target/packages"
mkdir -p "$out"

# The files as they are on the PC.
files="$work/files"
install -Dm755 "$target/release/lumen-desktop" "$files/usr/bin/$name"
strip "$files/usr/bin/$name"
install -Dm644 "$here/$id.desktop" "$files/usr/share/applications/$id.desktop"
install -Dm644 "$root/desktop/kit/assets/32x32.png" "$files/usr/share/icons/hicolor/32x32/apps/$id.png"
install -Dm644 "$root/desktop/kit/assets/128x128.png" "$files/usr/share/icons/hicolor/128x128/apps/$id.png"
install -Dm644 "$root/website/assets/icon.svg" "$files/usr/share/icons/hicolor/scalable/apps/$id.svg"
install -d "$files/usr/share/metainfo"
sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$(date -u +%F)/" "$here/$id.metainfo.xml" > "$files/usr/share/metainfo/$id.metainfo.xml"
chmod 644 "$files/usr/share/metainfo/$id.metainfo.xml"

summary="See your Android phone's screen on this PC"
description="Shows an Android phone's screen and plays its sound over the network at home, and keeps the
phone and the PC in touch: notifications, the clipboard, and the PC's sound and screen on the phone."

# Debian and Ubuntu. What the program is linked with is looked up; the rest it opens by name while it runs.
deb="$work/deb"
cp -r "$files" "$deb"
install -Dm644 "$root/LICENSE" "$deb/usr/share/doc/$name/copyright"
mkdir -p "$work/shlibs/debian"
printf 'Source: %s\n\nPackage: %s\nArchitecture: amd64\n' "$name" "$name" > "$work/shlibs/debian/control"
linked="$(cd "$work/shlibs" && dpkg-shlibdeps -O "$deb/usr/bin/$name" | sed -n 's/^shlibs:Depends=//p')"
mkdir "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: $name
Version: $version
Architecture: amd64
Maintainer: Beelzebub <65181309+Beelzebub2@users.noreply.github.com>
Homepage: https://phonedesksync.rrmtools.uk
Section: net
Priority: optional
Installed-Size: $(du -sk "$files" | cut -f 1)
Depends: $linked, libegl1, libgles2, libwayland-client0, libwayland-egl1, libwayland-cursor0, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-pipewire, xdg-utils
Recommends: gstreamer1.0-libav, gstreamer1.0-plugins-ugly, pipewire-pulse, wireplumber, xdg-desktop-portal, va-driver-all
Description: $summary
$(printf '%s\n' "$description" | sed 's/^/ /')
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/${name}_${version}_amd64.deb"

# Fedora. rpmbuild finds what the program is linked with by itself.
cat > "$work/lumen.spec" <<SPEC
Name: $name
Version: $version
Release: 1
Summary: $summary
License: GPL-3.0-only
URL: https://phonedesksync.rrmtools.uk
Requires: libglvnd-egl
Requires: libglvnd-gles
Requires: libwayland-client
Requires: libwayland-egl
Requires: libwayland-cursor
Requires: libxkbcommon
Requires: libxkbcommon-x11
Requires: libX11-xcb
Requires: libXcursor
Requires: libXi
Requires: libXrandr
Requires: gstreamer1-plugins-base
Requires: gstreamer1-plugins-good
Requires: gstreamer1-plugins-bad-free
Requires: pipewire-gstreamer
Requires: xdg-utils
Recommends: gstreamer1-plugin-openh264
Recommends: gstreamer1-plugin-libav
Recommends: pipewire-pulseaudio
Recommends: wireplumber
Recommends: xdg-desktop-portal

%description
$description

%install
cp -a "$files/." "%{buildroot}/"

%files
/usr/bin/$name
/usr/share/applications/$id.desktop
/usr/share/icons/hicolor/*/apps/$id.*
/usr/share/metainfo/$id.metainfo.xml
%license LICENSE
SPEC
mkdir -p "$work/rpm/BUILD"
cp "$root/LICENSE" "$work/rpm/BUILD/LICENSE"
rpmbuild -bb --quiet \
  --define "_topdir $work/rpm" --define "_rpmdir $out" --define "_rpmfilename %{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}.rpm" \
  --define "_build_id_links none" --define "debug_package %{nil}" --define "__brp_mangle_shebangs %{nil}" \
  --define "_licensedir /usr/share/licenses" --target x86_64 \
  "$work/lumen.spec"

# Arch Linux. pacman installs nothing that is only recommended, so whatever video needs is required here. Lumen is linked
# with OpenSSL 3, which Arch keeps beside its newer one. makepkg wants a pacman to ask about what is installed, which
# does not matter for a program that is built already.
mkdir "$work/arch"
cat > "$work/arch/PKGBUILD" <<PKGBUILD
pkgname=$name
pkgver=$version
pkgrel=1
pkgdesc="$summary"
arch=(x86_64)
url=https://phonedesksync.rrmtools.uk
license=(GPL-3.0-only)
depends=(
  glibc libgcc glib2 openssl-3 alsa-lib libpipewire
  libglvnd wayland libxkbcommon libxkbcommon-x11 libx11 libxcursor libxi libxrandr
  gstreamer gst-plugins-base-libs gst-plugins-good gst-plugins-bad-libs gst-plugins-ugly
  gst-libav gst-plugin-va gst-plugin-pipewire
  hicolor-icon-theme xdg-utils
)
optdepends=(
  "pipewire-pulse: play the PC's sound on the phone"
  "xdg-desktop-portal: show the PC's screen on the phone"
  "intel-media-driver: decode video on Intel graphics"
)
options=(!strip !debug)
package() {
  cp -r "$files/." "\$pkgdir/"
}
PKGBUILD
(cd "$work/arch" && PACMAN=true CARCH=x86_64 PKGEXT=.pkg.tar.zst PKGDEST="$out" \
  PACKAGER="Beelzebub <65181309+Beelzebub2@users.noreply.github.com>" makepkg --nodeps --force)

ls -l "$out"
