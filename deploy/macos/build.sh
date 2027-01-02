#!/bin/bash
# Run from the workspace root on a Mac with Xcode.
set -euo pipefail
case "$#:${1-}" in
    0:|1:--community) ;;
    *) echo "Usage: bash deploy/macos/build.sh [--community]" >&2; exit 2 ;;
esac
[[ "$(uname -s)" == Darwin ]] || { echo "Requires macOS." >&2; exit 1; }
arch=$(uname -m)
case "$arch" in
    arm64|x86_64) ;;
    *) echo "Unsupported Mac architecture: $arch" >&2; exit 1 ;;
esac
target=target/mac-community
export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-12.0}
SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
export SDKROOT
clang_lib=$(dirname "$(xcrun --find clang)")/../lib
if [[ -f "$clang_lib/libclang.dylib" ]]; then export LIBCLANG_PATH="$clang_lib"; fi
mkdir -p target/native
python3 -B deploy/macos/syphon.py --arch "$(uname -m)"
for name in voidcast-network voidcast-transfer; do
    CGO_ENABLED=0 go build -mod=readonly -buildvcs=false -trimpath -ldflags="-s -w" \
        -o "target/native/$name" "./cmd/$name"
done
# GPUI can compile its Metal shaders at runtime. This avoids a dependency
# on Xcode's optional Metal command-line package on hosted build machines.
args=(--release --locked --no-default-features -p voidcast-studio --bin voidcast-studio
      --target-dir "$target" --features gpui-ui,gpui/runtime_shaders)
cargo build "${args[@]}"
# Test the live workflow with the same CPU, features and optimisation as
# the .app. No physical output, microphone or network permissions required.
RUST_MIN_STACK=16777216 cargo test "${args[@]}" -- --test-threads=2 --color never \
    autoshow:: gpui_app::auto_runtime:: workspace::column_check::auto_runtime:: \
    auto_hidden_pad auto_mix_ auto_release_drops opacity_pickup_matches auto_seek_replays \
    timecode:: dmx:: real_net_sync::artnet:: show_file::recovery:: gpui_app::recovery:: \
    foreign_absolute_media mac_cloud_only_clips visible_projector_survives \
    preflight_detects_partial losing_a_projector projector_loss_revokes \
    perspective_split_ perspective_guides_ rehearse_show::tests::
studio="$target/release/voidcast-studio"
for file in "$studio" target/native/voidcast-network target/native/voidcast-transfer; do
    [[ "$(xcrun lipo -archs "$file")" == "$arch" ]] || {
        echo "Expected a native $arch build of $file" >&2
        exit 1
    }
done
[[ "$("$studio" --edition)" == community ]] || { echo "Expected Community Studio." >&2; exit 1; }
"$studio" --self-test
"$studio" --audio-backends
xcrun otool -L "$studio"
