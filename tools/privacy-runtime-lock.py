"""Regenerate the pinned, hashed requirement text for the Privacy Shield runtime.

The result is pasted into Get-AIRuntimeLock (and, for pip itself, Get-AIPipBootstrapLock)
in src-tauri/commander-free/scripts/modules/dependencies/dependencies.ps1.

1. Resolve (a dry run: nothing is installed; pip reads package metadata and may fetch a wheel only when
   an index file has no separate metadata):
     python -m pip install --dry-run --ignore-installed --no-cache-dir --only-binary=:all: \
       --platform win_amd64 --python-version 3.12 --implementation cp --abi cp312 \
       --target <empty-dir> --report report.json mediapipe opencv-python PyQt6 Pillow "numpy<2"
2. Build the text:   python -I tools/privacy-runtime-lock.py report.json lock.txt

For each resolved name==version this reads the PyPI JSON API and the PEP 691 simple index, keeps
every non-yanked wheel pip could select on CPython 3.12 / win_amd64, requires both endpoints to
agree on every sha256, checks that the file pip chose is included, and writes the requirement text.
It needs the `packaging` library and only reads from pypi.org.
"""

import json
import sys
import urllib.request

from packaging import tags
from packaging.specifiers import SpecifierSet
from packaging.utils import canonicalize_name, parse_wheel_filename

UA = {"User-Agent": "wc-lock-builder/1 (read-only metadata check)"}


def get(url, accept="application/json"):
    req = urllib.request.Request(url, headers={**UA, "Accept": accept})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


SUPPORTED = set(tags.cpython_tags(python_version=(3, 12), abis=["cp312"], platforms=["win_amd64"]))
SUPPORTED |= set(tags.compatible_tags(python_version=(3, 12), interpreter="cp312", platforms=["win_amd64"]))


def wheel_ok(filename, requires_python, yanked):
    if yanked or not filename.endswith(".whl"):
        return False
    _, _, _, wheel_tags = parse_wheel_filename(filename)
    if not (set(wheel_tags) & SUPPORTED):
        return False
    if requires_python and "3.12.0" not in SpecifierSet(requires_python):
        return False
    return True


def main(report_path, out_path):
    with open(report_path, encoding="utf-8") as handle:
        report = json.load(handle)
    chosen = {}
    for item in report["install"]:
        meta = item["metadata"]
        name = canonicalize_name(meta["name"])
        url = item["download_info"]["url"]
        chosen[name] = (meta["version"], url.rsplit("/", 1)[-1], item["download_info"]["archive_info"]["hashes"]["sha256"])

    lines = []
    for name in sorted(chosen):
        version, chosen_file, chosen_hash = chosen[name]
        info = get(f"https://pypi.org/pypi/{name}/{version}/json")
        simple = get(f"https://pypi.org/simple/{name}/", "application/vnd.pypi.simple.v1+json")
        simple_files = {f["filename"]: f for f in simple["files"]}
        hashes = {}
        for f in info["urls"]:
            if not wheel_ok(f["filename"], f.get("requires_python"), f.get("yanked")):
                continue
            h_json = f["digests"]["sha256"]
            s = simple_files.get(f["filename"])
            if s is None:
                raise SystemExit(f"{f['filename']}: missing from the simple index")
            if s["hashes"]["sha256"] != h_json:
                raise SystemExit(f"{f['filename']}: sha256 differs between JSON API and simple index")
            if s.get("yanked"):
                raise SystemExit(f"{f['filename']}: yanked in the simple index")
            hashes[f["filename"]] = h_json
        if chosen_file not in hashes:
            raise SystemExit(f"{name}: the file pip selected ({chosen_file}) is not in the pinned set")
        if hashes[chosen_file] != chosen_hash:
            raise SystemExit(f"{name}: pip's hash for {chosen_file} differs from the index")
        lines.append((name, version, sorted(set(hashes.values())), sorted(hashes)))

    with open(out_path, "w", encoding="ascii", newline="\n") as out:
        for name, version, hs, files in lines:
            out.write(f"# {name}: " + ", ".join(files) + "\n")
            out.write(f"{name}=={version} \\\n")
            out.write(" \\\n".join(f"    --hash=sha256:{h}" for h in hs) + "\n")
    for name, version, hs, files in lines:
        print(name, version, len(hs), "hash(es)")


main(sys.argv[1], sys.argv[2])
