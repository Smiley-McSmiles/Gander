#!/usr/bin/env bash
# ==============================================================================
# gander Multi-Platform Packaging Script (Native Rust Binary)
# Builds:
#   - Portable Linux tarball (.tar.gz) with systemd/runit auto-detecting install.sh
#   - Debian / Ubuntu package (.deb: amd64, arm64, armhf; Depends: ffmpeg)
#   - Raspberry Pi / ARM packages (arm64.deb, armhf.deb, rpi-arm.tar.gz)
#   - Fedora / RHEL / openSUSE package (.rpm) + .spec recipe
#   - Arch Linux / Arch ARM package (.pkg.tar.xz) + PKGBUILD recipe
#   - Void Linux (runit) package (.xbps) + template recipe
#   - Alpine Linux APKBUILD recipe
#   - dist/SHA256SUMS
#
#   ./package.sh                            build every target supported on this machine
#   ./package.sh --target aarch64-unknown-linux-gnu --deb
#   ./package.sh --rpi --deb                build selected targets
#   ./package.sh --help
# ==============================================================================
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$ROOT"

if [ ! -f "$ROOT/Cargo.toml" ]; then
    echo "error: Cargo.toml not found in $ROOT" >&2
    exit 1
fi

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)
if [ -z "$VERSION" ]; then
    echo "error: could not read version from Cargo.toml" >&2
    exit 1
fi

NAME=gander
DIST=$ROOT/dist
BUILD=$ROOT/build
SRCNAME=$NAME-$VERSION
URL="https://github.com/Smiley-McSmiles/Gander"
DESC="Autonomous trail-cam security camera with rpicam, sliding-window buffer, host/satellite clustering, QR triggers, Ward delivery, and Libadwaita Web UI"

log() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
ok() { printf '\033[1;32m[SUCCESS]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }
have() { command -v "$1" >/dev/null 2>&1; }
skip() { warn "$*"; exit 3; }

# Strict allowlist: NEVER package gemini.secret, *.secret, config.toml, recordings/, stills/, data/, or target/.
SRC_ITEMS=(packaging install.sh config.example.toml README.md LICENSE)

host_triple() {
    local h=""
    if have rustc; then
        h=$(rustc -vV 2>/dev/null | sed -n 's/^host: //p' | head -n1)
    fi
    if [ -n "$h" ]; then
        echo "$h"
        return
    fi
    case "$(uname -m)" in
        x86_64|amd64) echo "x86_64-unknown-linux-gnu" ;;
        aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
        armv7*) echo "armv7-unknown-linux-gnueabihf" ;;
        *) echo "x86_64-unknown-linux-gnu" ;;
    esac
}

deb_arch_for() {
    case "$1" in
        x86_64-*) echo "amd64" ;;
        aarch64-*) echo "arm64" ;;
        armv7*-*hf) echo "armhf" ;;
        armv7*) echo "armel" ;;
        *) uname -m ;;
    esac
}

rpm_arch_for() {
    case "$1" in
        x86_64-*) echo "x86_64" ;;
        aarch64-*) echo "aarch64" ;;
        armv7*) echo "armv7hl" ;;
        *) uname -m ;;
    esac
}

arch_pkg_for() {
    case "$1" in
        x86_64-*) echo "x86_64" ;;
        aarch64-*) echo "aarch64" ;;
        armv7*) echo "armv7h" ;;
        *) uname -m ;;
    esac
}

void_arch_for() {
    case "$1" in
        x86_64-*) echo "x86_64" ;;
        aarch64-*) echo "aarch64" ;;
        armv7*) echo "armv7l" ;;
        *) uname -m ;;
    esac
}

alpine_arch_for() {
    case "$1" in
        x86_64-*) echo "x86_64" ;;
        aarch64-*) echo "aarch64" ;;
        armv7*) echo "armv7" ;;
        *) uname -m ;;
    esac
}

