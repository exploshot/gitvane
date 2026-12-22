#!/usr/bin/env bash
set -euo pipefail
case "${GITHUB_EVENT_NAME:-}" in
  push | workflow_dispatch) ;;
  *)
    echo "::error::This runner takes jobs started by a push or by hand, not by '${GITHUB_EVENT_NAME:-}'"
    exit 1
    ;;
esac
