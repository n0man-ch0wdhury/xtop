#!/bin/sh
# Build xtop from source and install it for all users:
#
#   curl -fsSL https://raw.githubusercontent.com/n0man-ch0wdhury/xtop/main/install.sh | sh
#
# Environment:
#   XTOP_BIN_DIR   where to install (default /usr/local/bin)
#   XTOP_REF       branch, tag or commit to build (default main)

set -eu

REPO=https://github.com/n0man-ch0wdhury/xtop
MIN_RUST_MINOR=88

say() { printf 'xtop: %s\n' "$*"; }
die() {
    printf 'xtop: %s\n' "$*" >&2
    exit 1
}

# Everything runs from main, called on the last line, so a cut-off download does nothing.
main() {
    bin_dir=${XTOP_BIN_DIR:-/usr/local/bin}
    ref=${XTOP_REF:-main}

    [ "$(uname -s)" = Linux ] || die "only Linux is supported"
    for tool in curl tar cc; do
        command -v "$tool" >/dev/null 2>&1 || die "'$tool' is required (on Debian or Ubuntu: sudo apt install curl tar build-essential)"
    done

    cargo=$(command -v cargo || true)
    [ -n "$cargo" ] || cargo="${CARGO_HOME:-${HOME:-}/.cargo}/bin/cargo"
    [ -x "$cargo" ] || die "Rust is required, install it from https://rustup.rs and run this again"
    minor=$("$cargo" --version | sed -n 's/^cargo 1\.\([0-9][0-9]*\).*/\1/p')
    if [ -n "$minor" ] && [ "$minor" -lt "$MIN_RUST_MINOR" ]; then
        die "Rust 1.$MIN_RUST_MINOR or newer is required, found 1.$minor (try: rustup update stable)"
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    say "downloading $ref"
    curl --proto '=https' --tlsv1.2 -fsSL "$REPO/archive/$ref.tar.gz" -o "$tmp/xtop.tar.gz" || die "download failed"
    mkdir "$tmp/src"
    tar -xzf "$tmp/xtop.tar.gz" -C "$tmp/src" --strip-components=1

    say "building"
    (cd "$tmp/src" && CARGO_TARGET_DIR="$tmp/target" "$cargo" build --release --locked)
    "$tmp/target/release/xtop" --version >/dev/null || die "the built binary does not run"

    # ask for root only when the target folder needs it
    sudo=
    if ! mkdir -p "$bin_dir" 2>/dev/null || [ ! -w "$bin_dir" ]; then
        command -v sudo >/dev/null 2>&1 || die "cannot write to $bin_dir, run as root or set XTOP_BIN_DIR"
        sudo=sudo
        say "installing to $bin_dir (sudo may ask for your password)"
    fi
    # copy next to the target, then rename, so a running xtop can be replaced
    $sudo mkdir -p "$bin_dir"
    $sudo cp "$tmp/target/release/xtop" "$bin_dir/.xtop.new"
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
