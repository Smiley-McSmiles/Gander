#!/bin/sh
# gander installer - POSIX sh, runs on any Linux distribution (and Raspberry Pi / ARM).
#
#   sudo ./install.sh                    install to /usr/local (auto-detects systemd or runit)
#   ./install.sh --prefix ~/.local       install for current user only, no root needed
#   sudo ./install.sh --install-deps     install ffmpeg and optional tools first
#   sudo ./install.sh --rpi --install-deps   also install Raspberry Pi CSI camera tools (rpicam-apps)
#   DESTDIR=/tmp/stage ./install.sh --prefix /usr --init systemd --no-post    stage files for packaging
#   sudo ./install.sh --uninstall
#   ./install.sh --check                 check dependencies and detected init system; install nothing
set -eu

umask 022
PATH="${PATH:-/usr/bin:/bin}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/sbin"
export PATH

PREFIX=/usr/local
INIT=auto
DO_POST=1
UNINSTALL=0
DEPS=0
CHECK=0
RPI=0
WARNINGS=""
SRC=$(cd "$(dirname "$0")" && pwd)
DESTDIR=${DESTDIR:-}

usage() {
    sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
    cat <<USAGE

Options:
  --prefix DIR        installation prefix (default: /usr/local; ~/.local installs for the current user)
  --init SYSTEM       service files to install: auto | systemd | runit | all-linux | none
  --install-deps      install dependencies with the native package manager first
                      (apt, dnf, pacman, xbps, apk, zypper)
  --rpi               enable Raspberry Pi / ARM camera packages (rpicam-apps) during --install-deps
  --no-post           do not run post-install daemon-reload
  --uninstall         remove gander (recordings, stills, and config are kept)
  --check             only report dependencies and detected init system; install nothing
  -h, --help          show this help
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX=$2; shift ;;
        --prefix=*) PREFIX=${1#*=} ;;
        --init) INIT=$2; shift ;;
        --init=*) INIT=${1#*=} ;;
        --no-post) DO_POST=0 ;;
        --uninstall) UNINSTALL=1 ;;
        --install-deps) DEPS=1 ;;
        --rpi) RPI=1 ;;
        --check) CHECK=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

say() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
warn() {
    printf 'warning: %s\n' "$*" >&2
    WARNINGS="$WARNINGS
  - $*"
}

