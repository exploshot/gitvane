#!/usr/bin/env bash
set -uo pipefail

binary="${1:?macos-dev-codesign-runner.sh requires the built binary path as \$1, per cargo target.runner}"
shift

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
config_file="$repo_root/src-tauri/tauri.macos.conf.json"
entitlements="$repo_root/src-tauri/entitlements.plist"

if [[ ! -f "$config_file" ]]; then
  echo "gitvane: macos dev codesign skipped (no $config_file; see docs/provider-oauth-onboarding.md NGG-337)" >&2
  exec "$binary" "$@"
fi

if [[ ! -f "$entitlements" ]]; then
  echo "gitvane: macos dev codesign skipped (missing $entitlements)" >&2
  exec "$binary" "$@"
fi

if ! command -v codesign >/dev/null 2>&1; then
  echo "gitvane: macos dev codesign skipped (codesign not found on PATH)" >&2
  exec "$binary" "$@"
fi

identity="$(python3 -c '
import json, sys
try:
    with open(sys.argv[1]) as handle:
        data = json.load(handle)
    value = data.get("bundle", {}).get("macOS", {}).get("signingIdentity", "")
    print(value if isinstance(value, str) else "")
except Exception:
    print("")
' "$config_file")"

if [[ -z "$identity" ]]; then
  echo "gitvane: macos dev codesign skipped (no bundle.macOS.signingIdentity in $config_file)" >&2
  exec "$binary" "$@"
fi

if ! command -v security >/dev/null 2>&1 || ! security find-identity -v -p codesigning 2>/dev/null | grep -qF "$identity"; then
  echo "gitvane: macos dev codesign skipped (identity \"$identity\" not trusted for code signing in any keychain)" >&2
  exec "$binary" "$@"
fi

if codesign --force --sign "$identity" --entitlements "$entitlements" "$binary" >/dev/null 2>&1; then
  echo "gitvane: macos dev codesign applied ($identity)" >&2
else
  echo "gitvane: macos dev codesign failed for identity \"$identity\"; running unsigned" >&2
fi

exec "$binary" "$@"
