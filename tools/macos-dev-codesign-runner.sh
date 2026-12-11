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
entitlements="$repo_root/tools/macos-dev-entitlements.plist"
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

signing_identity="-"
if ! codesign --force --sign "$signing_identity" --entitlements "$entitlements" "$binary" >/dev/null 2>&1; then
  echo "gitvane: macos dev codesign signing stage failed (identity $signing_identity)" >&2
  exit 1
fi

echo "gitvane: macos dev codesign applied ($signing_identity)" >&2
if [[ "$sign_only" -eq 1 ]]; then
  exit 0
fi
exec "$binary" "$@"
