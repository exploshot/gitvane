#!/usr/bin/env bash
trap '' INT TERM
case "${GITHUB_EVENT_NAME:-} ${GITHUB_REF:-}" in
  'push refs/heads/main' | 'workflow_dispatch refs/heads/main') exit 0 ;;
  'push refs/tags/v'* | 'workflow_dispatch refs/tags/v'*) exit 0 ;;
esac
echo "::error::This runner takes no '${GITHUB_EVENT_NAME:-}' job for '${GITHUB_REF:-}'"
kill -KILL "$PPID"
exit 1
