# Clarion patches for GPUI

This directory is a patch record, not a vendored checkout. It contains no GPUI
source; `scripts/prepare-gpui.py` materializes the pinned upstream tree.

Clarion pins upstream [`zed-industries/gpui`](https://github.com/zed-industries/gpui)
at the revision in `BASE` and applies the patches in this directory to a local,
gitignored checkout:

```sh
python3 scripts/prepare-gpui.py
```

The prepared tree lives in `.gpui-src/` and is what Cargo path-depends on.

## Workflow

Each patch is one upstream PR candidate. The same change also lives as a topic
branch in <https://github.com/UnicornUI/gpui>, which is used only to open and
review the PR. Clarion does not depend on the fork. Branch layout and the
publishing steps are in `docs/gpui-fork.md`.

- When a change lands upstream: delete its patch file, bump `rev` in `BASE`,
  and run `python3 scripts/prepare-gpui.py --force`.
- When a patch changes: update the topic branch and regenerate the file with
  `git format-patch --no-stat --stdout <upstream-base>..<branch>`.
- `0008-published-deps.patch` is environment-only (the Zed `font-kit`/`scap`
  git dependencies are unreliable here). It is not meant to be proposed
  upstream; drop it when the dependencies can be fetched normally.

Patch order is applied as listed; keep the numeric prefixes.
