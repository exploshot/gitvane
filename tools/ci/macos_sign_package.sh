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
version=$(python3 -c 'import plistlib,sys; print(plistlib.load(open(sys.argv[1], "rb"))["CFBundleShortVersionString"])' "$app/Contents/Info.plist")
daemon="$app/Contents/Resources/daemon-bundles/aarch64-apple-darwin"
python3 /src/tools/ci/daemon_bundle.py --verify-macos "$daemon" /src/Cargo.toml

mode=unsigned
if [ -n "$certificate" ]; then
  test -n "$password" || { echo 'certificate password is required' >&2; exit 1; }
  trap 'rm -f /tmp/apple-certificate.p12' EXIT
  base64 -d "$certificate" > /tmp/apple-certificate.p12
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --code-signature-flags runtime "$daemon/gitvane-daemon"
  python3 /src/tools/ci/daemon_bundle.py --refresh-signed-macos "$daemon" /src/Cargo.toml
  python3 /src/tools/ci/daemon_bundle.py --verify-macos "$daemon" /src/Cargo.toml
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --code-signature-flags runtime --entitlements-xml-file /src/src-tauri/entitlements.plist "$app/Contents/MacOS/gitvane-structural-helper"
  rcodesign sign --shallow --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --code-signature-flags runtime --entitlements-xml-file /src/src-tauri/entitlements.plist "$app"
  mode=signed
fi

mkdir -p "$output"
dmg="$output/${name}_${version}_${target}.dmg"
mkdmg -volname "$name" -app "$app" -output "$dmg"
if [ "$mode" = signed ]; then
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" "$dmg"
  if [ -n "$api_key" ]; then
    rcodesign notary-submit --api-key-file "$api_key" --wait --staple "$dmg"
    rcodesign staple "$app"
    mode=notarized
  fi
fi
(cd "$bundle" && zip -qry "$output/${name}_${version}_${target}.app.zip" "${name}.app")
cp "$bundle/source-revision.txt" "$output/source-revision.txt"
printf '%s\n' "$mode" > "$output/signing.txt"
(cd "$output" && sha256sum -- *.dmg *.app.zip > SHA256SUMS)