can_cross_build() {
    local triple=$1
    local host
    host=$(host_triple)
    if [ "$triple" = "$host" ]; then
        have cargo
        return $?
    fi
    have cargo || return 1
    if have rustup; then
        rustup target list --installed 2>/dev/null | grep -qx "$triple" || return 1
    fi
    case "$triple" in
        aarch64-unknown-linux-gnu) have aarch64-linux-gnu-gcc ;;
        armv7-unknown-linux-gnueabihf) have arm-linux-gnueabihf-gcc ;;
        *) return 0 ;;
    esac
}

build_bin() {
    local triple=$1
    local host
    host=$(host_triple)
    have cargo || skip "cargo not found; cannot build release binary"
    if [ "$triple" = "$host" ] && [ -z "${EXPLICIT_TARGET:-}" ]; then
        log "building release binary (native: $triple)" >&2
        cargo build --release >&2
        echo "$ROOT/target/release/$NAME"
    else
        can_cross_build "$triple" || skip "Rust target $triple or cross-linker not installed"
        log "building release binary (target: $triple)" >&2
        cargo build --release --target "$triple" >&2
        echo "$ROOT/target/$triple/release/$NAME"
    fi
}

stage() {  # stage <destdir> <init> <bin_path>
    local dest=$1 init=$2 bin_path=$3
    rm -rf "$dest"
    mkdir -p "$dest"
    GANDER_BIN="$bin_path" DESTDIR="$dest" "$ROOT/install.sh" --prefix /usr --init "$init" --no-post >/dev/null
}

POST_COMMON='if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || :
fi'

POSTRM_COMMON='if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || :
fi'

_make_tar() {
    local triple=$1 outfile=$2 is_rpi=$3
    local bin_path
    bin_path=$(build_bin "$triple")
    local t=$BUILD/${SRCNAME}-$(arch_pkg_for "$triple")
    [ "$is_rpi" -eq 1 ] && t=$BUILD/${SRCNAME}-rpi-$(deb_arch_for "$triple")
    rm -rf "$t"
    mkdir -p "$t" "$DIST"
    for i in "${SRC_ITEMS[@]}"; do
        [ -e "$i" ] && cp -R "$i" "$t/"
    done
    cp "$bin_path" "$t/$NAME"
    if [ "$is_rpi" -eq 1 ]; then
        cp packaging/config.rpi.toml "$t/config.rpi.toml"
        cp packaging/README-RPI.md "$t/README-RPI.md"
    fi
    chmod -R u+rwX,go+rX,go-w "$t"
    chmod 755 "$t/install.sh" "$t/$NAME" "$t/packaging/init/runit/run" "$t/packaging/init/runit/log/run"
    tar -C "$BUILD" -czf "$outfile" "$(basename "$t")"
    log "  -> dist/$(basename "$outfile")"
}

build_tar() {
    local arch_tag
    arch_tag=$(arch_pkg_for "$TARGET")
    local out="$DIST/${SRCNAME}-${arch_tag}.tar.gz"
    [ -n "${PKG_TAR_DONE:-}" ] && [ -f "$out" ] && return 0
    log "tarball (general Linux: systemd + runit, $arch_tag)"
    _make_tar "$TARGET" "$out" 0
}

_pack_deb() {
    local root=$1 outfile=$2
    rm -f "$outfile"
    if have dpkg-deb; then
        dpkg-deb --root-owner-group --build "$root" "$outfile" >/dev/null
        return 0
    fi
    have ar || skip "neither dpkg-deb nor ar (binutils) found, cannot pack .deb"
    local work="$BUILD/deb-pack-$$"
    rm -rf "$work"
    mkdir -p "$work"
    printf '2.0\n' > "$work/debian-binary"
    tar --numeric-owner --owner=0 --group=0 -C "$root/DEBIAN" -czf "$work/control.tar.gz" .
    tar --numeric-owner --owner=0 --group=0 --exclude=./DEBIAN -C "$root" -czf "$work/data.tar.gz" .
    ar r "$outfile" "$work/debian-binary" "$work/control.tar.gz" "$work/data.tar.gz" >/dev/null 2>&1
    rm -rf "$work"
}

