#!/bin/sh
# Keep earlier bundles, including any user data stored alongside them.
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --bin serial24
mkdir -p dist .staging
stage=$(mktemp -d "$PWD/.staging/mac.XXXXXXXX")
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' assets/Info.plist)
base="Serial24-$version-macOS-$(uname -m)"
name="$base"
revision=1
while [ -e "dist/$name" ] || [ -e "dist/$name.zip" ]; do
  revision=$((revision+1))
  name="$base-r$revision"
done
folder="$stage/$name"
bundle="$folder/Serial24.app"
icons="$stage/Serial24.iconset"
mkdir -p "$icons" "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "${CARGO_TARGET_DIR:-target}/release/serial24" "$bundle/Contents/MacOS/serial24"
cp assets/Info.plist "$bundle/Contents/Info.plist"
plutil -lint "$bundle/Contents/Info.plist"
if [ -f assets/serial24.png ]; then
  # Use the full-resolution transparent source for every macOS representation.
  for pixels in 16 32 128 256 512; do
    sips -s format png -z "$pixels" "$pixels" assets/serial24.png --out "$icons/icon_${pixels}x${pixels}.png" >/dev/null
    double=$((pixels * 2))
    sips -s format png -z "$double" "$double" assets/serial24.png --out "$icons/icon_${pixels}x${pixels}@2x.png" >/dev/null
  done
  iconutil --convert icns --output "$bundle/Contents/Resources/Serial24.icns" "$icons"
else
  /usr/libexec/PlistBuddy -c 'Delete :CFBundleIconFile' "$bundle/Contents/Info.plist"
fi
codesign --force --sign - --timestamp=none "$bundle"
codesign --verify --strict "$bundle"
mkdir -p "$folder/profiles"
cp profiles/temperature8.json "$folder/profiles/"
cp tools/Serial24-guide.md "$folder/README.md"
cp LICENSE "$folder/LICENSE"
cp tools/Demo.command tools/Software.command "$folder/"
chmod +x "$folder/"*.command
ditto -c -k --sequesterRsrc --keepParent "$folder" "$stage/$name.zip"
mv -n "$folder" "dist/$name"
mv -n "$stage/$name.zip" "dist/$name.zip"
codesign --verify --strict "dist/$name/Serial24.app"
printf '%s\n' "$PWD/dist/$name/Serial24.app" "$PWD/dist/$name.zip"
shasum -a 256 "dist/$name.zip"
