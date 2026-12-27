#!/bin/sh
# Builds a `rob` that runs on any recent macOS: LLVM is inside it.
#
#   brew install llvm@18 zstd && sh scripts/build-macos.sh
#
# It goes in `target/macos/rob`.
set -eu

# The libraries of Homebrew are made for the system that installs them.
MACOSX_DEPLOYMENT_TARGET="$(sw_vers -productVersion | cut -d. -f1).0"
LLVM_SYS_181_PREFIX="$(brew --prefix llvm@18)"
export MACOSX_DEPLOYMENT_TARGET LLVM_SYS_181_PREFIX
# The linker prefers a `.dylib`, so it first looks in a folder that only has the other one.
mkdir -p target/macos-build/static
cp "$(brew --prefix zstd)/lib/libzstd.a" target/macos-build/static/
export RUSTFLAGS="-L native=$PWD/target/macos-build/static"
cargo build --release --package rob_cli --no-default-features --target-dir target/macos-build
mkdir -p target/macos
cp target/macos-build/release/rob target/macos/rob
strip target/macos/rob
# The linker finds the `libunwind` of LLVM before the one of the system, which is the same library.
# The signature must be made again after this change.
install_name_tool -change "$LLVM_SYS_181_PREFIX/lib/libunwind.1.dylib" \
    /usr/lib/system/libunwind.dylib target/macos/rob
codesign --force --sign - target/macos/rob

if otool -L target/macos/rob | tail -n +2 | grep -v '^[[:space:]]*\(/usr/lib/\|/System/\)'; then
    echo "error: target/macos/rob needs a library that is not in the system" >&2
    exit 1
fi
