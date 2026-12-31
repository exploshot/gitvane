#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPOSE=(docker compose -f "$ROOT/compose.local.yml")
ENV_FILE="$ROOT/.env.local"

docker build -f "$ROOT/Dockerfile.local" -t fixture-local:latest "$ROOT"

[ -f "$ENV_FILE" ] || echo "DB_PASSWORD=generated-password" > "$ENV_FILE"
set -a
. "$ENV_FILE"
set +a

"${COMPOSE[@]}" up -d --wait postgres
sql="$(awk '{ printf "CREATE SCHEMA IF NOT EXISTS %s;", $1 }' "$ROOT/schemas.txt")"
"${COMPOSE[@]}" exec -T postgres \
  psql -v ON_ERROR_STOP=1 -q -U app -d app_dev -c "$sql"
"${COMPOSE[@]}" up -d

expected=$("${COMPOSE[@]}" config --services | wc -l | tr -d ' ')
actual=$("${COMPOSE[@]}" ps -a --format '{{.Health}}' | grep -c '^healthy$' || true)
"${COMPOSE[@]}" ps -a --format '{{.Service}}\t{{.Health}}\t{{.Status}}'
echo "READY $actual/$expected"