_make_deb() {
    local triple=$1 outfile=$2 is_rpi=$3
    local arch
    arch=$(deb_arch_for "$triple")
    local bin_path
    bin_path=$(build_bin "$triple")
    local root=$BUILD/deb/${NAME}_${VERSION}_${arch}
    stage "$root" all-linux "$bin_path"
    mkdir -p "$root/DEBIAN" "$root/usr/share/doc/$NAME" "$root/etc/$NAME"
    cp LICENSE "$root/usr/share/doc/$NAME/copyright"
    cp config.example.toml "$root/etc/$NAME/config.example.toml"
    [ -f "$root/usr/share/man/man1/gander.1" ] && gzip -9nf "$root/usr/share/man/man1/gander.1"
    local extra_rec=""
    local extra_desc=""
    if [ "$is_rpi" -eq 1 ]; then
        cp packaging/config.rpi.toml "$root/etc/$NAME/config.rpi.toml"
        cp packaging/README-RPI.md "$root/usr/share/doc/$NAME/README-RPI.md"
        extra_rec="rpicam-apps | libcamera-apps, "
        extra_desc="
 This Raspberry Pi / ARM build includes Pi CSI camera defaults (config.rpi.toml)
 and recommends rpicam-apps for Pi Camera Module 2/3/HQ/GS."
    fi
    local size
    size=$(du -sk "$root" | cut -f1)
    cat > "$root/DEBIAN/control" <<CTL
Package: $NAME
Version: $VERSION
Section: video
Priority: optional
Architecture: $arch
Installed-Size: $size
Depends: ffmpeg
Recommends: ${extra_rec}zbar-tools, alsa-utils, pulseaudio-utils, v4l-utils
Maintainer: Gander contributors <noreply@example.invalid>
Homepage: $URL
Description: $DESC
 Autonomous trail-cam security camera with V4L2 and Raspberry Pi rpicam
 backends, continuous sliding-window ring buffer, Host/Dumb satellite camera
 clustering, QR code trigger rules, Ward XMPP/Matrix delivery, per-camera
 audio recording & live streaming, and a Libadwaita GTK4-style Web UI.${extra_desc}
CTL
    printf '#!/bin/sh\nset -e\nif [ "$1" = configure ]; then\n%s\nfi\nexit 0\n' "$POST_COMMON" > "$root/DEBIAN/postinst"
    printf '#!/bin/sh\nset -e\nif [ "$1" = remove ] || [ "$1" = purge ]; then\n%s\nfi\nexit 0\n' "$POSTRM_COMMON" > "$root/DEBIAN/postrm"
    chmod 755 "$root/DEBIAN/postinst" "$root/DEBIAN/postrm"
    mkdir -p "$DIST"
    _pack_deb "$root" "$outfile"
    log "  -> dist/$(basename "$outfile")"
}

build_deb() {
    local arch
    arch=$(deb_arch_for "$TARGET")
    log "deb (Debian / Ubuntu: $arch)"
    _make_deb "$TARGET" "$DIST/${NAME}_${VERSION}_${arch}.deb" 0
}

build_rpi() {
    log "rpi / arm (aarch64 + armv7)"
    local built_any=0
    if can_cross_build "aarch64-unknown-linux-gnu"; then
        _make_deb "aarch64-unknown-linux-gnu" "$DIST/${NAME}_${VERSION}_arm64.deb" 1
        _make_tar "aarch64-unknown-linux-gnu" "$DIST/${SRCNAME}-rpi-arm64.tar.gz" 1
        built_any=1
    else
        warn "skipping arm64 (aarch64-unknown-linux-gnu target or aarch64-linux-gnu-gcc not installed)"
    fi
    if can_cross_build "armv7-unknown-linux-gnueabihf"; then
        _make_deb "armv7-unknown-linux-gnueabihf" "$DIST/${NAME}_${VERSION}_armhf.deb" 1
        _make_tar "armv7-unknown-linux-gnueabihf" "$DIST/${SRCNAME}-rpi-armhf.tar.gz" 1
        built_any=1
    else
        warn "skipping armhf (armv7-unknown-linux-gnueabihf target or arm-linux-gnueabihf-gcc not installed)"
    fi
    [ "$built_any" -eq 1 ] || skip "no ARM Rust cross-targets available"
}

