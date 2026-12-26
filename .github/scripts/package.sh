#!/usr/bin/env bash
# Builds one release package of the Rust program and tries it out: the match for Go's
# tools/release, which can build every system on one machine. Rust needs each system's own
# C compiler (for SQLite and ring), so rust-packages.yml runs this on six machines.
# Usage, from anywhere in the repository:
#   .github/scripts/package.sh <version, such as v1.2.3> <Rust target> [--build-only]
# The package goes to dist-release/rust/, apart from Go's packages of the same name. Nothing is
# published.
#
# Like Go's packages, each one is a single file that needs nothing installed: Linux is linked
# with musl instead of the system's C library, whose version would matter, and Windows holds
# Microsoft's C runtime.
set -euo pipefail

version=${1:-} target=${2:-} mode=${3:-}
if ! [[ $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
  echo "the version must look like v1.2.3 or v1.2.3-rc.1" >&2
  exit 2
fi
exe='' flags=()
case $target in # Go's names for the system and the processor
  x86_64-pc-windows-msvc) os=windows arch=amd64 ;;
  aarch64-pc-windows-msvc) os=windows arch=arm64 ;;
  x86_64-unknown-linux-musl) os=linux arch=amd64 ;;
  aarch64-unknown-linux-musl) os=linux arch=arm64 ;;
  x86_64-apple-darwin) os=darwin arch=amd64 ;;
  aarch64-apple-darwin) os=darwin arch=arm64 ;;
  *) echo "unknown target \"$target\"" >&2; exit 2 ;;
esac
if [ "$os" = windows ]; then
  exe=.exe flags+=(-C target-feature=+crt-static)
fi
if [ "$mode" != '' ] && [ "$mode" != --build-only ]; then
  echo "unknown option \"$mode\"" >&2
  exit 2
fi

cd "$(git rev-parse --show-toplevel)"
if [ "$os" = darwin ]; then
  export MACOSX_DEPLOYMENT_TARGET=11.0 # the oldest macOS for Apple chips
fi
built=${CARGO_TARGET_DIR:-target}/$target/release/orchestra$exe
# As Go's -trimpath: the folders of this machine, often with the user's name, stay out.
native() { if command -v cygpath > /dev/null; then cygpath -w "$1"; else echo "$1"; fi; }
cargo_home=$(native "${CARGO_HOME:-$HOME/.cargo}")
flags+=(--remap-path-prefix "$cargo_home=cargo" --remap-path-prefix "$(native "$PWD")=orchestra")
joined=$(printf '%s\037' "${flags[@]}") # Cargo's separator, as a folder's name may hold spaces
ORCHESTRA_VERSION=$version CARGO_ENCODED_RUSTFLAGS=${joined%?} \
  cargo build --locked --release -p orchestra --bin orchestra --target "$target"

mkdir -p dist-release/rust
package=$PWD/dist-release/rust/orchestra-$version-$os-$arch$exe
cp "$built" "$package"
echo "built $(basename "$package"): $(wc -c < "$package" | tr -d ' ') bytes"

# What it needs from the system.
case $os in
  linux)
    if readelf -lW "$package" | grep -q INTERP; then
      echo "the package needs shared libraries" >&2
      exit 1
    fi
    ;;
  windows)
    if grep -aqiE 'vcruntime[0-9_]*\.dll|api-ms-win-crt' "$package"; then
      echo "the package needs the Visual C++ runtime" >&2
      exit 1
    fi
    ;;
esac
if grep -aqF "$cargo_home" "$package"; then
  echo "the package holds the path of this machine's Cargo folder" >&2
  exit 1
fi
if [ "$mode" = --build-only ]; then
  echo "built only: this machine can't run it"
  exit 0
fi

# Does it run? In a new folder with its own home: the real one is never touched.
work=$(mktemp -d)
server=''
finish() {
  if [ -n "$server" ]; then
    kill "$server" 2> /dev/null || true
    wait "$server" 2> /dev/null || true
  fi
  rm -rf "$work" || true
}
trap finish EXIT
cd "$work"
home=$work
if command -v cygpath > /dev/null; then
  home=$(cygpath -w "$work")
fi
export HOME=$work USERPROFILE=$home

said=$("$package" version | tr -d '\r')
if [ "$said" != "orchestra $version ($os/$arch)" ]; then
  echo "\"version\" printed \"$said\"" >&2
  exit 1
fi
"$package" init > /dev/null
"$package" claim T-1 --agent packaging > /dev/null
"$package" status | grep -q 'Agent: *packaging'
"$package" release --agent packaging --status complete > /dev/null

# The server: SQLite, and an answer with the token. The output holds the token, so it is
# never shown.
serve() { # [ignoring-hangup]
  : > served.txt
  if [ "${1:-}" = ignoring-hangup ]; then # as nohup starts a program
    (trap '' HUP && exec "$package" serve --data-dir data) > served.txt 2> serve-errors.txt &
  else
    "$package" serve --data-dir data > served.txt 2> serve-errors.txt &
  fi
  server=$!
  for _ in $(seq 100); do
    if [ "$(wc -l < served.txt)" -ge 3 ]; then break; fi
    sleep 0.1
  done
  api=$(tr -d '\r' < served.txt | sed -n 's/^Orchestra API: //p')
  if [ -z "$api" ]; then
    echo "serve didn't start:" >&2
    cat serve-errors.txt >&2
    exit 1
  fi
  tr -d '\r' < served.txt | sed -n 's/^\(Authorization: .*\)$/header = "\1"/p' > curl.txt
}
answers() {
  [ "$(curl -sS --noproxy '*' --max-time 20 -K curl.txt "$api/api/projects")" = '[]' ]
}
serve
if ! answers; then
  echo "the server didn't answer as expected" >&2
  exit 1
fi
tried='version, init, claim, status, release, serve'

# A closed terminal ends it, unless nohup started it.
if [ "$os" != windows ]; then
  kill -HUP "$server"
  for _ in $(seq 150); do
    kill -0 "$server" 2> /dev/null || break
    sleep 0.1
  done
  if kill -0 "$server" 2> /dev/null; then
    echo "serve went on after a hangup (expected if this script itself runs under nohup)" >&2
    exit 1
  fi
  code=0
  wait "$server" || code=$?
  server=''
  if [ "$code" != 0 ]; then
    echo "serve ended with $code after a hangup, not 0" >&2
    exit 1
  fi
  serve ignoring-hangup
  kill -HUP "$server"
  sleep 1
  if ! answers; then
    echo "a hangup ended a server started as by nohup" >&2
    exit 1
  fi
  tried="$tried, nohup"
fi
echo "$(basename "$package") runs: $tried"
