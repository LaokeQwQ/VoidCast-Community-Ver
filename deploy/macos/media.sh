#!/bin/bash
# Native macOS build. Requires Xcode command line tools, CMake, pkg-config
# and, on Intel, NASM. Set VOIDCAST_MEDIA_SOURCES to reuse the source archives.
set -euo pipefail
export LC_ALL=C
umask 022

die() { printf 'media.sh: %s\n' "$*" >&2; exit 1; }
[[ $# == 1 && -n $1 ]] || die "Usage: bash deploy/macos/media.sh <new output directory>"
[[ $(uname -s) == Darwin ]] || die "Run this on macOS."
arch=$(uname -m)
case "$arch" in
    arm64|x86_64) ;;
    *) die "Unsupported Mac architecture: $arch" ;;
esac
for cmd in xcrun codesign clang clang++ make cmake pkg-config curl shasum tar; do
    command -v "$cmd" >/dev/null || die "Missing build tool: $cmd"
done
if [[ $arch == x86_64 ]]; then
    command -v nasm >/dev/null || die "Install NASM for the Intel build."
fi

output=$1
[[ $output == /* ]] || output="$PWD/$output"
while [[ $output == */ && $output != / ]]; do output=${output%/}; done
[[ ! -e $output && ! -L $output ]] || die "Output already exists: $output"
parent=$(dirname "$output")
mkdir -p "$parent"
source_dir=${VOIDCAST_MEDIA_SOURCES:-}
if [[ -n $source_dir ]]; then
    [[ -d $source_dir ]] || die "VOIDCAST_MEDIA_SOURCES must be a directory."
    source_dir=$(cd "$source_dir" && pwd -P)
fi

# Use a space-free prefix for the generated pkg-config files. Publish the
# verified tools by renaming a sibling directory on the output volume.
work=$(mktemp -d /tmp/voidcast-media.XXXXXXXX)
stage=
cleanup() {
    [[ -z $stage ]] || rm -rf -- "$stage"
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
stage=$(mktemp -d "$parent/.voidcast-media.XXXXXXXX")
chmod 755 "$stage"
licenses="$stage/Licenses"
mkdir -p "$licenses/Sources"
install -m 644 "$0" "$licenses/media.sh.txt"
cd "$work"

source_archive() {
    local name=$1 url=$2 expected=$3 destination=$4 actual
    if [[ -n $source_dir ]]; then
        cp "$source_dir/$name" "$name"
    else
        curl -q -fLsS --proto '=https' --proto-redir '=https' --retry 3 \
            --connect-timeout 20 --max-time 300 -o "$name" "$url"
    fi
    actual=$(shasum -a 256 "$name")
    [[ ${actual%% *} == "$expected" ]] || die "SHA-256 mismatch: $name"
    mkdir "$destination"
    tar -xf "$name" -C "$destination" --strip-components 1
    install -m 644 "$name" "$licenses/Sources/$name"
    printf '%s  %s\n%s\n\n' "$expected" "$name" "$url" >> "$licenses/source-archives.txt"
}

x264_revision=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
source_archive ffmpeg-9.1.tar.xz \
    https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz \
    1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433 ffmpeg
source_archive snappy-1.2.2.tar.gz \
    https://codeload.github.com/google/snappy/tar.gz/refs/tags/1.2.2 \
    90f74bc1fbf78a6c56b3c4a082a05103b3a56bb17bca1a27e052ea11723292dc snappy
source_archive "x264-$x264_revision.tar.gz" \
    "https://code.videolan.org/videolan/x264/-/archive/$x264_revision/x264-$x264_revision.tar.gz" \
    cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9 x264

install -m 644 ffmpeg/LICENSE.md ffmpeg/COPYING.* "$licenses/"
install -m 644 x264/COPYING "$licenses/x264-COPYING.txt"
install -m 644 snappy/COPYING "$licenses/Snappy-COPYING.txt"

prefix="$work/deps"
jobs=$(sysctl -n hw.ncpu)
[[ $jobs =~ ^[1-9][0-9]*$ ]] || die "Could not detect CPU count."
unset CFLAGS CXXFLAGS CPPFLAGS OBJCFLAGS LDFLAGS CPATH LIBRARY_PATH \
    C_INCLUDE_PATH CPLUS_INCLUDE_PATH PKG_CONFIG_PATH PKG_CONFIG_SYSROOT_DIR
export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-12.0}
export CC=/usr/bin/clang CXX=/usr/bin/clang++
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
export SDKROOT

