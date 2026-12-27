#!/bin/sh
# Builds target/windows: `rob.exe`, and the libraries that Windows does not have. After
# `llvm-windows.sh`.
set -eu
cargo build --release --package rob_cli --no-default-features
rm -rf target/windows
mkdir -p target/windows
cp target/release/rob.exe target/windows/

# Each library can need another one.
is_new=yes
while [ "$is_new" = yes ]; do
    is_new=no
    for name in $(objdump -p target/windows/* | sed -n 's/^.*DLL Name: //p' | sort -u); do
        [ ! -e "target/windows/$name" ] || continue
        for folder in /c/llvm/Library/bin /c/llvm; do
            # Windows has its own `api-ms-win` and `ucrtbase`.
            case "$name" in api-ms-* | ucrtbase.dll) continue ;; esac
            if [ -f "$folder/$name" ]; then
                cp "$folder/$name" target/windows/
                is_new=yes
                break
            fi
        done
    done
done
ls -l target/windows
