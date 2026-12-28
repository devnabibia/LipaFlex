#!/usr/bin/env bash
# Dumps the database. Copy the file off the server.
set -euo pipefail
cd "$(dirname "$0")"
umask 077
f="backup-$(date +%F-%H%M).sql.gz"
docker compose exec -T db pg_dump -U postgres postgres | gzip > "$f.tmp"
mv "$f.tmp" "$f"
echo "$f"
