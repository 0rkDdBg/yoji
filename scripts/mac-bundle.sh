#!/bin/sh
# Wraps a macOS build of yoji and yoji-cli in target/yoji.app with an ad hoc
# signature. The bundle provides its identity and icon, and declares the
# mailto: and yoji: links it opens.
#
#   cargo build --release -p yoji-app -p yoji-cli --features yoji-app/custom-protocol
#   sh scripts/licenses.sh    # optional, adds the third-party notices
#   sh scripts/mac-bundle.sh [release|debug]
set -eu
profile=${1:-release}
cd "$(dirname "$0")/.."
conf=app/src-tauri/tauri.conf.json
version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' $conf)
id=$(sed -n 's/^  "identifier": "\(.*\)",$/\1/p' $conf)
app=target/yoji.app

rm -rf $app
mkdir -p $app/Contents/MacOS $app/Contents/Resources
cp target/$profile/yoji $app/Contents/MacOS/yoji
cp target/$profile/yoji-cli $app/Contents/MacOS/yoji-cli
cp app/src-tauri/icons/icon.icns $app/Contents/Resources/yoji.icns
if [ -f target/THIRD-PARTY-LICENSES.txt ]; then
  cp target/THIRD-PARTY-LICENSES.txt $app/Contents/Resources/
fi
cat > $app/Contents/Info.plist <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>yoji</string>
  <key>CFBundleIdentifier</key><string>$id</string>
  <key>CFBundleIconFile</key><string>yoji</string>
  <key>CFBundleName</key><string>yoji</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key><array>
    <dict><key>CFBundleURLName</key><string>Email Address URL</string>
      <key>CFBundleURLSchemes</key><array><string>mailto</string></array></dict>
    <dict><key>CFBundleURLName</key><string>$id</string>
      <key>CFBundleURLSchemes</key><array><string>yoji</string></array></dict>
  </array>
</dict></plist>
PLIST
codesign --force --sign - $app/Contents/MacOS/yoji-cli
codesign --force --sign - $app
echo $app
