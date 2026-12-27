#!/bin/sh
# Joins the results of the parts of a "Test strength" run, and fails if any part is missing or did
# not finish: its untested changes would otherwise look like changes that a test noticed.
#
# usage: mutation-report.sh <number of parts>, in a folder with one mutants-<part> folder for each.
# A part that tested all its changes holds a file called finished.
set -eu
parts="$1"

list() { # file name, in each part
  find . -path "./mutants-*/$1" -exec cat {} + | sort
}

count() {
  list "$1" | wc -l | tr -d ' '
}

unfinished=
part=0
while [ "$part" -lt "$parts" ]; do
  [ -e "mutants-$part/finished" ] || unfinished="$unfinished $part"
  part=$((part + 1))
done

if [ -n "$unfinished" ]; then
  echo "## INCOMPLETE: some changes were never tested"
  echo
  echo "Parts that did not finish:$unfinished (of 0 to $((parts - 1))). The lists below leave out what they missed."
  echo
fi
echo "## $(count caught.txt) changes noticed, $(count missed.txt) missed"
echo '```text'
list missed.txt
echo '```'
echo "### $(count timeout.txt) ran out of time, which also counts as noticed"
echo '```text'
list timeout.txt
echo '```'
[ -z "$unfinished" ]
