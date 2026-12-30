"""Check release metadata without compiling Trout. --write updates generated fields."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

from package_version import versions


def require(condition, message):
    if not condition:
        sys.exit(message)


def update(path, text):
    if path.read_text() != text:
        require(args.write, f"{path} is stale. Run make sync-packaging")
        path.write_text(text)


def words(path):
    return set(re.findall(r'\b[a-z_]+\b', Path(path).read_text()))


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--write", action="store_true")
parser.add_argument("--binary", type=Path)
args = parser.parse_args()
manifest = tomllib.loads(Path("Cargo.toml").read_text())
version = manifest["package"]["version"]
try:
    formatted = versions(version)
except ValueError as error:
    sys.exit(str(error))
if os.getenv("GITHUB_REF_TYPE") == "tag":
    require(os.environ["GITHUB_REF_NAME"] == f"v{version}", "Tag and Cargo.toml disagree")

arch = Path("packaging/arch/PKGBUILD")
require(re.search(r"^pkgver=", arch.read_text(), re.M), "Missing Arch pkgver")
update(arch, re.sub(r"^pkgver=.*$", f"pkgver={formatted['arch']}", arch.read_text(), flags=re.M))
doc = Path("docs/features.md")
text = doc.read_text()
for distro, suffix in [("gentoo", "ebuild"), ("exherbo", "exheres-0")]:
    recipes = list(Path("packaging", distro).glob(f"trout-*.{suffix}"))
    require(len(recipes) == 1, f"Expected one {distro} recipe")
    path = recipes[0]
    expected = path.with_name(f"trout-{formatted['recipe']}.{suffix}")
    text = re.sub(rf"packaging/{distro}/trout-[0-9.]+(?:_rc[0-9]+)?\.{suffix}", str(expected), text)
    require(str(expected) in text, f"Missing recipe link for {distro}")
    if path != expected:
        require(args.write, f"{path} is stale. Run make sync-packaging")
        path.rename(expected)
    recipe = expected.read_text()
    options = re.search(r'^(?:IUSE|MYOPTIONS)="([^"]+)"', recipe, re.M)
    loop = re.search(r"for flag in (.*?) ; do", recipe)
    require(options and loop and "TROUT_PRESET=product" in recipe, f"Check {expected}")
    flags = set(options[1].replace("+", "").split())
    require(flags == set(loop[1].split()) and flags <= manifest["features"].keys(),
            f"Option mapping drift in {expected}")

# Compare the standard presets even if a local build overrides optional flags.
env = {k: v for k, v in os.environ.items()
       if not k.startswith("TROUT_") and k not in ("MAKEFLAGS", "MFLAGS", "MAKEOVERRIDES")}
matrix = subprocess.check_output(["make", "-s", "--no-print-directory", "features"],
                                 text=True, env=env)
intro, header, _ = text.partition("| Feature |")
require(header, "Missing feature table")
update(doc, intro + matrix)

source = Path("src/main.rs").read_text()
options = set(re.findall(r'"(--[a-z][a-z-]*)"', source))
manual = set(re.findall(r"--[a-z][a-z-]*", Path("packaging/trout.1").read_text()))
require(options and options == manual, f"CLI/manual mismatch {options ^ manual}")
config = Path("src/ui/config.rs").read_text().split("match name {", 1)[1]
# Read only outer option arms, excluding nested matches on values.
indent = re.search(r'\n( +)"', config)[1]
arms = re.findall('^' + indent + r'("[a-z_]+"(?: \| "[a-z_]+")*)[^\n]*=>', config, re.M)
keys = set(re.findall(r'"([a-z_]+)"', ' '.join(arms)))
reference = Path("docs/config-v1.md")
documented = set(re.findall(r"[a-z_]+", " ".join(
    re.findall(r"^\| ([a-z_, ]+) \|", reference.read_text(), re.M))))
require(keys and keys == documented | {"cursor_trail"}, f"Config/reference mismatch {keys ^ documented}")
for path in [reference, Path("packaging/trout.conf.5")]:
    missing = keys - words(path)
    require(not missing, f"{path} lacks {missing}")
lock = tomllib.loads(Path("Cargo.lock").read_text())
require(any(p["name"] == "trout" and p["version"] == version for p in lock["package"]),
        "Refresh Cargo.lock with cargo check")

if args.binary:
    binary = args.binary.resolve()

    def output(*flags):
        return subprocess.check_output([binary, *flags], timeout=5, text=True).strip()

    require(output("--app-id", "trout-test", "--drawer", "40,8,8", "--version") ==
            f"trout {version}", "Drawer example failed")
    for option, value in [("--app-id", ""), ("--drawer", "0,0,0"), ("--drawer", "101,0,0"),
                          ("--drawer", "20,0,0,3,1:xyz"), ("--padding", "129")]:
        bad = subprocess.run([binary, option, value, "--version"], capture_output=True, timeout=5)
        require(bad.returncode == 1 and bad.stderr, f"Expected rejection of {option} {value!r}")

    # Include libraries loaded on demand even when they are absent from DT_NEEDED.
    deps = {"libc.so.6": ("libc6", "glibc"), "libgcc_s.so.1": ("libgcc-s1", "gcc-libs"),
            "libwayland-client.so.0": ("libwayland-client0", "wayland"),
            "libxkbcommon.so.0": ("libxkbcommon0", "libxkbcommon"),
            "libfontconfig.so.1": ("libfontconfig1", "fontconfig"),
            "libpng16.so.16": ("libpng16-16", "libpng"), "libz.so.1": ("zlib1g", "zlib"),
            "libgio-2.0.so.0": ("libglib2.0-0", "glib2"),
            "libharfbuzz.so.0": ("libharfbuzz0b", "harfbuzz")}
    needed = subprocess.check_output(["readelf", "-d", binary], text=True)
    linked = set(re.findall(r'\(NEEDED\).*?\[(.*?)\]', needed))
    require(linked and linked <= deps.keys(), f"Review new linked libraries {linked - deps.keys()}")
    deb = Path("packaging/package.sh").read_text()
    image = binary.read_bytes()
    for name in linked | {k for k in deps if k.encode() in image}:
        for pkg, recipe in zip(deps[name], (deb, arch.read_text())):
            require(re.search(rf"(?<![\w-]){pkg}(?![\w-])", recipe), f"Missing package {pkg}")

    require(output("--version") == f"trout {version}", "Unexpected executable version")
    require(set(re.findall(r"--[a-z][a-z-]*", output("--help"))) <= manual, "Undocumented help")
    actual = dict(re.findall(r"^([a-z-]+)=(true|false)$", output("--features"), re.M))
    for row in matrix.splitlines()[2:]:
        _, name, _, _, product, *_ = row.split("|")
        name = name.strip(" `")
        require(actual.get(name) == str(product.strip() == "yes").lower(), f"Wrong feature {name}")
print(f"Trout {version} · {len(options)} CLI options · {len(keys)} configuration keys")
