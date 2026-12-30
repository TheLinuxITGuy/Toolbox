#!/usr/bin/env bash
# Puts everything Toolbox is built with, apart from your distro's own packages,
# into one folder: the Blood compiler, the wgpu-native library that draws the
# window, and a small Clang wrapper that finds it. `make` runs this by itself.
#
#   scripts/toolchain.sh [folder]     (default .toolchain in the source folder)
#
# Nothing outside that folder is changed. Downloads are checked against the
# SHA-256 sums below. Delete the folder to start over.

set -euo pipefail

BLOOD_VERSION=0.0.26
WGPU_VERSION=v29.0.1.1

here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
dir=${1:-$here/.toolchain}

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

case $(uname -m) in
    x86_64)
        blood_arch=x86_64
        blood_sum=48d8559540831112ae35d5699db990eec5176566eee8e3ac29505fd34e62c1e6
        wgpu_arch=x86_64
        wgpu_sum=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a
        ;;
    aarch64)
        blood_arch=arm64
        blood_sum=5dfb7513c951b806aa32caf6c2bfedefd07e509571634624f5f27062ad219870
        wgpu_arch=aarch64
        wgpu_sum=015fcdf1dbae82e614a783cc38017e5399ae0927a889fe9b69c9b664bc61b47a
        ;;
    *) die "Blood has no compiler for $(uname -m)." ;;
esac

mkdir -p "$dir/bin" "$dir/include" "$dir/lib"
dir=$(cd "$dir" && pwd)

# Downloads $1 to $2 and checks its SHA-256 sum $3.
fetch() {
    echo "Downloading $(basename "$1")"
    curl --proto '=https' --tlsv1.2 -fL --retry 3 --progress-bar -o "$2" "$1"
    echo "$3  $2" | sha256sum -c --quiet - || die "$(basename "$1") doesn't match its checksum."
}

work=$(mktemp -d "$dir/work.XXXXXX")
trap 'rm -rf "$work"' EXIT

if [[ $(cat "$dir/blood/toolbox-version" 2>/dev/null) != "$BLOOD_VERSION" ]]; then
    fetch "https://github.com/anomalyco/blood/releases/download/v$BLOOD_VERSION/blood-$BLOOD_VERSION-linux-$blood_arch.tar.gz" \
        "$work/blood.tar.gz" "$blood_sum"
    mkdir "$work/blood"
    tar -xzf "$work/blood.tar.gz" -C "$work/blood" --no-same-owner
    [[ -x $work/blood/blood ]] || die "the Blood download has no compiler in it."
    echo "$BLOOD_VERSION" >"$work/blood/toolbox-version"
    rm -rf "$dir/blood"
    mv "$work/blood" "$dir/blood"
fi

if [[ $(cat "$dir/lib/wgpu-version" 2>/dev/null) != "$WGPU_VERSION" ]]; then
    fetch "https://github.com/gfx-rs/wgpu-native/releases/download/$WGPU_VERSION/wgpu-linux-$wgpu_arch-release.zip" \
        "$work/wgpu.zip" "$wgpu_sum"
    unzip -q "$work/wgpu.zip" -d "$work/wgpu"
    rm -rf "$dir/include/webgpu"
    cp -r "$work/wgpu/include/webgpu" "$dir/include/"
    # Only the static library, so that it becomes part of the program.
    cp "$work/wgpu/lib/libwgpu_native.a" "$dir/lib/"
    echo "$WGPU_VERSION" >"$dir/lib/wgpu-version"
fi

# The window needs C23 features that came with Clang 19.
clang=
for name in clang clang-22 clang-21 clang-20 clang-19; do
    path=$(command -v "$name") || continue
    version=$("$path" -dumpversion 2>/dev/null) || continue
    if ((${version%%.*} >= 19)); then
        clang=$path
        break
    fi
done
[[ -n $clang ]] || die "Clang 19 or newer is missing. The README lists the packages to install."

# The wrapper has to be called clang and sit in bin next to include: that is
# where Blood looks for headers its packages may use.
cat >"$work/clang" <<EOF
#!/bin/sh
[ "\$1" = "-v" ] && exec "$clang" "\$@"
exec "$clang" -DUI_LINUX_HAS_WGPU=1 -I"$dir/include" -L"$dir/lib" "\$@"
EOF
chmod +x "$work/clang"
cmp -s "$work/clang" "$dir/bin/clang" || mv "$work/clang" "$dir/bin/clang"

# A missing library would only leave its feature out of the program, so check.
"$clang" -x c -std=c23 -fsyntax-only -I"$dir/include" -I/usr/include/freetype2 -I/usr/include/harfbuzz - <<'EOF' ||
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>
#include <xcb/xcb.h>
#include <xcb/randr.h>
#include <ft2build.h>
#include <hb-ft.h>
#include <fontconfig/fontconfig.h>
#include <webgpu/wgpu.h>
EOF
    die "a development package is missing. The README lists the packages to install."
