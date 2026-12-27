#!/usr/bin/env bash
# Builds the download for the system it runs on and puts it in dist.
set -euo pipefail
name=RustyDisk-$1
mkdir -p dist
case $(uname) in
  Darwin)
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    export MACOSX_DEPLOYMENT_TARGET=11.0
    cargo build --release --locked --target aarch64-apple-darwin --target x86_64-apple-darwin
    app=target/RustyDisk.app
    rm -rf "$app" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    lipo -create -output "$app/Contents/MacOS/rustydisk" target/{aarch64,x86_64}-apple-darwin/release/rustydisk
    sips -s format icns docs/images/icon.png --out "$app/Contents/Resources/icon.icns" > /dev/null
    cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>RustyDisk</string>
<key>CFBundleIdentifier</key><string>io.github.rady96.rustydisk</string>
<key>CFBundleExecutable</key><string>rustydisk</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$1</string>
<key>CFBundleVersion</key><string>$1</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
    # Not a paid signature, but Apple's own chips refuse to run anything without one.
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    ditto -c -k --keepParent "$app" "dist/$name-macos-universal.zip"
    # The usual Mac installer: a window where the app is dragged onto Applications.
    box=$(mktemp -d)
    ditto "$app" "$box/RustyDisk.app"
    ln -s /Applications "$box/Applications"
    # Creating it sometimes fails with "Resource busy" on GitHub's machines.
    for _ in 1 2 3 4 5; do hdiutil create -quiet -ov -volname RustyDisk -srcfolder "$box" -format UDZO -imagekey zlib-level=9 "dist/$name-macos-universal.dmg" && break; sleep 3; done
    hdiutil verify -quiet "dist/$name-macos-universal.dmg"
    ;;
  Linux)
    cargo build --release --locked
    tar -czf "dist/$name-linux-x86_64.tar.gz" -C target/release rustydisk
    ;;
  *)
    cargo build --release --locked
    cp target/release/rustydisk.exe "dist/$name-windows-x86_64.exe"
    ;;
esac
ls -l dist