recipe_rpm() {
    mkdir -p "$DIST/recipes"
    local rpm_date rpm_arch arch_tag
    rpm_date=$(LC_ALL=C date '+%a %b %d %Y')
    rpm_arch=$(rpm_arch_for "$TARGET")
    arch_tag=$(arch_pkg_for "$TARGET")
    cat > "$DIST/recipes/$NAME.spec" <<SPEC
%global clamp_mtime_to_source_date_epoch 0
%global source_date_epoch_from_changelog 0
%global debug_package %{nil}

Name:           $NAME
Version:        $VERSION
Release:        1%{?dist}
Summary:        $DESC
License:        MIT
URL:            $URL
Source0:        ${SRCNAME}-${arch_tag}.tar.gz
Requires:       (ffmpeg-free or ffmpeg)
Recommends:     zbar, alsa-utils, pulseaudio-utils, v4l-utils

%description
Autonomous trail-cam security camera with V4L2 and Raspberry Pi rpicam
backends, continuous sliding-window ring buffer, Host/Dumb satellite camera
clustering, QR code trigger rules, Ward XMPP/Matrix delivery, per-camera
audio recording & live streaming, and a Libadwaita GTK4-style Web UI.

%prep
%autosetup -n ${SRCNAME}-${arch_tag}

%install
DESTDIR=%{buildroot} ./install.sh --prefix /usr --init systemd --no-post

%post
$(printf '%s' "$POST_COMMON")

%postun
$(printf '%s' "$POSTRM_COMMON")

%files
%license LICENSE
%doc README.md
/usr/bin/gander
/usr/lib/systemd/user/gander.service
/usr/lib/systemd/system/gander@.service
/usr/share/gander
/usr/share/man/man1/gander.1*

%changelog
* $rpm_date Gander contributors <noreply@example.invalid> - $VERSION-1
- Packaged native Rust gander $VERSION ($rpm_arch)
SPEC
}

