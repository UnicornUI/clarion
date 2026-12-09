#!/usr/bin/env python3
"""Materialize the upstream GPUI checkout Clarion path-depends on.

Clarion does not vendor GPUI. This script either copies a pristine upstream
tree (``--source``) or downloads the pinned tarball, then applies the patch
set in ``third_party/gpui``. The result is ``.gpui-src/`` at the repository root,
which is gitignored and selected by the root ``Cargo.toml`` path dependencies.

Run it once after cloning, and again after changing ``third_party/gpui/BASE``.
"""
from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PATCH_DIR = ROOT / "third_party" / "gpui"
DEST = ROOT / ".gpui-src"
DOWNLOAD_DIR = ROOT / "target" / "gpui-download"
MARKER = ".clarion-prepared"


def read_base() -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in (PATCH_DIR / "BASE").read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, _, value = line.partition("=")
        fields[key.strip()] = value.strip()
    missing = {"upstream", "rev"} - fields.keys()
    if missing:
        raise SystemExit(f"third_party/gpui/BASE is missing: {', '.join(sorted(missing))}")
    return fields


def patch_files() -> list[Path]:
    return sorted(PATCH_DIR.glob("*.patch"))


def patch_fingerprint(patches: list[Path]) -> str:
    digest = hashlib.sha256()
    for patch in patches:
        digest.update(patch.name.encode())
        digest.update(b"\0")
        digest.update(patch.read_bytes())
        digest.update(b"\0")
    return digest.hexdigest()


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, destination: Path) -> Path:
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_file():
        return destination
    print(f"downloading {url}")
    temporary = destination.with_suffix(destination.suffix + ".part")
    with urllib.request.urlopen(url, timeout=120) as response, temporary.open("wb") as out:
        shutil.copyfileobj(response, out)
    temporary.replace(destination)
    return destination


def extract_tarball(tarball: Path, destination: Path) -> None:
    with tempfile.TemporaryDirectory(dir=destination.parent) as scratch:
        scratch_path = Path(scratch)
        with tarfile.open(tarball, "r:gz") as archive:
            archive.extractall(scratch_path, filter="data")
        children = [child for child in scratch_path.iterdir() if child.is_dir()]
        if len(children) != 1:
            raise SystemExit(f"unexpected tarball layout: {children}")
        shutil.move(str(children[0]), destination)


def copy_source(source: Path, destination: Path) -> None:
    if not (source / "crates" / "gpui" / "Cargo.toml").is_file():
        raise SystemExit(f"{source} does not look like the GPUI workspace")
    shutil.copytree(
        source,
        destination,
        ignore=shutil.ignore_patterns(".git", ".gpui-src", "target"),
    )


def apply_patches(destination: Path, patches: list[Path]) -> None:
    for patch in patches:
        # `.gpui-src` lives inside Clarion's Git worktree. Stop Git from
        # discovering that repository, or `git apply` targets Clarion's root
        # instead of the prepared tree.
        environment = dict(os.environ)
        environment["GIT_CEILING_DIRECTORIES"] = str(destination.parent)
        result = subprocess.run(
            ["git", "apply", "--whitespace=nowarn", str(patch)],
            cwd=destination,
            env=environment,
            text=True,
            capture_output=True,
        )
        if result.returncode != 0:
            raise SystemExit(
                f"failed to apply {patch.name}:\n{result.stderr.strip()}"
            )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--source",
        type=Path,
        help="pristine upstream tree to copy instead of downloading the tarball",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="rebuild .gpui-src even when the marker matches",
    )
    args = parser.parse_args()

    base = read_base()
    patches = patch_files()
    fingerprint = patch_fingerprint(patches)
    marker_text = f"rev={base['rev']}\npatches={fingerprint}\n"

    marker = DEST / MARKER
    if not args.force and marker.is_file() and marker.read_text() == marker_text:
        print(f".gpui-src is ready ({base['rev'][:12]}, {len(patches)} patches)")
        return 0

    if DEST.exists():
        shutil.rmtree(DEST)

    if args.source:
        copy_source(args.source.resolve(), DEST)
    else:
        filename = DOWNLOAD_DIR / f"gpui-{base['rev']}.tar.gz"
        tarball = download(
            f"https://codeload.github.com/zed-industries/gpui/tar.gz/{base['rev']}",
            filename,
        )
        expected = base.get("tarball_sha256")
        if expected:
            actual = sha256(tarball)
            if actual != expected:
                raise SystemExit(
                    f"tarball checksum mismatch for {tarball}:\n"
                    f"  expected {expected}\n  actual   {actual}"
                )
        extract_tarball(tarball, DEST)

    apply_patches(DEST, patches)
    (DEST / MARKER).write_text(marker_text)
    print(f"prepared .gpui-src at {base['rev'][:12]} with {len(patches)} patches")
    return 0


if __name__ == "__main__":
    sys.exit(main())
