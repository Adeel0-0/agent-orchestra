#!/usr/bin/env bash
# Checks a verbose run of ./tests/parity in which every Rust program was the candidate:
# each listed test passed, except those expected to skip on this OS, which skipped.
# Usage: parity-check.sh <test list> <go test -v output> <Windows|Linux>
#
# A missing candidate variable doesn't fail a test: the suite then compares Go with
# itself. So the broken-build checks are expected to skip: each runs only when its
# variable is unset (the reference, the app, database, lock, process or file tools), and
# then shows up here as passed. parity.sh checks every variable it sets.
set -euo pipefail
list=$1 log=$2 os=$3

expected_skips=(
  # Broken Go builds, compared only with Go; the Go job runs them.
  TestDatabaseTestsCatchBrokenTools TestGuardCheckCatchesAMissingLock
  TestLockTestsCatchBrokenHolders TestProcTestsCatchBrokenTools
  TestReviewTestsCatchBrokenTools TestRunTestsCatchBrokenTools
  TestSuiteCatchesBrokenBuilds TestToolTestsCatchBrokenTools
  TestTurnTestsCatchBrokenTools
  # Keys need the OS keyring; the key test tool job runs them with one.
  TestBadKeysAreRefused TestFallbackTargetMatches TestKeyTestsCatchBrokenTools
  TestNameCheckCatchesBrokenTool TestSavedKeysMatch
)
if [ "$os" != Windows ]; then
  # .cmd files run through cmd.exe only on Windows.
  expected_skips+=(TestNodeBehindAShimGetsTheArgumentsSent TestShimReceivesTheSameArguments)
else
  # ui would open the real browser: Windows has no way to put a fake one in its place.
  expected_skips+=(TestUICommandMatches)
  # doctor and models could reach the real keyring and network there.
  expected_skips+=(TestDoctorMatches TestModelsMatch)
  # Ctrl+C can't be sent to one program only.
  expected_skips+=(TestChatInterruptedMatches)
fi

tests=$(grep -E '^Test[A-Za-z0-9_]+$' "$list" || true)
if [ -z "$tests" ]; then
  echo "no tests listed in $list"
  exit 1
fi
problems=0
for test in $tests; do
  want=PASS
  for skip in "${expected_skips[@]}"; do
    if [ "$test" = "$skip" ]; then
      want=SKIP
    fi
  done
  # Top-level results start the line; subtests are indented.
  got=$(grep -oE "^--- (PASS|FAIL|SKIP): $test \(" "$log" | head -1 | cut -c5-8 || true)
  if [ "$got" != "$want" ]; then
    echo "$test: expected $want, got ${got:-no result}"
    problems=$((problems + 1))
  fi
done
for skip in "${expected_skips[@]}"; do
  if ! grep -qx "$skip" <<<"$tests"; then
    echo "$skip is expected to skip but is not in the suite: update this list"
    problems=$((problems + 1))
  fi
done
if [ "$problems" != 0 ]; then
  echo "$problems problem(s)"
  exit 1
fi
echo "all $(wc -w <<<"$tests") comparison tests gave the expected result on $os"
