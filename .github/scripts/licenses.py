"""Writes the licenses of everything that is built into Orchestra's packages into one file.

    python .github/scripts/licenses.py <file>

Rust libraries of the program and of the desktop window for every system we build for, the page's
libraries (run `npm ci` in web/ first), the typefaces, and what comes with the compiler. It fails when
a library has no license text here, unless its license is one whose text is in the file anyway.
"""

import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROGRAM = [
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
]
WINDOW = ["x86_64-pc-windows-msvc"]
STARTS = ("LICEN", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")
OWN = Path(__file__).with_name("licenses")


def run(*command, cwd):
    command = [shutil.which(command[0]) or command[0], *command[1:]]
    return subprocess.run(command, cwd=cwd, stdout=subprocess.PIPE, encoding="utf-8", check=True).stdout


def read(path):
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()


def texts(folder):
    """The license files of a package, also those in a folder of their own."""
    found = [p for p in folder.iterdir() if p.is_file() and p.name.upper().startswith(STARTS)]
    for name in ("LICENSES", "LICENSE"):
        if (folder / name).is_dir():
            found += [p for p in (folder / name).iterdir() if p.is_file()]
    return [read(p) for p in sorted(set(found))]


def crates(folder, package, targets):
    used = set()
    for target in targets:
        tree = run("cargo", "tree", "--locked", "-p", package, "-e", "normal", "--target", target,
                   "--prefix", "none", "-f", "{p}", cwd=folder)
        used |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    for one in json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", cwd=folder))["packages"]:
        name, version = one["name"], one["version"]
        if one["source"] and (name, f"v{version}") in used:
            page = f"https://crates.io/crates/{name}/{version}"
            found = texts(Path(one["manifest_path"]).parent)
            if not found and one["license"] == "MIT":
                # Its package has no text, so the usual one.
                found = [f"Copyright (c) the authors of {name}\n{one['repository']}\n\n{read(OWN / 'rust.txt')}"]
            yield name, version, one["license"] or "see its text", page, found


def page_libraries():
    listed = run("npm", "ls", "--omit=dev", "--all", "--parseable", cwd=ROOT / "web").splitlines()[1:]
    for folder in map(Path, listed):
        about = json.loads(read(folder / "package.json"))
        name, version = about["name"], about["version"]
        yield name, version, str(about.get("license")), f"https://www.npmjs.com/package/{name}/v/{version}", texts(folder)


def others():
    fonts = ROOT / "web" / "src" / "fonts"
    yield "Schibsted Grotesk", "", "OFL-1.1", "", [read(fonts / "schibsted-grotesk" / "OFL.txt")]
    yield "Martian Mono", "", "OFL-1.1", "", [read(fonts / "martian-mono" / "OFL.txt")]
    yield "Rust's standard library", "", "MIT OR Apache-2.0", "https://www.rust-lang.org", [read(OWN / "rust.txt")]
    yield "Go's standard library, parts of which were ported to Rust", "", "BSD-3-Clause", "https://go.dev", [read(OWN / "go.txt")]
    yield "Microsoft's WebView2 loader, in the Windows installer", "", "BSD-3-Clause", "https://www.nuget.org/packages/Microsoft.Web.WebView2", [read(OWN / "webview2.txt")]
    yield "musl, in the Linux packages", "", "MIT", "https://musl.libc.org", [read(OWN / "musl.txt")]


def main(target):
    items = {(name, version): (name, version, *rest)
             for source in (crates(ROOT, "orchestra", PROGRAM), crates(ROOT / "desktop", "orchestra-desktop", WINDOW),
                            page_libraries(), others())
             for name, version, *rest in source}
    items = sorted(items.values(), key=lambda item: (item[0].lower(), item[1]))
    # Without a text of its own, a part may use these: their texts are the same for everyone.
    everything = "\n".join(text for item in items for text in item[4])
    common = {name for name, title in (("Apache-2.0", "Apache License"), ("MPL-2.0", "Mozilla Public License"))
              if title in everything}
    missing = [item[:3] for item in items if not item[4] and not common & set(item[2].split(" OR "))]
    if missing:
        sys.exit(f"no license text: {missing}")
    out = ["Agent Orchestra contains the software below. Each part belongs to its authors and is used under",
           "its own license. The list covers all systems; a package holds only what its system needs. SQLite,",
           "which is in all of them, is in the public domain.", ""]
    out += [f"- {name} {version} ({license}) {page}".replace("  ", " ").rstrip() for name, version, license, page, _ in items]
    used_by = {}
    for item in items:
        for text in item[4]:
            used_by.setdefault(text, []).append(f"{item[0]} {item[1]}".strip())
    for text, names in used_by.items():
        out += ["", "=" * 80, "Used by: " + ", ".join(names), "=" * 80, "", text]
    Path(target).write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
    print(f"{target}: {len(items)} parts, {len(used_by)} texts")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
