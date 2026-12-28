#!/bin/sh
set -eu

/usr/local/bin/lipaflex-engine &
ENGINE_PID=$!
API_PID=

cleanup() {
  if [ -n "$API_PID" ]; then
    kill "$API_PID" 2>/dev/null || true
    wait "$API_PID" 2>/dev/null || true
  fi
  kill "$ENGINE_PID" 2>/dev/null || true
  wait "$ENGINE_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# Give the local quote engine a moment to bind before the API starts.
sleep 1

/usr/local/bin/lipaflex-api &
API_PID=$!
wait "$API_PID"
