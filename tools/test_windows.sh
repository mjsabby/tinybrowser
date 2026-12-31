#!/bin/sh
# Builds for Windows on another system and runs the tests with Wine.
#
# Needs: rustup target add x86_64-pc-windows-gnu, the C compiler of MinGW, clang, lld and Wine.
# Windows need a screen, for which Xvfb is started. Tests of texts expect the fonts of the system,
# which are copied into a folder of Wine that belongs to this script.
#
# lld is used as older linkers of MinGW (such as 2.41 in Ubuntu 24.04) make programs whose
# thread-local variables, which the standard library of Rust has, are broken as soon as Windows
# loads them to another place than they were made for.
#
# usage: tools/test_windows.sh [crate…]
set -e
cd "$(dirname "$0")/.."
target=x86_64-pc-windows-gnu
out=target/$target/fast
export WINEPREFIX="$PWD/target/wine" WINEARCH=win64 WINEDEBUG="${WINEDEBUG--all}" WINEDLLOVERRIDES="mscoree,mshtml="
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$PWD/target/wine-run}" CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine
mkdir -p "$XDG_RUNTIME_DIR" "$WINEPREFIX" && chmod 700 "$XDG_RUNTIME_DIR"
# Some versions of Wine crash with it.
unset TMPDIR
if [ -z "$DISPLAY" ]; then
    Xvfb :97 -screen 0 1100x800x24 -nolisten tcp >/dev/null 2>&1 &
    xvfb=$!
    trap 'kill $xvfb' EXIT
    export DISPLAY=:97
fi
if [ ! -e "$WINEPREFIX/fonts-copied" ]; then
    wine wineboot -i
    find /usr/share/fonts \( -name '*.ttf' -o -name '*.otf' \) -exec cp -f {} "$WINEPREFIX/drive_c/windows/Fonts/" \;
    touch "$WINEPREFIX/fonts-copied"
fi
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$PWD/target/windows-linker"
printf '#!/bin/sh\nexec clang --target=x86_64-w64-mingw32 -fuse-ld=lld "$@"\n' > "$CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER"
chmod +x "$CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER"
[ $# -gt 0 ] || set -- tb-win32 tb-net tinybrowser tb-shell tb-js
for c in "$@"; do packages="$packages -p $c"; done
cargo test --target $target --profile fast --no-fail-fast $packages

cargo build --target $target --profile fast -p tb-ffi
x86_64-w64-mingw32-gcc -Wall -Wextra -Werror -I crates/ffi/include crates/ffi/tests/window.c \
    -o $out/window-test.exe -L $out -l:tinybrowser.dll -lgdi32
wine $out/window-test.exe
x86_64-w64-mingw32-gcc -Wall -Wextra -Werror -I crates/ffi/include examples/embed.c \
    -o $out/embed.exe -L $out -l:tinybrowser.dll
wine $out/embed.exe examples/dashboard/index.html $out/embed.bmp
ls -l $out/embed.bmp
