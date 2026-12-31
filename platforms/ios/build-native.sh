#!/bin/sh
# Builds the engine for iPhones and for the simulator and packs it for Xcode.
#
# usage: platforms/ios/build-native.sh        (on a Mac with Xcode)
#
# Needs the Rust targets: rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
set -e
cd "$(dirname "$0")/../.."
export IPHONEOS_DEPLOYMENT_TARGET=15.0
for target in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
    cargo rustc --release --target $target -p tb-ffi --crate-type staticlib
done
to=platforms/ios/build
rm -rf "$to"
mkdir -p "$to/include" "$to/simulator"
cp crates/ffi/include/tinybrowser.h "$to/include/"
cat > "$to/include/module.modulemap" <<'M'
module TinyBrowserCore {
    header "tinybrowser.h"
    export *
}
M
lipo -create target/aarch64-apple-ios-sim/release/libtinybrowser.a target/x86_64-apple-ios/release/libtinybrowser.a \
    -output "$to/simulator/libtinybrowser.a"
xcodebuild -create-xcframework \
    -library target/aarch64-apple-ios/release/libtinybrowser.a -headers "$to/include" \
    -library "$to/simulator/libtinybrowser.a" -headers "$to/include" \
    -output "$to/TinyBrowserCore.xcframework"
