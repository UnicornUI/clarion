# GPUI dependency: upstream + a local patch set

Clarion does **not** vendor GPUI and does **not** depend on a long-lived fork.
The build uses upstream [`zed-industries/gpui`](https://github.com/zed-industries/gpui)
at a pinned revision plus the small patch set in `third_party/gpui/`.

- Upstream rev: `16411329f780092340c6138b9104502be0b021ca` (2026-12-09)
- Branch/patch base record: `third_party/gpui/BASE`
- Patch files: `third_party/gpui/*.patch`
- Prepared checkout: `.gpui-src/` (gitignored, produced by the script)
- PR-only fork: <https://github.com/UnicornUI/gpui>

## Building

```sh
python3 scripts/prepare-gpui.py
cargo build --locked --release -p clarion-shell
```

The script downloads the pinned tarball (or copies `--source DIR`), applies the
patches, and writes a marker so repeat builds are free. Re-run it with
`--force` after changing `third_party/gpui/BASE` or any patch.

The Nix build does the same: `flake.nix` fetches the tarball with a fixed hash,
installs it into `target/gpui-download/` in `postPatch`, and runs
`python3 scripts/prepare-gpui.py` before Cargo starts.

## Patch ↔ PR branches

Each patch is the same change as one topic branch in the fork. The fork exists
only to open and review PRs; Clarion never depends on it.

| patch | fork branch |
| --- | --- |
| `0001-glass-region.patch` | `feat/glass-region` |
| `0002-text-rotation.patch` | `feat/text-rotation` |
| `0003-open-window-sync.patch` | `feat/open-window-sync` |
| `0004-window-handle-dispatch.patch` | `feat/window-handle-dispatch` |
| `0005-external-drag.patch` | `feat/external-drag` |
| `0006-external-paths-new.patch` | `feat/external-paths-new` |
| `0007-file-drop-ended.patch` | `feat/file-drop-ended` |
| `0008-published-deps.patch` | `clarion/published-deps` (do not upstream) |

## Lifecycle

1. Open one PR per `feat/*` branch against `zed-industries/gpui`.
2. When a PR lands: delete its patch file, bump `BASE`'s `rev` to the upstream
   commit that contains it, and rebuild with `--force`.
3. When all needed patches have landed, remove `third_party/gpui` and
   `scripts/prepare-gpui.py`, and depend on upstream directly.
4. `0008-published-deps.patch` exists because this environment cannot reliably
   fetch the Zed `font-kit` / `scap` git dependencies. Drop it once they are
   fetchable; it is not an upstream candidate.

The patch files are `git format-patch` mailboxes, so they recreate the commits
with their messages on a normal upstream-derived fork:

```sh
# One-time: create the fork from GitHub's "Fork" button so history is intact.
git clone git@github.com:UnicornUI/gpui.git gpui-pr
cd gpui-pr
git remote add upstream https://github.com/zed-industries/gpui
git fetch upstream
git checkout -b feat/glass-region upstream/main
git am /path/to/clarion/third_party/gpui/0001-glass-region.patch
```

Repeat for each branch. The fork's `main` must stay identical to upstream. Keep
PR branches rebased; do not develop on the fork as a downstream.

## Upstream history note

The current patch base is a tarball snapshot, not a Git fetch: `git ls-remote`
times out in this environment while codeload tarballs work. The patches are
plain context diffs, so they apply to the real upstream commit regardless of
history. The staging repository at `~/codelib/RustCode/gpui` therefore has
unrelated history and cannot itself open PRs; recreate the branches on a real
GitHub fork from upstream (commands above) before submitting.

When network access allows, verify the patches against a fetched checkout and
update `third_party/gpui/BASE`'s `tarball_sha256` only if the tarball changes.

## Missing upstream capability

Native file drags still have no drag image: `start_external_drag` passes no
icon surface. Clarion keeps `file_icons::drag_icon` / `surface_drag_icon` for
when that lands. This is the one feature that may need a dedicated upstream
design discussion.
