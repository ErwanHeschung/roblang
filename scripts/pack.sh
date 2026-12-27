#!/bin/sh
# Makes the files that `install.sh` downloads, from what
# `build-linux.sh`, `build-macos.sh` or `build-windows.sh` made.
set -eu
case "$(uname -s)" in
    Linux) system=linux ;;
    Darwin) system=macos ;;
    *) system=windows ;;
esac
processor="$(uname -m)"
[ "$processor" != arm64 ] || processor=aarch64
archive="rob-$processor-$system.tar.gz"
rm -rf target/pack
mkdir -p target/pack/files
if [ "$system" = windows ]; then
    cp target/windows/* target/pack/files/
else
    cp "target/$system/rob" target/pack/files/
fi
cp LICENSE-APACHE LICENSE-MIT target/pack/files/
# The files belong to nobody, which each `tar` says in its way.
if [ "$system" != macos ]; then
    set -- --owner=0 --group=0
else
    set -- --uid 0 --gid 0
fi
# None of these names has a space.
# shellcheck disable=SC2046
tar -czf "target/pack/$archive" -C target/pack/files "$@" $(ls target/pack/files)
rm -r target/pack/files
cd target/pack
if command -v sha256sum >/dev/null; then
    sha256sum "$archive" > "$archive.sha256"
else
    shasum -a 256 "$archive" > "$archive.sha256"
fi
ls -l
