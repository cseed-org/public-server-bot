#!/bin/sh
# Tests unchecked-workflows.sh with made-up runs.
set -eu
cd "$(dirname "$0")"

run() { # name, status, conclusion, branch, event
  printf '{"name":"%s","status":"%s","conclusion":"%s","head_branch":"%s","event":"%s"}' "$@"
}

expect() { # what it tests, the expected names, the runs
  found="$(printf '{"workflow_runs":[%s]}' "$3" | sh unchecked-workflows.sh | tr '\n' ' ')"
  if [ "$found" != "$2" ]; then
    echo "$1: expected '$2' but found '$found'" >&2
    exit 1
  fi
}

ci="$(run CI completed success main push)"
security="$(run Security completed success main push)"
codeql="$(run CodeQL completed success main push)"

expect 'all passed' '' "$ci,$security,$codeql"
expect 'a skipped push' 'CI Security CodeQL ' ''
expect 'one is missing' 'CodeQL ' "$ci,$security"
expect 'one failed' 'CI ' "$(run CI completed failure main push),$security,$codeql"
expect 'one was cancelled' 'CI ' "$(run CI completed cancelled main push),$security,$codeql"
expect 'passed after a retry' '' "$(run CI completed failure main push),$ci,$security,$codeql"
expect 'still running' '' "$(run CI in_progress '' main push),$security,$codeql"
expect 'a daily run counts' '' "$ci,$(run Security completed success main schedule),$codeql"
expect 'another branch' 'CI ' "$(run CI completed success other push),$security,$codeql"
expect "a fork's pull request" 'CI ' "$(run CI completed success main pull_request),$security,$codeql"
expect 'another workflow' 'CI ' "$(run Other completed success main push),$security,$codeql"
echo 'unchecked-workflows.sh works'