cmake -S snappy -B snappy-build -G 'Unix Makefiles' \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_OSX_ARCHITECTURES="$arch" -DCMAKE_OSX_DEPLOYMENT_TARGET="$MACOSX_DEPLOYMENT_TARGET" \
    -DCMAKE_CXX_FLAGS="-Werror=return-type -ffile-prefix-map=$work=." \
    -DBUILD_SHARED_LIBS=OFF -DSNAPPY_BUILD_TESTS=OFF -DSNAPPY_BUILD_BENCHMARKS=OFF
cmake --build snappy-build --parallel "$jobs"
cmake --install snappy-build
(
    cd x264
    ./configure --prefix="$prefix" --enable-static --enable-pic --disable-cli --disable-opencl
    make -j"$jobs" install-lib-static
)
[[ -s $prefix/lib/libsnappy.a && -s $prefix/lib/libx264.a ]] || die "Missing static libraries."
pkg-config --exists x264 || die "Missing local x264.pc."

(
    cd ffmpeg
    # FFmpeg 9.1 checks Snappy with GNU libstdc++. Apple Clang uses libc++.
    sed 's/snappy_compress -lsnappy -lstdc++/snappy_compress -lsnappy -lc++/' configure > configure.darwin
    grep -F 'snappy_compress -lsnappy -lc++' configure.darwin >/dev/null || die "Unexpected Snappy check."
    sh ./configure.darwin --disable-autodetect --disable-doc --disable-ffplay \
        --disable-debug --disable-shared --enable-static --enable-pthreads \
        --enable-gpl --enable-libx264 --enable-libsnappy --enable-zlib \
        --enable-avfoundation --enable-audiotoolbox --enable-videotoolbox \
        --pkg-config-flags=--static --extra-cflags=-I../deps/include --extra-ldflags=-L../deps/lib
    make -j"$jobs" ffmpeg ffprobe
)

for tool in ffmpeg ffprobe; do
    bin="$stage/$tool"
    install -m 755 "ffmpeg/$tool" "$bin"
    [[ $(xcrun lipo -archs "$bin") == "$arch" ]] || die "Wrong architecture: $tool"
    xcrun otool -L "$bin" > "$tool.libs"
    awk 'NR>1 && $1 !~ /^\/(System\/Library|usr\/lib)\// {print; bad=1}
         END {exit (bad || NR<2)}' "$tool.libs" || die "$tool depends on a non-system library."
    xcrun otool -l "$bin" > "$tool.commands"
    if grep -w LC_RPATH "$tool.commands" >/dev/null; then die "Unexpected rpath in $tool."; fi
    # The app packager replaces these ad hoc signatures before distribution.
    codesign --force --sign - --timestamp=none "$bin"
    codesign --verify --strict "$bin"
    "$bin" -version > "$licenses/$tool-version.txt"
    grep -F "$tool version 9.1" "$licenses/$tool-version.txt" >/dev/null || die "Wrong $tool version."
done

# Enumerate compiled inputs without querying cameras or microphones.
features() {
    local flag=$1 feature
    shift
    "$stage/ffmpeg" -hide_banner "-$flag" > "$flag.txt"
    for feature in "$@"; do
        awk -v f="$feature" '$2==f {ok=1} END {exit !ok}' "$flag.txt" || die "Missing $flag: $feature"
    done
}
features devices avfoundation
features encoders dxv hap prores_ks libx264 pcm_f32le aac
features decoders dxv hap h264 hevc prores pcm_f32le aac
features formats f32le
features filters aresample scale

dd if=/dev/zero bs=960 count=1 2>/dev/null |
    "$stage/ffmpeg" -v error -f s16le -ar 48000 -ac 1 -i pipe:0 \
        -c:a pcm_f32le -f f32le silence.pcm
[[ $(wc -c < silence.pcm) -eq 1920 ]] || die "Unexpected float PCM size."
"$stage/ffmpeg" -v error -f lavfi -i color=size=128x80 -frames:v 1 \
    -c:v hap -format hap -compressor snappy sample.mov
tag=$("$stage/ffprobe" -v error -select_streams v:0 -show_entries stream=codec_tag_string \
      -of default=nw=1:nk=1 sample.mov)
[[ $tag == Hap1 ]] || die "Hap round trip failed."

[[ ! -e $output && ! -L $output ]] || die "Output already exists: $output"
mv "$stage" "$output"
stage=
printf 'FFmpeg 9.1 and ffprobe (%s): %s\n' "$arch" "$output"
