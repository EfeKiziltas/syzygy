#!/usr/bin/env bash
# Builds target/release/bundle/Syzygy.app from an already built binary.
#
# Usage: scripts/bundle-macos.sh [path-to-binary]
# The binary defaults to target/release/syzygy (run `cargo build --release` first).
set -euo pipefail

# Whoever unpacks the app may read and start it, and only its owner may change
# it, whatever the machine that builds allows by default.
umask 022

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
binary="${1:-$root/target/release/syzygy}"
app="$root/target/release/bundle/Syzygy.app"

if [[ ! -f "$binary" ]]; then
  echo "error: binary not found: $binary (run 'cargo build --release' first)" >&2
  exit 1
fi

# The first `version = "..."` in the workspace manifest is [workspace.package].
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n 1)"
if [[ -z "$version" ]]; then
  echo "error: no version found in $root/Cargo.toml" >&2
  exit 1
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/syzygy"
chmod +x "$app/Contents/MacOS/syzygy"
cp "$root/assets/icon.icns" "$app/Contents/Resources/icon.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Syzygy</string>
  <key>CFBundleDisplayName</key>
  <string>Syzygy</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.efekiziltas.syzygy</string>
  <key>CFBundleExecutable</key>
  <string>syzygy</string>
  <key>CFBundleIconFile</key>
  <string>icon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.music</string>
</dict>
</plist>
PLIST

# Ad-hoc signature: no paid certificate, but macOS needs some signature on Apple silicon.
# A Mac signs with Apple's codesign. Linux, where the release workflow builds,
# has rcodesign, which writes the same kind of signature.
if command -v codesign > /dev/null; then
  codesign --force --deep --sign - "$app"
elif command -v rcodesign > /dev/null; then
  rcodesign sign "$app"
else
  echo "error: neither codesign nor rcodesign was found to sign $app" >&2
  exit 1
fi
echo "Built $app (version $version)"
