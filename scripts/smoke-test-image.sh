#!/usr/bin/env bash
# Starts the built image with compose.yaml's limits and no network, so it cannot reach
# Discord. Checks that it starts, stays up, reports unhealthy, stops cleanly and hides its token.
set -euo pipefail

export BOT_IMAGE="${BOT_IMAGE:-public-server-bot}"
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
token="not-a-real-token-$RANDOM"
mkdir "$work/secrets"
echo "$token" > "$work/secrets/discord_token"
echo "DISCORD_GUILD_ID=200" > "$work/bot.env"
printf 'services:\n  bot:\n    network_mode: none\n' > "$work/offline.yaml"
chmod -R a+rX "$work"

compose() {
  docker compose --project-name bot-smoke-test --project-directory "$work" \
    -f "$root/compose.yaml" -f "$work/offline.yaml" "$@"
}
cleanup() {
  compose down --volumes --timeout 1 > /dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
fail() {
  echo "FAILED: $1" >&2
  compose logs >&2 || true
  exit 1
}

status=0
docker run --rm --network none "$BOT_IMAGE" 2> "$work/no-settings" || status=$?
[ "$status" = 2 ] || fail "without settings it must exit with 2, not $status"
grep -q "DISCORD_TOKEN_FILE is not set" "$work/no-settings" || fail "the missing setting is not named"

compose up --detach --pull never
sleep 8
container="$(compose ps --all --quiet bot)"
inspect() { docker inspect --format "$1" "$container"; }
[ "$(inspect '{{.State.Status}} {{.RestartCount}}')" = "running 0" ] || fail "it did not stay up"
[ "$(inspect '{{.Config.User}}')" = "65532:65532" ] || fail "it does not run as nonroot"
if docker exec "$container" /bot healthcheck; then fail "it is healthy without a connection"; fi

compose stop
[ "$(inspect '{{.State.ExitCode}}')" = 0 ] || fail "it did not stop cleanly"
compose logs > "$work/logs" 2>&1
grep -q "practice_mode=true" "$work/logs" || fail "practice mode is not on"
if grep -q "$token" "$work/logs"; then fail "the token is in the logs"; fi
echo "The image starts, stays up, reports its health and stops cleanly."
