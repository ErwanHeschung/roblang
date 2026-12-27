#!/bin/sh
# Installs the `rob` command on Linux or macOS:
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

    case "$(uname -s)" in
        Linux) system=linux ;;
        Darwin) system=macos ;;
        *) fail "there is no version for this system, $(uname -s): build it from the source" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) processor=x86_64 ;;
        aarch64 | arm64) processor=aarch64 ;;
        *) fail "there is no version for this processor, $(uname -m): build it from the source" ;;
    esac
    if [ "$system-$processor" = macos-x86_64 ]; then
        fail "there is no version for the Macs with an Intel processor: build it from the source"
    fi
    sum=sha256sum
    # The one of macOS.
    command -v "$sum" >/dev/null || sum=shasum
    for tool in curl tar gzip "$sum"; do
        command -v "$tool" >/dev/null || fail "this script needs '$tool'"
    done

    folder="$(mktemp -d)"
    trap 'rm -rf "$folder"' EXIT
    archive="rob-$processor-$system.tar.gz"
    echo "Downloading $from/$archive"
    curl -fsSL "$from/$archive" -o "$folder/$archive" || fail "the download failed"
    curl -fsSL "$from/$archive.sha256" -o "$folder/$archive.sha256" || fail "the download failed"
    (cd "$folder" && "$sum" -c "$archive.sha256" >/dev/null 2>&1) \
        || fail "the file is damaged: try again"
    tar -xzf "$folder/$archive" -C "$folder"

    mkdir -p "$bin"
    # A `rob` that runs cannot be written over, but it can be replaced.
    cp "$folder/rob" "$bin/rob.new"
    mv "$bin/rob.new" "$bin/rob"
    version="$("$bin/rob" --version)" || fail "'$bin/rob' does not run"
    echo "Installed $version in $bin"

    # macOS always has a `cc`, which only works with the tools of Xcode.
    if ! command -v cc >/dev/null \
        || { [ "$system" = macos ] && ! xcode-select -p >/dev/null 2>&1; }; then
        echo
        echo "Rob needs a C compiler to make programs. To install one:"
        if [ "$system" = macos ]; then
            echo "    xcode-select --install"
        elif command -v apt-get >/dev/null; then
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
