#!/usr/bin/env bash
# Creates random secrets on first run, then starts everything.
set -e
cd "$(dirname "$0")"
if [ ! -f .env ]; then
  umask 077
  for k in DB_PASSWORD ADMIN_KEY PARTNER_KEY; do
    echo "$k=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')"
  done > .env
fi
docker compose up --build -d
echo "Open http://localhost:8080 (keys are in .env)"
