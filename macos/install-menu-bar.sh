#!/bin/sh
set -eu

project=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$project"
case "${1:-}" in
    ''|--login) ;;
    *) printf '%s\n' 'Usage: sh macos/install-menu-bar.sh [--login]' >&2; exit 2 ;;
esac

if [ -z "${OKOM_MENU_BINARY:-}" ]; then
    cargo build --locked
fi
binary=${OKOM_MENU_BINARY:-"$project/target/debug/one-keyboard-one-mouse"}
test -x "$binary"

applications="$HOME/Applications"
app="$applications/One Keyboard One Mouse.app"
mkdir -p "$applications"
staging=$(mktemp -d "$applications/.okom-menu.XXXXXX")
trap 'rm -rf -- "$staging"' EXIT
contents="$staging/One Keyboard One Mouse.app/Contents"
mkdir -p "$contents/MacOS"
install -m 755 "$binary" "$contents/MacOS/one-keyboard-one-mouse"
install -m 644 "$project/macos/Info.plist" "$contents/Info.plist"
/usr/bin/plutil -insert OKOMProjectPath -string "$project" "$contents/Info.plist"
/usr/bin/codesign --force --sign "${OKOM_SIGN_IDENTITY:--}" "$staging/One Keyboard One Mouse.app"
/usr/bin/codesign --verify --strict "$staging/One Keyboard One Mouse.app"

if [ -e "$app" ]; then
    identifier=$(/usr/bin/plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")
    if [ "$identifier" != 'com.github.tch1001.okom' ]; then
        printf '%s\n' "The name is already used by another app at $app" >&2
        exit 1
    fi
    if /usr/bin/pgrep -f "^${app}/Contents/MacOS/one-keyboard-one-mouse( --start-at-login| run( .*)?)?$" >/dev/null; then
        printf '%s\n' 'Quit One Keyboard One Mouse from its menu before installing an update.' >&2
        exit 1
    fi
    mv "$app" "$staging/previous.app"
fi
if ! mv "$staging/One Keyboard One Mouse.app" "$app"; then
    if [ -d "$staging/previous.app" ]; then mv "$staging/previous.app" "$app"; fi
    exit 1
fi

if [ "${1:-}" = '--login' ]; then
    /usr/bin/open -g -n "$app" --args --start-at-login
else
    /usr/bin/open -g -n "$app"
fi
