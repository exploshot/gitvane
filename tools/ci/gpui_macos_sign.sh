#!/bin/sh
set -eu

output=$2
bundle=$3
app=$(mktemp -d)/$bundle
cp -R "$1" "$app"
certificate=/run/secrets/apple-certificate-base64
password=/run/secrets/apple-certificate-password
api_key=/run/secrets/app-store-connect-api-key
tools=/tools
daemon="$app/$(PYTHONPATH="$tools" python3 -c 'from daemon_bundle import DAEMON_BUNDLES, MACOS_TARGET; print(f"{DAEMON_BUNDLES}/{MACOS_TARGET}")')"
manifest=$tools/Cargo.toml
entitlements=$tools/macos-entitlements.plist
gv=Contents/MacOS/gv
set -- --entitlements-xml-file "$entitlements" \
  --entitlements-xml-file "$gv:$entitlements" \
  --entitlements-xml-file "${daemon#"$app"/}/gitvane-daemon:$entitlements"

mode=adhoc
if [ -f "$certificate" ]; then
  trap 'rm -f /tmp/apple-certificate.p12' EXIT
  base64 -d "$certificate" > /tmp/apple-certificate.p12
  rcodesign sign "$@" --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --for-notarization "$app"
  python3 "$tools"/daemon_bundle.py --refresh-signed-macos "$daemon" "$manifest"
  python3 "$tools"/daemon_bundle.py --verify-macos "$daemon" "$manifest"
  rcodesign sign --shallow "$@" --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --for-notarization "$app"
  mode=signed
  if [ -f "$api_key" ]; then
    rcodesign notary-submit --api-key-file "$api_key" --wait --staple "$app"
    mode=notarized
  fi
else
  rcodesign sign "$@" "$app"
  python3 "$tools"/daemon_bundle.py --refresh-signed-macos "$daemon" "$manifest"
  python3 "$tools"/daemon_bundle.py --verify-macos "$daemon" "$manifest"
  rcodesign sign --shallow "$@" "$app"
fi
echo "gpui-macos-bundle: signing mode $mode" >&2

python3 "$tools"/gpui_macos_validate.py "$app" "$manifest"
for executable in "$app/Contents/MacOS/gitvane-gpui" "$app/$gv" "$daemon/gitvane-daemon"; do
  rcodesign print-signature-info "$executable" | grep -F com.apple.security.virtualization > /dev/null || {
    echo "gpui-macos-bundle: ${executable#"$app"/} is signed without the virtualization entitlement" >&2
    exit 1
  }
done
mkdir -p "$output"
(cd "$(dirname "$app")" && zip -qry "$output/${bundle%.app}.app.zip" "$bundle")
printf '%s\n' "$mode" > "$output/signing.txt"
(cd "$output" && sha256sum -- *.app.zip > SHA256SUMS)
