#!/bin/sh
# Build the smallest xtop: one static file of under 200 KB, the size of an old boot floppy's
# kernel. It rebuilds the standard library for size, with no unwinding or backtrace code, which
# needs a nightly Rust with its source:
#
#   rustup toolchain install nightly-2026-12-23 --profile minimal -c rust-src -t x86_64-unknown-linux-musl
#   sh build-tiny.sh            # for this machine's CPU type, x86_64 or aarch64
#
# The result runs on any Linux of that CPU type. It is a little slower than the normal build
# (cargo build --release), and a panic ends it without a message.
#
# Environment:
#   XTOP_NIGHTLY   the toolchain to use (default nightly-2026-12-23, the one CI tests)

set -eu

arch=${1:-$(uname -m)}
case $arch in
    amd64) arch=x86_64 ;;
    arm64) arch=aarch64 ;;
esac
toolchain=${XTOP_NIGHTLY:-nightly-2026-12-23}
target=$arch-unknown-linux-musl
limit=200000

# crt-static: one file, no libc needed. immediate-abort: a panic stops at once, so no panic
# messages, unwinding or backtraces are built in. No unwind tables, and no page padding
# between the program's segments.
RUSTFLAGS="-C target-feature=+crt-static -Z unstable-options -C panic=immediate-abort -C force-unwind-tables=no -C link-arg=-Wl,--no-eh-frame-hdr -C link-arg=-Wl,-z,noseparate-code" \
    cargo +"$toolchain" build --locked --profile tiny --target "$target" \
    -Z build-std=std,panic_abort -Z build-std-features=optimize_for_size

bin=target/$target/tiny/xtop
size=$(wc -c <"$bin")
echo "$bin: $size bytes"
if [ "$size" -gt "$limit" ]; then
    echo "that is over the budget of $limit bytes" >&2
    exit 1
fi
