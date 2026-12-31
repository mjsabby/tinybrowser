#!/bin/sh
# Builds the engine for Android and puts it where Gradle finds it.
#
# usage: ANDROID_NDK_HOME=… platforms/android/build-native.sh [abi…]
#
# Needs the Rust targets: rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
set -e
cd "$(dirname "$0")/../.."
: "${ANDROID_NDK_HOME:?has to be set to the folder of the NDK}"
bin=$(echo "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin)
level=24
for abi in ${*:-arm64-v8a armeabi-v7a x86_64}; do
    case $abi in
        arm64-v8a) target=aarch64-linux-android clang=aarch64-linux-android ;;
        armeabi-v7a) target=armv7-linux-androideabi clang=armv7a-linux-androideabi ;;
        x86_64) target=x86_64-linux-android clang=x86_64-linux-android ;;
        *) echo "unknown: $abi" >&2 && exit 1 ;;
    esac
    name=$(echo "$target" | tr 'a-z-' 'A-Z_')
    # Devices can have pages of 16 KiB.
    env "CARGO_TARGET_${name}_LINKER=$bin/$clang$level-clang" \
        "CARGO_TARGET_${name}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
        cargo build --release --target "$target" -p tb-jni
    to=platforms/android/tinybrowser/src/main/jniLibs/$abi
    mkdir -p "$to"
    "$bin/llvm-strip" -o "$to/libtinybrowser_jni.so" "target/$target/release/libtinybrowser_jni.so"
    ls -l "$to/libtinybrowser_jni.so"
done