build_rpm() {
    recipe_rpm
    have rpmbuild || skip "rpmbuild not found (dnf/apt install rpm-build); spec written to dist/recipes/$NAME.spec"
    local rpm_arch arch_tag
    rpm_arch=$(rpm_arch_for "$TARGET")
    arch_tag=$(arch_pkg_for "$TARGET")
    log "rpm (Fedora / RHEL / openSUSE: $rpm_arch)"
    build_tar
    local top=$BUILD/rpm
    rm -rf "$top"
    mkdir -p "$top"/{SOURCES,SPECS,BUILD,RPMS,SRPMS}
    cp "$DIST/${SRCNAME}-${arch_tag}.tar.gz" "$top/SOURCES/"
    cp "$DIST/recipes/$NAME.spec" "$top/SPECS/"
    if ! rpmbuild --define "_topdir $top" --target "$rpm_arch" -bb "$top/SPECS/$NAME.spec" >"$top/rpmbuild.log" 2>&1; then
        tail -n 40 "$top/rpmbuild.log" >&2
        echo "rpmbuild failed (full log: $top/rpmbuild.log)" >&2
        exit 1
    fi
    cp "$top"/RPMS/*/*.rpm "$DIST/"
    log "  -> dist/$(cd "$DIST" && ls -- *"$VERSION"*.rpm)"
}

recipe_arch() {
    mkdir -p "$DIST/recipes/arch"
    local arch_tag
    arch_tag=$(arch_pkg_for "$TARGET")
    cat > "$DIST/recipes/arch/PKGBUILD" <<PKG
# Maintainer: Gander contributors
pkgname=$NAME
pkgver=$VERSION
pkgrel=1
pkgdesc="$DESC"
arch=('x86_64' 'aarch64' 'armv7h')
url="$URL"
license=('MIT')
depends=('ffmpeg')
makedepends=('cargo')
optdepends=(
  'zbar: QR code trigger decoding (zbarimg)'
  'alsa-utils: ALSA audio capture & detection'
  'v4l-utils: USB webcam inspection'
  'libcamera: Raspberry Pi CSI camera support'
)
source=("\$pkgname-\$pkgver-${arch_tag}.tar.gz")
sha256sums=('SKIP')

package() {
  cd "\$srcdir/\$pkgname-\$pkgver-${arch_tag}"
  DESTDIR="\$pkgdir" ./install.sh --prefix /usr --init systemd --no-post
  install -Dm644 LICENSE "\$pkgdir/usr/share/licenses/\$pkgname/LICENSE"
}
PKG
}

build_arch() {
    recipe_arch
    local arch_tag bin_path
    arch_tag=$(arch_pkg_for "$TARGET")
    log "arch (Arch Linux / Arch ARM: $arch_tag)"
    bin_path=$(build_bin "$TARGET")
    local root=$BUILD/arch/${NAME}-$VERSION-$arch_tag
    stage "$root" systemd "$bin_path"
    mkdir -p "$BUILD/arch" "$DIST" "$root/usr/share/licenses/$NAME"
    cp LICENSE "$root/usr/share/licenses/$NAME/LICENSE"
    [ -f "$root/usr/share/man/man1/gander.1" ] && gzip -9nf "$root/usr/share/man/man1/gander.1"

    local size builddate outfile
    size=$(du -sb "$root" 2>/dev/null | cut -f1 || echo $(( $(du -sk "$root" | cut -f1) * 1024 )))
    builddate=$(date +%s)
    outfile="$DIST/$NAME-$VERSION-1-$arch_tag.pkg.tar.xz"

    cat > "$root/.PKGINFO" <<PKGINFO
pkgname = $NAME
pkgbase = $NAME
pkgver = $VERSION-1
pkgdesc = $DESC
url = $URL
builddate = $builddate
packager = Gander contributors <noreply@example.invalid>
size = $size
arch = $arch_tag
license = MIT
depend = ffmpeg
optdepend = zbar: QR code trigger decoding
optdepend = alsa-utils: ALSA audio capture & detection
optdepend = v4l-utils: USB webcam inspection
optdepend = libcamera: Raspberry Pi CSI camera support
PKGINFO

    printf 'post_install() {\n%s\n}\npost_upgrade() { post_install; }\npost_remove() {\n%s\n}\n' \
        "$POST_COMMON" "$POSTRM_COMMON" > "$root/.INSTALL"

    tar -C "$root" --numeric-owner --owner=0 --group=0 -cJf "$outfile" .PKGINFO .INSTALL usr
    log "  -> dist/$(basename "$outfile")"
}

recipe_void() {
    mkdir -p "$DIST/recipes/void"
    cat > "$DIST/recipes/void/template" <<TPL
# Template file for 'gander' (Void Linux / runit)
pkgname=$NAME
version=$VERSION
revision=1
build_style=cargo
hostmakedepends="pkg-config"
depends="ffmpeg"
short_desc="$DESC"
maintainer="Gander contributors <noreply@example.invalid>"
license="MIT"
homepage="$URL"
distfiles="\${homepage}/archive/refs/tags/v\${version}.tar.gz"
checksum=SKIP
do_install() {
	DESTDIR=\${DESTDIR} ./install.sh --prefix /usr --init runit --no-post
	vlicense LICENSE
}
TPL
}

build_void() {
    recipe_void
    have xbps-create || skip "xbps-create not found; Void/runit template written to dist/recipes/void/template"
    local varch bin_path
    varch=$(void_arch_for "$TARGET")
    log "void (Void Linux / runit: $varch)"
    bin_path=$(build_bin "$TARGET")
    local root=$BUILD/void/${NAME}-$VERSION-$varch
    stage "$root" runit "$bin_path"
    mkdir -p "$DIST"
    (cd "$DIST" && xbps-create -A "$varch" -n "${NAME}-${VERSION}_1" -s "$DESC" \
        -D "ffmpeg" -H "$URL" -l MIT \
        -m "Gander contributors <noreply@example.invalid>" -t "video" "$root" >/dev/null)
    log "  -> dist/${NAME}-${VERSION}_1.${varch}.xbps"
}

recipe_alpine() {
    mkdir -p "$DIST/recipes/alpine"
    local aarch
    aarch=$(alpine_arch_for "$TARGET")
    cat > "$DIST/recipes/alpine/APKBUILD" <<APK
# Maintainer: Gander contributors <noreply@example.invalid>
pkgname=$NAME
pkgver=$VERSION
pkgrel=0
pkgdesc="$DESC"
url="$URL"
arch="x86_64 aarch64 armv7"
license="MIT"
depends="ffmpeg"
makedepends="cargo"
source="\$pkgname-\$pkgver-${aarch}.tar.gz"
builddir="\$srcdir/\$pkgname-\$pkgver-${aarch}"
options="!check"

package() {
	DESTDIR="\$pkgdir" ./install.sh --prefix /usr --init none --no-post
	install -Dm644 LICENSE "\$pkgdir"/usr/share/licenses/\$pkgname/LICENSE
}
APK
}

build_alpine() {
    recipe_alpine
    skip "an Alpine .apk requires abuild on Alpine; APKBUILD written to dist/recipes/alpine/"
}

build_recipes() {
    recipe_rpm
    recipe_arch
    recipe_void
    recipe_alpine
    log "recipes -> dist/recipes/"
}

show_help() {
    cat <<HELP
gander Multi-Platform Packaging Tool (version $VERSION)
Usage: ./package.sh [options]

Options:
  --all             Build every package this machine can build (default)
  --target TRIPLE   Rust target triple (e.g. x86_64-unknown-linux-gnu,
                    aarch64-unknown-linux-gnu, armv7-unknown-linux-gnueabihf)
  --tar             Portable general Linux tarball (.tar.gz)
  --deb             Debian / Ubuntu package (.deb)
  --rpi, --arm      Raspberry Pi / ARM packages (arm64.deb, armhf.deb, rpi-arm*.tar.gz)
  --rpm             Fedora / RHEL / openSUSE package (.rpm) - needs rpmbuild
  --arch            Arch Linux / Arch ARM package (.pkg.tar.xz) and PKGBUILD
  --void            Void Linux (runit) package (.xbps) and template
  --alpine          Alpine APKBUILD recipe
  --recipes         Only generate packaging recipes in dist/recipes/
  --container       Build inside a Fedora container (podman/docker)
  --clean           Remove dist/ and build/
  --help, -h        Show this message

Both --flag and plain target names work (e.g. ./package.sh rpi deb).
Output: $DIST/
HELP
}

checksums() {
    local files=() f
    for f in "$DIST"/*"$VERSION"*; do
        case "$f" in
            *.tar.gz|*.deb|*.rpm|*.pkg.tar.*|*.xbps) [ -f "$f" ] && files+=("$(basename "$f")") ;;
        esac
    done
    [ ${#files[@]} -gt 0 ] || return 0
    if have sha256sum; then
        (cd "$DIST" && sha256sum "${files[@]}") > "$DIST/SHA256SUMS.tmp"
    elif have shasum; then
        (cd "$DIST" && shasum -a 256 "${files[@]}") > "$DIST/SHA256SUMS.tmp"
    else
        warn "no sha256sum or shasum: dist/SHA256SUMS not written"
        return 0
    fi
    mv "$DIST/SHA256SUMS.tmp" "$DIST/SHA256SUMS"
    log "checksums -> dist/SHA256SUMS (${#files[@]} files)"
}

summary() {
    checksums
    local f
    echo
    ok "Packaging complete! Artifacts in $DIST/:"
    for f in "$DIST"/*"$VERSION"* "$DIST/SHA256SUMS"; do
        [ -f "$f" ] && printf '    %s\n' "$(basename "$f")"
    done
    [ -d "$DIST/recipes" ] && printf '    recipes/  (%s)\n' "$(cd "$DIST/recipes" && ls | tr '\n' ' ' | sed 's/ $//')"
    return 0
}

TARGET=$(host_triple)
EXPLICIT_TARGET=""
targets=()
container=0
while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help|help) show_help; exit 0 ;;
        --container) container=1 ;;
        --target)
            [ $# -ge 2 ] || { echo "--target requires a value" >&2; exit 2; }
            TARGET=$2; EXPLICIT_TARGET=1; shift ;;
        --target=*)
            TARGET=${1#*=}; EXPLICIT_TARGET=1 ;;
        --*) targets+=("${1#--}") ;;
        *) targets+=("$1") ;;
    esac
    shift
done
[ ${#targets[@]} -eq 0 ] && targets=(all)

if [ "$container" -eq 1 ]; then
    engine=$(command -v podman || command -v docker || true)
    [ -n "$engine" ] || { echo "--container needs podman or docker" >&2; exit 1; }
    image=${PKG_IMAGE:-registry.fedoraproject.org/fedora:latest}
    [ "${targets[*]}" = all ] && targets=(rpm)
    log "building [${targets[*]}] in $image with $(basename "$engine")"
    "$engine" run --rm -v "$ROOT:/src:Z" -w /src "$image" bash -c \
        "dnf -y -q install rpm-build cargo rust tar gzip findutils sed systemd-rpm-macros binutils >/dev/null && \
         cp -r /src /tmp/build-src && cd /tmp/build-src && rm -rf dist build && ./package.sh ${targets[*]} && \
         mkdir -p /src/dist && cp dist/*.rpm dist/*.tar.gz dist/*.deb /src/dist/ 2>/dev/null; true"
    summary
    exit 0
fi

if [ "${targets[0]}" = all ]; then
    built=(); skipped=(); failed=()
    build_tar || { warn "tarball failed"; failed+=(tar); }
    export PKG_TAR_DONE=1 PKG_CHILD=1
    for t in deb rpi rpm arch void alpine recipes; do
        set +e
        bash "$ROOT/package.sh" ${EXPLICIT_TARGET:+--target "$TARGET"} "$t"
        rc=$?
        set -e
        case $rc in
            0) built+=("$t") ;;
            3) skipped+=("$t") ;;
            *) failed+=("$t") ;;
        esac
    done
    log "built:   tar ${built[*]:-}"
    [ ${#skipped[@]} -eq 0 ] || log "skipped: ${skipped[*]}  (recipes for these are in dist/recipes/)"
    if [ ${#failed[@]} -gt 0 ]; then
        echo "FAILED:  ${failed[*]}" >&2
        exit 1
    fi
    summary
    exit 0
fi

for t in "${targets[@]}"; do
    case "$t" in
        tar) build_tar ;;
        deb) build_deb ;;
        rpi|arm) build_rpi ;;
        rpm) build_rpm ;;
        arch) build_arch ;;
        void) build_void ;;
        alpine) build_alpine ;;
        recipes) build_recipes ;;
        clean) rm -rf "$DIST" "$BUILD"; log "removed dist/ and build/" ;;
        *) echo "unknown target: $t (see ./package.sh --help)" >&2; exit 2 ;;
    esac
done
if [ -z "${PKG_CHILD:-}" ] && [ "${targets[*]}" != clean ]; then summary; fi
