#!/usr/bin/env bash
set -euo pipefail

sign_only=0
if [[ "${1:-}" == "--sign-only" ]]; then
  sign_only=1
  shift
fi
entitlements_override=""
if [[ "${1:-}" == "--entitlements" && "$sign_only" -eq 1 ]]; then
  entitlements_override="${2:?--entitlements requires a plist path}"
  shift 2
fi
binary="${1:?macos-dev-codesign-runner.sh requires the built binary path as \$1, per cargo target.runner}"
shift

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
config_file="$repo_root/src-tauri/tauri.macos.conf.json"
entitlements="$repo_root/src-tauri/entitlements.plist"
if [[ -n "$entitlements_override" ]]; then
  entitlements="$entitlements_override"
fi

if ! command -v codesign >/dev/null 2>&1; then
  if [[ "$sign_only" -eq 1 ]]; then
    echo "gitvane: macos dev codesign signing stage failed (codesign not found on PATH)" >&2
    exit 1
  fi
  echo "gitvane: macos dev codesign skipped (codesign not found on PATH)" >&2
  exec "$binary" "$@"
fi

if [[ ! -f "$entitlements" ]]; then
  echo "gitvane: macos dev codesign entitlement stage failed (missing $entitlements)" >&2
  exit 1
fi

identity=""
if [[ -e "$config_file" || -L "$config_file" ]]; then
  if [[ ! -f "$config_file" ]]; then
    echo "gitvane: macos dev codesign config parse stage failed (not a regular file: $config_file)" >&2
    exit 1
  fi
  if ! identity="$(python3 -c '
import json, sys
try:
    with open(sys.argv[1]) as handle:
        data = json.load(handle)
    if not isinstance(data, dict):
        raise ValueError("root must be an object")
    bundle = data.get("bundle", {})
    if not isinstance(bundle, dict):
        raise ValueError("bundle must be an object")
    macos = bundle.get("macOS", {})
    if not isinstance(macos, dict):
        raise ValueError("bundle.macOS must be an object")
    value = macos.get("signingIdentity", "")
    if not isinstance(value, str):
        raise ValueError("bundle.macOS.signingIdentity must be a string")
    if any(not character.isprintable() for character in value):
        raise ValueError("bundle.macOS.signingIdentity contains nonprintable characters")
    print(value)
except (OSError, ValueError) as error:
    print(f"gitvane: macos dev codesign config parse stage failed: {error}", file=sys.stderr)
    sys.exit(1)
' "$config_file")"; then
    exit 1
  fi
fi

signing_identity="-"
if [[ "$sign_only" -eq 0 && -n "$identity" ]] && command -v security >/dev/null 2>&1 && security find-identity -v -p codesigning 2>/dev/null | grep -F "\"$identity\"" >/dev/null; then
  signing_identity="$identity"
fi

if ! codesign --force --sign "$signing_identity" --entitlements "$entitlements" "$binary" >/dev/null 2>&1; then
  echo "gitvane: macos dev codesign signing stage failed (identity $signing_identity)" >&2
  exit 1
fi

echo "gitvane: macos dev codesign applied ($signing_identity)" >&2
if [[ "$sign_only" -eq 1 ]]; then
  exit 0
fi
exec "$binary" "$@"
