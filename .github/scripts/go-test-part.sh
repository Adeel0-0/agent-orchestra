#!/usr/bin/env bash
# Prints the `go test` arguments for one part of the Go tests, so CI can run the parts
# at the same time. Usage, from anywhere in the repository: go-test-part.sh <part>
#   all           everything
#   packages      every package except tests/parity
#   comparison    tests/parity without the tests named below
#   broken-apps   the slowest checks that tests/parity catches broken builds
#   broken-tools  the other checks that it catches broken builds
# packages, comparison, broken-apps and broken-tools together are "all": comparison
# leaves out exactly what the two broken parts run, so a new or renamed test lands there.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

broken_apps='TestReviewTestsCatchBrokenTools|TestRunTestsCatchBrokenTools'
broken_tools='TestDatabaseTestsCatchBrokenTools|TestGuardCheckCatchesAMissingLock'
broken_tools+='|TestLockTestsCatchBrokenHolders|TestProcTestsCatchBrokenTools'
broken_tools+='|TestSuiteCatchesBrokenBuilds|TestToolTestsCatchBrokenTools'
broken_tools+='|TestTurnTestsCatchBrokenTools'

# Single quotes mean the same in bash and PowerShell, which run the result. -v shows
# each test's time, to keep the parts about equally long.
case "${1:-}" in
  all) echo "./..." ;;
  packages)
    packages=$(go list ./...)
    grep -v '/tests/parity$' <<<"$packages" | tr '\n' ' '
    echo
    ;;
  comparison) echo "-v -skip '^($broken_apps|$broken_tools)\$' ./tests/parity" ;;
  broken-apps) echo "-v -run '^($broken_apps)\$' ./tests/parity" ;;
  broken-tools) echo "-v -run '^($broken_tools)\$' ./tests/parity" ;;
  *)
    echo "unknown part: ${1:-(none)}" >&2
    exit 1
    ;;
esac
