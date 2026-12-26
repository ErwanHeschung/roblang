#!/bin/sh
# Builds a `rob` that runs on any Linux: LLVM and the C library are inside it.
#
#   docker run --rm -v "$PWD:/rob" -w /rob rust:1-alpine3.22 sh scripts/build-linux.sh
#
# It goes in `target/linux/rob`.
set -eu

apk add --quiet --no-progress \
    g++ libffi-dev llvm18-dev llvm18-static libxml2-dev libxml2-static musl-dev ncurses-static \
    xz-static zlib-static zstd-static

export LLVM_SYS_181_PREFIX=/usr/lib/llvm18
# With a target, the flags are not for the tools that run during the build.
target="$(uname -m)-unknown-linux-musl"
# The linker prefers `libffi.so`, so it first looks in a folder that only has the other one.
mkdir -p target/linux-build/static
cp /usr/lib/libffi.a target/linux-build/static/
# On ARM, LLVM and `libffi` need functions of `libgcc`, which must come after them.
export RUSTFLAGS="-C target-feature=+crt-static -C link-arg=-lgcc \
    -L native=$PWD/target/linux-build/static"
cargo build --release --package rob_cli --no-default-features \
    --target "$target" --target-dir target/linux-build
mkdir -p target/linux
cp "target/linux-build/$target/release/rob" target/linux/rob
strip target/linux/rob

if readelf -d target/linux/rob | grep -q NEEDED; then
    echo "error: target/linux/rob needs a library of the system" >&2
    exit 1
fi
