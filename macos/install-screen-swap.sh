#!/bin/sh
set -eu

project=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
applications="$HOME/Applications"
app="$applications/OKOM Display Swap.app"
mkdir -p "$applications"
staging=$(mktemp -d "$applications/.okom-swap.XXXXXX")
trap 'rm -rf -- "$staging"' EXIT
contents="$staging/OKOM Display Swap.app/Contents"
mkdir -p "$contents/MacOS"
clang -fobjc-arc -O2 -c "$project/macos/VirtualDesktop.m" -o "$staging/VirtualDesktop.o"
swiftc -swift-version 5 -parse-as-library -O -import-objc-header "$project/macos/VirtualDesktop.h" \
    "$project/macos/ScreenSwap.swift" "$project/macos/VideoCodec.swift" \
    "$staging/VirtualDesktop.o" -o "$contents/MacOS/OKOMDisplaySwap"
cat > "$contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>OKOM Display Swap</string>
<key>CFBundleExecutable</key><string>OKOMDisplaySwap</string>
<key>CFBundleIdentifier</key><string>com.github.tch1001.okom.displayswap</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
</dict></plist>
EOF
/usr/bin/codesign --force --sign "${OKOM_SIGN_IDENTITY:--}" "$staging/OKOM Display Swap.app"
/usr/bin/codesign --verify --strict "$staging/OKOM Display Swap.app"

if [ -e "$app" ]; then
    identifier=$(/usr/bin/plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")
    if [ "$identifier" != 'com.github.tch1001.okom.displayswap' ]; then
        printf '%s\n' "The name is already used by another app at $app" >&2
        exit 1
    fi
    if /usr/bin/pgrep -f "$app/Contents/MacOS/OKOMDisplaySwap" >/dev/null; then
        printf '%s\n' 'Close OKOM Display Swap before installing an update.' >&2
        exit 1
    fi
    mv "$app" "$staging/previous.app"
fi
if ! mv "$staging/OKOM Display Swap.app" "$app"; then
    if [ -d "$staging/previous.app" ]; then mv "$staging/previous.app" "$app"; fi
    exit 1
fi
