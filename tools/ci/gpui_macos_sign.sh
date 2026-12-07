#!/bin/sh
set -eu

app=$1
output=$2
bundle=$3
certificate=/run/secrets/apple-certificate-base64
password=/run/secrets/apple-certificate-password
api_key=/run/secrets/app-store-connect-api-key
elf_resources='Contents/Resources/daemon-bundles/*-linux-musl/**'

mode=adhoc
if [ -f "$certificate" ]; then
  trap 'rm -f /tmp/apple-certificate.p12' EXIT
  base64 -d "$certificate" > /tmp/apple-certificate.p12
  rcodesign sign --p12-file /tmp/apple-certificate.p12 --p12-password-file "$password" --for-notarization --exclude "$elf_resources" "$app"
  mode=signed
  if [ -f "$api_key" ]; then
    rcodesign notary-submit --api-key-file "$api_key" --wait --staple "$app"
    mode=notarized
  fi
else
  rcodesign sign --exclude "$elf_resources" "$app"
fi
echo "gpui-macos-bundle: signing mode $mode" >&2

python3 /tools/gpui_macos_validate.py "$app"
rcodesign print-signature-info "$app" > /dev/null
mkdir -p "$output"
(cd "$(dirname "$app")" && zip -qry "$output/${bundle%.app}.app.zip" "$bundle")
printf '%s\n' "$mode" > "$output/signing.txt"
(cd "$output" && sha256sum -- *.app.zip > SHA256SUMS)
