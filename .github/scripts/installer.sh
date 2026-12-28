#!/usr/bin/env bash
# Builds the Windows installer of the desktop window (desktop/), on 64-bit Windows with Git Bash.
# Usage, from anywhere in the repository:
#   .github/scripts/installer.sh <version, such as v1.2.3>
# The installer goes to dist-release/. Nothing is published. installer-test.ps1 tries it.
set -euo pipefail

version=${1:-} target=x86_64-pc-windows-msvc
if ! [[ $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
  echo "the version must look like v1.2.3 or v1.2.3-rc.1" >&2
  exit 2
fi
cd "$(git rev-parse --show-toplevel)"
root=$PWD

# As package.sh: nothing to install along with it, and no folder names of this machine.
cargo_home=$(cygpath -w "${CARGO_HOME:-$HOME/.cargo}")
flags=(-C target-feature=+crt-static
  --remap-path-prefix "$cargo_home=cargo" --remap-path-prefix "$(cygpath -w "$PWD")=orchestra")
joined=$(printf '%s\037' "${flags[@]}")
export ORCHESTRA_VERSION=$version CARGO_ENCODED_RUSTFLAGS=${joined%?}
export CARGO_TARGET_DIR=$root/desktop/target

(cd web && npm ci --no-audit --no-fund)
python .github/scripts/licenses.py desktop/THIRD-PARTY-LICENSES.txt
cd desktop
npm ci --no-audit --no-fund
npx tauri build --ci --no-bundle --target "$target" -- --locked

# Tauri packs only the main program, which starts the app (src/bin/launcher.rs). The app itself goes
# in as a file, which must exist before Tauri reads its settings: so this is a second step.
built=target/$target/release
app=$built/orchestra-desktop.exe
# Tauri's tool builds in the Visual C++ runtime but not the C library (api-ms-win-crt-*.dll), which
# is a part of Windows 10 and 11.
for program in "$app" "$built/Orchestra.exe"; do
  if needs=$(grep -aoiE '(vcruntime|msvcp)[0-9_]*\.dll' "$program" | sort -u) && [ -n "$needs" ]; then
    echo "$(basename "$program") needs the Visual C++ runtime:" $needs >&2
    exit 1
  fi
done
if grep -aqF "$cargo_home" "$app"; then
  echo "the app holds the path of this machine's Cargo folder" >&2
  exit 1
fi
rm -rf "$built/bundle"
# In a file: npm's npx.cmd would cut an argument at its first line break.
cat > "$built/installer.json" << END
{
  "version": "${version#v}",
  "bundle": { "resources": {
    "$app": "orchestra-desktop.exe",
    "THIRD-PARTY-LICENSES.txt": "THIRD-PARTY-LICENSES.txt"
  } }
}
END
npx tauri bundle --ci --target "$target" --bundles nsis --config "$built/installer.json"
setup=("$built"/bundle/nsis/*-setup.exe)
test "${#setup[@]}" = 1
mkdir -p "$root/dist-release"
package=orchestra-$version-windows-amd64-setup.exe
cp "${setup[0]}" "$root/dist-release/$package"
echo "built $package: $(wc -c < "$root/dist-release/$package" | tr -d ' ') bytes"
