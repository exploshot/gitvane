#!/usr/bin/env bash
set -euo pipefail

usage() { echo "usage: $0 <bundle-directory> <output-directory> <target> <daemon-bundle>" >&2; exit 2; }
[ "$#" -eq 4 ] || usage
bundle=$1
output=$2
target=$3
daemon_bundle=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
config="$root/src-tauri/tauri.conf.json"
entitlements="$root/src-tauri/entitlements.plist"

case "$target" in aarch64-apple-darwin|x86_64-apple-darwin) ;; *) echo "macos-package: unsupported target $target" >&2; exit 2;; esac
set -- "$bundle"/*.app
[ "$#" -eq 1 ] && [ -d "$1" ] || { echo "macos-package: expected exactly one .app in $bundle" >&2; exit 1; }
app=$1
sidecar="$app/Contents/MacOS/gitvane-structural-helper"
name=$(basename "$app" .app)
executable=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")

python3 "$root/tools/ci/daemon_bundle.py" --verify-macos "$daemon_bundle" "$root/Cargo.toml"
daemon_resources="$app/Contents/Resources/daemon-bundles/aarch64-apple-darwin"
mkdir -p "$daemon_resources"
cp "$daemon_bundle/gitvane-daemon" "$daemon_bundle/manifest.json" "$daemon_resources/"
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
	codesign --force --timestamp --options runtime --sign "$APPLE_SIGNING_IDENTITY" "$daemon_resources/gitvane-daemon"
else
	codesign --force --sign - "$daemon_resources/gitvane-daemon"
fi
codesign --verify --strict "$daemon_resources/gitvane-daemon"
python3 "$root/tools/ci/daemon_bundle.py" --refresh-signed-macos "$daemon_resources" "$root/Cargo.toml"
python3 "$root/tools/ci/daemon_bundle.py" --verify-macos "$daemon_resources" "$root/Cargo.toml"

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
	codesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$sidecar"
	codesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$app"
else
	codesign --force --entitlements "$entitlements" --sign - "$sidecar"
	codesign --force --entitlements "$entitlements" --sign - "$app"
fi
codesign --verify --deep --strict --verbose=2 "$app"

python3 "$root/tools/ci/desktop_smoke.py" --config "$config" -- "$app/Contents/MacOS/$executable"

mkdir -p "$output"
dmg="$output/${name}_${version}_${target}.dmg"
rm -f "$dmg"
hdiutil create -volname "$name" -srcfolder "$app" -ov -format UDZO "$dmg"
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
	codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$dmg"
fi
hdiutil verify "$dmg"
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
	keychain="${RUNNER_TEMP:?}/ngg-signing.keychain-db"
	profile=ngg-notarization
	NGG_NOTARY_KEYCHAIN="$keychain" NGG_NOTARY_PROFILE="$profile" expect <<'EXPECT'
log_user 0
set timeout 120
spawn xcrun notarytool store-credentials $env(NGG_NOTARY_PROFILE) --apple-id $env(APPLE_ID) --team-id $env(APPLE_TEAM_ID) --keychain $env(NGG_NOTARY_KEYCHAIN)
expect {
    -re {(?i)password[^\r\n]*:} {}
    eof { exit 1 }
    timeout { exit 1 }
}
send -- "$env(APPLE_PASSWORD)\r"
expect {
    eof {}
    timeout { exit 1 }
}
set result [wait]
exit [lindex $result 3]
EXPECT
	xcrun notarytool submit "$dmg" --keychain-profile "$profile" --keychain "$keychain" --wait
	xcrun stapler staple "$dmg"
	xcrun stapler staple "$app"
	xcrun stapler validate "$dmg"
	mode=notarized
elif [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
	mode=signed
else
	mode=ad-hoc
fi
ditto -c -k --keepParent "$app" "$output/${name}_${version}_${target}.app.zip"
cp "$bundle/source-revision.txt" "$output/source-revision.txt"
printf '%s\n' "$mode" > "$output/signing.txt"
(cd "$output" && shasum -a 256 -- *.dmg *.app.zip > SHA256SUMS)
echo "macos-package: $dmg ($mode)"
