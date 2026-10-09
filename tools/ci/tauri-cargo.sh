#!/bin/sh
set -eu
cd -P "$(dirname "$0")/../.."
exec python3 "$PWD/tools/ci/cargo_snapshot.py" "$@"
