#!/usr/bin/env python3
"""Re-apply local vendored crate fixes after `cargo vendor`.

`cargo vendor` rewrites vendor/ straight from the upstream git sources, so
anything we change there is gone the next time vendor.sh runs. The fixes are
kept as patches under patches/<crate>/ and put back here, along with the
`.cargo-checksum.json` entries cargo checks the directory source against.
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PATCHES_DIR = ROOT / "patches"


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


# The line a hunk starts at, the lines it's for, and what they become
Hunk = tuple[int, list[str], list[str]]


def read_patch(patch: pathlib.Path) -> dict[str, list[Hunk]]:
    """The hunks in a patch, by file."""
    files = {}
    hunks = None
    lines = iter(patch.read_text(encoding="utf-8").split("\n"))
    for line in lines:
        if line.startswith("+++ b/"):
            hunks = files.setdefault(line[len("+++ b/") :].strip(), [])
        header = re.match(r"@@ -(\d+)(?:,(\d+))? \+\d+(?:,(\d+))? @@", line)
        if not header:
            continue
        old_count, new_count = (int(count or 1) for count in header.group(2, 3))
        old, new = [], []
        while len(old) < old_count or len(new) < new_count:
            line = next(lines)
            if line[:1] in ("-", " ", ""):
                old.append(line[1:])
            if line[:1] in ("+", " ", ""):
                new.append(line[1:])
        hunks.append((int(header.group(1)) - 1, old, new))
    return files


def replace_hunks(lines: list[str], hunks: list[Hunk]) -> list[str] | None:
    """The lines with every hunk applied, or None if one doesn't fit."""
    result = list(lines)
    after = 0
    moved = 0
    for start, old, new in hunks:
        fits = [at for at in range(after, len(result) - len(old) + 1) if result[at : at + len(old)] == old]
        if not fits:
            return None
        # Where the patch says, or as near to it as possible if lines were added above
        at = min(fits, key=lambda at: abs(at - (start + moved)))
        result[at : at + len(old)] = new
        after = at + len(new)
        moved = after - (start + len(old))
    return result


def patch_file(path: pathlib.Path, patches: list[tuple[pathlib.Path, list[Hunk]]]) -> None:
    """Applies the patches for a file, whether or not it has some of them already.

    Done here and not with `patch`, because that isn't the same program everywhere: asked whether a
    patch is already applied, the one on macOS says yes either way, which left Mac builds without
    any of these fixes.
    """
    if not path.is_file():
        sys.exit(f"patched file {path} is missing")
    before = path.read_bytes().decode("utf-8")
    ending = "\r\n" if "\r\n" in before else "\n"
    lines = before.split(ending)

    # Those it has are taken out first, last one first, as later ones may build on earlier ones
    for _, hunks in reversed(patches):
        without = replace_hunks(lines, [(start, new, old) for start, old, new in hunks])
        if without is not None:
            lines = without

    for patch, hunks in patches:
        lines = replace_hunks(lines, hunks)
        if lines is None:
            # The upstream file moved
            sys.exit(f"failed to apply {patch} to {path}")

    after = ending.join(lines)
    if after != before:
        path.write_bytes(after.encode("utf-8"))


patched_any = False
for patch_dir in sorted(p for p in PATCHES_DIR.iterdir() if p.is_dir()):
    patches = sorted(patch_dir.glob("*.patch"))
    if not patches:
        continue

    crate_name = patch_dir.name
    crate_dir = ROOT / "vendor" / crate_name
    if not crate_dir.is_dir():
        sys.exit(f"{crate_dir} is missing - run `cargo vendor` first")

    targets = {}
    for patch in patches:
        files = read_patch(patch)
        if not files:
            sys.exit(f"{patch} lists no files")
        for target, hunks in files.items():
            targets.setdefault(target, []).append((patch, hunks))
    for target, file_patches in targets.items():
        patch_file(crate_dir / target, file_patches)

    checksums = crate_dir / ".cargo-checksum.json"
    data = json.loads(checksums.read_text())
    changed = False
    for target in targets:
        path = crate_dir / target
        digest = sha256(path)
        if data["files"].get(target) != digest:
            data["files"][target] = digest
            changed = True

    if changed:
        checksums.write_text(json.dumps(data, separators=(",", ":")))

    print(f"patched {crate_name}: {', '.join(targets)}")
    patched_any = True

if not patched_any:
    sys.exit("no patches to apply")
