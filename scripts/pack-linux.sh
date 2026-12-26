#!/bin/sh
# Makes the files that `install.sh` downloads, from the `rob` of `build-linux.sh`.
set -eu
archive="rob-$(uname -m)-linux.tar.gz"
rm -rf target/pack
mkdir -p target/pack/files
cp target/linux/rob LICENSE-APACHE LICENSE-MIT target/pack/files/
tar -czf "target/pack/$archive" -C target/pack/files --owner=0 --group=0 \
    rob LICENSE-APACHE LICENSE-MIT
rm -r target/pack/files
cd target/pack
sha256sum "$archive" > "$archive.sha256"
ls -l
