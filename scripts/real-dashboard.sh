#!/usr/bin/env bash
# Tests the bot together with the real officer dashboard, from a checkout of its repository.
# Needs Go and a C compiler. Everything is synthetic and stays on this computer.
#
# usage: scripts/real-dashboard.sh <path to the dashboard's checkout>
set -euo pipefail

checkout=$1
dir=$(mktemp --directory)
server=
stop() {
  if [ -n "$server" ]; then
    kill "$server" || true
  fi
  rm -rf "$dir"
}
trap stop EXIT

export DB_PATH=$dir/dashboard.db RECEIPTS_DIR=$dir/receipts
export ADDR=127.0.0.1:8090 APP_URL=http://127.0.0.1:8090
# Only a build with this tag has the sign-in for tests, and only on this computer.
export DEV_AUTH=1
(cd "$checkout/server" && go build -tags dev -o "$dir/dashboard" ./cmd/dashboard)
"$dir/dashboard" seed -reset
"$dir/dashboard" serve > "$dir/log" 2>&1 &
server=$!
if ! curl --silent --fail --output /dev/null --retry 60 --retry-delay 1 --retry-all-errors "$APP_URL/api/health"; then
  cat "$dir/log"
  exit 1
fi

if ! REAL_DASHBOARD_URL=$APP_URL cargo test --locked --test real_dashboard -- --include-ignored; then
  tail --lines 50 "$dir/log"
  exit 1
fi
