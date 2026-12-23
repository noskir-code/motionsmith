#!/bin/sh
# Build Motionsmith.app (and optionally a .dmg) on an Apple silicon Mac.
#
#   packaging/macos/make-app.sh            → target/release/Motionsmith.app
#   packaging/macos/make-app.sh --dmg      → also target/release/Motionsmith.dmg
#
# Needs: Rust, Xcode command-line tools, cmake, pkg-config and FFmpeg
# (brew install ffmpeg cmake pkg-config).
#
# The app links Homebrew's FFmpeg libraries. To make an app that also runs on
# Macs without Homebrew:
#   * brew install dylibbundler   → the libraries are copied into the bundle
#   * FFMPEG=/path/to/static/ffmpeg → that (self-contained) ffmpeg program is
#     shipped for exporting; otherwise the Homebrew one is used at run time.
set -eu
cd "$(dirname "$0")/../.."

# Apple silicon only: Homebrew stopped publishing prebuilt Intel macOS
# packages in August 2026, so Intel Macs are no longer supported.
if [ "$(uname -m)" != "arm64" ]; then
    echo "Motionsmith for macOS is built for Apple silicon (arm64) only; this Mac is $(uname -m)." >&2
    exit 1
fi

# speech to text uses Metal here, not the default Vulkan backend
cargo build --release --no-default-features
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
APP=target/release/Motionsmith.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/motionsmith "$APP/Contents/MacOS/motionsmith"
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# icons: app + project file, every size macOS asks for
make_icns() { # $1 = name, $2 = extra export-icon flag
    set_dir="target/release/$1.iconset"
    rm -rf "$set_dir"; mkdir -p "$set_dir"
    for s in 16 32 128 256 512; do
        target/release/motionsmith export-icon "$set_dir/icon_${s}x${s}.png" "$s" $2
        target/release/motionsmith export-icon "$set_dir/icon_${s}x${s}@2x.png" "$((s * 2))" $2
    done
    iconutil -c icns "$set_dir" -o "$APP/Contents/Resources/$1.icns"
    rm -rf "$set_dir"
}
make_icns Motionsmith ""
make_icns MotionsmithProject --project

if [ -n "${FFMPEG:-}" ]; then
    cp "$FFMPEG" "$APP/Contents/Resources/ffmpeg"
    chmod +x "$APP/Contents/Resources/ffmpeg"
    echo "Bundled $FFMPEG"
fi
if command -v dylibbundler >/dev/null 2>&1; then
    dylibbundler -od -b -x "$APP/Contents/MacOS/motionsmith" -d "$APP/Contents/Frameworks" -p @executable_path/../Frameworks >/dev/null
    echo "Bundled the FFmpeg libraries"
fi

# ad-hoc signature so Gatekeeper lets the local build run
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
# refresh Launch Services so .msproj files get the icon and open with the app
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true
echo "Built $APP"

if [ "${1:-}" = "--dmg" ]; then
    rm -f target/release/Motionsmith.dmg
    hdiutil create -volname Motionsmith -srcfolder "$APP" -ov -format UDZO target/release/Motionsmith.dmg
    echo "Built target/release/Motionsmith.dmg"
fi
