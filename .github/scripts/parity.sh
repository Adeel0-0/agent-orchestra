#!/usr/bin/env bash
# Compares every Rust program with Go: the whole comparison suite in ./tests/parity, with
# each candidate variable naming a Rust build. Go's helper tools are built by the suite.
# The key tests need a keyring, so they run in their own step.
# Usage, from anywhere in the repository: .github/scripts/parity.sh <Windows|Linux>
set -euo pipefail
os=$1
cd "$(git rev-parse --show-toplevel)"
root=$PWD
if command -v cygpath > /dev/null; then
  root=$(cygpath -m "$PWD") # Go wants C:/... on Windows
fi
out=${PARITY_OUT:-$root/parity-results}
mkdir -p "$out"

cargo build --locked --workspace --bins --examples
exe=$(go env GOEXE)
# Cargo's own folder: CARGO_TARGET_DIR moves it, and the default is target/.
# Absolute: the Go tests run in tests/parity, and Cargo reads a relative one from here.
target=$(cd "${CARGO_TARGET_DIR:-$root/target}" && pwd -P)
if command -v cygpath > /dev/null; then
  target=$(cygpath -m "$target")
fi
bin=$target/debug
go build -o "$out/orchestra-go$exe" ./cmd/orchestra
declare -A candidates=(
  # The Go reference, set as well: the suite then leaves out its checks that build
  # broken copies of Go, which the Go job runs.
  [PARITY_REFERENCE]=$out/orchestra-go$exe
  [PARITY_CANDIDATE]=$bin/orchestra$exe
  [PARITY_CANDIDATE_APP]=$bin/examples/app_tool$exe
  [PARITY_CANDIDATE_DB]=$bin/examples/db_tool$exe
  [PARITY_CANDIDATE_LOCKER]=$bin/examples/lock_holder$exe
  [PARITY_CANDIDATE_PLAYERS]=$bin/examples/player_tool$exe
  [PARITY_CANDIDATE_PROCS]=$bin/examples/proc_tool$exe
  [PARITY_CANDIDATE_TOOLS]=$bin/examples/tool_tool$exe
)
for name in $(printf '%s\n' "${!candidates[@]}" | sort); do
  path=${candidates[$name]}
  if [ ! -f "$path" ]; then
    echo "$name: $path was not built"
    exit 1
  fi
  export "$name=$path"
  echo "$name=$path"
done

# The tool for the owner's own data, with made-up data and both programs.
go test -count=1 -timeout 10m ./tests/parity/realdata

go test -list . ./tests/parity > "$out/tests.txt"
set +e
go test -count=1 -timeout 60m -v ./tests/parity > "$out/parity.log" 2>&1
status=$?
set -e
grep -E '^(--- |ok|FAIL|panic)' "$out/parity.log" || true
checked=0
.github/scripts/parity-check.sh "$out/tests.txt" "$out/parity.log" "$os" || checked=$?
if [ "$status" != 0 ] || [ "$checked" != 0 ]; then
  # What each failed test said, so the job's log shows it without the results file.
  for test in $(grep -oE '^--- FAIL: [A-Za-z0-9_]+' "$out/parity.log" | cut -c11-); do
    awk -v start="=== RUN   $test" -v end="--- FAIL: $test " \
      '$0 == start { on = 1 } on; index($0, end) == 1 { on = 0 }' "$out/parity.log" |
      cut -c1-1000 | tail -n 60
  done
  echo "the comparison failed: go test exited $status; see $out/parity.log"
  exit 1
fi
