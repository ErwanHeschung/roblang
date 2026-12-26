#!/bin/sh
# Installs the `rob` command on Linux:
#
#   curl -fsSL https://raw.githubusercontent.com/ErwanHeschung/roblang/main/install.sh | sh
#
# ROB_VERSION=v0.1.0   installs this version, not the last one
# ROB_BIN=/some/folder  is where to put it, instead of ~/.local/bin
set -eu

fail() {
    echo "error: $1" >&2
    exit 1
}

# All is in a function, so that nothing runs if the download of this script stops in the middle.
main() {
    releases="https://github.com/ErwanHeschung/roblang/releases"
    if [ -n "${ROB_VERSION:-}" ]; then
        from="$releases/download/$ROB_VERSION"
    else
        from="$releases/latest/download"
    fi
    # The tests install a version that is not published.
    from="${ROB_FROM:-$from}"
    bin="${ROB_BIN:-$HOME/.local/bin}"

    [ "$(uname -s)" = Linux ] || fail "there is only a version for Linux: build it from the source"
    case "$(uname -m)" in
        x86_64 | amd64) processor=x86_64 ;;
        aarch64 | arm64) processor=aarch64 ;;
        *) fail "there is no version for this processor, $(uname -m): build it from the source" ;;
    esac
    for tool in curl tar gzip sha256sum; do
        command -v "$tool" >/dev/null || fail "this script needs '$tool'"
    done

    folder="$(mktemp -d)"
    trap 'rm -rf "$folder"' EXIT
    archive="rob-$processor-linux.tar.gz"
    echo "Downloading $from/$archive"
    curl -fsSL "$from/$archive" -o "$folder/$archive" || fail "the download failed"
    curl -fsSL "$from/$archive.sha256" -o "$folder/$archive.sha256" || fail "the download failed"
    (cd "$folder" && sha256sum -c "$archive.sha256" >/dev/null 2>&1) \
        || fail "the file is damaged: try again"
    tar -xzf "$folder/$archive" -C "$folder"

    mkdir -p "$bin"
    # A `rob` that runs cannot be written over, but it can be replaced.
    cp "$folder/rob" "$bin/rob.new"
    mv "$bin/rob.new" "$bin/rob"
    version="$("$bin/rob" --version)" || fail "'$bin/rob' does not run"
    echo "Installed $version in $bin"

    if ! command -v cc >/dev/null; then
        echo
        echo "Rob needs a C compiler to make programs. To install one:"
        if command -v apt-get >/dev/null; then
            echo "    sudo apt-get install gcc libc6-dev"
        elif command -v dnf >/dev/null; then
            echo "    sudo dnf install gcc"
        elif command -v pacman >/dev/null; then
            echo "    sudo pacman -S gcc"
        elif command -v apk >/dev/null; then
            echo "    sudo apk add gcc musl-dev"
        else
            echo "    install 'gcc' or 'clang' with the tool of your system"
        fi
    fi
    case ":$PATH:" in
        *":$bin:"*) ;;
        *)
            echo
            echo "Add this line to the file that starts your shell, such as ~/.bashrc:"
            echo "    export PATH=\"$bin:\$PATH\""
            ;;
    esac
    echo
    echo "To start: rob new hello && cd hello && rob run"
}

main
