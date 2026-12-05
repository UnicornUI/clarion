#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys


def load(path: Path) -> dict:
    with path.open() as source:
        report = json.load(source)
    if not isinstance(report, dict):
        raise ValueError(f"{path}: expected a JSON object")
    return report


def metric(report: dict, *keys):
    value = report
    for key in keys:
        if not isinstance(value, dict) or key not in value:
            return None
        value = value[key]
    return value


def delta(old, new):
    if old is None or new is None:
        return None
    return new - old


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Compare first-frame time, PSS and thread count between two "
                    "native-shell smoke reports.")
    parser.add_argument("old", type=Path, help="report from the baseline binary")
    parser.add_argument("new", type=Path, help="report from the candidate binary")
    args = parser.parse_args()

    old = load(args.old)
    new = load(args.new)
    rows = [
        ("first frame (s)", ("first_frame_seconds",)),
        ("PSS (KiB)", ("shell_startup_metrics", "pss_kb")),
        ("threads", ("shell_startup_metrics", "threads")),
    ]
    print(f"{'metric':<20} {'old':>12} {'new':>12} {'delta':>12}")
    for label, path in rows:
        before = metric(old, *path)
        after = metric(new, *path)
        change = delta(before, after)
        def show(value):
            return "-" if value is None else f"{value:g}"
        print(f"{label:<20} {show(before):>12} {show(after):>12} {show(change):>12}")
    print()
    print("Use this as a same-machine A/B; absolute PSS values are not a portable gate.")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"compare-shell-startup: {error}", file=sys.stderr)
        raise SystemExit(2)
