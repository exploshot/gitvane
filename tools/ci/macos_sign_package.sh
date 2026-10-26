#!/usr/bin/env bash
set -euo pipefail

bundle=$1
output=$2
target=$3
certificate=${APPLE_CERTIFICATE_FILE:-}
password=${APPLE_CERTIFICATE_PASSWORD_FILE:-}
api_key=${APPLE_APP_STORE_CONNECT_API_KEY_FILE:-}

test "$target" = aarch64-apple-darwin
set -- "$bundle"/*.app
test "$#" -eq 1 && test -d "$1"
app=$1
name=$(basename "$app" .app)
readarray -t app_info < <(python3 -c 'import plistlib,sys; info=plistlib.load(open(sys.argv[1], "rb")); print(info["CFBundleShortVersionString"]); print(info["CFBundleExecutable"])' "$app/Contents/Info.plist")
test "${#app_info[@]}" -eq 2
version=${app_info[0]}
executable=${app_info[1]}
daemon="$app/Contents/Resources/daemon-bundles/aarch64-apple-darwin"
python3 /src/tools/ci/daemon_bundle.py --verify-macos "$daemon" /src/Cargo.toml

mode=unsigned
if [ -n "$certificate" ]; then
  test -n "$password" || { echo 'certificate password is required' >&2; exit 1; }
  trap 'rm -f /tmp/apple-certificate.p12' EXIT
  base64 -d "$certificate" > /tmp/apple-certificate.p12
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --for-notarization --entitlements-xml-file /src/src-tauri/entitlements.plist --entitlements-xml-file Contents/MacOS/gitvane-structural-helper:/src/src-tauri/entitlements.plist "$app"
  python3 /src/tools/ci/daemon_bundle.py --refresh-signed-macos "$daemon" /src/Cargo.toml
  python3 /src/tools/ci/daemon_bundle.py --verify-macos "$daemon" /src/Cargo.toml
  rcodesign sign --shallow --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --for-notarization --entitlements-xml-file /src/src-tauri/entitlements.plist "$app"
  rcodesign verify "$daemon/gitvane-daemon"
  rcodesign verify "$app/Contents/MacOS/gitvane-structural-helper"
  rcodesign verify "$app/Contents/MacOS/$executable"
  rcodesign print-signature-info "$app" > /dev/null
  mode=signed
fi

mkdir -p "$output"
dmg="$output/${name}_${version}_${target}.dmg"
mkdmg -volname "$name" -app "$app" -output "$dmg"
if [ "$mode" = signed ]; then
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" "$dmg"
  rcodesign print-signature-info "$dmg" > /dev/null
  if [ -n "$api_key" ]; then
    rcodesign notary-submit --api-key-file "$api_key" --wait --staple "$dmg"
    rcodesign staple "$app"
    mode=notarized
  fi
fi
(cd "$bundle" && zip -qry "$output/${name}_${version}_${target}.app.zip" "${name}.app")
cp "$bundle/source-revision.txt" "$output/source-revision.txt"
printf '%s\n' "$mode" > "$output/signing.txt"
python3 /src/tools/ci/macos_validate_package.py "$output"
(cd "$output" && sha256sum -- *.dmg *.app.zip > SHA256SUMS)
