#!/bin/sh
# Installs LLVM 18 in C:\llvm, on a Windows of GitHub.
set -eu
"$CONDA/Scripts/conda.exe" create -y -q -p 'C:\llvm' --override-channels -c conda-forge \
    llvmdev=18.1.8 zlib zstd libxml2-devel
# LLVM asks for this name.
cp /c/llvm/Library/lib/zstd.lib /c/llvm/Library/lib/zstd.dll.lib
{
    printf '%s\n' 'LLVM_SYS_181_PREFIX=C:\llvm\Library'
    printf '%s\n' 'LIB=C:\llvm\Library\lib'
} >> "$GITHUB_ENV"
printf '%s\n' 'C:\llvm\Library\bin' >> "$GITHUB_PATH"
