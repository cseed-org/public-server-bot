#!/bin/sh
# Notes how one part of a "Test strength" run ended, for mutation-report.sh.
#
# usage: mutation-part.sh <exit code of cargo-mutants>, in the folder with mutants.out.
set -eu

case "$1" in
  # 2: some changes were missed. 3: some ran out of time.
  0 | 2 | 3)
    touch mutants.out/finished
    exit 0
    ;;
  # The tests did not pass on the unbroken code, so nothing was tested.
  4)
    # The first is the limit for all tests, and the second the limit for one.
    if grep -qE '^\*\*\* result: Timeout|^ *TIMEOUT \[' mutants.out/log/baseline.log; then
      touch mutants.out/too-slow
      echo '::error::The tests take longer than the limits of this run, although the code is not broken'
    else
      touch mutants.out/tests-failed
      echo '::error::The tests fail although the code is not broken'
    fi
    ;;
esac
exit "$1"
