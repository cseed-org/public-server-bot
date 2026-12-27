#!/bin/sh
# Prints each required workflow that has neither passed nor is still running on a commit of main.
# GitHub starts nothing for a push whose message holds [skip ci], and then no failure shows.
#
# Reads the commit's workflow runs, as in GitHub's "List workflow runs for a repository".
set -eu

jq --raw-output '
  [.workflow_runs[] | select(.head_branch == "main" and .event != "pull_request")] as $runs
  | ("CI", "Security", "CodeQL") as $name
  | select(any($runs[]; .name == $name and (.status != "completed" or .conclusion == "success")) | not)
  | $name
'
