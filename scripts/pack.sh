#!/bin/sh
# Makes the files that `install.sh` downloads, from the `rob` of `build-linux.sh` or
# `build-macos.sh`.
set -eu
case "$(uname -s)" in
    Linux) system=linux ;;
    Darwin) system=macos ;;
esac
processor="$(uname -m)"
[ "$processor" != arm64 ] || processor=aarch64
archive="rob-$processor-$system.tar.gz"
rm -rf target/pack
mkdir -p target/pack/files
cp "target/$system/rob" LICENSE-APACHE LICENSE-MIT target/pack/files/
# The files belong to nobody, which each `tar` says in its way.
if [ "$system" = linux ]; then
    set -- --owner=0 --group=0
else
    set -- --uid 0 --gid 0
fi
tar -czf "target/pack/$archive" -C target/pack/files "$@" rob LICENSE-APACHE LICENSE-MIT
rm -r target/pack/files
cd target/pack
if command -v sha256sum >/dev/null; then
    sha256sum "$archive" > "$archive.sha256"
else
    shasum -a 256 "$archive" > "$archive.sha256"
fi
ls -l
