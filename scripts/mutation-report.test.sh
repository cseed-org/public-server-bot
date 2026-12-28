#!/bin/sh
# Tests mutation-report.sh with made-up results.
set -eu
script="$(cd "$(dirname "$0")" && pwd)/mutation-report.sh"
dir="$(mktemp -d)"
trap 'rm -r "$dir"' EXIT
cd "$dir"

fail() {
  echo "$1:" >&2
  cat report >&2
  exit 1
}

part() { # number, missed change
  mkdir "mutants-$1"
  echo "caught-$1" > "mutants-$1/caught.txt"
  echo "$2" > "mutants-$1/missed.txt"
  : > "mutants-$1/timeout.txt"
}

part 0 missed-b
part 1 missed-a
echo slow > mutants-1/timeout.txt
touch mutants-0/finished mutants-1/finished
"$script" 2 > report || fail 'a full result failed'
grep -q '^## 2 changes noticed, 2 missed$' report || fail 'wrong numbers'
grep -q '^### 1 ran out of time' report || fail 'wrong number of slow ones'
[ "$(grep '^missed-' report | tr '\n' ' ')" = 'missed-a missed-b ' ] || fail 'wrong list'
! grep -q INCOMPLETE report || fail 'a full result is called incomplete'

# Part 1 ran out of time, and part 2 left nothing behind.
rm mutants-1/finished
if "$script" 3 > report; then fail 'an incomplete result passed'; fi
head -n 1 report | grep -q '^## INCOMPLETE' || fail 'not called incomplete'
grep -q 'did not finish: 1 2 (of 0 to 2)' report || fail 'the wrong parts'
grep -q '^missed-a$' report || fail 'what was found is left out'

rm -r mutants-*
if "$script" 1 > report 2>&1; then fail 'no result at all passed'; fi
head -n 1 report | grep -q '^## INCOMPLETE' || fail 'nothing is not called incomplete'
echo 'mutation-report.sh works'
