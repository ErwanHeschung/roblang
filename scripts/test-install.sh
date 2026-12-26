#!/bin/sh
# Installs the files of `pack-linux.sh` in new Linux systems, and makes a program in each one.
#
#   sh scripts/test-install.sh ubuntu:20.04 debian:12 ...
set -eu

# The files of the project are read only: a test cannot change them.
for system in "$@"; do
    echo "== $system"
    docker run --rm -v "$PWD:/rob:ro" "$system" sh -euc '
        if command -v apt-get >/dev/null; then
            apt-get -qq update >/dev/null
            apt-get -qq install -y --no-install-recommends curl ca-certificates gcc libc6-dev \
                >/dev/null 2>&1
        elif command -v dnf >/dev/null; then
            dnf -q -y install tar gzip gcc >/dev/null 2>&1
        else
            apk add -q curl gcc musl-dev
        fi
        ROB_FROM=file:///rob/target/pack sh /rob/install.sh
        PATH="$HOME/.local/bin:$PATH"
        cd "$HOME"
        rob new hello
        cd hello
        [ "$(rob run)" = "Hello, world!" ]
        [ "$(rob run --release)" = "Hello, world!" ]
        rob test
        rob fmt --check
    '
done
echo "All is well"
