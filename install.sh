#!/bin/sh
# Install xtop for all users: the prebuilt binary of the latest release, or a build from source
# when there is none for this machine.
#
#   curl -fsSL https://raw.githubusercontent.com/n0man-ch0wdhury/xtop/main/install.sh | sh
#
# Environment:
#   XTOP_BIN_DIR   where to install (default /usr/local/bin)
#   XTOP_REF       build this branch, tag or commit from source instead
#   XTOP_SOURCE    set to 1 to build the latest code (main) from source
#   XTOP_TINY      set to 1 for the tiny binary: under 200 KB, up to 10% slower

set -eu

REPO=https://github.com/n0man-ch0wdhury/xtop
MIN_RUST_MINOR=88

say() { printf 'xtop: %s\n' "$*"; }
die() {
    printf 'xtop: %s\n' "$*" >&2
    exit 1
}

# Set $packages and $rust to the commands that install the build tools and Rust on this distro.
# $rust stays empty where the packaged version is often older than we need.
detect_distro() {
    packages="install curl, tar and a C compiler with your package manager"
    rust=
    as_root="sudo "
    [ "$(id -u)" != 0 ] || as_root=
    # ID_LIKE names the parent distros, so Manjaro, Mint, Rocky and others are covered too
    for id in $(. /etc/os-release 2>/dev/null && printf '%s' "${ID:-} ${ID_LIKE:-}"); do
        case $id in
            arch)
                packages="${as_root}pacman -S --needed curl tar base-devel"
                rust="${as_root}pacman -S --needed rust" ;;
            fedora)
                packages="${as_root}dnf install curl tar gcc"
                rust="${as_root}dnf install cargo" ;;
            rhel | centos) packages="${as_root}dnf install curl tar gcc" ;;
            debian | ubuntu) packages="${as_root}apt install curl tar build-essential" ;;
            alpine)
                packages="${as_root}apk add curl tar build-base"
                rust="${as_root}apk add cargo" ;;
            opensuse* | suse) packages="${as_root}zypper install curl tar gcc" ;;
            *) continue ;;
        esac
        return
    done
}

# Download the latest release for this CPU into $tmp/xtop and check it.
# Fails, so the caller builds from source, when there is no binary that fits.
download_binary() {
    case $(uname -m) in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *)
            say "no prebuilt binary for $(uname -m)"
            return 1 ;;
    esac
    if ! command -v sha256sum >/dev/null 2>&1; then
        say "sha256sum is missing, so a download cannot be checked"
        return 1
    fi
    url="$REPO/releases/latest/download"
    file="xtop-$arch-linux" label=
    if [ "${XTOP_TINY:-}" = 1 ]; then
        file="$file-tiny" label=" (tiny)"
    fi
    say "downloading the latest release for $arch$label"
    if ! curl --proto '=https' --tlsv1.2 -fsSL "$url/$file" -o "$tmp/xtop" ||
        ! curl --proto '=https' --tlsv1.2 -fsSL "$url/SHA256SUMS" -o "$tmp/SHA256SUMS"; then
        say "no release to download"
        return 1
    fi
    # a wrong checksum means a damaged or altered download: stop rather than build around it
    want=$(sed -n "s/^\([0-9a-f]\{64\}\)  $file\$/\1/p" "$tmp/SHA256SUMS")
    got=$(sha256sum "$tmp/xtop" | cut -d ' ' -f 1)
    [ -n "$want" ] && [ "$want" = "$got" ] || die "the downloaded binary does not match its checksum"
    chmod 755 "$tmp/xtop"
    if ! "$tmp/xtop" --version >/dev/null 2>&1; then
        say "the downloaded binary does not run here"
        return 1
    fi
}

# Build $1 (a branch, tag or commit) from source into $tmp/xtop.
build_from_source() {
    for tool in tar cc; do
        command -v "$tool" >/dev/null 2>&1 || die "'$tool' is required, try: $packages"
    done

    cargo=$(command -v cargo || true)
    [ -n "$cargo" ] || cargo="${CARGO_HOME:-${HOME:-}/.cargo}/bin/cargo"
    [ -x "$cargo" ] || die "Rust is required, install it from https://rustup.rs${rust:+ or with: $rust}, then run this again"
    minor=$("$cargo" --version | sed -n 's/^cargo 1\.\([0-9][0-9]*\).*/\1/p')
    if [ -n "$minor" ] && [ "$minor" -lt "$MIN_RUST_MINOR" ]; then
        die "Rust 1.$MIN_RUST_MINOR or newer is required, found 1.$minor (try: rustup update stable, or install it from https://rustup.rs)"
    fi

    say "downloading $1"
    curl --proto '=https' --tlsv1.2 -fsSL "$REPO/archive/$1.tar.gz" -o "$tmp/xtop.tar.gz" || die "download failed"
    mkdir "$tmp/src"
    tar -xzf "$tmp/xtop.tar.gz" -C "$tmp/src" --strip-components=1

    say "building"
    (cd "$tmp/src" && CARGO_TARGET_DIR="$tmp/target" "$cargo" build --release --locked)
    mv "$tmp/target/release/xtop" "$tmp/xtop"
    "$tmp/xtop" --version >/dev/null || die "the built binary does not run"
}

# Everything runs from main, called on the last line, so a cut-off download does nothing.
main() {
    bin_dir=${XTOP_BIN_DIR:-/usr/local/bin}
    ref=${XTOP_REF:-}

    [ "$(uname -s)" = Linux ] || die "only Linux is supported"
    detect_distro
    command -v curl >/dev/null 2>&1 || die "'curl' is required, try: $packages"

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    if [ -n "$ref" ] || [ "${XTOP_SOURCE:-}" = 1 ]; then
        build_from_source "${ref:-main}"
    elif ! download_binary; then
        say "building from source instead"
        build_from_source main
    fi

    # ask for root only when the target folder needs it
    sudo=
    if ! mkdir -p "$bin_dir" 2>/dev/null || [ ! -w "$bin_dir" ]; then
        command -v sudo >/dev/null 2>&1 || die "cannot write to $bin_dir, run as root or set XTOP_BIN_DIR"
        sudo=sudo
        say "installing to $bin_dir (sudo may ask for your password)"
    fi
    # copy next to the target, then rename, so a running xtop can be replaced
    $sudo mkdir -p "$bin_dir"
    $sudo cp "$tmp/xtop" "$bin_dir/.xtop.new"
    $sudo chmod 755 "$bin_dir/.xtop.new"
    $sudo mv -f "$bin_dir/.xtop.new" "$bin_dir/xtop"

    say "installed $("$bin_dir/xtop" --version) to $bin_dir/xtop"
    found=$(command -v xtop || true)
    if [ -z "$found" ]; then
        say "note: $bin_dir is not on your PATH"
    elif [ "$found" != "$bin_dir/xtop" ]; then
        say "note: typing xtop runs another copy first: $found"
    fi
}

main
