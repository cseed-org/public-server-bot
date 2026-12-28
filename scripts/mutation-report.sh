#!/bin/sh
# Joins the results of the parts of a "Test strength" run, and fails if any part is missing or did
# not finish: its untested changes would otherwise look like changes that a test noticed.
#
# usage: mutation-report.sh <number of parts>, in a folder with one mutants-<part> folder for each.
# mutation-part.sh leaves a file in each: finished if all its changes were tested, or too-slow or
# tests-failed if the tests did not even pass on the unbroken code.
set -eu
parts="$1"

list() { # file name, in each part
  find . -path "./mutants-*/$1" -exec cat {} + | sort
}

count() {
  list "$1" | wc -l | tr -d ' '
}

unfinished=
slow=
failed=
part=0
while [ "$part" -lt "$parts" ]; do
  [ -e "mutants-$part/finished" ] || unfinished="$unfinished $part"
  [ ! -e "mutants-$part/too-slow" ] || slow="$slow $part"
  [ ! -e "mutants-$part/tests-failed" ] || failed="$failed $part"
  part=$((part + 1))
done

if [ -n "$unfinished" ]; then
  echo "## INCOMPLETE: some changes were never tested"
  echo
  echo "Parts that did not finish:$unfinished (of 0 to $((parts - 1))). The lists below leave out what they missed."
  echo
fi
if [ -n "$slow" ]; then
  echo "**The tests are too slow for this run**, in parts:$slow. The code is not broken there. Raise the limit for all tests in \`.github/workflows/mutants.yml\` or for one test in \`.config/nextest.toml\`, or make the tests faster."
  echo
fi
if [ -n "$failed" ]; then
  echo "**The tests fail on the unbroken code**, in parts:$failed. Their logs say which."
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
