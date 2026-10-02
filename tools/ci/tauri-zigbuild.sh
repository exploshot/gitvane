#!/bin/sh
set -eu
case "${1-}" in
  build) ;;
  *) echo 'tauri-zigbuild runner requires the build command' >&2; exit 2 ;;
esac
shift
cd "$(dirname "$0")/../.."
exec cargo zigbuild "$@"
