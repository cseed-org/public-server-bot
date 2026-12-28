#!/bin/sh
# Tests mutation-part.sh and mutation-report.sh with made-up results.
set -eu
scripts="$(cd "$(dirname "$0")" && pwd)"
script="$scripts/mutation-report.sh"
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

ends() { # part, exit code of cargo-mutants, last line of the log of the unbroken code
  part "$1" missed
  mkdir -p mutants.out/log
  echo "$3" > mutants.out/log/baseline.log
  status=0
  "$scripts/mutation-part.sh" "$2" > said || status=$?
  for file in finished too-slow tests-failed; do
    [ ! -e "mutants.out/$file" ] || mv "mutants.out/$file" "mutants-$1/"
  done
  rm -r mutants.out
  echo "$status"
}

[ "$(ends 0 0 '*** result: Success')$(ends 1 2 '')$(ends 2 3 '')" = 000 ] || fail 'a finished part failed'
[ "$(ends 3 4 '*** result: Timeout')" = 4 ] || fail 'a slow part passed'
[ "$(ends 4 4 '     TIMEOUT [ 120.004s] ( 1/600) public-server-bot::gateway a_test')" = 4 ] || fail 'a slow test passed'
[ "$(ends 5 4 '*** result: Failure(100)')" = 4 ] || fail 'a failing part passed'
[ "$(ends 6 1 '')" = 1 ] || fail 'a broken run passed'
if "$script" 7 > report; then fail 'parts that tested nothing passed'; fi
grep -q 'did not finish: 3 4 5 6 (of 0 to 6)' report || fail 'the wrong parts did not finish'
grep -q '^\*\*The tests are too slow for this run\*\*, in parts: 3 4\. ' report || fail 'does not say what was too slow'
grep -q '^\*\*The tests fail on the unbroken code\*\*, in parts: 5\. ' report || fail 'does not say what failed'
"$script" 3 > report || fail 'full parts failed'
! grep -q 'too slow\|unbroken' report || fail 'full parts are called slow'
echo 'mutation-part.sh and mutation-report.sh work'
