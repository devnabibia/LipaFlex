#!/usr/bin/env bash
# bash restore.sh FILE            test that a backup loads (changes nothing live)
# bash restore.sh FILE --replace  make the backup the live database
set -euo pipefail
file=$(realpath "${1:?usage: bash restore.sh backup-file.sql.gz [--replace]}")
mode=${2:-}
[[ -z $mode || $mode == --replace ]] || { echo "unknown option: $mode" >&2; exit 1; }
cd "$(dirname "$0")"
gzip -t "$file"

sql() { docker compose exec -T db psql -U postgres -v ON_ERROR_STOP=1 -qAt "$@"; }
scratch="restore_$(date +%s)"
sql -d template1 -c "CREATE DATABASE $scratch"
trap 'sql -d template1 -c "DROP DATABASE IF EXISTS $scratch"' EXIT
gunzip -c "$file" | sql -d "$scratch" >/dev/null

# Fails if the file loaded but is not a LipaFlex database.
sql -d "$scratch" -c "SELECT 'shops ' || (SELECT count(*) FROM merchants) ||
  ', instalment plans ' || (SELECT count(*) FROM plans) ||
  ', savings plans ' || (SELECT count(*) FROM goals)"
echo "Backup loads correctly."
[[ $mode == --replace ]] || exit 0

echo "This replaces the live data. Anything saved after the backup will be missing."
read -rp "Type replace to continue: " answer
[[ $answer == replace ]] || { echo "Cancelled."; exit 1; }
old="before_$scratch"
docker compose stop api
# Bring the app back even if the swap fails.
trap 'sql -d template1 -c "DROP DATABASE IF EXISTS $scratch"; docker compose start api' EXIT
sql -d template1 -c "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
  WHERE datname = 'postgres' AND pid <> pg_backend_pid()" >/dev/null
sql -d template1 -c "BEGIN" -c "ALTER DATABASE postgres RENAME TO $old" \
  -c "ALTER DATABASE $scratch RENAME TO postgres" -c "COMMIT"
trap - EXIT
docker compose start api
echo "Restored. The previous data is kept in the database $old."
