#!/bin/sh
# Cross-builds Astryx for 64-bit Windows from macOS (MinGW-w64) and writes
# dist/Astryx-<version>-x64.exe: one file, wintun.dll (the TUN driver,
# WireGuard LLC, freely redistributable) embedded for the network helper.
#
# Needs (once): brew install rustup mingw-w64
#               rustup toolchain install stable --target x86_64-pc-windows-gnu
set -eu

cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TARGET=x86_64-pc-windows-gnu
WINTUN_VERSION=0.14.1
WINTUN_SHA256=07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51
WORK=target/windows-deps
mkdir -p "$WORK" dist

verify_wintun() {
    echo "$WINTUN_SHA256  $WORK/wintun.zip" | shasum -a 256 -c - >/dev/null
}
if ! verify_wintun 2>/dev/null; then
    curl -sSfL -o "$WORK/wintun.zip" "https://www.wintun.net/builds/wintun-$WINTUN_VERSION.zip"
    verify_wintun
fi
# Embed only the DLL from the verified archive, including on cached builds.
unzip -p "$WORK/wintun.zip" "wintun/bin/amd64/wintun.dll" > "$WORK/wintun.dll.tmp"
test -s "$WORK/wintun.dll.tmp"
if cmp -s "$WORK/wintun.dll.tmp" "$WORK/wintun.dll"; then
    rm "$WORK/wintun.dll.tmp"
else
    mv "$WORK/wintun.dll.tmp" "$WORK/wintun.dll"
fi

ASTRYX_WINTUN_DLL="$PWD/$WORK/wintun.dll" cargo +stable build --release --target "$TARGET"

OUT="dist/Astryx-$VERSION-x64.exe"
EXE="target/$TARGET/release/astryx.exe"
# The loader resolves hard imports before startup, even for unused features.
# Keep optional ICU and the MinGW runtimes out of the standalone package.
x86_64-w64-mingw32-objdump -p "$EXE" | awk '/DLL Name:/ {print tolower($3)}' > "$WORK/imports.txt"
test -s "$WORK/imports.txt"
if grep -E '^(icu.*|libgcc.*|libstdc.*|libwinpthread.*|wintun)\.dll$' "$WORK/imports.txt" >&2; then
    echo "Unexpected Windows DLL dependency in $EXE" >&2
    exit 1
fi
cp "$EXE" "$OUT"
echo "$OUT ($(du -h "$OUT" | cut -f1))"
