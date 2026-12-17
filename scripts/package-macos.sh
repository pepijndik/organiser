#!/bin/sh
# Build Organiser.app for macOS (Apple silicon and Intel in one app) and zip it into dist/.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=dist
app="$out/Organiser.app"

cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/organiser" \
    target/aarch64-apple-darwin/release/organiser \
    target/x86_64-apple-darwin/release/organiser

# Icon, drawn by the app itself.
work=$(mktemp -d)
"$app/Contents/MacOS/organiser" --write-icon "$work/icon.png"
mkdir "$work/Organiser.iconset"
for s in 16 32 128 256 512; do
    sips -z $s $s "$work/icon.png" --out "$work/Organiser.iconset/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z $d $d "$work/icon.png" --out "$work/Organiser.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$work/Organiser.iconset" -o "$app/Contents/Resources/Organiser.icns"
rm -rf "$work"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Organiser</string>
    <key>CFBundleDisplayName</key><string>Organiser</string>
    <key>CFBundleIdentifier</key><string>app.Organiser.Organiser</string>
    <key>CFBundleExecutable</key><string>organiser</string>
    <key>CFBundleIconFile</key><string>Organiser</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.photography</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Ad hoc signature (no Apple developer account): enough to run after "Open" in Finder.
codesign --force --deep --sign - "$app"

ditto -c -k --keepParent "$app" "$out/Organiser-$version-macos.zip"
echo "Wrote $out/Organiser-$version-macos.zip"