case "$PREFIX" in "~"*) PREFIX="$HOME${PREFIX#\~}" ;; esac
OS=$(uname -s)
ARCH=$(uname -m 2>/dev/null || echo unknown)
SHAREDIR=$PREFIX/share
MANDIR=$SHAREDIR/man/man1
BINDIR=$PREFIX/bin
D=$DESTDIR
USER_INSTALL=0
case "$PREFIX" in "$HOME"/*) USER_INSTALL=1 ;; esac

if [ -z "$DESTDIR" ] && [ "$CHECK" -eq 0 ] && [ "$(id -u)" -ne 0 ]; then
    if [ "$DEPS" -eq 1 ]; then die "--install-deps needs root (sudo sh $0 --install-deps)"; fi
    mkdir -p "$PREFIX" 2>/dev/null || true
    [ -w "$PREFIX" ] || die "no write access to $PREFIX - run as root (sudo sh $0) or install for yourself: sh $0 --prefix ~/.local"
fi

is_rpi_or_arm() {
    [ "$RPI" -eq 1 ] && return 0
    if [ -r /proc/device-tree/model ] && grep -qi 'raspberry pi' /proc/device-tree/model 2>/dev/null; then
        return 0
    fi
    case "$ARCH" in
        aarch64|arm64|armv7*|armv6*) return 0 ;;
    esac
    return 1
}

detect_init() {
    if [ -d /run/systemd/system ]; then
        echo systemd
    elif [ "$(cat /proc/1/comm 2>/dev/null || true)" = runit ] || [ -d /run/runit ] || [ -d /etc/sv ] || have sv; then
        echo runit
    elif have systemctl; then
        echo systemd
    else
        echo none
    fi
}

pm_name() {
    for pm in apt-get dnf pacman xbps-install apk zypper; do
        if have "$pm"; then echo "$pm"; return; fi
    done
    echo none
}

deps_hint() {
    case "$(pm_name)" in
        apt-get) echo "sudo apt install ffmpeg zbar-tools alsa-utils v4l-utils" ;;
        dnf) echo "sudo dnf install ffmpeg-free zbar alsa-utils v4l-utils" ;;
        pacman) echo "sudo pacman -S ffmpeg zbar alsa-utils v4l-utils" ;;
        xbps-install) echo "sudo xbps-install -S ffmpeg zbar alsa-utils v4l-utils" ;;
        apk) echo "sudo apk add ffmpeg zbar alsa-utils v4l-utils" ;;
        zypper) echo "sudo zypper install ffmpeg zbar alsa-utils v4l-utils" ;;
        *) echo "install ffmpeg (required) and optionally zbarimg, alsa-utils, v4l-utils" ;;
    esac
}

install_pkgs() {
    case "$(pm_name)" in
        apt-get) DEBIAN_FRONTEND=noninteractive apt-get install -y "$@" ;;
        dnf) dnf install -y "$@" ;;
        pacman) pacman -S --needed --noconfirm "$@" ;;
        xbps-install) xbps-install -y "$@" ;;
        apk) apk add "$@" ;;
        zypper) zypper --non-interactive install "$@" ;;
        *) return 1 ;;
    esac
}

install_deps() {
    pm=$(pm_name)
    say "Installing dependencies with $pm"
    case "$pm" in
        apt-get)
            apt-get update || warn "apt-get update failed"
            REQ="ffmpeg"
            OPT="zbar-tools alsa-utils pulseaudio-utils v4l-utils"
            if is_rpi_or_arm; then
                OPT="rpicam-apps libcamera-apps $OPT"
            fi
            ;;
        dnf)
            if have ffmpeg; then
                REQ=""
            else
                REQ="ffmpeg-free"
            fi
            OPT="zbar alsa-utils pulseaudio-utils v4l-utils"
            ;;
        pacman)
            REQ="ffmpeg"
            OPT="zbar alsa-utils libpulse v4l-utils"
            ;;
        xbps-install)
            REQ="ffmpeg"
            OPT="zbar alsa-utils pulseaudio-utils v4l-utils"
            ;;
        apk)
            REQ="ffmpeg"
            OPT="zbar alsa-utils v4l-utils"
            ;;
        zypper)
            REQ="ffmpeg"
            OPT="zbar alsa-utils pulseaudio-utils v4l-utils"
            ;;
        *) die "no supported package manager found; $(deps_hint)" ;;
    esac
    if [ -n "$REQ" ]; then
        # shellcheck disable=SC2086
        install_pkgs $REQ || warn "could not install all required packages ($REQ)"
    fi
    for p in $OPT; do
        install_pkgs "$p" >/dev/null 2>&1 || warn "optional package not installed: $p"
    done
}

preflight() {
    if have ffmpeg; then
        say "ffmpeg: OK ($(command -v ffmpeg))"
    else
        warn "ffmpeg not found (required for recording & live streaming). Install with: $(deps_hint)"
    fi
    if is_rpi_or_arm; then
        if have rpicam-still || have libcamera-still; then
            say "Raspberry Pi camera tools: OK"
        else
            warn "rpicam-still / libcamera-still not found (needed for Pi CSI cameras; install rpicam-apps)"
        fi
    fi
    if have zbarimg; then
        say "QR decoder (zbarimg): OK"
    else
        say "QR decoder (zbarimg): not found (optional; install zbar-tools / zbar for QR triggers)"
    fi
    if have pactl || have arecord; then
        say "Audio capture tools (pactl/arecord): OK"
    else
        say "Audio capture tools (pactl/arecord): not found (optional; install alsa-utils / pulseaudio-utils)"
    fi
    if have ward || [ -x "$HOME/.local/bin/ward" ] || [ -x /usr/local/bin/ward ]; then
        say "Ward XMPP bridge: OK"
    else
        say "Ward XMPP bridge: not found (optional for dumb satellites; required on host for XMPP delivery)"
    fi
    say "Detected init system: $(detect_init)"
}

find_binary() {
    if [ -n "${GANDER_BIN:-}" ] && [ -f "$GANDER_BIN" ]; then
        echo "$GANDER_BIN"
        return 0
    fi
    if [ -f "$SRC/gander" ]; then
        echo "$SRC/gander"
        return 0
    fi
    if [ -f "$SRC/target/release/gander" ]; then
        echo "$SRC/target/release/gander"
        return 0
    fi
    return 1
}

render() {
    mkdir -p "$(dirname "$D$2")"
    sed "s|@BINDIR@|$BINDIR|g" "$1" > "$D$2"
    chmod "$3" "$D$2"
}

install_init() {
    case "$1" in
        systemd)
            if [ "$USER_INSTALL" -eq 1 ]; then
                render "$SRC/packaging/init/gander.service" "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/gander.service" 644
            else
                udir=/usr/lib/systemd
                [ -z "$DESTDIR" ] && [ "$PREFIX" != /usr ] && udir=/etc/systemd
                render "$SRC/packaging/init/gander.service" "$udir/user/gander.service" 644
                render "$SRC/packaging/init/gander@.service" "$udir/system/gander@.service" 644
            fi
            ;;
        runit)
            render "$SRC/packaging/init/runit/run" "$SHAREDIR/gander/runit/run" 755
            render "$SRC/packaging/init/runit/log/run" "$SHAREDIR/gander/runit/log/run" 755
            if [ "$USER_INSTALL" -eq 0 ]; then
                render "$SRC/packaging/init/runit/run" "/etc/sv/gander/run" 755
                render "$SRC/packaging/init/runit/log/run" "/etc/sv/gander/log/run" 755
            fi
            ;;
        none) ;;
        *) die "unknown init system: $1" ;;
    esac
}

uninstall() {
    say "Removing gander from $PREFIX"
    rm -rf "$D$PREFIX/lib/gander" "$D$SHAREDIR/gander"
    rm -f "$D$BINDIR/gander" "$D$MANDIR/gander.1" "$D$MANDIR/gander.1.gz"
    rm -f "$D/etc/systemd/user/gander.service" "$D/etc/systemd/system/gander@.service" \
          "$D/usr/lib/systemd/user/gander.service" "$D/usr/lib/systemd/system/gander@.service"
    rm -rf "$D/etc/sv/gander"
    [ "$USER_INSTALL" -eq 1 ] && rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/gander.service"
    say "Removed. Your recordings, stills, and config.toml are preserved."
    exit 0
}

if [ "$UNINSTALL" -eq 1 ]; then uninstall; fi
if [ "$CHECK" -eq 1 ]; then
    say "Checking this machine ($OS / $ARCH)"
    preflight
    if [ -z "$WARNINGS" ]; then say "Everything looks good."; else printf '\nTo fix:%s\n' "$WARNINGS"; fi
    exit 0
fi
if [ "$DEPS" -eq 1 ]; then install_deps; fi

[ -d "$SRC/packaging/init" ] || die "run install.sh from the gander directory"
BIN_SRC=$(find_binary) || die "compiled gander binary not found (run 'cargo build --release' first or install from a release tarball)"

if [ -z "$DESTDIR" ]; then preflight; fi

say "Installing gander to $D$PREFIX"
mkdir -p "$D$BINDIR" "$D$SHAREDIR/gander/init/runit/log" "$D$MANDIR"
cp "$BIN_SRC" "$D$BINDIR/gander"
chmod 755 "$D$BINDIR/gander"

[ -f "$SRC/config.example.toml" ] && cp "$SRC/config.example.toml" "$D$SHAREDIR/gander/config.example.toml"
[ -f "$SRC/packaging/config.rpi.toml" ] && cp "$SRC/packaging/config.rpi.toml" "$D$SHAREDIR/gander/config.rpi.toml"
[ -f "$SRC/packaging/README-RPI.md" ] && cp "$SRC/packaging/README-RPI.md" "$D$SHAREDIR/gander/README-RPI.md"
if [ -f "$SRC/packaging/gander.1" ]; then
    cp "$SRC/packaging/gander.1" "$D$MANDIR/gander.1"
    chmod 644 "$D$MANDIR/gander.1"
fi
cp "$SRC/packaging/init/gander.service" "$D$SHAREDIR/gander/init/"
cp "$SRC/packaging/init/gander@.service" "$D$SHAREDIR/gander/init/"
cp "$SRC/packaging/init/runit/run" "$D$SHAREDIR/gander/init/runit/run"
cp "$SRC/packaging/init/runit/log/run" "$D$SHAREDIR/gander/init/runit/log/run"

chmod -R go+rX "$D$SHAREDIR/gander"
chmod 755 "$D$SHAREDIR/gander/init/runit/run" "$D$SHAREDIR/gander/init/runit/log/run"

if [ "$INIT" = auto ]; then INIT=$(detect_init); fi
case "$INIT" in
    all-linux) install_init systemd; install_init runit ;;
    *) install_init "$INIT" ;;
esac
if [ "$INIT" != none ]; then say "Service files installed for: $INIT"; fi

if [ -z "$DESTDIR" ] && [ "$DO_POST" -eq 1 ]; then
    if [ "$INIT" = systemd ] || [ "$INIT" = all-linux ]; then
        if [ "$USER_INSTALL" -eq 1 ] && have systemctl; then
            systemctl --user daemon-reload >/dev/null 2>&1 || true
        elif [ -d /run/systemd/system ] && have systemctl; then
            systemctl daemon-reload >/dev/null 2>&1 || true
        fi
    fi
    case ":$PATH:" in
        *":$BINDIR:"*) ;;
        *) warn "$BINDIR is not in your PATH; add it to run gander directly" ;;
    esac
fi

if [ -n "$WARNINGS" ]; then
    printf '\ngander is installed, with warnings:%s\n' "$WARNINGS"
else
    printf '\ngander is installed.\n'
fi
cat <<DONE

  CLI:     gander --help
  Man:     man gander
  Web UI:  http://localhost:8420/
  systemd: systemctl --user enable --now gander   (or: sudo systemctl enable --now gander@\$USER)
  runit:   sudo ln -s /etc/sv/gander /var/service/
DONE
